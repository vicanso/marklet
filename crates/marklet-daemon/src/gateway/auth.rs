use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{load_gateway_runtime, GatewayConfigFile};
use marklet_core::config::identity::{is_eddsa_jwt_token, verify_live_eddsa_jwt};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use serde_json::json;

use crate::file_watch_matcher::constant_time_eq;
use crate::DaemonState;

pub const MAX_DIRECT_GATEWAY_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Authenticated external caller context attached by `require_gateway_auth`.
#[derive(Debug, Clone)]
pub struct GatewayAuthContext {
    pub actor: Actor,
    pub config: GatewayConfigFile,
}

pub(crate) fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("bearer ") {
        let token = raw[7..].trim();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

/// Verifies a presented bearer token against `<marklet_home>/config/gateway.yaml`
/// using `SecretResolver` and constant-time comparison, strictly rejecting `local` / `user:local`.
pub(crate) fn authenticate_gateway_bearer(
    state: &DaemonState,
    presented: &str,
) -> Option<(GatewayConfigFile, Actor)> {
    if presented.trim().is_empty() {
        return None;
    }
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, tokens) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

    let mut matched_idx: Option<usize> = None;
    for (idx, entry) in tokens.iter().enumerate() {
        if entry.actor.is_local() || entry.actor.id.eq_ignore_ascii_case("local") {
            continue;
        }
        if constant_time_eq(presented.as_bytes(), entry.secret.as_bytes()) && matched_idx.is_none()
        {
            matched_idx = Some(idx);
        }
    }

    let idx = matched_idx?;
    let actor = tokens.into_iter().nth(idx)?.actor;
    if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
        return None;
    }
    Some((cfg, actor))
}

fn unauthorized_response(message: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        crate::Json(json!({ "error": message })),
    )
        .into_response()
}

/// Axum middleware enforcing dual-mode bearer authentication (`EdDSA` JWT or static Bearer fallback)
/// for all external gateway routes.
pub(super) async fn require_gateway_auth(
    State(state): State<Arc<DaemonState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(presented) = extract_bearer_token(req.headers()) else {
        return unauthorized_response("unauthorized: missing bearer token");
    };
    let presented = presented.to_string();

    if is_eddsa_jwt_token(&presented) {
        let (parts, body) = req.into_parts();
        let bytes = match axum::body::to_bytes(body, MAX_DIRECT_GATEWAY_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    crate::Json(json!({
                        "error": "payload_too_large: request body exceeds 16 MiB limit"
                    })),
                )
                    .into_response();
            }
        };

        let resolver = SecretResolver::new(state.marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

        let expected_aud = match state.effective_agent_id(&cfg).await {
            Ok(id) => id,
            Err(err) => {
                return unauthorized_response(&format!(
                    "unauthorized: local node identity unavailable ({err})"
                ));
            }
        };
        let pki = state.refresh_pki_from_hub_on_miss(&cfg, &presented).await;
        let now_secs = Utc::now().timestamp();
        let claims = match verify_live_eddsa_jwt(
            &presented,
            &pki,
            &state.jti_replay_cache,
            &expected_aud,
            &bytes,
            now_secs,
        ) {
            Ok(c) => c,
            Err(err) => {
                return unauthorized_response(&err);
            }
        };

        if claims.iss.eq_ignore_ascii_case("local") || claims.iss.eq_ignore_ascii_case("user:local") {
            return unauthorized_response("unauthorized: forbidden `local` issuer");
        }

        let actor = Actor {
            kind: ActorKind::System,
            id: claims.iss,
            display_name: None,
            groups: Vec::new(),
        };
        let mut rebuilt = Request::from_parts(parts, Body::from(bytes));
        rebuilt
            .extensions_mut()
            .insert(GatewayAuthContext { actor, config: cfg });
        return next.run(rebuilt).await;
    }

    let Some((config, actor)) = authenticate_gateway_bearer(&state, &presented) else {
        return unauthorized_response("unauthorized: invalid bearer token");
    };
    req.extensions_mut()
        .insert(GatewayAuthContext { actor, config });
    next.run(req).await
}
