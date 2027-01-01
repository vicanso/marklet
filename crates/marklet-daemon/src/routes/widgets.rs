use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use marklet_core::engine::events::{RunEvent, RunOrigin};
use marklet_core::widgets::{validate_widget_id, WidgetCardSpec};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::types::StartRunRequest;
use crate::{DaemonState, Json};

use super::api_err;

#[derive(Deserialize)]
pub(super) struct ListWidgetsQuery {
    workspace_id: Option<String>,
}

pub(super) async fn list_widgets_route(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<ListWidgetsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let ws_filter = q
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all");
    let cards = state
        .store
        .list_widget_cards(ws_filter)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "cards": cards,
        "snapshot_path": state.widget_snapshot_path().to_string_lossy().to_string(),
    })))
}

pub(super) async fn get_widget_snapshot_route(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let snapshot = state
        .rebuild_and_write_widget_snapshot(true)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "snapshot": snapshot })))
}

pub(super) async fn reload_widgets_route(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let snapshot = state
        .rebuild_and_write_widget_snapshot(true)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let _ = state.events_tx.send(RunEvent::WidgetUpdated {
        workspace_id: String::new(),
        widget_id: None,
    });
    Ok(Json(json!({
        "ok": true,
        "generated_at": snapshot.generated_at,
        "card_count": snapshot.custom_cards.len(),
        "snapshot_path": state.widget_snapshot_path().to_string_lossy().to_string(),
    })))
}

pub(super) async fn get_widget_card_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, widget_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if let Err(e) = validate_widget_id(&widget_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, e));
    }
    let card = state
        .store
        .get_widget_card(&workspace_id, &widget_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| {
            api_err(
                StatusCode::NOT_FOUND,
                format!("widget card `{workspace_id}:{widget_id}` not found"),
            )
        })?;
    Ok(Json(json!({ "card": card })))
}

pub(super) async fn upsert_widget_card_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, widget_id)): Path<(String, String)>,
    Json(spec): Json<WidgetCardSpec>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if let Err(e) = validate_widget_id(&widget_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, e));
    }
    if state
        .store
        .get_workspace(&workspace_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .is_none()
    {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("workspace `{workspace_id}` not found"),
        ));
    }
    let card = state
        .store
        .upsert_widget_card(&workspace_id, &widget_id, spec)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = state.rebuild_and_write_widget_snapshot(true).await;
    let _ = state.events_tx.send(RunEvent::WidgetUpdated {
        workspace_id,
        widget_id: Some(card.widget_id.clone()),
    });
    Ok(Json(json!({ "card": card })))
}

pub(super) async fn delete_widget_card_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, widget_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if let Err(e) = validate_widget_id(&widget_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, e));
    }
    let deleted = state
        .store
        .delete_widget_card(&workspace_id, &widget_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if deleted {
        let _ = state.rebuild_and_write_widget_snapshot(true).await;
        let _ = state.events_tx.send(RunEvent::WidgetUpdated {
            workspace_id,
            widget_id: Some(widget_id),
        });
    }
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
pub(super) struct RunWidgetPresetBody {
    preset_id: String,
}

pub(super) async fn run_widget_preset_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<RunWidgetPresetBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let preset_id = body.preset_id.trim();
    if preset_id.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "preset_id is required"));
    }
    let presets = state.evaluate_quick_run_presets().await;
    let Some(found) = presets.into_iter().find(|p| p.item.id == preset_id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("quick run preset `{preset_id}` not found"),
        ));
    };
    if !found.item.can_direct_run {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "preset requires interactive input or clipboard and must be opened in Marklet",
        ));
    }

    let mut rx = state.events_tx.subscribe();
    let rec = state
        .start_run(StartRunRequest {
            workspace_id: found.item.workspace_id.clone(),
            workflow_name: found.item.workflow.clone(),
            input: found.item.input.clone(),
            session_id: None,
            source: "widget".to_string(),
            origin: Some(RunOrigin {
                kind: "manual".to_string(),
                trigger_id: Some(format!("widget:preset:{}", found.item.id)),
                catch_up: false,
            }),
            actor: None,
            conversation: None,
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let trace_id = rec.trace_id.clone();
    let mut final_status = rec.status.as_str().to_string();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(2_500);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == trace_id => {
                final_status = run.status.as_str().to_string();
                break;
            }
            Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) if approval.trace_id == trace_id => {
                final_status = "waiting_approval".to_string();
                break;
            }
            Ok(Ok(RunEvent::HumanInputRequested { trace_id: tid, .. })) if tid == trace_id => {
                final_status = "waiting_input".to_string();
                break;
            }
            Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            _ => break,
        }
    }
    if final_status == "running"
        && let Ok(Some(latest)) = state.store.get_run_record(&trace_id).await
    {
        final_status = latest.status.as_str().to_string();
    }

    let snapshot = state
        .rebuild_and_write_widget_snapshot(true)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "started": true,
        "trace_id": trace_id,
        "status": final_status,
        "snapshot": snapshot,
    })))
}

#[derive(Deserialize)]
pub(super) struct RefreshWidgetCardBody {
    workspace_id: String,
    widget_id: String,
}

pub(super) async fn refresh_widget_card_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<RefreshWidgetCardBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let workspace_id = body.workspace_id.trim();
    let widget_id = body.widget_id.trim();
    if let Err(e) = validate_widget_id(widget_id) {
        return Err(api_err(StatusCode::BAD_REQUEST, e));
    }
    let card = state
        .store
        .get_widget_card(workspace_id, widget_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| {
            api_err(
                StatusCode::NOT_FOUND,
                format!("widget card `{workspace_id}:{widget_id}` not found"),
            )
        })?;
    let Some(refresh) = card.spec.refresh_workflow.clone() else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("widget card `{workspace_id}:{widget_id}` has no refreshWorkflow configured"),
        ));
    };

    let mut rx = state.events_tx.subscribe();
    let rec = state
        .start_run(StartRunRequest {
            workspace_id: workspace_id.to_string(),
            workflow_name: refresh.name,
            input: Value::Object(refresh.input),
            session_id: None,
            source: "widget".to_string(),
            origin: Some(RunOrigin {
                kind: "manual".to_string(),
                trigger_id: Some(format!("widget:refresh:{workspace_id}:{widget_id}")),
                catch_up: false,
            }),
            actor: None,
            conversation: None,
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let trace_id = rec.trace_id.clone();
    let mut final_status = rec.status.as_str().to_string();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(8_000);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == trace_id => {
                final_status = run.status.as_str().to_string();
                tokio::time::sleep(Duration::from_millis(75)).await;
                break;
            }
            Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) if approval.trace_id == trace_id => {
                final_status = "waiting_approval".to_string();
                break;
            }
            Ok(Ok(RunEvent::HumanInputRequested { trace_id: tid, .. })) if tid == trace_id => {
                final_status = "waiting_input".to_string();
                break;
            }
            Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            _ => break,
        }
    }
    if final_status == "running"
        && let Ok(Some(latest)) = state.store.get_run_record(&trace_id).await
    {
        final_status = latest.status.as_str().to_string();
    }

    let updated_card = state
        .store
        .get_widget_card(workspace_id, widget_id)
        .await
        .ok()
        .flatten()
        .unwrap_or(card);
    let snapshot = state
        .rebuild_and_write_widget_snapshot(true)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "started": true,
        "trace_id": trace_id,
        "status": final_status,
        "card": updated_card,
        "snapshot": snapshot,
    })))
}
