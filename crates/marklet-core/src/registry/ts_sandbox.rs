use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Error as QjsError, Function, Module, Result as QjsResult, Runtime, WriteOptions};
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
    TsImportIssue,
};
use super::ts_sandbox_js::SANDBOX_BOOTSTRAP_JS;
use super::ts_std::register_std_natives;

const SANDBOX_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const SIGNAL_GRACE_MS: u64 = 200;
const MAX_INLINE_BUNDLE_CACHE: usize = 64;
const MAX_POOLED_RUNTIMES: usize = 2;
const SANDBOX_RUNTIME_IDLE_TTL: Duration = Duration::from_secs(45);
const SANDBOX_RUNTIME_MAX_USES: u32 = 120;

struct CachedInlineBundle {
    bundle: Arc<SandboxBundle>,
    entry_bytecode: Option<Vec<u8>>,
}

struct ResolvedSandboxBundle {
    bundle: Arc<SandboxBundle>,
    entry_bytecode: Option<Vec<u8>>,
}

struct SandboxJob {
    tool_name: String,
    resolved: ResolvedSandboxBundle,
    input_json: String,
    env_json: String,
    run_json: String,
    timeout_ms: u64,
    workspace_allowed_hosts: Vec<String>,
    tool_allowed_hosts: Vec<String>,
    ws_config: WorkspaceConfig,
    bridge_deps: Arc<SandboxBridgeDeps>,
    cancel_token: Option<CancellationToken>,
    rt_handle: tokio::runtime::Handle,
    reply_tx: tokio::sync::oneshot::Sender<(Result<String, String>, Vec<String>)>,
}

enum WorkerMsg {
    Run(SandboxJob),
    Shutdown(Option<std::sync::mpsc::SyncSender<()>>),
}

struct IdleSandboxWorker {
    id: u64,
    tx: std::sync::mpsc::SyncSender<WorkerMsg>,
    last_used: Instant,
}

static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);

struct EmptyResolver;

impl Resolver for EmptyResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<String> {
        Err(QjsError::new_resolving_message(base, name, "sandbox unloaded"))
    }
}

struct EmptyLoader;

impl Loader for EmptyLoader {
    fn load<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<Module<'js, Declared>> {
        Err(QjsError::new_loading_message(name, "sandbox unloaded"))
    }
}

fn inline_bundle_cache() -> &'static Mutex<HashMap<[u8; 32], Arc<CachedInlineBundle>>> {
    static CACHE: OnceLock<Mutex<HashMap<[u8; 32], Arc<CachedInlineBundle>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn inline_bundle_cache_key(tool_name: &str, code: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(tool_name.as_bytes());
    hasher.update(b"\0");
    hasher.update(code.as_bytes());
    hasher.finalize().into()
}

fn sandbox_worker_pool() -> &'static Mutex<Vec<IdleSandboxWorker>> {
    static POOL: OnceLock<Mutex<Vec<IdleSandboxWorker>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(Vec::new()))
}

fn take_expired_locked(pool: &mut Vec<IdleSandboxWorker>, now: Instant) -> Vec<IdleSandboxWorker> {
    let mut expired = Vec::new();
    let mut idx = 0;
    while idx < pool.len() {
        if now.duration_since(pool[idx].last_used) >= SANDBOX_RUNTIME_IDLE_TTL {
            expired.push(pool.swap_remove(idx));
        } else {
            idx += 1;
        }
    }
    expired
}

fn shutdown_workers(workers: Vec<IdleSandboxWorker>, wait_ack: bool) {
    if wait_ack {
        let mut acks = Vec::with_capacity(workers.len());
        for w in workers {
            let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel::<()>(1);
            if w.tx.try_send(WorkerMsg::Shutdown(Some(ack_tx))).is_ok() {
                acks.push(ack_rx);
            }
        }
        for ack_rx in acks {
            let _ = ack_rx.recv_timeout(Duration::from_millis(50));
        }
    } else {
        for w in workers {
            let _ = w.tx.try_send(WorkerMsg::Shutdown(None));
        }
    }
}

/// Evicts pooled TS sandbox QuickJS worker runtimes that have remained idle past `SANDBOX_RUNTIME_IDLE_TTL`.
pub fn evict_idle_sandbox_runtimes() -> usize {
    let now = Instant::now();
    let expired = if let Ok(mut pool) = sandbox_worker_pool().lock() {
        take_expired_locked(&mut pool, now)
    } else {
        Vec::new()
    };
    let count = expired.len();
    if count > 0 {
        shutdown_workers(expired, true);
    }
    count
}

/// Immediately drops all pooled TS sandbox QuickJS worker runtimes (for example during shutdown or memory pressure relief).
pub fn evict_all_sandbox_runtimes() -> usize {
    let drained = if let Ok(mut pool) = sandbox_worker_pool().lock() {
        std::mem::take(&mut *pool)
    } else {
        Vec::new()
    };
    let count = drained.len();
    if count > 0 {
        shutdown_workers(drained, true);
    }
    count
}

fn pop_idle_sandbox_worker() -> Option<IdleSandboxWorker> {
    let now = Instant::now();
    let (expired, popped) = if let Ok(mut pool) = sandbox_worker_pool().lock() {
        let expired = take_expired_locked(&mut pool, now);
        (expired, pool.pop())
    } else {
        (Vec::new(), None)
    };
    if !expired.is_empty() {
        shutdown_workers(expired, false);
    }
    popped
}

fn checkin_idle_sandbox_worker(id: u64, tx: std::sync::mpsc::SyncSender<WorkerMsg>) -> bool {
    let now = Instant::now();
    let (expired, kept) = if let Ok(mut pool) = sandbox_worker_pool().lock() {
        let expired = take_expired_locked(&mut pool, now);
        let kept = if pool.len() < MAX_POOLED_RUNTIMES {
            pool.push(IdleSandboxWorker {
                id,
                tx,
                last_used: now,
            });
            true
        } else {
            false
        };
        (expired, kept)
    } else {
        (Vec::new(), false)
    };
    if !expired.is_empty() {
        shutdown_workers(expired, false);
    }
    kept
}

fn remove_idle_worker_by_id(id: u64) -> bool {
    if let Ok(mut pool) = sandbox_worker_pool().lock()
        && let Some(pos) = pool.iter().position(|w| w.id == id)
    {
        pool.swap_remove(pos);
        return true;
    }
    false
}

fn dispatch_sandbox_job(mut job: SandboxJob) -> Result<(), String> {
    while let Some(worker) = pop_idle_sandbox_worker() {
        match worker.tx.send(WorkerMsg::Run(job)) {
            Ok(()) => return Ok(()),
            Err(std::sync::mpsc::SendError(WorkerMsg::Run(returned_job))) => {
                job = returned_job;
            }
            Err(_) => unreachable!("only WorkerMsg::Run is sent from dispatch_sandbox_job"),
        }
    }

    let worker_id = NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::sync_channel::<WorkerMsg>(1);
    let self_tx = tx.clone();
    std::thread::Builder::new()
        .name("marklet-ts-sandbox".to_string())
        .spawn(move || run_sandbox_worker_loop(worker_id, job, self_tx, rx))
        .map(|_| ())
        .map_err(|e| format!("failed to spawn ts sandbox worker: {e}"))
}

fn run_sandbox_worker_loop(
    worker_id: u64,
    first_job: SandboxJob,
    self_tx: std::sync::mpsc::SyncSender<WorkerMsg>,
    rx: std::sync::mpsc::Receiver<WorkerMsg>,
) {
    let rt = match Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = first_job
                .reply_tx
                .send((Err(format!("failed to init QuickJS runtime: {e}")), Vec::new()));
            return;
        }
    };
    rt.set_memory_limit(SANDBOX_MEMORY_LIMIT_BYTES);

    let mut uses: u32 = 0;
    let mut current_job = first_job;
    let mut shutdown_ack: Option<std::sync::mpsc::SyncSender<()>> = None;

    loop {
        uses = uses.saturating_add(1);
        let (res, logs, tainted) = execute_on_sandbox_runtime(
            &rt,
            &current_job.tool_name,
            &current_job.resolved,
            &current_job.input_json,
            &current_job.env_json,
            &current_job.run_json,
            current_job.timeout_ms,
            current_job.workspace_allowed_hosts,
            current_job.tool_allowed_hosts,
            current_job.ws_config,
            current_job.bridge_deps,
            current_job.cancel_token,
            current_job.rt_handle,
        );

        rt.set_interrupt_handler(None);
        rt.set_loader(EmptyResolver, EmptyLoader);
        rt.run_gc();
        let still_pending = rt.is_job_pending();
        let reusable = !tainted && !still_pending && uses < SANDBOX_RUNTIME_MAX_USES;

        if reusable && checkin_idle_sandbox_worker(worker_id, self_tx.clone()) {
            let _ = current_job.reply_tx.send((res, logs));
        } else {
            let _ = current_job.reply_tx.send((res, logs));
            break;
        }

        match rx.recv_timeout(SANDBOX_RUNTIME_IDLE_TTL) {
            Ok(WorkerMsg::Run(next)) => current_job = next,
            Ok(WorkerMsg::Shutdown(ack)) => {
                shutdown_ack = ack;
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if remove_idle_worker_by_id(worker_id) {
                    break;
                }
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(WorkerMsg::Run(next)) => current_job = next,
                    Ok(WorkerMsg::Shutdown(ack)) => {
                        shutdown_ack = ack;
                        break;
                    }
                    Err(_) => break,
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(rt);
    if let Some(ack) = shutdown_ack {
        let _ = ack.send(());
    }
}

fn compile_module_bytecode_checked(name: &str, source: &str) -> Option<Vec<u8>> {
    let rt = Runtime::new().ok()?;
    let ctx = Context::full(&rt).ok()?;
    ctx.with(|qctx| {
        let module = Module::declare(qctx.clone(), name, source).ok()?;
        module.write(WriteOptions::default()).ok()
    })
}

fn resolve_cached_inline_bundle(
    tool_name: &str,
    workspace_dir: &Path,
    code: &str,
) -> Result<ResolvedSandboxBundle, TsImportIssue> {
    let key = inline_bundle_cache_key(tool_name, code);
    if let Ok(guard) = inline_bundle_cache().lock()
        && let Some(hit) = guard.get(&key)
    {
        return Ok(ResolvedSandboxBundle {
            bundle: hit.bundle.clone(),
            entry_bytecode: hit.entry_bytecode.clone(),
        });
    }

    let bundle = resolve_sandbox_bundle(tool_name, workspace_dir, TsEntry::Inline { code })?;
    let entry_bytecode = if bundle.modules.len() == 1 {
        bundle
            .modules
            .get(&bundle.entry_id)
            .and_then(|js| compile_module_bytecode_checked(&bundle.entry_id, js))
    } else {
        None
    };
    let cached = Arc::new(CachedInlineBundle {
        bundle: Arc::new(bundle),
        entry_bytecode,
    });
    if let Ok(mut guard) = inline_bundle_cache().lock() {
        if guard.len() >= MAX_INLINE_BUNDLE_CACHE {
            guard.clear();
        }
        guard.insert(key, cached.clone());
    }
    Ok(ResolvedSandboxBundle {
        bundle: cached.bundle.clone(),
        entry_bytecode: cached.entry_bytecode.clone(),
    })
}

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

    let resolved = if let Some(code) = config.code.as_deref().filter(|s| !s.trim().is_empty()) {
        match resolve_cached_inline_bundle(&config.name, workspace_dir, code) {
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
        let script_root = if config
            .source_file
            .as_deref()
            .is_some_and(|s| s.starts_with("global:"))
        {
            exec_ctx.marklet_home.as_deref().unwrap_or(workspace_dir)
        } else {
            workspace_dir
        };
        match resolve_sandbox_bundle(&config.name, script_root, TsEntry::Script { rel_path: rel })
        {
            Ok(b) => ResolvedSandboxBundle {
                bundle: Arc::new(b),
                entry_bytecode: None,
            },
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
    let collector = exec_ctx.collector.clone();
    let bridge_deps = Arc::new(SandboxBridgeDeps {
        tool_name: config.name.clone(),
        tool_require_approval: config.require_approval,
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
        sandbox: exec_ctx.sandbox,
        collector: collector.clone(),
        widget_change_hook: exec_ctx.widget_change_hook,
        rt_handle: tokio::runtime::Handle::current(),
    });

    let tool_name = config.name.clone();
    let timeout_ms = config.timeout_ms.max(100);
    let max_output_chars = config.max_output_chars;
    let ws_hosts = workspace_allowed_hosts.to_vec();
    let tool_hosts = config.allowed_hosts.clone();
    let ws_config = exec_ctx.workspace_config;
    let cancel_token = exec_ctx.cancel_token;
    let rt_handle = tokio::runtime::Handle::current();

    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let dispatch_res = dispatch_sandbox_job(SandboxJob {
        tool_name,
        resolved,
        input_json,
        env_json,
        run_json,
        timeout_ms,
        workspace_allowed_hosts: ws_hosts,
        tool_allowed_hosts: tool_hosts,
        ws_config,
        bridge_deps,
        cancel_token,
        rt_handle,
        reply_tx,
    });

    if let Err(e) = dispatch_res {
        let calls = collector.connection_calls_snapshot();
        return TsExecResult {
            outcome: ToolExecOutcome::Error(redactor.redact_str(&e)),
            logs: Vec::new(),
            connection_calls: calls,
            duration_ms: t0.elapsed().as_millis() as u64,
        };
    }

    let worker_res = reply_rx.await;
    let calls = collector.connection_calls_snapshot();
    let duration_ms = t0.elapsed().as_millis() as u64;

    match worker_res {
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
fn execute_on_sandbox_runtime(
    rt: &Runtime,
    tool_name: &str,
    resolved: &ResolvedSandboxBundle,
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
) -> (Result<String, String>, Vec<String>, bool) {
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let drain_logs = |logs: &Arc<Mutex<Vec<String>>>| logs.lock().map(|g| g.clone()).unwrap_or_default();

    rt.set_memory_limit(SANDBOX_MEMORY_LIMIT_BYTES);
    rt.set_loader(
        SandboxModuleResolver::from_bundle(&resolved.bundle),
        SandboxModuleLoader::from_bundle(&resolved.bundle),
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
    let ctx = match Context::full(rt) {
        Ok(c) => c,
        Err(e) => return (Err(format!("failed to init QuickJS context: {e}")), Vec::new(), true),
    };

    let logs_ref = logs.clone();
    let tz_str = ws_config.timezone.clone();
    let week_start = ws_config.week_start;
    let entry_id = resolved.bundle.entry_id.clone();
    let Some(entry_js) = resolved.bundle.modules.get(&entry_id).cloned() else {
        return (
            Err("internal error: sandbox bundle missing entrypoint".to_string()),
            Vec::new(),
            true,
        );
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

        let declared = if let Some(bytes) = resolved.entry_bytecode.as_deref() {
            match unsafe { Module::load(qctx.clone(), bytes) } {
                Ok(m) => m,
                Err(_) => Module::declare(qctx.clone(), entry_id.as_str(), entry_js.as_str())
                    .catch(&qctx)
                    .map_err(|e| format!("ts sandbox module error: {e}"))?,
            }
        } else {
            Module::declare(qctx.clone(), entry_id.as_str(), entry_js.as_str())
                .catch(&qctx)
                .map_err(|e| format!("ts sandbox module error: {e}"))?
        };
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
        return (Err(e), drain_logs(&logs), true);
    }

    let mut js_abort_notified = false;
    loop {
        while rt.is_job_pending() {
            if let Err(_) = rt.execute_pending_job() {
                return (
                    Err(format!("ts sandbox tool `{tool_name}` timed out or interrupted")),
                    drain_logs(&logs),
                    true,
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
                return (Err(e), drain_logs(&logs), true);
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
            return (Err(reason), drain_logs(&logs), true);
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
    let tainted = aborted_flag.load(Ordering::Relaxed);
    (final_res, drain_logs(&logs), tainted)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::OnceLock;

    use serde_json::json;

    use super::{evict_all_sandbox_runtimes, execute_ts_sandbox};
    use crate::config::secrets::{SecretRedactor, SecretResolver};
    use crate::config::tools::{ToolConfig, ToolType, TsRuntime};
    use crate::registry::bash::ToolExecOutcome;
    use crate::registry::ts::TsExecContext;

    fn pool_test_guard() -> &'static tokio::sync::Mutex<()> {
        static GUARD: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        GUARD.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    fn inline_tool(name: &str, code: &str, timeout_ms: u64) -> ToolConfig {
        ToolConfig {
            name: name.to_string(),
            display_name: None,
            tool_type: ToolType::Ts,
            description: "test inline ts tool".to_string(),
            command: None,
            args: Vec::new(),
            requires_bins: Vec::new(),
            cwd: None,
            runtime: Some(TsRuntime::Sandbox),
            script: None,
            code: Some(code.to_string()),
            env: BTreeMap::new(),
            allowed_hosts: Vec::new(),
            url: None,
            method: None,
            headers: BTreeMap::new(),
            body: None,
            pagination: None,
            poll: None,
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms,
            max_output_chars: 16_000,
            require_approval: false,
            side_effect: false,
            approval_timeout: None,
            parameters: None,
            output_schema: None,
            source_file: None,
        }
    }

    #[tokio::test]
    async fn inline_cache_and_pooled_runtime_isolate_globals() {
        let _lock = pool_test_guard().lock().await;
        let _ = evict_all_sandbox_runtimes();
        let dir = tempfile::tempdir().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let tool = inline_tool(
            "pool_isolation_test",
            "export default async function (input: { val: number }) { const n = (globalThis.__leakCount ?? 0) + 1; globalThis.__leakCount = n; return { leakCount: n, val: input.val }; }",
            5_000,
        );

        for v in [10, 20] {
            let res = execute_ts_sandbox(
                &tool,
                &json!({ "val": v }),
                dir.path(),
                &resolver,
                &redactor,
                &[],
                TsExecContext::default(),
                json!({}),
            )
            .await;
            let ToolExecOutcome::Success(out) = res.outcome else {
                panic!("expected success, got {:?}", res.outcome);
            };
            let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(parsed["leakCount"], 1, "globalThis state leaked: {parsed}");
            assert_eq!(parsed["val"], v);
        }

        let evicted = evict_all_sandbox_runtimes();
        assert!(evicted >= 1, "expected at least one pooled runtime");
    }

    #[tokio::test]
    async fn inline_std_module_import_works_across_pooled_runs() {
        let _lock = pool_test_guard().lock().await;
        let _ = evict_all_sandbox_runtimes();
        let dir = tempfile::tempdir().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let tool = inline_tool(
            "pool_std_import_test",
            "import { parse } from \"marklet:std/time\";\nexport default async function (input: { iso: string }) { return { formatted: parse(input.iso, \"UTC\").format(\"%Y-%m-%d\") }; }",
            5_000,
        );

        for _ in 0..2 {
            let res = execute_ts_sandbox(
                &tool,
                &json!({ "iso": "2026-12-09T10:00:00Z" }),
                dir.path(),
                &resolver,
                &redactor,
                &[],
                TsExecContext::default(),
                json!({}),
            )
            .await;
            let ToolExecOutcome::Success(out) = res.outcome else {
                panic!("expected success, got {:?}", res.outcome);
            };
            let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(parsed["formatted"], "2026-12-09");
        }

        let _ = evict_all_sandbox_runtimes();
    }

    #[tokio::test]
    async fn timeout_marks_runtime_tainted_without_poisoning_next_run() {
        let _lock = pool_test_guard().lock().await;
        let _ = evict_all_sandbox_runtimes();
        let dir = tempfile::tempdir().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let bad_tool = inline_tool(
            "pool_timeout_bad_test",
            "export default async function () { while (true) {} }",
            100,
        );
        let good_tool = inline_tool(
            "pool_timeout_good_test",
            "export default async function () { return { ok: true }; }",
            5_000,
        );

        let bad_res = execute_ts_sandbox(
            &bad_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext::default(),
            json!({}),
        )
        .await;
        assert!(
            matches!(bad_res.outcome, ToolExecOutcome::Error(ref msg) if msg.contains("timed out") || msg.contains("interrupted")),
            "expected timeout error, got {:?}",
            bad_res.outcome
        );

        let good_res = execute_ts_sandbox(
            &good_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext::default(),
            json!({}),
        )
        .await;
        let ToolExecOutcome::Success(out) = good_res.outcome else {
            panic!("expected healthy follow-up run, got {:?}", good_res.outcome);
        };
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["ok"], true);
        let _ = evict_all_sandbox_runtimes();
    }

    #[tokio::test]
    async fn ctx_widgets_crud_validation_and_overlay_isolation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        use crate::engine::runner::{
            make_eval_sandbox_port_for_test, make_test_sandbox_port_for_test,
        };
        use crate::evals::types::{EvalCase, EvalExpectation};
        use crate::evals::EvalSandbox;
        use crate::store::turso::{TursoStore, WorkspaceRecord};
        use crate::testing::{TestSandbox, WorkflowTestCase, WorkflowTestExpectation, WorkflowTestMocks};

        let _lock = pool_test_guard().lock().await;
        let _ = evict_all_sandbox_runtimes();
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("marklet.db");
        let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
        store
            .upsert_workspace(&WorkspaceRecord {
                id: "ws_test".to_string(),
                name: "Widget Test".to_string(),
                path: dir.path().to_string_lossy().to_string(),
                created_at: "2027-01-01T00:00:00Z".to_string(),
            })
            .await
            .unwrap();

        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let hook_calls = Arc::new(AtomicUsize::new(0));
        let hook_counter = hook_calls.clone();

        let crud_tool = inline_tool(
            "widget_crud_test",
            r#"
export default async function (_input: Record<string, unknown>, ctx: { widgets: any }) {
  const saved = await ctx.widgets.upsert("ops-status", {
    title: "Ops Status",
    template: "status",
    staleAfter: "15m",
    url: "marklet://overview?focus=problems",
    statuses: [{ label: "API", state: "ok", detail: "All nominal" }],
  });
  const got = await ctx.widgets.get("ops-status");
  const listed = await ctx.widgets.list();
  const removed = await ctx.widgets.remove("ops-status");
  const afterRemove = await ctx.widgets.list();
  return { saved, got, listedCount: listed.length, removed, afterCount: afterRemove.length };
}
"#,
            5_000,
        );

        let live_ctx = TsExecContext {
            workspace_id: "ws_test".to_string(),
            store: Some(store.clone()),
            widget_change_hook: Some(Arc::new(move |ws, wid| {
                assert_eq!(ws, "ws_test");
                assert_eq!(wid, Some("ops-status"));
                hook_counter.fetch_add(1, Ordering::SeqCst);
            })),
            ..TsExecContext::default()
        };
        let res = execute_ts_sandbox(
            &crud_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            live_ctx,
            json!({}),
        )
        .await;
        let ToolExecOutcome::Success(out) = res.outcome else {
            panic!("expected live widget crud success, got {:?}", res.outcome);
        };
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["saved"]["widgetId"], "ops-status");
        assert_eq!(parsed["got"]["spec"]["title"], "Ops Status");
        assert_eq!(parsed["listedCount"], 1);
        assert_eq!(parsed["removed"], true);
        assert_eq!(parsed["afterCount"], 0);
        assert_eq!(hook_calls.load(Ordering::SeqCst), 2);
        assert!(store.list_widget_cards(Some("ws_test")).await.unwrap().is_empty());

        // Validation rejects path traversal IDs and unsafe URLs
        let bad_id_tool = inline_tool(
            "widget_bad_id_test",
            r#"export default async function (_input: unknown, ctx: { widgets: any }) {
                return await ctx.widgets.upsert("../bad", { title: "Bad", template: "text", summary: "x" });
            }"#,
            5_000,
        );
        let bad_id_res = execute_ts_sandbox(
            &bad_id_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext {
                workspace_id: "ws_test".to_string(),
                store: Some(store.clone()),
                ..TsExecContext::default()
            },
            json!({}),
        )
        .await;
        assert!(
            matches!(bad_id_res.outcome, ToolExecOutcome::Error(_)),
            "expected invalid widget ID error, got {:?}",
            bad_id_res.outcome
        );

        let bad_url_tool = inline_tool(
            "widget_bad_url_test",
            r#"export default async function (_input: unknown, ctx: { widgets: any }) {
                return await ctx.widgets.upsert("ok-id", { title: "Bad URL", template: "text", summary: "x", url: "javascript:alert(1)" });
            }"#,
            5_000,
        );
        let bad_url_res = execute_ts_sandbox(
            &bad_url_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext {
                workspace_id: "ws_test".to_string(),
                store: Some(store.clone()),
                ..TsExecContext::default()
            },
            json!({}),
        )
        .await;
        assert!(
            matches!(bad_url_res.outcome, ToolExecOutcome::Error(_)),
            "expected disallowed URL scheme error, got {:?}",
            bad_url_res.outcome
        );

        // EvalSandbox + TestSandbox overlay isolation never mutates SQLite
        let test_case = WorkflowTestCase {
            name: "widget_test_isolation".to_string(),
            description: None,
            conversation: None,
            input: json!({}),
            allow_real: Vec::new(),
            allow_real_llm: false,
            checkpoints: Vec::new(),
            fixtures: Default::default(),
            mocks: WorkflowTestMocks::default(),
            expect: WorkflowTestExpectation::default(),
        };
        let test_sandbox = Arc::new(TestSandbox::new(&test_case, store.clone()));
        let hook_before = hook_calls.load(Ordering::SeqCst);
        let hook_calls_shadow = hook_calls.clone();
        let ts_res = execute_ts_sandbox(
            &crud_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext {
                workspace_id: "ws_test".to_string(),
                store: Some(store.clone()),
                sandbox: Some(make_test_sandbox_port_for_test(test_sandbox)),
                widget_change_hook: Some(Arc::new(move |_, _| {
                    hook_calls_shadow.fetch_add(1, Ordering::SeqCst);
                })),
                ..TsExecContext::default()
            },
            json!({}),
        )
        .await;
        assert!(matches!(ts_res.outcome, ToolExecOutcome::Success(_)), "{:?}", ts_res.outcome);
        assert!(store.list_widget_cards(Some("ws_test")).await.unwrap().is_empty());
        assert_eq!(hook_calls.load(Ordering::SeqCst), hook_before);

        let eval_case = EvalCase {
            id: "eval_widget_iso".to_string(),
            input: json!({}),
            actor: None,
            conversation: None,
            inputs: BTreeMap::new(),
            expect: EvalExpectation::default(),
        };
        let eval_sandbox = Arc::new(EvalSandbox::new(
            &eval_case,
            None,
            Arc::new(std::sync::atomic::AtomicU64::new(0)),
            None,
        ));
        let eval_res = execute_ts_sandbox(
            &crud_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            TsExecContext {
                workspace_id: "ws_test".to_string(),
                store: Some(store.clone()),
                sandbox: Some(make_eval_sandbox_port_for_test(eval_sandbox.clone())),
                ..TsExecContext::default()
            },
            json!({}),
        )
        .await;
        assert!(matches!(eval_res.outcome, ToolExecOutcome::Success(_)), "{:?}", eval_res.outcome);
        assert!(store.list_widget_cards(Some("ws_test")).await.unwrap().is_empty());
        let intercepted: Vec<String> = eval_sandbox
            .intercepted_calls()
            .into_iter()
            .map(|c| c.tool)
            .collect();
        assert_eq!(intercepted, vec!["widgets.upsert", "widgets.remove"]);

        let _ = evict_all_sandbox_runtimes();
    }

    #[tokio::test]
    async fn ctx_widgets_host_runtime_and_type_declarations() {
        use std::sync::Arc;

        use crate::registry::ts::{detect_ts_host_runtime, execute_ts_tool_with_context};
        use crate::registry::ts_types::generate_marklet_env_dts;
        use crate::store::turso::{TursoStore, WorkspaceRecord};

        let dts = generate_marklet_env_dts();
        assert!(dts.contains("interface MarkletWidgetStore"));
        assert!(dts.contains("readonly widgets: MarkletWidgetStore"));

        if detect_ts_host_runtime().is_err() {
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("marklet.db");
        let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
        store
            .upsert_workspace(&WorkspaceRecord {
                id: "ws_host".to_string(),
                name: "Host Widget WS".to_string(),
                path: dir.path().to_string_lossy().to_string(),
                created_at: "2027-01-01T00:00:00Z".to_string(),
            })
            .await
            .unwrap();

        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let mut host_tool = inline_tool(
            "widget_host_test",
            r#"
export default async function (_input: unknown, ctx: { widgets: any }) {
  const saved = await ctx.widgets.upsert("host-card", {
    title: "Host Card",
    template: "text",
    summary: "Published from host TS runtime",
  });
  const got = await ctx.widgets.get("host-card");
  return { savedId: saved.widgetId, gotTitle: got?.spec?.title ?? null };
}
"#,
            15_000,
        );
        host_tool.runtime = Some(TsRuntime::Host);

        let res = execute_ts_tool_with_context(
            &host_tool,
            &json!({}),
            dir.path(),
            &resolver,
            &redactor,
            &[],
            None,
            TsExecContext {
                workspace_id: "ws_host".to_string(),
                store: Some(store.clone()),
                ..TsExecContext::default()
            },
        )
        .await;
        let ToolExecOutcome::Success(out) = res.outcome else {
            panic!("expected host widget tool success, got {:?}", res.outcome);
        };
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["savedId"], "host-card");
        assert_eq!(parsed["gotTitle"], "Host Card");
        assert!(store
            .get_widget_card("ws_host", "host-card")
            .await
            .unwrap()
            .is_some());
    }
}
