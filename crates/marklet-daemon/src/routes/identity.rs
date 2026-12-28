use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use marklet_core::config::gateway::load_gateway_runtime;
use marklet_core::config::identity::{
    identity_dir, PkiKeyStatus, ResolvedNodeIdentity, DEFAULT_OFFLINE_TASK_TTL_SECS,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{DaemonState, Json};

use super::api_err;

async fn build_identity_payload(state: &DaemonState, identity: &ResolvedNodeIdentity) -> Value {
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
    let hub = cfg.effective_hub();
    let pki = state.identity.pki_directory().await;
    let active_count = pki
        .agents
        .values()
        .filter(|e| e.status == PkiKeyStatus::Active)
        .count();

    json!({
        "agent_id": identity.agent_id(),
        "identity_agent_id": identity.persisted_agent_id(),
        "public_key": identity.public_key_b64(),
        "fingerprint": identity.fingerprint(),
        "created_at": identity.created_at(),
        "identity_dir": identity_dir(&state.marklet_home).to_string_lossy().to_string(),
        "hub_enabled": hub.as_ref().and_then(|h| h.enabled).unwrap_or(false),
        "hub_url": hub.as_ref().and_then(|h| h.url.clone()),
        "hub_connected": state.identity.snapshot().hub_connected,
        "lan_advertise": hub.as_ref().and_then(|h| h.lan_advertise).unwrap_or(true),
        "offline_task_ttl_secs": hub
            .as_ref()
            .map(|h| h.effective_offline_task_ttl_secs())
            .unwrap_or(DEFAULT_OFFLINE_TASK_TTL_SECS),
        "pki_fetched_at": pki.fetched_at,
        "pki_agents_count": pki.agents.len(),
        "pki_active_count": active_count,
    })
}

pub(super) async fn get_identity_route(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
    let identity = state
        .identity
        .resolve_identity(Some(&cfg))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(build_identity_payload(&state, &identity).await))
}

#[derive(Debug, Deserialize, Default)]
struct IdentityInitBody {
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    force: bool,
}

pub(super) async fn init_identity_route(
    State(state): State<Arc<DaemonState>>,
    body: Bytes,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let parsed: IdentityInitBody = if body.is_empty() {
        IdentityInitBody::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    let identity = state
        .identity
        .rotate_identity(parsed.agent_id.as_deref(), parsed.force)
        .await
        .map_err(|e| {
            let status = if e.contains("already exists") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(status, e)
        })?;

    Ok(Json(build_identity_payload(&state, &identity).await))
}
