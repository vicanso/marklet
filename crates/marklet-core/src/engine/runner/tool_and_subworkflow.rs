use std::path::Path;
use std::time::Instant;

use chrono::Utc;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::config::template::{render_string, render_tool_args, RunContext};
use crate::config::workflow::{parse_workflow_markdown, resolve_case_map, ParsedWorkflow, StepDefinition};
use crate::llm::TokenUsage;
use crate::registry::bash::{truncate_chars, ToolExecOutcome};
use crate::testing::TestMockOutcome;

use super::super::events::{BranchDecision, RunRecord, RunStatus, ToolCallTrace};
use super::budget_and_input::{
    current_test_sandbox, is_test_isolation_error, validate_tool_output_against_schema,
    wait_cancelled, ExecuteRunParams,
};
use super::control_and_state::{AttemptOutcome, AttemptResult};
use super::orchestrator::execute_workflow_run;

struct SingleToolExecResult {
    status: RunStatus,
    content: String,
    parsed_json: Option<Value>,
    error: Option<String>,
    trace_entry: Option<ToolCallTrace>,
    is_validation_error: bool,
    is_fatal_isolation: bool,
}

pub(super) async fn execute_tool_attempt(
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

pub(super) async fn execute_workflow_attempt(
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
                    sources: Vec::new(),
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
                    sources: Vec::new(),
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
                    sources: Vec::new(),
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
                            sources: Vec::new(),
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
    let is_ts_tool = tool_info
        .as_ref()
        .is_some_and(|t| matches!(t.source, crate::registry::UnifiedToolSource::Ts { .. }));
    let exec_fut = params.registry.execute_with_sources(
        tool_name,
        &effective_args,
        &params.resolver,
        &params.redactor,
    );
    tokio::pin!(exec_fut);
    let outcome_opt = tokio::select! {
        _ = wait_cancelled(attempt_cancel) => {
            if is_ts_tool {
                match tokio::time::timeout(std::time::Duration::from_millis(350), &mut exec_fut).await {
                    Ok(out) => Some(out),
                    Err(_) => None,
                }
            } else {
                None
            }
        }
        out = &mut exec_fut => Some(out),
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
        Some((outcome, sources)) => {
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
                    sources: if ok { sources } else { Vec::new() },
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
    Err(format!("Sub-workflow `{name}` not found in `{}`", wf_dir.display()))
}
