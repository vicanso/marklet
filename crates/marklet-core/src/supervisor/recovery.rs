use std::sync::Arc;

use chrono::{Duration as ChronoDuration, Utc};
use tokio_util::sync::CancellationToken;

use crate::config::workflow::{ParsedWorkflow, StepType};
use crate::engine::conversation::QueuedRunTicket;
use crate::engine::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use crate::engine::recovery::check_tree_in_flight_side_effects;
use crate::engine::runner::{
    execute_workflow_run_with_options, RecoveryLaunchContext, RunExecutionOptions,
};
use crate::evolution::resolve_evolution_chat_model;
use crate::store::turso::ExpiredRunRecord;

use super::host::{HostWorkspaceSnapshot, WorkflowPrepareMode};
use super::{
    build_execute_params, finalize_supervised_run_task, maybe_discard_unpromoted_candidate,
    spawn_evolution_event_forwarder, ActiveCancelGuard, EvolutionForwarderConfig, RunSupervisor,
};

/// Summary counters returned by `RunSupervisor::adopt_expired_runs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoverySweepReport {
    pub adopted_active: usize,
    pub adopted_queued: usize,
    pub failed_interrupted: usize,
}

enum AdoptDisposition {
    AdoptedActive,
    AdoptedQueued,
    FailedInterrupted,
    Skipped,
}

async fn emit_failed_recovery_run(
    sup: &Arc<RunSupervisor>,
    failed_run: RunRecord,
    apply_autorun: bool,
) {
    let autorun_outcome = if apply_autorun {
        sup.store()
            .apply_run_terminal_autorun_transition(&failed_run)
            .await
            .unwrap_or_default()
    } else {
        Default::default()
    };
    sup.host().on_run_finished(&failed_run).await;
    let _ = sup.events_sender().send(RunEvent::RunFinished {
        run: failed_run.clone(),
        autorun_streak: autorun_outcome.streak_transition,
    });
    if let Some(state) = autorun_outcome.state_changed {
        let _ = sup.events_sender().send(RunEvent::AutorunStateChanged {
            workspace_id: failed_run.workspace_id,
            workflow_name: failed_run.workflow_name,
            state,
        });
    }
}

async fn fail_recovered_run(
    sup: &Arc<RunSupervisor>,
    trace_id: &str,
    err_msg: &str,
    decided_by: &str,
    now_rfc3339: &str,
    apply_autorun: bool,
) -> AdoptDisposition {
    if let Ok(Some(failed)) = sup
        .store()
        .fail_run_tree_interrupted(trace_id, err_msg, decided_by, now_rfc3339)
        .await
    {
        maybe_discard_unpromoted_candidate(
            sup.store(),
            sup.marklet_home(),
            &failed.workspace_id,
            &failed.input_json,
        )
        .await;
        emit_failed_recovery_run(sup, failed, apply_autorun).await;
        return AdoptDisposition::FailedInterrupted;
    }
    AdoptDisposition::Skipped
}

/// Only built-in workflows that declare LLM steps require an optimizer chat model during recovery.
/// Tool-only built-ins such as `builtin.revert_workflow` recover cleanly with zero configured models.
async fn hydrate_recovered_builtin_model(
    sup: &Arc<RunSupervisor>,
    trace_id: &str,
    input_json: &serde_json::Value,
    snapshot: &HostWorkspaceSnapshot,
    workflow: &mut ParsedWorkflow,
) {
    if !workflow.is_builtin || workflow.model.is_some() {
        return;
    }
    if !workflow.steps.iter().any(|s| s.step_type == StepType::Llm) {
        return;
    }
    if let Ok(Some(detail)) = sup.store().get_run_detail(trace_id).await
        && let Some(prev_model) = detail
            .steps
            .iter()
            .rev()
            .filter_map(|s| s.model.as_deref().map(str::trim))
            .find(|m| !m.is_empty() && snapshot.models.contains_key(*m))
    {
        workflow.model = Some(prev_model.to_string());
        return;
    }
    workflow.model = resolve_evolution_chat_model(
        None,
        snapshot.default_model.as_deref(),
        &snapshot.models,
        &snapshot.resolver,
        Some(std::path::Path::new(&snapshot.workspace.path)),
        input_json.get("target_workflow").and_then(|v| v.as_str()),
        "`model`",
    )
    .ok();
}

async fn adopt_single_run(
    sup: &Arc<RunSupervisor>,
    item: ExpiredRunRecord,
    executor_id: &str,
    lease_ttl_ms: u64,
    now_rfc3339: &str,
) -> AdoptDisposition {
    let trace_id = item.run.trace_id.clone();
    if sup.is_run_active(&trace_id) {
        return AdoptDisposition::Skipped;
    }
    let was_queued = item.run.status == RunStatus::Queued;
    let in_flight_side_effect = if !was_queued {
        match check_tree_in_flight_side_effects(sup.store(), &trace_id).await {
            Ok(found) => found,
            Err(err) => {
                tracing::warn!(
                    "Failed to inspect journal for interrupted run `{trace_id}`: {err}"
                );
                return AdoptDisposition::Skipped;
            }
        }
    } else {
        None
    };

    let new_exp = (Utc::now() + ChronoDuration::milliseconds(lease_ttl_ms as i64)).to_rfc3339();
    let claimed = sup
        .store()
        .claim_run_tree_lease(&trace_id, executor_id, &new_exp, now_rfc3339)
        .await
        .unwrap_or(false);
    if !claimed {
        return AdoptDisposition::Skipped;
    }

    if let Some((tool_name, pos_key)) = in_flight_side_effect {
        if tool_name == "candidate.promote"
            && crate::config::workflow::is_builtin_workflow_name(&item.run.workflow_name)
            && let Some(cand_id) = item
                .run
                .input_json
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            && let Ok(det) = crate::evolution::get_candidate(
                sup.store(),
                sup.marklet_home(),
                &item.run.workspace_id,
                cand_id,
            )
            .await
            && det.status == crate::evolution::CandidateStatus::Promoted
        {
            sup.host()
                .on_candidate_promoted(&item.run.workspace_id)
                .await;
        }
        let err_msg = format!(
            "interrupted_side_effect_unknown: `{tool_name}` was running when the engine stopped (at {pos_key})"
        );
        return fail_recovered_run(
            sup,
            &trace_id,
            &err_msg,
            "system:interrupted",
            now_rfc3339,
            true,
        )
        .await;
    }

    let snapshot = match sup
        .host()
        .load_workspace_snapshot(&item.run.workspace_id)
        .await
    {
        Ok(s) => s,
        Err(err) => {
            let err_msg = format!("replay_diverged: {err}");
            return fail_recovered_run(
                sup,
                &trace_id,
                &err_msg,
                "system:interrupted",
                now_rfc3339,
                true,
            )
            .await;
        }
    };

    let mut workflow = match sup
        .host()
        .prepare_workflow(
            &item.run.workspace_id,
            &item.run.workflow_name,
            WorkflowPrepareMode::Recovery,
        )
        .await
    {
        Ok(wf) => wf,
        Err(err) => {
            let err_msg = if was_queued {
                format!("replay_diverged: workflow cannot be resolved while queued: {err}")
            } else {
                format!("replay_diverged: workflow cannot be resolved for recovery: {err}")
            };
            return fail_recovered_run(
                sup,
                &trace_id,
                &err_msg,
                "system:interrupted",
                now_rfc3339,
                true,
            )
            .await;
        }
    };

    hydrate_recovered_builtin_model(sup, &trace_id, &item.run.input_json, &snapshot, &mut workflow)
        .await;

    let queued_ticket = if let Some(ref conv_key) = item.run.conversation_key {
        if workflow.conversation.is_some() {
            match sup.store().conversation_coordinator().try_enqueue(
                &snapshot.workspace.id,
                &workflow.name,
                conv_key,
            ) {
                Ok(ticket) => Some(QueuedRunTicket {
                    ticket,
                    already_inserted: true,
                    started_at: Some(item.run.started_at.clone()),
                }),
                Err(err) => {
                    let err_msg = if was_queued {
                        format!("replay_diverged: failed to re-enqueue conversation run: {err}")
                    } else {
                        format!(
                            "replay_diverged: failed to re-acquire conversation lock during recovery: {err}"
                        )
                    };
                    return fail_recovered_run(
                        sup,
                        &trace_id,
                        &err_msg,
                        "system:interrupted",
                        now_rfc3339,
                        true,
                    )
                    .await;
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let cancel_token = CancellationToken::new();
    sup.register_active_cancel(&trace_id, cancel_token.clone());

    let recovery = if !was_queued {
        Some(RecoveryLaunchContext {
            previous_status: item.run.status.as_str().to_string(),
            reason: "daemon_restart".to_string(),
            initial_active_exec_ms: item.active_exec_ms,
            started_at: item.run.started_at.clone(),
        })
    } else if queued_ticket.is_none() {
        Some(RecoveryLaunchContext {
            previous_status: "queued".to_string(),
            reason: "daemon_restart".to_string(),
            initial_active_exec_ms: 0,
            started_at: item.run.started_at.clone(),
        })
    } else {
        None
    };

    let candidate_id = if workflow.is_builtin {
        item.run
            .input_json
            .get("candidate_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };

    let (exec_events_tx, fwd_bundle) = if workflow.is_builtin && candidate_id.is_some() {
        let fwd_cfg = EvolutionForwarderConfig {
            workspace_id: snapshot.workspace.id.clone(),
            candidate_id,
            is_query: false,
            notify_chat: None,
            suppress_run_started: !was_queued,
        };
        let (tx, h, handled) =
            spawn_evolution_event_forwarder(sup, trace_id.clone(), fwd_cfg.clone());
        (tx, Some((fwd_cfg, h, handled)))
    } else {
        (sup.events_sender().clone(), None)
    };

    let conv_key_for_exec = if queued_ticket.is_some() {
        item.run.conversation_key.clone()
    } else {
        None
    };
    let fallback_ws_id = item.run.workspace_id.clone();
    let fallback_input = item.run.input_json.clone();
    let persisted_started_at = Some(item.run.started_at.clone());
    let params = build_execute_params(
        sup,
        &snapshot,
        workflow,
        item.run.input_json,
        item.run.source,
        Some(item.run.actor),
        conv_key_for_exec,
        trace_id.clone(),
        item.run.session_id,
        None,
        Some(cancel_token),
        0,
        None,
        exec_events_tx,
    );
    let exec_opts = RunExecutionOptions {
        executor_id: Some(executor_id.to_string()),
        lease_ttl_ms: Some(lease_ttl_ms),
        recovery,
        already_inserted: true,
        rerun_seed: None,
        supervisor: Some(Arc::downgrade(sup)),
        llm_factory: Some(sup.llm_factory().clone()),
        parent_inheritance: None,
        reference_now_utc: None,
        persisted_started_at,
    };

    let sup_c = sup.clone();
    let trace_c = trace_id.clone();
    let origin = Some(RunOrigin {
        kind: item.run.origin.kind,
        trigger_id: item.run.origin.trigger_id,
        catch_up: item.run.origin.catch_up,
    });
    tokio::spawn(async move {
        let _cancel_guard = ActiveCancelGuard::new(sup_c.clone(), trace_c.clone());
        let res = execute_workflow_run_with_options(params, origin, queued_ticket, exec_opts).await;
        let _ = finalize_supervised_run_task(
            &sup_c,
            &trace_c,
            &fallback_ws_id,
            &fallback_input,
            fwd_bundle,
            res,
        )
        .await;
    });

    if was_queued {
        AdoptDisposition::AdoptedQueued
    } else {
        AdoptDisposition::AdoptedActive
    }
}

pub(crate) async fn adopt_expired_runs_impl(sup: &Arc<RunSupervisor>) -> RecoverySweepReport {
    let mut report = RecoverySweepReport::default();
    if sup.is_shutting_down() {
        return report;
    }
    let Some(executor_id) = sup.host().lease_policy().executor_id().map(str::to_string) else {
        return report;
    };
    let Some(lease_ttl_ms) = sup.host().lease_policy().lease_ttl_ms() else {
        return report;
    };
    if sup.host().lease_policy().is_ephemeral() {
        return report;
    }

    let now = Utc::now().to_rfc3339();
    let expired = match sup.store().list_expired_top_level_runs(&now).await {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!("Run Recovery expired-lease scan failed: {err}");
            return report;
        }
    };
    if expired.is_empty() {
        return report;
    }

    let mut active_or_paused = Vec::new();
    let mut queued = Vec::new();

    for item in expired {
        if sup.is_shutting_down() {
            return report;
        }
        let is_cli_direct = item
            .executor_id
            .as_deref()
            .is_some_and(|id| id.starts_with("cli-direct:"))
            || item.run.source == "cli-direct";
        let is_eval = item.run.origin.is_eval() || item.run.source == "eval";
        let is_legacy = item.executor_id.is_none();

        if is_cli_direct || is_eval || is_legacy {
            let trace_id = item.run.trace_id.clone();
            if sup.is_run_active(&trace_id) {
                continue;
            }
            let new_exp =
                (Utc::now() + ChronoDuration::milliseconds(lease_ttl_ms as i64)).to_rfc3339();
            let claimed = sup
                .store()
                .claim_run_tree_lease(&trace_id, &executor_id, &new_exp, &now)
                .await
                .unwrap_or(false);
            if !claimed {
                continue;
            }
            let (err_msg, decided_by) = if is_cli_direct {
                (
                    "cli_direct_interrupted: Offline CLI run stopped before completing and cannot be recovered by the daemon",
                    "system:interrupted",
                )
            } else if is_eval {
                (
                    "eval_interrupted: Eval run interrupted before completing",
                    "system:interrupted",
                )
            } else {
                (
                    "Interrupted before run recovery was enabled",
                    "system:restart",
                )
            };
            if matches!(
                fail_recovered_run(sup, &trace_id, err_msg, decided_by, &now, false).await,
                AdoptDisposition::FailedInterrupted
            ) {
                report.failed_interrupted += 1;
            }
            continue;
        }

        if item.run.status == RunStatus::Queued {
            queued.push(item);
        } else {
            active_or_paused.push(item);
        }
    }

    for item in active_or_paused {
        if sup.is_shutting_down() {
            return report;
        }
        match adopt_single_run(sup, item, &executor_id, lease_ttl_ms, &now).await {
            AdoptDisposition::AdoptedActive => report.adopted_active += 1,
            AdoptDisposition::AdoptedQueued => report.adopted_queued += 1,
            AdoptDisposition::FailedInterrupted => report.failed_interrupted += 1,
            AdoptDisposition::Skipped => {}
        }
    }

    for item in queued {
        if sup.is_shutting_down() {
            return report;
        }
        match adopt_single_run(sup, item, &executor_id, lease_ttl_ms, &now).await {
            AdoptDisposition::AdoptedActive => report.adopted_active += 1,
            AdoptDisposition::AdoptedQueued => report.adopted_queued += 1,
            AdoptDisposition::FailedInterrupted => report.failed_interrupted += 1,
            AdoptDisposition::Skipped => {}
        }
    }

    report
}
