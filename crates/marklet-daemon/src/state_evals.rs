use std::path::Path;

use axum::http::StatusCode;
use chrono::Utc;
use marklet_core::config::actors::Actor;
use marklet_core::config::secrets::SecretRedactor;
use marklet_core::engine::events::RunEvent;
use marklet_core::evals::{
    discover_workspace_eval_files, list_workspace_eval_suites, run_workspace_evals,
    save_run_as_eval_case, EvalFileDiagnostic, EvalSuiteInfo, RunEvalsSummary,
    RunWorkspaceEvalsOptions, SaveEvalCaseResult,
};
use marklet_core::store::turso::{
    EvalRunWithCases, FeedbackRecord, KnowledgeGapGroup,
};
use serde::Serialize;

use crate::DaemonState;

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceEvalSuiteEntry {
    #[serde(flatten)]
    pub suite: EvalSuiteInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_run: Option<EvalRunWithCases>,
}

impl DaemonState {
    pub async fn list_workspace_evals(
        &self,
        workspace_id: &str,
    ) -> Result<(Vec<WorkspaceEvalSuiteEntry>, Vec<EvalFileDiagnostic>), (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let ws_dir = Path::new(&rt.workspace.path);
        let (suites, diags) = list_workspace_eval_suites(ws_dir)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

        let mut entries = Vec::with_capacity(suites.len());
        for suite in suites {
            let latest_run = self
                .store
                .list_eval_runs(workspace_id, &suite.workflow, 1)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
                .into_iter()
                .next();
            entries.push(WorkspaceEvalSuiteEntry { suite, latest_run });
        }
        Ok((entries, diags))
    }

    pub async fn run_workspace_eval_suite(
        &self,
        workspace_id: &str,
        workflow: &str,
        case: Option<String>,
        model_override: Option<String>,
    ) -> Result<RunEvalsSummary, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        if let Some(m) = model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !rt.models.contains_key(m)
        {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("unknown_model: model `{m}` is not configured"),
            ));
        }

        let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
            workspace: rt.workspace.clone(),
            workflow_filter: Some(workflow.to_string()),
            case_filter: case,
            model_override,
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            persistent_store: self.store.clone(),
        })
        .await
        .map_err(|e| {
            let status = if e.contains("No eval suite found") || e.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            (status, e)
        })?;

        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(summary)
    }

    pub async fn get_eval_results(
        &self,
        workspace_id: &str,
        workflow: &str,
        limit: usize,
    ) -> Result<(String, Vec<EvalRunWithCases>), (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let ws_dir = Path::new(&rt.workspace.path);
        let discovered = discover_workspace_eval_files(ws_dir);
        let resolved_name = discovered
            .into_iter()
            .find(|f| f.target_workflow == workflow || f.stem == workflow || f.file_name == workflow)
            .map(|f| f.target_workflow)
            .unwrap_or_else(|| workflow.to_string());

        let mut runs = self
            .store
            .list_eval_runs(workspace_id, &resolved_name, limit)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if runs.is_empty() && resolved_name != workflow {
            runs = self
                .store
                .list_eval_runs(workspace_id, workflow, limit)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        Ok((resolved_name, runs))
    }

    pub async fn add_eval_case_from_run(
        &self,
        workspace_id: &str,
        workflow: &str,
        run_id: &str,
        case_id: Option<&str>,
    ) -> Result<SaveEvalCaseResult, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let saved = save_run_as_eval_case(&self.store, &rt.workspace, workflow, run_id, case_id)
            .await
            .map_err(|e| {
                let status = if e.contains("not found") {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::BAD_REQUEST
                };
                (status, e)
            })?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(saved)
    }

    pub async fn submit_run_feedback(
        &self,
        run_id: &str,
        rating: &str,
        correction: Option<&str>,
        actor_override: Option<Actor>,
        source: &str,
    ) -> Result<FeedbackRecord, (StatusCode, String)> {
        let norm_rating = rating.trim().to_ascii_lowercase();
        if norm_rating != "up" && norm_rating != "down" {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("invalid_rating: expected `up` or `down`, got `{rating}`"),
            ));
        }
        let norm_source = source.trim().to_ascii_lowercase();
        if !matches!(norm_source.as_str(), "studio" | "api" | "tool") {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("invalid_source: expected `studio`, `api`, or `tool`, got `{source}`"),
            ));
        }

        let Some(detail) = self
            .store
            .get_run_detail(run_id)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        else {
            return Err((StatusCode::NOT_FOUND, format!("Run `{run_id}` not found")));
        };

        let redactor = self
            .ensure_runtime(&detail.run.workspace_id)
            .await
            .map(|rt| rt.redactor.clone())
            .unwrap_or_else(|_| std::sync::Arc::new(SecretRedactor::default()));
        let redacted_correction = correction
            .map(|c| redactor.redact_str(c.trim()))
            .filter(|s| !s.is_empty());
        let actor = actor_override.unwrap_or(detail.run.actor);

        self.store
            .insert_feedback(
                &detail.run.workspace_id,
                run_id,
                &norm_rating,
                redacted_correction.as_deref(),
                &actor,
                &norm_source,
            )
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, e))
    }

    pub async fn list_workspace_feedback_records(
        &self,
        workspace_id: &str,
        run_id: Option<&str>,
        rating: Option<&str>,
        unresolved_only: bool,
        limit: usize,
    ) -> Result<Vec<FeedbackRecord>, (StatusCode, String)> {
        if self
            .store
            .get_workspace(workspace_id)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
            .is_none()
        {
            return Err((
                StatusCode::NOT_FOUND,
                format!("Workspace `{workspace_id}` not found"),
            ));
        }
        if let Some(r) = rating.map(str::trim).filter(|s| !s.is_empty() && *s != "all")
            && !matches!(r.to_ascii_lowercase().as_str(), "up" | "down")
        {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("invalid_rating: expected `up`, `down`, or `all`, got `{r}`"),
            ));
        }
        self.store
            .list_feedback(workspace_id, run_id, rating, unresolved_only, limit)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    pub async fn get_workspace_knowledge_gaps(
        &self,
        workspace_id: &str,
        days: i64,
    ) -> Result<(Vec<KnowledgeGapGroup>, usize), (StatusCode, String)> {
        if self
            .store
            .get_workspace(workspace_id)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
            .is_none()
        {
            return Err((
                StatusCode::NOT_FOUND,
                format!("Workspace `{workspace_id}` not found"),
            ));
        }
        self.store
            .aggregate_knowledge_gaps(workspace_id, days)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    pub async fn dismiss_workspace_knowledge_gap(
        &self,
        workspace_id: &str,
        gap_key: &str,
    ) -> Result<usize, (StatusCode, String)> {
        let trimmed = gap_key.trim();
        if trimmed.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "gap_key cannot be empty".to_string()));
        }
        if self
            .store
            .get_workspace(workspace_id)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
            .is_none()
        {
            return Err((
                StatusCode::NOT_FOUND,
                format!("Workspace `{workspace_id}` not found"),
            ));
        }
        let now = Utc::now().to_rfc3339();
        self.store
            .dismiss_knowledge_gap(workspace_id, trimmed, &now)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    pub async fn resolve_gap_after_kb_save(
        &self,
        workspace_id: &str,
        resolve_gap_key: Option<&str>,
        feedback_ids: Option<&[String]>,
    ) -> Result<usize, (StatusCode, String)> {
        let now = Utc::now().to_rfc3339();
        let mut resolved = 0usize;
        if let Some(ids) = feedback_ids
            && !ids.is_empty()
        {
            resolved += self
                .store
                .resolve_feedback_by_ids(workspace_id, ids, &now)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        if let Some(gk) = resolve_gap_key.map(str::trim).filter(|s| !s.is_empty()) {
            resolved += self
                .store
                .resolve_feedback_for_gap_key(workspace_id, gk, &now)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
            self.store
                .upsert_gap_dismissal(workspace_id, gk, &now)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        Ok(resolved)
    }
}
