use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::SecretRedactor;
use crate::config::workflow::{is_allowed_tool, ParsedWorkflow, StepDefinition};
use crate::llm::{TokenUsage, ToolCallRequest};
use crate::registry::bash::truncate_chars;
use crate::registry::{UnifiedToolInfo, UnifiedToolSource};
use crate::testing::{TestMockOutcome, TestSandbox};

use super::super::events::{RunOrigin, RunRecord, RunStatus, ToolCallTrace};
use super::super::journal::{
    ApprovalLookupOutcome, JournalApprovalPayload, JournalLookupOutcome,
    JournalSubworkflowPayload, JournalToolCallPayload, RunJournalSession, StepPositionContext,
};
use super::super::recovery::{
    is_recovery_fatal_error, ActiveTimerPauseGuard, PausableActiveTimer,
};
use super::budget_and_input::{
    classify_retrieval_empty, collect_authorized_secret_keys, current_ancestor_timers,
    current_lease_meta, current_test_sandbox, is_test_isolation_error, maybe_intercept_eval_tool,
    maybe_record_eval_sql_rows, should_validate_tool_output_schema,
    validate_tool_output_against_schema, ExecuteRunParams, RecoveryLaunchContext,
    RunExecutionOptions, ACTIVE_ANCESTOR_TIMERS,
};
use super::citations::verify_step_citations;
use super::control_and_state::{AttemptOutcome, AttemptResult};
use super::orchestrator::execute_workflow_run_with_options;
use super::tool_and_subworkflow::load_workspace_workflow;

pub(super) type LlmToolCallResult = (
    String,
    String,
    ToolCallTrace,
    TokenUsage,
    Option<(RunStatus, Option<String>)>,
);

pub(super) fn build_mocked_llm_attempt_result(
    mock_outcome: TestMockOutcome,
    step_def: &StepDefinition,
    input_summary: String,
    redactor: &SecretRedactor,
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

pub(super) async fn collect_llm_step_tools(
    params: &ExecuteRunParams,
    step_def: &StepDefinition,
) -> Result<(Vec<UnifiedToolInfo>, BTreeMap<String, ParsedWorkflow>), String> {
    if !params.workflow.is_builtin
        && step_def
            .tools
            .iter()
            .any(|t| super::candidate_tools::is_candidate_primitive(t))
    {
        return Err(super::candidate_tools::FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string());
    }

    let mut allowed_tools: Vec<UnifiedToolInfo> = if step_def.tools.is_empty() {
        Vec::new()
    } else {
        params
            .registry
            .ensure_mcp_servers_for_patterns(&step_def.tools, &params.resolver, &params.redactor)
            .await;
        let mut list: Vec<UnifiedToolInfo> = params
            .registry
            .list_tools()
            .await
            .into_iter()
            .filter(|info| {
                is_allowed_tool(&step_def.tools, &info.name)
                    && (!params.workflow.is_builtin
                        || !matches!(
                            info.name.as_str(),
                            crate::registry::builtins::BUILTIN_EVOLVE
                                | crate::registry::builtins::BUILTIN_APPROVAL
                        ))
            })
            .collect();
        if params.workflow.is_builtin {
            let candidate_patterns: Vec<String> = step_def
                .tools
                .iter()
                .filter(|t| super::candidate_tools::is_candidate_primitive(t))
                .cloned()
                .collect();
            if !candidate_patterns.is_empty() {
                for info in super::candidate_tools::candidate_tool_defs() {
                    if is_allowed_tool(&candidate_patterns, &info.name) {
                        list.push(info);
                    }
                }
            }
        }
        list
    };

    let mut wf_tool_map: BTreeMap<String, ParsedWorkflow> = BTreeMap::new();
    if !step_def.workflows.is_empty() {
        let ws_path = Path::new(&params.workspace.path);
        for wf_ref in &step_def.workflows {
            let wf_name = wf_ref.trim();
            if wf_name.is_empty() || wf_tool_map.contains_key(wf_name) {
                continue;
            }
            let callee_wf = load_workspace_workflow(ws_path, wf_name)?;
            let has_desc = callee_wf
                .description
                .as_deref()
                .is_some_and(|d| !d.trim().is_empty());
            if !has_desc || callee_wf.input_schema.is_none() || callee_wf.output_schema.is_none() {
                return Err(format!(
                    "Workflow `{wf_name}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
                    step_def.id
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

    Ok((allowed_tools, wf_tool_map))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_llm_tool_call(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_def: &StepDefinition,
    wf_tool_map: &BTreeMap<String, ParsedWorkflow>,
    attempt_cancel: &Option<CancellationToken>,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
    attempt_prefix: &str,
    round: usize,
    tc_idx: usize,
    step_timer: Option<&Arc<PausableActiveTimer>>,
    tc: ToolCallRequest,
) -> LlmToolCallResult {
    let sandbox_opt = current_test_sandbox();
    let t0 = Instant::now();
    let is_builtin_evolve = tc.function.name == crate::registry::builtins::BUILTIN_EVOLVE;
    let is_builtin_approval = tc.function.name == crate::registry::builtins::BUILTIN_APPROVAL;
    if (super::candidate_tools::is_candidate_primitive(&tc.function.name) && !params.workflow.is_builtin)
        || ((is_builtin_evolve || is_builtin_approval) && params.workflow.is_builtin)
    {
        let msg = if is_builtin_evolve {
            super::candidate_tools::FORBIDDEN_BUILTIN_EVOLVE_ERR
        } else if is_builtin_approval {
            super::candidate_tools::FORBIDDEN_BUILTIN_APPROVAL_ERR
        } else {
            super::candidate_tools::FORBIDDEN_CANDIDATE_PRIMITIVE_ERR
        }
        .to_string();
        return (
            tc.id.clone(),
            msg.clone(),
            ToolCallTrace {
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
            },
            TokenUsage::default(),
            Some((RunStatus::Failed, Some(msg))),
        );
    }
    let matched_wf_name = tc
        .function
        .name
        .strip_prefix("wf.")
        .or_else(|| tc.function.name.strip_prefix("wf__"))
        .map(str::to_string)
        .filter(|n| wf_tool_map.contains_key(n));

    if matched_wf_name.is_none() && !is_allowed_tool(&step_def.tools, &tc.function.name) {
        let msg = format!(
            "ERROR: tool `{}` is not permitted on step `{}`",
            tc.function.name, step_def.id
        );
        return (
            tc.id.clone(),
            msg.clone(),
            ToolCallTrace {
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
            },
            TokenUsage::default(),
            None,
        );
    }

    let parsed_args: Value = match serde_json::from_str(&tc.function.arguments) {
        Ok(v) => v,
        Err(err) => {
            let msg = format!("ERROR (malformed JSON arguments): {err}");
            return (
                tc.id.clone(),
                msg.clone(),
                ToolCallTrace {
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
                },
                TokenUsage::default(),
                None,
            );
        }
    };

    if let Some(callee_name) = matched_wf_name {
        return execute_llm_callable_workflow(
            params,
            run,
            &step_def.id,
            wf_tool_map,
            &sandbox_opt,
            attempt_cancel,
            journal,
            pos_ctx,
            attempt_prefix,
            round,
            tc_idx,
            step_timer,
            tc,
            parsed_args,
            callee_name,
            t0,
        )
        .await;
    }

    execute_llm_registered_tool(
        params,
        run,
        &step_def.id,
        &sandbox_opt,
        journal,
        pos_ctx,
        attempt_prefix,
        round,
        tc_idx,
        step_timer,
        tc,
        parsed_args,
        t0,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_llm_callable_workflow(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_id: &str,
    wf_tool_map: &BTreeMap<String, ParsedWorkflow>,
    sandbox_opt: &Option<Arc<TestSandbox>>,
    attempt_cancel: &Option<CancellationToken>,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
    attempt_prefix: &str,
    round: usize,
    tc_idx: usize,
    step_timer: Option<&Arc<PausableActiveTimer>>,
    tc: ToolCallRequest,
    parsed_args: Value,
    callee_name: String,
    t0: Instant,
) -> LlmToolCallResult {
    let canonical_name = format!("wf.{callee_name}");
    if params.depth >= params.workflow.max_depth {
        let msg = format!(
            "ERROR: Exceeded max_depth ({}) calling sub-workflow `{callee_name}` from `{step_id}`",
            params.workflow.max_depth
        );
        return (
            tc.id.clone(),
            msg.clone(),
            ToolCallTrace {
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
            },
            TokenUsage::default(),
            None,
        );
    }

    let callee_wf = wf_tool_map.get(&callee_name).cloned().expect("checked");
    if let Some(sb) = sandbox_opt {
        if let Some(mock_outcome) = sb.next_workflow_mock(&callee_name) {
            let (mut ok, mut text) = match mock_outcome {
                TestMockOutcome::Error(err) => (false, format!("ERROR: {err}")),
                TestMockOutcome::Output(val) => {
                    let raw_text = match &val {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string(other).unwrap_or_default(),
                    };
                    (true, params.redactor.redact_str(&raw_text))
                }
            };
            if ok {
                if let Some(out_schema) = &callee_wf.output_schema {
                    if let Err(violation) =
                        validate_tool_output_against_schema(&canonical_name, out_schema, &text)
                    {
                        ok = false;
                        text = format!("ERROR: {violation}");
                    }
                }
            }
            return (
                tc.id.clone(),
                text.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: canonical_name,
                    arguments: params.redactor.redact_json(&parsed_args),
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&text, 500),
                    status: if ok { "ok" } else { "error" }.to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                },
                TokenUsage::default(),
                None,
            );
        }
    }

    let sub_pos = format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/subworkflow");
    let fresh_child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let (effective_child_trace_id, child_recovery_opt, replayed_child_opt) = match journal
        .lookup_call(pos_ctx, &sub_pos, "subworkflow", Some(&callee_name), false)
    {
        JournalLookupOutcome::Completed(entry) => {
            match entry
                .payload_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<JournalSubworkflowPayload>(s).ok())
            {
                Some(payload) => (
                    payload.child_trace_id.clone(),
                    None,
                    Some(RunRecord {
                        trace_id: payload.child_trace_id,
                        session_id: run.session_id.clone(),
                        workspace_id: params.workspace.id.clone(),
                        workspace_name: params.workspace.name.clone(),
                        workflow_name: payload.workflow_name,
                        source: format!("workflow_tool:{callee_name}"),
                        origin: RunOrigin {
                            kind: "workflow_call".to_string(),
                            trigger_id: None,
                            catch_up: false,
                        },
                        actor: run.actor.clone(),
                        parent_trace_id: Some(run.trace_id.clone()),
                        conversation_key: None,
                        conversation_owner: None,
                        status: payload.status,
                        input_json: parsed_args.clone(),
                        final_output: payload.final_output,
                        error: payload.error,
                        total_tokens: payload.total_tokens,
                        latency_ms: payload.latency_ms,
                        started_at: payload.started_at,
                        finished_at: payload.finished_at,
                        recovery_events: Vec::new(),
                    }),
                ),
                None => {
                    let err = format!(
                        "replay_diverged: Workflow diverged at {step_id} ({sub_pos}): corrupt subworkflow journal payload"
                    );
                    return (
                        tc.id.clone(),
                        err.clone(),
                        ToolCallTrace {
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
                        },
                        TokenUsage::default(),
                        Some((RunStatus::Failed, Some(err))),
                    );
                }
            }
        }
        JournalLookupOutcome::Fatal(err) => {
            return (
                tc.id.clone(),
                err.clone(),
                ToolCallTrace {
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
                },
                TokenUsage::default(),
                Some((RunStatus::Failed, Some(err))),
            );
        }
        JournalLookupOutcome::InFlightStarted(entry) => {
            if let Some(existing_cid) = entry.child_trace_id {
                let existing_child = params.store.get_run_record(&existing_cid).await.ok().flatten();
                let child_active_ms = params
                    .store
                    .get_run_active_exec_ms(&existing_cid)
                    .await
                    .unwrap_or(0);
                journal
                    .mark_recovery_point(step_id, pos_ctx.step_index, false)
                    .await;
                let rec_ctx = existing_child.map(|cr| RecoveryLaunchContext {
                    previous_status: cr.status.as_str().to_string(),
                    reason: journal.recovery_reason.clone(),
                    initial_active_exec_ms: child_active_ms,
                    started_at: cr.started_at,
                });
                (existing_cid, rec_ctx, None)
            } else {
                journal
                    .mark_recovery_point(step_id, pos_ctx.step_index, true)
                    .await;
                if let Some(st) = step_timer {
                    st.end_replay_pause();
                }
                journal
                    .write_started(
                        &sub_pos,
                        "subworkflow",
                        Some(&callee_name),
                        false,
                        Some(&fresh_child_trace_id),
                    )
                    .await;
                (fresh_child_trace_id, None, None)
            }
        }
        JournalLookupOutcome::ExecuteLive => {
            journal
                .mark_recovery_point(step_id, pos_ctx.step_index, true)
                .await;
            if let Some(st) = step_timer {
                st.end_replay_pause();
            }
            journal
                .write_started(
                    &sub_pos,
                    "subworkflow",
                    Some(&callee_name),
                    false,
                    Some(&fresh_child_trace_id),
                )
                .await;
            (fresh_child_trace_id, None, None)
        }
    };

    let child_run_res = if let Some(replayed) = replayed_child_opt {
        Ok(replayed)
    } else {
        let child_params = ExecuteRunParams {
            trace_id: effective_child_trace_id,
            session_id: run.session_id.clone(),
            workspace: params.workspace.clone(),
            workflow: callee_wf,
            input: parsed_args.clone(),
            source: format!("workflow_tool:{callee_name}"),
            models: params.models.clone(),
            default_model: params.default_model.clone(),
            registry: params.registry.clone(),
            resolver: params.resolver.clone(),
            redactor: params.redactor.clone(),
            store: params.store.clone(),
            approval_broker: params.approval_broker.clone(),
            events_tx: params.events_tx.clone(),
            approval_timeout_ms: params.approval_timeout_ms,
            cancel_token: attempt_cancel.clone(),
            depth: params.depth + 1,
            parent_trace_id: Some(run.trace_id.clone()),
            actor: Some(run.actor.clone()),
            conversation_key: None,
        };
        let lease_meta = current_lease_meta();
        let child_opts = RunExecutionOptions {
            executor_id: lease_meta.executor_id,
            lease_ttl_ms: lease_meta.lease_ttl_ms,
            recovery: child_recovery_opt,
            already_inserted: false,
            rerun_seed: None,
            evolve_dispatcher: None,
        };
        let mut ancestors = current_ancestor_timers();
        ancestors.push(journal.workflow_timer.clone());
        if let Some(st) = step_timer {
            ancestors.push(st.clone());
        }
        let call_t0 = Instant::now();
        let res = ACTIVE_ANCESTOR_TIMERS
            .scope(
                ancestors,
                Box::pin(execute_workflow_run_with_options(
                    child_params,
                    Some(RunOrigin {
                        kind: "workflow_call".to_string(),
                        trigger_id: None,
                        catch_up: false,
                    }),
                    None,
                    child_opts,
                )),
            )
            .await;
        journal.workflow_timer.end_replay_pause();
        if let Some(st) = step_timer {
            st.end_replay_pause();
        }
        if let Ok(ref child_run) = res {
            let child_fatal = child_run
                .error
                .as_deref()
                .is_some_and(is_recovery_fatal_error);
            if child_run.status != RunStatus::Cancelled && !child_fatal {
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
                };
                journal
                    .write_completed(&sub_pos, &payload, call_t0.elapsed().as_millis() as u64)
                    .await;
            }
        }
        res
    };

    match child_run_res {
        Err(err) => {
            let msg = format!("ERROR: {err}");
            (
                tc.id.clone(),
                msg.clone(),
                ToolCallTrace {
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
                },
                TokenUsage::default(),
                None,
            )
        }
        Ok(child_run) => {
            let wf_tokens = child_run.total_tokens.clone();
            let cid = child_run.trace_id.clone();
            match child_run.status {
                RunStatus::Completed => {
                    let text = params
                        .redactor
                        .redact_str(child_run.final_output.as_deref().unwrap_or_default());
                    (
                        tc.id.clone(),
                        text.clone(),
                        ToolCallTrace {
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
                        },
                        wf_tokens,
                        None,
                    )
                }
                RunStatus::Rejected | RunStatus::Cancelled => {
                    let err_msg = child_run.error.clone();
                    let content = format!(
                        "ABORTED: {}",
                        err_msg.as_deref().unwrap_or(child_run.status.as_str())
                    );
                    (
                        tc.id.clone(),
                        content.clone(),
                        ToolCallTrace {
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
                        },
                        wf_tokens,
                        Some((child_run.status, err_msg)),
                    )
                }
                _ => {
                    let err_txt = child_run.error.as_deref().unwrap_or("Sub-workflow failed");
                    let msg = format!("ERROR: {err_txt}");
                    let fatal_abort = (is_test_isolation_error(err_txt)
                        || is_recovery_fatal_error(err_txt))
                    .then(|| (RunStatus::Failed, Some(err_txt.to_string())));
                    (
                        tc.id.clone(),
                        msg.clone(),
                        ToolCallTrace {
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
                        },
                        wf_tokens,
                        fatal_abort,
                    )
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_llm_registered_tool(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_id: &str,
    sandbox_opt: &Option<Arc<TestSandbox>>,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
    attempt_prefix: &str,
    round: usize,
    tc_idx: usize,
    step_timer: Option<&Arc<PausableActiveTimer>>,
    tc: ToolCallRequest,
    parsed_args: Value,
    t0: Instant,
) -> LlmToolCallResult {
    let is_candidate_tool = super::candidate_tools::is_candidate_primitive(&tc.function.name);
    let is_builtin_evolve = tc.function.name == crate::registry::builtins::BUILTIN_EVOLVE;
    let is_builtin_approval = tc.function.name == crate::registry::builtins::BUILTIN_APPROVAL;
    if (is_candidate_tool && !params.workflow.is_builtin)
        || ((is_builtin_evolve || is_builtin_approval) && params.workflow.is_builtin)
    {
        let msg = if is_builtin_evolve {
            super::candidate_tools::FORBIDDEN_BUILTIN_EVOLVE_ERR
        } else if is_builtin_approval {
            super::candidate_tools::FORBIDDEN_BUILTIN_APPROVAL_ERR
        } else {
            super::candidate_tools::FORBIDDEN_CANDIDATE_PRIMITIVE_ERR
        }
        .to_string();
        let orig_redacted = params.redactor.redact_json(&parsed_args);
        return (
            tc.id.clone(),
            msg.clone(),
            ToolCallTrace {
                call_id: tc.id,
                tool_name: tc.function.name,
                arguments: orig_redacted,
                original_args: None,
                edited: false,
                output_summary: truncate_chars(&msg, 500),
                status: "error".to_string(),
                latency_ms: 0,
                require_approval: false,
                child_trace_id: None,
                sources: Vec::new(),
                ..Default::default()
            },
            TokenUsage::default(),
            Some((RunStatus::Failed, Some(msg))),
        );
    }
    let tool_info = if is_candidate_tool {
        super::candidate_tools::candidate_tool_info(&tc.function.name)
    } else {
        params
            .registry
            .get_tool_info_or_connect(&tc.function.name, &params.resolver, &params.redactor)
            .await
    };
    let mut effective_args = parsed_args;
    let req_approval = if is_candidate_tool {
        tool_info.as_ref().is_some_and(|t| t.require_approval)
    } else {
        params
            .registry
            .tool_requires_approval(&tc.function.name, &effective_args)
            .await
    };
    let mut orig_args: Option<Value> = None;
    let orig_redacted_ver = params.redactor.version();
    let orig_redacted = params.redactor.redact_json(&effective_args);

    if let Some(sb) = sandbox_opt {
        if let Some(mock_outcome) = sb.next_tool_mock(&tc.function.name) {
            if req_approval {
                sb.record_approval(&tc.function.name);
            }
            let (mut ok, mut text) = match mock_outcome {
                TestMockOutcome::Error(err) => (false, format!("ERROR: {err}")),
                TestMockOutcome::Output(val) => {
                    let raw_text = match &val {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string(other).unwrap_or_default(),
                    };
                    (true, params.redactor.redact_str(&raw_text))
                }
            };
            if ok {
                if let Some(out_schema) =
                    should_validate_tool_output_schema(tool_info.as_ref(), &effective_args)
                {
                    if let Err(violation) =
                        validate_tool_output_against_schema(&tc.function.name, out_schema, &text)
                    {
                        ok = false;
                        text = format!("ERROR: {violation}");
                    }
                }
            }
            let retrieval_empty =
                classify_retrieval_empty(&tc.function.name, tool_info.as_ref(), ok, &text);
            return (
                tc.id.clone(),
                text.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&text, 500),
                    status: if ok { "ok" } else { "error" }.to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: req_approval,
                    child_trace_id: None,
                    sources: Vec::new(),
                    retrieval_empty,
                    ..Default::default()
                },
                TokenUsage::default(),
                None,
            );
        }
        if params
            .registry
            .is_side_effect_tool_call(&tc.function.name, &effective_args)
            .await
        {
            let err_msg = format!(
                "unmocked_side_effect_tool: side-effecting tool `{}` is not mocked in case `{}`",
                tc.function.name, sb.case_name
            );
            return (
                tc.id.clone(),
                err_msg.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err_msg, 500),
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: req_approval,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                },
                TokenUsage::default(),
                Some((RunStatus::Failed, Some(err_msg))),
            );
        }
        if !sb.is_tool_allowed_real(&tc.function.name) {
            let tname = &tc.function.name;
            let err_msg = format!(
                "unmocked_tool: tool {tname} is not mocked in case {} (add mocks.tools.{tname} or allow_real: [{tname}])",
                sb.case_name
            );
            return (
                tc.id.clone(),
                err_msg.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err_msg, 500),
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: false,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                },
                TokenUsage::default(),
                Some((RunStatus::Failed, Some(err_msg))),
            );
        }
    }

    if let Some(blocked_text) = maybe_intercept_eval_tool(
        &params.registry,
        &tc.function.name,
        &effective_args,
        &params.redactor,
    )
    .await
    {
        return (
            tc.id.clone(),
            blocked_text.clone(),
            ToolCallTrace {
                call_id: tc.id,
                tool_name: tc.function.name,
                arguments: orig_redacted,
                original_args: None,
                edited: false,
                output_summary: truncate_chars(&blocked_text, 500),
                status: "ok".to_string(),
                latency_ms: t0.elapsed().as_millis() as u64,
                require_approval: req_approval,
                child_trace_id: None,
                sources: Vec::new(),
                ..Default::default()
            },
            TokenUsage::default(),
            None,
        );
    }

    let mut preceded_by_live_wait = false;
    if req_approval {
        let approval_pos = format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/approval");
        let decision = match journal.lookup_approval(
            pos_ctx,
            &approval_pos,
            &tc.function.name,
            &orig_redacted,
        ) {
            ApprovalLookupOutcome::Completed(payload) => payload.decision,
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
                return (
                    tc.id.clone(),
                    error.clone(),
                    ToolCallTrace {
                        call_id: tc.id,
                        tool_name: tc.function.name,
                        arguments: orig_redacted,
                        original_args: None,
                        edited: false,
                        output_summary: truncate_chars(&error, 500),
                        status: "error".to_string(),
                        latency_ms: t0.elapsed().as_millis() as u64,
                        require_approval: true,
                        child_trace_id: None,
                        sources: Vec::new(),
                        ..Default::default()
                    },
                    TokenUsage::default(),
                    Some((RunStatus::Failed, Some(error))),
                );
            }
            ApprovalLookupOutcome::RearmPending(existing) => {
                preceded_by_live_wait = true;
                let aid = existing.approval_id.clone();
                journal
                    .mark_recovery_point(step_id, pos_ctx.step_index, false)
                    .await;
                journal.persist_active_exec_ms().await;
                let _pause_guard = ActiveTimerPauseGuard::new(
                    Some(journal.workflow_timer.clone()),
                    step_timer.cloned(),
                    current_ancestor_timers(),
                );
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
                    .await;
                let dec = params
                    .approval_broker
                    .rearm_approval(existing, tool_info.as_ref().map(|t| t.parameters.clone()))
                    .await;
                drop(_pause_guard);
                journal.workflow_timer.end_replay_pause();
                if let Some(st) = step_timer {
                    st.end_replay_pause();
                }
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                if dec.decided_by != "system:cancelled" {
                    let payload = JournalApprovalPayload {
                        approval_id: aid,
                        decision: dec.clone(),
                    };
                    journal
                        .upsert_completed(
                            &approval_pos,
                            "approval",
                            Some(&tc.function.name),
                            None,
                            &payload,
                            0,
                        )
                        .await;
                }
                dec
            }
            ApprovalLookupOutcome::RequestLive => {
                preceded_by_live_wait = true;
                journal
                    .mark_recovery_point(step_id, pos_ctx.step_index, false)
                    .await;
                journal.persist_active_exec_ms().await;
                let _pause_guard = ActiveTimerPauseGuard::new(
                    Some(journal.workflow_timer.clone()),
                    step_timer.cloned(),
                    current_ancestor_timers(),
                );
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
                    .await;
                let effective_approval_timeout = tool_info
                    .as_ref()
                    .and_then(|t| t.approval_timeout_ms)
                    .unwrap_or(params.approval_timeout_ms);
                let (aid, dec) = params
                    .approval_broker
                    .request_approval_with_position(
                        &run.trace_id,
                        &run.session_id,
                        &run.workspace_id,
                        &run.workflow_name,
                        step_id,
                        &tc.function.name,
                        orig_redacted.clone(),
                        tool_info.as_ref().map(|t| t.parameters.clone()),
                        Some(&approval_pos),
                        effective_approval_timeout,
                    )
                    .await;
                drop(_pause_guard);
                journal.workflow_timer.end_replay_pause();
                if let Some(st) = step_timer {
                    st.end_replay_pause();
                }
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                if dec.decided_by != "system:cancelled" {
                    let payload = JournalApprovalPayload {
                        approval_id: aid,
                        decision: dec.clone(),
                    };
                    journal
                        .upsert_completed(
                            &approval_pos,
                            "approval",
                            Some(&tc.function.name),
                            None,
                            &payload,
                            0,
                        )
                        .await;
                }
                dec
            }
        };
        if !decision.approved {
            let reason = decision
                .reason
                .unwrap_or_else(|| "Denied by user".to_string());
            let msg = format!("APPROVAL_DENIED: {reason}");
            let expired_abort = (decision.decided_by == "system:timeout")
                .then(|| (RunStatus::Rejected, Some(format!("Approval expired: {reason}"))));
            return (
                tc.id.clone(),
                msg.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: msg,
                    status: "rejected".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: true,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                },
                TokenUsage::default(),
                expired_abort,
            );
        }
        if let Some(edited_args) = decision.edited_args {
            orig_args = Some(std::mem::replace(&mut effective_args, edited_args));
        }
    }

    let tool_pos = format!("{attempt_prefix}/llm:r{round}/tc:{tc_idx}/tool");
    let detailed = match journal.lookup_call(
        pos_ctx,
        &tool_pos,
        "tool_call",
        Some(&tc.function.name),
        preceded_by_live_wait,
    ) {
        JournalLookupOutcome::Completed(entry) => {
            match entry
                .payload_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<JournalToolCallPayload>(s).ok())
            {
                Some(payload) => {
                    RunJournalSession::replay_recorded_sources(&payload.sources);
                    crate::registry::ToolDetailedResult {
                        outcome: payload.outcome,
                        sources: payload.sources,
                        logs: Vec::new(),
                        connection_calls: Vec::new(),
                        duration_ms: payload.duration_ms,
                        sql_trace: payload.sql_trace,
                    }
                }
                None => {
                    let err = format!(
                        "replay_diverged: Workflow diverged at {step_id} ({tool_pos}): corrupt tool_call journal payload"
                    );
                    return (
                        tc.id.clone(),
                        err.clone(),
                        ToolCallTrace {
                            call_id: tc.id,
                            tool_name: tc.function.name,
                            arguments: orig_redacted,
                            original_args: None,
                            edited: false,
                            output_summary: truncate_chars(&err, 500),
                            status: "error".to_string(),
                            latency_ms: t0.elapsed().as_millis() as u64,
                            require_approval: req_approval,
                            child_trace_id: None,
                            sources: Vec::new(),
                            ..Default::default()
                        },
                        TokenUsage::default(),
                        Some((RunStatus::Failed, Some(err))),
                    );
                }
            }
        }
        JournalLookupOutcome::Fatal(err) => {
            return (
                tc.id.clone(),
                err.clone(),
                ToolCallTrace {
                    call_id: tc.id,
                    tool_name: tc.function.name,
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err, 500),
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: req_approval,
                    child_trace_id: None,
                    sources: Vec::new(),
                    ..Default::default()
                },
                TokenUsage::default(),
                Some((RunStatus::Failed, Some(err))),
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
                .mark_recovery_point(step_id, pos_ctx.step_index, true)
                .await;
            if let Some(st) = step_timer {
                st.end_replay_pause();
            }
            let call_t0 = Instant::now();
            let allowed_secrets =
                collect_authorized_secret_keys(&params.workflow, &params.input);
            let attempt_cancel_opt = crate::registry::connections::current_step_exec_meta()
                .and_then(|m| m.cancel_token);
            let det = match params
                .registry
                .recover_a2a_tool_call(
                    &tc.function.name,
                    &recorded_task_id,
                    &effective_args,
                    &params.resolver,
                    &params.redactor,
                    attempt_cancel_opt,
                    Some(&allowed_secrets),
                )
                .await
            {
                Ok(det) => det,
                Err(err) => {
                    return (
                        tc.id.clone(),
                        err.clone(),
                        ToolCallTrace {
                            call_id: tc.id,
                            tool_name: tc.function.name,
                            arguments: orig_redacted,
                            original_args: None,
                            edited: false,
                            output_summary: truncate_chars(&err, 500),
                            status: "error".to_string(),
                            latency_ms: t0.elapsed().as_millis() as u64,
                            require_approval: req_approval,
                            child_trace_id: None,
                            sources: Vec::new(),
                            ..Default::default()
                        },
                        TokenUsage::default(),
                        Some((RunStatus::Failed, Some(err))),
                    );
                }
            };
            let active_ms = call_t0.elapsed().as_millis() as u64;
            let payload = JournalToolCallPayload {
                outcome: det.outcome.clone(),
                sources: det.sources.clone(),
                sql_trace: det.sql_trace.clone(),
                duration_ms: det.duration_ms,
            };
            journal.write_completed(&tool_pos, &payload, active_ms).await;
            det
        }
        JournalLookupOutcome::InFlightStarted(_) | JournalLookupOutcome::ExecuteLive => {
            journal
                .mark_recovery_point(step_id, pos_ctx.step_index, true)
                .await;
            if let Some(st) = step_timer {
                st.end_replay_pause();
            }
            let is_side_effect = if is_candidate_tool {
                tool_info.as_ref().is_some_and(|t| t.side_effect)
            } else {
                params
                    .registry
                    .is_side_effect_tool_call(&tc.function.name, &effective_args)
                    .await
            };
            let a2a_task_id = if !is_candidate_tool
                && params.registry.is_a2a_send_tool(&tc.function.name).await
            {
                Some(crate::registry::a2a::derive_deterministic_a2a_task_id(
                    &run.trace_id,
                    &tool_pos,
                ))
            } else {
                None
            };
            journal
                .write_started(
                    &tool_pos,
                    "tool_call",
                    Some(&tc.function.name),
                    is_side_effect,
                    a2a_task_id.as_deref(),
                )
                .await;
            let call_t0 = Instant::now();
            let allowed_secrets =
                collect_authorized_secret_keys(&params.workflow, &params.input);
            let attempt_cancel_opt = crate::registry::connections::current_step_exec_meta()
                .and_then(|m| m.cancel_token);
            let det = if is_candidate_tool {
                super::candidate_tools::execute_candidate_tool(
                    params,
                    run,
                    &tc.function.name,
                    &effective_args,
                )
                .await
            } else if is_builtin_evolve {
                super::candidate_tools::execute_builtin_evolve(
                    params,
                    run,
                    &effective_args,
                )
                .await
            } else if is_builtin_approval {
                super::approval_tools::execute_builtin_approval(
                    params,
                    run,
                    &effective_args,
                )
                .await
            } else {
                crate::registry::connections::ACTIVE_A2A_TASK_ID
                    .scope(
                        a2a_task_id,
                        params.registry.execute_tool_detailed_with_secret_scope(
                            &tc.function.name,
                            &effective_args,
                            &params.resolver,
                            &params.redactor,
                            attempt_cancel_opt,
                            Some(&allowed_secrets),
                        ),
                    )
                    .await
            };
            let active_ms = call_t0.elapsed().as_millis() as u64;
            let payload = JournalToolCallPayload {
                outcome: det.outcome.clone(),
                sources: det.sources.clone(),
                sql_trace: det.sql_trace.clone(),
                duration_ms: det.duration_ms,
            };
            journal.write_completed(&tool_pos, &payload, active_ms).await;
            det
        }
    };
    let outcome = detailed.outcome;
    let sources = detailed.sources;
    let sql_trace = detailed.sql_trace;
    let mut ok = outcome.is_ok();
    let mut text = params.redactor.redact_str(&outcome.into_tool_content());
    if ok {
        if let Some(out_schema) =
            should_validate_tool_output_schema(tool_info.as_ref(), &effective_args)
        {
            if let Err(violation) =
                validate_tool_output_against_schema(&tc.function.name, out_schema, &text)
            {
                ok = false;
                text = format!("ERROR: {violation}");
            }
        }
    }
    let retrieval_empty =
        classify_retrieval_empty(&tc.function.name, tool_info.as_ref(), ok, &text);
    if ok {
        maybe_record_eval_sql_rows(tool_info.as_ref(), &text);
    }
    let (executed_sql, limit_applied, row_count, result_preview) = match sql_trace {
        Some(st) => (st.executed_sql, st.limit_applied, st.row_count, st.result_preview),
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
    (
        tc.id.clone(),
        text.clone(),
        ToolCallTrace {
            call_id: tc.id,
            tool_name: tc.function.name,
            arguments,
            original_args,
            edited: was_edited,
            output_summary: truncate_chars(&text, 500),
            status: if ok { "ok" } else { "error" }.to_string(),
            latency_ms: t0.elapsed().as_millis() as u64,
            require_approval: req_approval,
            child_trace_id: None,
            sources: if ok { sources } else { Vec::new() },
            executed_sql,
            limit_applied,
            row_count,
            result_preview,
            retrieval_empty,
        },
        TokenUsage::default(),
        None,
    )
}
