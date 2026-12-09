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
use super::budget_and_input::{
    classify_retrieval_empty, current_test_sandbox, is_test_isolation_error,
    maybe_intercept_eval_tool, maybe_record_eval_sql_rows, validate_tool_output_against_schema,
    ExecuteRunParams,
};
use super::citations::verify_step_citations;
use super::control_and_state::{AttemptOutcome, AttemptResult};
use super::orchestrator::execute_workflow_run_with_origin;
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
    let mut allowed_tools: Vec<UnifiedToolInfo> = if step_def.tools.is_empty() {
        Vec::new()
    } else {
        params
            .registry
            .ensure_mcp_servers_for_patterns(&step_def.tools, &params.resolver, &params.redactor)
            .await;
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
    tc: ToolCallRequest,
) -> LlmToolCallResult {
    let sandbox_opt = current_test_sandbox();
    let t0 = Instant::now();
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

    let child_trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let child_params = ExecuteRunParams {
        trace_id: child_trace_id,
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

    match Box::pin(execute_workflow_run_with_origin(
        child_params,
        Some(RunOrigin {
            kind: "workflow_call".to_string(),
            trigger_id: None,
            catch_up: false,
        }),
    ))
    .await
    {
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
                    let fatal_isolation = is_test_isolation_error(err_txt)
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
                        fatal_isolation,
                    )
                }
            }
        }
    }
}

async fn execute_llm_registered_tool(
    params: &ExecuteRunParams,
    run: &RunRecord,
    step_id: &str,
    sandbox_opt: &Option<Arc<TestSandbox>>,
    tc: ToolCallRequest,
    parsed_args: Value,
    t0: Instant,
) -> LlmToolCallResult {
    let tool_info = params
        .registry
        .get_tool_info_or_connect(&tc.function.name, &params.resolver, &params.redactor)
        .await;
    let req_approval = tool_info
        .as_ref()
        .map(|t| t.require_approval)
        .unwrap_or(false);
    let mut effective_args = parsed_args;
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
                if let Some(out_schema) = tool_info.as_ref().and_then(|t| t.output_schema.as_ref())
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
                    arguments: orig_redacted,
                    original_args: None,
                    edited: false,
                    output_summary: truncate_chars(&err_msg, 500),
                    status: "error".to_string(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    require_approval: true,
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

    if req_approval {
        let _ = params
            .store
            .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
            .await;
        let decision = params
            .approval_broker
            .request_approval_with_schema(
                &run.trace_id,
                &run.session_id,
                &run.workspace_id,
                &run.workflow_name,
                step_id,
                &tc.function.name,
                orig_redacted.clone(),
                tool_info.as_ref().map(|t| t.parameters.clone()),
                params.approval_timeout_ms,
            )
            .await;
        let _ = params
            .store
            .update_run_status(&run.trace_id, RunStatus::Running)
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
                None,
            );
        }
        if let Some(edited_args) = decision.edited_args {
            orig_args = Some(std::mem::replace(&mut effective_args, edited_args));
        }
    }

    let detailed = params
        .registry
        .execute_tool_detailed(
            &tc.function.name,
            &effective_args,
            &params.resolver,
            &params.redactor,
            None,
        )
        .await;
    let outcome = detailed.outcome;
    let sources = detailed.sources;
    let sql_trace = detailed.sql_trace;
    let mut ok = outcome.is_ok();
    let mut text = params.redactor.redact_str(&outcome.into_tool_content());
    if ok {
        if let Some(out_schema) = tool_info.as_ref().and_then(|t| t.output_schema.as_ref()) {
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
