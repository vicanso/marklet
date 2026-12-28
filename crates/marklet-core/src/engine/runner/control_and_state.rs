use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use serde_json::Value;

use crate::config::template::{
    expand_prompt_partials_with_home, render_json_value_with_scope, render_string, render_string_with_scope,
    EvidenceEntry, RunContext, StepOutputValue, TemplateScope,
};
use crate::config::workflow::{
    build_js_steps_object, eval_workflow_js_expression, resolve_case_map, StepDefinition, StepType,
    END_TARGET_ID,
};
use crate::llm::TokenUsage;
use crate::registry::bash::truncate_chars;
use crate::store::trace_jsonl::append_step_traces_async;

use super::super::events::{
    BranchDecision, CitationRecord, RunEvent, RunRecord, RunStatus, StepExecutionRecord,
    ToolCallTrace,
};
use super::action_dispatch::ActionStepOutcome;
use super::budget_and_input::{current_test_sandbox, ExecuteRunParams};

pub(super) enum AttemptOutcome {
    Completed {
        output_text: String,
        output_json: Option<Value>,
        ctx_parsed: Option<Value>,
        input_summary: Option<String>,
        branch_decision: Option<BranchDecision>,
        reasoning_text: Option<String>,
        child_meta: Option<(String, String)>,
    },
    RetryableFailure {
        error: String,
        input_summary: Option<String>,
        output_text: String,
        output_json: Option<Value>,
        branch_decision: Option<BranchDecision>,
        reasoning_text: Option<String>,
        child_meta: Option<(String, String)>,
    },
    FatalFailure {
        error: String,
        input_summary: Option<String>,
        output_text: String,
        output_json: Option<Value>,
        branch_decision: Option<BranchDecision>,
        reasoning_text: Option<String>,
        child_meta: Option<(String, String)>,
    },
    Aborted {
        status: RunStatus,
        error: Option<String>,
        input_summary: Option<String>,
        branch_decision: Option<BranchDecision>,
        reasoning_text: Option<String>,
        child_meta: Option<(String, String)>,
        output_text: String,
        output_json: Option<Value>,
    },
}

pub(super) struct AttemptResult {
    pub(super) outcome: AttemptOutcome,
    pub(super) tool_calls: Vec<ToolCallTrace>,
    pub(super) citations: Vec<CitationRecord>,
    pub(super) token_usage: TokenUsage,
}

pub(super) fn build_step_meta(
    step_type: &str,
    status: RunStatus,
    attempts: u32,
    duration_ms: u64,
    child_meta: Option<&(String, String)>,
    tool_calls: &[ToolCallTrace],
    citations: &[CitationRecord],
) -> Value {
    let sources: Vec<crate::registry::connections::SourceRecord> = tool_calls
        .iter()
        .flat_map(|tc| tc.sources.iter().cloned())
        .collect();
    let mut obj = serde_json::json!({
        "status": status.as_str(),
        "attempts": attempts,
        "duration_ms": duration_ms,
        "sources": sources,
        "citations": citations,
    });
    if matches!(step_type, "tool" | "llm") {
        let flags: Vec<bool> = tool_calls
            .iter()
            .filter_map(|tc| tc.retrieval_empty)
            .collect();
        if !flags.is_empty() {
            obj["empty"] = Value::Bool(flags.iter().all(|is_empty| *is_empty));
        }
    }
    if let Some((wf_name, child_trace_id)) = child_meta {
        obj["workflow"] = Value::String(wf_name.clone());
        obj["trace_id"] = Value::String(child_trace_id.clone());
    }
    obj
}

fn is_js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_control_step(
    params: &ExecuteRunParams,
    step_def: &StepDefinition,
    ctx: &mut RunContext,
    step_index_map: &HashMap<String, usize>,
    visit_count: usize,
    last_output: &mut Option<String>,
    step_record: &mut StepExecutionRecord,
    next_cursor: &mut Option<usize>,
    should_terminate: &mut bool,
) {
    match step_def.step_type {
        StepType::Branch => {
            let route_outcome: Result<(String, String, String, String), String> = if !step_def
                .rules
                .is_empty()
            {
                let input_val = ctx.input.clone();
                let steps_val = build_js_steps_object(ctx);
                let state_val = Value::Object(ctx.state.clone());
                let rules = step_def.rules.clone();
                let default_target = step_def
                    .default_target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let step_id = step_def.id.clone();
                tokio::task::spawn_blocking(move || {
                    for rule in &rules {
                        let val = eval_workflow_js_expression(
                            &rule.when,
                            &[
                                ("input", input_val.clone()),
                                ("steps", steps_val.clone()),
                                ("state", state_val.clone()),
                            ],
                        )?;
                        if is_js_truthy(&val) {
                            let matched = rule.when.trim().to_string();
                            return Ok((
                                format!("when={matched}"),
                                "true".to_string(),
                                matched,
                                rule.to.trim().to_string(),
                            ));
                        }
                    }
                    if let Some(def) = default_target {
                        Ok((
                            "rules=default".to_string(),
                            "false".to_string(),
                            "default".to_string(),
                            def,
                        ))
                    } else {
                        Err(format!(
                            "case_not_matched: Branch `{step_id}` matched no rule and no `default`"
                        ))
                    }
                })
                .await
                .unwrap_or_else(|e| Err(format!("branch rules worker failed: {e}")))
            } else {
                let on_tpl = step_def.on.as_deref().unwrap_or("");
                match render_string(on_tpl, ctx) {
                    Err(e) => Err(e.to_string()),
                    Ok(val) => {
                        let trimmed = val.trim().to_string();
                        match resolve_case_map(&step_def.cases, &trimmed) {
                            None => Err(format!(
                                "case_not_matched: Branch `{}` value `{trimmed}` matched no case and no `default`",
                                step_def.id
                            )),
                            Some((matched_case, target_ref)) => Ok((
                                format!("on={trimmed}"),
                                trimmed,
                                matched_case,
                                target_ref.clone(),
                            )),
                        }
                    }
                }
            };

            match route_outcome {
                Err(e) => {
                    step_record.status = RunStatus::Failed;
                    step_record.error = Some(e);
                }
                Ok((summary, on_value, matched_case, target_id)) => {
                    step_record.input_summary = summary;
                    if target_id == END_TARGET_ID {
                        if let Err(e) = apply_set_state(&step_def.set_state, ctx) {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                        } else {
                            step_record.status = RunStatus::Completed;
                            step_record.output_text = target_id.clone();
                            step_record.branch_decision = Some(BranchDecision {
                                on_value,
                                matched_case,
                                target_step_id: target_id,
                            });
                            *should_terminate = true;
                        }
                    } else {
                        match step_index_map.get(&target_id).copied() {
                            None => {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(format!(
                                    "Branch `{}` target `{target_id}` not found",
                                    step_def.id
                                ));
                            }
                            Some(target_idx) => {
                                if let Err(e) = apply_set_state(&step_def.set_state, ctx) {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(e);
                                } else {
                                    step_record.status = RunStatus::Completed;
                                    step_record.output_text = target_id.clone();
                                    step_record.branch_decision = Some(BranchDecision {
                                        on_value,
                                        matched_case,
                                        target_step_id: target_id,
                                    });
                                    *next_cursor = Some(target_idx);
                                }
                            }
                        }
                    }
                }
            }
        }
        StepType::End => {
            let tpl_opt = params
                .workflow
                .prompts
                .get(&step_def.id)
                .map(|s| s.template.trim())
                .filter(|t| !t.is_empty());
            match tpl_opt {
                None => {
                    if let Err(e) = apply_set_state(&step_def.set_state, ctx) {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(e);
                    } else {
                        step_record.status = RunStatus::Completed;
                        step_record.input_summary = "static end (0 tokens)".to_string();
                        step_record.output_text = last_output.clone().unwrap_or_default();
                        *should_terminate = true;
                    }
                }
                Some(tpl) => match expand_prompt_partials_with_home(
                    tpl,
                    Path::new(&params.workspace.path),
                    Some(params.resolver.marklet_home()),
                )
                    .map_err(|e| e.to_string())
                    .and_then(|expanded| render_string(&expanded, ctx).map_err(|e| e.to_string()))
                {
                    Err(e) => {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(e);
                    }
                    Ok(rendered) => {
                        let redacted = params.redactor.redact_str(&rendered);
                        let parsed_json = serde_json::from_str::<Value>(&redacted).ok();
                        step_record.input_summary = truncate_chars(&redacted, 200);
                        step_record.output_text = redacted.clone();
                        step_record.output_json = parsed_json.clone();
                        ctx.record_step_output(
                            &step_def.id,
                            StepOutputValue {
                                raw: redacted.clone(),
                                parsed: parsed_json,
                            },
                        );
                        if step_def.append_context && !redacted.trim().is_empty() {
                            append_evidence_entry(
                                ctx,
                                &step_def.id,
                                visit_count,
                                &redacted,
                                params.workflow.max_context_chars,
                            );
                        }
                        *last_output = Some(redacted);
                        if let Err(e) = apply_set_state(&step_def.set_state, ctx) {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                        } else {
                            step_record.status = RunStatus::Completed;
                            *should_terminate = true;
                        }
                    }
                },
            }
        }
        _ => {}
    }
}

pub(super) fn step_type_label(step_type: StepType) -> &'static str {
    match step_type {
        StepType::Tool => "tool",
        StepType::Llm => "llm",
        StepType::Branch => "branch",
        StepType::Workflow => "workflow",
        StepType::Input => "input",
        StepType::End => "end",
    }
}

pub(super) fn build_initial_step_record(
    trace_id: &str,
    step_index: usize,
    step_def: &StepDefinition,
    model: Option<String>,
    parallel_group: Option<String>,
) -> StepExecutionRecord {
    StepExecutionRecord {
        id: 0,
        trace_id: trace_id.to_string(),
        step_index,
        step_id: step_def.id.clone(),
        step_type: step_type_label(step_def.step_type).to_string(),
        status: RunStatus::Running,
        model,
        parallel_group,
        input_summary: String::new(),
        output_text: String::new(),
        output_json: None,
        tool_calls: Vec::new(),
        citations: Vec::new(),
        branch_decision: None,
        token_usage: TokenUsage::default(),
        reasoning_text: None,
        attempts: 1,
        latency_ms: 0,
        error: None,
        started_at: Utc::now().to_rfc3339(),
        finished_at: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn record_and_publish_step_finish(
    params: &ExecuteRunParams,
    run: &RunRecord,
    ws_path: &Path,
    ctx: &mut RunContext,
    step_id: &str,
    step_record: &StepExecutionRecord,
    child_meta: Option<&(String, String)>,
    deferred_trace_steps: Option<&Arc<Mutex<Vec<StepExecutionRecord>>>>,
    skip_store_and_events: bool,
) -> Result<(), String> {
    if step_record.status == RunStatus::Completed {
        ctx.record_step_error(step_id.to_string(), "");
    } else if let Some(ref err) = step_record.error {
        ctx.record_step_error(step_id.to_string(), err.clone());
    }
    ctx.record_step_meta(
        step_id.to_string(),
        build_step_meta(
            &step_record.step_type,
            step_record.status,
            step_record.attempts,
            step_record.latency_ms,
            child_meta,
            &step_record.tool_calls,
            &step_record.citations,
        ),
    );

    if skip_store_and_events {
        return Ok(());
    }

    params.store.finish_step(step_record).await?;
    if current_test_sandbox().is_none() {
        if let Some(buf) = deferred_trace_steps {
            if let Ok(mut guard) = buf.lock() {
                guard.push(step_record.clone());
            }
        } else {
            let _ = append_step_traces_async(
                ws_path.to_path_buf(),
                run.workflow_name.clone(),
                run.session_id.clone(),
                vec![step_record.clone()],
                params.redactor.as_ref().clone(),
            )
            .await;
        }
    }
    let _ = params.events_tx.send(RunEvent::StepFinished {
        trace_id: run.trace_id.clone(),
        session_id: run.session_id.clone(),
        step: step_record.clone(),
    });
    Ok(())
}

pub(super) enum LoopBudgetDisposition {
    Jump(usize),
    TerminateSuccess,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_loop_budget_exceeded(
    params: &ExecuteRunParams,
    run: &RunRecord,
    ws_path: &Path,
    ctx: &mut RunContext,
    step_def: &StepDefinition,
    step_index_map: &HashMap<String, usize>,
    visit_count: usize,
    max_visits: usize,
    step_timer: Instant,
    step_record: &mut StepExecutionRecord,
    deferred_trace_steps: Option<&Arc<Mutex<Vec<StepExecutionRecord>>>>,
) -> Result<LoopBudgetDisposition, String> {
    let Some(fallback_id) = &step_def.on_limit else {
        let err = format!(
            "Step `{}` exceeded loop budget max_visits ({max_visits})",
            step_def.id
        );
        step_record.status = RunStatus::Failed;
        step_record.error = Some(err.clone());
        step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
        step_record.finished_at = Some(Utc::now().to_rfc3339());
        params.store.finish_step(step_record).await?;
        return Ok(LoopBudgetDisposition::Failed(err));
    };

    let target_idx_opt = if fallback_id == END_TARGET_ID {
        None
    } else {
        let Some(&idx) = step_index_map.get(fallback_id) else {
            let err = format!(
                "Step `{}` on_limit target `{fallback_id}` not found",
                step_def.id
            );
            step_record.status = RunStatus::Failed;
            step_record.error = Some(err.clone());
            step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
            step_record.finished_at = Some(Utc::now().to_rfc3339());
            params.store.finish_step(step_record).await?;
            return Ok(LoopBudgetDisposition::Failed(err));
        };
        Some(idx)
    };

    ctx.state
        .insert("loop_budget_exhausted".to_string(), Value::Bool(true));
    step_record.status = RunStatus::Completed;
    step_record.input_summary =
        format!("loop_budget visits={visit_count}/{max_visits} -> {fallback_id}");
    step_record.output_text = fallback_id.clone();
    step_record.branch_decision = Some(BranchDecision {
        on_value: format!("visits={visit_count} > max_visits={max_visits}"),
        matched_case: "on_limit".to_string(),
        target_step_id: fallback_id.clone(),
    });
    step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
    step_record.finished_at = Some(Utc::now().to_rfc3339());
    record_and_publish_step_finish(
        params,
        run,
        ws_path,
        ctx,
        &step_def.id,
        step_record,
        None,
        deferred_trace_steps,
        false,
    )
    .await?;
    Ok(match target_idx_opt {
        Some(idx) => LoopBudgetDisposition::Jump(idx),
        None => LoopBudgetDisposition::TerminateSuccess,
    })
}

pub(super) enum OnErrorDisposition {
    ContinueTo(usize),
    TerminateSuccess,
    Fail(RunStatus, Option<String>),
}

pub(super) fn resolve_on_error_routing(
    step_def: &StepDefinition,
    failed_status: RunStatus,
    failed_err: Option<String>,
    step_index_map: &HashMap<String, usize>,
) -> OnErrorDisposition {
    if let Some(on_error_target) = step_def.on_error.as_deref() {
        let target = on_error_target.trim();
        if target == END_TARGET_ID {
            return OnErrorDisposition::TerminateSuccess;
        }
        if let Some(&idx) = step_index_map.get(target) {
            return OnErrorDisposition::ContinueTo(idx);
        }
        return OnErrorDisposition::Fail(
            RunStatus::Failed,
            Some(format!(
                "Step `{}` on_error target `{target}` missing",
                step_def.id
            )),
        );
    }
    OnErrorDisposition::Fail(failed_status, failed_err)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_action_outcome_to_record(
    run: &mut RunRecord,
    step_record: &mut StepExecutionRecord,
    ctx: &mut RunContext,
    last_output: &mut Option<String>,
    step_id: &str,
    visit_count: usize,
    max_context_chars: usize,
    out: ActionStepOutcome,
) -> (
    Option<(String, String)>,
    Option<(RunStatus, Option<String>)>,
    u64,
    String,
) {
    run.total_tokens.add(&out.run_token_delta);
    step_record.input_summary = out.input_summary;
    step_record.output_text = out.output_text.clone();
    step_record.output_json = out.output_json.clone();
    step_record.tool_calls = out.tool_calls;
    step_record.citations = out.citations;
    step_record.branch_decision = out.branch_decision;
    step_record.token_usage = out.token_usage;
    step_record.reasoning_text = out.reasoning_text;
    step_record.attempts = out.attempts;
    step_record.status = out.status;
    step_record.error = out.error;

    if out.should_record_output {
        ctx.record_step_output(
            step_id.to_string(),
            StepOutputValue {
                raw: out.output_text.clone(),
                parsed: out.ctx_parsed.or_else(|| out.output_json.clone()),
            },
        );
    }
    if step_record.status == RunStatus::Completed {
        if let Some(ev) = out.append_evidence {
            append_evidence_entry(ctx, step_id, visit_count, &ev, max_context_chars);
        }
        for (k, v) in out.resolved_state {
            ctx.state.insert(k, v);
        }
        if let Some(lo) = out.last_output {
            *last_output = Some(lo);
        }
    }
    (out.child_meta, out.aborted, out.latency_ms, out.finished_at)
}

pub(super) fn resolve_foreach_items(
    foreach_expr: Option<&str>,
    ctx: &RunContext,
) -> Result<Vec<Value>, String> {
    let Some(expr) = foreach_expr.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let val = render_json_value_with_scope(&Value::String(expr.to_string()), &TemplateScope::new(ctx))
        .map_err(|e| e.to_string())?;
    match val {
        Value::Array(arr) => Ok(arr),
        Value::Null => Ok(Vec::new()),
        Value::String(s) if s.trim().is_empty() => Ok(Vec::new()),
        Value::String(s) => match serde_json::from_str::<Value>(&s) {
            Ok(Value::Array(arr)) => Ok(arr),
            Ok(Value::Null) => Ok(Vec::new()),
            _ => Err(format!(
                "foreach_not_list: `foreach` expression `{expr}` did not resolve to an array"
            )),
        },
        other => Err(format!(
            "foreach_not_list: `foreach` expression `{expr}` resolved to non-array value: {other}"
        )),
    }
}

pub(super) fn eval_optional_checkpoint(
    tpl: Option<&str>,
    scope: &TemplateScope<'_>,
) -> Result<Option<String>, String> {
    let Some(raw) = tpl.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let rendered = render_string_with_scope(raw, scope).map_err(|e| e.to_string())?;
    let trimmed = rendered.trim().to_string();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed))
    }
}

pub(super) fn eval_set_state_entries(
    set_state: &BTreeMap<String, Value>,
    scope: &TemplateScope<'_>,
) -> Result<Vec<(String, Value)>, String> {
    if set_state.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::with_capacity(set_state.len());
    for (k, v) in set_state {
        let rendered = render_json_value_with_scope(v, scope).map_err(|e| e.to_string())?;
        entries.push((k.clone(), rendered));
    }
    Ok(entries)
}

pub(super) fn apply_set_state(
    set_state: &BTreeMap<String, Value>,
    ctx: &mut RunContext,
) -> Result<(), String> {
    if set_state.is_empty() {
        return Ok(());
    }
    // Render against pre-update context so keys inside one step don't depend on iteration order.
    let entries = eval_set_state_entries(set_state, &TemplateScope::new(ctx))?;
    for (k, v) in entries {
        ctx.state.insert(k, v);
    }
    Ok(())
}

fn usize_decimal_digits(n: usize) -> usize {
    if n == 0 {
        1
    } else {
        n.ilog10() as usize + 1
    }
}

fn formatted_entry_chars(e: &EvidenceEntry) -> usize {
    // `[<step_id> #<visit>]\n<text>`
    5 + e.step_id.chars().count() + usize_decimal_digits(e.visit) + e.text.chars().count()
}

pub(super) fn append_evidence_entry(
    ctx: &mut RunContext,
    step_id: &str,
    visit_count: usize,
    text: &str,
    max_chars: usize,
) {
    ctx.context_entries.push(EvidenceEntry {
        step_id: step_id.to_string(),
        visit: visit_count,
        text: text.trim().to_string(),
    });
    if max_chars == 0 {
        return;
    }
    let n = ctx.context_entries.len();
    if n > 1 {
        let lengths: Vec<usize> = ctx.context_entries.iter().map(formatted_entry_chars).collect();
        let mut total = lengths.iter().sum::<usize>() + 2 * (n - 1);
        let mut drop_count = 0usize;
        while n - drop_count > 1 && total > max_chars {
            total -= lengths[drop_count] + 2;
            drop_count += 1;
        }
        if drop_count > 0 {
            ctx.context_entries.drain(0..drop_count);
        }
    }
    if ctx.context_entries.len() == 1 {
        if let Some(only) = ctx.context_entries.first_mut() {
            if formatted_entry_chars(only) > max_chars {
                let header_len = 5 + only.step_id.chars().count() + usize_decimal_digits(only.visit);
                let avail = max_chars.saturating_sub(header_len + 14);
                only.text = format!("{}...[truncated]", truncate_chars(&only.text, avail));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::build_step_meta;
    use crate::engine::events::{RunStatus, ToolCallTrace};

    #[test]
    fn llm_step_meta_empty_aggregates_multiple_retrieval_calls() {
        let empty_call = ToolCallTrace {
            retrieval_empty: Some(true),
            ..Default::default()
        };
        let non_empty_call = ToolCallTrace {
            retrieval_empty: Some(false),
            ..Default::default()
        };
        let non_retrieval_call = ToolCallTrace::default();

        // All retrieval calls empty -> empty == true
        let meta_all_empty = build_step_meta(
            "llm",
            RunStatus::Completed,
            1,
            5,
            None,
            &[empty_call.clone(), non_retrieval_call.clone(), empty_call.clone()],
            &[],
        );
        assert_eq!(meta_all_empty.get("empty"), Some(&serde_json::Value::Bool(true)));

        // At least one non-empty retrieval -> empty == false
        let meta_mixed = build_step_meta(
            "llm",
            RunStatus::Completed,
            1,
            5,
            None,
            &[empty_call, non_empty_call],
            &[],
        );
        assert_eq!(meta_mixed.get("empty"), Some(&serde_json::Value::Bool(false)));

        // Zero retrieval calls -> empty omitted
        let meta_none = build_step_meta(
            "llm",
            RunStatus::Completed,
            1,
            5,
            None,
            &[non_retrieval_call.clone()],
            &[],
        );
        assert!(meta_none.get("empty").is_none());

        // Non-retrieval step types omit empty even if calls exist
        let meta_wf = build_step_meta("workflow", RunStatus::Completed, 1, 5, None, &[], &[]);
        assert!(meta_wf.get("empty").is_none());
    }
}
