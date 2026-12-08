use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use marklet_core::panels::{PanelViewportState, PanelWorkbenchState};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state_panels::{keep_panels_set, PanelSessionKey};
use crate::DaemonState;

use super::api_err;

fn status_for_panel_err(msg: &str) -> StatusCode {
    if msg.contains("not found") || msg.contains("not mounted") {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    }
}

#[derive(Deserialize)]
pub(super) struct CreatePanelBody {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct SavePanelSourceBody {
    content: String,
}

#[derive(Deserialize, Default)]
pub(super) struct MountPanelBody {
    #[serde(default)]
    workbench: Option<PanelWorkbenchState>,
    #[serde(default)]
    viewport: Option<PanelViewportState>,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    keep_panels: Vec<PanelSessionKey>,
}

#[derive(Deserialize)]
pub(super) struct PanelEventBody {
    handler_id: String,
    #[serde(default)]
    value: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct UpdateWorkbenchBody {
    #[serde(default)]
    active_section: String,
    #[serde(default)]
    selected_workflow: Option<String>,
    #[serde(default)]
    selected_run: Option<String>,
    #[serde(default)]
    paused: Option<bool>,
    #[serde(default)]
    keep_panels: Vec<PanelSessionKey>,
}

#[derive(Deserialize, Default)]
pub(super) struct DisposePanelsBody {
    #[serde(default)]
    workspace_id: Option<String>,
    #[serde(default)]
    panel_name: Option<String>,
    #[serde(default)]
    keep_panels: Vec<PanelSessionKey>,
}

pub(super) async fn list_panels_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.list_workspace_panels(&id).await {
        Ok(panels) => Ok(Json(json!({ "panels": panels }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn create_panel_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<CreatePanelBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    match state
        .save_panel_source(&id, &body.name, body.content, body.title)
        .await
    {
        Ok(panel) => Ok((StatusCode::CREATED, Json(json!({ "panel": panel })))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn get_panel_source_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.get_panel_source(&id, &name).await {
        Ok(panel) => Ok(Json(json!({ "panel": panel }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn save_panel_source_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<SavePanelSourceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state
        .save_panel_source(&id, &name, Some(body.content), None)
        .await
    {
        Ok(panel) => Ok(Json(json!({ "panel": panel }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn delete_panel_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.delete_panel(&id, &name).await {
        Ok(()) => Ok(Json(json!({ "deleted": true }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn mount_panel_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    body: Option<Json<MountPanelBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let body = body.map(|b| b.0).unwrap_or_default();
    match state
        .mount_workspace_panel(
            &id,
            &name,
            body.workbench,
            body.viewport,
            body.paused,
            &body.keep_panels,
        )
        .await
    {
        Ok(snapshot) => Ok(Json(json!({ "snapshot": snapshot }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn reload_panel_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    body: Option<Json<MountPanelBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let body = body.map(|b| b.0).unwrap_or_default();
    match state
        .reload_workspace_panel(
            &id,
            &name,
            body.workbench,
            body.viewport,
            body.paused,
            &body.keep_panels,
        )
        .await
    {
        Ok(snapshot) => Ok(Json(json!({ "snapshot": snapshot }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn get_panel_snapshot_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.get_panel_snapshot(&id, &name).await {
        Ok(snapshot) => Ok(Json(json!({ "snapshot": snapshot }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn dispatch_panel_event_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<PanelEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state
        .dispatch_panel_ui_event(&id, &name, body.handler_id, body.value)
        .await
    {
        Ok(snapshot) => Ok(Json(json!({ "snapshot": snapshot }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn update_panel_workbench_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateWorkbenchBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let workbench = PanelWorkbenchState {
        active_section: body.active_section,
        selected_workflow: body.selected_workflow,
        selected_run: body.selected_run,
    };
    match state
        .update_panel_workbench_context(&id, workbench, body.paused, &body.keep_panels)
        .await
    {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn update_panel_viewport_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<PanelViewportState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.update_panel_viewport(&id, &name, body).await {
        Ok(snapshot) => Ok(Json(json!({ "snapshot": snapshot }))),
        Err(e) => Err(api_err(status_for_panel_err(&e), e)),
    }
}

pub(super) async fn dispose_panels_route(
    State(state): State<Arc<DaemonState>>,
    body: Option<Json<DisposePanelsBody>>,
) -> Json<Value> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let keep = keep_panels_set(&body.keep_panels);
    let disposed = state
        .dispose_panels_scoped(body.workspace_id.as_deref(), body.panel_name.as_deref(), &keep)
        .await;
    Json(json!({ "disposed": disposed }))
}
