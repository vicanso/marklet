use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use marklet_core::config::actors::{check_actor_allowed, Actor};
use marklet_core::config::gateway::{
    gateway_token_sha256_hex, DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS, DEFAULT_RELAY_PORT,
    DEFAULT_RELAY_TASK_TTL_MS,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::cors::CorsLayer;

use crate::file_watch_matcher::constant_time_eq;
use crate::gateway::a2a::{extract_context_id, extract_skill_name};

use super::protocol::{
    RelayCatalogWorkflow, RelayDisconnectRequest, RelayForwardRequest, RelayForwardResponse,
    RelayForwardStreamChunk, RelayForwardStreamHead, RelayHeartbeatRequest,
    RelayInboxPullRequest, RelayInboxPullResponse, RelayInboxSyncRequest, RelayPulledTask,
    RelayRegisterRequest, RelayRegisterResponse, RelaySanitizedCatalog, RelayTunnelEvent,
};

#[derive(Debug, Clone)]
pub struct RelayCallerToken {
    pub actor: Actor,
    pub token_sha256: String,
}

impl RelayCallerToken {
    pub fn from_secret(actor: Actor, secret: &str) -> Result<Self, String> {
        if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
            return Err("relay caller token strictly rejects `local` / `user:local` actors".to_string());
        }
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return Err("relay caller token secret cannot be empty".to_string());
        }
        Ok(Self {
            actor,
            token_sha256: gateway_token_sha256_hex(trimmed),
        })
    }
}

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub host: String,
    pub port: u16,
    pub daemon_tokens: Vec<String>,
    pub caller_tokens: Vec<RelayCallerToken>,
    pub task_ttl_ms: u64,
    pub heartbeat_timeout_ms: u64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub agent_description: Option<String>,
    pub public_url: Option<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_RELAY_PORT,
            daemon_tokens: Vec::new(),
            caller_tokens: Vec::new(),
            task_ttl_ms: DEFAULT_RELAY_TASK_TTL_MS,
            heartbeat_timeout_ms: DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS,
            agent_name: None,
            agent_version: None,
            agent_description: None,
            public_url: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayInboxStatus {
    Queued,
    Working,
    Completed,
    Failed,
    Rejected,
    Canceled,
    Expired,
}

impl RelayInboxStatus {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            RelayInboxStatus::Completed
                | RelayInboxStatus::Failed
                | RelayInboxStatus::Rejected
                | RelayInboxStatus::Canceled
                | RelayInboxStatus::Expired
        )
    }

    fn from_a2a_state(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "submitted" => RelayInboxStatus::Queued,
            "working" => RelayInboxStatus::Working,
            "completed" => RelayInboxStatus::Completed,
            "rejected" => RelayInboxStatus::Rejected,
            "canceled" | "cancelled" => RelayInboxStatus::Canceled,
            "expired" => RelayInboxStatus::Expired,
            _ => RelayInboxStatus::Failed,
        }
    }
}

#[derive(Debug, Clone)]
struct RelayInboxTask {
    task_id: String,
    workspace_id: Option<String>,
    skill_id: Option<String>,
    context_id: String,
    actor: Actor,
    params: Value,
    status: RelayInboxStatus,
    local_trace_id: Option<String>,
    task_json: Value,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    cancel_requested: bool,
}

struct ConnectedPeer {
    peer_id: String,
    session_id: String,
    last_heartbeat: Instant,
    tunnel_tx: Option<mpsc::Sender<RelayTunnelEvent>>,
}

enum ForwardDelivery {
    Unary(RelayForwardResponse),
    Stream {
        head: RelayForwardStreamHead,
        chunks: mpsc::Receiver<RelayForwardStreamChunk>,
    },
    Offline(String),
}

struct PendingForward {
    session_id: String,
    head_tx: Option<oneshot::Sender<ForwardDelivery>>,
    chunk_tx: Option<mpsc::Sender<RelayForwardStreamChunk>>,
}

/// Pure store-and-forward Relay state (never stores workspace secrets, models, or connections,
/// and never executes Workflows).
pub struct RelayState {
    pub config: RelayConfig,
    pub listen_url: RwLock<Option<String>>,
    peers: RwLock<HashMap<String, ConnectedPeer>>,
    latest_catalog: RwLock<Option<RelaySanitizedCatalog>>,
    pending_forwards: RwLock<HashMap<String, PendingForward>>,
    inbox: RwLock<HashMap<String, RelayInboxTask>>,
    reaper_stop: Mutex<Option<oneshot::Sender<()>>>,
}

impl RelayState {
    pub fn new(config: RelayConfig) -> Arc<Self> {
        let state = Arc::new(Self {
            config,
            listen_url: RwLock::new(None),
            peers: RwLock::new(HashMap::new()),
            latest_catalog: RwLock::new(None),
            pending_forwards: RwLock::new(HashMap::new()),
            inbox: RwLock::new(HashMap::new()),
            reaper_stop: Mutex::new(None),
        });
        state.spawn_reaper();
        state
    }

    fn spawn_reaper(self: &Arc<Self>) {
        let (tx, mut rx) = oneshot::channel::<()>();
        if let Ok(mut guard) = self.reaper_stop.try_lock() {
            *guard = Some(tx);
        }
        let weak = Arc::downgrade(self);
        let interval_ms = (self.config.task_ttl_ms / 4)
            .min(self.config.heartbeat_timeout_ms / 2)
            .clamp(25, 1_000);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(interval_ms));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    _ = tick.tick() => {
                        let Some(st) = weak.upgrade() else { break };
                        st.reap_expired_tasks_and_stale_peers().await;
                    }
                }
            }
        });
    }

    pub async fn shutdown(&self) {
        if let Some(tx) = self.reaper_stop.lock().await.take() {
            let _ = tx.send(());
        }
        let mut peers = self.peers.write().await;
        for peer in peers.values_mut() {
            peer.tunnel_tx = None;
        }
        let mut pending = self.pending_forwards.write().await;
        for (_, mut pf) in pending.drain() {
            if let Some(tx) = pf.head_tx.take() {
                let _ = tx.send(ForwardDelivery::Offline("relay shutting down".to_string()));
            }
        }
    }

    pub async fn reap_expired_tasks_and_stale_peers(&self) {
        self.purge_expired_inbox_tasks().await;

        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let mut stale_sessions = Vec::new();
        {
            let mut peers = self.peers.write().await;
            for peer in peers.values_mut() {
                if peer.tunnel_tx.is_some() && peer.last_heartbeat.elapsed() > hb_timeout {
                    peer.tunnel_tx = None;
                    stale_sessions.push(peer.session_id.clone());
                }
            }
        }
        for sid in stale_sessions {
            self.fail_pending_for_session(&sid, "peer heartbeat timed out")
                .await;
        }
    }

    async fn purge_expired_inbox_tasks(&self) {
        let now = Utc::now();
        let mut inbox = self.inbox.write().await;
        for task in inbox.values_mut() {
            if task.status == RelayInboxStatus::Queued && now >= task.expires_at {
                task.status = RelayInboxStatus::Expired;
                task.task_json["status"] = json!({
                    "state": "failed",
                    "message": {
                        "role": "agent",
                        "parts": [{ "kind": "text", "text": "inbox_expired: task expired in relay inbox after TTL" }]
                    },
                    "timestamp": now.to_rfc3339()
                });
            }
        }
    }

    async fn fail_pending_for_session(&self, session_id: &str, reason: &str) {
        let mut pending = self.pending_forwards.write().await;
        let keys: Vec<String> = pending
            .iter()
            .filter(|(_, p)| p.session_id == session_id)
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            if let Some(mut pf) = pending.remove(&key) {
                if let Some(tx) = pf.head_tx.take() {
                    let _ = tx.send(ForwardDelivery::Offline(reason.to_string()));
                }
            }
        }
    }

    pub async fn is_peer_online(&self) -> bool {
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let peers = self.peers.read().await;
        peers
            .values()
            .any(|p| p.tunnel_tx.is_some() && p.last_heartbeat.elapsed() <= hb_timeout)
    }

    async fn active_peer(&self) -> Option<(String, String, mpsc::Sender<RelayTunnelEvent>)> {
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let peers = self.peers.read().await;
        peers.values().find_map(|p| {
            if p.last_heartbeat.elapsed() <= hb_timeout {
                p.tunnel_tx
                    .as_ref()
                    .map(|tx| (p.peer_id.clone(), p.session_id.clone(), tx.clone()))
            } else {
                None
            }
        })
    }

    fn authenticate_daemon(&self, headers: &HeaderMap) -> bool {
        let Some(presented) = extract_bearer(headers) else {
            return false;
        };
        if self.config.daemon_tokens.is_empty() {
            return false;
        }
        let mut matched = false;
        for expected in &self.config.daemon_tokens {
            if !expected.is_empty() && constant_time_eq(presented.as_bytes(), expected.as_bytes())
            {
                matched = true;
            }
        }
        matched
    }

    async fn authenticate_caller(&self, headers: &HeaderMap) -> Option<(Actor, bool)> {
        let presented = extract_bearer(headers)?;
        let presented_sha = gateway_token_sha256_hex(presented);

        let mut matched_relay: Option<usize> = None;
        for (idx, tok) in self.config.caller_tokens.iter().enumerate() {
            if tok.actor.is_local() || tok.actor.id.eq_ignore_ascii_case("local") {
                continue;
            }
            if constant_time_eq(presented_sha.as_bytes(), tok.token_sha256.as_bytes())
                && matched_relay.is_none()
            {
                matched_relay = Some(idx);
            }
        }
        if let Some(idx) = matched_relay {
            let actor = self.config.caller_tokens[idx].actor.clone();
            if !actor.is_local() && !actor.id.eq_ignore_ascii_case("local") {
                return Some((actor, true));
            }
        }

        let cat_guard = self.latest_catalog.read().await;
        if let Some(cat) = cat_guard.as_ref() {
            let mut matched_cat: Option<usize> = None;
            for (idx, v) in cat.token_verifiers.iter().enumerate() {
                if v.actor.is_local() || v.actor.id.eq_ignore_ascii_case("local") {
                    continue;
                }
                if constant_time_eq(presented_sha.as_bytes(), v.token_sha256.as_bytes())
                    && matched_cat.is_none()
                {
                    matched_cat = Some(idx);
                }
            }
            if let Some(idx) = matched_cat {
                let actor = cat.token_verifiers[idx].actor.clone();
                if !actor.is_local() && !actor.id.eq_ignore_ascii_case("local") {
                    return Some((actor, false));
                }
            }
        }

        None
    }
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("bearer ") {
        let tok = raw[7..].trim();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

fn unauthorized_response(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        crate::Json(json!({ "error": msg })),
    )
        .into_response()
}

fn peer_offline_response(id: Option<Value>, reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": -32000,
                "message": format!("peer_offline: {reason}"),
                "data": {
                    "code": "peer_offline",
                    "http_status": 503
                }
            }
        })),
    )
        .into_response()
}

fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    (
        StatusCode::OK,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": result
        })),
    )
        .into_response()
}

fn jsonrpc_err(id: Option<Value>, code: i64, message: &str, data: Option<Value>) -> Response {
    let mut err_obj = json!({
        "code": code,
        "message": message
    });
    if let Some(d) = data {
        err_obj["data"] = d;
    }
    (
        StatusCode::OK,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": err_obj
        })),
    )
        .into_response()
}

/// Builds the Axum router for the standalone store-and-forward `Relay` service.
/// Mounts zero `/api/v1/*` management routes and never touches workspace secrets or execution.
pub fn relay_router(state: Arc<RelayState>) -> Router {
    Router::new()
        .route("/_relay/v1/health", get(handle_relay_health))
        .route("/_relay/v1/register", post(handle_peer_register))
        .route("/_relay/v1/tunnel", get(handle_peer_tunnel))
        .route("/_relay/v1/heartbeat", post(handle_peer_heartbeat))
        .route("/_relay/v1/disconnect", post(handle_peer_disconnect))
        .route("/_relay/v1/tunnel/respond", post(handle_tunnel_respond))
        .route("/_relay/v1/tunnel/respond_head", post(handle_tunnel_respond_head))
        .route("/_relay/v1/tunnel/respond_chunk", post(handle_tunnel_respond_chunk))
        .route("/_relay/v1/inbox/pull", post(handle_inbox_pull))
        .route("/_relay/v1/inbox/sync", post(handle_inbox_sync))
        .route("/.well-known/agent.json", get(handle_caller_agent_card_unscoped))
        .route(
            "/workspaces/{id}/.well-known/agent.json",
            get(handle_caller_agent_card_scoped),
        )
        .route(
            "/mcp",
            post(handle_caller_mcp_unscoped)
                .get(handle_method_not_allowed)
                .delete(handle_method_not_allowed),
        )
        .route(
            "/workspaces/{id}/mcp",
            post(handle_caller_mcp_scoped)
                .get(handle_method_not_allowed)
                .delete(handle_method_not_allowed),
        )
        .route("/a2a", post(handle_caller_a2a_unscoped))
        .route("/workspaces/{id}/a2a", post(handle_caller_a2a_scoped))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Binds and spawns the standalone `Relay` HTTP/SSE server.
pub async fn start_relay_server(
    config: RelayConfig,
) -> Result<(SocketAddr, Arc<RelayState>, JoinHandle<()>), String> {
    let bind_addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .map_err(|e| format!("failed to bind relay listener `{bind_addr}`: {e}"))?;
    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let state = RelayState::new(config);
    {
        let mut guard = state.listen_url.write().await;
        *guard = Some(format!("http://{bound_addr}"));
    }
    let app = relay_router(state.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((bound_addr, state, handle))
}

async fn handle_method_not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

async fn handle_relay_health(State(state): State<Arc<RelayState>>) -> Response {
    state.reap_expired_tasks_and_stale_peers().await;
    let online = state.is_peer_online().await;
    let inbox_queued = {
        let inbox = state.inbox.read().await;
        inbox
            .values()
            .filter(|t| t.status == RelayInboxStatus::Queued)
            .count()
    };
    crate::Json(json!({
        "status": "ok",
        "peer_online": online,
        "inbox_queued": inbox_queued
    }))
    .into_response()
}

async fn handle_peer_register(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(mut body): crate::Json<RelayRegisterRequest>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let peer_id = if body.peer_id.trim().is_empty() {
        "default".to_string()
    } else {
        body.peer_id.trim().to_string()
    };
    body.catalog
        .token_verifiers
        .retain(|v| !v.actor.is_local() && !v.actor.id.eq_ignore_ascii_case("local"));

    let session_id = format!("rlysess_{}", uuid::Uuid::new_v4().simple());
    let old_session = {
        let mut peers = state.peers.write().await;
        let prev = peers.get(&peer_id).map(|p| p.session_id.clone());
        peers.insert(
            peer_id.clone(),
            ConnectedPeer {
                peer_id,
                session_id: session_id.clone(),
                last_heartbeat: Instant::now(),
                tunnel_tx: None,
            },
        );
        prev
    };
    if let Some(prev_sid) = old_session {
        state
            .fail_pending_for_session(&prev_sid, "daemon replaced tunnel session")
            .await;
    }

    {
        let mut cat_guard = state.latest_catalog.write().await;
        *cat_guard = Some(body.catalog);
    }

    state.purge_expired_inbox_tasks().await;
    let inbox_pending = {
        let inbox = state.inbox.read().await;
        inbox
            .values()
            .filter(|t| t.status == RelayInboxStatus::Queued)
            .count()
    };

    crate::Json(RelayRegisterResponse {
        session_id,
        inbox_pending,
    })
    .into_response()
}

#[derive(Deserialize)]
struct TunnelQuery {
    peer_id: Option<String>,
    session_id: String,
}

struct TunnelDropGuard {
    state: Arc<RelayState>,
    peer_id: String,
    session_id: String,
}

impl Drop for TunnelDropGuard {
    fn drop(&mut self) {
        let state = self.state.clone();
        let peer_id = self.peer_id.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move {
            let mut cleared = false;
            {
                let mut peers = state.peers.write().await;
                if let Some(peer) = peers.get_mut(&peer_id) {
                    if peer.session_id == session_id {
                        peer.tunnel_tx = None;
                        cleared = true;
                    }
                }
            }
            if cleared {
                state
                    .fail_pending_for_session(&session_id, "daemon tunnel disconnected")
                    .await;
            }
        });
    }
}

async fn handle_peer_tunnel(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    Query(q): Query<TunnelQuery>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let peer_id = q
        .peer_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();

    let (tx, mut rx) = mpsc::channel::<RelayTunnelEvent>(64);
    {
        let mut peers = state.peers.write().await;
        let Some(peer) = peers.get_mut(&peer_id) else {
            return (
                StatusCode::CONFLICT,
                crate::Json(json!({ "error": "peer not registered" })),
            )
                .into_response();
        };
        if peer.session_id != q.session_id {
            return (
                StatusCode::CONFLICT,
                crate::Json(json!({ "error": "stale session_id" })),
            )
                .into_response();
        }
        peer.last_heartbeat = Instant::now();
        peer.tunnel_tx = Some(tx);
    }

    state.purge_expired_inbox_tasks().await;
    let initial_pending = {
        let inbox = state.inbox.read().await;
        inbox
            .values()
            .filter(|t| t.status == RelayInboxStatus::Queued)
            .count()
    };

    let (out_tx, out_rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let state_c = state.clone();
    let sid_c = q.session_id.clone();
    tokio::spawn(async move {
        let _drop_guard = TunnelDropGuard {
            state: state_c,
            peer_id,
            session_id: sid_c,
        };
        if initial_pending > 0 {
            let payload =
                serde_json::to_string(&RelayTunnelEvent::InboxAvailable { pending: initial_pending })
                    .unwrap_or_default();
            if out_tx.send(Ok(Event::default().data(payload))).await.is_err() {
                return;
            }
        }
        let mut keepalive = tokio::time::interval(Duration::from_secs(15));
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.tick().await;
        loop {
            tokio::select! {
                _ = out_tx.closed() => break,
                _ = keepalive.tick() => {
                    let payload = serde_json::to_string(&RelayTunnelEvent::Ping).unwrap_or_default();
                    if out_tx.send(Ok(Event::default().data(payload))).await.is_err() {
                        break;
                    }
                }
                evt_opt = rx.recv() => {
                    let Some(evt) = evt_opt else { break };
                    let payload = serde_json::to_string(&evt).unwrap_or_default();
                    if out_tx.send(Ok(Event::default().data(payload))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    Sse::new(ReceiverStream::new(out_rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn handle_peer_heartbeat(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(mut body): crate::Json<RelayHeartbeatRequest>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let peer_id = if body.peer_id.trim().is_empty() {
        "default".to_string()
    } else {
        body.peer_id.trim().to_string()
    };
    {
        let mut peers = state.peers.write().await;
        let Some(peer) = peers.get_mut(&peer_id) else {
            return (
                StatusCode::CONFLICT,
                crate::Json(json!({ "error": "peer not registered" })),
            )
                .into_response();
        };
        if peer.session_id != body.session_id {
            return (
                StatusCode::CONFLICT,
                crate::Json(json!({ "error": "stale session_id" })),
            )
                .into_response();
        }
        peer.last_heartbeat = Instant::now();
    }
    if let Some(mut cat) = body.catalog.take() {
        cat.token_verifiers
            .retain(|v| !v.actor.is_local() && !v.actor.id.eq_ignore_ascii_case("local"));
        let mut cat_guard = state.latest_catalog.write().await;
        *cat_guard = Some(cat);
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn handle_peer_disconnect(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayDisconnectRequest>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let peer_id = if body.peer_id.trim().is_empty() {
        "default".to_string()
    } else {
        body.peer_id.trim().to_string()
    };
    let mut cleared = false;
    {
        let mut peers = state.peers.write().await;
        if let Some(peer) = peers.get_mut(&peer_id) {
            if peer.session_id == body.session_id {
                peer.tunnel_tx = None;
                cleared = true;
            }
        }
    }
    if cleared {
        state
            .fail_pending_for_session(&body.session_id, "daemon disconnected")
            .await;
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn handle_tunnel_respond(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayForwardResponse>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let pf_opt = {
        let mut pending = state.pending_forwards.write().await;
        pending.remove(&body.request_id)
    };
    if let Some(mut pf) = pf_opt {
        if let Some(tx) = pf.head_tx.take() {
            let _ = tx.send(ForwardDelivery::Unary(body));
        }
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn handle_tunnel_respond_head(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayForwardStreamHead>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let (chunk_tx, chunk_rx) = mpsc::channel::<RelayForwardStreamChunk>(32);
    let head_tx_opt = {
        let mut pending = state.pending_forwards.write().await;
        if let Some(pf) = pending.get_mut(&body.request_id) {
            pf.chunk_tx = Some(chunk_tx);
            pf.head_tx.take()
        } else {
            None
        }
    };
    if let Some(head_tx) = head_tx_opt {
        let _ = head_tx.send(ForwardDelivery::Stream {
            head: body,
            chunks: chunk_rx,
        });
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn handle_tunnel_respond_chunk(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayForwardStreamChunk>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let chunk_tx_opt = {
        let mut pending = state.pending_forwards.write().await;
        if body.done {
            pending
                .remove(&body.request_id)
                .and_then(|pf| pf.chunk_tx)
        } else {
            pending
                .get(&body.request_id)
                .and_then(|pf| pf.chunk_tx.clone())
        }
    };
    if let Some(tx) = chunk_tx_opt {
        let _ = tx.send(body).await;
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn handle_inbox_pull(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayInboxPullRequest>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    {
        let peers = state.peers.read().await;
        let peer_id = if body.peer_id.trim().is_empty() {
            "default"
        } else {
            body.peer_id.trim()
        };
        let valid_sess = peers
            .get(peer_id)
            .is_some_and(|p| p.session_id == body.session_id);
        if !valid_sess {
            return (
                StatusCode::CONFLICT,
                crate::Json(json!({ "error": "stale or unknown peer session" })),
            )
                .into_response();
        }
    }

    state.purge_expired_inbox_tasks().await;
    let limit = body.limit.clamp(1, 64);
    let now_iso = Utc::now().to_rfc3339();
    let mut pulled = Vec::new();
    {
        let mut inbox = state.inbox.write().await;
        let mut queued_ids: Vec<(DateTime<Utc>, String)> = inbox
            .values()
            .filter(|t| t.status == RelayInboxStatus::Queued)
            .map(|t| (t.created_at, t.task_id.clone()))
            .collect();
        queued_ids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, tid) in queued_ids.into_iter().take(limit) {
            if let Some(task) = inbox.get_mut(&tid) {
                task.status = RelayInboxStatus::Working;
                task.task_json["status"] = json!({
                    "state": "working",
                    "timestamp": now_iso
                });
                pulled.push(RelayPulledTask {
                    task_id: task.task_id.clone(),
                    workspace_id: task.workspace_id.clone(),
                    skill_id: task.skill_id.clone(),
                    context_id: task.context_id.clone(),
                    actor: task.actor.clone(),
                    params: task.params.clone(),
                    created_at: task.created_at.to_rfc3339(),
                    expires_at: task.expires_at.to_rfc3339(),
                });
            }
        }
    }

    crate::Json(RelayInboxPullResponse { tasks: pulled }).into_response()
}

async fn handle_inbox_sync(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<RelayInboxSyncRequest>,
) -> Response {
    if !state.authenticate_daemon(&headers) {
        return unauthorized_response("unauthorized: invalid daemon token");
    }
    let retention_floor = Utc::now()
        + ChronoDuration::milliseconds(state.config.task_ttl_ms.max(60_000) as i64);
    let mut inbox = state.inbox.write().await;
    let Some(task) = inbox.get_mut(&body.task_id) else {
        return (
            StatusCode::NOT_FOUND,
            crate::Json(json!({ "error": "inbox task not found" })),
        )
            .into_response();
    };
    if task.status == RelayInboxStatus::Expired {
        return (
            StatusCode::GONE,
            crate::Json(json!({ "error": "inbox task already expired" })),
        )
            .into_response();
    }

    let next_status = RelayInboxStatus::from_a2a_state(&body.state);
    if !task.status.is_terminal() {
        task.status = next_status;
        if let Some(ref tid) = body.local_trace_id {
            task.local_trace_id = Some(tid.clone());
        }
        let mut updated_json = body.task_json;
        if let Some(obj) = updated_json.as_object_mut() {
            obj.insert("id".to_string(), Value::String(task.task_id.clone()));
            obj.insert(
                "contextId".to_string(),
                Value::String(task.context_id.clone()),
            );
            obj.insert(
                "sessionId".to_string(),
                Value::String(task.context_id.clone()),
            );
            if let Some(ref ltid) = task.local_trace_id {
                let meta = obj
                    .entry("metadata".to_string())
                    .or_insert_with(|| json!({}));
                if let Some(m) = meta.as_object_mut() {
                    m.insert("localTraceId".to_string(), Value::String(ltid.clone()));
                }
            }
        }
        task.task_json = updated_json;
        if body.terminal || task.status.is_terminal() {
            task.expires_at = task.expires_at.max(retention_floor);
        }
    }
    crate::Json(json!({ "ok": true })).into_response()
}

async fn forward_to_online_peer(
    state: &RelayState,
    method: &str,
    path: &str,
    headers: &HeaderMap,
    body: Vec<u8>,
    verified_actor: Option<Actor>,
) -> Result<Response, String> {
    let (_peer_id, session_id, tunnel_tx) = state
        .active_peer()
        .await
        .ok_or_else(|| "no online daemon tunnel".to_string())?;

    let request_id = format!("fwd_{}", uuid::Uuid::new_v4().simple());
    let (head_tx, head_rx) = oneshot::channel::<ForwardDelivery>();
    {
        let mut pending = state.pending_forwards.write().await;
        pending.insert(
            request_id.clone(),
            PendingForward {
                session_id: session_id.clone(),
                head_tx: Some(head_tx),
                chunk_tx: None,
            },
        );
    }

    let hdr_pairs: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|val| (k.as_str().to_string(), val.to_string()))
        })
        .collect();

    let fwd_evt = RelayTunnelEvent::ForwardRequest(RelayForwardRequest {
        request_id: request_id.clone(),
        method: method.to_string(),
        path: path.to_string(),
        headers: hdr_pairs,
        body,
        verified_actor,
    });

    if tunnel_tx.send(fwd_evt).await.is_err() {
        state.pending_forwards.write().await.remove(&request_id);
        return Err("daemon tunnel closed".to_string());
    }

    let delivery = match tokio::time::timeout(Duration::from_secs(130), head_rx).await {
        Ok(Ok(d)) => d,
        Ok(Err(_)) => {
            state.pending_forwards.write().await.remove(&request_id);
            return Err("daemon tunnel interrupted".to_string());
        }
        Err(_) => {
            state.pending_forwards.write().await.remove(&request_id);
            return Err("forwarded request timed out".to_string());
        }
    };

    match delivery {
        ForwardDelivery::Offline(reason) => Err(reason),
        ForwardDelivery::Unary(resp) => {
            let status =
                StatusCode::from_u16(resp.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut builder = Response::builder().status(status);
            for (k, v) in resp.headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&v),
                ) {
                    if hn != header::CONTENT_LENGTH && hn != header::TRANSFER_ENCODING {
                        builder = builder.header(hn, hv);
                    }
                }
            }
            Ok(builder
                .body(Body::from(resp.body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
        }
        ForwardDelivery::Stream { head, mut chunks } => {
            let status = StatusCode::from_u16(head.status).unwrap_or(StatusCode::OK);
            let mut builder = Response::builder().status(status);
            for (k, v) in head.headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&v),
                ) {
                    if hn != header::CONTENT_LENGTH && hn != header::TRANSFER_ENCODING {
                        builder = builder.header(hn, hv);
                    }
                }
            }
            let (sse_tx, sse_rx) = mpsc::channel::<Result<Bytes, Infallible>>(32);
            tokio::spawn(async move {
                while let Some(chunk) = chunks.recv().await {
                    if !chunk.data.is_empty() {
                        let _ = sse_tx
                            .send(Ok(Bytes::from(chunk.data)))
                            .await;
                    }
                    if chunk.done {
                        break;
                    }
                }
            });
            Ok(builder
                .body(Body::from_stream(ReceiverStream::new(sse_rx)))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
        }
    }
}

fn catalog_actor_for_workspace(
    cat: &RelaySanitizedCatalog,
    workspace_id: &str,
    base_actor: &Actor,
) -> Actor {
    let mut actor = base_actor.clone();
    actor.groups = cat
        .actor_groups
        .get(workspace_id)
        .and_then(|m| m.get(&base_actor.qualified_id()))
        .cloned()
        .unwrap_or_default();
    actor
}

fn filter_catalog_workflows_for_caller<'a>(
    cat: &'a RelaySanitizedCatalog,
    workspace_id: Option<&str>,
    base_actor: &Actor,
) -> Result<Vec<&'a RelayCatalogWorkflow>, (StatusCode, String)> {
    if let Some(ws) = workspace_id {
        if !cat.workspace_ids.is_empty() && !cat.workspace_ids.iter().any(|w| w == ws) {
            return Err((
                StatusCode::NOT_FOUND,
                format!("workspace `{ws}` not found"),
            ));
        }
    } else if let Some(dw) = cat.default_workspace.as_deref() {
        let mut out = Vec::new();
        for wf in &cat.workflows {
            if wf.workspace_id != dw && wf.workspace_name != dw {
                continue;
            }
            let resolved = catalog_actor_for_workspace(cat, &wf.workspace_id, base_actor);
            if check_actor_allowed(&wf.allowed_actors, &resolved).is_ok() {
                out.push(wf);
            }
        }
        return Ok(out);
    }

    let mut out = Vec::new();
    for wf in &cat.workflows {
        if let Some(ws) = workspace_id {
            if wf.workspace_id != ws {
                continue;
            }
        }
        let resolved = catalog_actor_for_workspace(cat, &wf.workspace_id, base_actor);
        if check_actor_allowed(&wf.allowed_actors, &resolved).is_ok() {
            out.push(wf);
        }
    }
    Ok(out)
}

async fn handle_caller_agent_card_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
) -> Response {
    handle_caller_agent_card_inner(state, None, headers).await
}

async fn handle_caller_agent_card_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    handle_caller_agent_card_inner(state, Some(workspace_id), headers).await
}

async fn handle_caller_agent_card_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
) -> Response {
    let Some((actor, via_relay_token)) = state.authenticate_caller(&headers).await else {
        return unauthorized_response("unauthorized: missing or invalid bearer token");
    };
    let path = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/.well-known/agent.json"),
        None => "/.well-known/agent.json".to_string(),
    };
    if state.is_peer_online().await {
        let fwd_actor = if via_relay_token {
            Some(actor.clone())
        } else {
            None
        };
        if let Ok(resp) = forward_to_online_peer(
            &state,
            "GET",
            &path,
            &headers,
            Vec::new(),
            fwd_actor,
        )
        .await
        {
            return resp;
        }
    }

    let cat_guard = state.latest_catalog.read().await;
    let cat = cat_guard.as_ref().cloned().unwrap_or_default();
    let permitted = match filter_catalog_workflows_for_caller(&cat, workspace_id.as_deref(), &actor) {
        Ok(list) => list,
        Err((st, msg)) => return (st, crate::Json(json!({ "error": msg }))).into_response(),
    };

    let suffix = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };
    let url = if let Some(pub_url) = state.config.public_url.as_deref().filter(|s| !s.is_empty()) {
        format!("{}{}", pub_url.trim_end_matches('/'), suffix)
    } else if let Some(host) = headers.get("host").and_then(|v| v.to_str().ok()) {
        format!("http://{host}{suffix}")
    } else if let Some(base) = state.listen_url.read().await.as_deref() {
        format!("{}{}", base.trim_end_matches('/'), suffix)
    } else {
        suffix
    };

    let skills: Vec<Value> = permitted
        .into_iter()
        .map(|w| {
            let mut tags = vec!["published".to_string()];
            if w.can_pause_for_operator {
                tags.push("operator-gated".to_string());
            } else {
                tags.push("pause-free".to_string());
            }
            if w.has_conversation {
                tags.push("conversational".to_string());
            }
            json!({
                "id": w.exposed_name,
                "name": w.title.clone().unwrap_or_else(|| w.workflow_name.clone()),
                "description": w.description,
                "tags": tags,
                "inputModes": ["application/json", "text/plain"],
                "outputModes": ["application/json", "text/plain"],
                "inputSchema": w.input_schema,
                "outputSchema": w.output_schema
            })
        })
        .collect();

    crate::Json(json!({
        "name": state.config.agent_name.clone().or(cat.agent_name).unwrap_or_else(|| "Marklet Relay".to_string()),
        "description": state.config.agent_description.clone().or(cat.agent_description).unwrap_or_else(|| "Marklet Store-and-Forward Relay".to_string()),
        "url": url,
        "version": state.config.agent_version.clone().or(cat.agent_version).unwrap_or_else(|| marklet_core::engine_version().to_string()),
        "capabilities": {
            "streaming": true,
            "pushNotifications": false,
            "stateTransitionHistory": true
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "skills": skills
    }))
    .into_response()
}

async fn handle_caller_mcp_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_caller_mcp_inner(state, None, headers, body).await
}

async fn handle_caller_mcp_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_caller_mcp_inner(state, Some(workspace_id), headers, body).await
}

async fn handle_caller_mcp_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some((actor, via_relay_token)) = state.authenticate_caller(&headers).await else {
        return unauthorized_response("unauthorized: missing or invalid bearer token");
    };
    let path = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/mcp"),
        None => "/mcp".to_string(),
    };

    if state.is_peer_online().await {
        let fwd_actor = if via_relay_token {
            Some(actor.clone())
        } else {
            None
        };
        match forward_to_online_peer(
            &state,
            "POST",
            &path,
            &headers,
            body.to_vec(),
            fwd_actor,
        )
        .await
        {
            Ok(resp) => return resp,
            Err(reason) => {
                let id = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("id").cloned());
                return peer_offline_response(id, &reason);
            }
        }
    }

    let req_val = serde_json::from_slice::<Value>(&body).ok();
    let id = req_val.as_ref().and_then(|v| v.get("id").cloned());
    let method = req_val
        .as_ref()
        .and_then(|v| v.get("method"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    // Synchronous MCP calls fail fast immediately while daemon is offline; catalog-backed
    // discovery (`tools/list`) works when a sanitized catalog has already been pushed.
    if method == "tools/list" {
        let cat_guard = state.latest_catalog.read().await;
        if let Some(cat) = cat_guard.as_ref() {
            match filter_catalog_workflows_for_caller(cat, workspace_id.as_deref(), &actor) {
                Ok(list) => {
                    let tools: Vec<Value> = list
                        .into_iter()
                        .filter(|w| w.published_mcp_eligible)
                        .map(|w| {
                            json!({
                                "name": w.exposed_name,
                                "description": w.description,
                                "inputSchema": w.input_schema,
                                "outputSchema": w.output_schema
                            })
                        })
                        .collect();
                    return jsonrpc_ok(id, json!({ "tools": tools }));
                }
                Err((st, msg)) => {
                    return (st, crate::Json(json!({ "error": msg }))).into_response();
                }
            }
        }
    }

    peer_offline_response(
        id,
        "local workbench daemon is offline; synchronous MCP calls cannot be queued",
    )
}

async fn handle_caller_a2a_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_caller_a2a_inner(state, None, headers, body).await
}

async fn handle_caller_a2a_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_caller_a2a_inner(state, Some(workspace_id), headers, body).await
}

async fn handle_caller_a2a_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some((actor, via_relay_token)) = state.authenticate_caller(&headers).await else {
        return unauthorized_response("unauthorized: missing or invalid bearer token");
    };
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return jsonrpc_err(None, -32700, &format!("Parse error: {e}"), None),
    };
    let Some(obj) = req.as_object() else {
        return jsonrpc_err(None, -32600, "Invalid Request", None);
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
        return jsonrpc_err(id, -32600, "Invalid Request: missing `method`", None);
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    // Check Relay inbox first for tasks/get and tasks/cancel so offline-queued tasks remain
    // inspectable and cancelable whether the daemon is currently online or offline.
    if matches!(method, "tasks/get" | "tasks/cancel") {
        state.purge_expired_inbox_tasks().await;
        if let Some(tid) = [
            params.get("id"),
            params.get("taskId"),
            params.get("task_id"),
        ]
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        {
            if let Some(resp) =
                try_handle_inbox_task_op(&state, workspace_id.as_deref(), &actor, method, id.clone(), tid)
                    .await
            {
                return resp;
            }
        }
    }

    let path = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };

    if state.is_peer_online().await {
        let fwd_actor = if via_relay_token {
            Some(actor.clone())
        } else {
            None
        };
        if let Ok(resp) = forward_to_online_peer(
            &state,
            "POST",
            &path,
            &headers,
            body.to_vec(),
            fwd_actor,
        )
        .await
        {
            return resp;
        }
    }

    // Peer is OFFLINE
    match method {
        "message/send" | "tasks/send" => {
            handle_offline_a2a_enqueue(&state, workspace_id.as_deref(), &actor, id, params).await
        }
        "tasks/get" => jsonrpc_err(
            id,
            -32001,
            "task_not_found: task not found",
            Some(json!({ "http_status": 404 })),
        ),
        "message/stream" | "tasks/sendSubscribe" | "tasks/cancel" => {
            peer_offline_response(id, "local workbench daemon is offline")
        }
        other => jsonrpc_err(id, -32601, &format!("Method not found: {other}"), None),
    }
}

async fn try_handle_inbox_task_op(
    state: &RelayState,
    workspace_id: Option<&str>,
    actor: &Actor,
    method: &str,
    id: Option<Value>,
    task_id: &str,
) -> Option<Response> {
    let mut cancel_notify: Option<(mpsc::Sender<RelayTunnelEvent>, Option<String>)> = None;
    let resp = {
        let mut inbox = state.inbox.write().await;
        let task = inbox.get_mut(task_id)?;

        if let Some(ws) = workspace_id {
            if task.workspace_id.as_deref() != Some(ws) {
                return Some(jsonrpc_err(
                    id,
                    -32001,
                    &format!("task_not_found: task `{task_id}` not found in workspace `{ws}`"),
                    Some(json!({ "http_status": 404 })),
                ));
            }
        }
        if task.actor.kind != actor.kind || task.actor.id != actor.id {
            return Some(jsonrpc_err(
                id,
                -32003,
                &format!(
                    "forbidden: actor `{}` does not own task `{task_id}`",
                    actor.qualified_id()
                ),
                Some(json!({ "http_status": 403 })),
            ));
        }

        if task.status == RelayInboxStatus::Expired {
            return Some(jsonrpc_err(
                id,
                -32001,
                &format!("task_not_found: task `{task_id}` expired in relay inbox after TTL"),
                Some(json!({ "code": "inbox_expired", "expired": true, "http_status": 404 })),
            ));
        }

        if method == "tasks/get" {
            return Some(jsonrpc_ok(id, task.task_json.clone()));
        }

        // tasks/cancel
        if task.status.is_terminal() {
            return Some(jsonrpc_err(
                id,
                -32002,
                &format!("task_not_cancelable: task `{task_id}` is already terminal"),
                Some(json!({ "http_status": 409 })),
            ));
        }

        task.cancel_requested = true;
        task.status = RelayInboxStatus::Canceled;
        let now_iso = Utc::now().to_rfc3339();
        task.task_json["status"] = json!({
            "state": "canceled",
            "message": {
                "role": "agent",
                "parts": [{ "kind": "text", "text": "Canceled in relay inbox" }]
            },
            "timestamp": now_iso
        });
        let local_tid = task.local_trace_id.clone();
        let out_json = task.task_json.clone();
        if let Some((_, _, tx)) = state.active_peer().await {
            cancel_notify = Some((tx, local_tid));
        }
        jsonrpc_ok(id, out_json)
    };

    if let Some((tx, local_trace_id)) = cancel_notify {
        let _ = tx
            .send(RelayTunnelEvent::InboxCancel {
                task_id: task_id.to_string(),
                local_trace_id,
            })
            .await;
    }

    Some(resp)
}

async fn handle_offline_a2a_enqueue(
    state: &RelayState,
    workspace_id: Option<&str>,
    actor: &Actor,
    id: Option<Value>,
    params: Value,
) -> Response {
    let mut skill_id = extract_skill_name(&params);
    let mut resolved_ws_id = workspace_id.map(ToString::to_string);

    // If Relay has a sanitized catalog pushed by the daemon, validate workflow existence and ACLs.
    {
        let cat_guard = state.latest_catalog.read().await;
        if let Some(cat) = cat_guard.as_ref() {
            if let Some(ws) = workspace_id {
                if !cat.workspace_ids.is_empty() && !cat.workspace_ids.iter().any(|w| w == ws) {
                    return (
                        StatusCode::NOT_FOUND,
                        crate::Json(json!({ "error": format!("workspace `{ws}` not found") })),
                    )
                        .into_response();
                }
            }
            if let Some(ref sname) = skill_id {
                let target_ws_filter = workspace_id.or(cat.default_workspace.as_deref());
                let matches: Vec<&RelayCatalogWorkflow> = cat
                    .workflows
                    .iter()
                    .filter(|wf| {
                        let ws_ok = target_ws_filter
                            .is_none_or(|w| wf.workspace_id == w || wf.workspace_name == w);
                        let dot = format!("{}.{}", wf.workspace_id, wf.workflow_name);
                        let slash = format!("{}/{}", wf.workspace_id, wf.workflow_name);
                        ws_ok
                            && (wf.exposed_name == *sname
                                || wf.workflow_name == *sname
                                || dot == *sname
                                || slash == *sname)
                    })
                    .collect();

                if matches.is_empty() {
                    return jsonrpc_err(
                        id,
                        -32004,
                        &format!("not_found: published workflow `{sname}` not found"),
                        Some(json!({ "http_status": 404 })),
                    );
                }
                if matches.len() > 1 {
                    return jsonrpc_err(
                        id,
                        -32602,
                        &format!("ambiguous published workflow `{sname}` across multiple workspaces; use `/workspaces/<id>/a2a` or `<workspace_id>.<workflow>`"),
                        Some(json!({ "http_status": 400 })),
                    );
                }
                let wf = matches[0];
                let resolved = catalog_actor_for_workspace(cat, &wf.workspace_id, actor);
                if let Err(acl_err) = check_actor_allowed(&wf.allowed_actors, &resolved) {
                    return jsonrpc_err(
                        id,
                        -32003,
                        &format!("forbidden: {acl_err}"),
                        Some(json!({ "http_status": 403 })),
                    );
                }
                if resolved_ws_id.is_none() {
                    resolved_ws_id = Some(wf.workspace_id.clone());
                }
            } else {
                match filter_catalog_workflows_for_caller(cat, workspace_id, actor) {
                    Ok(permitted) if permitted.len() == 1 => {
                        skill_id = Some(permitted[0].exposed_name.clone());
                        if resolved_ws_id.is_none() {
                            resolved_ws_id = Some(permitted[0].workspace_id.clone());
                        }
                    }
                    Ok(permitted) if permitted.is_empty() => {
                        return jsonrpc_err(
                            id,
                            -32004,
                            "not_found: no permitted published workflows available",
                            Some(json!({ "http_status": 404 })),
                        );
                    }
                    Ok(_) => {
                        return jsonrpc_err(
                            id,
                            -32602,
                            "Invalid params: multiple published workflows available; specify `skillId` or `workflow`",
                            Some(json!({ "http_status": 400 })),
                        );
                    }
                    Err((st, msg)) => {
                        return (st, crate::Json(json!({ "error": msg }))).into_response();
                    }
                }
            }
        }
    }

    let task_id = format!("rly_{}", uuid::Uuid::new_v4().simple());
    let context_id = extract_context_id(&params);
    let now = Utc::now();
    let expires_at =
        now + ChronoDuration::milliseconds(state.config.task_ttl_ms.max(50) as i64);
    let now_iso = now.to_rfc3339();
    let exp_iso = expires_at.to_rfc3339();

    let task_json = json!({
        "id": task_id,
        "contextId": context_id,
        "sessionId": context_id,
        "kind": "task",
        "status": {
            "state": "submitted",
            "message": {
                "role": "agent",
                "parts": [{ "kind": "text", "text": "Queued in Relay inbox while local workbench is offline" }]
            },
            "timestamp": now_iso
        },
        "artifacts": [],
        "metadata": {
            "queued_offline": true,
            "expires_at": exp_iso,
            "actor": actor.qualified_id()
        }
    });

    let entry = RelayInboxTask {
        task_id: task_id.clone(),
        workspace_id: resolved_ws_id,
        skill_id,
        context_id,
        actor: actor.clone(),
        params,
        status: RelayInboxStatus::Queued,
        local_trace_id: None,
        task_json: task_json.clone(),
        created_at: now,
        expires_at,
        cancel_requested: false,
    };

    state.inbox.write().await.insert(task_id, entry);
    jsonrpc_ok(id, task_json)
}
