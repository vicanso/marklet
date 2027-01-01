use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::config::actors::{check_actor_allowed, load_actors_yaml, Actor};
use crate::config::secrets::SecretRedactor;
use crate::config::template::{render_string_with_scope, render_tool_args_with_scope, TemplateScope};
use crate::config::workflow::{
    is_allowed_tool, parse_workflow_markdown, resolve_case_map, ParsedWorkflow, StepDefinition,
};
use crate::evals::EvalSandbox;
use crate::evolution::tools::EvolutionRunContext;
use crate::llm::{LlmProviderFactory, TokenUsage, ToolCallRequest};
use crate::registry::a2a::derive_deterministic_a2a_task_id;
use crate::registry::bash::{truncate_chars, ToolExecOutcome};
use crate::registry::connections::{BufferedSourceCommit, RunSourceSession};
use crate::registry::ports::{
    DiscoveryPolicy, ToolCallContext, ToolConversationMeta, ToolRunMeta, ToolRunOrigin,
    ToolSandboxPort, ToolStreamSink,
};
use crate::registry::{ToolDetailedResult, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::tool_kv::{KvScope, KvSetOptions};
use crate::supervisor::RunSupervisor;
use crate::testing::{TestMockOutcome, TestSandbox};

use super::super::approval::ApprovalDecision;
use super::super::conversation::ConversationContext;
use super::super::events::{
    BranchDecision, RunEvent, RunOrigin, RunRecord, RunStatus, StepExecutionRecord, ToolCallTrace,
};
use super::super::journal::{
    ApprovalLookupOutcome, JournalApprovalPayload, JournalLookupOutcome,
    JournalSubworkflowPayload, JournalToolCallPayload, RunJournalSession, StepPositionContext,
};
use super::super::recovery::{
    is_recovery_fatal_error, ActiveTimerPauseGuard, PausableActiveTimer,
};
use super::budget_and_input::{
    classify_retrieval_empty, collect_authorized_secret_keys, is_cancelled, is_test_isolation_error,
    should_validate_tool_output_schema, validate_tool_output_against_schema, wait_cancelled,
    ExecuteRunParams, RecoveryLaunchContext, RunExecutionOptions, RunLeaseMeta,
};
use super::citations::verify_step_citations;
use super::control_and_state::{AttemptOutcome, AttemptResult};
use super::orchestrator::execute_workflow_run_with_options;

const TS_ABORT_GRACE_WINDOW: Duration = Duration::from_millis(350);

/// State explicitly inherited by a child `Sub-workflow Call` instead of ambient task-locals.
#[derive(Clone)]
pub(crate) struct ParentRunInheritance {
    pub source_session: RunSourceSession,
    pub run_timezone: String,
    pub run_now: String,
    pub inherited_conversation: Option<ConversationContext>,
    pub ancestor_timers: Vec<Arc<PausableActiveTimer>>,
    pub reference_now_utc: Option<DateTime<Utc>>,
}

struct TestSandboxPortAdapter(Arc<TestSandbox>);

impl ToolSandboxPort for TestSandboxPortAdapter {
    fn is_test_case(&self) -> bool {
        true
    }

    fn dry_run_notifications(&self) -> bool {
        true
    }

    fn kv_get(&self, tool: &str, scope: KvScope, key: &str) -> Result<Option<Value>, String> {
        self.0.kv_get_scoped(tool, scope, key)
    }

    fn kv_set(&self, tool: &str, key: &str, val: &Value, opts: KvSetOptions) -> Result<bool, String> {
        self.0.kv_set_scoped(tool, key, val, opts)
    }

    fn kv_delete(&self, tool: &str, scope: KvScope, key: &str) -> Result<(), String> {
        self.0.kv_delete_scoped(tool, scope, key)
    }

    fn widget_upsert(
        &self,
        workspace_id: &str,
        widget_id: &str,
        spec: &crate::widgets::WidgetCardSpec,
    ) -> Result<crate::widgets::WidgetCardRecord, String> {
        self.0.widget_upsert(workspace_id, widget_id, spec)
    }

    fn widget_get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<crate::widgets::WidgetCardRecord>, String> {
        self.0.widget_get(workspace_id, widget_id)
    }

    fn widget_list(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<crate::widgets::WidgetCardRecord>, String> {
        self.0.widget_list(workspace_id)
    }

    fn widget_remove(&self, workspace_id: &str, widget_id: &str) -> Result<bool, String> {
        self.0.widget_remove(workspace_id, widget_id)
    }
}

struct EvalSandboxPortAdapter(Arc<EvalSandbox>);

impl ToolSandboxPort for EvalSandboxPortAdapter {
    fn is_test_case(&self) -> bool {
        false
    }

    fn dry_run_notifications(&self) -> bool {
        true
    }

    fn kv_get(&self, tool: &str, scope: KvScope, key: &str) -> Result<Option<Value>, String> {
        self.0.kv_get_scoped(tool, scope, key)
    }

    fn kv_set(&self, tool: &str, key: &str, val: &Value, opts: KvSetOptions) -> Result<bool, String> {
        self.0.kv_set_scoped(tool, key, val, opts)
    }

    fn kv_delete(&self, tool: &str, scope: KvScope, key: &str) -> Result<(), String> {
        self.0.kv_delete_scoped(tool, scope, key)
    }

    fn intercept_connection_write(&self, qualified_op: String, redacted_args: Value) -> bool {
        self.0.record_intercepted_call(qualified_op, redacted_args);
        true
    }

    fn record_sql_rows(&self, connection: &str, rows: &[Value]) {
        self.0
            .record_sql_rows(connection.to_string(), rows.to_vec());
    }

    fn widget_upsert(
        &self,
        workspace_id: &str,
        widget_id: &str,
        spec: &crate::widgets::WidgetCardSpec,
    ) -> Result<crate::widgets::WidgetCardRecord, String> {
        let record = self.0.widget_upsert(workspace_id, widget_id, spec)?;
        self.0.record_intercepted_call(
            "widgets.upsert".to_string(),
            serde_json::json!({
                "workspaceId": workspace_id,
                "widgetId": widget_id,
                "spec": serde_json::to_value(&record.spec).unwrap_or(Value::Null),
            }),
        );
        Ok(record)
    }

    fn widget_get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<crate::widgets::WidgetCardRecord>, String> {
        self.0.widget_get(workspace_id, widget_id)
    }

    fn widget_list(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<crate::widgets::WidgetCardRecord>, String> {
        self.0.widget_list(workspace_id)
    }

    fn widget_remove(&self, workspace_id: &str, widget_id: &str) -> Result<bool, String> {
        let removed = self.0.widget_remove(workspace_id, widget_id)?;
        self.0.record_intercepted_call(
            "widgets.remove".to_string(),
            serde_json::json!({
                "workspaceId": workspace_id,
                "widgetId": widget_id,
            }),
        );
        Ok(removed)
    }
}

#[cfg(test)]
pub(crate) fn make_test_sandbox_port_for_test(
    sandbox: Arc<TestSandbox>,
) -> Arc<dyn ToolSandboxPort> {
    Arc::new(TestSandboxPortAdapter(sandbox))
}

#[cfg(test)]
pub(crate) fn make_eval_sandbox_port_for_test(
    sandbox: Arc<EvalSandbox>,
) -> Arc<dyn ToolSandboxPort> {
    Arc::new(EvalSandboxPortAdapter(sandbox))
}

struct RunEventStreamSink {
    events_tx: broadcast::Sender<RunEvent>,
    trace_id: String,
    session_id: String,
    step_id: String,
}

impl ToolStreamSink for RunEventStreamSink {
    fn on_stream_delta(&self, redacted_delta: String) {
        let _ = self.events_tx.send(RunEvent::StepStreamDelta {
            trace_id: self.trace_id.clone(),
            session_id: self.session_id.clone(),
            step_id: self.step_id.clone(),
            delta: redacted_delta,
        });
    }
}

pub(super) struct LlmCallableCatalog {
    pub(super) tools: Vec<UnifiedToolInfo>,
    wf_tool_map: BTreeMap<String, ParsedWorkflow>,
}

pub(super) struct CallExitAbort {
    pub(super) status: RunStatus,
    pub(super) error: Option<String>,
}

pub(super) struct LlmToolCallOutcome {
    pub(super) call_id: String,
    pub(super) content: String,
    pub(super) trace_entry: Option<ToolCallTrace>,
    pub(super) wf_tokens: TokenUsage,
    pub(super) aborted: Option<CallExitAbort>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallOriginPolicy {
    ToolStep,
    WorkflowStep,
    LlmToolRound { round: usize, tc_idx: usize },
}

impl CallOriginPolicy {
    fn is_llm(self) -> bool {
        matches!(self, Self::LlmToolRound { .. })
    }

    fn approval_pos(self, attempt_prefix: &str) -> String {
        match self {
            Self::LlmToolRound { round, tc_idx } => {
                format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/approval")
            }
            Self::ToolStep | Self::WorkflowStep => format!("{attempt_prefix}/approval"),
        }
    }

    fn tool_pos(self, attempt_prefix: &str) -> String {
        match self {
            Self::LlmToolRound { round, tc_idx } => {
                format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/tool")
            }
            Self::ToolStep | Self::WorkflowStep => format!("{attempt_prefix}/tool"),
        }
    }

    fn subworkflow_pos(self, attempt_prefix: &str) -> String {
        match self {
            Self::LlmToolRound { round, tc_idx } => {
                format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/subworkflow")
            }
            Self::ToolStep | Self::WorkflowStep => format!("{attempt_prefix}/subworkflow"),
        }
    }

    fn format_tool_error_text(self, msg: String) -> String {
        if self.is_llm() && !msg.starts_with("ERROR") {
            format!("ERROR: {msg}")
        } else {
            msg
        }
    }
}

/// Explicit per-`Run` capability bundle replacing the removed ambient task-local slots.
#[derive(Clone)]
pub(super) struct RunCallScope {
    journal: Arc<RunJournalSession>,
    source_session: RunSourceSession,
    evolution_ctx: Arc<EvolutionRunContext>,
    sandbox_port: Option<Arc<dyn ToolSandboxPort>>,
    test_sandbox: Option<Arc<TestSandbox>>,
    eval_sandbox: Option<Arc<EvalSandbox>>,
    run_timezone: String,
    run_now: String,
    conversation: Option<ConversationContext>,
    lease_meta: RunLeaseMeta,
    supervisor: Option<Weak<RunSupervisor>>,
    llm_factory: Option<Arc<dyn LlmProviderFactory>>,
    ancestor_timers: Vec<Arc<PausableActiveTimer>>,
    deferred_trace_steps: Option<Arc<Mutex<Vec<StepExecutionRecord>>>>,
    reference_now_utc: Option<DateTime<Utc>>,
    test_mode: bool,
}

impl RunCallScope {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        journal: Arc<RunJournalSession>,
        source_session: RunSourceSession,
        evolution_ctx: Arc<EvolutionRunContext>,
        test_sandbox: Option<Arc<TestSandbox>>,
        eval_sandbox: Option<Arc<EvalSandbox>>,
        run_timezone: String,
        run_now: String,
        conversation: Option<ConversationContext>,
        lease_meta: RunLeaseMeta,
        supervisor: Option<Weak<RunSupervisor>>,
        llm_factory: Option<Arc<dyn LlmProviderFactory>>,
        ancestor_timers: Vec<Arc<PausableActiveTimer>>,
        deferred_trace_steps: Option<Arc<Mutex<Vec<StepExecutionRecord>>>>,
        reference_now_utc: Option<DateTime<Utc>>,
    ) -> Self {
        let sandbox_port: Option<Arc<dyn ToolSandboxPort>> = match (&test_sandbox, &eval_sandbox) {
            (Some(sb), _) => Some(Arc::new(TestSandboxPortAdapter(sb.clone()))),
            (None, Some(eb)) => Some(Arc::new(EvalSandboxPortAdapter(eb.clone()))),
            (None, None) => None,
        };
        let test_mode = test_sandbox.is_some();
        Self {
            journal,
            source_session,
            evolution_ctx,
            sandbox_port,
            test_sandbox,
            eval_sandbox,
            run_timezone,
            run_now,
            conversation,
            lease_meta,
            supervisor,
            llm_factory,
            ancestor_timers,
            deferred_trace_steps,
            reference_now_utc,
            test_mode,
        }
    }

    pub(super) fn reference_now_utc(&self) -> Option<DateTime<Utc>> {
        self.reference_now_utc
    }

    pub(super) fn source_session(&self) -> &RunSourceSession {
        &self.source_session
    }

    pub(super) fn journal(&self) -> &Arc<RunJournalSession> {
        &self.journal
    }

    pub(super) fn ancestor_timers(&self) -> &[Arc<PausableActiveTimer>] {
        &self.ancestor_timers
    }

    pub(super) fn deferred_trace_steps(&self) -> Option<&Arc<Mutex<Vec<StepExecutionRecord>>>> {
        self.deferred_trace_steps.as_ref()
    }

    pub(super) fn test_sandbox(&self) -> Option<&Arc<TestSandbox>> {
        self.test_sandbox.as_ref()
    }

    pub(super) fn eval_sandbox(&self) -> Option<&Arc<EvalSandbox>> {
        self.eval_sandbox.as_ref()
    }

    pub(super) fn discovery_policy(&self) -> DiscoveryPolicy {
        if self.test_sandbox.is_some() {
            DiscoveryPolicy::CachedOnly
        } else {
            DiscoveryPolicy::LazyConnect
        }
    }

    /// Forks a buffered source-recording child scope for concurrent branches (`foreach` / `parallel`).
    pub(super) fn fork_buffered_sources(&self) -> (Self, BufferedSourceCommit) {
        let (child_session, commit) = self.source_session.fork_buffered();
        let mut forked = self.clone();
        forked.source_session = child_session;
        (forked, commit)
    }

    /// Creates a step-attempt call exit scoped to one retry attempt of one `Action Step`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_attempt<'a>(
        &'a self,
        params: &'a ExecuteRunParams,
        step_def: &'a StepDefinition,
        pos_ctx: &'a StepPositionContext,
        attempt: u32,
        attempt_prefix: &'a str,
        step_timeout_ms: Option<u64>,
        step_timer: Option<&'a Arc<PausableActiveTimer>>,
        attempt_cancel: &'a Option<CancellationToken>,
    ) -> StepCallExit<'a> {
        StepCallExit {
            run_scope: self,
            params,
            step_def,
            pos_ctx,
            attempt,
            attempt_prefix,
            step_timeout_ms,
            step_timer,
            attempt_cancel,
        }
    }
}

/// Scoped call exit bound to one attempt of an `Action Step` (`Tool`, `Workflow`, or `LLM`).
pub(super) struct StepCallExit<'a> {
    run_scope: &'a RunCallScope,
    params: &'a ExecuteRunParams,
    step_def: &'a StepDefinition,
    pos_ctx: &'a StepPositionContext,
    attempt: u32,
    attempt_prefix: &'a str,
    step_timeout_ms: Option<u64>,
    step_timer: Option<&'a Arc<PausableActiveTimer>>,
    attempt_cancel: &'a Option<CancellationToken>,
}

impl<'a> StepCallExit<'a> {
    fn tool_run_meta(&self, run: &RunRecord) -> ToolRunMeta {
        ToolRunMeta {
            run_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            workspace_id: run.workspace_id.clone(),
            workflow_name: run.workflow_name.clone(),
            step_id: self.step_def.id.clone(),
            attempt: self.attempt,
            run_timezone: self.run_scope.run_timezone.clone(),
            run_now: self.run_scope.run_now.clone(),
            origin: Some(ToolRunOrigin {
                kind: run.origin.kind.clone(),
                trigger_id: run.origin.trigger_id.clone(),
            }),
            actor: Some(run.actor.clone()),
            conversation: self.run_scope.conversation.as_ref().map(|conv| {
                ToolConversationMeta {
                    last_turn_run_id: conv.last_turn().map(|t| t.run_id.clone()),
                    ts_value: conv.to_ts_value(),
                }
            }),
            test_mode: self.run_scope.test_mode,
        }
    }

    fn stream_sink(&self, run: &RunRecord) -> Arc<dyn ToolStreamSink> {
        Arc::new(RunEventStreamSink {
            events_tx: self.params.events_tx.clone(),
            trace_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            step_id: self.step_def.id.clone(),
        })
    }

    /// Executes a `Tool Step` attempt through the unified tool-exit core.
    pub(super) async fn execute_tool_step(
        &self,
        run: &RunRecord,
        scope: &TemplateScope<'_>,
        call_id: String,
    ) -> AttemptResult {
        let (tool_name, on_val, matched_case) = match resolve_tool_target(self.step_def, scope) {
            Ok(res) => res,
            Err(e) => {
                return AttemptResult {
                    outcome: AttemptOutcome::FatalFailure {
                        error: e,
                        input_summary: None,
                        output_text: String::new(),
                        output_json: None,
                        branch_decision: None,
                        reasoning_text: None,
                        child_meta: None,
                    },
                    tool_calls: Vec::new(),
                    citations: Vec::new(),
                    token_usage: TokenUsage::default(),
                };
            }
        };
        let branch_decision = match (on_val, matched_case) {
            (Some(ov), Some(mc)) => Some(BranchDecision {
                on_value: ov,
                matched_case: mc,
                target_step_id: tool_name.clone(),
            }),
            _ => None,
        };

        let rendered_args = match render_tool_args_with_scope(&self.step_def.args, scope) {
            Ok(args) => args,
            Err(e) => {
                return AttemptResult {
                    outcome: AttemptOutcome::FatalFailure {
                        error: e.to_string(),
                        input_summary: None,
                        output_text: String::new(),
                        output_json: None,
                        branch_decision,
                        reasoning_text: None,
                        child_meta: None,
                    },
                    tool_calls: Vec::new(),
                    citations: Vec::new(),
                    token_usage: TokenUsage::default(),
                };
            }
        };

        let summary = self
            .params
            .redactor
            .redact_str(&format!("{tool_name}({rendered_args})"));
        let res = Box::pin(self.execute_registered_tool_core(
            run,
            CallOriginPolicy::ToolStep,
            call_id,
            &tool_name,
            tool_name.clone(),
            rendered_args,
            None,
        ))
        .await;
        let tool_calls = res.trace_entry.into_iter().collect();

        let outcome = match res.status {
            RunStatus::Completed => AttemptOutcome::Completed {
                output_text: res.content,
                output_json: res.parsed_json,
                ctx_parsed: None,
                input_summary: Some(summary),
                branch_decision,
                reasoning_text: None,
                child_meta: None,
            },
            _ if res.is_recovery_fatal => AttemptOutcome::Aborted {
                status: RunStatus::Failed,
                error: res.error,
                input_summary: Some(summary),
                branch_decision,
                reasoning_text: None,
                child_meta: None,
                output_text: res.content,
                output_json: None,
            },
            RunStatus::Rejected | RunStatus::Cancelled => AttemptOutcome::Aborted {
                status: res.status,
                error: res.error,
                input_summary: Some(summary),
                branch_decision,
                reasoning_text: None,
                child_meta: None,
                output_text: res.content,
                output_json: None,
            },
            _ if res.is_validation_error
                || res.is_fatal_isolation
                || res.error.as_deref().is_some_and(|e| {
                    e.starts_with("sql_rejected:") || e.starts_with("adhoc_not_enabled:")
                }) =>
            {
                AttemptOutcome::FatalFailure {
                    error: res
                        .error
                        .unwrap_or_else(|| "Invalid tool arguments".to_string()),
                    input_summary: Some(summary),
                    output_text: res.content,
                    output_json: None,
                    branch_decision,
                    reasoning_text: None,
                    child_meta: None,
                }
            }
            _ => AttemptOutcome::RetryableFailure {
                error: res
                    .error
                    .unwrap_or_else(|| "Tool execution failed".to_string()),
                input_summary: Some(summary),
                output_text: res.content,
                output_json: None,
                branch_decision,
                reasoning_text: None,
                child_meta: None,
            },
        };

        AttemptResult {
            outcome,
            tool_calls,
            citations: Vec::new(),
            token_usage: TokenUsage::default(),
        }
    }

    /// Executes a `Workflow Step` (`Sub-workflow Call`) attempt through the unified sub-workflow core.
    pub(super) async fn execute_workflow_step(
        &self,
        run: &RunRecord,
        scope: &TemplateScope<'_>,
    ) -> AttemptResult {
        let step_res: Result<(RunRecord, Option<String>, Option<String>), String> = async {
            let (target_wf_name, on_val, matched_case) =
                resolve_sub_workflow_name(self.step_def, scope)?;
            let child_input =
                render_tool_args_with_scope(&self.step_def.args, scope).map_err(|e| e.to_string())?;
            let ws_path = Path::new(&self.params.workspace.path);
            let child_wf = load_workspace_workflow(ws_path, &target_wf_name)?;
            let child_conversation_key = match &self.step_def.conversation {
                None => None,
                Some(conv_cfg) => {
                    let rendered = render_string_with_scope(&conv_cfg.key, scope)
                        .map_err(|e| e.to_string())?;
                    let trimmed = rendered.trim().to_string();
                    if trimmed.is_empty() {
                        return Err(format!(
                            "conversation_key_empty: workflow step `{}` rendered empty conversation.key",
                            self.step_def.id
                        ));
                    }
                    if child_wf.conversation.is_none() {
                        return Err(format!(
                            "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                            child_wf.name
                        ));
                    }
                    Some(trimmed)
                }
            };
            let (child_conv_key_rec, child_conv_owner_rec) = match &child_conversation_key {
                Some(k) => (Some(k.clone()), Some(child_wf.name.clone())),
                None => (
                    run.conversation_key.clone(),
                    run.conversation_owner.clone(),
                ),
            };
            let child_actor = match &self.step_def.actor {
                None => run.actor.clone(),
                Some(actor_map) => {
                    let rendered_id = render_string_with_scope(&actor_map.id, scope)
                        .map_err(|e| e.to_string())?;
                    let trimmed_id = rendered_id.trim().to_string();
                    if trimmed_id.is_empty() {
                        return Err(format!(
                            "invalid_actor_mapping: workflow step `{}` actor.id rendered empty",
                            self.step_def.id
                        ));
                    }
                    let display_name = match &actor_map.display_name {
                        None => None,
                        Some(dn_tpl) => {
                            let r = render_string_with_scope(dn_tpl, scope)
                                .map_err(|e| e.to_string())?;
                            let t = r.trim().to_string();
                            (!t.is_empty()).then_some(t)
                        }
                    };
                    Actor {
                        kind: crate::config::actors::ActorKind::User,
                        id: trimmed_id,
                        display_name,
                        groups: Vec::new(),
                    }
                }
            };
            let source_label = format!("subworkflow:{}", run.workflow_name);
            let child_run = Box::pin(self.execute_subworkflow_core(
                run,
                CallOriginPolicy::WorkflowStep,
                &target_wf_name,
                child_wf,
                child_input,
                child_actor,
                child_conversation_key,
                child_conv_key_rec,
                child_conv_owner_rec,
                source_label,
            ))
            .await?;
            Ok((child_run, on_val, matched_case))
        }
        .await;

        match step_res {
            Err(e) if is_recovery_fatal_error(&e) => AttemptResult {
                outcome: AttemptOutcome::Aborted {
                    status: RunStatus::Failed,
                    error: Some(e),
                    input_summary: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                    output_text: String::new(),
                    output_json: None,
                },
                tool_calls: Vec::new(),
                citations: Vec::new(),
                token_usage: TokenUsage::default(),
            },
            Err(e) => AttemptResult {
                outcome: AttemptOutcome::FatalFailure {
                    error: e,
                    input_summary: None,
                    output_text: String::new(),
                    output_json: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                },
                tool_calls: Vec::new(),
                citations: Vec::new(),
                token_usage: TokenUsage::default(),
            },
            Ok((child_run, on_val, matched_case)) => {
                let summary = match (&on_val, &matched_case) {
                    (Some(ov), Some(mc)) => {
                        format!("on={ov} ({mc}) -> workflow `{}`", child_run.workflow_name)
                    }
                    _ => format!("workflow `{}`", child_run.workflow_name),
                };
                let branch_decision = match (on_val, matched_case) {
                    (Some(ov), Some(mc)) => Some(BranchDecision {
                        on_value: ov,
                        matched_case: mc,
                        target_step_id: child_run.workflow_name.clone(),
                    }),
                    _ => None,
                };
                let cm = Some((child_run.workflow_name.clone(), child_run.trace_id.clone()));
                let child_out = child_run.final_output.clone().unwrap_or_default();
                let parsed_inner = serde_json::from_str::<Value>(&child_out).ok();

                let outcome = match child_run.status {
                    RunStatus::Completed => AttemptOutcome::Completed {
                        output_text: child_out,
                        output_json: parsed_inner.clone(),
                        ctx_parsed: parsed_inner,
                        input_summary: Some(summary),
                        branch_decision,
                        reasoning_text: None,
                        child_meta: cm,
                    },
                    RunStatus::Rejected | RunStatus::Cancelled => AttemptOutcome::Aborted {
                        status: child_run.status,
                        error: child_run.error.or_else(|| {
                            Some(format!(
                                "Sub-workflow `{}` finished with status `{}`",
                                child_run.workflow_name,
                                child_run.status.as_str()
                            ))
                        }),
                        input_summary: Some(summary),
                        branch_decision,
                        reasoning_text: None,
                        child_meta: cm,
                        output_text: child_out,
                        output_json: parsed_inner,
                    },
                    _ if child_run
                        .error
                        .as_deref()
                        .is_some_and(is_recovery_fatal_error) =>
                    {
                        AttemptOutcome::Aborted {
                            status: RunStatus::Failed,
                            error: child_run.error,
                            input_summary: Some(summary),
                            branch_decision,
                            reasoning_text: None,
                            child_meta: cm,
                            output_text: child_out,
                            output_json: parsed_inner,
                        }
                    }
                    _ if child_run.error.as_deref().is_some_and(|e| {
                        is_test_isolation_error(e) || e.starts_with("actor_not_allowed:")
                    }) =>
                    {
                        AttemptOutcome::FatalFailure {
                            error: child_run.error.unwrap_or_default(),
                            input_summary: Some(summary),
                            output_text: child_out,
                            output_json: parsed_inner,
                            branch_decision,
                            reasoning_text: None,
                            child_meta: cm,
                        }
                    }
                    _ => AttemptOutcome::RetryableFailure {
                        error: child_run.error.unwrap_or_else(|| {
                            format!(
                                "Sub-workflow `{}` finished with status `{}`",
                                child_run.workflow_name,
                                child_run.status.as_str()
                            )
                        }),
                        input_summary: Some(summary),
                        output_text: child_out,
                        output_json: parsed_inner,
                        branch_decision,
                        reasoning_text: None,
                        child_meta: cm,
                    },
                };

                AttemptResult {
                    outcome,
                    tool_calls: Vec::new(),
                    citations: Vec::new(),
                    token_usage: TokenUsage::default(),
                }
            }
        }
    }

    /// Resolves allowed registered tools and callable `wf.*` sub-workflows for an `LLM Step`.
    pub(super) async fn prepare_llm_callables(&self) -> Result<LlmCallableCatalog, String> {
        self.params
            .registry
            .check_step_tools_visibility(self.step_def, self.params.workflow.is_builtin)?;

        let mut allowed_tools: Vec<UnifiedToolInfo> = if self.step_def.tools.is_empty() {
            Vec::new()
        } else {
            self.params
                .registry
                .ensure_mcp_servers_for_patterns(
                    &self.step_def.tools,
                    self.run_scope.discovery_policy(),
                    &self.params.resolver,
                    &self.params.redactor,
                )
                .await;
            self.params
                .registry
                .list_tools_for_workflow(self.params.workflow.is_builtin)
                .await
                .into_iter()
                .filter(|info| is_allowed_tool(&self.step_def.tools, &info.name))
                .collect()
        };

        let mut wf_tool_map: BTreeMap<String, ParsedWorkflow> = BTreeMap::new();
        if !self.step_def.workflows.is_empty() {
            let ws_path = Path::new(&self.params.workspace.path);
            for wf_ref in &self.step_def.workflows {
                let wf_name = wf_ref.trim();
                if wf_name.is_empty() || wf_tool_map.contains_key(wf_name) {
                    continue;
                }
                let callee_wf = load_workspace_workflow(ws_path, wf_name)?;
                let has_desc = callee_wf
                    .description
                    .as_deref()
                    .is_some_and(|d| !d.trim().is_empty());
                if !has_desc
                    || callee_wf.input_schema.is_none()
                    || callee_wf.output_schema.is_none()
                {
                    return Err(format!(
                        "Workflow `{wf_name}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
                        self.step_def.id
                    ));
                }
                allowed_tools.push(UnifiedToolInfo {
                    name: format!("wf.{wf_name}"),
                    display_name: None,
                    source: UnifiedToolSource::Workflow {
                        workflow: wf_name.to_string(),
                    },
                    description: callee_wf.description.clone().unwrap_or_default(),
                    parameters: callee_wf
                        .input_schema
                        .clone()
                        .unwrap_or_else(|| serde_json::json!({"type": "object"})),
                    output_schema: callee_wf.output_schema.clone(),
                    require_approval: false,
                    side_effect: false,
                    approval_timeout_ms: None,
                    timeout_ms: 60_000,
                    max_output_chars: 32_000,
                });
                wf_tool_map.insert(wf_name.to_string(), callee_wf);
            }
        }

        Ok(LlmCallableCatalog {
            tools: allowed_tools,
            wf_tool_map,
        })
    }

    /// Creates a round-scoped handle binding authorized `x-secret` keys and the LLM round index.
    pub(super) fn llm_round<'r>(
        &'r self,
        catalog: &'r LlmCallableCatalog,
        round: usize,
    ) -> LlmRoundCallExit<'r> {
        let authorized_secret_keys =
            collect_authorized_secret_keys(&self.params.workflow, &self.params.input);
        LlmRoundCallExit {
            step_exit: self,
            catalog,
            round,
            authorized_secret_keys,
        }
    }
}

/// Scoped call exit for one tool-calling round inside an `LLM Step`.
pub(super) struct LlmRoundCallExit<'a> {
    step_exit: &'a StepCallExit<'a>,
    catalog: &'a LlmCallableCatalog,
    round: usize,
    authorized_secret_keys: std::collections::BTreeSet<String>,
}

impl<'a> LlmRoundCallExit<'a> {
    /// Executes one model-emitted tool call (registered tool or `wf.*` sub-workflow).
    pub(super) async fn invoke_tool_call(
        &self,
        run: &RunRecord,
        tc_idx: usize,
        tc: ToolCallRequest,
    ) -> LlmToolCallOutcome {
        let t0 = Instant::now();
        let params = self.step_exit.params;
        let step_def = self.step_exit.step_def;

        if let Err(msg) = params
            .registry
            .check_tool_visibility_for_workflow(&tc.function.name, params.workflow.is_builtin)
        {
            return LlmToolCallOutcome {
                call_id: tc.id.clone(),
                content: msg.clone(),
                trace_entry: Some(ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: Value::String(tc.function.arguments),
                    original_args: None,
                    edited: false,
                    output_summary: msg.clone(),
                    status: "error".to_string(),
                    latency_ms: 0,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                }),
                wf_tokens: TokenUsage::default(),
                aborted: Some(CallExitAbort {
                    status: RunStatus::Failed,
                    error: Some(msg),
                }),
            };
        }

        let matched_wf_name = tc
            .function
            .name
            .strip_prefix("wf.")
            .or_else(|| tc.function.name.strip_prefix("wf__"))
            .map(str::to_string)
            .filter(|n| self.catalog.wf_tool_map.contains_key(n));

        if matched_wf_name.is_none() && !is_allowed_tool(&step_def.tools, &tc.function.name) {
            let msg = format!(
                "ERROR: tool `{}` is not permitted on step `{}`",
                tc.function.name, step_def.id
            );
            return LlmToolCallOutcome {
                call_id: tc.id.clone(),
                content: msg.clone(),
                trace_entry: Some(ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: Value::String(tc.function.arguments),
                    original_args: None,
                    edited: false,
                    output_summary: msg,
                    status: "error".to_string(),
                    latency_ms: 0,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                }),
                wf_tokens: TokenUsage::default(),
                aborted: None,
            };
        }

        let parsed_args: Value = match serde_json::from_str(&tc.function.arguments) {
            Ok(v) => v,
            Err(err) => {
                let msg = format!("ERROR (malformed JSON arguments): {err}");
                return LlmToolCallOutcome {
                    call_id: tc.id.clone(),
                    content: msg.clone(),
                    trace_entry: Some(ToolCallTrace {
                        call_id: tc.id,
                        tool_name: tc.function.name,
                        arguments: Value::String(tc.function.arguments),
                        original_args: None,
                        edited: false,
                        output_summary: msg,
                        status: "error".to_string(),
                        latency_ms: 0,
                        require_approval: false,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    }),
                    wf_tokens: TokenUsage::default(),
                    aborted: None,
                };
            }
        };

        let origin = CallOriginPolicy::LlmToolRound {
            round: self.round,
            tc_idx,
        };
        if let Some(callee_name) = matched_wf_name {
            return Box::pin(self.invoke_llm_subworkflow(
                run,
                origin,
                tc,
                parsed_args,
                callee_name,
                t0,
            ))
            .await;
        }

        let trace_tool_name = tc.function.name.clone();
        let res = Box::pin(self.step_exit.execute_registered_tool_core(
            run,
            origin,
            tc.id,
            &trace_tool_name.clone(),
            trace_tool_name,
            parsed_args,
            Some(&self.authorized_secret_keys),
        ))
        .await;
        LlmToolCallOutcome {
            call_id: res.call_id,
            content: res.content,
            trace_entry: res.trace_entry,
            wf_tokens: TokenUsage::default(),
            aborted: res.aborted,
        }
    }

    async fn invoke_llm_subworkflow(
        &self,
        run: &RunRecord,
        origin: CallOriginPolicy,
        tc: ToolCallRequest,
        parsed_args: Value,
        callee_name: String,
        t0: Instant,
    ) -> LlmToolCallOutcome {
        let params = self.step_exit.params;
        let step_id = &self.step_exit.step_def.id;
        let canonical_name = format!("wf.{callee_name}");
        if params.depth >= params.workflow.max_depth {
            let msg = format!(
                "ERROR: Exceeded max_depth ({}) calling sub-workflow `{callee_name}` from `{step_id}`",
                params.workflow.max_depth
            );
            return LlmToolCallOutcome {
                call_id: tc.id.clone(),
                content: msg.clone(),
                trace_entry: Some(ToolCallTrace {
                    call_id: tc.id,
                    tool_name: canonical_name,
                    arguments: params.redactor.redact_json(&parsed_args),
                    original_args: None,
                    edited: false,
                    output_summary: msg,
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                }),
                wf_tokens: TokenUsage::default(),
                aborted: None,
            };
        }

        let callee_wf = self
            .catalog
            .wf_tool_map
            .get(&callee_name)
            .cloned()
            .expect("checked");
        let source_label = format!("workflow_tool:{callee_name}");
        let child_res = Box::pin(self.step_exit.execute_subworkflow_core(
            run,
            origin,
            &callee_name,
            callee_wf,
            parsed_args.clone(),
            run.actor.clone(),
            None,
            None,
            None,
            source_label,
        ))
        .await;

        match child_res {
            Err(err) if is_recovery_fatal_error(&err) => LlmToolCallOutcome {
                call_id: tc.id.clone(),
                content: err.clone(),
                trace_entry: Some(ToolCallTrace {
                    call_id: tc.id,
                    tool_name: canonical_name,
                    arguments: params.redactor.redact_json(&parsed_args),
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err, 500),
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                }),
                wf_tokens: TokenUsage::default(),
                aborted: Some(CallExitAbort {
                    status: RunStatus::Failed,
                    error: Some(err),
                }),
            },
            Err(err) => {
                let msg = format!("ERROR: {err}");
                LlmToolCallOutcome {
                    call_id: tc.id.clone(),
                    content: msg.clone(),
                    trace_entry: Some(ToolCallTrace {
                        call_id: tc.id,
                        tool_name: canonical_name,
                        arguments: params.redactor.redact_json(&parsed_args),
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&msg, 500),
                        status: "error".to_string(),
                        latency_ms: t0.elapsed().as_millis() as u64,
                        require_approval: false,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    }),
                    wf_tokens: TokenUsage::default(),
                    aborted: None,
                }
            }
            Ok(child_run) => {
                let wf_tokens = child_run.total_tokens.clone();
                let cid = child_run.trace_id.clone();
                match child_run.status {
                    RunStatus::Completed => {
                        let text = params
                            .redactor
                            .redact_str(child_run.final_output.as_deref().unwrap_or_default());
                        LlmToolCallOutcome {
                            call_id: tc.id.clone(),
                            content: text.clone(),
                            trace_entry: Some(ToolCallTrace {
                                call_id: tc.id,
                                tool_name: canonical_name,
                                arguments: params.redactor.redact_json(&parsed_args),
                                original_args: None,
                                edited: false,
                                output_summary: truncate_chars(&text, 500),
                                status: "ok".to_string(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                require_approval: false,
                                child_trace_id: Some(cid),
                                sources: Vec::new(),
                                ..Default::default()
                            }),
                            wf_tokens,
                            aborted: None,
                        }
                    }
                    RunStatus::Rejected | RunStatus::Cancelled => {
                        let err_msg = child_run.error.clone();
                        let content = format!(
                            "ABORTED: {}",
                            err_msg.as_deref().unwrap_or(child_run.status.as_str())
                        );
                        LlmToolCallOutcome {
                            call_id: tc.id.clone(),
                            content: content.clone(),
                            trace_entry: Some(ToolCallTrace {
                                call_id: tc.id,
                                tool_name: canonical_name,
                                arguments: params.redactor.redact_json(&parsed_args),
                                original_args: None,
                                edited: false,
                                output_summary: truncate_chars(&content, 500),
                                status: child_run.status.as_str().to_string(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                require_approval: false,
                                child_trace_id: Some(cid),
                                sources: Vec::new(),
                                ..Default::default()
                            }),
                            wf_tokens,
                            aborted: Some(CallExitAbort {
                                status: child_run.status,
                                error: err_msg,
                            }),
                        }
                    }
                    _ => {
                        let err_txt = child_run.error.as_deref().unwrap_or("Sub-workflow failed");
                        let msg = format!("ERROR: {err_txt}");
                        let fatal_abort = (is_test_isolation_error(err_txt)
                            || is_recovery_fatal_error(err_txt))
                        .then(|| CallExitAbort {
                            status: RunStatus::Failed,
                            error: Some(err_txt.to_string()),
                        });
                        LlmToolCallOutcome {
                            call_id: tc.id.clone(),
                            content: msg.clone(),
                            trace_entry: Some(ToolCallTrace {
                                call_id: tc.id,
                                tool_name: canonical_name,
                                arguments: params.redactor.redact_json(&parsed_args),
                                original_args: None,
                                edited: false,
                                output_summary: truncate_chars(&msg, 500),
                                status: "error".to_string(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                require_approval: false,
                                child_trace_id: Some(cid),
                                sources: Vec::new(),
                                ..Default::default()
                            }),
                            wf_tokens,
                            aborted: fatal_abort,
                        }
                    }
                }
            }
        }
    }
}

struct RegisteredToolCoreResult {
    call_id: String,
    status: RunStatus,
    content: String,
    parsed_json: Option<Value>,
    error: Option<String>,
    trace_entry: Option<ToolCallTrace>,
    is_validation_error: bool,
    is_fatal_isolation: bool,
    is_recovery_fatal: bool,
    aborted: Option<CallExitAbort>,
}

enum ApprovalGateOutcome {
    Decided {
        decision: ApprovalDecision,
        preceded_by_live_wait: bool,
    },
    Cancelled,
    Diverged(String),
}

impl<'a> StepCallExit<'a> {
    async fn await_approval_gate(
        &self,
        run: &RunRecord,
        approval_pos: &str,
        tool_name: &str,
        orig_redacted: &Value,
        tool_info: Option<&UnifiedToolInfo>,
    ) -> ApprovalGateOutcome {
        let params = self.params;
        let journal = self.run_scope.journal();
        let ancestors = self.run_scope.ancestor_timers().to_vec();
        match journal.lookup_approval(self.pos_ctx, approval_pos, tool_name, orig_redacted) {
            ApprovalLookupOutcome::Completed(payload) => ApprovalGateOutcome::Decided {
                decision: payload.decision,
                preceded_by_live_wait: false,
            },
            ApprovalLookupOutcome::Diverged {
                error,
                stale_approval,
            } => {
                if let Some(apr) = stale_approval {
                    params
                        .approval_broker
                        .expire_diverged_approval(apr, &error)
                        .await;
                }
                ApprovalGateOutcome::Diverged(error)
            }
            ApprovalLookupOutcome::RearmPending(existing) => {
                let aid = existing.approval_id.clone();
                journal
                    .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, false)
                    .await;
                journal.persist_active_exec_ms().await;
                let _pause_guard = ActiveTimerPauseGuard::new(
                    Some(journal.workflow_timer.clone()),
                    self.step_timer.cloned(),
                    ancestors,
                );
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
                    .await;
                let mut timed_out_or_cancelled = false;
                let d_opt = tokio::select! {
                    biased;
                    _ = wait_cancelled(self.attempt_cancel) => {
                        timed_out_or_cancelled = true;
                        None
                    }
                    d = params.approval_broker.rearm_approval(
                        existing,
                        tool_info.map(|t| t.parameters.clone()),
                    ) => Some(d),
                };
                if timed_out_or_cancelled {
                    params.approval_broker.cancel_approval_id(&aid).await;
                }
                drop(_pause_guard);
                journal.workflow_timer.end_replay_pause();
                if let Some(st) = self.step_timer {
                    st.end_replay_pause();
                }
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                match d_opt {
                    Some(dec) if dec.decided_by != "system:cancelled" => {
                        let payload = JournalApprovalPayload {
                            approval_id: aid,
                            decision: dec.clone(),
                        };
                        journal
                            .upsert_completed(
                                approval_pos,
                                "approval",
                                Some(tool_name),
                                None,
                                &payload,
                                0,
                            )
                            .await;
                        ApprovalGateOutcome::Decided {
                            decision: dec,
                            preceded_by_live_wait: true,
                        }
                    }
                    _ => ApprovalGateOutcome::Cancelled,
                }
            }
            ApprovalLookupOutcome::RequestLive => {
                journal
                    .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, false)
                    .await;
                journal.persist_active_exec_ms().await;
                let _pause_guard = ActiveTimerPauseGuard::new(
                    Some(journal.workflow_timer.clone()),
                    self.step_timer.cloned(),
                    ancestors,
                );
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
                    .await;
                let effective_approval_timeout = tool_info
                    .and_then(|t| t.approval_timeout_ms)
                    .unwrap_or(params.approval_timeout_ms);
                let mut timed_out_or_cancelled = false;
                let res_opt = tokio::select! {
                    biased;
                    _ = wait_cancelled(self.attempt_cancel) => {
                        timed_out_or_cancelled = true;
                        None
                    }
                    d = params.approval_broker.request_approval_with_position(
                        &run.trace_id,
                        &run.session_id,
                        &run.workspace_id,
                        &run.workflow_name,
                        &self.step_def.id,
                        tool_name,
                        orig_redacted.clone(),
                        tool_info.map(|t| t.parameters.clone()),
                        Some(approval_pos),
                        effective_approval_timeout,
                    ) => Some(d),
                };
                if timed_out_or_cancelled {
                    params
                        .approval_broker
                        .cancel_for_trace_position(&run.trace_id, approval_pos)
                        .await;
                }
                drop(_pause_guard);
                journal.workflow_timer.end_replay_pause();
                if let Some(st) = self.step_timer {
                    st.end_replay_pause();
                }
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                match res_opt {
                    Some((aid, dec)) if dec.decided_by != "system:cancelled" => {
                        let payload = JournalApprovalPayload {
                            approval_id: aid,
                            decision: dec.clone(),
                        };
                        journal
                            .upsert_completed(
                                approval_pos,
                                "approval",
                                Some(tool_name),
                                None,
                                &payload,
                                0,
                            )
                            .await;
                        ApprovalGateOutcome::Decided {
                            decision: dec,
                            preceded_by_live_wait: true,
                        }
                    }
                    _ => ApprovalGateOutcome::Cancelled,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_registered_tool_core(
        &self,
        run: &RunRecord,
        origin: CallOriginPolicy,
        call_id: String,
        tool_name: &str,
        trace_tool_name: String,
        rendered_args: Value,
        allowed_secret_keys: Option<&std::collections::BTreeSet<String>>,
    ) -> RegisteredToolCoreResult {
        let params = self.params;
        let journal = self.run_scope.journal();
        let t_start = Instant::now();

        let tool_info = match params
            .registry
            .get_tool_info_for_workflow_or_connect(
                tool_name,
                params.workflow.is_builtin,
                self.run_scope.discovery_policy(),
                &params.resolver,
                &params.redactor,
            )
            .await
        {
            Ok(info) => info,
            Err(err_msg) => {
                let orig_redacted = params.redactor.redact_json(&rendered_args);
                return RegisteredToolCoreResult {
                    call_id: call_id.clone(),
                    status: RunStatus::Failed,
                    content: if origin.is_llm() {
                        err_msg.clone()
                    } else {
                        String::new()
                    },
                    parsed_json: None,
                    error: Some(err_msg.clone()),
                    trace_entry: Some(ToolCallTrace {
                        call_id,
                        tool_name: trace_tool_name,
                        arguments: orig_redacted,
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&err_msg, 500),
                        status: "error".to_string(),
                        latency_ms: 0,
                        require_approval: false,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    }),
                    is_validation_error: true,
                    is_fatal_isolation: true,
                    is_recovery_fatal: false,
                    aborted: Some(CallExitAbort {
                        status: RunStatus::Failed,
                        error: Some(err_msg),
                    }),
                };
            }
        };

        let mut effective_args = rendered_args;
        let requires_approval = params
            .registry
            .tool_requires_approval(tool_name, &effective_args)
            .await;
        let mut orig_args: Option<Value> = None;
        let orig_redacted_ver = params.redactor.version();
        let orig_redacted = params.redactor.redact_json(&effective_args);

        if let Some(sb) = self.run_scope.test_sandbox() {
            if let Some(mock_outcome) = sb.next_tool_mock(tool_name) {
                if requires_approval {
                    sb.record_approval(tool_name);
                }
                let t_ms = t_start.elapsed().as_millis() as u64;
                let (mut ok, mut content) = match mock_outcome {
                    TestMockOutcome::Error(err) => (false, origin.format_tool_error_text(err)),
                    TestMockOutcome::Output(val) => {
                        let raw = match &val {
                            Value::String(s) => s.clone(),
                            other => serde_json::to_string(other).unwrap_or_default(),
                        };
                        (true, params.redactor.redact_str(&raw))
                    }
                };
                let mut parsed_json = if ok {
                    serde_json::from_str::<Value>(&content).ok()
                } else {
                    None
                };
                if ok
                    && let Some(out_schema) =
                        should_validate_tool_output_schema(tool_info.as_ref(), &effective_args)
                {
                    match validate_tool_output_against_schema(tool_name, out_schema, &content) {
                        Ok(val) => {
                            parsed_json = Some(val);
                        }
                        Err(violation) => {
                            ok = false;
                            parsed_json = None;
                            content = origin.format_tool_error_text(violation);
                        }
                    }
                }
                let retrieval_empty =
                    classify_retrieval_empty(tool_name, tool_info.as_ref(), ok, &content);
                if ok {
                    record_eval_sql_rows_if_eval(
                        self.run_scope.eval_sandbox(),
                        tool_info.as_ref(),
                        &content,
                    );
                }
                return RegisteredToolCoreResult {
                    call_id: call_id.clone(),
                    status: if ok {
                        RunStatus::Completed
                    } else {
                        RunStatus::Failed
                    },
                    error: (!ok).then(|| content.clone()),
                    trace_entry: Some(ToolCallTrace {
                        call_id,
                        tool_name: trace_tool_name,
                        arguments: orig_redacted,
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&content, 500),
                        status: if ok { "ok" } else { "error" }.to_string(),
                        latency_ms: t_ms,
                        require_approval: requires_approval,
                        child_trace_id: None,
                        sources: Vec::new(),
                        retrieval_empty,
                        ..Default::default()
                    }),
                    content,
                    parsed_json,
                    is_validation_error: false,
                    is_fatal_isolation: false,
                    is_recovery_fatal: false,
                    aborted: None,
                };
            }

            if params
                .registry
                .is_side_effect_tool_call(tool_name, &effective_args)
                .await
            {
                let err_msg = format!(
                    "unmocked_side_effect_tool: side-effecting tool `{tool_name}` is not mocked in case `{}`",
                    sb.case_name
                );
                return RegisteredToolCoreResult {
                    call_id: call_id.clone(),
                    status: RunStatus::Failed,
                    content: if origin.is_llm() {
                        err_msg.clone()
                    } else {
                        String::new()
                    },
                    parsed_json: None,
                    error: Some(err_msg.clone()),
                    trace_entry: Some(ToolCallTrace {
                        call_id,
                        tool_name: trace_tool_name,
                        arguments: orig_redacted,
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&err_msg, 500),
                        status: "error".to_string(),
                        latency_ms: t_start.elapsed().as_millis() as u64,
                        require_approval: requires_approval,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    }),
                    is_validation_error: false,
                    is_fatal_isolation: true,
                    is_recovery_fatal: false,
                    aborted: Some(CallExitAbort {
                        status: RunStatus::Failed,
                        error: Some(err_msg),
                    }),
                };
            }

            if !sb.is_tool_allowed_real(tool_name) {
                let err_msg = format!(
                    "unmocked_tool: tool {tool_name} is not mocked in case {} (add mocks.tools.{tool_name} or allow_real: [{tool_name}])",
                    sb.case_name
                );
                return RegisteredToolCoreResult {
                    call_id: call_id.clone(),
                    status: RunStatus::Failed,
                    content: if origin.is_llm() {
                        err_msg.clone()
                    } else {
                        String::new()
                    },
                    parsed_json: None,
                    error: Some(err_msg.clone()),
                    trace_entry: Some(ToolCallTrace {
                        call_id,
                        tool_name: trace_tool_name,
                        arguments: orig_redacted,
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&err_msg, 500),
                        status: "error".to_string(),
                        latency_ms: t_start.elapsed().as_millis() as u64,
                        require_approval: false,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    }),
                    is_validation_error: false,
                    is_fatal_isolation: true,
                    is_recovery_fatal: false,
                    aborted: Some(CallExitAbort {
                        status: RunStatus::Failed,
                        error: Some(err_msg),
                    }),
                };
            }
        }

        if let Some(blocked_content) = intercept_eval_tool(
            self.run_scope.eval_sandbox(),
            &params.registry,
            tool_name,
            &effective_args,
            &params.redactor,
        )
        .await
        {
            let parsed_json = serde_json::from_str::<Value>(&blocked_content).ok();
            return RegisteredToolCoreResult {
                call_id: call_id.clone(),
                status: RunStatus::Completed,
                error: None,
                trace_entry: Some(ToolCallTrace {
                    call_id,
                    tool_name: trace_tool_name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&blocked_content, 500),
                    status: "ok".to_string(),
                    latency_ms: t_start.elapsed().as_millis() as u64,
                    require_approval: requires_approval,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                }),
                content: blocked_content,
                parsed_json,
                is_validation_error: false,
                is_fatal_isolation: false,
                is_recovery_fatal: false,
                aborted: None,
            };
        }

        let mut preceded_by_live_wait = false;
        if requires_approval {
            let approval_pos = origin.approval_pos(self.attempt_prefix);
            match self
                .await_approval_gate(
                    run,
                    &approval_pos,
                    tool_name,
                    &orig_redacted,
                    tool_info.as_ref(),
                )
                .await
            {
                ApprovalGateOutcome::Cancelled => {
                    if is_cancelled(&params.cancel_token) {
                        params.approval_broker.cancel_for_trace(&run.trace_id).await;
                    }
                    let cancel_msg = "Cancelled by user".to_string();
                    return RegisteredToolCoreResult {
                        call_id,
                        status: RunStatus::Cancelled,
                        content: String::new(),
                        parsed_json: None,
                        error: Some(cancel_msg.clone()),
                        trace_entry: None,
                        is_validation_error: false,
                        is_fatal_isolation: false,
                        is_recovery_fatal: false,
                        aborted: Some(CallExitAbort {
                            status: RunStatus::Cancelled,
                            error: Some(cancel_msg),
                        }),
                    };
                }
                ApprovalGateOutcome::Diverged(error) => {
                    return self.recovery_fatal_tool_result(
                        origin,
                        call_id,
                        trace_tool_name,
                        orig_redacted,
                        requires_approval,
                        t_start,
                        error,
                    );
                }
                ApprovalGateOutcome::Decided {
                    decision,
                    preceded_by_live_wait: live_wait,
                } => {
                    preceded_by_live_wait = live_wait;
                    if !decision.approved {
                        if origin.is_llm() {
                            let reason = decision
                                .reason
                                .unwrap_or_else(|| "Denied by user".to_string());
                            let msg = format!("APPROVAL_DENIED: {reason}");
                            let expired_abort = (decision.decided_by == "system:timeout")
                                .then(|| CallExitAbort {
                                    status: RunStatus::Rejected,
                                    error: Some(format!("Approval expired: {reason}")),
                                });
                            return RegisteredToolCoreResult {
                                call_id: call_id.clone(),
                                status: RunStatus::Rejected,
                                content: msg.clone(),
                                parsed_json: None,
                                error: Some(msg.clone()),
                                trace_entry: Some(ToolCallTrace {
                                    call_id,
                                    tool_name: trace_tool_name,
                                    arguments: orig_redacted,
                                    original_args: None,
                                    edited: false,
                                    output_summary: msg,
                                    status: "rejected".to_string(),
                                    latency_ms: t_start.elapsed().as_millis() as u64,
                                    require_approval: true,
                                    child_trace_id: None,
                                    sources: Vec::new(),
                                    ..Default::default()
                                }),
                                is_validation_error: false,
                                is_fatal_isolation: false,
                                is_recovery_fatal: false,
                                aborted: expired_abort,
                            };
                        } else {
                            let reason = decision
                                .reason
                                .unwrap_or_else(|| "Rejected by reviewer".to_string());
                            let err_msg = format!("Approval rejected: {reason}");
                            return RegisteredToolCoreResult {
                                call_id: call_id.clone(),
                                status: RunStatus::Rejected,
                                content: String::new(),
                                parsed_json: None,
                                error: Some(err_msg.clone()),
                                trace_entry: Some(ToolCallTrace {
                                    call_id,
                                    tool_name: trace_tool_name,
                                    arguments: orig_redacted,
                                    original_args: None,
                                    edited: false,
                                    output_summary: format!("APPROVAL_DENIED: {reason}"),
                                    status: "rejected".to_string(),
                                    latency_ms: t_start.elapsed().as_millis() as u64,
                                    require_approval: true,
                                    child_trace_id: None,
                                    sources: Vec::new(),
                                    ..Default::default()
                                }),
                                is_validation_error: false,
                                is_fatal_isolation: false,
                                is_recovery_fatal: false,
                                aborted: Some(CallExitAbort {
                                    status: RunStatus::Rejected,
                                    error: Some(err_msg),
                                }),
                            };
                        }
                    }
                    if let Some(edited_args) = decision.edited_args {
                        orig_args = Some(std::mem::replace(&mut effective_args, edited_args));
                    }
                }
            }
        }

        let tool_pos = origin.tool_pos(self.attempt_prefix);
        let t0 = Instant::now();
        let outcome_opt: Option<(ToolDetailedResult, bool)> = match journal.lookup_call(
            self.pos_ctx,
            &tool_pos,
            "tool_call",
            Some(tool_name),
            preceded_by_live_wait,
        ) {
            JournalLookupOutcome::Completed(entry) => {
                match entry
                    .payload_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<JournalToolCallPayload>(s).ok())
                {
                    Some(payload) => {
                        self.run_scope
                            .source_session()
                            .replay_recorded_sources(&payload.sources);
                        Some((
                            ToolDetailedResult {
                                outcome: payload.outcome,
                                sources: payload.sources,
                                logs: Vec::new(),
                                connection_calls: Vec::new(),
                                duration_ms: payload.duration_ms,
                                sql_trace: payload.sql_trace,
                            },
                            true,
                        ))
                    }
                    None => {
                        let err = format!(
                            "replay_diverged: Workflow diverged at {} ({tool_pos}): corrupt tool_call journal payload",
                            self.step_def.id
                        );
                        return self.recovery_fatal_tool_result(
                            origin,
                            call_id,
                            trace_tool_name,
                            orig_redacted,
                            requires_approval,
                            t_start,
                            err,
                        );
                    }
                }
            }
            JournalLookupOutcome::Fatal(err) => {
                return self.recovery_fatal_tool_result(
                    origin,
                    call_id,
                    trace_tool_name,
                    orig_redacted,
                    requires_approval,
                    t_start,
                    err,
                );
            }
            JournalLookupOutcome::InFlightStarted(entry)
                if entry
                    .child_trace_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("tsk_")) =>
            {
                let recorded_task_id = entry.child_trace_id.clone().unwrap_or_default();
                journal
                    .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, true)
                    .await;
                if let Some(st) = self.step_timer {
                    st.end_replay_pause();
                }
                let call_ctx = ToolCallContext {
                    is_builtin_workflow: params.workflow.is_builtin,
                    allowed_secret_keys,
                    a2a_task_id: None,
                    step_timeout_ms: self.step_timeout_ms,
                    cancel_token: self.attempt_cancel.clone(),
                    run_meta: Some(self.tool_run_meta(run)),
                    source_session: Some(self.run_scope.source_session().clone()),
                    store_override: Some(params.store.clone()),
                    sandbox: self.run_scope.sandbox_port.clone(),
                    evolution: Some(self.run_scope.evolution_ctx.as_ref()),
                    stream_sink: Some(self.stream_sink(run)),
                    workspace_allowed_hosts_override: None,
                };
                let rec_fut = params
                    .registry
                    .call(tool_name, &effective_args, &params.resolver, &params.redactor)
                    .with_context(call_ctx)
                    .recover_a2a(&recorded_task_id);
                tokio::pin!(rec_fut);
                let live_res_opt = tokio::select! {
                    _ = wait_cancelled(self.attempt_cancel) => None,
                    res = &mut rec_fut => Some(res),
                };
                match live_res_opt {
                    None => None,
                    Some(Err(fatal_err)) => {
                        return self.recovery_fatal_tool_result(
                            origin,
                            call_id,
                            trace_tool_name,
                            orig_redacted,
                            requires_approval,
                            t_start,
                            fatal_err,
                        );
                    }
                    Some(Ok(detailed)) => {
                        let active_ms = t0.elapsed().as_millis() as u64;
                        let payload = JournalToolCallPayload {
                            outcome: detailed.outcome.clone(),
                            sources: detailed.sources.clone(),
                            sql_trace: detailed.sql_trace.clone(),
                            duration_ms: detailed.duration_ms,
                        };
                        journal.write_completed(&tool_pos, &payload, active_ms).await;
                        Some((detailed, false))
                    }
                }
            }
            JournalLookupOutcome::InFlightStarted(_) | JournalLookupOutcome::ExecuteLive => {
                journal
                    .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, true)
                    .await;
                if let Some(st) = self.step_timer {
                    st.end_replay_pause();
                }
                let is_side_effect = params
                    .registry
                    .is_side_effect_tool_call(tool_name, &effective_args)
                    .await;
                let a2a_task_id = if params.registry.is_a2a_send_tool(tool_name).await {
                    Some(derive_deterministic_a2a_task_id(&run.trace_id, &tool_pos))
                } else {
                    None
                };
                journal
                    .write_started(
                        &tool_pos,
                        "tool_call",
                        Some(tool_name),
                        is_side_effect,
                        a2a_task_id.as_deref(),
                    )
                    .await;
                let is_ts_tool = tool_info
                    .as_ref()
                    .is_some_and(|t| matches!(t.source, UnifiedToolSource::Ts { .. }));
                let call_ctx = ToolCallContext {
                    is_builtin_workflow: params.workflow.is_builtin,
                    allowed_secret_keys,
                    a2a_task_id: a2a_task_id.as_deref(),
                    step_timeout_ms: self.step_timeout_ms,
                    cancel_token: self.attempt_cancel.clone(),
                    run_meta: Some(self.tool_run_meta(run)),
                    source_session: Some(self.run_scope.source_session().clone()),
                    store_override: Some(params.store.clone()),
                    sandbox: self.run_scope.sandbox_port.clone(),
                    evolution: Some(self.run_scope.evolution_ctx.as_ref()),
                    stream_sink: Some(self.stream_sink(run)),
                    workspace_allowed_hosts_override: None,
                };
                let exec_fut = params
                    .registry
                    .call(tool_name, &effective_args, &params.resolver, &params.redactor)
                    .with_context(call_ctx)
                    .detailed();
                tokio::pin!(exec_fut);
                let live_opt = tokio::select! {
                    biased;
                    _ = wait_cancelled(self.attempt_cancel) => {
                        if is_ts_tool {
                            let _ = tokio::time::timeout(TS_ABORT_GRACE_WINDOW, &mut exec_fut).await;
                        }
                        None
                    }
                    out = &mut exec_fut => {
                        if is_cancelled(self.attempt_cancel) {
                            None
                        } else {
                            Some(out)
                        }
                    }
                };
                if let Some(ref detailed) = live_opt {
                    let active_ms = t0.elapsed().as_millis() as u64;
                    let payload = JournalToolCallPayload {
                        outcome: detailed.outcome.clone(),
                        sources: detailed.sources.clone(),
                        sql_trace: detailed.sql_trace.clone(),
                        duration_ms: detailed.duration_ms,
                    };
                    journal.write_completed(&tool_pos, &payload, active_ms).await;
                }
                live_opt.map(|d| (d, false))
            }
        };

        let Some((detailed, replayed)) = outcome_opt else {
            let cancel_msg = "Cancelled by user".to_string();
            return RegisteredToolCoreResult {
                call_id,
                status: RunStatus::Cancelled,
                content: String::new(),
                parsed_json: None,
                error: Some(cancel_msg.clone()),
                trace_entry: None,
                is_validation_error: false,
                is_fatal_isolation: false,
                is_recovery_fatal: false,
                aborted: Some(CallExitAbort {
                    status: RunStatus::Cancelled,
                    error: Some(cancel_msg),
                }),
            };
        };

        let t_ms = if origin.is_llm() {
            t_start.elapsed().as_millis() as u64
        } else if replayed {
            detailed.duration_ms
        } else {
            t0.elapsed().as_millis() as u64
        };
        let outcome = detailed.outcome;
        let sources = detailed.sources;
        let sql_trace = detailed.sql_trace;
        let mut ok = outcome.is_ok();
        let is_validation_error = matches!(outcome, ToolExecOutcome::ValidationError(_));
        let mut content = params.redactor.redact_str(&outcome.into_tool_content());
        let mut parsed_json = if ok {
            serde_json::from_str::<Value>(&content).ok()
        } else {
            None
        };
        if ok
            && let Some(out_schema) =
                should_validate_tool_output_schema(tool_info.as_ref(), &effective_args)
        {
            match validate_tool_output_against_schema(tool_name, out_schema, &content) {
                Ok(val) => {
                    parsed_json = Some(val);
                }
                Err(violation) => {
                    ok = false;
                    parsed_json = None;
                    content = origin.format_tool_error_text(violation);
                }
            }
        }
        let retrieval_empty = classify_retrieval_empty(tool_name, tool_info.as_ref(), ok, &content);
        if ok {
            record_eval_sql_rows_if_eval(self.run_scope.eval_sandbox(), tool_info.as_ref(), &content);
        }
        let (executed_sql, limit_applied, row_count, result_preview) = match sql_trace {
            Some(st) => (
                st.executed_sql,
                st.limit_applied,
                st.row_count,
                st.result_preview,
            ),
            None => (None, None, None, None),
        };
        let (arguments, original_args) = match orig_args {
            None => (
                if params.redactor.version() == orig_redacted_ver {
                    orig_redacted
                } else {
                    params.redactor.redact_json(&effective_args)
                },
                None,
            ),
            Some(orig) => (
                params.redactor.redact_json(&effective_args),
                Some(if params.redactor.version() == orig_redacted_ver {
                    orig_redacted
                } else {
                    params.redactor.redact_json(&orig)
                }),
            ),
        };
        let was_edited = original_args.is_some();

        RegisteredToolCoreResult {
            call_id: call_id.clone(),
            status: if ok {
                RunStatus::Completed
            } else {
                RunStatus::Failed
            },
            error: (!ok).then(|| content.clone()),
            trace_entry: Some(ToolCallTrace {
                call_id,
                tool_name: trace_tool_name,
                arguments,
                original_args,
                edited: was_edited,
                output_summary: truncate_chars(&content, 500),
                status: if ok { "ok" } else { "error" }.to_string(),
                latency_ms: t_ms,
                require_approval: requires_approval,
                child_trace_id: None,
                sources: if ok { sources } else { Vec::new() },
                executed_sql,
                limit_applied,
                row_count,
                result_preview,
                retrieval_empty,
            }),
            content,
            parsed_json,
            is_validation_error,
            is_fatal_isolation: false,
            is_recovery_fatal: false,
            aborted: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn recovery_fatal_tool_result(
        &self,
        origin: CallOriginPolicy,
        call_id: String,
        trace_tool_name: String,
        orig_redacted: Value,
        requires_approval: bool,
        t_start: Instant,
        error: String,
    ) -> RegisteredToolCoreResult {
        RegisteredToolCoreResult {
            call_id: call_id.clone(),
            status: RunStatus::Failed,
            content: if origin.is_llm() {
                error.clone()
            } else {
                String::new()
            },
            parsed_json: None,
            error: Some(error.clone()),
            trace_entry: origin.is_llm().then(|| ToolCallTrace {
                call_id,
                tool_name: trace_tool_name,
                arguments: orig_redacted,
                original_args: None,
                edited: false,
                output_summary: truncate_chars(&error, 500),
                status: "error".to_string(),
                latency_ms: t_start.elapsed().as_millis() as u64,
                require_approval: requires_approval,
                child_trace_id: None,
                sources: Vec::new(),
                ..Default::default()
            }),
            is_validation_error: false,
            is_fatal_isolation: false,
            is_recovery_fatal: true,
            aborted: Some(CallExitAbort {
                status: RunStatus::Failed,
                error: Some(error),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_subworkflow_core(
        &self,
        run: &RunRecord,
        origin: CallOriginPolicy,
        target_wf_name: &str,
        child_wf: ParsedWorkflow,
        child_input: Value,
        child_actor: Actor,
        child_conversation_key: Option<String>,
        child_conv_key_rec: Option<String>,
        child_conv_owner_rec: Option<String>,
        source_label: String,
    ) -> Result<RunRecord, String> {
        let params = self.params;
        let journal = self.run_scope.journal();
        let ws_path = Path::new(&params.workspace.path);
        let fresh_child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let workflow_call_origin = || RunOrigin {
            kind: "workflow_call".to_string(),
            trigger_id: None,
            catch_up: false,
        };

        if let Some(sb) = self.run_scope.test_sandbox() {
            let actors_file = load_actors_yaml(ws_path)?;
            let resolved_child_actor = child_actor.clone().with_resolved_groups(&actors_file);
            if let Err(err) =
                check_actor_allowed(&child_wf.allowed_actors, &resolved_child_actor)
            {
                let now = Utc::now().to_rfc3339();
                return Ok(RunRecord {
                    trace_id: fresh_child_trace_id,
                    session_id: run.session_id.clone(),
                    workspace_id: params.workspace.id.clone(),
                    workspace_name: params.workspace.name.clone(),
                    workflow_name: child_wf.name,
                    source: source_label,
                    origin: workflow_call_origin(),
                    actor: resolved_child_actor,
                    parent_trace_id: Some(run.trace_id.clone()),
                    conversation_key: child_conv_key_rec,
                    conversation_owner: child_conv_owner_rec,
                    status: RunStatus::Failed,
                    input_json: child_input,
                    final_output: None,
                    error: Some(err),
                    total_tokens: TokenUsage::default(),
                    latency_ms: 0,
                    started_at: now.clone(),
                    finished_at: Some(now),
                    recovery_events: Vec::new(),
                });
            }
            if let Some(mock_outcome) = sb.next_workflow_mock(target_wf_name) {
                let now = Utc::now().to_rfc3339();
                return Ok(match mock_outcome {
                    TestMockOutcome::Error(err) => RunRecord {
                        trace_id: fresh_child_trace_id,
                        session_id: run.session_id.clone(),
                        workspace_id: params.workspace.id.clone(),
                        workspace_name: params.workspace.name.clone(),
                        workflow_name: child_wf.name,
                        source: source_label,
                        origin: workflow_call_origin(),
                        actor: resolved_child_actor,
                        parent_trace_id: Some(run.trace_id.clone()),
                        conversation_key: child_conv_key_rec,
                        conversation_owner: child_conv_owner_rec,
                        status: RunStatus::Failed,
                        input_json: child_input,
                        final_output: None,
                        error: Some(err),
                        total_tokens: TokenUsage::default(),
                        latency_ms: 0,
                        started_at: now.clone(),
                        finished_at: Some(now),
                        recovery_events: Vec::new(),
                    },
                    TestMockOutcome::Output(val) => {
                        let raw = match &val {
                            Value::String(s) => s.clone(),
                            other => serde_json::to_string(other).unwrap_or_default(),
                        };
                        let redacted = params.redactor.redact_str(&raw);
                        let mut status = RunStatus::Completed;
                        let mut error = None;
                        if let Some(schema) = &child_wf.output_schema {
                            if origin.is_llm() {
                                let canonical_name = format!("wf.{target_wf_name}");
                                if let Err(violation) = validate_tool_output_against_schema(
                                    &canonical_name,
                                    schema,
                                    &redacted,
                                ) {
                                    status = RunStatus::Failed;
                                    error = Some(violation);
                                }
                            } else if let Err(e) = serde_json::from_str::<Value>(&redacted)
                                .map_err(|e| format!("output_schema_violation: {e}"))
                                .and_then(|parsed| {
                                    let validator =
                                        crate::config::schema_cache::cached_validator(schema)
                                            .map_err(|e| format!("output_schema_violation: {e}"))?;
                                    let errs: Vec<String> = validator
                                        .iter_errors(&parsed)
                                        .map(|e| format!("{} ({})", e, e.instance_path()))
                                        .collect();
                                    if errs.is_empty() {
                                        Ok(())
                                    } else {
                                        Err(format!(
                                            "output_schema_violation: {}",
                                            errs.join("; ")
                                        ))
                                    }
                                })
                            {
                                status = RunStatus::Failed;
                                error = Some(e);
                            }
                        }
                        if !origin.is_llm()
                            && status == RunStatus::Completed
                            && let Some(k) = &child_conversation_key
                            && let Some(policy) = &child_wf.conversation
                        {
                            let turn_out = crate::engine::conversation::build_turn_output_json(
                                child_wf.output_schema.as_ref(),
                                Some(&redacted),
                                &params.redactor,
                            );
                            sb.append_conversation_turn(
                                &child_wf.name,
                                k,
                                &fresh_child_trace_id,
                                &resolved_child_actor.id,
                                &params.redactor.redact_json(&child_input),
                                &turn_out,
                                &now,
                                policy.max_turns,
                                false,
                            );
                        }
                        RunRecord {
                            trace_id: fresh_child_trace_id,
                            session_id: run.session_id.clone(),
                            workspace_id: params.workspace.id.clone(),
                            workspace_name: params.workspace.name.clone(),
                            workflow_name: child_wf.name,
                            source: source_label,
                            origin: workflow_call_origin(),
                            actor: resolved_child_actor,
                            parent_trace_id: Some(run.trace_id.clone()),
                            conversation_key: child_conv_key_rec,
                            conversation_owner: child_conv_owner_rec,
                            status,
                            input_json: child_input,
                            final_output: Some(redacted),
                            error,
                            total_tokens: TokenUsage::default(),
                            latency_ms: 0,
                            started_at: now.clone(),
                            finished_at: Some(now),
                            recovery_events: Vec::new(),
                        }
                    }
                });
            }
        }

        let sub_pos = origin.subworkflow_pos(self.attempt_prefix);
        let (effective_child_trace_id, child_recovery_opt) = match journal.lookup_call(
            self.pos_ctx,
            &sub_pos,
            "subworkflow",
            Some(target_wf_name),
            false,
        ) {
            JournalLookupOutcome::Completed(entry) => {
                let payload: JournalSubworkflowPayload = entry
                    .payload_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .ok_or_else(|| {
                        format!(
                            "replay_diverged: Workflow diverged at {} ({sub_pos}): corrupt subworkflow journal payload",
                            self.step_def.id
                        )
                    })?;
                self.run_scope
                    .source_session()
                    .replay_recorded_sources(&payload.sources);
                return Ok(RunRecord {
                    trace_id: payload.child_trace_id,
                    session_id: run.session_id.clone(),
                    workspace_id: params.workspace.id.clone(),
                    workspace_name: params.workspace.name.clone(),
                    workflow_name: payload.workflow_name,
                    source: source_label,
                    origin: workflow_call_origin(),
                    actor: child_actor,
                    parent_trace_id: Some(run.trace_id.clone()),
                    conversation_key: child_conv_key_rec,
                    conversation_owner: child_conv_owner_rec,
                    status: payload.status,
                    input_json: child_input,
                    final_output: payload.final_output,
                    error: payload.error,
                    total_tokens: payload.total_tokens,
                    latency_ms: payload.latency_ms,
                    started_at: payload.started_at,
                    finished_at: payload.finished_at,
                    recovery_events: Vec::new(),
                });
            }
            JournalLookupOutcome::Fatal(err) => return Err(err),
            JournalLookupOutcome::InFlightStarted(entry) => {
                if let Some(existing_cid) = entry.child_trace_id {
                    let existing_child = params.store.get_run_record(&existing_cid).await?;
                    let child_active_ms = params
                        .store
                        .get_run_active_exec_ms(&existing_cid)
                        .await
                        .unwrap_or(0);
                    journal
                        .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, false)
                        .await;
                    let rec_ctx = existing_child.map(|cr| RecoveryLaunchContext {
                        previous_status: cr.status.as_str().to_string(),
                        reason: journal.recovery_reason.clone(),
                        initial_active_exec_ms: child_active_ms,
                        started_at: cr.started_at,
                    });
                    (existing_cid, rec_ctx)
                } else {
                    journal
                        .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, true)
                        .await;
                    if let Some(st) = self.step_timer {
                        st.end_replay_pause();
                    }
                    journal
                        .write_started(
                            &sub_pos,
                            "subworkflow",
                            Some(target_wf_name),
                            false,
                            Some(&fresh_child_trace_id),
                        )
                        .await;
                    (fresh_child_trace_id, None)
                }
            }
            JournalLookupOutcome::ExecuteLive => {
                journal
                    .mark_recovery_point(&self.step_def.id, self.pos_ctx.step_index, true)
                    .await;
                if let Some(st) = self.step_timer {
                    st.end_replay_pause();
                }
                journal
                    .write_started(
                        &sub_pos,
                        "subworkflow",
                        Some(target_wf_name),
                        false,
                        Some(&fresh_child_trace_id),
                    )
                    .await;
                (fresh_child_trace_id, None)
            }
        };

        let child_params = ExecuteRunParams {
            trace_id: effective_child_trace_id,
            session_id: run.session_id.clone(),
            workspace: params.workspace.clone(),
            workflow: child_wf,
            input: child_input,
            source: source_label,
            models: params.models.clone(),
            default_model: params.default_model.clone(),
            registry: params.registry.clone(),
            resolver: params.resolver.clone(),
            redactor: params.redactor.clone(),
            store: params.store.clone(),
            approval_broker: params.approval_broker.clone(),
            events_tx: params.events_tx.clone(),
            approval_timeout_ms: params.approval_timeout_ms,
            cancel_token: self.attempt_cancel.clone(),
            depth: params.depth + 1,
            parent_trace_id: Some(run.trace_id.clone()),
            actor: Some(child_actor),
            conversation_key: child_conversation_key,
        };

        let parent_is_buffered = self.run_scope.source_session.is_buffered();
        let (child_source_session, direct_child_sink) = if parent_is_buffered {
            (
                self.run_scope
                    .source_session
                    .new_root_inheriting_search_urls(),
                None,
            )
        } else {
            let (sess, sink) = self.run_scope.source_session.fork_direct_child();
            (sess, Some(sink))
        };

        let mut child_ancestors = self.run_scope.ancestor_timers().to_vec();
        child_ancestors.push(journal.workflow_timer.clone());
        if let Some(st) = self.step_timer {
            child_ancestors.push(st.clone());
        }
        let child_opts = RunExecutionOptions {
            executor_id: self.run_scope.lease_meta.executor_id.clone(),
            lease_ttl_ms: self.run_scope.lease_meta.lease_ttl_ms,
            recovery: child_recovery_opt,
            already_inserted: false,
            rerun_seed: None,
            supervisor: self.run_scope.supervisor.clone(),
            llm_factory: self.run_scope.llm_factory.clone(),
            parent_inheritance: Some(ParentRunInheritance {
                source_session: child_source_session.clone(),
                run_timezone: self.run_scope.run_timezone.clone(),
                run_now: self.run_scope.run_now.clone(),
                inherited_conversation: self.run_scope.conversation.clone(),
                ancestor_timers: child_ancestors,
                reference_now_utc: self.run_scope.reference_now_utc(),
            }),
            reference_now_utc: self.run_scope.reference_now_utc(),
            persisted_started_at: None,
        };

        let call_t0 = Instant::now();
        let mut child_run = Box::pin(execute_workflow_run_with_options(
            child_params,
            Some(workflow_call_origin()),
            None,
            child_opts,
        ))
        .await?;
        journal.workflow_timer.end_replay_pause();
        if let Some(st) = self.step_timer {
            st.end_replay_pause();
        }
        let child_fatal = child_run
            .error
            .as_deref()
            .is_some_and(is_recovery_fatal_error);
        if child_run.status != RunStatus::Cancelled && !child_fatal {
            let child_sources = if parent_is_buffered {
                self.run_scope
                    .source_session
                    .absorb_search_urls_from(&child_source_session);
                let raw_child_sources = child_source_session.recorded_sources();
                if raw_child_sources.is_empty() {
                    Vec::new()
                } else {
                    let (replacements, imported) = self
                        .run_scope
                        .source_session
                        .import_child_sources(&raw_child_sources);
                    if !replacements.is_empty() {
                        if let Some(ref mut out) = child_run.final_output {
                            *out = crate::registry::connections::rewrite_child_source_ids_in_str(
                                out,
                                &replacements,
                            );
                        }
                        if let Some(ref mut err) = child_run.error {
                            *err = crate::registry::connections::rewrite_child_source_ids_in_str(
                                err,
                                &replacements,
                            );
                        }
                    }
                    imported
                }
            } else {
                direct_child_sink
                    .and_then(|s| s.lock().ok().map(|g| g.clone()))
                    .unwrap_or_default()
            };
            let payload = JournalSubworkflowPayload {
                child_trace_id: child_run.trace_id.clone(),
                workflow_name: child_run.workflow_name.clone(),
                status: child_run.status,
                final_output: child_run.final_output.clone(),
                error: child_run.error.clone(),
                total_tokens: child_run.total_tokens.clone(),
                latency_ms: child_run.latency_ms,
                started_at: child_run.started_at.clone(),
                finished_at: child_run.finished_at.clone(),
                sources: child_sources,
            };
            journal
                .write_completed(&sub_pos, &payload, call_t0.elapsed().as_millis() as u64)
                .await;
        }
        Ok(child_run)
    }
}

async fn intercept_eval_tool(
    eval_sandbox: Option<&Arc<EvalSandbox>>,
    registry: &crate::registry::ToolRegistry,
    tool_name: &str,
    args: &Value,
    redactor: &SecretRedactor,
) -> Option<String> {
    let eb = eval_sandbox?;
    if !registry.is_side_effect_tool_call(tool_name, args).await {
        return None;
    }
    let redacted = redactor.redact_json(args);
    eb.record_intercepted_call(tool_name.to_string(), redacted);
    Some(r#"{"marklet_eval_blocked":true}"#.to_string())
}

fn record_eval_sql_rows_if_eval(
    eval_sandbox: Option<&Arc<EvalSandbox>>,
    tool_info: Option<&UnifiedToolInfo>,
    content: &str,
) {
    let Some(eb) = eval_sandbox else {
        return;
    };
    let Some(conn_name) = tool_info.and_then(|info| match &info.source {
        UnifiedToolSource::Sql { connection } => Some(connection.clone()),
        UnifiedToolSource::Connection {
            connection,
            kind: crate::config::connections::ConnectionKind::Sql,
        } => Some(connection.clone()),
        _ => None,
    }) else {
        return;
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(content)
        && let Some(rows) = parsed.get("rows").and_then(|v| v.as_array())
    {
        eb.record_sql_rows(conn_name, rows.clone());
    }
}

fn resolve_tool_target(
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
) -> Result<(String, Option<String>, Option<String>), String> {
    if let Some(static_tpl) = step_def
        .tool
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok((static_tpl.to_string(), None, None));
    }

    let on_tpl = step_def.on.as_deref().unwrap_or("");
    let on_val = render_string_with_scope(on_tpl, scope).map_err(|e| e.to_string())?;
    let trimmed = on_val.trim().to_string();
    if let Some((matched_case, target)) = resolve_case_map(&step_def.cases, &trimmed) {
        return Ok((target.clone(), Some(trimmed), Some(matched_case)));
    }
    Err(format!(
        "case_not_matched: Tool step `{}` value `{trimmed}` matched no case in `cases` and no `default`",
        step_def.id
    ))
}

fn resolve_sub_workflow_name(
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
) -> Result<(String, Option<String>, Option<String>), String> {
    if let Some(static_tpl) = step_def
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let rendered = render_string_with_scope(static_tpl, scope).map_err(|e| e.to_string())?;
        let trimmed = rendered.trim().to_string();
        if trimmed.is_empty() {
            return Err(format!(
                "Workflow step `{}` resolved empty workflow name",
                step_def.id
            ));
        }
        return Ok((trimmed, None, None));
    }

    let on_tpl = step_def.on.as_deref().unwrap_or("");
    let on_val = render_string_with_scope(on_tpl, scope).map_err(|e| e.to_string())?;
    let trimmed = on_val.trim().to_string();
    if let Some((matched_case, target)) = resolve_case_map(&step_def.cases, &trimmed) {
        return Ok((target.clone(), Some(trimmed), Some(matched_case)));
    }
    Err(format!(
        "case_not_matched: Workflow step `{}` value `{trimmed}` matched no case in `cases` and no `default`",
        step_def.id
    ))
}

pub(super) fn load_workspace_workflow(
    ws_path: &Path,
    name: &str,
) -> Result<ParsedWorkflow, String> {
    let wf_dir = ws_path.join("workflows");
    let clean = name.trim().trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.exists() {
        let raw = std::fs::read_to_string(&direct).map_err(|e| e.to_string())?;
        return parse_workflow_markdown(&raw).map_err(|diags| {
            diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ")
        });
    }
    let entries = std::fs::read_dir(&wf_dir)
        .map_err(|e| format!("failed to scan `{}`: {e}", wf_dir.display()))?;
    for entry in entries.flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if let Ok(parsed) = parse_workflow_markdown(&raw) {
            if parsed.name == name || parsed.name == clean {
                return Ok(parsed);
            }
        }
    }
    Err(format!(
        "Sub-workflow `{name}` not found in `{}`",
        wf_dir.display()
    ))
}

pub(super) fn build_mocked_llm_attempt_result(
    mock_outcome: TestMockOutcome,
    step_def: &StepDefinition,
    input_summary: String,
    redactor: &SecretRedactor,
    source_session: &RunSourceSession,
) -> AttemptResult {
    match mock_outcome {
        TestMockOutcome::Error(err) => AttemptResult {
            outcome: AttemptOutcome::RetryableFailure {
                error: err,
                input_summary: Some(input_summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            },
            tool_calls: Vec::new(),
            citations: Vec::new(),
            token_usage: TokenUsage::default(),
        },
        TestMockOutcome::Output(val) => {
            let raw_text = match &val {
                Value::String(s) => s.clone(),
                other => serde_json::to_string(other).unwrap_or_default(),
            };
            let text = redactor.redact_str(&raw_text);
            let parsed_json = if let Some(schema) = &step_def.output_schema {
                match serde_json::from_str::<Value>(&text) {
                    Err(e) => {
                        return AttemptResult {
                            outcome: AttemptOutcome::RetryableFailure {
                                error: format!(
                                    "llm_output_schema_violation: mocked output on step `{}` is not valid JSON: {e}",
                                    step_def.id
                                ),
                                input_summary: Some(input_summary),
                                output_text: String::new(),
                                output_json: None,
                                branch_decision: None,
                                reasoning_text: None,
                                child_meta: None,
                            },
                            tool_calls: Vec::new(),
                            citations: Vec::new(),
                            token_usage: TokenUsage::default(),
                        };
                    }
                    Ok(parsed) => match crate::config::schema_cache::cached_validator(schema) {
                        Err(e) => {
                            return AttemptResult {
                                outcome: AttemptOutcome::FatalFailure {
                                    error: format!(
                                        "invalid output_schema on step `{}`: {e}",
                                        step_def.id
                                    ),
                                    input_summary: Some(input_summary),
                                    output_text: String::new(),
                                    output_json: None,
                                    branch_decision: None,
                                    reasoning_text: None,
                                    child_meta: None,
                                },
                                tool_calls: Vec::new(),
                                citations: Vec::new(),
                                token_usage: TokenUsage::default(),
                            };
                        }
                        Ok(validator) => {
                            let errs: Vec<String> = validator
                                .iter_errors(&parsed)
                                .map(|e| format!("{} ({})", e, e.instance_path()))
                                .collect();
                            if !errs.is_empty() {
                                return AttemptResult {
                                    outcome: AttemptOutcome::RetryableFailure {
                                        error: format!(
                                            "llm_output_schema_violation: step `{}` mocked output failed output_schema: {}",
                                            step_def.id,
                                            errs.join("; ")
                                        ),
                                        input_summary: Some(input_summary),
                                        output_text: String::new(),
                                        output_json: None,
                                        branch_decision: None,
                                        reasoning_text: None,
                                        child_meta: None,
                                    },
                                    tool_calls: Vec::new(),
                                    citations: Vec::new(),
                                    token_usage: TokenUsage::default(),
                                };
                            }
                            Some(parsed)
                        }
                    },
                }
            } else {
                serde_json::from_str::<Value>(&text).ok()
            };
            let outcome_and_citations = match verify_step_citations(
                step_def,
                &text,
                parsed_json.as_ref(),
                &[],
                source_session,
            ) {
                Ok(cits) => (
                    AttemptOutcome::Completed {
                        output_text: text,
                        output_json: parsed_json,
                        ctx_parsed: None,
                        input_summary: Some(input_summary),
                        branch_decision: None,
                        reasoning_text: None,
                        child_meta: None,
                    },
                    cits,
                ),
                Err((err_msg, cits)) => (
                    AttemptOutcome::RetryableFailure {
                        error: err_msg,
                        input_summary: Some(input_summary),
                        output_text: text,
                        output_json: parsed_json,
                        branch_decision: None,
                        reasoning_text: None,
                        child_meta: None,
                    },
                    cits,
                ),
            };
            AttemptResult {
                outcome: outcome_and_citations.0,
                tool_calls: Vec::new(),
                citations: outcome_and_citations.1,
                token_usage: TokenUsage::default(),
            }
        }
    }
}
