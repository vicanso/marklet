use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use chrono::Local;
use marklet_core::config::schedule::{
    evaluate_schedule_at, parse_schedule, preview_next_fires, WorkflowScheduleInput,
};
use marklet_core::config::schedules::ManagedServiceConfig;
use marklet_core::engine::approval::{ApprovalDecision, DecideError};
use marklet_core::engine::events::RunEvent;
use marklet_core::store::turso::RunListFilter;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::{DaemonState, Json, ManagedServicesOverview, StartRunHttpRequest};

use super::api_err;

fn default_true() -> bool {
    true
}

fn deserialize_query_bool_with_default<'de, D>(
    deserializer: D,
    default: bool,
) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    let Some(s) = raw else {
        return Ok(default);
    };
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        "" => Ok(default),
        other => Err(serde::de::Error::custom(format!(
            "invalid boolean query param `{other}`"
        ))),
    }
}

fn deserialize_query_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_query_bool_with_default(deserializer, false)
}

fn deserialize_query_bool_default_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_query_bool_with_default(deserializer, true)
}

#[derive(Deserialize)]
pub(super) struct SessionsQuery {
    workspace_id: Option<String>,
    #[serde(default, alias = "workflow_name")]
    workflow: Option<String>,
    status: Option<String>,
    source: Option<String>,
    origin: Option<String>,
    #[serde(default, deserialize_with = "deserialize_query_bool")]
    include_debug: bool,
    #[serde(default = "default_true", deserialize_with = "deserialize_query_bool_default_true")]
    top_level: bool,
    #[serde(default, deserialize_with = "deserialize_query_bool")]
    hide_empty: bool,
    since: Option<String>,
    #[serde(default, deserialize_with = "deserialize_query_bool")]
    catch_up: bool,
    q: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn resolve_query_matched_workflows(
    state: &DaemonState,
    workspace_id: Option<&str>,
    q: Option<&str>,
) -> Vec<(String, String)> {
    let Some(q_lower) = q.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let ws_filter = workspace_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all");
    let paths: Vec<(String, std::path::PathBuf)> = {
        let runtimes = state.runtimes.read().await;
        runtimes
            .iter()
            .filter(|(ws_id, _)| ws_filter.is_none_or(|w| w == ws_id.as_str()))
            .map(|(ws_id, rt)| {
                (
                    ws_id.clone(),
                    std::path::Path::new(&rt.workspace.path).join("workflows"),
                )
            })
            .collect()
    };

    let mut matched = Vec::new();
    for (ws_id, wf_dir) in paths {
        let cached = state.get_cached_workspace_workflows(&wf_dir).await;
        for (parsed, wf_name) in cached.workflows.iter().zip(cached.resolved_names.iter()) {
            let title_match = parsed
                .title
                .as_deref()
                .is_some_and(|t| t.to_lowercase().contains(&q_lower));
            let desc_match = parsed
                .description
                .as_deref()
                .is_some_and(|d| d.to_lowercase().contains(&q_lower));
            if title_match || desc_match {
                matched.push((ws_id.clone(), wf_name.clone()));
            }
        }
    }
    matched
}

pub(super) async fn list_sessions(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<SessionsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let matched_wfs =
        resolve_query_matched_workflows(&state, q.workspace_id.as_deref(), q.q.as_deref()).await;
    let filter = RunListFilter {
        workspace_id: q.workspace_id.as_deref(),
        workflow_name: q.workflow.as_deref(),
        status: q.status.as_deref(),
        source: q.source.as_deref(),
        origin: q.origin.as_deref(),
        include_debug: q.include_debug,
        top_level: q.top_level,
        hide_empty: q.hide_empty,
        since: q.since.as_deref(),
        catch_up: q.catch_up,
        query: q.q.as_deref(),
        query_matched_workflows: &matched_wfs,
        offset: q.offset.unwrap_or(0),
        limit: q.limit.unwrap_or(100),
    };
    let (runs, has_more, sessions) = state
        .store
        .list_runs_and_sessions_page_with_filter(&filter)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "sessions": sessions,
        "runs": runs,
        "has_more": has_more
    })))
}

pub(super) async fn get_session_detail(
    State(state): State<Arc<DaemonState>>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let latest_trace = state
        .store
        .get_session_latest_trace(&session_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("session `{session_id}` not found")))?;
    let mut detail = state
        .store
        .get_run_detail(&latest_trace)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "run detail missing"))?;
    state.hydrate_run_detail_definition_changed(&mut detail).await;
    Ok(Json(json!({ "detail": detail })))
}

pub(super) async fn get_run_detail(
    State(state): State<Arc<DaemonState>>,
    Path(trace_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut detail = state
        .store
        .get_run_detail(&trace_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("run `{trace_id}` not found")))?;
    state.hydrate_run_detail_definition_changed(&mut detail).await;
    Ok(Json(json!({ "detail": detail })))
}

pub(super) async fn cancel_run_route(
    State(state): State<Arc<DaemonState>>,
    Path(trace_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let run = state
        .cancel_run(&trace_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "run": run })))
}

#[derive(Deserialize)]
pub(super) struct StatsQuery {
    range: Option<String>,
    workspace_id: Option<String>,
}

pub(super) async fn get_stats_route(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<StatsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let stats = state
        .get_stats(
            q.range.as_deref().unwrap_or("7d"),
            q.workspace_id.as_deref(),
        )
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "stats": stats })))
}

#[derive(Deserialize)]
pub(super) struct OverviewProblemsQuery {
    workspace_id: Option<String>,
}

pub(super) async fn get_overview_problems_route(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<OverviewProblemsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let res = state
        .get_overview_problems(q.workspace_id.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "problems": res.problems,
        "healthy_autoruns": res.healthy_autoruns,
    })))
}

#[derive(Deserialize)]
pub(super) struct OverviewSinceQuery {
    since: Option<String>,
    workspace_id: Option<String>,
}

pub(super) async fn get_overview_since_route(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<OverviewSinceQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let since_iso = q
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| (chrono::Utc::now() - chrono::Duration::hours(24)).to_rfc3339());
    let res = state
        .get_overview_since(&since_iso, q.workspace_id.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(
        serde_json::to_value(res).map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
    ))
}

#[derive(Deserialize)]
pub(super) struct SchedulesQuery {
    workspace_id: Option<String>,
}

pub(super) async fn list_schedules_route(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<SchedulesQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let schedules = state
        .list_schedules(q.workspace_id.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "schedules": schedules })))
}

#[derive(Deserialize)]
pub(super) struct PreviewScheduleBody {
    schedule: WorkflowScheduleInput,
    #[serde(default)]
    count: Option<usize>,
}

pub(super) async fn preview_schedule_route(
    Json(body): Json<PreviewScheduleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sched = parse_schedule(&body.schedule).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let now = Local::now();
    let count = body.count.unwrap_or(5).min(10);
    let eval = evaluate_schedule_at(&sched, &now);
    let upcoming_runs = preview_next_fires(&sched, &now, count);
    Ok(Json(json!({
        "ok": true,
        "active_rule_index": eval.rule_index,
        "active_rule_label": eval.rule_label,
        "in_silent_window": eval.in_silent_window,
        "upcoming_runs": upcoming_runs
    })))
}

#[derive(Deserialize)]
pub(super) struct SaveSchedulesYamlBody {
    raw_yaml: String,
}

pub(super) async fn save_schedules_yaml_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveSchedulesYamlBody>,
) -> Result<Json<ManagedServicesOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_schedules_yaml(&id, &body.raw_yaml)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn list_services_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let overview = state
        .get_services_overview(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({
        "services": overview.service_statuses,
        "configs": overview.services,
        "raw_yaml": overview.raw_yaml,
    })))
}

#[derive(Deserialize)]
pub(super) struct UpsertServiceBody {
    #[serde(default)]
    original_id: Option<String>,
    service: ManagedServiceConfig,
}

pub(super) async fn upsert_service_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertServiceBody>,
) -> Result<Json<ManagedServicesOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_managed_service(&id, body.original_id.as_deref(), body.service)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn delete_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<ManagedServicesOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
pub(super) struct ToggleServiceBody {
    enabled: bool,
}

pub(super) async fn toggle_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
    Json(body): Json<ToggleServiceBody>,
) -> Result<Json<ManagedServicesOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .toggle_managed_service(&id, &service_id, body.enabled)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn start_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .start_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": status })))
}

pub(super) async fn stop_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .stop_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": status })))
}

pub(super) async fn restart_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .restart_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": status })))
}

#[derive(Deserialize)]
pub(super) struct RunQuery {
    #[serde(default)]
    stream: bool,
}

pub(super) async fn webhook_trigger_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, workflow, trigger_id)): Path<(String, String, String)>,
    Query(query): Query<std::collections::BTreeMap<String, String>>,
    req: axum::extract::Request,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    const MAX_WEBHOOK_BYTES: usize = 1_048_576;
    let (parts, body) = req.into_parts();
    let body_bytes = axum::body::to_bytes(body, MAX_WEBHOOK_BYTES)
        .await
        .map_err(|_| {
            api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "webhook payload exceeds 1 MiB limit",
            )
        })?;
    let trace_id = state
        .dispatch_webhook_trigger(
            &workspace_id,
            &workflow,
            &trigger_id,
            &parts.headers,
            query,
            &body_bytes,
        )
        .await
        .map_err(|(status, msg)| {
            if status == StatusCode::CONFLICT && msg.starts_with("autorun_suspended:") {
                (
                    status,
                    Json(json!({
                        "error": msg,
                        "code": "autorun_suspended"
                    })),
                )
            } else {
                api_err(status, msg)
            }
        })?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "trace_id": trace_id }))))
}

pub(super) async fn start_run(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<RunQuery>,
    Json(body): Json<StartRunHttpRequest>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    let (req, rerun_seed) = body
        .into_parts()
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    // Subscribe BEFORE starting run so no events are missed in stream mode
    let rx = if q.stream {
        Some(state.events_tx.subscribe())
    } else {
        None
    };

    let run = state
        .start_run_with_rerun_seed(req, rerun_seed)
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
        api_err(status, e)
    })?;

    if let Some(rx) = rx {
        let trace_id = run.trace_id.clone();
        let initial_evt = serde_json::to_string(&RunEvent::RunStarted { run: run.clone() })
            .unwrap_or_default();
        let initial_stream = tokio_stream::once(Ok::<Event, Infallible>(
            Event::default().data(initial_evt),
        ));
        let filtered = BroadcastStream::new(rx).filter_map(move |msg| {
            let Ok(evt) = msg else {
                return None;
            };
            let matches = match &evt {
                RunEvent::RunStarted { run } | RunEvent::RunFinished { run, .. } => {
                    run.trace_id == trace_id
                }
                RunEvent::StepStarted { trace_id: t, .. }
                | RunEvent::StepStreamDelta { trace_id: t, .. }
                | RunEvent::StepFinished { trace_id: t, .. }
                | RunEvent::HumanInputRequested { trace_id: t, .. }
                | RunEvent::HumanInputResolved { trace_id: t, .. }
                | RunEvent::RunRecovered { trace_id: t, .. } => t == &trace_id,
                RunEvent::ApprovalRequested { approval, .. }
                | RunEvent::ApprovalResolved { approval } => approval.trace_id == trace_id,
                RunEvent::AutorunStateChanged { .. }
                | RunEvent::McpStatusChanged { .. }
                | RunEvent::A2aPeerStatusChanged { .. }
                | RunEvent::WorkspaceChanged { .. }
                | RunEvent::PanelUpdated { .. }
                | RunEvent::PanelDisposed { .. }
                | RunEvent::ServiceStatusChanged { .. } => false,
            };
            if !matches {
                return None;
            }
            let data = serde_json::to_string(&evt).ok()?;
            Some(Ok::<Event, Infallible>(Event::default().data(data)))
        });
        let combined = initial_stream.chain(filtered);
        Ok(Sse::new(combined).keep_alive(KeepAlive::default()).into_response())
    } else {
        Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))).into_response())
    }
}

pub(super) async fn list_approvals(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut approvals = state
        .store
        .list_pending_approvals()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    state
        .hydrate_approvals_definition_changed(&mut approvals)
        .await;
    Ok(Json(json!({ "approvals": approvals })))
}

fn decide_err(err: DecideError) -> (StatusCode, Json<Value>) {
    match err {
        DecideError::Validation(msg) => api_err(StatusCode::UNPROCESSABLE_ENTITY, msg),
        DecideError::NotFound(msg) => api_err(StatusCode::NOT_FOUND, msg),
        DecideError::Conflict(msg) => api_err(StatusCode::BAD_REQUEST, msg),
        DecideError::Internal(msg) => api_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

#[derive(Deserialize)]
pub(super) struct DecideApprovalBody {
    approved: bool,
    reason: Option<String>,
    #[serde(default = "default_decider")]
    decided_by: String,
    #[serde(default)]
    edited_args: Option<Value>,
}

fn default_decider() -> String {
    "studio-user".to_string()
}

pub(super) async fn decide_approval(
    State(state): State<Arc<DaemonState>>,
    Path(approval_id): Path<String>,
    Json(body): Json<DecideApprovalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut evt_rx = body.approved.then(|| state.events_tx.subscribe());
    let updated = state
        .approval_broker
        .decide_checked(
            &approval_id,
            ApprovalDecision {
                approved: body.approved,
                reason: body.reason,
                decided_by: body.decided_by,
                edited_args: body.edited_args,
            },
        )
        .await
        .map_err(decide_err)?;
    if updated.status == marklet_core::engine::events::ApprovalStatus::Approved
        && updated.tool_name == "candidate.promote"
        && let Some(ref mut rx) = evt_rx
    {
        let trace_id = updated.trace_id.clone();
        let wait_fut = async {
            loop {
                if let Ok(Some(rec)) = state.store.get_run_record(&trace_id).await
                    && !matches!(
                        rec.status,
                        marklet_core::engine::events::RunStatus::Queued
                            | marklet_core::engine::events::RunStatus::Running
                            | marklet_core::engine::events::RunStatus::WaitingApproval
                            | marklet_core::engine::events::RunStatus::WaitingInput
                    )
                {
                    return Some(rec.status);
                }
                match rx.recv().await {
                    Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == trace_id => {
                        return Some(run.status);
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        };
        if let Ok(Some(marklet_core::engine::events::RunStatus::Completed)) =
            tokio::time::timeout(std::time::Duration::from_secs(5), wait_fut).await
        {
            let _ = state.reload_after_evolution(&updated.workspace_id).await;
        }
    }
    Ok(Json(json!({ "approval": updated })))
}

pub(super) async fn list_human_inputs(
    State(state): State<Arc<DaemonState>>,
) -> Json<Value> {
    let mut human_inputs = state
        .approval_broker
        .human_inputs
        .list_pending_from_store()
        .await
        .unwrap_or_else(|_| state.approval_broker.human_inputs.list_pending());
    state
        .hydrate_human_inputs_definition_changed(&mut human_inputs)
        .await;
    Json(json!({ "human_inputs": human_inputs }))
}

#[derive(Deserialize)]
pub(super) struct SubmitHumanInputBody {
    values: Value,
}

pub(super) async fn submit_human_input(
    State(state): State<Arc<DaemonState>>,
    Path(request_id): Path<String>,
    Json(body): Json<SubmitHumanInputBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let record = state
        .approval_broker
        .human_inputs
        .submit(&request_id, body.values)
        .await
        .map_err(decide_err)?;
    Ok(Json(json!({ "human_input": record })))
}

#[derive(Deserialize)]
pub(super) struct CleanupStorageBody {
    #[serde(default = "default_true")]
    vacuum: bool,
}

impl Default for CleanupStorageBody {
    fn default() -> Self {
        Self { vacuum: true }
    }
}

pub(super) async fn get_storage_stats_route(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let storage = state
        .get_storage_stats()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "storage": storage })))
}

pub(super) async fn cleanup_storage_route(
    State(state): State<Arc<DaemonState>>,
    body: Option<Json<CleanupStorageBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let vacuum = body.map(|b| b.vacuum).unwrap_or(true);
    let result = state
        .run_storage_cleanup(vacuum)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "result": result })))
}

#[derive(Deserialize)]
pub(super) struct UploadAttachmentBody {
    data_url: String,
}

#[derive(Deserialize, Default)]
pub(super) struct GetAttachmentQuery {
    #[serde(default)]
    format: Option<String>,
}

pub(super) async fn upload_attachment_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<UploadAttachmentBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let spooled = marklet_core::attachments::spool_data_uri_image(&state.marklet_home, &body.data_url)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({
        "path": spooled.path.to_string_lossy(),
        "filename": spooled.filename,
        "mime": spooled.mime,
        "size_bytes": spooled.size_bytes,
    })))
}

pub(super) async fn get_attachment_route(
    State(state): State<Arc<DaemonState>>,
    Path(filename): Path<String>,
    Query(query): Query<GetAttachmentQuery>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    let (file_path, mime) =
        marklet_core::attachments::resolve_attachment_file(&state.marklet_home, &filename)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let bytes = std::fs::read(&file_path)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, format!("failed reading attachment: {e}")))?;

    if query.format.as_deref() == Some("json") {
        let (data_url, validated_mime) = marklet_core::attachments::encode_data_uri_image(&bytes)
            .map_err(|e| api_err(StatusCode::UNPROCESSABLE_ENTITY, e))?;
        return Ok(Json(json!({
            "filename": filename,
            "mime": validated_mime,
            "size_bytes": bytes.len(),
            "data_url": data_url,
        }))
        .into_response());
    }

    Ok((
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, mime),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}
