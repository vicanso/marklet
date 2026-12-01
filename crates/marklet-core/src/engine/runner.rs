use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::template::{render_string, render_tool_args, RunContext, StepOutputValue};
use crate::config::workflow::{ParsedWorkflow, StepType};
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

pub async fn execute_workflow_run(params: ExecuteRunParams) -> Result<RunRecord, String> {
    validate_run_input(&params.workflow, &params.input)?;

    let run_start = Instant::now();
    let started_at = Utc::now().to_rfc3339();
    let ws_path = Path::new(&params.workspace.path);

    let mut run = RunRecord {
        trace_id: params.trace_id.clone(),
        session_id: params.session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: params.workflow.name.clone(),
        source: params.source.clone(),
        status: RunStatus::Running,
        input_json: params.redactor.redact_json(&params.input),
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
        input: params.input.clone(),
        ..RunContext::default()
    };

    let mut cursor: usize = 0;
    let mut executed_steps: usize = 0;
    let mut last_output: Option<String> = None;
    let mut run_error: Option<String> = None;
    let mut terminal_status = RunStatus::Completed;

    while cursor < params.workflow.steps.len() {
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

        match step_def.step_type {
            StepType::Tool => {
                let tool_name = step_def.tool.as_deref().unwrap_or("");
                match render_tool_args(&step_def.args, &ctx) {
                    Err(e) => {
                        step_record.status = RunStatus::Failed;
                        step_record.error = Some(e.to_string());
                        terminal_status = RunStatus::Failed;
                        run_error = step_record.error.clone();
                    }
                    Ok(rendered_args) => {
                        step_record.input_summary = params
                            .redactor
                            .redact_str(&format!("{tool_name}({rendered_args})"));

                        let tool_info = params.registry.get_tool_info(tool_name).await;
                        let requires_approval =
                            tool_info.as_ref().map(|t| t.require_approval).unwrap_or(false);

                        let mut approved = true;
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
                                    &step_def.id,
                                    tool_name,
                                    params.redactor.redact_json(&rendered_args),
                                    params.approval_timeout_ms,
                                ) => Some(d),
                            };
                            match decision_opt {
                                None => {
                                    approved = false;
                                    step_record.status = RunStatus::Cancelled;
                                    step_record.error = Some("Cancelled by user".to_string());
                                    terminal_status = RunStatus::Cancelled;
                                    run_error = step_record.error.clone();
                                }
                                Some(decision) => {
                                    let _ = params
                                        .store
                                        .update_run_status(&run.trace_id, RunStatus::Running)
                                        .await;
                                    if !decision.approved {
                                        approved = false;
                                        let reason = decision
                                            .reason
                                            .unwrap_or_else(|| "Rejected by reviewer".to_string());
                                        step_record.status = RunStatus::Rejected;
                                        step_record.error = Some(format!("Approval rejected: {reason}"));
                                        step_record.tool_calls.push(ToolCallTrace {
                                            call_id: format!("step_{step_idx}"),
                                            tool_name: tool_name.to_string(),
                                            arguments: params.redactor.redact_json(&rendered_args),
                                            output_summary: format!("APPROVAL_DENIED: {reason}"),
                                            status: "rejected".to_string(),
                                            latency_ms: step_timer.elapsed().as_millis() as u64,
                                            require_approval: true,
                                        });
                                        terminal_status = RunStatus::Rejected;
                                        run_error = step_record.error.clone();
                                    }
                                }
                            }
                        }

                        if approved {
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
                                None => {
                                    step_record.status = RunStatus::Cancelled;
                                    step_record.error = Some("Cancelled by user".to_string());
                                    terminal_status = RunStatus::Cancelled;
                                    run_error = step_record.error.clone();
                                }
                                Some(outcome) => {
                                    let t_ms = t0.elapsed().as_millis() as u64;
                                    let ok = outcome.is_ok();
                                    let content =
                                        params.redactor.redact_str(&outcome.into_tool_content());
                                    step_record.tool_calls.push(ToolCallTrace {
                                        call_id: format!("step_{step_idx}"),
                                        tool_name: tool_name.to_string(),
                                        arguments: params.redactor.redact_json(&rendered_args),
                                        output_summary: truncate_chars(&content, 500),
                                        status: if ok { "ok" } else { "error" }.to_string(),
                                        latency_ms: t_ms,
                                        require_approval: requires_approval,
                                    });

                                    if ok {
                                        let parsed_json =
                                            serde_json::from_str::<Value>(&content).ok();
                                        ctx.steps.insert(
                                            step_def.id.clone(),
                                            StepOutputValue {
                                                raw: content.clone(),
                                                parsed: parsed_json.clone(),
                                            },
                                        );
                                        if step_def.append_context && !content.trim().is_empty() {
                                            ctx.context_entries.push(format!(
                                                "[{} #{}]\n{}",
                                                step_def.id,
                                                visit_count,
                                                content.trim()
                                            ));
                                        }
                                        step_record.status = RunStatus::Completed;
                                        step_record.output_text = content.clone();
                                        step_record.output_json = parsed_json;
                                        last_output = Some(content);
                                    } else {
                                        step_record.status = RunStatus::Failed;
                                        step_record.error = Some(content.clone());
                                        step_record.output_text = content;
                                        terminal_status = RunStatus::Failed;
                                        run_error = step_record.error.clone();
                                    }
                                }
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

                        let mut allowed_tools = Vec::new();
                        for t_name in &step_def.tools {
                            if let Some(info) = params.registry.get_tool_info(t_name).await {
                                allowed_tools.push(info);
                            }
                        }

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

                                            if round >= max_rounds {
                                                step_failed = Some(format!(
                                                    "Exceeded max_tool_steps ({max_rounds}) in LLM step `{}`",
                                                    step_def.id
                                                ));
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
                                                    if !allowed_set.iter().any(|a| a == &tc.function.name)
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
                                    ctx.steps.insert(
                                        step_def.id.clone(),
                                        StepOutputValue {
                                            raw: final_text.clone(),
                                            parsed: parsed_json.clone(),
                                        },
                                    );
                                    if step_def.append_context && !final_text.trim().is_empty() {
                                        ctx.context_entries.push(format!(
                                            "[{} #{}]\n{}",
                                            step_def.id,
                                            visit_count,
                                            final_text.trim()
                                        ));
                                    }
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
                        let matched = if step_def.cases.contains_key(&trimmed) {
                            Some((trimmed.clone(), step_def.cases[&trimmed].clone()))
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

        if let Some(target_idx) = next_cursor {
            cursor = target_idx;
            continue;
        }
        if step_def.terminal {
            break;
        }
        if let Some(next_id) = &step_def.next {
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

    run.status = terminal_status;
    run.final_output = last_output.map(|o| params.redactor.redact_str(&o));
    run.error = run_error.map(|e| params.redactor.redact_str(&e));
    run.latency_ms = run_start.elapsed().as_millis() as u64;
    run.finished_at = Some(Utc::now().to_rfc3339());

    params.store.finish_run(&run).await?;
    let _ = params.events_tx.send(RunEvent::RunFinished { run: run.clone() });

    Ok(run)
}
