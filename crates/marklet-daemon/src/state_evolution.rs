use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use axum::http::StatusCode;
use chrono::{Duration as ChronoDuration, Utc};
use marklet_core::config::actors::Actor;
use marklet_core::config::models::ModelKind;
use marklet_core::config::workflow::{
    resolve_builtin_workflow, ParsedWorkflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
    BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME,
};
use marklet_core::engine::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use marklet_core::engine::runner::{
    apply_input_defaults, execute_workflow_run_with_options, format_evolve_approval_chat_message,
    format_evolve_finished_chat_message, format_evolve_human_input_chat_message,
    format_workspace_query_finished_chat_message, resolve_workspace_workflow_name,
    run_candidate_promote_approval_run, send_evolve_chat_notification, validate_evolve_notify_tool,
    validate_run_input, CandidatePromoteApprovalParams, EvolveDispatchRequest, EvolveDispatchResult,
    EvolveDispatcher, EvolveRevertDispatchRequest, ExecuteRunParams, RunExecutionOptions,
    WorkspaceQueryDispatchRequest, WorkspaceQueryDispatchResult,
};
use marklet_core::evolution::{
    create_manual_revision, discard_candidate, get_candidate, get_revision, list_revisions,
    promote_candidate, stage_candidate, stage_revert_candidate, CandidateDetail, CandidateStatus,
    RevertMode, RevisionDetail, RevisionSummary,
};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::types::{normalize_opt_string, EvolveWorkflowRequest, EvolveWorkflowResponse};
use crate::DaemonState;

#[derive(Debug, Clone)]
pub(crate) struct EvolutionChatNotifyTarget {
    pub(crate) target_workflow: String,
    pub(crate) notify_tool: String,
    pub(crate) notify_args: Option<Value>,
}

struct DaemonEvolveDispatcher(Weak<DaemonState>);

impl EvolveDispatcher for DaemonEvolveDispatcher {
    fn dispatch_evolve<'a>(
        &'a self,
        req: EvolveDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<EvolveDispatchResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.0.upgrade() else {
                return Err("daemon shutting down".to_string());
            };
            let evolve_req = EvolveWorkflowRequest {
                requirement: req.requirement,
                seed_run_id: req.seed_run_id,
                feedback_id: None,
                gap_query: None,
                sample_input: None,
                model: req.model,
                notify_tool: req.notify_tool,
                notify_args: req.notify_args,
            };
            let resp = state
                .start_evolve_workflow(&req.workspace_id, &req.target_workflow, evolve_req)
                .await
                .map_err(|(_, msg)| msg)?;
            Ok(EvolveDispatchResult {
                trace_id: resp.trace_id,
                session_id: resp.session_id,
                candidate_id: resp.candidate_id,
                target_workflow: resp.target_workflow,
            })
        })
    }

    fn dispatch_evolve_revert<'a>(
        &'a self,
        req: EvolveRevertDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<EvolveDispatchResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.0.upgrade() else {
                return Err("daemon shutting down".to_string());
            };
            state
                .start_evolve_revert_approval(req)
                .await
                .map_err(|(_, msg)| msg)
        })
    }

    fn dispatch_workspace_query<'a>(
        &'a self,
        req: WorkspaceQueryDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<WorkspaceQueryDispatchResult, String>> + Send + 'a>>
    {
        Box::pin(async move {
            let Some(state) = self.0.upgrade() else {
                return Err("daemon shutting down".to_string());
            };
            state
                .start_workspace_query(req)
                .await
                .map_err(|(_, msg)| msg)
        })
    }

    fn reload_workspace<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.0.upgrade() else {
                return Err("daemon shutting down".to_string());
            };
            state.reload_after_evolution(workspace_id).await
        })
    }

    fn cancel_run<'a>(
        &'a self,
        trace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.0.upgrade() else {
                return Err("daemon shutting down".to_string());
            };
            state.cancel_run(trace_id).await.map(|_| ())
        })
    }
}

fn map_candidate_err(err: String) -> (StatusCode, String) {
    if err.contains("not found") {
        (StatusCode::NOT_FOUND, err)
    } else if err.starts_with("base_hash_conflict:") || err.starts_with("revert_conflict:") {
        (StatusCode::CONFLICT, err)
    } else {
        (StatusCode::BAD_REQUEST, err)
    }
}

impl DaemonState {
    pub(crate) fn evolve_dispatcher(&self) -> Arc<dyn EvolveDispatcher> {
        Arc::new(DaemonEvolveDispatcher(
            self.self_weak.get().cloned().unwrap_or_default(),
        ))
    }

    /// Clears workflow caches and reloads workspace `ToolRegistry`, workflows, and triggers/watchers
    /// so newly promoted scripts, tools, workflows, and schedules take effect immediately.
    pub async fn reload_after_evolution(&self, workspace_id: &str) -> Result<(), String> {
        let ws_path_opt = {
            let guard = self.runtimes.read().await;
            guard
                .get(workspace_id)
                .map(|rt| rt.workspace.path.clone())
        };
        let ws_path_str = match ws_path_opt {
            Some(p) => p,
            None => self
                .store
                .get_workspace(workspace_id)
                .await?
                .ok_or_else(|| format!("workspace `{workspace_id}` not found"))?
                .path,
        };
        {
            let ws_path = Path::new(&ws_path_str);
            let wf_dir = ws_path.join("workflows");
            let mut cache = self.workflow_dir_cache.write().await;
            cache.remove(&wf_dir);
            if let Ok(canon) = wf_dir.canonicalize() {
                cache.remove(&canon);
            }
        }
        self.mark_self_config_write(workspace_id).await;
        self.reload_workspace(workspace_id).await?;
        self.refresh_knowledge_watchers().await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(())
    }

    /// Stages a new Candidate and dispatches an asynchronous Run of `builtin.evolve_workflow`.
    pub async fn start_evolve_workflow(
        self: &Arc<Self>,
        workspace_id: &str,
        workflow_name: &str,
        req: EvolveWorkflowRequest,
    ) -> Result<EvolveWorkflowResponse, (StatusCode, String)> {
        let requirement = req.requirement.trim().to_string();
        if requirement.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "requirement must not be empty".to_string(),
            ));
        }
        if resolve_builtin_workflow(workflow_name.trim()).is_some() {
            return Err((
                StatusCode::BAD_REQUEST,
                "cannot evolve built-in system workflow".to_string(),
            ));
        }

        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let target_workflow = resolve_workspace_workflow_name(&wf_dir, workflow_name)
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;

        let notify_args = match req.notify_args {
            None | Some(Value::Null) => None,
            Some(v) if v.is_object() => Some(v),
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "notify_args must be a JSON object".to_string(),
                ));
            }
        };
        let notify_tool = normalize_opt_string(req.notify_tool);
        if let Some(ref tool) = notify_tool {
            validate_evolve_notify_tool(&rt.registry, tool, notify_args.as_ref())
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        }
        let notify_target = notify_tool.map(|tool| EvolutionChatNotifyTarget {
            target_workflow: target_workflow.clone(),
            notify_tool: tool,
            notify_args,
        });

        let model_override = normalize_opt_string(req.model);
        if let Some(ref m) = model_override {
            let Some(cfg) = rt.models.get(m) else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unknown_model: model `{m}` is not configured"),
                ));
            };
            if cfg.kind == ModelKind::Embedding {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("invalid_model_kind: model `{m}` must have `kind: chat`"),
                ));
            }
        } else {
            let Some(dm) = rt
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "no_model_resolved: configure a default model in models.yaml or pass `model`"
                        .to_string(),
                ));
            };
            if !rt.models.contains_key(dm) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unknown_default_model: default model `{dm}` is not configured"),
                ));
            }
        }

        let mut builtin_wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME).ok_or_else(
            || {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "built-in workflow `builtin.evolve_workflow` failed to resolve".to_string(),
                )
            },
        )?;
        if let Some(m) = model_override {
            builtin_wf.model = Some(m);
        }

        let seed_run_id = normalize_opt_string(req.seed_run_id);
        let feedback_id = normalize_opt_string(req.feedback_id);
        let gap_query = normalize_opt_string(req.gap_query);
        let sample_input_json = match req.sample_input {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s,
            Some(other) => {
                serde_json::to_string(&other).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
            }
        };

        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!(
            "sess_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let initial_summary = requirement
            .lines()
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>())
            .unwrap_or_else(|| format!("Evolve {target_workflow}"));

        let candidate = stage_candidate(
            &self.store,
            &self.marklet_home,
            &rt.workspace,
            &target_workflow,
            &initial_summary,
            Some(&trace_id),
        )
        .await
        .map_err(map_candidate_err)?;

        let raw_input = json!({
            "candidate_id": candidate.candidate_id,
            "target_workflow": target_workflow,
            "requirement": requirement,
            "seed_run_id": seed_run_id.unwrap_or_default(),
            "feedback_id": feedback_id.unwrap_or_default(),
            "gap_query": gap_query.unwrap_or_default(),
            "sample_input_json": sample_input_json,
        });
        let input = apply_input_defaults(&builtin_wf, &raw_input);
        validate_run_input(&builtin_wf, &input).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

        let run_origin = RunOrigin::new("manual", None);
        let preview_actor =
            Actor::default_for_origin("manual", Some("evolve")).with_resolved_groups(&rt.actors_file);
        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: builtin_wf.name.clone(),
            source: "evolve".to_string(),
            origin: run_origin.clone(),
            actor: preview_actor,
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: rt.redactor.redact_json(&input),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
            recovery_events: Vec::new(),
        };

        self.store
            .insert_run(&initial_preview)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let lease_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let _ = self
            .store
            .set_run_lease_and_meta(
                &initial_preview.trace_id,
                Some(&self.executor_id),
                Some(&lease_exp),
                None,
            )
            .await;

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        // Intercept RunFinished on an internal channel so runtime hot-reload finishes BEFORE
        // subscribers observe RunFinished.
        let (inner_tx, fwd_handle) = self.spawn_evolution_event_forwarder(
            rt.workspace.id.clone(),
            candidate.candidate_id.clone(),
            notify_target,
        );

        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let params = ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace: rt.workspace.clone(),
            workflow: builtin_wf,
            input,
            source: "evolve".to_string(),
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: inner_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        let exec_opts = RunExecutionOptions {
            executor_id: Some(state_c.executor_id.clone()),
            lease_ttl_ms: Some(state_c.lease_ttl_ms),
            recovery: None,
            already_inserted: true,
            rerun_seed: None,
            evolve_dispatcher: Some(state_c.evolve_dispatcher()),
        };
        tokio::spawn(async move {
            let _ = execute_workflow_run_with_options(
                params,
                Some(run_origin),
                None,
                exec_opts,
            )
            .await;
            let _ = fwd_handle.await;
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(EvolveWorkflowResponse {
            trace_id,
            session_id,
            candidate_id: candidate.candidate_id,
            target_workflow,
        })
    }

    /// Dispatches an asynchronous read-only Run of `builtin.query_workspace` for `/su` search & Q&A.
    pub async fn start_workspace_query(
        self: &Arc<Self>,
        req: WorkspaceQueryDispatchRequest,
    ) -> Result<WorkspaceQueryDispatchResult, (StatusCode, String)> {
        let question = req.question.trim().to_string();
        if question.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "question must not be empty".to_string(),
            ));
        }

        let rt = self
            .ensure_runtime(&req.workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let target_workflow = match normalize_opt_string(req.target_workflow) {
            Some(raw_tw) => resolve_workspace_workflow_name(&wf_dir, &raw_tw)
                .map_err(|e| (StatusCode::NOT_FOUND, e))?,
            None => String::new(),
        };

        let notify_args = match req.notify_args {
            None | Some(Value::Null) => None,
            Some(v) if v.is_object() => Some(v),
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "notify_args must be a JSON object".to_string(),
                ));
            }
        };
        let notify_tool = normalize_opt_string(req.notify_tool);
        if let Some(ref tool) = notify_tool {
            validate_evolve_notify_tool(&rt.registry, tool, notify_args.as_ref())
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        }
        let notify_target = notify_tool.map(|tool| EvolutionChatNotifyTarget {
            target_workflow: target_workflow.clone(),
            notify_tool: tool,
            notify_args,
        });

        let model_override = normalize_opt_string(req.model);
        if let Some(ref m) = model_override {
            let Some(cfg) = rt.models.get(m) else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unknown_model: model `{m}` is not configured"),
                ));
            };
            if cfg.kind == ModelKind::Embedding {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("invalid_model_kind: model `{m}` must have `kind: chat`"),
                ));
            }
        } else {
            let Some(dm) = rt
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "no_model_resolved: configure a default model in models.yaml or pass `model`"
                        .to_string(),
                ));
            };
            if !rt.models.contains_key(dm) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unknown_default_model: default model `{dm}` is not configured"),
                ));
            }
        }

        let mut builtin_wf =
            resolve_builtin_workflow(BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME).ok_or_else(|| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "built-in workflow `builtin.query_workspace` failed to resolve".to_string(),
                )
            })?;
        if let Some(m) = model_override {
            builtin_wf.model = Some(m);
        }

        let seed_run_id = normalize_opt_string(req.seed_run_id);
        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!(
            "sess_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let raw_input = json!({
            "question": question,
            "target_workflow": target_workflow,
            "seed_run_id": seed_run_id.unwrap_or_default(),
        });
        let input = apply_input_defaults(&builtin_wf, &raw_input);
        validate_run_input(&builtin_wf, &input).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

        let run_origin = RunOrigin::new("manual", None);
        let preview_actor =
            Actor::default_for_origin("manual", Some("query")).with_resolved_groups(&rt.actors_file);
        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: builtin_wf.name.clone(),
            source: "query".to_string(),
            origin: run_origin.clone(),
            actor: preview_actor,
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: rt.redactor.redact_json(&input),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
            recovery_events: Vec::new(),
        };

        self.store
            .insert_run(&initial_preview)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let lease_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let _ = self
            .store
            .set_run_lease_and_meta(
                &initial_preview.trace_id,
                Some(&self.executor_id),
                Some(&lease_exp),
                None,
            )
            .await;

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let (inner_tx, fwd_handle) =
            self.spawn_workspace_query_event_forwarder(rt.workspace.id.clone(), notify_target);

        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let params = ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace: rt.workspace.clone(),
            workflow: builtin_wf,
            input,
            source: "query".to_string(),
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            store: self.store.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: inner_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        let exec_opts = RunExecutionOptions {
            executor_id: Some(state_c.executor_id.clone()),
            lease_ttl_ms: Some(state_c.lease_ttl_ms),
            recovery: None,
            already_inserted: true,
            rerun_seed: None,
            evolve_dispatcher: Some(state_c.evolve_dispatcher()),
        };
        tokio::spawn(async move {
            let _ = execute_workflow_run_with_options(
                params,
                Some(run_origin),
                None,
                exec_opts,
            )
            .await;
            let _ = fwd_handle.await;
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(WorkspaceQueryDispatchResult {
            trace_id,
            session_id,
            target_workflow,
        })
    }

    pub(crate) fn spawn_workspace_query_event_forwarder(
        self: &Arc<Self>,
        workspace_id: String,
        notify_target: Option<EvolutionChatNotifyTarget>,
    ) -> (broadcast::Sender<RunEvent>, tokio::task::JoinHandle<()>) {
        let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(128);
        let state_fwd = self.clone();
        let fwd_handle = tokio::spawn(async move {
            loop {
                match inner_rx.recv().await {
                    Ok(evt) => {
                        if let RunEvent::RunFinished { ref run, .. } = evt
                            && let Some(ref target) = notify_target
                        {
                            let msg = format_workspace_query_finished_chat_message(
                                run,
                                Some(target.target_workflow.as_str())
                                    .filter(|s| !s.trim().is_empty()),
                            );
                            let rt_opt =
                                state_fwd.runtimes.read().await.get(&workspace_id).cloned();
                            if let Some(rt) = rt_opt {
                                let _ = send_evolve_chat_notification(
                                    &rt.registry,
                                    &rt.resolver,
                                    &rt.redactor,
                                    &target.notify_tool,
                                    target.notify_args.as_ref(),
                                    &msg,
                                )
                                .await;
                            }
                        }
                        let _ = state_fwd.events_tx.send(evt);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        (inner_tx, fwd_handle)
    }

    /// Spawns a `builtin.evolve_workflow`-compatible (`source = "evolve-revert"`) approval-gated
    /// promotion run for an already-staged and verified revert Candidate.
    pub async fn start_evolve_revert_approval(
        self: &Arc<Self>,
        req: EvolveRevertDispatchRequest,
    ) -> Result<EvolveDispatchResult, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(&req.workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let candidate = get_candidate(
            &self.store,
            &self.marklet_home,
            &req.workspace_id,
            &req.candidate_id,
        )
        .await
        .map_err(map_candidate_err)?;

        let notify_args = match req.notify_args {
            None | Some(Value::Null) => None,
            Some(v) if v.is_object() => Some(v),
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "notify_args must be a JSON object".to_string(),
                ));
            }
        };
        let notify_tool = normalize_opt_string(req.notify_tool);
        if let Some(ref tool) = notify_tool {
            validate_evolve_notify_tool(&rt.registry, tool, notify_args.as_ref())
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        }

        let target_display = if req.target_workflow.trim().is_empty() {
            "(workspace snapshot)".to_string()
        } else {
            req.target_workflow.clone()
        };
        let notify_target = notify_tool.map(|tool| EvolutionChatNotifyTarget {
            target_workflow: target_display.clone(),
            notify_tool: tool,
            notify_args,
        });

        let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
        let session_id = format!(
            "sess_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let raw_input = json!({
            "candidate_id": candidate.candidate_id,
            "target_workflow": target_display,
            "requirement": format!("Revert revision {}: {}", req.revision_id, req.revision_summary),
            "revert_of_revision_id": req.revision_id,
        });

        let run_origin = RunOrigin::new("manual", None);
        let actor = Actor::default_for_origin("manual", Some("evolve-revert"))
            .with_resolved_groups(&rt.actors_file);
        let initial_preview = RunRecord {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            workflow_name: BUILTIN_EVOLVE_WORKFLOW_NAME.to_string(),
            source: "evolve-revert".to_string(),
            origin: run_origin,
            actor,
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: rt.redactor.redact_json(&raw_input),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
            recovery_events: Vec::new(),
        };

        self.store
            .insert_run(&initial_preview)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let lease_exp =
            (Utc::now() + ChronoDuration::milliseconds(self.lease_ttl_ms as i64)).to_rfc3339();
        let _ = self
            .store
            .set_run_lease_and_meta(
                &initial_preview.trace_id,
                Some(&self.executor_id),
                Some(&lease_exp),
                None,
            )
            .await;

        let cancel_token = CancellationToken::new();
        {
            let mut guard = self.running_cancels.write().await;
            guard.insert(trace_id.clone(), cancel_token.clone());
        }

        let (inner_tx, fwd_handle) = self.spawn_evolution_event_forwarder(
            rt.workspace.id.clone(),
            candidate.candidate_id.clone(),
            notify_target,
        );

        let state_c = self.clone();
        let trace_id_c = trace_id.clone();
        let approval_params = CandidatePromoteApprovalParams {
            store: self.store.clone(),
            marklet_home: self.marklet_home.clone(),
            workspace: rt.workspace.clone(),
            redactor: rt.redactor.clone(),
            approval_broker: self.approval_broker.clone(),
            events_tx: inner_tx,
            approval_timeout_ms: self.approval_timeout_ms,
            cancel_token: Some(cancel_token),
            candidate,
            run: initial_preview,
            rearm_approval: None,
            already_decided_approval: None,
            recovery_info: None,
        };

        state_c.active_runs.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            run_candidate_promote_approval_run(approval_params).await;
            let _ = fwd_handle.await;
            state_c.active_runs.fetch_sub(1, Ordering::Relaxed);
            let mut guard = state_c.running_cancels.write().await;
            guard.remove(&trace_id_c);
        });

        Ok(EvolveDispatchResult {
            trace_id,
            session_id,
            candidate_id: req.candidate_id,
            target_workflow: req.target_workflow,
        })
    }

    /// Intercepts `RunFinished` on an internal channel so `reload_after_evolution` completes
    /// before `events_tx` subscribers observe the terminal event when a candidate was promoted.
    pub(crate) fn spawn_evolution_event_forwarder(
        self: &Arc<Self>,
        workspace_id: String,
        candidate_id: String,
        notify_target: Option<EvolutionChatNotifyTarget>,
    ) -> (broadcast::Sender<RunEvent>, tokio::task::JoinHandle<()>) {
        let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(128);
        let state_fwd = self.clone();
        let fwd_handle = tokio::spawn(async move {
            loop {
                match inner_rx.recv().await {
                    Ok(evt) => {
                        match &evt {
                            RunEvent::ApprovalRequested { approval, .. } => {
                                if let Some(ref target) = notify_target {
                                    let detail = get_candidate(
                                        &state_fwd.store,
                                        &state_fwd.marklet_home,
                                        &workspace_id,
                                        &candidate_id,
                                    )
                                    .await
                                    .ok();
                                    let msg = format_evolve_approval_chat_message(
                                        approval,
                                        detail.as_ref(),
                                        Some(&target.target_workflow),
                                    );
                                    let rt_opt =
                                        state_fwd.runtimes.read().await.get(&workspace_id).cloned();
                                    if let Some(rt) = rt_opt {
                                        let _ = send_evolve_chat_notification(
                                            &rt.registry,
                                            &rt.resolver,
                                            &rt.redactor,
                                            &target.notify_tool,
                                            target.notify_args.as_ref(),
                                            &msg,
                                        )
                                        .await;
                                    }
                                }
                            }
                            RunEvent::HumanInputRequested {
                                request_id,
                                trace_id,
                                step_id,
                                prompt,
                                ..
                            } => {
                                if let Some(ref target) = notify_target {
                                    let detail = get_candidate(
                                        &state_fwd.store,
                                        &state_fwd.marklet_home,
                                        &workspace_id,
                                        &candidate_id,
                                    )
                                    .await
                                    .ok();
                                    let msg = format_evolve_human_input_chat_message(
                                        request_id,
                                        trace_id,
                                        step_id,
                                        prompt.as_deref(),
                                        detail.as_ref(),
                                        Some(&target.target_workflow),
                                    );
                                    let rt_opt =
                                        state_fwd.runtimes.read().await.get(&workspace_id).cloned();
                                    if let Some(rt) = rt_opt {
                                        let _ = send_evolve_chat_notification(
                                            &rt.registry,
                                            &rt.resolver,
                                            &rt.redactor,
                                            &target.notify_tool,
                                            target.notify_args.as_ref(),
                                            &msg,
                                        )
                                        .await;
                                    }
                                }
                            }
                            RunEvent::RunFinished { run, .. } => {
                                if matches!(run.status, RunStatus::Cancelled | RunStatus::Rejected)
                                    && let Ok(det) = get_candidate(
                                        &state_fwd.store,
                                        &state_fwd.marklet_home,
                                        &workspace_id,
                                        &candidate_id,
                                    )
                                    .await
                                    && !matches!(
                                        det.status,
                                        CandidateStatus::Promoted | CandidateStatus::Discarded
                                    )
                                {
                                    let _ = discard_candidate(
                                        &state_fwd.store,
                                        &state_fwd.marklet_home,
                                        &workspace_id,
                                        &candidate_id,
                                    )
                                    .await;
                                }
                                let should_fetch = notify_target.is_some()
                                    || run.status == RunStatus::Completed;
                                let detail = if should_fetch {
                                    get_candidate(
                                        &state_fwd.store,
                                        &state_fwd.marklet_home,
                                        &workspace_id,
                                        &candidate_id,
                                    )
                                    .await
                                    .ok()
                                } else {
                                    None
                                };
                                let promoted = detail
                                    .as_ref()
                                    .is_some_and(|c| c.status == CandidateStatus::Promoted);
                                if run.status == RunStatus::Completed && promoted {
                                    let _ = state_fwd.reload_after_evolution(&workspace_id).await;
                                }
                                if let Some(ref target) = notify_target {
                                    let msg = format_evolve_finished_chat_message(
                                        run,
                                        detail.as_ref(),
                                        Some(&target.target_workflow),
                                    );
                                    let rt_opt =
                                        state_fwd.runtimes.read().await.get(&workspace_id).cloned();
                                    if let Some(rt) = rt_opt {
                                        let _ = send_evolve_chat_notification(
                                            &rt.registry,
                                            &rt.resolver,
                                            &rt.redactor,
                                            &target.notify_tool,
                                            target.notify_args.as_ref(),
                                            &msg,
                                        )
                                        .await;
                                    }
                                }
                            }
                            _ => {}
                        }
                        let _ = state_fwd.events_tx.send(evt);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        (inner_tx, fwd_handle)
    }

    /// Wraps `events_tx` with the evolution hot-reload forwarder when recovering a built-in
    /// evolution run carrying a `candidate_id` in its input.
    pub(crate) fn wrap_recovery_events_tx(
        self: &Arc<Self>,
        workflow: &ParsedWorkflow,
        workspace_id: &str,
        input: &Value,
    ) -> (
        broadcast::Sender<RunEvent>,
        Option<tokio::task::JoinHandle<()>>,
    ) {
        if workflow.is_builtin
            && let Some(candidate_id) = input
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let (tx, handle) = self.spawn_evolution_event_forwarder(
                workspace_id.to_string(),
                candidate_id.to_string(),
                None,
            );
            return (tx, Some(handle));
        }
        (self.events_tx.clone(), None)
    }

    pub async fn get_workspace_candidate(
        &self,
        workspace_id: &str,
        candidate_id: &str,
    ) -> Result<CandidateDetail, (StatusCode, String)> {
        self.ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        get_candidate(&self.store, &self.marklet_home, workspace_id, candidate_id)
            .await
            .map_err(map_candidate_err)
    }

    pub async fn discard_workspace_candidate(
        &self,
        workspace_id: &str,
        candidate_id: &str,
    ) -> Result<(), (StatusCode, String)> {
        self.ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        discard_candidate(&self.store, &self.marklet_home, workspace_id, candidate_id)
            .await
            .map_err(map_candidate_err)
    }

    pub async fn promote_workspace_candidate(
        &self,
        workspace_id: &str,
        candidate_id: &str,
        summary_override: Option<&str>,
    ) -> Result<RevisionDetail, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let rev = promote_candidate(
            &self.store,
            &self.marklet_home,
            &rt.workspace,
            candidate_id,
            summary_override.map(str::trim).filter(|s| !s.is_empty()),
        )
        .await
        .map_err(map_candidate_err)?;
        let _ = self.reload_after_evolution(workspace_id).await;
        Ok(rev)
    }

    pub async fn list_workspace_revisions(
        &self,
        workspace_id: &str,
        workflow_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RevisionSummary>, (StatusCode, String)> {
        self.ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let clean_filter = workflow_filter
            .map(str::trim)
            .filter(|s| !s.is_empty());
        list_revisions(&self.store, workspace_id, clean_filter, limit)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    pub async fn get_workspace_revision(
        &self,
        workspace_id: &str,
        revision_id: &str,
    ) -> Result<RevisionDetail, (StatusCode, String)> {
        self.ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        get_revision(&self.store, workspace_id, revision_id)
            .await
            .map_err(map_candidate_err)
    }

    pub async fn create_workspace_revision_snapshot(
        &self,
        workspace_id: &str,
        workflow: Option<&str>,
        summary: Option<&str>,
    ) -> Result<RevisionDetail, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let resolved_wf = match workflow.map(str::trim).filter(|s| !s.is_empty()) {
            Some(wf) => {
                let wf_dir = Path::new(&rt.workspace.path).join("workflows");
                Some(
                    resolve_workspace_workflow_name(&wf_dir, wf)
                        .map_err(|e| (StatusCode::NOT_FOUND, e))?,
                )
            }
            None => None,
        };
        let eff_summary = summary
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Manual snapshot");
        create_manual_revision(
            &self.store,
            &rt.workspace,
            resolved_wf.as_deref(),
            eff_summary,
        )
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
    }

    pub async fn stage_workspace_revert(
        &self,
        workspace_id: &str,
        revision_id: &str,
        mode: RevertMode,
    ) -> Result<CandidateDetail, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        stage_revert_candidate(
            &self.store,
            &self.marklet_home,
            &rt.workspace,
            &rt.models,
            rt.default_model.as_deref(),
            &rt.resolver,
            &rt.redactor,
            revision_id,
            mode,
        )
        .await
        .map_err(map_candidate_err)
    }
}
