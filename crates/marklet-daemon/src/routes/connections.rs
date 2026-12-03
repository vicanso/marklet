use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use marklet_core::config::connections::ConnectionConfig;
use marklet_core::config::workspace::WorkspaceConfigFile;
use marklet_core::registry::connections::knowledge::KnowledgeUpsertInput;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::DaemonState;

use super::api_err;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum SaveActorsBody {
    Raw { raw_yaml: String },
    Structured { groups: BTreeMap<String, Vec<String>> },
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum SaveConnectionsBody {
    Raw { raw_yaml: String },
    Structured { connections: Vec<ConnectionConfig> },
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum UpsertConnectionBody {
    Wrapped {
        #[serde(default)]
        original_name: Option<String>,
        connection: ConnectionConfig,
    },
    Direct(ConnectionConfig),
}

pub(super) async fn get_connections_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .get_connections_overview(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(payload))
}

pub(super) async fn save_connections_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveConnectionsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = match body {
        SaveConnectionsBody::Raw { raw_yaml } => state
            .save_connections_raw(&id, &raw_yaml)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        SaveConnectionsBody::Structured { connections } => state
            .save_connections_list(&id, connections)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
    };
    Ok(Json(payload))
}

pub(super) async fn upsert_connection_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<UpsertConnectionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (original_name, conn) = match body {
        UpsertConnectionBody::Wrapped {
            original_name,
            connection,
        } => (original_name, connection),
        UpsertConnectionBody::Direct(conn) => (None, conn),
    };
    let payload = state
        .upsert_connection(&id, original_name.as_deref(), conn)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(payload))
}

pub(super) async fn delete_connection_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .delete_connection(&id, &name)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(payload))
}

pub(super) async fn test_connection_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .test_workspace_connection(&id, &name)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(payload))
}

pub(super) async fn introspect_connection_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .introspect_workspace_connection(&id, &name)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(payload))
}

pub(super) async fn get_actors_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .get_workspace_actors(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(payload))
}

pub(super) async fn save_actors_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<SaveActorsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = match body {
        SaveActorsBody::Raw { raw_yaml } => state
            .save_workspace_actors_raw(&id, &raw_yaml)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        SaveActorsBody::Structured { groups } => state
            .save_workspace_actors_groups(&id, groups)
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
    };
    Ok(Json(payload))
}

pub(super) async fn get_workspace_config_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .get_workspace_time_config(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(payload))
}

pub(super) async fn save_workspace_config_route(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
    Json(body): Json<WorkspaceConfigFile>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = state
        .save_workspace_time_config(&id, body)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(payload))
}

#[derive(Deserialize)]
pub(super) struct SearchPreviewBody {
    query: String,
    #[serde(default)]
    top_k: Option<usize>,
    #[serde(default)]
    path_prefix: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct KnowledgeUpsertBody {
    #[serde(alias = "docId")]
    doc_id: String,
    title: String,
    content: String,
    #[serde(default, alias = "sourceUrl")]
    source_url: Option<String>,
    #[serde(default, alias = "resolveGapKey")]
    resolve_gap_key: Option<String>,
    #[serde(default, alias = "feedbackIds")]
    feedback_ids: Option<Vec<String>>,
}

pub(super) async fn get_knowledge_index_status_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .get_knowledge_index_status(&id, &name)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!(status)))
}

pub(super) async fn reindex_knowledge_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = state
        .reindex_knowledge_connection(&id, &name)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!(status)))
}

pub(super) async fn search_knowledge_preview_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<SearchPreviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let res = state
        .search_knowledge_preview(
            &id,
            &name,
            &body.query,
            body.top_k,
            body.path_prefix.as_deref(),
        )
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!(res)))
}

pub(super) async fn upsert_knowledge_doc_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<KnowledgeUpsertBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let res = state
        .upsert_knowledge_doc(
            &id,
            &name,
            KnowledgeUpsertInput {
                doc_id: body.doc_id,
                title: body.title,
                content: body.content,
                source_url: body.source_url,
            },
        )
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    if body.resolve_gap_key.is_some() || body.feedback_ids.is_some() {
        let resolved_count = state
            .resolve_gap_after_kb_save(
                &id,
                body.resolve_gap_key.as_deref(),
                body.feedback_ids.as_deref(),
            )
            .await
            .map_err(|(code, msg)| api_err(code, msg))?;
        return Ok(Json(json!({
            "doc_id": res.doc_id,
            "path": res.path,
            "chunks_indexed": res.chunks_indexed,
            "resolved_feedback_count": resolved_count,
        })));
    }
    Ok(Json(json!(res)))
}

pub(super) async fn delete_knowledge_doc_route(
    State(state): State<Arc<DaemonState>>,
    Path((id, name, doc_id)): Path<(String, String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let res = state
        .delete_knowledge_doc(&id, &name, &doc_id)
        .await
        .map_err(|(code, msg)| api_err(code, msg))?;
    Ok(Json(json!(res)))
}
