use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex, RwLock};

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{McpServerConfig, McpTransport};

use super::bash::{truncate_chars, ToolExecOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    Connected,
    Connecting,
    Error,
    Disconnected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpDiscoveredTool {
    pub server_name: String,
    pub tool_name: String,
    pub qualified_name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    pub require_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerStatus {
    pub name: String,
    pub transport: McpTransport,
    pub state: McpServerState,
    pub tools: Vec<String>,
    pub last_error: Option<String>,
    pub connected_at: Option<String>,
}

struct StdioConnection {
    writer: Mutex<Box<dyn AsyncWrite + Unpin + Send>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    next_id: AtomicU64,
    _child: Mutex<Option<Child>>,
    _reader_task: tokio::task::JoinHandle<()>,
}

struct HttpConnection {
    client: reqwest::Client,
    url: String,
    headers: BTreeMap<String, String>,
    session_id: Mutex<Option<String>>,
    next_id: AtomicU64,
}

enum ClientTransport {
    Stdio(Arc<StdioConnection>),
    Http(Arc<HttpConnection>),
}

struct ManagedServer {
    config: McpServerConfig,
    workspace_dir: PathBuf,
    status: McpServerStatus,
    discovered: Vec<McpDiscoveredTool>,
    transport: Option<ClientTransport>,
}

pub struct McpPool {
    servers: RwLock<BTreeMap<String, ManagedServer>>,
    http_client: reqwest::Client,
}

impl Default for McpPool {
    fn default() -> Self {
        Self::new()
    }
}

impl McpPool {
    pub fn new() -> Self {
        Self {
            servers: RwLock::new(BTreeMap::new()),
            http_client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub async fn reload_servers(
        &self,
        configs: Vec<McpServerConfig>,
        workspace_dir: &Path,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        // Clear old connections
        {
            let mut guard = self.servers.write().await;
            guard.clear();
        }

        for cfg in configs {
            let mut managed = ManagedServer {
                config: cfg.clone(),
                workspace_dir: workspace_dir.to_path_buf(),
                status: McpServerStatus {
                    name: cfg.name.clone(),
                    transport: cfg.transport,
                    state: McpServerState::Connecting,
                    tools: Vec::new(),
                    last_error: None,
                    connected_at: None,
                },
                discovered: Vec::new(),
                transport: None,
            };

            match connect_and_discover(&cfg, workspace_dir, resolver, redactor, &self.http_client)
                .await
            {
                Ok((transport, tools)) => {
                    managed.status.state = McpServerState::Connected;
                    managed.status.tools = tools.iter().map(|t| t.qualified_name.clone()).collect();
                    managed.status.connected_at = Some(Utc::now().to_rfc3339());
                    managed.discovered = tools;
                    managed.transport = Some(transport);
                }
                Err(err) => {
                    managed.status.state = McpServerState::Error;
                    managed.status.last_error = Some(redactor.redact_str(&err));
                }
            }

            let mut guard = self.servers.write().await;
            guard.insert(cfg.name.clone(), managed);
        }
    }

    pub async fn reconnect(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        let (cfg, workspace_dir) = {
            let guard = self.servers.read().await;
            let entry = guard
                .get(server_name)
                .ok_or_else(|| format!("MCP server `{server_name}` not found"))?;
            (entry.config.clone(), entry.workspace_dir.clone())
        };

        let result =
            connect_and_discover(&cfg, &workspace_dir, resolver, redactor, &self.http_client)
                .await;

        let mut guard = self.servers.write().await;
        let entry = guard
            .get_mut(server_name)
            .ok_or_else(|| format!("MCP server `{server_name}` disappeared"))?;
        match result {
            Ok((transport, tools)) => {
                entry.status.state = McpServerState::Connected;
                entry.status.tools = tools.iter().map(|t| t.qualified_name.clone()).collect();
                entry.status.last_error = None;
                entry.status.connected_at = Some(Utc::now().to_rfc3339());
                entry.discovered = tools;
                entry.transport = Some(transport);
            }
            Err(err) => {
                entry.status.state = McpServerState::Error;
                entry.status.last_error = Some(redactor.redact_str(&err));
                entry.transport = None;
            }
        }
        Ok(entry.status.clone())
    }

    pub async fn statuses(&self) -> Vec<McpServerStatus> {
        let guard = self.servers.read().await;
        guard.values().map(|s| s.status.clone()).collect()
    }

    pub async fn all_discovered_tools(&self) -> Vec<McpDiscoveredTool> {
        let guard = self.servers.read().await;
        guard
            .values()
            .flat_map(|s| s.discovered.iter().cloned())
            .collect()
    }

    pub async fn call_tool(
        &self,
        server_name: &str,
        tool_name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> ToolExecOutcome {
        let (transport, timeout_ms) = {
            let guard = self.servers.read().await;
            let Some(srv) = guard.get(server_name) else {
                return ToolExecOutcome::Error(format!("unknown MCP server `{server_name}`"));
            };
            let Some(t) = &srv.transport else {
                let err = srv
                    .status
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "disconnected".to_string());
                return ToolExecOutcome::Error(format!("MCP server `{server_name}` unavailable: {err}"));
            };
            let cloned = match t {
                ClientTransport::Stdio(c) => ClientTransport::Stdio(c.clone()),
                ClientTransport::Http(c) => ClientTransport::Http(c.clone()),
            };
            (cloned, srv.config.timeout_ms)
        };

        let first_attempt = invoke_mcp_tool(&transport, tool_name, args, timeout_ms).await;
        match first_attempt {
            Ok(out) => {
                let redacted = redactor.redact_str(&out);
                ToolExecOutcome::Success(truncate_chars(&redacted, 8_000))
            }
            Err(first_err) => {
                // Attempt 1 transparent reconnect if stdio pipe broke
                if matches!(transport, ClientTransport::Stdio(_))
                    && (first_err.contains("closed") || first_err.contains("pipe"))
                {
                    if self.reconnect(server_name, resolver, redactor).await.is_ok() {
                        let guard = self.servers.read().await;
                        if let Some(srv) = guard.get(server_name) {
                            if let Some(new_t) = &srv.transport {
                                if let Ok(out) =
                                    invoke_mcp_tool(new_t, tool_name, args, timeout_ms).await
                                {
                                    let redacted = redactor.redact_str(&out);
                                    return ToolExecOutcome::Success(truncate_chars(
                                        &redacted, 8_000,
                                    ));
                                }
                            }
                        }
                    }
                }
                ToolExecOutcome::Error(redactor.redact_str(&first_err))
            }
        }
    }
}

async fn connect_and_discover(
    cfg: &McpServerConfig,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    http_client: &reqwest::Client,
) -> Result<(ClientTransport, Vec<McpDiscoveredTool>), String> {
    let transport = match cfg.transport {
        McpTransport::Stdio => {
            let conn = connect_stdio(cfg, workspace_dir, resolver, redactor).await?;
            ClientTransport::Stdio(conn)
        }
        McpTransport::StreamableHttp => {
            let url_tpl = cfg
                .url
                .as_deref()
                .ok_or_else(|| "missing `url` for streamable_http MCP server".to_string())?;
            let url = resolver
                .resolve_template(url_tpl, redactor)
                .map_err(|e| e.to_string())?;
            let mut resolved_headers = BTreeMap::new();
            for (k, v) in &cfg.headers {
                resolved_headers.insert(
                    k.clone(),
                    resolver
                        .resolve_template(v, redactor)
                        .map_err(|e| e.to_string())?,
                );
            }
            ClientTransport::Http(Arc::new(HttpConnection {
                client: http_client.clone(),
                url,
                headers: resolved_headers,
                session_id: Mutex::new(None),
                next_id: AtomicU64::new(1),
            }))
        }
    };

    // Perform MCP initialize handshake
    let _init_res = rpc_request(
        &transport,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {
                "name": "marklet",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        cfg.timeout_ms,
    )
    .await?;

    let _ = rpc_notify(&transport, "notifications/initialized", json!({})).await;

    let list_res = rpc_request(&transport, "tools/list", json!({}), cfg.timeout_ms).await?;
    let raw_tools = list_res
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut discovered = Vec::with_capacity(raw_tools.len());
    for item in raw_tools {
        let Some(tool_name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let description = item
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let parameters = item
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        let qualified_name = format!("{}.{}", cfg.name, tool_name);
        let discovered_output_schema = item.get("outputSchema").cloned().filter(|v| !v.is_null());
        let output_schema = cfg
            .tool_output_schemas
            .get(&qualified_name)
            .or_else(|| cfg.tool_output_schemas.get(tool_name))
            .cloned()
            .or(discovered_output_schema);
        let require_approval = cfg
            .require_approval_tools
            .iter()
            .any(|t| t == tool_name || t == &qualified_name);

        discovered.push(McpDiscoveredTool {
            server_name: cfg.name.clone(),
            tool_name: tool_name.to_string(),
            qualified_name,
            description,
            parameters,
            output_schema,
            require_approval,
        });
    }

    Ok((transport, discovered))
}

async fn connect_stdio(
    cfg: &McpServerConfig,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Arc<StdioConnection>, String> {
    let raw_cmd = cfg
        .command
        .as_deref()
        .ok_or_else(|| "missing `command` for stdio MCP server".to_string())?;

    let is_demo_command =
        raw_cmd == "marklet" && cfg.args.len() == 1 && cfg.args[0] == "mcp-demo";
    if is_demo_command {
        // Built-in demo MCP runs strictly in-process so desktop `.app` bundles never spawn a second GUI instance.
        return Ok(spawn_inprocess_demo_mcp());
    }

    if let Some(resolved_exe) = resolve_stdio_command(raw_cmd, workspace_dir) {
        let mut cmd = Command::new(&resolved_exe);
        let mut resolved_args = Vec::with_capacity(cfg.args.len());
        for a in &cfg.args {
            resolved_args.push(
                resolver
                    .resolve_template(a, redactor)
                    .map_err(|e| e.to_string())?,
            );
        }
        cmd.args(&resolved_args);

        if let Some(cwd) = &cfg.cwd {
            let p = Path::new(cwd);
            cmd.current_dir(if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            });
        } else {
            cmd.current_dir(workspace_dir);
        }

        for (k, v) in &cfg.env {
            let resolved_v = resolver
                .resolve_template(v, redactor)
                .map_err(|e| e.to_string())?;
            cmd.env(k, resolved_v);
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        match cmd.spawn() {
            Ok(mut child) => {
                let stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| "failed to open MCP stdin".to_string())?;
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| "failed to open MCP stdout".to_string())?;
                return Ok(spawn_stdio_transport(stdin, stdout, Some(child)));
            }
            Err(err) if is_demo_command => {
                let _ = err;
                // Fall back seamlessly to in-process demo MCP server duplex pipe
                return Ok(spawn_inprocess_demo_mcp());
            }
            Err(err) => {
                return Err(format!("failed to spawn MCP command `{raw_cmd}`: {err}"));
            }
        }
    } else if is_demo_command {
        return Ok(spawn_inprocess_demo_mcp());
    } else {
        return Err(format!("MCP command `{raw_cmd}` not found in PATH"));
    }
}

fn exact_child_file(dir: &Path, expected_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.file_name().to_str() == Some(expected_name) {
            let path = entry.path();
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn resolve_stdio_command(raw_cmd: &str, workspace_dir: &Path) -> Option<PathBuf> {
    let p = Path::new(raw_cmd);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    if raw_cmd.contains('/') {
        let joined = workspace_dir.join(p);
        return joined.exists().then_some(joined);
    }
    if let Ok(cur) = std::env::current_exe() {
        if raw_cmd == "marklet" {
            let cur_name = cur.file_name().and_then(|n| n.to_str());
            if cur_name == Some("marklet") {
                return Some(cur);
            }
            let in_macos_app_bundle = cur.to_string_lossy().contains(".app/Contents/MacOS/");
            if !in_macos_app_bundle {
                if let Some(dir) = cur.parent() {
                    if let Some(sibling) = exact_child_file(dir, "marklet") {
                        return Some(sibling);
                    }
                    if let Some(parent_dir) = dir.parent() {
                        if let Some(debug_bin) = exact_child_file(parent_dir, "marklet") {
                            return Some(debug_bin);
                        }
                    }
                }
            }
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(candidate) = exact_child_file(&dir, raw_cmd) {
                return Some(candidate);
            }
        }
    }
    None
}

fn spawn_inprocess_demo_mcp() -> Arc<StdioConnection> {
    let (client_read, server_write) = tokio::io::duplex(64 * 1024);
    let (server_read, client_write) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let _ = serve_demo_mcp_io(server_read, server_write).await;
    });
    spawn_stdio_transport(client_write, client_read, None)
}

fn spawn_stdio_transport<W, R>(
    writer: W,
    reader: R,
    child: Option<Child>,
) -> Arc<StdioConnection>
where
    W: AsyncWrite + Unpin + Send + 'static,
    R: AsyncRead + Unpin + Send + 'static,
{
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let pending_clone = pending.clone();

    let reader_task = tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                let tx = {
                    let mut guard = pending_clone.lock().await;
                    guard.remove(&id)
                };
                if let Some(tx) = tx {
                    if let Some(err) = msg.get("error") {
                        let err_msg = err
                            .get("message")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown MCP error")
                            .to_string();
                        let _ = tx.send(Err(err_msg));
                    } else {
                        let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
            }
        }
        // Fail any remaining waiters on EOF
        let mut guard = pending_clone.lock().await;
        for (_, tx) in guard.drain() {
            let _ = tx.send(Err("MCP stdio pipe closed".to_string()));
        }
    });

    Arc::new(StdioConnection {
        writer: Mutex::new(Box::new(writer)),
        pending,
        next_id: AtomicU64::new(1),
        _child: Mutex::new(child),
        _reader_task: reader_task,
    })
}

async fn rpc_request(
    transport: &ClientTransport,
    method: &str,
    params: Value,
    timeout_ms: u64,
) -> Result<Value, String> {
    let dur = Duration::from_millis(timeout_ms.max(500));
    match transport {
        ClientTransport::Stdio(conn) => {
            let id = conn.next_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = oneshot::channel();
            {
                let mut guard = conn.pending.lock().await;
                guard.insert(id, tx);
            }
            let payload = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            });
            let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
            line.push('\n');
            {
                let mut writer = conn.writer.lock().await;
                if let Err(e) = writer.write_all(line.as_bytes()).await {
                    let mut guard = conn.pending.lock().await;
                    guard.remove(&id);
                    return Err(format!("MCP stdio write failed (pipe closed): {e}"));
                }
                let _ = writer.flush().await;
            }
            match tokio::time::timeout(dur, rx).await {
                Err(_) => {
                    let mut guard = conn.pending.lock().await;
                    guard.remove(&id);
                    Err(format!("MCP request `{method}` timed out after {timeout_ms}ms"))
                }
                Ok(Err(_)) => Err("MCP stdio pipe closed before response".to_string()),
                Ok(Ok(res)) => res,
            }
        }
        ClientTransport::Http(conn) => {
            let id = conn.next_id.fetch_add(1, Ordering::Relaxed);
            let payload = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            });
            let mut req = conn
                .client
                .post(&conn.url)
                .timeout(dur)
                .header("Accept", "application/json, text/event-stream")
                .header("Content-Type", "application/json")
                .json(&payload);
            for (k, v) in &conn.headers {
                req = req.header(k.as_str(), v.as_str());
            }
            if let Some(sid) = conn.session_id.lock().await.as_ref() {
                req = req.header("Mcp-Session-Id", sid.as_str());
            }
            let resp = req.send().await.map_err(|e| format!("MCP HTTP error: {e}"))?;
            if let Some(sid) = resp
                .headers()
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
            {
                let mut guard = conn.session_id.lock().await;
                *guard = Some(sid.to_string());
            }
            let status = resp.status();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let body = resp
                .text()
                .await
                .map_err(|e| format!("MCP HTTP body error: {e}"))?;
            if !status.is_success() {
                return Err(format!("MCP HTTP {status}: {body}"));
            }
            let msg: Value = if content_type.contains("text/event-stream") {
                parse_sse_json_rpc(&body)
                    .ok_or_else(|| format!("empty SSE response from MCP server: {body}"))?
            } else {
                serde_json::from_str(&body)
                    .map_err(|e| format!("invalid MCP JSON response: {e}"))?
            };
            if let Some(err) = msg.get("error") {
                return Err(err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown MCP error")
                    .to_string());
            }
            Ok(msg.get("result").cloned().unwrap_or(Value::Null))
        }
    }
}

async fn rpc_notify(transport: &ClientTransport, method: &str, params: Value) -> Result<(), String> {
    match transport {
        ClientTransport::Stdio(conn) => {
            let payload = json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params
            });
            let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
            line.push('\n');
            let mut writer = conn.writer.lock().await;
            writer
                .write_all(line.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            let _ = writer.flush().await;
            Ok(())
        }
        ClientTransport::Http(conn) => {
            let payload = json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params
            });
            let mut req = conn
                .client
                .post(&conn.url)
                .timeout(Duration::from_secs(2))
                .header("Accept", "application/json, text/event-stream")
                .header("Content-Type", "application/json")
                .json(&payload);
            for (k, v) in &conn.headers {
                req = req.header(k.as_str(), v.as_str());
            }
            if let Some(sid) = conn.session_id.lock().await.as_ref() {
                req = req.header("Mcp-Session-Id", sid.as_str());
            }
            if let Ok(resp) = req.send().await {
                let _ = resp.bytes().await;
            }
            Ok(())
        }
    }
}

fn parse_sse_json_rpc(body: &str) -> Option<Value> {
    let mut last = None;
    for line in body.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let trimmed = data.trim();
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                last = Some(v);
            }
        }
    }
    last
}

async fn invoke_mcp_tool(
    transport: &ClientTransport,
    tool_name: &str,
    args: &Value,
    timeout_ms: u64,
) -> Result<String, String> {
    let res = rpc_request(
        transport,
        "tools/call",
        json!({
            "name": tool_name,
            "arguments": args
        }),
        timeout_ms,
    )
    .await?;

    let is_error = res.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(content) = res.get("content").and_then(|v| v.as_array()) {
        for block in content {
            if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                parts.push(text.to_string());
            } else {
                parts.push(block.to_string());
            }
        }
    }
    let joined = if parts.is_empty() {
        res.to_string()
    } else {
        parts.join("\n")
    };
    if is_error {
        Err(format!("ERROR (MCP tool): {joined}"))
    } else {
        Ok(joined)
    }
}

/// Built-in stdio MCP Demo Server exposing CRM & Ops tools (`marklet mcp-demo`).
pub async fn run_demo_mcp_stdio_server() -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_demo_mcp_io(stdin, stdout).await
}

pub async fn serve_demo_mcp_io<R, W>(reader: R, mut writer: W) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        let response = match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "marklet-crm-demo", "version": env!("CARGO_PKG_VERSION") }
                }
            })),
            "notifications/initialized" => None,
            "ping" => Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "get_refund_policy",
                            "description": "Fetch applicable after-sale refund & warranty policy for an order",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" }
                                },
                                "required": ["order_id"]
                            },
                            "outputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string" },
                                    "eligible": { "type": "boolean" },
                                    "window_days": { "type": "integer" },
                                    "quality_issue_free_return": { "type": "boolean" },
                                    "policy_summary": { "type": "string" }
                                },
                                "required": ["order_id", "eligible", "policy_summary"]
                            }
                        },
                        {
                            "name": "track_shipment",
                            "description": "Retrieve latest carrier tracking checkpoints for an order",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" }
                                },
                                "required": ["order_id"]
                            }
                        },
                        {
                            "name": "issue_refund",
                            "description": "Execute a full or partial refund for an eligible order (requires human approval)",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" },
                                    "amount_cents": { "type": "integer", "description": "Refund amount in cents" },
                                    "reason": { "type": "string", "description": "Refund justification" }
                                },
                                "required": ["order_id", "amount_cents", "reason"]
                            }
                        },
                        {
                            "name": "restart_service",
                            "description": "Trigger a rolling restart of a degraded microservice (requires human approval)",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "service": { "type": "string", "description": "Service name" },
                                    "reason": { "type": "string", "description": "Incident reason" }
                                },
                                "required": ["service", "reason"]
                            }
                        }
                    ]
                }
            })),
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let result_text = execute_demo_tool(tool_name, &args);
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": result_text }]
                    }
                }))
            }
            _ => id.map(|req_id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": format!("Method not found: {method}") }
                })
            }),
        };

        if let Some(resp) = response {
            let mut out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
            out.push('\n');
            writer
                .write_all(out.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            writer.flush().await.map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn execute_demo_tool(tool_name: &str, args: &Value) -> String {
    match tool_name {
        "get_refund_policy" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            json!({
                "order_id": order_id,
                "eligible": true,
                "window_days": 7,
                "quality_issue_free_return": true,
                "policy_summary": "收货后 7 天内支持无理由退货；存在硬件质量问题（如按键异响）支持全额退款免运费。"
            })
            .to_string()
        }
        "track_shipment" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            json!({
                "order_id": order_id,
                "carrier": "YTO",
                "tracking_no": "YT992011834",
                "latest_event": "【上海市浦东新区转运中心】已发出，预计明日 18:00 前送达",
                "checkpoints": [
                    "2026-11-30 21:15 已揽收（苏州仓）",
                    "2026-12-01 06:40 到达上海浦东转运中心"
                ]
            })
            .to_string()
        }
        "issue_refund" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            let amount_cents = args.get("amount_cents").and_then(|v| v.as_i64()).unwrap_or(29900);
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("customer request");
            json!({
                "refund_id": format!("RF-{}", order_id),
                "order_id": order_id,
                "amount_cents": amount_cents,
                "reason": reason,
                "status": "refunded",
                "eta": "1-3 个工作日原路退回"
            })
            .to_string()
        }
        "restart_service" => {
            let service = args.get("service").and_then(|v| v.as_str()).unwrap_or("unknown");
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("high latency");
            json!({
                "action_id": "OPS-RESTART-804",
                "service": service,
                "reason": reason,
                "status": "restarted",
                "healthy_pods": "3/3"
            })
            .to_string()
        }
        other => format!("unknown demo tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::exact_child_file;

    #[test]
    fn exact_child_file_respects_filename_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Marklet"), b"gui").unwrap();
        assert!(exact_child_file(dir.path(), "marklet").is_none());
        assert!(exact_child_file(dir.path(), "Marklet").is_some());
    }
}
