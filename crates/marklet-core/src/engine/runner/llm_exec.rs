use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::attachments::{
    decode_data_uri_image, has_data_image_prefix, is_spooled_attachment_path,
    validate_image_bytes, MAX_IMAGE_BYTES,
};
use crate::config::connections::{
    expand_tilde_path, load_connections_yaml, ConnectionConfig, ConnectionKind,
};
use crate::config::template::{expand_prompt_partials_with_home, render_string_with_scope, TemplateScope};
use crate::config::workflow::StepDefinition;
use crate::config::workspace::resolve_effective_token_budget;
use crate::llm::{
    build_active_provider, complete_with_structured_fallback, ChatMessage, ImageAttachment,
    LlmCompletionResponse, TokenUsage,
};
use crate::registry::bash::truncate_chars;
use crate::registry::connections::{
    files::read_files_connection_raw_bytes, RunSourceSession, SourceRecord,
};

use super::super::events::{RunEvent, RunRecord, RunStatus, ToolCallTrace};
use super::super::journal::{JournalLookupOutcome, RunJournalSession, StepPositionContext};
use super::super::recovery::PausableActiveTimer;
use super::budget_and_input::{
    check_workflow_token_budget_at, current_eval_sandbox, current_test_sandbox, is_cancelled,
    is_test_isolation_error, resolve_step_llm_model, wait_cancelled, ExecuteRunParams,
};
use super::call_exit::{build_mocked_llm_attempt_result, RunCallScope, StepCallExit};
use super::citations::{verify_step_citations, CITATION_SYSTEM_PROMPT};
use super::control_and_state::{AttemptOutcome, AttemptResult};

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_llm_attempt(
    params: &ExecuteRunParams,
    run_scope: &RunCallScope,
    step_exit: &StepCallExit<'_>,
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

    let resolved_images_res = if rendered_prompt_res.is_ok() {
        resolve_step_images(params, run, step_def, scope, run_scope.source_session())
    } else {
        Ok(Vec::new())
    };

    if let Some(err) = resolved_images_res.as_ref().err() {
        let summary = rendered_prompt_res
            .as_ref()
            .map(|p| params.redactor.redact_str(&truncate_chars(p, 400)))
            .unwrap_or_default();
        return AttemptResult {
            outcome: AttemptOutcome::FatalFailure {
                error: err.clone(),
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
    let resolved_images = resolved_images_res.unwrap_or_default();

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
                run_scope.source_session(),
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

    let provider = match build_active_provider(m_name, &m_cfg, &params.resolver, &params.redactor) {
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

    let catalog = match step_exit.prepare_llm_callables().await {
        Ok(cat) => cat,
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
    messages.push(ChatMessage::user_with_images(rendered_prompt, resolved_images));
    let mut final_text = String::new();
    let mut step_failed: Option<String> = None;
    let mut step_cancelled = false;
    let mut aborted_outcome: Option<(RunStatus, Option<String>)> = None;
    let mut reasoning_parts: Vec<String> = Vec::new();
    let mut attempt_tool_calls: Vec<ToolCallTrace> = Vec::new();
    let mut attempt_usage = TokenUsage::default();
    let mut last_token_calibration: Option<(u64, u64)> = None;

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
                if let Err(msg) = check_workflow_token_budget_at(
                    budget_store,
                    &run.workspace_id,
                    &run.workflow_name,
                    budget,
                    Some(&run.trace_id),
                    run.total_tokens.total_tokens,
                    run_scope.reference_now_utc().unwrap_or_else(Utc::now),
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
            catalog.tools.clone()
        };

        let (compacted_msgs, did_compact) =
            crate::llm::compaction::maybe_proactively_compact_messages(
                &messages,
                &active_tools,
                &m_cfg,
                last_token_calibration,
            );
        if did_compact {
            messages = compacted_msgs;
        }
        let round_estimated_tokens =
            crate::llm::compaction::estimate_request_tokens(&messages, &active_tools);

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
                if resp.usage.prompt_tokens > 0 && round_estimated_tokens > 0 {
                    last_token_calibration =
                        Some((resp.usage.prompt_tokens, round_estimated_tokens));
                }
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
                    images: Vec::new(),
                    tool_calls: Some(resp.tool_calls.clone()),
                    tool_call_id: None,
                });

                let round_exit = step_exit.llm_round(&catalog, round);
                let futs = resp.tool_calls.iter().enumerate().map(|(tc_idx, tc)| {
                    round_exit.invoke_tool_call(run, tc_idx, tc.clone())
                });
                let results = join_all(futs).await;
                for outcome in results {
                    run.total_tokens.add(&outcome.wf_tokens);
                    run_token_delta.add(&outcome.wf_tokens);
                    if let Some(trace_entry) = outcome.trace_entry {
                        attempt_tool_calls.push(trace_entry);
                    }
                    messages.push(ChatMessage::tool(outcome.call_id, outcome.content));
                    if aborted_outcome.is_none()
                        && let Some(ab) = outcome.aborted
                    {
                        aborted_outcome = Some((ab.status, ab.error));
                    }
                }
                if is_cancelled(attempt_cancel) {
                    if is_cancelled(&params.cancel_token) {
                        let _ = params
                            .store
                            .update_run_status(&run.trace_id, RunStatus::Running)
                            .await;
                        params.approval_broker.cancel_for_trace(&run.trace_id).await;
                    }
                    if aborted_outcome.is_none() {
                        step_cancelled = true;
                    }
                    break;
                }
                if aborted_outcome.is_some() {
                    break;
                }
                if round + 1 == max_rounds && !catalog.tools.is_empty() {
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
            run_scope.source_session(),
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

fn is_windows_drive_prefix(prefix: &str) -> bool {
    prefix.len() == 1 && prefix.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_trusted_local_image_actor(run: &RunRecord) -> bool {
    let actor_id = run.actor.id.trim();
    run.origin.kind != "webhook" && (actor_id.is_empty() || actor_id == "local")
}

fn resolve_step_images(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_def: &StepDefinition,
    scope: &TemplateScope<'_>,
    source_session: &RunSourceSession,
) -> Result<Vec<ImageAttachment>, String> {
    if step_def.images.is_empty() {
        return Ok(Vec::new());
    }

    let ws_dir = Path::new(&params.workspace.path);
    let marklet_home = params.resolver.marklet_home();
    let mut cached_connections: Option<Vec<ConnectionConfig>> = None;
    let mut attachments = Vec::new();

    for raw_tpl in &step_def.images {
        let rendered = render_string_with_scope(raw_tpl, scope).map_err(|e| {
            format!("image_template_error: failed rendering image expression in step `{}`: {e}", step_def.id)
        })?;
        let spec = rendered.trim();
        if spec.is_empty() {
            continue;
        }

        // Case 1: Inline base64 data:image/... URI
        if has_data_image_prefix(spec) {
            let bytes = decode_data_uri_image(spec)?;
            let (mime, _) = validate_image_bytes(&bytes)?;
            attachments.push(ImageAttachment {
                mime_type: mime.to_string(),
                data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                name: None,
            });
            continue;
        }

        // Case 2: Declared `<files_conn>:<rel_path>` reference
        if let Some((prefix, rest)) = spec.split_once(':')
            && !is_windows_drive_prefix(prefix)
        {
            if cached_connections.is_none() {
                let loaded = load_connections_yaml(ws_dir)?;
                cached_connections = Some(loaded.connections);
            }
            if let Some(conn) = cached_connections
                .as_ref()
                .and_then(|list| list.iter().find(|c| c.name == prefix))
            {
                if conn.kind != ConnectionKind::Files {
                    return Err(format!(
                        "invalid_step_image: image `{spec}` references non-files connection `{prefix}`"
                    ));
                }
                let (bytes, rel_str) = read_files_connection_raw_bytes(
                    ws_dir,
                    conn,
                    rest.trim(),
                    MAX_IMAGE_BYTES,
                    &params.resolver,
                    &params.redactor,
                )?;
                let (mime, _) = validate_image_bytes(&bytes)?;
                let file_name = Path::new(&rel_str)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string());
                let _ = source_session.emit_run_source(SourceRecord {
                    kind: "files".to_string(),
                    connection: Some(conn.name.clone()),
                    path: Some(rel_str),
                    ..Default::default()
                });
                attachments.push(ImageAttachment {
                    mime_type: mime.to_string(),
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                    name: file_name,
                });
                continue;
            }
        }

        // Case 3: Content-addressed spooled attachment in <marklet_home>/attachments/
        let candidate_path = Path::new(spec);
        if is_spooled_attachment_path(marklet_home, candidate_path) {
            let meta = fs::metadata(candidate_path)
                .map_err(|e| format!("image_read_error: failed accessing attachment `{spec}`: {e}"))?;
            if meta.len() as usize > MAX_IMAGE_BYTES {
                return Err(format!(
                    "image_too_large: attachment `{spec}` is {} bytes, exceeding maximum {} bytes",
                    meta.len(),
                    MAX_IMAGE_BYTES
                ));
            }
            let bytes = fs::read(candidate_path)
                .map_err(|e| format!("image_read_error: failed reading attachment `{spec}`: {e}"))?;
            let (mime, _) = validate_image_bytes(&bytes)?;
            let file_name = candidate_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string());
            attachments.push(ImageAttachment {
                mime_type: mime.to_string(),
                data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                name: file_name,
            });
            continue;
        }

        // Case 4: Arbitrary local filesystem path (local trusted actor & non-webhook trigger only)
        if !is_trusted_local_image_actor(run) {
            let actor_id = run.actor.id.as_str();
            return Err(format!(
                "image_path_forbidden: external trigger `{}` / actor `{actor_id}` cannot read local path `{spec}`; pass data:image/* or <files_conn>:<path>",
                run.origin.kind
            ));
        }
        let expanded = expand_tilde_path(spec)
            .map_err(|e| format!("image_read_error: invalid path `{spec}`: {e}"))?;
        let local_path = if expanded.is_absolute() {
            expanded
        } else {
            ws_dir.join(expanded)
        };
        let meta = fs::metadata(&local_path)
            .map_err(|e| format!("image_read_error: cannot access image `{spec}`: {e}"))?;
        if !meta.is_file() {
            return Err(format!("image_read_error: `{spec}` is not a file"));
        }
        if meta.len() as usize > MAX_IMAGE_BYTES {
            return Err(format!(
                "image_too_large: image `{spec}` is {} bytes, exceeding maximum {} bytes",
                meta.len(),
                MAX_IMAGE_BYTES
            ));
        }
        let bytes = fs::read(&local_path)
            .map_err(|e| format!("image_read_error: failed reading `{spec}`: {e}"))?;
        let (mime, _) = validate_image_bytes(&bytes)?;
        let file_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string());
        attachments.push(ImageAttachment {
            mime_type: mime.to_string(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            name: file_name,
        });
    }

    Ok(attachments)
}
