pub mod a2a;
pub mod auth;
pub mod core;
pub mod mcp;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::Router;
use marklet_core::config::actors::Actor;
use marklet_core::config::gateway::GatewayConfigFile;
use marklet_core::config::identity::VerifiedExternalActor;
use tokio::task::JoinHandle;
use tower::ServiceExt;
use tower_http::cors::CorsLayer;

use crate::DaemonState;

fn gateway_routes() -> Router<Arc<DaemonState>> {
    Router::new()
        .route("/.well-known/agent-card.json", get(a2a::handle_agent_card_unscoped))
        .route("/.well-known/agent.json", get(a2a::handle_agent_card_unscoped))
        .route(
            "/workspaces/{id}/.well-known/agent-card.json",
            get(a2a::handle_agent_card_scoped),
        )
        .route(
            "/workspaces/{id}/.well-known/agent.json",
            get(a2a::handle_agent_card_scoped),
        )
        .route(
            "/mcp",
            post(mcp::handle_mcp_unscoped)
                .get(mcp::handle_mcp_method_not_allowed)
                .delete(mcp::handle_mcp_method_not_allowed),
        )
        .route(
            "/workspaces/{id}/mcp",
            post(mcp::handle_mcp_scoped)
                .get(mcp::handle_mcp_method_not_allowed)
                .delete(mcp::handle_mcp_method_not_allowed),
        )
        .route("/a2a", post(a2a::handle_a2a_unscoped))
        .route("/workspaces/{id}/a2a", post(a2a::handle_a2a_scoped))
}

/// Builds the isolated external gateway Axum router (MCP + A2A only, zero `/api/v1/*` routes).
pub fn router(state: Arc<DaemonState>) -> Router {
    gateway_routes()
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::require_gateway_auth,
        ))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// In-process gateway router for trusted outbound Relay-authenticated callers (never bound to a socket).
pub(crate) fn router_for_relay_actor(
    state: Arc<DaemonState>,
    actor: Actor,
    config: GatewayConfigFile,
) -> Router {
    let verified = VerifiedExternalActor::from_relay_preverified(actor);
    gateway_routes()
        .route_layer(axum::middleware::from_fn(
            move |mut req: Request<Body>, next: Next| {
                let verified = verified.clone();
                let config = config.clone();
                async move {
                    let Ok(actor) = verified else {
                        return (
                            StatusCode::UNAUTHORIZED,
                            crate::Json(serde_json::json!({
                                "error": "unauthorized: external gateway forbids `local` actors"
                            })),
                        )
                            .into_response();
                    };
                    req.extensions_mut()
                        .insert(auth::GatewayAuthContext { actor, config });
                    next.run(req).await
                }
            },
        ))
        .with_state(state)
}

/// Binds and spawns the isolated external gateway HTTP/SSE listener.
pub async fn start_gateway_server(
    state: Arc<DaemonState>,
    host: &str,
    port: u16,
) -> Result<(SocketAddr, JoinHandle<()>), String> {
    let _ = state.identity.resolve_identity(None).await?;
    let bind_addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .map_err(|e| format!("failed to bind gateway listener `{bind_addr}`: {e}"))?;
    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let url = format!("http://{bound_addr}");
    {
        let mut guard = state.gateway_listen_url.write().await;
        *guard = Some(url);
    }

    let app = router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((bound_addr, handle))
}

impl DaemonState {
    /// Dispatches an in-process HTTP request against the external gateway router (zero TCP overhead).
    pub async fn gateway_in_process_request(
        self: &Arc<Self>,
        method_str: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        let method = Method::from_bytes(method_str.as_bytes()).map_err(|e| e.to_string())?;
        let app = {
            let mut guard = self
                .gateway_in_process_router
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard
                .get_or_insert_with(|| router(self.clone()))
                .clone()
        };
        let mut req_builder = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            req_builder = req_builder.header(*k, *v);
        }
        let has_content_type = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        let req_body = if let Some(b) = body {
            if !has_content_type {
                req_builder = req_builder.header("content-type", "application/json");
            }
            Body::from(b)
        } else {
            Body::empty()
        };
        let req = req_builder.body(req_body).map_err(|e| e.to_string())?;
        let Ok(resp) = app.oneshot(req).await;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        Ok((status, text))
    }
}
