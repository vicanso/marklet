use std::convert::Infallible;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use futures::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::{DaemonState, Json};

use super::api_err;

pub(super) async fn health(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    if state.shutdown_done.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "shutting_down" })),
        )
            .into_response();
    }
    let pending_approvals = state
        .store
        .count_pending_approvals()
        .await
        .unwrap_or(0);
    let url = state.listen_url.read().await.clone();
    let runtime_list: Vec<_> = {
        let runtimes = state.runtimes.read().await;
        runtimes.values().cloned().collect()
    };
    let ws_count = if runtime_list.is_empty() {
        state
            .store
            .list_workspaces()
            .await
            .map(|w| w.len())
            .unwrap_or(0)
    } else {
        runtime_list.len()
    };
    let mut mcp_connected = 0usize;
    let mut mcp_total = 0usize;
    for rt in runtime_list {
        for srv in rt.registry.mcp_statuses().await {
            mcp_total += 1;
            if matches!(
                srv.state,
                marklet_core::registry::mcp::McpServerState::Connected
            ) {
                mcp_connected += 1;
            }
        }
    }

    let elapsed = state.started_at.elapsed();
    Json(json!({
        "status": "ok",
        "version": marklet_core::engine_version(),
        "pid": std::process::id(),
        "uptime_secs": elapsed.as_secs(),
        "uptime_ms": elapsed.as_millis() as u64,
        "url": url,
        "workspaces_count": ws_count,
        "active_runs": state.active_runs.load(Ordering::Relaxed),
        "pending_approvals": pending_approvals,
        "mcp_connected": mcp_connected,
        "mcp_total": mcp_total
    }))
    .into_response()
}

pub(super) async fn events_sse(
    State(state): State<Arc<DaemonState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.events_tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(evt) => {
            let json = serde_json::to_string(&evt).ok()?;
            Some(Ok(Event::default().data(json)))
        }
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

pub(super) async fn list_workspaces(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let list = state
        .store
        .list_workspaces()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "workspaces": list,
        "default_workspaces_dir": state.marklet_home.join("workspaces").to_string_lossy().to_string(),
    })))
}

#[derive(Deserialize)]
pub(super) struct CreateWorkspaceBody {
    name: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default = "default_true")]
    seed_if_empty: bool,
    #[serde(default)]
    create_if_missing: bool,
}

fn default_true() -> bool {
    true
}

pub(super) async fn create_workspace(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<CreateWorkspaceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let ws = state
        .create_workspace(
            body.name,
            body.path.as_deref(),
            body.seed_if_empty,
            body.create_if_missing,
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "workspace": ws })))
}

#[derive(Deserialize)]
pub(super) struct UpdateWorkspaceBody {
    name: String,
}

pub(super) async fn update_workspace(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateWorkspaceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let ws = state
        .rename_workspace(&id, &body.name)
        .await
        .map_err(|e| {
            let code = if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(code, e)
        })?;
    Ok(Json(json!({ "workspace": ws })))
}

pub(super) async fn delete_workspace(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if id == "starter" {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Cannot remove the built-in starter workspace",
        ));
    }
    let mut ws_path = state
        .store
        .get_workspace(&id)
        .await
        .ok()
        .flatten()
        .map(|w| std::path::PathBuf::from(w.path));
    state
        .store
        .delete_workspace(&id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let removed_rt = {
        let mut guard = state.runtimes.write().await;
        guard.remove(&id)
    };
    if let Some(ref rt) = removed_rt {
        rt.bg_cancel.cancel();
    }
    if ws_path.is_none() {
        ws_path = removed_rt.map(|rt| std::path::PathBuf::from(&rt.workspace.path));
    }
    state.services.remove_workspace_services(&id).await;
    state.dispose_panels(Some(&id)).await;
    if let Some(dir) = ws_path {
        let mut cache = state.workflow_dir_cache.write().await;
        cache.remove(&dir.join("workflows"));
    }
    {
        let mut guard = state.active_panel_workbench.write().await;
        guard.remove(&id);
    }
    {
        let mut guard = state.active_panel_workspace.write().await;
        if guard.as_deref() == Some(id.as_str()) {
            *guard = None;
        }
    }
    {
        let mut guard = state.self_config_write_until.write().await;
        guard.remove(&id);
    }
    {
        let mut guard = state.self_panel_write_until.write().await;
        guard.retain(|(ws_id, _), _| ws_id != &id);
    }
    state.refresh_trigger_watchers().await;
    state.refresh_knowledge_watchers().await;
    Ok(Json(json!({ "deleted": id })))
}

pub(super) async fn list_workflows(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let workflows = state
        .list_workflows(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({ "workflows": workflows })))
}

pub(super) async fn get_workflow(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let detail = state
        .get_workflow_detail(&id, &name)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({ "workflow": detail })))
}

#[derive(Deserialize)]
pub(super) struct SaveWorkflowBody {
    content: String,
}

pub(super) async fn save_workflow(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<SaveWorkflowBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let detail = state
        .save_workflow(&id, &name, &body.content)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "workflow": detail })))
}

pub(super) async fn delete_workflow_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let deleted = state
        .delete_workflow(&id, &name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
pub(super) struct ToggleWorkflowScheduleBody {
    enabled: bool,
}

pub(super) async fn toggle_workflow_schedule_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<ToggleWorkflowScheduleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let workflow = state
        .toggle_workflow_schedule(&id, &name, body.enabled)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let schedules = state
        .list_schedules(Some(&id))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "workflow": workflow,
        "schedules": schedules
    })))
}

pub(super) async fn resume_workflow_autorun_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let autorun_state = state
        .resume_workflow_autorun(&id, &name)
        .await
        .map_err(|e| {
            let status = if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(status, e)
        })?;
    Ok(Json(json!({
        "ok": true,
        "autorun_state": autorun_state
    })))
}

#[derive(Deserialize)]
pub(super) struct AutorunSkipsQuery {
    #[serde(default)]
    since: Option<String>,
    #[serde(default, alias = "workflow_name")]
    workflow: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn list_autorun_skips_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(q): Query<AutorunSkipsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let skips = state
        .store
        .list_trigger_skip_events(
            &id,
            q.since.as_deref(),
            q.workflow.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
        .map_err(|e| {
            let status = if e.starts_with("invalid `since`") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            api_err(status, e)
        })?;
    Ok(Json(json!({ "skips": skips })))
}

#[derive(Deserialize)]
pub(super) struct CreateWorkflowBody {
    name: String,
    content: Option<String>,
}

pub(super) async fn create_workflow(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<CreateWorkflowBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "Workflow name is required"));
    }
    let content = body.content.unwrap_or_else(|| {
        format!(
            "---\nname: {name}\ndescription: 新建轻量级工作流\nmodel: mock-smart\nmax_tool_steps: 4\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\n请结合用户输入提供简洁清晰的回复：\n- 用户问题：{{{{input.question}}}}\n"
        )
    });
    let detail = state
        .save_workflow(&id, name, &content)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "workflow": detail })))
}

#[derive(Deserialize)]
pub(super) struct ValidateWorkflowBody {
    content: String,
    #[serde(default)]
    name: Option<String>,
}

pub(super) async fn validate_workflow_draft(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<ValidateWorkflowBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let name = body.name.unwrap_or_else(|| "draft".to_string());
    let detail = state
        .validate_workflow_markdown(&rt, &name, &format!("{name}.md"), &body.content)
        .await;
    Ok(Json(json!({ "workflow": detail })))
}

pub(super) async fn list_workspace_tests_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (suites, diagnostics) = state
        .list_workspace_tests(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({
        "suites": suites,
        "diagnostics": diagnostics,
    })))
}

#[derive(Deserialize)]
pub(super) struct RunTestsBody {
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    case: Option<String>,
    #[serde(default)]
    include_callers: bool,
}

pub(super) async fn run_workspace_tests_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<RunTestsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let summary = state
        .run_workspace_tests(&id, body.workflow, body.case, body.include_callers)
        .await
        .map_err(|e| {
            let status = if e.contains("not found in registry")
                || (e.contains("Workspace") && e.contains("not found"))
            {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(status, e)
        })?;
    Ok(Json(serde_json::to_value(&summary).unwrap_or(Value::Null)))
}

pub(super) async fn save_run_as_test_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, trace_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let saved = state
        .save_run_as_test(&id, &trace_id)
        .await
        .map_err(|e| {
            let status = if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(status, e)
        })?;
    Ok(Json(serde_json::to_value(&saved).unwrap_or(Value::Null)))
}
