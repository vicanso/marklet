use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use marklet_core::config::actors::Actor;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::DaemonState;

use super::api_err;

#[derive(Deserialize, Default)]
pub(super) struct RunEvalBody {
    #[serde(default)]
    case: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct EvalResultsQuery {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct CreateEvalCaseBody {
    run_id: String,
    #[serde(default)]
    case_id: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct SubmitFeedbackBody {
    rating: String,
    #[serde(default)]
    correction: Option<String>,
    #[serde(default)]
    actor: Option<Actor>,
    #[serde(default)]
    source: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct FeedbackQuery {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    rating: Option<String>,
    #[serde(default)]
    unresolved: Option<bool>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct KnowledgeGapsQuery {
    #[serde(default)]
    days: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct DismissKnowledgeGapBody {
    gap_key: String,
}

pub(super) async fn list_workspace_evals_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (suites, diagnostics) = state
        .list_workspace_evals(&id)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({
        "suites": suites,
        "diagnostics": diagnostics,
    })))
}

pub(super) async fn run_workspace_eval_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, workflow)): Path<(String, String)>,
    body: Option<Json<RunEvalBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let summary = state
        .run_workspace_eval_suite(&id, &workflow, req.case, req.model)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(serde_json::to_value(&summary).unwrap_or(Value::Null)))
}

pub(super) async fn get_eval_results_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, workflow)): Path<(String, String)>,
    Query(q): Query<EvalResultsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let limit = q.limit.unwrap_or(20).clamp(1, 20);
    let (resolved_wf, runs) = state
        .get_eval_results(&id, &workflow, limit)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({
        "workflow": resolved_wf,
        "runs": runs,
    })))
}

pub(super) async fn add_eval_case_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, workflow)): Path<(String, String)>,
    Json(body): Json<CreateEvalCaseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let saved = state
        .add_eval_case_from_run(&id, &workflow, &body.run_id, body.case_id.as_deref())
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(serde_json::to_value(&saved).unwrap_or(Value::Null)))
}

pub(super) async fn submit_feedback_route(
    State(state): State<Arc<DaemonState>>,
    Path(run_id): Path<String>,
    Json(body): Json<SubmitFeedbackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rec = state
        .submit_run_feedback(
            &run_id,
            &body.rating,
            body.correction.as_deref(),
            body.actor,
            body.source.as_deref().unwrap_or("api"),
        )
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(serde_json::to_value(&rec).unwrap_or(Value::Null)))
}

pub(super) async fn list_workspace_feedback_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(q): Query<FeedbackQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let records = state
        .list_workspace_feedback_records(
            &id,
            q.run_id.as_deref(),
            q.rating.as_deref(),
            q.unresolved.unwrap_or(false),
            q.limit.unwrap_or(100),
        )
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({ "feedback": records })))
}

pub(super) async fn list_knowledge_gaps_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(q): Query<KnowledgeGapsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let (gaps, total_unresolved_down) = state
        .get_workspace_knowledge_gaps(&id, days)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({
        "days": days,
        "total_unresolved_down": total_unresolved_down,
        "gaps": gaps,
    })))
}

pub(super) async fn dismiss_knowledge_gap_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<DismissKnowledgeGapBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let feedback_resolved = state
        .dismiss_workspace_knowledge_gap(&id, &body.gap_key)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!({
        "dismissed": true,
        "gap_key": body.gap_key.trim(),
        "feedback_resolved": feedback_resolved,
    })))
}
