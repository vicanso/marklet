use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use futures::future::join_all;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::template::{expand_prompt_partials_with_home, render_string_with_scope, TemplateScope};
use crate::config::workflow::StepDefinition;
use crate::config::workspace::resolve_effective_token_budget;
use crate::llm::{
    build_provider, complete_with_structured_fallback, ChatMessage, LlmCompletionResponse,
    TokenUsage,
};
use crate::registry::bash::truncate_chars;

use super::super::events::{RunEvent, RunRecord, RunStatus, ToolCallTrace};
use super::super::journal::{JournalLookupOutcome, RunJournalSession, StepPositionContext};
use super::super::recovery::PausableActiveTimer;
use super::budget_and_input::{
    check_workflow_token_budget, current_eval_sandbox, current_test_sandbox, is_cancelled,
    is_test_isolation_error, resolve_step_llm_model, wait_cancelled, ExecuteRunParams,
};
use super::citations::{verify_step_citations, CITATION_SYSTEM_PROMPT};
use super::control_and_state::{AttemptOutcome, AttemptResult};
use super::llm_tools::{
    build_mocked_llm_attempt_result, collect_llm_step_tools, execute_llm_tool_call,
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_llm_attempt(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    run_token_delta: &mut TokenUsage,
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
    model_name: Option<&str>,
    attempt_cancel: &Option<CancellationToken>,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
    attempt_prefix: &str,
    step_timer: Option<&Arc<PausableActiveTimer>>,
) -> AttemptResult {
    let mut local_run = run_seed.clone();
    let run = &mut local_run;

    let prompt_tpl = params
        .workflow
        .prompts
        .get(&step_def.id)
        .map(|p| p.template.as_str())
        .unwrap_or("");
    let rendered_prompt_res = expand_prompt_partials_with_home(
        prompt_tpl,
        Path::new(&params.workspace.path),
        Some(params.resolver.marklet_home()),
    )
        .map_err(|e| e.to_string())
        .and_then(|expanded| render_string_with_scope(&expanded, scope).map_err(|e| e.to_string()));

    if let Some(sb) = current_test_sandbox() {
        let step_key = if params.depth == 0 {
            step_def.id.clone()
        } else {
            format!("{}/{}", params.workflow.name, step_def.id)
        };
        let summary = rendered_prompt_res
            .as_ref()
            .map(|p| params.redactor.redact_str(&truncate_chars(p, 400)))
            .unwrap_or_default();
        if let Some(mock_outcome) = sb.next_step_mock(&step_key) {
            return build_mocked_llm_attempt_result(
                mock_outcome,
                step_def,
                summary,
                &params.redactor,
            );
        }
        if !sb.allow_real_llm {
            return AttemptResult {
                outcome: AttemptOutcome::FatalFailure {
                    error: format!(
                        "unmocked_llm_step: llm step `{step_key}` is not mocked in case `{}`",
                        sb.case_name
                    ),
                    input_summary: Some(summary),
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
    }

    let eval_override = current_eval_sandbox().and_then(|eb| eb.model_override.clone());
    let Some(m_name) = eval_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| model_name.map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| {
            resolve_step_llm_model(step_def, &params.workflow, params.default_model.as_deref())
        })
    else {
        return AttemptResult {
            outcome: AttemptOutcome::FatalFailure {
                error: format!("Step `{}` has no resolved model", step_def.id),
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
    };
    let model_cfg = params.models.get(m_name).cloned();
    let (m_cfg, rendered_prompt) = match (model_cfg, rendered_prompt_res) {
        (None, _) => {
            return AttemptResult {
                outcome: AttemptOutcome::FatalFailure {
                    error: format!("Model `{m_name}` is not configured"),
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
        (_, Err(e)) => {
            return AttemptResult {
                outcome: AttemptOutcome::FatalFailure {
                    error: e.to_string(),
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
        (Some(cfg), Ok(prompt)) => (cfg, prompt),
    };

    let input_summary = params
        .redactor
        .redact_str(&truncate_chars(&rendered_prompt, 400));

    let provider = match build_provider(&m_cfg, &params.resolver, &params.redactor) {
        Ok(p) => p,
        Err(e) => {
            return AttemptResult {
                outcome: AttemptOutcome::RetryableFailure {
                    error: e.to_string(),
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
    };

    let (allowed_tools, wf_tool_map) = match collect_llm_step_tools(params, step_def).await {
        Ok(pair) => pair,
        Err(err) => {
            return AttemptResult {
                outcome: AttemptOutcome::FatalFailure {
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
            };
        }
    };

    let temp = step_def.temperature.or(m_cfg.temperature).unwrap_or_else(|| {
        if step_def.output_schema.is_some() {
            0.0
        } else {
            0.3
        }
    });
    let mut messages = Vec::new();
    if step_def.citations.is_some() {
        messages.push(ChatMessage::system(CITATION_SYSTEM_PROMPT));
    }
    messages.push(ChatMessage::user(rendered_prompt));
    let mut final_text = String::new();
    let mut step_failed: Option<String> = None;
    let mut step_cancelled = false;
    let mut aborted_outcome: Option<(RunStatus, Option<String>)> = None;
    let mut reasoning_parts: Vec<String> = Vec::new();
    let mut attempt_tool_calls: Vec<ToolCallTrace> = Vec::new();
    let mut attempt_usage = TokenUsage::default();

    let max_rounds = params.workflow.max_tool_steps.max(1);
    for round in 0..=max_rounds {
        if is_cancelled(attempt_cancel) {
            step_cancelled = true;
            break;
        }
        if let Some(eb) = current_eval_sandbox() {
            if let Err(msg) = eb.check_token_cap() {
                step_failed = Some(msg);
                break;
            }
        } else {
            let ws_cfg = params.registry.workspace_config().await;
            if let Some((budget, _)) = resolve_effective_token_budget(&params.workflow, &ws_cfg) {
                let sb_opt = current_test_sandbox();
                let budget_store = match &sb_opt {
                    Some(sb) if sb.allow_real_llm => sb.persistent_store.as_ref(),
                    _ => params.store.as_ref(),
                };
                if let Err(msg) = check_workflow_token_budget(
                    budget_store,
                    &run.workspace_id,
                    &run.workflow_name,
                    budget,
                    Some(&run.trace_id),
                    run.total_tokens.total_tokens,
                )
                .await
                {
                    step_failed = Some(msg);
                    break;
                }
            }
        }
        let is_final_wrapup = round == max_rounds;
        let active_tools = if step_def.output_schema.is_some() {
            Vec::new()
        } else {
            allowed_tools.clone()
        };

        let llm_pos = format!("{attempt_prefix}/llm:r{round}");
        let comp_res_opt: Option<Result<LlmCompletionResponse, String>> = match journal.lookup_call(
            pos_ctx,
            &llm_pos,
            "llm_turn",
            None,
            false,
        ) {
            JournalLookupOutcome::Completed(entry) => {
                match entry
                    .payload_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<LlmCompletionResponse>(s).ok())
                {
                    Some(resp) => Some(Ok(resp)),
                    None => {
                        aborted_outcome = Some((
                            RunStatus::Failed,
                            Some(format!(
                                "replay_diverged: Workflow diverged at {} ({llm_pos}): corrupt llm_turn journal payload",
                                step_def.id
                            )),
                        ));
                        break;
                    }
                }
            }
            JournalLookupOutcome::Fatal(err) => {
                aborted_outcome = Some((RunStatus::Failed, Some(err)));
                break;
            }
            JournalLookupOutcome::InFlightStarted(_) | JournalLookupOutcome::ExecuteLive => {
                journal
                    .mark_recovery_point(&step_def.id, pos_ctx.step_index, true)
                    .await;
                if let Some(st) = step_timer {
                    st.end_replay_pause();
                }
                journal
                    .write_started(&llm_pos, "llm_turn", None, false, None)
                    .await;
                let turn_t0 = Instant::now();
                let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<String>();
                let events_clone = params.events_tx.clone();
                let trace_id_c = run.trace_id.clone();
                let session_id_c = run.session_id.clone();
                let step_id_c = step_def.id.clone();
                let redactor_c = params.redactor.clone();

                let fwd_handle = tokio::spawn(async move {
                    while let Some(chunk) = delta_rx.recv().await {
                        let _ = events_clone.send(RunEvent::StepStreamDelta {
                            trace_id: trace_id_c.clone(),
                            session_id: session_id_c.clone(),
                            step_id: step_id_c.clone(),
                            delta: redactor_c.redact_str(&chunk),
                        });
                    }
                });

                let comp_opt = tokio::select! {
                    _ = wait_cancelled(attempt_cancel) => None,
                    res = complete_with_structured_fallback(
                        provider.as_ref(),
                        &m_cfg,
                        messages.clone(),
                        active_tools,
                        is_final_wrapup,
                        step_def.output_schema.as_ref(),
                        temp,
                        Some(delta_tx),
                    ) => Some(res),
                };

                let _ = fwd_handle.await;

                match comp_opt {
                    None => None,
                    Some(Ok(resp)) => {
                        let active_ms = turn_t0.elapsed().as_millis() as u64;
                        journal.write_completed(&llm_pos, &resp, active_ms).await;
                        Some(Ok(resp))
                    }
                    Some(Err(e)) => Some(Err(e.to_string())),
                }
            }
        };

        let Some(comp_res) = comp_res_opt else {
            step_cancelled = true;
            break;
        };

        match comp_res {
            Err(e) => {
                step_failed = Some(e);
                break;
            }
            Ok(resp) => {
                attempt_usage.add(&resp.usage);
                run.total_tokens.add(&resp.usage);
                run_token_delta.add(&resp.usage);
                if resp.usage.total_tokens > 0 {
                    if let Some(eb) = current_eval_sandbox() {
                        eb.record_tokens(resp.usage.total_tokens);
                    } else if let Some(sb) = current_test_sandbox() {
                        if sb.allow_real_llm {
                            let _ = sb
                                .persistent_store
                                .record_test_token_usage(
                                    &run.workspace_id,
                                    &run.workflow_name,
                                    resp.usage.total_tokens,
                                    &run.started_at,
                                )
                                .await;
                        }
                    }
                }
                if let Some(rc) = resp.reasoning_content.as_deref() {
                    let trimmed = rc.trim();
                    if !trimmed.is_empty() {
                        reasoning_parts.push(trimmed.to_string());
                    }
                }

                if resp.tool_calls.is_empty() || step_def.output_schema.is_some() {
                    final_text = params.redactor.redact_str(&resp.content);
                    break;
                }

                if is_final_wrapup {
                    if !resp.content.trim().is_empty() {
                        final_text = params.redactor.redact_str(&resp.content);
                    } else {
                        step_failed = Some(format!(
                            "Exceeded max_tool_steps ({max_rounds}) in LLM step `{}`",
                            step_def.id
                        ));
                    }
                    break;
                }

                messages.push(ChatMessage {
                    role: "assistant".to_string(),
                    content: if resp.content.is_empty() {
                        None
                    } else {
                        Some(resp.content.clone())
                    },
                    tool_calls: Some(resp.tool_calls.clone()),
                    tool_call_id: None,
                });

                let futs = resp.tool_calls.iter().enumerate().map(|(tc_idx, tc)| {
                    execute_llm_tool_call(
                        params,
                        run,
                        step_def,
                        &wf_tool_map,
                        attempt_cancel,
                        journal,
                        pos_ctx,
                        attempt_prefix,
                        round,
                        tc_idx,
                        step_timer,
                        tc.clone(),
                    )
                });

                let results_opt = tokio::select! {
                    _ = wait_cancelled(attempt_cancel) => None,
                    r = join_all(futs) => Some(r),
                };
                let Some(results) = results_opt else {
                    let _ = params
                        .store
                        .update_run_status(&run.trace_id, RunStatus::Running)
                        .await;
                    params.approval_broker.cancel_for_trace(&run.trace_id).await;
                    step_cancelled = true;
                    break;
                };
                for (call_id, content, trace_entry, wf_tokens, aborted) in results {
                    run.total_tokens.add(&wf_tokens);
                    run_token_delta.add(&wf_tokens);
                    attempt_tool_calls.push(trace_entry);
                    messages.push(ChatMessage::tool(call_id, content));
                    if aborted_outcome.is_none() && aborted.is_some() {
                        aborted_outcome = aborted;
                    }
                }
                if aborted_outcome.is_some() {
                    break;
                }
                if round + 1 == max_rounds && !allowed_tools.is_empty() {
                    messages.push(ChatMessage::user(format!(
                        "已达到当前步骤的最大工具调用轮数上限（{max_rounds} 轮）。请停止继续调用任何工具，直接基于上述已获取的工具结果进行完整、准确的总结输出；如有未覆盖到的部分请明确说明。"
                    )));
                }
            }
        }
    }

    let reasoning_text = if reasoning_parts.is_empty() {
        None
    } else {
        Some(params.redactor.redact_str(&reasoning_parts.join("\n\n")))
    };

    let mut step_citations = Vec::new();
    let outcome = if let Some((st, err)) = aborted_outcome {
        if st == RunStatus::Failed && err.as_deref().is_some_and(is_test_isolation_error) {
            AttemptOutcome::FatalFailure {
                error: err.unwrap_or_default(),
                input_summary: Some(input_summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text,
                child_meta: None,
            }
        } else {
            AttemptOutcome::Aborted {
                status: st,
                error: err,
                input_summary: Some(input_summary),
                branch_decision: None,
                reasoning_text,
                child_meta: None,
                output_text: String::new(),
                output_json: None,
            }
        }
    } else if step_cancelled {
        AttemptOutcome::Aborted {
            status: RunStatus::Cancelled,
            error: Some("Cancelled by user".to_string()),
            input_summary: Some(input_summary),
            branch_decision: None,
            reasoning_text,
            child_meta: None,
            output_text: String::new(),
            output_json: None,
        }
    } else if let Some(err) = step_failed {
        if err.starts_with("eval_token_cap_exceeded:") {
            AttemptOutcome::FatalFailure {
                error: err,
                input_summary: Some(input_summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text,
                child_meta: None,
            }
        } else {
            AttemptOutcome::RetryableFailure {
                error: err,
                input_summary: Some(input_summary),
                output_text: String::new(),
                output_json: None,
                branch_decision: None,
                reasoning_text,
                child_meta: None,
            }
        }
    } else {
        let parsed_json = serde_json::from_str::<Value>(&final_text).ok();
        match verify_step_citations(
            step_def,
            &final_text,
            parsed_json.as_ref(),
            &attempt_tool_calls,
        ) {
            Ok(cits) => {
                step_citations = cits;
                AttemptOutcome::Completed {
                    output_text: final_text,
                    output_json: parsed_json,
                    ctx_parsed: None,
                    input_summary: Some(input_summary),
                    branch_decision: None,
                    reasoning_text,
                    child_meta: None,
                }
            }
            Err((err_msg, cits)) => {
                step_citations = cits;
                AttemptOutcome::RetryableFailure {
                    error: err_msg,
                    input_summary: Some(input_summary),
                    output_text: final_text,
                    output_json: parsed_json,
                    branch_decision: None,
                    reasoning_text,
                    child_meta: None,
                }
            }
        }
    };

    AttemptResult {
        outcome,
        tool_calls: attempt_tool_calls,
        citations: step_citations,
        token_usage: attempt_usage,
    }
}
