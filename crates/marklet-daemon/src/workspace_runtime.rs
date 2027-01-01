use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use chrono::Utc;
use marklet_core::config::actors::{load_actors_yaml, ActorsYamlFile};
use marklet_core::config::connections::{load_connections_yaml, ConnectionsYamlFile};
use marklet_core::config::identity::{IdentityAuthority, IdentityEvent};
use marklet_core::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig,
};
use marklet_core::config::schedules::{
    load_schedules_file, migrate_scheduled_jobs, SchedulesYamlFile,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::snapshot::{RuntimeSnapshotInputs, WorkflowDirCache, WorkspaceSnapshot};
use marklet_core::config::tools::{load_tools_for_workspace, McpTransport, ToolsYamlFile};
use marklet_core::config::workflow::ParsedWorkflow;
use marklet_core::config::workspace::{load_workspace_config, WorkspaceConfig};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::RunEvent;
use marklet_core::registry::a2a::HybridA2AClient;
use marklet_core::registry::a2a_transport::{A2aTransport, ReqwestA2aTransport};
use marklet_core::registry::mcp::{McpRefreshOutcome, McpServerState};
use marklet_core::registry::{register_connection_secrets, ToolRegistry};
use marklet_core::store::starter::{
    ensure_starter_workspace, init_blank_workspace_dir, seed_workspace_files,
};
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::{broadcast, RwLock};
use tokio_util::sync::CancellationToken;

use crate::autorun::{AutorunClock, AutorunEngine, AutorunLoops, SystemClock};
use crate::services::ServiceManager;
use crate::types::{DaemonConfig, DaemonDiscovery};
use crate::DaemonState;

/// Loaded runtime resources (tools registry, models, secrets, services) for one workspace.
pub struct WorkspaceRuntime {
    pub workspace: WorkspaceRecord,
    pub tools_file: ToolsYamlFile,
    pub connections_file: ConnectionsYamlFile,
    pub actors_file: ActorsYamlFile,
    pub workspace_config: WorkspaceConfig,
    pub schedules_file: SchedulesYamlFile,
    pub registry: Arc<ToolRegistry>,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub mcp_reconnect_active: AtomicBool,
    pub mcp_refresh_active: AtomicBool,
    pub bg_cancel: CancellationToken,
}

struct LoadedWorkspaceConfigs {
    ws: WorkspaceRecord,
    ws_dir: PathBuf,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
    tools_file: ToolsYamlFile,
    connections_file: ConnectionsYamlFile,
    actors_file: ActorsYamlFile,
    workspace_config: WorkspaceConfig,
    schedules_file: SchedulesYamlFile,
    models: BTreeMap<String, ModelConfig>,
    default_model: Option<String>,
}

struct RuntimeReconnectGuard(Arc<WorkspaceRuntime>);

impl Drop for RuntimeReconnectGuard {
    fn drop(&mut self) {
        self.0.mcp_reconnect_active.store(false, Ordering::SeqCst);
    }
}

struct RuntimeRefreshGuard(Weak<WorkspaceRuntime>);

impl Drop for RuntimeRefreshGuard {
    fn drop(&mut self) {
        if let Some(rt) = self.0.upgrade() {
            rt.mcp_refresh_active.store(false, Ordering::SeqCst);
        }
    }
}

pub(crate) fn default_mcp_reconnect_interval() -> Duration {
    if let Ok(raw) = std::env::var("MARKLET_MCP_RECONNECT_SECS") {
        if let Ok(secs) = raw.trim().parse::<f64>() {
            if secs.is_finite() && secs > 0.0 {
                return Duration::from_secs_f64(secs.clamp(0.05, 3600.0));
            }
        }
    }
    Duration::from_secs(30)
}

pub(crate) fn default_mcp_refresh_interval_override() -> Option<Duration> {
    if let Ok(raw) = std::env::var("MARKLET_MCP_REFRESH_SECS") {
        if let Ok(secs) = raw.trim().parse::<f64>() {
            if secs.is_finite() && secs > 0.0 {
                return Some(Duration::from_secs_f64(secs.clamp(0.05, 86_400.0)));
            }
        }
    }
    None
}

fn spawn_mcp_reconnect_parts(
    runtimes: Arc<RwLock<HashMap<String, Arc<WorkspaceRuntime>>>>,
    events_tx: broadcast::Sender<RunEvent>,
    shutdown_done: Arc<AtomicBool>,
    reconnect_interval: Arc<RwLock<Duration>>,
    workspace_id: String,
    rt: Arc<WorkspaceRuntime>,
) {
    if shutdown_done.load(Ordering::SeqCst) {
        return;
    }
    if rt.mcp_reconnect_active.swap(true, Ordering::SeqCst) {
        return;
    }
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
                if all_connected {
                    return;
                }
            }
        }
    });
}

impl WorkspaceRuntime {
    /// Returns the names of all MCP servers configured in this workspace's tool configs.
    pub fn configured_mcp_servers(&self) -> HashSet<String> {
        self.tools_file
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    /// Returns the names of all A2A peers configured in this workspace's tool configs.
    pub fn configured_a2a_peers(&self) -> HashSet<String> {
        self.tools_file
            .a2a_peers
            .iter()
            .map(|p| p.name.clone())
            .collect()
    }

    /// Builds a synchronous validation snapshot backed by cached `Workflow`s and 1-lock dynamic tools.
    pub async fn validation_snapshot_with(
        &self,
        wf_cache: &WorkflowDirCache,
        marklet_home: &Path,
        configured_networks: HashSet<String>,
        actors_override: Option<&ActorsYamlFile>,
    ) -> WorkspaceSnapshot {
        let ws_path = Path::new(&self.workspace.path);
        let workflows = wf_cache.load(&ws_path.join("workflows"));
        let dynamic_tools = self.registry.dynamic_tool_overlay().await;
        WorkspaceSnapshot::from_runtime(RuntimeSnapshotInputs {
            workspace_dir: ws_path,
            marklet_home: Some(marklet_home),
            tools_file: &self.tools_file,
            connections_file: &self.connections_file,
            actors_file: actors_override.unwrap_or(&self.actors_file),
            models: &self.models,
            default_model: self.default_model.as_deref(),
            configured_networks,
            workflows,
            dynamic_tools,
        })
    }
}

const EVENT_BROADCAST_CAPACITY: usize = 128;

impl DaemonState {
    /// Opens SQLite state, seeds the starter workspace, loads runtimes, and starts background watchers.
    pub async fn initialize(config: DaemonConfig) -> Result<Arc<Self>, String> {
        let loops = AutorunLoops {
            scheduler: std::env::var("MARKLET_DISABLE_SCHEDULER").ok().as_deref() != Some("1"),
            file_watcher: true,
        };
        Self::initialize_with_autorun(
            config,
            Arc::new(marklet_core::config::networks::SystemNetworkProbe),
            Arc::new(SystemClock),
            loops,
        )
        .await
    }

    /// Initializes `DaemonState` with explicit `NetworkProbePort`, `AutorunClock`, and background
    /// loop controls for deterministic testing without OS sockets, sleeps, or wall-clock drift.
    pub async fn initialize_with_autorun(
        config: DaemonConfig,
        probe: Arc<dyn marklet_core::config::networks::NetworkProbePort>,
        clock: Arc<dyn AutorunClock>,
        loops: AutorunLoops,
    ) -> Result<Arc<Self>, String> {
        marklet_core::ensure_tls_provider();
        drop(tokio::task::spawn_blocking(
            marklet_core::shell_env::effective_path,
        ));
        std::fs::create_dir_all(&config.marklet_home).map_err(|e| e.to_string())?;
        let db_path = config.marklet_home.join("state.db");
        let store = Arc::new(TursoStore::open(&db_path).await?);
        ensure_starter_workspace(&config.marklet_home, &store).await?;

        let executor_id = format!("daemon:{}", uuid::Uuid::new_v4().simple());
        let lease_ttl_ms = marklet_core::engine::recovery::effective_lease_ttl_ms();

        let (events_tx, _) = broadcast::channel(EVENT_BROADCAST_CAPACITY);
        let approval_broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
        let services = Arc::new(ServiceManager::new(events_tx.clone()));
        let workflow_cache = WorkflowDirCache::new();

        let (knowledge_watcher_tx, knowledge_watcher_rx) = tokio::sync::mpsc::unbounded_channel();
        let transport: Arc<dyn A2aTransport> = Arc::new(ReqwestA2aTransport::new());
        let identity =
            IdentityAuthority::with_transport(config.marklet_home.clone(), transport.clone());
        let a2a_client = HybridA2AClient::new(identity.clone(), transport);
        let lease_policy = marklet_core::supervisor::LeasePolicy::Recoverable {
            executor_id: executor_id.clone(),
            lease_ttl_ms,
        };
        let state = Arc::new_cyclic(|weak| {
            let host = Arc::new(crate::supervisor_host::DaemonSupervisorHost::new(
                weak.clone(),
                lease_policy,
            ));
            let mut sup_cfg =
                marklet_core::supervisor::SupervisorConfig::new(config.marklet_home.clone())
                    .with_events_and_broker(events_tx.clone(), approval_broker.clone());
            sup_cfg.approval_timeout_ms = config.approval_timeout_ms;
            let supervisor = marklet_core::supervisor::RunSupervisor::new(
                sup_cfg,
                store.clone(),
                host,
                Arc::new(marklet_core::llm::LiveLlmAdapter),
            );
            let autorun = AutorunEngine::new(
                config.marklet_home.clone(),
                store.clone(),
                supervisor.clone(),
                workflow_cache.clone(),
                events_tx.clone(),
                weak.clone(),
                probe,
                clock,
            );
            Self {
                marklet_home: config.marklet_home.clone(),
                executor_id,
                lease_ttl_ms,
                store,
                events_tx,
                approval_broker,
                supervisor,
                autorun,
                services,
                runtimes: Arc::new(RwLock::new(HashMap::new())),
                started_at: Instant::now(),
                approval_timeout_ms: config.approval_timeout_ms,
                listen_url: RwLock::new(None),
                gateway_listen_url: RwLock::new(None),
                mcp_reconnect_interval: Arc::new(RwLock::new(default_mcp_reconnect_interval())),
                mcp_refresh_interval: Arc::new(RwLock::new(default_mcp_refresh_interval_override())),
                in_process_router: std::sync::Mutex::new(None),
                gateway_in_process_router: std::sync::Mutex::new(None),
                workflow_cache,
                self_config_write_until: RwLock::new(HashMap::new()),
                self_panel_write_until: RwLock::new(HashMap::new()),
                prefs_lock: tokio::sync::Mutex::new(()),
                storage_cleanup_lock: tokio::sync::Mutex::new(()),
                shutdown_done: Arc::new(AtomicBool::new(false)),
                self_weak: std::sync::OnceLock::new(),
                _watcher_stop: RwLock::new(None),
                watcher_reg_tx: RwLock::new(None),
                _knowledge_watcher_stop: RwLock::new(None),
                knowledge_watcher_tx,
                knowledge_watcher_rx: std::sync::Mutex::new(Some(knowledge_watcher_rx)),
                knowledge_watcher_started: AtomicBool::new(false),
                _lease_adopt_stop: RwLock::new(None),
                relay_stop: RwLock::new(None),
                identity,
                a2a_client,
                _identity_events_stop: RwLock::new(None),
                panel_sessions: RwLock::new(HashMap::new()),
                active_panel_workspace: RwLock::new(None),
                active_panel_workbench: RwLock::new(HashMap::new()),
                _panel_events_stop: RwLock::new(None),
                widget_sync_notify: Arc::new(tokio::sync::Notify::new()),
                _widget_sync_stop: RwLock::new(None),
            }
        });
        let _ = state.self_weak.set(Arc::downgrade(&state));

        let workspaces = state.store.list_workspaces().await?;
        let init_futs = workspaces
            .into_iter()
            .filter(|ws| Path::new(&ws.path).exists())
            .map(|ws| {
                let state = state.clone();
                async move {
                    let _ = state.initialize_workspace_fast(&ws.id).await;
                }
            });
        futures::future::join_all(init_futs).await;

        state.start_file_watcher().await;
        state.start_knowledge_watcher().await;
        state.start_panel_event_forwarder().await;
        state.start_widget_snapshot_sync().await;
        state.start_identity_event_forwarder().await;
        state.adopt_expired_runs().await;
        state.start_lease_adoption_sweep().await;
        state.autorun.start(loops).await;
        if loops.scheduler {
            let state_cleanup_weak = Arc::downgrade(&state);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                {
                    let Some(state_cleanup) = state_cleanup_weak.upgrade() else {
                        return;
                    };
                    if state_cleanup.shutdown_done.load(Ordering::SeqCst) {
                        return;
                    }
                    let _ = state_cleanup.run_storage_cleanup(false).await;
                }

                let mut cleanup_ticker = tokio::time::interval(Duration::from_secs(600));
                cleanup_ticker.tick().await;
                loop {
                    cleanup_ticker.tick().await;
                    let Some(state_cleanup) = state_cleanup_weak.upgrade() else {
                        break;
                    };
                    if state_cleanup.shutdown_done.load(Ordering::SeqCst) {
                        break;
                    }
                    let _ = state_cleanup.run_storage_cleanup(false).await;
                }
            });
        }
        Ok(state)
    }

    /// Returns true once `shutdown` has been initiated for this daemon state.
    pub fn is_shutting_down(&self) -> bool {
        self.shutdown_done.load(Ordering::SeqCst)
    }

    /// Stops scheduler/watchers, shuts down managed services, and removes the PID discovery file.
    pub async fn shutdown(&self) {
        if self.shutdown_done.swap(true, Ordering::SeqCst) {
            return;
        }
        let discovery_path = self.marklet_home.join("daemon.json");
        if let Ok(raw) = std::fs::read_to_string(&discovery_path) {
            if let Ok(info) = serde_json::from_str::<DaemonDiscovery>(&raw) {
                if info.pid == std::process::id() {
                    let _ = std::fs::remove_file(&discovery_path);
                }
            }
        }
        {
            let mut adopt_stop = self._lease_adopt_stop.write().await;
            if let Some(tx) = adopt_stop.take() {
                let _ = tx.send(());
            }
        }
        {
            let mut relay_stop = self.relay_stop.write().await;
            if let Some(tok) = relay_stop.take() {
                tok.cancel();
            }
        }
        self.supervisor.shutdown().await;
        self.autorun.shutdown().await;
        {
            let mut watch_stop = self._watcher_stop.write().await;
            if let Some(tx) = watch_stop.take() {
                let _ = tx.send(());
            }
        }
        {
            *self.watcher_reg_tx.write().await = None;
        }
        self.knowledge_watcher_started.store(false, Ordering::SeqCst);
        {
            let mut kb_stop = self._knowledge_watcher_stop.write().await;
            if let Some(tx) = kb_stop.take() {
                let _ = tx.send(());
            }
        }
        {
            let mut panel_stop = self._panel_events_stop.write().await;
            if let Some(tx) = panel_stop.take() {
                let _ = tx.send(());
            }
        }
        {
            let mut widget_stop = self._widget_sync_stop.write().await;
            if let Some(tx) = widget_stop.take() {
                let _ = tx.send(());
            }
        }
        let _ = self.rebuild_and_write_widget_snapshot(false).await;
        {
            let mut id_stop = self._identity_events_stop.write().await;
            if let Some(tx) = id_stop.take() {
                let _ = tx.send(());
            }
        }
        self.dispose_panels(None).await;
        {
            let rts: Vec<Arc<WorkspaceRuntime>> = self.runtimes.read().await.values().cloned().collect();
            for rt in rts {
                rt.bg_cancel.cancel();
            }
        }
        self.services.shutdown_all().await;
        if let Ok(mut guard) = self.in_process_router.lock() {
            *guard = None;
        }
    }

    pub(crate) async fn start_identity_event_forwarder(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._identity_events_stop.write().await;
            if let Some(prev) = guard.take() {
                let _ = prev.send(());
            }
            *guard = Some(stop_tx);
        }
        let mut rx = self.identity.subscribe_events();
        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    evt = rx.recv() => {
                        match evt {
                            Ok(IdentityEvent::PeerRevoked { agent_id, .. }) => {
                                let Some(state) = state_weak.upgrade() else { break; };
                                let runtimes: Vec<(String, Arc<WorkspaceRuntime>)> = state
                                    .runtimes
                                    .read()
                                    .await
                                    .iter()
                                    .map(|(k, v)| (k.clone(), v.clone()))
                                    .collect();
                                for (ws_id, rt) in runtimes {
                                    rt.registry.a2a_pool().handle_pki_revoked(&agent_id).await;
                                    let peers = rt.registry.a2a_statuses().await;
                                    let _ = state.events_tx.send(RunEvent::A2aPeerStatusChanged {
                                        workspace_id: ws_id,
                                        peers,
                                    });
                                }
                            }
                            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    pub(crate) async fn mark_self_config_write(&self, workspace_id: &str) {
        let mut guard = self.self_config_write_until.write().await;
        guard.insert(
            workspace_id.to_string(),
            Instant::now() + Duration::from_millis(1500),
        );
    }

    pub(crate) async fn consume_self_config_write(&self, workspace_id: &str) -> bool {
        let mut guard = self.self_config_write_until.write().await;
        let now = Instant::now();
        guard.retain(|_, until| *until > now);
        guard.remove(workspace_id).is_some()
    }

    pub(crate) async fn mark_self_panel_write(&self, workspace_id: &str, panel_name: &str) {
        let mut guard = self.self_panel_write_until.write().await;
        let now = Instant::now();
        guard.retain(|_, until| *until > now);
        guard.insert(
            (workspace_id.to_string(), panel_name.to_string()),
            now + Duration::from_millis(1500),
        );
    }

    pub(crate) async fn is_self_panel_write(&self, workspace_id: &str, panel_name: &str) -> bool {
        let mut guard = self.self_panel_write_until.write().await;
        let now = Instant::now();
        guard.retain(|_, until| *until > now);
        guard
            .get(&(workspace_id.to_string(), panel_name.to_string()))
            .is_some_and(|until| *until > now)
    }

    pub(crate) async fn has_self_panel_write(&self, workspace_id: &str) -> bool {
        let mut guard = self.self_panel_write_until.write().await;
        let now = Instant::now();
        guard.retain(|_, until| *until > now);
        guard
            .iter()
            .any(|((ws_id, _), until)| ws_id == workspace_id && *until > now)
    }

    fn canonical_or_self(p: &Path) -> PathBuf {
        if let Ok(canon) = p.canonicalize() {
            return canon;
        }
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name())
            && let Ok(canon_parent) = parent.canonicalize()
        {
            return canon_parent.join(name);
        }
        p.to_path_buf()
    }

    fn watch_dir_if_new(
        watcher: &mut notify::RecommendedWatcher,
        dir: &Path,
        mode: RecursiveMode,
        watched_dirs: &mut HashSet<PathBuf>,
    ) {
        if !dir.exists() {
            return;
        }
        let canon = Self::canonical_or_self(dir);
        if watched_dirs.contains(&canon) {
            return;
        }
        if watcher.watch(&canon, mode).is_ok() {
            watched_dirs.insert(canon);
        }
    }

    fn register_watched_workspace_dirs(
        watcher: &mut notify::RecommendedWatcher,
        ws_path: &Path,
        watched_dirs: &mut HashSet<PathBuf>,
    ) {
        Self::watch_dir_if_new(watcher, ws_path, RecursiveMode::NonRecursive, watched_dirs);
        for rel in ["workflows", "config", "panels", "prompts", "scripts"] {
            Self::watch_dir_if_new(watcher, &ws_path.join(rel), RecursiveMode::Recursive, watched_dirs);
        }
    }

    fn register_watched_global_dirs(
        watcher: &mut notify::RecommendedWatcher,
        marklet_home: &Path,
        watched_dirs: &mut HashSet<PathBuf>,
    ) {
        Self::watch_dir_if_new(watcher, marklet_home, RecursiveMode::NonRecursive, watched_dirs);
        for rel in ["config", "prompts"] {
            Self::watch_dir_if_new(
                watcher,
                &marklet_home.join(rel),
                RecursiveMode::Recursive,
                watched_dirs,
            );
        }
    }

    fn is_sqlite_db_file(p: &Path) -> bool {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
            name.ends_with(".db")
                || name.ends_with(".db-wal")
                || name.ends_with(".db-shm")
                || name.ends_with(".db-journal")
        })
    }

    async fn register_workspace_with_file_watcher(&self, path: PathBuf) {
        let maybe_tx = self.watcher_reg_tx.read().await.clone();
        if let Some(tx) = maybe_tx {
            let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
            if tx.send((path, ack_tx)).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
            }
        }
    }

    /// Starts the workspace `workflows/`, `config/`, `panels/`, `prompts/`, `scripts/`, and global config filesystem watcher.
    pub async fn start_file_watcher(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._watcher_stop.write().await;
            *guard = Some(stop_tx);
        }
        let (reg_tx, mut reg_rx) =
            tokio::sync::mpsc::unbounded_channel::<(PathBuf, tokio::sync::oneshot::Sender<()>)>();
        {
            let mut guard = self.watcher_reg_tx.write().await;
            *guard = Some(reg_tx);
        }

        let (fs_tx, mut fs_rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
        let watcher_res = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(evt) = res {
                match evt.kind {
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) => {
                        for p in evt.paths {
                            if !Self::is_sqlite_db_file(&p) {
                                let _ = fs_tx.send(p);
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

        let Ok(mut watcher) = watcher_res else {
            return;
        };

        let mut watched_dirs: HashSet<PathBuf> = HashSet::new();
        Self::register_watched_global_dirs(&mut watcher, &self.marklet_home, &mut watched_dirs);
        if let Ok(workspaces) = self.store.list_workspaces().await {
            for ws in workspaces {
                Self::register_watched_workspace_dirs(
                    &mut watcher,
                    Path::new(&ws.path),
                    &mut watched_dirs,
                );
            }
        }

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut watcher = watcher;
            let mut watched_dirs = watched_dirs;
            let mut pending_paths: Vec<PathBuf> = Vec::new();
            let mut flush_deadline: Option<tokio::time::Instant> = None;
            let mut reg_closed = false;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe_reg = reg_rx.recv(), if !reg_closed => {
                        match maybe_reg {
                            Some((new_ws_path, ack_tx)) => {
                                Self::register_watched_workspace_dirs(
                                    &mut watcher,
                                    &new_ws_path,
                                    &mut watched_dirs,
                                );
                                let _ = ack_tx.send(());
                            }
                            None => {
                                reg_closed = true;
                            }
                        }
                    }
                    maybe_path = fs_rx.recv() => {
                        match maybe_path {
                            None => break,
                            Some(p) => {
                                pending_paths.push(p);
                                while let Ok(extra) = fs_rx.try_recv() {
                                    pending_paths.push(extra);
                                }
                                if flush_deadline.is_none() {
                                    flush_deadline = Some(
                                        tokio::time::Instant::now() + Duration::from_millis(220),
                                    );
                                }
                            }
                        }
                    }
                    _ = async {
                        if let Some(dl) = flush_deadline {
                            tokio::time::sleep_until(dl).await;
                        }
                    }, if flush_deadline.is_some() => {
                        flush_deadline = None;
                        while let Ok(extra) = fs_rx.try_recv() {
                            pending_paths.push(extra);
                        }
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        let paths = std::mem::take(&mut pending_paths);
                        if !paths.is_empty() {
                            state
                                .handle_fs_changes(paths, &mut watcher, &mut watched_dirs)
                                .await;
                        }
                    }
                }
            }
        });
    }

    fn is_ignored_fs_change(ws_path: &Path, changed: &Path) -> bool {
        let Ok(rel) = changed.strip_prefix(ws_path) else {
            return true;
        };
        if let Some(first) = rel.components().next() {
            let s = first.as_os_str().to_string_lossy();
            if matches!(s.as_ref(), ".marklet" | ".git" | "logs" | ".nsh") {
                return true;
            }
        }
        if Self::is_sqlite_db_file(changed) {
            return true;
        }
        if let Some(name) = changed.file_name().and_then(|n| n.to_str())
            && matches!(name, "marklet-panel.d.ts" | "marklet-env.d.ts")
        {
            return true;
        }
        false
    }

    async fn handle_fs_changes(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        watcher: &mut notify::RecommendedWatcher,
        watched_dirs: &mut HashSet<PathBuf>,
    ) {
        let canon_paths: Vec<PathBuf> = paths.into_iter().map(|p| Self::canonical_or_self(&p)).collect();
        let home_canon = Self::canonical_or_self(&self.marklet_home);
        Self::register_watched_global_dirs(watcher, &home_canon, watched_dirs);

        let Ok(workspaces) = self.store.list_workspaces().await else {
            return;
        };

        let global_cfg_dir = home_canon.join("config");
        let global_tools_dir = global_cfg_dir.join("tools");
        let global_prompts_dir = home_canon.join("prompts");
        let touches_global_prompts = canon_paths.iter().any(|p| p.starts_with(&global_prompts_dir));
        let touches_global_networks = canon_paths.iter().any(|p| {
            p.starts_with(&global_cfg_dir)
                && !p.starts_with(&global_tools_dir)
                && p.file_name().and_then(|n| n.to_str()) == Some("networks.yaml")
        });
        let touches_global_cfg = canon_paths.iter().any(|p| {
            if !p.starts_with(&global_cfg_dir) {
                return false;
            }
            if p.starts_with(&global_tools_dir) {
                return p.extension().and_then(|x| x.to_str()) == Some("yaml");
            }
            matches!(
                p.file_name().and_then(|n| n.to_str()),
                Some("models.yaml" | "tools.yaml")
            )
        });
        if touches_global_networks {
            self.autorun.invalidate_network_cache_and_notify().await;
        }
        if touches_global_cfg || touches_global_prompts {
            if touches_global_prompts {
                self.workflow_cache.clear();
            }
            for ws in &workspaces {
                if touches_global_cfg {
                    let _ = self.reload_workspace(&ws.id).await;
                }
                let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
                    workspace_id: ws.id.clone(),
                });
            }
        }

        let mut reloaded = HashSet::new();
        let mut reconciled_workflows = false;
        for ws in workspaces {
            let ws_path = Self::canonical_or_self(Path::new(&ws.path));
            Self::register_watched_workspace_dirs(watcher, &ws_path, watched_dirs);
            let panels_dir = ws_path.join("panels");
            let config_dir = ws_path.join("config");
            let scripts_dir = ws_path.join("scripts");
            let prompts_dir = ws_path.join("prompts");
            let workflows_dir = ws_path.join("workflows");

            let relevant_paths: Vec<&PathBuf> = canon_paths
                .iter()
                .filter(|p| p.starts_with(&ws_path) && !Self::is_ignored_fs_change(&ws_path, p))
                .collect();
            if !relevant_paths.is_empty() && reloaded.insert(ws.id.clone()) {
                let ws_touches_workflows = relevant_paths.iter().any(|p| p.starts_with(&workflows_dir));
                if relevant_paths.iter().any(|p| {
                    p.starts_with(&prompts_dir)
                        || p.starts_with(&workflows_dir)
                        || p.extension().and_then(|x| x.to_str()) == Some("md")
                }) {
                    self.workflow_cache.invalidate(&ws_path.join("workflows"));
                    self.workflow_cache
                        .invalidate(&Path::new(&ws.path).join("workflows"));
                }
                let touches_config_or_scripts = relevant_paths
                    .iter()
                    .any(|p| p.starts_with(&config_dir) || p.starts_with(&scripts_dir));
                let suppressed_config = if touches_config_or_scripts {
                    self.consume_self_config_write(&ws.id).await
                } else {
                    false
                };
                if touches_config_or_scripts && !suppressed_config {
                    let _ = self.reload_workspace(&ws.id).await;
                }
                let mut any_unsuppressed = false;
                let mut saw_panel_dir = false;
                for p in &relevant_paths {
                    if p.starts_with(&config_dir) || p.starts_with(&scripts_dir) {
                        if !suppressed_config {
                            any_unsuppressed = true;
                        }
                        continue;
                    }
                    if **p == panels_dir {
                        saw_panel_dir = true;
                        continue;
                    }
                    if p.starts_with(&panels_dir) {
                        if p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with(".d.ts"))
                        {
                            continue;
                        }
                        let is_self = if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            self.is_self_panel_write(&ws.id, stem).await
                        } else {
                            false
                        };
                        if !is_self {
                            any_unsuppressed = true;
                            if let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                                && !stem.starts_with('_')
                                && p.exists()
                            {
                                let was_paused = {
                                    let guard = self.panel_sessions.read().await;
                                    guard
                                        .get(&(ws.id.clone(), stem.to_string()))
                                        .map(|h| h.is_paused())
                                };
                                if let Some(paused) = was_paused {
                                    let _ = self
                                        .reload_workspace_panel(
                                            &ws.id,
                                            stem,
                                            None,
                                            None,
                                            paused,
                                            &[],
                                        )
                                        .await;
                                } else {
                                    self.dispose_panel_by_path(&ws.id, p).await;
                                }
                            } else {
                                self.dispose_panel_by_path(&ws.id, p).await;
                            }
                        }
                        continue;
                    }
                    any_unsuppressed = true;
                }
                if saw_panel_dir && !self.has_self_panel_write(&ws.id).await {
                    any_unsuppressed = true;
                }
                if ws_touches_workflows {
                    reconciled_workflows = true;
                    self.autorun
                        .on_workflow_mutation(crate::WorkflowMutation::WorkspaceReconciled {
                            workspace_id: ws.id.clone(),
                            clear_skips: false,
                        })
                        .await;
                }
                if any_unsuppressed {
                    let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
                        workspace_id: ws.id,
                    });
                }
            }
        }
        if !reconciled_workflows
            && canon_paths
                .iter()
                .any(|p| p.extension().and_then(|x| x.to_str()) == Some("md"))
        {
            self.autorun.refresh_watchers().await;
        }
    }

    async fn load_workspace_configs(
        &self,
        workspace_id: &str,
    ) -> Result<LoadedWorkspaceConfigs, String> {
        let ws = self
            .store
            .get_workspace(workspace_id)
            .await?
            .ok_or_else(|| format!("workspace `{workspace_id}` not found"))?;
        let ws_dir = PathBuf::from(&ws.path);
        migrate_scheduled_jobs(&ws_dir)?;
        let resolver = Arc::new(SecretResolver::new(self.marklet_home.clone(), Some(&ws_dir)));
        let redactor = Arc::new(SecretRedactor::new());
        let tools_file =
            load_tools_for_workspace(Some(&self.marklet_home), &ws_dir).map_err(|e| e.to_string())?;
        let connections_file = load_connections_yaml(&ws_dir).unwrap_or_default();
        let actors_file = load_actors_yaml(&ws_dir).unwrap_or_default();
        let workspace_config = load_workspace_config(&ws_dir).unwrap_or_default();
        register_connection_secrets(&connections_file.connections, &resolver, &redactor);
        let schedules_file = load_schedules_file(&ws_dir).map_err(|e| e.to_string())?;
        let models =
            load_models_for_workspace(&self.marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
        let default_model = load_default_model_for_workspace(&self.marklet_home, Some(&ws_dir))
            .map_err(|e| e.to_string())?;
        Ok(LoadedWorkspaceConfigs {
            ws,
            ws_dir,
            resolver,
            redactor,
            tools_file,
            connections_file,
            actors_file,
            workspace_config,
            schedules_file,
            models,
            default_model,
        })
    }

    async fn is_current_runtime(&self, workspace_id: &str, rt: &Arc<WorkspaceRuntime>) -> bool {
        let guard = self.runtimes.read().await;
        guard
            .get(workspace_id)
            .is_some_and(|cur| Arc::ptr_eq(cur, rt))
    }

    /// Loads local configs/tools and service specs immediately on boot, connecting MCP servers in parallel in the background.
    pub(crate) async fn initialize_workspace_fast(
        self: &Arc<Self>,
        workspace_id: &str,
    ) -> Result<Arc<WorkspaceRuntime>, String> {
        let cfg = self.load_workspace_configs(workspace_id).await?;
        let allow_autostart =
            std::env::var("MARKLET_DISABLE_SERVICES").ok().as_deref() != Some("1");
        self.services
            .sync_workspace_services(
                workspace_id,
                &cfg.ws.name,
                &cfg.ws_dir,
                &cfg.schedules_file.services,
                &cfg.resolver,
                &cfg.redactor,
                allow_autostart,
            )
            .await;

        let registry = Arc::new(
            ToolRegistry::builder(cfg.ws_dir.clone())
                .store(workspace_id.to_string(), self.store.clone())
                .marklet_home(self.marklet_home.clone())
                .models(cfg.models.clone())
                .a2a_client(self.a2a_client.clone())
                .widget_change_hook(self.make_widget_change_hook())
                .build(),
        );
        registry
            .load_local_and_seed_mcp(&cfg.ws_dir, &cfg.tools_file)
            .await;

        let rt = Arc::new(WorkspaceRuntime {
            workspace: cfg.ws,
            tools_file: cfg.tools_file,
            connections_file: cfg.connections_file,
            actors_file: cfg.actors_file,
            workspace_config: cfg.workspace_config,
            schedules_file: cfg.schedules_file,
            registry,
            models: cfg.models,
            default_model: cfg.default_model,
            resolver: cfg.resolver,
            redactor: cfg.redactor,
            mcp_reconnect_active: AtomicBool::new(false),
            mcp_refresh_active: AtomicBool::new(false),
            bg_cancel: CancellationToken::new(),
        });

        let servers = rt.registry.mcp_statuses().await;
        let a2a_peers = rt.registry.a2a_statuses().await;
        {
            let mut guard = self.runtimes.write().await;
            guard.insert(workspace_id.to_string(), rt.clone());
        }
        self.spawn_workspace_knowledge_indexing(workspace_id.to_string(), rt.clone());
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers,
        });
        let _ = self.events_tx.send(RunEvent::A2aPeerStatusChanged {
            workspace_id: workspace_id.to_string(),
            peers: a2a_peers,
        });

        let state_weak = Arc::downgrade(self);
        let ws_id = workspace_id.to_string();
        let rt_bg = rt.clone();
        tokio::spawn(async move {
            let Some(state) = state_weak.upgrade() else {
                return;
            };
            if state.shutdown_done.load(Ordering::SeqCst)
                || !state.is_current_runtime(&ws_id, &rt_bg).await
            {
                return;
            }

            let peer_cfgs = rt_bg.tools_file.a2a_peers.clone();
            if !peer_cfgs.is_empty() {
                let state_a2a = state.clone();
                let rt_a2a = rt_bg.clone();
                let ws_a2a = ws_id.clone();
                tokio::spawn(async move {
                    futures::future::join_all(peer_cfgs.into_iter().map(|cfg| {
                        let state = state_a2a.clone();
                        let rt_bg = rt_a2a.clone();
                        let ws_id = ws_a2a.clone();
                        async move {
                            if state.shutdown_done.load(Ordering::SeqCst)
                                || !state.is_current_runtime(&ws_id, &rt_bg).await
                            {
                                return;
                            }
                            let _ = rt_bg
                                .registry
                                .refresh_a2a_peer(&cfg, &rt_bg.resolver, &rt_bg.redactor)
                                .await;
                            if !state.shutdown_done.load(Ordering::SeqCst)
                                && state.is_current_runtime(&ws_id, &rt_bg).await
                            {
                                let peers = rt_bg.registry.a2a_statuses().await;
                                let _ = state.events_tx.send(RunEvent::A2aPeerStatusChanged {
                                    workspace_id: ws_id.clone(),
                                    peers,
                                });
                                let _ = state.events_tx.send(RunEvent::WorkspaceChanged {
                                    workspace_id: ws_id,
                                });
                            }
                        }
                    }))
                    .await;
                });
            }

            let server_names: Vec<String> = rt_bg
                .tools_file
                .mcp_servers
                .iter()
                .map(|s| s.name.clone())
                .collect();
            futures::future::join_all(server_names.into_iter().map(|srv_name| {
                let state = state.clone();
                let rt_bg = rt_bg.clone();
                let ws_id = ws_id.clone();
                async move {
                    if state.shutdown_done.load(Ordering::SeqCst)
                        || !state.is_current_runtime(&ws_id, &rt_bg).await
                    {
                        return;
                    }
                    let _ = rt_bg
                        .registry
                        .connect_mcp_if_needed(
                            &srv_name,
                            &rt_bg.tools_file,
                            &rt_bg.resolver,
                            &rt_bg.redactor,
                        )
                        .await;
                    if !state.shutdown_done.load(Ordering::SeqCst)
                        && state.is_current_runtime(&ws_id, &rt_bg).await
                    {
                        let servers = rt_bg.registry.mcp_statuses().await;
                        let _ = state.events_tx.send(RunEvent::McpStatusChanged {
                            workspace_id: ws_id,
                            servers,
                        });
                    }
                }
            }))
            .await;

            if !state.shutdown_done.load(Ordering::SeqCst)
                && state.is_current_runtime(&ws_id, &rt_bg).await
            {
                state.maybe_spawn_mcp_reconnect(&ws_id, rt_bg.clone()).await;
                state.spawn_mcp_refresh_if_needed(ws_id, rt_bg);
            }
        });

        Ok(rt)
    }

    /// Reloads tools, MCP connections, schedules/services, and models for `workspace_id`.
    pub async fn reload_workspace(&self, workspace_id: &str) -> Result<Arc<WorkspaceRuntime>, String> {
        self.reload_workspace_inner(workspace_id, None).await
    }

    /// Reloads workspace runtime after `secret_key` changed, reconnecting only MCP servers referencing it.
    pub async fn reload_workspace_for_secret(
        &self,
        workspace_id: &str,
        secret_key: &str,
    ) -> Result<Arc<WorkspaceRuntime>, String> {
        self.reload_workspace_inner(workspace_id, Some(secret_key))
            .await
    }

    async fn reload_workspace_inner(
        &self,
        workspace_id: &str,
        changed_secret_key: Option<&str>,
    ) -> Result<Arc<WorkspaceRuntime>, String> {
        let cfg = self.load_workspace_configs(workspace_id).await?;
        let allow_autostart =
            std::env::var("MARKLET_DISABLE_SERVICES").ok().as_deref() != Some("1");
        self.services
            .sync_workspace_services(
                workspace_id,
                &cfg.ws.name,
                &cfg.ws_dir,
                &cfg.schedules_file.services,
                &cfg.resolver,
                &cfg.redactor,
                allow_autostart,
            )
            .await;

        let prev_rt = {
            let guard = self.runtimes.read().await;
            guard.get(workspace_id).cloned()
        };
        let force_reconnect_names: HashSet<String> = match changed_secret_key {
            Some(key) => cfg
                .tools_file
                .mcp_servers
                .iter()
                .filter(|srv| srv.references_secret(key))
                .map(|srv| srv.name.clone())
                .collect(),
            None => HashSet::new(),
        };

        let registry = if let Some(prev) = prev_rt.as_ref() {
            prev.registry.clone()
        } else {
            Arc::new(
                ToolRegistry::builder(cfg.ws_dir.clone())
                    .store(workspace_id.to_string(), self.store.clone())
                    .marklet_home(self.marklet_home.clone())
                    .models(cfg.models.clone())
                    .a2a_client(self.a2a_client.clone())
                    .widget_change_hook(self.make_widget_change_hook())
                    .build(),
            )
        };
        registry
            .sync_with_connections(
                &cfg.ws_dir,
                &cfg.tools_file,
                cfg.connections_file.clone(),
                cfg.workspace_config.clone(),
                &force_reconnect_names,
                &cfg.resolver,
                &cfg.redactor,
            )
            .await;
        registry.set_models(cfg.models.clone()).await;

        let connections_changed = prev_rt
            .as_ref()
            .map(|prev| prev.connections_file != cfg.connections_file)
            .unwrap_or(true);

        let rt = Arc::new(WorkspaceRuntime {
            workspace: cfg.ws,
            tools_file: cfg.tools_file,
            connections_file: cfg.connections_file,
            actors_file: cfg.actors_file,
            workspace_config: cfg.workspace_config,
            schedules_file: cfg.schedules_file,
            registry,
            models: cfg.models,
            default_model: cfg.default_model,
            resolver: cfg.resolver,
            redactor: cfg.redactor,
            mcp_reconnect_active: AtomicBool::new(false),
            mcp_refresh_active: AtomicBool::new(false),
            bg_cancel: CancellationToken::new(),
        });

        let servers = rt.registry.mcp_statuses().await;
        let a2a_peers = rt.registry.a2a_statuses().await;
        let has_disconnected_mcp = servers.iter().any(|s| s.state != McpServerState::Connected);
        let prev_replaced = {
            let mut guard = self.runtimes.write().await;
            guard.insert(workspace_id.to_string(), rt.clone())
        };
        if let Some(old_rt) = prev_replaced {
            old_rt.bg_cancel.cancel();
        }
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers,
        });
        let _ = self.events_tx.send(RunEvent::A2aPeerStatusChanged {
            workspace_id: workspace_id.to_string(),
            peers: a2a_peers,
        });

        if has_disconnected_mcp {
            self.spawn_mcp_reconnect_if_needed(workspace_id.to_string(), rt.clone());
        }
        self.spawn_mcp_refresh_if_needed(workspace_id.to_string(), rt.clone());

        if connections_changed {
            self.spawn_workspace_knowledge_indexing(workspace_id.to_string(), rt.clone());
            self.refresh_knowledge_watchers().await;
        }
        if changed_secret_key.is_none() {
            self.autorun.refresh_watchers().await;
        }
        Ok(rt)
    }

    /// Configures the steady-state retry interval for background MCP reconnect attempts.
    pub async fn set_mcp_reconnect_interval(&self, interval: Duration) {
        let mut guard = self.mcp_reconnect_interval.write().await;
        *guard = interval.max(Duration::from_millis(50));
    }

    /// Overrides the periodic `tools/list` refresh interval for connected MCP servers (`None` uses per-server config, default 300s).
    pub async fn set_mcp_refresh_interval(&self, interval: Option<Duration>) {
        let mut guard = self.mcp_refresh_interval.write().await;
        *guard = interval.map(|d| d.max(Duration::from_millis(25)));
    }

    pub(crate) fn spawn_mcp_reconnect_if_needed(
        &self,
        workspace_id: String,
        rt: Arc<WorkspaceRuntime>,
    ) {
        spawn_mcp_reconnect_parts(
            self.runtimes.clone(),
            self.events_tx.clone(),
            self.shutdown_done.clone(),
            self.mcp_reconnect_interval.clone(),
            workspace_id,
            rt,
        );
    }

    pub(crate) fn spawn_mcp_refresh_if_needed(
        &self,
        workspace_id: String,
        rt: Arc<WorkspaceRuntime>,
    ) {
        if self.shutdown_done.load(Ordering::SeqCst) || rt.tools_file.mcp_servers.is_empty() {
            return;
        }
        let any_refreshable = rt.tools_file.mcp_servers.iter().any(|s| {
            s.refresh_interval_secs > 0 || s.transport == McpTransport::Stdio
        });
        if !any_refreshable || rt.mcp_refresh_active.swap(true, Ordering::SeqCst) {
            return;
        }

        let runtimes = self.runtimes.clone();
        let events_tx = self.events_tx.clone();
        let shutdown_done = self.shutdown_done.clone();
        let mcp_refresh_interval = self.mcp_refresh_interval.clone();
        let mcp_reconnect_interval = self.mcp_reconnect_interval.clone();
        let rt_weak = Arc::downgrade(&rt);
        let cancel = rt.bg_cancel.clone();
        let list_changed = rt.registry.mcp_list_changed_notify();
        drop(rt);

        tokio::spawn(async move {
            let _guard = RuntimeRefreshGuard(rt_weak.clone());

            loop {
                let notified = list_changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();

                let Some(rt) = rt_weak.upgrade() else {
                    return;
                };
                if shutdown_done.load(Ordering::SeqCst) || cancel.is_cancelled() {
                    return;
                }
                let is_current = {
                    let guard = runtimes.read().await;
                    guard
                        .get(&workspace_id)
                        .is_some_and(|cur| Arc::ptr_eq(cur, &rt))
                };
                if !is_current {
                    return;
                }

                let interval_override = *mcp_refresh_interval.read().await;
                let (due_servers, _) = rt
                    .registry
                    .due_mcp_refresh_servers(Instant::now(), interval_override)
                    .await;

                if !due_servers.is_empty() {
                    let mut any_changed = false;
                    let mut any_disconnected = false;
                    for server_name in due_servers {
                        if shutdown_done.load(Ordering::SeqCst) || cancel.is_cancelled() {
                            return;
                        }
                        match rt
                            .registry
                            .refresh_mcp_server_tools(&server_name, &rt.resolver, &rt.redactor)
                            .await
                        {
                            McpRefreshOutcome::ToolsChanged => any_changed = true,
                            McpRefreshOutcome::Disconnected => any_disconnected = true,
                            McpRefreshOutcome::Unchanged | McpRefreshOutcome::Skipped => {}
                        }
                    }

                    if shutdown_done.load(Ordering::SeqCst) || cancel.is_cancelled() {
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

                    if any_changed || any_disconnected {
                        let servers = rt.registry.mcp_statuses().await;
                        let _ = events_tx.send(RunEvent::McpStatusChanged {
                            workspace_id: workspace_id.clone(),
                            servers,
                        });
                    }
                    if any_changed {
                        let _ = events_tx.send(RunEvent::WorkspaceChanged {
                            workspace_id: workspace_id.clone(),
                        });
                    }
                    if any_disconnected {
                        spawn_mcp_reconnect_parts(
                            runtimes.clone(),
                            events_tx.clone(),
                            shutdown_done.clone(),
                            mcp_reconnect_interval.clone(),
                            workspace_id.clone(),
                            rt.clone(),
                        );
                    }
                }

                let (_, next_wait) = rt
                    .registry
                    .due_mcp_refresh_servers(Instant::now(), interval_override)
                    .await;
                drop(rt);

                let sleep_fut = async {
                    match next_wait {
                        Some(d) => tokio::time::sleep(d.max(Duration::from_millis(25))).await,
                        None => std::future::pending::<()>().await,
                    }
                };

                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    _ = &mut notified => continue,
                    _ = sleep_fut => continue,
                }
            }
        });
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

    /// Returns a cached runtime for `workspace_id` or loads it on demand.
    pub async fn ensure_runtime(&self, workspace_id: &str) -> Result<Arc<WorkspaceRuntime>, String> {
        {
            let guard = self.runtimes.read().await;
            if let Some(rt) = guard.get(workspace_id) {
                return Ok(rt.clone());
            }
        }
        self.reload_workspace(workspace_id).await
    }

    /// Creates or registers a workspace directory, optionally deriving a default path under
    /// `<marklet_home>/workspaces/` and seeding starter examples or a blank skeleton.
    pub async fn create_workspace(
        &self,
        name: Option<String>,
        path: Option<&str>,
        seed_if_empty: bool,
        create_if_missing: bool,
    ) -> Result<WorkspaceRecord, String> {
        let trimmed_name = name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref n) = trimmed_name {
            if n.chars().count() > 80 {
                return Err("workspace name must be 80 characters or fewer".to_string());
            }
        }

        let trimmed_path = path.map(str::trim).filter(|s| !s.is_empty());
        let ws_path = match trimmed_path {
            Some(raw_path) => {
                let candidate = expand_tilde_path(raw_path);
                if !candidate.exists() {
                    if seed_if_empty {
                        seed_workspace_files(&candidate)?;
                    } else if create_if_missing {
                        init_blank_workspace_dir(&candidate)?;
                    } else {
                        return Err(format!("workspace path `{}` does not exist", candidate.display()));
                    }
                }
                candidate
            }
            None => {
                let display_name = trimmed_name
                    .as_deref()
                    .ok_or_else(|| "workspace name cannot be empty".to_string())?;
                let root = self.marklet_home.join("workspaces");
                std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
                let slug = derive_workspace_slug(display_name);
                let base_folder = if slug == "ws" {
                    format!("workspace-{}", &uuid::Uuid::new_v4().simple().to_string()[..6])
                } else {
                    slug
                };
                let mut candidate = root.join(&base_folder);
                if candidate.exists() {
                    candidate = root.join(format!(
                        "{base_folder}-{}",
                        &uuid::Uuid::new_v4().simple().to_string()[..6]
                    ));
                }
                if seed_if_empty {
                    seed_workspace_files(&candidate)?;
                } else {
                    init_blank_workspace_dir(&candidate)?;
                }
                candidate
            }
        };

        let canonical = ws_path
            .canonicalize()
            .unwrap_or_else(|_| ws_path.clone())
            .to_string_lossy()
            .to_string();

        if let Some(existing) = self.store.get_workspace_by_path(&canonical).await? {
            self.register_workspace_with_file_watcher(PathBuf::from(&existing.path))
                .await;
            let _ = self.reload_workspace(&existing.id).await;
            return Ok(existing);
        }

        if !ws_path.join("workflows").exists() && !ws_path.join("config").exists() {
            if seed_if_empty {
                seed_workspace_files(&ws_path)?;
            } else if create_if_missing {
                init_blank_workspace_dir(&ws_path)?;
            }
        }

        let dir_name = ws_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        let id_prefix = trimmed_name
            .as_deref()
            .map(derive_workspace_slug)
            .filter(|s| s != "ws")
            .unwrap_or_else(|| derive_workspace_slug(&dir_name));
        let id = format!(
            "{id_prefix}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        let rec = WorkspaceRecord {
            id,
            name: trimmed_name.unwrap_or(dir_name),
            path: canonical,
            created_at: Utc::now().to_rfc3339(),
        };
        self.store.upsert_workspace(&rec).await?;
        self.reload_workspace(&rec.id).await?;
        self.register_workspace_with_file_watcher(PathBuf::from(&rec.path))
            .await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: rec.id.clone(),
        });
        Ok(rec)
    }

    /// Registers a workspace path (seeding starter files if requested) and loads its runtime.
    pub async fn register_workspace(
        &self,
        name: Option<String>,
        path: &str,
        seed_if_empty: bool,
    ) -> Result<WorkspaceRecord, String> {
        self.create_workspace(name, Some(path), seed_if_empty, false)
            .await
    }

    /// Renames a registered workspace's display name without altering its ID, disk path, or live connections.
    pub async fn rename_workspace(
        &self,
        id: &str,
        name: &str,
    ) -> Result<WorkspaceRecord, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("workspace name cannot be empty".to_string());
        }
        if trimmed.chars().count() > 80 {
            return Err("workspace name must be 80 characters or fewer".to_string());
        }
        let existing = self
            .store
            .get_workspace(id)
            .await?
            .ok_or_else(|| format!("workspace `{id}` not found"))?;
        let updated = WorkspaceRecord {
            name: trimmed.to_string(),
            ..existing
        };
        self.store.upsert_workspace(&updated).await?;
        {
            let mut guard = self.runtimes.write().await;
            if let Some(existing_rt) = guard.get(id).cloned() {
                let updated_rt = Arc::new(WorkspaceRuntime {
                    workspace: updated.clone(),
                    tools_file: existing_rt.tools_file.clone(),
                    connections_file: existing_rt.connections_file.clone(),
                    actors_file: existing_rt.actors_file.clone(),
                    workspace_config: existing_rt.workspace_config.clone(),
                    schedules_file: existing_rt.schedules_file.clone(),
                    registry: existing_rt.registry.clone(),
                    models: existing_rt.models.clone(),
                    default_model: existing_rt.default_model.clone(),
                    resolver: existing_rt.resolver.clone(),
                    redactor: existing_rt.redactor.clone(),
                    mcp_reconnect_active: AtomicBool::new(false),
                    mcp_refresh_active: AtomicBool::new(false),
                    bg_cancel: CancellationToken::new(),
                });
                existing_rt.bg_cancel.cancel();
                guard.insert(id.to_string(), updated_rt.clone());
                self.spawn_mcp_refresh_if_needed(id.to_string(), updated_rt.clone());
                if updated_rt
                    .registry
                    .mcp_statuses()
                    .await
                    .iter()
                    .any(|s| s.state != McpServerState::Connected)
                {
                    self.spawn_mcp_reconnect_if_needed(id.to_string(), updated_rt);
                }
            }
        }
        self.services.update_workspace_name(id, &updated.name).await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: updated.id.clone(),
        });
        Ok(updated)
    }
}

fn derive_workspace_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "ws".to_string()
    } else {
        trimmed.to_string()
    }
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    if raw == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

fn record_exact_tool_ref(
    name: &str,
    configured_mcp: &HashSet<String>,
    used_tools: &mut HashSet<String>,
    used_mcp: &mut HashSet<String>,
) {
    used_tools.insert(name.to_string());
    if let Some((prefix, _)) = name.split_once('.') {
        if configured_mcp.contains(prefix) {
            used_mcp.insert(prefix.to_string());
        }
    }
}

fn collect_workflow_tool_and_mcp_refs(
    workflow: &ParsedWorkflow,
    known_tool_names: Option<&HashSet<String>>,
    configured_mcp: &HashSet<String>,
) -> (HashSet<String>, HashSet<String>) {
    let mut used_tools = HashSet::new();
    let mut used_mcp = HashSet::new();

    for step in &workflow.steps {
        if let Some(tool_name) = step.tool.as_deref() {
            let trimmed = tool_name.trim();
            if !trimmed.is_empty() {
                record_exact_tool_ref(trimmed, configured_mcp, &mut used_tools, &mut used_mcp);
            }
        }
        for allowed in &step.tools {
            let trimmed = allowed.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "*" {
                if let Some(known) = known_tool_names {
                    used_tools.extend(known.iter().cloned());
                }
                used_mcp.extend(configured_mcp.iter().cloned());
            } else if let Some(prefix) = trimmed.strip_suffix(".*") {
                if configured_mcp.contains(prefix) {
                    used_mcp.insert(prefix.to_string());
                }
                if let Some(known) = known_tool_names {
                    let prefix_dot = format!("{prefix}.");
                    for name in known {
                        if name.starts_with(&prefix_dot) {
                            used_tools.insert(name.clone());
                        }
                    }
                }
            } else {
                record_exact_tool_ref(trimmed, configured_mcp, &mut used_tools, &mut used_mcp);
            }
        }
    }

    (used_tools, used_mcp)
}

pub(crate) fn collect_referenced_mcp_servers(
    workflow: &ParsedWorkflow,
    configured_mcp: &HashSet<String>,
) -> HashSet<String> {
    collect_workflow_tool_and_mcp_refs(workflow, None, configured_mcp).1
}

/// Collects sorted workflow-name lists referencing each tool and configured MCP server.
pub(crate) fn collect_workspace_tool_and_mcp_usage(
    workflows: &HashMap<String, ParsedWorkflow>,
    known_tool_names: &HashSet<String>,
    configured_mcp: &HashSet<String>,
) -> (BTreeMap<String, Vec<String>>, BTreeMap<String, Vec<String>>) {
    let mut tool_map: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    let mut mcp_map: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();

    for (wf_name, workflow) in workflows {
        let (used_tools, used_mcp) =
            collect_workflow_tool_and_mcp_refs(workflow, Some(known_tool_names), configured_mcp);
        for tool_name in used_tools {
            tool_map.entry(tool_name).or_default().insert(wf_name.clone());
        }
        for server_name in used_mcp {
            mcp_map.entry(server_name).or_default().insert(wf_name.clone());
        }
    }

    let tool_used_by = tool_map
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect();
    let mcp_used_by = mcp_map
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect();
    (tool_used_by, mcp_used_by)
}

#[cfg(test)]
mod tests {
    use super::*;
    use marklet_core::config::workflow::parse_workflow_markdown;

    #[test]
    fn collects_tool_and_mcp_usage_from_steps() {
        let wf_a = parse_workflow_markdown(
            "---\nname: wf_a\nsteps:\n  - id: s1\n    type: tool\n    tool: query_order_db\n  - id: s2\n    type: llm\n    terminal: true\n    tools: [\"crm.get_refund_policy\", \"crm.issue_refund\"]\n---\nbody\n",
        )
        .expect("parse wf_a");
        let wf_b = parse_workflow_markdown(
            "---\nname: wf_b\nsteps:\n  - id: s1\n    type: llm\n    terminal: true\n    tools: [\"docs.*\"]\n---\nbody\n",
        )
        .expect("parse wf_b");
        let wf_c = parse_workflow_markdown(
            "---\nname: wf_c\nsteps:\n  - id: s1\n    type: llm\n    terminal: true\n    tools: [\"*\"]\n---\nbody\n",
        )
        .expect("parse wf_c");

        let mut workflows = HashMap::new();
        workflows.insert("wf_a".to_string(), wf_a);
        workflows.insert("wf_b".to_string(), wf_b);
        let known_tools: HashSet<String> = [
            "query_order_db",
            "unused_tool",
            "crm.get_refund_policy",
            "crm.issue_refund",
            "docs.search",
            "docs.read",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let configured_mcp: HashSet<String> =
            ["crm", "docs", "idle_mcp"].into_iter().map(String::from).collect();

        let (tool_used_by, mcp_used_by) =
            collect_workspace_tool_and_mcp_usage(&workflows, &known_tools, &configured_mcp);

        assert_eq!(tool_used_by.get("query_order_db"), Some(&vec!["wf_a".to_string()]));
        assert_eq!(
            tool_used_by.get("crm.get_refund_policy"),
            Some(&vec!["wf_a".to_string()])
        );
        assert_eq!(tool_used_by.get("docs.search"), Some(&vec!["wf_b".to_string()]));
        assert_eq!(tool_used_by.get("docs.read"), Some(&vec!["wf_b".to_string()]));
        assert!(!tool_used_by.contains_key("unused_tool"));

        assert_eq!(mcp_used_by.get("crm"), Some(&vec!["wf_a".to_string()]));
        assert_eq!(mcp_used_by.get("docs"), Some(&vec!["wf_b".to_string()]));
        assert!(!mcp_used_by.contains_key("idle_mcp"));

        workflows.insert("wf_c".to_string(), wf_c);
        let (all_tool_used, all_mcp_used) =
            collect_workspace_tool_and_mcp_usage(&workflows, &known_tools, &configured_mcp);
        assert!(all_tool_used.contains_key("unused_tool"));
        assert_eq!(
            all_mcp_used.get("idle_mcp"),
            Some(&vec!["wf_c".to_string()])
        );
    }
}
