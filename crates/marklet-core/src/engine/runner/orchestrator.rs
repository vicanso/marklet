use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::config::template::RunContext;
use crate::config::workflow::{ConversationPolicy, StepType, END_TARGET_ID};
use crate::config::workspace::resolve_effective_token_budget;
use crate::llm::TokenUsage;

use super::super::conversation::{
    build_turn_output_json, ConversationContext, QueuedRunTicket,
};
use super::super::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use super::super::journal::{
    ExistingStepMatch, RunJournalSession, RunMetaPayload, StepPositionContext,
};
use super::super::recovery::{
    compute_workflow_definition_hash, effective_lease_ttl_ms, is_recovery_fatal_error,
    PausableActiveTimer,
};
use super::action_dispatch::execute_action_step_core;
use super::budget_and_input::{
    apply_input_defaults, check_workflow_token_budget, current_eval_sandbox, current_test_sandbox,
    is_cancelled, load_debug_rerun_seed, resolve_step_llm_model, validate_run_input,
    ExecuteRunParams, RunExecutionOptions, RunLeaseMeta, ACTIVE_LEASE_META,
};
use super::control_and_state::{
    apply_action_outcome_to_record, build_initial_step_record, execute_control_step,
    handle_loop_budget_exceeded, record_and_publish_step_finish, resolve_on_error_routing,
    LoopBudgetDisposition, OnErrorDisposition,
};

#[inline(never)]
fn should_skip_empty_patrol_trace_logs(marklet_home: &Path) -> bool {
    crate::config::preferences::load_preferences_with_status(marklet_home)
        .0
        .retention
        .skip_empty_patrol_trace_logs
}
use super::parallel_group::{execute_parallel_group_step, ParallelGroupDisposition};

/// Executes a workflow run with default origin inferred from `params.source`.
#[allow(dead_code)]
pub(crate) async fn execute_workflow_run(params: ExecuteRunParams) -> Result<RunRecord, String> {
    execute_workflow_run_with_origin(params, None).await
}

/// Executes a workflow run end-to-end, persisting trace records and emitting live events.
pub(crate) async fn execute_workflow_run_with_origin(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
) -> Result<RunRecord, String> {
    execute_workflow_run_with_ticket(params, origin, None).await
}

/// Executes a workflow run with an optional pre-enqueued conversation ticket.
pub(crate) async fn execute_workflow_run_with_ticket(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    queued_ticket: Option<QueuedRunTicket>,
) -> Result<RunRecord, String> {
    execute_workflow_run_with_options(params, origin, queued_ticket, RunExecutionOptions::default())
        .await
}

/// Executes a workflow run with optional lease metadata and Run Recovery context.
pub(crate) async fn execute_workflow_run_with_options(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    queued_ticket: Option<QueuedRunTicket>,
    options: RunExecutionOptions,
) -> Result<RunRecord, String> {
    execute_workflow_run_with_options_boxed(params, origin, queued_ticket, options).await
}

#[inline(never)]
fn execute_workflow_run_with_options_boxed(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    queued_ticket: Option<QueuedRunTicket>,
    options: RunExecutionOptions,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<RunRecord, String>> + Send>> {
    Box::pin(execute_workflow_run_with_options_inner(
        params,
        origin,
        queued_ticket,
        options,
    ))
}

async fn execute_workflow_run_with_options_inner(
    mut params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    queued_ticket: Option<QueuedRunTicket>,
    options: RunExecutionOptions,
) -> Result<RunRecord, String> {
    let loaded_rerun_seed = match options.rerun_seed.as_ref() {
        Some(seed) => Some(
            load_debug_rerun_seed(
                &params.store,
                &params.workspace.id,
                &params.workflow,
                seed,
                &params.input,
            )
            .await?,
        ),
        None => None,
    };
    let effective_raw_input = loaded_rerun_seed
        .as_ref()
        .map(|s| &s.merged_input)
        .unwrap_or(&params.input);
    let resolved_input = apply_input_defaults(&params.workflow, effective_raw_input);
    validate_run_input(&params.workflow, &resolved_input)?;

    let ws_path = Path::new(&params.workspace.path);
    let eb_opt = current_eval_sandbox();
    let effective_origin = match origin {
        Some(o) if eb_opt.is_some() && o.kind == "workflow_call" => o,
        Some(o) if eb_opt.is_some() => RunOrigin {
            kind: "eval".to_string(),
            trigger_id: o.trigger_id,
            catch_up: false,
        },
        Some(o) => o,
        None if eb_opt.is_some() => {
            let derived = RunOrigin::from_source(&params.source);
            if derived.kind == "workflow_call" {
                derived
            } else {
                RunOrigin {
                    kind: "eval".to_string(),
                    trigger_id: None,
                    catch_up: false,
                }
            }
        }
        None if loaded_rerun_seed.is_some() => RunOrigin::new("debug", None),
        None => RunOrigin::from_source(&params.source),
    };
    let actors_file = crate::config::actors::load_actors_yaml(ws_path)?;
    let base_actor = params.actor.clone().unwrap_or_else(|| {
        crate::config::actors::Actor::default_for_origin(
            &effective_origin.kind,
            effective_origin
                .trigger_id
                .as_deref()
                .or(Some(&params.source)),
        )
    });
    let resolved_actor = base_actor.with_resolved_groups(&actors_file);

    enum ConvScope {
        None,
        Inherit(ConversationContext),
        Own {
            key: String,
            policy: ConversationPolicy,
        },
    }
    let conv_scope = if let Some(raw_key) = params.conversation_key.as_deref() {
        let key = raw_key.trim().to_string();
        if key.is_empty() {
            return Err("conversation_key_empty: conversation.key cannot be empty".to_string());
        }
        let Some(policy) = params.workflow.conversation.clone() else {
            return Err(format!(
                "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                params.workflow.name
            ));
        };
        ConvScope::Own { key, policy }
    } else if params.depth > 0 {
        match crate::registry::connections::current_run_state().and_then(|s| s.conversation) {
            Some(inherited) => ConvScope::Inherit(inherited),
            None => ConvScope::None,
        }
    } else {
        ConvScope::None
    };

    let sb_opt = current_test_sandbox();
    let in_sandbox = sb_opt.is_some() || eb_opt.is_some();
    let ticket_bundle = match (&conv_scope, in_sandbox) {
        (ConvScope::Own { key, .. }, false) => match queued_ticket {
            Some(qt) => Some(qt),
            None => {
                let ticket = params.store.conversation_coordinator().try_enqueue(
                    &params.workspace.id,
                    &params.workflow.name,
                    key,
                )?;
                Some(QueuedRunTicket {
                    ticket,
                    already_inserted: false,
                    started_at: None,
                })
            }
        },
        _ => None,
    };

    let (conv_key_opt, conv_owner_opt) = match &conv_scope {
        ConvScope::None => (None, None),
        ConvScope::Inherit(c) => (Some(c.key.clone()), Some(c.owner_workflow.clone())),
        ConvScope::Own { key, .. } => (Some(key.clone()), Some(params.workflow.name.clone())),
    };
    let initially_queued = ticket_bundle
        .as_ref()
        .is_some_and(|tb| tb.ticket.is_queued());
    let is_recovering = options.recovery.is_some();
    let journal_enabled = !in_sandbox && !effective_origin.is_eval();
    let started_at = options
        .recovery
        .as_ref()
        .map(|r| r.started_at.clone())
        .or_else(|| {
            ticket_bundle
                .as_ref()
                .and_then(|tb| tb.started_at.clone())
        })
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let already_inserted = is_recovering
        || options.already_inserted
        || ticket_bundle
            .as_ref()
            .is_some_and(|tb| tb.already_inserted);
    let existing_recovery_events = if is_recovering {
        params
            .store
            .get_run_record(&params.trace_id)
            .await
            .ok()
            .flatten()
            .map(|r| r.recovery_events)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut run = RunRecord {
        trace_id: params.trace_id.clone(),
        session_id: params.session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: params.workflow.name.clone(),
        source: params.source.clone(),
        origin: effective_origin,
        actor: resolved_actor.clone(),
        parent_trace_id: params.parent_trace_id.clone(),
        conversation_key: conv_key_opt,
        conversation_owner: conv_owner_opt,
        status: if initially_queued {
            RunStatus::Queued
        } else {
            RunStatus::Running
        },
        input_json: params.redactor.redact_json(&resolved_input),
        final_output: None,
        error: None,
        total_tokens: TokenUsage::default(),
        latency_ms: 0,
        started_at,
        finished_at: None,
        recovery_events: existing_recovery_events,
    };

    let lease_ttl_ms = options.lease_ttl_ms.unwrap_or_else(effective_lease_ttl_ms);
    let lease_exp_opt = options.executor_id.as_ref().map(|_| {
        (Utc::now() + ChronoDuration::milliseconds(lease_ttl_ms as i64)).to_rfc3339()
    });

    let _conv_guard = if let Some(tb) = ticket_bundle {
        if tb.ticket.is_queued() {
            if !already_inserted {
                params.store.insert_run(&run).await?;
                let _ = params
                    .store
                    .set_run_lease_and_meta(
                        &run.trace_id,
                        options.executor_id.as_deref(),
                        lease_exp_opt.as_deref(),
                        None,
                    )
                    .await;
                let _ = params.events_tx.send(RunEvent::RunStarted { run: run.clone() });
            }
            match tb.ticket.acquire(params.cancel_token.as_ref()).await {
                Ok(guard) => {
                    run.status = RunStatus::Running;
                    params
                        .store
                        .update_run_status(&run.trace_id, RunStatus::Running)
                        .await?;
                    let _ = params.events_tx.send(RunEvent::RunStarted { run: run.clone() });
                    Some(guard)
                }
                Err(_) => {
                    run.status = RunStatus::Cancelled;
                    run.error = Some("Cancelled by user".to_string());
                    run.finished_at = Some(Utc::now().to_rfc3339());
                    params.store.finish_run(&run).await?;
                    if params.parent_trace_id.is_none() {
                        let _ = params.store.delete_run_tree_journal(&run.trace_id).await;
                    }
                    let _ = params.events_tx.send(RunEvent::RunFinished {
                        run: run.clone(),
                        autorun_streak: None,
                    });
                    return Ok(run);
                }
            }
        } else {
            let guard = tb.ticket.acquire(None).await.expect("already acquired");
            if !already_inserted {
                params.store.insert_run(&run).await?;
                let _ = params
                    .store
                    .set_run_lease_and_meta(
                        &run.trace_id,
                        options.executor_id.as_deref(),
                        lease_exp_opt.as_deref(),
                        None,
                    )
                    .await;
            } else if !is_recovering {
                run.status = RunStatus::Running;
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                let _ = params
                    .store
                    .set_run_lease_and_meta(
                        &run.trace_id,
                        options.executor_id.as_deref(),
                        lease_exp_opt.as_deref(),
                        None,
                    )
                    .await;
            }
            if !is_recovering {
                let _ = params.events_tx.send(RunEvent::RunStarted { run: run.clone() });
            }
            Some(guard)
        }
    } else {
        if !already_inserted {
            params.store.insert_run(&run).await?;
            let _ = params
                .store
                .set_run_lease_and_meta(
                    &run.trace_id,
                    options.executor_id.as_deref(),
                    lease_exp_opt.as_deref(),
                    None,
                )
                .await;
        }
        if !is_recovering {
            let _ = params.events_tx.send(RunEvent::RunStarted { run: run.clone() });
        }
        None
    };

    if journal_enabled && !is_recovering {
        let def_hash = compute_workflow_definition_hash(ws_path, &params.workflow.name);
        let _ = params
            .store
            .set_run_lease_and_meta(&run.trace_id, None, None, Some(&def_hash))
            .await;
    }

    let workflow_timer = match &options.recovery {
        Some(rec) => PausableActiveTimer::new(rec.initial_active_exec_ms, true),
        None => PausableActiveTimer::new(0, false),
    };
    let journal = match &options.recovery {
        Some(rec) => {
            RunJournalSession::load_for_recovery(
                run.trace_id.clone(),
                run.workspace_id.clone(),
                run.workflow_name.clone(),
                params.store.clone(),
                params.events_tx.clone(),
                rec.previous_status.clone(),
                rec.reason.clone(),
                workflow_timer.clone(),
            )
            .await?
        }
        None => RunJournalSession::new_fresh(
            run.trace_id.clone(),
            run.workspace_id.clone(),
            run.workflow_name.clone(),
            params.store.clone(),
            params.events_tx.clone(),
            journal_enabled,
            workflow_timer.clone(),
        ),
    };

    let run_start = Instant::now();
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
        Some(workflow_timer.spawn_watchdog(
            timeout_secs.saturating_mul(1_000),
            run_cancel,
            timed_out.clone(),
        ))
    } else {
        None
    };

    let replayed_meta = journal.load_run_meta();
    let active_conversation: Option<ConversationContext> = if let Some(ref meta) = replayed_meta {
        meta.conversation.clone()
    } else {
        match &conv_scope {
            ConvScope::None => None,
            ConvScope::Inherit(c) => Some(c.clone()),
            ConvScope::Own { key, policy } => {
                if let Some(sb) = &sb_opt {
                    Some(sb.load_conversation(
                        &params.workflow.name,
                        key,
                        policy.max_turns,
                        policy.max_chars,
                        policy.compact,
                    ))
                } else if let Some(eb) = &eb_opt {
                    Some(eb.load_conversation(
                        &params.workflow.name,
                        key,
                        policy.max_turns,
                        policy.max_chars,
                        policy.compact,
                    ))
                } else {
                    let rows = params
                        .store
                        .load_conversation_turns(
                            &params.workspace.id,
                            &params.workflow.name,
                            key,
                            policy.ttl_ms,
                            policy.max_turns,
                        )
                        .await?;
                    let summary = if policy.compact {
                        params
                            .store
                            .load_conversation_summary(
                                &params.workspace.id,
                                &params.workflow.name,
                                key,
                            )
                            .await?
                    } else {
                        None
                    };
                    Some(ConversationContext {
                        key: key.clone(),
                        owner_workflow: params.workflow.name.clone(),
                        max_chars: policy.max_chars,
                        turns: rows.into_iter().map(|r| r.into_view()).collect(),
                        summary,
                        compact: policy.compact,
                    })
                }
            }
        }
    };

    let step_index_map: HashMap<String, usize> = params
        .workflow
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let (run_timezone, run_now) = if let Some(meta) = replayed_meta {
        (meta.run_timezone, meta.run_now)
    } else {
        let pair = match crate::registry::connections::current_run_time() {
            Some(rt) => rt,
            None => {
                let disk_ws = crate::config::workspace::load_workspace_config(ws_path).ok();
                let tz = match disk_ws {
                    Some(cfg) => cfg.timezone,
                    None => params.registry.workspace_config().await.timezone,
                };
                crate::config::workspace::capture_run_time_metadata(Some(&tz))
            }
        };
        if !is_recovering {
            journal
                .record_run_meta(&RunMetaPayload {
                    run_timezone: pair.0.clone(),
                    run_now: pair.1.clone(),
                    conversation: active_conversation.clone(),
                })
                .await;
        }
        pair
    };

    let (initial_cursor, initial_last_output, seeded_steps, seeded_meta, seeded_state) =
        match loaded_rerun_seed {
            Some(s) => (
                s.start_cursor,
                s.last_output,
                s.steps,
                s.step_meta,
                s.state,
            ),
            None => (0, None, Default::default(), Default::default(), Default::default()),
        };
    let ctx = RunContext {
        input: resolved_input,
        steps: seeded_steps,
        step_meta: seeded_meta,
        state: seeded_state,
        run_timezone: run_timezone.clone(),
        run_now: run_now.clone(),
        actor: Some(resolved_actor.clone()),
        conversation: active_conversation.clone(),
        ..RunContext::default()
    };

    let state_run_id = run.trace_id.clone();
    let state_workspace_id = run.workspace_id.clone();
    let state_wf_name = run.workflow_name.clone();
    let state_origin = Some(run.origin.clone());
    let defer_patrol_jsonl = !in_sandbox
        && state_origin.as_ref().is_some_and(|o| o.kind == "schedule")
        && params.parent_trace_id.is_none()
        && should_skip_empty_patrol_trace_logs(params.resolver.marklet_home());
    let inherited_evo = crate::evolution::tools::current_evolution_run_ctx();
    let supervisor_weak = options
        .supervisor
        .or_else(crate::supervisor::current_inline_supervisor_weak)
        .or_else(|| inherited_evo.as_ref().and_then(|c| c.supervisor.clone()));
    let llm_factory = options
        .llm_factory
        .or_else(crate::llm::current_llm_factory)
        .or_else(|| inherited_evo.as_ref().and_then(|c| c.llm_factory.clone()));
    let evo_ctx = crate::evolution::tools::EvolutionRunContext {
        workspace: params.workspace.clone(),
        workflow_name: params.workflow.name.clone(),
        workflow_is_builtin: params.workflow.is_builtin,
        workflow_model: params.workflow.model.clone(),
        run_input: ctx.input.clone(),
        models: params.models.clone(),
        default_model: params.default_model.clone(),
        registry: params.registry.clone(),
        resolver: params.resolver.clone(),
        redactor: params.redactor.clone(),
        store: params.store.clone(),
        approval_broker: params.approval_broker.clone(),
        events_tx: params.events_tx.clone(),
        approval_timeout_ms: params.approval_timeout_ms,
        trace_id: run.trace_id.clone(),
        supervisor: supervisor_weak,
        llm_factory: llm_factory.clone(),
    };
    let run_future = Box::pin(execute_workflow_steps_loop(
        &params,
        run,
        ctx,
        initial_cursor,
        initial_last_output,
        &step_index_map,
        ws_path,
        run_start,
        &timed_out,
        timeout_label.as_deref(),
        &watchdog_handle,
        in_sandbox,
        &journal,
    ));

    let mut state = crate::registry::connections::current_run_state().unwrap_or_else(|| {
        crate::registry::connections::RunTaskState {
            source_scope: crate::registry::connections::SourceScope::new_root(),
            run_sources: Some(Arc::new(std::sync::Mutex::new(Vec::new()))),
            allowed_search_urls: Some(Arc::new(std::sync::Mutex::new(
                std::collections::HashSet::new(),
            ))),
            ..Default::default()
        }
    });
    if state.run_sources.is_none() {
        state.run_sources = Some(Arc::new(std::sync::Mutex::new(Vec::new())));
    }
    if state.allowed_search_urls.is_none() {
        state.allowed_search_urls = Some(Arc::new(std::sync::Mutex::new(
            std::collections::HashSet::new(),
        )));
    }
    if state.run_timezone.is_empty() {
        state.run_timezone = run_timezone;
    }
    if state.run_now.is_empty() {
        state.run_now = run_now;
    }
    state.run_id = state_run_id;
    state.workspace_id = state_workspace_id;
    state.workflow_name = state_wf_name;
    state.origin = state_origin;
    state.actor = Some(resolved_actor);
    state.conversation = active_conversation;
    state.test_mode = state.test_mode || current_test_sandbox().is_some();
    state.deferred_trace_steps =
        defer_patrol_jsonl.then(|| Arc::new(std::sync::Mutex::new(Vec::new())));
    let run_store = params.store.clone();
    let lease_meta = RunLeaseMeta {
        executor_id: options.executor_id,
        lease_ttl_ms: options.lease_ttl_ms,
    };
    let active_events_tx = Some(params.events_tx.clone());
    let scoped_fut = crate::engine::approval::ACTIVE_RUN_EVENTS_TX.scope(
        active_events_tx,
        crate::evolution::tools::ACTIVE_EVOLUTION_RUN_CTX.scope(
            evo_ctx,
            ACTIVE_LEASE_META.scope(
                lease_meta,
                crate::registry::connections::ACTIVE_RUN_STORE.scope(
                    run_store,
                    crate::registry::connections::ACTIVE_RUN_STATE.scope(state, run_future),
                ),
            ),
        ),
    );
    if let Some(factory) = llm_factory {
        crate::llm::ACTIVE_LLM_FACTORY
            .scope(factory, scoped_fut)
            .await
    } else {
        scoped_fut.await
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_workflow_steps_loop(
    params: &ExecuteRunParams,
    mut run: RunRecord,
    mut ctx: RunContext,
    initial_cursor: usize,
    initial_last_output: Option<String>,
    step_index_map: &HashMap<String, usize>,
    ws_path: &Path,
    run_start: Instant,
    timed_out: &Arc<AtomicBool>,
    timeout_label: Option<&str>,
    watchdog_handle: &Option<tokio::task::JoinHandle<()>>,
    in_sandbox: bool,
    journal: &Arc<RunJournalSession>,
) -> Result<RunRecord, String> {
    let mut cursor: usize = initial_cursor;
    let mut executed_steps: usize = 0;
    let mut last_output: Option<String> = initial_last_output;
    let mut run_error: Option<String> = None;
    let mut terminal_status = RunStatus::Completed;

    if let Err(msg) = crate::config::actors::check_actor_allowed(
        &params.workflow.allowed_actors,
        &run.actor,
    ) {
        terminal_status = RunStatus::Failed;
        run_error = Some(msg);
    }

    if run_error.is_none() {
        if let Err(msg) = params
            .registry
            .check_workflow_tool_visibility(&params.workflow)
        {
            terminal_status = RunStatus::Failed;
            run_error = Some(msg);
        }
    }

    if run_error.is_none() {
        if let Some(eb) = current_eval_sandbox() {
            if let Err(msg) = eb.check_token_cap() {
                terminal_status = RunStatus::Failed;
                run_error = Some(msg);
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
                    terminal_status = RunStatus::Failed;
                    run_error = Some(msg);
                }
            }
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
            match execute_parallel_group_step(
                &params,
                &mut run,
                ws_path,
                &mut ctx,
                &step_index_map,
                cursor,
                &mut executed_steps,
                &mut last_output,
                &timed_out,
                timeout_label.as_deref(),
                group_name,
                journal,
            )
            .await?
            {
                ParallelGroupDisposition::ContinueTo(idx) => {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    cursor = idx;
                    continue;
                }
                ParallelGroupDisposition::BreakSuccess => {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    break;
                }
                ParallelGroupDisposition::Terminate(st, err) => {
                    terminal_status = st;
                    run_error = err;
                    break;
                }
            }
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
            current_eval_sandbox()
                .and_then(|eb| eb.model_override.clone())
                .or_else(|| {
                    resolve_step_llm_model(
                        step_def,
                        &params.workflow,
                        params.default_model.as_deref(),
                    )
                    .map(str::to_string)
                })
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
        let skip_store_and_events = match journal.match_existing_step(step_idx, &step_def.id) {
            ExistingStepMatch::AlreadyTerminal { id } => {
                step_record.id = id;
                true
            }
            ExistingStepMatch::ReplaceInPlace { id } => {
                step_record.id = id;
                false
            }
            ExistingStepMatch::InsertNew => {
                let _ = params.events_tx.send(RunEvent::StepStarted {
                    trace_id: run.trace_id.clone(),
                    session_id: run.session_id.clone(),
                    step_id: step_def.id.clone(),
                    step_type: step_record.step_type.clone(),
                    step_index: step_idx,
                });
                step_record.id = params.store.insert_step(&step_record).await?;
                false
            }
        };

        let mut next_cursor: Option<usize> = None;
        let mut should_terminate = false;

        if let Some(max_visits) = step_def.max_visits {
            if visit_count > max_visits {
                match handle_loop_budget_exceeded(
                    &params,
                    &run,
                    ws_path,
                    &mut ctx,
                    step_def,
                    &step_index_map,
                    visit_count,
                    max_visits,
                    step_timer,
                    &mut step_record,
                )
                .await?
                {
                    LoopBudgetDisposition::Jump(idx) => {
                        cursor = idx;
                        continue;
                    }
                    LoopBudgetDisposition::TerminateSuccess => break,
                    LoopBudgetDisposition::Failed(err) => {
                        terminal_status = RunStatus::Failed;
                        run_error = Some(err);
                        break;
                    }
                }
            }
        }

        let mut child_meta: Option<(String, String)> = None;

        if matches!(step_def.step_type, StepType::Branch | StepType::End) {
            if !skip_store_and_events && journal.is_replaying_before_live() {
                journal
                    .mark_recovery_point(&step_def.id, step_idx, true)
                    .await;
                let _ = params
                    .store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
            }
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
            )
            .await;
            if step_record.status != RunStatus::Completed {
                terminal_status = step_record.status;
                run_error = step_record.error.clone();
            }
        } else {
            let pos_ctx = StepPositionContext {
                step_index: step_idx,
                step_id: step_def.id.clone(),
                parallel_group: None,
                visit_num: visit_count,
                item_idx: None,
            };
            let out = Box::pin(execute_action_step_core(
                &params,
                &run,
                step_def,
                &ctx,
                model_name.as_deref(),
                step_idx,
                journal,
                &pos_ctx,
            ))
            .await;
            let (cm, aborted_opt, _, _) = apply_action_outcome_to_record(
                &mut run,
                &mut step_record,
                &mut ctx,
                &mut last_output,
                &step_def.id,
                visit_count,
                params.workflow.max_context_chars,
                out,
            );
            child_meta = cm;
            if let Some((abort_st, abort_err)) = aborted_opt {
                terminal_status = abort_st;
                run_error = abort_err;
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

        record_and_publish_step_finish(
            &params,
            &run,
            ws_path,
            &mut ctx,
            &step_def.id,
            &step_record,
            child_meta.as_ref(),
            skip_store_and_events,
        )
        .await?;
        if !skip_store_and_events {
            journal.persist_active_exec_ms().await;
        }

        // Aborted runs (Rejected / Cancelled / workflow timeout / fatal recovery errors) never route `on_error`.
        if matches!(step_record.status, RunStatus::Rejected | RunStatus::Cancelled)
            || timed_out.load(Ordering::SeqCst)
            || step_record
                .error
                .as_deref()
                .is_some_and(is_recovery_fatal_error)
        {
            break;
        }

        if step_record.status != RunStatus::Completed {
            match resolve_on_error_routing(
                step_def,
                step_record.status,
                step_record.error.clone(),
                &step_index_map,
            ) {
                OnErrorDisposition::TerminateSuccess => {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    break;
                }
                OnErrorDisposition::ContinueTo(idx) => {
                    terminal_status = RunStatus::Completed;
                    run_error = None;
                    cursor = idx;
                    continue;
                }
                OnErrorDisposition::Fail(st, err) => {
                    terminal_status = st;
                    run_error = err;
                    break;
                }
            }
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

    if terminal_status == RunStatus::Completed && run_error.is_none() {
        if let Some((div_err, stale_aprs)) = journal.check_unconsumed_pending_waits() {
            for apr in stale_aprs {
                params
                    .approval_broker
                    .expire_diverged_approval(apr, &div_err)
                    .await;
            }
            let now = Utc::now().to_rfc3339();
            let _ = params
                .store
                .expire_pending_human_inputs_for_trace(&run.trace_id, "expired", &now)
                .await;
            terminal_status = RunStatus::Failed;
            run_error = Some(div_err);
        }
    }

    if run_error.as_deref().is_some_and(is_recovery_fatal_error) {
        let err_str = run_error.clone().unwrap_or_default();
        if let Ok(pending_aprs) = params
            .store
            .list_pending_approvals_with_position_for_trace(&run.trace_id)
            .await
        {
            for (apr, _) in pending_aprs {
                params
                    .approval_broker
                    .expire_diverged_approval(apr, &err_str)
                    .await;
            }
        }
        let now = Utc::now().to_rfc3339();
        let _ = params
            .store
            .expire_pending_human_inputs_for_trace(&run.trace_id, "expired", &now)
            .await;
    }

    let final_output = last_output.map(|o| params.redactor.redact_str(&o));
    if terminal_status == RunStatus::Completed {
        if let Some(schema) = &params.workflow.output_schema {
            if let Some(err_msg) = validate_workflow_output_contract(schema, &final_output) {
                terminal_status = RunStatus::Failed;
                run_error = Some(err_msg);
            }
        }
    }

    run.status = terminal_status;
    run.final_output = final_output;
    run.error = run_error.map(|e| params.redactor.redact_str(&e));
    run.latency_ms = if journal.is_recovering {
        DateTime::parse_from_rfc3339(&run.started_at)
            .map(|dt| (Utc::now() - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
            .unwrap_or_else(|_| run_start.elapsed().as_millis() as u64)
    } else {
        run_start.elapsed().as_millis() as u64
    };
    run.finished_at = Some(Utc::now().to_rfc3339());
    journal.persist_active_exec_ms().await;
    if let Ok(Some(latest)) = params.store.get_run_record(&run.trace_id).await {
        run.recovery_events = latest.recovery_events;
    }

    if params.depth == 0 {
        capture_sandbox_root_context(&run, &ctx);
    }

    if run.status == RunStatus::Completed
        && let Some(raw_key) = params.conversation_key.as_deref()
        && let Some(policy) = &params.workflow.conversation
    {
        let key = raw_key.trim();
        if !key.is_empty() {
            let turn_output = build_turn_output_json(
                params.workflow.output_schema.as_ref(),
                run.final_output.as_deref(),
                &params.redactor,
            );
            let created_at = Utc::now().to_rfc3339();
            if let Some(sb) = current_test_sandbox() {
                sb.append_conversation_turn(
                    &params.workflow.name,
                    key,
                    &run.trace_id,
                    &run.actor.id,
                    &run.input_json,
                    &turn_output,
                    &created_at,
                    policy.max_turns,
                    params.depth == 0,
                );
            } else if let Some(eb) = current_eval_sandbox() {
                eb.append_conversation_turn(
                    &params.workflow.name,
                    key,
                    &run.trace_id,
                    &run.actor.id,
                    &run.input_json,
                    &turn_output,
                    &created_at,
                    policy.max_turns,
                );
            } else {
                params
                    .store
                    .append_conversation_turn(
                        &run.workspace_id,
                        &params.workflow.name,
                        key,
                        &run.trace_id,
                        &run.actor.id,
                        &run.input_json,
                        &turn_output,
                        &created_at,
                        policy.max_turns,
                    )
                    .await?;
            }
        }
    }

    params.store.finish_run(&run).await?;
    if params.parent_trace_id.is_none() {
        let _ = params.store.delete_run_tree_journal(&run.trace_id).await;
    }
    let autorun_outcome = if !in_sandbox {
        params
            .store
            .apply_run_terminal_autorun_transition(&run)
            .await
            .unwrap_or_default()
    } else {
        Default::default()
    };
    if let Some(buf) = crate::registry::connections::current_run_state()
        .filter(|s| s.run_id == run.trace_id)
        .and_then(|s| s.deferred_trace_steps)
    {
        flush_deferred_patrol_traces(buf, params, &run, ws_path).await;
    }
    let _ = params.events_tx.send(RunEvent::RunFinished {
        run: run.clone(),
        autorun_streak: autorun_outcome.streak_transition,
    });
    if let Some(state) = autorun_outcome.state_changed {
        let _ = params.events_tx.send(RunEvent::AutorunStateChanged {
            workspace_id: run.workspace_id.clone(),
            workflow_name: run.workflow_name.clone(),
            state,
        });
    }

    Ok(run)
}

#[inline(never)]
async fn flush_deferred_patrol_traces(
    buf: Arc<std::sync::Mutex<Vec<crate::engine::events::StepExecutionRecord>>>,
    params: &ExecuteRunParams,
    run: &RunRecord,
    ws_path: &Path,
) {
    let buffered_steps = buf
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default();
    if buffered_steps.is_empty() {
        return;
    }
    let non_empty = run.status != RunStatus::Completed
        || run.total_tokens.total_tokens > 0
        || buffered_steps.iter().any(|s| {
            s.status != RunStatus::Completed
                || s.token_usage.total_tokens > 0
                || s.tool_calls.iter().any(|tc| tc.child_trace_id.is_some())
        })
        || params
            .store
            .has_child_runs(&run.trace_id)
            .await
            .unwrap_or(false);
    if non_empty {
        let _ = crate::store::trace_jsonl::append_step_traces_async(
            ws_path.to_path_buf(),
            run.workflow_name.clone(),
            run.session_id.clone(),
            buffered_steps,
            params.redactor.as_ref().clone(),
        )
        .await;
    }
}

fn validate_workflow_output_contract(
    schema: &Value,
    final_output: &Option<String>,
) -> Option<String> {
    let candidate = final_output.as_deref().unwrap_or("");
    let parsed = match serde_json::from_str::<Value>(candidate) {
        Ok(val) => val,
        Err(err) => {
            return Some(format!(
                "output_schema_violation: final output is not valid JSON ({err})"
            ));
        }
    };
    let validator = match crate::config::schema_cache::cached_validator(schema) {
        Ok(v) => v,
        Err(err) => {
            return Some(format!(
                "output_schema_violation: invalid workflow output_schema ({err})"
            ));
        }
    };
    let errors: Vec<String> = validator
        .iter_errors(&parsed)
        .map(|e| format!("{} ({})", e, e.instance_path()))
        .collect();
    if errors.is_empty() {
        None
    } else {
        Some(format!("output_schema_violation: {}", errors.join("; ")))
    }
}

fn capture_sandbox_root_context(run: &RunRecord, ctx: &RunContext) {
    let Some(sb) = current_test_sandbox() else {
        return;
    };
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
        if let Some(meta) = ctx.step_meta.get(step_id) {
            entry.insert("meta".to_string(), meta.clone());
        }
        steps_map.insert(step_id.clone(), Value::Object(entry));
    }
    let output_val = match &run.final_output {
        Some(raw) => {
            serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.clone()))
        }
        None => Value::Null,
    };
    sb.set_captured_root_context(serde_json::json!({
        "input": ctx.input.clone(),
        "state": Value::Object(ctx.state.clone()),
        "steps": Value::Object(steps_map),
        "output": output_val,
        "run": {
            "timezone": ctx.effective_run_timezone(),
            "now": ctx.effective_run_now(),
            "actor": ctx.effective_actor(),
        },
    }));
}
