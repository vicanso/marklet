use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use marklet_core::evolution::RevertMode;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{DaemonState, EvolveWorkflowRequest, Json};

use super::api_err;

#[derive(Deserialize, Default)]
pub(super) struct PromoteCandidateBody {
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct ListRevisionsQuery {
    #[serde(default, alias = "workflow_name")]
    workflow: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize, Default)]
pub(super) struct SnapshotRevisionBody {
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct RevertRevisionBody {
    #[serde(default)]
    mode: Option<RevertMode>,
}

pub(super) async fn evolve_workflow_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<EvolveWorkflowRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let resp = state
        .start_evolve_workflow(&id, &name, body)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(resp).unwrap_or(Value::Null)),
    ))
}

pub(super) async fn get_candidate_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, candidate_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let candidate = state
        .get_workspace_candidate(&id, &candidate_id)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "candidate": candidate })))
}

pub(super) async fn discard_candidate_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, candidate_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    state
        .discard_workspace_candidate(&id, &candidate_id)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn promote_candidate_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, candidate_id)): Path<(String, String)>,
    body: Option<Json<PromoteCandidateBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let summary = body.and_then(|b| b.0.summary);
    let revision = state
        .promote_workspace_candidate(&id, &candidate_id, summary.as_deref())
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "revision": revision })))
}

pub(super) async fn list_revisions_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(q): Query<ListRevisionsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let revisions = state
        .list_workspace_revisions(&id, q.workflow.as_deref(), limit)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "revisions": revisions })))
}

pub(super) async fn get_revision_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, revision_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let revision = state
        .get_workspace_revision(&id, &revision_id)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "revision": revision })))
}

pub(super) async fn create_revision_snapshot_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    body: Option<Json<SnapshotRevisionBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let revision = state
        .create_workspace_revision_snapshot(
            &id,
            req.workflow.as_deref(),
            req.summary.as_deref(),
        )
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "revision": revision })))
}

pub(super) async fn revert_revision_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, revision_id)): Path<(String, String)>,
    body: Option<Json<RevertRevisionBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mode = body
        .and_then(|b| b.0.mode)
        .unwrap_or(RevertMode::UndoRevision);
    let candidate = state
        .stage_workspace_revert(&id, &revision_id, mode)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "candidate": candidate })))
}
