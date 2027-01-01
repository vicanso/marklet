use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::ToolConfig;

use super::bash::{
    drain_pipe_readers, truncate_chars, PipeReaderTask, ToolExecOutcome, PIPE_DRAIN_TIMEOUT,
};
use super::ts::{
    detect_ts_host_runtime, find_in_effective_path, format_output_value, load_ts_source,
    resolve_tool_env, resolve_ts_host_runtime, TsExecContext, TsExecResult,
};
use super::ts_conn::{
    handle_conn_call, handle_conn_resolve, handle_kv_delete, handle_kv_get, handle_kv_set,
    handle_widget_get, handle_widget_list, handle_widget_remove, handle_widget_upsert,
    SandboxBridgeDeps,
};

const RESULT_MARKER: &str = "__MARKLET_TS_RESULT__:";
const SAFE_HOST_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TEMP",
    "TMP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "SYSTEMROOT",
    "CODES_ROOT",
];

struct TempRunDir {
    path: PathBuf,
}

impl TempRunDir {
    fn create() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("marklet_ts_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create ts temp dir `{}`: {e}", dir.display()))?;
        Ok(Self { path: dir })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempRunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn send_sigterm(pid: u32) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

const MAX_BRIDGE_HEADER_BYTES: usize = 16 * 1024;
const MAX_BRIDGE_BODY_BYTES: usize = 32 * 1024 * 1024;

struct BridgeServerGuard(CancellationToken);

impl Drop for BridgeServerGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn write_http_response(stream: &mut TcpStream, status: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body.as_bytes()).await;
    }
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

async fn handle_bridge_connection(
    mut stream: TcpStream,
    deps: Arc<SandboxBridgeDeps>,
    expected_token: Arc<str>,
) {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > MAX_BRIDGE_HEADER_BYTES {
                    write_http_response(
                        &mut stream,
                        "431 Request Header Fields Too Large",
                        r#"{"ok":false,"error":"bridge headers too large"}"#,
                    )
                    .await;
                    return;
                }
            }
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut auth_ok = false;
    let mut content_len: usize = 0;
    for line in head.lines().skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.eq_ignore_ascii_case("authorization") {
            let trimmed = v.trim();
            if let Some(tok) = trimmed.strip_prefix("Bearer ").map(str::trim) {
                auth_ok = tok == expected_token.as_ref();
            }
        } else if k.eq_ignore_ascii_case("content-length") {
            match v.trim().parse::<usize>() {
                Ok(n) if n <= MAX_BRIDGE_BODY_BYTES => content_len = n,
                _ => {
                    write_http_response(
                        &mut stream,
                        "413 Payload Too Large",
                        r#"{"ok":false,"error":"bridge payload too large"}"#,
                    )
                    .await;
                    return;
                }
            }
        }
    }

    if !auth_ok {
        write_http_response(
            &mut stream,
            "401 Unauthorized",
            r#"{"ok":false,"error":"unauthorized host bridge call"}"#,
        )
        .await;
        return;
    }

    while buf.len() < header_end + content_len {
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }

    let body_slice = &buf[header_end..header_end + content_len];
    let req: Value = match serde_json::from_slice(body_slice) {
        Ok(v) => v,
        Err(e) => {
            let msg = json!({ "ok": false, "error": format!("invalid bridge JSON: {e}") }).to_string();
            write_http_response(&mut stream, "400 Bad Request", &msg).await;
            return;
        }
    };

    let resp_json = match tokio::task::spawn_blocking(move || {
        let op = req.get("op").and_then(|v| v.as_str()).unwrap_or("");
        match op {
            "conn_resolve" => {
                let name = req.get("name").and_then(|v| v.as_str()).unwrap_or("");
                handle_conn_resolve(&deps, name)
            }
            "conn_call" => {
                let name = req.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let conn_op = req.get("connOp").and_then(|v| v.as_str()).unwrap_or("");
                let req_json = req.get("reqJson").and_then(|v| v.as_str()).unwrap_or("{}");
                handle_conn_call(&deps, name, conn_op, req_json)
            }
            "kv_get" => {
                let key = req.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let scope = req.get("scope").and_then(|v| v.as_str()).unwrap_or("");
                handle_kv_get(&deps, key, scope)
            }
            "kv_set" => {
                let key = req.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let value_json = req
                    .get("valueJson")
                    .and_then(|v| v.as_str())
                    .unwrap_or("null");
                let opts_json = req
                    .get("optsJson")
                    .and_then(|v| v.as_str())
                    .unwrap_or("{}");
                handle_kv_set(&deps, key, value_json, opts_json)
            }
            "kv_delete" => {
                let key = req.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let scope = req.get("scope").and_then(|v| v.as_str()).unwrap_or("");
                handle_kv_delete(&deps, key, scope)
            }
            "widget_upsert" => {
                let id = req.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let spec_json = req
                    .get("specJson")
                    .and_then(|v| v.as_str())
                    .unwrap_or("{}");
                handle_widget_upsert(&deps, id, spec_json)
            }
            "widget_get" => {
                let id = req.get("id").and_then(|v| v.as_str()).unwrap_or("");
                handle_widget_get(&deps, id)
            }
            "widget_list" => handle_widget_list(&deps),
            "widget_remove" => {
                let id = req.get("id").and_then(|v| v.as_str()).unwrap_or("");
                handle_widget_remove(&deps, id)
            }
            other => json!({ "ok": false, "error": format!("unknown bridge op `{other}`") }).to_string(),
        }
    })
    .await
    {
        Ok(s) => s,
        Err(e) => json!({ "ok": false, "error": format!("bridge worker panicked: {e}") }).to_string(),
    };

    write_http_response(&mut stream, "200 OK", &resp_json).await;
}

async fn start_host_bridge_server(
    deps: Arc<SandboxBridgeDeps>,
) -> Result<(u16, String, BridgeServerGuard), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("failed to bind ts host bridge listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to inspect ts host bridge port: {e}"))?
        .port();
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let token_arc: Arc<str> = Arc::from(token.as_str());
    let shutdown = CancellationToken::new();
    let shutdown_task = shutdown.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_task.cancelled() => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let deps_c = deps.clone();
                            let tok_c = token_arc.clone();
                            tokio::spawn(async move {
                                handle_bridge_connection(stream, deps_c, tok_c).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });
    Ok((port, token, BridgeServerGuard(shutdown)))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_ts_host_detailed(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    host_runtime_override: Option<&str>,
    exec_ctx: TsExecContext,
    run_ctx_val: Value,
) -> TsExecResult {
    let t0 = std::time::Instant::now();
    let collector = exec_ctx.collector.clone();
    let finish = |outcome: ToolExecOutcome, logs: Vec<String>| TsExecResult {
        outcome,
        logs,
        connection_calls: collector.connection_calls_snapshot(),
        duration_ms: t0.elapsed().as_millis() as u64,
    };

    for bin in &config.requires_bins {
        let trimmed = bin.trim();
        if !trimmed.is_empty() && find_in_effective_path(trimmed).is_none() {
            return finish(
                ToolExecOutcome::Error(format!(
                    "missing_required_binary: tool `{}` requires CLI binary `{trimmed}` in PATH",
                    config.name
                )),
                Vec::new(),
            );
        }
    }

    let cancel_token = exec_ctx.cancel_token;
    let stream_sink = exec_ctx.stream_sink;

    let runtime = if host_runtime_override.is_some() {
        resolve_ts_host_runtime(host_runtime_override)
    } else {
        detect_ts_host_runtime()
    };
    let runtime = match runtime {
        Ok(rt) => rt,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    let tmp_dir = match TempRunDir::create() {
        Ok(d) => d,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    let entry_path = if let Some(code) = config.code.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = tmp_dir.path().join("entry.ts");
        if let Err(e) = std::fs::write(&p, code) {
            return finish(
                ToolExecOutcome::Error(format!("failed to write inline ts entry: {e}")),
                Vec::new(),
            );
        }
        p
    } else {
        let (_, path) = match load_ts_source(config, workspace_dir) {
            Ok(v) => v,
            Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
        };
        path
    };

    let boot_path = tmp_dir.path().join("boot.mjs");
    if let Err(e) = std::fs::write(&boot_path, HOST_BOOTSTRAP_MJS) {
        return finish(
            ToolExecOutcome::Error(format!("failed to write ts bootstrapper: {e}")),
            Vec::new(),
        );
    }

    let resolved_env = match resolve_tool_env(&config.env, resolver, redactor) {
        Ok(env) => env,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    crate::ensure_tls_provider();
    let bridge_deps = Arc::new(SandboxBridgeDeps {
        tool_name: config.name.clone(),
        tool_require_approval: config.require_approval,
        declared_connections: config.connections.iter().cloned().collect::<HashSet<_>>(),
        force_read_only: false,
        connections: exec_ctx.connections,
        workspace_dir: workspace_dir.to_path_buf(),
        workspace_id: exec_ctx.workspace_id,
        workspace_config: exec_ctx.workspace_config,
        marklet_home: exec_ctx
            .marklet_home
            .unwrap_or_else(crate::store::starter::default_marklet_home),
        models: exec_ctx.models,
        http_client: super::ts_http::shared_http_client(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: exec_ctx.store,
        sandbox: exec_ctx.sandbox,
        collector: collector.clone(),
        widget_change_hook: exec_ctx.widget_change_hook,
        rt_handle: tokio::runtime::Handle::current(),
    });
    let mut conn_kinds_map = Map::new();
    for conn_name in &config.connections {
        if let Some(conn) = bridge_deps.connections.get(conn_name) {
            conn_kinds_map.insert(
                conn_name.clone(),
                Value::String(conn.kind.as_str().to_string()),
            );
        }
    }
    let (bridge_port, bridge_token, _bridge_guard) = match start_host_bridge_server(bridge_deps).await {
        Ok(v) => v,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    let cwd = match &config.cwd {
        Some(c) if !c.trim().is_empty() => {
            let p = Path::new(c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            }
        }
        _ => workspace_dir.to_path_buf(),
    };

    let mut cmd = Command::new(&runtime.bin);
    cmd.arg(&boot_path)
        .arg(&entry_path)
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear();

    for key in SAFE_HOST_ENV_KEYS {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("PATH", crate::shell_env::effective_path());
    for (k, v) in &resolved_env {
        cmd.env(k, crate::shell_env::expand_path_if_key(k, v));
    }

    let payload = json!({
        "input": args,
        "bridge": {
            "url": format!("http://127.0.0.1:{bridge_port}/bridge"),
            "token": bridge_token,
            "declared": config.connections,
            "kinds": Value::Object(conn_kinds_map),
        },
        "ctx": {
            "toolName": config.name,
            "runtime": "host",
            "hostKind": runtime.kind,
            "workspaceDir": workspace_dir.display().to_string(),
            "env": resolved_env,
            "run": run_ctx_val,
        }
    });
    let payload_bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return finish(
                ToolExecOutcome::Error(format!(
                    "failed to spawn `{}` ({}): {e}",
                    runtime.kind,
                    runtime.bin.display()
                )),
                Vec::new(),
            );
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(&payload_bytes).await {
            return finish(
                ToolExecOutcome::Error(format!("failed to write input to ts host: {e}")),
                Vec::new(),
            );
        }
        drop(stdin);
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = PipeReaderTask::spawn(
        stdout_pipe,
        Some(redactor.clone()),
        stream_sink.clone(),
        Some(RESULT_MARKER),
    );
    let stderr_task = PipeReaderTask::spawn(stderr_pipe, Some(redactor.clone()), stream_sink, None);

    let timeout_dur = Duration::from_millis(config.timeout_ms.max(100));
    let timeout_sleep = tokio::time::sleep(timeout_dur);
    tokio::pin!(timeout_sleep);

    let cancel_fut = async {
        match &cancel_token {
            Some(tok) => tok.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(cancel_fut);

    enum WaitReason {
        Exited(Result<std::process::ExitStatus, std::io::Error>),
        TimedOut,
        Cancelled,
    }

    let wait_reason = tokio::select! {
        res = child.wait() => WaitReason::Exited(res),
        _ = &mut timeout_sleep => WaitReason::TimedOut,
        _ = &mut cancel_fut => WaitReason::Cancelled,
    };

    enum WaitOutcome {
        Exited(Result<std::process::ExitStatus, std::io::Error>),
        TimedOutGraceful(Result<std::process::ExitStatus, std::io::Error>),
        TimedOutHard,
        CancelledGraceful(Result<std::process::ExitStatus, std::io::Error>),
        CancelledHard,
    }

    let wait_outcome = match wait_reason {
        WaitReason::Exited(res) => WaitOutcome::Exited(res),
        WaitReason::TimedOut => {
            if let Some(pid) = child.id() {
                send_sigterm(pid);
            }
            match tokio::time::timeout(Duration::from_millis(200), child.wait()).await {
                Ok(res) => WaitOutcome::TimedOutGraceful(res),
                Err(_) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    WaitOutcome::TimedOutHard
                }
            }
        }
        WaitReason::Cancelled => {
            if let Some(pid) = child.id() {
                send_sigterm(pid);
            }
            match tokio::time::timeout(Duration::from_millis(200), child.wait()).await {
                Ok(res) => WaitOutcome::CancelledGraceful(res),
                Err(_) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    WaitOutcome::CancelledHard
                }
            }
        }
    };

    let (stdout_bytes, stderr_bytes) =
        drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
    let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
    let logs: Vec<String> = stderr
        .lines()
        .map(|l| redactor.redact_str(l))
        .filter(|l| !l.is_empty())
        .collect();

    if matches!(wait_outcome, WaitOutcome::TimedOutHard) {
        return finish(
            ToolExecOutcome::Error(format!(
                "ts host tool `{}` timed out after {}ms",
                config.name, config.timeout_ms
            )),
            logs,
        );
    }

    if matches!(wait_outcome, WaitOutcome::CancelledHard) {
        return finish(
            ToolExecOutcome::Error(format!("ts host tool `{}` was cancelled", config.name)),
            logs,
        );
    }

    let (status_res, was_timed_out, was_cancelled) = match wait_outcome {
        WaitOutcome::Exited(res) => (res, false, false),
        WaitOutcome::TimedOutGraceful(res) => (res, true, false),
        WaitOutcome::CancelledGraceful(res) => (res, false, true),
        WaitOutcome::TimedOutHard | WaitOutcome::CancelledHard => unreachable!(),
    };

    if let Err(e) = &status_res {
        return finish(
            ToolExecOutcome::Error(format!("ts host tool `{}` failed: {e}", config.name)),
            logs,
        );
    }

    if let Some(marker_pos) = stdout.rfind(RESULT_MARKER) {
        let after = &stdout[marker_pos + RESULT_MARKER.len()..];
        let json_part = after.lines().next().unwrap_or(after).trim();
        if let Ok(envelope) = serde_json::from_str::<Value>(json_part) {
            if envelope.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                let rendered = format_output_value(envelope.get("value").unwrap_or(&Value::Null));
                let redacted = redactor.redact_str(&rendered);
                return finish(
                    ToolExecOutcome::Success(truncate_chars(&redacted, config.max_output_chars)),
                    logs,
                );
            }
            let err_msg = envelope
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown ts host error");
            return finish(ToolExecOutcome::Error(redactor.redact_str(err_msg)), logs);
        }
    }

    if was_timed_out {
        return finish(
            ToolExecOutcome::Error(format!(
                "ts host tool `{}` timed out after {}ms",
                config.name, config.timeout_ms
            )),
            logs,
        );
    }
    if was_cancelled {
        return finish(
            ToolExecOutcome::Error(format!("ts host tool `{}` was cancelled", config.name)),
            logs,
        );
    }

    let detail = if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else if !stdout.trim().is_empty() {
        stdout.trim().to_string()
    } else if let Ok(status) = status_res {
        format!("exited with status {status}")
    } else {
        "ts host tool exited without output".to_string()
    };
    finish(ToolExecOutcome::Error(redactor.redact_str(&detail)), logs)
}

const HOST_BOOTSTRAP_MJS: &str = r#"import { createHash } from "node:crypto";
import http from "node:http";
import { pathToFileURL } from "node:url";

const RESULT_MARKER = "__MARKLET_TS_RESULT__:";

const toStderr = (...args) => {
  const line = args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" ");
  process.stderr.write(line + "\n");
};
console.log = toStderr;
console.info = toStderr;

const chunks = [];
for await (const chunk of process.stdin) {
  chunks.push(chunk);
}
const raw = Buffer.concat(chunks).toString("utf8").trim();
const payload = raw ? JSON.parse(raw) : { input: {}, ctx: {} };
const __bridge = payload.bridge ?? null;
delete payload.bridge;
const __bridgeUrl = __bridge && __bridge.url ? new URL(__bridge.url) : null;
const __bridgeToken = __bridge && __bridge.token ? String(__bridge.token) : "";
const __declaredSet = new Set(Array.isArray(__bridge?.declared) ? __bridge.declared : []);
const __connKinds = __bridge?.kinds && typeof __bridge.kinds === "object" ? __bridge.kinds : {};
const __toolName = String(payload.ctx?.toolName ?? "");

function callBridge(reqObj) {
  if (!__bridgeUrl) {
    return Promise.reject(new Error("host bridge is unavailable"));
  }
  const body = JSON.stringify(reqObj);
  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        hostname: __bridgeUrl.hostname,
        port: Number(__bridgeUrl.port),
        path: __bridgeUrl.pathname,
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(body),
          Authorization: `Bearer ${__bridgeToken}`,
          Connection: "close",
        },
      },
      (res) => {
        const respChunks = [];
        res.on("data", (c) => respChunks.push(c));
        res.on("end", () => {
          try {
            const text = Buffer.concat(respChunks).toString("utf8");
            const parsed = JSON.parse(text || "{}");
            if (!parsed || !parsed.ok) {
              reject(new Error((parsed && parsed.error) || "bridge call failed"));
              return;
            }
            resolve(parsed.data);
          } catch (err) {
            reject(err);
          }
        });
      },
    );
    req.on("error", reject);
    req.write(body);
    req.end();
  });
}

function makeConn(rawName) {
  const name = String(rawName ?? "");
  if (!__declaredSet.has(name)) {
    throw new Error(`connection_not_declared: connection \`${name}\` is not declared on tool \`${__toolName}\``);
  }
  if (!Object.prototype.hasOwnProperty.call(__connKinds, name)) {
    throw new Error(`unknown_connection: connection \`${name}\` does not exist`);
  }
  const kind = __connKinds[name];
  if (kind === "http") {
    return Object.freeze({
      async request(req) {
        return callBridge({ op: "conn_call", name, connOp: "request", reqJson: JSON.stringify(req || {}) });
      },
    });
  }
  if (kind === "sql") {
    return Object.freeze({
      async query(sql, params) {
        return callBridge({
          op: "conn_call",
          name,
          connOp: "query",
          reqJson: JSON.stringify({ sql: String(sql ?? ""), params: params ?? null }),
        });
      },
    });
  }
  if (kind === "files") {
    return Object.freeze({
      async list(glob) {
        return callBridge({ op: "conn_call", name, connOp: "list", reqJson: JSON.stringify({ glob: glob ?? null }) });
      },
      async read(path, opts) {
        const o = opts && typeof opts === "object" ? opts : {};
        return callBridge({
          op: "conn_call",
          name,
          connOp: "read",
          reqJson: JSON.stringify({
            path: String(path ?? ""),
            sheet: o.sheet ?? null,
            maxRows: o.maxRows ?? null,
            maxChars: o.maxChars ?? null,
          }),
        });
      },
      async write(path, content) {
        return callBridge({
          op: "conn_call",
          name,
          connOp: "write",
          reqJson: JSON.stringify({ path: String(path ?? ""), content }),
        });
      },
      async append(path, content, opts) {
        const o = opts && typeof opts === "object" ? opts : {};
        return callBridge({
          op: "conn_call",
          name,
          connOp: "append",
          reqJson: JSON.stringify({
            path: String(path ?? ""),
            content,
            ensureNewline: o.ensureNewline ?? true,
          }),
        });
      },
      async move(from, to, opts) {
        const o = opts && typeof opts === "object" ? opts : {};
        return callBridge({
          op: "conn_call",
          name,
          connOp: "move",
          reqJson: JSON.stringify({
            from: String(from ?? ""),
            to: String(to ?? ""),
            overwrite: o.overwrite ?? false,
          }),
        });
      },
      async delete(path) {
        return callBridge({
          op: "conn_call",
          name,
          connOp: "delete",
          reqJson: JSON.stringify({ path: String(path ?? "") }),
        });
      },
    });
  }
  if (kind === "knowledge") {
    return Object.freeze({
      async search(query, opts) {
        const o = opts && typeof opts === "object" ? opts : {};
        return callBridge({
          op: "conn_call",
          name,
          connOp: "search",
          reqJson: JSON.stringify({ query: String(query ?? ""), topK: o.topK ?? null, pathPrefix: o.pathPrefix ?? null }),
        });
      },
      async upsert(doc) {
        return callBridge({ op: "conn_call", name, connOp: "upsert", reqJson: JSON.stringify(doc ?? {}) });
      },
      async delete(docId) {
        return callBridge({
          op: "conn_call",
          name,
          connOp: "delete",
          reqJson: JSON.stringify({ docId: String(docId ?? "") }),
        });
      },
    });
  }
  throw new Error("Unsupported connection kind: " + kind);
}

const __kv = Object.freeze({
  async get(key, opts) {
    const scope = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
    return callBridge({ op: "kv_get", key: String(key ?? ""), scope });
  },
  async set(key, value, opts) {
    if (!opts || typeof opts !== "object" || typeof opts.ttl !== "string" || !opts.ttl.trim()) {
      throw new Error("kv_ttl_required: ctx.kv.set requires { ttl } duration string");
    }
    const serialized = JSON.stringify(value) ?? "null";
    const optsJson = JSON.stringify({
      ttl: opts.ttl,
      scope: opts.scope !== undefined ? String(opts.scope) : "tool",
      nx: Boolean(opts.nx),
      memoryOnly: Boolean(opts.memoryOnly),
    });
    return Boolean(await callBridge({ op: "kv_set", key: String(key ?? ""), valueJson: serialized, optsJson }));
  },
  async delete(key, opts) {
    const scope = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
    await callBridge({ op: "kv_delete", key: String(key ?? ""), scope });
  },
});

const __widgets = Object.freeze({
  async upsert(id, spec) {
    if (!spec || typeof spec !== "object" || Array.isArray(spec)) {
      throw new Error("widget_invalid_spec: ctx.widgets.upsert(id, spec) requires a spec object");
    }
    return callBridge({ op: "widget_upsert", id: String(id ?? ""), specJson: JSON.stringify(spec) });
  },
  async get(id) {
    return callBridge({ op: "widget_get", id: String(id ?? "") });
  },
  async list() {
    return callBridge({ op: "widget_list" });
  },
  async remove(id) {
    return Boolean(await callBridge({ op: "widget_remove", id: String(id ?? "") }));
  },
});

const ac = new AbortController();
process.on("SIGTERM", () => {
  const err = new Error("The operation was aborted");
  err.name = "AbortError";
  ac.abort(err);
});

const entryPath = process.argv[2];
try {
  const mod = await import(pathToFileURL(entryPath).href);
  if (typeof mod?.default !== "function") {
    throw new Error("TypeScript tool must export a default function: export default async function (input, ctx)");
  }
  const rawRun = payload.ctx?.run ?? {};
  if (rawRun.conversation && typeof rawRun.conversation === "object") {
    if (Array.isArray(rawRun.conversation.turns)) {
      for (const t of rawRun.conversation.turns) {
        if (t && typeof t === "object") Object.freeze(t);
      }
      Object.freeze(rawRun.conversation.turns);
    }
    if (rawRun.conversation.last && typeof rawRun.conversation.last === "object") {
      Object.freeze(rawRun.conversation.last);
    }
    Object.freeze(rawRun.conversation);
  }
  const runInfo = Object.freeze({ ...rawRun });
  const ctx = Object.freeze({
    toolName: __toolName,
    runtime: "host",
    hostKind: payload.ctx?.hostKind ?? "node",
    workspaceDir: payload.ctx?.workspaceDir ?? process.cwd(),
    env: Object.freeze({ ...(payload.ctx?.env ?? {}) }),
    run: runInfo,
    signal: ac.signal,
    conn(name) {
      return makeConn(name);
    },
    kv: __kv,
    widgets: __widgets,
    fetch: (...args) => globalThis.fetch(...args),
    hash(algo, text) {
      const kind = String(algo || "").toLowerCase();
      if (kind !== "sha1" && kind !== "sha256") {
        throw new Error(`ctx.hash supports 'sha1' or 'sha256', got: ${kind}`);
      }
      return createHash(kind).update(String(text ?? "")).digest("hex");
    },
    log: toStderr,
  });
  const value = await mod.default(payload.input ?? {}, ctx);
  process.stdout.write(`${RESULT_MARKER}${JSON.stringify({ ok: true, value: value === undefined ? null : value })}\n`);
} catch (err) {
  const message = err && typeof err === "object" && "message" in err ? String(err.message) : String(err);
  process.stdout.write(`${RESULT_MARKER}${JSON.stringify({ ok: false, error: message })}\n`);
  process.exitCode = 1;
}
"#;
