use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use marklet_core::engine::conversation::{ConversationContext, ConversationTurnView};
use serde_json::{json, Value};

use crate::{DaemonState, Json};

use super::api_err;

pub(super) async fn get_conversation_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, workflow_name, key)): Path<(String, String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let trimmed_key = key.trim();
    if trimmed_key.is_empty() {
        return Err(api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "conversation_key_empty: conversation key cannot be empty",
        ));
    }

    let _rt = state
        .ensure_runtime(&workspace_id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let detail = state
        .get_workflow_detail(&workspace_id, &workflow_name)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let workflow = detail.parsed.ok_or_else(|| {
        api_err(
            StatusCode::BAD_REQUEST,
            format!("Workflow `{workflow_name}` has parse errors"),
        )
    })?;
    let Some(policy) = workflow.conversation else {
        return Err(api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                workflow.name
            ),
        ));
    };

    let records = state
        .store
        .load_conversation_turns(
            &workspace_id,
            &workflow.name,
            trimmed_key,
            policy.ttl_ms,
            policy.max_turns,
        )
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let summary = if policy.compact {
        state
            .store
            .load_conversation_summary(&workspace_id, &workflow.name, trimmed_key)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
    } else {
        None
    };

    let turns_view: Vec<ConversationTurnView> =
        records.into_iter().map(|r| r.into_view()).collect();
    let conv_ctx = ConversationContext {
        key: trimmed_key.to_string(),
        owner_workflow: workflow.name.clone(),
        max_chars: policy.max_chars,
        turns: turns_view,
        summary,
        compact: policy.compact,
    };

    Ok(Json(json!({
        "workspace_id": workspace_id,
        "workflow": workflow.name,
        "key": trimmed_key,
        "policy": policy,
        "turns": conv_ctx.template_turns_value(),
        "last": conv_ctx.template_last_value(),
        "markdown": conv_ctx.format_markdown(),
        "summary": conv_ctx.summary,
    })))
}

pub(super) async fn delete_conversation_route(
    State(state): State<Arc<DaemonState>>,
    Path((workspace_id, workflow_name, key)): Path<(String, String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let trimmed_key = key.trim();
    if trimmed_key.is_empty() {
        return Err(api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "conversation_key_empty: conversation key cannot be empty",
        ));
    }

    let _rt = state
        .ensure_runtime(&workspace_id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let canonical_workflow = match state
        .get_workflow_detail(&workspace_id, &workflow_name)
        .await
    {
        Ok(d) => d
            .parsed
            .map(|p| p.name)
            .unwrap_or_else(|| workflow_name.clone()),
        Err(e) => return Err(api_err(StatusCode::NOT_FOUND, e)),
    };

    let deleted = state
        .store
        .delete_conversation(&workspace_id, &canonical_workflow, trimmed_key)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok(Json(json!({
        "ok": true,
        "workspace_id": workspace_id,
        "workflow": canonical_workflow,
        "key": trimmed_key,
        "deleted": deleted,
    })))
}
