use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Local, Utc};
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::schedule::{
    cron_matches, effective_rule_input, evaluate_schedule_at, schedule_rule_key,
    NormalizedSchedule, ScheduleKind,
};
use marklet_core::config::template::{render_string, render_tool_args, RunContext};
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, DiagnosticSeverity, ParsedWorkflow,
    WorkflowValidationOptions,
};
use marklet_core::config::workspace::resolve_effective_token_budget;
use marklet_core::engine::events::{
    RunEvent, RunOrigin, RunRecord, RunStatus, AUTO_RUN_SUSPENSION_THRESHOLD,
};
use marklet_core::engine::runner::{
    apply_input_defaults, check_workflow_token_budget, validate_run_input,
};
use marklet_core::llm::TokenUsage;
use serde_json::Value;

use crate::file_watch_matcher::{
    build_trigger_notify_watcher, canonicalize_event_path, compile_watch_pattern, constant_time_eq,
    map_notify_event_kind, CompiledFileWatch, PendingFileWatchEvent,
};
use crate::types::{RunConversationInput, ScheduleNetworkStatus, StartRunRequest};
use crate::DaemonState;

impl DaemonState {
    /// Starts the periodic cron and interval schedule evaluator loop.
    pub async fn start_scheduler(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._scheduler_stop.write().await;
            *guard = Some(stop_tx);
        }

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            // Skip immediate first tick so startup settles cleanly before interval triggers.
            ticker.tick().await;
            let mut last_storage_cleanup = Instant::now();

            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = ticker.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        state.run_scheduler_tick().await;
                        if last_storage_cleanup.elapsed() >= Duration::from_secs(600) {
                            last_storage_cleanup = Instant::now();
                            let _ = state.run_storage_cleanup(false).await;
                        }
                    }
                }
            }
        });
    }

    pub(crate) async fn get_cached_workspace_workflows(
        &self,
        wf_dir: &Path,
    ) -> Arc<crate::CachedWorkflowDir> {
        let Ok(entries) = std::fs::read_dir(wf_dir) else {
            return Arc::new(crate::CachedWorkflowDir {
                fingerprint: Vec::new(),
                workflows: Vec::new(),
                resolved_names: Vec::new(),
                avail_names: HashSet::new(),
                contracts: HashMap::new(),
            });
        };

        let mut files: Vec<(String, PathBuf, u64, Option<std::time::SystemTime>)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            let Some(file_name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let meta = entry.metadata().ok();
            let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = meta.and_then(|m| m.modified().ok());
            files.push((file_name, path, len, modified));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let fingerprint: Vec<(String, u64, Option<std::time::SystemTime>)> =
            files.iter().map(|(n, _, l, m)| (n.clone(), *l, *m)).collect();

        {
            let cache = self.workflow_dir_cache.read().await;
            if let Some(hit) = cache.get(wf_dir)
                && hit.fingerprint == fingerprint
            {
                return Arc::clone(hit);
            }
        }

        let mut workflows: Vec<Arc<ParsedWorkflow>> = Vec::with_capacity(files.len());
        let mut resolved_names: Vec<String> = Vec::with_capacity(files.len());
        let mut avail_names = HashSet::new();
        let mut contracts: HashMap<String, ParsedWorkflow> = HashMap::new();
        for (_, path, _, _) in files {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string);
            if let Some(stem) = &stem {
                avail_names.insert(stem.clone());
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(parsed) = parse_workflow_markdown(&raw) else {
                continue;
            };
            let resolved_name = if parsed.name.trim().is_empty() {
                stem.clone().unwrap_or_default()
            } else {
                parsed.name.clone()
            };
            if !parsed.name.trim().is_empty() {
                avail_names.insert(parsed.name.clone());
                contracts.insert(parsed.name.clone(), parsed.clone());
            }
            if let Some(stem) = stem {
                contracts.entry(stem).or_insert_with(|| parsed.clone());
            }
            resolved_names.push(resolved_name);
            workflows.push(Arc::new(parsed));
        }

        let built = Arc::new(crate::CachedWorkflowDir {
            fingerprint,
            workflows,
            resolved_names,
            avail_names,
            contracts,
        });
        {
            let mut cache = self.workflow_dir_cache.write().await;
            cache.insert(wf_dir.to_path_buf(), Arc::clone(&built));
        }
        built
    }

    /// Runs one scheduler tick at current local wall-clock time across all workspaces.
    pub async fn run_scheduler_tick(self: &Arc<Self>) {
        self.run_scheduler_tick_at(Local::now()).await;
    }

    /// Runs one scheduler tick evaluated at `now_local`, returning immediately after spawning due runs.
    pub async fn run_scheduler_tick_at(self: &Arc<Self>, now_local: DateTime<Local>) {
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return;
        };
        let now_utc = now_local.with_timezone(&Utc);
        let now_utc_str = now_utc.to_rfc3339();

        let mut networks_ctx: Option<(
            marklet_core::config::networks::NetworksYamlFile,
            HashSet<String>,
            Vec<marklet_core::config::networks::LocalNetInterface>,
        )> = None;

        for ws in workspaces {
            let wf_dir = Path::new(&ws.path).join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let cached_wfs = self.get_cached_workspace_workflows(&wf_dir).await;
            let has_enabled_schedule = cached_wfs
                .workflows
                .iter()
                .any(|p| p.schedule.as_ref().is_some_and(|s| s.enabled));
            if !has_enabled_schedule {
                continue;
            }

            let Ok(rt) = self.ensure_runtime(&ws.id).await else {
                continue;
            };
            let mut ws_validation_ctx: Option<(
                HashSet<String>,
                HashSet<String>,
                HashSet<String>,
                HashMap<String, Value>,
                HashSet<String>,
                HashSet<String>,
                HashSet<String>,
            )> = None;

            for parsed in &cached_wfs.workflows {
                let Some(sched) = &parsed.schedule else {
                    continue;
                };
                if !sched.enabled {
                    continue;
                }
                if self
                    .store
                    .is_autorun_suspended(&ws.id, &parsed.name)
                    .await
                    .unwrap_or(false)
                {
                    continue;
                }

                let eval = evaluate_schedule_at(sched, &now_local);
                let Some(active_rule_idx) = eval.rule_index else {
                    continue;
                };
                let Some(active_rule) = sched.rules.get(active_rule_idx) else {
                    continue;
                };
                let rule_key = schedule_rule_key(active_rule_idx, active_rule);
                let last_fire_utc = self
                    .store
                    .get_schedule_rule_last_fire(&ws.id, &parsed.name, &rule_key)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                    .map(|dt| dt.with_timezone(&Utc));

                let decision = evaluate_schedule_rule_due(sched, last_fire_utc, &now_local);
                if matches!(
                    decision,
                    ScheduleRuleTickDecision::NoActiveRule
                        | ScheduleRuleTickDecision::NotDue { .. }
                ) {
                    continue;
                }

                if networks_ctx.is_none() {
                    let networks_file = self.load_networks_yaml_best_effort();
                    let configured_networks: HashSet<String> =
                        networks_file.networks.keys().cloned().collect();
                    let interfaces = marklet_core::config::networks::list_active_local_interfaces();
                    networks_ctx = Some((networks_file, configured_networks, interfaces));
                }
                let (networks_file, configured_networks, interfaces) = networks_ctx
                    .as_ref()
                    .expect("networks_ctx initialized");

                if ws_validation_ctx.is_none() {
                    let reg_tools = rt.registry.registered_names().await;
                    let approval_tools = rt.registry.approval_gated_names().await;
                    let unapproved_host_se = rt.registry.unapproved_host_side_effect_names().await;
                    let tool_output_schemas = rt.registry.tool_output_schemas().await;
                    let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
                    let configured_mcp = rt.configured_mcp_servers();
                    let configured_a2a = rt.configured_a2a_peers();
                    ws_validation_ctx = Some((
                        reg_tools,
                        approval_tools,
                        unapproved_host_se,
                        tool_output_schemas,
                        reg_models,
                        configured_mcp,
                        configured_a2a,
                    ));
                }
                let (
                    reg_tools,
                    approval_tools,
                    unapproved_host_se,
                    tool_output_schemas,
                    reg_models,
                    configured_mcp,
                    configured_a2a,
                ) = ws_validation_ctx
                    .as_ref()
                    .expect("ws_validation_ctx initialized");

                let diags = validate_workflow_with_options(
                    parsed,
                    &WorkflowValidationOptions {
                        registered_tools: Some(reg_tools),
                        approval_gated_tools: Some(approval_tools),
                        unapproved_host_side_effect_tools: Some(unapproved_host_se),
                        registered_models: Some(reg_models),
                        model_configs: Some(&rt.models),
                        default_model: rt.default_model.as_deref(),
                        available_workflows: Some(&cached_wfs.avail_names),
                        configured_mcp_servers: Some(configured_mcp),
                        configured_a2a_peers: Some(configured_a2a),
                        workflow_contracts: Some(&cached_wfs.contracts),
                        tool_output_schemas: Some(tool_output_schemas),
                        workspace_dir: Some(Path::new(&ws.path)),
                        marklet_home: Some(&self.marklet_home),
                        connections: Some(&rt.connections_file.connections),
                        actors: Some(&rt.actors_file),
                        configured_networks: Some(configured_networks),
                    },
                );
                if diags.iter().any(|d| d.severity == DiagnosticSeverity::Error) {
                    continue;
                }

                let (is_catch_up, advance_on_network_skip) = match decision {
                    ScheduleRuleTickDecision::NoActiveRule
                    | ScheduleRuleTickDecision::NotDue { .. } => continue,
                    ScheduleRuleTickDecision::SeedOnly { rule_key, .. }
                    | ScheduleRuleTickDecision::ResetClock { rule_key, .. } => {
                        let _ = self
                            .store
                            .upsert_schedule_rule_last_fire(
                                &ws.id,
                                &parsed.name,
                                &rule_key,
                                &now_utc_str,
                            )
                            .await;
                        continue;
                    }
                    ScheduleRuleTickDecision::Due {
                        is_catch_up,
                        advance_on_network_skip,
                        ..
                    } => (is_catch_up, advance_on_network_skip),
                };

                if !sched.network.is_empty() {
                    let (net_status, _, _) = self
                        .evaluate_schedule_network_gate(networks_file, &sched.network, interfaces)
                        .await;
                    if net_status != Some(ScheduleNetworkStatus::Matched) {
                        // Default cron skips missed wall-clock minutes without catch-up;
                        // interval rules and `catch_up: true` cron rules leave `schedule_rule_state`
                        // untouched so a single catch-up fires upon rejoining the matching network.
                        if advance_on_network_skip {
                            let _ = self
                                .store
                                .upsert_schedule_rule_last_fire(
                                    &ws.id,
                                    &parsed.name,
                                    &rule_key,
                                    &now_utc_str,
                                )
                                .await;
                        } else if last_fire_utc.is_none() {
                            // First-run exact-minute match on a `catch_up: true` cron rule while
                            // off-network: anchor 1 minute before `now` so rejoining the network
                            // later inside the window catches up this missed slot once.
                            let prior_min = (now_utc - chrono::Duration::seconds(60)).to_rfc3339();
                            let _ = self
                                .store
                                .upsert_schedule_rule_last_fire(
                                    &ws.id,
                                    &parsed.name,
                                    &rule_key,
                                    &prior_min,
                                )
                                .await;
                        }
                        continue;
                    }
                }

                let _ = self
                    .store
                    .upsert_schedule_rule_last_fire(
                        &ws.id,
                        &parsed.name,
                        &rule_key,
                        &now_utc_str,
                    )
                    .await;

                let key = (ws.id.clone(), format!("wf:{}", parsed.name));

                // Prevent overlapping scheduled runs when already active or waiting approval.
                if self.has_inflight_run(&ws.id, &parsed.name).await {
                    continue;
                }

                if let Some((budget, _)) =
                    resolve_effective_token_budget(parsed, &rt.workspace_config)
                {
                    if let Err(reason) = check_workflow_token_budget(
                        &self.store,
                        &ws.id,
                        &parsed.name,
                        budget,
                        None,
                        0,
                    )
                    .await
                    {
                        {
                            let mut guard = self.scheduler_last_fire.write().await;
                            guard.insert(key.clone(), now_utc_str.clone());
                        }
                        {
                            let mut skip_guard = self.scheduler_last_skip.write().await;
                            skip_guard.insert(key.clone(), reason);
                        }
                        continue;
                    }
                }

                {
                    let mut skip_guard = self.scheduler_last_skip.write().await;
                    skip_guard.remove(&key);
                }
                {
                    let mut guard = self.scheduler_last_fire.write().await;
                    guard.insert(key.clone(), now_utc_str.clone());
                }

                let state_c = Arc::clone(self);
                let req = StartRunRequest {
                    workspace_id: ws.id.clone(),
                    workflow_name: parsed.name.clone(),
                    input: effective_rule_input(sched, active_rule_idx),
                    session_id: None,
                    source: "schedule".to_string(),
                    origin: Some(RunOrigin {
                        kind: "schedule".to_string(),
                        trigger_id: None,
                        catch_up: is_catch_up,
                    }),
                    actor: None,
                    conversation: None,
                };
                tokio::spawn(async move {
                    let _ = state_c.start_run(req).await;
                });
            }
        }
    }

    async fn has_inflight_run(&self, workspace_id: &str, workflow_name: &str) -> bool {
        self.store
            .has_inflight_run(workspace_id, workflow_name)
            .await
            .unwrap_or(false)
    }

    /// Persists a failed run record when a webhook or file-watch trigger receives invalid input.
    pub async fn record_trigger_failure(
        self: &Arc<Self>,
        workspace_id: &str,
        workflow_name: &str,
        trigger_id: &str,
        source: &str,
        raw_input: Value,
        error_message: String,
    ) -> Result<RunRecord, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let now = Utc::now().to_rfc3339();
        let failed_actor = Actor::default_for_origin(source, Some(trigger_id))
            .with_resolved_groups(&rt.actors_file);
        let rec = RunRecord {
            trace_id,
            session_id,
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: workflow_name.to_string(),
            source: source.to_string(),
            origin: RunOrigin {
                kind: source.to_string(),
                trigger_id: Some(trigger_id.to_string()),
                catch_up: false,
            },
            actor: failed_actor,
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Failed,
            input_json: rt.redactor.redact_json(&raw_input),
            final_output: None,
            error: Some(error_message),
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: now.clone(),
            finished_at: Some(now),
            recovery_events: Vec::new(),
        };
        self.store.insert_run(&rec).await?;
        let autorun_outcome = self
            .store
            .apply_run_terminal_autorun_transition(&rec)
            .await
            .unwrap_or_default();
        let _ = self.events_tx.send(RunEvent::RunFinished {
            run: rec.clone(),
            autorun_streak: autorun_outcome.streak_transition,
        });
        if let Some(state) = autorun_outcome.state_changed {
            let _ = self.events_tx.send(RunEvent::AutorunStateChanged {
                workspace_id: rec.workspace_id.clone(),
                workflow_name: rec.workflow_name.clone(),
                state,
            });
        }
        Ok(rec)
    }

    /// Authenticates an incoming webhook trigger request and launches a workflow run.
    pub async fn dispatch_webhook_trigger(
        self: &Arc<Self>,
        workspace_id: &str,
        workflow_name: &str,
        trigger_id: &str,
        headers: &HeaderMap,
        query: BTreeMap<String, String>,
        raw_body: &[u8],
    ) -> Result<String, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|_| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let detail = self
            .get_workflow_detail(workspace_id, workflow_name)
            .await
            .map_err(|_| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let workflow = detail
            .parsed
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;
        let trigger = workflow
            .triggers
            .iter()
            .find(|t| {
                t.enabled
                    && t.trigger_type.trim().eq_ignore_ascii_case("webhook")
                    && t.effective_id() == trigger_id
            })
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("trigger `{trigger_id}` not found")))?;

        let secret_ref = trigger
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    "webhook secret is not configured".to_string(),
                )
            })?;
        let expected_secret = rt
            .resolver
            .resolve_secret_ref(secret_ref, &rt.redactor)
            .map_err(|e| {
                (
                    StatusCode::UNAUTHORIZED,
                    format!("webhook secret is unavailable: {e}"),
                )
            })?;
        let presented_secret = headers
            .get("x-marklet-secret")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .or_else(|| {
                headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .and_then(|s| {
                        if s.len() >= 7 && s[..7].eq_ignore_ascii_case("bearer ") {
                            Some(s[7..].trim())
                        } else {
                            None
                        }
                    })
            })
            .unwrap_or("");
        if presented_secret.is_empty()
            || !constant_time_eq(presented_secret.as_bytes(), expected_secret.as_bytes())
        {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid or missing webhook secret".to_string(),
            ));
        }

        if self
            .store
            .is_autorun_suspended(workspace_id, &workflow.name)
            .await
            .unwrap_or(false)
        {
            let _ = self
                .store
                .insert_trigger_skip_event(
                    workspace_id,
                    &workflow.name,
                    "webhook",
                    Some(trigger_id),
                    "autorun_suspended",
                    Some("Auto-run suspended after repeated failures"),
                )
                .await;
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "autorun_suspended: Auto-run is suspended for workflow `{}` after {} consecutive failures. Resume it in Marklet before retrying.",
                    workflow.name, AUTO_RUN_SUSPENSION_THRESHOLD
                ),
            ));
        }

        let content_type_is_json = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase().contains("json"))
            .unwrap_or(false);
        let body_val = if raw_body.iter().all(|b| b.is_ascii_whitespace()) {
            Value::Object(serde_json::Map::new())
        } else {
            match serde_json::from_slice::<Value>(raw_body) {
                Ok(v) => v,
                Err(e) => {
                    if trigger.input.is_empty() || content_type_is_json {
                        let msg = format!("invalid_trigger_input: invalid JSON body: {e}");
                        let _ = self
                            .record_trigger_failure(
                                workspace_id,
                                &workflow.name,
                                trigger_id,
                                "webhook",
                                Value::String(String::from_utf8_lossy(raw_body).to_string()),
                                msg.clone(),
                            )
                            .await;
                        return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                    }
                    Value::String(String::from_utf8_lossy(raw_body).to_string())
                }
            }
        };

        let mut headers_map = serde_json::Map::new();
        for (k, v) in headers {
            let lower = k.as_str().to_ascii_lowercase();
            if lower == "x-marklet-secret" || lower == "authorization" {
                continue;
            }
            if let Ok(val_str) = v.to_str() {
                headers_map.insert(lower, Value::String(val_str.to_string()));
            }
        }
        let mut query_map = serde_json::Map::new();
        for (k, v) in query {
            query_map.insert(k, Value::String(v));
        }

        let mut extra_scope = serde_json::Map::new();
        extra_scope.insert("body".to_string(), body_val.clone());
        extra_scope.insert("headers".to_string(), Value::Object(headers_map));
        extra_scope.insert("query".to_string(), Value::Object(query_map));
        let trigger_ctx = RunContext {
            extra_scope,
            ..RunContext::default()
        };

        let mapped_actor = if let Some(actor_map) = &trigger.actor {
            let rendered_id = match render_string(&actor_map.id, &trigger_ctx) {
                Ok(s) => s.trim().to_string(),
                Err(e) => {
                    let msg = format!("invalid_trigger_input: failed to render webhook actor.id: {e}");
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            };
            if rendered_id.is_empty() {
                let msg = format!(
                    "invalid_trigger_input: webhook trigger `{trigger_id}` rendered empty actor.id"
                );
                let _ = self
                    .record_trigger_failure(
                        workspace_id,
                        &workflow.name,
                        trigger_id,
                        "webhook",
                        body_val,
                        msg.clone(),
                    )
                    .await;
                return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
            }
            let display_name = match &actor_map.display_name {
                None => None,
                Some(dn_tpl) => render_string(dn_tpl, &trigger_ctx)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            };
            Some(Actor {
                kind: ActorKind::User,
                id: rendered_id,
                display_name,
                groups: Vec::new(),
            })
        } else {
            None
        };

        let mapped_conversation_key = if let Some(conv_cfg) = &trigger.conversation {
            if workflow.conversation.is_none() {
                let msg = format!(
                    "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                    workflow.name
                );
                let _ = self
                    .record_trigger_failure(
                        workspace_id,
                        &workflow.name,
                        trigger_id,
                        "webhook",
                        body_val,
                        msg.clone(),
                    )
                    .await;
                return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
            }
            let rendered_key = match render_string(&conv_cfg.key, &trigger_ctx) {
                Ok(s) => s.trim().to_string(),
                Err(e) => {
                    let msg = format!(
                        "conversation_key_empty: failed to render webhook conversation.key: {e}"
                    );
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            };
            if rendered_key.is_empty() {
                let msg = format!(
                    "conversation_key_empty: webhook trigger `{trigger_id}` rendered empty conversation.key"
                );
                let _ = self
                    .record_trigger_failure(
                        workspace_id,
                        &workflow.name,
                        trigger_id,
                        "webhook",
                        body_val,
                        msg.clone(),
                    )
                    .await;
                return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
            }
            Some(rendered_key)
        } else {
            None
        };

        let candidate = if !trigger.input.is_empty() {
            match render_tool_args(&trigger.input, &trigger_ctx) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("invalid_trigger_input: failed to render trigger input: {e}");
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            }
        } else {
            match &body_val {
                Value::Object(_) => body_val.clone(),
                _ => {
                    let msg = "invalid_trigger_input: webhook JSON body must be an object when `trigger.input` is omitted".to_string();
                    let _ = self
                        .record_trigger_failure(
                            workspace_id,
                            &workflow.name,
                            trigger_id,
                            "webhook",
                            body_val,
                            msg.clone(),
                        )
                        .await;
                    return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
                }
            }
        };

        let input = apply_input_defaults(&workflow, &candidate);
        if let Err(e) = validate_run_input(&workflow, &input) {
            let msg = format!("invalid_trigger_input: {e}");
            let _ = self
                .record_trigger_failure(
                    workspace_id,
                    &workflow.name,
                    trigger_id,
                    "webhook",
                    input,
                    msg.clone(),
                )
                .await;
            return Err((StatusCode::UNPROCESSABLE_ENTITY, msg));
        }

        let run = self
            .start_run(StartRunRequest {
                workspace_id: workspace_id.to_string(),
                workflow_name: workflow.name.clone(),
                input,
                session_id: None,
                source: "webhook".to_string(),
                origin: Some(RunOrigin {
                    kind: "webhook".to_string(),
                    trigger_id: Some(trigger_id.to_string()),
                    catch_up: false,
                }),
                actor: mapped_actor,
                conversation: mapped_conversation_key
                    .map(|key| RunConversationInput { key }),
            })
            .await
            .map_err(|e| {
                let status = if e.starts_with("conversation_queue_full:") {
                    StatusCode::TOO_MANY_REQUESTS
                } else if e.starts_with("conversation_not_declared:")
                    || e.starts_with("conversation_key_empty:")
                {
                    StatusCode::UNPROCESSABLE_ENTITY
                } else {
                    StatusCode::BAD_REQUEST
                };
                (status, e)
            })?;
        Ok(run.trace_id)
    }

    /// Rebuilds active `file_watch` watchers when workflows change.
    pub async fn refresh_trigger_watchers(&self) {
        if !self.trigger_watcher_started.load(Ordering::SeqCst)
            || self.shutdown_done.load(Ordering::SeqCst)
        {
            return;
        }
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if self.trigger_watcher_tx.send(ack_tx).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
        }
    }

    async fn collect_file_watch_triggers(&self) -> (Vec<PathBuf>, Vec<CompiledFileWatch>) {
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return (Vec::new(), Vec::new());
        };
        let mut watch_dirs: HashSet<PathBuf> = HashSet::new();
        let mut compiled = Vec::new();

        for ws in workspaces {
            let ws_dir = PathBuf::from(&ws.path);
            let wf_dir = ws_dir.join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let ws_canon = canonicalize_event_path(&ws_dir);
            let Ok(entries) = std::fs::read_dir(&wf_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|x| x.to_str()) != Some("md") {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(parsed) = parse_workflow_markdown(&raw) else {
                    continue;
                };
                for trig in parsed.triggers {
                    if !trig.enabled
                        || !trig.trigger_type.trim().eq_ignore_ascii_case("file_watch")
                        || trig.paths.is_empty()
                    {
                        continue;
                    }
                    let Ok(debounce_ms) = trig.debounce_ms() else {
                        continue;
                    };
                    let events: HashSet<String> = trig.effective_events().into_iter().collect();
                    let mut matchers = Vec::new();
                    for raw_pat in &trig.paths {
                        if let Some((watch_dir, matcher)) =
                            compile_watch_pattern(&ws_dir, &ws_canon, raw_pat)
                        {
                            watch_dirs.insert(watch_dir);
                            matchers.push(matcher);
                        }
                    }
                    if !matchers.is_empty() {
                        compiled.push(CompiledFileWatch {
                            workspace_id: ws.id.clone(),
                            ws_canon: ws_canon.clone(),
                            workflow_name: parsed.name.clone(),
                            trigger_id: trig.effective_id().to_string(),
                            events,
                            debounce_ms,
                            matchers,
                        });
                    }
                }
            }
        }

        let mut dirs_vec: Vec<PathBuf> = watch_dirs.into_iter().collect();
        dirs_vec.sort();
        (dirs_vec, compiled)
    }

    /// Starts the debounced `file_watch` workflow trigger loop.
    pub async fn start_trigger_watcher(self: &Arc<Self>) {
        let Some(mut reload_rx) = self
            .trigger_watcher_rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
        else {
            return;
        };
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._trigger_watcher_stop.write().await;
            *guard = Some(stop_tx);
        }

        let (fs_tx, mut fs_rx) =
            tokio::sync::mpsc::unbounded_channel::<notify::Result<notify::Event>>();
        let (init_dirs, mut compiled) = self.collect_file_watch_triggers().await;
        let mut active_watcher = build_trigger_notify_watcher(&init_dirs, &fs_tx);
        self.trigger_watcher_started.store(true, Ordering::SeqCst);

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut pending: HashMap<(String, String, String, String), PendingFileWatchEvent> =
                HashMap::new();

            loop {
                let next_deadline = pending.values().map(|v| v.deadline).min();
                let sleep_fut = async {
                    match next_deadline {
                        Some(dl) => tokio::time::sleep_until(dl).await,
                        None => std::future::pending::<()>().await,
                    }
                };

                tokio::select! {
                    _ = &mut stop_rx => {
                        drop(active_watcher);
                        break;
                    }
                    msg = reload_rx.recv() => {
                        match msg {
                            Some(ack_tx) => {
                                let Some(state) = state_weak.upgrade() else {
                                    let _ = ack_tx.send(());
                                    break;
                                };
                                let (dirs, next_compiled) = state.collect_file_watch_triggers().await;
                                active_watcher = build_trigger_notify_watcher(&dirs, &fs_tx);
                                compiled = next_compiled;
                                let _ = ack_tx.send(());
                            }
                            None => break,
                        }
                    }
                    maybe_fs = fs_rx.recv() => {
                        let Some(res) = maybe_fs else {
                            break;
                        };
                        let Ok(ev) = res else {
                            continue;
                        };
                        let Some(kind) = map_notify_event_kind(&ev.kind) else {
                            continue;
                        };
                        for path in &ev.paths {
                            let canon = canonicalize_event_path(path);
                            if kind != "delete" && canon.is_dir() {
                                continue;
                            }
                            let canon_str = canon.to_string_lossy().to_string();
                            for sub in &compiled {
                                if !sub.events.contains(kind) {
                                    continue;
                                }
                                if let Ok(ws_rel) = canon.strip_prefix(&sub.ws_canon) {
                                    let ws_rel_s = ws_rel.to_string_lossy().replace('\\', "/");
                                    if (ws_rel_s == ".marklet"
                                        || ws_rel_s.starts_with(".marklet/")
                                        || ws_rel_s == ".git"
                                        || ws_rel_s.starts_with(".git/"))
                                        && !sub.matchers.iter().any(|m| m.allows_hidden_internal)
                                    {
                                        continue;
                                    }
                                }
                                let mut matched_rel: Option<String> = None;
                                for m in &sub.matchers {
                                    if let Ok(rel) = canon.strip_prefix(&m.base_canon) {
                                        let rel_s = rel.to_string_lossy().replace('\\', "/");
                                        if m.regex.is_match(&rel_s) {
                                            let eff_path = canon
                                                .strip_prefix(&sub.ws_canon)
                                                .map(|p| p.to_string_lossy().replace('\\', "/"))
                                                .unwrap_or_else(|_| canon_str.clone());
                                            matched_rel = Some(eff_path);
                                            break;
                                        }
                                    }
                                }
                                if let Some(effective_path) = matched_rel {
                                    let key = (
                                        sub.workspace_id.clone(),
                                        sub.workflow_name.clone(),
                                        sub.trigger_id.clone(),
                                        canon_str.clone(),
                                    );
                                    let deadline = tokio::time::Instant::now()
                                        + Duration::from_millis(sub.debounce_ms);
                                    pending.insert(
                                        key,
                                        PendingFileWatchEvent {
                                            deadline,
                                            workspace_id: sub.workspace_id.clone(),
                                            workflow_name: sub.workflow_name.clone(),
                                            trigger_id: sub.trigger_id.clone(),
                                            event_kind: kind.to_string(),
                                            path: canon_str.clone(),
                                            effective_path,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    _ = sleep_fut => {
                        let now = tokio::time::Instant::now();
                        let due_keys: Vec<_> = pending
                            .iter()
                            .filter(|(_, v)| v.deadline <= now)
                            .map(|(k, _)| k.clone())
                            .collect();
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        for k in due_keys {
                            if let Some(item) = pending.remove(&k) {
                                let state_c = state.clone();
                                tokio::spawn(async move {
                                    state_c.dispatch_file_watch_trigger(item).await;
                                });
                            }
                        }
                    }
                }
            }
        });
    }

    async fn dispatch_file_watch_trigger(self: &Arc<Self>, evt: PendingFileWatchEvent) {
        let Ok(detail) = self
            .get_workflow_detail(&evt.workspace_id, &evt.workflow_name)
            .await
        else {
            return;
        };
        let Some(workflow) = detail.parsed else {
            return;
        };
        let Some(trigger) = workflow.triggers.iter().find(|t| {
            t.enabled
                && t.trigger_type.trim().eq_ignore_ascii_case("file_watch")
                && t.effective_id() == evt.trigger_id
        }) else {
            return;
        };

        if self
            .store
            .is_autorun_suspended(&evt.workspace_id, &workflow.name)
            .await
            .unwrap_or(false)
        {
            let _ = self
                .store
                .insert_trigger_skip_event(
                    &evt.workspace_id,
                    &workflow.name,
                    "file_watch",
                    Some(&evt.trigger_id),
                    "autorun_suspended",
                    Some(&evt.effective_path),
                )
                .await;
            return;
        }

        let mut event_obj = serde_json::Map::new();
        event_obj.insert("path".to_string(), Value::String(evt.effective_path.clone()));
        event_obj.insert("abs_path".to_string(), Value::String(evt.path.clone()));
        event_obj.insert("kind".to_string(), Value::String(evt.event_kind.clone()));

        let candidate = if !trigger.input.is_empty() {
            let mut extra_scope = serde_json::Map::new();
            extra_scope.insert("event".to_string(), Value::Object(event_obj.clone()));
            extra_scope.insert("path".to_string(), Value::String(evt.effective_path.clone()));
            extra_scope.insert("kind".to_string(), Value::String(evt.event_kind.clone()));
            let ctx = RunContext {
                extra_scope,
                ..RunContext::default()
            };
            match render_tool_args(&trigger.input, &ctx) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "invalid_trigger_input: failed to render file_watch trigger input: {e}"
                    );
                    let _ = self
                        .record_trigger_failure(
                            &evt.workspace_id,
                            &workflow.name,
                            &evt.trigger_id,
                            "file_watch",
                            Value::Object(event_obj),
                            msg,
                        )
                        .await;
                    return;
                }
            }
        } else {
            let mut default_input = serde_json::Map::new();
            default_input.insert("path".to_string(), Value::String(evt.effective_path.clone()));
            default_input.insert("event".to_string(), Value::String(evt.event_kind.clone()));
            Value::Object(default_input)
        };

        let input = apply_input_defaults(&workflow, &candidate);
        if let Err(e) = validate_run_input(&workflow, &input) {
            let msg = format!("invalid_trigger_input: {e}");
            let _ = self
                .record_trigger_failure(
                    &evt.workspace_id,
                    &workflow.name,
                    &evt.trigger_id,
                    "file_watch",
                    input,
                    msg,
                )
                .await;
            return;
        }

        let _ = self
            .start_run(StartRunRequest {
                workspace_id: evt.workspace_id,
                workflow_name: workflow.name,
                input,
                session_id: None,
                source: "file_watch".to_string(),
                origin: Some(RunOrigin {
                    kind: "file_watch".to_string(),
                    trigger_id: Some(evt.trigger_id),
                    catch_up: false,
                }),
                actor: None,
                conversation: None,
            })
            .await;
    }
}

/// Maximum lookback window (14 days in minutes) when scanning missed cron slots for `catch_up: true`.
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
