mod builders;
mod host;
mod recovery;
mod testing;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::actors::Actor;
use crate::config::workflow::{ParsedWorkflow, DEFAULT_APPROVAL_TIMEOUT_MS};
use crate::config::workspace::resolve_effective_token_budget;
use crate::engine::approval::ApprovalBroker;
use crate::engine::conversation::QueuedRunTicket;
use crate::engine::events::{ApprovalStatus, RunEvent, RunOrigin, RunRecord, RunStatus};
use crate::engine::recovery::{compute_workflow_definition_hash, effective_lease_renew_interval_ms};
use crate::engine::runner::{
    apply_input_defaults, check_workflow_token_budget_at, execute_workflow_run_with_options,
    validate_run_input, DebugRerunSeed, ExecuteRunParams, RecoveryLaunchContext,
    RunExecutionOptions,
};
use crate::evolution::{
    discard_candidate, format_evolve_approval_chat_message, format_evolve_finished_chat_message,
    format_evolve_human_input_chat_message, format_workspace_query_finished_chat_message,
    get_candidate, send_evolve_chat_notification, CandidateStatus, RevertMode,
};
use crate::llm::LlmProviderFactory;
use crate::store::turso::TursoStore;

pub use builders::{
    ChatNotifyTarget, EvolveLaunchBuilder, QueryLaunchBuilder, RevertLaunchBuilder, RunIsolation,
    RunLaunchBuilder, SupervisedRunHandle, WorkflowTarget,
};
pub use host::{
    resolve_workspace_workflow_from_dir, validate_workflow_with_snapshot, HostWorkspaceSnapshot,
    LeasePolicy, LocalSupervisorHost, SnapshotSupervisorHost, SupervisorError, SupervisorHost,
    WorkflowPrepareMode,
};
pub use recovery::RecoverySweepReport;
pub use testing::{TestWorkspace, TestWorkspaceBuilder};

tokio::task_local! {
    pub(crate) static ACTIVE_INLINE_SUPERVISOR_WEAK: Option<Weak<RunSupervisor>>;
}

pub(crate) fn current_inline_supervisor_weak() -> Option<Weak<RunSupervisor>> {
    ACTIVE_INLINE_SUPERVISOR_WEAK
        .try_with(Clone::clone)
        .ok()
        .flatten()
}

/// Configuration for constructing a `RunSupervisor`.
#[derive(Clone)]
pub struct SupervisorConfig {
    pub marklet_home: PathBuf,
    pub approval_timeout_ms: u64,
    pub events_tx: Option<broadcast::Sender<RunEvent>>,
    pub approval_broker: Option<Arc<ApprovalBroker>>,
}

impl SupervisorConfig {
    pub fn new(marklet_home: PathBuf) -> Self {
        Self {
            marklet_home,
            approval_timeout_ms: DEFAULT_APPROVAL_TIMEOUT_MS,
            events_tx: None,
            approval_broker: None,
        }
    }

    pub fn with_events_and_broker(
        mut self,
        events_tx: broadcast::Sender<RunEvent>,
        approval_broker: Arc<ApprovalBroker>,
    ) -> Self {
        self.events_tx = Some(events_tx);
        self.approval_broker = Some(approval_broker);
        self
    }
}

#[derive(Clone)]
pub(crate) struct EvolutionForwarderConfig {
    pub workspace_id: String,
    pub candidate_id: Option<String>,
    pub is_query: bool,
    pub notify_chat: Option<ChatNotifyTarget>,
    pub suppress_run_started: bool,
}

pub(crate) struct ActiveCancelGuard {
    sup: Arc<RunSupervisor>,
    trace_id: String,
}

impl ActiveCancelGuard {
    pub(crate) fn new(sup: Arc<RunSupervisor>, trace_id: String) -> Self {
        Self { sup, trace_id }
    }
}

impl Drop for ActiveCancelGuard {
    fn drop(&mut self) {
        self.sup.unregister_active_cancel(&self.trace_id);
    }
}

pub(crate) struct SpawnRequest {
    pub snapshot: HostWorkspaceSnapshot,
    pub params: ExecuteRunParams,
    pub origin: Option<RunOrigin>,
    pub preflight_check: bool,
    pub preflight_at: Option<DateTime<Utc>>,
    pub rerun_seed: Option<DebugRerunSeed>,
    pub recovery: Option<RecoveryLaunchContext>,
    pub already_inserted: bool,
    pub evolution_forwarder: Option<EvolutionForwarderConfig>,
    pub candidate_id: Option<String>,
    pub target_workflow: Option<String>,
}

/// Unified root lifecycle authority owning `Run` admission, budget checks, conversation queuing,
/// lease heartbeats, `Candidate` causal promotion/discard, and `Run Recovery`.
pub struct RunSupervisor {
    cfg: SupervisorConfig,
    store: Arc<TursoStore>,
    host: Arc<dyn SupervisorHost>,
    llm_factory: Arc<dyn LlmProviderFactory>,
    events_tx: broadcast::Sender<RunEvent>,
    approval_broker: Arc<ApprovalBroker>,
    active_cancels: StdMutex<HashMap<String, CancellationToken>>,
    shutdown_done: AtomicBool,
    lease_renew_task: StdMutex<Option<(oneshot::Sender<()>, JoinHandle<()>)>>,
}

impl Drop for RunSupervisor {
    fn drop(&mut self) {
        self.shutdown_done.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.lease_renew_task.lock()
            && let Some((stop_tx, _handle)) = guard.take()
        {
            let _ = stop_tx.send(());
        }
    }
}

impl RunSupervisor {
    /// Creates a `RunSupervisor` and starts executor lease renewal when leased on an active Tokio runtime.
    pub fn new(
        cfg: SupervisorConfig,
        store: Arc<TursoStore>,
        host: Arc<dyn SupervisorHost>,
        llm_factory: Arc<dyn LlmProviderFactory>,
    ) -> Arc<Self> {
        let (events_tx, approval_broker) = match (&cfg.events_tx, &cfg.approval_broker) {
            (Some(tx), Some(broker)) => (tx.clone(), broker.clone()),
            (Some(tx), None) => (
                tx.clone(),
                Arc::new(ApprovalBroker::new(tx.clone(), store.clone())),
            ),
            (None, Some(broker)) => {
                let (tx, _) = broadcast::channel(256);
                (tx, broker.clone())
            }
            (None, None) => {
                let (tx, _) = broadcast::channel(256);
                let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
                (tx, broker)
            }
        };

        let sup = Arc::new(Self {
            cfg,
            store,
            host,
            llm_factory,
            events_tx,
            approval_broker,
            active_cancels: StdMutex::new(HashMap::new()),
            shutdown_done: AtomicBool::new(false),
            lease_renew_task: StdMutex::new(None),
        });

        sup.start_lease_renewer_if_needed();
        sup
    }

    fn start_lease_renewer_if_needed(self: &Arc<Self>) {
        let Some(executor_id) = self.host.lease_policy().executor_id().map(str::to_string) else {
            return;
        };
        let Some(lease_ttl_ms) = self.host.lease_policy().lease_ttl_ms() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (stop_tx, mut stop_rx) = oneshot::channel();
        let sup_weak = Arc::downgrade(self);
        let interval_ms = effective_lease_renew_interval_ms(lease_ttl_ms);
        let join_handle = handle.spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_millis(interval_ms));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stop_rx => break,
                    _ = ticker.tick() => {
                        let Some(sup) = sup_weak.upgrade() else {
                            break;
                        };
                        if sup.is_shutting_down() {
                            break;
                        }
                        let new_exp = (Utc::now()
                            + ChronoDuration::milliseconds(lease_ttl_ms as i64))
                            .to_rfc3339();
                        if let Err(err) = sup.store.renew_executor_leases(&executor_id, &new_exp).await {
                            tracing::warn!("Executor lease renewal failed for `{executor_id}`: {err}");
                        }
                    }
                }
            }
        });
        if let Ok(mut guard) = self.lease_renew_task.lock() {
            if let Some((prev_tx, _prev_h)) = guard.take() {
                let _ = prev_tx.send(());
            }
            *guard = Some((stop_tx, join_handle));
        } else {
            let _ = stop_tx.send(());
        }
    }

    pub fn store(&self) -> &Arc<TursoStore> {
        &self.store
    }

    pub fn host(&self) -> &Arc<dyn SupervisorHost> {
        &self.host
    }

    pub fn llm_factory(&self) -> &Arc<dyn LlmProviderFactory> {
        &self.llm_factory
    }

    pub fn events_sender(&self) -> &broadcast::Sender<RunEvent> {
        &self.events_tx
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<RunEvent> {
        self.events_tx.subscribe()
    }

    pub fn approval_broker(&self) -> &Arc<ApprovalBroker> {
        &self.approval_broker
    }

    pub fn marklet_home(&self) -> &Path {
        &self.cfg.marklet_home
    }

    pub fn approval_timeout_ms(&self) -> u64 {
        self.cfg.approval_timeout_ms
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown_done.load(Ordering::SeqCst)
    }

    pub fn active_run_count(&self) -> usize {
        self.active_cancels
            .lock()
            .map(|g| g.len())
            .unwrap_or_default()
    }

    pub fn is_run_active(&self, trace_id: &str) -> bool {
        self.active_cancels
            .lock()
            .map(|g| g.contains_key(trace_id))
            .unwrap_or(false)
    }

    pub(crate) fn register_active_cancel(&self, trace_id: &str, tok: CancellationToken) {
        if let Ok(mut guard) = self.active_cancels.lock() {
            guard.insert(trace_id.to_string(), tok);
        }
    }

    pub(crate) fn unregister_active_cancel(&self, trace_id: &str) {
        if let Ok(mut guard) = self.active_cancels.lock() {
            guard.remove(trace_id);
        }
    }

    /// Stops lease renewal and expires held leases so a restarted daemon can adopt paused runs.
    /// Does NOT cancel waiting runs or approvals.
    pub async fn shutdown(&self) {
        self.shutdown_done.store(true, Ordering::SeqCst);
        let renew_task = self
            .lease_renew_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some((stop_tx, handle)) = renew_task {
            let _ = stop_tx.send(());
            let _ = handle.await;
        }
        if let Some(exec_id) = self.host.lease_policy().executor_id() {
            let now = Utc::now().to_rfc3339();
            if let Err(err) = self.store.release_executor_leases(exec_id, &now).await {
                tracing::warn!("Failed to release executor leases for `{exec_id}`: {err}");
            }
        }
    }

    /// Cancels an active or paused run by token or DB row fallback and discards any staged Candidate.
    pub async fn cancel_run(&self, trace_id: &str) -> Result<Option<RunRecord>, SupervisorError> {
        self.approval_broker.cancel_for_trace(trace_id).await;
        let token_opt = self
            .active_cancels
            .lock()
            .ok()
            .and_then(|mut g| g.remove(trace_id));
        if let Some(tok) = token_opt {
            tok.cancel();
            for _ in 0..16 {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                if let Ok(Some(run)) = self.store.get_run_record(trace_id).await
                    && !matches!(
                        run.status,
                        RunStatus::Queued
                            | RunStatus::Running
                            | RunStatus::WaitingApproval
                            | RunStatus::WaitingInput
                    )
                {
                    if run.status == RunStatus::Cancelled {
                        maybe_discard_unpromoted_candidate(
                            &self.store,
                            &self.cfg.marklet_home,
                            &run.workspace_id,
                            &run.input_json,
                        )
                        .await;
                    }
                    return Ok(Some(run));
                }
            }
        }

        let now = Utc::now().to_rfc3339();
        let existing = self
            .store
            .cancel_run_row(trace_id, "Cancelled by user", &now)
            .await
            .map_err(SupervisorError::Internal)?;

        if let Some(ref run) = existing
            && run.status == RunStatus::Cancelled
        {
            maybe_discard_unpromoted_candidate(
                &self.store,
                &self.cfg.marklet_home,
                &run.workspace_id,
                &run.input_json,
            )
            .await;
            self.host.on_run_finished(run).await;
            let _ = self.events_tx.send(RunEvent::RunFinished {
                run: run.clone(),
                autorun_streak: None,
            });
        }

        Ok(existing)
    }

    /// Adopts expired leased runs and fails interrupted `cli-direct` runs via Run Journal replay.
    pub async fn adopt_expired_runs(self: &Arc<Self>) -> RecoverySweepReport {
        recovery::adopt_expired_runs_impl(self).await
    }

    /// Begins configuring a regular or inline workflow run.
    pub fn run(
        self: &Arc<Self>,
        workspace_id: impl Into<String>,
        target: impl Into<WorkflowTarget>,
    ) -> RunLaunchBuilder {
        RunLaunchBuilder::new(self.clone(), workspace_id.into(), target.into())
    }

    /// Begins configuring a `builtin.evolve_workflow` run.
    pub fn evolve(
        self: &Arc<Self>,
        workspace_id: impl Into<String>,
        target_workflow: impl Into<String>,
        requirement: impl Into<String>,
    ) -> EvolveLaunchBuilder {
        EvolveLaunchBuilder::new(
            self.clone(),
            workspace_id.into(),
            target_workflow.into(),
            requirement.into(),
        )
    }

    /// Stages a revert `Candidate` from `revision_id` and configures a 1-step `builtin.revert_workflow` run.
    pub fn revert(
        self: &Arc<Self>,
        workspace_id: impl Into<String>,
        revision_id: impl Into<String>,
        mode: RevertMode,
    ) -> RevertLaunchBuilder {
        RevertLaunchBuilder::from_revision(
            self.clone(),
            workspace_id.into(),
            revision_id.into(),
            mode,
        )
    }

    /// Launches a 1-step `builtin.revert_workflow` approval gate for an already-staged revert `Candidate`.
    pub fn promote_staged_revert(
        self: &Arc<Self>,
        workspace_id: impl Into<String>,
        staged: crate::evolution::CandidateDetail,
        revision_id: impl Into<String>,
        revision_summary: impl Into<String>,
    ) -> RevertLaunchBuilder {
        RevertLaunchBuilder::from_staged(
            self.clone(),
            workspace_id.into(),
            staged,
            revision_id.into(),
            revision_summary.into(),
        )
    }

    /// Begins configuring a read-only `builtin.query_workspace` (`/su ?`) run.
    pub fn query_workspace(
        self: &Arc<Self>,
        workspace_id: impl Into<String>,
        question: impl Into<String>,
    ) -> QueryLaunchBuilder {
        QueryLaunchBuilder::new(self.clone(), workspace_id.into(), question.into())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_execute_params(
    sup: &Arc<RunSupervisor>,
    snapshot: &HostWorkspaceSnapshot,
    workflow: ParsedWorkflow,
    input: Value,
    source: String,
    actor: Option<Actor>,
    conversation_key: Option<String>,
    trace_id: String,
    session_id: String,
    approval_timeout_ms: Option<u64>,
    cancel_token: Option<CancellationToken>,
    depth: usize,
    parent_trace_id: Option<String>,
    events_tx: broadcast::Sender<RunEvent>,
) -> ExecuteRunParams {
    ExecuteRunParams {
        trace_id,
        session_id,
        workspace: snapshot.workspace.clone(),
        workflow,
        input,
        source,
        models: snapshot.models.clone(),
        default_model: snapshot.default_model.clone(),
        registry: snapshot.registry.clone(),
        resolver: snapshot.resolver.clone(),
        redactor: snapshot.redactor.clone(),
        store: sup.store().clone(),
        approval_broker: sup.approval_broker().clone(),
        events_tx,
        approval_timeout_ms: approval_timeout_ms.unwrap_or_else(|| sup.approval_timeout_ms()),
        cancel_token,
        depth,
        parent_trace_id,
        actor,
        conversation_key,
    }
}

pub(crate) async fn maybe_discard_unpromoted_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    input_json: &Value,
) {
    let Some(candidate_id) = input_json
        .get("candidate_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    if let Ok(det) = get_candidate(store, marklet_home, workspace_id, candidate_id).await
        && !matches!(
            det.status,
            CandidateStatus::Promoted | CandidateStatus::Discarded
        )
    {
        let _ = discard_candidate(store, marklet_home, workspace_id, candidate_id).await;
    }
}

async fn run_evolution_terminal_hooks(
    sup: &Arc<RunSupervisor>,
    cfg: &EvolutionForwarderConfig,
    run: &RunRecord,
) {
    if cfg.is_query {
        if let Some(ref target) = cfg.notify_chat
            && let Ok(snap) = sup.host().load_workspace_snapshot(&cfg.workspace_id).await
        {
            let msg = format_workspace_query_finished_chat_message(
                run,
                Some(target.label_workflow.as_str()).filter(|s| !s.trim().is_empty()),
            );
            let _ = send_evolve_chat_notification(
                &snap.registry,
                &snap.resolver,
                &snap.redactor,
                &target.notify_tool,
                target.notify_args.as_ref(),
                &msg,
            )
            .await;
        }
        return;
    }

    let Some(ref cand_id) = cfg.candidate_id else {
        return;
    };

    let mut detail = get_candidate(
        sup.store(),
        sup.marklet_home(),
        &cfg.workspace_id,
        cand_id,
    )
    .await
    .ok();
    let promoted = detail
        .as_ref()
        .is_some_and(|c| c.status == CandidateStatus::Promoted);

    if promoted {
        sup.host().on_candidate_promoted(&cfg.workspace_id).await;
    } else if matches!(
        run.status,
        RunStatus::Cancelled | RunStatus::Rejected | RunStatus::Failed
    ) && let Some(ref det) = detail
        && !matches!(
            det.status,
            CandidateStatus::Promoted | CandidateStatus::Discarded
        )
    {
        let _ = discard_candidate(sup.store(), sup.marklet_home(), &cfg.workspace_id, cand_id).await;
        detail = get_candidate(sup.store(), sup.marklet_home(), &cfg.workspace_id, cand_id)
            .await
            .ok();
    }

    if let Some(ref target) = cfg.notify_chat
        && let Ok(snap) = sup.host().load_workspace_snapshot(&cfg.workspace_id).await
    {
        let msg = format_evolve_finished_chat_message(
            run,
            detail.as_ref(),
            Some(&target.label_workflow),
        );
        let _ = send_evolve_chat_notification(
            &snap.registry,
            &snap.resolver,
            &snap.redactor,
            &target.notify_tool,
            target.notify_args.as_ref(),
            &msg,
        )
        .await;
    }
}

pub(crate) fn spawn_evolution_event_forwarder(
    sup: &Arc<RunSupervisor>,
    expected_trace_id: String,
    cfg: EvolutionForwarderConfig,
) -> (broadcast::Sender<RunEvent>, JoinHandle<()>, Arc<AtomicBool>) {
    let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(4096);
    let sup_fwd = sup.clone();
    let terminal_handled = Arc::new(AtomicBool::new(false));
    let terminal_handled_c = terminal_handled.clone();
    let handle = tokio::spawn(async move {
        loop {
            match inner_rx.recv().await {
                Ok(evt) => match &evt {
                    RunEvent::RunStarted { run }
                        if cfg.suppress_run_started && run.trace_id == expected_trace_id =>
                    {
                        continue;
                    }
                    RunEvent::ApprovalRequested { approval, rearmed }
                        if approval.trace_id == expected_trace_id =>
                    {
                        if !rearmed
                            && approval.status == ApprovalStatus::Pending
                            && let Some(ref target) = cfg.notify_chat
                            && let Some(ref cand_id) = cfg.candidate_id
                        {
                            let sup_n = sup_fwd.clone();
                            let ws_id = cfg.workspace_id.clone();
                            let cand_id_c = cand_id.clone();
                            let target_c = target.clone();
                            let approval_c = approval.clone();
                            tokio::spawn(async move {
                                let detail = get_candidate(
                                    sup_n.store(),
                                    sup_n.marklet_home(),
                                    &ws_id,
                                    &cand_id_c,
                                )
                                .await
                                .ok();
                                let msg = format_evolve_approval_chat_message(
                                    &approval_c,
                                    detail.as_ref(),
                                    Some(&target_c.label_workflow),
                                );
                                if let Ok(snap) = sup_n.host().load_workspace_snapshot(&ws_id).await {
                                    let _ = send_evolve_chat_notification(
                                        &snap.registry,
                                        &snap.resolver,
                                        &snap.redactor,
                                        &target_c.notify_tool,
                                        target_c.notify_args.as_ref(),
                                        &msg,
                                    )
                                    .await;
                                }
                            });
                        }
                        let _ = sup_fwd.events_sender().send(evt);
                    }
                    RunEvent::HumanInputRequested {
                        request_id,
                        trace_id,
                        step_id,
                        prompt,
                        rearmed,
                        ..
                    } if trace_id == &expected_trace_id =>
                    {
                        if !rearmed
                            && let Some(ref target) = cfg.notify_chat
                            && let Some(ref cand_id) = cfg.candidate_id
                        {
                            let sup_n = sup_fwd.clone();
                            let ws_id = cfg.workspace_id.clone();
                            let cand_id_c = cand_id.clone();
                            let target_c = target.clone();
                            let req_id = request_id.clone();
                            let tid = trace_id.clone();
                            let sid = step_id.clone();
                            let prompt_c = prompt.clone();
                            tokio::spawn(async move {
                                let detail = get_candidate(
                                    sup_n.store(),
                                    sup_n.marklet_home(),
                                    &ws_id,
                                    &cand_id_c,
                                )
                                .await
                                .ok();
                                let msg = format_evolve_human_input_chat_message(
                                    &req_id,
                                    &tid,
                                    &sid,
                                    prompt_c.as_deref(),
                                    detail.as_ref(),
                                    Some(&target_c.label_workflow),
                                );
                                if let Ok(snap) = sup_n.host().load_workspace_snapshot(&ws_id).await {
                                    let _ = send_evolve_chat_notification(
                                        &snap.registry,
                                        &snap.resolver,
                                        &snap.redactor,
                                        &target_c.notify_tool,
                                        target_c.notify_args.as_ref(),
                                        &msg,
                                    )
                                    .await;
                                }
                            });
                        }
                        let _ = sup_fwd.events_sender().send(evt);
                    }
                    RunEvent::RunFinished { run, .. } if run.trace_id == expected_trace_id => {
                        if !terminal_handled_c.swap(true, Ordering::SeqCst) {
                            run_evolution_terminal_hooks(&sup_fwd, &cfg, run).await;
                        }
                        let _ = sup_fwd.events_sender().send(evt);
                    }
                    _ => {
                        let _ = sup_fwd.events_sender().send(evt);
                    }
                },
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    (inner_tx, handle, terminal_handled)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finalize_supervised_run_task(
    sup: &Arc<RunSupervisor>,
    trace_id: &str,
    fallback_workspace_id: &str,
    fallback_input_json: &Value,
    fwd_bundle: Option<(EvolutionForwarderConfig, JoinHandle<()>, Arc<AtomicBool>)>,
    exec_res: Result<RunRecord, String>,
) -> Result<RunRecord, SupervisorError> {
    let fwd_info = match fwd_bundle {
        Some((cfg, handle, handled)) => {
            let _ = handle.await;
            Some((cfg, handled))
        }
        None => None,
    };

    match exec_res {
        Ok(finished) => {
            if let Some((ref cfg, ref handled)) = fwd_info
                && !handled.swap(true, Ordering::SeqCst)
            {
                run_evolution_terminal_hooks(sup, cfg, &finished).await;
                let _ = sup.events_sender().send(RunEvent::RunFinished {
                    run: finished.clone(),
                    autorun_streak: None,
                });
            }
            sup.host().on_run_finished(&finished).await;
            Ok(finished)
        }
        Err(err) => {
            let now_rfc = Utc::now().to_rfc3339();
            let failed_opt = sup
                .store()
                .fail_run_tree_interrupted(trace_id, &err, "system:error", &now_rfc)
                .await
                .ok()
                .flatten();

            if let Some(failed_rec) = failed_opt {
                if let Some((ref cfg, ref handled)) = fwd_info {
                    if !handled.swap(true, Ordering::SeqCst) {
                        run_evolution_terminal_hooks(sup, cfg, &failed_rec).await;
                    }
                } else {
                    maybe_discard_unpromoted_candidate(
                        sup.store(),
                        sup.marklet_home(),
                        &failed_rec.workspace_id,
                        &failed_rec.input_json,
                    )
                    .await;
                }
                let autorun_outcome = sup
                    .store()
                    .apply_run_terminal_autorun_transition(&failed_rec)
                    .await
                    .unwrap_or_default();
                sup.host().on_run_finished(&failed_rec).await;
                let _ = sup.events_sender().send(RunEvent::RunFinished {
                    run: failed_rec.clone(),
                    autorun_streak: autorun_outcome.streak_transition,
                });
                if let Some(state) = autorun_outcome.state_changed {
                    let _ = sup.events_sender().send(RunEvent::AutorunStateChanged {
                        workspace_id: failed_rec.workspace_id,
                        workflow_name: failed_rec.workflow_name,
                        state,
                    });
                }
            } else if let Some((ref cfg, ref handled)) = fwd_info {
                if !handled.swap(true, Ordering::SeqCst)
                    && !cfg.is_query
                    && let Some(ref cand_id) = cfg.candidate_id
                    && let Ok(det) = get_candidate(
                        sup.store(),
                        sup.marklet_home(),
                        &cfg.workspace_id,
                        cand_id,
                    )
                    .await
                {
                    if det.status == CandidateStatus::Promoted {
                        sup.host().on_candidate_promoted(&cfg.workspace_id).await;
                    } else if det.status != CandidateStatus::Discarded {
                        let _ = discard_candidate(
                            sup.store(),
                            sup.marklet_home(),
                            &cfg.workspace_id,
                            cand_id,
                        )
                        .await;
                    }
                }
            } else {
                maybe_discard_unpromoted_candidate(
                    sup.store(),
                    sup.marklet_home(),
                    fallback_workspace_id,
                    fallback_input_json,
                )
                .await;
            }
            Err(SupervisorError::Internal(err))
        }
    }
}

pub(crate) async fn execute_prepared_spawn(
    sup: &Arc<RunSupervisor>,
    mut req: SpawnRequest,
) -> Result<SupervisedRunHandle, SupervisorError> {
    let mut raw_input = if req.params.input.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        req.params.input.clone()
    };
    if let Some(ref seed) = req.rerun_seed {
        let loaded = crate::engine::runner::load_debug_rerun_seed(
            sup.store(),
            &req.snapshot.workspace.id,
            &req.params.workflow,
            seed,
            &raw_input,
        )
        .await
        .map_err(SupervisorError::BadRequest)?;
        raw_input = loaded.merged_input;
    }
    let mut resolved_input = apply_input_defaults(&req.params.workflow, &raw_input);
    crate::attachments::normalize_input_data_images(sup.marklet_home(), &mut resolved_input)
        .map_err(SupervisorError::BadRequest)?;
    validate_run_input(&req.params.workflow, &resolved_input)
        .map_err(SupervisorError::BadRequest)?;
    req.params.input = resolved_input;

    if let Some(mut actor) = req.params.actor.take() {
        actor.id = actor.id.trim().to_string();
        if actor.id.is_empty() {
            return Err(SupervisorError::BadRequest(
                "invalid_actor: actor.id must not be empty".to_string(),
            ));
        }
        actor.display_name = actor
            .display_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        req.params.actor = Some(actor.with_resolved_groups(&req.snapshot.actors_file));
    }

    if let Some(ref raw_key) = req.params.conversation_key {
        if raw_key.trim().is_empty() {
            return Err(SupervisorError::BadRequest(
                "conversation_key_empty: conversation.key cannot be empty".to_string(),
            ));
        }
        if req.params.workflow.conversation.is_none() {
            return Err(SupervisorError::BadRequest(format!(
                "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                req.params.workflow.name
            )));
        }
    }

    let reference_now_utc = req.preflight_at;
    let effective_now = reference_now_utc.unwrap_or_else(Utc::now);
    if req.preflight_check
        && let Some((budget, _)) = resolve_effective_token_budget(
            &req.params.workflow,
            &req.snapshot.workspace_config,
        )
    {
        check_workflow_token_budget_at(
            sup.store().as_ref(),
            &req.snapshot.workspace.id,
            &req.params.workflow.name,
            budget,
            None,
            0,
            effective_now,
        )
        .await
        .map_err(SupervisorError::BadRequest)?;
    }

    let origin = req.origin.unwrap_or_else(|| {
        if req.rerun_seed.is_some() {
            RunOrigin::new("debug", None)
        } else {
            RunOrigin::from_source(&req.params.source)
        }
    });
    let actor = req
        .params
        .actor
        .clone()
        .unwrap_or_else(|| {
            Actor::default_for_origin(&origin.kind, origin.trigger_id.as_deref().or(Some(&req.params.source)))
                .with_resolved_groups(&req.snapshot.actors_file)
        });
    req.params.actor = Some(actor.clone());

    let queued_ticket = if !req.already_inserted
        && req.recovery.is_none()
        && let Some(ref key) = req.params.conversation_key
    {
        let clean_key = key.trim();
        let ticket = sup
            .store()
            .conversation_coordinator()
            .try_enqueue(&req.snapshot.workspace.id, &req.params.workflow.name, clean_key)
            .map_err(SupervisorError::Conflict)?;
        Some(QueuedRunTicket {
            ticket,
            already_inserted: false,
            started_at: None,
        })
    } else {
        None
    };

    let queued = queued_ticket
        .as_ref()
        .is_some_and(|qt| qt.ticket.is_queued());
    let started_at = req
        .recovery
        .as_ref()
        .map(|r| r.started_at.clone())
        .unwrap_or_else(|| effective_now.to_rfc3339());
    let initial_status = if queued {
        RunStatus::Queued
    } else {
        RunStatus::Running
    };
    let executor_id = sup.host().lease_policy().executor_id().map(str::to_string);
    let lease_ttl_ms = sup.host().lease_policy().lease_ttl_ms();
    let lease_exp = lease_ttl_ms
        .map(|ttl| (Utc::now() + ChronoDuration::milliseconds(ttl as i64)).to_rfc3339());

    let initial_preview = RunRecord {
        trace_id: req.params.trace_id.clone(),
        session_id: req.params.session_id.clone(),
        workspace_id: req.snapshot.workspace.id.clone(),
        workspace_name: req.snapshot.workspace.name.clone(),
        workflow_name: req.params.workflow.name.clone(),
        source: req.params.source.clone(),
        origin: origin.clone(),
        actor,
        parent_trace_id: req.params.parent_trace_id.clone(),
        conversation_key: req
            .params
            .conversation_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        conversation_owner: req
            .params
            .conversation_key
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|_| req.params.workflow.name.clone()),
        input_json: req.snapshot.redactor.redact_json(&req.params.input),
        status: initial_status,
        final_output: None,
        error: None,
        total_tokens: Default::default(),
        latency_ms: 0,
        started_at: started_at.clone(),
        finished_at: None,
        recovery_events: Vec::new(),
    };

    let already_inserted = if !req.already_inserted && req.recovery.is_none() {
        sup.store()
            .insert_run(&initial_preview)
            .await
            .map_err(SupervisorError::Internal)?;
        let ws_path = Path::new(&req.snapshot.workspace.path);
        let def_hash = (!req.params.workflow.is_builtin)
            .then(|| compute_workflow_definition_hash(ws_path, &req.params.workflow.name));
        let _ = sup
            .store()
            .set_run_lease_and_meta(
                &initial_preview.trace_id,
                executor_id.as_deref(),
                lease_exp.as_deref(),
                def_hash.as_deref(),
            )
            .await;
        if queued {
            let _ = sup.events_sender().send(RunEvent::RunStarted {
                run: initial_preview.clone(),
            });
        }
        true
    } else {
        req.already_inserted
    };

    let final_queued_ticket = queued_ticket.map(|qt| QueuedRunTicket {
        ticket: qt.ticket,
        already_inserted,
        started_at: Some(started_at.clone()),
    });

    let fwd_bundle = if let Some(fwd_cfg) = req.evolution_forwarder {
        let (inner_tx, handle, terminal_handled) =
            spawn_evolution_event_forwarder(sup, req.params.trace_id.clone(), fwd_cfg.clone());
        req.params.events_tx = inner_tx;
        Some((fwd_cfg, handle, terminal_handled))
    } else {
        None
    };

    let cancel_token = req
        .params
        .cancel_token
        .clone()
        .unwrap_or_else(CancellationToken::new);
    req.params.cancel_token = Some(cancel_token.clone());
    sup.register_active_cancel(&req.params.trace_id, cancel_token.clone());

    let exec_opts = RunExecutionOptions {
        executor_id,
        lease_ttl_ms,
        recovery: req.recovery,
        already_inserted,
        rerun_seed: req.rerun_seed,
        supervisor: Some(Arc::downgrade(sup)),
        llm_factory: Some(sup.llm_factory().clone()),
        parent_inheritance: None,
        reference_now_utc,
        persisted_started_at: Some(started_at),
    };

    let (done_tx, done_rx) = oneshot::channel();
    let sup_c = sup.clone();
    let trace_c = req.params.trace_id.clone();
    let fallback_ws_id = req.snapshot.workspace.id.clone();
    let fallback_input = initial_preview.input_json.clone();
    let params = req.params;
    tokio::spawn(async move {
        let _cancel_guard = ActiveCancelGuard::new(sup_c.clone(), trace_c.clone());
        let res =
            execute_workflow_run_with_options(params, Some(origin), final_queued_ticket, exec_opts)
                .await;
        let mapped = finalize_supervised_run_task(
            &sup_c,
            &trace_c,
            &fallback_ws_id,
            &fallback_input,
            fwd_bundle,
            res,
        )
        .await;
        let _ = done_tx.send(mapped);
    });

    Ok(SupervisedRunHandle {
        initial: initial_preview,
        queued,
        candidate_id: req.candidate_id,
        target_workflow: req.target_workflow,
        cancel_token: Some(cancel_token),
        completion_rx: done_rx,
    })
}
