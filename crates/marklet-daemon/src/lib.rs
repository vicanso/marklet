#![recursion_limit = "256"]

pub mod autorun;
pub mod gateway;
pub mod relay;
pub mod routes;
pub mod services;

mod file_watch_matcher;
mod json;
mod knowledge_ops;
mod state_connections;
mod state_evals;
mod state_evolution;
mod state_panels;
mod state_recovery;
mod state_registry;
mod state_runs_and_services;
mod state_widgets;
mod state_workflows;
mod supervisor_host;
mod types;
mod workspace_runtime;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use marklet_core::config::identity::IdentityAuthority;
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::RunEvent;
use marklet_core::registry::a2a::HybridA2AClient;
use marklet_core::store::turso::TursoStore;
use tokio::sync::{broadcast, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use autorun::{
    evaluate_schedule_rule_due, AutorunClock, AutorunEngine, AutorunError, AutorunLoops,
    FileWatchPayload, ManualClock, NetworkSkipClockAction, ScheduleRuleTickDecision,
    ScheduleTickEntry, ScheduleTickOutcome, SystemClock, TickReport, TriggerRequest,
    WebhookPayload, WorkflowMutation,
};
pub use crate::services::ServiceManager;
pub use gateway::{router as gateway_router, start_gateway_server};
pub use json::Json;
pub use marklet_core::config::networks::{
    InMemoryNetworkProbe, NetworkProbePort, SingleProbeOutcome, SystemNetworkProbe,
};
pub use relay::{
    build_sanitized_catalog, relay_router, start_relay_connector, start_relay_server,
    RelayCallerToken, RelayConfig, RelayConnectorConfig, RelayState, MAX_RELAY_BODY_BYTES,
};

pub use state_panels::{DaemonPanelEntry, PanelSourceResponse};
pub use state_widgets::{
    WidgetDailyPoint, WidgetNeedsMeItem, WidgetProblemItem, WidgetPulseSection,
    WidgetQuickRunItem, WidgetRunItem, WidgetSnapshotPayload, WidgetUsageSlice,
    WidgetWorkspaceSummary,
};
pub use types::{
    default_daemon_port, DaemonConfig, DaemonDiscovery, EvolveWorkflowRequest,
    EvolveWorkflowResponse, HealthyAutorunItem, ManagedServicesOverview, ModelUsageStats,
    ModelsOverview, NetworkProfileOverviewItem, NetworksOverview, OverviewProblemsResponse,
    ProblemWorkflowItem, ProblemWorkflowKind, RunConversationInput, ScheduleItemKind,
    ScheduleNetworkStatus, ScheduleStatusItem, ScheduleSummary, StartRunHttpRequest,
    StartRunRequest, StatsOverview, StorageCleanupResult, StorageStatsOverview, ToolsOverview,
    WorkflowDetail, WorkflowSummary, DEFAULT_DAEMON_PORT, DEFAULT_DEV_DAEMON_PORT,
};
pub use workspace_runtime::WorkspaceRuntime;

/// Shared daemon state managing workspaces, active runs, approvals, schedules, triggers, and services.
pub struct DaemonState {
    pub marklet_home: PathBuf,
    pub executor_id: String,
    pub lease_ttl_ms: u64,
    pub store: Arc<TursoStore>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub supervisor: Arc<marklet_core::supervisor::RunSupervisor>,
    pub autorun: Arc<autorun::AutorunEngine>,
    pub services: Arc<ServiceManager>,
    pub runtimes: Arc<RwLock<HashMap<String, Arc<WorkspaceRuntime>>>>,
    pub started_at: Instant,
    pub approval_timeout_ms: u64,
    pub listen_url: RwLock<Option<String>>,
    pub gateway_listen_url: RwLock<Option<String>>,
    pub mcp_reconnect_interval: Arc<RwLock<Duration>>,
    pub mcp_refresh_interval: Arc<RwLock<Option<Duration>>>,
    pub(crate) in_process_router: std::sync::Mutex<Option<axum::Router>>,
    pub(crate) gateway_in_process_router: std::sync::Mutex<Option<axum::Router>>,
    pub workflow_cache: marklet_core::config::snapshot::WorkflowDirCache,
    pub(crate) self_config_write_until: RwLock<HashMap<String, Instant>>,
    pub(crate) self_panel_write_until: RwLock<HashMap<(String, String), Instant>>,
    pub(crate) prefs_lock: tokio::sync::Mutex<()>,
    pub(crate) storage_cleanup_lock: tokio::sync::Mutex<()>,
    pub(crate) shutdown_done: Arc<AtomicBool>,
    pub(crate) self_weak: std::sync::OnceLock<std::sync::Weak<Self>>,
    pub(crate) _watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) watcher_reg_tx:
        RwLock<Option<tokio::sync::mpsc::UnboundedSender<(PathBuf, tokio::sync::oneshot::Sender<()>)>>>,
    pub(crate) _knowledge_watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) knowledge_watcher_tx:
        tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
    pub(crate) knowledge_watcher_rx:
        std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<()>>>>,
    pub(crate) knowledge_watcher_started: AtomicBool,
    pub(crate) _lease_adopt_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub relay_stop: RwLock<Option<CancellationToken>>,
    pub identity: Arc<IdentityAuthority>,
    pub a2a_client: Arc<HybridA2AClient>,
    pub(crate) _identity_events_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) panel_sessions:
        RwLock<HashMap<(String, String), marklet_core::panels::PanelSessionHandle>>,
    pub(crate) active_panel_workspace: RwLock<Option<String>>,
    pub(crate) active_panel_workbench:
        RwLock<HashMap<String, marklet_core::panels::PanelWorkbenchState>>,
    pub(crate) _panel_events_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) widget_sync_notify: Arc<tokio::sync::Notify>,
    pub(crate) _widget_sync_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
}

/// Binds and spawns the daemon HTTP/SSE server, writing `daemon.json` discovery metadata.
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
    state.notify_widget_snapshot_dirty();

    let router = routes::router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok((bound_addr, handle))
}

/// Probes `<marklet_home>/daemon.json` and verifies `/api/v1/health` responds successfully.
pub async fn discover_healthy_daemon(marklet_home: &Path) -> Option<DaemonDiscovery> {
    marklet_core::ensure_tls_provider();
    let path = marklet_home.join("daemon.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let info: DaemonDiscovery = serde_json::from_str(&raw).ok()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(150))
        .timeout(Duration::from_millis(300))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{}/api/v1/health", info.url))
        .send()
        .await
        .ok()?;
    if resp.status().is_success() {
        Some(info)
    } else {
        None
    }
}
