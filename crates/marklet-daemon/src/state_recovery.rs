use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use marklet_core::config::workflow::{
    resolve_builtin_workflow, ParsedWorkflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
};
use marklet_core::engine::conversation::QueuedRunTicket;
use marklet_core::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunDetail, RunEvent,
    RunRecord, RunStatus,
};
use marklet_core::engine::recovery::{
    check_tree_in_flight_side_effects, compute_workflow_definition_hash,
    effective_lease_renew_interval_ms,
};
use marklet_core::engine::runner::{
    execute_workflow_run_with_options, run_candidate_promote_approval_run,
    CandidatePromoteApprovalParams, ExecuteRunParams, RecoveryLaunchContext, RunExecutionOptions,
};
use marklet_core::evolution::{get_candidate, resolve_evolution_chat_model, CandidateStatus};
use marklet_core::store::turso::ExpiredRunRecord;
use tokio_util::sync::CancellationToken;

use crate::{DaemonState, WorkspaceRuntime};

impl DaemonState {
    /// Periodically renews the executor lease on all unfinished runs owned by this daemon.
    pub async fn start_lease_renewer(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._lease_renew_stop.write().await;
            *guard = Some(stop_tx);
        }

        let state_weak = Arc::downgrade(self);
        let renew_ms = effective_lease_renew_interval_ms(self.lease_ttl_ms);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(renew_ms));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = tick.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        if state.is_shutting_down() {
                            break;
                        }
                        let new_exp = (Utc::now()
                            + ChronoDuration::milliseconds(state.lease_ttl_ms as i64))
                        .to_rfc3339();
                        let _ = state
                            .store
                            .renew_executor_leases(&state.executor_id, &new_exp)
                            .await;
                    }
                }
            }
        });
    }

    /// Periodically scans for expired-lease unfinished runs (e.g. crashed `cli-direct` or peer daemon).
    pub async fn start_lease_adoption_sweep(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._lease_adopt_stop.write().await;
            *guard = Some(stop_tx);
        }

        let state_weak = Arc::downgrade(self);
        let sweep_ms = self.lease_ttl_ms.clamp(100, 5_000);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(sweep_ms));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = tick.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        if state.is_shutting_down() {
                            break;
                        }
                        state.adopt_expired_runs().await;
                    }
                }
            }
        });
    }

    /// Scans `runs` for top-level unfinished runs whose executor lease has expired (or is NULL)
    /// and either marks non-recoverable runs failed or adopts and recovers daemon runs via Run Journal replay.
    pub async fn adopt_expired_runs(self: &Arc<Self>) {
        if self.is_shutting_down() {
            return;
        }
        let now = Utc::now().to_rfc3339();
        let expired = match self.store.list_expired_top_level_runs(&now).await {
            Ok(list) => list,
            Err(_) => return,
        };
        if expired.is_empty() {
            return;
        }

        let mut non_recoverable: Vec<ExpiredRunRecord> = Vec::new();
        let mut recoverable_active: Vec<ExpiredRunRecord> = Vec::new();
        let mut recoverable_queued: Vec<ExpiredRunRecord> = Vec::new();

        for item in expired {
            let is_cli_direct = item
                .executor_id
                .as_deref()
                .is_some_and(|e| e.starts_with("cli-direct:"))
                || item.run.source == "cli-direct";
            let is_eval = item.run.origin.is_eval() || item.run.source == "eval";
            let is_legacy = item.executor_id.is_none();

            if is_cli_direct || is_eval || is_legacy {
                non_recoverable.push(item);
            } else if item.run.status == RunStatus::Queued {
                recoverable_queued.push(item);
            } else {
                recoverable_active.push(item);
            }
        }

        for item in non_recoverable {
            if self.is_shutting_down() {
                return;
            }
            self.fail_non_recoverable_expired_run(item).await;
        }

        // Recover active/paused runs BEFORE queued runs so active conversation holders
        // re-acquire their conversation slot ahead of queued FIFO waiters.
        for item in recoverable_active {
            if self.is_shutting_down() {
                return;
            }
            self.adopt_active_or_paused_run(item).await;
        }

        // Re-enqueue queued runs in their original FIFO (`started_at ASC, rowid ASC`) order.
        for item in recoverable_queued {
            if self.is_shutting_down() {
                return;
            }
            self.adopt_queued_run(item).await;
        }
    }

    async fn emit_failed_recovery_run(&self, failed_run: RunRecord, apply_autorun: bool) {
        let autorun_outcome = if apply_autorun {
            self.store
                .apply_run_terminal_autorun_transition(&failed_run)
                .await
                .unwrap_or_default()
        } else {
            Default::default()
        };
        let _ = self.events_tx.send(RunEvent::RunFinished {
            run: failed_run.clone(),
            autorun_streak: autorun_outcome.streak_transition,
        });
        if let Some(st) = autorun_outcome.state_changed {
            let _ = self.events_tx.send(RunEvent::AutorunStateChanged {
                workspace_id: failed_run.workspace_id.clone(),
                workflow_name: failed_run.workflow_name.clone(),
                state: st,
            });
        }
    }

    async fn fail_non_recoverable_expired_run(&self, item: ExpiredRunRecord) {
        let now = Utc::now().to_rfc3339();
        let new_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let claimed = self
            .store
            .claim_run_tree_lease(&item.run.trace_id, &self.executor_id, &new_exp, &now)
            .await
            .unwrap_or(false);
        if !claimed {
            return;
        }

        let is_cli_direct = item
            .executor_id
            .as_deref()
            .is_some_and(|e| e.starts_with("cli-direct:"))
            || item.run.source == "cli-direct";
        let is_eval = item.run.origin.is_eval() || item.run.source == "eval";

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

        if let Ok(Some(failed)) = self
            .store
            .fail_run_tree_interrupted(&item.run.trace_id, err_msg, decided_by, &now)
            .await
        {
            self.emit_failed_recovery_run(failed, false).await;
        }
    }

    async fn adopt_active_or_paused_run(self: &Arc<Self>, item: ExpiredRunRecord) {
        let trace_id = item.run.trace_id.clone();
        if self.running_cancels.read().await.contains_key(&trace_id) {
            return;
        }
        let now = Utc::now().to_rfc3339();
        let new_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let claimed = self
            .store
            .claim_run_tree_lease(&trace_id, &self.executor_id, &new_exp, &now)
            .await
            .unwrap_or(false);
        if !claimed {
            return;
        }

        // Check root + descendant journals for any in-flight side-effecting call.
        match check_tree_in_flight_side_effects(&self.store, &trace_id).await {
            Ok(Some((tool_name, pos_key))) => {
                let err_msg = format!(
                    "interrupted_side_effect_unknown: `{tool_name}` was running when the engine stopped (at {pos_key})"
                );
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(&trace_id, &err_msg, "system:interrupted", &now)
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
            Err(_) => {}
            Ok(None) => {}
        }

        let rt = match self.ensure_runtime(&item.run.workspace_id).await {
            Ok(rt) => rt,
            Err(err) => {
                let err_msg = format!(
                    "replay_diverged: workspace `{}` unavailable during recovery: {err}",
                    item.run.workspace_id
                );
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(&trace_id, &err_msg, "system:interrupted", &now)
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
        };

        let mut workflow = match self
            .resolve_workflow_for_recovery(
                &item.run.workspace_id,
                &item.run.workflow_name,
                &rt,
                true,
                "recovery",
            )
            .await
        {
            Ok(wf) => wf,
            Err(err_msg) => {
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(&trace_id, &err_msg, "system:interrupted", &now)
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
        };

        if item.run.source == "evolve-revert"
            && item.run.workflow_name == BUILTIN_EVOLVE_WORKFLOW_NAME
        {
            self.adopt_evolve_revert_run(item, rt, workflow).await;
            return;
        }

        self.hydrate_recovered_builtin_workflow_model(
            &trace_id,
            &item.run.input_json,
            &rt,
            &mut workflow,
        )
        .await;

        let queued_ticket = if let Some(ref conv_key) = item.run.conversation_key {
            if workflow.conversation.is_some() {
                match self.store.conversation_coordinator().try_enqueue(
                    &rt.workspace.id,
                    &workflow.name,
                    conv_key,
                ) {
                    Ok(ticket) => Some(QueuedRunTicket {
                        ticket,
                        already_inserted: true,
                        started_at: Some(item.run.started_at.clone()),
                    }),
                    Err(err) => {
                        let err_msg = format!(
                            "replay_diverged: failed to re-acquire conversation lock during recovery: {err}"
                        );
                        if let Ok(Some(failed)) = self
                            .store
                            .fail_run_tree_interrupted(
                                &trace_id,
                                &err_msg,
                                "system:interrupted",
                                &now,
                            )
                            .await
                        {
                            self.emit_failed_recovery_run(failed, true).await;
                        }
                        return;
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let recovery = RecoveryLaunchContext {
            previous_status: item.run.status.as_str().to_string(),
            reason: "daemon_restart".to_string(),
            initial_active_exec_ms: item.active_exec_ms,
            started_at: item.run.started_at.clone(),
        };

        let (exec_events_tx, fwd_handle) =
            self.wrap_recovery_events_tx(&workflow, &rt.workspace.id, &item.run.input_json);

        let params = ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id: item.run.session_id.clone(),
            workspace: rt.workspace.clone(),
            workflow,
            input: item.run.input_json.clone(),
            source: item.run.source.clone(),
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: exec_events_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: Some(item.run.actor.clone()),
            conversation_key: if queued_ticket.is_some() {
                item.run.conversation_key.clone()
            } else {
                None
            },
        };

        let origin = Some(item.run.origin.clone());
        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let exec_opts = RunExecutionOptions {
            executor_id: Some(self.executor_id.clone()),
            lease_ttl_ms: Some(self.lease_ttl_ms),
            recovery: Some(recovery),
            already_inserted: true,
            rerun_seed: None,
            evolve_dispatcher: Some(self.evolve_dispatcher()),
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            let res =
                execute_workflow_run_with_options(params, origin, queued_ticket, exec_opts).await;
            if let Some(handle) = fwd_handle {
                let _ = handle.await;
            }
            if let Err(err) = res {
                let fail_now = Utc::now().to_rfc3339();
                let err_msg = if err.starts_with("replay_diverged:")
                    || err.starts_with("interrupted_side_effect_unknown:")
                {
                    err
                } else {
                    format!("replay_diverged: {err}")
                };
                if let Ok(Some(failed)) = state_c
                    .store
                    .fail_run_tree_interrupted(
                        &trace_id_c,
                        &err_msg,
                        "system:interrupted",
                        &fail_now,
                    )
                    .await
                {
                    state_c.emit_failed_recovery_run(failed, true).await;
                }
            }
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });
    }

    async fn adopt_evolve_revert_run(
        self: &Arc<Self>,
        item: ExpiredRunRecord,
        rt: Arc<WorkspaceRuntime>,
        workflow: ParsedWorkflow,
    ) {
        let trace_id = item.run.trace_id.clone();
        let now = Utc::now().to_rfc3339();
        let Some(candidate_id) = item
            .run
            .input_json
            .get("candidate_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            if let Ok(Some(failed)) = self
                .store
                .fail_run_tree_interrupted(
                    &trace_id,
                    "replay_diverged: evolve-revert run missing candidate_id",
                    "system:interrupted",
                    &now,
                )
                .await
            {
                self.emit_failed_recovery_run(failed, true).await;
            }
            return;
        };

        let candidate = match get_candidate(
            &self.store,
            &self.marklet_home,
            &rt.workspace.id,
            &candidate_id,
        )
        .await
        {
            Ok(c) => c,
            Err(err) => {
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(
                        &trace_id,
                        &format!("replay_diverged: revert candidate unavailable: {err}"),
                        "system:interrupted",
                        &now,
                    )
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
        };

        if candidate.status == CandidateStatus::Promoted {
            let mut run = item.run.clone();
            run.status = RunStatus::Completed;
            run.finished_at = Some(now);
            let _ = self.store.finish_run(&run).await;
            let _ = self.reload_after_evolution(&rt.workspace.id).await;
            let _ = self.events_tx.send(RunEvent::RunFinished {
                run,
                autorun_streak: None,
            });
            return;
        }
        if matches!(
            candidate.status,
            CandidateStatus::Discarded | CandidateStatus::Failed
        ) {
            if let Ok(Some(failed)) = self
                .store
                .fail_run_tree_interrupted(
                    &trace_id,
                    "replay_diverged: revert candidate was discarded before promotion",
                    "system:interrupted",
                    &now,
                )
                .await
            {
                self.emit_failed_recovery_run(failed, true).await;
            }
            return;
        }

        let approvals = self
            .store
            .list_all_approvals_with_position_for_trace(&trace_id)
            .await
            .unwrap_or_default();
        let mut rearm_approval = None;
        let mut already_decided_approval = None;
        if let Some((apr, _)) = approvals
            .into_iter()
            .find(|(a, _)| a.tool_name == "candidate.promote")
        {
            if apr.status == ApprovalStatus::Pending {
                rearm_approval = Some(apr);
            } else {
                already_decided_approval = Some(apr);
            }
        }

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let (exec_events_tx, fwd_handle) =
            self.wrap_recovery_events_tx(&workflow, &rt.workspace.id, &item.run.input_json);

        let prev_status = item.run.status.as_str().to_string();
        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let approval_params = CandidatePromoteApprovalParams {
            store: self.store.clone(),
            marklet_home: self.marklet_home.clone(),
            workspace: rt.workspace.clone(),
            redactor: rt.redactor.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: exec_events_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            candidate,
            run: item.run,
            rearm_approval,
            already_decided_approval,
            recovery_info: Some((prev_status, "daemon_restart".to_string())),
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            run_candidate_promote_approval_run(approval_params).await;
            if let Some(handle) = fwd_handle {
                let _ = handle.await;
            }
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });
    }

    async fn adopt_queued_run(self: &Arc<Self>, item: ExpiredRunRecord) {
        let trace_id = item.run.trace_id.clone();
        if self.running_cancels.read().await.contains_key(&trace_id) {
            return;
        }
        let now = Utc::now().to_rfc3339();
        let new_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let claimed = self
            .store
            .claim_run_tree_lease(&trace_id, &self.executor_id, &new_exp, &now)
            .await
            .unwrap_or(false);
        if !claimed {
            return;
        }

        let rt = match self.ensure_runtime(&item.run.workspace_id).await {
            Ok(rt) => rt,
            Err(err) => {
                let err_msg = format!(
                    "replay_diverged: workspace `{}` unavailable during queued run adoption: {err}",
                    item.run.workspace_id
                );
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(&trace_id, &err_msg, "system:interrupted", &now)
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
        };

        let mut workflow = match self
            .resolve_workflow_for_recovery(
                &item.run.workspace_id,
                &item.run.workflow_name,
                &rt,
                false,
                "queued run adoption",
            )
            .await
        {
            Ok(wf) => wf,
            Err(err_msg) => {
                if let Ok(Some(failed)) = self
                    .store
                    .fail_run_tree_interrupted(&trace_id, &err_msg, "system:interrupted", &now)
                    .await
                {
                    self.emit_failed_recovery_run(failed, true).await;
                }
                return;
            }
        };

        self.hydrate_recovered_builtin_workflow_model(
            &trace_id,
            &item.run.input_json,
            &rt,
            &mut workflow,
        )
        .await;

        let queued_ticket = if let Some(ref conv_key) = item.run.conversation_key {
            if workflow.conversation.is_some() {
                match self.store.conversation_coordinator().try_enqueue(
                    &rt.workspace.id,
                    &workflow.name,
                    conv_key,
                ) {
                    Ok(ticket) => Some(QueuedRunTicket {
                        ticket,
                        already_inserted: true,
                        started_at: Some(item.run.started_at.clone()),
                    }),
                    Err(err) => {
                        let err_msg = format!(
                            "replay_diverged: failed to re-enqueue conversation run: {err}"
                        );
                        if let Ok(Some(failed)) = self
                            .store
                            .fail_run_tree_interrupted(
                                &trace_id,
                                &err_msg,
                                "system:interrupted",
                                &now,
                            )
                            .await
                        {
                            self.emit_failed_recovery_run(failed, true).await;
                        }
                        return;
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        // If the workflow no longer declares a conversation policy (so queued_ticket is None),
        // pass RecoveryLaunchContext so `orchestrator` reuses the existing `runs` row instead of re-inserting.
        let fallback_recovery = if queued_ticket.is_none() {
            Some(RecoveryLaunchContext {
                previous_status: "queued".to_string(),
                reason: "daemon_restart".to_string(),
                initial_active_exec_ms: 0,
                started_at: item.run.started_at.clone(),
            })
        } else {
            None
        };

        let (exec_events_tx, fwd_handle) =
            self.wrap_recovery_events_tx(&workflow, &rt.workspace.id, &item.run.input_json);

        let params = ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id: item.run.session_id.clone(),
            workspace: rt.workspace.clone(),
            workflow,
            input: item.run.input_json.clone(),
            source: item.run.source.clone(),
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: exec_events_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: Some(item.run.actor.clone()),
            conversation_key: if queued_ticket.is_some() {
                item.run.conversation_key.clone()
            } else {
                None
            },
        };

        let origin = Some(item.run.origin.clone());
        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let exec_opts = RunExecutionOptions {
            executor_id: Some(self.executor_id.clone()),
            lease_ttl_ms: Some(self.lease_ttl_ms),
            recovery: fallback_recovery,
            already_inserted: true,
            rerun_seed: None,
            evolve_dispatcher: Some(self.evolve_dispatcher()),
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            let res =
                execute_workflow_run_with_options(params, origin, queued_ticket, exec_opts).await;
            if let Some(handle) = fwd_handle {
                let _ = handle.await;
            }
            if let Err(err) = res {
                let fail_now = Utc::now().to_rfc3339();
                if let Ok(Some(failed)) = state_c
                    .store
                    .fail_run_tree_interrupted(
                        &trace_id_c,
                        &err,
                        "system:interrupted",
                        &fail_now,
                    )
                    .await
                {
                    state_c.emit_failed_recovery_run(failed, true).await;
                }
            }
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });
    }

    /// Restores the model alias on recovered `builtin.*` runs so recovery works without `default:` in `models.yaml`.
    async fn hydrate_recovered_builtin_workflow_model(
        &self,
        trace_id: &str,
        input_json: &serde_json::Value,
        rt: &WorkspaceRuntime,
        workflow: &mut ParsedWorkflow,
    ) {
        if !workflow.is_builtin || workflow.model.is_some() {
            return;
        }
        if let Ok(Some(detail)) = self.store.get_run_detail(trace_id).await
            && let Some(prev_model) = detail
                .steps
                .iter()
                .rev()
                .filter_map(|s| s.model.as_deref().map(str::trim))
                .find(|m| !m.is_empty() && rt.models.contains_key(*m))
        {
            workflow.model = Some(prev_model.to_string());
            return;
        }
        workflow.model = resolve_evolution_chat_model(
            None,
            rt.default_model.as_deref(),
            &rt.models,
            &rt.resolver,
            Some(Path::new(&rt.workspace.path)),
            input_json.get("target_workflow").and_then(|v| v.as_str()),
            "`model`",
        )
        .ok();
    }

    async fn resolve_workflow_for_recovery(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        rt: &Arc<WorkspaceRuntime>,
        reconnect_mcp: bool,
        phase_label: &str,
    ) -> Result<ParsedWorkflow, String> {
        if let Some(builtin_wf) = resolve_builtin_workflow(workflow_name) {
            return Ok(builtin_wf);
        }
        let mut detail = self
            .get_workflow_detail(workspace_id, workflow_name)
            .await
            .map_err(|err| {
                format!("replay_diverged: workflow `{workflow_name}` unavailable during {phase_label}: {err}")
            })?;
        if reconnect_mcp
            && let Some(ref parsed_wf) = detail.parsed
            && self
                .reconnect_offline_mcp_for_workflow(workspace_id, rt, parsed_wf)
                .await
            && let Ok(refreshed) = self.get_workflow_detail(workspace_id, workflow_name).await
        {
            detail = refreshed;
        }
        detail.parsed.ok_or_else(|| {
            let msgs = detail
                .diagnostics
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ");
            format!(
                "replay_diverged: workflow `{workflow_name}` has parse errors during {phase_label}: {msgs}"
            )
        })
    }

    async fn resolve_workspace_path(&self, workspace_id: &str) -> Option<String> {
        {
            let runtimes = self.runtimes.read().await;
            if let Some(rt) = runtimes.get(workspace_id) {
                return Some(rt.workspace.path.clone());
            }
        }
        self.store
            .get_workspace(workspace_id)
            .await
            .ok()
            .flatten()
            .map(|w| w.path)
    }

    async fn definition_changed_with_cache(
        &self,
        trace_id: &str,
        workspace_id: &str,
        workflow_name: &str,
        current_hashes: &mut HashMap<(String, String), Option<String>>,
        stored_hashes: &mut HashMap<String, Option<String>>,
    ) -> bool {
        if resolve_builtin_workflow(workflow_name).is_some() {
            return false;
        }
        let stored = if let Some(val) = stored_hashes.get(trace_id) {
            val.clone()
        } else {
            let val = self
                .store
                .get_run_definition_hash(trace_id)
                .await
                .ok()
                .flatten();
            stored_hashes.insert(trace_id.to_string(), val.clone());
            val
        };
        let Some(stored_hash) = stored else {
            return false;
        };

        let key = (workspace_id.to_string(), workflow_name.to_string());
        let current = if let Some(val) = current_hashes.get(&key) {
            val.clone()
        } else {
            let val = if let Some(ws_path) = self.resolve_workspace_path(workspace_id).await {
                Some(compute_workflow_definition_hash(
                    Path::new(&ws_path),
                    workflow_name,
                ))
            } else {
                None
            };
            current_hashes.insert(key, val.clone());
            val
        };
        current.is_some_and(|cur| cur != stored_hash)
    }

    /// Hydrates `definition_changed` on a `RunDetail` and its embedded pending approvals and human inputs.
    pub async fn hydrate_run_detail_definition_changed(&self, detail: &mut RunDetail) {
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();

        if matches!(
            detail.run.status,
            RunStatus::Queued
                | RunStatus::Running
                | RunStatus::WaitingApproval
                | RunStatus::WaitingInput
        ) {
            detail.definition_changed = self
                .definition_changed_with_cache(
                    &detail.run.trace_id,
                    &detail.run.workspace_id,
                    &detail.run.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        } else {
            detail.definition_changed = false;
        }

        for apr in &mut detail.approvals {
            if apr.status == ApprovalStatus::Pending {
                apr.definition_changed = self
                    .definition_changed_with_cache(
                        &apr.trace_id,
                        &apr.workspace_id,
                        &apr.workflow_name,
                        &mut current_hashes,
                        &mut stored_hashes,
                    )
                    .await;
            }
        }

        for inp in &mut detail.pending_human_inputs {
            inp.definition_changed = self
                .definition_changed_with_cache(
                    &inp.trace_id,
                    &inp.workspace_id,
                    &inp.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        }
    }

    async fn collect_workspace_titles_and_names(
        &self,
        ws_ids: &std::collections::HashSet<String>,
    ) -> (HashMap<String, String>, HashMap<(String, String), String>) {
        let mut ws_names: HashMap<String, String> = HashMap::new();
        let mut wf_titles: HashMap<(String, String), String> = HashMap::new();
        let mut ws_paths: HashMap<String, std::path::PathBuf> = HashMap::new();

        if let Ok(workspaces) = self.store.list_workspaces().await {
            for ws in workspaces {
                if ws_ids.contains(&ws.id) {
                    ws_names.insert(ws.id.clone(), ws.name.clone());
                    ws_paths.insert(ws.id, Path::new(&ws.path).join("workflows"));
                }
            }
        }
        {
            let runtimes = self.runtimes.read().await;
            for (id, rt) in runtimes.iter() {
                if ws_ids.contains(id) {
                    ws_names
                        .entry(id.clone())
                        .or_insert_with(|| rt.workspace.name.clone());
                    ws_paths
                        .entry(id.clone())
                        .or_insert_with(|| Path::new(&rt.workspace.path).join("workflows"));
                }
            }
        }

        for (ws_id, wf_dir) in ws_paths {
            let cached = self.get_cached_workspace_workflows(&wf_dir).await;
            for parsed in &cached.workflows {
                if let Some(title) = parsed
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    wf_titles.insert((ws_id.clone(), parsed.name.clone()), title.to_string());
                }
            }
        }
        (ws_names, wf_titles)
    }

    /// Hydrates `definition_changed`, `workspace_name`, and `workflow_title` on pending approvals.
    pub async fn hydrate_approvals_definition_changed(
        &self,
        approvals: &mut [ApprovalRequestRecord],
    ) {
        if approvals.is_empty() {
            return;
        }
        let ws_ids: std::collections::HashSet<String> =
            approvals.iter().map(|a| a.workspace_id.clone()).collect();
        let (ws_names, wf_titles) = self.collect_workspace_titles_and_names(&ws_ids).await;
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();
        for apr in approvals {
            if apr.workspace_name.is_none() {
                apr.workspace_name = ws_names.get(&apr.workspace_id).cloned();
            }
            if apr.workflow_title.is_none() {
                apr.workflow_title = wf_titles
                    .get(&(apr.workspace_id.clone(), apr.workflow_name.clone()))
                    .cloned();
            }
            if apr.status == ApprovalStatus::Pending {
                apr.definition_changed = self
                    .definition_changed_with_cache(
                        &apr.trace_id,
                        &apr.workspace_id,
                        &apr.workflow_name,
                        &mut current_hashes,
                        &mut stored_hashes,
                    )
                    .await;
            }
        }
    }

    /// Hydrates `definition_changed`, `workspace_name`, and `workflow_title` on pending human inputs.
    pub async fn hydrate_human_inputs_definition_changed(
        &self,
        inputs: &mut [HumanInputRequestRecord],
    ) {
        if inputs.is_empty() {
            return;
        }
        let ws_ids: std::collections::HashSet<String> =
            inputs.iter().map(|i| i.workspace_id.clone()).collect();
        let (ws_names, wf_titles) = self.collect_workspace_titles_and_names(&ws_ids).await;
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();
        let mut run_cache: HashMap<String, Option<RunRecord>> = HashMap::new();
        for inp in inputs {
            if inp.workspace_name.is_none() {
                inp.workspace_name = ws_names.get(&inp.workspace_id).cloned();
            }
            if inp.workflow_title.is_none() {
                inp.workflow_title = wf_titles
                    .get(&(inp.workspace_id.clone(), inp.workflow_name.clone()))
                    .cloned();
            }
            if inp.workflow_name == BUILTIN_EVOLVE_WORKFLOW_NAME
                && (inp.candidate_id.is_none() || inp.target_workflow.is_none())
            {
                let run_opt = if let Some(cached) = run_cache.get(&inp.trace_id) {
                    cached.clone()
                } else {
                    let loaded = self.store.get_run_record(&inp.trace_id).await.ok().flatten();
                    run_cache.insert(inp.trace_id.clone(), loaded.clone());
                    loaded
                };
                if let Some(run_rec) = run_opt {
                    if inp.candidate_id.is_none() {
                        inp.candidate_id = run_rec
                            .input_json
                            .get("candidate_id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if inp.target_workflow.is_none() {
                        inp.target_workflow = run_rec
                            .input_json
                            .get("target_workflow")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                }
            }
            inp.definition_changed = self
                .definition_changed_with_cache(
                    &inp.trace_id,
                    &inp.workspace_id,
                    &inp.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        }
    }
}
