//! Dual-layer TypeScript tool runtime (`runtime: sandbox | host`).
//!
//! - `sandbox`: Strips TypeScript types in-process and runs inside embedded QuickJS with allowlisted
//!   outbound HTTP (`fetch` / `ctx.fetch`), secret-redacted `ctx.env`, hard memory limit,
//!   timeout interrupt handler, and `ctx.hash` / `ctx.log` helpers.
//! - `host`: Spawns `bun` (preferred) or `node` (>= 22.6) over a temp ESM bootstrapper,
//!   passing schema-validated `input` + explicit `env:` secrets via stdin/env with redaction.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{ToolConfig, TsRuntime};

use super::bash::{truncate_chars, validate_tool_args, ToolExecOutcome};
use super::ts_http::{execute_sandbox_http_bridge_json, SANDBOX_FETCH_JS_PRELUDE};
use super::ts_strip::strip_typescript_for_sandbox;

const SANDBOX_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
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

#[derive(Debug, Clone)]
pub struct TsHostRuntime {
    pub kind: String,
    pub bin: PathBuf,
    pub version: String,
}

/// Resolve source code from inline `code` or workspace-relative `script`.
pub fn load_ts_source(config: &ToolConfig, workspace_dir: &Path) -> Result<(String, PathBuf), String> {
    if let Some(code) = config.code.as_deref() {
        let trimmed = code.trim();
        if !trimmed.is_empty() {
            return Ok((
                code.to_string(),
                workspace_dir.join(format!("{}.ts", config.name)),
            ));
        }
    }
    let script_rel = config
        .script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("ts tool `{}` requires either `script` or `code`", config.name))?;
    let p = Path::new(script_rel);
    let resolved = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace_dir.join(p)
    };
    let content = std::fs::read_to_string(&resolved).map_err(|e| {
        format!(
            "failed to read ts script `{}` for tool `{}`: {e}",
            resolved.display(),
            config.name
        )
    })?;
    Ok((content, resolved))
}

/// Verify sandbox TypeScript compiles cleanly in QuickJS without executing user logic.
pub fn check_sandbox_ts_syntax(source: &str, filename: &str) -> Result<(), String> {
    let js = strip_typescript_for_sandbox(source)?;
    let wrapped = build_sandbox_wrapper(&js, "null", "{}", "check");
    let rt = Runtime::new().map_err(|e| format!("failed to initialize QuickJS check VM: {e}"))?;
    let ctx = Context::full(&rt).map_err(|e| format!("failed to initialize QuickJS context: {e}"))?;
    ctx.with(|qctx| {
        qctx.compile(wrapped.as_str(), filename, true)
            .catch(&qctx)
            .map_err(|e| format!("TypeScript/QuickJS syntax error in `{filename}`: {e}"))
    })
}

/// Detect available external TypeScript runtime (`bun` preferred, then `node >= 22.6`).
pub fn detect_ts_host_runtime() -> Result<TsHostRuntime, String> {
    let env_override = std::env::var("MARKLET_TS_RUNTIME").ok();
    resolve_ts_host_runtime(env_override.as_deref())
}

/// Resolve an external TypeScript runtime using an optional explicit override (`"bun"`, `"node"`, or binary path).
pub fn resolve_ts_host_runtime(override_spec: Option<&str>) -> Result<TsHostRuntime, String> {
    if let Some(trimmed) = override_spec.map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_explicit_runtime(trimmed);
    }

    if let Some(bun_bin) = find_in_path("bun") {
        if let Some(rt) = probe_bun(&bun_bin) {
            return Ok(rt);
        }
    }
    if let Some(node_bin) = find_in_path("node") {
        if let Ok(rt) = probe_node(&node_bin) {
            return Ok(rt);
        }
    }

    Err(
        "No host TypeScript runtime found: install `bun` or Node.js >= 22.6 (or set MARKLET_TS_RUNTIME)."
            .to_string(),
    )
}

fn resolve_explicit_runtime(spec: &str) -> Result<TsHostRuntime, String> {
    let lower = spec.to_ascii_lowercase();
    if lower == "bun" {
        let bin = find_in_path("bun")
            .ok_or_else(|| "MARKLET_TS_RUNTIME=bun set, but `bun` was not found in PATH".to_string())?;
        return probe_bun(&bin)
            .ok_or_else(|| format!("failed to invoke `{}` --version", bin.display()));
    }
    if lower == "node" {
        let bin = find_in_path("node")
            .ok_or_else(|| "MARKLET_TS_RUNTIME=node set, but `node` was not found in PATH".to_string())?;
        return probe_node(&bin);
    }
    let bin = PathBuf::from(spec);
    if !bin.exists() {
        return Err(format!("MARKLET_TS_RUNTIME path does not exist: `{spec}`"));
    }
    if spec.to_ascii_lowercase().contains("node") {
        probe_node(&bin)
    } else if let Some(rt) = probe_bun(&bin) {
        Ok(rt)
    } else {
        Ok(TsHostRuntime {
            kind: "custom".to_string(),
            bin,
            version: "unknown".to_string(),
        })
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = crate::shell_env::effective_path();
    for dir in std::env::split_paths(path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn probe_bun(bin: &Path) -> Option<TsHostRuntime> {
    let out = std::process::Command::new(bin).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(TsHostRuntime {
        kind: "bun".to_string(),
        bin: bin.to_path_buf(),
        version: ver,
    })
}

fn probe_node(bin: &Path) -> Result<TsHostRuntime, String> {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to execute `{}` --version: {e}", bin.display()))?;
    if !out.status.success() {
        return Err(format!("`{}` --version exited with error", bin.display()));
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let ver_str = raw.strip_prefix('v').unwrap_or(&raw);
    let mut parts = ver_str.split('.').filter_map(|p| p.parse::<u64>().ok());
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    if (major, minor) < (22, 6) {
        return Err(format!(
            "Node.js {raw} does not support native TypeScript execution (requires >= v22.6.0)"
        ));
    }
    Ok(TsHostRuntime {
        kind: "node".to_string(),
        bin: bin.to_path_buf(),
        version: raw,
    })
}

/// Execute a `type: ts` tool under either `sandbox` or `host` runtime.
pub async fn execute_ts_tool(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    execute_ts_tool_with_policy(
        config,
        args,
        workspace_dir,
        resolver,
        redactor,
        &[],
        None,
    )
    .await
}

/// Execute a `type: ts` tool while optionally pinning the `host` runtime (`"bun"` or `"node"`).
pub async fn execute_ts_tool_with_runtime_override(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    host_runtime_override: Option<&str>,
) -> ToolExecOutcome {
    execute_ts_tool_with_policy(
        config,
        args,
        workspace_dir,
        resolver,
        redactor,
        &[],
        host_runtime_override,
    )
    .await
}

/// Execute a `type: ts` tool with workspace sandbox HTTP allowlist policy and optional host override.
pub async fn execute_ts_tool_with_policy(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    workspace_allowed_hosts: &[String],
    host_runtime_override: Option<&str>,
) -> ToolExecOutcome {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return ToolExecOutcome::ValidationError(err);
    }

    match config.runtime.unwrap_or_default() {
        TsRuntime::Sandbox => {
            execute_ts_sandbox(
                config,
                args,
                workspace_dir,
                resolver,
                redactor,
                workspace_allowed_hosts,
            )
            .await
        }
        TsRuntime::Host => {
            execute_ts_host(
                config,
                args,
                workspace_dir,
                resolver,
                redactor,
                host_runtime_override,
            )
            .await
        }
    }
}

fn resolve_tool_env(
    env_cfg: &BTreeMap<String, String>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<BTreeMap<String, String>, String> {
    let mut resolved = BTreeMap::new();
    for (k, v) in env_cfg {
        let val = resolver
            .resolve_template(v, redactor)
            .map_err(|e| e.to_string())?;
        resolved.insert(k.clone(), val);
    }
    Ok(resolved)
}

fn format_output_value(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(val).unwrap_or_else(|_| val.to_string()),
    }
}

async fn execute_ts_sandbox(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    workspace_allowed_hosts: &[String],
) -> ToolExecOutcome {
    let (source, resolved_path) = match load_ts_source(config, workspace_dir) {
        Ok(v) => v,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let stripped_js = match strip_typescript_for_sandbox(&source) {
        Ok(js) => js,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    let resolved_env = match resolve_tool_env(&config.env, resolver, redactor) {
        Ok(env) => env,
        Err(e) => return ToolExecOutcome::Error(redactor.redact_str(&e)),
    };
    let env_json = serde_json::to_string(&resolved_env).unwrap_or_else(|_| "{}".to_string());
    let input_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
    let tool_name = config.name.clone();
    let timeout_ms = config.timeout_ms.max(100);
    let max_output_chars = config.max_output_chars;
    let filename = resolved_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| format!("{}.ts", tool_name));
    let redactor_clone = redactor.clone();
    let ws_hosts = workspace_allowed_hosts.to_vec();
    let tool_hosts = config.allowed_hosts.clone();
    let rt_handle = tokio::runtime::Handle::current();

    let handle = tokio::task::spawn_blocking(move || {
        run_sandbox_blocking(
            &tool_name,
            &filename,
            &stripped_js,
            &input_json,
            &env_json,
            timeout_ms,
            ws_hosts,
            tool_hosts,
            rt_handle,
        )
    })
    .await;

    match handle {
        Err(e) => ToolExecOutcome::Error(format!("ts sandbox worker panicked: {e}")),
        Ok(Ok(raw_text)) => {
            let redacted = redactor_clone.redact_str(&raw_text);
            ToolExecOutcome::Success(truncate_chars(&redacted, max_output_chars))
        }
        Ok(Err(err)) => {
            let redacted = redactor_clone.redact_str(&err);
            ToolExecOutcome::Error(redacted)
        }
    }
}

fn compute_hash(algo: &str, text: &str) -> String {
    match algo.trim().to_ascii_lowercase().as_str() {
        "sha1" => sha1_smol::Sha1::from(text.as_bytes()).digest().to_string(),
        "sha256" => hex_lower(&Sha256::digest(text.as_bytes())),
        _ => String::new(),
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{:02x}", b);
    }
    out
}

fn build_sandbox_wrapper(
    stripped_js: &str,
    input_json: &str,
    env_json: &str,
    tool_name: &str,
) -> String {
    let tool_literal = serde_json::to_string(tool_name).unwrap_or_else(|_| "\"ts_tool\"".into());
    format!(
        r#"(async () => {{
  const __input = {input_json};
  const __ctx = Object.freeze({{
    toolName: {tool_literal},
    runtime: "sandbox",
    env: Object.freeze({env_json}),
    fetch(input, init) {{
      return globalThis.fetch(input, init);
    }},
    hash(algo, text) {{
      const kind = String(algo || "").toLowerCase();
      if (kind !== "sha1" && kind !== "sha256") {{
        throw new Error("ctx.hash supports 'sha1' or 'sha256', got: " + kind);
      }}
      return __marklet_hash(kind, String(text ?? ""));
    }},
    log(...args) {{
      __marklet_log(args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" "));
    }},
  }});
  const console = Object.freeze({{
    log: (...args) => __ctx.log(...args),
    info: (...args) => __ctx.log(...args),
    warn: (...args) => __ctx.log(...args),
    error: (...args) => __ctx.log(...args),
  }});
  var __marklet_default__;
{stripped_js}
  if (typeof __marklet_default__ !== "function") {{
    throw new Error("TypeScript tool must export a default function: `export default async function (input, ctx)`");
  }}
  const __res = await __marklet_default__(__input, __ctx);
  globalThis.__marklet_out__ = __res === undefined ? "null" : JSON.stringify(__res);
  globalThis.__marklet_ok__ = true;
  globalThis.__marklet_done__ = true;
}})().catch((err) => {{
  if (err && typeof err === "object") {{
    const codePrefix = err.code ? `[${{err.code}}] ` : "";
    const name = err.name ? String(err.name) : "Error";
    const message = "message" in err ? String(err.message) : String(err);
    const stack = err.stack ? String(err.stack).trim() : "";
    globalThis.__marklet_err__ = stack ? `${{codePrefix}}${{name}}: ${{message}}\n${{stack}}` : `${{codePrefix}}${{name}}: ${{message}}`;
  }} else {{
    globalThis.__marklet_err__ = String(err);
  }}
  globalThis.__marklet_ok__ = false;
  globalThis.__marklet_done__ = true;
}});"#
    )
}

#[allow(clippy::too_many_arguments)]
fn run_sandbox_blocking(
    tool_name: &str,
    filename: &str,
    stripped_js: &str,
    input_json: &str,
    env_json: &str,
    timeout_ms: u64,
    workspace_allowed_hosts: Vec<String>,
    tool_allowed_hosts: Vec<String>,
    rt_handle: tokio::runtime::Handle,
) -> Result<String, String> {
    let rt = Runtime::new().map_err(|e| format!("failed to init QuickJS runtime: {e}"))?;
    rt.set_memory_limit(SANDBOX_MEMORY_LIMIT_BYTES);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));

    let ctx = Context::full(&rt).map_err(|e| format!("failed to init QuickJS context: {e}"))?;
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let logs_clone = logs.clone();

    let wrapped = build_sandbox_wrapper(stripped_js, input_json, env_json, tool_name);

    let result = ctx.with(|qctx| -> Result<String, String> {
        let globals = qctx.globals();
        let hash_fn = Function::new(qctx.clone(), |algo: String, text: String| {
            compute_hash(&algo, &text)
        })
        .catch(&qctx)
        .map_err(|e| e.to_string())?;
        globals
            .set("__marklet_hash", hash_fn)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        let log_fn = Function::new(qctx.clone(), move |line: String| {
            if let Ok(mut guard) = logs_clone.lock() {
                if guard.len() < 64 {
                    guard.push(line);
                }
            }
        })
        .catch(&qctx)
        .map_err(|e| e.to_string())?;
        globals
            .set("__marklet_log", log_fn)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        let http_fn = Function::new(qctx.clone(), move |req_json: String| -> String {
            execute_sandbox_http_bridge_json(
                &req_json,
                &workspace_allowed_hosts,
                &tool_allowed_hosts,
                &rt_handle,
                deadline,
            )
        })
        .catch(&qctx)
        .map_err(|e| e.to_string())?;
        globals
            .set("__marklet_http_request", http_fn)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        globals
            .set("__marklet_done__", false)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        let mut prelude_opts = rquickjs::context::EvalOptions::default();
        prelude_opts.filename = Some("marklet:sandbox_http.js".to_string());
        prelude_opts.strict = true;
        qctx.eval_with_options::<(), _>(SANDBOX_FETCH_JS_PRELUDE, prelude_opts)
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox HTTP prelude error: {e}"))?;

        let mut eval_opts = rquickjs::context::EvalOptions::default();
        eval_opts.filename = Some(filename.to_string());
        eval_opts.strict = true;

        qctx.eval_with_options::<(), _>(wrapped.as_str(), eval_opts)
        .catch(&qctx)
        .map_err(|e| {
            if Instant::now() >= deadline {
                format!("ts sandbox tool `{tool_name}` timed out after {timeout_ms}ms")
            } else {
                format!("ts sandbox evaluation error: {e}")
            }
        })?;

        Ok(String::new())
    });

    if let Err(e) = result {
        return Err(e);
    }

    while rt.is_job_pending() {
        if Instant::now() >= deadline {
            return Err(format!(
                "ts sandbox tool `{tool_name}` timed out after {timeout_ms}ms"
            ));
        }
        match rt.execute_pending_job() {
            Ok(_) => {}
            Err(_) => {
                return Err(format!(
                    "ts sandbox tool `{tool_name}` interrupted or job failed"
                ));
            }
        }
    }

    ctx.with(|qctx| {
        let globals = qctx.globals();
        let done: bool = globals.get("__marklet_done__").unwrap_or(false);
        if !done {
            return Err(format!(
                "ts sandbox tool `{tool_name}` did not resolve default export promise"
            ));
        }
        let ok: bool = globals.get("__marklet_ok__").unwrap_or(false);
        if !ok {
            let err_msg: String = globals
                .get("__marklet_err__")
                .unwrap_or_else(|_| "unknown sandbox error".to_string());
            return Err(err_msg);
        }
        let out_json: String = globals
            .get("__marklet_out__")
            .unwrap_or_else(|_| "null".to_string());
        match serde_json::from_str::<Value>(&out_json) {
            Ok(v) => Ok(format_output_value(&v)),
            Err(_) => Ok(out_json),
        }
    })
}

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

async fn execute_ts_host(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    host_runtime_override: Option<&str>,
) -> ToolExecOutcome {
    let runtime = if host_runtime_override.is_some() {
        resolve_ts_host_runtime(host_runtime_override)
    } else {
        detect_ts_host_runtime()
    };
    let runtime = match runtime {
        Ok(rt) => rt,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    let tmp_dir = match TempRunDir::create() {
        Ok(d) => d,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    // Determine target module path: either existing script file or temp inline entry.ts
    let entry_path = if let Some(code) = config.code.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = tmp_dir.path().join("entry.ts");
        if let Err(e) = std::fs::write(&p, code) {
            return ToolExecOutcome::Error(format!("failed to write inline ts entry: {e}"));
        }
        p
    } else {
        let (_, path) = match load_ts_source(config, workspace_dir) {
            Ok(v) => v,
            Err(e) => return ToolExecOutcome::Error(e),
        };
        path
    };

    let boot_path = tmp_dir.path().join("boot.mjs");
    if let Err(e) = std::fs::write(&boot_path, HOST_BOOTSTRAP_MJS) {
        return ToolExecOutcome::Error(format!("failed to write ts bootstrapper: {e}"));
    }

    // Resolve explicit `env:` mappings through SecretResolver
    let resolved_env = match resolve_tool_env(&config.env, resolver, redactor) {
        Ok(env) => env,
        Err(e) => return ToolExecOutcome::Error(e),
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

    let payload = serde_json::json!({
        "input": args,
        "ctx": {
            "toolName": config.name,
            "runtime": "host",
            "hostKind": runtime.kind,
            "workspaceDir": workspace_dir.display().to_string(),
            "env": resolved_env,
        }
    });
    let payload_bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ToolExecOutcome::Error(format!(
                "failed to spawn `{}` ({}): {e}",
                runtime.kind,
                runtime.bin.display()
            ))
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(&payload_bytes).await {
            return ToolExecOutcome::Error(format!("failed to write input to ts host: {e}"));
        }
        drop(stdin);
    }

    let timeout_dur = Duration::from_millis(config.timeout_ms.max(100));
    let output_res = tokio::time::timeout(timeout_dur, child.wait_with_output()).await;

    match output_res {
        Err(_) => ToolExecOutcome::Error(format!(
            "ts host tool `{}` timed out after {}ms",
            config.name, config.timeout_ms
        )),
        Ok(Err(e)) => ToolExecOutcome::Error(format!("ts host tool `{}` failed: {e}", config.name)),
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();

            if let Some(marker_line) = stdout
                .lines()
                .rev()
                .find(|line| line.starts_with(RESULT_MARKER))
            {
                let json_part = &marker_line[RESULT_MARKER.len()..];
                if let Ok(envelope) = serde_json::from_str::<Value>(json_part) {
                    if envelope.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                        let rendered =
                            format_output_value(envelope.get("value").unwrap_or(&Value::Null));
                        let redacted = redactor.redact_str(&rendered);
                        return ToolExecOutcome::Success(truncate_chars(
                            &redacted,
                            config.max_output_chars,
                        ));
                    }
                    let err_msg = envelope
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown ts host error");
                    return ToolExecOutcome::Error(redactor.redact_str(err_msg));
                }
            }

            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                format!("exited with status {}", output.status)
            };
            ToolExecOutcome::Error(redactor.redact_str(&detail))
        }
    }
}

const HOST_BOOTSTRAP_MJS: &str = r#"import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";

const RESULT_MARKER = "__MARKLET_TS_RESULT__:";

// Keep stdout clean for the result envelope; direct logs to stderr.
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

const entryPath = process.argv[2];
try {
  const mod = await import(pathToFileURL(entryPath).href);
  if (typeof mod?.default !== "function") {
    throw new Error("TypeScript tool must export a default function: export default async function (input, ctx)");
  }
  const ctx = Object.freeze({
    toolName: payload.ctx?.toolName ?? "",
    runtime: "host",
    hostKind: payload.ctx?.hostKind ?? "node",
    workspaceDir: payload.ctx?.workspaceDir ?? process.cwd(),
    env: Object.freeze({ ...(payload.ctx?.env ?? {}) }),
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
  process.stdout.write(`\n${RESULT_MARKER}${JSON.stringify({ ok: true, value: value === undefined ? null : value })}\n`);
} catch (err) {
  const message = err && typeof err === "object" && "message" in err ? String(err.message) : String(err);
  process.stdout.write(`\n${RESULT_MARKER}${JSON.stringify({ ok: false, error: message })}\n`);
  process.exitCode = 1;
}
"#;
