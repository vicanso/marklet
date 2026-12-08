use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Function, Module, Runtime, WriteOptions};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::ToolConfig;
use crate::config::workspace::WorkspaceConfig;

use super::bash::{truncate_chars, ToolExecOutcome};
use super::ts::{format_output_value, resolve_tool_env, TsExecContext, TsExecResult};
use super::ts_conn::{register_conn_kv_natives, SandboxBridgeDeps};
use super::ts_globals::{register_web_globals_natives, SandboxTimerState};
use super::ts_globals_js::SANDBOX_WEB_GLOBALS_JS_PRELUDE;
use super::ts_http::{execute_sandbox_http_bridge_json, SANDBOX_FETCH_JS_PRELUDE};
use super::ts_modules::{
    resolve_sandbox_bundle, SandboxBundle, SandboxModuleLoader, SandboxModuleResolver, TsEntry,
};
use super::ts_sandbox_js::SANDBOX_BOOTSTRAP_JS;
use super::ts_std::register_std_natives;

const SANDBOX_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const SIGNAL_GRACE_MS: u64 = 200;

pub(crate) fn compile_module_bytecode(name: &str, source: &str) -> Vec<u8> {
    let rt = Runtime::new().expect("QuickJS compile runtime");
    let ctx = Context::full(&rt).expect("QuickJS compile context");
    ctx.with(|qctx| {
        let module = Module::declare(qctx.clone(), name, source)
            .catch(&qctx)
            .unwrap_or_else(|e| panic!("QuickJS compile module `{name}` failed: {e}"));
        module
            .write(WriteOptions::default())
            .unwrap_or_else(|e| panic!("QuickJS write bytecode `{name}` failed: {e}"))
    })
}

pub(crate) fn eval_cached_module_bytecode<'js>(
    qctx: &rquickjs::Ctx<'js>,
    bytes: &[u8],
    filename: &str,
) -> Result<(), String> {
    // SAFETY: `bytes` are produced in-process via `Module::write(WriteOptions::default())`.
    let declared = unsafe { Module::load(qctx.clone(), bytes) }
        .catch(qctx)
        .map_err(|e| format!("ts sandbox prelude `{filename}` load error: {e}"))?;
    let (_evaluated, promise) = declared
        .eval()
        .catch(qctx)
        .map_err(|e| format!("ts sandbox prelude `{filename}` error: {e}"))?;
    promise
        .finish::<()>()
        .catch(qctx)
        .map_err(|e| format!("ts sandbox prelude `{filename}` finish error: {e}"))?;
    Ok(())
}

pub(crate) fn sandbox_fetch_prelude_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| compile_module_bytecode("marklet:sandbox_http.js", SANDBOX_FETCH_JS_PRELUDE))
}

pub(crate) fn sandbox_web_globals_prelude_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| {
        compile_module_bytecode("marklet:web_globals.js", SANDBOX_WEB_GLOBALS_JS_PRELUDE)
    })
}

fn sandbox_bootstrap_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| compile_module_bytecode("marklet:bootstrap.js", SANDBOX_BOOTSTRAP_JS))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_ts_sandbox(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    workspace_allowed_hosts: &[String],
    exec_ctx: TsExecContext,
    run_ctx_val: Value,
) -> TsExecResult {
    let t0 = Instant::now();
    let fail = |msg: String| TsExecResult {
        outcome: ToolExecOutcome::Error(redactor.redact_str(&msg)),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
    };

    let entry = if let Some(code) = config.code.as_deref().filter(|s| !s.trim().is_empty()) {
        match resolve_sandbox_bundle(&config.name, workspace_dir, TsEntry::Inline { code }) {
            Ok(b) => b,
            Err(issue) => return fail(format!("{}: {}", issue.code, issue.message)),
        }
    } else {
        let rel = config
            .script
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if rel.is_empty() {
            return fail(format!(
                "ts tool `{}` requires either `script` or `code`",
                config.name
            ));
        }
        match resolve_sandbox_bundle(&config.name, workspace_dir, TsEntry::Script { rel_path: rel })
        {
            Ok(b) => b,
            Err(issue) => return fail(format!("{}: {}", issue.code, issue.message)),
        }
    };

    let resolved_env = match resolve_tool_env(&config.env, resolver, redactor) {
        Ok(env) => env,
        Err(e) => return fail(e),
    };
    let env_json = serde_json::to_string(&resolved_env).unwrap_or_else(|_| "{}".to_string());
    let input_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
    let run_json = serde_json::to_string(&run_ctx_val).unwrap_or_else(|_| "{}".to_string());

    crate::ensure_tls_provider();
    let conn_calls_handle = exec_ctx
        .connection_calls
        .unwrap_or_else(|| Arc::new(Mutex::new(Vec::new())));
    let bridge_deps = Arc::new(SandboxBridgeDeps {
        tool_name: config.name.clone(),
        declared_connections: config.connections.iter().cloned().collect::<HashSet<_>>(),
        force_read_only: false,
        connections: exec_ctx.connections,
        workspace_dir: workspace_dir.to_path_buf(),
        workspace_id: exec_ctx.workspace_id,
        workspace_config: exec_ctx.workspace_config.clone(),
        marklet_home: exec_ctx
            .marklet_home
            .unwrap_or_else(crate::store::starter::default_marklet_home),
        models: exec_ctx.models,
        http_client: super::ts_http::shared_http_client(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: exec_ctx.store,
        test_sandbox: exec_ctx.test_sandbox,
        eval_sandbox: exec_ctx.eval_sandbox,
        run_state: exec_ctx.run_state,
        call_sources: exec_ctx.call_sources,
        connection_calls: Some(conn_calls_handle.clone()),
        rt_handle: tokio::runtime::Handle::current(),
    });

    let tool_name = config.name.clone();
    let timeout_ms = config.timeout_ms.max(100);
    let max_output_chars = config.max_output_chars;
    let ws_hosts = workspace_allowed_hosts.to_vec();
    let tool_hosts = config.allowed_hosts.clone();
    let ws_config = exec_ctx.workspace_config;
    let cancel_token = exec_ctx
        .cancel_token
        .or_else(|| exec_ctx.step_meta.and_then(|m| m.cancel_token));
    let rt_handle = tokio::runtime::Handle::current();

    let join = tokio::task::spawn_blocking(move || {
        run_sandbox_blocking(
            &tool_name,
            entry,
            &input_json,
            &env_json,
            &run_json,
            timeout_ms,
            ws_hosts,
            tool_hosts,
            ws_config,
            bridge_deps,
            cancel_token,
            rt_handle,
        )
    })
    .await;

    let calls = conn_calls_handle.lock().map(|g| g.clone()).unwrap_or_default();
    let duration_ms = t0.elapsed().as_millis() as u64;

    match join {
        Err(e) => TsExecResult {
            outcome: ToolExecOutcome::Error(format!("ts sandbox worker panicked: {e}")),
            logs: Vec::new(),
            connection_calls: calls,
            duration_ms,
        },
        Ok((res, raw_logs)) => {
            let logs: Vec<String> = raw_logs
                .into_iter()
                .map(|l| redactor.redact_str(&l))
                .collect();
            let outcome = match res {
                Ok(raw_text) => {
                    let redacted = redactor.redact_str(&raw_text);
                    ToolExecOutcome::Success(truncate_chars(&redacted, max_output_chars))
                }
                Err(err) => ToolExecOutcome::Error(redactor.redact_str(&err)),
            };
            TsExecResult {
                outcome,
                logs,
                connection_calls: calls,
                duration_ms,
            }
        }
    }
}

pub(crate) fn compute_hash(algo: &str, text: &str) -> String {
    let bytes = match algo.trim().to_ascii_lowercase().as_str() {
        "sha1" => {
            use sha1::{Digest as _, Sha1};
            Sha1::digest(text.as_bytes()).to_vec()
        }
        "sha256" => Sha256::digest(text.as_bytes()).to_vec(),
        _ => return String::new(),
    };
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn run_sandbox_blocking(
    tool_name: &str,
    bundle: SandboxBundle,
    input_json: &str,
    env_json: &str,
    run_json: &str,
    timeout_ms: u64,
    workspace_allowed_hosts: Vec<String>,
    tool_allowed_hosts: Vec<String>,
    ws_config: WorkspaceConfig,
    bridge_deps: Arc<SandboxBridgeDeps>,
    cancel_token: Option<CancellationToken>,
    rt_handle: tokio::runtime::Handle,
) -> (Result<String, String>, Vec<String>) {
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let drain_logs = |logs: &Arc<Mutex<Vec<String>>>| logs.lock().map(|g| g.clone()).unwrap_or_default();

    let rt = match Runtime::new() {
        Ok(r) => r,
        Err(e) => return (Err(format!("failed to init QuickJS runtime: {e}")), Vec::new()),
    };
    rt.set_memory_limit(SANDBOX_MEMORY_LIMIT_BYTES);
    rt.set_loader(
        SandboxModuleResolver::from_bundle(&bundle),
        SandboxModuleLoader::from_bundle(&bundle),
    );

    let soft_deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let aborted_flag = Arc::new(AtomicBool::new(false));
    let abort_started_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));

    {
        let af = aborted_flag.clone();
        let asa = abort_started_at.clone();
        let ct = cancel_token.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            let now = Instant::now();
            let should_abort = now >= soft_deadline || ct.as_ref().is_some_and(|t| t.is_cancelled());
            if should_abort && !af.load(Ordering::Relaxed) {
                af.store(true, Ordering::SeqCst);
                if let Ok(mut g) = asa.lock() && g.is_none() {
                    *g = Some(now);
                }
            }
            if let Ok(g) = asa.lock()
                && let Some(t0) = *g
                && now.duration_since(t0) >= Duration::from_millis(SIGNAL_GRACE_MS)
            {
                return true;
            }
            false
        })));
    }

    let timer_state = Arc::new(SandboxTimerState::new(aborted_flag.clone()));
    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => return (Err(format!("failed to init QuickJS context: {e}")), Vec::new()),
    };

    let logs_ref = logs.clone();
    let tz_str = ws_config.timezone.clone();
    let week_start = ws_config.week_start;
    let entry_id = bundle.entry_id.clone();
    let Some(entry_js) = bundle.modules.get(&entry_id).cloned() else {
        return (Err("internal error: sandbox bundle missing entrypoint".to_string()), Vec::new());
    };

    let init_res = ctx.with(|qctx| -> Result<(), String> {
        let globals = qctx.globals();
        globals
            .set(
                "__marklet_hash",
                Function::new(qctx.clone(), |a: String, t: String| compute_hash(&a, &t))
                    .catch(&qctx)
                    .map_err(|e| e.to_string())?,
            )
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        globals
            .set(
                "__marklet_log",
                Function::new(qctx.clone(), move |line: String| {
                    if let Ok(mut g) = logs_ref.lock() && g.len() < 128 {
                        g.push(line);
                    }
                })
                .catch(&qctx)
                .map_err(|e| e.to_string())?,
            )
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        globals
            .set(
                "__marklet_http_request",
                Function::new(qctx.clone(), move |req_json: String| -> String {
                    execute_sandbox_http_bridge_json(
                        &req_json,
                        &workspace_allowed_hosts,
                        &tool_allowed_hosts,
                        &rt_handle,
                        soft_deadline,
                    )
                })
                .catch(&qctx)
                .map_err(|e| e.to_string())?,
            )
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        register_web_globals_natives(&qctx, timer_state.clone())
            .catch(&qctx)
            .map_err(|e| e.to_string())?;
        register_std_natives(&qctx, &tz_str, week_start)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;
        register_conn_kv_natives(&qctx, bridge_deps)
            .catch(&qctx)
            .map_err(|e| e.to_string())?;

        eval_cached_module_bytecode(
            &qctx,
            sandbox_fetch_prelude_bytecode(),
            "marklet:sandbox_http.js",
        )?;
        eval_cached_module_bytecode(
            &qctx,
            sandbox_web_globals_prelude_bytecode(),
            "marklet:web_globals.js",
        )?;
        eval_cached_module_bytecode(&qctx, sandbox_bootstrap_bytecode(), "marklet:bootstrap.js")?;
        let init_fn: Function = globals
            .get("__marklet_init_sandbox")
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox init lookup error: {e}"))?;
        init_fn
            .call::<_, ()>((tool_name, input_json, env_json, run_json))
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox init error: {e}"))?;

        let declared = Module::declare(qctx.clone(), entry_id.as_str(), entry_js.as_str())
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox module error: {e}"))?;
        let (evaluated, mod_promise) = declared
            .eval()
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox evaluation error: {e}"))?;
        let ns = evaluated
            .namespace()
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox namespace error: {e}"))?;
        let driver: Function = globals
            .get("__marklet_drive_module")
            .catch(&qctx)
            .map_err(|e| e.to_string())?;
        driver
            .call::<_, ()>((mod_promise, ns))
            .catch(&qctx)
            .map_err(|e| format!("ts sandbox invocation error: {e}"))?;
        Ok(())
    });

    if let Err(e) = init_res {
        return (Err(e), drain_logs(&logs));
    }

    let mut js_abort_notified = false;
    loop {
        while rt.is_job_pending() {
            if let Err(_) = rt.execute_pending_job() {
                return (
                    Err(format!("ts sandbox tool `{tool_name}` timed out or interrupted")),
                    drain_logs(&logs),
                );
            }
        }

        let now = Instant::now();
        let should_abort = now >= soft_deadline || cancel_token.as_ref().is_some_and(|t| t.is_cancelled());
        if should_abort && !aborted_flag.load(Ordering::Relaxed) {
            aborted_flag.store(true, Ordering::SeqCst);
            if let Ok(mut g) = abort_started_at.lock() && g.is_none() {
                *g = Some(now);
            }
        }
        if aborted_flag.load(Ordering::Relaxed) && !js_abort_notified {
            js_abort_notified = true;
            let _ = ctx.with(|qctx| {
                if let Ok(cb) = qctx.globals().get::<_, Function>("__marklet_trigger_tool_abort") {
                    let _ = cb.call::<_, ()>(());
                }
            });
            continue;
        }

        let due_ids = timer_state.take_due(now);
        if !due_ids.is_empty() {
            let fire_res = ctx.with(|qctx| -> Result<(), String> {
                let fire_fn: Function = qctx
                    .globals()
                    .get("__marklet_fire_timer")
                    .catch(&qctx)
                    .map_err(|e| e.to_string())?;
                for id in due_ids {
                    fire_fn
                        .call::<_, ()>((id,))
                        .catch(&qctx)
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            });
            if let Err(e) = fire_res {
                return (Err(e), drain_logs(&logs));
            }
            continue;
        }

        let done = ctx.with(|qctx| qctx.globals().get::<_, bool>("__marklet_done__").unwrap_or(false));
        if done {
            break;
        }

        let grace_elapsed = abort_started_at
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t0| now.duration_since(t0) >= Duration::from_millis(SIGNAL_GRACE_MS));
        if grace_elapsed {
            let reason = if cancel_token.as_ref().is_some_and(|t| t.is_cancelled()) {
                format!("ts sandbox tool `{tool_name}` cancelled")
            } else {
                format!("ts sandbox tool `{tool_name}` timed out after {timeout_ms}ms")
            };
            return (Err(reason), drain_logs(&logs));
        }

        let mut next_wake = soft_deadline.min(now + Duration::from_millis(5));
        if let Some(tw) = timer_state.next_wakeup() {
            next_wake = next_wake.min(tw);
        }
        if let Ok(g) = abort_started_at.lock()
            && let Some(t0) = *g
        {
            next_wake = next_wake.min(t0 + Duration::from_millis(SIGNAL_GRACE_MS));
        }
        if next_wake > now {
            std::thread::sleep(next_wake - now);
        }
    }

    let final_res = ctx.with(|qctx| {
        let globals = qctx.globals();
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
    });
    (final_res, drain_logs(&logs))
}
