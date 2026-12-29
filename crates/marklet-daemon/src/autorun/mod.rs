pub mod networks;
pub mod projections;
pub mod scheduler;
pub mod triggers;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Duration as ChronoDuration, Local, Utc};
use marklet_core::config::networks::NetworkProbePort;
use marklet_core::config::schedule::schedule_rule_key;
use marklet_core::config::snapshot::WorkflowDirCache;
use marklet_core::config::workflow::{ParsedWorkflow, TokenBudgetStatus};
use marklet_core::config::workspace::{resolve_effective_token_budget, WorkspaceConfig};
use marklet_core::engine::events::{
    RunEvent, RunOrigin, RunRecord, RunStatus, WorkflowAutorunState,
};
use marklet_core::engine::runner::evaluate_workflow_token_budget_at;
use marklet_core::store::turso::{TriggerSkipEvent, TursoStore};
use marklet_core::supervisor::RunSupervisor;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;

use crate::types::RunConversationInput;
use crate::DaemonState;

pub use networks::{NetworkEvalCache, NETWORK_EVAL_CACHE_TTL};
pub use scheduler::{evaluate_schedule_rule_due, ScheduleRuleTickDecision};
pub use triggers::{FileWatchPayload, TriggerRequest, WebhookPayload};

/// Seam for wall-clock local time (`Schedule` / `Token Budget`) and monotonic TTL expiry (`NetworkEvalCache`).
pub trait AutorunClock: Send + Sync {
    /// Local wall-clock time used for `Schedule Rule` matching, catch-up lookback, and persisted timestamps.
    fn now_local(&self) -> DateTime<Local>;

    /// Monotonic instant used for 30s `NetworkEvalCache` TTL checks, decoupled from wall-clock sleep jumps.
    fn now_mono(&self) -> Instant;

    /// UTC equivalent of [`AutorunClock::now_local`].
    fn now_utc(&self) -> DateTime<Utc> {
        self.now_local().with_timezone(&Utc)
    }
}

/// Production [`AutorunClock`] adapter backed by `Local::now()` and `Instant::now()`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl AutorunClock for SystemClock {
    fn now_local(&self) -> DateTime<Local> {
        Local::now()
    }

    fn now_mono(&self) -> Instant {
        Instant::now()
    }
}

/// Deterministic controllable [`AutorunClock`] adapter for millisecond-level testing without sleeping.
pub struct ManualClock {
    state: StdMutex<(DateTime<Local>, Instant)>,
}

impl ManualClock {
    /// Creates a manual clock initialized to `initial_local` and `Instant::now()`.
    pub fn new(initial_local: DateTime<Local>) -> Arc<Self> {
        Arc::new(Self {
            state: StdMutex::new((initial_local, Instant::now())),
        })
    }

    /// Advances both wall-clock local time and monotonic time by `delta`.
    pub fn advance(&self, delta: Duration) {
        let chrono_delta =
            ChronoDuration::from_std(delta).expect("ManualClock advance duration out of range");
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 += chrono_delta;
        guard.1 += delta;
    }

    /// Jumps wall-clock time to `next` without advancing monotonic time (models lid-closed OS sleep).
    pub fn set_wall_clock(&self, next: DateTime<Local>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = next;
    }

    /// Advances only the monotonic clock by `delta`.
    pub fn advance_mono(&self, delta: Duration) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.1 += delta;
    }
}

impl AutorunClock for ManualClock {
    fn now_local(&self) -> DateTime<Local> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    fn now_mono(&self) -> Instant {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).1
    }
}

/// Selects which background loops `AutorunEngine::start` launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutorunLoops {
    pub scheduler: bool,
    pub file_watcher: bool,
}

impl Default for AutorunLoops {
    fn default() -> Self {
        Self {
            scheduler: true,
            file_watcher: true,
        }
    }
}

/// Transport-agnostic domain error returned by [`AutorunEngine`] methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutorunError {
    NotFound(String),
    Unauthorized(String),
    Suspended(String),
    InvalidTriggerInput(String),
    ConversationQueueFull(String),
    InvalidConfig(String),
    Internal(String),
}

impl fmt::Display for AutorunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(m)
            | Self::Unauthorized(m)
            | Self::Suspended(m)
            | Self::InvalidTriggerInput(m)
            | Self::ConversationQueueFull(m)
            | Self::InvalidConfig(m)
            | Self::Internal(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for AutorunError {}

/// How an off-network Schedule tick updated persisted `schedule_rule_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkSkipClockAction {
    AdvancedToNow,
    AnchoredPriorMinute,
    PreservedForCatchUp,
}

/// Per-workflow decision produced during a Schedule evaluation tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleTickOutcome {
    SkippedSuspended,
    SilentWindow,
    NotDue {
        rule_index: usize,
        rule_key: String,
    },
    SkippedInvalidWorkflow {
        rule_index: usize,
        rule_key: String,
    },
    SeededClock {
        rule_index: usize,
        rule_key: String,
    },
    ResetClock {
        rule_index: usize,
        rule_key: String,
    },
    BlockedByNetwork {
        rule_index: usize,
        rule_key: String,
        status: crate::types::ScheduleNetworkStatus,
        unconfigured_networks: Vec<String>,
        clock_action: NetworkSkipClockAction,
    },
    SkippedInflight {
        rule_index: usize,
        rule_key: String,
    },
    SkippedTokenBudget {
        rule_index: usize,
        rule_key: String,
        is_catch_up: bool,
        reason: String,
    },
    Launched {
        trace_id: String,
        rule_index: usize,
        rule_key: String,
        is_catch_up: bool,
    },
    LaunchFailed {
        rule_index: usize,
        rule_key: String,
        is_catch_up: bool,
        error: String,
    },
}

/// Single workflow entry inside [`TickReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleTickEntry {
    pub workspace_id: String,
    pub workflow_name: String,
    pub outcome: ScheduleTickOutcome,
}

/// Structured observable report returned by [`AutorunEngine::tick`] and [`AutorunEngine::tick_at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickReport {
    pub evaluated_at: DateTime<Local>,
    pub entries: Vec<ScheduleTickEntry>,
    pub network_cache_hits: usize,
    pub network_cache_misses: usize,
}

impl TickReport {
    /// Returns the recorded decision for `(workspace_id, workflow_name)`, if evaluated in this tick.
    pub fn outcome_for(&self, workspace_id: &str, workflow_name: &str) -> Option<&ScheduleTickOutcome> {
        self.entries
            .iter()
            .find(|e| e.workspace_id == workspace_id && e.workflow_name == workflow_name)
            .map(|e| &e.outcome)
    }

    /// Returns trace IDs for all scheduled runs admitted during this tick.
    pub fn launched_traces(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter_map(|e| match &e.outcome {
                ScheduleTickOutcome::Launched { trace_id, .. } => Some(trace_id.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Lifecycle notification delivered when workspace Workflows are created, edited, renamed,
/// deleted, toggled, or modified externally on disk.
pub enum WorkflowMutation<'a> {
    Saved {
        workspace_id: &'a str,
        old_name: Option<&'a str>,
        was_schedule_enabled: bool,
        new_workflow: Option<&'a ParsedWorkflow>,
    },
    Deleted {
        workspace_id: &'a str,
        requested_name: &'a str,
        parsed_name: Option<&'a str>,
    },
    ScheduleToggled {
        workspace_id: &'a str,
        workflow_name: &'a str,
    },
    WorkspaceReconciled {
        workspace_id: String,
        clear_skips: bool,
    },
    WorkspaceDeleted {
        workspace_id: String,
    },
}

#[derive(Debug, Clone, Default)]
pub(crate) struct EphemeralScheduleState {
    pub last_fire: Option<String>,
    pub last_skip_reason: Option<String>,
}

#[derive(Default)]
struct LoopControl {
    scheduler: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
    watcher: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

pub(crate) struct AutorunLaunchParams {
    pub workspace_id: String,
    pub workflow_name: String,
    pub input: Value,
    pub source: String,
    pub origin: Option<RunOrigin>,
    pub actor: Option<marklet_core::config::actors::Actor>,
    pub conversation: Option<RunConversationInput>,
    pub preflight_at: Option<DateTime<Utc>>,
}

/// Deep module unifying Auto-run (`Schedule` + `Trigger`), Network Profile gates, Auto-run
/// Suspension transitions, Workflow mutation cleanup, and read projections.
pub struct AutorunEngine {
    pub(crate) marklet_home: PathBuf,
    pub(crate) store: Arc<TursoStore>,
    pub(crate) supervisor: Arc<RunSupervisor>,
    pub(crate) workflow_cache: WorkflowDirCache,
    pub(crate) events_tx: broadcast::Sender<RunEvent>,
    pub(crate) daemon: Weak<DaemonState>,
    pub(crate) probe: Arc<dyn NetworkProbePort>,
    pub(crate) clock: Arc<dyn AutorunClock>,
    pub(crate) ephemeral_state: RwLock<HashMap<(String, String), EphemeralScheduleState>>,
    pub(crate) networks_lock: Mutex<()>,
    pub(crate) network_eval_cache: RwLock<NetworkEvalCache>,
    loops: Mutex<LoopControl>,
    pub(crate) watcher_reload_tx: RwLock<Option<mpsc::UnboundedSender<oneshot::Sender<()>>>>,
    pub(crate) shutdown_done: AtomicBool,
}

impl AutorunEngine {
    /// Constructs an `AutorunEngine` with explicit `NetworkProbePort` and `AutorunClock` seams.
    pub fn new(
        marklet_home: PathBuf,
        store: Arc<TursoStore>,
        supervisor: Arc<RunSupervisor>,
        workflow_cache: WorkflowDirCache,
        events_tx: broadcast::Sender<RunEvent>,
        daemon: Weak<DaemonState>,
        probe: Arc<dyn NetworkProbePort>,
        clock: Arc<dyn AutorunClock>,
    ) -> Arc<Self> {
        Arc::new(Self {
            marklet_home,
            store,
            supervisor,
            workflow_cache,
            events_tx,
            daemon,
            probe,
            clock,
            ephemeral_state: RwLock::new(HashMap::new()),
            networks_lock: Mutex::new(()),
            network_eval_cache: RwLock::new(NetworkEvalCache::default()),
            loops: Mutex::new(LoopControl::default()),
            watcher_reload_tx: RwLock::new(None),
            shutdown_done: AtomicBool::new(false),
        })
    }

    /// Constructs a production `AutorunEngine` wired with `SystemNetworkProbe` and `SystemClock`.
    pub fn system(
        marklet_home: PathBuf,
        store: Arc<TursoStore>,
        supervisor: Arc<RunSupervisor>,
        workflow_cache: WorkflowDirCache,
        events_tx: broadcast::Sender<RunEvent>,
        daemon: Weak<DaemonState>,
    ) -> Arc<Self> {
        Self::new(
            marklet_home,
            store,
            supervisor,
            workflow_cache,
            events_tx,
            daemon,
            Arc::new(marklet_core::config::networks::SystemNetworkProbe),
            Arc::new(SystemClock),
        )
    }

    /// Returns a reference to the injected `AutorunClock`.
    pub fn clock(&self) -> &Arc<dyn AutorunClock> {
        &self.clock
    }

    pub(crate) fn daemon(&self) -> Option<Arc<DaemonState>> {
        self.daemon.upgrade()
    }

    /// Starts requested background loops idempotently; performs initial `file_watch` compilation
    /// before returning so callers never race initial watcher registration.
    pub async fn start(self: &Arc<Self>, loops: AutorunLoops) {
        if self.shutdown_done.load(Ordering::SeqCst) {
            return;
        }
        let mut guard = self.loops.lock().await;
        if self.shutdown_done.load(Ordering::SeqCst) {
            return;
        }
        if loops.file_watcher && guard.watcher.is_none() {
            let (stop_tx, stop_rx) = oneshot::channel();
            let (reload_tx, handle) = self.spawn_file_watcher_loop(stop_rx).await;
            *self.watcher_reload_tx.write().await = Some(reload_tx);
            guard.watcher = Some((stop_tx, handle));
        }
        if loops.scheduler && guard.scheduler.is_none() {
            let (stop_tx, stop_rx) = oneshot::channel();
            let handle = self.spawn_scheduler_loop(stop_rx);
            guard.scheduler = Some((stop_tx, handle));
        }
    }

    /// Idempotently stops running background loops, drops OS `notify` watchers, and awaits termination.
    pub async fn shutdown(&self) {
        self.shutdown_done.store(true, Ordering::SeqCst);
        *self.watcher_reload_tx.write().await = None;
        let (sched, watcher) = {
            let mut guard = self.loops.lock().await;
            (guard.scheduler.take(), guard.watcher.take())
        };
        if let Some((tx, handle)) = sched {
            let _ = tx.send(());
            let _ = handle.await;
        }
        if let Some((tx, handle)) = watcher {
            let _ = tx.send(());
            let _ = handle.await;
        }
    }

    /// Rebuilds active `file_watch` OS subscriptions if the file-watcher loop is running.
    pub async fn refresh_watchers(&self) {
        if self.shutdown_done.load(Ordering::SeqCst) {
            return;
        }
        let tx = self.watcher_reload_tx.read().await.clone();
        if let Some(reload_tx) = tx {
            let (ack_tx, ack_rx) = oneshot::channel();
            if reload_tx.send(ack_tx).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
            }
        }
    }

    /// Lifts Auto-run Suspension, resets failure counters and `schedule_rule_state`, clears
    /// ephemeral fire/skip state, and emits `RunEvent::AutorunStateChanged`.
    pub async fn resume_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<WorkflowAutorunState, AutorunError> {
        let daemon = self
            .daemon()
            .ok_or_else(|| AutorunError::Internal("daemon shutting down".to_string()))?;
        let rt = daemon
            .ensure_runtime(workspace_id)
            .await
            .map_err(AutorunError::NotFound)?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let canonical_name = if let Some(entry) = self.find_cached_workflow_entry(&wf_dir, workflow_name) {
            if entry.resolved_name.trim().is_empty() {
                workflow_name.to_string()
            } else {
                entry.resolved_name
            }
        } else if self
            .store
            .get_workflow_autorun_state(workspace_id, workflow_name)
            .await
            .map_err(AutorunError::Internal)?
            .is_some()
        {
            workflow_name.to_string()
        } else {
            return Err(AutorunError::NotFound(format!(
                "workflow `{workflow_name}` not found"
            )));
        };

        let state = self
            .store
            .resume_workflow_autorun_at(workspace_id, &canonical_name, self.clock.now_utc())
            .await
            .map_err(AutorunError::Internal)?;
        self.clear_ephemeral_all(workspace_id, &canonical_name).await;
        let _ = self.events_tx.send(RunEvent::AutorunStateChanged {
            workspace_id: workspace_id.to_string(),
            workflow_name: canonical_name,
            state: state.clone(),
        });
        Ok(state)
    }

    /// Lists recorded trigger skip events for `workspace_id`, newest first.
    pub async fn list_skip_events(
        &self,
        workspace_id: &str,
        since: Option<&str>,
        workflow_name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TriggerSkipEvent>, AutorunError> {
        let daemon = self
            .daemon()
            .ok_or_else(|| AutorunError::Internal("daemon shutting down".to_string()))?;
        daemon
            .ensure_runtime(workspace_id)
            .await
            .map_err(AutorunError::NotFound)?;
        self.store
            .list_trigger_skip_events(workspace_id, since, workflow_name, limit)
            .await
            .map_err(|e| {
                if e.starts_with("invalid `since`") {
                    AutorunError::InvalidConfig(e)
                } else {
                    AutorunError::Internal(e)
                }
            })
    }

    /// Reconciles in-memory fire/skip state when a terminal `Run` completes.
    ///
    /// When a `manual` `Run` reaches `Completed`, unconditionally clears any stale
    /// `last_skip_reason` (even when persisted `schedule_rule_state` rows exist), and clears
    /// ephemeral `last_fire` if no persisted `schedule_rule_state` rows exist for that workflow.
    pub async fn on_run_finished(&self, run: &RunRecord) {
        if run.parent_trace_id.is_some() || run.status != RunStatus::Completed {
            return;
        }
        let origin_kind = {
            let raw = run.origin.kind.trim().to_ascii_lowercase();
            if raw.is_empty() {
                RunOrigin::from_source(&run.source).kind
            } else {
                raw
            }
        };
        if origin_kind != "manual" {
            return;
        }
        let has_persisted = self
            .store
            .list_schedule_rule_states(Some(&run.workspace_id))
            .await
            .map(|m| {
                m.keys()
                    .any(|(w, wf, _)| w == &run.workspace_id && wf == &run.workflow_name)
            })
            .unwrap_or(true);
        if has_persisted {
            self.clear_ephemeral_skip(&run.workspace_id, &run.workflow_name)
                .await;
        } else {
            self.clear_ephemeral_all(&run.workspace_id, &run.workflow_name)
                .await;
        }
    }

    /// Applies schedule/autorun state pruning and watcher refreshes for workflow mutations.
    pub async fn on_workflow_mutation(&self, mutation: WorkflowMutation<'_>) {
        match mutation {
            WorkflowMutation::Saved {
                workspace_id,
                old_name,
                was_schedule_enabled,
                new_workflow,
            } => {
                if let Some(parsed) = new_workflow {
                    if let Some(prev) = old_name
                        && prev != parsed.name
                    {
                        let _ = self
                            .store
                            .delete_schedule_rule_states(workspace_id, prev)
                            .await;
                        let _ = self
                            .store
                            .delete_workflow_autorun_state(workspace_id, prev)
                            .await;
                        self.clear_ephemeral_all(workspace_id, prev).await;
                    }
                    match &parsed.schedule {
                        Some(sched) if sched.enabled => {
                            if !was_schedule_enabled {
                                let _ = self
                                    .store
                                    .delete_schedule_rule_states(workspace_id, &parsed.name)
                                    .await;
                                self.clear_ephemeral_all(workspace_id, &parsed.name).await;
                            } else {
                                let active_keys: Vec<String> = sched
                                    .rules
                                    .iter()
                                    .enumerate()
                                    .map(|(idx, r)| schedule_rule_key(idx, r))
                                    .collect();
                                let _ = self
                                    .store
                                    .prune_stale_schedule_rule_states(
                                        workspace_id,
                                        &parsed.name,
                                        &active_keys,
                                    )
                                    .await;
                                self.clear_ephemeral_skip(workspace_id, &parsed.name).await;
                            }
                        }
                        _ => {
                            let _ = self
                                .store
                                .delete_schedule_rule_states(workspace_id, &parsed.name)
                                .await;
                            self.clear_ephemeral_all(workspace_id, &parsed.name).await;
                        }
                    }
                }
                self.refresh_watchers().await;
            }
            WorkflowMutation::Deleted {
                workspace_id,
                requested_name,
                parsed_name,
            } => {
                let _ = self
                    .store
                    .delete_schedule_rule_states(workspace_id, requested_name)
                    .await;
                let _ = self
                    .store
                    .delete_workflow_autorun_state(workspace_id, requested_name)
                    .await;
                self.clear_ephemeral_all(workspace_id, requested_name).await;
                if let Some(pname) = parsed_name
                    && pname != requested_name
                {
                    let _ = self
                        .store
                        .delete_schedule_rule_states(workspace_id, pname)
                        .await;
                    let _ = self
                        .store
                        .delete_workflow_autorun_state(workspace_id, pname)
                        .await;
                    self.clear_ephemeral_all(workspace_id, pname).await;
                }
                self.refresh_watchers().await;
            }
            WorkflowMutation::ScheduleToggled {
                workspace_id,
                workflow_name,
            } => {
                let _ = self
                    .store
                    .delete_schedule_rule_states(workspace_id, workflow_name)
                    .await;
                self.clear_ephemeral_all(workspace_id, workflow_name).await;
            }
            WorkflowMutation::WorkspaceReconciled {
                workspace_id,
                clear_skips,
            } => {
                let ws_path_opt = if let Some(daemon) = self.daemon() {
                    let guard = daemon.runtimes.read().await;
                    guard
                        .get(&workspace_id)
                        .map(|rt| PathBuf::from(&rt.workspace.path))
                } else {
                    None
                };
                let ws_path = match ws_path_opt {
                    Some(p) => Some(p),
                    None => self
                        .store
                        .get_workspace(&workspace_id)
                        .await
                        .ok()
                        .flatten()
                        .map(|ws| PathBuf::from(ws.path)),
                };
                let Some(ws_path) = ws_path else {
                    self.refresh_watchers().await;
                    return;
                };

                let wf_dir = ws_path.join("workflows");
                let snap = self.workflow_cache.load(&wf_dir);
                let mut keep_names = std::collections::HashSet::new();
                for entry in &snap.entries {
                    if !entry.resolved_name.trim().is_empty() {
                        keep_names.insert(entry.resolved_name.clone());
                    }
                    if !entry.stem.trim().is_empty() {
                        keep_names.insert(entry.stem.clone());
                    }
                }

                let _ = self
                    .store
                    .prune_workspace_missing_workflows(&workspace_id, &keep_names)
                    .await;
                {
                    let mut guard = self.ephemeral_state.write().await;
                    guard.retain(|(ws_id, wf), _| ws_id != &workspace_id || keep_names.contains(wf));
                }

                for entry in &snap.entries {
                    let Ok(ref parsed) = entry.parsed else {
                        continue;
                    };
                    match &parsed.schedule {
                        Some(sched) if sched.enabled => {
                            let active_keys: Vec<String> = sched
                                .rules
                                .iter()
                                .enumerate()
                                .map(|(idx, r)| schedule_rule_key(idx, r))
                                .collect();
                            let _ = self
                                .store
                                .prune_stale_schedule_rule_states(
                                    &workspace_id,
                                    &parsed.name,
                                    &active_keys,
                                )
                                .await;
                            if clear_skips {
                                self.clear_ephemeral_skip(&workspace_id, &parsed.name).await;
                            }
                        }
                        _ => {
                            let _ = self
                                .store
                                .delete_schedule_rule_states(&workspace_id, &parsed.name)
                                .await;
                            self.clear_ephemeral_all(&workspace_id, &parsed.name).await;
                        }
                    }
                }
                self.refresh_watchers().await;
            }
            WorkflowMutation::WorkspaceDeleted { workspace_id } => {
                self.ephemeral_state
                    .write()
                    .await
                    .retain(|(ws_id, _), _| ws_id != &workspace_id);
                let _ = self
                    .store
                    .delete_workspace_autorun_state(&workspace_id)
                    .await;
                self.refresh_watchers().await;
            }
        }
    }

    pub(crate) async fn set_ephemeral_fire(&self, workspace_id: &str, workflow_name: &str, fire_utc: String, clear_skip: bool) {
        let mut guard = self.ephemeral_state.write().await;
        let entry = guard
            .entry((workspace_id.to_string(), workflow_name.to_string()))
            .or_default();
        entry.last_fire = Some(fire_utc);
        if clear_skip {
            entry.last_skip_reason = None;
        }
    }

    pub(crate) async fn set_ephemeral_fire_and_skip(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        fire_utc: String,
        skip_reason: String,
    ) {
        let mut guard = self.ephemeral_state.write().await;
        let entry = guard
            .entry((workspace_id.to_string(), workflow_name.to_string()))
            .or_default();
        entry.last_fire = Some(fire_utc);
        entry.last_skip_reason = Some(skip_reason);
    }

    pub(crate) async fn clear_ephemeral_skip(&self, workspace_id: &str, workflow_name: &str) {
        let mut guard = self.ephemeral_state.write().await;
        let key = (workspace_id.to_string(), workflow_name.to_string());
        if let Some(entry) = guard.get_mut(&key) {
            entry.last_skip_reason = None;
            if entry.last_fire.is_none() {
                guard.remove(&key);
            }
        }
    }

    pub(crate) async fn clear_ephemeral_all(&self, workspace_id: &str, workflow_name: &str) {
        self.ephemeral_state
            .write()
            .await
            .remove(&(workspace_id.to_string(), workflow_name.to_string()));
    }

    pub(crate) fn find_cached_workflow_entry(
        &self,
        wf_dir: &Path,
        requested_name: &str,
    ) -> Option<marklet_core::config::snapshot::WorkflowFileEntry> {
        let snap = self.workflow_cache.load(wf_dir);
        let req = requested_name.trim();
        let trimmed_stem = req.trim_end_matches(".md");
        snap.entries
            .iter()
            .find(|e| {
                e.resolved_name == req
                    || e.stem == req
                    || e.file_name == req
                    || e.resolved_name == trimmed_stem
                    || e.stem == trimmed_stem
            })
            .cloned()
    }

    pub(crate) fn find_cached_workflow(
        &self,
        wf_dir: &Path,
        requested_name: &str,
    ) -> Option<Arc<ParsedWorkflow>> {
        self.find_cached_workflow_entry(wf_dir, requested_name)
            .and_then(|e| e.parsed.ok())
    }

    pub(crate) async fn compute_token_budget_status(
        &self,
        workspace_id: &str,
        ws_config: &WorkspaceConfig,
        parsed: &ParsedWorkflow,
    ) -> Option<TokenBudgetStatus> {
        let (budget, inherited) = resolve_effective_token_budget(parsed, ws_config)?;
        let mut status = evaluate_workflow_token_budget_at(
            &self.store,
            workspace_id,
            &parsed.name,
            budget,
            None,
            0,
            self.clock.now_utc(),
        )
        .await
        .ok()?;
        status.inherited = inherited;
        Some(status)
    }

    pub(crate) async fn launch_autorun(
        &self,
        req: AutorunLaunchParams,
    ) -> Result<RunRecord, AutorunError> {
        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let builder = self
            .supervisor
            .run(&req.workspace_id, req.workflow_name)
            .trace_id(trace_id)
            .session_id(session_id)
            .input(req.input)
            .source(req.source)
            .maybe_origin(req.origin)
            .maybe_actor(req.actor)
            .maybe_conversation_key(req.conversation.map(|c| c.key))
            .maybe_preflight_at(req.preflight_at);

        let handle = builder.spawn().await.map_err(|e| {
            let msg = e.into_string();
            if msg.starts_with("conversation_queue_full:") {
                AutorunError::ConversationQueueFull(msg)
            } else if msg.starts_with("conversation_not_declared:")
                || msg.starts_with("conversation_key_empty:")
                || msg.starts_with("invalid_")
            {
                AutorunError::InvalidTriggerInput(msg)
            } else {
                AutorunError::InvalidConfig(msg)
            }
        })?;
        Ok(handle.initial)
    }
}
