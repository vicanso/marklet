pub mod routes;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request};
use chrono::{Duration as ChronoDuration, Local, TimeZone, Utc};
use marklet_core::config::models::{
    config_to_entry, load_models_for_workspace, load_workspace_models_file, parse_models_yaml,
    serialize_models_yaml, validate_model_entry, ModelConfig, ModelProviderKind, PricingCurrency,
};
use marklet_core::config::schedule::{cron_matches, ScheduleKind};
use marklet_core::config::secrets::{extract_env_var_names, SecretRedactor, SecretResolver};
use marklet_core::config::tools::{
    load_tools_file, parse_tools_yaml, serialize_tools_yaml, McpServerConfig, ToolConfig,
    ToolsYamlFile,
};
use marklet_core::config::workflow::{
    collect_workspace_workflow_names, infer_input_fields, parse_workflow_markdown,
    validate_workflow_with_workflows, DiagnosticSeverity, InferredInputField, ParsedWorkflow,
    WorkflowDiagnostic,
};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::{ApprovalRequestRecord, RunEvent, RunRecord, RunStatus};
use marklet_core::engine::runner::{execute_workflow_run, validate_run_input, ExecuteRunParams};
use marklet_core::llm::TokenUsage;
use marklet_core::registry::mcp::McpServerStatus;
use marklet_core::registry::{ToolRegistry, UnifiedToolInfo};
use marklet_core::store::turso::{
    ActiveRunSummary, DailyStatsPoint, TursoStore, WorkflowUsageStats, WorkspaceRecord,
};
use marklet_core::store::starter::{ensure_starter_workspace, seed_workspace_files};
use notify::{EventKind, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

pub const DEFAULT_DAEMON_PORT: u16 = 17890;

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
            port: DEFAULT_DAEMON_PORT,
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
    pub model: String,
    pub step_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub inputs: Vec<InferredInputField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDetail {
    pub name: String,
    pub file_name: String,
    pub raw_markdown: String,
    pub parsed: Option<ParsedWorkflow>,
    pub inputs: Vec<InferredInputField>,
    pub diagnostics: Vec<WorkflowDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsOverview {
    pub tools: Vec<UnifiedToolInfo>,
    pub mcp_servers: Vec<McpServerStatus>,
    pub tool_configs: Vec<ToolConfig>,
    pub mcp_server_configs: Vec<McpServerConfig>,
    pub raw_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsOverview {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleStatusItem {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub expression: String,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub last_run_status: Option<RunStatus>,
    pub last_trace_id: Option<String>,
    pub next_run_at: Option<String>,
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
    pub registry: Arc<ToolRegistry>,
    pub models: BTreeMap<String, ModelConfig>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
}

pub struct DaemonState {
    pub marklet_home: PathBuf,
    pub store: Arc<TursoStore>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub runtimes: RwLock<HashMap<String, Arc<WorkspaceRuntime>>>,
    pub active_runs: AtomicUsize,
    pub running_cancels: RwLock<HashMap<String, CancellationToken>>,
    pub scheduler_last_fire: RwLock<HashMap<(String, String), String>>,
    pub started_at: Instant,
    pub approval_timeout_ms: u64,
    pub listen_url: RwLock<Option<String>>,
    _watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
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

        let state = Arc::new(Self {
            marklet_home: config.marklet_home.clone(),
            store,
            events_tx,
            approval_broker,
            runtimes: RwLock::new(HashMap::new()),
            active_runs: AtomicUsize::new(0),
            running_cancels: RwLock::new(HashMap::new()),
            scheduler_last_fire: RwLock::new(HashMap::new()),
            started_at: Instant::now(),
            approval_timeout_ms: config.approval_timeout_ms,
            listen_url: RwLock::new(None),
            _watcher_stop: RwLock::new(None),
            _scheduler_stop: RwLock::new(None),
        });

        let workspaces = state.store.list_workspaces().await?;
        for ws in workspaces {
            if Path::new(&ws.path).exists() {
                let _ = state.reload_workspace(&ws.id).await;
            }
        }

        state.start_file_watcher().await;
        if std::env::var("MARKLET_DISABLE_SCHEDULER").ok().as_deref() != Some("1") {
            state.start_scheduler().await;
        }
        Ok(state)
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
            let wf_dir = Path::new(&ws.path).join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let Ok(rt) = self.ensure_runtime(&ws.id).await else {
                continue;
            };
            let reg_tools = rt.registry.registered_names().await;
            let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
            let avail_wfs = collect_workspace_workflow_names(&wf_dir);
            let Ok(entries) = std::fs::read_dir(&wf_dir) else {
                continue;
            };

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
                let diags = validate_workflow_with_workflows(
                    &parsed,
                    Some(&reg_tools),
                    Some(&reg_models),
                    Some(&avail_wfs),
                );
                if diags.iter().any(|d| d.severity == DiagnosticSeverity::Error) {
                    continue;
                }

                let key = (ws.id.clone(), parsed.name.clone());
                let due = match &sched.kind {
                    ScheduleKind::IntervalSecs(secs) => match last_interval_fire.get(&key) {
                        None => {
                            last_interval_fire.insert(key.clone(), now_inst);
                            false
                        }
                        Some(prev) => {
                            if now_inst.duration_since(*prev) >= Duration::from_secs(*secs) {
                                last_interval_fire.insert(key.clone(), now_inst);
                                true
                            } else {
                                false
                            }
                        }
                    },
                    ScheduleKind::Cron(expr) => {
                        if cron_matches(expr, &now_local)
                            && last_cron_minute.get(&key) != Some(&minute_key)
                        {
                            last_cron_minute.insert(key.clone(), minute_key);
                            true
                        } else {
                            false
                        }
                    }
                };
                if !due {
                    continue;
                }

                // Prevent overlapping scheduled runs of the same workflow when already active or waiting approval.
                let has_inflight = self
                    .store
                    .list_runs(Some(&ws.id), None, None, 50)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .any(|r| {
                        r.workflow_name == parsed.name
                            && matches!(r.status, RunStatus::Running | RunStatus::WaitingApproval)
                    });
                if has_inflight {
                    continue;
                }

                {
                    let mut guard = self.scheduler_last_fire.write().await;
                    guard.insert(key.clone(), Utc::now().to_rfc3339());
                }

                let state_c = Arc::clone(self);
                let req = StartRunRequest {
                    workspace_id: ws.id.clone(),
                    workflow_name: parsed.name.clone(),
                    input: sched.input.clone(),
                    session_id: None,
                    source: "schedule".to_string(),
                };
                tokio::spawn(async move {
                    let _ = state_c.start_run(req).await;
                });
            }
        }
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
        let models =
            load_models_for_workspace(&self.marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
        let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
        registry
            .reload(&ws_dir, &tools_file, &resolver, &redactor)
            .await;

        let rt = Arc::new(WorkspaceRuntime {
            workspace: ws,
            tools_file,
            registry,
            models,
            resolver,
            redactor,
        });

        let servers = rt.registry.mcp_statuses().await;
        {
            let mut guard = self.runtimes.write().await;
            guard.insert(workspace_id.to_string(), rt.clone());
        }
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers,
        });

        Ok(rt)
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

    pub async fn list_workflows(&self, workspace_id: &str) -> Result<Vec<WorkflowSummary>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        if !wf_dir.exists() {
            return Ok(Vec::new());
        }
        let reg_tools = rt.registry.registered_names().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let avail_wfs = collect_workspace_workflow_names(&wf_dir);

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
                    let diags = validate_workflow_with_workflows(
                        &parsed,
                        Some(&reg_tools),
                        Some(&reg_models),
                        Some(&avail_wfs),
                    );
                    let error_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Error)
                        .count();
                    let warning_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Warning)
                        .count();
                    let inputs = infer_input_fields(&parsed);
                    let schedule = parsed.schedule.as_ref().map(|s| ScheduleSummary {
                        expression: s.expression.clone(),
                        enabled: s.enabled,
                    });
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
                    });
                }
                Err(diags) => {
                    list.push(WorkflowSummary {
                        name: fallback_name,
                        file_name,
                        description: Some("Syntax error in Markdown frontmatter".to_string()),
                        model: String::new(),
                        step_count: 0,
                        error_count: diags.len(),
                        warning_count: 0,
                        inputs: Vec::new(),
                        schedule: None,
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
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let avail_wfs = collect_workspace_workflow_names(&Path::new(&rt.workspace.path).join("workflows"));
        match parse_workflow_markdown(raw) {
            Ok(parsed) => {
                let diagnostics = validate_workflow_with_workflows(
                    &parsed,
                    Some(&reg_tools),
                    Some(&reg_models),
                    Some(&avail_wfs),
                );
                let inputs = infer_input_fields(&parsed);
                WorkflowDetail {
                    name: parsed.name.clone(),
                    file_name: file_name.to_string(),
                    raw_markdown: raw.to_string(),
                    parsed: Some(parsed),
                    inputs,
                    diagnostics,
                }
            }
            Err(diagnostics) => WorkflowDetail {
                name: fallback_name.to_string(),
                file_name: file_name.to_string(),
                raw_markdown: raw.to_string(),
                parsed: None,
                inputs: Vec::new(),
                diagnostics,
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
        Ok(workflow_name.to_string())
    }

    pub async fn save_tools_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        parse_tools_yaml(raw_yaml, "config/tools.yaml").map_err(|e| e.to_string())?;
        let cfg_dir = Path::new(&rt.workspace.path).join("config");
        std::fs::create_dir_all(&cfg_dir).map_err(|e| e.to_string())?;
        std::fs::write(cfg_dir.join("tools.yaml"), raw_yaml).map_err(|e| e.to_string())?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let mcp_servers = next_rt.registry.mcp_statuses().await;
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers: mcp_servers.clone(),
        });
        Ok(ToolsOverview {
            tools: next_rt.registry.list_tools().await,
            mcp_servers,
            tool_configs: next_rt.tools_file.tools.clone(),
            mcp_server_configs: next_rt.tools_file.mcp_servers.clone(),
            raw_yaml: raw_yaml.to_string(),
        })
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
        let mut next_file = rt.tools_file.clone();
        match original_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                let Some(idx) = next_file.tools.iter().position(|t| t.name == orig) else {
                    return Err(format!("tool `{orig}` not found"));
                };
                next_file.tools[idx] = config;
            }
            None => next_file.tools.push(config),
        }
        let yaml = serialize_tools_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_tools_yaml(workspace_id, &yaml).await
    }

    pub async fn delete_tool(
        &self,
        workspace_id: &str,
        tool_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.tools_file.clone();
        let before = next_file.tools.len();
        next_file.tools.retain(|t| t.name != tool_name);
        if next_file.tools.len() == before {
            return Err(format!("tool `{tool_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_tools_yaml(workspace_id, &yaml).await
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
        let mut next_file = rt.tools_file.clone();
        match original_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                let Some(idx) = next_file.mcp_servers.iter().position(|s| s.name == orig) else {
                    return Err(format!("mcp server `{orig}` not found"));
                };
                next_file.mcp_servers[idx] = config;
            }
            None => next_file.mcp_servers.push(config),
        }
        let yaml = serialize_tools_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_tools_yaml(workspace_id, &yaml).await
    }

    pub async fn delete_mcp_server(
        &self,
        workspace_id: &str,
        server_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.tools_file.clone();
        let before = next_file.mcp_servers.len();
        next_file.mcp_servers.retain(|s| s.name != server_name);
        if next_file.mcp_servers.len() == before {
            return Err(format!("mcp server `{server_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_tools_yaml(workspace_id, &yaml).await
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
        Ok(ModelsOverview {
            models: next_rt.models.values().cloned().collect(),
            raw_yaml: raw_yaml.to_string(),
        })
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

    pub async fn start_run(self: &Arc<Self>, req: StartRunRequest) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(&req.workspace_id).await?;
        let detail = self
            .get_workflow_detail(&req.workspace_id, &req.workflow_name)
            .await?;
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

        let input = if req.input.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            req.input
        };
        validate_run_input(&workflow, &input)?;

        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = req
            .session_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));

        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: workflow.name.clone(),
            source: req.source.clone(),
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
            let _ = execute_workflow_run(params).await;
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
                    if !matches!(detail.run.status, RunStatus::Running | RunStatus::WaitingApproval) {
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

    pub async fn list_schedules(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ScheduleStatusItem>, String> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self.store.list_workspaces().await?;
        let last_fire_map = self.scheduler_last_fire.read().await.clone();
        let now_utc = Utc::now();
        let now_local = Local::now();
        let mut items = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter {
                if ws.id != target_ws {
                    continue;
                }
            }
            let wf_dir = Path::new(&ws.path).join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&wf_dir) else {
                continue;
            };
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

                let latest = self
                    .store
                    .latest_scheduled_run(&ws.id, &parsed.name)
                    .await?;
                let (last_trace_id, last_run_at, last_run_status) = match latest {
                    Some((tid, ts, st)) => (Some(tid), Some(ts), Some(st)),
                    None => {
                        let mem_ts = last_fire_map
                            .get(&(ws.id.clone(), parsed.name.clone()))
                            .cloned();
                        (None, mem_ts, None)
                    }
                };

                let next_run_at = if !sched.enabled {
                    None
                } else {
                    match &sched.kind {
                        ScheduleKind::IntervalSecs(secs) => {
                            let step = ChronoDuration::seconds(*secs as i64);
                            let base = last_fire_map
                                .get(&(ws.id.clone(), parsed.name.clone()))
                                .or(last_run_at.as_ref())
                                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                                .map(|dt| dt.with_timezone(&Utc));
                            let next_dt = match base {
                                Some(b) if b + step > now_utc => b + step,
                                _ => now_utc + step,
                            };
                            Some(next_dt.to_rfc3339())
                        }
                        ScheduleKind::Cron(expr) => {
                            // Round up to next whole minute and scan forward up to 7 days.
                            let base_min = now_local
                                .with_timezone(&Local)
                                .timestamp()
                                .div_euclid(60)
                                * 60
                                + 60;
                            let mut found = None;
                            for offset in 0..(7 * 24 * 60) {
                                let ts = base_min + offset * 60;
                                if let Some(dt_utc) = chrono::DateTime::from_timestamp(ts, 0) {
                                    let dt_local = dt_utc.with_timezone(&Local);
                                    if cron_matches(expr, &dt_local) {
                                        found = Some(dt_utc.to_rfc3339());
                                        break;
                                    }
                                }
                            }
                            found
                        }
                    }
                };

                items.push(ScheduleStatusItem {
                    workspace_id: ws.id.clone(),
                    workspace_name: ws.name.clone(),
                    workflow_name: parsed.name,
                    expression: sched.expression.clone(),
                    enabled: sched.enabled,
                    last_run_at,
                    last_run_status,
                    last_trace_id,
                    next_run_at,
                });
            }
        }

        items.sort_by(|a, b| a.workflow_name.cmp(&b.workflow_name));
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
