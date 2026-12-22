use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request};
use chrono::{Duration as ChronoDuration, Local, TimeZone, Utc};
use marklet_core::config::models::{ModelConfig, PricingCurrency};
use marklet_core::config::schedule::{
    effective_rule_input, evaluate_schedule_at, preview_next_fires_with_last_fire,
    schedule_rule_key,
};
use marklet_core::config::schedules::{
    parse_schedules_yaml, serialize_schedules_yaml, ManagedServiceConfig,
};
use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};
use marklet_core::config::workspace::{load_workspace_config, resolve_effective_token_budget};
use marklet_core::engine::conversation::QueuedRunTicket;
use marklet_core::engine::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use marklet_core::engine::recovery::compute_workflow_definition_hash;
use marklet_core::engine::runner::{
    apply_input_defaults, check_workflow_token_budget, execute_workflow_run_with_options,
    load_debug_rerun_seed, validate_run_input, DebugRerunSeed, ExecuteRunParams,
    RunExecutionOptions,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::routes;
use crate::services::ManagedServiceStatus;
use crate::types::{StorageCleanupResult, StorageStatsOverview};
use crate::types::{
    normalize_opt_string, HealthyAutorunItem, ManagedServicesOverview, ModelUsageStats,
    OverviewProblemsResponse, ProblemWorkflowItem, ProblemWorkflowKind, ScheduleItemKind,
    ScheduleNetworkStatus, ScheduleStatusItem, StartRunRequest, StatsOverview,
};
use crate::DaemonState;

impl DaemonState {
    /// Starts an asynchronous workflow execution after validation, budget checks, and input normalization.
    pub async fn start_run(self: &Arc<Self>, req: StartRunRequest) -> Result<RunRecord, String> {
        self.start_run_internal(req, None, None).await
    }

    /// Starts an asynchronous workflow execution with an explicit deterministic `trace_id`.
    pub async fn start_run_with_trace_id(
        self: &Arc<Self>,
        req: StartRunRequest,
        trace_id: Option<String>,
    ) -> Result<RunRecord, String> {
        self.start_run_internal(req, None, trace_id).await
    }

    /// Starts an asynchronous workflow execution with optional debug rerun-from-step seed.
    pub async fn start_run_with_rerun_seed(
        self: &Arc<Self>,
        req: StartRunRequest,
        rerun_seed: Option<DebugRerunSeed>,
    ) -> Result<RunRecord, String> {
        self.start_run_internal(req, rerun_seed, None).await
    }

    async fn start_run_internal(
        self: &Arc<Self>,
        req: StartRunRequest,
        rerun_seed: Option<DebugRerunSeed>,
        trace_id_override: Option<String>,
    ) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(&req.workspace_id).await?;
        let mut detail = self
            .get_workflow_detail(&req.workspace_id, &req.workflow_name)
            .await?;
        if let Some(ref parsed_wf) = detail.parsed {
            if self
                .reconnect_offline_mcp_for_workflow(&req.workspace_id, &rt, parsed_wf)
                .await
            {
                detail = self
                    .get_workflow_detail(&req.workspace_id, &req.workflow_name)
                    .await?;
            }
        }
        let Some(workflow) = detail.parsed else {
            let msgs = detail
                .diagnostics
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "Workflow `{}` has parse errors: {msgs}",
                req.workflow_name
            ));
        };
        let errors: Vec<_> = detail
            .diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .collect();
        if !errors.is_empty() {
            let msgs = errors
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "Workflow `{}` failed validation: {msgs}",
                workflow.name
            ));
        }

        let mut raw_input = if req.input.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            req.input
        };
        if let Some(ref seed) = rerun_seed {
            let loaded = load_debug_rerun_seed(
                &self.store,
                &rt.workspace.id,
                &workflow,
                seed,
                &raw_input,
            )
            .await?;
            raw_input = loaded.merged_input;
        }
        let mut input = apply_input_defaults(&workflow, &raw_input);
        marklet_core::attachments::normalize_input_data_images(&self.marklet_home, &mut input)?;
        validate_run_input(&workflow, &input)?;

        if let Some((budget, _)) = resolve_effective_token_budget(&workflow, &rt.workspace_config) {
            check_workflow_token_budget(
                &self.store,
                &rt.workspace.id,
                &workflow.name,
                budget,
                None,
                0,
            )
            .await?;
        }

        let requested_conversation_key = match req.conversation {
            None => None,
            Some(conv) => {
                let key = conv.key.trim().to_string();
                if key.is_empty() {
                    return Err(
                        "conversation_key_empty: conversation.key cannot be empty".to_string()
                    );
                }
                if workflow.conversation.is_none() {
                    return Err(format!(
                        "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                        workflow.name
                    ));
                }
                Some(key)
            }
        };

        let trace_id = trace_id_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("trc_{}", uuid::Uuid::new_v4().simple()));
        let session_id = req
            .session_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
            });

        let run_origin = req.origin.clone().unwrap_or_else(|| {
            if rerun_seed.is_some() {
                RunOrigin::new("debug", None)
            } else {
                RunOrigin::from_source(&req.source)
            }
        });

        let requested_actor = match req.actor {
            None => None,
            Some(mut a) => {
                a.id = a.id.trim().to_string();
                if a.id.is_empty() {
                    return Err("invalid_actor: actor.id must not be empty".to_string());
                }
                a.display_name = a
                    .display_name
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                Some(a.with_resolved_groups(&rt.actors_file))
            }
        };
        let preview_actor = requested_actor.clone().unwrap_or_else(|| {
            marklet_core::config::actors::Actor::default_for_origin(
                &run_origin.kind,
                run_origin.trigger_id.as_deref().or(Some(&req.source)),
            )
            .with_resolved_groups(&rt.actors_file)
        });

        let ticket_opt = if let Some(ref key) = requested_conversation_key {
            Some(self.store.conversation_coordinator().try_enqueue(
                &rt.workspace.id,
                &workflow.name,
                key,
            )?)
        } else {
            None
        };
        let is_queued = ticket_opt.as_ref().is_some_and(|t| t.is_queued());

        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: workflow.name.clone(),
            source: req.source.clone(),
            origin: run_origin.clone(),
            actor: preview_actor,
            parent_trace_id: None,
            conversation_key: requested_conversation_key.clone(),
            conversation_owner: requested_conversation_key
                .as_ref()
                .map(|_| workflow.name.clone()),
            status: if is_queued {
                RunStatus::Queued
            } else {
                RunStatus::Running
            },
            input_json: rt.redactor.redact_json(&input),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
            recovery_events: Vec::new(),
        };

        self.store.insert_run(&initial_preview).await?;
        let lease_exp = (Utc::now()
            + ChronoDuration::milliseconds(self.lease_ttl_ms as i64))
        .to_rfc3339();
        let def_hash_opt = if is_queued {
            Some(compute_workflow_definition_hash(
                Path::new(&rt.workspace.path),
                &workflow.name,
            ))
        } else {
            None
        };
        let _ = self
            .store
            .set_run_lease_and_meta(
                &initial_preview.trace_id,
                Some(&self.executor_id),
                Some(&lease_exp),
                def_hash_opt.as_deref(),
            )
            .await;
        if is_queued {
            let _ = self.events_tx.send(RunEvent::RunStarted {
                run: initial_preview.clone(),
            });
        }

        let queued_ticket = ticket_opt.map(|ticket| QueuedRunTicket {
            ticket,
            already_inserted: true,
            started_at: Some(initial_preview.started_at.clone()),
        });

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let params = ExecuteRunParams {
            trace_id,
            session_id,
            workspace: rt.workspace.clone(),
            workflow,
            input,
            source: req.source,
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: self.events_tx.clone(),
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: requested_actor,
            conversation_key: requested_conversation_key,
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        let exec_opts = RunExecutionOptions {
            executor_id: Some(state_c.executor_id.clone()),
            lease_ttl_ms: Some(state_c.lease_ttl_ms),
            recovery: None,
            already_inserted: true,
            rerun_seed,
            evolve_dispatcher: Some(state_c.evolve_dispatcher()),
        };
        tokio::spawn(async move {
            if let Ok(finished) = execute_workflow_run_with_options(
                params,
                Some(run_origin),
                queued_ticket,
                exec_opts,
            )
            .await
            {
                if finished.origin.kind == "manual" && finished.status == RunStatus::Completed {
                    let key = (
                        finished.workspace_id.clone(),
                        format!("wf:{}", finished.workflow_name),
                    );
                    if state_c
                        .store
                        .list_schedule_rule_states(Some(&finished.workspace_id))
                        .await
                        .map(|m| {
                            !m.keys().any(|(w, wf, _)| {
                                w == &finished.workspace_id && wf == &finished.workflow_name
                            })
                        })
                        .unwrap_or(false)
                    {
                        state_c.scheduler_last_fire.write().await.remove(&key);
                        state_c.scheduler_last_skip.write().await.remove(&key);
                    }
                }
            }
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(initial_preview)
    }

    /// Cancels an active or waiting run by trace ID and awaits terminal persistence briefly.
    pub async fn cancel_run(&self, trace_id: &str) -> Result<RunRecord, String> {
        self.approval_broker.cancel_for_trace(trace_id).await;
        let token = {
            let mut guard = self.running_cancels.write().await;
            guard.remove(trace_id)
        };
        if let Some(tok) = token {
            tok.cancel();
            for _ in 0..16 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if let Ok(Some(detail)) = self.store.get_run_detail(trace_id).await {
                    if !matches!(
                        detail.run.status,
                        RunStatus::Queued
                            | RunStatus::Running
                            | RunStatus::WaitingApproval
                            | RunStatus::WaitingInput
                    ) {
                        return Ok(detail.run);
                    }
                }
            }
        }
        let now = Utc::now().to_rfc3339();
        let updated = self
            .store
            .cancel_run_row(trace_id, "Cancelled by user", &now)
            .await?
            .ok_or_else(|| format!("run `{trace_id}` not found"))?;
        if updated.status == RunStatus::Cancelled {
            let _ = self.events_tx.send(RunEvent::RunFinished {
                run: updated.clone(),
                autorun_streak: None,
            });
        }
        Ok(updated)
    }

    /// Aggregates historical run, token, cost, active-run, and pending-approval metrics.
    pub async fn get_stats(
        &self,
        range: &str,
        workspace_id: Option<&str>,
    ) -> Result<StatsOverview, String> {
        let norm_range = match range {
            "today" | "7d" | "30d" | "all" => range,
            _ => "7d",
        };
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let scope = if ws_filter.is_some() {
            "workspace".to_string()
        } else {
            "all".to_string()
        };

        let since_iso: Option<String> = match norm_range {
            "today" => Local::now()
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|dt| Local.from_local_datetime(&dt).earliest())
                .map(|dt| dt.with_timezone(&Utc).to_rfc3339()),
            "7d" => Some((Utc::now() - ChronoDuration::days(7)).to_rfc3339()),
            "30d" => Some((Utc::now() - ChronoDuration::days(30)).to_rfc3339()),
            _ => None,
        };

        let raw = self
            .store
            .aggregate_stats(ws_filter, since_iso.as_deref())
            .await?;
        let active_runs = self.store.list_active_runs(ws_filter).await?;
        let mut pending_approvals = self.store.list_pending_approvals().await?;
        if let Some(ws) = ws_filter {
            pending_approvals.retain(|a| a.workspace_id == ws);
        }
        self.hydrate_approvals_definition_changed(&mut pending_approvals)
            .await;

        // Collect model configs across relevant runtimes (by alias and by model_id) for pricing lookup.
        let mut model_lookup: HashMap<String, ModelConfig> = HashMap::new();
        {
            if let Some(ws) = ws_filter {
                if let Ok(rt) = self.ensure_runtime(ws).await {
                    for (alias, cfg) in &rt.models {
                        model_lookup.insert(alias.clone(), cfg.clone());
                        model_lookup
                            .entry(cfg.model_id.clone())
                            .or_insert_with(|| cfg.clone());
                    }
                }
            } else {
                let runtimes = self.runtimes.read().await;
                for rt in runtimes.values() {
                    for (alias, cfg) in &rt.models {
                        model_lookup
                            .entry(alias.clone())
                            .or_insert_with(|| cfg.clone());
                        model_lookup
                            .entry(cfg.model_id.clone())
                            .or_insert_with(|| cfg.clone());
                    }
                }
            }
        }

        let mut estimated_cost_usd = 0.0f64;
        let mut estimated_cost_cny = 0.0f64;
        let mut by_model = Vec::with_capacity(raw.by_model.len());
        for m in raw.by_model {
            let cfg_opt = model_lookup.get(&m.model);
            let provider = cfg_opt.map(|c| c.provider);
            let mut estimated_cost = None;
            let mut currency = None;
            if let Some(cfg) = cfg_opt {
                if let Some(pricing) = &cfg.pricing {
                    let cached = m.tokens.cached_prompt_tokens.min(m.tokens.prompt_tokens);
                    let uncached = m.tokens.prompt_tokens.saturating_sub(cached);
                    let cached_rate = pricing.cached_input_per_1m.unwrap_or(pricing.input_per_1m);
                    let cost = (uncached as f64 * pricing.input_per_1m
                        + cached as f64 * cached_rate
                        + m.tokens.completion_tokens as f64 * pricing.output_per_1m)
                        / 1_000_000.0;
                    estimated_cost = Some(cost);
                    currency = Some(pricing.currency);
                    match pricing.currency {
                        PricingCurrency::Usd => estimated_cost_usd += cost,
                        PricingCurrency::Cny => estimated_cost_cny += cost,
                    }
                }
            }
            by_model.push(ModelUsageStats {
                model: m.model,
                provider,
                calls: m.calls,
                tokens: m.tokens,
                estimated_cost,
                currency,
            });
        }

        Ok(StatsOverview {
            range: norm_range.to_string(),
            scope,
            total_runs: raw.total_runs,
            completed_runs: raw.completed_runs,
            failed_runs: raw.failed_runs,
            rejected_runs: raw.rejected_runs,
            cancelled_runs: raw.cancelled_runs,
            running_runs: raw.running_runs,
            queued_runs: raw.queued_runs,
            waiting_approval_runs: raw.waiting_approval_runs,
            avg_latency_ms: raw.avg_latency_ms,
            tokens: raw.tokens,
            estimated_cost_usd,
            estimated_cost_cny,
            active_runs,
            pending_approvals,
            daily: raw.daily,
            by_model,
            by_workflow: raw.by_workflow,
        })
    }

    /// Returns managed background service configs, live statuses, and raw `schedules.yaml`.
    pub async fn get_services_overview(
        &self,
        workspace_id: &str,
    ) -> Result<ManagedServicesOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let sched_path = Path::new(&rt.workspace.path)
            .join("config")
            .join("schedules.yaml");
        let raw_yaml = if sched_path.exists() {
            std::fs::read_to_string(&sched_path).map_err(|e| e.to_string())?
        } else {
            String::new()
        };
        let service_statuses = self.services.list_statuses(Some(workspace_id)).await;
        Ok(ManagedServicesOverview {
            services: rt.schedules_file.services.clone(),
            service_statuses,
            raw_yaml,
        })
    }

    /// Validates and saves `config/schedules.yaml`, reconciling workspace managed services.
    pub async fn save_schedules_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ManagedServicesOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        parse_schedules_yaml(raw_yaml, "config/schedules.yaml").map_err(|e| e.to_string())?;
        let cfg_dir = Path::new(&rt.workspace.path).join("config");
        std::fs::create_dir_all(&cfg_dir).map_err(|e| e.to_string())?;
        std::fs::write(cfg_dir.join("schedules.yaml"), raw_yaml).map_err(|e| e.to_string())?;
        self.mark_self_config_write(workspace_id).await;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        let service_statuses = self.services.list_statuses(Some(workspace_id)).await;
        Ok(ManagedServicesOverview {
            services: next_rt.schedules_file.services.clone(),
            service_statuses,
            raw_yaml: raw_yaml.to_string(),
        })
    }

    fn normalize_managed_service(mut svc: ManagedServiceConfig) -> ManagedServiceConfig {
        svc.id = svc.id.trim().to_string();
        svc.name = normalize_opt_string(svc.name);
        svc.description = normalize_opt_string(svc.description);
        svc.command = normalize_opt_string(svc.command);
        svc.script = normalize_opt_string(svc.script);
        svc.stop_command = normalize_opt_string(svc.stop_command);
        svc.cwd = normalize_opt_string(svc.cwd);
        svc.env = svc
            .env
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_string();
                if key.is_empty() {
                    None
                } else {
                    Some((key, v))
                }
            })
            .collect();
        svc
    }

    /// Inserts or updates a managed service specification in `config/schedules.yaml`.
    pub async fn upsert_managed_service(
        &self,
        workspace_id: &str,
        original_id: Option<&str>,
        service: ManagedServiceConfig,
    ) -> Result<ManagedServicesOverview, String> {
        let normalized = Self::normalize_managed_service(service);
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        match original_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                let Some(idx) = next_file.services.iter().position(|s| s.id == orig) else {
                    return Err(format!("managed service `{orig}` not found"));
                };
                next_file.services[idx] = normalized;
            }
            None => next_file.services.push(normalized),
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    /// Deletes a managed service entry from `config/schedules.yaml`.
    pub async fn delete_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServicesOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let before = next_file.services.len();
        next_file.services.retain(|s| s.id != service_id);
        if next_file.services.len() == before {
            return Err(format!("managed service `{service_id}` not found"));
        }
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    /// Enables or disables a managed service inside `config/schedules.yaml`.
    pub async fn toggle_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
        enabled: bool,
    ) -> Result<ManagedServicesOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let mut next_file = rt.schedules_file.clone();
        let Some(svc) = next_file.services.iter_mut().find(|s| s.id == service_id) else {
            return Err(format!("managed service `{service_id}` not found"));
        };
        svc.enabled = enabled;
        let yaml = serialize_schedules_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_schedules_yaml(workspace_id, &yaml).await
    }

    /// Lists live runtime statuses for managed services in `workspace_id`.
    pub async fn list_managed_services(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<ManagedServiceStatus>, String> {
        self.ensure_runtime(workspace_id).await?;
        Ok(self.services.list_statuses(Some(workspace_id)).await)
    }

    /// Starts a managed service and triggers MCP reconnect if needed.
    pub async fn start_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let status = self.services.start_service(workspace_id, service_id).await?;
        self.maybe_spawn_mcp_reconnect(workspace_id, rt).await;
        Ok(status)
    }

    /// Stops a managed service and returns its updated status.
    pub async fn stop_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        self.ensure_runtime(workspace_id).await?;
        self.services.stop_service(workspace_id, service_id).await
    }

    /// Restarts a managed service and triggers MCP reconnect if needed.
    pub async fn restart_managed_service(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let status = self
            .services
            .restart_service(workspace_id, service_id)
            .await?;
        self.maybe_spawn_mcp_reconnect(workspace_id, rt).await;
        Ok(status)
    }

    fn parse_last_fire_local(
        last_fire_ts: Option<&String>,
        last_run_at: Option<&String>,
    ) -> Option<chrono::DateTime<Local>> {
        last_fire_ts
            .or(last_run_at)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Local))
    }

    /// Lists scheduled workflows with upcoming fire previews and last skip/run status.
    pub async fn list_schedules(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ScheduleStatusItem>, String> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self.store.list_workspaces().await?;
        let last_fire_map = self.scheduler_last_fire.read().await.clone();
        let last_skip_map = self.scheduler_last_skip.read().await.clone();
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
        let interfaces = marklet_core::config::networks::list_active_local_interfaces();
        let now_local = Local::now();
        let mut items = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter {
                if ws.id != target_ws {
                    continue;
                }
            }

            let ws_path = Path::new(&ws.path);
            let wf_dir = ws_path.join("workflows");
            if wf_dir.exists() {
                let ws_config = load_workspace_config(ws_path).unwrap_or_default();
                if let Ok(entries) = std::fs::read_dir(&wf_dir) {
                    for entry in entries.flatten() {
                        if entry.path().extension().and_then(|x| x.to_str()) != Some("md") {
                            continue;
                        }
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let Ok(parsed) = parse_workflow_markdown(&raw) else {
                            continue;
                        };
                        let Some(sched) = &parsed.schedule else {
                            continue;
                        };

                        let key = (ws.id.clone(), format!("wf:{}", parsed.name));
                        let latest = self
                            .store
                            .latest_run_for_workflow(&ws.id, &parsed.name)
                            .await?;
                        let mem_ts = last_fire_map.get(&key);
                        let eval = evaluate_schedule_at(sched, &now_local);
                        let persisted_ts = eval
                            .rule_index
                            .and_then(|idx| sched.rules.get(idx).map(|r| schedule_rule_key(idx, r)))
                            .and_then(|rk| {
                                persisted_rule_states.get(&(
                                    ws.id.clone(),
                                    parsed.name.clone(),
                                    rk,
                                ))
                            })
                            .or_else(|| {
                                sched
                                    .rules
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(idx, r)| {
                                        persisted_rule_states.get(&(
                                            ws.id.clone(),
                                            parsed.name.clone(),
                                            schedule_rule_key(idx, r),
                                        ))
                                    })
                                    .max()
                            });
                        let effective_mem_or_persisted = persisted_ts.or(mem_ts);
                        let (last_trace_id, last_run_at, last_run_status) = match latest {
                            Some((tid, ts, st)) => (Some(tid), Some(ts), Some(st)),
                            None => (None, effective_mem_or_persisted.cloned(), None),
                        };

                        let last_fire_local = Self::parse_last_fire_local(
                            effective_mem_or_persisted,
                            last_run_at.as_ref(),
                        );
                        let upcoming_runs = if sched.enabled {
                            preview_next_fires_with_last_fire(
                                sched,
                                &now_local,
                                last_fire_local.as_ref(),
                                5,
                            )
                        } else {
                            Vec::new()
                        };
                        let next_run_at = upcoming_runs.first().map(|f| f.fire_at.clone());
                        let token_budget_status = self
                            .compute_token_budget_status(&ws.id, &ws_config, &parsed)
                            .await;
                        let effective_base = match eval.rule_index {
                            Some(idx) => effective_rule_input(sched, idx),
                            None => sched.input.clone(),
                        };
                        let merged_default = apply_input_defaults(&parsed, &effective_base);
                        let default_input = match merged_default {
                            Value::Object(ref map) if !map.is_empty() => Some(merged_default),
                            _ => None,
                        };
                        let last_skip_reason = last_skip_map.get(&key).cloned();
                        let (network_status, matched_network, unconfigured_networks) = self
                            .evaluate_schedule_network_gate(
                                &networks_file,
                                &sched.network,
                                &interfaces,
                            )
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
                            workflow_name: parsed.name,
                            expression: sched.expression.clone(),
                            enabled: sched.enabled,
                            last_run_at,
                            last_run_status,
                            last_trace_id,
                            next_run_at,
                            rules: sched.rules.clone(),
                            active_rule_index: eval.rule_index,
                            active_rule_label: eval.rule_label,
                            in_silent_window: eval.in_silent_window,
                            upcoming_runs,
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
            }
        }

        items.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        Ok(items)
    }

    /// Scans all workflows in scope (both scheduled and trigger-only `webhook` / `file_watch`
    /// workflows) and partitions them into state-derived `problems` (1 row per Workflow) and
    /// `healthy_autoruns` (including waiting-for-network and silent-window schedules).
    pub async fn get_overview_problems(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<OverviewProblemsResponse, String> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let workspaces = self.store.list_workspaces().await?;
        let last_fire_map = self.scheduler_last_fire.read().await.clone();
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
        let interfaces = marklet_core::config::networks::list_active_local_interfaces();
        let now_local = Local::now();

        let mut problems: Vec<ProblemWorkflowItem> = Vec::new();
        let mut healthy_autoruns: Vec<HealthyAutorunItem> = Vec::new();

        for ws in workspaces {
            if let Some(target_ws) = ws_filter {
                if ws.id != target_ws {
                    continue;
                }
            }
            let ws_path = Path::new(&ws.path);
            let wf_dir = ws_path.join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let ws_config = load_workspace_config(ws_path).unwrap_or_default();
            let cached = self.get_cached_workspace_workflows(&wf_dir).await;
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

                let (network_status, _matched_net, unconfigured_networks) =
                    if let Some(sched) = &parsed.schedule {
                        self.evaluate_schedule_network_gate(
                            &networks_file,
                            &sched.network,
                            &interfaces,
                        )
                        .await
                    } else {
                        (None, None, Vec::new())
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
                        ProblemWorkflowKind::TokenBudgetExceeded => None,
                        ProblemWorkflowKind::UnconfiguredNetwork => None,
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

                if has_active_autorun {
                    let latest_run = self
                        .store
                        .latest_run_for_workflow(&ws.id, &wf_name)
                        .await
                        .ok()
                        .flatten();
                    let (schedule_expression, next_run_at, in_silent_window, network) =
                        if let Some(sched) = &parsed.schedule {
                            let eval = evaluate_schedule_at(sched, &now_local);
                            let key = (ws.id.clone(), format!("wf:{wf_name}"));
                            let mem_ts = last_fire_map.get(&key);
                            let persisted_ts = eval
                                .rule_index
                                .and_then(|idx| {
                                    sched.rules.get(idx).map(|r| schedule_rule_key(idx, r))
                                })
                                .and_then(|rk| {
                                    persisted_rule_states.get(&(
                                        ws.id.clone(),
                                        wf_name.clone(),
                                        rk,
                                    ))
                                })
                                .or_else(|| {
                                    sched
                                        .rules
                                        .iter()
                                        .enumerate()
                                        .filter_map(|(idx, r)| {
                                            persisted_rule_states.get(&(
                                                ws.id.clone(),
                                                wf_name.clone(),
                                                schedule_rule_key(idx, r),
                                            ))
                                        })
                                        .max()
                                });
                            let last_run_at_ref = latest_run.as_ref().map(|(_, ts, _)| ts);
                            let last_fire_local = Self::parse_last_fire_local(
                                persisted_ts.or(mem_ts),
                                last_run_at_ref,
                            );
                            let next_at = if sched.enabled {
                                preview_next_fires_with_last_fire(
                                    sched,
                                    &now_local,
                                    last_fire_local.as_ref(),
                                    1,
                                )
                                .first()
                                .map(|f| f.fire_at.clone())
                            } else {
                                None
                            };
                            (
                                Some(sched.expression.clone()),
                                next_at,
                                eval.in_silent_window,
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

    /// Aggregates runs and notable unattended-operations events since `since_iso`,
    /// hydrating workflow display titles from workspace files.
    pub async fn get_overview_since(
        &self,
        since_iso: &str,
        workspace_id: Option<&str>,
    ) -> Result<marklet_core::store::turso::OverviewSinceResponse, String> {
        let mut resp = self
            .store
            .overview_since(since_iso, workspace_id)
            .await?;

        if !resp.notable_events.is_empty() {
            let mut titles_by_key: HashMap<(String, String), String> = HashMap::new();
            let ws_ids: std::collections::HashSet<String> = resp
                .notable_events
                .iter()
                .map(|e| e.workspace_id.clone())
                .collect();
            let mut ws_paths_map: HashMap<String, std::path::PathBuf> = HashMap::new();
            if let Ok(workspaces) = self.store.list_workspaces().await {
                for ws in workspaces {
                    if ws_ids.contains(&ws.id) {
                        ws_paths_map.insert(ws.id, Path::new(&ws.path).join("workflows"));
                    }
                }
            }
            {
                let runtimes = self.runtimes.read().await;
                for (id, rt) in runtimes.iter() {
                    if ws_ids.contains(id) {
                        ws_paths_map
                            .entry(id.clone())
                            .or_insert_with(|| Path::new(&rt.workspace.path).join("workflows"));
                    }
                }
            }
            for (ws_id, wf_dir) in ws_paths_map {
                let cached = self.get_cached_workspace_workflows(&wf_dir).await;
                for parsed in &cached.workflows {
                    if let Some(title) = parsed
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        titles_by_key.insert((ws_id.clone(), parsed.name.clone()), title.to_string());
                    }
                }
            }
            for ev in &mut resp.notable_events {
                if let Some(title) = titles_by_key.get(&(ev.workspace_id.clone(), ev.workflow_name.clone())) {
                    ev.workflow_title = Some(title.clone());
                }
            }
        }

        Ok(resp)
    }

    /// Computes SQLite database, WAL, and workspace JSONL trace log storage usage.
    pub async fn get_storage_stats(&self) -> Result<StorageStatsOverview, String> {
        let db_path = self.marklet_home.join("state.db");
        let wal_path = self.marklet_home.join("state.db-wal");
        let db_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        let wal_bytes = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);

        let counts = self.store.storage_counts().await?;
        let workspaces = self.store.list_workspaces().await?;
        let ws_paths: Vec<std::path::PathBuf> = workspaces
            .iter()
            .map(|ws| std::path::PathBuf::from(&ws.path))
            .collect();
        let marklet_home_for_stats = self.marklet_home.clone();
        let (trace_log_files, trace_logs_bytes, attachment_bytes) =
            tokio::task::spawn_blocking(move || {
                let mut total_files = 0usize;
                let mut total_bytes = 0u64;
                for ws_path in ws_paths {
                    let (files, bytes) =
                        marklet_core::store::trace_jsonl::workspace_trace_logs_usage(&ws_path);
                    total_files += files;
                    total_bytes = total_bytes.saturating_add(bytes);
                }
                let (_, att_bytes) =
                    marklet_core::attachments::attachments_dir_usage(&marklet_home_for_stats);
                (total_files, total_bytes, att_bytes)
            })
            .await
            .map_err(|e| e.to_string())?;

        let total_bytes = db_bytes
            .saturating_add(wal_bytes)
            .saturating_add(trace_logs_bytes)
            .saturating_add(attachment_bytes);
        Ok(StorageStatsOverview {
            db_bytes,
            wal_bytes,
            trace_logs_bytes,
            trace_log_files,
            total_bytes,
            runs_count: counts.runs_count,
            empty_patrol_runs_count: counts.empty_patrol_runs_count,
            steps_count: counts.steps_count,
        })
    }

    /// Applies tiered retention pruning across SQLite and JSONL trace logs, optionally running VACUUM.
    pub async fn run_storage_cleanup(
        &self,
        request_vacuum: bool,
    ) -> Result<StorageCleanupResult, String> {
        let _guard = self.storage_cleanup_lock.lock().await;
        let before = self.get_storage_stats().await?;
        let prefs =
            marklet_core::config::preferences::load_preferences_with_status(&self.marklet_home).0;

        let prune_res = self.store.prune_history(&prefs.retention).await?;
        let workspaces = self.store.list_workspaces().await?;
        let ws_paths: Vec<std::path::PathBuf> = workspaces
            .iter()
            .map(|ws| std::path::PathBuf::from(&ws.path))
            .collect();
        let keep_days = prefs.retention.trace_log_retention_days;
        let retention_policy = prefs.retention.clone();
        let marklet_home_for_cleanup = self.marklet_home.clone();
        let deleted_log_files = tokio::task::spawn_blocking(move || {
            let mut removed = 0usize;
            for ws_path in ws_paths {
                let (files_removed, _) =
                    marklet_core::store::trace_jsonl::prune_workspace_trace_logs(
                        &ws_path, keep_days,
                    );
                removed += files_removed;
            }
            let _ = marklet_core::store::turso::prune_expired_attachments(
                &marklet_home_for_cleanup,
                &retention_policy,
            );
            removed
        })
        .await
        .map_err(|e| e.to_string())?;

        let should_vacuum = (request_vacuum
            || prune_res.deleted_runs >= 100
            || (prune_res.deleted_runs >= 50 && before.db_bytes >= 16 * 1024 * 1024))
            && self.active_runs.load(Ordering::Relaxed) == 0;
        let mut vacuumed = false;
        if should_vacuum && self.store.compact_database().await.is_ok() {
            vacuumed = true;
        }
        marklet_core::memory::reclaim_process_memory();

        let storage = self.get_storage_stats().await?;
        let freed_bytes = before.total_bytes.saturating_sub(storage.total_bytes);

        if prune_res.deleted_runs > 0 {
            for ws in workspaces {
                let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
                    workspace_id: ws.id,
                });
            }
        }

        Ok(StorageCleanupResult {
            deleted_runs: prune_res.deleted_runs,
            deleted_steps: prune_res.deleted_steps,
            deleted_log_files,
            freed_bytes,
            vacuumed,
            storage,
        })
    }

    /// Dispatches an in-process HTTP request against the daemon Axum router (zero TCP overhead).
    pub async fn in_process_request(
        self: &Arc<Self>,
        method_str: &str,
        path: &str,
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        self.in_process_request_with_headers(method_str, path, &[], body)
            .await
    }

    /// Dispatches an in-process HTTP request with custom headers against the daemon Axum router.
    pub async fn in_process_request_with_headers(
        self: &Arc<Self>,
        method_str: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        let method = Method::from_bytes(method_str.as_bytes()).map_err(|e| e.to_string())?;
        let app = {
            let mut guard = self
                .in_process_router
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard
                .get_or_insert_with(|| routes::router(self.clone()))
                .clone()
        };
        let mut req_builder = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            req_builder = req_builder.header(*k, *v);
        }
        let has_content_type = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        let req_body = if let Some(b) = body {
            if !has_content_type {
                req_builder = req_builder.header("content-type", "application/json");
            }
            Body::from(b)
        } else {
            Body::empty()
        };
        let req = req_builder.body(req_body).map_err(|e| e.to_string())?;
        let Ok(resp) = app.oneshot(req).await;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        Ok((status, text))
    }
}
