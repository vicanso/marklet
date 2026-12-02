use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::template::{
    expand_prompt_partials, render_json_value, render_string, render_tool_args, EvidenceEntry,
    RunContext, StepOutputValue,
};
use crate::config::workflow::{
    is_allowed_tool, parse_step_timeout, parse_workflow_markdown, resolve_case_map,
    NormalizedTokenBudget, ParsedWorkflow, StepDefinition, StepType, TokenBudgetStatus,
    END_TARGET_ID,
};
use crate::llm::{build_provider, complete_with_structured_fallback, ChatMessage, TokenUsage};
use crate::registry::bash::{truncate_chars, ToolExecOutcome};
use crate::registry::{ToolRegistry, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::store::trace_jsonl::append_step_trace;
use crate::testing::{TestMockOutcome, TestSandbox};

use super::approval::{ApprovalBroker, HumanInputOutcome};
use super::events::{
    BranchDecision, RunEvent, RunOrigin, RunRecord, RunStatus, StepExecutionRecord, ToolCallTrace,
};

tokio::task_local! {
    static ACTIVE_TEST_SANDBOX: Arc<TestSandbox>;
}

pub fn current_test_sandbox() -> Option<Arc<TestSandbox>> {
    ACTIVE_TEST_SANDBOX.try_with(|sb| sb.clone()).ok()
}

pub async fn execute_workflow_run_in_sandbox(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    sandbox: Arc<TestSandbox>,
) -> Result<RunRecord, String> {
    ACTIVE_TEST_SANDBOX
        .scope(sandbox, execute_workflow_run_with_origin(params, origin))
        .await
}

fn is_test_isolation_error(err: &str) -> bool {
    err.starts_with("unmocked_tool:")
        || err.starts_with("unmocked_side_effect_tool:")
        || err.starts_with("unmocked_llm_step:")
        || err.starts_with("unmocked_input_step:")
}

#[derive(Clone)]
pub struct ExecuteRunParams {
    pub trace_id: String,
    pub session_id: String,
    pub workspace: WorkspaceRecord,
    pub workflow: ParsedWorkflow,
    pub input: Value,
    pub source: String,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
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

fn validate_tool_output_against_schema(
    tool_name: &str,
    schema: &Value,
    raw_text: &str,
) -> Result<Value, String> {
    let validator = jsonschema::validator_for(schema).map_err(|e| {
        format!("tool_output_schema_violation: invalid output_schema on tool `{tool_name}`: {e}")
    })?;
    let parsed: Value = serde_json::from_str(raw_text).map_err(|e| {
        format!("tool_output_schema_violation: tool `{tool_name}` output is not valid JSON: {e}")
    })?;
    let errors: Vec<String> = validator
        .iter_errors(&parsed)
        .map(|err| format!("{} ({})", err, err.instance_path))
        .collect();
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(format!(
            "tool_output_schema_violation: tool `{tool_name}` output failed output_schema: {}",
            errors.join("; ")
        ))
    }
}

fn resolve_step_llm_model<'a>(
    step_def: &'a StepDefinition,
    workflow: &'a ParsedWorkflow,
    default_model: Option<&'a str>,
) -> Option<&'a str> {
    step_def
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            workflow
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| default_model.map(str::trim).filter(|s| !s.is_empty()))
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

pub async fn execute_workflow_run(params: ExecuteRunParams) -> Result<RunRecord, String> {
    execute_workflow_run_with_origin(params, None).await
}

pub async fn execute_workflow_run_with_origin(
    mut params: ExecuteRunParams,
    origin: Option<RunOrigin>,
) -> Result<RunRecord, String> {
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
        origin: origin.unwrap_or_else(|| RunOrigin::from_source(&params.source)),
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

        let step_def = &params.workflow.steps[cursor];
        let parallel_group_opt = if matches!(step_def.step_type, StepType::Branch | StepType::End) {
            None
        } else {
            step_def
                .parallel
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };

        if let Some(group_name) = parallel_group_opt {
            let mut end_idx = cursor;
            while end_idx + 1 < params.workflow.steps.len() {
                let next_st = &params.workflow.steps[end_idx + 1];
                let next_grp = if matches!(next_st.step_type, StepType::Branch | StepType::End) {
                    None
                } else {
                    next_st
                        .parallel
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                };
                if next_grp == Some(group_name.as_str()) {
                    end_idx += 1;
                } else {
                    break;
                }
            }
            let member_count = end_idx - cursor + 1;
            if executed_steps + member_count > params.workflow.max_workflow_steps {
                terminal_status = RunStatus::Failed;
                run_error = Some(format!(
                    "Exceeded max_workflow_steps ({}) — possible cycle",
                    params.workflow.max_workflow_steps
                ));
                break;
            }

            // Stage 1: Group Loop Budget checked on first member BEFORE starting any member.
            let first_visit = {
                let entry = ctx.step_visits.entry(step_def.id.clone()).or_insert(0);
                *entry += 1;
                *entry
            };
            if let Some(max_visits) = step_def.max_visits {
                if first_visit > max_visits {
                    let step_idx = executed_steps;
                    executed_steps += 1;
                    ctx.executed_steps = executed_steps;
                    let step_timer = Instant::now();
                    let mut step_record = build_initial_step_record(
                        &run.trace_id,
                        step_idx,
                        step_def,
                        None,
                        Some(group_name.clone()),
                    );
                    let _ = params.events_tx.send(RunEvent::StepStarted {
                        trace_id: run.trace_id.clone(),
                        session_id: run.session_id.clone(),
                        step_id: step_def.id.clone(),
                        step_type: step_record.step_type.clone(),
                        step_index: step_idx,
                    });
                    step_record.id = params.store.insert_step(&step_record).await?;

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
                        step_record.input_summary = format!(
                            "loop_budget visits={first_visit}/{max_visits} -> {fallback_id}"
                        );
                        step_record.output_text = fallback_id.clone();
                        step_record.branch_decision = Some(BranchDecision {
                            on_value: format!("visits={first_visit} > max_visits={max_visits}"),
                            matched_case: "on_limit".to_string(),
                            target_step_id: fallback_id.clone(),
                        });
                        step_record.latency_ms = step_timer.elapsed().as_millis() as u64;
                        step_record.finished_at = Some(Utc::now().to_rfc3339());
                        ctx.record_step_error(step_def.id.clone(), "");
                        ctx.record_step_meta(
                            step_def.id.clone(),
                            build_step_meta(
                                RunStatus::Completed,
                                1,
                                step_record.latency_ms,
                                None,
                            ),
                        );
                        params.store.finish_step(&step_record).await?;
                        if current_test_sandbox().is_none() {
                            let _ = append_step_trace(
                                ws_path,
                                &run.workflow_name,
                                &run.session_id,
                                &step_record,
                                &params.redactor,
                            );
                        }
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

            for m_idx in (cursor + 1)..=end_idx {
                let m_id = &params.workflow.steps[m_idx].id;
                let entry = ctx.step_visits.entry(m_id.clone()).or_insert(0);
                *entry += 1;
            }
            let base_step_idx = executed_steps;
            executed_steps += member_count;
            ctx.executed_steps = executed_steps;

            let mut records: Vec<(usize, &StepDefinition, usize, usize, StepExecutionRecord)> =
                Vec::with_capacity(member_count);
            for offset in 0..member_count {
                let m_idx = cursor + offset;
                let m_def = &params.workflow.steps[m_idx];
                let m_step_idx = base_step_idx + offset;
                let m_visit = ctx.step_visits[&m_def.id];
                let m_model = if m_def.step_type == StepType::Llm {
                    resolve_step_llm_model(m_def, &params.workflow, params.default_model.as_deref())
                        .map(str::to_string)
                } else {
                    None
                };
                let mut rec = build_initial_step_record(
                    &run.trace_id,
                    m_step_idx,
                    m_def,
                    m_model,
                    Some(group_name.clone()),
                );
                let _ = params.events_tx.send(RunEvent::StepStarted {
                    trace_id: run.trace_id.clone(),
                    session_id: run.session_id.clone(),
                    step_id: m_def.id.clone(),
                    step_type: rec.step_type.clone(),
                    step_index: m_step_idx,
                });
                rec.id = params.store.insert_step(&rec).await?;
                records.push((m_idx, m_def, m_visit, m_step_idx, rec));
            }

            let pre_group_ctx = ctx.clone();
            let run_seed = run.clone();
            let group_cancel = params
                .cancel_token
                .as_ref()
                .map(CancellationToken::child_token)
                .unwrap_or_default();
            let group_params = ExecuteRunParams {
                cancel_token: Some(group_cancel.clone()),
                ..params.clone()
            };

            let member_futs = records.iter().map(|(_, m_def, _, m_step_idx, rec)| {
                let gp = group_params.clone();
                let rs = run_seed.clone();
                let ctx_snap = pre_group_ctx.clone();
                let gc = group_cancel.clone();
                let model_opt = rec.model.clone();
                let s_idx = *m_step_idx;
                async move {
                    let out = execute_action_step_core(
                        &gp,
                        &rs,
                        m_def,
                        &ctx_snap,
                        model_opt.as_deref(),
                        s_idx,
                    )
                    .await;
                    if out.aborted.is_some() {
                        gc.cancel();
                    }
                    out
                }
            });
            let outcomes = join_all(member_futs).await;

            let mut aborted_group: Option<(RunStatus, Option<String>)> = None;
            let mut first_failed: Option<(&StepDefinition, RunStatus, Option<String>)> = None;

            for ((_, m_def, m_visit, _, mut rec), out) in
                records.into_iter().zip(outcomes.into_iter())
            {
                run.total_tokens.add(&out.run_token_delta);
                rec.input_summary = out.input_summary;
                rec.output_text = out.output_text.clone();
                rec.output_json = out.output_json.clone();
                rec.tool_calls = out.tool_calls;
                rec.branch_decision = out.branch_decision;
                rec.token_usage = out.token_usage;
                rec.reasoning_text = out.reasoning_text;
                rec.attempts = out.attempts;
                rec.latency_ms = out.latency_ms;
                rec.finished_at = Some(out.finished_at);
                rec.status = out.status;
                rec.error = out.error;

                if timed_out.load(Ordering::SeqCst) && rec.status == RunStatus::Cancelled {
                    let label = timeout_label.as_deref().unwrap_or("configured limit");
                    rec.status = RunStatus::Failed;
                    rec.error = Some(format!("Workflow timed out after {label}"));
                }

                if out.should_record_output {
                    ctx.record_step_output(
                        m_def.id.clone(),
                        StepOutputValue {
                            raw: out.output_text.clone(),
                            parsed: out.ctx_parsed.or_else(|| out.output_json.clone()),
                        },
                    );
                }
                if rec.status == RunStatus::Completed {
                    if let Some(ev) = out.append_evidence {
                        append_evidence_entry(
                            &mut ctx,
                            &m_def.id,
                            m_visit,
                            &ev,
                            params.workflow.max_context_chars,
                        );
                    }
                    for (k, v) in out.resolved_state {
                        ctx.state.insert(k, v);
                    }
                    if let Some(lo) = out.last_output {
                        last_output = Some(lo);
                    }
                }

                if rec.status == RunStatus::Completed {
                    ctx.record_step_error(m_def.id.clone(), "");
                } else if let Some(ref err) = rec.error {
                    ctx.record_step_error(m_def.id.clone(), err.clone());
                }
                ctx.record_step_meta(
                    m_def.id.clone(),
                    build_step_meta(
                        rec.status,
                        rec.attempts,
                        rec.latency_ms,
                        out.child_meta.as_ref(),
                    ),
                );

                params.store.finish_step(&rec).await?;
                if current_test_sandbox().is_none() {
                    let _ = append_step_trace(
                        ws_path,
                        &run.workflow_name,
                        &run.session_id,
                        &rec,
                        &params.redactor,
                    );
                }
                let _ = params.events_tx.send(RunEvent::StepFinished {
                    trace_id: run.trace_id.clone(),
                    session_id: run.session_id.clone(),
                    step: rec.clone(),
                });

                if matches!(rec.status, RunStatus::Rejected | RunStatus::Cancelled) {
                    let should_override = match (&aborted_group, rec.status) {
                        (None, _) => true,
                        (Some((RunStatus::Cancelled, _)), RunStatus::Rejected)
                            if !is_cancelled(&params.cancel_token) =>
                        {
                            true
                        }
                        _ => false,
                    };
                    if should_override {
                        aborted_group = Some((rec.status, rec.error.clone()));
                    }
                } else if rec.status != RunStatus::Completed && first_failed.is_none() {
                    first_failed = Some((m_def, rec.status, rec.error.clone()));
                }
            }

            if timed_out.load(Ordering::SeqCst) {
                let label = timeout_label.as_deref().unwrap_or("configured limit");
                terminal_status = RunStatus::Failed;
                run_error = Some(format!("Workflow timed out after {label}"));
                break;
            }
            if is_cancelled(&params.cancel_token) {
                terminal_status = RunStatus::Cancelled;
                run_error = Some("Cancelled by user".to_string());
                break;
            }
            if let Some((abort_st, abort_err)) = aborted_group {
                terminal_status = abort_st;
                run_error = abort_err;
                break;
            }
            if let Some((failed_def, failed_status, failed_err)) = first_failed {
                if let Some(on_error_target) = failed_def.on_error.as_deref() {
                    let target = on_error_target.trim();
                    if target == END_TARGET_ID {
                        terminal_status = RunStatus::Completed;
                        run_error = None;
                        break;
                    }
                    if let Some(&idx) = step_index_map.get(target) {
                        terminal_status = RunStatus::Completed;
                        run_error = None;
                        cursor = idx;
                        continue;
                    }
                    terminal_status = RunStatus::Failed;
                    run_error = Some(format!(
                        "Step `{}` on_error target `{target}` missing",
                        failed_def.id
                    ));
                    break;
                }
                terminal_status = failed_status;
                run_error = failed_err;
                break;
            }
            if end_idx + 1 < params.workflow.steps.len() {
                cursor = end_idx + 1;
                continue;
            }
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
        let step_idx = executed_steps;
        executed_steps += 1;
        let visit_count = {
            let entry = ctx.step_visits.entry(step_def.id.clone()).or_insert(0);
            *entry += 1;
            *entry
        };
        ctx.executed_steps = executed_steps;

        let step_timer = Instant::now();
        let model_name = if step_def.step_type == StepType::Llm {
            resolve_step_llm_model(step_def, &params.workflow, params.default_model.as_deref())
                .map(str::to_string)
        } else {
            None
        };

        let mut step_record = build_initial_step_record(
            &run.trace_id,
            step_idx,
            step_def,
            model_name.clone(),
            None,
        );
        let _ = params.events_tx.send(RunEvent::StepStarted {
            trace_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            step_id: step_def.id.clone(),
            step_type: step_record.step_type.clone(),
            step_index: step_idx,
        });
        step_record.id = params.store.insert_step(&step_record).await?;

        let mut next_cursor: Option<usize> = None;
        let mut should_terminate = false;

        // Stage 1: Loop Budget (`max_visits` / `on_limit`) before running the step.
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
                    ctx.record_step_error(step_def.id.clone(), "");
                    ctx.record_step_meta(
                        step_def.id.clone(),
                        build_step_meta(RunStatus::Completed, 1, step_record.latency_ms, None),
                    );
                    params.store.finish_step(&step_record).await?;
                    if current_test_sandbox().is_none() {
                        let _ = append_step_trace(
                            ws_path,
                            &run.workflow_name,
                            &run.session_id,
                            &step_record,
                            &params.redactor,
                        );
                    }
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

        let mut child_meta: Option<(String, String)> = None;

        if matches!(step_def.step_type, StepType::Branch | StepType::End) {
            execute_control_step(
                &params,
                step_def,
                &mut ctx,
                &step_index_map,
                visit_count,
                &mut last_output,
                &mut step_record,
                &mut next_cursor,
                &mut should_terminate,
            );
            if step_record.status != RunStatus::Completed {
                terminal_status = step_record.status;
                run_error = step_record.error.clone();
            }
        } else {
            let out = execute_action_step_core(
                &params,
                &run,
                step_def,
                &ctx,
                model_name.as_deref(),
                step_idx,
            )
            .await;
            run.total_tokens.add(&out.run_token_delta);
            step_record.input_summary = out.input_summary;
            step_record.output_text = out.output_text.clone();
            step_record.output_json = out.output_json.clone();
            step_record.tool_calls = out.tool_calls;
            step_record.branch_decision = out.branch_decision;
            step_record.token_usage = out.token_usage;
            step_record.reasoning_text = out.reasoning_text;
            step_record.attempts = out.attempts;
            step_record.status = out.status;
            step_record.error = out.error;
            child_meta = out.child_meta;
            if let Some((abort_st, abort_err)) = out.aborted {
                terminal_status = abort_st;
                run_error = abort_err;
            }
            if out.should_record_output {
                ctx.record_step_output(
                    step_def.id.clone(),
                    StepOutputValue {
                        raw: out.output_text.clone(),
                        parsed: out.ctx_parsed.or_else(|| out.output_json.clone()),
                    },
                );
            }
            if step_record.status == RunStatus::Completed {
                if let Some(ev) = out.append_evidence {
                    append_evidence_entry(
                        &mut ctx,
                        &step_def.id,
                        visit_count,
                        &ev,
                        params.workflow.max_context_chars,
                    );
                }
                for (k, v) in out.resolved_state {
                    ctx.state.insert(k, v);
                }
                if let Some(lo) = out.last_output {
                    last_output = Some(lo);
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

        if step_record.status == RunStatus::Completed {
            ctx.record_step_error(step_def.id.clone(), "");
        } else if let Some(ref err) = step_record.error {
            ctx.record_step_error(step_def.id.clone(), err.clone());
        }
        ctx.record_step_meta(
            step_def.id.clone(),
            build_step_meta(
                step_record.status,
                step_record.attempts,
                step_record.latency_ms,
                child_meta.as_ref(),
            ),
        );

        params.store.finish_step(&step_record).await?;
        if current_test_sandbox().is_none() {
            let _ = append_step_trace(
                ws_path,
                &run.workflow_name,
                &run.session_id,
                &step_record,
                &params.redactor,
            );
        }
        let _ = params.events_tx.send(RunEvent::StepFinished {
            trace_id: run.trace_id.clone(),
            session_id: run.session_id.clone(),
            step: step_record.clone(),
        });

        // Aborted runs (Rejected / Cancelled / workflow timeout) never route `on_error`.
        if matches!(step_record.status, RunStatus::Rejected | RunStatus::Cancelled)
            || timed_out.load(Ordering::SeqCst)
        {
            break;
        }

        if step_record.status != RunStatus::Completed {
            if let Some(on_error_target) = step_def.on_error.as_deref() {
                let target = on_error_target.trim();
                if target == END_TARGET_ID {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    break;
                }
                if let Some(&idx) = step_index_map.get(target) {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    cursor = idx;
                    continue;
                }
                terminal_status = RunStatus::Failed;
                run_error = Some(format!(
                    "Step `{}` on_error target `{target}` missing",
                    step_def.id
                ));
                break;
            }
            terminal_status = step_record.status;
            run_error = step_record.error.clone();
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

    let final_output = last_output.map(|o| params.redactor.redact_str(&o));
    if terminal_status == RunStatus::Completed {
        if let Some(schema) = &params.workflow.output_schema {
            let candidate = final_output.as_deref().unwrap_or("");
            match serde_json::from_str::<Value>(candidate) {
                Err(err) => {
                    terminal_status = RunStatus::Failed;
                    run_error = Some(format!(
                        "output_schema_violation: final output is not valid JSON ({err})"
                    ));
                }
                Ok(parsed) => match jsonschema::validator_for(schema) {
                    Err(err) => {
                        terminal_status = RunStatus::Failed;
                        run_error = Some(format!(
                            "output_schema_violation: invalid workflow output_schema ({err})"
                        ));
                    }
                    Ok(validator) => {
                        let errors: Vec<String> = validator
                            .iter_errors(&parsed)
                            .map(|e| format!("{} ({})", e, e.instance_path))
                            .collect();
                        if !errors.is_empty() {
                            terminal_status = RunStatus::Failed;
                            run_error = Some(format!(
                                "output_schema_violation: {}",
                                errors.join("; ")
                            ));
                        }
                    }
                },
            }
        }
    }

    run.status = terminal_status;
    run.final_output = final_output;
    run.error = run_error.map(|e| params.redactor.redact_str(&e));
    run.latency_ms = run_start.elapsed().as_millis() as u64;
    run.finished_at = Some(Utc::now().to_rfc3339());

    if params.depth == 0 {
        if let Some(sb) = current_test_sandbox() {
            let mut steps_map = serde_json::Map::new();
            for (step_id, step_val) in &ctx.steps {
                let output_val = step_val
                    .parsed
                    .clone()
                    .or_else(|| serde_json::from_str::<Value>(&step_val.raw).ok())
                    .unwrap_or_else(|| Value::String(step_val.raw.clone()));
                let mut entry = serde_json::Map::new();
                entry.insert("output".to_string(), output_val);
                entry.insert("raw".to_string(), Value::String(step_val.raw.clone()));
                if let Some(p) = &step_val.parsed {
                    entry.insert("parsed".to_string(), p.clone());
                }
                if let Some(err) = ctx.step_errors.get(step_id) {
                    if !err.is_empty() {
                        entry.insert("error".to_string(), Value::String(err.clone()));
                    }
                }
                steps_map.insert(step_id.clone(), Value::Object(entry));
            }
            let output_val = match &run.final_output {
                Some(raw) => serde_json::from_str::<Value>(raw)
                    .unwrap_or_else(|_| Value::String(raw.clone())),
                None => Value::Null,
            };
            sb.set_captured_root_context(serde_json::json!({
                "input": ctx.input.clone(),
                "state": Value::Object(ctx.state.clone()),
                "steps": Value::Object(steps_map),
                "output": output_val,
            }));
        }
    }

    params.store.finish_run(&run).await?;
    let _ = params.events_tx.send(RunEvent::RunFinished { run: run.clone() });

    Ok(run)
}

enum AttemptOutcome {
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

struct AttemptResult {
    outcome: AttemptOutcome,
    tool_calls: Vec<ToolCallTrace>,
    token_usage: TokenUsage,
}

fn build_step_meta(
    status: RunStatus,
    attempts: u32,
    duration_ms: u64,
    child_meta: Option<&(String, String)>,
) -> Value {
    let mut obj = serde_json::json!({
        "status": status.as_str(),
        "attempts": attempts,
        "duration_ms": duration_ms,
    });
    if let Some((wf_name, child_trace_id)) = child_meta {
        obj["workflow"] = Value::String(wf_name.clone());
        obj["trace_id"] = Value::String(child_trace_id.clone());
    }
    obj
}

#[allow(clippy::too_many_arguments)]
fn execute_control_step(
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
            let on_tpl = step_def.on.as_deref().unwrap_or("");
            match render_string(on_tpl, ctx) {
                Err(e) => {
                    step_record.status = RunStatus::Failed;
                    step_record.error = Some(e.to_string());
                }
                Ok(val) => {
                    let trimmed = val.trim().to_string();
                    step_record.input_summary = format!("on={trimmed}");
                    match resolve_case_map(&step_def.cases, &trimmed) {
                        None => {
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(format!(
                                "case_not_matched: Branch `{}` value `{trimmed}` matched no case and no `default`",
                                step_def.id
                            ));
                        }
                        Some((matched_case, target_ref)) => {
                            let target_id = target_ref.clone();
                            if target_id == END_TARGET_ID {
                                if let Err(e) = apply_set_state(&step_def.set_state, ctx) {
                                    step_record.status = RunStatus::Failed;
                                    step_record.error = Some(e);
                                } else {
                                    step_record.status = RunStatus::Completed;
                                    step_record.output_text = target_id.clone();
                                    step_record.branch_decision = Some(BranchDecision {
                                        on_value: trimmed,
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
                                                on_value: trimmed,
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
                Some(tpl) => match expand_prompt_partials(tpl, Path::new(&params.workspace.path))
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

fn step_type_label(step_type: StepType) -> &'static str {
    match step_type {
        StepType::Tool => "tool",
        StepType::Llm => "llm",
        StepType::Branch => "branch",
        StepType::Workflow => "workflow",
        StepType::Input => "input",
        StepType::End => "end",
    }
}

fn build_initial_step_record(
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

struct ActionStepOutcome {
    status: RunStatus,
    error: Option<String>,
    input_summary: String,
    output_text: String,
    output_json: Option<Value>,
    ctx_parsed: Option<Value>,
    should_record_output: bool,
    append_evidence: Option<String>,
    resolved_state: Vec<(String, Value)>,
    last_output: Option<String>,
    branch_decision: Option<BranchDecision>,
    reasoning_text: Option<String>,
    child_meta: Option<(String, String)>,
    tool_calls: Vec<ToolCallTrace>,
    token_usage: TokenUsage,
    run_token_delta: TokenUsage,
    attempts: u32,
    latency_ms: u64,
    finished_at: String,
    aborted: Option<(RunStatus, Option<String>)>,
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
) -> ForeachItemOutcome {
    if is_cancelled(&params.cancel_token) {
        return ForeachItemOutcome {
            result_json: Value::Null,
            processed: false,
            skipped: false,
            failed: false,
            tool_calls: Vec::new(),
            token_usage: TokenUsage::default(),
            run_token_delta: TokenUsage::default(),
            aborted: Some((RunStatus::Cancelled, Some("Cancelled by user".to_string()))),
        };
    }

    let mut item_ctx = ctx_snapshot.clone();
    item_ctx.item = Some((item_var.to_string(), item_val.clone()));
    item_ctx.item_index = Some(item_idx);

    let ck = match eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), &item_ctx) {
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
        if params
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
    let (outcome, item_attempts, calls, usage, run_delta) = execute_action_with_retry(
        params,
        run_seed,
        step_def,
        &item_ctx,
        model_name,
        &call_id,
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
            if let Some(ref key) = ck {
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

async fn execute_action_step_core(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    ctx_snapshot: &RunContext,
    model_name: Option<&str>,
    step_idx: usize,
) -> ActionStepOutcome {
    let step_timer = Instant::now();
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
                        let sem = Arc::new(Semaphore::new(concurrency));
                        let futs = items.iter().enumerate().map(|(idx, item_val)| {
                            let fp = fanout_params.clone();
                            let rs = run_seed.clone();
                            let ctx_c = ctx_snapshot.clone();
                            let iv = item_var.clone();
                            let item_owned = item_val.clone();
                            let sem_c = sem.clone();
                            let fc = fanout_cancel.clone();
                            let outer_cancel = params.cancel_token.clone();
                            async move {
                                let _permit = tokio::select! {
                                    _ = fc.cancelled() => {
                                        return ForeachItemOutcome {
                                            result_json: Value::Null,
                                            processed: false,
                                            skipped: false,
                                            failed: false,
                                            tool_calls: Vec::new(),
                                            token_usage: TokenUsage::default(),
                                            run_token_delta: TokenUsage::default(),
                                            aborted: Some((RunStatus::Cancelled, Some("Cancelled by sibling abort".to_string()))),
                                        };
                                    }
                                    p = sem_c.acquire_owned() => match p {
                                        Ok(p) => p,
                                        Err(_) => {
                                            return ForeachItemOutcome {
                                                result_json: Value::Null,
                                                processed: false,
                                                skipped: false,
                                                failed: false,
                                                tool_calls: Vec::new(),
                                                token_usage: TokenUsage::default(),
                                                run_token_delta: TokenUsage::default(),
                                                aborted: Some((RunStatus::Cancelled, Some("Semaphore closed".to_string()))),
                                            };
                                        }
                                    }
                                };
                                if is_cancelled(&outer_cancel) || fc.is_cancelled() {
                                    return ForeachItemOutcome {
                                        result_json: Value::Null,
                                        processed: false,
                                        skipped: false,
                                        failed: false,
                                        tool_calls: Vec::new(),
                                        token_usage: TokenUsage::default(),
                                        run_token_delta: TokenUsage::default(),
                                        aborted: Some((RunStatus::Cancelled, Some("Cancelled".to_string()))),
                                    };
                                }
                                let res = execute_foreach_item(
                                    &fp,
                                    &rs,
                                    step_def,
                                    &ctx_c,
                                    model_name,
                                    step_idx,
                                    idx,
                                    &iv,
                                    &item_owned,
                                )
                                .await;
                                if res.aborted.is_some() {
                                    fc.cancel();
                                }
                                res
                            }
                        });
                        outcomes = join_all(futs).await;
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
                        let agg_str = if items.is_empty() {
                            "No items to process (0)".to_string()
                        } else {
                            serde_json::to_string_pretty(&agg)
                                .unwrap_or_else(|_| agg.to_string())
                        };
                        let mut local_ctx = ctx_snapshot.clone();
                        local_ctx.record_step_output(
                            step_def.id.clone(),
                            StepOutputValue {
                                raw: agg_str.clone(),
                                parsed: Some(agg.clone()),
                            },
                        );
                        should_record_output = true;
                        ctx_parsed = Some(agg.clone());
                        if step_def.append_context && !items.is_empty() {
                            append_evidence = Some(agg_str.clone());
                        }
                        match eval_set_state_entries(&step_def.set_state, &local_ctx) {
                            Err(e) => {
                                output_text = agg_str;
                                output_json = Some(agg);
                                step_level_failure = Some(e);
                            }
                            Ok(entries) => {
                                resolved_state = entries;
                                status = RunStatus::Completed;
                                output_text = agg_str.clone();
                                output_json = Some(agg);
                                last_output = Some(agg_str);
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
        match eval_optional_checkpoint(step_def.checkpoint_key.as_deref(), ctx_snapshot) {
            Err(e) => {
                step_level_failure = Some(e);
            }
            Ok(Some(ck))
                if params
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
                let mut local_ctx = ctx_snapshot.clone();
                local_ctx.record_step_output(
                    step_def.id.clone(),
                    StepOutputValue {
                        raw: skip_str.clone(),
                        parsed: Some(skip_val.clone()),
                    },
                );
                should_record_output = true;
                ctx_parsed = Some(skip_val.clone());
                match eval_set_state_entries(&step_def.set_state, &local_ctx) {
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
            Ok(ck) => {
                let call_id = format!("step_{step_idx}");
                let (outcome, attempts_used, calls, usage, run_delta) = execute_action_with_retry(
                    params,
                    run_seed,
                    step_def,
                    ctx_snapshot,
                    model_name,
                    &call_id,
                )
                .await;
                attempts = attempts_used;
                tool_calls = calls;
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

                        if let Some(ref key) = ck {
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

                        let parsed_val = cp.clone().or_else(|| oj.clone());
                        let mut local_ctx = ctx_snapshot.clone();
                        local_ctx.record_step_output(
                            step_def.id.clone(),
                            StepOutputValue {
                                raw: ot.clone(),
                                parsed: parsed_val.clone(),
                            },
                        );
                        should_record_output = true;
                        ctx_parsed = parsed_val;
                        if step_def.append_context && !ot.trim().is_empty() {
                            append_evidence = Some(ot.clone());
                        }
                        match eval_set_state_entries(&step_def.set_state, &local_ctx) {
                            Err(e) => {
                                output_text = ot;
                                output_json = oj;
                                step_level_failure = Some(e);
                            }
                            Ok(entries) => {
                                resolved_state = entries;
                                status = RunStatus::Completed;
                                output_text = ot.clone();
                                output_json = oj;
                                last_output = Some(ot);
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
        token_usage,
        run_token_delta,
        attempts,
        latency_ms: step_timer.elapsed().as_millis() as u64,
        finished_at: Utc::now().to_rfc3339(),
        aborted: aborted_run_status,
    }
}

async fn execute_input_step(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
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
        Some(t) => match parse_step_timeout(t) {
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
        Some(tpl) => match expand_prompt_partials(tpl, Path::new(&params.workspace.path))
            .map_err(|e| e.to_string())
            .and_then(|expanded| render_string(&expanded, ctx).map_err(|e| e.to_string()))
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
                match jsonschema::validator_for(&form_schema) {
                    Err(e) => AttemptOutcome::FatalFailure {
                        error: format!("invalid form_schema: {e}"),
                        input_summary: Some(summary),
                        output_text: String::new(),
                        output_json: None,
                        branch_decision: None,
                        reasoning_text: None,
                        child_meta: None,
                    },
                    Ok(validator) => {
                        let errs: Vec<String> = validator
                            .iter_errors(&val)
                            .map(|e| format!("{} ({})", e, e.instance_path))
                            .collect();
                        if !errs.is_empty() {
                            AttemptOutcome::FatalFailure {
                                error: format!(
                                    "human_input form_schema violation: {}",
                                    errs.join("; ")
                                ),
                                input_summary: Some(summary),
                                output_text: String::new(),
                                output_json: None,
                                branch_decision: None,
                                reasoning_text: None,
                                child_meta: None,
                            }
                        } else {
                            let json_str = params
                                .redactor
                                .redact_str(&serde_json::to_string(&val).unwrap_or_default());
                            AttemptOutcome::Completed {
                                output_text: json_str,
                                output_json: Some(val.clone()),
                                ctx_parsed: Some(val),
                                input_summary: Some(summary),
                                branch_decision: None,
                                reasoning_text: None,
                                child_meta: None,
                            }
                        }
                    }
                }
            }
        };
    }

    let _ = params
        .store
        .update_run_status(&run_seed.trace_id, RunStatus::WaitingInput)
        .await;
    let outcome = tokio::select! {
        _ = wait_cancelled(&params.cancel_token) => HumanInputOutcome::Cancelled,
        res = params.approval_broker.human_inputs.request_input(
            &run_seed.trace_id,
            &run_seed.session_id,
            &run_seed.workspace_id,
            &run_seed.workflow_name,
            &step_def.id,
            form_schema,
            rendered_prompt,
            timeout_ms,
        ) => res,
    };
    let _ = params
        .store
        .update_run_status(&run_seed.trace_id, RunStatus::Running)
        .await;

    match outcome {
        HumanInputOutcome::Cancelled => {
            params
                .approval_broker
                .human_inputs
                .cancel_for_trace(&run_seed.trace_id);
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

async fn execute_action_with_retry(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
    model_name: Option<&str>,
    call_id_prefix: &str,
) -> (AttemptOutcome, u32, Vec<ToolCallTrace>, TokenUsage, TokenUsage) {
    if step_def.step_type == StepType::Input {
        let outcome = execute_input_step(params, run_seed, step_def, ctx).await;
        return (
            outcome,
            1,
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
                total_usage,
                total_run_delta,
            );
        }
        attempts_done = attempt;

        let attempt_cancel = params
            .cancel_token
            .as_ref()
            .map(CancellationToken::child_token)
            .unwrap_or_default();
        let step_timed_out = Arc::new(AtomicBool::new(false));
        let timeout_handle = if let Some(ms) = timeout_ms_opt {
            let tc = attempt_cancel.clone();
            let flag = step_timed_out.clone();
            Some(tokio::spawn(async move {
                tokio::select! {
                    _ = tc.cancelled() => {}
                    _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                        flag.store(true, Ordering::SeqCst);
                        tc.cancel();
                    }
                }
            }))
        } else {
            None
        };

        let attempt_cancel_opt = Some(attempt_cancel.clone());
        let attempt_call_id = if max_attempts > 1 {
            format!("{call_id_prefix}_a{attempt}")
        } else {
            call_id_prefix.to_string()
        };

        let mut attempt_run_delta = TokenUsage::default();
        let res = match step_def.step_type {
            StepType::Tool => {
                execute_tool_attempt(
                    params,
                    run_seed,
                    step_def,
                    ctx,
                    attempt_call_id,
                    &attempt_cancel_opt,
                )
                .await
            }
            StepType::Llm => {
                execute_llm_attempt(
                    params,
                    run_seed,
                    &mut attempt_run_delta,
                    step_def,
                    ctx,
                    model_name,
                    &attempt_cancel_opt,
                )
                .await
            }
            StepType::Workflow => {
                execute_workflow_attempt(params, run_seed, step_def, ctx, &attempt_cancel_opt)
                    .await
            }
            StepType::Input | StepType::Branch | StepType::End => {
                unreachable!("non-retryable step types handled before retry loop")
            }
        };

        if let Some(handle) = timeout_handle {
            handle.abort();
        }

        all_tool_calls.extend(res.tool_calls);
        total_usage.add(&res.token_usage);
        total_run_delta.add(&attempt_run_delta);

        // Normalize parent cancellation vs per-attempt timeout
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
                        total_usage,
                        total_run_delta,
                    );
                }
                if backoff_ms > 0 {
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

async fn execute_tool_attempt(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
    call_id: String,
    attempt_cancel: &Option<CancellationToken>,
) -> AttemptResult {
    let (tool_name, on_val, matched_case) = match resolve_tool_target(step_def, ctx) {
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

    let rendered_args = match render_tool_args(&step_def.args, ctx) {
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
                token_usage: TokenUsage::default(),
            };
        }
    };

    let summary = params
        .redactor
        .redact_str(&format!("{tool_name}({rendered_args})"));
    let t0 = Instant::now();
    let single = execute_single_tool(
        params,
        run,
        &step_def.id,
        call_id,
        &tool_name,
        rendered_args,
        attempt_cancel,
    )
    .await;
    let _elapsed = t0.elapsed().as_millis() as u64;
    let tool_calls = single.trace_entry.into_iter().collect();

    let outcome = match single.status {
        RunStatus::Completed => AttemptOutcome::Completed {
            output_text: single.content,
            output_json: single.parsed_json,
            ctx_parsed: None,
            input_summary: Some(summary),
            branch_decision,
            reasoning_text: None,
            child_meta: None,
        },
        RunStatus::Rejected | RunStatus::Cancelled => AttemptOutcome::Aborted {
            status: single.status,
            error: single.error,
            input_summary: Some(summary),
            branch_decision,
            reasoning_text: None,
            child_meta: None,
            output_text: single.content,
            output_json: None,
        },
        _ if single.is_validation_error || single.is_fatal_isolation => AttemptOutcome::FatalFailure {
            error: single.error.unwrap_or_else(|| "Invalid tool arguments".to_string()),
            input_summary: Some(summary),
            output_text: single.content,
            output_json: None,
            branch_decision,
            reasoning_text: None,
            child_meta: None,
        },
        _ => AttemptOutcome::RetryableFailure {
            error: single.error.unwrap_or_else(|| "Tool execution failed".to_string()),
            input_summary: Some(summary),
            output_text: single.content,
            output_json: None,
            branch_decision,
            reasoning_text: None,
            child_meta: None,
        },
    };

    AttemptResult {
        outcome,
        tool_calls,
        token_usage: TokenUsage::default(),
    }
}

fn build_mocked_llm_attempt_result(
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
                            token_usage: TokenUsage::default(),
                        };
                    }
                    Ok(parsed) => match jsonschema::validator_for(schema) {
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
                                token_usage: TokenUsage::default(),
                            };
                        }
                        Ok(validator) => {
                            let errs: Vec<String> = validator
                                .iter_errors(&parsed)
                                .map(|e| format!("{} ({})", e, e.instance_path))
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
            AttemptResult {
                outcome: AttemptOutcome::Completed {
                    output_text: text,
                    output_json: parsed_json,
                    ctx_parsed: None,
                    input_summary: Some(input_summary),
                    branch_decision: None,
                    reasoning_text: None,
                    child_meta: None,
                },
                tool_calls: Vec::new(),
                token_usage: TokenUsage::default(),
            }
        }
    }
}

async fn execute_llm_attempt(
    params: &ExecuteRunParams,
    run_seed: &RunRecord,
    run_token_delta: &mut TokenUsage,
    step_def: &StepDefinition,
    ctx: &RunContext,
    model_name: Option<&str>,
    attempt_cancel: &Option<CancellationToken>,
) -> AttemptResult {
    let mut local_run = run_seed.clone();
    let run = &mut local_run;

    let prompt_tpl = params
        .workflow
        .prompts
        .get(&step_def.id)
        .map(|p| p.template.as_str())
        .unwrap_or("");
    let rendered_prompt_res = expand_prompt_partials(prompt_tpl, Path::new(&params.workspace.path))
        .map_err(|e| e.to_string())
        .and_then(|expanded| render_string(&expanded, ctx).map_err(|e| e.to_string()));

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
                token_usage: TokenUsage::default(),
            };
        }
    }

    let Some(m_name) = model_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
                token_usage: TokenUsage::default(),
            };
        }
    };

    let mut allowed_tools: Vec<UnifiedToolInfo> = if step_def.tools.is_empty() {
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

    let mut wf_tool_map: BTreeMap<String, ParsedWorkflow> = BTreeMap::new();
    if !step_def.workflows.is_empty() {
        let ws_path = Path::new(&params.workspace.path);
        for wf_ref in &step_def.workflows {
            let wf_name = wf_ref.trim();
            if wf_name.is_empty() || wf_tool_map.contains_key(wf_name) {
                continue;
            }
            let callee_wf = match load_workspace_workflow(ws_path, wf_name) {
                Ok(wf) => wf,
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
                        token_usage: TokenUsage::default(),
                    };
                }
            };
            let has_desc = callee_wf
                .description
                .as_deref()
                .is_some_and(|d| !d.trim().is_empty());
            if !has_desc || callee_wf.input_schema.is_none() || callee_wf.output_schema.is_none() {
                return AttemptResult {
                    outcome: AttemptOutcome::FatalFailure {
                        error: format!(
                            "Workflow `{wf_name}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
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
                    token_usage: TokenUsage::default(),
                };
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
                timeout_ms: 60_000,
                max_output_chars: 32_000,
            });
            wf_tool_map.insert(wf_name.to_string(), callee_wf);
        }
    }

    let temp = step_def.temperature.or(m_cfg.temperature).unwrap_or_else(|| {
        if step_def.output_schema.is_some() {
            0.0
        } else {
            0.3
        }
    });
    let mut messages = vec![ChatMessage::user(rendered_prompt)];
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
        if let Some(budget) = &params.workflow.token_budget {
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
                attempt_usage.add(&resp.usage);
                run.total_tokens.add(&resp.usage);
                run_token_delta.add(&resp.usage);
                if resp.usage.total_tokens > 0 {
                    if let Some(sb) = current_test_sandbox() {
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

                let futs = resp.tool_calls.iter().map(|tc| {
                    let sandbox_opt = current_test_sandbox();
                    let reg = params.registry.clone();
                    let resolver = params.resolver.clone();
                    let redactor = params.redactor.clone();
                    let broker = params.approval_broker.clone();
                    let store = params.store.clone();
                    let events_tx = params.events_tx.clone();
                    let ws_rec = params.workspace.clone();
                    let models = params.models.clone();
                    let default_model = params.default_model.clone();
                    let parent_depth = params.depth;
                    let parent_max_depth = params.workflow.max_depth;
                    let child_cancel = attempt_cancel.clone();
                    let allowed_set = step_def.tools.clone();
                    let wf_map = wf_tool_map.clone();
                    let trace_id = run.trace_id.clone();
                    let session_id = run.session_id.clone();
                    let ws_id = run.workspace_id.clone();
                    let wf_name = run.workflow_name.clone();
                    let step_id = step_def.id.clone();
                    let timeout_ms = params.approval_timeout_ms;
                    let tc = tc.clone();

                    async move {
                        let t0 = Instant::now();
                        let matched_wf_name = tc
                            .function
                            .name
                            .strip_prefix("wf.")
                            .or_else(|| tc.function.name.strip_prefix("wf__"))
                            .map(str::to_string)
                            .filter(|n| wf_map.contains_key(n));

                        if matched_wf_name.is_none() && !is_allowed_tool(&allowed_set, &tc.function.name) {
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
                                    original_args: None,
                                    edited: false,
                                    output_summary: msg,
                                    status: "error".to_string(),
                                    latency_ms: 0,
                                    require_approval: false,
                                    child_trace_id: None,
                                },
                                TokenUsage::default(),
                                None,
                            );
                        }

                        let parsed_args: Value = match serde_json::from_str(&tc.function.arguments)
                        {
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
                                    },
                                    TokenUsage::default(),
                                    None,
                                );
                            }
                        };

                        if let Some(callee_name) = matched_wf_name {
                            let canonical_name = format!("wf.{callee_name}");
                            if parent_depth >= parent_max_depth {
                                let msg = format!(
                                    "ERROR: Exceeded max_depth ({parent_max_depth}) calling sub-workflow `{callee_name}` from `{step_id}`"
                                );
                                return (
                                    tc.id.clone(),
                                    msg.clone(),
                                    ToolCallTrace {
                                        call_id: tc.id,
                                        tool_name: canonical_name,
                                        arguments: redactor.redact_json(&parsed_args),
                                        original_args: None,
                                        edited: false,
                                        output_summary: msg,
                                        status: "error".to_string(),
                                        latency_ms: t0.elapsed().as_millis() as u64,
                                        require_approval: false,
                                        child_trace_id: None,
                                    },
                                    TokenUsage::default(),
                                    None,
                                );
                            }
                            let callee_wf = wf_map.get(&callee_name).cloned().expect("checked");
                            if let Some(sb) = &sandbox_opt {
                                if let Some(mock_outcome) = sb.next_workflow_mock(&callee_name) {
                                    let (mut ok, mut text) = match mock_outcome {
                                        TestMockOutcome::Error(err) => (false, format!("ERROR: {err}")),
                                        TestMockOutcome::Output(val) => {
                                            let raw_text = match &val {
                                                Value::String(s) => s.clone(),
                                                other => serde_json::to_string(other)
                                                    .unwrap_or_default(),
                                            };
                                            (true, redactor.redact_str(&raw_text))
                                        }
                                    };
                                    if ok {
                                        if let Some(out_schema) = &callee_wf.output_schema {
                                            if let Err(violation) =
                                                validate_tool_output_against_schema(
                                                    &canonical_name,
                                                    out_schema,
                                                    &text,
                                                )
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
                                            arguments: redactor.redact_json(&parsed_args),
                                            original_args: None,
                                            edited: false,
                                            output_summary: truncate_chars(&text, 500),
                                            status: if ok { "ok" } else { "error" }.to_string(),
                                            latency_ms: t0.elapsed().as_millis() as u64,
                                            require_approval: false,
                                            child_trace_id: None,
                                        },
                                        TokenUsage::default(),
                                        None,
                                    );
                                }
                            }
                            let child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
                            let child_params = ExecuteRunParams {
                                trace_id: child_trace_id.clone(),
                                session_id: session_id.clone(),
                                workspace: ws_rec,
                                workflow: callee_wf,
                                input: parsed_args.clone(),
                                source: format!("workflow_tool:{wf_name}"),
                                models,
                                default_model,
                                registry: reg,
                                resolver,
                                redactor: redactor.clone(),
                                store,
                                approval_broker: broker,
                                events_tx,
                                approval_timeout_ms: timeout_ms,
                                cancel_token: child_cancel,
                                depth: parent_depth + 1,
                                parent_trace_id: Some(trace_id.clone()),
                            };
                            match Box::pin(execute_workflow_run(child_params)).await {
                                Err(err) => {
                                    let msg = format!("ERROR: {err}");
                                    return (
                                        tc.id.clone(),
                                        msg.clone(),
                                        ToolCallTrace {
                                            call_id: tc.id,
                                            tool_name: canonical_name,
                                            arguments: redactor.redact_json(&parsed_args),
                                            original_args: None,
                                            edited: false,
                                            output_summary: truncate_chars(&msg, 500),
                                            status: "error".to_string(),
                                            latency_ms: t0.elapsed().as_millis() as u64,
                                            require_approval: false,
                                            child_trace_id: None,
                                        },
                                        TokenUsage::default(),
                                        None,
                                    );
                                }
                                Ok(child_run) => {
                                    let wf_tokens = child_run.total_tokens.clone();
                                    let cid = child_run.trace_id.clone();
                                    match child_run.status {
                                        RunStatus::Completed => {
                                            let text = redactor.redact_str(
                                                child_run.final_output.as_deref().unwrap_or_default(),
                                            );
                                            return (
                                                tc.id.clone(),
                                                text.clone(),
                                                ToolCallTrace {
                                                    call_id: tc.id,
                                                    tool_name: canonical_name,
                                                    arguments: redactor.redact_json(&parsed_args),
                                                    original_args: None,
                                                    edited: false,
                                                    output_summary: truncate_chars(&text, 500),
                                                    status: "ok".to_string(),
                                                    latency_ms: t0.elapsed().as_millis() as u64,
                                                    require_approval: false,
                                                    child_trace_id: Some(cid),
                                                },
                                                wf_tokens,
                                                None,
                                            );
                                        }
                                        RunStatus::Rejected | RunStatus::Cancelled => {
                                            let err_msg = child_run.error.clone();
                                            let content = format!(
                                                "ABORTED: {}",
                                                err_msg
                                                    .as_deref()
                                                    .unwrap_or(child_run.status.as_str())
                                            );
                                            return (
                                                tc.id.clone(),
                                                content.clone(),
                                                ToolCallTrace {
                                                    call_id: tc.id,
                                                    tool_name: canonical_name,
                                                    arguments: redactor.redact_json(&parsed_args),
                                                    original_args: None,
                                                    edited: false,
                                                    output_summary: truncate_chars(&content, 500),
                                                    status: child_run.status.as_str().to_string(),
                                                    latency_ms: t0.elapsed().as_millis() as u64,
                                                    require_approval: false,
                                                    child_trace_id: Some(cid),
                                                },
                                                wf_tokens,
                                                Some((child_run.status, err_msg)),
                                            );
                                        }
                                        _ => {
                                            let err_txt = child_run
                                                .error
                                                .as_deref()
                                                .unwrap_or("Sub-workflow failed");
                                            let msg = format!("ERROR: {err_txt}");
                                            let fatal_isolation = is_test_isolation_error(err_txt)
                                                .then(|| (RunStatus::Failed, Some(err_txt.to_string())));
                                            return (
                                                tc.id.clone(),
                                                msg.clone(),
                                                ToolCallTrace {
                                                    call_id: tc.id,
                                                    tool_name: canonical_name,
                                                    arguments: redactor.redact_json(&parsed_args),
                                                    original_args: None,
                                                    edited: false,
                                                    output_summary: truncate_chars(&msg, 500),
                                                    status: "error".to_string(),
                                                    latency_ms: t0.elapsed().as_millis() as u64,
                                                    require_approval: false,
                                                    child_trace_id: Some(cid),
                                                },
                                                wf_tokens,
                                                fatal_isolation,
                                            );
                                        }
                                    }
                                }
                            }
                        }

                        let tool_info = reg.get_tool_info(&tc.function.name).await;
                        let req_approval = tool_info
                            .as_ref()
                            .map(|t| t.require_approval)
                            .unwrap_or(false);
                        let orig_args = parsed_args.clone();
                        let mut effective_args = parsed_args;
                        let mut was_edited = false;

                        if let Some(sb) = &sandbox_opt {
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
                                        (true, redactor.redact_str(&raw_text))
                                    }
                                };
                                if ok {
                                    if let Some(out_schema) =
                                        tool_info.as_ref().and_then(|t| t.output_schema.as_ref())
                                    {
                                        if let Err(violation) = validate_tool_output_against_schema(
                                            &tc.function.name,
                                            out_schema,
                                            &text,
                                        ) {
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
                                        tool_name: tc.function.name,
                                        arguments: redactor.redact_json(&effective_args),
                                        original_args: None,
                                        edited: false,
                                        output_summary: truncate_chars(&text, 500),
                                        status: if ok { "ok" } else { "error" }.to_string(),
                                        latency_ms: t0.elapsed().as_millis() as u64,
                                        require_approval: req_approval,
                                        child_trace_id: None,
                                    },
                                    TokenUsage::default(),
                                    None,
                                );
                            }
                            if req_approval {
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
                                        arguments: redactor.redact_json(&effective_args),
                                        original_args: None,
                                        edited: false,
                                        output_summary: truncate_chars(&err_msg, 500),
                                        status: "error".to_string(),
                                        latency_ms: t0.elapsed().as_millis() as u64,
                                        require_approval: true,
                                        child_trace_id: None,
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
                                        arguments: redactor.redact_json(&effective_args),
                                        original_args: None,
                                        edited: false,
                                        output_summary: truncate_chars(&err_msg, 500),
                                        status: "error".to_string(),
                                        latency_ms: t0.elapsed().as_millis() as u64,
                                        require_approval: false,
                                        child_trace_id: None,
                                    },
                                    TokenUsage::default(),
                                    Some((RunStatus::Failed, Some(err_msg))),
                                );
                            }
                        }

                        if req_approval {
                            let _ = store
                                .update_run_status(&trace_id, RunStatus::WaitingApproval)
                                .await;
                            let decision = broker
                                .request_approval_with_schema(
                                    &trace_id,
                                    &session_id,
                                    &ws_id,
                                    &wf_name,
                                    &step_id,
                                    &tc.function.name,
                                    redactor.redact_json(&effective_args),
                                    tool_info.as_ref().map(|t| t.parameters.clone()),
                                    timeout_ms,
                                )
                                .await;
                            let _ = store
                                .update_run_status(&trace_id, RunStatus::Running)
                                .await;
                            if !decision.approved {
                                let reason = decision
                                    .reason
                                    .unwrap_or_else(|| "Denied by user".to_string());
                                let msg = format!("APPROVAL_DENIED: {reason}");
                                return (
                                    tc.id.clone(),
                                    msg.clone(),
                                    ToolCallTrace {
                                        call_id: tc.id,
                                        tool_name: tc.function.name,
                                        arguments: redactor.redact_json(&effective_args),
                                        original_args: None,
                                        edited: false,
                                        output_summary: msg,
                                        status: "rejected".to_string(),
                                        latency_ms: t0.elapsed().as_millis() as u64,
                                        require_approval: true,
                                        child_trace_id: None,
                                    },
                                    TokenUsage::default(),
                                    None,
                                );
                            }
                            if let Some(edited_args) = decision.edited_args {
                                effective_args = edited_args;
                                was_edited = true;
                            }
                        }

                        let outcome = reg
                            .execute(&tc.function.name, &effective_args, &resolver, &redactor)
                            .await;
                        let mut ok = outcome.is_ok();
                        let mut text = redactor.redact_str(&outcome.into_tool_content());
                        if ok {
                            if let Some(out_schema) =
                                tool_info.as_ref().and_then(|t| t.output_schema.as_ref())
                            {
                                if let Err(violation) = validate_tool_output_against_schema(
                                    &tc.function.name,
                                    out_schema,
                                    &text,
                                ) {
                                    ok = false;
                                    text = format!("ERROR: {violation}");
                                }
                            }
                        }
                        (
                            tc.id.clone(),
                            text.clone(),
                            ToolCallTrace {
                                call_id: tc.id,
                                tool_name: tc.function.name,
                                arguments: redactor.redact_json(&effective_args),
                                original_args: was_edited
                                    .then(|| redactor.redact_json(&orig_args)),
                                edited: was_edited,
                                output_summary: truncate_chars(&text, 500),
                                status: if ok { "ok" } else { "error" }.to_string(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                require_approval: req_approval,
                                child_trace_id: None,
                            },
                            TokenUsage::default(),
                            None,
                        )
                    }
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
        AttemptOutcome::RetryableFailure {
            error: err,
            input_summary: Some(input_summary),
            output_text: String::new(),
            output_json: None,
            branch_decision: None,
            reasoning_text,
            child_meta: None,
        }
    } else {
        let parsed_json = serde_json::from_str::<Value>(&final_text).ok();
        AttemptOutcome::Completed {
            output_text: final_text,
            output_json: parsed_json,
            ctx_parsed: None,
            input_summary: Some(input_summary),
            branch_decision: None,
            reasoning_text,
            child_meta: None,
        }
    };

    AttemptResult {
        outcome,
        tool_calls: attempt_tool_calls,
        token_usage: attempt_usage,
    }
}

async fn execute_workflow_attempt(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
    attempt_cancel: &Option<CancellationToken>,
) -> AttemptResult {
    match execute_single_subworkflow(params, run, step_def, ctx, attempt_cancel).await {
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
                    .is_some_and(is_test_isolation_error) =>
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
                token_usage: TokenUsage::default(),
            }
        }
    }
}

struct SingleToolExecResult {
    status: RunStatus,
    content: String,
    parsed_json: Option<Value>,
    error: Option<String>,
    trace_entry: Option<ToolCallTrace>,
    is_validation_error: bool,
    is_fatal_isolation: bool,
}

async fn execute_single_tool(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_id: &str,
    call_id: String,
    tool_name: &str,
    rendered_args: Value,
    attempt_cancel: &Option<CancellationToken>,
) -> SingleToolExecResult {
    let t_start = Instant::now();
    let tool_info = params.registry.get_tool_info(tool_name).await;
    let requires_approval = tool_info.as_ref().map(|t| t.require_approval).unwrap_or(false);
    let orig_args = rendered_args.clone();
    let mut effective_args = rendered_args;
    let mut was_edited = false;

    if let Some(sb) = current_test_sandbox() {
        if let Some(mock_outcome) = sb.next_tool_mock(tool_name) {
            if requires_approval {
                sb.record_approval(tool_name);
            }
            let t_ms = t_start.elapsed().as_millis() as u64;
            let (mut ok, mut content) = match mock_outcome {
                TestMockOutcome::Error(err) => (false, err),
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
            if ok {
                if let Some(out_schema) = tool_info.as_ref().and_then(|t| t.output_schema.as_ref()) {
                    match validate_tool_output_against_schema(tool_name, out_schema, &content) {
                        Ok(val) => {
                            parsed_json = Some(val);
                        }
                        Err(violation) => {
                            ok = false;
                            parsed_json = None;
                            content = violation;
                        }
                    }
                }
            }
            return SingleToolExecResult {
                status: if ok {
                    RunStatus::Completed
                } else {
                    RunStatus::Failed
                },
                error: if ok { None } else { Some(content.clone()) },
                trace_entry: Some(ToolCallTrace {
                    call_id,
                    tool_name: tool_name.to_string(),
                    arguments: params.redactor.redact_json(&effective_args),
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&content, 500),
                    status: if ok { "ok" } else { "error" }.to_string(),
                    latency_ms: t_ms,
                    require_approval: requires_approval,
                    child_trace_id: None,
                }),
                content,
                parsed_json,
                is_validation_error: false,
                is_fatal_isolation: false,
            };
        }

        if requires_approval {
            let err_msg = format!(
                "unmocked_side_effect_tool: side-effecting tool `{tool_name}` is not mocked in case `{}`",
                sb.case_name
            );
            return SingleToolExecResult {
                status: RunStatus::Failed,
                content: String::new(),
                parsed_json: None,
                error: Some(err_msg.clone()),
                trace_entry: Some(ToolCallTrace {
                    call_id,
                    tool_name: tool_name.to_string(),
                    arguments: params.redactor.redact_json(&effective_args),
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err_msg, 500),
                    status: "error".to_string(),
                    latency_ms: t_start.elapsed().as_millis() as u64,
                    require_approval: true,
                    child_trace_id: None,
                }),
                is_validation_error: false,
                is_fatal_isolation: true,
            };
        }

        if !sb.is_tool_allowed_real(tool_name) {
            let err_msg = format!(
                "unmocked_tool: tool {tool_name} is not mocked in case {} (add mocks.tools.{tool_name} or allow_real: [{tool_name}])",
                sb.case_name
            );
            return SingleToolExecResult {
                status: RunStatus::Failed,
                content: String::new(),
                parsed_json: None,
                error: Some(err_msg.clone()),
                trace_entry: Some(ToolCallTrace {
                    call_id,
                    tool_name: tool_name.to_string(),
                    arguments: params.redactor.redact_json(&effective_args),
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err_msg, 500),
                    status: "error".to_string(),
                    latency_ms: t_start.elapsed().as_millis() as u64,
                    require_approval: false,
                    child_trace_id: None,
                }),
                is_validation_error: false,
                is_fatal_isolation: true,
            };
        }
    }

    if requires_approval {
        let _ = params
            .store
            .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
            .await;
        let decision_opt = tokio::select! {
            _ = wait_cancelled(attempt_cancel) => None,
            d = params.approval_broker.request_approval_with_schema(
                &run.trace_id,
                &run.session_id,
                &run.workspace_id,
                &run.workflow_name,
                step_id,
                tool_name,
                params.redactor.redact_json(&effective_args),
                tool_info.as_ref().map(|t| t.parameters.clone()),
                params.approval_timeout_ms,
            ) => Some(d),
        };
        let _ = params
            .store
            .update_run_status(&run.trace_id, RunStatus::Running)
            .await;
        match decision_opt {
            None => {
                params.approval_broker.cancel_for_trace(&run.trace_id).await;
                return SingleToolExecResult {
                    status: RunStatus::Cancelled,
                    content: String::new(),
                    parsed_json: None,
                    error: Some("Cancelled by user".to_string()),
                    trace_entry: None,
                    is_validation_error: false,
                    is_fatal_isolation: false,
                };
            }
            Some(decision) => {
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
                            arguments: params.redactor.redact_json(&effective_args),
                            original_args: None,
                            edited: false,
                            output_summary: format!("APPROVAL_DENIED: {reason}"),
                            status: "rejected".to_string(),
                            latency_ms: t_start.elapsed().as_millis() as u64,
                            require_approval: true,
                            child_trace_id: None,
                        }),
                        is_validation_error: false,
                        is_fatal_isolation: false,
                    };
                }
                if let Some(edited_args) = decision.edited_args {
                    effective_args = edited_args;
                    was_edited = true;
                }
            }
        }
    }

    let t0 = Instant::now();
    let outcome_opt = tokio::select! {
        _ = wait_cancelled(attempt_cancel) => None,
        out = params.registry.execute(
            tool_name,
            &effective_args,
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
            is_validation_error: false,
            is_fatal_isolation: false,
        },
        Some(outcome) => {
            let t_ms = t0.elapsed().as_millis() as u64;
            let mut ok = outcome.is_ok();
            let is_validation_error = matches!(outcome, ToolExecOutcome::ValidationError(_));
            let mut content = params.redactor.redact_str(&outcome.into_tool_content());
            let mut parsed_json = if ok {
                serde_json::from_str::<Value>(&content).ok()
            } else {
                None
            };
            if ok {
                if let Some(out_schema) = tool_info.as_ref().and_then(|t| t.output_schema.as_ref()) {
                    match validate_tool_output_against_schema(tool_name, out_schema, &content) {
                        Ok(val) => {
                            parsed_json = Some(val);
                        }
                        Err(violation) => {
                            ok = false;
                            parsed_json = None;
                            content = violation;
                        }
                    }
                }
            }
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
                    arguments: params.redactor.redact_json(&effective_args),
                    original_args: was_edited.then(|| params.redactor.redact_json(&orig_args)),
                    edited: was_edited,
                    output_summary: truncate_chars(&content, 500),
                    status: if ok { "ok" } else { "error" }.to_string(),
                    latency_ms: t_ms,
                    require_approval: requires_approval,
                    child_trace_id: None,
                }),
                content,
                parsed_json,
                is_validation_error,
                is_fatal_isolation: false,
            }
        }
    }
}

async fn execute_single_subworkflow(
    params: &ExecuteRunParams,
    parent_run: &RunRecord,
    step_def: &StepDefinition,
    ctx: &RunContext,
    attempt_cancel: &Option<CancellationToken>,
) -> Result<(RunRecord, Option<String>, Option<String>), String> {
    let (target_wf_name, on_val, matched_case) = resolve_sub_workflow_name(step_def, ctx)?;
    let child_input = render_tool_args(&step_def.args, ctx).map_err(|e| e.to_string())?;
    let ws_path = Path::new(&params.workspace.path);
    let child_wf = load_workspace_workflow(ws_path, &target_wf_name)?;
    let child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());

    if let Some(sb) = current_test_sandbox() {
        if let Some(mock_outcome) = sb.next_workflow_mock(&target_wf_name) {
            let now = Utc::now().to_rfc3339();
            match mock_outcome {
                TestMockOutcome::Error(err) => {
                    return Ok((
                        RunRecord {
                            trace_id: child_trace_id,
                            session_id: parent_run.session_id.clone(),
                            workspace_id: params.workspace.id.clone(),
                            workspace_name: params.workspace.name.clone(),
                            workflow_name: child_wf.name.clone(),
                            source: format!("subworkflow:{}", parent_run.workflow_name),
                            origin: parent_run.origin.clone(),
                            parent_trace_id: Some(parent_run.trace_id.clone()),
                            status: RunStatus::Failed,
                            input_json: child_input,
                            final_output: None,
                            error: Some(err),
                            total_tokens: TokenUsage::default(),
                            latency_ms: 0,
                            started_at: now.clone(),
                            finished_at: Some(now),
                        },
                        on_val,
                        matched_case,
                    ));
                }
                TestMockOutcome::Output(val) => {
                    let raw = match &val {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string(other).unwrap_or_default(),
                    };
                    let redacted = params.redactor.redact_str(&raw);
                    let mut status = RunStatus::Completed;
                    let mut error = None;
                    if let Some(schema) = &child_wf.output_schema {
                        match serde_json::from_str::<Value>(&redacted)
                            .map_err(|e| format!("output_schema_violation: {e}"))
                            .and_then(|parsed| {
                                let validator = jsonschema::validator_for(schema)
                                    .map_err(|e| format!("output_schema_violation: {e}"))?;
                                let errs: Vec<String> = validator
                                    .iter_errors(&parsed)
                                    .map(|e| format!("{} ({})", e, e.instance_path))
                                    .collect();
                                if errs.is_empty() {
                                    Ok(())
                                } else {
                                    Err(format!("output_schema_violation: {}", errs.join("; ")))
                                }
                            }) {
                            Ok(()) => {}
                            Err(e) => {
                                status = RunStatus::Failed;
                                error = Some(e);
                            }
                        }
                    }
                    return Ok((
                        RunRecord {
                            trace_id: child_trace_id,
                            session_id: parent_run.session_id.clone(),
                            workspace_id: params.workspace.id.clone(),
                            workspace_name: params.workspace.name.clone(),
                            workflow_name: child_wf.name.clone(),
                            source: format!("subworkflow:{}", parent_run.workflow_name),
                            origin: parent_run.origin.clone(),
                            parent_trace_id: Some(parent_run.trace_id.clone()),
                            status,
                            input_json: child_input,
                            final_output: Some(redacted),
                            error,
                            total_tokens: TokenUsage::default(),
                            latency_ms: 0,
                            started_at: now.clone(),
                            finished_at: Some(now),
                        },
                        on_val,
                        matched_case,
                    ));
                }
            }
        }
    }

    let child_params = ExecuteRunParams {
        trace_id: child_trace_id,
        session_id: parent_run.session_id.clone(),
        workspace: params.workspace.clone(),
        workflow: child_wf,
        input: child_input,
        source: format!("subworkflow:{}", parent_run.workflow_name),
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
        parent_trace_id: Some(parent_run.trace_id.clone()),
    };

    let child_run = Box::pin(execute_workflow_run(child_params)).await?;
    Ok((child_run, on_val, matched_case))
}

fn resolve_tool_target(
    step_def: &StepDefinition,
    ctx: &RunContext,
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
    let on_val = render_string(on_tpl, ctx).map_err(|e| e.to_string())?;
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

    let on_tpl = step_def.on.as_deref().unwrap_or("");
    let on_val = render_string(on_tpl, ctx).map_err(|e| e.to_string())?;
    let trimmed = on_val.trim().to_string();
    if let Some((matched_case, target)) = resolve_case_map(&step_def.cases, &trimmed) {
        return Ok((target.clone(), Some(trimmed), Some(matched_case)));
    }
    Err(format!(
        "case_not_matched: Workflow step `{}` value `{trimmed}` matched no case in `cases` and no `default`",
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
            _ => Err(format!(
                "foreach_not_list: `foreach` expression `{expr}` did not resolve to an array"
            )),
        },
        other => Err(format!(
            "foreach_not_list: `foreach` expression `{expr}` resolved to non-array value: {other}"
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

fn eval_set_state_entries(
    set_state: &BTreeMap<String, Value>,
    snapshot: &RunContext,
) -> Result<Vec<(String, Value)>, String> {
    if set_state.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::with_capacity(set_state.len());
    for (k, v) in set_state {
        let rendered = render_json_value(v, snapshot).map_err(|e| e.to_string())?;
        entries.push((k.clone(), rendered));
    }
    Ok(entries)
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
    for (k, v) in eval_set_state_entries(set_state, &snapshot)? {
        ctx.state.insert(k, v);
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
    ctx.context_entries.push(EvidenceEntry {
        step_id: step_id.to_string(),
        visit: visit_count,
        text: text.trim().to_string(),
    });
    if max_chars == 0 {
        return;
    }
    while ctx.context_entries.len() > 1 {
        let total: usize = ctx
            .context_entries
            .iter()
            .enumerate()
            .map(|(i, e)| e.formatted().chars().count() + if i > 0 { 2 } else { 0 })
            .sum();
        if total <= max_chars {
            break;
        }
        ctx.context_entries.remove(0);
    }
    if ctx.context_entries.len() == 1 {
        if let Some(only) = ctx.context_entries.first_mut() {
            if only.formatted().chars().count() > max_chars {
                let header_len = format!("[{} #{}]\n", only.step_id, only.visit)
                    .chars()
                    .count();
                let avail = max_chars.saturating_sub(header_len + 14);
                only.text = format!("{}...[truncated]", truncate_chars(&only.text, avail));
            }
        }
    }
}
