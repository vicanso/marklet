use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{CatchResultExt, Context, Function, Module, Result as QjsResult, Runtime};
use serde_json::{json, Value};

use crate::config::connections::ConnectionConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workspace::WorkspaceConfig;
use crate::engine::events::{RunEvent, RunStatus};
use crate::registry::ts_conn::{register_conn_kv_natives, SandboxBridgeDeps};
use crate::registry::ts_globals::{register_web_globals_natives, SandboxTimerState};
use crate::registry::ts_http::execute_sandbox_http_bridge_json;
use crate::registry::ts_modules::is_allowed_std_module;
use crate::registry::ts_sandbox::{
    compile_module_bytecode, compute_hash, eval_cached_module_bytecode,
    sandbox_fetch_prelude_bytecode, sandbox_web_globals_prelude_bytecode,
};
use crate::registry::ts_std::{load_std_module, register_std_natives};
use crate::store::turso::{RunListFilter, TursoStore};

use super::manifest::PanelBundleSpec;
use super::runtime_js::{NSH_VIRTUAL_MODULE_JS, PANEL_BOOTSTRAP_JS, UI_VIRTUAL_MODULE_JS};
use super::types::{
    PanelNavCommand, PanelStateSnapshot, PanelUiNode, PanelViewportState, PanelWorkbenchState,
    PanelWorkflowSummary,
};

const PANEL_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const PANEL_CALL_BUDGET_MS: u64 = 2_000;
const PANEL_GC_EVENT_INTERVAL: u32 = 32;
const PANEL_GC_MIN_INTERVAL: Duration = Duration::from_secs(30);
const PANEL_IDLE_GC_TIMEOUT: Duration = Duration::from_secs(45);

static NEXT_PANEL_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Allocates a monotonically increasing mount epoch ID for a panel VM session.
pub fn next_panel_epoch() -> u64 {
    NEXT_PANEL_EPOCH.fetch_add(1, Ordering::Relaxed)
}

/// Host-evaluated filter rule mirroring a single `ctx.onRunEvent(listener, filter?)` registration.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PanelRunEventRule {
    #[serde(default)]
    pub events: HashSet<String>,
    #[serde(default)]
    pub workflows: HashSet<String>,
    #[serde(default, alias = "ignoreEmptyPatrol")]
    pub ignore_empty_patrol: bool,
}

impl PanelRunEventRule {
    /// Returns whether `evt` matches this listener's filter criteria.
    pub fn matches(&self, evt: &RunEvent) -> bool {
        let (event_name, workflow_name, is_empty_patrol) = match evt {
            RunEvent::RunStarted { run } => ("run_started", run.workflow_name.as_str(), false),
            RunEvent::RunFinished { run, .. } => {
                let empty_patrol = run.origin.kind == "schedule"
                    && run.parent_trace_id.is_none()
                    && run.status == RunStatus::Completed
                    && run.total_tokens.total_tokens == 0;
                ("run_finished", run.workflow_name.as_str(), empty_patrol)
            }
            RunEvent::ApprovalRequested { approval, .. } => {
                ("approval_requested", approval.workflow_name.as_str(), false)
            }
            RunEvent::ApprovalResolved { approval } => {
                ("approval_resolved", approval.workflow_name.as_str(), false)
            }
            _ => return false,
        };
        if !self.events.is_empty() && !self.events.contains(event_name) {
            return false;
        }
        if !self.workflows.is_empty() && !self.workflows.contains(workflow_name) {
            return false;
        }
        if self.ignore_empty_patrol && is_empty_patrol {
            return false;
        }
        true
    }
}

/// Host callbacks injected into a running Workspace Panel sandbox (typically implemented by `DaemonState`).
pub trait PanelHostCallbacks: Send + Sync {
    fn list_workflows(
        &self,
        workspace_id: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<PanelWorkflowSummary>, String>> + Send + '_>>;

    fn start_workflow_run(
        &self,
        workspace_id: String,
        panel_name: String,
        workflow_name: String,
        input: Value,
        conversation_key: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + '_>>;

    fn on_snapshot_updated(&self, workspace_id: String, panel_name: String, revision: u64);

    fn on_widget_updated(&self, _workspace_id: String, _widget_id: Option<String>) {}
}

#[derive(Clone)]
pub struct PanelRuntimeDeps {
    pub workspace_id: String,
    pub workspace_dir: PathBuf,
    pub marklet_home: PathBuf,
    pub workspace_config: WorkspaceConfig,
    pub connections: BTreeMap<String, ConnectionConfig>,
    pub resolver: SecretResolver,
    pub redactor: SecretRedactor,
    pub store: Arc<TursoStore>,
    pub rt_handle: tokio::runtime::Handle,
    pub callbacks: Arc<dyn PanelHostCallbacks>,
}

enum PanelCmd {
    InvokeEvent {
        handler_id: String,
        value_json: Option<String>,
        reply: mpsc::Sender<PanelStateSnapshot>,
    },
    UpdateWorkbench {
        workbench: PanelWorkbenchState,
        reply: mpsc::Sender<PanelStateSnapshot>,
    },
    UpdateViewport {
        viewport: PanelViewportState,
        reply: mpsc::Sender<PanelStateSnapshot>,
    },
    NotifyRunEvent {
        event_json: String,
    },
    SetPaused {
        paused: bool,
    },
    GetSnapshot {
        reply: mpsc::Sender<PanelStateSnapshot>,
    },
    Dispose,
}

/// Thread-safe handle to a single live Workspace Panel QuickJS session.
#[derive(Clone)]
pub struct PanelSessionHandle {
    pub panel_name: String,
    tx: Sender<PanelCmd>,
    latest: Arc<Mutex<PanelStateSnapshot>>,
    paused: Arc<AtomicBool>,
    paused_since: Arc<Mutex<Option<Instant>>>,
    run_event_filters: Arc<RwLock<Vec<PanelRunEventRule>>>,
}

impl PanelSessionHandle {
    /// Starts a live QuickJS runtime thread for `bundle`, mounts `export default`, and waits for initial snapshot.
    pub fn spawn(
        bundle: PanelBundleSpec,
        deps: PanelRuntimeDeps,
        initial_workbench: PanelWorkbenchState,
    ) -> Self {
        Self::spawn_with_viewport(bundle, deps, initial_workbench, PanelViewportState::default())
    }

    /// Starts a live QuickJS runtime thread for `bundle` with initial host viewport dimensions & detached status.
    pub fn spawn_with_viewport(
        bundle: PanelBundleSpec,
        deps: PanelRuntimeDeps,
        initial_workbench: PanelWorkbenchState,
        initial_viewport: PanelViewportState,
    ) -> Self {
        let panel_name = bundle.meta.name.clone();
        let epoch = next_panel_epoch();
        let initial_snap = PanelStateSnapshot {
            panel_name: panel_name.clone(),
            epoch,
            revision: 0,
            mounted: false,
            paused: false,
            root: None,
            error: None,
            logs: Vec::new(),
            nav_commands: Vec::new(),
        };
        let latest = Arc::new(Mutex::new(initial_snap));
        let paused = Arc::new(AtomicBool::new(false));
        let paused_since = Arc::new(Mutex::new(None));
        let run_event_filters = Arc::new(RwLock::new(Vec::new()));
        let (tx, rx) = mpsc::channel::<PanelCmd>();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        let latest_bg = latest.clone();
        let paused_bg = paused.clone();
        let filters_bg = run_event_filters.clone();
        let name_bg = panel_name.clone();
        std::thread::Builder::new()
            .name(format!("marklet-panel-{name_bg}"))
            .spawn(move || {
                run_panel_thread(
                    bundle,
                    deps,
                    epoch,
                    initial_workbench,
                    initial_viewport,
                    rx,
                    latest_bg,
                    paused_bg,
                    filters_bg,
                    ready_tx,
                );
            })
            .expect("spawn panel thread");

        let _ = ready_rx.recv_timeout(Duration::from_millis(PANEL_CALL_BUDGET_MS + 500));
        Self {
            panel_name,
            tx,
            latest,
            paused,
            paused_since,
            run_event_filters,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Returns how long this panel has been continuously paused, or `None` when active.
    pub fn paused_duration(&self) -> Option<Duration> {
        if !self.is_paused() {
            return None;
        }
        self.paused_since
            .lock()
            .ok()
            .and_then(|g| g.map(|started| started.elapsed()))
    }

    /// Returns whether the panel currently has at least one `ctx.onRunEvent` subscriber.
    pub fn has_run_event_listeners(&self) -> bool {
        self.run_event_filters
            .read()
            .map(|g| !g.is_empty())
            .unwrap_or(false)
    }

    /// Evaluates whether `evt` should be serialized and dispatched to this panel's QuickJS runtime.
    pub fn accepts_run_event(&self, evt: &RunEvent) -> bool {
        self.run_event_filters
            .read()
            .map(|rules| rules.iter().any(|rule| rule.matches(evt)))
            .unwrap_or(false)
    }

    pub fn latest_snapshot(&self) -> PanelStateSnapshot {
        self.latest.lock().expect("panel snapshot mutex").clone()
    }

    pub async fn invoke_event(
        &self,
        handler_id: String,
        value_json: Option<String>,
    ) -> Result<PanelStateSnapshot, String> {
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(PanelCmd::InvokeEvent {
                handler_id,
                value_json,
                reply: reply_tx,
            })
            .map_err(|_| "panel session closed".to_string())?;
            reply_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "panel event invocation timed out".to_string())
        })
        .await
        .map_err(|e| format!("panel task failed: {e}"))?
    }

    pub async fn update_workbench(&self, workbench: PanelWorkbenchState) -> Result<PanelStateSnapshot, String> {
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(PanelCmd::UpdateWorkbench {
                workbench,
                reply: reply_tx,
            })
            .map_err(|_| "panel session closed".to_string())?;
            reply_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "panel workbench update timed out".to_string())
        })
        .await
        .map_err(|e| format!("panel task failed: {e}"))?
    }

    pub async fn update_viewport(&self, viewport: PanelViewportState) -> Result<PanelStateSnapshot, String> {
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(PanelCmd::UpdateViewport {
                viewport,
                reply: reply_tx,
            })
            .map_err(|_| "panel session closed".to_string())?;
            reply_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "panel viewport update timed out".to_string())
        })
        .await
        .map_err(|e| format!("panel task failed: {e}"))?
    }

    pub async fn get_snapshot(&self) -> Result<PanelStateSnapshot, String> {
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(PanelCmd::GetSnapshot { reply: reply_tx })
                .map_err(|_| "panel session closed".to_string())?;
            reply_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "panel snapshot read timed out".to_string())
        })
        .await
        .map_err(|e| format!("panel task failed: {e}"))?
    }

    pub fn notify_run_event(&self, event_json: String) {
        let _ = self.tx.send(PanelCmd::NotifyRunEvent { event_json });
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        if let Ok(mut g) = self.paused_since.lock() {
            if paused {
                if g.is_none() {
                    *g = Some(Instant::now());
                }
            } else {
                *g = None;
            }
        }
        let _ = self.tx.send(PanelCmd::SetPaused { paused });
    }

    pub fn dispose(&self) {
        let _ = self.tx.send(PanelCmd::Dispose);
    }
}

struct PanelModuleResolver {
    edges: HashMap<(String, String), String>,
}

impl Resolver for PanelModuleResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &rquickjs::Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<String> {
        if matches!(name, "nsh" | "marklet:ui") || is_allowed_std_module(name) {
            return Ok(name.to_string());
        }
        if let Some(target) = self.edges.get(&(base.to_string(), name.to_string())) {
            return Ok(target.clone());
        }
        Err(rquickjs::Error::new_resolving_message(
            base,
            name,
            "module is not permitted in Workspace Panel sandbox",
        ))
    }
}

fn panel_bootstrap_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| compile_module_bytecode("marklet:panel_bootstrap.js", PANEL_BOOTSTRAP_JS))
}

fn nsh_module_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| compile_module_bytecode("nsh", NSH_VIRTUAL_MODULE_JS))
}

fn ui_module_bytecode() -> &'static [u8] {
    static BC: OnceLock<Vec<u8>> = OnceLock::new();
    BC.get_or_init(|| compile_module_bytecode("marklet:ui", UI_VIRTUAL_MODULE_JS))
}

struct PanelModuleLoader {
    modules: HashMap<String, String>,
}

impl Loader for PanelModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &rquickjs::Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<Module<'js, rquickjs::module::Declared>> {
        if name == "nsh" {
            // SAFETY: compiled in-process via `compile_module_bytecode`.
            return unsafe { Module::load(ctx.clone(), nsh_module_bytecode()) };
        }
        if name == "marklet:ui" {
            // SAFETY: compiled in-process via `compile_module_bytecode`.
            return unsafe { Module::load(ctx.clone(), ui_module_bytecode()) };
        }
        if name.starts_with("marklet:std/") {
            return load_std_module(ctx, name);
        }
        let Some(src) = self.modules.get(name) else {
            return Err(rquickjs::Error::new_loading_message(
                name,
                "panel module not found",
            ));
        };
        Module::declare(ctx.clone(), name, src.as_str())
    }
}

fn format_qjs_error(_qctx: &rquickjs::Ctx<'_>, e: rquickjs::CaughtError<'_>) -> String {
    match e {
        rquickjs::CaughtError::Exception(exc) => exc
            .message()
            .unwrap_or_else(|| format!("{exc:?}"))
            + &exc
                .stack()
                .map(|s| {
                    let t = s.trim();
                    if t.is_empty() {
                        String::new()
                    } else {
                        format!("\n{t}")
                    }
                })
                .unwrap_or_default(),
        other => format!("{other:?}"),
    }
}

fn run_panel_thread(
    bundle: PanelBundleSpec,
    deps: PanelRuntimeDeps,
    epoch: u64,
    initial_workbench: PanelWorkbenchState,
    initial_viewport: PanelViewportState,
    rx: Receiver<PanelCmd>,
    latest: Arc<Mutex<PanelStateSnapshot>>,
    paused_flag: Arc<AtomicBool>,
    run_event_filters: Arc<RwLock<Vec<PanelRunEventRule>>>,
    ready_tx: Sender<()>,
) {
    crate::ensure_tls_provider();
    let panel_name = bundle.meta.name.clone();
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let revision: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    let call_deadline: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let aborted_flag = Arc::new(AtomicBool::new(false));
    let mut paused = false;

    let publish_error = |err_msg: String, paused: bool| {
        let clean = deps.redactor.redact_str(&err_msg);
        let rev = {
            let mut r = revision.lock().expect("rev");
            *r += 1;
            *r
        };
        let log_vec = logs.lock().map(|g| g.clone()).unwrap_or_default();
        let snap = PanelStateSnapshot {
            panel_name: panel_name.clone(),
            epoch,
            revision: rev,
            mounted: false,
            paused,
            root: None,
            error: Some(clean),
            logs: log_vec,
            nav_commands: Vec::new(),
        };
        *latest.lock().expect("latest mutex") = snap.clone();
        deps.callbacks
            .on_snapshot_updated(deps.workspace_id.clone(), panel_name.clone(), rev);
        snap
    };

    let rt = match Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            publish_error(format!("failed to init QuickJS runtime: {e}"), paused);
            let _ = ready_tx.send(());
            return;
        }
    };
    rt.set_memory_limit(PANEL_MEMORY_LIMIT_BYTES);
    rt.set_loader(
        PanelModuleResolver {
            edges: bundle.edges.clone(),
        },
        PanelModuleLoader {
            modules: bundle.modules.clone(),
        },
    );

    {
        let dl = call_deadline.clone();
        let af = aborted_flag.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            if af.load(Ordering::Relaxed) {
                return true;
            }
            if let Ok(g) = dl.lock()
                && let Some(deadline) = *g
                && Instant::now() >= deadline
            {
                return true;
            }
            false
        })));
    }

    let timer_state = Arc::new(SandboxTimerState::new(aborted_flag.clone()));
    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => {
            publish_error(format!("failed to init QuickJS context: {e}"), paused);
            let _ = ready_tx.send(());
            return;
        }
    };

    crate::ensure_tls_provider();
    let declared_conns: HashSet<String> = bundle.meta.connections.iter().cloned().collect();
    let widget_cb = deps.callbacks.clone();
    let bridge_deps = Arc::new(SandboxBridgeDeps {
        tool_name: format!("panel:{panel_name}"),
        tool_require_approval: false,
        declared_connections: declared_conns,
        force_read_only: true,
        connections: deps.connections.clone(),
        workspace_dir: deps.workspace_dir.clone(),
        workspace_id: deps.workspace_id.clone(),
        workspace_config: deps.workspace_config.clone(),
        marklet_home: deps.marklet_home.clone(),
        models: BTreeMap::new(),
        http_client: crate::registry::ts_http::shared_http_client(),
        resolver: deps.resolver.clone(),
        redactor: deps.redactor.clone(),
        store: Some(deps.store.clone()),
        sandbox: None,
        collector: Arc::new(crate::registry::connections::ToolCallCollector::standalone()),
        widget_change_hook: Some(Arc::new(move |ws_id, wid| {
            widget_cb.on_widget_updated(ws_id.to_string(), wid.map(str::to_string));
        })),
        rt_handle: deps.rt_handle.clone(),
    });

    let Some(entry_js) = bundle.modules.get(&bundle.entry_id).cloned() else {
        publish_error("internal error: panel bundle missing entrypoint".to_string(), paused);
        let _ = ready_tx.send(());
        return;
    };

    let wb_json = serde_json::to_string(&initial_workbench).unwrap_or_else(|_| "{}".into());
    let vp_json = serde_json::to_string(&initial_viewport).unwrap_or_else(|_| "{}".into());

    let allowed_hosts = bundle.meta.allowed_hosts.clone();
    let deadline_clone = call_deadline.clone();

    *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
    let init_res = ctx.with(|qctx| -> Result<(), String> {
        let globals = qctx.globals();

        globals
            .set(
                "__marklet_hash",
                Function::new(qctx.clone(), |a: String, t: String| compute_hash(&a, &t))
                    .catch(&qctx)
                    .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let logs_ref = logs.clone();
        globals
            .set(
                "__marklet_log",
                Function::new(qctx.clone(), move |line: String| {
                    if let Ok(mut g) = logs_ref.lock() {
                        if g.len() >= 128 {
                            g.remove(0);
                        }
                        g.push(line);
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let filters_ref = run_event_filters.clone();
        globals
            .set(
                "__marklet_panel_set_run_event_filters",
                Function::new(qctx.clone(), move |rules_json: String| {
                    let parsed = serde_json::from_str::<Vec<PanelRunEventRule>>(&rules_json)
                        .unwrap_or_default();
                    if let Ok(mut g) = filters_ref.write() {
                        *g = parsed;
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let rt_h = deps.rt_handle.clone();
        let hosts_copy = allowed_hosts.clone();
        globals
            .set(
                "__marklet_http_request",
                Function::new(qctx.clone(), move |req_json: String| -> String {
                    let deadline = Instant::now() + Duration::from_millis(10_000);
                    execute_sandbox_http_bridge_json(&req_json, &[], &hosts_copy, &rt_h, deadline)
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        // Runs & Workflows bridges
        let store_runs = deps.store.clone();
        let ws_id_runs = deps.workspace_id.clone();
        let rt_runs = deps.rt_handle.clone();
        let red_runs = deps.redactor.clone();
        globals
            .set(
                "__marklet_panel_list_runs",
                Function::new(qctx.clone(), move |opts_json: String| -> String {
                    let opts: Value = serde_json::from_str(&opts_json).unwrap_or(Value::Null);
                    let limit = opts
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(20)
                        .clamp(1, 50) as usize;
                    let status = opts.get("status").and_then(|v| v.as_str());
                    let workflow_name = opts
                        .get("workflow")
                        .or_else(|| opts.get("workflowName"))
                        .and_then(|v| v.as_str());
                    let origin = opts.get("origin").and_then(|v| v.as_str());
                    let include_debug = opts
                        .get("includeDebug")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let res = rt_runs.block_on(store_runs.list_runs_with_filter(&RunListFilter {
                        workspace_id: Some(ws_id_runs.as_str()),
                        workflow_name,
                        status,
                        source: None,
                        origin,
                        include_debug,
                        top_level: true,
                        hide_empty: false,
                        query: None,
                        limit,
                        ..Default::default()
                    }));
                    match res {
                        Ok(rows) => {
                            let mapped: Vec<Value> = rows
                                .into_iter()
                                .map(|r| {
                                    let out = r.final_output.map(|s| red_runs.redact_str(&s));
                                    json!({
                                        "traceId": r.trace_id,
                                        "workflowName": r.workflow_name,
                                        "status": r.status.as_str(),
                                        "origin": r.origin.kind,
                                        "startedAt": r.started_at,
                                        "finishedAt": r.finished_at,
                                        "totalTokens": r.total_tokens.total_tokens,
                                        "latencyMs": r.latency_ms,
                                        "finalOutput": out,
                                    })
                                })
                                .collect();
                            json!({ "ok": true, "data": mapped }).to_string()
                        }
                        Err(e) => json!({ "ok": false, "error": red_runs.redact_str(&e) }).to_string(),
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let store_get = deps.store.clone();
        let rt_get = deps.rt_handle.clone();
        let red_get = deps.redactor.clone();
        globals
            .set(
                "__marklet_panel_get_run",
                Function::new(qctx.clone(), move |trace_id: String| -> String {
                    match rt_get.block_on(store_get.get_run_detail(trace_id.trim())) {
                        Ok(Some(detail)) => {
                            let val = serde_json::to_value(&detail).unwrap_or(Value::Null);
                            json!({ "ok": true, "data": red_get.redact_json(&val) }).to_string()
                        }
                        Ok(None) => json!({ "ok": true, "data": Value::Null }).to_string(),
                        Err(e) => json!({ "ok": false, "error": red_get.redact_str(&e) }).to_string(),
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let cb_wf = deps.callbacks.clone();
        let ws_wf = deps.workspace_id.clone();
        let rt_wf = deps.rt_handle.clone();
        let red_wf = deps.redactor.clone();
        globals
            .set(
                "__marklet_panel_list_workflows",
                Function::new(qctx.clone(), move || -> String {
                    match rt_wf.block_on(cb_wf.list_workflows(ws_wf.clone())) {
                        Ok(list) => json!({ "ok": true, "data": list }).to_string(),
                        Err(e) => json!({ "ok": false, "error": red_wf.redact_str(&e) }).to_string(),
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let cb_start = deps.callbacks.clone();
        let ws_start = deps.workspace_id.clone();
        let pname_start = panel_name.clone();
        let rt_start = deps.rt_handle.clone();
        let red_start = deps.redactor.clone();
        globals
            .set(
                "__marklet_panel_start_workflow",
                Function::new(qctx.clone(), move |req_json: String| -> String {
                    let req: Value = serde_json::from_str(&req_json).unwrap_or(Value::Null);
                    let Some(wf_name) = req
                        .get("workflowName")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return json!({ "ok": false, "error": "workflowName is required" }).to_string();
                    };
                    let input = req.get("input").cloned().unwrap_or_else(|| json!({}));
                    let conv_key = req
                        .get("conversation")
                        .and_then(|c| c.get("key").or(Some(c)))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    match rt_start.block_on(cb_start.start_workflow_run(
                        ws_start.clone(),
                        pname_start.clone(),
                        wf_name.to_string(),
                        input,
                        conv_key,
                    )) {
                        Ok(rec) => json!({ "ok": true, "data": red_start.redact_json(&rec) }).to_string(),
                        Err(e) => json!({ "ok": false, "error": red_start.redact_str(&e) }).to_string(),
                    }
                })
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?,
            )
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        register_web_globals_natives(&qctx, timer_state.clone())
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;
        register_std_natives(
            &qctx,
            &deps.workspace_config.timezone,
            deps.workspace_config.week_start,
        )
        .catch(&qctx)
        .map_err(|e| format_qjs_error(&qctx, e))?;
        register_conn_kv_natives(&qctx, bridge_deps)
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        eval_cached_module_bytecode(
            &qctx,
            sandbox_fetch_prelude_bytecode(),
            "marklet:panel_http.js",
        )?;
        eval_cached_module_bytecode(
            &qctx,
            sandbox_web_globals_prelude_bytecode(),
            "marklet:panel_web_globals.js",
        )?;
        eval_cached_module_bytecode(&qctx, panel_bootstrap_bytecode(), "marklet:panel_bootstrap.js")?;
        let init_panel: Function = globals
            .get("__marklet_init_panel")
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;
        init_panel
            .call::<_, ()>((panel_name.as_str(), wb_json.as_str(), vp_json.as_str()))
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;

        let declared = Module::declare(qctx.clone(), bundle.entry_id.as_str(), entry_js.as_str())
            .catch(&qctx)
            .map_err(|e| format!("panel syntax/module error: {}", format_qjs_error(&qctx, e)))?;
        let (evaluated, mod_promise) = declared
            .eval()
            .catch(&qctx)
            .map_err(|e| format!("panel evaluation error: {}", format_qjs_error(&qctx, e)))?;
        let ns = evaluated
            .namespace()
            .catch(&qctx)
            .map_err(|e| format!("panel namespace error: {}", format_qjs_error(&qctx, e)))?;
        let mount_fn: Function = globals
            .get("__marklet_panel_mount")
            .catch(&qctx)
            .map_err(|e| format_qjs_error(&qctx, e))?;
        mount_fn
            .call::<_, ()>((mod_promise, ns))
            .catch(&qctx)
            .map_err(|e| format!("panel mount error: {}", format_qjs_error(&qctx, e)))?;
        Ok(())
    });
    *deadline_clone.lock().unwrap_or_else(|e| e.into_inner()) = None;

    if let Err(e) = init_res {
        publish_error(e, paused);
        let _ = ready_tx.send(());
        return;
    }

    let drain_and_publish = |force: bool, paused_val: bool, notify_host: bool| -> PanelStateSnapshot {
        *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
        while rt.is_job_pending() {
            if let Err(e) = rt.execute_pending_job() {
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let detail = ctx.with(|qctx| {
                    let val = qctx.catch();
                    if let Some(exc) = val.as_exception() {
                        let msg = exc.message().unwrap_or_else(|| format!("{exc:?}"));
                        let stack = exc.stack().unwrap_or_default();
                        if stack.trim().is_empty() {
                            msg
                        } else {
                            format!("{msg}\n{}", stack.trim())
                        }
                    } else if !val.is_undefined() && !val.is_null() {
                        format!("{val:?}")
                    } else {
                        format!("{e:?}")
                    }
                });
                return publish_error(
                    format!("panel async error or timeout: {detail}"),
                    paused_val,
                );
            }
        }
        let consume_res: Result<Option<String>, String> = ctx.with(|qctx| {
            let fn_consume: Function = qctx
                .globals()
                .get("__marklet_panel_consume_snapshot")
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?;
            let raw: Option<String> = fn_consume
                .call((force,))
                .catch(&qctx)
                .map_err(|e| format_qjs_error(&qctx, e))?;
            Ok(raw)
        });
        *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;

        match consume_res {
            Err(e) => publish_error(e, paused_val),
            Ok(None) => latest.lock().expect("latest").clone(),
            Ok(Some(raw_json)) => {
                #[derive(serde::Deserialize)]
                struct RawSnap {
                    root: PanelUiNode,
                    #[serde(default)]
                    nav_commands: Vec<PanelNavCommand>,
                }
                match serde_json::from_str::<RawSnap>(&raw_json) {
                    Ok(parsed) => {
                        let rev = {
                            let mut r = revision.lock().expect("rev");
                            *r += 1;
                            *r
                        };
                        let log_vec = logs.lock().map(|g| g.clone()).unwrap_or_default();
                        let snap = {
                            let mut g = latest.lock().expect("latest");
                            let mut nav_commands = std::mem::take(&mut g.nav_commands);
                            nav_commands.extend(parsed.nav_commands);
                            let snap = PanelStateSnapshot {
                                panel_name: panel_name.clone(),
                                epoch,
                                revision: rev,
                                mounted: true,
                                paused: paused_val,
                                root: Some(parsed.root),
                                error: None,
                                logs: log_vec,
                                nav_commands,
                            };
                            *g = snap.clone();
                            snap
                        };
                        if notify_host {
                            deps.callbacks.on_snapshot_updated(
                                deps.workspace_id.clone(),
                                panel_name.clone(),
                                rev,
                            );
                        }
                        snap
                    }
                    Err(e) => publish_error(format!("panel snapshot decode error: {e}"), paused_val),
                }
            }
        }
    };

    // Perform initial mount & flush microtasks
    drain_and_publish(true, paused, false);
    let _ = ready_tx.send(());

    let flush_due_timers = |paused_val: bool| -> bool {
        if paused_val {
            return false;
        }
        let due_ids = timer_state.take_due(Instant::now());
        if !due_ids.is_empty() {
            *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
            let timer_res = ctx.with(|qctx| -> Result<(), String> {
                let fire_fn: Function = qctx
                    .globals()
                    .get("__marklet_fire_timer")
                    .catch(&qctx)
                    .map_err(|e| format_qjs_error(&qctx, e))?;
                for id in due_ids {
                    fire_fn
                        .call::<_, ()>((id,))
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))?;
                }
                Ok(())
            });
            *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if let Err(e) = timer_res {
                publish_error(e, paused_val);
            } else {
                drain_and_publish(false, paused_val, true);
            }
            return true;
        } else if rt.is_job_pending() {
            drain_and_publish(false, paused_val, true);
            return true;
        }
        false
    };

    let mut events_since_gc: u32 = 0;
    let mut last_gc_at = Instant::now();
    let mut last_activity_at = Instant::now();

    loop {
        let mut waiting_for_idle_gc = false;
        let next_msg = if paused {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else if rt.is_job_pending() {
            rx.recv_timeout(Duration::from_millis(2))
        } else {
            let timer_wait = timer_state
                .next_wakeup()
                .map(|tw| tw.saturating_duration_since(Instant::now()));
            let idle_gc_wait = if events_since_gc > 0 {
                Some(PANEL_IDLE_GC_TIMEOUT.saturating_sub(last_activity_at.elapsed()))
            } else {
                None
            };
            match (timer_wait, idle_gc_wait) {
                (Some(tw), Some(gw)) => {
                    if gw <= tw {
                        waiting_for_idle_gc = true;
                        rx.recv_timeout(gw)
                    } else {
                        rx.recv_timeout(tw)
                    }
                }
                (Some(tw), None) => rx.recv_timeout(tw),
                (None, Some(gw)) => {
                    waiting_for_idle_gc = true;
                    rx.recv_timeout(gw)
                }
                (None, None) => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            }
        };

        match next_msg {
            Ok(PanelCmd::Dispose) => {
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_millis(500));
                ctx.with(|qctx| {
                    if let Ok(cb) = qctx.globals().get::<_, Function>("__marklet_panel_dispose") {
                        let _ = cb.call::<_, ()>(());
                    }
                });
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Ok(mut g) = run_event_filters.write() {
                    g.clear();
                }
                aborted_flag.store(true, Ordering::SeqCst);
                break;
            }
            Ok(PanelCmd::SetPaused { paused: next_paused }) => {
                let was_paused = paused;
                paused = next_paused;
                paused_flag.store(paused, Ordering::Relaxed);
                {
                    let mut g = latest.lock().expect("latest");
                    g.paused = paused;
                }
                if paused && !was_paused {
                    rt.run_gc();
                    events_since_gc = 0;
                    last_gc_at = Instant::now();
                }
            }
            Ok(PanelCmd::InvokeEvent {
                handler_id,
                value_json,
                reply,
            }) => {
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
                let call_res = ctx.with(|qctx| -> Result<(), String> {
                    let fn_invoke: Function = qctx
                        .globals()
                        .get("__marklet_panel_invoke")
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))?;
                    fn_invoke
                        .call::<_, ()>((handler_id, value_json.unwrap_or_default()))
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))
                });
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let snap = match call_res {
                    Err(e) => publish_error(e, paused),
                    Ok(()) => {
                        drain_and_publish(false, paused, false);
                        let mut g = latest.lock().expect("latest");
                        let snap = g.clone();
                        g.nav_commands.clear();
                        snap
                    }
                };
                events_since_gc = events_since_gc.saturating_add(1);
                last_activity_at = Instant::now();
                let _ = reply.send(snap);
            }
            Ok(PanelCmd::UpdateWorkbench { workbench, reply }) => {
                let wb_str = serde_json::to_string(&workbench).unwrap_or_else(|_| "{}".into());
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
                let call_res = ctx.with(|qctx| -> Result<(), String> {
                    let fn_wb: Function = qctx
                        .globals()
                        .get("__marklet_panel_update_workbench")
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))?;
                    fn_wb
                        .call::<_, ()>((wb_str,))
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))
                });
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let snap = match call_res {
                    Err(e) => publish_error(e, paused),
                    Ok(()) => drain_and_publish(false, paused, false),
                };
                events_since_gc = events_since_gc.saturating_add(1);
                last_activity_at = Instant::now();
                let _ = reply.send(snap);
            }
            Ok(PanelCmd::UpdateViewport { viewport, reply }) => {
                let vp_str = serde_json::to_string(&viewport).unwrap_or_else(|_| "{}".into());
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
                let call_res = ctx.with(|qctx| -> Result<(), String> {
                    let fn_vp: Function = qctx
                        .globals()
                        .get("__marklet_panel_update_viewport")
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))?;
                    fn_vp
                        .call::<_, ()>((vp_str,))
                        .catch(&qctx)
                        .map_err(|e| format_qjs_error(&qctx, e))
                });
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let snap = match call_res {
                    Err(e) => publish_error(e, paused),
                    Ok(()) => drain_and_publish(false, paused, false),
                };
                events_since_gc = events_since_gc.saturating_add(1);
                last_activity_at = Instant::now();
                let _ = reply.send(snap);
            }
            Ok(PanelCmd::NotifyRunEvent { event_json }) => {
                if !paused {
                    *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(Instant::now() + Duration::from_millis(PANEL_CALL_BUDGET_MS));
                    let needs_drain = ctx.with(|qctx| {
                        if let Ok(fn_evt) =
                            qctx.globals().get::<_, Function>("__marklet_panel_notify_run_event")
                        {
                            fn_evt.call::<_, bool>((event_json,)).unwrap_or(true)
                        } else {
                            false
                        }
                    });
                    *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    if needs_drain || rt.is_job_pending() {
                        drain_and_publish(false, paused, true);
                    }
                    events_since_gc = events_since_gc.saturating_add(1);
                    last_activity_at = Instant::now();
                }
            }
            Ok(PanelCmd::GetSnapshot { reply }) => {
                if flush_due_timers(paused) {
                    events_since_gc = events_since_gc.saturating_add(1);
                    last_activity_at = Instant::now();
                }
                let mut g = latest.lock().expect("latest");
                let snap = g.clone();
                g.nav_commands.clear();
                let _ = reply.send(snap);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_millis(500));
                ctx.with(|qctx| {
                    if let Ok(cb) = qctx.globals().get::<_, Function>("__marklet_panel_dispose") {
                        let _ = cb.call::<_, ()>(());
                    }
                });
                *call_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Ok(mut g) = run_event_filters.write() {
                    g.clear();
                }
                aborted_flag.store(true, Ordering::SeqCst);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if waiting_for_idle_gc && !paused && !rt.is_job_pending() && events_since_gc > 0 {
                    rt.run_gc();
                    events_since_gc = 0;
                    last_gc_at = Instant::now();
                }
            }
        }

        if flush_due_timers(paused) {
            events_since_gc = events_since_gc.saturating_add(1);
            last_activity_at = Instant::now();
        }

        if !paused
            && !rt.is_job_pending()
            && events_since_gc >= PANEL_GC_EVENT_INTERVAL
            && last_gc_at.elapsed() >= PANEL_GC_MIN_INTERVAL
        {
            rt.run_gc();
            events_since_gc = 0;
            last_gc_at = Instant::now();
        }
    }
}
