use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderMap;
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::template::{render_string, render_tool_args, RunContext};
use marklet_core::config::workflow::{ParsedWorkflow, TriggerConfig};
use marklet_core::engine::events::{
    RunEvent, RunOrigin, RunRecord, RunStatus, AUTO_RUN_SUSPENSION_THRESHOLD,
};
use marklet_core::engine::runner::{apply_input_defaults, validate_run_input};
use marklet_core::llm::TokenUsage;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{AutorunEngine, AutorunError, AutorunLaunchParams};
use crate::file_watch_matcher::{
    build_trigger_notify_watcher, canonicalize_event_path, compile_watch_pattern, constant_time_eq,
    map_notify_event_kind, CompiledFileWatch, PendingFileWatchEvent,
};
use crate::types::RunConversationInput;

/// Transport-decoupled inbound webhook payload (`WebhookPayload::from_http` converts from Axum headers).
#[derive(Debug, Clone, Default)]
pub struct WebhookPayload<'a> {
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub body: &'a [u8],
}

impl<'a> WebhookPayload<'a> {
    /// Extracts lowercased UTF-8 headers, query parameters, and raw bytes from HTTP parts.
    pub fn from_http(
        headers: &HeaderMap,
        query: BTreeMap<String, String>,
        body: &'a [u8],
    ) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in headers {
            if let Ok(val_str) = v.to_str() {
                map.insert(k.as_str().to_ascii_lowercase(), val_str.to_string());
            }
        }
        Self {
            headers: map,
            query,
            body,
        }
    }
}

/// Local filesystem change event mapped onto a `file_watch` Trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWatchPayload {
    pub abs_path: String,
    pub effective_path: String,
    pub event_kind: String,
}

/// Unified external event payload for `AutorunEngine::dispatch_trigger`.
#[derive(Debug, Clone)]
pub enum TriggerRequest<'a> {
    Webhook(WebhookPayload<'a>),
    FileWatch(FileWatchPayload),
}

struct PreparedTriggerPayload {
    origin_kind: &'static str,
    skip_detail: Option<String>,
    raw_failure_value: Value,
    ctx: RunContext,
    actor_err_prefix: &'static str,
    input_err_prefix: &'static str,
    default_input: Result<Value, String>,
}

impl AutorunEngine {
    /// Authenticates and admits a `webhook` or `file_watch` `Trigger` through the unified
    /// admission pipeline (Auto-run Suspension gating, template rendering, input contract check,
    /// 3-failure streak accounting, and `RunSupervisor` launch).
    pub async fn dispatch_trigger(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        trigger_id: &str,
        req: TriggerRequest<'_>,
    ) -> Result<RunRecord, AutorunError> {
        let daemon = self
            .daemon()
            .ok_or_else(|| AutorunError::Internal("daemon shutting down".to_string()))?;
        let rt = daemon
            .ensure_runtime(workspace_id)
            .await
            .map_err(|_| AutorunError::NotFound(format!("trigger `{trigger_id}` not found")))?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let workflow = self
            .find_cached_workflow(&wf_dir, workflow_name)
            .ok_or_else(|| AutorunError::NotFound(format!("trigger `{trigger_id}` not found")))?;

        let expected_type = match &req {
            TriggerRequest::Webhook(_) => "webhook",
            TriggerRequest::FileWatch(_) => "file_watch",
        };
        let trigger = workflow
            .triggers
            .iter()
            .find(|t| {
                t.enabled
                    && t.trigger_type.trim().eq_ignore_ascii_case(expected_type)
                    && t.effective_id() == trigger_id
            })
            .ok_or_else(|| AutorunError::NotFound(format!("trigger `{trigger_id}` not found")))?;

        match req {
            TriggerRequest::Webhook(payload) => {
                self.authenticate_webhook(trigger, &rt, &payload)?;
                self.admit_webhook_trigger(&rt, &workflow, trigger, trigger_id, payload)
                    .await
            }
            TriggerRequest::FileWatch(payload) => {
                self.admit_file_watch_trigger(&rt, &workflow, trigger, trigger_id, payload)
                    .await
            }
        }
    }

    fn authenticate_webhook(
        &self,
        trigger: &TriggerConfig,
        rt: &Arc<crate::WorkspaceRuntime>,
        payload: &WebhookPayload<'_>,
    ) -> Result<(), AutorunError> {
        let secret_ref = trigger
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AutorunError::Unauthorized("webhook secret is not configured".to_string())
            })?;
        let expected_secret = rt
            .resolver
            .resolve_secret_ref(secret_ref, &rt.redactor)
            .map_err(|e| {
                AutorunError::Unauthorized(format!("webhook secret is unavailable: {e}"))
            })?;
        let presented_secret = payload
            .headers
            .get("x-marklet-secret")
            .map(String::as_str)
            .map(str::trim)
            .or_else(|| {
                payload
                    .headers
                    .get("authorization")
                    .map(String::as_str)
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
            return Err(AutorunError::Unauthorized(
                "invalid or missing webhook secret".to_string(),
            ));
        }
        Ok(())
    }

    async fn admit_webhook_trigger(
        &self,
        rt: &Arc<crate::WorkspaceRuntime>,
        workflow: &ParsedWorkflow,
        trigger: &TriggerConfig,
        trigger_id: &str,
        payload: WebhookPayload<'_>,
    ) -> Result<RunRecord, AutorunError> {
        self.check_and_record_suspension(
            &rt.workspace.id,
            &workflow.name,
            "webhook",
            trigger_id,
            Some("Auto-run suspended after repeated failures"),
        )
        .await?;

        let content_type_is_json = payload
            .headers
            .get("content-type")
            .map(|s| s.to_ascii_lowercase().contains("json"))
            .unwrap_or(false);
        let body_val = if payload.body.iter().all(|b| b.is_ascii_whitespace()) {
            Value::Object(serde_json::Map::new())
        } else {
            match serde_json::from_slice::<Value>(payload.body) {
                Ok(v) => v,
                Err(e) => {
                    if trigger.input.is_empty() || content_type_is_json {
                        let msg = format!("invalid_trigger_input: invalid JSON body: {e}");
                        let _ = self
                            .record_trigger_failure(
                                rt,
                                &workflow.name,
                                trigger_id,
                                "webhook",
                                Value::String(String::from_utf8_lossy(payload.body).to_string()),
                                msg.clone(),
                            )
                            .await;
                        return Err(AutorunError::InvalidTriggerInput(msg));
                    }
                    Value::String(String::from_utf8_lossy(payload.body).to_string())
                }
            }
        };

        let mut headers_map = serde_json::Map::new();
        for (k, v) in payload.headers {
            if k == "x-marklet-secret" || k == "authorization" {
                continue;
            }
            headers_map.insert(k, Value::String(v));
        }
        let mut query_map = serde_json::Map::new();
        for (k, v) in payload.query {
            query_map.insert(k, Value::String(v));
        }
        let mut extra_scope = serde_json::Map::new();
        extra_scope.insert("body".to_string(), body_val.clone());
        extra_scope.insert("headers".to_string(), Value::Object(headers_map));
        extra_scope.insert("query".to_string(), Value::Object(query_map));

        let default_input = match &body_val {
            Value::Object(_) => Ok(body_val.clone()),
            _ => Err("invalid_trigger_input: webhook JSON body must be an object when `trigger.input` is omitted".to_string()),
        };

        self.admit_prepared_trigger(
            rt,
            workflow,
            trigger,
            trigger_id,
            PreparedTriggerPayload {
                origin_kind: "webhook",
                skip_detail: Some("Auto-run suspended after repeated failures".to_string()),
                raw_failure_value: body_val,
                ctx: RunContext {
                    extra_scope,
                    ..RunContext::default()
                },
                actor_err_prefix: "webhook",
                input_err_prefix: "trigger input",
                default_input,
            },
            false,
        )
        .await
    }

    async fn admit_file_watch_trigger(
        &self,
        rt: &Arc<crate::WorkspaceRuntime>,
        workflow: &ParsedWorkflow,
        trigger: &TriggerConfig,
        trigger_id: &str,
        payload: FileWatchPayload,
    ) -> Result<RunRecord, AutorunError> {
        let mut event_obj = serde_json::Map::new();
        event_obj.insert("path".to_string(), Value::String(payload.effective_path.clone()));
        event_obj.insert("abs_path".to_string(), Value::String(payload.abs_path));
        event_obj.insert("kind".to_string(), Value::String(payload.event_kind.clone()));

        let mut extra_scope = serde_json::Map::new();
        extra_scope.insert("event".to_string(), Value::Object(event_obj.clone()));
        extra_scope.insert("path".to_string(), Value::String(payload.effective_path.clone()));
        extra_scope.insert("kind".to_string(), Value::String(payload.event_kind.clone()));

        let mut default_map = serde_json::Map::new();
        default_map.insert("path".to_string(), Value::String(payload.effective_path.clone()));
        default_map.insert("event".to_string(), Value::String(payload.event_kind));

        self.admit_prepared_trigger(
            rt,
            workflow,
            trigger,
            trigger_id,
            PreparedTriggerPayload {
                origin_kind: "file_watch",
                skip_detail: Some(payload.effective_path),
                raw_failure_value: Value::Object(event_obj),
                ctx: RunContext {
                    extra_scope,
                    ..RunContext::default()
                },
                actor_err_prefix: "file_watch",
                input_err_prefix: "file_watch trigger input",
                default_input: Ok(Value::Object(default_map)),
            },
            true,
        )
        .await
    }

    async fn check_and_record_suspension(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        origin_kind: &str,
        trigger_id: &str,
        skip_detail: Option<&str>,
    ) -> Result<(), AutorunError> {
        if self
            .store
            .is_autorun_suspended(workspace_id, workflow_name)
            .await
            .unwrap_or(false)
        {
            let _ = self
                .store
                .insert_trigger_skip_event_at(
                    workspace_id,
                    workflow_name,
                    origin_kind,
                    Some(trigger_id),
                    "autorun_suspended",
                    skip_detail,
                    self.clock.now_utc(),
                )
                .await;
            return Err(AutorunError::Suspended(format!(
                "autorun_suspended: Auto-run is suspended for workflow `{}` after {} consecutive failures. Resume it in Marklet before retrying.",
                workflow_name, AUTO_RUN_SUSPENSION_THRESHOLD
            )));
        }
        Ok(())
    }

    async fn admit_prepared_trigger(
        &self,
        rt: &Arc<crate::WorkspaceRuntime>,
        workflow: &ParsedWorkflow,
        trigger: &TriggerConfig,
        trigger_id: &str,
        prepared: PreparedTriggerPayload,
        check_suspension_now: bool,
    ) -> Result<RunRecord, AutorunError> {
        if check_suspension_now {
            self.check_and_record_suspension(
                &rt.workspace.id,
                &workflow.name,
                prepared.origin_kind,
                trigger_id,
                prepared.skip_detail.as_deref(),
            )
            .await?;
        }

        let mapped_actor = if let Some(actor_map) = &trigger.actor {
            let rendered_id = match render_string(&actor_map.id, &prepared.ctx) {
                Ok(s) => s.trim().to_string(),
                Err(e) => {
                    let msg = format!(
                        "invalid_trigger_input: failed to render {} actor.id: {e}",
                        prepared.actor_err_prefix
                    );
                    let _ = self
                        .record_trigger_failure(
                            rt,
                            &workflow.name,
                            trigger_id,
                            prepared.origin_kind,
                            prepared.raw_failure_value,
                            msg.clone(),
                        )
                        .await;
                    return Err(AutorunError::InvalidTriggerInput(msg));
                }
            };
            if rendered_id.is_empty() {
                let msg = format!(
                    "invalid_trigger_input: {} trigger `{trigger_id}` rendered empty actor.id",
                    prepared.actor_err_prefix
                );
                let _ = self
                    .record_trigger_failure(
                        rt,
                        &workflow.name,
                        trigger_id,
                        prepared.origin_kind,
                        prepared.raw_failure_value,
                        msg.clone(),
                    )
                    .await;
                return Err(AutorunError::InvalidTriggerInput(msg));
            }
            let display_name = match &actor_map.display_name {
                None => None,
                Some(dn_tpl) => render_string(dn_tpl, &prepared.ctx)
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
                        rt,
                        &workflow.name,
                        trigger_id,
                        prepared.origin_kind,
                        prepared.raw_failure_value,
                        msg.clone(),
                    )
                    .await;
                return Err(AutorunError::InvalidTriggerInput(msg));
            }
            let rendered_key = match render_string(&conv_cfg.key, &prepared.ctx) {
                Ok(s) => s.trim().to_string(),
                Err(e) => {
                    let msg = format!(
                        "conversation_key_empty: failed to render {} conversation.key: {e}",
                        prepared.actor_err_prefix
                    );
                    let _ = self
                        .record_trigger_failure(
                            rt,
                            &workflow.name,
                            trigger_id,
                            prepared.origin_kind,
                            prepared.raw_failure_value,
                            msg.clone(),
                        )
                        .await;
                    return Err(AutorunError::InvalidTriggerInput(msg));
                }
            };
            if rendered_key.is_empty() {
                let msg = format!(
                    "conversation_key_empty: {} trigger `{trigger_id}` rendered empty conversation.key",
                    prepared.actor_err_prefix
                );
                let _ = self
                    .record_trigger_failure(
                        rt,
                        &workflow.name,
                        trigger_id,
                        prepared.origin_kind,
                        prepared.raw_failure_value,
                        msg.clone(),
                    )
                    .await;
                return Err(AutorunError::InvalidTriggerInput(msg));
            }
            Some(rendered_key)
        } else {
            None
        };

        let candidate = if !trigger.input.is_empty() {
            match render_tool_args(&trigger.input, &prepared.ctx) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "invalid_trigger_input: failed to render {}: {e}",
                        prepared.input_err_prefix
                    );
                    let _ = self
                        .record_trigger_failure(
                            rt,
                            &workflow.name,
                            trigger_id,
                            prepared.origin_kind,
                            prepared.raw_failure_value,
                            msg.clone(),
                        )
                        .await;
                    return Err(AutorunError::InvalidTriggerInput(msg));
                }
            }
        } else {
            match prepared.default_input {
                Ok(v) => v,
                Err(msg) => {
                    let _ = self
                        .record_trigger_failure(
                            rt,
                            &workflow.name,
                            trigger_id,
                            prepared.origin_kind,
                            prepared.raw_failure_value,
                            msg.clone(),
                        )
                        .await;
                    return Err(AutorunError::InvalidTriggerInput(msg));
                }
            }
        };

        let input = apply_input_defaults(workflow, &candidate);
        if let Err(e) = validate_run_input(workflow, &input) {
            let msg = format!("invalid_trigger_input: {e}");
            let _ = self
                .record_trigger_failure(
                    rt,
                    &workflow.name,
                    trigger_id,
                    prepared.origin_kind,
                    input,
                    msg.clone(),
                )
                .await;
            return Err(AutorunError::InvalidTriggerInput(msg));
        }

        self.launch_autorun(AutorunLaunchParams {
            workspace_id: rt.workspace.id.clone(),
            workflow_name: workflow.name.clone(),
            input,
            source: prepared.origin_kind.to_string(),
            origin: Some(RunOrigin {
                kind: prepared.origin_kind.to_string(),
                trigger_id: Some(trigger_id.to_string()),
                catch_up: false,
            }),
            actor: mapped_actor,
            conversation: mapped_conversation_key.map(|key| RunConversationInput { key }),
            preflight_at: Some(self.clock.now_utc()),
        })
        .await
    }

    async fn record_trigger_failure(
        &self,
        rt: &Arc<crate::WorkspaceRuntime>,
        workflow_name: &str,
        trigger_id: &str,
        source: &str,
        raw_input: Value,
        error_message: String,
    ) -> Result<RunRecord, AutorunError> {
        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let now = self.clock.now_utc().to_rfc3339();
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
        self.store
            .insert_run(&rec)
            .await
            .map_err(AutorunError::Internal)?;
        let autorun_outcome = self
            .store
            .apply_run_terminal_autorun_transition_at(&rec, self.clock.now_utc())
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
            let cached = self.workflow_cache.load(&wf_dir);
            for parsed in &cached.workflows {
                for trig in &parsed.triggers {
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

    pub(crate) async fn spawn_file_watcher_loop(
        self: &Arc<Self>,
        mut stop_rx: oneshot::Receiver<()>,
    ) -> (mpsc::UnboundedSender<oneshot::Sender<()>>, JoinHandle<()>) {
        let (reload_tx, mut reload_rx) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
        let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<notify::Result<notify::Event>>();
        let (init_dirs, mut compiled) = self.collect_file_watch_triggers().await;
        let mut active_watcher = build_trigger_notify_watcher(&init_dirs, &fs_tx);

        let engine_weak = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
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
                                let Some(engine) = engine_weak.upgrade() else {
                                    let _ = ack_tx.send(());
                                    break;
                                };
                                let (dirs, next_compiled) = engine.collect_file_watch_triggers().await;
                                active_watcher = build_trigger_notify_watcher(&dirs, &fs_tx);
                                compiled = next_compiled;
                                let _ = ack_tx.send(());
                            }
                            None => {
                                drop(active_watcher);
                                break;
                            }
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
                        let Some(engine) = engine_weak.upgrade() else {
                            break;
                        };
                        if engine.shutdown_done.load(Ordering::SeqCst) {
                            break;
                        }
                        for k in due_keys {
                            if let Some(item) = pending.remove(&k) {
                                let eng_c = engine.clone();
                                tokio::spawn(async move {
                                    let _ = eng_c
                                        .dispatch_trigger(
                                            &item.workspace_id,
                                            &item.workflow_name,
                                            &item.trigger_id,
                                            TriggerRequest::FileWatch(FileWatchPayload {
                                                abs_path: item.path,
                                                effective_path: item.effective_path,
                                                event_kind: item.event_kind,
                                            }),
                                        )
                                        .await;
                                });
                            }
                        }
                    }
                }
            }
        });
        (reload_tx, handle)
    }
}
