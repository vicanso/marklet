use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::http::StatusCode;
use chrono::{Duration as ChronoDuration, Utc};
use marklet_core::config::actors::Actor;
use marklet_core::config::models::ModelKind;
use marklet_core::config::workflow::{
    parse_workflow_markdown, resolve_builtin_workflow, ParsedWorkflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
};
use marklet_core::engine::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use marklet_core::engine::runner::{
    apply_input_defaults, execute_workflow_run_with_options, validate_run_input, ExecuteRunParams,
    RunExecutionOptions,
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

fn resolve_target_workflow_name(wf_dir: &Path, raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("workflow name is required".to_string());
    }
    let clean = trimmed.trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&direct)
            && let Ok(parsed) = parse_workflow_markdown(&raw)
            && !parsed.name.trim().is_empty()
        {
            return Ok(parsed.name);
        }
        return Ok(clean.to_string());
    }
    if wf_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(wf_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p)
                && let Ok(parsed) = parse_workflow_markdown(&raw)
                && (parsed.name == trimmed || parsed.name == clean)
            {
                return Ok(parsed.name);
            }
        }
    }
    Err(format!("workflow `{trimmed}` not found"))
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
        if workflow_name.trim() == BUILTIN_EVOLVE_WORKFLOW_NAME {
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
        let target_workflow = resolve_target_workflow_name(&wf_dir, workflow_name)
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;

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

    /// Intercepts `RunFinished` on an internal channel so `reload_after_evolution` completes
    /// before `events_tx` subscribers observe the terminal event when a candidate was promoted.
    pub(crate) fn spawn_evolution_event_forwarder(
        self: &Arc<Self>,
        workspace_id: String,
        candidate_id: String,
    ) -> (broadcast::Sender<RunEvent>, tokio::task::JoinHandle<()>) {
        let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(128);
        let state_fwd = self.clone();
        let fwd_handle = tokio::spawn(async move {
            loop {
                match inner_rx.recv().await {
                    Ok(evt) => {
                        if let RunEvent::RunFinished { ref run, .. } = evt {
                            if run.status == RunStatus::Completed {
                                let promoted = get_candidate(
                                    &state_fwd.store,
                                    &state_fwd.marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await
                                .is_ok_and(|c| c.status == CandidateStatus::Promoted);
                                if promoted {
                                    let _ = state_fwd.reload_after_evolution(&workspace_id).await;
                                }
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
                    resolve_target_workflow_name(&wf_dir, wf)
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
