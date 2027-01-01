use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use marklet_core::config::schedule::{
    effective_rule_input, evaluate_schedule_at, preview_next_fires_with_last_fire,
    schedule_rule_key, NormalizedSchedule, ScheduleFirePreview,
};
use marklet_core::config::workspace::load_workspace_config;
use marklet_core::engine::runner::apply_input_defaults;
use serde_json::Value;

use super::networks::NETWORK_EVAL_CACHE_TTL;
use super::{AutorunEngine, AutorunError, EphemeralScheduleState};
use crate::types::{
    HealthyAutorunItem, OverviewProblemsResponse, ProblemWorkflowItem, ProblemWorkflowKind,
    ScheduleItemKind, ScheduleNetworkStatus, ScheduleStatusItem,
};

struct ScheduleTimingProjection {
    active_rule_index: Option<usize>,
    active_rule_label: Option<String>,
    in_silent_window: bool,
    effective_mem_or_persisted: Option<String>,
    upcoming_runs: Vec<ScheduleFirePreview>,
    next_run_at: Option<String>,
}

fn parse_last_fire_local(last_fire_ts: Option<&str>) -> Option<DateTime<chrono::Local>> {
    last_fire_ts
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Local))
}

fn project_schedule_timing(
    sched: &NormalizedSchedule,
    workspace_id: &str,
    workflow_name: &str,
    persisted_rule_states: &HashMap<(String, String, String), String>,
    ephemeral: Option<&EphemeralScheduleState>,
    now_local: &DateTime<chrono::Local>,
    preview_count: usize,
) -> ScheduleTimingProjection {
    let eval = evaluate_schedule_at(sched, now_local);
    let mem_ts = ephemeral.and_then(|e| e.last_fire.as_deref());
    let active_persisted_ts = eval
        .rule_index
        .and_then(|idx| sched.rules.get(idx).map(|r| schedule_rule_key(idx, r)))
        .and_then(|rk| {
            persisted_rule_states
                .get(&(workspace_id.to_string(), workflow_name.to_string(), rk))
                .map(String::as_str)
        });
    let effective_mem_or_persisted = active_persisted_ts.or(mem_ts).map(ToString::to_string);
    let last_fire_local = parse_last_fire_local(effective_mem_or_persisted.as_deref());
    let upcoming_runs = if sched.enabled {
        preview_next_fires_with_last_fire(sched, now_local, last_fire_local.as_ref(), preview_count)
    } else {
        Vec::new()
    };
    let next_run_at = upcoming_runs.first().map(|f| f.fire_at.clone());
    ScheduleTimingProjection {
        active_rule_index: eval.rule_index,
        active_rule_label: eval.rule_label,
        in_silent_window: eval.in_silent_window,
        effective_mem_or_persisted,
        upcoming_runs,
        next_run_at,
    }
}

impl AutorunEngine {
    /// Lists scheduled Workflows using `WorkflowDirCache`, unified timing projection, and cached network gates.
    pub async fn list_schedules(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ScheduleStatusItem>, AutorunError> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self
            .store
            .list_workspaces()
            .await
            .map_err(AutorunError::Internal)?;
        let ephemeral_map = self.ephemeral_state.read().await.clone();
        let persisted_rule_states = self
            .store
            .list_schedule_rule_states(ws_filter)
            .await
            .unwrap_or_default();
        let autorun_states = self
            .store
            .list_workflow_autorun_states(ws_filter)
            .await
            .unwrap_or_default();
        let networks_file = self.load_networks_yaml_best_effort();
        let interfaces = self.probe.list_interfaces();
        let now_local = self.clock.now_local();
        let mut items = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter
                && ws.id != target_ws
            {
                continue;
            }
            let ws_path = Path::new(&ws.path);
            let wf_dir = ws_path.join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let ws_config = load_workspace_config(ws_path).unwrap_or_default();
            let cached = self.workflow_cache.load(&wf_dir);
            for parsed in &cached.workflows {
                let Some(sched) = &parsed.schedule else {
                    continue;
                };
                let latest = self
                    .store
                    .latest_run_for_workflow(&ws.id, &parsed.name)
                    .await
                    .map_err(AutorunError::Internal)?;
                let eph = ephemeral_map.get(&(ws.id.clone(), parsed.name.clone()));
                let timing = project_schedule_timing(
                    sched,
                    &ws.id,
                    &parsed.name,
                    &persisted_rule_states,
                    eph,
                    &now_local,
                    5,
                );
                let (last_trace_id, last_run_at, last_run_status) = match latest {
                    Some((tid, ts, st)) => (Some(tid), Some(ts), Some(st)),
                    None => (None, timing.effective_mem_or_persisted.clone(), None),
                };
                let token_budget_status = self
                    .compute_token_budget_status(&ws.id, &ws_config, parsed)
                    .await;
                let effective_base = match timing.active_rule_index {
                    Some(idx) => effective_rule_input(sched, idx),
                    None => sched.input.clone(),
                };
                let merged_default = apply_input_defaults(parsed, &effective_base);
                let default_input = match merged_default {
                    Value::Object(ref map) if !map.is_empty() => Some(merged_default),
                    _ => None,
                };
                let last_skip_reason = eph.and_then(|e| e.last_skip_reason.clone());
                let (network_status, matched_network, unconfigured_networks, _, _) = self
                    .evaluate_schedule_network_gate(&networks_file, &sched.network, &interfaces)
                    .await;
                let autorun_state = autorun_states
                    .get(&(ws.id.clone(), parsed.name.clone()))
                    .cloned();

                items.push(ScheduleStatusItem {
                    kind: ScheduleItemKind::Workflow,
                    item_id: parsed.name.clone(),
                    display_name: parsed.name.clone(),
                    description: parsed.description.clone(),
                    target_label: "workflow".to_string(),
                    workspace_id: ws.id.clone(),
                    workspace_name: ws.name.clone(),
                    workflow_name: parsed.name.clone(),
                    expression: sched.expression.clone(),
                    enabled: sched.enabled,
                    last_run_at,
                    last_run_status,
                    last_trace_id,
                    next_run_at: timing.next_run_at,
                    rules: sched.rules.clone(),
                    active_rule_index: timing.active_rule_index,
                    active_rule_label: timing.active_rule_label,
                    in_silent_window: timing.in_silent_window,
                    upcoming_runs: timing.upcoming_runs,
                    token_budget_status,
                    default_input,
                    last_skip_reason,
                    network: sched.network.clone(),
                    network_status,
                    matched_network,
                    unconfigured_networks,
                    catch_up: sched.catch_up,
                    autorun_state,
                });
            }
        }

        items.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        Ok(items)
    }

    /// Scans all Workflows in scope and partitions them into `problems` and `healthy_autoruns`.
    pub async fn overview_problems(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<OverviewProblemsResponse, AutorunError> {
        self.collect_overview_problems(workspace_id, true).await
    }

    /// Passive problem projection for background snapshot builders: inspects config and
    /// read-only network cache without triggering probes or mutating `network_eval_cache`.
    pub async fn overview_problems_without_probing(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ProblemWorkflowItem>, AutorunError> {
        self.collect_overview_problems(workspace_id, false)
            .await
            .map(|r| r.problems)
    }

    async fn collect_overview_problems(
        &self,
        workspace_id: Option<&str>,
        include_healthy_and_probe: bool,
    ) -> Result<OverviewProblemsResponse, AutorunError> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self
            .store
            .list_workspaces()
            .await
            .map_err(AutorunError::Internal)?;
        let ephemeral_map = self.ephemeral_state.read().await.clone();
        let persisted_rule_states = self
            .store
            .list_schedule_rule_states(ws_filter)
            .await
            .unwrap_or_default();
        let autorun_states = self
            .store
            .list_workflow_autorun_states(ws_filter)
            .await
            .unwrap_or_default();
        let networks_file = self.load_networks_yaml_best_effort();
        let interfaces = if include_healthy_and_probe {
            self.probe.list_interfaces()
        } else {
            Vec::new()
        };
        let now_local = self.clock.now_local();

        let mut problems: Vec<ProblemWorkflowItem> = Vec::new();
        let mut healthy_autoruns: Vec<HealthyAutorunItem> = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter
                && ws.id != target_ws
            {
                continue;
            }
            let ws_path = Path::new(&ws.path);
            let wf_dir = ws_path.join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let ws_config = load_workspace_config(ws_path).unwrap_or_default();
            let cached = self.workflow_cache.load(&wf_dir);
            for parsed in &cached.workflows {
                let wf_name = parsed.name.clone();
                let wf_title = parsed
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let has_schedule = parsed.schedule.is_some();
                let schedule_enabled = parsed.schedule.as_ref().is_some_and(|s| s.enabled);

                let mut trigger_kinds: Vec<String> = Vec::new();
                for trig in &parsed.triggers {
                    if trig.enabled {
                        let kind = trig.trigger_type.trim().to_ascii_lowercase();
                        if !kind.is_empty() && !trigger_kinds.contains(&kind) {
                            trigger_kinds.push(kind);
                        }
                    }
                }
                let has_active_autorun = schedule_enabled || !trigger_kinds.is_empty();

                let autorun_state = autorun_states
                    .get(&(ws.id.clone(), wf_name.clone()))
                    .cloned();
                let token_budget_status = self
                    .compute_token_budget_status(&ws.id, &ws_config, parsed)
                    .await;

                let (network_status, _, unconfigured_networks, _, _) =
                    if let Some(sched) = &parsed.schedule {
                        if include_healthy_and_probe {
                            self.evaluate_schedule_network_gate(&networks_file, &sched.network, &interfaces)
                                .await
                        } else {
                            let unconfigured: Vec<String> = sched
                                .network
                                .iter()
                                .filter(|n| !networks_file.networks.contains_key(*n))
                                .cloned()
                                .collect();
                            if unconfigured.is_empty() {
                                (None, None, Vec::new(), 0, 0)
                            } else {
                                let now_mono = self.clock.now_mono();
                                let cache = self.network_eval_cache.read().await;
                                let has_fresh_match = sched.network.iter().any(|net_name| {
                                    networks_file.networks.get(net_name).is_some_and(|entry| {
                                        cache.entries.get(net_name).is_some_and(
                                            |(checked_at, cached_entry, cached_res)| {
                                                cached_entry == entry
                                                    && now_mono.saturating_duration_since(*checked_at)
                                                        < NETWORK_EVAL_CACHE_TTL
                                                    && cached_res.matched
                                            },
                                        )
                                    })
                                });
                                let status = if has_fresh_match {
                                    Some(ScheduleNetworkStatus::Matched)
                                } else {
                                    Some(ScheduleNetworkStatus::Unconfigured)
                                };
                                (status, None, unconfigured, 0, 0)
                            }
                        }
                    } else {
                        (None, None, Vec::new(), 0, 0)
                    };

                let is_suspended = autorun_state.as_ref().is_some_and(|s| s.suspended);
                let is_budget_exceeded = token_budget_status
                    .as_ref()
                    .is_some_and(|b| b.enabled && b.exceeded);
                let is_unconfigured_net =
                    schedule_enabled && network_status == Some(ScheduleNetworkStatus::Unconfigured);
                let is_failing_streak = autorun_state
                    .as_ref()
                    .is_some_and(|s| s.consecutive_failures > 0 && !s.suspended);

                let problem_kind = if is_suspended {
                    Some(ProblemWorkflowKind::AutorunSuspended)
                } else if is_budget_exceeded {
                    Some(ProblemWorkflowKind::TokenBudgetExceeded)
                } else if is_unconfigured_net {
                    Some(ProblemWorkflowKind::UnconfiguredNetwork)
                } else if is_failing_streak {
                    Some(ProblemWorkflowKind::FailingStreak)
                } else {
                    None
                };

                if let Some(kind) = problem_kind {
                    let latest_run = self
                        .store
                        .latest_run_for_workflow(&ws.id, &wf_name)
                        .await
                        .ok()
                        .flatten();
                    let latest_trace_id = autorun_state
                        .as_ref()
                        .and_then(|s| s.last_failure_trace_id.clone())
                        .or_else(|| latest_run.as_ref().map(|(tid, _, _)| tid.clone()));
                    let latest_run_at = autorun_state
                        .as_ref()
                        .and_then(|s| s.last_failure_at.clone().or_else(|| s.suspended_at.clone()))
                        .or_else(|| latest_run.as_ref().map(|(_, ts, _)| ts.clone()));
                    let latest_error = match kind {
                        ProblemWorkflowKind::AutorunSuspended
                        | ProblemWorkflowKind::FailingStreak => autorun_state
                            .as_ref()
                            .and_then(|s| s.last_failure_error.clone()),
                        ProblemWorkflowKind::TokenBudgetExceeded
                        | ProblemWorkflowKind::UnconfiguredNetwork => None,
                    };
                    let latest_run_input = if let Some(ref tid) = latest_trace_id {
                        self.store.get_run_input_json(tid).await.ok().flatten()
                    } else {
                        None
                    };
                    let (latest_origin_kind, latest_actor) = if let Some(ref tid) = latest_trace_id
                    {
                        match self.store.get_run_origin_and_actor(tid).await.ok().flatten() {
                            Some((origin, actor)) => (Some(origin.kind), Some(actor)),
                            None => (None, None),
                        }
                    } else {
                        (None, None)
                    };
                    problems.push(ProblemWorkflowItem {
                        workspace_id: ws.id.clone(),
                        workspace_name: ws.name.clone(),
                        workflow_name: wf_name,
                        workflow_title: wf_title,
                        kind,
                        consecutive_failures: autorun_state
                            .as_ref()
                            .map(|s| s.consecutive_failures)
                            .unwrap_or(0),
                        suspended: is_suspended,
                        suspended_at: autorun_state.and_then(|s| s.suspended_at),
                        latest_error,
                        latest_trace_id,
                        latest_run_at,
                        latest_run_input,
                        latest_actor,
                        latest_origin_kind,
                        token_budget_status,
                        unconfigured_networks,
                        has_schedule,
                        trigger_kinds,
                    });
                    continue;
                }

                if include_healthy_and_probe && has_active_autorun {
                    let latest_run = self
                        .store
                        .latest_run_for_workflow(&ws.id, &wf_name)
                        .await
                        .ok()
                        .flatten();
                    let (schedule_expression, next_run_at, in_silent_window, network) =
                        if let Some(sched) = &parsed.schedule {
                            let eph = ephemeral_map.get(&(ws.id.clone(), wf_name.clone()));
                            let timing = project_schedule_timing(
                                sched,
                                &ws.id,
                                &wf_name,
                                &persisted_rule_states,
                                eph,
                                &now_local,
                                1,
                            );
                            (
                                Some(sched.expression.clone()),
                                timing.next_run_at,
                                timing.in_silent_window,
                                sched.network.clone(),
                            )
                        } else {
                            (None, None, false, Vec::new())
                        };
                    let (last_run_at, last_run_status) = match latest_run {
                        Some((_, ts, st)) => (Some(ts), Some(st)),
                        None => (None, None),
                    };
                    healthy_autoruns.push(HealthyAutorunItem {
                        workspace_id: ws.id.clone(),
                        workspace_name: ws.name.clone(),
                        workflow_name: wf_name,
                        workflow_title: wf_title,
                        has_schedule,
                        schedule_expression,
                        schedule_enabled,
                        trigger_kinds,
                        next_run_at,
                        last_run_at,
                        last_run_status,
                        in_silent_window,
                        network_status,
                        network,
                    });
                }
            }
        }

        problems.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| b.latest_run_at.cmp(&a.latest_run_at))
                .then_with(|| a.workflow_name.cmp(&b.workflow_name))
        });
        healthy_autoruns.sort_by(|a, b| a.workflow_name.cmp(&b.workflow_name));

        Ok(OverviewProblemsResponse {
            problems,
            healthy_autoruns,
        })
    }
}
