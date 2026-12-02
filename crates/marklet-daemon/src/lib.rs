pub mod routes;
pub mod services;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use chrono::{Duration as ChronoDuration, Local, TimeZone, Utc};
use marklet_core::config::models::{
    config_to_entry, load_default_model_for_workspace, load_models_for_workspace,
    load_workspace_models_file, parse_models_yaml, serialize_models_yaml, validate_model_entry,
    ModelConfig, ModelProviderKind, PricingCurrency,
};
use marklet_core::config::schedule::{
    cron_matches, effective_rule_input, evaluate_schedule_at, parse_schedule,
    preview_next_fires_with_last_fire, NormalizedSchedule, NormalizedScheduleRule,
    ScheduleFirePreview, ScheduleKind, WorkflowScheduleInput,
};
use marklet_core::config::schedules::{
    load_schedules_file, parse_schedules_yaml, serialize_schedules_yaml, ManagedServiceConfig,
    ScheduledJobConfig, ScheduledJobTarget, SchedulesYamlFile,
};
use marklet_core::config::secrets::{extract_env_var_names, SecretRedactor, SecretResolver};
use marklet_core::config::template::{render_tool_args, RunContext};
use marklet_core::config::tools::{
    list_tool_config_files, load_single_tools_file, load_tools_file, parse_tools_yaml,
    read_single_tools_file, serialize_tools_yaml, validate_rel_tool_config_path,
    validate_tools_diagnostics, write_single_tools_file, McpServerConfig, ToolConfig, ToolType,
    ToolsYamlFile, TsRuntime,
};
use marklet_core::config::workflow::{
    collect_workspace_workflow_names, collect_workspace_workflows, compile_trigger_glob,
    expand_tilde_path, infer_input_fields_with_workspace, parse_workflow_markdown,
    validate_workflow_with_options, DiagnosticSeverity, InferredInputField, ParsedWorkflow,
    TokenBudgetStatus, TriggerGlobRegex, WorkflowDiagnostic, WorkflowValidationOptions,
};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::{
    ApprovalRequestRecord, RunEvent, RunOrigin, RunRecord, RunStatus, StepExecutionRecord,
};
use marklet_core::engine::runner::{
    apply_input_defaults, check_workflow_token_budget, evaluate_workflow_token_budget,
    execute_workflow_run_with_origin, validate_run_input, ExecuteRunParams,
};
use marklet_core::llm::TokenUsage;
use marklet_core::registry::bash::{execute_scheduled_bash_script, ToolExecOutcome};
use marklet_core::registry::mcp::{McpServerState, McpServerStatus};
use marklet_core::registry::ts::execute_ts_tool;
use marklet_core::registry::{ToolRegistry, UnifiedToolInfo};
use marklet_core::store::turso::{
    ActiveRunSummary, DailyStatsPoint, TursoStore, WorkflowUsageStats, WorkspaceRecord,
};
use marklet_core::store::starter::{ensure_starter_workspace, seed_workspace_files};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::services::{ManagedServiceStatus, ServiceManager};

pub const DEFAULT_DAEMON_PORT: u16 = 17890;
pub const DEFAULT_DEV_DAEMON_PORT: u16 = 17891;

/// Return the default daemon port, keeping dev/test separated from production `17890`.
pub fn default_daemon_port() -> u16 {
    if let Some(port) = std::env::var("MARKLET_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
    {
        return port;
    }
    if marklet_core::store::starter::is_dev_or_test_env() {
        DEFAULT_DEV_DAEMON_PORT
    } else {
        DEFAULT_DAEMON_PORT
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub marklet_home: PathBuf,
    pub host: String,
    pub port: u16,
    pub approval_timeout_ms: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            marklet_home: marklet_core::store::starter::default_marklet_home(),
            host: "127.0.0.1".to_string(),
            port: default_daemon_port(),
            approval_timeout_ms: 300_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonDiscovery {
    pub pid: u32,
    pub url: String,
    pub port: u16,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleSummary {
    pub expression: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowSummary {
    pub name: String,
    pub file_name: String,
    pub description: Option<String>,
    pub model: Option<String>,
    pub step_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub inputs: Vec<InferredInputField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default)]
    pub callable_as_tool: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDetail {
    pub name: String,
    pub file_name: String,
    pub raw_markdown: String,
    pub parsed: Option<ParsedWorkflow>,
    pub inputs: Vec<InferredInputField>,
    pub diagnostics: Vec<WorkflowDiagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsOverview {
    pub tools: Vec<UnifiedToolInfo>,
    pub mcp_servers: Vec<McpServerStatus>,
    pub tool_configs: Vec<ToolConfig>,
    pub mcp_server_configs: Vec<McpServerConfig>,
    pub raw_yaml: String,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsOverview {
    pub default: Option<String>,
    pub models: Vec<ModelConfig>,
    pub raw_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageStats {
    pub model: String,
    pub provider: Option<ModelProviderKind>,
    pub calls: usize,
    pub tokens: TokenUsage,
    pub estimated_cost: Option<f64>,
    pub currency: Option<PricingCurrency>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsOverview {
    pub range: String,
    pub scope: String,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub rejected_runs: usize,
    pub cancelled_runs: usize,
    pub running_runs: usize,
    pub waiting_approval_runs: usize,
    pub avg_latency_ms: u64,
    pub tokens: TokenUsage,
    pub estimated_cost_usd: f64,
    pub estimated_cost_cny: f64,
    pub active_runs: Vec<ActiveRunSummary>,
    pub pending_approvals: Vec<ApprovalRequestRecord>,
    pub daily: Vec<DailyStatsPoint>,
    pub by_model: Vec<ModelUsageStats>,
    pub by_workflow: Vec<WorkflowUsageStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleItemKind {
    Workflow,
    Job,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJobsOverview {
    pub jobs: Vec<ScheduledJobConfig>,
    pub services: Vec<ManagedServiceConfig>,
    pub service_statuses: Vec<ManagedServiceStatus>,
    pub raw_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleStatusItem {
    pub kind: ScheduleItemKind,
    pub item_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub target_label: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub expression: String,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub last_run_status: Option<RunStatus>,
    pub last_trace_id: Option<String>,
    pub next_run_at: Option<String>,
    #[serde(default)]
    pub rules: Vec<NormalizedScheduleRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_rule_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_rule_label: Option<String>,
    #[serde(default)]
    pub in_silent_window: bool,
    #[serde(default)]
    pub upcoming_runs: Vec<ScheduleFirePreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_skip_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartRunRequest {
    pub workspace_id: String,
    pub workflow_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub origin: Option<RunOrigin>,
}

fn default_source() -> String {
    "http".to_string()
}

fn normalize_opt_string(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub struct WorkspaceRuntime {
    pub workspace: WorkspaceRecord,
    pub tools_file: ToolsYamlFile,
    pub schedules_file: SchedulesYamlFile,
    pub registry: Arc<ToolRegistry>,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub mcp_reconnect_active: AtomicBool,
}

struct RuntimeReconnectGuard(Arc<WorkspaceRuntime>);

impl Drop for RuntimeReconnectGuard {
    fn drop(&mut self) {
        self.0.mcp_reconnect_active.store(false, Ordering::SeqCst);
    }
}

fn default_mcp_reconnect_interval() -> Duration {
    if let Ok(raw) = std::env::var("MARKLET_MCP_RECONNECT_SECS") {
        if let Ok(secs) = raw.trim().parse::<f64>() {
            if secs.is_finite() && secs > 0.0 {
                return Duration::from_secs_f64(secs.clamp(0.05, 3600.0));
            }
        }
    }
    Duration::from_secs(30)
}

impl WorkspaceRuntime {
    pub fn configured_mcp_servers(&self) -> HashSet<String> {
        self.tools_file
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }
}

pub struct DaemonState {
    pub marklet_home: PathBuf,
    pub store: Arc<TursoStore>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub services: Arc<ServiceManager>,
    pub runtimes: Arc<RwLock<HashMap<String, Arc<WorkspaceRuntime>>>>,
    pub active_runs: AtomicUsize,
    pub running_cancels: RwLock<HashMap<String, CancellationToken>>,
    pub scheduler_last_fire: RwLock<HashMap<(String, String), String>>,
    pub scheduler_last_skip: RwLock<HashMap<(String, String), String>>,
    pub started_at: Instant,
    pub approval_timeout_ms: u64,
    pub listen_url: RwLock<Option<String>>,
    pub mcp_reconnect_interval: Arc<RwLock<Duration>>,
    shutdown_done: Arc<AtomicBool>,
    _watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    _trigger_watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    trigger_watcher_tx: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
    trigger_watcher_rx: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<()>>>>,
    trigger_watcher_started: AtomicBool,
    _scheduler_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl DaemonState {
    pub async fn initialize(config: DaemonConfig) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(&config.marklet_home).map_err(|e| e.to_string())?;
        let db_path = config.marklet_home.join("state.db");
        let store = Arc::new(TursoStore::open(&db_path).await?);
        store.recover_orphaned_runs().await?;
        ensure_starter_workspace(&config.marklet_home, &store).await?;

        let (events_tx, _) = broadcast::channel(512);
        let approval_broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
        let services = Arc::new(ServiceManager::new(events_tx.clone()));

        let (trigger_watcher_tx, trigger_watcher_rx) = tokio::sync::mpsc::unbounded_channel();
        let state = Arc::new(Self {
            marklet_home: config.marklet_home.clone(),
            store,
            events_tx,
            approval_broker,
            services,
            runtimes: Arc::new(RwLock::new(HashMap::new())),
            active_runs: AtomicUsize::new(0),
            running_cancels: RwLock::new(HashMap::new()),
            scheduler_last_fire: RwLock::new(HashMap::new()),
            scheduler_last_skip: RwLock::new(HashMap::new()),
            started_at: Instant::now(),
            approval_timeout_ms: config.approval_timeout_ms,
            listen_url: RwLock::new(None),
            mcp_reconnect_interval: Arc::new(RwLock::new(default_mcp_reconnect_interval())),
            shutdown_done: Arc::new(AtomicBool::new(false)),
            _watcher_stop: RwLock::new(None),
            _trigger_watcher_stop: RwLock::new(None),
            trigger_watcher_tx,
            trigger_watcher_rx: std::sync::Mutex::new(Some(trigger_watcher_rx)),
            trigger_watcher_started: AtomicBool::new(false),
            _scheduler_stop: RwLock::new(None),
        });

        let workspaces = state.store.list_workspaces().await?;
        for ws in workspaces {
            if Path::new(&ws.path).exists() {
                let _ = state.reload_workspace(&ws.id).await;
            }
        }

        state.start_file_watcher().await;
        state.start_trigger_watcher().await;
        if std::env::var("MARKLET_DISABLE_SCHEDULER").ok().as_deref() != Some("1") {
            state.start_scheduler().await;
        }
        Ok(state)
    }

    pub async fn shutdown(&self) {
        if self.shutdown_done.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut sched_stop = self._scheduler_stop.write().await;
            if let Some(tx) = sched_stop.take() {
                let _ = tx.send(());
            }
        }
        {
            let mut watch_stop = self._watcher_stop.write().await;
            if let Some(tx) = watch_stop.take() {
                let _ = tx.send(());
            }
        }
        self.trigger_watcher_started.store(false, Ordering::SeqCst);
        {
            let mut trig_stop = self._trigger_watcher_stop.write().await;
            if let Some(tx) = trig_stop.take() {
                let _ = tx.send(());
            }
        }
        self.services.shutdown_all().await;

        let discovery_path = self.marklet_home.join("daemon.json");
        if let Ok(raw) = std::fs::read_to_string(&discovery_path) {
            if let Ok(info) = serde_json::from_str::<DaemonDiscovery>(&raw) {
                if info.pid == std::process::id() {
                    let _ = std::fs::remove_file(&discovery_path);
                }
            }
        }
    }

    pub async fn start_scheduler(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._scheduler_stop.write().await;
            *guard = Some(stop_tx);
        }

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            // Skip immediate first tick so startup settles cleanly before interval triggers.
            ticker.tick().await;
            let mut last_interval_fire: HashMap<(String, String), Instant> = HashMap::new();
            let mut last_cron_minute: HashMap<(String, String), i64> = HashMap::new();

            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = ticker.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        state
                            .run_scheduler_tick(&mut last_interval_fire, &mut last_cron_minute)
                            .await;
                    }
                }
            }
        });
    }

    async fn run_scheduler_tick(
        self: &Arc<Self>,
        last_interval_fire: &mut HashMap<(String, String), Instant>,
        last_cron_minute: &mut HashMap<(String, String), i64>,
    ) {
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return;
        };
        let now_local = Local::now();
        let minute_key = now_local.timestamp().div_euclid(60);
        let now_inst = Instant::now();

        for ws in workspaces {
            let Ok(rt) = self.ensure_runtime(&ws.id).await else {
                continue;
            };

            let wf_dir = Path::new(&ws.path).join("workflows");
            if wf_dir.exists() {
                let reg_tools = rt.registry.registered_names().await;
                let approval_tools = rt.registry.approval_gated_names().await;
                let tool_output_schemas = rt.registry.tool_output_schemas().await;
                let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
                let avail_wfs = collect_workspace_workflow_names(&wf_dir);
                let wf_contracts = collect_workspace_workflows(&wf_dir);
                let configured_mcp = rt.configured_mcp_servers();
                if let Ok(entries) = std::fs::read_dir(&wf_dir) {
                    for entry in entries.flatten() {
                        if entry.path().extension().and_then(|x| x.to_str()) != Some("md") {
                            continue;
                        }
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let Ok(parsed) = parse_workflow_markdown(&raw) else {
                            continue;
                        };
                        let Some(sched) = &parsed.schedule else {
                            continue;
                        };
                        if !sched.enabled {
                            continue;
                        }
                        let diags = validate_workflow_with_options(
                            &parsed,
                            &WorkflowValidationOptions {
                                registered_tools: Some(&reg_tools),
                                approval_gated_tools: Some(&approval_tools),
                                registered_models: Some(&reg_models),
                                default_model: rt.default_model.as_deref(),
                                available_workflows: Some(&avail_wfs),
                                configured_mcp_servers: Some(&configured_mcp),
                                workflow_contracts: Some(&wf_contracts),
                                tool_output_schemas: Some(&tool_output_schemas),
                                workspace_dir: Some(Path::new(&ws.path)),
                            },
                        );
                        if diags.iter().any(|d| d.severity == DiagnosticSeverity::Error) {
                            continue;
                        }

                        let key = (ws.id.clone(), format!("wf:{}", parsed.name));
                        let Some(active_rule_idx) = check_multi_rule_schedule_due(
                            sched,
                            &key,
                            now_inst,
                            &now_local,
                            minute_key,
                            last_interval_fire,
                            last_cron_minute,
                        ) else {
                            continue;
                        };

                        // Prevent overlapping scheduled runs of the same workflow when already active or waiting approval.
                        if self.has_inflight_run(&ws.id, &parsed.name).await {
                            continue;
                        }

                        if let Some(budget) = &parsed.token_budget {
                            if let Err(reason) = check_workflow_token_budget(
                                &self.store,
                                &ws.id,
                                &parsed.name,
                                budget,
                                None,
                                0,
                            )
                            .await
                            {
                                {
                                    let mut guard = self.scheduler_last_fire.write().await;
                                    guard.insert(key.clone(), Utc::now().to_rfc3339());
                                }
                                {
                                    let mut skip_guard = self.scheduler_last_skip.write().await;
                                    skip_guard.insert(key.clone(), reason);
                                }
                                continue;
                            }
                        }

                        {
                            let mut skip_guard = self.scheduler_last_skip.write().await;
                            skip_guard.remove(&key);
                        }
                        {
                            let mut guard = self.scheduler_last_fire.write().await;
                            guard.insert(key.clone(), Utc::now().to_rfc3339());
                        }

                        let state_c = Arc::clone(self);
                        let req = StartRunRequest {
                            workspace_id: ws.id.clone(),
                            workflow_name: parsed.name.clone(),
                            input: effective_rule_input(sched, active_rule_idx),
                            session_id: None,
                            source: "schedule".to_string(),
                            origin: None,
                        };
                        tokio::spawn(async move {
                            let _ = state_c.start_run(req).await;
                        });
                    }
                }
            }

            // Scheduled standalone scripts & tool jobs from config/schedules.yaml
            for job in &rt.schedules_file.jobs {
                if !job.enabled {
                    continue;
                }
                let Ok(mut sched) = parse_schedule(&job.schedule) else {
                    continue;
                };
                sched.enabled = job.enabled;
                let key = (ws.id.clone(), format!("job:{}", job.id));
                if check_multi_rule_schedule_due(
                    &sched,
                    &key,
                    now_inst,
                    &now_local,
                    minute_key,
                    last_interval_fire,
                    last_cron_minute,
                )
                .is_none()
                {
                    continue;
                }

                let run_wf_name = format!("job:{}", job.id);
                if !job.allow_overlap && self.has_inflight_run(&ws.id, &run_wf_name).await {
                    continue;
                }

                {
                    let mut guard = self.scheduler_last_fire.write().await;
                    guard.insert(key.clone(), Utc::now().to_rfc3339());
                }

                let state_c = Arc::clone(self);
                let ws_id = ws.id.clone();
                let job_id = job.id.clone();
                tokio::spawn(async move {
                    let _ = state_c
                        .start_scheduled_job_run(&ws_id, &job_id, "schedule")
                        .await;
                });
            }
        }
    }

    async fn has_inflight_run(&self, workspace_id: &str, workflow_name: &str) -> bool {
        self.store
            .list_runs(Some(workspace_id), None, None, 50)
            .await
            .unwrap_or_default()
            .into_iter()
            .any(|r| {
                r.workflow_name == workflow_name
                    && matches!(
                        r.status,
                        RunStatus::Running | RunStatus::WaitingApproval | RunStatus::WaitingInput
                    )
            })
    }

    pub async fn start_file_watcher(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._watcher_stop.write().await;
            *guard = Some(stop_tx);
        }

        let (fs_tx, mut fs_rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
        let watcher_res = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(evt) = res {
                match evt.kind {
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) => {
                        for p in evt.paths {
                            let _ = fs_tx.send(p);
                        }
                    }
                    _ => {}
                }
            }
        });

        let Ok(mut watcher) = watcher_res else {
            return;
        };

        if let Ok(workspaces) = self.store.list_workspaces().await {
            for ws in workspaces {
                let p = PathBuf::from(&ws.path);
                if p.join("workflows").exists() {
                    let _ = watcher.watch(&p.join("workflows"), RecursiveMode::NonRecursive);
                }
                if p.join("config").exists() {
                    let _ = watcher.watch(&p.join("config"), RecursiveMode::NonRecursive);
                }
            }
        }

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let _kept_watcher = watcher;
            let mut pending_paths: Vec<PathBuf> = Vec::new();
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe_path = fs_rx.recv() => {
                        match maybe_path {
                            None => break,
                            Some(p) => {
                                pending_paths.push(p);
                                // Coalesce burst editor writes
                                tokio::time::sleep(Duration::from_millis(220)).await;
                                while let Ok(extra) = fs_rx.try_recv() {
                                    pending_paths.push(extra);
                                }
                                let Some(state) = state_weak.upgrade() else {
                                    break;
                                };
                                let paths = std::mem::take(&mut pending_paths);
                                state.handle_fs_changes(paths).await;
                            }
                        }
                    }
                }
            }
        });
    }

    async fn handle_fs_changes(&self, paths: Vec<PathBuf>) {
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return;
        };
        let mut reloaded = HashSet::new();
        for ws in workspaces {
            let ws_path = PathBuf::from(&ws.path);
            let touches_ws = paths.iter().any(|p| p.starts_with(&ws_path));
            if touches_ws && reloaded.insert(ws.id.clone()) {
                let touches_config = paths.iter().any(|p| {
                    p.starts_with(ws_path.join("config"))
                });
                if touches_config {
                    let _ = self.reload_workspace(&ws.id).await;
                }
                let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
                    workspace_id: ws.id,
                });
            }
        }
        if paths
            .iter()
            .any(|p| p.extension().and_then(|x| x.to_str()) == Some("md"))
        {
            self.refresh_trigger_watchers().await;
        }
    }

    pub async fn reload_workspace(&self, workspace_id: &str) -> Result<Arc<WorkspaceRuntime>, String> {
        let ws = self
            .store
            .get_workspace(workspace_id)
            .await?
            .ok_or_else(|| format!("workspace `{workspace_id}` not found"))?;
        let ws_dir = PathBuf::from(&ws.path);
        let resolver = Arc::new(SecretResolver::new(self.marklet_home.clone(), Some(&ws_dir)));
        let redactor = Arc::new(SecretRedactor::new());
        let tools_file = load_tools_file(&ws_dir).map_err(|e| e.to_string())?;
        let schedules_file = load_schedules_file(&ws_dir).map_err(|e| e.to_string())?;
        let models =
            load_models_for_workspace(&self.marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
        let default_model = load_default_model_for_workspace(&self.marklet_home, Some(&ws_dir))
            .map_err(|e| e.to_string())?;
        let allow_autostart =
            std::env::var("MARKLET_DISABLE_SERVICES").ok().as_deref() != Some("1");
        self.services
            .sync_workspace_services(
                workspace_id,
                &ws.name,
                &ws_dir,
                &schedules_file.services,
                &resolver,
                &redactor,
                allow_autostart,
            )
            .await;

        let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
        registry
            .reload(&ws_dir, &tools_file, &resolver, &redactor)
            .await;

        let rt = Arc::new(WorkspaceRuntime {
            workspace: ws,
            tools_file,
            schedules_file,
            registry,
            models,
            default_model,
            resolver,
            redactor,
            mcp_reconnect_active: AtomicBool::new(false),
        });

        let servers = rt.registry.mcp_statuses().await;
        let has_disconnected_mcp = servers.iter().any(|s| s.state != McpServerState::Connected);
        {
            let mut guard = self.runtimes.write().await;
            guard.insert(workspace_id.to_string(), rt.clone());
        }
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers,
        });

        if has_disconnected_mcp {
            self.spawn_mcp_reconnect_if_needed(workspace_id.to_string(), rt.clone());
        }

        self.refresh_trigger_watchers().await;
        Ok(rt)
    }

    pub async fn set_mcp_reconnect_interval(&self, interval: Duration) {
        let mut guard = self.mcp_reconnect_interval.write().await;
        *guard = interval.max(Duration::from_millis(50));
    }

    fn spawn_mcp_reconnect_if_needed(&self, workspace_id: String, rt: Arc<WorkspaceRuntime>) {
        if self.shutdown_done.load(Ordering::SeqCst) {
            return;
        }
        if rt.mcp_reconnect_active.swap(true, Ordering::SeqCst) {
            return;
        }
        let runtimes = self.runtimes.clone();
        let events_tx = self.events_tx.clone();
        let shutdown_done = self.shutdown_done.clone();
        let reconnect_interval = self.mcp_reconnect_interval.clone();
        tokio::spawn(async move {
            let _guard = RuntimeReconnectGuard(rt.clone());
            let initial_delays = [
                Duration::from_millis(500),
                Duration::from_millis(1500),
                Duration::from_millis(3000),
                Duration::from_millis(5000),
                Duration::from_millis(5000),
            ];
            let mut attempt: usize = 0;

            loop {
                let steady = *reconnect_interval.read().await;
                let delay = if attempt < initial_delays.len() {
                    initial_delays[attempt].min(steady)
                } else {
                    steady
                };
                attempt = attempt.saturating_add(1);

                tokio::time::sleep(delay).await;
                if shutdown_done.load(Ordering::SeqCst) {
                    return;
                }
                let still_current = {
                    let guard = runtimes.read().await;
                    guard
                        .get(&workspace_id)
                        .is_some_and(|cur| Arc::ptr_eq(cur, &rt))
                };
                if !still_current {
                    return;
                }

                let failed_servers: Vec<String> = rt
                    .registry
                    .mcp_statuses()
                    .await
                    .into_iter()
                    .filter(|s| s.state != McpServerState::Connected)
                    .map(|s| s.name)
                    .collect();
                if failed_servers.is_empty() {
                    return;
                }

                let ws_path = Path::new(&rt.workspace.path);
                let mut reconnected_any = false;
                for name in failed_servers {
                    if shutdown_done.load(Ordering::SeqCst) {
                        return;
                    }
                    if let Ok(status) = rt
                        .registry
                        .reconnect_mcp(&name, &rt.tools_file, ws_path, &rt.resolver, &rt.redactor)
                        .await
                    {
                        if status.state == McpServerState::Connected {
                            reconnected_any = true;
                        }
                    }
                }

                if reconnected_any {
                    let servers = rt.registry.mcp_statuses().await;
                    let all_connected = servers.iter().all(|s| s.state == McpServerState::Connected);
                    let _ = events_tx.send(RunEvent::McpStatusChanged {
                        workspace_id: workspace_id.clone(),
                        servers,
                    });
                    let _ = events_tx.send(RunEvent::WorkspaceChanged {
                        workspace_id: workspace_id.clone(),
                    });
                    if all_connected {
                        return;
                    }
                }
            }
        });
    }

    pub async fn ensure_runtime(&self, workspace_id: &str) -> Result<Arc<WorkspaceRuntime>, String> {
        {
            let guard = self.runtimes.read().await;
            if let Some(rt) = guard.get(workspace_id) {
                return Ok(rt.clone());
            }
        }
        self.reload_workspace(workspace_id).await
    }

    pub async fn register_workspace(
        &self,
        name: Option<String>,
        path: &str,
        seed_if_empty: bool,
    ) -> Result<WorkspaceRecord, String> {
        let ws_path = PathBuf::from(path);
        if !ws_path.exists() {
            if seed_if_empty {
                seed_workspace_files(&ws_path)?;
            } else {
                return Err(format!("workspace path `{}` does not exist", ws_path.display()));
            }
        }
        let canonical = ws_path
            .canonicalize()
            .unwrap_or_else(|_| ws_path.clone())
            .to_string_lossy()
            .to_string();

        if let Some(existing) = self.store.get_workspace_by_path(&canonical).await? {
            let _ = self.reload_workspace(&existing.id).await;
            return Ok(existing);
        }

        if seed_if_empty
            && !ws_path.join("workflows").exists()
            && !ws_path.join("config").exists()
        {
            seed_workspace_files(&ws_path)?;
        }

        let dir_name = ws_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        let slug: String = dir_name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let id = format!(
            "{}-{}",
            slug.trim_matches('-'),
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        let rec = WorkspaceRecord {
            id,
            name: name.filter(|s| !s.trim().is_empty()).unwrap_or(dir_name),
            path: canonical,
            created_at: Utc::now().to_rfc3339(),
        };
        self.store.upsert_workspace(&rec).await?;
        self.reload_workspace(&rec.id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: rec.id.clone(),
        });
        Ok(rec)
    }

    async fn compute_token_budget_status(
        &self,
        workspace_id: &str,
        parsed: &ParsedWorkflow,
    ) -> Option<TokenBudgetStatus> {
        let budget = parsed.token_budget.as_ref()?;
        evaluate_workflow_token_budget(
            &self.store,
            workspace_id,
            &parsed.name,
            budget,
            None,
            0,
        )
        .await
        .ok()
    }

    pub async fn list_workflows(&self, workspace_id: &str) -> Result<Vec<WorkflowSummary>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        if !wf_dir.exists() {
            return Ok(Vec::new());
        }
        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let tool_output_schemas = rt.registry.tool_output_schemas().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let avail_wfs = collect_workspace_workflow_names(&wf_dir);
        let wf_contracts = collect_workspace_workflows(&wf_dir);
        let configured_mcp = rt.configured_mcp_servers();

        let mut entries: Vec<_> = std::fs::read_dir(&wf_dir)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        let mut list = Vec::new();
        for entry in entries {
            let file_name = entry.file_name().to_string_lossy().to_string();
            let fallback_name = file_name.trim_end_matches(".md").to_string();
            let raw = std::fs::read_to_string(entry.path()).unwrap_or_default();
            match parse_workflow_markdown(&raw) {
                Ok(parsed) => {
                    let ws_path = Path::new(&rt.workspace.path);
                    let diags = validate_workflow_with_options(
                        &parsed,
                        &WorkflowValidationOptions {
                            registered_tools: Some(&reg_tools),
                            approval_gated_tools: Some(&approval_tools),
                            registered_models: Some(&reg_models),
                            default_model: rt.default_model.as_deref(),
                            available_workflows: Some(&avail_wfs),
                            configured_mcp_servers: Some(&configured_mcp),
                            workflow_contracts: Some(&wf_contracts),
                            tool_output_schemas: Some(&tool_output_schemas),
                            workspace_dir: Some(ws_path),
                        },
                    );
                    let error_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Error)
                        .count();
                    let warning_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Warning)
                        .count();
                    let inputs = infer_input_fields_with_workspace(&parsed, Some(ws_path));
                    let schedule = parsed.schedule.as_ref().map(|s| ScheduleSummary {
                        expression: s.expression.clone(),
                        enabled: s.enabled,
                    });
                    let token_budget_status = self
                        .compute_token_budget_status(workspace_id, &parsed)
                        .await;
                    let callable_as_tool = parsed
                        .description
                        .as_deref()
                        .is_some_and(|d| !d.trim().is_empty())
                        && parsed.input_schema.is_some()
                        && parsed.output_schema.is_some();
                    list.push(WorkflowSummary {
                        name: parsed.name,
                        file_name,
                        description: parsed.description,
                        model: parsed.model,
                        step_count: parsed.steps.len(),
                        error_count,
                        warning_count,
                        inputs,
                        schedule,
                        token_budget_status,
                        callable_as_tool,
                    });
                }
                Err(diags) => {
                    list.push(WorkflowSummary {
                        name: fallback_name,
                        file_name,
                        description: Some("Syntax error in Markdown frontmatter".to_string()),
                        model: None,
                        step_count: 0,
                        error_count: diags.len(),
                        warning_count: 0,
                        inputs: Vec::new(),
                        schedule: None,
                        token_budget_status: None,
                        callable_as_tool: false,
                    });
                }
            }
        }
        Ok(list)
    }

    pub async fn get_workflow_detail(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Ok(self.validate_workflow_markdown(&rt, workflow_name, &file_name, &raw).await)
    }

    pub async fn validate_workflow_markdown(
        &self,
        rt: &WorkspaceRuntime,
        fallback_name: &str,
        file_name: &str,
        raw: &str,
    ) -> WorkflowDetail {
        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let tool_output_schemas = rt.registry.tool_output_schemas().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let avail_wfs = collect_workspace_workflow_names(&wf_dir);
        let wf_contracts = collect_workspace_workflows(&wf_dir);
        let configured_mcp = rt.configured_mcp_servers();
        match parse_workflow_markdown(raw) {
            Ok(parsed) => {
                let ws_path = Path::new(&rt.workspace.path);
                let diagnostics = validate_workflow_with_options(
                    &parsed,
                    &WorkflowValidationOptions {
                        registered_tools: Some(&reg_tools),
                        approval_gated_tools: Some(&approval_tools),
                        registered_models: Some(&reg_models),
                        default_model: rt.default_model.as_deref(),
                        available_workflows: Some(&avail_wfs),
                        configured_mcp_servers: Some(&configured_mcp),
                        workflow_contracts: Some(&wf_contracts),
                        tool_output_schemas: Some(&tool_output_schemas),
                        workspace_dir: Some(ws_path),
                    },
                );
                let inputs = infer_input_fields_with_workspace(&parsed, Some(ws_path));
                let token_budget_status = self
                    .compute_token_budget_status(&rt.workspace.id, &parsed)
                    .await;
                WorkflowDetail {
                    name: parsed.name.clone(),
                    file_name: file_name.to_string(),
                    raw_markdown: raw.to_string(),
                    parsed: Some(parsed),
                    inputs,
                    diagnostics,
                    token_budget_status,
                }
            }
            Err(diagnostics) => WorkflowDetail {
                name: fallback_name.to_string(),
                file_name: file_name.to_string(),
                raw_markdown: raw.to_string(),
                parsed: None,
                inputs: Vec::new(),
                diagnostics,
                token_budget_status: None,
            },
        }
    }

    pub async fn save_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        raw_markdown: &str,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        std::fs::create_dir_all(&wf_dir).map_err(|e| e.to_string())?;

        let path = match resolve_workflow_path(&wf_dir, workflow_name) {
            Ok(p) => p,
            Err(_) => {
                let clean = sanitize_filename(workflow_name);
                wf_dir.join(format!("{clean}.md"))
            }
        };
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        std::fs::write(&path, raw_markdown).map_err(|e| e.to_string())?;
        let detail = self
            .validate_workflow_markdown(&rt, workflow_name, &file_name, raw_markdown)
            .await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        self.refresh_trigger_watchers().await;
        Ok(detail)
    }

    pub async fn delete_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<String, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let canon_dir = wf_dir.canonicalize().map_err(|e| e.to_string())?;
        let canon_path = path.canonicalize().map_err(|e| e.to_string())?;
        if !canon_path.starts_with(&canon_dir) {
            return Err(format!(
                "refusing to delete path outside workflows directory: `{workflow_name}`"
            ));
        }
        std::fs::remove_file(&canon_path).map_err(|e| e.to_string())?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        self.refresh_trigger_watchers().await;
        Ok(workflow_name.to_string())
    }

    pub async fn toggle_workflow_schedule(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        enabled: bool,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let parsed = parse_workflow_markdown(&raw).map_err(|diags| {
            diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let updated = patch_workflow_schedule_enabled(&raw, &parsed, enabled)?;
        std::fs::write(&path, &updated).map_err(|e| e.to_string())?;
        let detail = self
            .validate_workflow_markdown(&rt, workflow_name, &file_name, &updated)
            .await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(detail)
    }

    pub async fn build_tools_overview(&self, rt: &WorkspaceRuntime) -> ToolsOverview {
        let ws_path = Path::new(&rt.workspace.path);
        let raw_yaml = read_single_tools_file(ws_path, "config/tools.yaml").unwrap_or_default();
        let files = list_tool_config_files(ws_path)
            .unwrap_or_else(|_| vec!["config/tools.yaml".to_string()]);
        ToolsOverview {
            tools: rt.registry.list_tools().await,
            mcp_servers: rt.registry.mcp_statuses().await,
            tool_configs: rt.tools_file.tools.clone(),
            mcp_server_configs: rt.tools_file.mcp_servers.clone(),
            raw_yaml,
            files,
        }
    }

    pub async fn get_tools_raw_file(
        &self,
        workspace_id: &str,
        rel_file: Option<&str>,
    ) -> Result<(String, String), String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let target_rel = validate_rel_tool_config_path(rel_file.unwrap_or("config/tools.yaml"))
            .map_err(|e| e.to_string())?;
        let raw_yaml = read_single_tools_file(Path::new(&rt.workspace.path), &target_rel)
            .map_err(|e| e.to_string())?;
        Ok((target_rel, raw_yaml))
    }

    pub async fn save_tools_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ToolsOverview, String> {
        self.save_tools_yaml_for_file(workspace_id, Some("config/tools.yaml"), raw_yaml)
            .await
    }

    pub async fn save_tools_yaml_for_file(
        &self,
        workspace_id: &str,
        rel_file: Option<&str>,
        raw_yaml: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let target_rel = validate_rel_tool_config_path(rel_file.unwrap_or("config/tools.yaml"))
            .map_err(|e| e.to_string())?;
        let mut parsed_target =
            parse_tools_yaml(raw_yaml, &target_rel).map_err(|e| e.to_string())?;
        for t in &mut parsed_target.tools {
            t.source_file = Some(target_rel.clone());
        }
        for s in &mut parsed_target.mcp_servers {
            s.source_file = Some(target_rel.clone());
        }

        // Validate combined workspace tools across all split files before writing.
        let mut merged = ToolsYamlFile::default();
        for t in &rt.tools_file.tools {
            if t.source_file.as_deref().unwrap_or("config/tools.yaml") != target_rel {
                merged.tools.push(t.clone());
            }
        }
        for s in &rt.tools_file.mcp_servers {
            if s.source_file.as_deref().unwrap_or("config/tools.yaml") != target_rel {
                merged.mcp_servers.push(s.clone());
            }
        }
        merged.tools.extend(parsed_target.tools);
        merged.mcp_servers.extend(parsed_target.mcp_servers);

        if let Some(err_diag) = validate_tools_diagnostics(&merged)
            .into_iter()
            .find(|d| d.severity == DiagnosticSeverity::Error)
        {
            return Err(err_diag.message);
        }

        write_single_tools_file(ws_dir, &target_rel, raw_yaml).map_err(|e| e.to_string())?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let mcp_servers = next_rt.registry.mcp_statuses().await;
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers: mcp_servers.clone(),
        });
        Ok(self.build_tools_overview(&next_rt).await)
    }

    pub async fn upsert_tool(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: ToolConfig,
    ) -> Result<ToolsOverview, String> {
        config.name = config.name.trim().to_string();
        config.display_name = normalize_opt_string(config.display_name);
        config.command = normalize_opt_string(config.command);
        config.cwd = normalize_opt_string(config.cwd);
        config.url = normalize_opt_string(config.url);
        config.method = normalize_opt_string(config.method);

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let orig_opt = original_name.map(str::trim).filter(|s| !s.is_empty());

        let (orig_file, requested_file) = match orig_opt {
            Some(orig) => {
                let existing = rt
                    .tools_file
                    .tools
                    .iter()
                    .find(|t| t.name == orig)
                    .ok_or_else(|| format!("tool `{orig}` not found"))?;
                let existing_file = existing
                    .source_file
                    .as_deref()
                    .unwrap_or("config/tools.yaml")
                    .to_string();
                let req = config
                    .source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&existing_file);
                let target_rel = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
                (Some((orig.to_string(), existing_file)), target_rel)
            }
            None => {
                let req = config
                    .source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("config/tools.yaml");
                let target_rel = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
                (None, target_rel)
            }
        };

        config.source_file = Some(requested_file.clone());
        let mut target_doc =
            load_single_tools_file(ws_dir, &requested_file).map_err(|e| e.to_string())?;

        match orig_opt {
            Some(orig) if orig_file.as_ref().is_some_and(|(_, f)| f == &requested_file) => {
                let Some(idx) = target_doc.tools.iter().position(|t| t.name == orig) else {
                    return Err(format!("tool `{orig}` not found in `{requested_file}`"));
                };
                target_doc.tools[idx] = config;
            }
            _ => {
                if let Some((orig, prev_file)) = &orig_file {
                    let mut prev_doc =
                        load_single_tools_file(ws_dir, prev_file).map_err(|e| e.to_string())?;
                    prev_doc.tools.retain(|t| t.name != *orig);
                    let prev_yaml = serialize_tools_yaml(&prev_doc).map_err(|e| e.to_string())?;
                    write_single_tools_file(ws_dir, prev_file, &prev_yaml)
                        .map_err(|e| e.to_string())?;
                }
                target_doc.tools.push(config);
            }
        }

        let yaml = serialize_tools_yaml(&target_doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&requested_file), &yaml)
            .await
    }

    pub async fn delete_tool(
        &self,
        workspace_id: &str,
        tool_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = rt
            .tools_file
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or_else(|| format!("tool `{tool_name}` not found"))?;
        let target_file = existing
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        let mut doc = load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        let before = doc.tools.len();
        doc.tools.retain(|t| t.name != tool_name);
        if doc.tools.len() == before {
            return Err(format!("tool `{tool_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    pub async fn upsert_mcp_server(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: McpServerConfig,
    ) -> Result<ToolsOverview, String> {
        config.name = config.name.trim().to_string();
        config.command = normalize_opt_string(config.command);
        config.cwd = normalize_opt_string(config.cwd);
        config.url = normalize_opt_string(config.url);

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let orig_opt = original_name.map(str::trim).filter(|s| !s.is_empty());

        let target_file = match orig_opt {
            Some(orig) => {
                let existing = rt
                    .tools_file
                    .mcp_servers
                    .iter()
                    .find(|s| s.name == orig)
                    .ok_or_else(|| format!("mcp server `{orig}` not found"))?;
                let existing_file = existing
                    .source_file
                    .as_deref()
                    .unwrap_or("config/tools.yaml")
                    .to_string();
                let req = config
                    .source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&existing_file);
                validate_rel_tool_config_path(req).map_err(|e| e.to_string())?
            }
            None => {
                let req = config
                    .source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("config/tools.yaml");
                validate_rel_tool_config_path(req).map_err(|e| e.to_string())?
            }
        };

        config.source_file = Some(target_file.clone());
        let mut target_doc =
            load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        match orig_opt {
            Some(orig) => {
                let Some(idx) = target_doc.mcp_servers.iter().position(|s| s.name == orig) else {
                    return Err(format!("mcp server `{orig}` not found"));
                };
                target_doc.mcp_servers[idx] = config;
            }
            None => target_doc.mcp_servers.push(config),
        }
        let yaml = serialize_tools_yaml(&target_doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    pub async fn delete_mcp_server(
        &self,
        workspace_id: &str,
        server_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = rt
            .tools_file
            .mcp_servers
            .iter()
            .find(|s| s.name == server_name)
            .ok_or_else(|| format!("mcp server `{server_name}` not found"))?;
        let target_file = existing
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        let mut doc = load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        let before = doc.mcp_servers.len();
        doc.mcp_servers.retain(|s| s.name != server_name);
        if doc.mcp_servers.len() == before {
            return Err(format!("mcp server `{server_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    pub async fn save_models_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ModelsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        parse_models_yaml(raw_yaml, "config/models.yaml").map_err(|e| e.to_string())?;
        let cfg_dir = Path::new(&rt.workspace.path).join("config");
        std::fs::create_dir_all(&cfg_dir).map_err(|e| e.to_string())?;
        std::fs::write(cfg_dir.join("models.yaml"), raw_yaml).map_err(|e| e.to_string())?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(ModelsOverview {
            default: next_rt.default_model.clone(),
            models: next_rt.models.values().cloned().collect(),
            raw_yaml: raw_yaml.to_string(),
        })
    }

    pub async fn set_default_model(
        &self,
        workspace_id: &str,
        model_name: Option<&str>,
    ) -> Result<ModelsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;
        if let Some(target) = model_name.map(str::trim).filter(|s| !s.is_empty()) {
            if !rt.models.contains_key(target) {
                return Err(format!("model `{target}` not found"));
            }
            next_file.default = Some(target.to_string());
        } else {
            next_file.default = None;
        }
        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    pub async fn upsert_model(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: ModelConfig,
    ) -> Result<ModelsOverview, String> {
        config.name = config.name.trim().to_string();
        config.model_id = config.model_id.trim().to_string();
        config.base_url = normalize_opt_string(config.base_url);
        config.api_key = normalize_opt_string(config.api_key);
        config.headers = config
            .headers
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_string();
                if key.is_empty() {
                    None
                } else {
                    Some((key, v.trim().to_string()))
                }
            })
            .collect();
        if config.provider == ModelProviderKind::Mock {
            config.base_url = None;
            config.api_key = None;
        }

        let entry = config_to_entry(&config);
        validate_model_entry(&config.name, &entry).map_err(|e| e.to_string())?;

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;

        match original_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                if orig == "mock-smart" && config.name != "mock-smart" {
                    return Err("Cannot rename the built-in `mock-smart` model".to_string());
                }
                if orig != config.name
                    && (next_file.models.contains_key(&config.name)
                        || config.name == "mock-smart")
                {
                    return Err(format!("model `{}` already exists", config.name));
                }
                let existed_in_ws = next_file.models.remove(orig).is_some();
                if !existed_in_ws && !rt.models.contains_key(orig) {
                    return Err(format!("model `{orig}` not found"));
                }
                if next_file.default.as_deref() == Some(orig) {
                    next_file.default = Some(config.name.clone());
                }
                next_file.models.insert(config.name.clone(), entry);
            }
            None => {
                if next_file.models.contains_key(&config.name) || config.name == "mock-smart" {
                    return Err(format!("model `{}` already exists", config.name));
                }
                next_file.models.insert(config.name.clone(), entry);
            }
        }

        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    pub async fn delete_model(
        &self,
        workspace_id: &str,
        model_name: &str,
    ) -> Result<ModelsOverview, String> {
        let target = model_name.trim();
        if target == "mock-smart" {
            return Err("Cannot delete the built-in `mock-smart` model".to_string());
        }
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;
        if next_file.models.remove(target).is_none() {
            return Err(format!("model `{target}` not found"));
        }
        if next_file.default.as_deref() == Some(target) {
            next_file.default = None;
        }
        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    pub async fn list_workspace_secrets(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<marklet_core::config::secrets::SecretInfo>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for (label, path) in [
            ("config/models.yaml", ws_path.join("config/models.yaml")),
            (
                "global models.yaml",
                self.marklet_home.join("config/models.yaml"),
            ),
            ("config/tools.yaml", ws_path.join("config/tools.yaml")),
            (
                "config/schedules.yaml",
                ws_path.join("config/schedules.yaml"),
            ),
        ] {
            if let Ok(raw) = std::fs::read_to_string(path) {
                for key in extract_env_var_names(&raw) {
                    refs.entry(key).or_default().push(label.to_string());
                }
            }
        }
        for key in rt.resolver.store().list_stored_keys() {
            refs.entry(key).or_default();
        }
        let mut all_keys: BTreeSet<String> = refs.keys().cloned().collect();
        for standard in [
            "OPENAI_API_KEY",
            "DEEPSEEK_API_KEY",
            "DASHSCOPE_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
        ] {
            all_keys.insert(standard.to_string());
        }

        let mut out = Vec::new();
        for key in all_keys {
            let used_by = refs.remove(&key).unwrap_or_default();
            out.push(rt.resolver.inspect_key(&key, used_by));
        }
        Ok(out)
    }

    async fn reconnect_offline_mcp_for_workflow(
        &self,
        workspace_id: &str,
        rt: &Arc<WorkspaceRuntime>,
        workflow: &ParsedWorkflow,
    ) -> bool {
        let configured_mcp = rt.configured_mcp_servers();
        if configured_mcp.is_empty() {
            return false;
        }
        let referenced = collect_referenced_mcp_servers(workflow, &configured_mcp);
        if referenced.is_empty() {
            return false;
        }
        let statuses = rt.registry.mcp_statuses().await;
        let offline: Vec<String> = statuses
            .into_iter()
            .filter(|s| s.state != McpServerState::Connected && referenced.contains(&s.name))
            .map(|s| s.name)
            .collect();
        if offline.is_empty() {
            return false;
        }

        let ws_path = Path::new(&rt.workspace.path);
        let mut reconnected_any = false;
        let mut still_offline = false;
        for srv_name in offline {
            let attempt = tokio::time::timeout(
                Duration::from_secs(5),
                rt.registry.reconnect_mcp(
                    &srv_name,
                    &rt.tools_file,
                    ws_path,
                    &rt.resolver,
                    &rt.redactor,
                ),
            )
            .await;
            match attempt {
                Ok(Ok(status)) if status.state == McpServerState::Connected => {
                    reconnected_any = true;
                }
                _ => {
                    still_offline = true;
                }
            }
        }

        if reconnected_any {
            let servers = rt.registry.mcp_statuses().await;
            let _ = self.events_tx.send(RunEvent::McpStatusChanged {
                workspace_id: workspace_id.to_string(),
                servers,
            });
            let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
                workspace_id: workspace_id.to_string(),
            });
        }
        if still_offline {
            self.maybe_spawn_mcp_reconnect(workspace_id, rt.clone()).await;
        }
        reconnected_any
    }

    pub async fn start_run(self: &Arc<Self>, req: StartRunRequest) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(&req.workspace_id).await?;
        let mut detail = self
            .get_workflow_detail(&req.workspace_id, &req.workflow_name)
            .await?;
        if let Some(ref parsed_wf) = detail.parsed {
            if self
                .reconnect_offline_mcp_for_workflow(&req.workspace_id, &rt, parsed_wf)
                .await
            {
                detail = self
                    .get_workflow_detail(&req.workspace_id, &req.workflow_name)
                    .await?;
            }
        }
        let Some(workflow) = detail.parsed else {
            let msgs = detail
                .diagnostics
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!("Workflow `{}` has parse errors: {msgs}", req.workflow_name));
        };
        let errors: Vec<_> = detail
            .diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .collect();
        if !errors.is_empty() {
            let msgs = errors
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!("Workflow `{}` failed validation: {msgs}", workflow.name));
        }

        let raw_input = if req.input.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            req.input
        };
        let input = apply_input_defaults(&workflow, &raw_input);
        validate_run_input(&workflow, &input)?;

        if let Some(budget) = &workflow.token_budget {
            check_workflow_token_budget(
                &self.store,
                &rt.workspace.id,
                &workflow.name,
                budget,
                None,
                0,
            )
            .await?;
        }

        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = req
            .session_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));

        let run_origin = req
            .origin
            .clone()
            .unwrap_or_else(|| RunOrigin::from_source(&req.source));

        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: workflow.name.clone(),
            source: req.source.clone(),
            origin: run_origin.clone(),
            parent_trace_id: None,
            status: RunStatus::Running,
            input_json: rt.redactor.redact_json(&input),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
        };

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let params = ExecuteRunParams {
            trace_id,
            session_id,
            workspace: rt.workspace.clone(),
            workflow,
            input,
            source: req.source,
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: self.events_tx.clone(),
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            let _ = execute_workflow_run_with_origin(params, Some(run_origin)).await;
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(initial_preview)
    }

    pub async fn cancel_run(&self, trace_id: &str) -> Result<RunRecord, String> {
        self.approval_broker.cancel_for_trace(trace_id).await;
        let token = {
            let mut guard = self.running_cancels.write().await;
            guard.remove(trace_id)
        };
        if let Some(tok) = token {
            tok.cancel();
            for _ in 0..16 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if let Ok(Some(detail)) = self.store.get_run_detail(trace_id).await {
                    if !matches!(
                        detail.run.status,
                        RunStatus::Running | RunStatus::WaitingApproval | RunStatus::WaitingInput
                    ) {
                        return Ok(detail.run);
                    }
                }
            }
        }
        let now = Utc::now().to_rfc3339();
        let updated = self
            .store
            .cancel_run_row(trace_id, "Cancelled by user", &now)
            .await?
            .ok_or_else(|| format!("run `{trace_id}` not found"))?;
        if updated.status == RunStatus::Cancelled {
            let _ = self.events_tx.send(RunEvent::RunFinished {
                run: updated.clone(),
            });
        }
        Ok(updated)
    }

    pub async fn get_stats(
        &self,
        range: &str,
        workspace_id: Option<&str>,
    ) -> Result<StatsOverview, String> {
        let norm_range = match range {
            "today" | "7d" | "30d" | "all" => range,
            _ => "7d",
        };
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let scope = if ws_filter.is_some() {
            "workspace".to_string()
        } else {
            "all".to_string()
        };

        let since_iso: Option<String> = match norm_range {
            "today" => Local::now()
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|dt| Local.from_local_datetime(&dt).earliest())
                .map(|dt| dt.with_timezone(&Utc).to_rfc3339()),
            "7d" => Some((Utc::now() - ChronoDuration::days(7)).to_rfc3339()),
            "30d" => Some((Utc::now() - ChronoDuration::days(30)).to_rfc3339()),
            _ => None,
        };

        let raw = self
            .store
            .aggregate_stats(ws_filter, since_iso.as_deref())
            .await?;
        let active_runs = self.store.list_active_runs(ws_filter).await?;
        let mut pending_approvals = self.store.list_pending_approvals().await?;
        if let Some(ws) = ws_filter {
            pending_approvals.retain(|a| a.workspace_id == ws);
        }

        // Collect model configs across relevant runtimes (by alias and by model_id) for pricing lookup.
        let mut model_lookup: HashMap<String, ModelConfig> = HashMap::new();
        {
            if let Some(ws) = ws_filter {
                if let Ok(rt) = self.ensure_runtime(ws).await {
                    for (alias, cfg) in &rt.models {
                        model_lookup.insert(alias.clone(), cfg.clone());
                        model_lookup
                            .entry(cfg.model_id.clone())
                            .or_insert_with(|| cfg.clone());
                    }
                }
            } else {
                let runtimes = self.runtimes.read().await;
                for rt in runtimes.values() {
                    for (alias, cfg) in &rt.models {
                        model_lookup
                            .entry(alias.clone())
                            .or_insert_with(|| cfg.clone());
                        model_lookup
                            .entry(cfg.model_id.clone())
                            .or_insert_with(|| cfg.clone());
                    }
                }
            }
        }

        let mut estimated_cost_usd = 0.0f64;
        let mut estimated_cost_cny = 0.0f64;
        let mut by_model = Vec::with_capacity(raw.by_model.len());
        for m in raw.by_model {
            let cfg_opt = model_lookup.get(&m.model);
            let provider = cfg_opt.map(|c| c.provider);
            let mut estimated_cost = None;
            let mut currency = None;
            if let Some(cfg) = cfg_opt {
                if let Some(pricing) = &cfg.pricing {
                    let cached = m.tokens.cached_prompt_tokens.min(m.tokens.prompt_tokens);
                    let uncached = m.tokens.prompt_tokens.saturating_sub(cached);
                    let cached_rate = pricing.cached_input_per_1m.unwrap_or(pricing.input_per_1m);
                    let cost = (uncached as f64 * pricing.input_per_1m
                        + cached as f64 * cached_rate
                        + m.tokens.completion_tokens as f64 * pricing.output_per_1m)
                        / 1_000_000.0;
                    estimated_cost = Some(cost);
                    currency = Some(pricing.currency);
                    match pricing.currency {
                        PricingCurrency::Usd => estimated_cost_usd += cost,
                        PricingCurrency::Cny => estimated_cost_cny += cost,
                    }
                }
            }
            by_model.push(ModelUsageStats {
                model: m.model,
                provider,
                calls: m.calls,
                tokens: m.tokens,
                estimated_cost,
                currency,
            });
        }

        Ok(StatsOverview {
            range: norm_range.to_string(),
            scope,
            total_runs: raw.total_runs,
            completed_runs: raw.completed_runs,
            failed_runs: raw.failed_runs,
            rejected_runs: raw.rejected_runs,
            cancelled_runs: raw.cancelled_runs,
            running_runs: raw.running_runs,
            waiting_approval_runs: raw.waiting_approval_runs,
            avg_latency_ms: raw.avg_latency_ms,
            tokens: raw.tokens,
            estimated_cost_usd,
            estimated_cost_cny,
            active_runs,
            pending_approvals,
            daily: raw.daily,
            by_model,
            by_workflow: raw.by_workflow,
        })
    }

    pub async fn get_scheduled_jobs_overview(
        &self,
        workspace_id: &str,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let sched_path = Path::new(&rt.workspace.path)
            .join("config")
            .join("schedules.yaml");
        let raw_yaml = if sched_path.exists() {
            std::fs::read_to_string(&sched_path).map_err(|e| e.to_string())?
        } else {
            String::new()
        };
        let service_statuses = self.services.list_statuses(Some(workspace_id)).await;
        Ok(ScheduledJobsOverview {
            jobs: rt.schedules_file.jobs.clone(),
            services: rt.schedules_file.services.clone(),
            service_statuses,
            raw_yaml,
        })
    }

    pub async fn save_schedules_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        parse_schedules_yaml(raw_yaml, "config/schedules.yaml").map_err(|e| e.to_string())?;
        let cfg_dir = Path::new(&rt.workspace.path).join("config");
        std::fs::create_dir_all(&cfg_dir).map_err(|e| e.to_string())?;
        std::fs::write(cfg_dir.join("schedules.yaml"), raw_yaml).map_err(|e| e.to_string())?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        let service_statuses = self.services.list_statuses(Some(workspace_id)).await;
        Ok(ScheduledJobsOverview {
            jobs: next_rt.schedules_file.jobs.clone(),
            services: next_rt.schedules_file.services.clone(),
            service_statuses,
            raw_yaml: raw_yaml.to_string(),
        })
    }

    fn normalize_schedule_input(input: WorkflowScheduleInput) -> WorkflowScheduleInput {
        match input {
            WorkflowScheduleInput::Shorthand(s) => {
                WorkflowScheduleInput::Shorthand(s.trim().to_string())
            }
            WorkflowScheduleInput::Detailed(mut spec) => {
                spec.cron = normalize_opt_string(spec.cron);
                spec.every = normalize_opt_string(spec.every);
                if let Some(rules) = &mut spec.rules {
                    for r in rules.iter_mut() {
                        r.cron = normalize_opt_string(r.cron.take());
                        r.every = normalize_opt_string(r.every.take());
                        r.window = normalize_opt_string(r.window.take());
                        r.days = r
                            .days
                            .iter()
                            .map(|d| d.trim().to_string())
                            .filter(|d| !d.is_empty())
                            .collect();
                    }
                }
                WorkflowScheduleInput::Detailed(spec)
            }
        }
    }

    fn normalize_scheduled_job(mut job: ScheduledJobConfig) -> ScheduledJobConfig {
        job.id = job.id.trim().to_string();
        job.name = normalize_opt_string(job.name);
        job.description = normalize_opt_string(job.description);
        job.schedule = Self::normalize_schedule_input(job.schedule);
        job.command = normalize_opt_string(job.command);
        job.script = normalize_opt_string(job.script);
        job.code = normalize_opt_string(job.code);
        job.tool_name = normalize_opt_string(job.tool_name);
        job.cwd = normalize_opt_string(job.cwd);
        job.env = job
            .env
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_string();
                if key.is_empty() {
                    None
                } else {
                    Some((key, v))
                }
            })
            .collect();
        if job.args.is_null() {
            job.args = json!({});
        }
        match job.target {
            ScheduledJobTarget::Bash => {
                job.code = None;
                job.runtime = None;
                job.tool_name = None;
            }
            ScheduledJobTarget::Ts => {
                job.command = None;
                job.tool_name = None;
                if job.runtime.is_none() {
                    job.runtime = Some(TsRuntime::Sandbox);
                }
            }
            ScheduledJobTarget::Tool => {
                job.command = None;
                job.script = None;
                job.code = None;
                job.runtime = None;
                job.cwd = None;
                job.env.clear();
            }
        }
        job
    }

    pub async fn upsert_scheduled_job(
        &self,
        workspace_id: &str,
        original_id: Option<&str>,
        job: ScheduledJobConfig,
    ) -> Result<ScheduledJobsOverview, String> {
        let normalized = Self::normalize_scheduled_job(job);
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        match original_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                let Some(idx) = next_file.jobs.iter().position(|j| j.id == orig) else {
                    return Err(format!("scheduled job `{orig}` not found"));
                };
                next_file.jobs[idx] = normalized;
            }
            None => next_file.jobs.push(normalized),
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    pub async fn delete_scheduled_job(
        &self,
        workspace_id: &str,
        job_id: &str,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let before = next_file.jobs.len();
        next_file.jobs.retain(|j| j.id != job_id);
        if next_file.jobs.len() == before {
            return Err(format!("scheduled job `{job_id}` not found"));
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    pub async fn toggle_scheduled_job(
        &self,
        workspace_id: &str,
        job_id: &str,
        enabled: bool,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let Some(job) = next_file.jobs.iter_mut().find(|j| j.id == job_id) else {
            return Err(format!("scheduled job `{job_id}` not found"));
        };
        job.enabled = enabled;
        if let WorkflowScheduleInput::Detailed(ref mut spec) = job.schedule {
            spec.enabled = enabled;
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    fn normalize_managed_service(mut svc: ManagedServiceConfig) -> ManagedServiceConfig {
        svc.id = svc.id.trim().to_string();
        svc.name = normalize_opt_string(svc.name);
        svc.description = normalize_opt_string(svc.description);
        svc.command = normalize_opt_string(svc.command);
        svc.script = normalize_opt_string(svc.script);
        svc.stop_command = normalize_opt_string(svc.stop_command);
        svc.cwd = normalize_opt_string(svc.cwd);
        svc.env = svc
            .env
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_string();
                if key.is_empty() {
                    None
                } else {
                    Some((key, v))
                }
            })
            .collect();
        svc
    }

    pub async fn upsert_managed_service(
        &self,
        workspace_id: &str,
        original_id: Option<&str>,
        service: ManagedServiceConfig,
    ) -> Result<ScheduledJobsOverview, String> {
        let normalized = Self::normalize_managed_service(service);
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        match original_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                let Some(idx) = next_file.services.iter().position(|s| s.id == orig) else {
                    return Err(format!("managed service `{orig}` not found"));
                };
                next_file.services[idx] = normalized;
            }
            None => next_file.services.push(normalized),
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    pub async fn delete_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let before = next_file.services.len();
        next_file.services.retain(|s| s.id != service_id);
        if next_file.services.len() == before {
            return Err(format!("managed service `{service_id}` not found"));
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    pub async fn toggle_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
        enabled: bool,
    ) -> Result<ScheduledJobsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let Some(svc) = next_file.services.iter_mut().find(|s| s.id == service_id) else {
            return Err(format!("managed service `{service_id}` not found"));
        };
        svc.enabled = enabled;
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    pub async fn list_managed_services(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<ManagedServiceStatus>, String> {
        self.ensure_runtime(workspace_id).await?;
        Ok(self.services.list_statuses(Some(workspace_id)).await)
    }

    pub(crate) async fn maybe_spawn_mcp_reconnect(
        &self,
        workspace_id: &str,
        rt: Arc<WorkspaceRuntime>,
    ) {
        if rt
            .registry
            .mcp_statuses()
            .await
            .iter()
            .any(|s| s.state != McpServerState::Connected)
        {
            self.spawn_mcp_reconnect_if_needed(workspace_id.to_string(), rt);
        }
    }

    pub async fn start_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let status = self.services.start_service(workspace_id, service_id).await?;
        self.maybe_spawn_mcp_reconnect(workspace_id, rt).await;
        Ok(status)
    }

    pub async fn stop_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        self.ensure_runtime(workspace_id).await?;
        self.services.stop_service(workspace_id, service_id).await
    }

    pub async fn restart_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let status = self.services.restart_service(workspace_id, service_id).await?;
        self.maybe_spawn_mcp_reconnect(workspace_id, rt).await;
        Ok(status)
    }

    pub async fn start_scheduled_job_run(
        self: &Arc<Self>,
        workspace_id: &str,
        job_id: &str,
        source: &str,
    ) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let job = rt
            .schedules_file
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .cloned()
            .ok_or_else(|| format!("scheduled job `{job_id}` not found"))?;

        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!(
            "sess_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let run_wf_name = format!("job:{}", job.id);
        let started_at = Utc::now().to_rfc3339();
        let input_raw = match job.target {
            ScheduledJobTarget::Bash => json!({
                "target": "bash",
                "command": job.command,
                "script": job.script,
                "cwd": job.cwd,
            }),
            ScheduledJobTarget::Ts => json!({
                "target": "ts",
                "runtime": job.runtime.unwrap_or_default().as_str(),
                "script": job.script,
                "args": job.args,
            }),
            ScheduledJobTarget::Tool => json!({
                "target": "tool",
                "tool_name": job.tool_name,
                "args": job.args,
            }),
        };
        let redacted_input = rt.redactor.redact_json(&input_raw);

        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: run_wf_name,
            source: source.to_string(),
            origin: RunOrigin::from_source(source),
            parent_trace_id: None,
            status: RunStatus::Running,
            input_json: redacted_input.clone(),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: started_at.clone(),
            finished_at: None,
        };

        self.store.insert_run(&initial_preview).await?;
        let _ = self.events_tx.send(RunEvent::RunStarted {
            run: initial_preview.clone(),
        });

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        self.active_runs.fetch_add(1, Ordering::Relaxed);
        let state_c = self.clone();
        let ws_dir = PathBuf::from(&rt.workspace.path);
        let mut run_record = initial_preview.clone();
        let trace_id_c = trace_id.clone();

        tokio::spawn(async move {
            let step_type = match job.target {
                ScheduledJobTarget::Bash => "bash",
                ScheduledJobTarget::Ts => "ts",
                ScheduledJobTarget::Tool => "tool",
            };
            let step_started_at = Utc::now().to_rfc3339();
            let input_summary = rt.redactor.redact_str(
                &serde_json::to_string(&redacted_input).unwrap_or_else(|_| "{}".to_string()),
            );

            let mut step = StepExecutionRecord {
                id: 0,
                trace_id: trace_id_c.clone(),
                step_index: 0,
                step_id: job.id.clone(),
                step_type: step_type.to_string(),
                status: RunStatus::Running,
                model: None,
                input_summary,
                output_text: String::new(),
                output_json: None,
                tool_calls: Vec::new(),
                branch_decision: None,
                token_usage: TokenUsage::default(),
                reasoning_text: None,
                attempts: 1,
                latency_ms: 0,
                error: None,
                started_at: step_started_at,
                finished_at: None,
                parallel_group: None,
            };
            if let Ok(row_id) = state_c.store.insert_step(&step).await {
                step.id = row_id;
            }
            let _ = state_c.events_tx.send(RunEvent::StepStarted {
                trace_id: trace_id_c.clone(),
                session_id: session_id.clone(),
                step_id: step.step_id.clone(),
                step_type: step.step_type.clone(),
                step_index: 0,
            });

            let exec_start = Instant::now();
            let outcome = match job.target {
                ScheduledJobTarget::Bash => {
                    execute_scheduled_bash_script(
                        &job.id,
                        job.command.as_deref(),
                        job.script.as_deref(),
                        job.cwd.as_deref(),
                        &job.env,
                        job.timeout_ms,
                        job.max_output_chars,
                        &ws_dir,
                        &rt.resolver,
                        &rt.redactor,
                        Some(&cancel_token),
                    )
                    .await
                }
                ScheduledJobTarget::Ts => {
                    let args = if job.args.is_object() {
                        job.args.clone()
                    } else {
                        json!({})
                    };
                    let synth = ToolConfig {
                        name: job.id.clone(),
                        display_name: job.name.clone(),
                        tool_type: ToolType::Ts,
                        description: job.description.clone().unwrap_or_default(),
                        command: None,
                        args: Vec::new(),
                        cwd: job.cwd.clone(),
                        runtime: Some(job.runtime.unwrap_or_default()),
                        script: job.script.clone(),
                        code: job.code.clone(),
                        env: job.env.clone(),
                        url: None,
                        method: None,
                        headers: BTreeMap::new(),
                        body: None,
                        timeout_ms: job.timeout_ms,
                        max_output_chars: job.max_output_chars,
                        require_approval: false,
                        parameters: Some(json!({
                            "type": "object",
                            "additionalProperties": true
                        })),
                        output_schema: None,
                        source_file: None,
                    };
                    tokio::select! {
                        _ = cancel_token.cancelled() => {
                            ToolExecOutcome::Error(format!("scheduled job `{}` was cancelled", job.id))
                        }
                        res = execute_ts_tool(&synth, &args, &ws_dir, &rt.resolver, &rt.redactor) => res,
                    }
                }
                ScheduledJobTarget::Tool => {
                    let tool_name = job.tool_name.as_deref().unwrap_or("");
                    let args = if job.args.is_object() {
                        job.args.clone()
                    } else {
                        json!({})
                    };
                    tokio::select! {
                        _ = cancel_token.cancelled() => {
                            ToolExecOutcome::Error(format!("scheduled job `{}` was cancelled", job.id))
                        }
                        res = rt.registry.execute(tool_name, &args, &rt.resolver, &rt.redactor) => res,
                    }
                }
            };

            let elapsed_ms = exec_start.elapsed().as_millis() as u64;
            let finished_at = Utc::now().to_rfc3339();
            step.latency_ms = elapsed_ms;
            step.finished_at = Some(finished_at.clone());
            run_record.latency_ms = elapsed_ms;
            run_record.finished_at = Some(finished_at);

            if cancel_token.is_cancelled() {
                let msg = "Cancelled by user".to_string();
                step.status = RunStatus::Cancelled;
                step.output_text = msg.clone();
                step.error = Some(msg.clone());
                run_record.status = RunStatus::Cancelled;
                run_record.error = Some(msg);
            } else {
                match outcome {
                    ToolExecOutcome::Success(text) => {
                        step.status = RunStatus::Completed;
                        step.output_json = serde_json::from_str::<Value>(&text).ok();
                        step.output_text = text.clone();
                        run_record.status = RunStatus::Completed;
                        run_record.final_output = Some(text);
                    }
                    ToolExecOutcome::Error(err) | ToolExecOutcome::ValidationError(err) => {
                        step.status = RunStatus::Failed;
                        step.output_text = err.clone();
                        step.error = Some(err.clone());
                        run_record.status = RunStatus::Failed;
                        run_record.error = Some(err);
                    }
                }
            }

            let _ = state_c.store.finish_step(&step).await;
            let _ = state_c.events_tx.send(RunEvent::StepFinished {
                trace_id: trace_id_c.clone(),
                session_id: session_id.clone(),
                step,
            });
            let _ = state_c.store.finish_run(&run_record).await;
            let _ = state_c.events_tx.send(RunEvent::RunFinished { run: run_record });

            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(initial_preview)
    }

    fn parse_last_fire_local(
        last_fire_ts: Option<&String>,
        last_run_at: Option<&String>,
    ) -> Option<chrono::DateTime<Local>> {
        last_fire_ts
            .or(last_run_at)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Local))
    }

    fn job_target_label(job: &ScheduledJobConfig) -> String {
        match job.target {
            ScheduledJobTarget::Bash => "bash".to_string(),
            ScheduledJobTarget::Ts => format!("ts:{}", job.runtime.unwrap_or_default().as_str()),
            ScheduledJobTarget::Tool => {
                format!("tool:{}", job.tool_name.as_deref().unwrap_or("unknown"))
            }
        }
    }

    pub async fn list_schedules(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ScheduleStatusItem>, String> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self.store.list_workspaces().await?;
        let last_fire_map = self.scheduler_last_fire.read().await.clone();
        let last_skip_map = self.scheduler_last_skip.read().await.clone();
        let now_local = Local::now();
        let mut items = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter {
                if ws.id != target_ws {
                    continue;
                }
            }

            let wf_dir = Path::new(&ws.path).join("workflows");
            if wf_dir.exists() {
                if let Ok(entries) = std::fs::read_dir(&wf_dir) {
                    for entry in entries.flatten() {
                        if entry.path().extension().and_then(|x| x.to_str()) != Some("md") {
                            continue;
                        }
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let Ok(parsed) = parse_workflow_markdown(&raw) else {
                            continue;
                        };
                        let Some(sched) = &parsed.schedule else {
                            continue;
                        };

                        let key = (ws.id.clone(), format!("wf:{}", parsed.name));
                        let latest = self
                            .store
                            .latest_scheduled_run(&ws.id, &parsed.name)
                            .await?;
                        let mem_ts = last_fire_map.get(&key);
                        let (last_trace_id, last_run_at, last_run_status) = match latest {
                            Some((tid, ts, st)) => (Some(tid), Some(ts), Some(st)),
                            None => (None, mem_ts.cloned(), None),
                        };

                        let eval = evaluate_schedule_at(sched, &now_local);
                        let last_fire_local =
                            Self::parse_last_fire_local(mem_ts, last_run_at.as_ref());
                        let upcoming_runs = if sched.enabled {
                            preview_next_fires_with_last_fire(
                                sched,
                                &now_local,
                                last_fire_local.as_ref(),
                                5,
                            )
                        } else {
                            Vec::new()
                        };
                        let next_run_at = upcoming_runs.first().map(|f| f.fire_at.clone());
                        let token_budget_status = self
                            .compute_token_budget_status(&ws.id, &parsed)
                            .await;
                        let effective_base = match eval.rule_index {
                            Some(idx) => effective_rule_input(sched, idx),
                            None => sched.input.clone(),
                        };
                        let merged_default = apply_input_defaults(&parsed, &effective_base);
                        let default_input = match merged_default {
                            Value::Object(ref map) if !map.is_empty() => Some(merged_default),
                            _ => None,
                        };
                        let last_skip_reason = last_skip_map.get(&key).cloned();

                        items.push(ScheduleStatusItem {
                            kind: ScheduleItemKind::Workflow,
                            item_id: parsed.name.clone(),
                            display_name: parsed.name.clone(),
                            description: parsed.description.clone(),
                            target_label: "workflow".to_string(),
                            workspace_id: ws.id.clone(),
                            workspace_name: ws.name.clone(),
                            workflow_name: parsed.name,
                            expression: sched.expression.clone(),
                            enabled: sched.enabled,
                            last_run_at,
                            last_run_status,
                            last_trace_id,
                            next_run_at,
                            rules: sched.rules.clone(),
                            active_rule_index: eval.rule_index,
                            active_rule_label: eval.rule_label,
                            in_silent_window: eval.in_silent_window,
                            upcoming_runs,
                            token_budget_status,
                            default_input,
                            last_skip_reason,
                        });
                    }
                }
            }

            if let Ok(rt) = self.ensure_runtime(&ws.id).await {
                for job in &rt.schedules_file.jobs {
                    let parsed_sched = parse_schedule(&job.schedule).ok().map(|mut s| {
                        s.enabled = job.enabled;
                        s
                    });
                    let key = (ws.id.clone(), format!("job:{}", job.id));
                    let run_wf_name = format!("job:{}", job.id);
                    let latest = self
                        .store
                        .latest_run_for_workflow(&ws.id, &run_wf_name)
                        .await?;
                    let mem_ts = last_fire_map.get(&key);
                    let (last_trace_id, last_run_at, last_run_status) = match latest {
                        Some((tid, ts, st)) => (Some(tid), Some(ts), Some(st)),
                        None => (None, mem_ts.cloned(), None),
                    };
                    let last_fire_local = Self::parse_last_fire_local(mem_ts, last_run_at.as_ref());
                    let (
                        expression,
                        rules,
                        active_rule_index,
                        active_rule_label,
                        in_silent_window,
                        upcoming_runs,
                        next_run_at,
                    ) = match parsed_sched.as_ref() {
                        Some(s) => {
                            let eval = evaluate_schedule_at(s, &now_local);
                            let upcoming = if s.enabled {
                                preview_next_fires_with_last_fire(
                                    s,
                                    &now_local,
                                    last_fire_local.as_ref(),
                                    5,
                                )
                            } else {
                                Vec::new()
                            };
                            let next_at = upcoming.first().map(|f| f.fire_at.clone());
                            (
                                s.expression.clone(),
                                s.rules.clone(),
                                eval.rule_index,
                                eval.rule_label,
                                eval.in_silent_window,
                                upcoming,
                                next_at,
                            )
                        }
                        None => (
                            String::new(),
                            Vec::new(),
                            None,
                            None,
                            false,
                            Vec::new(),
                            None,
                        ),
                    };

                    items.push(ScheduleStatusItem {
                        kind: ScheduleItemKind::Job,
                        item_id: job.id.clone(),
                        display_name: job.name.clone().unwrap_or_else(|| job.id.clone()),
                        description: job.description.clone(),
                        target_label: Self::job_target_label(job),
                        workspace_id: ws.id.clone(),
                        workspace_name: ws.name.clone(),
                        workflow_name: run_wf_name,
                        expression,
                        enabled: job.enabled,
                        last_run_at,
                        last_run_status,
                        last_trace_id,
                        next_run_at,
                        rules,
                        active_rule_index,
                        active_rule_label,
                        in_silent_window,
                        upcoming_runs,
                        token_budget_status: None,
                        default_input: None,
                        last_skip_reason: None,
                    });
                }
            }
        }

        items.sort_by(|a, b| {
            let ka = if a.kind == ScheduleItemKind::Job { 0 } else { 1 };
            let kb = if b.kind == ScheduleItemKind::Job { 0 } else { 1 };
            ka.cmp(&kb)
                .then_with(|| a.display_name.cmp(&b.display_name))
        });
        Ok(items)
    }

    pub async fn in_process_request(
        self: &Arc<Self>,
        method_str: &str,
        path: &str,
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        let method = Method::from_bytes(method_str.as_bytes()).map_err(|e| e.to_string())?;
        let app = routes::router(self.clone());
        let mut builder = Request::builder().method(method).uri(path);
        let req_body = if let Some(b) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(b)
        } else {
            Body::empty()
        };
        let req = builder.body(req_body).map_err(|e| e.to_string())?;
        let Ok(resp) = app.oneshot(req).await;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        Ok((status, text))
    }

    pub async fn in_process_request_with_headers(
        self: &Arc<Self>,
        method_str: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        let method = Method::from_bytes(method_str.as_bytes()).map_err(|e| e.to_string())?;
        let app = routes::router(self.clone());
        let mut req_builder = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            req_builder = req_builder.header(*k, *v);
        }
        let has_content_type = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        let req_body = if let Some(b) = body {
            if !has_content_type {
                req_builder = req_builder.header("content-type", "application/json");
            }
            Body::from(b)
        } else {
            Body::empty()
        };
        let req = req_builder.body(req_body).map_err(|e| e.to_string())?;
        let Ok(resp) = app.oneshot(req).await;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        Ok((status, text))
    }

    pub async fn record_trigger_failure(
        self: &Arc<Self>,
        workspace_id: &str,
        workflow_name: &str,
        trigger_id: &str,
        source: &str,
        raw_input: Value,
        error_message: String,
    ) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let now = Utc::now().to_rfc3339();
        let rec = RunRecord {
            trace_id,
            session_id,
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: workflow_name.to_string(),
            source: source.to_string(),
            origin: RunOrigin {
                kind: source.to_string(),
                trigger_id: Some(trigger_id.to_string()),
            },
            parent_trace_id: None,
            status: RunStatus::Failed,
            input_json: rt.redactor.redact_json(&raw_input),
            final_output: None,
            error: Some(error_message),
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: now.clone(),
            finished_at: Some(now),
        };
        self.store.insert_run(&rec).await?;
        let _ = self.events_tx.send(RunEvent::RunFinished { run: rec.clone() });
        Ok(rec)
    }

    pub async fn dispatch_webhook_trigger(
        self: &Arc<Self>,
        workspace_id: &str,
        workflow_name: &str,
        trigger_id: &str,
        headers: &HeaderMap,
        query: BTreeMap<String, String>,
        raw_body: &[u8],
    ) -> Result<String, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|_| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let detail = self
            .get_workflow_detail(workspace_id, workflow_name)
            .await
            .map_err(|_| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let workflow = detail
            .parsed
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let trigger = workflow
            .triggers
            .iter()
            .find(|t| {
                t.enabled
                    && t.trigger_type.trim().eq_ignore_ascii_case("webhook")
                    && t.effective_id() == trigger_id
            })
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;

        let secret_ref = trigger
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    "webhook secret is not configured".to_string(),
                )
            })?;
        let expected_secret = rt
            .resolver
            .resolve_secret_ref(secret_ref, &rt.redactor)
            .map_err(|e| {
                (
                    StatusCode::UNAUTHORIZED,
                    format!("webhook secret is unavailable: {e}"),
                )
            })?;
        let presented_secret = headers
            .get("x-marklet-secret")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .or_else(|| {
                headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .and_then(|s| {
                        if s.len() >= 7 && s[..7].eq_ignore_ascii_case("bearer ") {
                            Some(s[7..].trim())
                        } else {
                            None
                        }
                    })
            })
            .unwrap_or("");
        if presented_secret.is_empty()
            || !constant_time_eq(presented_secret.as_bytes(), expected_secret.as_bytes())
        {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing webhook secret".to_string(),
            ));
        }

        let content_type_is_json = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase().contains("json"))
            .unwrap_or(false);
        let body_val = if raw_body.iter().all(|b| b.is_ascii_whitespace()) {
            Value::Object(serde_json::Map::new())
        } else {
            match serde_json::from_slice::<Value>(raw_body) {
                Ok(v) => v,
                Err(e) => {
                    if trigger.input.is_empty() || content_type_is_json {
                        let msg = format!("invalid_trigger_input: invalid JSON body: {e}");
                        let _ = self
                            .record_trigger_failure(
                                workspace_id,
                                &workflow.name,
                                trigger_id,
                                "webhook",
                                Value::String(String::from_utf8_lossy(raw_body).to_string()),
                                msg.clone(),
                            )
                            .await;
                        return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                    }
                    Value::String(String::from_utf8_lossy(raw_body).to_string())
                }
            }
        };

        let mut headers_map = serde_json::Map::new();
        for (k, v) in headers {
            let lower = k.as_str().to_ascii_lowercase();
            if lower == "x-marklet-secret" || lower == "authorization" {
                continue;
            }
            if let Ok(val_str) = v.to_str() {
                headers_map.insert(lower, Value::String(val_str.to_string()));
            }
        }
        let mut query_map = serde_json::Map::new();
        for (k, v) in query {
            query_map.insert(k, Value::String(v));
        }

        let candidate = if !trigger.input.is_empty() {
            let mut extra_scope = serde_json::Map::new();
            extra_scope.insert("body".to_string(), body_val.clone());
            extra_scope.insert("headers".to_string(), Value::Object(headers_map));
            extra_scope.insert("query".to_string(), Value::Object(query_map));
            let ctx = RunContext {
                extra_scope,
                ..RunContext::default()
            };
            match render_tool_args(&trigger.input, &ctx) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("invalid_trigger_input: failed to render trigger input: {e}");
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            }
        } else {
            match &body_val {
                Value::Object(_) => body_val.clone(),
                _ => {
                    let msg = "invalid_trigger_input: webhook JSON body must be an object when `trigger.input` is omitted".to_string();
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            }
        };

        let input = apply_input_defaults(&workflow, &candidate);
        if let Err(e) = validate_run_input(&workflow, &input) {
            let msg = format!("invalid_trigger_input: {e}");
            let _ = self
                .record_trigger_failure(
                    workspace_id,
                    &workflow.name,
                    trigger_id,
                    "webhook",
                    input,
                    msg.clone(),
                )
                .await;
            return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
        }

        let run = self
            .start_run(StartRunRequest {
                workspace_id: workspace_id.to_string(),
                workflow_name: workflow.name.clone(),
                input,
                session_id: None,
                source: "webhook".to_string(),
                origin: Some(RunOrigin {
                    kind: "webhook".to_string(),
                    trigger_id: Some(trigger_id.to_string()),
                }),
            })
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        Ok(run.trace_id)
    }

    pub async fn refresh_trigger_watchers(&self) {
        if !self.trigger_watcher_started.load(Ordering::SeqCst)
            || self.shutdown_done.load(Ordering::SeqCst)
        {
            return;
        }
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if self.trigger_watcher_tx.send(ack_tx).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
        }
    }

    async fn collect_file_watch_triggers(&self) -> (Vec<PathBuf>, Vec<CompiledFileWatch>) {
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return (Vec::new(), Vec::new());
        };
        let mut watch_dirs: HashSet<PathBuf> = HashSet::new();
        let mut compiled = Vec::new();

        for ws in workspaces {
            let ws_dir = PathBuf::from(&ws.path);
            let wf_dir = ws_dir.join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let ws_canon = canonicalize_event_path(&ws_dir);
            let Ok(entries) = std::fs::read_dir(&wf_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|x| x.to_str()) != Some("md") {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(parsed) = parse_workflow_markdown(&raw) else {
                    continue;
                };
                for trig in parsed.triggers {
                    if !trig.enabled
                        || !trig.trigger_type.trim().eq_ignore_ascii_case("file_watch")
                        || trig.paths.is_empty()
                    {
                        continue;
                    }
                    let Ok(debounce_ms) = trig.debounce_ms() else {
                        continue;
                    };
                    let events: HashSet<String> = trig.effective_events().into_iter().collect();
                    let mut matchers = Vec::new();
                    for raw_pat in &trig.paths {
                        if let Some((watch_dir, matcher)) =
                            compile_watch_pattern(&ws_dir, &ws_canon, raw_pat)
                        {
                            watch_dirs.insert(watch_dir);
                            matchers.push(matcher);
                        }
                    }
                    if !matchers.is_empty() {
                        compiled.push(CompiledFileWatch {
                            workspace_id: ws.id.clone(),
                            ws_canon: ws_canon.clone(),
                            workflow_name: parsed.name.clone(),
                            trigger_id: trig.effective_id().to_string(),
                            events,
                            debounce_ms,
                            matchers,
                        });
                    }
                }
            }
        }

        let mut dirs_vec: Vec<PathBuf> = watch_dirs.into_iter().collect();
        dirs_vec.sort();
        (dirs_vec, compiled)
    }

    pub async fn start_trigger_watcher(self: &Arc<Self>) {
        let Some(mut reload_rx) = self
            .trigger_watcher_rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
        else {
            return;
        };
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._trigger_watcher_stop.write().await;
            *guard = Some(stop_tx);
        }

        let (fs_tx, mut fs_rx) = tokio::sync::mpsc::unbounded_channel::<notify::Result<notify::Event>>();
        let (init_dirs, mut compiled) = self.collect_file_watch_triggers().await;
        let mut active_watcher = build_trigger_notify_watcher(&init_dirs, &fs_tx);
        self.trigger_watcher_started.store(true, Ordering::SeqCst);

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut pending: HashMap<(String, String, String, String), PendingFileWatchEvent> =
                HashMap::new();

            loop {
                let next_deadline = pending.values().map(|v| v.deadline).min();
                let sleep_fut = async {
                    match next_deadline {
                        Some(dl) => tokio::time::sleep_until(dl).await,
                        None => std::future::pending::<()>().await,
                    }
                };

                tokio::select! {
                    _ = &mut stop_rx => {
                        drop(active_watcher);
                        break;
                    }
                    msg = reload_rx.recv() => {
                        match msg {
                            Some(ack_tx) => {
                                let Some(state) = state_weak.upgrade() else {
                                    let _ = ack_tx.send(());
                                    break;
                                };
                                let (dirs, next_compiled) = state.collect_file_watch_triggers().await;
                                active_watcher = build_trigger_notify_watcher(&dirs, &fs_tx);
                                compiled = next_compiled;
                                let _ = ack_tx.send(());
                            }
                            None => break,
                        }
                    }
                    maybe_fs = fs_rx.recv() => {
                        let Some(res) = maybe_fs else {
                            break;
                        };
                        let Ok(ev) = res else {
                            continue;
                        };
                        let Some(kind) = map_notify_event_kind(&ev.kind) else {
                            continue;
                        };
                        for path in &ev.paths {
                            let canon = canonicalize_event_path(path);
                            if kind != "delete" && canon.is_dir() {
                                continue;
                            }
                            let canon_str = canon.to_string_lossy().to_string();
                            for sub in &compiled {
                                if !sub.events.contains(kind) {
                                    continue;
                                }
                                if let Ok(ws_rel) = canon.strip_prefix(&sub.ws_canon) {
                                    let ws_rel_s = ws_rel.to_string_lossy().replace('\\', "/");
                                    if (ws_rel_s == ".marklet"
                                        || ws_rel_s.starts_with(".marklet/")
                                        || ws_rel_s == ".git"
                                        || ws_rel_s.starts_with(".git/"))
                                        && !sub.matchers.iter().any(|m| m.allows_hidden_internal)
                                    {
                                        continue;
                                    }
                                }
                                let mut matched_rel: Option<String> = None;
                                for m in &sub.matchers {
                                    if let Ok(rel) = canon.strip_prefix(&m.base_canon) {
                                        let rel_s = rel.to_string_lossy().replace('\\', "/");
                                        if m.regex.is_match(&rel_s) {
                                            let eff_path = canon
                                                .strip_prefix(&sub.ws_canon)
                                                .map(|p| p.to_string_lossy().replace('\\', "/"))
                                                .unwrap_or_else(|_| canon_str.clone());
                                            matched_rel = Some(eff_path);
                                            break;
                                        }
                                    }
                                }
                                if let Some(effective_path) = matched_rel {
                                    let key = (
                                        sub.workspace_id.clone(),
                                        sub.workflow_name.clone(),
                                        sub.trigger_id.clone(),
                                        canon_str.clone(),
                                    );
                                    let deadline = tokio::time::Instant::now()
                                        + Duration::from_millis(sub.debounce_ms);
                                    pending.insert(
                                        key,
                                        PendingFileWatchEvent {
                                            deadline,
                                            workspace_id: sub.workspace_id.clone(),
                                            workflow_name: sub.workflow_name.clone(),
                                            trigger_id: sub.trigger_id.clone(),
                                            event_kind: kind.to_string(),
                                            path: canon_str.clone(),
                                            effective_path,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    _ = sleep_fut => {
                        let now = tokio::time::Instant::now();
                        let due_keys: Vec<_> = pending
                            .iter()
                            .filter(|(_, v)| v.deadline <= now)
                            .map(|(k, _)| k.clone())
                            .collect();
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        for k in due_keys {
                            if let Some(item) = pending.remove(&k) {
                                let state_c = state.clone();
                                tokio::spawn(async move {
                                    state_c.dispatch_file_watch_trigger(item).await;
                                });
                            }
                        }
                    }
                }
            }
        });
    }

    async fn dispatch_file_watch_trigger(self: &Arc<Self>, evt: PendingFileWatchEvent) {
        let Ok(detail) = self
            .get_workflow_detail(&evt.workspace_id, &evt.workflow_name)
            .await
        else {
            return;
        };
        let Some(workflow) = detail.parsed else {
            return;
        };
        let Some(trigger) = workflow.triggers.iter().find(|t| {
            t.enabled
                && t.trigger_type.trim().eq_ignore_ascii_case("file_watch")
                && t.effective_id() == evt.trigger_id
        }) else {
            return;
        };

        let mut event_obj = serde_json::Map::new();
        event_obj.insert("path".to_string(), Value::String(evt.effective_path.clone()));
        event_obj.insert("abs_path".to_string(), Value::String(evt.path.clone()));
        event_obj.insert("kind".to_string(), Value::String(evt.event_kind.clone()));

        let candidate = if !trigger.input.is_empty() {
            let mut extra_scope = serde_json::Map::new();
            extra_scope.insert("event".to_string(), Value::Object(event_obj.clone()));
            extra_scope.insert("path".to_string(), Value::String(evt.effective_path.clone()));
            extra_scope.insert("kind".to_string(), Value::String(evt.event_kind.clone()));
            let ctx = RunContext {
                extra_scope,
                ..RunContext::default()
            };
            match render_tool_args(&trigger.input, &ctx) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "invalid_trigger_input: failed to render file_watch trigger input: {e}"
                    );
                    let _ = self
                        .record_trigger_failure(
                            &evt.workspace_id,
                            &workflow.name,
                            &evt.trigger_id,
                            "file_watch",
                            Value::Object(event_obj),
                            msg,
                        )
                        .await;
                    return;
                }
            }
        } else {
            let mut default_input = serde_json::Map::new();
            default_input.insert("path".to_string(), Value::String(evt.effective_path.clone()));
            default_input.insert("event".to_string(), Value::String(evt.event_kind.clone()));
            Value::Object(default_input)
        };

        let input = apply_input_defaults(&workflow, &candidate);
        if let Err(e) = validate_run_input(&workflow, &input) {
            let msg = format!("invalid_trigger_input: {e}");
            let _ = self
                .record_trigger_failure(
                    &evt.workspace_id,
                    &workflow.name,
                    &evt.trigger_id,
                    "file_watch",
                    input,
                    msg,
                )
                .await;
            return;
        }

        let _ = self
            .start_run(StartRunRequest {
                workspace_id: evt.workspace_id,
                workflow_name: workflow.name,
                input,
                session_id: None,
                source: "file_watch".to_string(),
                origin: Some(RunOrigin {
                    kind: "file_watch".to_string(),
                    trigger_id: Some(evt.trigger_id),
                }),
            })
            .await;
    }
}

struct CompiledWatchMatcher {
    base_canon: PathBuf,
    regex: TriggerGlobRegex,
    allows_hidden_internal: bool,
}

struct CompiledFileWatch {
    workspace_id: String,
    ws_canon: PathBuf,
    workflow_name: String,
    trigger_id: String,
    events: HashSet<String>,
    debounce_ms: u64,
    matchers: Vec<CompiledWatchMatcher>,
}

struct PendingFileWatchEvent {
    deadline: tokio::time::Instant,
    workspace_id: String,
    workflow_name: String,
    trigger_id: String,
    event_kind: String,
    path: String,
    effective_path: String,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ba = *a.get(i).unwrap_or(&0);
        let bb = *b.get(i).unwrap_or(&0);
        diff |= ba ^ bb;
    }
    std::hint::black_box(diff) == 0
}

fn canonicalize_event_path(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return c;
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(cp) = parent.canonicalize() {
            return cp.join(name);
        }
    }
    p.to_path_buf()
}

fn map_notify_event_kind(kind: &EventKind) -> Option<&'static str> {
    match kind {
        EventKind::Create(_) => Some("create"),
        EventKind::Modify(notify::event::ModifyKind::Name(
            notify::event::RenameMode::From,
        )) => Some("delete"),
        EventKind::Modify(_) => Some("modify"),
        EventKind::Remove(_) => Some("delete"),
        _ => None,
    }
}

fn compile_watch_pattern(
    ws_dir: &Path,
    ws_canon: &Path,
    raw_pattern: &str,
) -> Option<(PathBuf, CompiledWatchMatcher)> {
    let trimmed = raw_pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slash_norm = trimmed.replace('\\', "/");
    let allows_hidden_internal = slash_norm.starts_with(".marklet")
        || slash_norm.starts_with("./.marklet")
        || slash_norm.starts_with(".git")
        || slash_norm.starts_with("./.git");
    let is_tilde = slash_norm == "~" || slash_norm.starts_with("~/");
    let is_abs = Path::new(trimmed).is_absolute() || slash_norm.starts_with('/');

    if !is_tilde && !is_abs {
        let regex = compile_trigger_glob(trimmed).ok()?;
        let watch_dir = if ws_canon.exists() {
            ws_canon.to_path_buf()
        } else {
            ws_dir.to_path_buf()
        };
        return Some((
            watch_dir,
            CompiledWatchMatcher {
                base_canon: ws_canon.to_path_buf(),
                regex,
                allows_hidden_internal,
            },
        ));
    }

    let expanded = expand_tilde_path(trimmed);
    let mut prefix = PathBuf::new();
    let mut glob_parts: Vec<String> = Vec::new();
    let mut hit_wildcard = false;

    for comp in expanded.components() {
        match comp {
            std::path::Component::Prefix(p) => prefix.push(p.as_os_str()),
            std::path::Component::RootDir => prefix.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if hit_wildcard {
                    glob_parts.push("..".to_string());
                } else {
                    prefix.push("..");
                }
            }
            std::path::Component::Normal(s) => {
                let s_str = s.to_string_lossy();
                if hit_wildcard || s_str.contains('*') || s_str.contains('?') || s_str.contains('[') {
                    hit_wildcard = true;
                    glob_parts.push(s_str.to_string());
                } else {
                    prefix.push(s);
                }
            }
        }
    }

    if !hit_wildcard {
        if let Some(name) = prefix.file_name().map(|n| n.to_string_lossy().to_string()) {
            glob_parts.push(name);
            prefix.pop();
        }
    }

    while !prefix.exists() {
        let Some(name) = prefix.file_name().map(|n| n.to_string_lossy().to_string()) else {
            break;
        };
        glob_parts.insert(0, name);
        if !prefix.pop() {
            break;
        }
    }

    if !prefix.exists() || glob_parts.is_empty() {
        return None;
    }

    let watch_canon = canonicalize_event_path(&prefix);
    let rel_glob = glob_parts.join("/");
    let regex = compile_trigger_glob(&rel_glob).ok()?;
    Some((
        watch_canon.clone(),
        CompiledWatchMatcher {
            base_canon: watch_canon,
            regex,
            allows_hidden_internal: true,
        },
    ))
}

fn build_trigger_notify_watcher(
    dirs: &[PathBuf],
    fs_tx: &tokio::sync::mpsc::UnboundedSender<notify::Result<notify::Event>>,
) -> Option<RecommendedWatcher> {
    if dirs.is_empty() {
        return None;
    }
    let tx = fs_tx.clone();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .ok()?;
    for dir in dirs {
        if dir.exists() {
            let _ = watcher.watch(dir, RecursiveMode::Recursive);
        }
    }
    Some(watcher)
}

/// Evaluates an ordered multi-rule `NormalizedSchedule` against the shared `last_interval_fire`
/// and `last_cron_minute` clocks, returning `Some(rule_idx)` when the active rule is due to fire.
pub fn check_multi_rule_schedule_due(
    sched: &NormalizedSchedule,
    key: &(String, String),
    now_inst: Instant,
    now_local: &chrono::DateTime<Local>,
    minute_key: i64,
    last_interval_fire: &mut HashMap<(String, String), Instant>,
    last_cron_minute: &mut HashMap<(String, String), i64>,
) -> Option<usize> {
    let eval = evaluate_schedule_at(sched, now_local);
    let rule_idx = eval.rule_index?;
    let rule = sched.rules.get(rule_idx)?;
    match &rule.kind {
        ScheduleKind::IntervalSecs(secs) => match last_interval_fire.get(key) {
            None => {
                last_interval_fire.insert(key.clone(), now_inst);
                None
            }
            Some(prev) => {
                if now_inst.duration_since(*prev) >= Duration::from_secs(*secs) {
                    last_interval_fire.insert(key.clone(), now_inst);
                    Some(rule_idx)
                } else {
                    None
                }
            }
        },
        ScheduleKind::Cron(expr) => {
            if cron_matches(expr, now_local) && last_cron_minute.get(key) != Some(&minute_key) {
                last_cron_minute.insert(key.clone(), minute_key);
                last_interval_fire.insert(key.clone(), now_inst);
                Some(rule_idx)
            } else {
                None
            }
        }
    }
}

pub async fn start_http_server(
    state: Arc<DaemonState>,
    host: &str,
    port: u16,
    allow_ephemeral_fallback: bool,
) -> Result<(SocketAddr, JoinHandle<()>), String> {
    let primary_addr = format!("{host}:{port}");
    let listener = match tokio::net::TcpListener::bind(&primary_addr).await {
        Ok(l) => l,
        Err(err) if allow_ephemeral_fallback && port != 0 => {
            let _ = err;
            tokio::net::TcpListener::bind(format!("{host}:0"))
                .await
                .map_err(|e| format!("failed to bind daemon HTTP listener: {e}"))?
        }
        Err(err) => {
            return Err(format!("failed to bind `{primary_addr}`: {err}"));
        }
    };

    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let url = format!("http://{}", bound_addr);
    {
        let mut guard = state.listen_url.write().await;
        *guard = Some(url.clone());
    }

    let discovery = DaemonDiscovery {
        pid: std::process::id(),
        url,
        port: bound_addr.port(),
        started_at: Utc::now().to_rfc3339(),
    };
    let discovery_path = state.marklet_home.join("daemon.json");
    if let Ok(json_str) = serde_json::to_string_pretty(&discovery) {
        let _ = std::fs::write(&discovery_path, json_str);
    }

    let router = routes::router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok((bound_addr, handle))
}

pub async fn discover_healthy_daemon(marklet_home: &Path) -> Option<DaemonDiscovery> {
    let path = marklet_home.join("daemon.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let info: DaemonDiscovery = serde_json::from_str(&raw).ok()?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(600))
        .build()
        .ok()?;
    let resp = client.get(format!("{}/api/v1/health", info.url)).send().await.ok()?;
    if resp.status().is_success() {
        Some(info)
    } else {
        None
    }
}

fn collect_referenced_mcp_servers(
    workflow: &ParsedWorkflow,
    configured_mcp: &HashSet<String>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for step in &workflow.steps {
        if let Some(tool_name) = step.tool.as_deref() {
            if let Some((prefix, _)) = tool_name.trim().split_once('.') {
                if configured_mcp.contains(prefix) {
                    out.insert(prefix.to_string());
                }
            }
        }
        for allowed in &step.tools {
            let trimmed = allowed.trim();
            if trimmed == "*" {
                out.extend(configured_mcp.iter().cloned());
                return out;
            }
            if let Some(prefix) = trimmed.strip_suffix(".*") {
                if configured_mcp.contains(prefix) {
                    out.insert(prefix.to_string());
                }
            } else if let Some((prefix, _)) = trimmed.split_once('.') {
                if configured_mcp.contains(prefix) {
                    out.insert(prefix.to_string());
                }
            }
        }
    }
    out
}

fn resolve_workflow_path(wf_dir: &Path, name_or_file: &str) -> Result<PathBuf, String> {
    let direct = wf_dir.join(name_or_file);
    if direct.exists() {
        return Ok(direct);
    }
    let with_ext = wf_dir.join(format!("{}.md", name_or_file.trim_end_matches(".md")));
    if with_ext.exists() {
        return Ok(with_ext);
    }
    if wf_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(wf_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().and_then(|x| x.to_str()) == Some("md") {
                    if let Ok(raw) = std::fs::read_to_string(entry.path()) {
                        if let Ok(parsed) = parse_workflow_markdown(&raw) {
                            if parsed.name == name_or_file {
                                return Ok(entry.path());
                            }
                        }
                    }
                }
            }
        }
    }
    Err(format!("workflow `{name_or_file}` not found"))
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .trim()
        .trim_end_matches(".md")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "untitled_workflow".to_string()
    } else {
        clean
    }
}

/// Splits a YAML value tail into `(value_trimmed, trailing_comment_with_leading_space)`
/// while respecting single- and double-quoted strings.
fn split_yaml_value_and_comment(raw: &str) -> (&str, &str) {
    let bytes = raw.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'#' => {
                    let preceded_by_ws = i == 0 || bytes[i - 1].is_ascii_whitespace();
                    if preceded_by_ws {
                        let val_slice = raw[..i].trim();
                        let comment_start = raw[..i].trim_end().len();
                        return (val_slice, &raw[comment_start..]);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    (raw.trim(), "")
}

/// Patches only the `schedule` enabled state inside a workflow's YAML frontmatter in place,
/// preserving comments, formatting, schedule expression/input, and the Markdown body.
fn patch_workflow_schedule_enabled(
    raw: &str,
    parsed: &ParsedWorkflow,
    enabled: bool,
) -> Result<String, String> {
    let Some(sched) = &parsed.schedule else {
        return Err(format!(
            "workflow `{}` has no schedule configured",
            parsed.name
        ));
    };

    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_newline = raw.ends_with('\n');
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(ToString::to_string).collect();
    if had_trailing_newline && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    if lines.is_empty() || lines[0].trim() != "---" {
        return Err("workflow is missing opening YAML frontmatter `---`".to_string());
    }
    let Some(fm_end_idx) = lines.iter().enumerate().skip(1).find_map(|(i, l)| {
        if l.trim() == "---" {
            Some(i)
        } else {
            None
        }
    }) else {
        return Err("workflow is missing closing YAML frontmatter `---`".to_string());
    };

    let Some(sched_idx) = (1..fm_end_idx).find(|&i| {
        let line = &lines[i];
        !line.starts_with(' ')
            && !line.starts_with('\t')
            && line
                .strip_prefix("schedule:")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    }) else {
        return Err(format!(
            "could not locate top-level `schedule:` key in `{}` frontmatter",
            parsed.name
        ));
    };

    let after_colon = lines[sched_idx]
        .strip_prefix("schedule:")
        .unwrap_or("")
        .to_string();
    let (val_part, comment_part) = split_yaml_value_and_comment(&after_colon);
    let bool_str = if enabled { "true" } else { "false" };

    if val_part.is_empty() {
        // Block mapping under `schedule:`
        let mut block_end = sched_idx + 1;
        while block_end < fm_end_idx {
            let l = &lines[block_end];
            let trimmed = l.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || l.starts_with(' ')
                || l.starts_with('\t')
            {
                block_end += 1;
            } else {
                break;
            }
        }

        let child_indent = (sched_idx + 1..block_end)
            .find_map(|i| {
                let l = &lines[i];
                let trimmed = l.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    None
                } else {
                    let ws_len = l.len() - l.trim_start_matches([' ', '\t']).len();
                    Some(l[..ws_len].to_string())
                }
            })
            .unwrap_or_else(|| "  ".to_string());

        let enabled_line_idx = (sched_idx + 1..block_end).find(|&i| {
            let l = &lines[i];
            if let Some(rest) = l.strip_prefix(&child_indent) {
                !rest.starts_with(' ')
                    && !rest.starts_with('\t')
                    && rest.strip_prefix("enabled:").is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with(char::is_whitespace)
                    })
            } else {
                false
            }
        });

        if let Some(idx) = enabled_line_idx {
            let existing_tail = lines[idx]
                .strip_prefix(&child_indent)
                .and_then(|s| s.strip_prefix("enabled:"))
                .unwrap_or("")
                .to_string();
            let (_, trailing_comment) = split_yaml_value_and_comment(&existing_tail);
            lines[idx] = format!("{child_indent}enabled: {bool_str}{trailing_comment}");
        } else {
            let insert_at = (sched_idx + 1..block_end)
                .find(|&i| {
                    lines[i].strip_prefix(&child_indent).is_some_and(|rest| {
                        !rest.starts_with(' ')
                            && !rest.starts_with('\t')
                            && (rest.starts_with("every:") || rest.starts_with("cron:"))
                    })
                })
                .map(|i| i + 1)
                .unwrap_or(sched_idx + 1);
            lines.insert(insert_at, format!("{child_indent}enabled: {bool_str}"));
        }
    } else if val_part.starts_with('{') && val_part.ends_with('}') {
        // Inline YAML flow mapping: `schedule: { every: "5m", enabled: true }`
        let inner = val_part[1..val_part.len() - 1].trim();
        let new_inner = patch_flow_mapping_enabled(inner, bool_str);
        lines[sched_idx] = format!("schedule: {{ {new_inner} }}{comment_part}");
    } else {
        // Shorthand scalar: `schedule: "every 5m"` -> convert in-place to detailed block mapping
        let kind_key = match sched.kind {
            ScheduleKind::Cron(_) => "cron",
            ScheduleKind::IntervalSecs(_) => "every",
        };
        let quoted_expr =
            serde_json::to_string(&sched.expression).unwrap_or_else(|_| format!("\"{}\"", sched.expression));
        let header = format!("schedule:{comment_part}");
        let expr_line = format!("  {kind_key}: {quoted_expr}");
        let enabled_line = format!("  enabled: {bool_str}");
        lines.splice(sched_idx..=sched_idx, [header, expr_line, enabled_line]);
    }

    let mut updated = lines.join(eol);
    if had_trailing_newline {
        updated.push_str(eol);
    }

    let reparsed = parse_workflow_markdown(&updated).map_err(|diags| {
        format!(
            "toggled workflow failed to re-parse: {}",
            diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ")
        )
    })?;
    if reparsed.schedule.as_ref().map(|s| s.enabled) != Some(enabled) {
        return Err("failed to update workflow schedule enabled state".to_string());
    }
    Ok(updated)
}

fn patch_flow_mapping_enabled(inner: &str, bool_str: &str) -> String {
    if inner.trim().is_empty() {
        return format!("enabled: {bool_str}");
    }
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_single {
            cur.push(ch);
            if ch == '\'' {
                if chars.peek() == Some(&'\'') {
                    cur.push(chars.next().unwrap());
                } else {
                    in_single = false;
                }
            }
        } else if in_double {
            cur.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else if ch == '"' {
                in_double = false;
            }
        } else {
            match ch {
                '\'' => {
                    in_single = true;
                    cur.push(ch);
                }
                '"' => {
                    in_double = true;
                    cur.push(ch);
                }
                '{' | '[' => {
                    depth += 1;
                    cur.push(ch);
                }
                '}' | ']' => {
                    depth = depth.saturating_sub(1);
                    cur.push(ch);
                }
                ',' if depth == 0 => {
                    parts.push(cur.trim().to_string());
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }

    let mut replaced = false;
    for part in &mut parts {
        if let Some((k, _)) = part.split_once(':') {
            if k.trim() == "enabled" {
                *part = format!("enabled: {bool_str}");
                replaced = true;
            }
        }
    }
    if !replaced {
        parts.push(format!("enabled: {bool_str}"));
    }
    parts.join(", ")
}
