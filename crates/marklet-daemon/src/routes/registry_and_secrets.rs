use std::path::Path as StdPath;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use marklet_core::config::kv_cache::{EffectiveKvBackend, DEFAULT_KV_TIMEOUT_MS};
use marklet_core::config::models::ModelConfig;
use marklet_core::config::preferences::{
    load_preferences_with_status, preferences_file_path, save_preferences, UserPreferencesFile,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::{A2aPeerConfig, McpServerConfig, ToolConfig};
use marklet_core::engine::events::RunEvent;
use marklet_core::llm::build_provider;
use marklet_core::store::kv_engine::{test_kv_redis_connection, KvConnectionTestResult};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{DaemonState, Json, ModelsOverview, ToolsOverview};

use super::api_err;

#[derive(Deserialize, Default)]
pub(super) struct GetToolsQuery {
    #[serde(default)]
    include_raw: Option<bool>,
}

pub(super) async fn get_tools(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Query(query): Query<GetToolsQuery>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(
        state
            .build_tools_overview_opts(&rt, query.include_raw.unwrap_or(true))
            .await,
    ))
}

#[derive(Deserialize)]
pub(super) struct ToolsRawQuery {
    #[serde(default)]
    file: Option<String>,
}

pub(super) async fn get_tools_raw(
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

#[derive(Deserialize)]
pub(super) struct SaveYamlBody {
    raw_yaml: String,
}

pub(super) async fn save_tools_raw(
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

pub(super) async fn save_tools(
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
pub(super) struct SaveSandboxNetworkBody {
    allowed_hosts: Vec<String>,
}

pub(super) async fn save_sandbox_network_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveSandboxNetworkBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_sandbox_network(&id, body.allowed_hosts)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

#[derive(Deserialize)]
pub(super) struct UpsertToolBody {
    #[serde(default)]
    original_name: Option<String>,
    tool: ToolConfig,
}

pub(super) async fn upsert_tool_route(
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

pub(super) async fn delete_tool_route(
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
pub(super) struct UpsertMcpBody {
    #[serde(default)]
    original_name: Option<String>,
    server: McpServerConfig,
}

pub(super) async fn upsert_mcp_route(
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

pub(super) async fn delete_mcp_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, server)): Path<(String, String)>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_mcp_server(&id, &server)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn reconnect_mcp(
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
pub(super) struct UpsertA2aPeerBody {
    #[serde(default)]
    original_name: Option<String>,
    peer: A2aPeerConfig,
}

pub(super) async fn upsert_a2a_peer_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertA2aPeerBody>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_a2a_peer(&id, body.original_name.as_deref(), body.peer)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn delete_a2a_peer_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, peer)): Path<(String, String)>,
) -> Result<Json<ToolsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_a2a_peer(&id, &peer)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn refresh_a2a_peer_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, peer)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let cfg = rt
        .tools_file
        .a2a_peers
        .iter()
        .find(|p| p.name == peer)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("A2A peer `{peer}` not found")))?;
    let status_res = rt
        .registry
        .refresh_a2a_peer(&cfg, &rt.resolver, &rt.redactor)
        .await;
    let peers = rt.registry.a2a_statuses().await;
    let _ = state.events_tx.send(RunEvent::A2aPeerStatusChanged {
        workspace_id: id.clone(),
        peers: peers.clone(),
    });
    let _ = state.events_tx.send(RunEvent::WorkspaceChanged {
        workspace_id: id.clone(),
    });
    let status = match status_res {
        Ok(s) => s,
        Err(err) => peers
            .iter()
            .find(|p| p.name == peer)
            .cloned()
            .ok_or_else(|| api_err(StatusCode::BAD_REQUEST, err))?,
    };
    Ok(Json(json!({
        "peer": status,
        "a2a_peers": peers,
        "tools": rt.registry.list_tools().await,
    })))
}

#[derive(Deserialize)]
pub(super) struct TestToolBody {
    #[serde(default)]
    args: Value,
}

pub(super) async fn test_tool(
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
    let detailed = rt
        .registry
        .call(&tool_name, &args, &rt.resolver, &rt.redactor)
        .detailed()
        .await;
    let ok = detailed.outcome.is_ok();
    let output = rt.redactor.redact_str(&detailed.outcome.into_tool_content());
    let logs: Vec<String> = detailed
        .logs
        .into_iter()
        .map(|l| rt.redactor.redact_str(&l))
        .collect();
    Ok(Json(json!({
        "ok": ok,
        "output": output,
        "latency_ms": detailed.duration_ms,
        "duration_ms": detailed.duration_ms,
        "logs": logs,
        "connection_calls": detailed.connection_calls,
        "sources": detailed.sources,
    })))
}

pub(super) async fn generate_workspace_types(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let rt = state
        .ensure_runtime(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let ws_dir = StdPath::new(&rt.workspace.path);
    let out_path = marklet_core::registry::ts_types::write_marklet_env_dts(ws_dir)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let content = marklet_core::registry::ts_types::generate_marklet_env_dts();
    Ok(Json(json!({
        "path": out_path.display().to_string(),
        "content": content,
    })))
}

pub(super) async fn get_marklet_env_dts() -> Json<Value> {
    Json(json!({
        "content": marklet_core::registry::ts_types::generate_marklet_env_dts(),
    }))
}

pub(super) async fn get_models(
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

pub(super) async fn save_models(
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

pub(super) async fn set_default_model_route(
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

pub(super) async fn clear_default_model_route(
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
pub(super) struct UpsertModelBody {
    #[serde(default)]
    original_name: Option<String>,
    model: ModelConfig,
}

pub(super) async fn upsert_model_route(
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

pub(super) async fn delete_model_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<ModelsOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_model(&id, &name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn test_model(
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

pub(super) async fn list_secrets(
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
pub(super) struct SetSecretBody {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    remark: Option<String>,
}

pub(super) async fn set_secret(
    State(state): State<Arc<DaemonState>>,
    Path(key): Path<String>,
    Json(body): Json<SetSecretBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if key.trim().is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "secret key cannot be empty",
        ));
    }
    let has_value = body.value.as_deref().is_some_and(|v| !v.is_empty());
    let has_remark = body.remark.is_some();
    if !has_value && !has_remark {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "secret value or remark is required",
        ));
    }

    let store = marklet_core::config::secrets::SecretStore::new(state.marklet_home.clone());
    if let Some(val) = body.value.as_deref().filter(|v| !v.is_empty()) {
        store
            .set(&key, val)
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
        futures::future::join_all(ws_ids.into_iter().map(|wid| {
            let state = state.clone();
            let key = key.clone();
            async move {
                let _ = state.reload_workspace_for_secret(&wid, &key).await;
            }
        }))
        .await;
    }
    if let Some(remark) = body.remark.as_deref() {
        store
            .set_remark(&key, remark)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    }
    Ok(Json(json!({ "key": key, "saved": true })))
}

pub(super) async fn delete_secret(
    State(state): State<Arc<DaemonState>>,
    Path(key): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let store = marklet_core::config::secrets::SecretStore::new(state.marklet_home.clone());
    store
        .delete(&key)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "key": key, "deleted": true })))
}

pub(super) async fn get_preferences_route(State(state): State<Arc<DaemonState>>) -> Json<Value> {
    let _guard = state.prefs_lock.lock().await;
    let home = state.marklet_home.clone();
    let (prefs, exists) = tokio::task::spawn_blocking(move || load_preferences_with_status(&home))
        .await
        .unwrap_or_default();
    let path = preferences_file_path(&state.marklet_home);
    Json(json!({
        "preferences": prefs,
        "exists": exists,
        "path": path.to_string_lossy(),
    }))
}

pub(super) async fn save_preferences_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<UserPreferencesFile>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let _guard = state.prefs_lock.lock().await;
    let home = state.marklet_home.clone();
    let (saved, path) = tokio::task::spawn_blocking(move || save_preferences(&home, &body))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    state.notify_widget_snapshot_dirty();
    let st = state.clone();
    tokio::spawn(async move {
        let _ = st.run_storage_cleanup(false).await;
    });
    Ok(Json(json!({
        "preferences": saved,
        "exists": true,
        "path": path.to_string_lossy(),
    })))
}

#[derive(Deserialize)]
pub(super) struct TestKvCacheBody {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub backend: String,
    #[serde(default)]
    pub redis_url: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub(super) async fn test_kv_cache_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<TestKvCacheBody>,
) -> Result<Json<KvConnectionTestResult>, (StatusCode, Json<Value>)> {
    let backend = EffectiveKvBackend::parse_str(&body.backend).ok_or_else(|| {
        api_err(
            StatusCode::BAD_REQUEST,
            format!("Invalid kv_cache backend '{}'", body.backend),
        )
    })?;
    let timeout_ms = body.timeout_ms.unwrap_or(DEFAULT_KV_TIMEOUT_MS).clamp(100, 30_000);
    if let Some(ws_id) = body.workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(rt) = state.ensure_runtime(ws_id).await {
            let result = match test_kv_redis_connection(
                backend,
                &body.redis_url,
                timeout_ms,
                &rt.resolver,
                &rt.redactor,
            )
            .await
            {
                Ok(ok) => ok,
                Err(message) => KvConnectionTestResult {
                    ok: false,
                    mode: backend.as_str().to_string(),
                    latency_ms: 0,
                    message,
                },
            };
            return Ok(Json(result));
        }
    }
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let result = match test_kv_redis_connection(
        backend,
        &body.redis_url,
        timeout_ms,
        &resolver,
        &redactor,
    )
    .await
    {
        Ok(ok) => ok,
        Err(message) => KvConnectionTestResult {
            ok: false,
            mode: backend.as_str().to_string(),
            latency_ms: 0,
            message,
        },
    };
    Ok(Json(result))
}
