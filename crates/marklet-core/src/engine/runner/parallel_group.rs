use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures::future::join_all;
use tokio_util::sync::CancellationToken;

use crate::config::template::RunContext;
use crate::config::workflow::{StepDefinition, StepType};

use super::super::events::{RunEvent, RunRecord, RunStatus, StepExecutionRecord};
use super::super::journal::{ExistingStepMatch, RunJournalSession, StepPositionContext};
use super::super::recovery::is_recovery_fatal_error;
use super::action_dispatch::execute_action_step_core;
use super::budget_and_input::{
    current_eval_sandbox, is_cancelled, resolve_step_llm_model, ExecuteRunParams,
};
use super::control_and_state::{
    apply_action_outcome_to_record, build_initial_step_record, handle_loop_budget_exceeded,
    record_and_publish_step_finish, resolve_on_error_routing, LoopBudgetDisposition,
    OnErrorDisposition,
};

pub(super) enum ParallelGroupDisposition {
    ContinueTo(usize),
    Terminate(RunStatus, Option<String>),
    BreakSuccess,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_parallel_group_step(
    params: &ExecuteRunParams,
    run: &mut RunRecord,
    ws_path: &Path,
    ctx: &mut RunContext,
    step_index_map: &HashMap<String, usize>,
    cursor: usize,
    executed_steps: &mut usize,
    last_output: &mut Option<String>,
    timed_out: &AtomicBool,
    timeout_label: Option<&str>,
    group_name: String,
    journal: &Arc<RunJournalSession>,
) -> Result<ParallelGroupDisposition, String> {
    let step_def = &params.workflow.steps[cursor];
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
    if *executed_steps + member_count > params.workflow.max_workflow_steps {
        return Ok(ParallelGroupDisposition::Terminate(
            RunStatus::Failed,
            Some(format!(
                "Exceeded max_workflow_steps ({}) — possible cycle",
                params.workflow.max_workflow_steps
            )),
        ));
    }

    // Group loop budget is checked on the first member before starting any member.
    let first_visit = {
        let entry = ctx.step_visits.entry(step_def.id.clone()).or_insert(0);
        *entry += 1;
        *entry
    };
    if let Some(max_visits) = step_def.max_visits {
        if first_visit > max_visits {
            let step_idx = *executed_steps;
            *executed_steps += 1;
            ctx.executed_steps = *executed_steps;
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
            return match handle_loop_budget_exceeded(
                params,
                run,
                ws_path,
                ctx,
                step_def,
                step_index_map,
                first_visit,
                max_visits,
                step_timer,
                &mut step_record,
            )
            .await?
            {
                LoopBudgetDisposition::Jump(idx) => Ok(ParallelGroupDisposition::ContinueTo(idx)),
                LoopBudgetDisposition::TerminateSuccess => {
                    Ok(ParallelGroupDisposition::BreakSuccess)
                }
                LoopBudgetDisposition::Failed(err) => {
                    Ok(ParallelGroupDisposition::Terminate(RunStatus::Failed, Some(err)))
                }
            };
        }
    }

    for m_idx in (cursor + 1)..=end_idx {
        let m_id = &params.workflow.steps[m_idx].id;
        let entry = ctx.step_visits.entry(m_id.clone()).or_insert(0);
        *entry += 1;
    }
    let base_step_idx = *executed_steps;
    *executed_steps += member_count;
    ctx.executed_steps = *executed_steps;

    let mut records: Vec<(usize, &StepDefinition, usize, usize, StepExecutionRecord, bool)> =
        Vec::with_capacity(member_count);
    for offset in 0..member_count {
        let m_idx = cursor + offset;
        let m_def = &params.workflow.steps[m_idx];
        let m_step_idx = base_step_idx + offset;
        let m_visit = ctx.step_visits[&m_def.id];
        let m_model = if m_def.step_type == StepType::Llm {
            current_eval_sandbox()
                .and_then(|eb| eb.model_override.clone())
                .or_else(|| {
                    resolve_step_llm_model(m_def, &params.workflow, params.default_model.as_deref())
                        .map(str::to_string)
                })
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
        let skip_store_and_events = match journal.match_existing_step(m_step_idx, &m_def.id) {
            ExistingStepMatch::AlreadyTerminal { id } => {
                rec.id = id;
                true
            }
            ExistingStepMatch::ReplaceInPlace { id } => {
                rec.id = id;
                false
            }
            ExistingStepMatch::InsertNew => {
                let _ = params.events_tx.send(RunEvent::StepStarted {
                    trace_id: run.trace_id.clone(),
                    session_id: run.session_id.clone(),
                    step_id: m_def.id.clone(),
                    step_type: rec.step_type.clone(),
                    step_index: m_step_idx,
                });
                rec.id = params.store.insert_step(&rec).await?;
                false
            }
        };
        records.push((m_idx, m_def, m_visit, m_step_idx, rec, skip_store_and_events));
    }

    let ctx_ref: &RunContext = &*ctx;
    let run_ref: &RunRecord = &*run;
    let group_cancel = params
        .cancel_token
        .as_ref()
        .map(CancellationToken::child_token)
        .unwrap_or_default();
    let group_params = ExecuteRunParams {
        cancel_token: Some(group_cancel.clone()),
        ..params.clone()
    };
    let group_params_ref = &group_params;
    let group_cancel_ref = &group_cancel;
    let group_name_ref = group_name.as_str();

    let member_futs = records.iter().map(|(_, m_def, m_visit, m_step_idx, rec, _)| {
        let model_opt = rec.model.as_deref();
        let s_idx = *m_step_idx;
        let visit_n = *m_visit;
        let pos_ctx = StepPositionContext {
            step_index: s_idx,
            step_id: m_def.id.clone(),
            parallel_group: Some(group_name_ref.to_string()),
            visit_num: visit_n,
            item_idx: None,
        };
        async move {
            let buf = std::sync::Arc::new(
                crate::registry::connections::BufferedSourceRecorder::new(),
            );
            let out = crate::registry::connections::with_buffered_source_scope(
                buf.clone(),
                async move {
                    let out = Box::pin(execute_action_step_core(
                        group_params_ref,
                        run_ref,
                        m_def,
                        ctx_ref,
                        model_opt,
                        s_idx,
                        journal,
                        &pos_ctx,
                    ))
                    .await;
                    if out.aborted.is_some() {
                        group_cancel_ref.cancel();
                    }
                    out
                },
            )
            .await;
            (out, buf)
        }
    });
    let outcomes = join_all(member_futs).await;

    let mut aborted_group: Option<(RunStatus, Option<String>)> = None;
    let mut first_failed: Option<(&StepDefinition, RunStatus, Option<String>)> = None;

    for ((_, m_def, m_visit, _, mut rec, skip_store_and_events), (mut out, buf)) in
        records.into_iter().zip(outcomes.into_iter())
    {
        let replacements = crate::registry::connections::commit_buffered_sources(&buf);
        if !replacements.is_empty() {
            super::action_dispatch::rewrite_action_outcome_sources(&mut out, &replacements);
        }
        let (child_meta, _, latency_ms, finished_at) = apply_action_outcome_to_record(
            run,
            &mut rec,
            ctx,
            last_output,
            &m_def.id,
            m_visit,
            params.workflow.max_context_chars,
            out,
        );
        rec.latency_ms = latency_ms;
        rec.finished_at = Some(finished_at);

        if timed_out.load(Ordering::SeqCst) && rec.status == RunStatus::Cancelled {
            let label = timeout_label.unwrap_or("configured limit");
            rec.status = RunStatus::Failed;
            rec.error = Some(format!("Workflow timed out after {label}"));
        }

        record_and_publish_step_finish(
            params,
            run,
            ws_path,
            ctx,
            &m_def.id,
            &rec,
            child_meta.as_ref(),
            skip_store_and_events,
        )
        .await?;

        let is_fatal_rec = rec
            .error
            .as_deref()
            .is_some_and(is_recovery_fatal_error);
        if matches!(rec.status, RunStatus::Rejected | RunStatus::Cancelled) || is_fatal_rec {
            let should_override = match (&aborted_group, rec.status) {
                (None, _) => true,
                (Some((RunStatus::Cancelled, _)), RunStatus::Rejected)
                    if !is_cancelled(&params.cancel_token) =>
                {
                    true
                }
                (Some((RunStatus::Cancelled, _)), RunStatus::Failed) if is_fatal_rec => true,
                _ => false,
            };
            if should_override {
                aborted_group = Some((rec.status, rec.error.clone()));
            }
        } else if rec.status != RunStatus::Completed && first_failed.is_none() {
            first_failed = Some((m_def, rec.status, rec.error.clone()));
        }
    }
    journal.persist_active_exec_ms().await;

    if timed_out.load(Ordering::SeqCst) {
        let label = timeout_label.unwrap_or("configured limit");
        return Ok(ParallelGroupDisposition::Terminate(
            RunStatus::Failed,
            Some(format!("Workflow timed out after {label}")),
        ));
    }
    if is_cancelled(&params.cancel_token) {
        return Ok(ParallelGroupDisposition::Terminate(
            RunStatus::Cancelled,
            Some("Cancelled by user".to_string()),
        ));
    }
    if let Some((abort_st, abort_err)) = aborted_group {
        return Ok(ParallelGroupDisposition::Terminate(abort_st, abort_err));
    }
    if let Some((failed_def, failed_status, failed_err)) = first_failed {
        return Ok(
            match resolve_on_error_routing(failed_def, failed_status, failed_err, step_index_map) {
                OnErrorDisposition::TerminateSuccess => ParallelGroupDisposition::BreakSuccess,
                OnErrorDisposition::ContinueTo(idx) => ParallelGroupDisposition::ContinueTo(idx),
                OnErrorDisposition::Fail(st, err) => ParallelGroupDisposition::Terminate(st, err),
            },
        );
    }
    if end_idx + 1 < params.workflow.steps.len() {
        Ok(ParallelGroupDisposition::ContinueTo(end_idx + 1))
    } else {
        Ok(ParallelGroupDisposition::BreakSuccess)
    }
}
