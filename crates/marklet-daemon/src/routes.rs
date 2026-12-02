use std::convert::Infallible;
use std::path::Path as StdPath;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use chrono::Local;
use futures::stream::Stream;
use marklet_core::config::models::ModelConfig;
use marklet_core::config::schedule::{
    evaluate_schedule_at, parse_schedule, preview_next_fires, WorkflowScheduleInput,
};
use marklet_core::config::schedules::{ManagedServiceConfig, ScheduledJobConfig};
use marklet_core::config::tools::{McpServerConfig, ToolConfig};
use marklet_core::engine::approval::{ApprovalDecision, DecideError};
use marklet_core::engine::events::RunEvent;
use marklet_core::llm::build_provider;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;
use tower_http::cors::CorsLayer;

use crate::{DaemonState, ModelsOverview, ScheduledJobsOverview, StartRunRequest, ToolsOverview};

pub fn router(state: Arc<DaemonState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/events", get(events_sse))
        .route("/api/v1/workspaces", get(list_workspaces).post(create_workspace))
        .route("/api/v1/workspaces/{id}", delete(delete_workspace))
        .route(
            "/api/v1/workspaces/{id}/workflows",
            get(list_workflows).post(create_workflow),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/validate",
            post(validate_workflow_draft),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}",
            get(get_workflow)
                .put(save_workflow)
                .delete(delete_workflow_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}/schedule/toggle",
            post(toggle_workflow_schedule_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools",
            get(get_tools).put(save_tools),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/raw",
            get(get_tools_raw).put(save_tools_raw),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/item",
            post(upsert_tool_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/item/{tool_name}",
            delete(delete_tool_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp",
            post(upsert_mcp_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp/{server}",
            delete(delete_mcp_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp/{server}/reconnect",
            post(reconnect_mcp),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/{tool_name}/test",
            post(test_tool),
        )
        .route(
            "/api/v1/workspaces/{id}/models",
            get(get_models).put(save_models),
        )
        .route(
            "/api/v1/workspaces/{id}/models/default",
            delete(clear_default_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/{name}/default",
            post(set_default_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/item",
            post(upsert_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/item/{name}",
            delete(delete_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/{name}/test",
            post(test_model),
        )
        .route("/api/v1/workspaces/{id}/secrets", get(list_secrets))
        .route(
            "/api/v1/secrets/{key}",
            put(set_secret).delete(delete_secret),
        )
        .route("/api/v1/sessions", get(list_sessions))
        .route("/api/v1/sessions/{session_id}", get(get_session_detail))
        .route("/api/v1/runs", post(start_run))
        .route(
            "/hooks/{workspace_id}/{workflow}/{trigger_id}",
            post(webhook_trigger_route),
        )
        .route("/api/v1/runs/{trace_id}", get(get_run_detail))
        .route("/api/v1/runs/{trace_id}/cancel", post(cancel_run_route))
        .route("/api/v1/stats", get(get_stats_route))
        .route("/api/v1/schedules", get(list_schedules_route))
        .route("/api/v1/schedules/preview", post(preview_schedule_route))
        .route(
            "/api/v1/workspaces/{id}/scheduled-jobs",
            get(get_scheduled_jobs).put(save_scheduled_jobs),
        )
        .route(
            "/api/v1/workspaces/{id}/scheduled-jobs/item",
            post(upsert_scheduled_job_route),
        )
        .route(
            "/api/v1/workspaces/{id}/scheduled-jobs/item/{job_id}",
            delete(delete_scheduled_job_route),
        )
        .route(
            "/api/v1/workspaces/{id}/scheduled-jobs/item/{job_id}/toggle",
            post(toggle_scheduled_job_route),
        )
        .route(
            "/api/v1/workspaces/{id}/scheduled-jobs/item/{job_id}/run",
            post(run_scheduled_job_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services",
            get(list_services_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item",
            post(upsert_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}",
            delete(delete_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/toggle",
            post(toggle_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/start",
            post(start_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/stop",
            post(stop_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/restart",
            post(restart_service_route),
        )
        .route("/api/v1/approvals", get(list_approvals))
        .route("/api/v1/approvals/{approval_id}/decide", post(decide_approval))
        .route("/api/v1/human-inputs", get(list_human_inputs))
        .route(
            "/api/v1/human-inputs/{request_id}/submit",
            post(submit_human_input),
        )
        .layer(CorsLayer::permissive())
        .with_state(state)
}

fn api_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

async fn health(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let pending_approvals = state
        .store
        .list_pending_approvals()
        .await
        .map(|v| v.len())
        .unwrap_or(0);
    let url = state.listen_url.read().await.clone();
    let ws_count = state
        .store
        .list_workspaces()
        .await
        .map(|w| w.len())
        .unwrap_or(0);
    let mut mcp_connected = 0usize;
    let mut mcp_total = 0usize;
    {
        let runtimes = state.runtimes.read().await;
        for rt in runtimes.values() {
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
}

async fn events_sse(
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

async fn list_workspaces(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let list = state
        .store
        .list_workspaces()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "workspaces": list })))
}

#[derive(Deserialize)]
struct CreateWorkspaceBody {
    name: Option<String>,
    path: String,
    #[serde(default = "default_true")]
    seed_if_empty: bool,
}

fn default_true() -> bool {
    true
}

async fn create_workspace(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<CreateWorkspaceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let ws = state
        .register_workspace(body.name, &body.path, body.seed_if_empty)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "workspace": ws })))
}

async fn delete_workspace(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if id == "starter" {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Cannot remove the built-in starter workspace",
        ));
    }
    state
        .store
        .delete_workspace(&id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    {
        let mut guard = state.runtimes.write().await;
        guard.remove(&id);
    }
    state.refresh_trigger_watchers().await;
    Ok(Json(json!({ "deleted": id })))
}

async fn list_workflows(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let workflows = state
        .list_workflows(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({ "workflows": workflows })))
}

async fn get_workflow(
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
struct SaveWorkflowBody {
    content: String,
}

async fn save_workflow(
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

async fn delete_workflow_route(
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
struct ToggleWorkflowScheduleBody {
    enabled: bool,
}

async fn toggle_workflow_schedule_route(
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

#[derive(Deserialize)]
struct CreateWorkflowBody {
    name: String,
    content: Option<String>,
}

async fn create_workflow(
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
struct ValidateWorkflowBody {
    content: String,
    #[serde(default)]
    name: Option<String>,
}

async fn validate_workflow_draft(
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

async fn get_tools(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(state.build_tools_overview(&rt).await))
}

#[derive(Deserialize)]
struct ToolsRawQuery {
    #[serde(default)]
    file: Option<String>,
}

async fn get_tools_raw(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(query): Query<ToolsRawQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (file, raw_yaml) = state
        .get_tools_raw_file(&id, query.file.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "file": file, "raw_yaml": raw_yaml })))
}

async fn save_tools_raw(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(query): Query<ToolsRawQuery>,
    Json(body): Json<SaveYamlBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_tools_yaml_for_file(&id, query.file.as_deref(), &body.raw_yaml)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct SaveYamlBody {
    raw_yaml: String,
}

async fn save_tools(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveYamlBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_tools_yaml(&id, &body.raw_yaml)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct UpsertToolBody {
    #[serde(default)]
    original_name: Option<String>,
    tool: ToolConfig,
}

async fn upsert_tool_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertToolBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_tool(&id, body.original_name.as_deref(), body.tool)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn delete_tool_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, tool_name)): Path<(String, String)>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_tool(&id, &tool_name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct UpsertMcpBody {
    #[serde(default)]
    original_name: Option<String>,
    server: McpServerConfig,
}

async fn upsert_mcp_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertMcpBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_mcp_server(&id, body.original_name.as_deref(), body.server)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn delete_mcp_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, server)): Path<(String, String)>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_mcp_server(&id, &server)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn reconnect_mcp(
    State(state): State<Arc<DaemonState>>,
    Path((id, server)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let ws_path = StdPath::new(&rt.workspace.path);
    let status = rt
        .registry
        .reconnect_mcp(&server, &rt.tools_file, ws_path, &rt.resolver, &rt.redactor)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let servers = rt.registry.mcp_statuses().await;
    let _ = state.events_tx.send(RunEvent::McpStatusChanged {
        workspace_id: id.clone(),
        servers: servers.clone(),
    });
    let _ = state.events_tx.send(RunEvent::WorkspaceChanged {
        workspace_id: id.clone(),
    });
    state.maybe_spawn_mcp_reconnect(&id, rt.clone()).await;
    Ok(Json(json!({
        "server": status,
        "mcp_servers": servers,
        "tools": rt.registry.list_tools().await
    })))
}

#[derive(Deserialize)]
struct TestToolBody {
    #[serde(default)]
    args: Value,
}

async fn test_tool(
    State(state): State<Arc<DaemonState>>,
    Path((id, tool_name)): Path<(String, String)>,
    Json(body): Json<TestToolBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let args = if body.args.is_null() {
        json!({})
    } else {
        body.args
    };
    let t0 = Instant::now();
    let outcome = rt
        .registry
        .execute(&tool_name, &args, &rt.resolver, &rt.redactor)
        .await;
    let ok = outcome.is_ok();
    let output = rt.redactor.redact_str(&outcome.into_tool_content());
    Ok(Json(json!({
        "ok": ok,
        "output": output,
        "latency_ms": t0.elapsed().as_millis() as u64
    })))
}

async fn get_models(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let path = StdPath::new(&rt.workspace.path).join("config/models.yaml");
    let raw_yaml = std::fs::read_to_string(path).unwrap_or_default();
    Ok(Json(ModelsOverview {
        default: rt.default_model.clone(),
        models: rt.models.values().cloned().collect(),
        raw_yaml,
    }))
}

async fn save_models(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    if let Some(raw_yaml) = body.get("raw_yaml").and_then(|v| v.as_str()) {
        let overview = state
            .save_models_yaml(&id, raw_yaml)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
        return Ok(Json(overview));
    }
    if let Some(def_val) = body.get("default") {
        let name = if def_val.is_null() {
            None
        } else {
            def_val.as_str()
        };
        let overview = state
            .set_default_model(&id, name)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
        return Ok(Json(overview));
    }
    Err(api_err(
        StatusCode::BAD_REQUEST,
        "Request body must contain `raw_yaml` or `default`",
    ))
}

async fn set_default_model_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let target = if name == "__none__" {
        None
    } else {
        Some(name.as_str())
    };
    let overview = state
        .set_default_model(&id, target)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn clear_default_model_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .set_default_model(&id, None)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct UpsertModelBody {
    #[serde(default)]
    original_name: Option<String>,
    model: ModelConfig,
}

async fn upsert_model_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertModelBody>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_model(&id, body.original_name.as_deref(), body.model)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn delete_model_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_model(&id, &name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn test_model(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let model = rt
        .models
        .get(&name)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("model `{name}` not found")))?;

    match build_provider(&model, &rt.resolver, &rt.redactor) {
        Err(e) => Ok(Json(json!({ "ok": false, "message": e.to_string() }))),
        Ok(provider) => match provider.test_connection().await {
            Ok(msg) => Ok(Json(json!({ "ok": true, "message": msg }))),
            Err(e) => Ok(Json(json!({ "ok": false, "message": e.to_string() }))),
        },
    }
}

async fn list_secrets(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let secrets = state
        .list_workspace_secrets(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({ "secrets": secrets })))
}

#[derive(Deserialize)]
struct SetSecretBody {
    value: String,
}

async fn set_secret(
    State(state): State<Arc<DaemonState>>,
    Path(key): Path<String>,
    Json(body): Json<SetSecretBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let store = marklet_core::config::secrets::SecretStore::new(state.marklet_home.clone());
    store
        .set(&key, &body.value)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    // Refresh workspace runtimes so resolver/redactor pick up new secret
    let ws_ids: Vec<String> = state
        .store
        .list_workspaces()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|w| w.id)
        .collect();
    for wid in ws_ids {
        let _ = state.reload_workspace(&wid).await;
    }
    Ok(Json(json!({ "key": key, "saved": true })))
}

async fn delete_secret(
    State(state): State<Arc<DaemonState>>,
    Path(key): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let store = marklet_core::config::secrets::SecretStore::new(state.marklet_home.clone());
    store
        .delete(&key)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "key": key, "deleted": true })))
}

fn deserialize_query_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    let Some(s) = raw else {
        return Ok(false);
    };
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" | "" => Ok(false),
        other => Err(serde::de::Error::custom(format!(
            "invalid boolean query param `{other}`"
        ))),
    }
}

#[derive(Deserialize)]
struct SessionsQuery {
    workspace_id: Option<String>,
    status: Option<String>,
    source: Option<String>,
    #[serde(default, deserialize_with = "deserialize_query_bool")]
    hide_empty: bool,
    q: Option<String>,
    limit: Option<usize>,
}

async fn list_sessions(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<SessionsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sessions = state
        .store
        .list_session_summaries_filtered(
            q.workspace_id.as_deref(),
            q.status.as_deref(),
            q.source.as_deref(),
            q.hide_empty,
            q.q.as_deref(),
            q.limit.unwrap_or(100),
        )
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let runs = state
        .store
        .list_runs_filtered(
            q.workspace_id.as_deref(),
            q.status.as_deref(),
            q.source.as_deref(),
            q.hide_empty,
            q.q.as_deref(),
            q.limit.unwrap_or(100),
        )
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "sessions": sessions,
        "runs": runs
    })))
}

async fn get_session_detail(
    State(state): State<Arc<DaemonState>>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let latest_trace = state
        .store
        .get_session_latest_trace(&session_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("session `{session_id}` not found")))?;
    let detail = state
        .store
        .get_run_detail(&latest_trace)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "run detail missing"))?;
    Ok(Json(json!({ "detail": detail })))
}

async fn get_run_detail(
    State(state): State<Arc<DaemonState>>,
    Path(trace_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let detail = state
        .store
        .get_run_detail(&trace_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("run `{trace_id}` not found")))?;
    Ok(Json(json!({ "detail": detail })))
}

async fn cancel_run_route(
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
struct StatsQuery {
    range: Option<String>,
    workspace_id: Option<String>,
}

async fn get_stats_route(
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
struct SchedulesQuery {
    workspace_id: Option<String>,
}

async fn list_schedules_route(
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
struct PreviewScheduleBody {
    schedule: WorkflowScheduleInput,
    #[serde(default)]
    count: Option<usize>,
}

async fn preview_schedule_route(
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

async fn get_scheduled_jobs(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .get_scheduled_jobs_overview(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct SaveSchedulesYamlBody {
    raw_yaml: String,
}

async fn save_scheduled_jobs(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveSchedulesYamlBody>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_schedules_yaml(&id, &body.raw_yaml)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct UpsertScheduledJobBody {
    #[serde(default)]
    original_id: Option<String>,
    job: ScheduledJobConfig,
}

async fn upsert_scheduled_job_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertScheduledJobBody>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_scheduled_job(&id, body.original_id.as_deref(), body.job)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn delete_scheduled_job_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, job_id)): Path<(String, String)>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_scheduled_job(&id, &job_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct ToggleScheduledJobBody {
    enabled: bool,
}

async fn toggle_scheduled_job_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, job_id)): Path<(String, String)>,
    Json(body): Json<ToggleScheduledJobBody>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .toggle_scheduled_job(&id, &job_id, body.enabled)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn run_scheduled_job_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, job_id)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let run = state
        .start_scheduled_job_run(&id, &job_id, "studio")
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))))
}

async fn list_services_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let services = state
        .list_managed_services(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(json!({ "services": services })))
}

#[derive(Deserialize)]
struct UpsertServiceBody {
    #[serde(default)]
    original_id: Option<String>,
    service: ManagedServiceConfig,
}

async fn upsert_service_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertServiceBody>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_managed_service(&id, body.original_id.as_deref(), body.service)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn delete_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
struct ToggleServiceBody {
    enabled: bool,
}

async fn toggle_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
    Json(body): Json<ToggleServiceBody>,
) -> Result<Json<ScheduledJobsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .toggle_managed_service(&id, &service_id, body.enabled)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

async fn start_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .start_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": status })))
}

async fn stop_service_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, service_id)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .stop_managed_service(&id, &service_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": status })))
}

async fn restart_service_route(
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
struct RunQuery {
    #[serde(default)]
    stream: bool,
}

async fn webhook_trigger_route(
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
        .map_err(|(status, msg)| api_err(status, msg))?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "trace_id": trace_id }))))
}

async fn start_run(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<RunQuery>,
    Json(body): Json<StartRunRequest>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    // Subscribe BEFORE starting run so no events are missed in stream mode
    let rx = if q.stream {
        Some(state.events_tx.subscribe())
    } else {
        None
    };

    let run = state
        .start_run(body)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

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
                RunEvent::RunStarted { run } | RunEvent::RunFinished { run } => {
                    run.trace_id == trace_id
                }
                RunEvent::StepStarted { trace_id: t, .. }
                | RunEvent::StepStreamDelta { trace_id: t, .. }
                | RunEvent::StepFinished { trace_id: t, .. }
                | RunEvent::HumanInputRequested { trace_id: t, .. }
                | RunEvent::HumanInputResolved { trace_id: t, .. } => t == &trace_id,
                RunEvent::ApprovalRequested { approval }
                | RunEvent::ApprovalResolved { approval } => approval.trace_id == trace_id,
                RunEvent::McpStatusChanged { .. }
                | RunEvent::WorkspaceChanged { .. }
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

async fn list_approvals(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let approvals = state
        .store
        .list_pending_approvals()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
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
struct DecideApprovalBody {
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

async fn decide_approval(
    State(state): State<Arc<DaemonState>>,
    Path(approval_id): Path<String>,
    Json(body): Json<DecideApprovalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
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
    Ok(Json(json!({ "approval": updated })))
}

async fn list_human_inputs(
    State(state): State<Arc<DaemonState>>,
) -> Json<Value> {
    let human_inputs = state.approval_broker.human_inputs.list_pending();
    Json(json!({ "human_inputs": human_inputs }))
}

#[derive(Deserialize)]
struct SubmitHumanInputBody {
    values: Value,
}

async fn submit_human_input(
    State(state): State<Arc<DaemonState>>,
    Path(request_id): Path<String>,
    Json(body): Json<SubmitHumanInputBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let record = state
        .approval_broker
        .human_inputs
        .submit(&request_id, body.values)
        .map_err(decide_err)?;
    Ok(Json(json!({ "human_input": record })))
}
