use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::SecretRedactor;
use crate::config::template::{RunContext, TemplateScope};
use crate::config::workflow::{
    build_js_steps_object, eval_workflow_js_expression, StepDefinition, StepType,
};
use crate::llm::TokenUsage;

use super::super::events::{BranchDecision, CitationRecord, RunRecord, RunStatus, ToolCallTrace};
use super::super::journal::{RunJournalSession, StepPositionContext};
use super::budget_and_input::{current_eval_sandbox, is_cancelled, ExecuteRunParams};
use super::control_and_state::{
    eval_optional_checkpoint, eval_set_state_entries, resolve_foreach_items, step_type_label,
    AttemptOutcome,
};
use super::input_and_retry::execute_action_with_retry;

pub(super) struct ActionStepOutcome {
    pub(super) status: RunStatus,
    pub(super) error: Option<String>,
    pub(super) input_summary: String,
    pub(super) output_text: String,
    pub(super) output_json: Option<Value>,
    pub(super) ctx_parsed: Option<Value>,
    pub(super) should_record_output: bool,
    pub(super) append_evidence: Option<String>,
    pub(super) resolved_state: Vec<(String, Value)>,
    pub(super) last_output: Option<String>,
    pub(super) branch_decision: Option<BranchDecision>,
    pub(super) reasoning_text: Option<String>,
    pub(super) child_meta: Option<(String, String)>,
    pub(super) tool_calls: Vec<ToolCallTrace>,
    pub(super) citations: Vec<CitationRecord>,
    pub(super) token_usage: TokenUsage,
    pub(super) run_token_delta: TokenUsage,
    pub(super) attempts: u32,
    pub(super) latency_ms: u64,
    pub(super) finished_at: String,
    pub(super) aborted: Option<(RunStatus, Option<String>)>,
}

struct ForeachItemOutcome {
    result_json: Value,
    processed: bool,
    skipped: bool,
    failed: bool,
    tool_calls: Vec<ToolCallTrace>,
    token_usage: TokenUsage,
    run_token_delta: TokenUsage,
    aborted: Option<(RunStatus, Option<String>)>,
}

impl ForeachItemOutcome {
    fn aborted(status: RunStatus, reason: impl Into<String>) -> Self {
        Self {
            result_json: Value::Null,
            processed: false,
            skipped: false,
            failed: false,
            tool_calls: Vec::new(),
            token_usage: TokenUsage::default(),
            run_token_delta: TokenUsage::default(),
            aborted: Some((status, Some(reason.into()))),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_foreach_item(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    ctx_snapshot: &RunContext,
    model_name: Option<&str>,
    step_idx: usize,
    item_idx: usize,
    item_var: &str,
    item_val: &Value,
    journal: &Arc<RunJournalSession>,
    base_pos_ctx: &StepPositionContext,
) -> ForeachItemOutcome {
    if is_cancelled(&params.cancel_token) {
        return ForeachItemOutcome::aborted(RunStatus::Cancelled, "Cancelled by user");
    }

    let item_scope = TemplateScope::new(ctx_snapshot).with_item(item_var, item_val, item_idx);

    let ck = match eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), &item_scope) {
        Ok(v) => v,
        Err(e) => {
            return ForeachItemOutcome {
                result_json: serde_json::json!({
                    "index": item_idx,
                    "status": "failed",
                    "error": e
                }),
                processed: false,
                skipped: false,
                failed: true,
                tool_calls: Vec::new(),
                token_usage: TokenUsage::default(),
                run_token_delta: TokenUsage::default(),
                aborted: None,
            };
        }
    };

    if let Some(ref key) = ck {
        if current_eval_sandbox().is_none()
            && params
                .store
                .has_checkpoint(&params.workspace.id, &run_seed.workflow_name, key)
                .await
                .unwrap_or(false)
        {
            return ForeachItemOutcome {
                result_json: serde_json::json!({
                    "index": item_idx,
                    "checkpoint_key": key,
                    "skipped": true,
                    "status": "skipped"
                }),
                processed: false,
                skipped: true,
                failed: false,
                tool_calls: Vec::new(),
                token_usage: TokenUsage::default(),
                run_token_delta: TokenUsage::default(),
                aborted: None,
            };
        }
    }

    let item_timer = Instant::now();
    let call_id = format!("step_{step_idx}_{item_idx}");
    let item_pos_ctx = StepPositionContext {
        item_idx: Some(item_idx),
        ..base_pos_ctx.clone()
    };
    let (outcome, item_attempts, calls, _citations, usage, run_delta) = execute_action_with_retry(
        params,
        run_seed,
        step_def,
        &item_scope,
        model_name,
        &call_id,
        journal,
        &item_pos_ctx,
    )
    .await;
    let item_duration_ms = item_timer.elapsed().as_millis() as u64;

    match outcome {
        AttemptOutcome::Aborted { status, error, .. } => ForeachItemOutcome {
            result_json: Value::Null,
            processed: false,
            skipped: false,
            failed: false,
            tool_calls: calls,
            token_usage: usage,
            run_token_delta: run_delta,
            aborted: Some((status, error)),
        },
        AttemptOutcome::Completed {
            output_text,
            output_json,
            child_meta: item_child_meta,
            ..
        } => {
            if let Some(ref key) = ck
                && current_eval_sandbox().is_none()
            {
                let commit_trace = item_child_meta
                    .as_ref()
                    .map(|(_, t)| t.as_str())
                    .unwrap_or(&run_seed.trace_id);
                let _ = params
                    .store
                    .commit_checkpoint(
                        &params.workspace.id,
                        &run_seed.workflow_name,
                        key,
                        commit_trace,
                    )
                    .await;
            }
            let result_json = if step_def.step_type == StepType::Workflow {
                let (wf_name, trace_id) = item_child_meta.unwrap_or_default();
                let child_val =
                    serde_json::from_str::<Value>(&output_text).unwrap_or(Value::String(output_text));
                serde_json::json!({
                    "index": item_idx,
                    "checkpoint_key": ck,
                    "status": "completed",
                    "meta": {
                        "workflow": wf_name,
                        "trace_id": trace_id,
                        "status": "completed",
                        "attempts": item_attempts,
                        "duration_ms": item_duration_ms
                    },
                    "output": child_val
                })
            } else {
                serde_json::json!({
                    "index": item_idx,
                    "checkpoint_key": ck,
                    "status": "completed",
                    "output": output_json.unwrap_or(Value::String(output_text))
                })
            };
            ForeachItemOutcome {
                result_json,
                processed: true,
                skipped: false,
                failed: false,
                tool_calls: calls,
                token_usage: usage,
                run_token_delta: run_delta,
                aborted: None,
            }
        }
        AttemptOutcome::RetryableFailure {
            error,
            child_meta: item_child_meta,
            ..
        }
        | AttemptOutcome::FatalFailure {
            error,
            child_meta: item_child_meta,
            ..
        } => {
            let result_json = if step_def.step_type == StepType::Workflow {
                let (wf_name, trace_id) = item_child_meta.unwrap_or_default();
                serde_json::json!({
                    "index": item_idx,
                    "checkpoint_key": ck,
                    "status": "failed",
                    "meta": {
                        "workflow": wf_name,
                        "trace_id": trace_id,
                        "status": "failed",
                        "attempts": item_attempts,
                        "duration_ms": item_duration_ms
                    },
                    "error": error
                })
            } else {
                serde_json::json!({
                    "index": item_idx,
                    "checkpoint_key": ck,
                    "status": "failed",
                    "error": error
                })
            };
            ForeachItemOutcome {
                result_json,
                processed: false,
                skipped: false,
                failed: true,
                tool_calls: calls,
                token_usage: usage,
                run_token_delta: run_delta,
                aborted: None,
            }
        }
    }
}

async fn apply_step_transform(
    expr: &str,
    raw_text: &str,
    parsed_val: Option<&Value>,
    ctx_snapshot: &RunContext,
    redactor: &SecretRedactor,
) -> Result<(String, Value), String> {
    let expr_owned = expr.to_string();
    let raw_output_val = Value::String(raw_text.to_string());
    let output_val = parsed_val
        .cloned()
        .or_else(|| serde_json::from_str::<Value>(raw_text).ok())
        .unwrap_or_else(|| raw_output_val.clone());
    let input_val = ctx_snapshot.input.clone();
    let steps_val = build_js_steps_object(ctx_snapshot);
    let state_val = Value::Object(ctx_snapshot.state.clone());
    let item_val = ctx_snapshot
        .item
        .as_ref()
        .map(|(_, v)| v.clone())
        .unwrap_or(Value::Null);
    let index_val = ctx_snapshot
        .item_index
        .map(Value::from)
        .unwrap_or(Value::Null);

    let evaluated = tokio::task::spawn_blocking(move || {
        eval_workflow_js_expression(
            &expr_owned,
            &[
                ("output", output_val),
                ("raw_output", raw_output_val),
                ("input", input_val),
                ("steps", steps_val),
                ("state", state_val),
                ("item", item_val),
                ("index", index_val),
            ],
        )
    })
    .await
    .map_err(|e| format!("transform worker failed: {e}"))??;

    let redacted_val = redactor.redact_json(&evaluated);
    let rendered_text = match &redacted_val {
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(&redacted_val).unwrap_or_else(|_| redacted_val.to_string()),
    };
    Ok((rendered_text, redacted_val))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_action_step_core(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    ctx_snapshot: &RunContext,
    model_name: Option<&str>,
    step_idx: usize,
    journal: &Arc<RunJournalSession>,
    pos_ctx: &StepPositionContext,
) -> ActionStepOutcome {
    let step_timer = Instant::now();
    if !params.workflow.is_builtin
        && super::candidate_tools::step_references_candidate_primitives(step_def)
    {
        let err_msg = super::candidate_tools::FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string();
        return ActionStepOutcome {
            status: RunStatus::Failed,
            error: Some(err_msg),
            input_summary: step_def.id.clone(),
            output_text: String::new(),
            output_json: None,
            ctx_parsed: None,
            should_record_output: false,
            append_evidence: None,
            resolved_state: Vec::new(),
            last_output: None,
            branch_decision: None,
            reasoning_text: None,
            child_meta: None,
            tool_calls: Vec::new(),
            citations: Vec::new(),
            token_usage: TokenUsage::default(),
            run_token_delta: TokenUsage::default(),
            attempts: 1,
            latency_ms: step_timer.elapsed().as_millis() as u64,
            finished_at: Utc::now().to_rfc3339(),
            aborted: None,
        };
    }
    let mut status = RunStatus::Running;
    let mut error: Option<String> = None;
    let mut input_summary = String::new();
    let mut output_text = String::new();
    let mut output_json: Option<Value> = None;
    let mut ctx_parsed: Option<Value> = None;
    let mut should_record_output = false;
    let mut append_evidence: Option<String> = None;
    let mut resolved_state: Vec<(String, Value)> = Vec::new();
    let mut last_output: Option<String> = None;
    let mut branch_decision: Option<BranchDecision> = None;
    let mut reasoning_text: Option<String> = None;
    let mut child_meta: Option<(String, String)> = None;
    let mut tool_calls: Vec<ToolCallTrace> = Vec::new();
    let mut citations: Vec<CitationRecord> = Vec::new();
    let mut token_usage = TokenUsage::default();
    let mut run_token_delta = TokenUsage::default();
    let mut attempts = 1u32;
    let mut aborted_run_status: Option<(RunStatus, Option<String>)> = None;
    let mut step_level_failure: Option<String> = None;

    if step_def.foreach.is_some() {
        if step_def.step_type == StepType::Workflow && params.depth >= params.workflow.max_depth {
            step_level_failure = Some(format!(
                "Exceeded max_depth ({}) calling sub-workflow from `{}`",
                params.workflow.max_depth, step_def.id
            ));
        } else {
            match resolve_foreach_items(step_def.foreach.as_deref(), ctx_snapshot) {
                Err(e) => {
                    step_level_failure = Some(e);
                }
                Ok(items) => {
                    let item_var = step_def
                        .item_var
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("item")
                        .to_string();
                    input_summary = format!(
                        "fan-out {} `{}` over {} item(s)",
                        step_type_label(step_def.step_type),
                        step_def.id,
                        items.len()
                    );
                    let concurrency = step_def.concurrency.unwrap_or(1).clamp(1, 16);
                    let mut outcomes: Vec<ForeachItemOutcome> = Vec::with_capacity(items.len());

                    if concurrency <= 1 || items.len() <= 1 {
                        for (idx, item_val) in items.iter().enumerate() {
                            let item_res = execute_foreach_item(
                                params,
                                run_seed,
                                step_def,
                                ctx_snapshot,
                                model_name,
                                step_idx,
                                idx,
                                &item_var,
                                item_val,
                                journal,
                                pos_ctx,
                            )
                            .await;
                            let was_aborted = item_res.aborted.clone();
                            outcomes.push(item_res);
                            if let Some(ab) = was_aborted {
                                aborted_run_status = Some(ab);
                                break;
                            }
                        }
                    } else {
                        let fanout_cancel = params
                            .cancel_token
                            .as_ref()
                            .map(CancellationToken::child_token)
                            .unwrap_or_default();
                        let fanout_params = ExecuteRunParams {
                            cancel_token: Some(fanout_cancel.clone()),
                            ..params.clone()
                        };
                        let sem = Semaphore::new(concurrency);
                        let fanout_params_ref = &fanout_params;
                        let item_var_ref = item_var.as_str();
                        let sem_ref = &sem;
                        let fc_ref = &fanout_cancel;
                        let outer_cancel_ref = &params.cancel_token;
                        let futs = items.iter().enumerate().map(|(idx, item_val)| {
                            async move {
                                let buf = std::sync::Arc::new(
                                    crate::registry::connections::BufferedSourceRecorder::new(),
                                );
                                let res = crate::registry::connections::with_buffered_source_scope(
                                    buf.clone(),
                                    async move {
                                        let _permit = tokio::select! {
                                            _ = fc_ref.cancelled() => {
                                                return ForeachItemOutcome::aborted(RunStatus::Cancelled, "Cancelled by sibling abort");
                                            }
                                            p = sem_ref.acquire() => match p {
                                                Ok(p) => p,
                                                Err(_) => {
                                                    return ForeachItemOutcome::aborted(RunStatus::Cancelled, "Semaphore closed");
                                                }
                                            }
                                        };
                                        if is_cancelled(outer_cancel_ref) || fc_ref.is_cancelled() {
                                            return ForeachItemOutcome::aborted(
                                                RunStatus::Cancelled,
                                                "Cancelled",
                                            );
                                        }
                                        let res = execute_foreach_item(
                                            fanout_params_ref,
                                            run_seed,
                                            step_def,
                                            ctx_snapshot,
                                            model_name,
                                            step_idx,
                                            idx,
                                            item_var_ref,
                                            item_val,
                                            journal,
                                            pos_ctx,
                                        )
                                        .await;
                                        if res.aborted.is_some() {
                                            fc_ref.cancel();
                                        }
                                        res
                                    },
                                )
                                .await;
                                (res, buf)
                            }
                        });
                        let buffered = join_all(futs).await;
                        for (mut item_res, buf) in buffered {
                            let replacements =
                                crate::registry::connections::commit_buffered_sources(&buf);
                            if !replacements.is_empty() {
                                rewrite_tool_calls_sources(&mut item_res.tool_calls, &replacements);
                                crate::registry::connections::rewrite_source_ids_in_value(
                                    &mut item_res.result_json,
                                    &replacements,
                                );
                            }
                            outcomes.push(item_res);
                        }
                    }

                    let mut item_results = Vec::with_capacity(outcomes.len());
                    let mut processed = 0usize;
                    let mut skipped = 0usize;
                    let mut failed = 0usize;

                    for item_res in outcomes {
                        tool_calls.extend(item_res.tool_calls);
                        token_usage.add(&item_res.token_usage);
                        run_token_delta.add(&item_res.run_token_delta);
                        if let Some((st, err)) = item_res.aborted {
                            let override_abort = match (&aborted_run_status, st) {
                                (None, _) => true,
                                (Some((RunStatus::Cancelled, _)), RunStatus::Rejected)
                                    if !is_cancelled(&params.cancel_token) =>
                                {
                                    true
                                }
                                (Some((RunStatus::Cancelled, _)), RunStatus::Failed)
                                    if err
                                        .as_deref()
                                        .is_some_and(super::super::recovery::is_recovery_fatal_error) =>
                                {
                                    true
                                }
                                _ => false,
                            };
                            if override_abort {
                                aborted_run_status = Some((st, err));
                            }
                        } else {
                            if item_res.processed {
                                processed += 1;
                            }
                            if item_res.skipped {
                                skipped += 1;
                            }
                            if item_res.failed {
                                failed += 1;
                            }
                            item_results.push(item_res.result_json);
                        }
                    }

                    if is_cancelled(&params.cancel_token) && aborted_run_status.is_some() {
                        aborted_run_status =
                            Some((RunStatus::Cancelled, Some("Cancelled by user".to_string())));
                    }

                    if aborted_run_status.is_none() {
                        let agg = serde_json::json!({
                            "items": item_results,
                            "processed": processed,
                            "skipped": skipped,
                            "failed": failed
                        });
                        let raw_agg_str = if items.is_empty() {
                            "No items to process (0)".to_string()
                        } else {
                            serde_json::to_string_pretty(&agg)
                                .unwrap_or_else(|_| agg.to_string())
                        };
                        let transform_res = if let Some(expr) = step_def
                            .transform
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            apply_step_transform(
                                expr,
                                &raw_agg_str,
                                Some(&agg),
                                ctx_snapshot,
                                &params.redactor,
                            )
                            .await
                        } else {
                            Ok((raw_agg_str, agg))
                        };
                        match transform_res {
                            Err(e) => {
                                output_text = serde_json::to_string_pretty(&serde_json::json!({
                                    "items": Vec::<Value>::new(),
                                    "processed": processed,
                                    "skipped": skipped,
                                    "failed": failed
                                }))
                                .unwrap_or_default();
                                step_level_failure = Some(format!("transform_error: {e}"));
                            }
                            Ok((agg_str, final_val)) => {
                                should_record_output = true;
                                ctx_parsed = Some(final_val.clone());
                                if step_def.append_context
                                    && (!items.is_empty() || step_def.transform.is_some())
                                {
                                    append_evidence = Some(agg_str.clone());
                                }
                                if step_def.set_state.is_empty() {
                                    status = RunStatus::Completed;
                                    output_text = agg_str.clone();
                                    output_json = Some(final_val);
                                    last_output = Some(agg_str);
                                } else {
                                    let base_scope = TemplateScope::new(ctx_snapshot);
                                    let state_scope = base_scope.with_step_output(
                                        &step_def.id,
                                        &agg_str,
                                        ctx_parsed.as_ref(),
                                    );
                                    match eval_set_state_entries(&step_def.set_state, &state_scope) {
                                        Err(e) => {
                                            output_text = agg_str;
                                            output_json = Some(final_val);
                                            step_level_failure = Some(e);
                                        }
                                        Ok(entries) => {
                                            resolved_state = entries;
                                            status = RunStatus::Completed;
                                            output_text = agg_str.clone();
                                            output_json = Some(final_val);
                                            last_output = Some(agg_str);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    } else if step_def.step_type == StepType::Workflow && params.depth >= params.workflow.max_depth
    {
        step_level_failure = Some(format!(
            "Exceeded max_depth ({}) calling sub-workflow from `{}`",
            params.workflow.max_depth, step_def.id
        ));
    } else {
        let base_scope = TemplateScope::new(ctx_snapshot);
        match eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), &base_scope) {
            Err(e) => {
                step_level_failure = Some(e);
            }
            Ok(Some(ck))
                if current_eval_sandbox().is_none()
                    && params
                        .store
                        .has_checkpoint(&params.workspace.id, &run_seed.workflow_name, &ck)
                        .await
                        .unwrap_or(false) =>
            {
                let skip_val = serde_json::json!({
                    "skipped": true,
                    "reason": "checkpoint_exists",
                    "checkpoint_key": ck
                });
                let skip_str = skip_val.to_string();
                input_summary = format!("{} (skipped checkpoint={ck})", step_def.id);
                should_record_output = true;
                ctx_parsed = Some(skip_val.clone());
                if step_def.set_state.is_empty() {
                    status = RunStatus::Completed;
                    output_text = skip_str.clone();
                    output_json = Some(skip_val);
                    last_output = Some(skip_str);
                } else {
                    let state_scope =
                        base_scope.with_step_output(&step_def.id, &skip_str, ctx_parsed.as_ref());
                    match eval_set_state_entries(&step_def.set_state, &state_scope) {
                        Err(e) => {
                            output_text = skip_str;
                            output_json = Some(skip_val);
                            step_level_failure = Some(e);
                        }
                        Ok(entries) => {
                            resolved_state = entries;
                            status = RunStatus::Completed;
                            output_text = skip_str.clone();
                            output_json = Some(skip_val);
                            last_output = Some(skip_str);
                        }
                    }
                }
            }
            Ok(ck) => {
                let call_id = format!("step_{step_idx}");
                let (outcome, attempts_used, calls, step_citations, usage, run_delta) = execute_action_with_retry(
                    params,
                    run_seed,
                    step_def,
                    &base_scope,
                    model_name,
                    &call_id,
                    journal,
                    pos_ctx,
                )
                .await;
                attempts = attempts_used;
                tool_calls = calls;
                citations = step_citations;
                token_usage.add(&usage);
                run_token_delta.add(&run_delta);

                match outcome {
                    AttemptOutcome::Aborted {
                        status: abort_st,
                        error: abort_err,
                        input_summary: s,
                        branch_decision: bd,
                        reasoning_text: rt,
                        child_meta: cm,
                        output_text: ot,
                        output_json: oj,
                    } => {
                        if let Some(sv) = s {
                            input_summary = sv;
                        }
                        branch_decision = bd;
                        reasoning_text = rt;
                        output_text = ot;
                        output_json = oj;
                        child_meta = cm;
                        aborted_run_status = Some((abort_st, abort_err));
                    }
                    AttemptOutcome::RetryableFailure {
                        error: err,
                        input_summary: s,
                        output_text: ot,
                        output_json: oj,
                        branch_decision: bd,
                        reasoning_text: rt,
                        child_meta: cm,
                    }
                    | AttemptOutcome::FatalFailure {
                        error: err,
                        input_summary: s,
                        output_text: ot,
                        output_json: oj,
                        branch_decision: bd,
                        reasoning_text: rt,
                        child_meta: cm,
                    } => {
                        if let Some(sv) = s {
                            input_summary = sv;
                        }
                        branch_decision = bd;
                        reasoning_text = rt;
                        output_text = ot;
                        output_json = oj;
                        child_meta = cm;
                        step_level_failure = Some(err);
                    }
                    AttemptOutcome::Completed {
                        output_text: ot,
                        output_json: oj,
                        ctx_parsed: cp,
                        input_summary: s,
                        branch_decision: bd,
                        reasoning_text: rt,
                        child_meta: cm,
                    } => {
                        if let Some(sv) = s {
                            input_summary = sv;
                        }
                        branch_decision = bd;
                        reasoning_text = rt;
                        child_meta = cm.clone();

                        if let Some(ref key) = ck
                            && current_eval_sandbox().is_none()
                        {
                            let commit_trace = cm
                                .as_ref()
                                .map(|(_, t)| t.as_str())
                                .unwrap_or(&run_seed.trace_id);
                            let _ = params
                                .store
                                .commit_checkpoint(
                                    &params.workspace.id,
                                    &run_seed.workflow_name,
                                    key,
                                    commit_trace,
                                )
                                .await;
                        }

                        let base_parsed = cp.or_else(|| oj.clone());
                        let transform_res = if let Some(expr) = step_def
                            .transform
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            apply_step_transform(
                                expr,
                                &ot,
                                base_parsed.as_ref(),
                                ctx_snapshot,
                                &params.redactor,
                            )
                            .await
                            .map(|(txt, val)| (txt, Some(val.clone()), Some(val)))
                        } else {
                            Ok((ot, oj, base_parsed))
                        };

                        match transform_res {
                            Err(e) => {
                                output_text = String::new();
                                output_json = None;
                                step_level_failure = Some(format!("transform_error: {e}"));
                            }
                            Ok((final_text, final_json, final_ctx_parsed)) => {
                                should_record_output = true;
                                ctx_parsed = final_ctx_parsed;
                                if step_def.append_context && !final_text.trim().is_empty() {
                                    append_evidence = Some(final_text.clone());
                                }
                                if step_def.set_state.is_empty() {
                                    status = RunStatus::Completed;
                                    output_text = final_text.clone();
                                    output_json = final_json;
                                    last_output = Some(final_text);
                                } else {
                                    let state_scope = base_scope.with_step_output(
                                        &step_def.id,
                                        &final_text,
                                        ctx_parsed.as_ref(),
                                    );
                                    match eval_set_state_entries(&step_def.set_state, &state_scope) {
                                        Err(e) => {
                                            output_text = final_text;
                                            output_json = final_json;
                                            step_level_failure = Some(e);
                                        }
                                        Ok(entries) => {
                                            resolved_state = entries;
                                            status = RunStatus::Completed;
                                            output_text = final_text.clone();
                                            output_json = final_json;
                                            last_output = Some(final_text);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some((abort_st, abort_err)) = aborted_run_status.clone() {
        status = abort_st;
        error = abort_err;
    } else if let Some(err_msg) = step_level_failure {
        status = RunStatus::Failed;
        error = Some(err_msg);
    }

    ActionStepOutcome {
        status,
        error,
        input_summary,
        output_text,
        output_json,
        ctx_parsed,
        should_record_output,
        append_evidence,
        resolved_state,
        last_output,
        branch_decision,
        reasoning_text,
        child_meta,
        tool_calls,
        citations,
        token_usage,
        run_token_delta,
        attempts,
        latency_ms: step_timer.elapsed().as_millis() as u64,
        finished_at: Utc::now().to_rfc3339(),
        aborted: aborted_run_status,
    }
}

pub(super) fn rewrite_tool_calls_sources(
    calls: &mut [ToolCallTrace],
    replacements: &[(String, String)],
) {
    use crate::registry::connections::{rewrite_source_ids_in_str, rewrite_source_ids_in_value};
    for tc in calls {
        tc.output_summary = rewrite_source_ids_in_str(&tc.output_summary, replacements);
        rewrite_source_ids_in_value(&mut tc.arguments, replacements);
        for src in &mut tc.sources {
            src.id = rewrite_source_ids_in_str(&src.id, replacements);
        }
    }
}

pub(super) fn rewrite_action_outcome_sources(
    out: &mut ActionStepOutcome,
    replacements: &[(String, String)],
) {
    use crate::registry::connections::{rewrite_source_ids_in_str, rewrite_source_ids_in_value};
    rewrite_tool_calls_sources(&mut out.tool_calls, replacements);
    out.output_text = rewrite_source_ids_in_str(&out.output_text, replacements);
    if let Some(v) = &mut out.output_json {
        rewrite_source_ids_in_value(v, replacements);
    }
    if let Some(v) = &mut out.ctx_parsed {
        rewrite_source_ids_in_value(v, replacements);
    }
    if let Some(ev) = &mut out.append_evidence {
        *ev = rewrite_source_ids_in_str(ev, replacements);
    }
    for (_, v) in &mut out.resolved_state {
        rewrite_source_ids_in_value(v, replacements);
    }
    if let Some(lo) = &mut out.last_output {
        *lo = rewrite_source_ids_in_str(lo, replacements);
    }
}
