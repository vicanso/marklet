use std::future::Future;
use std::future::IntoFuture;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::config::actors::Actor;
use crate::config::workflow::{
    resolve_builtin_workflow, ParsedWorkflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
    BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME, BUILTIN_REVERT_WORKFLOW_NAME,
};
use crate::engine::events::{RunOrigin, RunRecord};
use crate::engine::runner::{
    execute_workflow_run_in_eval_sandbox, execute_workflow_run_in_sandbox, DebugRerunSeed,
    ExecuteRunParams, RecoveryLaunchContext,
};
use crate::evals::EvalSandbox;
use crate::evolution::{
    discard_candidate, get_candidate, get_revision, resolve_evolution_chat_model, stage_candidate,
    stage_revert_candidate, CandidateDetail, RevertMode,
};
use crate::testing::TestSandbox;

use super::host::{SupervisorError, WorkflowPrepareMode};
use super::{
    build_execute_params, execute_prepared_spawn, EvolutionForwarderConfig, RunSupervisor,
    SpawnRequest,
};

/// Selects whether `RunSupervisor::run` resolves a named workflow from disk or runs an inline definition.
#[derive(Clone)]
pub enum WorkflowTarget {
    Named(String),
    Parsed(ParsedWorkflow),
}

impl From<&str> for WorkflowTarget {
    fn from(value: &str) -> Self {
        Self::Named(value.to_string())
    }
}

impl From<String> for WorkflowTarget {
    fn from(value: String) -> Self {
        Self::Named(value)
    }
}

impl From<&String> for WorkflowTarget {
    fn from(value: &String) -> Self {
        Self::Named(value.clone())
    }
}

impl From<ParsedWorkflow> for WorkflowTarget {
    fn from(value: ParsedWorkflow) -> Self {
        Self::Parsed(value)
    }
}

/// Optional chat target updated as an evolution/revert/query run requests approvals or finishes.
#[derive(Debug, Clone)]
pub struct ChatNotifyTarget {
    pub label_workflow: String,
    pub notify_tool: String,
    pub notify_args: Option<Value>,
}

/// Sandbox isolation policy applied when launching a `Run`.
#[derive(Clone, Default)]
pub enum RunIsolation {
    #[default]
    Live,
    TestSandbox(Arc<TestSandbox>),
    EvalSandbox(Arc<EvalSandbox>),
}

/// Handle returned by `.spawn().await` giving immediate `RunRecord` admission info plus async completion.
pub struct SupervisedRunHandle {
    pub initial: RunRecord,
    pub queued: bool,
    pub candidate_id: Option<String>,
    pub target_workflow: Option<String>,
    pub(crate) cancel_token: Option<CancellationToken>,
    pub(crate) completion_rx: oneshot::Receiver<Result<RunRecord, SupervisorError>>,
}

impl SupervisedRunHandle {
    /// Awaits terminal completion (and post-promotion reload when applicable) of the spawned run.
    pub async fn wait(self) -> Result<RunRecord, SupervisorError> {
        self.completion_rx.await.unwrap_or_else(|_| {
            Err(SupervisorError::Internal(
                "supervised run task aborted unexpectedly".to_string(),
            ))
        })
    }

    pub fn cancel_token(&self) -> Option<&CancellationToken> {
        self.cancel_token.as_ref()
    }
}

/// Dual-mode fluent builder (`spawn()` or direct `.await`) for launching any workflow run.
pub struct RunLaunchBuilder {
    supervisor: Arc<RunSupervisor>,
    workspace_id: String,
    target: WorkflowTarget,
    input: Value,
    source: String,
    origin: Option<RunOrigin>,
    actor: Option<Actor>,
    conversation_key: Option<String>,
    trace_id: Option<String>,
    session_id: Option<String>,
    approval_timeout_ms: Option<u64>,
    parent_trace_id: Option<String>,
    depth: usize,
    rerun_seed: Option<DebugRerunSeed>,
    recovery: Option<RecoveryLaunchContext>,
    already_inserted: bool,
    preflight_at: Option<DateTime<Utc>>,
    cancel_token: Option<CancellationToken>,
    isolation: RunIsolation,
}

impl RunLaunchBuilder {
    pub(crate) fn new(
        supervisor: Arc<RunSupervisor>,
        workspace_id: String,
        target: WorkflowTarget,
    ) -> Self {
        Self {
            supervisor,
            workspace_id,
            target,
            input: json!({}),
            source: "api".to_string(),
            origin: None,
            actor: None,
            conversation_key: None,
            trace_id: None,
            session_id: None,
            approval_timeout_ms: None,
            parent_trace_id: None,
            depth: 0,
            rerun_seed: None,
            recovery: None,
            already_inserted: false,
            preflight_at: None,
            cancel_token: None,
            isolation: RunIsolation::Live,
        }
    }

    pub fn input(mut self, input: Value) -> Self {
        self.input = input;
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    pub fn origin(mut self, origin: RunOrigin) -> Self {
        self.origin = Some(origin);
        self
    }

    pub fn maybe_origin(mut self, origin: Option<RunOrigin>) -> Self {
        self.origin = origin;
        self
    }

    pub fn actor(mut self, actor: Actor) -> Self {
        self.actor = Some(actor);
        self
    }

    pub fn maybe_actor(mut self, actor: Option<Actor>) -> Self {
        self.actor = actor;
        self
    }

    pub fn conversation_key(mut self, key: impl Into<String>) -> Self {
        self.conversation_key = Some(key.into());
        self
    }

    pub fn maybe_conversation_key(mut self, key: Option<String>) -> Self {
        self.conversation_key = key;
        self
    }

    pub fn trace_id(mut self, trace_id: impl Into<String>) -> Self {
        self.trace_id = Some(trace_id.into());
        self
    }

    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn approval_timeout_ms(mut self, ms: u64) -> Self {
        self.approval_timeout_ms = Some(ms);
        self
    }

    pub fn parent_trace_id(mut self, parent_trace_id: impl Into<String>) -> Self {
        self.parent_trace_id = Some(parent_trace_id.into());
        self
    }

    pub fn maybe_parent_trace_id(mut self, parent_trace_id: Option<String>) -> Self {
        self.parent_trace_id = parent_trace_id;
        self
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn rerun_seed(mut self, seed: DebugRerunSeed) -> Self {
        self.rerun_seed = Some(seed);
        self
    }

    pub fn maybe_rerun_seed(mut self, seed: Option<DebugRerunSeed>) -> Self {
        self.rerun_seed = seed;
        self
    }

    pub fn recovery(mut self, recovery: RecoveryLaunchContext) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub fn already_inserted(mut self, already_inserted: bool) -> Self {
        self.already_inserted = already_inserted;
        self
    }

    pub fn preflight_at(mut self, now_utc: DateTime<Utc>) -> Self {
        self.preflight_at = Some(now_utc);
        self
    }

    pub fn maybe_preflight_at(mut self, now_utc: Option<DateTime<Utc>>) -> Self {
        self.preflight_at = now_utc;
        self
    }

    pub fn cancel_token(mut self, token: CancellationToken) -> Self {
        self.cancel_token = Some(token);
        self
    }

    pub fn maybe_cancel_token(mut self, token: Option<CancellationToken>) -> Self {
        self.cancel_token = token;
        self
    }

    pub fn in_test_sandbox(mut self, sandbox: Arc<TestSandbox>) -> Self {
        self.isolation = RunIsolation::TestSandbox(sandbox);
        self
    }

    pub fn in_eval_sandbox(mut self, sandbox: Arc<EvalSandbox>) -> Self {
        self.isolation = RunIsolation::EvalSandbox(sandbox);
        self
    }

    /// Admits and spawns the run asynchronously, returning its initial `RunRecord` immediately.
    pub async fn spawn(self) -> Result<SupervisedRunHandle, SupervisorError> {
        let sup = self.supervisor;
        let is_named = matches!(&self.target, WorkflowTarget::Named(_));
        let is_live = matches!(self.isolation, RunIsolation::Live);
        let snapshot = sup.host().load_workspace_snapshot(&self.workspace_id).await?;
        let workflow = match self.target {
            WorkflowTarget::Named(ref name) => {
                sup.host()
                    .prepare_workflow(&self.workspace_id, name, WorkflowPrepareMode::Live)
                    .await?
            }
            WorkflowTarget::Parsed(wf) => wf,
        };
        let resolved_actor = sup
            .host()
            .resolve_actor(&self.workspace_id, &workflow, self.actor)
            .await?;

        let trace_id = self
            .trace_id
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = self
            .session_id
            .unwrap_or_else(|| format!("ses_{}", uuid::Uuid::new_v4().simple()));

        let evo_forwarder = if workflow.is_builtin {
            self.input
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|cid| EvolutionForwarderConfig {
                    workspace_id: self.workspace_id.clone(),
                    candidate_id: Some(cid.to_string()),
                    is_query: false,
                    notify_chat: None,
                    suppress_run_started: false,
                })
        } else {
            None
        };

        let target_wf_name = if workflow.is_builtin {
            self.input
                .get("target_workflow")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        } else {
            None
        };
        let candidate_id = evo_forwarder
            .as_ref()
            .and_then(|c| c.candidate_id.clone());

        let preflight_check = is_named && is_live && self.recovery.is_none();
        let params = build_execute_params(
            &sup,
            &snapshot,
            workflow,
            self.input,
            self.source,
            resolved_actor,
            self.conversation_key,
            trace_id,
            session_id,
            self.approval_timeout_ms,
            self.cancel_token,
            self.depth,
            self.parent_trace_id,
            sup.events_sender().clone(),
        );

        execute_prepared_spawn(
            &sup,
            SpawnRequest {
                snapshot,
                params,
                origin: self.origin,
                preflight_check,
                preflight_at: self.preflight_at,
                rerun_seed: self.rerun_seed,
                recovery: self.recovery,
                already_inserted: self.already_inserted,
                evolution_forwarder: evo_forwarder,
                candidate_id,
                target_workflow: target_wf_name,
            },
        )
        .await
    }

    async fn execute_inline_sandbox(
        self,
        is_test: bool,
        test_sb: Option<Arc<TestSandbox>>,
        eval_sb: Option<Arc<EvalSandbox>>,
    ) -> Result<RunRecord, SupervisorError> {
        let sup = self.supervisor;
        let snapshot = sup.host().load_workspace_snapshot(&self.workspace_id).await?;
        let workflow = match self.target {
            WorkflowTarget::Named(ref name) => {
                sup.host()
                    .prepare_workflow(&self.workspace_id, name, WorkflowPrepareMode::Live)
                    .await?
            }
            WorkflowTarget::Parsed(wf) => wf,
        };
        let resolved_actor = sup
            .host()
            .resolve_actor(&self.workspace_id, &workflow, self.actor)
            .await?;

        let trace_id = self
            .trace_id
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = self
            .session_id
            .unwrap_or_else(|| format!("ses_{}", uuid::Uuid::new_v4().simple()));

        let params: ExecuteRunParams = build_execute_params(
            &sup,
            &snapshot,
            workflow,
            self.input,
            self.source,
            resolved_actor,
            self.conversation_key,
            trace_id,
            session_id,
            self.approval_timeout_ms,
            self.cancel_token,
            self.depth,
            self.parent_trace_id,
            sup.events_sender().clone(),
        );
        let sup_weak = Arc::downgrade(&sup);
        let factory = sup.llm_factory().clone();
        let fut = async move {
            let res = if is_test {
                execute_workflow_run_in_sandbox(params, self.origin, test_sb.expect("test sandbox"))
                    .await
            } else {
                execute_workflow_run_in_eval_sandbox(
                    params,
                    self.origin,
                    eval_sb.expect("eval sandbox"),
                )
                .await
            };
            res.map_err(SupervisorError::Internal)
        };
        crate::llm::ACTIVE_LLM_FACTORY
            .scope(
                factory,
                super::ACTIVE_INLINE_SUPERVISOR_WEAK.scope(Some(sup_weak), fut),
            )
            .await
    }
}

impl IntoFuture for RunLaunchBuilder {
    type Output = Result<RunRecord, SupervisorError>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        match self.isolation.clone() {
            RunIsolation::TestSandbox(sb) => {
                Box::pin(self.execute_inline_sandbox(true, Some(sb), None))
            }
            RunIsolation::EvalSandbox(sb) => {
                Box::pin(self.execute_inline_sandbox(false, None, Some(sb)))
            }
            RunIsolation::Live => Box::pin(async move {
                let handle = self.spawn().await?;
                handle.wait().await
            }),
        }
    }
}

/// Dual-mode fluent builder for `builtin.evolve_workflow`.
pub struct EvolveLaunchBuilder {
    supervisor: Arc<RunSupervisor>,
    workspace_id: String,
    target_workflow: String,
    requirement: String,
    seed_run_id: Option<String>,
    feedback_id: Option<String>,
    gap_query: Option<String>,
    sample_input_json: Option<String>,
    model: Option<String>,
    candidate_id: Option<String>,
    notify_chat: Option<ChatNotifyTarget>,
    trace_id: Option<String>,
    session_id: Option<String>,
    source: String,
    cancel_token: Option<CancellationToken>,
}

impl EvolveLaunchBuilder {
    pub(crate) fn new(
        supervisor: Arc<RunSupervisor>,
        workspace_id: String,
        target_workflow: String,
        requirement: String,
    ) -> Self {
        Self {
            supervisor,
            workspace_id,
            target_workflow,
            requirement,
            seed_run_id: None,
            feedback_id: None,
            gap_query: None,
            sample_input_json: None,
            model: None,
            candidate_id: None,
            notify_chat: None,
            trace_id: None,
            session_id: None,
            source: "evolve".to_string(),
            cancel_token: None,
        }
    }

    pub fn seed_run_id(mut self, id: impl Into<String>) -> Self {
        self.seed_run_id = Some(id.into());
        self
    }

    pub fn maybe_seed_run_id(mut self, id: Option<String>) -> Self {
        self.seed_run_id = id;
        self
    }

    pub fn feedback_id(mut self, id: impl Into<String>) -> Self {
        self.feedback_id = Some(id.into());
        self
    }

    pub fn maybe_feedback_id(mut self, id: Option<String>) -> Self {
        self.feedback_id = id;
        self
    }

    pub fn gap_query(mut self, q: impl Into<String>) -> Self {
        self.gap_query = Some(q.into());
        self
    }

    pub fn maybe_gap_query(mut self, q: Option<String>) -> Self {
        self.gap_query = q;
        self
    }

    pub fn sample_input_json(mut self, sample: impl Into<String>) -> Self {
        self.sample_input_json = Some(sample.into());
        self
    }

    pub fn maybe_sample_input_json(mut self, sample: Option<String>) -> Self {
        self.sample_input_json = sample;
        self
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn maybe_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    pub fn candidate_id(mut self, candidate_id: impl Into<String>) -> Self {
        self.candidate_id = Some(candidate_id.into());
        self
    }

    pub fn maybe_candidate_id(mut self, candidate_id: Option<String>) -> Self {
        self.candidate_id = candidate_id;
        self
    }

    pub fn notify_chat(mut self, notify: ChatNotifyTarget) -> Self {
        self.notify_chat = Some(notify);
        self
    }

    pub fn maybe_notify_chat(mut self, notify: Option<ChatNotifyTarget>) -> Self {
        self.notify_chat = notify;
        self
    }

    pub fn trace_id(mut self, trace_id: impl Into<String>) -> Self {
        self.trace_id = Some(trace_id.into());
        self
    }

    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    pub fn cancel_token(mut self, token: CancellationToken) -> Self {
        self.cancel_token = Some(token);
        self
    }

    /// Stages (or loads) the evolution `Candidate`, validates LLM readiness, and launches the run.
    pub async fn spawn(self) -> Result<SupervisedRunHandle, SupervisorError> {
        let requirement = self.requirement.trim().to_string();
        if requirement.is_empty() {
            return Err(SupervisorError::BadRequest(
                "requirement must not be empty".to_string(),
            ));
        }
        if resolve_builtin_workflow(self.target_workflow.trim()).is_some() {
            return Err(SupervisorError::BadRequest(
                "cannot evolve built-in system workflow".to_string(),
            ));
        }

        let sup = self.supervisor;
        let snapshot = sup.host().load_workspace_snapshot(&self.workspace_id).await?;
        let ws_path = std::path::Path::new(&snapshot.workspace.path);
        let target_workflow = crate::evolution::resolve_workspace_workflow_name(
            &ws_path.join("workflows"),
            &self.target_workflow,
        )
        .map_err(SupervisorError::NotFound)?;

        let model_alias = resolve_evolution_chat_model(
            self.model.as_deref(),
            snapshot.default_model.as_deref(),
            &snapshot.models,
            &snapshot.resolver,
            Some(ws_path),
            Some(&target_workflow),
            "`model`",
        )
        .map_err(SupervisorError::BadRequest)?;

        let mut wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME).ok_or_else(|| {
            SupervisorError::Internal(
                "Built-in workflow `builtin.evolve_workflow` missing".to_string(),
            )
        })?;
        wf.model = Some(model_alias);

        let trace_id = self
            .trace_id
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = self
            .session_id
            .unwrap_or_else(|| format!("ses_evo_{}", uuid::Uuid::new_v4().simple()));

        let mut newly_staged = false;
        let candidate = if let Some(ref existing_id) = self.candidate_id {
            get_candidate(
                sup.store(),
                sup.marklet_home(),
                &self.workspace_id,
                existing_id,
            )
            .await
            .map_err(|e| {
                SupervisorError::NotFound(format!("Candidate `{existing_id}` not found: {e}"))
            })?
        } else {
            newly_staged = true;
            let initial_summary = requirement
                .lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(120).collect::<String>())
                .unwrap_or_else(|| format!("Evolve {target_workflow}"));
            stage_candidate(
                sup.store(),
                sup.marklet_home(),
                &snapshot.workspace,
                &target_workflow,
                &initial_summary,
                Some(&trace_id),
            )
            .await
            .map_err(SupervisorError::BadRequest)?
        };

        let input = json!({
            "candidate_id": candidate.candidate_id,
            "target_workflow": target_workflow,
            "requirement": requirement,
            "seed_run_id": self.seed_run_id.unwrap_or_default(),
            "feedback_id": self.feedback_id.unwrap_or_default(),
            "gap_query": self.gap_query.unwrap_or_default(),
            "sample_input_json": self.sample_input_json.unwrap_or_default(),
        });

        let origin = RunOrigin::new("manual", None);
        let resolved_actor = sup
            .host()
            .resolve_actor(
                &self.workspace_id,
                &wf,
                Some(Actor::default_for_origin("manual", Some(&self.source))),
            )
            .await?;

        let params = build_execute_params(
            &sup,
            &snapshot,
            wf,
            input,
            self.source,
            resolved_actor,
            None,
            trace_id,
            session_id,
            None,
            self.cancel_token,
            0,
            None,
            sup.events_sender().clone(),
        );

        let cand_id = candidate.candidate_id.clone();
        let res = execute_prepared_spawn(
            &sup,
            SpawnRequest {
                snapshot,
                params,
                origin: Some(origin),
                preflight_check: false,
                preflight_at: None,
                rerun_seed: None,
                recovery: None,
                already_inserted: false,
                evolution_forwarder: Some(EvolutionForwarderConfig {
                    workspace_id: self.workspace_id.clone(),
                    candidate_id: Some(cand_id.clone()),
                    is_query: false,
                    notify_chat: self.notify_chat,
                    suppress_run_started: false,
                }),
                candidate_id: Some(cand_id.clone()),
                target_workflow: Some(self.target_workflow),
            },
        )
        .await;

        if res.is_err() && newly_staged {
            let _ = discard_candidate(
                sup.store(),
                sup.marklet_home(),
                &self.workspace_id,
                &cand_id,
            )
            .await;
        }
        res
    }
}

impl IntoFuture for EvolveLaunchBuilder {
    type Output = Result<RunRecord, SupervisorError>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let handle = self.spawn().await?;
            handle.wait().await
        })
    }
}

enum RevertSource {
    StageFromRevision { revision_id: String, mode: RevertMode },
    PreStaged {
        staged: CandidateDetail,
        revision_id: String,
        revision_summary: String,
    },
}

/// Dual-mode fluent builder for the 1-step tool-only `builtin.revert_workflow` (zero LLM models required).
pub struct RevertLaunchBuilder {
    supervisor: Arc<RunSupervisor>,
    workspace_id: String,
    source_spec: RevertSource,
    notify_chat: Option<ChatNotifyTarget>,
    trace_id: Option<String>,
    session_id: Option<String>,
    cancel_token: Option<CancellationToken>,
}

impl RevertLaunchBuilder {
    pub(crate) fn from_revision(
        supervisor: Arc<RunSupervisor>,
        workspace_id: String,
        revision_id: String,
        mode: RevertMode,
    ) -> Self {
        Self {
            supervisor,
            workspace_id,
            source_spec: RevertSource::StageFromRevision { revision_id, mode },
            notify_chat: None,
            trace_id: None,
            session_id: None,
            cancel_token: None,
        }
    }

    pub(crate) fn from_staged(
        supervisor: Arc<RunSupervisor>,
        workspace_id: String,
        staged: CandidateDetail,
        revision_id: String,
        revision_summary: String,
    ) -> Self {
        Self {
            supervisor,
            workspace_id,
            source_spec: RevertSource::PreStaged {
                staged,
                revision_id,
                revision_summary,
            },
            notify_chat: None,
            trace_id: None,
            session_id: None,
            cancel_token: None,
        }
    }

    pub fn notify_chat(mut self, notify: ChatNotifyTarget) -> Self {
        self.notify_chat = Some(notify);
        self
    }

    pub fn maybe_notify_chat(mut self, notify: Option<ChatNotifyTarget>) -> Self {
        self.notify_chat = notify;
        self
    }

    pub fn trace_id(mut self, trace_id: impl Into<String>) -> Self {
        self.trace_id = Some(trace_id.into());
        self
    }

    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn cancel_token(mut self, token: CancellationToken) -> Self {
        self.cancel_token = Some(token);
        self
    }

    /// Launches the 1-step `builtin.revert_workflow` approval-gated promote flow without needing an LLM model.
    pub async fn spawn(self) -> Result<SupervisedRunHandle, SupervisorError> {
        let sup = self.supervisor;
        let snapshot = sup.host().load_workspace_snapshot(&self.workspace_id).await?;
        let trace_id = self
            .trace_id
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = self
            .session_id
            .unwrap_or_else(|| format!("ses_rev_{}", uuid::Uuid::new_v4().simple()));

        let (staged, revision_id, revision_summary, newly_staged) = match self.source_spec {
            RevertSource::PreStaged {
                staged,
                revision_id,
                revision_summary,
            } => (staged, revision_id, revision_summary, false),
            RevertSource::StageFromRevision { revision_id, mode } => {
                let rev_detail = get_revision(sup.store(), &self.workspace_id, &revision_id)
                    .await
                    .map_err(SupervisorError::NotFound)?;
                let staged = stage_revert_candidate(
                    sup.store(),
                    sup.marklet_home(),
                    &snapshot.workspace,
                    &snapshot.models,
                    snapshot.default_model.as_deref(),
                    &snapshot.resolver,
                    &snapshot.redactor,
                    &revision_id,
                    mode,
                )
                .await
                .map_err(SupervisorError::BadRequest)?;
                (staged, revision_id, rev_detail.revision.summary, true)
            }
        };

        let Some(wf) = resolve_builtin_workflow(BUILTIN_REVERT_WORKFLOW_NAME) else {
            if newly_staged {
                let _ = discard_candidate(
                    sup.store(),
                    sup.marklet_home(),
                    &self.workspace_id,
                    &staged.candidate_id,
                )
                .await;
            }
            return Err(SupervisorError::Internal(
                "Built-in workflow `builtin.revert_workflow` missing".to_string(),
            ));
        };

        let target_workflow = staged.target_workflow.clone();
        let diff_count = staged.diffs.len();
        let summary = if revision_summary.trim().is_empty() {
            staged.summary.clone()
        } else {
            format!("回退至版本 {revision_id}: {revision_summary}（{diff_count} 个文件变更）")
        };
        let verification_val = staged
            .verification
            .as_ref()
            .and_then(|v| serde_json::to_value(v).ok());
        let unexec_scripts = staged
            .verification
            .as_ref()
            .map(|v| v.unexecuted_side_effect_scripts.clone())
            .unwrap_or_default();

        let input = json!({
            "candidate_id": staged.candidate_id,
            "target_workflow": target_workflow,
            "summary": summary,
            "diffs": staged.diffs,
            "verification": verification_val,
            "unexecuted_side_effect_scripts": unexec_scripts,
            "revert_of_revision_id": revision_id,
        });

        let origin = RunOrigin::new("manual", None);
        let resolved_actor = sup
            .host()
            .resolve_actor(
                &self.workspace_id,
                &wf,
                Some(Actor::default_for_origin("manual", Some("evolve-revert"))),
            )
            .await?;

        let params = build_execute_params(
            &sup,
            &snapshot,
            wf,
            input,
            "evolve-revert".to_string(),
            resolved_actor,
            None,
            trace_id,
            session_id,
            None,
            self.cancel_token,
            0,
            None,
            sup.events_sender().clone(),
        );

        let cand_id = staged.candidate_id.clone();
        let res = execute_prepared_spawn(
            &sup,
            SpawnRequest {
                snapshot,
                params,
                origin: Some(origin),
                preflight_check: false,
                preflight_at: None,
                rerun_seed: None,
                recovery: None,
                already_inserted: false,
                evolution_forwarder: Some(EvolutionForwarderConfig {
                    workspace_id: self.workspace_id.clone(),
                    candidate_id: Some(cand_id.clone()),
                    is_query: false,
                    notify_chat: self.notify_chat,
                    suppress_run_started: false,
                }),
                candidate_id: Some(cand_id.clone()),
                target_workflow: Some(target_workflow),
            },
        )
        .await;

        if res.is_err() && newly_staged {
            let _ = discard_candidate(
                sup.store(),
                sup.marklet_home(),
                &self.workspace_id,
                &cand_id,
            )
            .await;
        }
        res
    }
}

impl IntoFuture for RevertLaunchBuilder {
    type Output = Result<RunRecord, SupervisorError>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let handle = self.spawn().await?;
            handle.wait().await
        })
    }
}

/// Dual-mode fluent builder for read-only workspace intelligence (`builtin.query_workspace`).
pub struct QueryLaunchBuilder {
    supervisor: Arc<RunSupervisor>,
    workspace_id: String,
    question: String,
    target_workflow: Option<String>,
    seed_run_id: Option<String>,
    model: Option<String>,
    notify_chat: Option<ChatNotifyTarget>,
    trace_id: Option<String>,
    session_id: Option<String>,
    cancel_token: Option<CancellationToken>,
}

impl QueryLaunchBuilder {
    pub(crate) fn new(
        supervisor: Arc<RunSupervisor>,
        workspace_id: String,
        question: String,
    ) -> Self {
        Self {
            supervisor,
            workspace_id,
            question,
            target_workflow: None,
            seed_run_id: None,
            model: None,
            notify_chat: None,
            trace_id: None,
            session_id: None,
            cancel_token: None,
        }
    }

    pub fn target_workflow(mut self, target: impl Into<String>) -> Self {
        self.target_workflow = Some(target.into());
        self
    }

    pub fn maybe_target_workflow(mut self, target: Option<String>) -> Self {
        self.target_workflow = target;
        self
    }

    pub fn seed_run_id(mut self, seed_run_id: impl Into<String>) -> Self {
        self.seed_run_id = Some(seed_run_id.into());
        self
    }

    pub fn maybe_seed_run_id(mut self, seed_run_id: Option<String>) -> Self {
        self.seed_run_id = seed_run_id;
        self
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn maybe_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    pub fn notify_chat(mut self, notify: ChatNotifyTarget) -> Self {
        self.notify_chat = Some(notify);
        self
    }

    pub fn maybe_notify_chat(mut self, notify: Option<ChatNotifyTarget>) -> Self {
        self.notify_chat = notify;
        self
    }

    pub fn trace_id(mut self, trace_id: impl Into<String>) -> Self {
        self.trace_id = Some(trace_id.into());
        self
    }

    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn cancel_token(mut self, token: CancellationToken) -> Self {
        self.cancel_token = Some(token);
        self
    }

    /// Resolves a chat model and launches the read-only `builtin.query_workspace` run.
    pub async fn spawn(self) -> Result<SupervisedRunHandle, SupervisorError> {
        let sup = self.supervisor;
        let snapshot = sup.host().load_workspace_snapshot(&self.workspace_id).await?;
        let ws_path = std::path::Path::new(&snapshot.workspace.path);
        let trace_id = self
            .trace_id
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = self
            .session_id
            .unwrap_or_else(|| format!("ses_qry_{}", uuid::Uuid::new_v4().simple()));

        let model_alias = resolve_evolution_chat_model(
            self.model.as_deref(),
            snapshot.default_model.as_deref(),
            &snapshot.models,
            &snapshot.resolver,
            Some(ws_path),
            self.target_workflow.as_deref(),
            "`model`",
        )
        .map_err(SupervisorError::BadRequest)?;

        let mut wf = resolve_builtin_workflow(BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME).ok_or_else(|| {
            SupervisorError::Internal(
                "Built-in workflow `builtin.query_workspace` missing".to_string(),
            )
        })?;
        wf.model = Some(model_alias);

        let input = json!({
            "question": self.question,
            "target_workflow": self.target_workflow.clone().unwrap_or_default(),
            "seed_run_id": self.seed_run_id.unwrap_or_default(),
        });

        let origin = RunOrigin::new("manual", None);
        let resolved_actor = sup
            .host()
            .resolve_actor(
                &self.workspace_id,
                &wf,
                Some(Actor::default_for_origin("manual", Some("query"))),
            )
            .await?;

        let params = build_execute_params(
            &sup,
            &snapshot,
            wf,
            input,
            "query".to_string(),
            resolved_actor,
            None,
            trace_id,
            session_id,
            None,
            self.cancel_token,
            0,
            None,
            sup.events_sender().clone(),
        );

        let forwarder = self.notify_chat.as_ref().map(|_| EvolutionForwarderConfig {
            workspace_id: self.workspace_id.clone(),
            candidate_id: None,
            is_query: true,
            notify_chat: self.notify_chat.clone(),
            suppress_run_started: false,
        });

        execute_prepared_spawn(
            &sup,
            SpawnRequest {
                snapshot,
                params,
                origin: Some(origin),
                preflight_check: false,
                preflight_at: None,
                rerun_seed: None,
                recovery: None,
                already_inserted: false,
                evolution_forwarder: forwarder,
                candidate_id: None,
                target_workflow: self.target_workflow,
            },
        )
        .await
    }
}

impl IntoFuture for QueryLaunchBuilder {
    type Output = Result<RunRecord, SupervisorError>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let handle = self.spawn().await?;
            handle.wait().await
        })
    }
}
