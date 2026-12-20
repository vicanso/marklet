use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::config::template::{expand_prompt_partials_with_home, render_string_with_scope, TemplateScope};
use crate::config::workflow::{
    parse_input_step_timeout, parse_step_timeout, StepDefinition, StepType,
};
use crate::llm::TokenUsage;
use crate::testing::TestMockOutcome;

use super::super::approval::HumanInputOutcome;
use super::super::events::{CitationRecord, RunRecord, RunStatus, ToolCallTrace};
use super::super::journal::{
    HumanInputLookupOutcome, JournalHumanInputPayload, RunJournalSession, StepPositionContext,
};
use super::super::recovery::{ActiveTimerPauseGuard, PausableActiveTimer};
use super::budget_and_input::{
    current_ancestor_timers, current_eval_sandbox, current_test_sandbox, is_cancelled,
    wait_cancelled, ExecuteRunParams,
};
use super::control_and_state::AttemptOutcome;
use super::llm_exec::execute_llm_attempt;
use super::tool_and_subworkflow::{execute_tool_attempt, execute_workflow_attempt};

fn validate_sandbox_input_value(
    form_schema: &serde_json::Value,
    val: serde_json::Value,
    summary: &str,
    redactor: &crate::config::secrets::SecretRedactor,
) -> AttemptOutcome {
    match crate::config::schema_cache::cached_validator(form_schema) {
        Err(e) => AttemptOutcome::FatalFailure {
            error: format!("invalid form_schema: {e}"),
            input_summary: Some(summary.to_string()),
            output_text: String::new(),
            output_json: None,
            branch_decision: None,
            reasoning_text: None,
            child_meta: None,
        },
        Ok(validator) => {
            let errs: Vec<String> = validator
                .iter_errors(&val)
                .map(|e| format!("{} ({})", e, e.instance_path()))
                .collect();
            if !errs.is_empty() {
                AttemptOutcome::FatalFailure {
                    error: format!("human_input form_schema violation: {}", errs.join("; ")),
                    input_summary: Some(summary.to_string()),
                    output_text: String::new(),
                    output_json: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                }
            } else {
                let json_str =
                    redactor.redact_str(&serde_json::to_string(&val).unwrap_or_default());
                AttemptOutcome::Completed {
                    output_text: json_str,
                    output_json: Some(val.clone()),
                    ctx_parsed: Some(val),
                    input_summary: Some(summary.to_string()),
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                }
            }
        }
    }
}

async fn execute_input_step(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
) -> AttemptOutcome {
    let Some(form_schema) = step_def.form_schema.clone() else {
        return AttemptOutcome::FatalFailure {
            error: format!("Human input step `{}` is missing form_schema", step_def.id),
            input_summary: None,
            output_text: String::new(),
            output_json: None,
            branch_decision: None,
            reasoning_text: None,
            child_meta: None,
        };
    };

    let timeout_ms = match step_def
        .timeout
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => match parse_input_step_timeout(t) {
            Ok((_, ms)) => ms,
            Err(e) => {
                return AttemptOutcome::FatalFailure {
                    error: format!("Invalid timeout on input step `{}`: {e}", step_def.id),
                    input_summary: None,
                    output_text: String::new(),
                    output_json: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                };
            }
        },
        None => params.approval_timeout_ms,
    };

    let rendered_prompt = match params
        .workflow
        .prompts
        .get(&step_def.id)
        .map(|s| s.template.trim())
        .filter(|t| !t.is_empty())
    {
        None => None,
        Some(tpl) => match expand_prompt_partials_with_home(
            tpl,
            Path::new(&params.workspace.path),
            Some(params.resolver.marklet_home()),
        )
            .map_err(|e| e.to_string())
            .and_then(|expanded| render_string_with_scope(&expanded, scope).map_err(|e| e.to_string()))
        {
            Ok(rendered) => {
                let redacted = params.redactor.redact_str(&rendered);
                if redacted.trim().is_empty() {
                    None
                } else {
                    Some(redacted)
                }
            }
            Err(err) => {
                return AttemptOutcome::FatalFailure {
                    error: err,
                    input_summary: None,
                    output_text: String::new(),
                    output_json: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                };
            }
        },
    };

    let summary = format!("human_input `{}` (timeout={}ms)", step_def.id, timeout_ms);
    if let Some(sb) = current_test_sandbox() {
        let step_key = if params.depth == 0 {
            step_def.id.clone()
        } else {
            format!("{}/{}", params.workflow.name, step_def.id)
        };
        return match sb.next_step_mock(&step_key) {
            None => AttemptOutcome::FatalFailure {
                error: format!(
                    "unmocked_input_step: input step `{step_key}` is not mocked in case `{}`",
                    sb.case_name
                ),
                input_summary: Some(summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            },
            Some(TestMockOutcome::Error(err)) => AttemptOutcome::RetryableFailure {
                error: err,
                input_summary: Some(summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            },
            Some(TestMockOutcome::Output(val)) => {
                validate_sandbox_input_value(&form_schema, val, &summary, &params.redactor)
            }
        };
    }

    if let Some(eb) = current_eval_sandbox() {
        return match eb.get_input(&params.workflow.name, params.depth, &step_def.id) {
            None => AttemptOutcome::FatalFailure {
                error: format!(
                    "eval_input_required: human input step `{}` is missing from case.inputs",
                    step_def.id
                ),
                input_summary: Some(summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            },
            Some(val) => validate_sandbox_input_value(&form_schema, val, &summary, &params.redactor),
        };
    }

    let pos_key = format!("{}/input", pos_ctx.attempt_prefix(1));
    let outcome = match journal.lookup_human_input(pos_ctx, &pos_key) {
        HumanInputLookupOutcome::Completed(payload) => payload.outcome,
        HumanInputLookupOutcome::Diverged(err) => {
            return AttemptOutcome::Aborted {
                status: RunStatus::Failed,
                error: Some(err),
                input_summary: Some(summary),
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
                output_text: String::new(),
                output_json: None,
            };
        }
        HumanInputLookupOutcome::RearmPending(existing) => {
            let req_id = existing.request_id.clone();
            journal
                .mark_recovery_point(&step_def.id, pos_ctx.step_index, false)
                .await;
            journal.persist_active_exec_ms().await;
            let _pause_guard = ActiveTimerPauseGuard::new(
                Some(journal.workflow_timer.clone()),
                None,
                current_ancestor_timers(),
            );
            let _ = params
                .store
                .update_run_status(&run_seed.trace_id, RunStatus::WaitingInput)
                .await;
            let res = tokio::select! {
                _ = wait_cancelled(&params.cancel_token) => HumanInputOutcome::Cancelled,
                r = params.approval_broker.human_inputs.rearm_input(existing) => r,
            };
            drop(_pause_guard);
            journal.workflow_timer.end_replay_pause();
            let _ = params
                .store
                .update_run_status(&run_seed.trace_id, RunStatus::Running)
                .await;
            if !matches!(res, HumanInputOutcome::Cancelled) {
                let payload = JournalHumanInputPayload {
                    request_id: req_id,
                    outcome: res.clone(),
                };
                journal
                    .upsert_completed(&pos_key, "human_input", None, None, &payload, 0)
                    .await;
            }
            res
        }
        HumanInputLookupOutcome::RequestLive => {
            journal
                .mark_recovery_point(&step_def.id, pos_ctx.step_index, false)
                .await;
            journal.persist_active_exec_ms().await;
            let _pause_guard = ActiveTimerPauseGuard::new(
                Some(journal.workflow_timer.clone()),
                None,
                current_ancestor_timers(),
            );
            let _ = params
                .store
                .update_run_status(&run_seed.trace_id, RunStatus::WaitingInput)
                .await;
            let (req_id, res) = tokio::select! {
                _ = wait_cancelled(&params.cancel_token) => (String::new(), HumanInputOutcome::Cancelled),
                r = params.approval_broker.human_inputs.request_input_with_position(
                    &run_seed.trace_id,
                    &run_seed.session_id,
                    &run_seed.workspace_id,
                    &run_seed.workflow_name,
                    &step_def.id,
                    &pos_key,
                    form_schema,
                    rendered_prompt,
                    timeout_ms,
                ) => r,
            };
            drop(_pause_guard);
            journal.workflow_timer.end_replay_pause();
            let _ = params
                .store
                .update_run_status(&run_seed.trace_id, RunStatus::Running)
                .await;
            if !matches!(res, HumanInputOutcome::Cancelled) {
                let payload = JournalHumanInputPayload {
                    request_id: req_id,
                    outcome: res.clone(),
                };
                journal
                    .upsert_completed(&pos_key, "human_input", None, None, &payload, 0)
                    .await;
            }
            res
        }
    };

    match outcome {
        HumanInputOutcome::Cancelled => {
            params
                .approval_broker
                .human_inputs
                .cancel_for_trace(&run_seed.trace_id)
                .await;
            AttemptOutcome::Aborted {
                status: RunStatus::Cancelled,
                error: Some("Cancelled by user".to_string()),
                input_summary: Some(summary),
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
                output_text: String::new(),
                output_json: None,
            }
        }
        HumanInputOutcome::TimedOut => AttemptOutcome::FatalFailure {
            error: format!(
                "human_input_timeout: Step `{}` timed out after {}ms waiting for input",
                step_def.id, timeout_ms
            ),
            input_summary: Some(summary),
            output_text: String::new(),
            output_json: None,
            branch_decision: None,
            reasoning_text: None,
            child_meta: None,
        },
        HumanInputOutcome::Submitted(values) => {
            let output_text = serde_json::to_string(&values).unwrap_or_else(|_| "{}".to_string());
            AttemptOutcome::Completed {
                output_text,
                output_json: Some(values.clone()),
                ctx_parsed: Some(values),
                input_summary: Some(summary),
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_action_with_retry(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
    model_name: Option<&str>,
    call_id_prefix: &str,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
) -> (
    AttemptOutcome,
    u32,
    Vec<ToolCallTrace>,
    Vec<CitationRecord>,
    TokenUsage,
    TokenUsage,
) {
    if step_def.step_type == StepType::Input {
        let outcome = execute_input_step(params, run_seed, step_def, scope, journal, pos_ctx).await;
        return (
            outcome,
            1,
            Vec::new(),
            Vec::new(),
            TokenUsage::default(),
            TokenUsage::default(),
        );
    }
    let max_attempts = step_def
        .retry
        .as_ref()
        .map(|r| r.max_attempts.clamp(1, 10) as u32)
        .unwrap_or(1);
    let backoff_ms = step_def
        .retry
        .as_ref()
        .and_then(|r| r.backoff_ms().ok())
        .unwrap_or(1_000);
    let timeout_str_opt = step_def
        .timeout
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let timeout_ms_opt = timeout_str_opt
        .and_then(|t| parse_step_timeout(t).ok())
        .map(|(_, ms)| ms);

    let mut all_tool_calls = Vec::new();
    let mut total_usage = TokenUsage::default();
    let mut total_run_delta = TokenUsage::default();
    let mut attempts_done = 0u32;

    for attempt in 1..=max_attempts {
        if is_cancelled(&params.cancel_token) {
            return (
                AttemptOutcome::Aborted {
                    status: RunStatus::Cancelled,
                    error: Some("Cancelled by user".to_string()),
                    input_summary: None,
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                    output_text: String::new(),
                    output_json: None,
                },
                attempts_done.max(1),
                all_tool_calls,
                Vec::new(),
                total_usage,
                total_run_delta,
            );
        }
        attempts_done = attempt;

        let attempt_prefix = pos_ctx.attempt_prefix(attempt);
        let initial_attempt_ms = journal.sum_attempt_active_ms(&attempt_prefix);
        let step_active_timer =
            PausableActiveTimer::new(initial_attempt_ms, journal.is_replaying_before_live());
        let attempt_cancel = params
            .cancel_token
            .as_ref()
            .map(CancellationToken::child_token)
            .unwrap_or_default();
        let step_timed_out = Arc::new(AtomicBool::new(false));
        let timeout_handle = timeout_ms_opt.map(|ms| {
            step_active_timer.spawn_watchdog(ms, attempt_cancel.clone(), step_timed_out.clone())
        });

        let attempt_cancel_opt = Some(attempt_cancel.clone());
        let attempt_call_id = if max_attempts > 1 {
            format!("{call_id_prefix}_a{attempt}")
        } else {
            call_id_prefix.to_string()
        };

        let step_exec_meta = crate::registry::connections::StepExecMeta {
            trace_id: run_seed.trace_id.clone(),
            session_id: run_seed.session_id.clone(),
            step_id: step_def.id.clone(),
            attempt,
            cancel_token: attempt_cancel_opt.clone(),
            events_tx: Some(params.events_tx.clone()),
            step_timeout_ms: timeout_ms_opt,
        };
        let mut attempt_run_delta = TokenUsage::default();
        let res = crate::registry::connections::ACTIVE_STEP_EXEC_META
            .scope(step_exec_meta, async {
                match step_def.step_type {
                    StepType::Tool => {
                        Box::pin(execute_tool_attempt(
                            params,
                            run_seed,
                            step_def,
                            scope,
                            attempt_call_id,
                            &attempt_cancel_opt,
                            journal,
                            pos_ctx,
                            &attempt_prefix,
                            Some(&step_active_timer),
                        ))
                        .await
                    }
                    StepType::Llm => {
                        Box::pin(execute_llm_attempt(
                            params,
                            run_seed,
                            &mut attempt_run_delta,
                            step_def,
                            scope,
                            model_name,
                            &attempt_cancel_opt,
                            journal,
                            pos_ctx,
                            &attempt_prefix,
                            Some(&step_active_timer),
                        ))
                        .await
                    }
                    StepType::Workflow => {
                        Box::pin(execute_workflow_attempt(
                            params,
                            run_seed,
                            step_def,
                            scope,
                            &attempt_cancel_opt,
                            journal,
                            pos_ctx,
                            &attempt_prefix,
                            Some(&step_active_timer),
                        ))
                        .await
                    }
                    StepType::Input | StepType::Branch | StepType::End => {
                        unreachable!("non-retryable step types handled before retry loop")
                    }
                }
            })
            .await;

        if let Some(handle) = timeout_handle {
            handle.abort();
        }

        all_tool_calls.extend(res.tool_calls);
        let attempt_citations = res.citations;
        total_usage.add(&res.token_usage);
        total_run_delta.add(&attempt_run_delta);

        // Normalize parent cancellation vs per-attempt timeout.
        let outcome = if is_cancelled(&params.cancel_token) {
            AttemptOutcome::Aborted {
                status: RunStatus::Cancelled,
                error: Some("Cancelled by user".to_string()),
                input_summary: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
                output_text: String::new(),
                output_json: None,
            }
        } else if step_timed_out.load(Ordering::SeqCst)
            && !matches!(res.outcome, AttemptOutcome::Completed { .. })
        {
            let msg = format!(
                "step_timeout: Step `{}` timed out after {}",
                step_def.id,
                timeout_str_opt.unwrap_or("configured limit")
            );
            AttemptOutcome::RetryableFailure {
                error: msg,
                input_summary: None,
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text: None,
                child_meta: None,
            }
        } else {
            res.outcome
        };

        match outcome {
            AttemptOutcome::Completed { .. }
            | AttemptOutcome::Aborted { .. }
            | AttemptOutcome::FatalFailure { .. } => {
                return (
                    outcome,
                    attempts_done,
                    all_tool_calls,
                    attempt_citations,
                    total_usage,
                    total_run_delta,
                );
            }
            AttemptOutcome::RetryableFailure { .. } => {
                if attempt >= max_attempts {
                    return (
                        outcome,
                        attempts_done,
                        all_tool_calls,
                        attempt_citations,
                        total_usage,
                        total_run_delta,
                    );
                }
                let next_prefix = pos_ctx.attempt_prefix(attempt + 1);
                if backoff_ms > 0 && !journal.has_entries_for_prefix(&next_prefix) {
                    let interrupted = tokio::select! {
                        _ = wait_cancelled(&params.cancel_token) => true,
                        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => false,
                    };
                    if interrupted {
                        return (
                            AttemptOutcome::Aborted {
                                status: RunStatus::Cancelled,
                                error: Some("Cancelled by user".to_string()),
                                input_summary: None,
                                branch_decision: None,
                                reasoning_text: None,
                                child_meta: None,
                                output_text: String::new(),
                                output_json: None,
                            },
                            attempts_done,
                            all_tool_calls,
                            Vec::new(),
                            total_usage,
                            total_run_delta,
                        );
                    }
                }
            }
        }
    }

    unreachable!("retry loop always returns")
}
