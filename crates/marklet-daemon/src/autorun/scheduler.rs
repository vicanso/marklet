use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use marklet_core::config::networks::{LocalNetInterface, NetworksYamlFile};
use marklet_core::config::schedule::{
    cron_matches, effective_rule_input, evaluate_schedule_at, schedule_rule_key,
    NormalizedSchedule, ScheduleKind,
};
use marklet_core::config::snapshot::WorkspaceSnapshot;
use marklet_core::config::workspace::resolve_effective_token_budget;
use marklet_core::engine::events::RunOrigin;
use marklet_core::engine::runner::check_workflow_token_budget_at;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::{
    AutorunEngine, AutorunLaunchParams, NetworkSkipClockAction, ScheduleTickEntry,
    ScheduleTickOutcome, TickReport,
};
use crate::types::ScheduleNetworkStatus;

const CRON_CATCH_UP_MAX_LOOKBACK_MINS: i64 = 14 * 24 * 60;

/// Outcome of evaluating a Schedule's active Schedule Rule against persisted wall-clock `last_fire_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleRuleTickDecision {
    NoActiveRule,
    SeedOnly {
        rule_index: usize,
        rule_key: String,
    },
    ResetClock {
        rule_index: usize,
        rule_key: String,
    },
    NotDue {
        rule_index: usize,
        rule_key: String,
    },
    Due {
        rule_index: usize,
        rule_key: String,
        is_catch_up: bool,
        advance_on_network_skip: bool,
    },
}

/// Evaluates `sched` at wall-clock `now_local` against the active Schedule Rule's optional persisted
/// `last_fire_utc`, applying ADR-0017 wall-clock catch-up rules and rule-window boundaries.
pub fn evaluate_schedule_rule_due(
    sched: &NormalizedSchedule,
    last_fire_utc: Option<DateTime<Utc>>,
    now_local: &DateTime<Local>,
) -> ScheduleRuleTickDecision {
    let eval = evaluate_schedule_at(sched, now_local);
    let Some(rule_index) = eval.rule_index else {
        return ScheduleRuleTickDecision::NoActiveRule;
    };
    let Some(rule) = sched.rules.get(rule_index) else {
        return ScheduleRuleTickDecision::NoActiveRule;
    };
    let rule_key = schedule_rule_key(rule_index, rule);
    let now_utc = now_local.with_timezone(&Utc);

    let Some(last_fire) = last_fire_utc else {
        return match &rule.kind {
            ScheduleKind::IntervalSecs(_) => ScheduleRuleTickDecision::SeedOnly {
                rule_index,
                rule_key,
            },
            ScheduleKind::Cron(expr) => {
                if cron_matches(expr, now_local) {
                    ScheduleRuleTickDecision::Due {
                        rule_index,
                        rule_key,
                        is_catch_up: false,
                        advance_on_network_skip: !sched.catch_up,
                    }
                } else {
                    ScheduleRuleTickDecision::SeedOnly {
                        rule_index,
                        rule_key,
                    }
                }
            }
        };
    };

    if now_utc < last_fire {
        return ScheduleRuleTickDecision::ResetClock {
            rule_index,
            rule_key,
        };
    }

    match &rule.kind {
        ScheduleKind::IntervalSecs(secs) => {
            let elapsed_secs = (now_utc - last_fire).num_seconds();
            let interval_secs = *secs as i64;
            if elapsed_secs >= interval_secs {
                let catch_up_threshold = interval_secs.saturating_add(interval_secs.min(15));
                ScheduleRuleTickDecision::Due {
                    rule_index,
                    rule_key,
                    is_catch_up: elapsed_secs >= catch_up_threshold,
                    advance_on_network_skip: false,
                }
            } else {
                ScheduleRuleTickDecision::NotDue {
                    rule_index,
                    rule_key,
                }
            }
        }
        ScheduleKind::Cron(expr) => {
            let last_local = last_fire.with_timezone(&Local);
            let now_min = now_local.timestamp().div_euclid(60);
            let last_min = last_local.timestamp().div_euclid(60);
            if now_min <= last_min {
                return ScheduleRuleTickDecision::NotDue {
                    rule_index,
                    rule_key,
                };
            }
            if cron_matches(expr, now_local) {
                return ScheduleRuleTickDecision::Due {
                    rule_index,
                    rule_key,
                    is_catch_up: false,
                    advance_on_network_skip: !sched.catch_up,
                };
            }
            if sched.catch_up {
                let scan_start = (last_min + 1).max(now_min - CRON_CATCH_UP_MAX_LOOKBACK_MINS);
                for m in (scan_start..now_min).rev() {
                    if let Some(utc_dt) = DateTime::from_timestamp(m * 60, 0) {
                        let dt_m = utc_dt.with_timezone(&Local);
                        if cron_matches(expr, &dt_m)
                            && evaluate_schedule_at(sched, &dt_m).rule_index == Some(rule_index)
                        {
                            return ScheduleRuleTickDecision::Due {
                                rule_index,
                                rule_key,
                                is_catch_up: true,
                                advance_on_network_skip: false,
                            };
                        }
                    }
                }
            }
            ScheduleRuleTickDecision::NotDue {
                rule_index,
                rule_key,
            }
        }
    }
}

enum WorkflowTickEval {
    Resolved(ScheduleTickOutcome),
    DueToLaunch {
        rule_index: usize,
        rule_key: String,
        is_catch_up: bool,
        input: serde_json::Value,
    },
}

struct PendingScheduleLaunch {
    entry_index: usize,
    workspace_id: String,
    workflow_name: String,
    rule_index: usize,
    rule_key: String,
    is_catch_up: bool,
    input: serde_json::Value,
}

impl AutorunEngine {
    pub(crate) fn spawn_scheduler_loop(
        self: &Arc<Self>,
        mut stop_rx: oneshot::Receiver<()>,
    ) -> JoinHandle<()> {
        let engine_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            // Skip immediate tick so startup settles cleanly before interval triggers.
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = ticker.tick() => {
                        let Some(engine) = engine_weak.upgrade() else {
                            break;
                        };
                        if engine.shutdown_done.load(Ordering::SeqCst) {
                            break;
                        }
                        let _ = engine.tick().await;
                    }
                }
            }
        })
    }

    /// Evaluates one Schedule tick at `self.clock.now_local()`.
    pub async fn tick(&self) -> TickReport {
        self.tick_at(self.clock.now_local()).await
    }

    /// Deterministically evaluates all enabled Schedules at `now_local`, awaits initial `RunRecord`
    /// admission for due runs, and returns a structured [`TickReport`].
    pub async fn tick_at(&self, now_local: DateTime<Local>) -> TickReport {
        let mut report = TickReport {
            evaluated_at: now_local,
            entries: Vec::new(),
            network_cache_hits: 0,
            network_cache_misses: 0,
        };
        let Some(daemon) = self.daemon() else {
            return report;
        };
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return report;
        };

        let now_utc = now_local.with_timezone(&Utc);
        let now_utc_str = now_utc.to_rfc3339();
        let mut networks_ctx: Option<(NetworksYamlFile, HashSet<String>, Vec<LocalNetInterface>)> =
            None;
        let mut pending_launches: Vec<PendingScheduleLaunch> = Vec::new();

        for ws in workspaces {
            let wf_dir = Path::new(&ws.path).join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let cached_wfs = self.workflow_cache.load(&wf_dir);
            if !cached_wfs
                .workflows
                .iter()
                .any(|p| p.schedule.as_ref().is_some_and(|s| s.enabled))
            {
                continue;
            }
            let Ok(rt) = daemon.ensure_runtime(&ws.id).await else {
                continue;
            };
            let mut ws_snap: Option<WorkspaceSnapshot> = None;

            for parsed in &cached_wfs.workflows {
                let Some(sched) = &parsed.schedule else {
                    continue;
                };
                if !sched.enabled {
                    continue;
                }

                let eval = self
                    .evaluate_workflow_tick(
                        &rt,
                        &ws.id,
                        parsed,
                        sched,
                        &now_local,
                        &now_utc,
                        &now_utc_str,
                        &mut networks_ctx,
                        &mut ws_snap,
                        &mut report.network_cache_hits,
                        &mut report.network_cache_misses,
                    )
                    .await;
                match eval {
                    WorkflowTickEval::Resolved(outcome) => {
                        report.entries.push(ScheduleTickEntry {
                            workspace_id: ws.id.clone(),
                            workflow_name: parsed.name.clone(),
                            outcome,
                        });
                    }
                    WorkflowTickEval::DueToLaunch {
                        rule_index,
                        rule_key,
                        is_catch_up,
                        input,
                    } => {
                        let entry_index = report.entries.len();
                        report.entries.push(ScheduleTickEntry {
                            workspace_id: ws.id.clone(),
                            workflow_name: parsed.name.clone(),
                            outcome: ScheduleTickOutcome::LaunchFailed {
                                rule_index,
                                rule_key: rule_key.clone(),
                                is_catch_up,
                                error: String::new(),
                            },
                        });
                        pending_launches.push(PendingScheduleLaunch {
                            entry_index,
                            workspace_id: ws.id.clone(),
                            workflow_name: parsed.name.clone(),
                            rule_index,
                            rule_key,
                            is_catch_up,
                            input,
                        });
                    }
                }
            }
        }

        if !pending_launches.is_empty() {
            let launch_results = futures::future::join_all(pending_launches.into_iter().map(|job| {
                let now_utc_str = now_utc_str.clone();
                async move {
                    let res = self
                        .launch_autorun(AutorunLaunchParams {
                            workspace_id: job.workspace_id.clone(),
                            workflow_name: job.workflow_name.clone(),
                            input: job.input,
                            source: "schedule".to_string(),
                            origin: Some(RunOrigin {
                                kind: "schedule".to_string(),
                                trigger_id: None,
                                catch_up: job.is_catch_up,
                            }),
                            actor: None,
                            conversation: None,
                            preflight_at: Some(now_utc),
                        })
                        .await;
                    let outcome = match res {
                        Ok(run) => {
                            self.set_ephemeral_fire(
                                &job.workspace_id,
                                &job.workflow_name,
                                now_utc_str,
                                true,
                            )
                            .await;
                            ScheduleTickOutcome::Launched {
                                trace_id: run.trace_id,
                                rule_index: job.rule_index,
                                rule_key: job.rule_key,
                                is_catch_up: job.is_catch_up,
                            }
                        }
                        Err(err) => {
                            let err_msg = err.to_string();
                            self.set_ephemeral_fire_and_skip(
                                &job.workspace_id,
                                &job.workflow_name,
                                now_utc_str,
                                err_msg.clone(),
                            )
                            .await;
                            tracing::warn!(
                                workspace_id = %job.workspace_id,
                                workflow_name = %job.workflow_name,
                                "Scheduled launch failed: {err_msg}"
                            );
                            ScheduleTickOutcome::LaunchFailed {
                                rule_index: job.rule_index,
                                rule_key: job.rule_key,
                                is_catch_up: job.is_catch_up,
                                error: err_msg,
                            }
                        }
                    };
                    (job.entry_index, outcome)
                }
            }))
            .await;

            for (entry_index, outcome) in launch_results {
                if let Some(slot) = report.entries.get_mut(entry_index) {
                    slot.outcome = outcome;
                }
            }
        }

        report
    }

    #[allow(clippy::too_many_arguments)]
    async fn evaluate_workflow_tick(
        &self,
        rt: &Arc<crate::WorkspaceRuntime>,
        workspace_id: &str,
        parsed: &marklet_core::config::workflow::ParsedWorkflow,
        sched: &NormalizedSchedule,
        now_local: &DateTime<Local>,
        now_utc: &DateTime<Utc>,
        now_utc_str: &str,
        networks_ctx: &mut Option<(NetworksYamlFile, HashSet<String>, Vec<LocalNetInterface>)>,
        ws_snap: &mut Option<WorkspaceSnapshot>,
        cache_hits: &mut usize,
        cache_misses: &mut usize,
    ) -> WorkflowTickEval {
        if self
            .store
            .is_autorun_suspended(workspace_id, &parsed.name)
            .await
            .unwrap_or(false)
        {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SkippedSuspended);
        }

        let eval = evaluate_schedule_at(sched, now_local);
        let Some(active_rule_idx) = eval.rule_index else {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SilentWindow);
        };
        let Some(active_rule) = sched.rules.get(active_rule_idx) else {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SilentWindow);
        };
        let rule_key = schedule_rule_key(active_rule_idx, active_rule);
        let last_fire_utc = self
            .store
            .get_schedule_rule_last_fire(workspace_id, &parsed.name, &rule_key)
            .await
            .ok()
            .flatten()
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        let decision = evaluate_schedule_rule_due(sched, last_fire_utc, now_local);
        if let ScheduleRuleTickDecision::NotDue { rule_index, rule_key } = decision {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::NotDue {
                rule_index,
                rule_key,
            });
        }

        if networks_ctx.is_none() {
            let networks_file = self.load_networks_yaml_best_effort();
            let configured_networks: HashSet<String> =
                networks_file.networks.keys().cloned().collect();
            let interfaces = self.probe.list_interfaces();
            *networks_ctx = Some((networks_file, configured_networks, interfaces));
        }
        let (networks_file, configured_networks, interfaces) = networks_ctx
            .as_ref()
            .expect("networks_ctx initialized");

        if ws_snap.is_none() {
            *ws_snap = Some(
                rt.validation_snapshot_with(
                    &self.workflow_cache,
                    &self.marklet_home,
                    configured_networks.clone(),
                    None,
                )
                .await,
            );
        }
        if ws_snap
            .as_ref()
            .expect("ws_snap initialized")
            .check_workflow(parsed)
            .has_errors()
        {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SkippedInvalidWorkflow {
                rule_index: active_rule_idx,
                rule_key,
            });
        }

        let (is_catch_up, advance_on_network_skip) = match decision {
            ScheduleRuleTickDecision::NoActiveRule => {
                return WorkflowTickEval::Resolved(ScheduleTickOutcome::SilentWindow);
            }
            ScheduleRuleTickDecision::NotDue {
                rule_index,
                rule_key,
            } => {
                return WorkflowTickEval::Resolved(ScheduleTickOutcome::NotDue {
                    rule_index,
                    rule_key,
                });
            }
            ScheduleRuleTickDecision::SeedOnly {
                rule_index,
                rule_key,
            } => {
                let _ = self
                    .store
                    .upsert_schedule_rule_last_fire(
                        workspace_id,
                        &parsed.name,
                        &rule_key,
                        now_utc_str,
                    )
                    .await;
                return WorkflowTickEval::Resolved(ScheduleTickOutcome::SeededClock {
                    rule_index,
                    rule_key,
                });
            }
            ScheduleRuleTickDecision::ResetClock {
                rule_index,
                rule_key,
            } => {
                let _ = self
                    .store
                    .upsert_schedule_rule_last_fire(
                        workspace_id,
                        &parsed.name,
                        &rule_key,
                        now_utc_str,
                    )
                    .await;
                return WorkflowTickEval::Resolved(ScheduleTickOutcome::ResetClock {
                    rule_index,
                    rule_key,
                });
            }
            ScheduleRuleTickDecision::Due {
                is_catch_up,
                advance_on_network_skip,
                ..
            } => (is_catch_up, advance_on_network_skip),
        };

        if !sched.network.is_empty() {
            let (net_status, _, unconfigured_networks, hits, misses) = self
                .evaluate_schedule_network_gate(networks_file, &sched.network, interfaces)
                .await;
            *cache_hits += hits;
            *cache_misses += misses;

            if net_status != Some(ScheduleNetworkStatus::Matched) {
                let clock_action = if advance_on_network_skip {
                    let _ = self
                        .store
                        .upsert_schedule_rule_last_fire(
                            workspace_id,
                            &parsed.name,
                            &rule_key,
                            now_utc_str,
                        )
                        .await;
                    NetworkSkipClockAction::AdvancedToNow
                } else if last_fire_utc.is_none() {
                    let prior_min = (*now_utc - chrono::Duration::seconds(60)).to_rfc3339();
                    let _ = self
                        .store
                        .upsert_schedule_rule_last_fire(
                            workspace_id,
                            &parsed.name,
                            &rule_key,
                            &prior_min,
                        )
                        .await;
                    NetworkSkipClockAction::AnchoredPriorMinute
                } else {
                    NetworkSkipClockAction::PreservedForCatchUp
                };
                return WorkflowTickEval::Resolved(ScheduleTickOutcome::BlockedByNetwork {
                    rule_index: active_rule_idx,
                    rule_key,
                    status: net_status.unwrap_or(ScheduleNetworkStatus::Waiting),
                    unconfigured_networks,
                    clock_action,
                });
            }
        }

        let _ = self
            .store
            .upsert_schedule_rule_last_fire(workspace_id, &parsed.name, &rule_key, now_utc_str)
            .await;

        if self
            .store
            .has_inflight_run(workspace_id, &parsed.name)
            .await
            .unwrap_or(false)
        {
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SkippedInflight {
                rule_index: active_rule_idx,
                rule_key,
            });
        }

        if let Some((budget, _)) = resolve_effective_token_budget(parsed, &rt.workspace_config)
            && let Err(reason) = check_workflow_token_budget_at(
                &self.store,
                workspace_id,
                &parsed.name,
                budget,
                None,
                0,
                *now_utc,
            )
            .await
        {
            self.set_ephemeral_fire_and_skip(
                workspace_id,
                &parsed.name,
                now_utc_str.to_string(),
                reason.clone(),
            )
            .await;
            return WorkflowTickEval::Resolved(ScheduleTickOutcome::SkippedTokenBudget {
                rule_index: active_rule_idx,
                rule_key,
                is_catch_up,
                reason,
            });
        }

        WorkflowTickEval::DueToLaunch {
            rule_index: active_rule_idx,
            rule_key,
            is_catch_up,
            input: effective_rule_input(sched, active_rule_idx),
        }
    }
}
