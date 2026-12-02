use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::template::{
    render_json_value, render_string, render_tool_args, RunContext, StepOutputValue,
};
use crate::config::workflow::{
    is_allowed_tool, parse_workflow_markdown, NormalizedTokenBudget, ParsedWorkflow, StepDefinition,
    StepType, TokenBudgetStatus, BRANCH_EMPTY_CASE, BRANCH_NON_EMPTY_CASE, END_TARGET_ID,
};
use crate::llm::{build_provider, complete_with_structured_fallback, ChatMessage, TokenUsage};
use crate::registry::bash::truncate_chars;
use crate::registry::ToolRegistry;
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::store::trace_jsonl::append_step_trace;

use super::approval::ApprovalBroker;
use super::events::{
    BranchDecision, RunEvent, RunRecord, RunStatus, StepExecutionRecord, ToolCallTrace,
};

pub struct ExecuteRunParams {
    pub trace_id: String,
    pub session_id: String,
    pub workspace: WorkspaceRecord,
    pub workflow: ParsedWorkflow,
    pub input: Value,
    pub source: String,
    pub models: BTreeMap<String, ModelConfig>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub store: Arc<TursoStore>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_timeout_ms: u64,
    pub cancel_token: Option<CancellationToken>,
    pub depth: usize,
    pub parent_trace_id: Option<String>,
}

fn is_cancelled(token: &Option<CancellationToken>) -> bool {
    token.as_ref().map(|t| t.is_cancelled()).unwrap_or(false)
}

async fn wait_cancelled(token: &Option<CancellationToken>) {
    if let Some(t) = token {
        t.cancelled().await;
    } else {
        std::future::pending::<()>().await;
    }
}

pub fn apply_input_defaults(workflow: &ParsedWorkflow, input: &Value) -> Value {
    let mut map = match input {
        Value::Object(m) => m.clone(),
        Value::Null => serde_json::Map::new(),
        other => return other.clone(),
    };

    if let Some(props) = workflow
        .input_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(|p| p.as_object())
    {
        for (prop_name, prop_def) in props {
            let Some(default_val) = prop_def.get("default") else {
                continue;
            };
            let is_numeric = matches!(
                prop_def.get("type").and_then(|t| t.as_str()),
                Some("number" | "integer")
            );
            let should_fill = match map.get(prop_name) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) if is_numeric && s.trim().is_empty() => true,
                _ => false,
            };
            if should_fill {
                map.insert(prop_name.clone(), default_val.clone());
            }
        }
    }

    Value::Object(map)
}

pub fn validate_run_input(workflow: &ParsedWorkflow, input: &Value) -> Result<(), String> {
    let Some(schema) = &workflow.input_schema else {
        return Ok(());
    };
    let validator =
        jsonschema::validator_for(schema).map_err(|e| format!("invalid input_schema: {e}"))?;
    let errors: Vec<String> = validator
        .iter_errors(input)
        .map(|err| format!("{} ({})", err, err.instance_path))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("Input validation failed: {}", errors.join("; ")))
    }
}

/// Evaluates live rolling-window and per-run token budget status for a workflow.
pub async fn evaluate_workflow_token_budget(
    store: &TursoStore,
    workspace_id: &str,
    workflow_name: &str,
    budget: &NormalizedTokenBudget,
    current_trace_id: Option<&str>,
    current_run_tokens: u64,
) -> Result<TokenBudgetStatus, String> {
    let now = Utc::now();
    let window_dur = chrono::Duration::seconds(budget.window_secs as i64);
    let since = (now - window_dur).to_rfc3339();
    let (prior, oldest_started_at) = store
        .workflow_window_token_usage(workspace_id, workflow_name, &since, current_trace_id)
        .await?;
    let used_tokens = prior.saturating_add(current_run_tokens);
    let remaining_tokens = budget.max_tokens.map(|cap| cap.saturating_sub(used_tokens));
    let utilization_pct = budget.max_tokens.map(|cap| {
        if cap == 0 {
            100u8
        } else {
            (((used_tokens as f64 / cap as f64) * 100.0).round() as u64).min(100) as u8
        }
    });
    let window_exceeded = budget.enabled && budget.max_tokens.is_some_and(|cap| used_tokens >= cap);
    let run_exceeded =
        budget.enabled && budget.max_run_tokens.is_some_and(|cap| current_run_tokens >= cap);
    let resets_at = if budget.max_tokens.is_some() && used_tokens > 0 {
        oldest_started_at
            .as_deref()
            .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
            .map(|dt| (dt.with_timezone(&Utc) + window_dur).to_rfc3339())
            .or_else(|| {
                if current_run_tokens > 0 {
                    Some((now + window_dur).to_rfc3339())
                } else {
                    None
                }
            })
    } else {
        None
    };

    Ok(TokenBudgetStatus {
        enabled: budget.enabled,
        window: budget.window.clone(),
        window_secs: budget.window_secs,
        used_tokens,
        max_tokens: budget.max_tokens,
        remaining_tokens,
        max_run_tokens: budget.max_run_tokens,
        utilization_pct,
        exceeded: window_exceeded || run_exceeded,
        resets_at,
    })
}

/// Checks whether a workflow is within its configured rolling-window and per-run token budgets.
pub async fn check_workflow_token_budget(
    store: &TursoStore,
    workspace_id: &str,
    workflow_name: &str,
    budget: &NormalizedTokenBudget,
    current_trace_id: Option<&str>,
    current_run_tokens: u64,
) -> Result<(), String> {
    if !budget.enabled {
        return Ok(());
    }
    if let Some(run_cap) = budget.max_run_tokens {
        if current_run_tokens >= run_cap {
            return Err(format!(
                "Token budget exceeded: current run used {current_run_tokens} / {run_cap} tokens (max_run_tokens)"
            ));
        }
    }
    if budget.max_tokens.is_some() {
        let status = evaluate_workflow_token_budget(
            store,
            workspace_id,
            workflow_name,
            budget,
            current_trace_id,
            current_run_tokens,
        )
        .await?;
        if let Some(win_cap) = status.max_tokens {
            if status.used_tokens >= win_cap {
                return Err(format!(
                    "Token budget exceeded: workflow `{workflow_name}` used {} / {win_cap} tokens in the last {}",
                    status.used_tokens, budget.window
                ));
            }
        }
    }
    Ok(())
}

pub async fn execute_workflow_run(mut params: ExecuteRunParams) -> Result<RunRecord, String> {
    let resolved_input = apply_input_defaults(&params.workflow, &params.input);
    validate_run_input(&params.workflow, &resolved_input)?;

    let run_start = Instant::now();
    let started_at = Utc::now().to_rfc3339();

    let timed_out = Arc::new(AtomicBool::new(false));
    let timeout_label = params
        .workflow
        .timeout
        .clone()
        .or_else(|| params.workflow.timeout_secs.map(|s| format!("{s}s")));
    let watchdog_handle = if let Some(timeout_secs) = params.workflow.timeout_secs {
        let run_cancel = params
            .cancel_token
            .as_ref()
            .map(CancellationToken::child_token)
            .unwrap_or_default();
        params.cancel_token = Some(run_cancel.clone());
        let watchdog_cancel = run_cancel.clone();
        let watchdog_flag = timed_out.clone();
        Some(tokio::spawn(async move {
            tokio::select! {
                _ = watchdog_cancel.cancelled() => {}
                _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
                    watchdog_flag.store(true, Ordering::SeqCst);
                    watchdog_cancel.cancel();
                }
            }
        }))
    } else {
        None
    };

    let ws_path = Path::new(&params.workspace.path);

    let mut run = RunRecord {
        trace_id: params.trace_id.clone(),
        session_id: params.session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: params.workflow.name.clone(),
        source: params.source.clone(),
        parent_trace_id: params.parent_trace_id.clone(),
        status: RunStatus::Running,
        input_json: params.redactor.redact_json(&resolved_input),
        final_output: None,
        error: None,
        total_tokens: TokenUsage::default(),
        latency_ms: 0,
        started_at,
        finished_at: None,
    };

    params.store.insert_run(&run).await?;
    let _ = params.events_tx.send(RunEvent::RunStarted { run: run.clone() });

    let step_index_map: HashMap<String, usize> = params
        .workflow
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let mut ctx = RunContext {
        input: resolved_input,
        ..RunContext::default()
    };

    let mut cursor: usize = 0;
    let mut executed_steps: usize = 0;
    let mut last_output: Option<String> = None;
    let mut run_error: Option<String> = None;
    let mut terminal_status = RunStatus::Completed;

    if let Some(budget) = &params.workflow.token_budget {
        if let Err(msg) = check_workflow_token_budget(
            &params.store,
            &run.workspace_id,
            &run.workflow_name,
            budget,
            Some(&run.trace_id),
            run.total_tokens.total_tokens,
        )
        .await
        {
            terminal_status = RunStatus::Failed;
            run_error = Some(msg);
        }
    }

    while run_error.is_none() && cursor < params.workflow.steps.len() {
        if is_cancelled(&params.cancel_token) {
            terminal_status = RunStatus::Cancelled;
            run_error = Some("Cancelled by user".to_string());
            break;
        }
        if executed_steps >= params.workflow.max_workflow_steps {
            terminal_status = RunStatus::Failed;
            run_error = Some(format!(
                "Exceeded max_workflow_steps ({}) — possible cycle",
                params.workflow.max_workflow_steps
            ));
            break;
        }
        let step_def = &params.workflow.steps[cursor];
        let step_idx = executed_steps;
        executed_steps += 1;
        let visit_count = {
            let entry = ctx.step_visits.entry(step_def.id.clone()).or_insert(0);
            *entry += 1;
            *entry
        };
        ctx.executed_steps = executed_steps;

        let step_type_str = match step_def.step_type {
            StepType::Tool => "tool",
            StepType::Llm => "llm",
            StepType::Branch => "branch",
            StepType::Workflow => "workflow",
            StepType::End => "end",
        }
        .to_string();

        let step_timer = Instant::now();
        let step_started_at = Utc::now().to_rfc3339();
        let model_name = if step_def.step_type == StepType::Llm {
            Some(
                step_def
                    .model
                    .as_deref()
                    .unwrap_or(&params.workflow.model)
                    .to_string(),
            )
        } else {
            None
        };

        let _ = params.events_tx.send(RunEvent::StepStarted {
            trace_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            step_id: step_def.id.clone(),
            step_type: step_type_str.clone(),
            step_index: step_idx,
        });

        let mut step_record = StepExecutionRecord {
            id: 0,
            trace_id: run.trace_id.clone(),
            step_index: step_idx,
            step_id: step_def.id.clone(),
            step_type: step_type_str,
            status: RunStatus::Running,
            model: model_name.clone(),
            input_summary: String::new(),
            output_text: String::new(),
            output_json: None,
            tool_calls: Vec::new(),
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            latency_ms: 0,
            error: None,
            started_at: step_started_at,
            finished_at: None,
        };
        step_record.id = params.store.insert_step(&step_record).await?;

        let mut next_cursor: Option<usize> = None;
        let mut should_terminate = false;

        // Enforce per-step Loop Budget before executing the step on repeat visits.
        if let Some(max_visits) = step_def.max_visits {
            if visit_count > max_visits {
                if let Some(fallback_id) = &step_def.on_limit {
                    let target_idx_opt = if fallback_id == END_TARGET_ID {
                        None
                    } else {
                        let Some(&idx) = step_index_map.get(fallback_id) else {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(format!(
                                "Step `{}` on_limit target `{fallback_id}` not found",
                                step_def.id
                            ));
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                            step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
                            step_record.finished_at = Some(Utc::now().to_rfc3339());
                            params.store.finish_step(&step_record).await?;
                            break;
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
                    params.store.finish_step(&step_record).await?;
                    let _ = append_step_trace(
                        ws_path,
                        &run.workflow_name,
                        &run.session_id,
                        &step_record,
                        &params.redactor,
                    );
                    let _ = params.events_tx.send(RunEvent::StepFinished {
                        trace_id: run.trace_id.clone(),
                        session_id: run.session_id.clone(),
                        step: step_record.clone(),
                    });
                    if let Some(target_idx) = target_idx_opt {
                        cursor = target_idx;
                        continue;
                    }
                    break;
                } else {
                    step_record.status = RunStatus::Failed;
                    step_record.error = Some(format!(
                        "Step `{}` exceeded loop budget max_visits ({max_visits})",
                        step_def.id
                    ));
                    terminal_status = RunStatus::Failed;
                    run_error = step_record.error.clone();
                    step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
                    step_record.finished_at = Some(Utc::now().to_rfc3339());
                    params.store.finish_step(&step_record).await?;
                    break;
                }
            }
        }

        match step_def.step_type {
            StepType::Tool => {
                let tool_name = step_def.tool.as_deref().unwrap_or("");
                if step_def.foreach.is_some() {
                    match resolve_foreach_items(step_def.foreach.as_deref(), &ctx) {
                        Err(e) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        }
                        Ok(items) => {
                            let item_var = step_def
                                .item_var
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("item")
                                .to_string();
                            step_record.input_summary = format!(
                                "fan-out `{tool_name}` over {} item(s)",
                                items.len()
                            );
                            let mut item_results = Vec::with_capacity(items.len());
                            let mut processed = 0usize;
                            let mut skipped = 0usize;
                            let mut failed = 0usize;
                            let mut aborted_status: Option<(RunStatus, Option<String>)> = None;

                            for (idx, item_val) in items.iter().enumerate() {
                                if is_cancelled(&params.cancel_token) {
                                    aborted_status = Some((
                                        RunStatus::Cancelled,
                                        Some("Cancelled by user".to_string()),
                                    ));
                                    break;
                                }
                                let mut item_ctx = ctx.clone();
                                item_ctx.item = Some((item_var.clone(), item_val.clone()));
                                item_ctx.item_index = Some(idx);

                                let ck_res = eval_optional_checkpoint(
                                    step_def.checkpoint_key.as_deref(),
                                    &item_ctx,
                                );
                                let ck = match ck_res {
                                    Ok(v) => v,
                                    Err(e) => {
                                        failed += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "status": "failed",
                                            "error": e
                                        }));
                                        continue;
                                    }
                                };
                                if let Some(ref key) = ck {
                                    if params
                                        .store
                                        .has_checkpoint(&params.workspace.id, &run.workflow_name, key)
                                        .await
                                        .unwrap_or(false)
                                    {
                                        skipped += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "checkpoint_key": key,
                                            "skipped": true,
                                            "status": "skipped"
                                        }));
                                        continue;
                                    }
                                }

                                let rendered_args = match render_tool_args(&step_def.args, &item_ctx)
                                {
                                    Ok(a) => a,
                                    Err(e) => {
                                        failed += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "checkpoint_key": ck,
                                            "status": "failed",
                                            "error": e.to_string()
                                        }));
                                        continue;
                                    }
                                };
                                let single = execute_single_tool(
                                    &params,
                                    &run,
                                    &step_def.id,
                                    format!("step_{step_idx}_{idx}"),
                                    tool_name,
                                    rendered_args,
                                    step_timer.elapsed().as_millis() as u64,
                                )
                                .await;
                                if let Some(trace_entry) = single.trace_entry {
                                    step_record.tool_calls.push(trace_entry);
                                }
                                if single.status == RunStatus::Cancelled {
                                    aborted_status = Some((RunStatus::Cancelled, single.error));
                                    break;
                                }
                                if single.status == RunStatus::Rejected {
                                    aborted_status = Some((RunStatus::Rejected, single.error));
                                    break;
                                }
                                if single.status == RunStatus::Completed {
                                    processed += 1;
                                    if let Some(ref key) = ck {
                                        let _ = params
                                            .store
                                            .commit_checkpoint(
                                                &params.workspace.id,
                                                &run.workflow_name,
                                                key,
                                                &run.trace_id,
                                            )
                                            .await;
                                    }
                                    item_results.push(serde_json::json!({
                                        "index": idx,
                                        "checkpoint_key": ck,
                                        "status": "completed",
                                        "output": single.parsed_json.unwrap_or_else(|| Value::String(single.content))
                                    }));
                                } else {
                                    failed += 1;
                                    item_results.push(serde_json::json!({
                                        "index": idx,
                                        "checkpoint_key": ck,
                                        "status": "failed",
                                        "error": single.error
                                    }));
                                }
                            }

                            if let Some((st, err)) = aborted_status {
                                step_record.status = st;
                                step_record.error = err;
                                terminal_status = st;
                                run_error = step_record.error.clone();
                            } else {
                                let agg = serde_json::json!({
                                    "items": item_results,
                                    "processed": processed,
                                    "skipped": skipped,
                                    "failed": failed
                                });
                                let agg_str = if items.is_empty() {
                                    "No items to process (0)".to_string()
                                } else {
                                    serde_json::to_string_pretty(&agg)
                                        .unwrap_or_else(|_| agg.to_string())
                                };
                                ctx.record_step_output(
                                    step_def.id.clone(),
                                    StepOutputValue {
                                        raw: agg_str.clone(),
                                        parsed: Some(agg.clone()),
                                    },
                                );
                                if step_def.append_context && !items.is_empty() {
                                    append_evidence_entry(
                                        &mut ctx,
                                        &step_def.id,
                                        visit_count,
                                        &agg_str,
                                        params.workflow.max_context_chars,
                                    );
                                }
                                if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(e);
                                    terminal_status = RunStatus::Failed;
                                    run_error = step_record.error.clone();
                                } else {
                                    step_record.status = RunStatus::Completed;
                                    step_record.output_text = agg_str.clone();
                                    step_record.output_json = Some(agg);
                                    last_output = Some(agg_str);
                                }
                            }
                        }
                    }
                } else {
                    match (
                        eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), &ctx),
                        render_tool_args(&step_def.args, &ctx),
                    ) {
                        (Err(e), _) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        }
                        (_, Err(e)) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e.to_string());
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        }
                        (Ok(Some(ck)), _)
                            if params
                                .store
                                .has_checkpoint(&params.workspace.id, &run.workflow_name, &ck)
                                .await
                                .unwrap_or(false) =>
                        {
                            let skip_val = serde_json::json!({
                                "skipped": true,
                                "reason": "checkpoint_exists",
                                "checkpoint_key": ck
                            });
                            let skip_str = skip_val.to_string();
                            step_record.input_summary =
                                format!("{tool_name} (skipped checkpoint={ck})");
                            ctx.record_step_output(
                                step_def.id.clone(),
                                StepOutputValue {
                                    raw: skip_str.clone(),
                                    parsed: Some(skip_val.clone()),
                                },
                            );
                            if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(e);
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            } else {
                                step_record.status = RunStatus::Completed;
                                step_record.output_text = skip_str.clone();
                                step_record.output_json = Some(skip_val);
                                last_output = Some(skip_str);
                            }
                        }
                        (Ok(ck), Ok(rendered_args)) => {
                            step_record.input_summary = params
                                .redactor
                                .redact_str(&format!("{tool_name}({rendered_args})"));
                            let single = execute_single_tool(
                                &params,
                                &run,
                                &step_def.id,
                                format!("step_{step_idx}"),
                                tool_name,
                                rendered_args,
                                step_timer.elapsed().as_millis() as u64,
                            )
                            .await;
                            if let Some(trace_entry) = single.trace_entry {
                                step_record.tool_calls.push(trace_entry);
                            }
                            if single.status == RunStatus::Completed {
                                if let Some(ref key) = ck {
                                    let _ = params
                                        .store
                                        .commit_checkpoint(
                                            &params.workspace.id,
                                            &run.workflow_name,
                                            key,
                                            &run.trace_id,
                                        )
                                        .await;
                                }
                                ctx.record_step_output(
                                    step_def.id.clone(),
                                    StepOutputValue {
                                        raw: single.content.clone(),
                                        parsed: single.parsed_json.clone(),
                                    },
                                );
                                if step_def.append_context && !single.content.trim().is_empty() {
                                    append_evidence_entry(
                                        &mut ctx,
                                        &step_def.id,
                                        visit_count,
                                        &single.content,
                                        params.workflow.max_context_chars,
                                    );
                                }
                                if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(e);
                                    terminal_status = RunStatus::Failed;
                                    run_error = step_record.error.clone();
                                } else {
                                    step_record.status = RunStatus::Completed;
                                    step_record.output_text = single.content.clone();
                                    step_record.output_json = single.parsed_json;
                                    last_output = Some(single.content);
                                }
                            } else {
                                step_record.status = single.status;
                                step_record.error = single.error;
                                step_record.output_text = single.content;
                                terminal_status = single.status;
                                run_error = step_record.error.clone();
                            }
                        }
                    }
                }
            }

            StepType::Llm => {
                let m_name = model_name.as_deref().unwrap_or(&params.workflow.model);
                let model_cfg = params.models.get(m_name).cloned();
                let prompt_tpl = params
                    .workflow
                    .prompts
                    .get(&step_def.id)
                    .map(|p| p.template.as_str())
                    .unwrap_or("");

                match (model_cfg, render_string(prompt_tpl, &ctx)) {
                    (None, _) => {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(format!("Model `{m_name}` is not configured"));
                        terminal_status = RunStatus::Failed;
                        run_error = step_record.error.clone();
                    }
                    (_, Err(e)) => {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(e.to_string());
                        terminal_status = RunStatus::Failed;
                        run_error = step_record.error.clone();
                    }
                    (Some(m_cfg), Ok(rendered_prompt)) => {
                        step_record.input_summary = params
                            .redactor
                            .redact_str(&truncate_chars(&rendered_prompt, 400));

                        let allowed_tools: Vec<_> = if step_def.tools.is_empty() {
                            Vec::new()
                        } else {
                            params
                                .registry
                                .list_tools()
                                .await
                                .into_iter()
                                .filter(|info| is_allowed_tool(&step_def.tools, &info.name))
                                .collect()
                        };

                        match build_provider(&m_cfg, &params.resolver, &params.redactor) {
                            Err(e) => {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(e.to_string());
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            }
                            Ok(provider) => {
                                let temp = step_def.temperature.or(m_cfg.temperature).unwrap_or_else(
                                    || if step_def.output_schema.is_some() { 0.0 } else { 0.3 },
                                );
                                let mut messages = vec![ChatMessage::user(rendered_prompt)];
                                let mut final_text = String::new();
                                let mut step_failed: Option<String> = None;
                                let mut step_cancelled = false;
                                let mut reasoning_parts: Vec<String> = Vec::new();

                                let max_rounds = params.workflow.max_tool_steps.max(1);
                                for round in 0..=max_rounds {
                                    if is_cancelled(&params.cancel_token) {
                                        step_cancelled = true;
                                        break;
                                    }
                                    if let Some(budget) = &params.workflow.token_budget {
                                        if let Err(msg) = check_workflow_token_budget(
                                            &params.store,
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

                                    let is_final_wrapup = round == max_rounds;
                                    let active_tools = if step_def.output_schema.is_some() {
                                        Vec::new()
                                    } else {
                                        allowed_tools.clone()
                                    };

                                    let comp_opt = tokio::select! {
                                        _ = wait_cancelled(&params.cancel_token) => None,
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

                                    let Some(comp_res) = comp_opt else {
                                        step_cancelled = true;
                                        break;
                                    };

                                    match comp_res {
                                        Err(e) => {
                                            step_failed = Some(e.to_string());
                                            break;
                                        }
                                        Ok(resp) => {
                                            step_record.token_usage.add(&resp.usage);
                                            run.total_tokens.add(&resp.usage);
                                            if let Some(rc) = resp.reasoning_content.as_deref() {
                                                let trimmed = rc.trim();
                                                if !trimmed.is_empty() {
                                                    reasoning_parts.push(trimmed.to_string());
                                                }
                                            }

                                            if resp.tool_calls.is_empty()
                                                || step_def.output_schema.is_some()
                                            {
                                                final_text = params
                                                    .redactor
                                                    .redact_str(&resp.content);
                                                break;
                                            }

                                            if is_final_wrapup {
                                                if !resp.content.trim().is_empty() {
                                                    final_text = params
                                                        .redactor
                                                        .redact_str(&resp.content);
                                                } else {
                                                    step_failed = Some(format!(
                                                        "Exceeded max_tool_steps ({max_rounds}) in LLM step `{}`",
                                                        step_def.id
                                                    ));
                                                }
                                                break;
                                            }

                                            // Preserve assistant message with tool_calls intact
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

                                            // Execute tool_calls concurrently using join_all
                                            let futs = resp.tool_calls.iter().map(|tc| {
                                                let reg = params.registry.clone();
                                                let resolver = params.resolver.clone();
                                                let redactor = params.redactor.clone();
                                                let broker = params.approval_broker.clone();
                                                let store = params.store.clone();
                                                let allowed_set = step_def.tools.clone();
                                                let trace_id = run.trace_id.clone();
                                                let session_id = run.session_id.clone();
                                                let ws_id = run.workspace_id.clone();
                                                let wf_name = run.workflow_name.clone();
                                                let step_id = step_def.id.clone();
                                                let timeout_ms = params.approval_timeout_ms;
                                                let tc = tc.clone();

                                                async move {
                                                    let t0 = Instant::now();
                                                    if !is_allowed_tool(&allowed_set, &tc.function.name)
                                                    {
                                                        let msg = format!(
                                                            "ERROR: tool `{}` is not permitted on step `{}`",
                                                            tc.function.name, step_id
                                                        );
                                                        return (
                                                            tc.id.clone(),
                                                            msg.clone(),
                                                            ToolCallTrace {
                                                                call_id: tc.id,
                                                                tool_name: tc.function.name,
                                                                arguments: Value::String(tc.function.arguments),
                                                                output_summary: msg,
                                                                status: "error".to_string(),
                                                                latency_ms: 0,
                                                                require_approval: false,
                                                            },
                                                        );
                                                    }

                                                    let parsed_args: Value = match serde_json::from_str(
                                                        &tc.function.arguments,
                                                    ) {
                                                        Ok(v) => v,
                                                        Err(err) => {
                                                            let msg = format!(
                                                                "ERROR (malformed JSON arguments): {err}"
                                                            );
                                                            return (
                                                                tc.id.clone(),
                                                                msg.clone(),
                                                                ToolCallTrace {
                                                                    call_id: tc.id,
                                                                    tool_name: tc.function.name,
                                                                    arguments: Value::String(
                                                                        tc.function.arguments,
                                                                    ),
                                                                    output_summary: msg,
                                                                    status: "error".to_string(),
                                                                    latency_ms: 0,
                                                                    require_approval: false,
                                                                },
                                                            );
                                                        }
                                                    };

                                                    let tool_info = reg.get_tool_info(&tc.function.name).await;
                                                    let req_approval = tool_info
                                                        .as_ref()
                                                        .map(|t| t.require_approval)
                                                        .unwrap_or(false);

                                                    if req_approval {
                                                        let _ = store
                                                            .update_run_status(
                                                                &trace_id,
                                                                RunStatus::WaitingApproval,
                                                            )
                                                            .await;
                                                        let decision = broker
                                                            .request_approval(
                                                                &trace_id,
                                                                &session_id,
                                                                &ws_id,
                                                                &wf_name,
                                                                &step_id,
                                                                &tc.function.name,
                                                                redactor.redact_json(&parsed_args),
                                                                timeout_ms,
                                                            )
                                                            .await;
                                                        let _ = store
                                                            .update_run_status(
                                                                &trace_id,
                                                                RunStatus::Running,
                                                            )
                                                            .await;
                                                        if !decision.approved {
                                                            let reason = decision.reason.unwrap_or_else(
                                                                || "Denied by user".to_string(),
                                                            );
                                                            let msg = format!(
                                                                "APPROVAL_DENIED: {reason}"
                                                            );
                                                            return (
                                                                tc.id.clone(),
                                                                msg.clone(),
                                                                ToolCallTrace {
                                                                    call_id: tc.id,
                                                                    tool_name: tc.function.name,
                                                                    arguments: redactor
                                                                        .redact_json(&parsed_args),
                                                                    output_summary: msg,
                                                                    status: "rejected".to_string(),
                                                                    latency_ms: t0
                                                                        .elapsed()
                                                                        .as_millis()
                                                                        as u64,
                                                                    require_approval: true,
                                                                },
                                                            );
                                                        }
                                                    }

                                                    let outcome = reg
                                                        .execute(
                                                            &tc.function.name,
                                                            &parsed_args,
                                                            &resolver,
                                                            &redactor,
                                                        )
                                                        .await;
                                                    let ok = outcome.is_ok();
                                                    let text = redactor
                                                        .redact_str(&outcome.into_tool_content());
                                                    (
                                                        tc.id.clone(),
                                                        text.clone(),
                                                        ToolCallTrace {
                                                            call_id: tc.id,
                                                            tool_name: tc.function.name,
                                                            arguments: redactor
                                                                .redact_json(&parsed_args),
                                                            output_summary: truncate_chars(&text, 500),
                                                            status: if ok { "ok" } else { "error" }
                                                                .to_string(),
                                                            latency_ms: t0.elapsed().as_millis()
                                                                as u64,
                                                            require_approval: req_approval,
                                                        },
                                                    )
                                                }
                                            });

                                            let results_opt = tokio::select! {
                                                _ = wait_cancelled(&params.cancel_token) => None,
                                                r = join_all(futs) => Some(r),
                                            };
                                            let Some(results) = results_opt else {
                                                step_cancelled = true;
                                                break;
                                            };
                                            for (call_id, content, trace_entry) in results {
                                                step_record.tool_calls.push(trace_entry);
                                                messages.push(ChatMessage::tool(call_id, content));
                                            }
                                            if round + 1 == max_rounds && !allowed_tools.is_empty() {
                                                messages.push(ChatMessage::user(format!(
                                                    "已达到当前步骤的最大工具调用轮数上限（{max_rounds} 轮）。请停止继续调用任何工具，直接基于上述已获取的工具结果进行完整、准确的总结输出；如有未覆盖到的部分请明确说明。"
                                                )));
                                            }
                                        }
                                    }
                                }

                                if !reasoning_parts.is_empty() {
                                    step_record.reasoning_text = Some(
                                        params.redactor.redact_str(&reasoning_parts.join("\n\n")),
                                    );
                                }

                                if step_cancelled {
                                    step_record.status = RunStatus::Cancelled;
                                    step_record.error = Some("Cancelled by user".to_string());
                                    terminal_status = RunStatus::Cancelled;
                                    run_error = step_record.error.clone();
                                } else if let Some(err) = step_failed {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(err);
                                    terminal_status = RunStatus::Failed;
                                    run_error = step_record.error.clone();
                                } else {
                                    let parsed_json = serde_json::from_str::<Value>(&final_text).ok();
                                    ctx.record_step_output(
                                        step_def.id.clone(),
                                        StepOutputValue {
                                            raw: final_text.clone(),
                                            parsed: parsed_json.clone(),
                                        },
                                    );
                                    if step_def.append_context && !final_text.trim().is_empty() {
                                        append_evidence_entry(
                                            &mut ctx,
                                            &step_def.id,
                                            visit_count,
                                            &final_text,
                                            params.workflow.max_context_chars,
                                        );
                                    }
                                    if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                        step_record.status = RunStatus::Failed;
                                        step_record.error = Some(e);
                                        terminal_status = RunStatus::Failed;
                                        run_error = step_record.error.clone();
                                    } else {
                                        step_record.status = RunStatus::Completed;
                                        step_record.output_text = final_text.clone();
                                        step_record.output_json = parsed_json;
                                        last_output = Some(final_text);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            StepType::Branch => {
                let on_tpl = step_def.on.as_deref().unwrap_or("");
                match render_string(on_tpl, &ctx) {
                    Err(e) => {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(e.to_string());
                        terminal_status = RunStatus::Failed;
                        run_error = step_record.error.clone();
                    }
                    Ok(val) => {
                        let trimmed = val.trim().to_string();
                        step_record.input_summary = format!("on={trimmed}");
                        let matched = if let Some(target) = step_def.cases.get(&trimmed) {
                            Some((trimmed.clone(), target.clone()))
                        } else if trimmed.is_empty() {
                            if let Some(target) = step_def.cases.get(BRANCH_EMPTY_CASE) {
                                Some((BRANCH_EMPTY_CASE.to_string(), target.clone()))
                            } else if let Some(def) = step_def.cases.get("default") {
                                Some(("default".to_string(), def.clone()))
                            } else {
                                None
                            }
                        } else if let Some(target) = step_def.cases.get(BRANCH_NON_EMPTY_CASE) {
                            Some((BRANCH_NON_EMPTY_CASE.to_string(), target.clone()))
                        } else if let Some(def) = step_def.cases.get("default") {
                            Some(("default".to_string(), def.clone()))
                        } else {
                            None
                        };
                        match matched {
                            None => {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(format!(
                                    "Branch `{}` value `{trimmed}` matched no case and no `default`",
                                    step_def.id
                                ));
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            }
                            Some((matched_case, target_id)) => {
                                if target_id == END_TARGET_ID {
                                    if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                        step_record.status = RunStatus::Failed;
                                        step_record.error = Some(e);
                                        terminal_status = RunStatus::Failed;
                                        run_error = step_record.error.clone();
                                    } else {
                                        step_record.status = RunStatus::Completed;
                                        step_record.output_text = target_id.clone();
                                        step_record.branch_decision = Some(BranchDecision {
                                            on_value: trimmed,
                                            matched_case,
                                            target_step_id: target_id,
                                        });
                                        should_terminate = true;
                                    }
                                } else {
                                    match step_index_map.get(&target_id).copied() {
                                        None => {
                                            step_record.status = RunStatus::Failed;
                                            step_record.error = Some(format!(
                                                "Branch `{}` target `{target_id}` not found",
                                                step_def.id
                                            ));
                                            terminal_status = RunStatus::Failed;
                                            run_error = step_record.error.clone();
                                        }
                                        Some(target_idx) => {
                                            if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                                step_record.status = RunStatus::Failed;
                                                step_record.error = Some(e);
                                                terminal_status = RunStatus::Failed;
                                                run_error = step_record.error.clone();
                                            } else {
                                                step_record.status = RunStatus::Completed;
                                                step_record.output_text = target_id.clone();
                                                step_record.branch_decision = Some(BranchDecision {
                                                    on_value: trimmed,
                                                    matched_case,
                                                    target_step_id: target_id,
                                                });
                                                next_cursor = Some(target_idx);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            StepType::Workflow => {
                if params.depth >= params.workflow.max_depth {
                    step_record.status = RunStatus::Failed;
                    step_record.error = Some(format!(
                        "Exceeded max_depth ({}) calling sub-workflow from `{}`",
                        params.workflow.max_depth, step_def.id
                    ));
                    terminal_status = RunStatus::Failed;
                    run_error = step_record.error.clone();
                } else if step_def.foreach.is_some() {
                    match resolve_foreach_items(step_def.foreach.as_deref(), &ctx) {
                        Err(e) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        }
                        Ok(items) => {
                            let item_var = step_def
                                .item_var
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("item")
                                .to_string();
                            step_record.input_summary =
                                format!("fan-out sub-workflow over {} item(s)", items.len());
                            let mut item_results = Vec::with_capacity(items.len());
                            let mut processed = 0usize;
                            let mut skipped = 0usize;
                            let mut failed = 0usize;
                            let mut aborted_status: Option<(RunStatus, Option<String>)> = None;

                            for (idx, item_val) in items.iter().enumerate() {
                                if is_cancelled(&params.cancel_token) {
                                    aborted_status = Some((
                                        RunStatus::Cancelled,
                                        Some("Cancelled by user".to_string()),
                                    ));
                                    break;
                                }
                                let mut item_ctx = ctx.clone();
                                item_ctx.item = Some((item_var.clone(), item_val.clone()));
                                item_ctx.item_index = Some(idx);

                                let ck = match eval_optional_checkpoint(
                                    step_def.checkpoint_key.as_deref(),
                                    &item_ctx,
                                ) {
                                    Ok(v) => v,
                                    Err(e) => {
                                        failed += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "status": "failed",
                                            "error": e
                                        }));
                                        continue;
                                    }
                                };
                                if let Some(ref key) = ck {
                                    if params
                                        .store
                                        .has_checkpoint(&params.workspace.id, &run.workflow_name, key)
                                        .await
                                        .unwrap_or(false)
                                    {
                                        skipped += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "checkpoint_key": key,
                                            "skipped": true,
                                            "status": "skipped"
                                        }));
                                        continue;
                                    }
                                }

                                let child_res = execute_single_subworkflow(
                                    &params,
                                    &run,
                                    step_def,
                                    &item_ctx,
                                )
                                .await;
                                match child_res {
                                    Err(e) => {
                                        failed += 1;
                                        item_results.push(serde_json::json!({
                                            "index": idx,
                                            "checkpoint_key": ck,
                                            "status": "failed",
                                            "error": e
                                        }));
                                    }
                                    Ok((child_run, _, _)) => {
                                        if child_run.status == RunStatus::Cancelled {
                                            aborted_status =
                                                Some((RunStatus::Cancelled, child_run.error));
                                            break;
                                        }
                                        if child_run.status == RunStatus::Completed {
                                            processed += 1;
                                            if let Some(ref key) = ck {
                                                let _ = params
                                                    .store
                                                    .commit_checkpoint(
                                                        &params.workspace.id,
                                                        &run.workflow_name,
                                                        key,
                                                        &child_run.trace_id,
                                                    )
                                                    .await;
                                            }
                                            let child_out =
                                                child_run.final_output.unwrap_or_default();
                                            let child_val = serde_json::from_str::<Value>(&child_out)
                                                .unwrap_or(Value::String(child_out));
                                            item_results.push(serde_json::json!({
                                                "index": idx,
                                                "workflow": child_run.workflow_name,
                                                "trace_id": child_run.trace_id,
                                                "checkpoint_key": ck,
                                                "status": "completed",
                                                "output": child_val
                                            }));
                                        } else {
                                            failed += 1;
                                            item_results.push(serde_json::json!({
                                                "index": idx,
                                                "workflow": child_run.workflow_name,
                                                "trace_id": child_run.trace_id,
                                                "checkpoint_key": ck,
                                                "status": child_run.status.as_str(),
                                                "error": child_run.error
                                            }));
                                        }
                                    }
                                }
                            }

                            if let Some((st, err)) = aborted_status {
                                step_record.status = st;
                                step_record.error = err;
                                terminal_status = st;
                                run_error = step_record.error.clone();
                            } else {
                                let agg = serde_json::json!({
                                    "items": item_results,
                                    "processed": processed,
                                    "skipped": skipped,
                                    "failed": failed
                                });
                                let agg_str = if items.is_empty() {
                                    "No items to process (0)".to_string()
                                } else {
                                    serde_json::to_string_pretty(&agg)
                                        .unwrap_or_else(|_| agg.to_string())
                                };
                                ctx.record_step_output(
                                    step_def.id.clone(),
                                    StepOutputValue {
                                        raw: agg_str.clone(),
                                        parsed: Some(agg.clone()),
                                    },
                                );
                                if step_def.append_context && !items.is_empty() {
                                    append_evidence_entry(
                                        &mut ctx,
                                        &step_def.id,
                                        visit_count,
                                        &agg_str,
                                        params.workflow.max_context_chars,
                                    );
                                }
                                if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(e);
                                    terminal_status = RunStatus::Failed;
                                    run_error = step_record.error.clone();
                                } else {
                                    step_record.status = RunStatus::Completed;
                                    step_record.output_text = agg_str.clone();
                                    step_record.output_json = Some(agg);
                                    last_output = Some(agg_str);
                                }
                            }
                        }
                    }
                } else {
                    match eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), &ctx) {
                        Err(e) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        }
                        Ok(Some(ck))
                            if params
                                .store
                                .has_checkpoint(&params.workspace.id, &run.workflow_name, &ck)
                                .await
                                .unwrap_or(false) =>
                        {
                            let skip_val = serde_json::json!({
                                "skipped": true,
                                "reason": "checkpoint_exists",
                                "checkpoint_key": ck
                            });
                            let skip_str = skip_val.to_string();
                            step_record.input_summary =
                                format!("sub-workflow (skipped checkpoint={ck})");
                            ctx.record_step_output(
                                step_def.id.clone(),
                                StepOutputValue {
                                    raw: skip_str.clone(),
                                    parsed: Some(skip_val.clone()),
                                },
                            );
                            if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(e);
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            } else {
                                step_record.status = RunStatus::Completed;
                                step_record.output_text = skip_str.clone();
                                step_record.output_json = Some(skip_val);
                                last_output = Some(skip_str);
                            }
                        }
                        Ok(ck) => match execute_single_subworkflow(&params, &run, step_def, &ctx)
                            .await
                        {
                            Err(e) => {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(e);
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            }
                            Ok((child_run, on_val, matched_case)) => {
                                step_record.input_summary = match (&on_val, &matched_case) {
                                    (Some(ov), Some(mc)) => format!(
                                        "on={ov} ({mc}) -> workflow `{}`",
                                        child_run.workflow_name
                                    ),
                                    _ => format!("workflow `{}`", child_run.workflow_name),
                                };
                                if let (Some(ov), Some(mc)) = (on_val, matched_case) {
                                    step_record.branch_decision = Some(BranchDecision {
                                        on_value: ov,
                                        matched_case: mc,
                                        target_step_id: child_run.workflow_name.clone(),
                                    });
                                }

                                let child_out = child_run.final_output.clone().unwrap_or_default();
                                let parsed_inner = serde_json::from_str::<Value>(&child_out).ok();
                                let wrapper_json = serde_json::json!({
                                    "workflow": child_run.workflow_name,
                                    "trace_id": child_run.trace_id,
                                    "status": child_run.status.as_str(),
                                    "output": child_out,
                                    "parsed": parsed_inner,
                                });

                                if child_run.status == RunStatus::Completed {
                                    if let Some(ref key) = ck {
                                        let _ = params
                                            .store
                                            .commit_checkpoint(
                                                &params.workspace.id,
                                                &run.workflow_name,
                                                key,
                                                &child_run.trace_id,
                                            )
                                            .await;
                                    }
                                    ctx.record_step_output(
                                        step_def.id.clone(),
                                        StepOutputValue {
                                            raw: child_out.clone(),
                                            parsed: Some(wrapper_json.clone()),
                                        },
                                    );
                                    if step_def.append_context && !child_out.trim().is_empty() {
                                        append_evidence_entry(
                                            &mut ctx,
                                            &step_def.id,
                                            visit_count,
                                            &child_out,
                                            params.workflow.max_context_chars,
                                        );
                                    }
                                    if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                        step_record.status = RunStatus::Failed;
                                        step_record.error = Some(e);
                                        terminal_status = RunStatus::Failed;
                                        run_error = step_record.error.clone();
                                    } else {
                                        step_record.status = RunStatus::Completed;
                                        step_record.output_text = child_out.clone();
                                        step_record.output_json = Some(wrapper_json);
                                        last_output = Some(child_out);
                                    }
                                } else {
                                    step_record.status = child_run.status;
                                    step_record.output_text = child_out;
                                    step_record.output_json = Some(wrapper_json);
                                    step_record.error = child_run.error.or_else(|| {
                                        Some(format!(
                                            "Sub-workflow `{}` finished with status `{}`",
                                            child_run.workflow_name,
                                            child_run.status.as_str()
                                        ))
                                    });
                                    terminal_status = child_run.status;
                                    run_error = step_record.error.clone();
                                }
                            }
                        },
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
                        if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e);
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
                        } else {
                            step_record.status = RunStatus::Completed;
                            step_record.input_summary = "static end (0 tokens)".to_string();
                            step_record.output_text = last_output.clone().unwrap_or_default();
                            should_terminate = true;
                        }
                    }
                    Some(tpl) => match render_string(tpl, &ctx) {
                        Err(e) => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(e.to_string());
                            terminal_status = RunStatus::Failed;
                            run_error = step_record.error.clone();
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
                                    &mut ctx,
                                    &step_def.id,
                                    visit_count,
                                    &redacted,
                                    params.workflow.max_context_chars,
                                );
                            }
                            last_output = Some(redacted);
                            if let Err(e) = apply_set_state(&step_def.set_state, &mut ctx) {
                                step_record.status = RunStatus::Failed;
                                step_record.error = Some(e);
                                terminal_status = RunStatus::Failed;
                                run_error = step_record.error.clone();
                            } else {
                                step_record.status = RunStatus::Completed;
                                should_terminate = true;
                            }
                        }
                    },
                }
            }
        }

        if timed_out.load(Ordering::SeqCst) && step_record.status == RunStatus::Cancelled {
            let label = timeout_label.as_deref().unwrap_or("configured limit");
            let msg = format!("Workflow timed out after {label}");
            step_record.status = RunStatus::Failed;
            step_record.error = Some(msg.clone());
            terminal_status = RunStatus::Failed;
            run_error = Some(msg);
        }

        step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
        step_record.finished_at = Some(Utc::now().to_rfc3339());
        params.store.finish_step(&step_record).await?;
        let _ = append_step_trace(
            ws_path,
            &run.workflow_name,
            &run.session_id,
            &step_record,
            &params.redactor,
        );
        let _ = params.events_tx.send(RunEvent::StepFinished {
            trace_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            step: step_record.clone(),
        });

        if step_record.status != RunStatus::Completed {
            break;
        }

        if should_terminate {
            break;
        }
        if let Some(target_idx) = next_cursor {
            cursor = target_idx;
            continue;
        }
        if step_def.terminal {
            break;
        }
        if let Some(next_id) = &step_def.next {
            if next_id == END_TARGET_ID {
                break;
            }
            let Some(&idx) = step_index_map.get(next_id) else {
                terminal_status = RunStatus::Failed;
                run_error = Some(format!("Step `{}` next `{next_id}` missing", step_def.id));
                break;
            };
            cursor = idx;
            continue;
        }
        if cursor + 1 < params.workflow.steps.len() {
            cursor += 1;
        } else {
            break;
        }
    }

    if let Some(handle) = watchdog_handle {
        handle.abort();
    }
    if timed_out.load(Ordering::SeqCst) {
        params.approval_broker.cancel_for_trace(&run.trace_id).await;
        let label = timeout_label.as_deref().unwrap_or("configured limit");
        terminal_status = RunStatus::Failed;
        run_error = Some(format!("Workflow timed out after {label}"));
    }

    run.status = terminal_status;
    run.final_output = last_output.map(|o| params.redactor.redact_str(&o));
    run.error = run_error.map(|e| params.redactor.redact_str(&e));
    run.latency_ms = run_start.elapsed().as_millis() as u64;
    run.finished_at = Some(Utc::now().to_rfc3339());

    params.store.finish_run(&run).await?;
    let _ = params.events_tx.send(RunEvent::RunFinished { run: run.clone() });

    Ok(run)
}

struct SingleToolExecResult {
    status: RunStatus,
    content: String,
    parsed_json: Option<Value>,
    error: Option<String>,
    trace_entry: Option<ToolCallTrace>,
}

async fn execute_single_tool(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_id: &str,
    call_id: String,
    tool_name: &str,
    rendered_args: Value,
    elapsed_ms: u64,
) -> SingleToolExecResult {
    let tool_info = params.registry.get_tool_info(tool_name).await;
    let requires_approval = tool_info.as_ref().map(|t| t.require_approval).unwrap_or(false);

    if requires_approval {
        let _ = params
            .store
            .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
            .await;
        let decision_opt = tokio::select! {
            _ = wait_cancelled(&params.cancel_token) => None,
            d = params.approval_broker.request_approval(
                &run.trace_id,
                &run.session_id,
                &run.workspace_id,
                &run.workflow_name,
                step_id,
                tool_name,
                params.redactor.redact_json(&rendered_args),
                params.approval_timeout_ms,
            ) => Some(d),
        };
        match decision_opt {
            None => {
                return SingleToolExecResult {
                    status: RunStatus::Cancelled,
                    content: String::new(),
                    parsed_json: None,
                    error: Some("Cancelled by user".to_string()),
                    trace_entry: None,
                };
            }
            Some(decision) => {
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                if !decision.approved {
                    let reason = decision
                        .reason
                        .unwrap_or_else(|| "Rejected by reviewer".to_string());
                    let err_msg = format!("Approval rejected: {reason}");
                    return SingleToolExecResult {
                        status: RunStatus::Rejected,
                        content: String::new(),
                        parsed_json: None,
                        error: Some(err_msg),
                        trace_entry: Some(ToolCallTrace {
                            call_id,
                            tool_name: tool_name.to_string(),
                            arguments: params.redactor.redact_json(&rendered_args),
                            output_summary: format!("APPROVAL_DENIED: {reason}"),
                            status: "rejected".to_string(),
                            latency_ms: elapsed_ms,
                            require_approval: true,
                        }),
                    };
                }
            }
        }
    }

    let t0 = Instant::now();
    let outcome_opt = tokio::select! {
        _ = wait_cancelled(&params.cancel_token) => None,
        out = params.registry.execute(
            tool_name,
            &rendered_args,
            &params.resolver,
            &params.redactor,
        ) => Some(out),
    };
    match outcome_opt {
        None => SingleToolExecResult {
            status: RunStatus::Cancelled,
            content: String::new(),
            parsed_json: None,
            error: Some("Cancelled by user".to_string()),
            trace_entry: None,
        },
        Some(outcome) => {
            let t_ms = t0.elapsed().as_millis() as u64;
            let ok = outcome.is_ok();
            let content = params.redactor.redact_str(&outcome.into_tool_content());
            let parsed_json = if ok {
                serde_json::from_str::<Value>(&content).ok()
            } else {
                None
            };
            SingleToolExecResult {
                status: if ok {
                    RunStatus::Completed
                } else {
                    RunStatus::Failed
                },
                error: if ok { None } else { Some(content.clone()) },
                trace_entry: Some(ToolCallTrace {
                    call_id,
                    tool_name: tool_name.to_string(),
                    arguments: params.redactor.redact_json(&rendered_args),
                    output_summary: truncate_chars(&content, 500),
                    status: if ok { "ok" } else { "error" }.to_string(),
                    latency_ms: t_ms,
                    require_approval: requires_approval,
                }),
                content,
                parsed_json,
            }
        }
    }
}

async fn execute_single_subworkflow(
    params: &ExecuteRunParams,
    parent_run: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
) -> Result<(RunRecord, Option<String>, Option<String>), String> {
    let (target_wf_name, on_val, matched_case) = resolve_sub_workflow_name(step_def, ctx)?;
    let child_input = render_tool_args(&step_def.args, ctx).map_err(|e| e.to_string())?;
    let ws_path = Path::new(&params.workspace.path);
    let child_wf = load_workspace_workflow(ws_path, &target_wf_name)?;
    let child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());

    let child_params = ExecuteRunParams {
        trace_id: child_trace_id,
        session_id: parent_run.session_id.clone(),
        workspace: params.workspace.clone(),
        workflow: child_wf,
        input: child_input,
        source: format!("subworkflow:{}", parent_run.workflow_name),
        models: params.models.clone(),
        registry: params.registry.clone(),
        resolver: params.resolver.clone(),
        redactor: params.redactor.clone(),
        store: params.store.clone(),
        approval_broker: params.approval_broker.clone(),
        events_tx: params.events_tx.clone(),
        approval_timeout_ms: params.approval_timeout_ms,
        cancel_token: params.cancel_token.clone(),
        depth: params.depth + 1,
        parent_trace_id: Some(parent_run.trace_id.clone()),
    };

    let child_run = Box::pin(execute_workflow_run(child_params)).await?;
    Ok((child_run, on_val, matched_case))
}

fn resolve_sub_workflow_name(
    step_def: &StepDefinition,
    ctx: &RunContext,
) -> Result<(String, Option<String>, Option<String>), String> {
    if let Some(static_tpl) = step_def
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let rendered = render_string(static_tpl, ctx).map_err(|e| e.to_string())?;
        let trimmed = rendered.trim().to_string();
        if trimmed.is_empty() {
            return Err(format!(
                "Workflow step `{}` resolved empty workflow name",
                step_def.id
            ));
        }
        return Ok((trimmed, None, None));
    }

    let on_tpl = step_def.workflow_on.as_deref().unwrap_or("");
    let on_val = render_string(on_tpl, ctx).map_err(|e| e.to_string())?;
    let trimmed = on_val.trim().to_string();
    if let Some(target) = step_def.workflow_cases.get(&trimmed) {
        return Ok((target.clone(), Some(trimmed.clone()), Some(trimmed)));
    }
    if let Some(target) = step_def.workflow_cases.get("default") {
        return Ok((
            target.clone(),
            Some(trimmed),
            Some("default".to_string()),
        ));
    }
    Err(format!(
        "Workflow step `{}` value `{trimmed}` matched no case in `workflow_cases` and no `default`",
        step_def.id
    ))
}

fn load_workspace_workflow(ws_path: &Path, name: &str) -> Result<ParsedWorkflow, String> {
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
    Err(format!("Sub-workflow `{name}` not found in `{}`", wf_dir.display()))
}

fn resolve_foreach_items(foreach_expr: Option<&str>, ctx: &RunContext) -> Result<Vec<Value>, String> {
    let Some(expr) = foreach_expr.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let val = render_json_value(&Value::String(expr.to_string()), ctx).map_err(|e| e.to_string())?;
    match val {
        Value::Array(arr) => Ok(arr),
        Value::Null => Ok(Vec::new()),
        Value::String(s) if s.trim().is_empty() => Ok(Vec::new()),
        Value::String(s) => match serde_json::from_str::<Value>(&s) {
            Ok(Value::Array(arr)) => Ok(arr),
            Ok(Value::Null) => Ok(Vec::new()),
            _ => Err(format!("`foreach` expression `{expr}` did not resolve to an array")),
        },
        other => Err(format!(
            "`foreach` expression `{expr}` resolved to non-array value: {other}"
        )),
    }
}

fn eval_optional_checkpoint(tpl: Option<&str>, ctx: &RunContext) -> Result<Option<String>, String> {
    let Some(raw) = tpl.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let rendered = render_string(raw, ctx).map_err(|e| e.to_string())?;
    let trimmed = rendered.trim().to_string();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed))
    }
}

fn apply_set_state(
    set_state: &BTreeMap<String, Value>,
    ctx: &mut RunContext,
) -> Result<(), String> {
    if set_state.is_empty() {
        return Ok(());
    }
    // Render against pre-update context so keys inside one step don't depend on iteration order.
    let snapshot = ctx.clone();
    for (k, v) in set_state {
        let rendered = render_json_value(v, &snapshot).map_err(|e| e.to_string())?;
        ctx.state.insert(k.clone(), rendered);
    }
    Ok(())
}

fn append_evidence_entry(
    ctx: &mut RunContext,
    step_id: &str,
    visit_count: usize,
    text: &str,
    max_chars: usize,
) {
    let entry = format!("[{step_id} #{visit_count}]\n{}", text.trim());
    ctx.context_entries.push(entry);
    if max_chars == 0 {
        return;
    }
    while ctx.context_entries.len() > 1 {
        let total: usize = ctx.context_entries.iter().map(|s| s.chars().count() + 2).sum();
        if total <= max_chars {
            break;
        }
        ctx.context_entries.remove(0);
    }
    if let Some(only) = ctx.context_entries.first_mut() {
        if only.chars().count() > max_chars {
            *only = format!("{}...[truncated]", truncate_chars(only, max_chars.saturating_sub(14)));
        }
    }
}
