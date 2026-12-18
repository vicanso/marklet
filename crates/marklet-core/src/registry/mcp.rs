use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex, Notify, RwLock};

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{McpServerConfig, McpTransport};

use super::bash::{truncate_chars, ToolExecOutcome};
pub use super::mcp_demo::{run_demo_mcp_stdio_server, serve_demo_mcp_io};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    Connected,
    Connecting,
    Error,
    Disconnected,
}

fn default_discovered_timeout_ms() -> u64 {
    15_000
}

fn default_discovered_max_output_chars() -> usize {
    32_000
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpDiscoveredTool {
    pub server_name: String,
    pub tool_name: String,
    pub qualified_name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    pub require_approval: bool,
    #[serde(default = "default_discovered_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_discovered_max_output_chars")]
    pub max_output_chars: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpRefreshOutcome {
    Skipped,
    Unchanged,
    ToolsChanged,
    Disconnected,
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
    tools_dirty: Arc<AtomicBool>,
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
    last_refreshed_at: Option<Instant>,
}

pub struct McpPool {
    servers: RwLock<BTreeMap<String, ManagedServer>>,
    connect_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    http_client: reqwest::Client,
    list_changed_notify: Arc<Notify>,
}

impl Default for McpPool {
    fn default() -> Self {
        Self::new()
    }
}

impl McpPool {
    pub fn new() -> Self {
        crate::ensure_tls_provider();
        Self {
            servers: RwLock::new(BTreeMap::new()),
            connect_locks: Mutex::new(HashMap::new()),
            http_client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            list_changed_notify: Arc::new(Notify::new()),
        }
    }

    pub fn list_changed_notify(&self) -> Arc<Notify> {
        self.list_changed_notify.clone()
    }

    async fn server_connect_lock(&self, server_name: &str) -> Arc<Mutex<()>> {
        let mut guard = self.connect_locks.lock().await;
        guard
            .entry(server_name.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Replaces the pool's configured MCP server entries in `Connecting` state without blocking on handshakes.
    pub async fn seed_connecting_servers(
        &self,
        configs: Vec<McpServerConfig>,
        workspace_dir: &Path,
    ) {
        let mut next = BTreeMap::new();
        for cfg in configs {
            next.insert(
                cfg.name.clone(),
                ManagedServer {
                    config: cfg.clone(),
                    workspace_dir: workspace_dir.to_path_buf(),
                    status: McpServerStatus {
                        name: cfg.name,
                        transport: cfg.transport,
                        state: McpServerState::Connecting,
                        tools: Vec::new(),
                        last_error: None,
                        connected_at: None,
                    },
                    discovered: Vec::new(),
                    transport: None,
                    last_refreshed_at: None,
                },
            );
        }
        let mut guard = self.servers.write().await;
        *guard = next;
    }

    pub async fn reload_servers(
        &self,
        configs: Vec<McpServerConfig>,
        workspace_dir: &Path,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        self.seed_connecting_servers(configs.clone(), workspace_dir)
            .await;
        futures::future::join_all(
            configs
                .iter()
                .map(|cfg| self.reconnect(&cfg.name, resolver, redactor)),
        )
        .await;
    }

    /// Synchronizes configured MCP servers while keeping unchanged live connections open.
    pub async fn sync_servers_preserving_unchanged(
        &self,
        configs: Vec<McpServerConfig>,
        workspace_dir: &Path,
        force_reconnect_names: &HashSet<String>,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        let mut to_connect = Vec::new();
        let mut preserved_cfgs = Vec::new();
        let old = {
            let mut guard = self.servers.write().await;
            let mut next = BTreeMap::new();
            for cfg in configs {
                let name = cfg.name.clone();
                let force = force_reconnect_names.contains(&name);
                let unchanged = guard
                    .get(&name)
                    .map(|prev| prev.config == cfg && prev.workspace_dir == workspace_dir)
                    .unwrap_or(false);
                if !force && unchanged {
                    if let Some(prev) = guard.remove(&name) {
                        let already_connected = prev.status.state == McpServerState::Connected
                            && prev.transport.is_some();
                        if already_connected {
                            preserved_cfgs.push(cfg);
                        } else {
                            to_connect.push((name.clone(), false));
                        }
                        next.insert(name, prev);
                        continue;
                    }
                }
                to_connect.push((name.clone(), force));
                next.insert(
                    name,
                    ManagedServer {
                        config: cfg.clone(),
                        workspace_dir: workspace_dir.to_path_buf(),
                        status: McpServerStatus {
                            name: cfg.name,
                            transport: cfg.transport,
                            state: McpServerState::Connecting,
                            tools: Vec::new(),
                            last_error: None,
                            connected_at: None,
                        },
                        discovered: Vec::new(),
                        transport: None,
                        last_refreshed_at: None,
                    },
                );
            }
            std::mem::replace(&mut *guard, next)
        };
        drop(old);

        for cfg in &preserved_cfgs {
            for raw in cfg
                .args
                .iter()
                .chain(cfg.env.values())
                .chain(cfg.url.iter())
                .chain(cfg.headers.values())
            {
                let _ = resolver.resolve_template(raw, redactor);
            }
        }

        futures::future::join_all(to_connect.iter().map(|(name, force)| async move {
            if *force {
                let _ = self.reconnect(name, resolver, redactor).await;
            } else {
                let _ = self.connect_if_not_connected(name, resolver, redactor).await;
            }
        }))
        .await;
    }

    pub async fn reconnect(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        self.connect_locked_server(server_name, resolver, redactor, false)
            .await
    }

    /// Connects `server_name` if not already connected, sharing per-server locks with background connect tasks.
    pub async fn connect_if_not_connected(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        self.connect_locked_server(server_name, resolver, redactor, true)
            .await
    }

    async fn connect_locked_server(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        skip_if_connected: bool,
    ) -> Result<McpServerStatus, String> {
        let lock = self.server_connect_lock(server_name).await;
        let _conn_guard = lock.lock().await;

        let (cfg, workspace_dir) = {
            let guard = self.servers.read().await;
            let entry = guard
                .get(server_name)
                .ok_or_else(|| format!("MCP server `{server_name}` not found"))?;
            if skip_if_connected
                && entry.status.state == McpServerState::Connected
                && entry.transport.is_some()
            {
                return Ok(entry.status.clone());
            }
            (entry.config.clone(), entry.workspace_dir.clone())
        };

        let result = connect_and_discover(
            &cfg,
            &workspace_dir,
            resolver,
            redactor,
            &self.http_client,
            &self.list_changed_notify,
        )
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
                entry.last_refreshed_at = Some(Instant::now());
            }
            Err(err) => {
                entry.status.state = McpServerState::Error;
                entry.status.last_error = Some(redactor.redact_str(&err));
                entry.transport = None;
            }
        }
        Ok(entry.status.clone())
    }

    pub async fn due_refresh_servers(
        &self,
        now: Instant,
        interval_override: Option<Duration>,
    ) -> (Vec<String>, Option<Duration>) {
        let guard = self.servers.read().await;
        let mut due = Vec::new();
        let mut min_wait: Option<Duration> = None;
        let mut configured_min_interval: Option<Duration> = None;

        for entry in guard.values() {
            let periodic_interval = if entry.config.refresh_interval_secs == 0 {
                None
            } else {
                Some(
                    interval_override
                        .unwrap_or_else(|| Duration::from_secs(entry.config.refresh_interval_secs)),
                )
            };
            if let Some(iv) = periodic_interval {
                configured_min_interval =
                    Some(configured_min_interval.map_or(iv, |cur| cur.min(iv)));
            }
            if entry.status.state != McpServerState::Connected || entry.transport.is_none() {
                continue;
            }
            let dirty = matches!(
                &entry.transport,
                Some(ClientTransport::Stdio(conn)) if conn.tools_dirty.swap(false, Ordering::SeqCst)
            );
            let mut is_due = dirty;
            if let Some(iv) = periodic_interval {
                let last = entry.last_refreshed_at.unwrap_or(now);
                let elapsed = now.saturating_duration_since(last);
                if elapsed >= iv {
                    is_due = true;
                } else {
                    let rem = iv - elapsed;
                    min_wait = Some(min_wait.map_or(rem, |cur| cur.min(rem)));
                }
            }
            if is_due {
                due.push(entry.config.name.clone());
            }
        }

        if min_wait.is_none() {
            min_wait = configured_min_interval;
        }
        (due, min_wait)
    }

    pub async fn refresh_server_tools(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> McpRefreshOutcome {
        let (cfg, transport, prev_discovered) = {
            let guard = self.servers.read().await;
            let Some(entry) = guard.get(server_name) else {
                return McpRefreshOutcome::Skipped;
            };
            if entry.status.state != McpServerState::Connected {
                return McpRefreshOutcome::Skipped;
            }
            let Some(ref t) = entry.transport else {
                return McpRefreshOutcome::Skipped;
            };
            let cloned = match t {
                ClientTransport::Stdio(c) => ClientTransport::Stdio(c.clone()),
                ClientTransport::Http(c) => ClientTransport::Http(c.clone()),
            };
            (entry.config.clone(), cloned, entry.discovered.clone())
        };

        match rpc_request(&transport, "tools/list", json!({}), cfg.timeout_ms).await {
            Ok(list_res) => {
                let next_tools = parse_discovered_tools(&cfg, &list_res);
                let mut guard = self.servers.write().await;
                let Some(entry) = guard.get_mut(server_name) else {
                    return McpRefreshOutcome::Skipped;
                };
                if entry.config != cfg || entry.status.state != McpServerState::Connected {
                    return McpRefreshOutcome::Skipped;
                }
                entry.last_refreshed_at = Some(Instant::now());
                if entry.discovered == next_tools {
                    return McpRefreshOutcome::Unchanged;
                }
                entry.status.tools = next_tools.iter().map(|t| t.qualified_name.clone()).collect();
                entry.status.last_error = None;
                entry.discovered = next_tools;
                McpRefreshOutcome::ToolsChanged
            }
            Err(err) => {
                if should_reconnect_after_error(&transport, &err) {
                    let _ = self.reconnect(server_name, resolver, redactor).await;
                    let guard = self.servers.read().await;
                    let Some(entry) = guard.get(server_name) else {
                        return McpRefreshOutcome::Skipped;
                    };
                    if entry.status.state == McpServerState::Connected {
                        if entry.discovered != prev_discovered {
                            McpRefreshOutcome::ToolsChanged
                        } else {
                            McpRefreshOutcome::Unchanged
                        }
                    } else {
                        McpRefreshOutcome::Disconnected
                    }
                } else {
                    let mut guard = self.servers.write().await;
                    if let Some(entry) = guard.get_mut(server_name) {
                        if entry.config == cfg && entry.status.state == McpServerState::Connected {
                            entry.last_refreshed_at = Some(Instant::now());
                        }
                    }
                    McpRefreshOutcome::Skipped
                }
            }
        }
    }

    pub async fn statuses(&self) -> Vec<McpServerStatus> {
        let guard = self.servers.read().await;
        guard.values().map(|s| s.status.clone()).collect()
    }

    pub async fn has_server(&self, server_name: &str) -> bool {
        let guard = self.servers.read().await;
        guard.contains_key(server_name)
    }

    pub async fn server_names(&self) -> Vec<String> {
        let guard = self.servers.read().await;
        guard.keys().cloned().collect()
    }

    pub async fn all_discovered_tools(&self) -> Vec<McpDiscoveredTool> {
        let guard = self.servers.read().await;
        guard
            .values()
            .flat_map(|s| s.discovered.iter().cloned())
            .collect()
    }

    async fn snapshot_call_target(
        &self,
        server_name: &str,
    ) -> Result<(Option<ClientTransport>, u64, usize, String), String> {
        let guard = self.servers.read().await;
        let Some(srv) = guard.get(server_name) else {
            return Err(format!("unknown MCP server `{server_name}`"));
        };
        let cloned = srv.transport.as_ref().map(|t| match t {
            ClientTransport::Stdio(c) => ClientTransport::Stdio(c.clone()),
            ClientTransport::Http(c) => ClientTransport::Http(c.clone()),
        });
        let last_err = srv
            .status
            .last_error
            .clone()
            .unwrap_or_else(|| "disconnected".to_string());
        Ok((
            cloned,
            srv.config.timeout_ms,
            srv.config.max_output_chars.max(100),
            last_err,
        ))
    }

    pub async fn call_tool(
        &self,
        server_name: &str,
        tool_name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> ToolExecOutcome {
        let (mut transport_opt, mut timeout_ms, mut max_output_chars, mut last_err) =
            match self.snapshot_call_target(server_name).await {
                Ok(v) => v,
                Err(msg) => return ToolExecOutcome::Error(msg),
            };

        if transport_opt.is_none() {
            let _ = self
                .connect_if_not_connected(server_name, resolver, redactor)
                .await;
            match self.snapshot_call_target(server_name).await {
                Ok((t, to, max_chars, err)) => {
                    transport_opt = t;
                    timeout_ms = to;
                    max_output_chars = max_chars;
                    last_err = err;
                }
                Err(msg) => return ToolExecOutcome::Error(msg),
            }
        }

        let Some(transport) = transport_opt else {
            return ToolExecOutcome::Error(format!(
                "MCP server `{server_name}` unavailable: {last_err}"
            ));
        };

        let first_attempt = invoke_mcp_tool(&transport, tool_name, args, timeout_ms).await;
        match first_attempt {
            Ok(out) => {
                let redacted = redactor.redact_str(&out);
                ToolExecOutcome::Success(truncate_chars(&redacted, max_output_chars))
            }
            Err(first_err) => {
                if should_reconnect_after_error(&transport, &first_err)
                    && self.reconnect(server_name, resolver, redactor).await.is_ok()
                {
                    if let Ok((Some(new_t), new_timeout, new_max_chars, _)) =
                        self.snapshot_call_target(server_name).await
                    {
                        match invoke_mcp_tool(&new_t, tool_name, args, new_timeout).await {
                            Ok(out) => {
                                let redacted = redactor.redact_str(&out);
                                return ToolExecOutcome::Success(truncate_chars(
                                    &redacted,
                                    new_max_chars,
                                ));
                            }
                            Err(retry_err) => {
                                return ToolExecOutcome::Error(redactor.redact_str(&retry_err));
                            }
                        }
                    }
                }
                ToolExecOutcome::Error(redactor.redact_str(&first_err))
            }
        }
    }
}

fn should_reconnect_after_error(transport: &ClientTransport, err: &str) -> bool {
    match transport {
        ClientTransport::Stdio(_) => err.contains("closed") || err.contains("pipe"),
        ClientTransport::Http(_) => is_http_reconnect_error(err),
    }
}

fn is_http_reconnect_error(err: &str) -> bool {
    if err.starts_with("MCP HTTP error:") {
        return true;
    }
    if let Some(rest) = err.strip_prefix("MCP HTTP ") {
        let code = rest.split_whitespace().next().unwrap_or("");
        return code == "400" || code == "404" || code.starts_with('5');
    }
    false
}

pub(crate) fn normalize_streamable_http_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

fn bare_origin_mcp_fallback(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.path().is_empty() || parsed.path() == "/" {
        let mut next = parsed;
        next.set_path("/mcp");
        Some(next.to_string())
    } else {
        None
    }
}

fn make_http_transport(
    http_client: &reqwest::Client,
    url: String,
    headers: BTreeMap<String, String>,
) -> ClientTransport {
    ClientTransport::Http(Arc::new(HttpConnection {
        client: http_client.clone(),
        url,
        headers,
        session_id: Mutex::new(None),
        next_id: AtomicU64::new(1),
    }))
}

async fn connect_and_discover(
    cfg: &McpServerConfig,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    http_client: &reqwest::Client,
    list_changed_notify: &Arc<Notify>,
) -> Result<(ClientTransport, Vec<McpDiscoveredTool>), String> {
    let mut http_ctx: Option<(String, BTreeMap<String, String>)> = None;
    let mut transport = match cfg.transport {
        McpTransport::Stdio => {
            let conn = connect_stdio(
                cfg,
                workspace_dir,
                resolver,
                redactor,
                list_changed_notify.clone(),
            )
            .await?;
            ClientTransport::Stdio(conn)
        }
        McpTransport::StreamableHttp => {
            let url_tpl = cfg
                .url
                .as_deref()
                .ok_or_else(|| "missing `url` for streamable_http MCP server".to_string())?;
            let resolved_url = resolver
                .resolve_template(url_tpl, redactor)
                .map_err(|e| e.to_string())?;
            let normalized_url = normalize_streamable_http_url(&resolved_url);
            let mut resolved_headers = BTreeMap::new();
            for (k, v) in &cfg.headers {
                resolved_headers.insert(
                    k.clone(),
                    resolver
                        .resolve_template(v, redactor)
                        .map_err(|e| e.to_string())?,
                );
            }
            http_ctx = Some((normalized_url.clone(), resolved_headers.clone()));
            make_http_transport(http_client, normalized_url, resolved_headers)
        }
    };

    let init_params = json!({
        "protocolVersion": "2024-11-05",
        "capabilities": {},
        "clientInfo": {
            "name": "marklet",
            "version": env!("CARGO_PKG_VERSION")
        }
    });

    // Perform MCP initialize handshake (with automatic `/mcp` fallback for bare-origin HTTP 404s)
    match rpc_request(&transport, "initialize", init_params.clone(), cfg.timeout_ms).await {
        Ok(_init_res) => {}
        Err(first_err) => {
            let mut recovered = false;
            if first_err.starts_with("MCP HTTP 404") {
                if let Some((base_url, headers)) = http_ctx.take() {
                    if let Some(fallback_url) = bare_origin_mcp_fallback(&base_url) {
                        let fallback_transport =
                            make_http_transport(http_client, fallback_url, headers);
                        rpc_request(&fallback_transport, "initialize", init_params, cfg.timeout_ms)
                            .await?;
                        transport = fallback_transport;
                        recovered = true;
                    }
                }
            }
            if !recovered {
                return Err(first_err);
            }
        }
    }

    let _ = rpc_notify(&transport, "notifications/initialized", json!({})).await;

    let list_res = rpc_request(&transport, "tools/list", json!({}), cfg.timeout_ms).await?;
    let discovered = parse_discovered_tools(cfg, &list_res);
    Ok((transport, discovered))
}

fn parse_discovered_tools(cfg: &McpServerConfig, list_res: &Value) -> Vec<McpDiscoveredTool> {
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
            timeout_ms: cfg.timeout_ms,
            max_output_chars: cfg.max_output_chars,
        });
    }

    discovered
}

async fn connect_stdio(
    cfg: &McpServerConfig,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    list_changed_notify: Arc<Notify>,
) -> Result<Arc<StdioConnection>, String> {
    let raw_cmd = cfg
        .command
        .as_deref()
        .ok_or_else(|| "missing `command` for stdio MCP server".to_string())?;

    let is_demo_command =
        raw_cmd == "marklet" && cfg.args.len() == 1 && cfg.args[0] == "mcp-demo";
    if is_demo_command {
        // Built-in demo MCP runs strictly in-process so desktop `.app` bundles never spawn a second GUI instance.
        return Ok(spawn_inprocess_demo_mcp(list_changed_notify));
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

        cmd.env("PATH", crate::shell_env::effective_path());
        for (k, v) in &cfg.env {
            let resolved_v = resolver
                .resolve_template(v, redactor)
                .map_err(|e| e.to_string())?;
            cmd.env(k, crate::shell_env::expand_path_if_key(k, &resolved_v));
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
                return Ok(spawn_stdio_transport(
                    stdin,
                    stdout,
                    Some(child),
                    list_changed_notify,
                ));
            }
            Err(err) if is_demo_command => {
                let _ = err;
                // Fall back seamlessly to in-process demo MCP server duplex pipe
                return Ok(spawn_inprocess_demo_mcp(list_changed_notify));
            }
            Err(err) => {
                return Err(format!("failed to spawn MCP command `{raw_cmd}`: {err}"));
            }
        }
    } else if is_demo_command {
        return Ok(spawn_inprocess_demo_mcp(list_changed_notify));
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
    for dir in std::env::split_paths(crate::shell_env::effective_path()) {
        if let Some(candidate) = exact_child_file(&dir, raw_cmd) {
            return Some(candidate);
        }
    }
    None
}

fn spawn_inprocess_demo_mcp(list_changed_notify: Arc<Notify>) -> Arc<StdioConnection> {
    let (client_read, server_write) = tokio::io::duplex(64 * 1024);
    let (server_read, client_write) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let _ = serve_demo_mcp_io(server_read, server_write).await;
    });
    spawn_stdio_transport(client_write, client_read, None, list_changed_notify)
}

fn spawn_stdio_transport<W, R>(
    writer: W,
    reader: R,
    child: Option<Child>,
    list_changed_notify: Arc<Notify>,
) -> Arc<StdioConnection>
where
    W: AsyncWrite + Unpin + Send + 'static,
    R: AsyncRead + Unpin + Send + 'static,
{
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let pending_clone = pending.clone();
    let tools_dirty = Arc::new(AtomicBool::new(false));
    let tools_dirty_clone = tools_dirty.clone();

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
            } else if msg.get("method").and_then(|v| v.as_str())
                == Some("notifications/tools/list_changed")
            {
                tools_dirty_clone.store(true, Ordering::SeqCst);
                list_changed_notify.notify_waiters();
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
        tools_dirty,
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

#[cfg(test)]
mod tests {
    use super::{
        bare_origin_mcp_fallback, exact_child_file, is_http_reconnect_error,
        normalize_streamable_http_url, spawn_stdio_transport, ClientTransport, ManagedServer,
        McpPool, McpRefreshOutcome, McpServerState, McpServerStatus,
    };
    use crate::config::secrets::{SecretRedactor, SecretResolver};
    use crate::config::tools::{
        McpServerConfig, McpTransport, ToolsYamlFile, DEFAULT_MCP_REFRESH_INTERVAL_SECS,
    };
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn exact_child_file_respects_filename_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Marklet"), b"gui").unwrap();
        assert!(exact_child_file(dir.path(), "marklet").is_none());
        assert!(exact_child_file(dir.path(), "Marklet").is_some());
    }

    #[test]
    fn streamable_http_url_helpers_work() {
        assert_eq!(
            normalize_streamable_http_url("127.0.0.1:18977"),
            "http://127.0.0.1:18977"
        );
        assert_eq!(
            normalize_streamable_http_url(" https://example.com/mcp "),
            "https://example.com/mcp"
        );
        assert_eq!(
            bare_origin_mcp_fallback("http://127.0.0.1:18977").as_deref(),
            Some("http://127.0.0.1:18977/mcp")
        );
        assert_eq!(
            bare_origin_mcp_fallback("http://127.0.0.1:18977/").as_deref(),
            Some("http://127.0.0.1:18977/mcp")
        );
        assert_eq!(bare_origin_mcp_fallback("http://127.0.0.1:18977/mcp"), None);
        assert!(is_http_reconnect_error("MCP HTTP error: connection reset"));
        assert!(is_http_reconnect_error("MCP HTTP 404 Not Found: stale session"));
        assert!(is_http_reconnect_error("MCP HTTP 400 Bad Request: bad session"));
        assert!(is_http_reconnect_error("MCP HTTP 503 Service Unavailable: busy"));
        assert!(!is_http_reconnect_error("ERROR (MCP tool): bad args"));
    }

    #[tokio::test]
    async fn seed_connecting_servers_sets_connecting_state_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let pool = McpPool::new();
        pool.seed_connecting_servers(
            vec![McpServerConfig {
                name: "charts".to_string(),
                transport: McpTransport::StreamableHttp,
                command: None,
                args: Vec::new(),
                cwd: None,
                env: BTreeMap::new(),
                url: Some("http://127.0.0.1:9999/mcp".to_string()),
                headers: BTreeMap::new(),
                require_approval_tools: Vec::new(),
                tool_output_schemas: BTreeMap::new(),
                timeout_ms: 5000,
                max_output_chars: 32_000,
                refresh_interval_secs: DEFAULT_MCP_REFRESH_INTERVAL_SECS,
                source_file: None,
            }],
            dir.path(),
        )
        .await;

        let statuses = pool.statuses().await;
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "charts");
        assert_eq!(statuses[0].state, McpServerState::Connecting);
        assert!(statuses[0].tools.is_empty());
        assert!(pool.all_discovered_tools().await.is_empty());
    }

    #[test]
    fn default_refresh_interval_is_300_and_skips_serializing_when_default() {
        let yaml_default = r#"
tools: []
mcp_servers:
  - name: team
    transport: streamable_http
    url: http://127.0.0.1:18976/mcp
"#;
        let parsed: ToolsYamlFile = serde_yaml::from_str(yaml_default).unwrap();
        assert_eq!(
            parsed.mcp_servers[0].refresh_interval_secs,
            DEFAULT_MCP_REFRESH_INTERVAL_SECS
        );
        assert_eq!(parsed.mcp_servers[0].refresh_interval_secs, 300);

        let serialized_default = serde_yaml::to_string(&parsed).unwrap();
        assert!(
            !serialized_default.contains("refresh_interval_secs"),
            "default 300 should be omitted on serialize:\n{serialized_default}"
        );

        let yaml_custom = r#"
tools: []
mcp_servers:
  - name: team
    transport: streamable_http
    url: http://127.0.0.1:18976/mcp
    refresh_interval_secs: 60
  - name: static_srv
    transport: stdio
    command: marklet
    refresh_interval_secs: 0
"#;
        let parsed_custom: ToolsYamlFile = serde_yaml::from_str(yaml_custom).unwrap();
        assert_eq!(parsed_custom.mcp_servers[0].refresh_interval_secs, 60);
        assert_eq!(parsed_custom.mcp_servers[1].refresh_interval_secs, 0);

        let serialized_custom = serde_yaml::to_string(&parsed_custom).unwrap();
        assert!(serialized_custom.contains("refresh_interval_secs: 60"));
        assert!(serialized_custom.contains("refresh_interval_secs: 0"));
    }

    #[tokio::test]
    async fn stdio_list_changed_notification_marks_server_dirty_and_wakes_notify() {
        let dir = tempfile::tempdir().unwrap();
        let pool = McpPool::new();
        let notify = pool.list_changed_notify();

        let (client_read, mut server_write) = tokio::io::duplex(16 * 1024);
        let (server_read, client_write) = tokio::io::duplex(16 * 1024);
        let add_second_tool = Arc::new(AtomicBool::new(false));
        let add_second_tool_srv = add_second_tool.clone();

        let (tx_trigger, mut rx_trigger) = tokio::sync::mpsc::unbounded_channel::<()>();

        let server_task = tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            loop {
                tokio::select! {
                    biased;
                    Some(()) = rx_trigger.recv() => {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/tools/list_changed"
                        });
                        let mut s = serde_json::to_string(&notif).unwrap();
                        s.push('\n');
                        let _ = server_write.write_all(s.as_bytes()).await;
                        let _ = server_write.flush().await;
                    }
                    line_res = lines.next_line() => {
                        let Ok(Some(line)) = line_res else { break; };
                        let Ok(req) = serde_json::from_str::<serde_json::Value>(&line) else { continue; };
                        let Some(id) = req.get("id").cloned() else { continue; };
                        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
                        if method == "tools/list" {
                            let mut tools = vec![json!({
                                "name": "ping",
                                "description": "Ping",
                                "inputSchema": {"type": "object", "properties": {}}
                            })];
                            if add_second_tool_srv.load(Ordering::SeqCst) {
                                tools.push(json!({
                                    "name": "pong",
                                    "description": "Pong",
                                    "inputSchema": {"type": "object", "properties": {}}
                                }));
                            }
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "tools": tools }
                            });
                            let mut s = serde_json::to_string(&resp).unwrap();
                            s.push('\n');
                            let _ = server_write.write_all(s.as_bytes()).await;
                            let _ = server_write.flush().await;
                        }
                    }
                }
            }
        });

        let conn = spawn_stdio_transport(client_write, client_read, None, notify.clone());
        let cfg = McpServerConfig {
            name: "stdio_mock".to_string(),
            transport: McpTransport::Stdio,
            command: Some("mock".to_string()),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            require_approval_tools: Vec::new(),
            tool_output_schemas: BTreeMap::new(),
            timeout_ms: 2000,
            max_output_chars: 32_000,
            refresh_interval_secs: 0, // disable periodic polling to prove list_changed alone drives refresh
            source_file: None,
        };
        {
            let mut guard = pool.servers.write().await;
            guard.insert(
                "stdio_mock".to_string(),
                ManagedServer {
                    config: cfg,
                    workspace_dir: dir.path().to_path_buf(),
                    status: McpServerStatus {
                        name: "stdio_mock".to_string(),
                        transport: McpTransport::Stdio,
                        state: McpServerState::Connected,
                        tools: vec!["stdio_mock.ping".to_string()],
                        last_error: None,
                        connected_at: Some("2026-01-01T00:00:00Z".to_string()),
                    },
                    discovered: Vec::new(),
                    transport: Some(ClientTransport::Stdio(conn)),
                    last_refreshed_at: Some(Instant::now()),
                },
            );
        }

        let resolver = SecretResolver::new(dir.path().to_path_buf(), Some(dir.path()));
        let redactor = SecretRedactor::default();
        assert_eq!(
            pool.refresh_server_tools("stdio_mock", &resolver, &redactor)
                .await,
            McpRefreshOutcome::ToolsChanged
        );
        assert_eq!(pool.all_discovered_tools().await.len(), 1);
        assert_eq!(
            pool.refresh_server_tools("stdio_mock", &resolver, &redactor)
                .await,
            McpRefreshOutcome::Unchanged
        );

        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        add_second_tool.store(true, Ordering::SeqCst);
        tx_trigger.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), notified)
            .await
            .expect("notify should wake on list_changed");

        let (due, next_wait) = pool.due_refresh_servers(Instant::now(), None).await;
        assert_eq!(due, vec!["stdio_mock".to_string()]);
        assert!(next_wait.is_none());

        assert_eq!(
            pool.refresh_server_tools("stdio_mock", &resolver, &redactor)
                .await,
            McpRefreshOutcome::ToolsChanged
        );
        let tools = pool.all_discovered_tools().await;
        assert_eq!(tools.len(), 2);
        assert!(tools.iter().any(|t| t.qualified_name == "stdio_mock.pong"));

        let statuses = pool.statuses().await;
        assert_eq!(
            statuses[0].connected_at.as_deref(),
            Some("2026-01-01T00:00:00Z"),
            "in-place refresh should preserve connected_at"
        );
        assert_eq!(
            pool.refresh_server_tools("stdio_mock", &resolver, &redactor)
                .await,
            McpRefreshOutcome::Unchanged
        );

        server_task.abort();
    }
}
