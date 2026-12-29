use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use marklet_core::config::workflow::resolve_builtin_workflow;
use marklet_core::engine::events::RunEvent;
use marklet_core::evolution::{
    create_manual_revision, discard_candidate, get_candidate, get_revision, list_revisions,
    promote_candidate, resolve_workspace_workflow_name, stage_revert_candidate,
    validate_evolve_notify_tool, CandidateDetail, RevertMode, RevisionDetail, RevisionSummary,
};
use marklet_core::supervisor::{ChatNotifyTarget, SupervisorError};
use serde_json::Value;

use crate::types::{normalize_opt_string, EvolveWorkflowRequest, EvolveWorkflowResponse};
use crate::DaemonState;

fn map_candidate_err(err: String) -> (StatusCode, String) {
    if err.contains("not found") {
        (StatusCode::NOT_FOUND, err)
    } else if err.starts_with("base_hash_conflict:") || err.starts_with("revert_conflict:") {
        (StatusCode::CONFLICT, err)
    } else {
        (StatusCode::BAD_REQUEST, err)
    }
}

fn map_supervisor_err(err: SupervisorError) -> (StatusCode, String) {
    match err {
        SupervisorError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
        SupervisorError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
        SupervisorError::Conflict(msg) => (StatusCode::CONFLICT, msg),
        SupervisorError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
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
            self.workflow_cache.invalidate(&ws_path.join("workflows"));
        }
        self.mark_self_config_write(workspace_id).await;
        self.reload_workspace(workspace_id).await?;
        self.refresh_knowledge_watchers().await;
        self.autorun
            .on_workflow_mutation(crate::WorkflowMutation::WorkspaceReconciled {
                workspace_id: workspace_id.to_string(),
                clear_skips: true,
            })
            .await;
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
        let notify_target = notify_tool.map(|tool| ChatNotifyTarget {
            label_workflow: target_workflow.clone(),
            notify_tool: tool,
            notify_args,
        });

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

        let handle = self
            .supervisor
            .evolve(workspace_id, &target_workflow, &requirement)
            .trace_id(trace_id)
            .session_id(session_id)
            .maybe_seed_run_id(normalize_opt_string(req.seed_run_id))
            .maybe_feedback_id(normalize_opt_string(req.feedback_id))
            .maybe_gap_query(normalize_opt_string(req.gap_query))
            .sample_input_json(sample_input_json)
            .maybe_model(normalize_opt_string(req.model))
            .maybe_notify_chat(notify_target)
            .spawn()
            .await
            .map_err(map_supervisor_err)?;

        Ok(EvolveWorkflowResponse {
            trace_id: handle.initial.trace_id,
            session_id: handle.initial.session_id,
            candidate_id: handle.candidate_id.unwrap_or_default(),
            target_workflow: handle.target_workflow.unwrap_or(target_workflow),
        })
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
