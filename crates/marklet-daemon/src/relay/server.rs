use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::Router;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use futures::{SinkExt, StreamExt};
use marklet_core::config::a2a_card::{
    build_agent_card, rewrite_agent_card_url, AgentCardSkill, AgentCardSpec,
};
use marklet_core::config::actors::{check_actor_allowed, Actor, ActorKind};
use marklet_core::config::gateway::{
    gateway_token_sha256_hex, DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS, DEFAULT_RELAY_PORT,
    DEFAULT_RELAY_TASK_TTL_MS,
};
use marklet_core::config::identity::{
    is_eddsa_jwt_token, parse_ed25519_public_key, sha256_hex, validate_agent_id,
    verify_live_eddsa_jwt, PkiAgentEntry, PkiDirectorySnapshot, PkiKeyStatus, ReplayJtiCache,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex, Notify, RwLock};
use tokio::task::JoinHandle;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::cors::CorsLayer;

use crate::file_watch_matcher::constant_time_eq;
use crate::gateway::a2a::{extract_context_id, extract_skill_name};

use super::protocol::{
    AdminAgentUpsertRequest, HubAgentRecordView, HubClientFrame, HubServerFrame,
    RelayCatalogWorkflow, RelaySanitizedCatalog, MAX_RELAY_BODY_BYTES,
};
use super::store::{EnqueueOfflineResult, HubSqliteStore, StoredAgentRow};

#[derive(Debug, Clone)]
pub struct RelayCallerToken {
    pub actor: Actor,
    pub token_sha256: String,
}

impl RelayCallerToken {
    pub fn from_secret(actor: Actor, secret: &str) -> Result<Self, String> {
        if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
            return Err(
                "relay caller token strictly rejects `local` / `user:local` actors".to_string(),
            );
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
    pub db_path: Option<PathBuf>,
    pub admin_tokens: Vec<String>,
    pub daemon_tokens: Vec<String>,
    pub caller_tokens: Vec<RelayCallerToken>,
    pub task_ttl_ms: u64,
    pub heartbeat_timeout_ms: u64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub agent_description: Option<String>,
    pub public_url: Option<String>,
    pub egress_salt: Option<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_RELAY_PORT,
            db_path: None,
            admin_tokens: Vec::new(),
            daemon_tokens: Vec::new(),
            caller_tokens: Vec::new(),
            task_ttl_ms: DEFAULT_RELAY_TASK_TTL_MS,
            heartbeat_timeout_ms: DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS,
            agent_name: None,
            agent_version: None,
            agent_description: None,
            public_url: None,
            egress_salt: None,
        }
    }
}

struct ConnectedWsPeer {
    agent_id: String,
    session_id: String,
    last_seen: Instant,
    registered: bool,
    ready_notify: Arc<Notify>,
    ws_tx: mpsc::Sender<HubServerFrame>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

enum ForwardDelivery {
    Unary {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Stream {
        status: u16,
        headers: Vec<(String, String)>,
        chunks: mpsc::Receiver<Result<String, String>>,
    },
    Offline(String),
}

struct PendingForward {
    session_id: String,
    head_tx: Option<oneshot::Sender<ForwardDelivery>>,
    chunk_tx: Option<mpsc::Sender<Result<String, String>>>,
}

#[derive(Debug, Clone)]
struct AuthenticatedCaller {
    caller_id: String,
    actor: Actor,
    auth_header: String,
    via_hub_static_token: bool,
}

/// Unified SQLite + WebSocket + Ed25519 PKI Hub state (never stores workspace secrets, models, or
/// connections, and never executes Workflows).
pub struct RelayState {
    pub config: RelayConfig,
    pub store: Arc<HubSqliteStore>,
    pub listen_url: RwLock<Option<String>>,
    egress_salt: String,
    pki_version: AtomicU64,
    clock_offset_secs: AtomicI64,
    jti_replay_cache: ReplayJtiCache,
    peers: RwLock<HashMap<String, ConnectedWsPeer>>,
    latest_catalogs: RwLock<HashMap<String, RelaySanitizedCatalog>>,
    pending_forwards: RwLock<HashMap<String, PendingForward>>,
    reaper_stop: Mutex<Option<oneshot::Sender<()>>>,
}

impl RelayState {
    pub async fn open(config: RelayConfig) -> Result<Arc<Self>, String> {
        let store = Arc::new(HubSqliteStore::open(config.db_path.as_deref()).await?);
        let egress_salt = config
            .egress_salt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        let state = Arc::new(Self {
            config,
            store,
            listen_url: RwLock::new(None),
            egress_salt,
            pki_version: AtomicU64::new(1),
            clock_offset_secs: AtomicI64::new(0),
            jti_replay_cache: ReplayJtiCache::new(),
            peers: RwLock::new(HashMap::new()),
            latest_catalogs: RwLock::new(HashMap::new()),
            pending_forwards: RwLock::new(HashMap::new()),
            reaper_stop: Mutex::new(None),
        });
        state.spawn_reaper();
        Ok(state)
    }

    pub fn set_test_clock_offset_secs(&self, offset_secs: i64) {
        self.clock_offset_secs.store(offset_secs, Ordering::Relaxed);
    }

    pub fn now_ms(&self) -> i64 {
        Utc::now().timestamp_millis()
            + self
                .clock_offset_secs
                .load(Ordering::Relaxed)
                .saturating_mul(1000)
    }

    pub fn now_secs(&self) -> i64 {
        self.now_ms().div_euclid(1000)
    }

    pub fn now_iso(&self) -> String {
        DateTime::from_timestamp_millis(self.now_ms())
            .unwrap_or_else(Utc::now)
            .to_rfc3339()
    }

    fn egress_hash_for_ip(&self, ip: &str) -> String {
        sha256_hex(format!("{ip}:{}", self.egress_salt).as_bytes())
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
        for (_, mut peer) in peers.drain() {
            peer.ready_notify.notify_waiters();
            if let Some(tx) = peer.shutdown_tx.take() {
                let _ = tx.send(());
            }
        }
        drop(peers);

        let mut pending = self.pending_forwards.write().await;
        for (_, mut pf) in pending.drain() {
            if let Some(tx) = pf.head_tx.take() {
                let _ = tx.send(ForwardDelivery::Offline("hub shutting down".to_string()));
            }
        }
    }

    pub async fn reap_expired_tasks_and_stale_peers(&self) {
        let _ = self
            .store
            .purge_expired(self.now_ms(), &self.now_iso())
            .await;

        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let mut stale: Vec<(String, String, Option<oneshot::Sender<()>>)> = Vec::new();
        {
            let mut peers = self.peers.write().await;
            let keys: Vec<String> = peers
                .iter()
                .filter(|(_, p)| p.last_seen.elapsed() > hb_timeout)
                .map(|(k, _)| k.clone())
                .collect();
            for k in keys {
                if let Some(mut peer) = peers.remove(&k) {
                    peer.ready_notify.notify_waiters();
                    stale.push((peer.agent_id, peer.session_id, peer.shutdown_tx.take()));
                }
            }
        }
        for (_, sid, shutdown) in stale {
            if let Some(tx) = shutdown {
                let _ = tx.send(());
            }
            self.fail_pending_for_session(&sid, "peer heartbeat timed out")
                .await;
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
                if let Some(tx) = pf.chunk_tx.take() {
                    let _ = tx.send(Err(reason.to_string())).await;
                }
            }
        }
    }

    pub async fn is_peer_online(&self) -> bool {
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let peers = self.peers.read().await;
        peers.values().any(|p| {
            p.registered && p.last_seen.elapsed() <= hb_timeout && !p.ws_tx.is_closed()
        })
    }

    pub async fn is_agent_online(&self, agent_id: &str) -> bool {
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let peers = self.peers.read().await;
        peers.get(agent_id).is_some_and(|p| {
            p.registered && p.last_seen.elapsed() <= hb_timeout && !p.ws_tx.is_closed()
        })
    }

    async fn wait_for_registering_peer(&self, target_id: Option<&str>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }

            let peers = self.peers.read().await;
            let registering = match target_id {
                Some(id) => peers.get(id).filter(|p| {
                    !p.registered && p.last_seen.elapsed() <= hb_timeout && !p.ws_tx.is_closed()
                }),
                None => {
                    let any_registered = peers.values().any(|p| {
                        p.registered
                            && p.last_seen.elapsed() <= hb_timeout
                            && !p.ws_tx.is_closed()
                    });
                    if any_registered {
                        None
                    } else {
                        peers.values().find(|p| {
                            !p.registered
                                && p.last_seen.elapsed() <= hb_timeout
                                && !p.ws_tx.is_closed()
                        })
                    }
                }
            };
            let Some(p) = registering else {
                return;
            };
            let notify = p.ready_notify.clone();
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            drop(peers);

            if tokio::time::timeout(remaining, notified).await.is_err() {
                return;
            }
        }
    }

    async fn active_peer_for(
        &self,
        agent_id: &str,
    ) -> Option<(String, String, mpsc::Sender<HubServerFrame>)> {
        let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
        let peers = self.peers.read().await;
        let p = peers.get(agent_id)?;
        if p.registered && p.last_seen.elapsed() <= hb_timeout && !p.ws_tx.is_closed() {
            Some((p.agent_id.clone(), p.session_id.clone(), p.ws_tx.clone()))
        } else {
            None
        }
    }

    async fn resolve_legacy_target_id(&self) -> String {
        {
            let hb_timeout = Duration::from_millis(self.config.heartbeat_timeout_ms.max(50));
            let peers = self.peers.read().await;
            if let Some((id, _)) = peers.iter().find(|(_, p)| {
                p.registered && p.last_seen.elapsed() <= hb_timeout && !p.ws_tx.is_closed()
            }) {
                return id.clone();
            }
        }
        {
            let cats = self.latest_catalogs.read().await;
            if let Some(id) = cats.keys().next() {
                return id.clone();
            }
        }
        if let Ok(agents) = self.store.list_agents(Some("active")).await {
            if let Some(first) = agents.first() {
                return first.id.clone();
            }
        }
        "default".to_string()
    }

    fn authenticate_admin(&self, headers: &HeaderMap) -> bool {
        let Some(presented) = extract_bearer(headers) else {
            return false;
        };
        if self.config.admin_tokens.is_empty() {
            return false;
        }
        let mut matched = false;
        for expected in &self.config.admin_tokens {
            if !expected.is_empty() && constant_time_eq(presented.as_bytes(), expected.as_bytes())
            {
                matched = true;
            }
        }
        matched
    }

    fn authenticate_daemon_token(&self, bearer: &str) -> bool {
        if self.config.daemon_tokens.is_empty() {
            return false;
        }
        let mut matched = false;
        for expected in &self.config.daemon_tokens {
            if !expected.is_empty() && constant_time_eq(bearer.as_bytes(), expected.as_bytes()) {
                matched = true;
            }
        }
        matched
    }

    async fn authenticate_eddsa_jwt(
        &self,
        token: &str,
        expected_aud: &str,
        raw_body: &[u8],
    ) -> Result<String, String> {
        let iss = extract_unverified_jwt_iss(token)
            .ok_or_else(|| "unauthorized: invalid or missing jwt `iss`".to_string())?;
        let agent = self
            .store
            .get_agent(&iss)
            .await
            .map_err(|e| format!("unauthorized: store error: {e}"))?
            .ok_or_else(|| format!("unauthorized: unknown agent `{iss}`"))?;
        if agent.status != "active" {
            return Err(format!("unauthorized: agent `{iss}` is revoked"));
        }
        if agent.public_key.trim().is_empty() {
            return Err(format!("unauthorized: agent `{iss}` has no public key"));
        }
        let mut mini_pki = PkiDirectorySnapshot::default();
        mini_pki.upsert_entry(PkiAgentEntry {
            agent_id: agent.id.clone(),
            public_key: agent.public_key.clone(),
            status: PkiKeyStatus::Active,
            display_name: agent.display_name.clone(),
            lan_urls: agent.lan_urls.clone(),
            egress_hash: Some(agent.egress_hash.clone()),
            updated_at: Some(agent.updated_at),
            revoked_at: None,
        })?;
        let claims = verify_live_eddsa_jwt(
            token,
            &mini_pki,
            &self.jti_replay_cache,
            expected_aud,
            raw_body,
            self.now_secs(),
        )?;
        Ok(claims.iss)
    }

    async fn authenticate_static_bearer(&self, presented: &str) -> Option<(Actor, bool)> {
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

        if let Ok(Some(actor)) = self.store.lookup_caller_verifier(&presented_sha).await {
            return Some((actor, false));
        }

        let cats = self.latest_catalogs.read().await;
        for cat in cats.values() {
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

    async fn authenticate_caller(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
        target_aud: Option<&str>,
        allow_hub_aud: bool,
        allow_admin_token: bool,
    ) -> Result<AuthenticatedCaller, String> {
        let presented = extract_bearer(headers)
            .ok_or_else(|| "unauthorized: missing bearer token".to_string())?;

        if is_eddsa_jwt_token(presented) {
            let unverified_aud = extract_unverified_jwt_aud(presented);
            let expected_aud: &str = if allow_hub_aud {
                match unverified_aud.as_deref() {
                    Some("hub") => "hub",
                    Some(other) if target_aud == Some(other) => other,
                    _ => target_aud.unwrap_or("hub"),
                }
            } else {
                target_aud.unwrap_or("hub")
            };
            let iss = self
                .authenticate_eddsa_jwt(presented, expected_aud, raw_body)
                .await?;
            return Ok(AuthenticatedCaller {
                caller_id: iss.clone(),
                actor: Actor {
                    kind: ActorKind::System,
                    id: iss,
                    display_name: None,
                    groups: Vec::new(),
                },
                auth_header: format!("Bearer {presented}"),
                via_hub_static_token: false,
            });
        }

        if let Some((actor, via_hub_static)) = self.authenticate_static_bearer(presented).await {
            return Ok(AuthenticatedCaller {
                caller_id: actor.qualified_id(),
                actor,
                auth_header: format!("Bearer {presented}"),
                via_hub_static_token: via_hub_static,
            });
        }

        if allow_admin_token && self.authenticate_admin(headers) {
            return Ok(AuthenticatedCaller {
                caller_id: "system:hub-admin".to_string(),
                actor: Actor {
                    kind: ActorKind::System,
                    id: "hub-admin".to_string(),
                    display_name: None,
                    groups: Vec::new(),
                },
                auth_header: format!("Bearer {presented}"),
                via_hub_static_token: true,
            });
        }

        Err("unauthorized: invalid bearer token".to_string())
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

fn extract_client_ip(headers: &HeaderMap, connect_info: Option<&ConnectInfo<SocketAddr>>) -> String {
    if let Some(cf) = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return cf.to_string();
    }
    if let Some(xff) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return xff.to_string();
    }
    if let Some(ci) = connect_info {
        return ci.0.ip().to_string();
    }
    "127.0.0.1".to_string()
}

fn extract_unverified_jwt_field(token: &str, field: &str) -> Option<String> {
    let mut parts = token.trim().split('.');
    let (_, Some(payload_b64), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    val.get(field)?.as_str().map(ToString::to_string)
}

fn extract_unverified_jwt_iss(token: &str) -> Option<String> {
    let raw = extract_unverified_jwt_field(token, "iss")?;
    validate_agent_id(&raw).ok()
}

fn extract_unverified_jwt_aud(token: &str) -> Option<String> {
    extract_unverified_jwt_field(token, "aud")
}

fn unauthorized_response(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        crate::Json(json!({ "error": msg })),
    )
        .into_response()
}

fn payload_too_large_response(close_conn: bool) -> Response {
    let mut resp = (
        StatusCode::PAYLOAD_TOO_LARGE,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {
                "code": -32600,
                "message": "relay_payload_too_large: exceeds 900 KiB limit",
                "data": {
                    "code": "relay_payload_too_large",
                    "max_bytes": MAX_RELAY_BODY_BYTES,
                    "http_status": 413
                }
            }
        })),
    )
        .into_response();
    if close_conn {
        resp.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    resp
}

fn peer_offline_response(id: Option<Value>, code: i64, reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": code,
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

async fn read_body_with_cap(headers: &HeaderMap, body: Body) -> Result<Vec<u8>, Response> {
    let drain_cap = MAX_RELAY_BODY_BYTES.saturating_mul(2);
    if let Some(cl) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
    {
        if cl > drain_cap {
            return Err(payload_too_large_response(true));
        }
    }

    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    let mut total_seen: usize = 0;
    let mut exceeded = false;

    while let Some(chunk_res) = stream.next().await {
        let Ok(chunk) = chunk_res else {
            return Err(payload_too_large_response(true));
        };
        total_seen = total_seen.saturating_add(chunk.len());
        if total_seen > MAX_RELAY_BODY_BYTES {
            exceeded = true;
            if total_seen > drain_cap {
                return Err(payload_too_large_response(true));
            }
        } else {
            buf.extend_from_slice(&chunk);
        }
    }

    if exceeded {
        return Err(payload_too_large_response(false));
    }
    Ok(buf)
}

/// Builds the Axum router for the unified WS+PKI+SQLite Hub (`marklet relay`).
/// Mounts zero `/api/v1/*` management routes and never touches workspace secrets or execution.
pub fn relay_router(state: Arc<RelayState>) -> Router {
    Router::new()
        // Unified Phase 12 Hub endpoints
        .route("/ws", get(handle_ws_upgrade))
        .route("/agents", get(handle_list_agents))
        .route("/agents/{id}", get(handle_get_agent))
        .route(
            "/admin/agents/{id}",
            put(handle_admin_upsert_agent).delete(handle_admin_revoke_agent),
        )
        .route(
            "/admin/agents/{id}/revoke",
            post(handle_admin_revoke_agent),
        )
        .route(
            "/relay/{id}/.well-known/agent-card.json",
            get(handle_relay_agent_card),
        )
        .route(
            "/relay/{id}/.well-known/agent.json",
            get(handle_relay_agent_card),
        )
        .route("/relay/{id}", post(handle_relay_a2a))
        .route(
            "/relay/{id}/mcp",
            post(handle_relay_mcp)
                .get(handle_method_not_allowed)
                .delete(handle_method_not_allowed),
        )
        // Legacy compatibility routes
        .route("/_relay/v1/health", get(handle_relay_health))
        .route("/.well-known/agent-card.json", get(handle_legacy_agent_card_unscoped))
        .route("/.well-known/agent.json", get(handle_legacy_agent_card_unscoped))
        .route(
            "/workspaces/{id}/.well-known/agent-card.json",
            get(handle_legacy_agent_card_scoped),
        )
        .route(
            "/workspaces/{id}/.well-known/agent.json",
            get(handle_legacy_agent_card_scoped),
        )
        .route(
            "/mcp",
            post(handle_legacy_mcp_unscoped)
                .get(handle_method_not_allowed)
                .delete(handle_method_not_allowed),
        )
        .route(
            "/workspaces/{id}/mcp",
            post(handle_legacy_mcp_scoped)
                .get(handle_method_not_allowed)
                .delete(handle_method_not_allowed),
        )
        .route("/a2a", post(handle_legacy_a2a_unscoped))
        .route("/workspaces/{id}/a2a", post(handle_legacy_a2a_scoped))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Binds and spawns the unified WS+PKI+SQLite Hub HTTP/WS server.
pub async fn start_relay_server(
    config: RelayConfig,
) -> Result<(SocketAddr, Arc<RelayState>, JoinHandle<()>), String> {
    let bind_addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .map_err(|e| format!("failed to bind relay listener `{bind_addr}`: {e}"))?;
    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let state = RelayState::open(config).await?;
    {
        let mut guard = state.listen_url.write().await;
        *guard = Some(format!("http://{bound_addr}"));
    }
    let app = relay_router(state.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    Ok((bound_addr, state, handle))
}

async fn handle_method_not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

async fn handle_relay_health(State(state): State<Arc<RelayState>>) -> Response {
    state.reap_expired_tasks_and_stale_peers().await;
    let online = state.is_peer_online().await;
    let inbox_queued = state
        .store
        .count_pending_tasks(None, state.now_ms())
        .await
        .unwrap_or(0);
    crate::Json(json!({
        "status": "ok",
        "peer_online": online,
        "inbox_queued": inbox_queued
    }))
    .into_response()
}

#[derive(Deserialize)]
struct WsQuery {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    peer_id: Option<String>,
}

async fn handle_ws_upgrade(
    State(state): State<Arc<RelayState>>,
    Query(q): Query<WsQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let connect_info = req.extensions().get::<ConnectInfo<SocketAddr>>().cloned();
    let client_ip = extract_client_ip(&headers, connect_info.as_ref());
    let egress_hash = state.egress_hash_for_ip(&client_ip);

    let raw_id = q
        .id
        .as_deref()
        .or(q.peer_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let agent_id = match validate_agent_id(raw_id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };

    let Some(bearer) = extract_bearer(&headers) else {
        return unauthorized_response("unauthorized: missing bearer token");
    };
    let bearer = bearer.to_string();

    if let Ok(Some(existing)) = state.store.get_agent(&agent_id).await {
        if existing.status == "revoked" {
            return unauthorized_response("unauthorized: agent key revoked");
        }
    }

    if is_eddsa_jwt_token(&bearer) {
        match state.authenticate_eddsa_jwt(&bearer, "hub", b"").await {
            Ok(iss) if iss == agent_id => {
                let _ = state
                    .store
                    .update_agent_egress(&agent_id, &egress_hash, state.now_ms())
                    .await;
            }
            Ok(iss) => {
                return unauthorized_response(&format!(
                    "unauthorized: jwt iss `{iss}` does not match ?id={agent_id}"
                ));
            }
            Err(err) => return unauthorized_response(&err),
        }
    } else if state.authenticate_daemon_token(&bearer) {
        if let Err(err) = state
            .store
            .ensure_legacy_agent_active(&agent_id, &egress_hash, state.now_ms())
            .await
        {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                crate::Json(json!({ "error": err })),
            )
                .into_response();
        }
    } else {
        return unauthorized_response("unauthorized: invalid hub auth credential");
    }

    let (mut parts, _body) = req.into_parts();
    let ws = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(ws) => ws,
        Err(err) => return err.into_response(),
    };
    ws.max_message_size(1_048_576)
        .on_upgrade(move |socket| handle_ws_session(state, agent_id, egress_hash, socket))
}

async fn handle_ws_session(
    state: Arc<RelayState>,
    agent_id: String,
    egress_hash: String,
    socket: WebSocket,
) {
    let session_id = format!("ws_{}", uuid::Uuid::new_v4().simple());
    let (ws_tx, mut ws_rx) = mpsc::channel::<HubServerFrame>(128);
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    let ready_notify = Arc::new(Notify::new());
    let old_peer = {
        let mut peers = state.peers.write().await;
        peers.insert(
            agent_id.clone(),
            ConnectedWsPeer {
                agent_id: agent_id.clone(),
                session_id: session_id.clone(),
                last_seen: Instant::now(),
                registered: false,
                ready_notify,
                ws_tx: ws_tx.clone(),
                shutdown_tx: Some(shutdown_tx),
            },
        )
    };
    if let Some(mut old) = old_peer {
        old.ready_notify.notify_waiters();
        if let Some(tx) = old.shutdown_tx.take() {
            let _ = tx.send(());
        }
        state
            .fail_pending_for_session(&old.session_id, "agent replaced ws session")
            .await;
    }

    let mut flushed_in_session: HashSet<String> = HashSet::new();
    let _ = state
        .store
        .purge_expired(state.now_ms(), &state.now_iso())
        .await;
    if let Ok(pending) = state
        .store
        .list_pending_tasks_for_target(&agent_id, state.now_ms())
        .await
    {
        for task in pending {
            if flushed_in_session.insert(task.task_id.clone()) {
                let frame = HubServerFrame::OfflineTask {
                    task_id: task.task_id,
                    caller_id: task.caller_id,
                    auth_header: task.auth_header,
                    payload: task.payload,
                    enqueued_at: task.enqueued_at,
                    workspace_id: task.workspace_id,
                    verified_actor: task.verified_actor,
                };
                if ws_tx.send(frame).await.is_err() {
                    break;
                }
            }
        }
    }

    let (mut sink, mut stream) = socket.split();

    loop {
        tokio::select! {
            _ = &mut shutdown_rx => {
                let _ = sink.send(WsMessage::Close(None)).await;
                break;
            }
            out_opt = ws_rx.recv() => {
                let Some(frame) = out_opt else { break };
                let Ok(txt) = serde_json::to_string(&frame) else { continue };
                if txt.len() > 1_048_576 {
                    continue;
                }
                if sink.send(WsMessage::Text(txt.into())).await.is_err() {
                    break;
                }
            }
            in_opt = stream.next() => {
                let Some(msg_res) = in_opt else { break };
                let Ok(msg) = msg_res else { break };
                match msg {
                    WsMessage::Text(txt) => {
                        {
                            let mut peers = state.peers.write().await;
                            if let Some(p) = peers.get_mut(&agent_id) {
                                if p.session_id == session_id {
                                    p.last_seen = Instant::now();
                                }
                            }
                        }
                        if let Ok(frame) = serde_json::from_str::<HubClientFrame>(txt.as_str()) {
                            handle_client_ws_frame(
                                &state,
                                &agent_id,
                                &session_id,
                                &egress_hash,
                                &ws_tx,
                                &mut flushed_in_session,
                                frame,
                            ).await;
                        }
                    }
                    WsMessage::Ping(payload) => {
                        {
                            let mut peers = state.peers.write().await;
                            if let Some(p) = peers.get_mut(&agent_id) {
                                if p.session_id == session_id {
                                    p.last_seen = Instant::now();
                                }
                            }
                        }
                        if sink.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    WsMessage::Pong(_) => {
                        let mut peers = state.peers.write().await;
                        if let Some(p) = peers.get_mut(&agent_id) {
                            if p.session_id == session_id {
                                p.last_seen = Instant::now();
                            }
                        }
                    }
                    WsMessage::Close(_) => break,
                    WsMessage::Binary(_) => {}
                }
            }
        }
    }

    let mut removed_notify: Option<Arc<Notify>> = None;
    {
        let mut peers = state.peers.write().await;
        if let Some(p) = peers.get(&agent_id) {
            if p.session_id == session_id {
                if let Some(removed) = peers.remove(&agent_id) {
                    removed_notify = Some(removed.ready_notify);
                }
            }
        }
    }
    if let Some(notify) = removed_notify {
        notify.notify_waiters();
        state
            .fail_pending_for_session(&session_id, "agent ws disconnected")
            .await;
    }
}

async fn handle_client_ws_frame(
    state: &Arc<RelayState>,
    agent_id: &str,
    session_id: &str,
    egress_hash: &str,
    ws_tx: &mpsc::Sender<HubServerFrame>,
    flushed_in_session: &mut HashSet<String>,
    frame: HubClientFrame,
) {
    match frame {
        HubClientFrame::Register {
            lan_urls,
            card,
            mcp_tools,
            mut token_verifiers,
            catalog,
        } => {
            token_verifiers
                .retain(|v| !v.actor.is_local() && !v.actor.id.eq_ignore_ascii_case("local"));
            let now_ms = state.now_ms();
            let _ = state
                .store
                .update_agent_registration(
                    agent_id,
                    &lan_urls,
                    egress_hash,
                    &card,
                    &mcp_tools,
                    now_ms,
                )
                .await;

            let verifier_pairs: Vec<(String, Actor)> = token_verifiers
                .iter()
                .map(|v| (v.token_sha256.clone(), v.actor.clone()))
                .collect();
            if !verifier_pairs.is_empty() {
                let _ = state
                    .store
                    .replace_caller_verifiers(&verifier_pairs, now_ms)
                    .await;
            }
            if let Some(mut cat) = catalog {
                cat.token_verifiers = token_verifiers;
                state
                    .latest_catalogs
                    .write()
                    .await
                    .insert(agent_id.to_string(), cat);
            }
            let notify_opt = {
                let mut peers = state.peers.write().await;
                if let Some(p) = peers.get_mut(agent_id)
                    && p.session_id == session_id
                {
                    p.registered = true;
                    p.last_seen = Instant::now();
                    Some(p.ready_notify.clone())
                } else {
                    None
                }
            };
            if let Some(notify) = notify_opt {
                notify.notify_waiters();
            }
            let inbox_pending = state
                .store
                .count_pending_tasks(Some(agent_id), now_ms)
                .await
                .unwrap_or(0);
            let _ = ws_tx
                .send(HubServerFrame::Registered {
                    agent_id: agent_id.to_string(),
                    egress_hash: egress_hash.to_string(),
                    inbox_pending,
                    pki_version: state.pki_version.load(Ordering::Relaxed),
                })
                .await;
            if let Ok(pending) = state
                .store
                .list_pending_tasks_for_target(agent_id, now_ms)
                .await
            {
                for task in pending {
                    if flushed_in_session.insert(task.task_id.clone()) {
                        let _ = ws_tx
                            .send(HubServerFrame::OfflineTask {
                                task_id: task.task_id,
                                caller_id: task.caller_id,
                                auth_header: task.auth_header,
                                payload: task.payload,
                                enqueued_at: task.enqueued_at,
                                workspace_id: task.workspace_id,
                                verified_actor: task.verified_actor,
                            })
                            .await;
                    }
                }
            }
        }
        HubClientFrame::ForwardRes {
            request_id,
            status,
            headers,
            body_b64,
        } => {
            let pf_opt = state.pending_forwards.write().await.remove(&request_id);
            if let Some(mut pf) = pf_opt {
                let decoded = STANDARD.decode(body_b64.as_bytes()).unwrap_or_default();
                let delivery = if decoded.len() > MAX_RELAY_BODY_BYTES {
                    ForwardDelivery::Unary {
                        status: StatusCode::PAYLOAD_TOO_LARGE.as_u16(),
                        headers: vec![("content-type".to_string(), "application/json".to_string())],
                        body: serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": Value::Null,
                            "error": {
                                "code": -32600,
                                "message": "relay_payload_too_large: exceeds 900 KiB limit"
                            }
                        }))
                        .unwrap_or_default(),
                    }
                } else {
                    ForwardDelivery::Unary {
                        status,
                        headers,
                        body: decoded,
                    }
                };
                if let Some(tx) = pf.head_tx.take() {
                    let _ = tx.send(delivery);
                }
            }
        }
        HubClientFrame::StreamStart {
            request_id,
            status,
            headers,
        } => {
            let (chunk_tx, chunk_rx) = mpsc::channel::<Result<String, String>>(64);
            let head_tx_opt = {
                let mut pending = state.pending_forwards.write().await;
                if let Some(pf) = pending.get_mut(&request_id) {
                    pf.chunk_tx = Some(chunk_tx);
                    pf.head_tx.take()
                } else {
                    None
                }
            };
            if let Some(head_tx) = head_tx_opt {
                let _ = head_tx.send(ForwardDelivery::Stream {
                    status,
                    headers,
                    chunks: chunk_rx,
                });
            }
        }
        HubClientFrame::StreamChunk { request_id, data } => {
            let chunk_tx_opt = {
                let pending = state.pending_forwards.read().await;
                pending.get(&request_id).and_then(|pf| pf.chunk_tx.clone())
            };
            if let Some(tx) = chunk_tx_opt {
                let _ = tx.send(Ok(data)).await;
            }
        }
        HubClientFrame::StreamEnd { request_id, error } => {
            let pf_opt = state.pending_forwards.write().await.remove(&request_id);
            if let Some(mut pf) = pf_opt {
                if let Some(err) = error {
                    if let Some(head_tx) = pf.head_tx.take() {
                        let _ = head_tx.send(ForwardDelivery::Offline(err));
                    } else if let Some(chunk_tx) = pf.chunk_tx.take() {
                        let _ = chunk_tx.send(Err(err)).await;
                    }
                }
            }
        }
        HubClientFrame::OfflineAck {
            task_id,
            status,
            mut task_json,
            terminal,
            local_trace_id,
            error,
        } => {
            normalize_snapshot_task_json(&mut task_json, &task_id, local_trace_id.as_deref(), error.as_deref());
            let norm_state = normalize_a2a_state(&status);
            let now_ms = state.now_ms();
            let retention_ms = state.config.task_ttl_ms.max(60_000) as i64;
            let exp_ms = now_ms.saturating_add(retention_ms);
            let exp_secs = exp_ms.div_euclid(1000);
            let _ = state
                .store
                .ack_offline_task(
                    agent_id,
                    &task_id,
                    norm_state,
                    &task_json,
                    terminal,
                    now_ms,
                    exp_secs,
                    exp_ms,
                )
                .await;
        }
        HubClientFrame::TaskSync {
            task_id,
            caller_id,
            state: st_str,
            mut task_json,
            terminal,
            local_trace_id,
        } => {
            normalize_snapshot_task_json(&mut task_json, &task_id, local_trace_id.as_deref(), None);
            let norm_state = normalize_a2a_state(&st_str);
            let now_ms = state.now_ms();
            let ttl_ms = state.config.task_ttl_ms.max(60_000) as i64;
            let exp_ms = now_ms.saturating_add(ttl_ms);
            let exp_secs = exp_ms.div_euclid(1000);
            let _ = state
                .store
                .upsert_task_snapshot(
                    agent_id,
                    &task_id,
                    caller_id.as_deref(),
                    norm_state,
                    &task_json,
                    now_ms,
                    exp_secs,
                    exp_ms,
                    terminal,
                )
                .await;
        }
        HubClientFrame::Ping => {
            let _ = ws_tx.send(HubServerFrame::Pong).await;
        }
    }
}

fn normalize_a2a_state(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "submitted" => "submitted",
        "working" => "working",
        "completed" => "completed",
        "rejected" => "rejected",
        "canceled" | "cancelled" => "canceled",
        "expired" => "expired",
        _ => "failed",
    }
}

fn is_terminal_state_str(raw: &str) -> bool {
    matches!(
        normalize_a2a_state(raw),
        "completed" | "failed" | "rejected" | "canceled" | "expired"
    )
}

fn normalize_snapshot_task_json(
    task_json: &mut Value,
    task_id: &str,
    local_trace_id: Option<&str>,
    error: Option<&str>,
) {
    if !task_json.is_object() {
        *task_json = json!({
            "id": task_id,
            "kind": "task",
            "status": {
                "state": "failed",
                "message": { "role": "agent", "parts": [{ "kind": "text", "text": error.unwrap_or("error") }] },
                "timestamp": Utc::now().to_rfc3339()
            },
            "artifacts": []
        });
    }
    if let Some(obj) = task_json.as_object_mut() {
        obj.insert("id".to_string(), Value::String(task_id.to_string()));
        if let Some(ltid) = local_trace_id {
            let meta = obj.entry("metadata".to_string()).or_insert_with(|| json!({}));
            if let Some(m) = meta.as_object_mut() {
                m.insert("localTraceId".to_string(), Value::String(ltid.to_string()));
            }
        }
        if let Some(err) = error {
            let st = obj.entry("status".to_string()).or_insert_with(|| json!({}));
            if let Some(st_obj) = st.as_object_mut() {
                st_obj.entry("message".to_string()).or_insert_with(|| {
                    json!({ "role": "agent", "parts": [{ "kind": "text", "text": err }] })
                });
            }
        }
    }
}

async fn handle_admin_upsert_agent(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    crate::Json(body): crate::Json<AdminAgentUpsertRequest>,
) -> Response {
    if !state.authenticate_admin(&headers) {
        return unauthorized_response("unauthorized: invalid hub admin token");
    }
    let agent_id = match validate_agent_id(&id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    let vk = match parse_ed25519_public_key(&body.public_key) {
        Ok(k) => k,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    let canonical_b64 = STANDARD.encode(vk.to_bytes());
    let status = match body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active")
    {
        "active" => "active",
        "revoked" => "revoked",
        other => {
            return (
                StatusCode::BAD_REQUEST,
                crate::Json(json!({ "error": format!("invalid agent status `{other}`") })),
            )
                .into_response();
        }
    };

    if status == "revoked" {
        return revoke_agent_inner(&state, &agent_id).await;
    }

    let now_ms = state.now_ms();
    match state
        .store
        .upsert_admin_agent(
            &agent_id,
            &canonical_b64,
            status,
            body.display_name.as_deref(),
            now_ms,
        )
        .await
    {
        Ok(row) => {
            state.pki_version.fetch_add(1, Ordering::Relaxed);
            crate::Json(json!({
                "agent_id": row.id,
                "public_key": row.public_key,
                "status": row.status,
                "display_name": row.display_name,
                "updated_at": row.updated_at,
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            crate::Json(json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn handle_admin_revoke_agent(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !state.authenticate_admin(&headers) {
        return unauthorized_response("unauthorized: invalid hub admin token");
    }
    let agent_id = match validate_agent_id(&id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    revoke_agent_inner(&state, &agent_id).await
}

async fn revoke_agent_inner(state: &Arc<RelayState>, agent_id: &str) -> Response {
    let now_ms = state.now_ms();
    let now_iso = state.now_iso();
    let purged_tasks = match state.store.revoke_agent(agent_id, now_ms, &now_iso).await {
        Ok(n) => n,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                crate::Json(json!({ "error": e })),
            )
                .into_response();
        }
    };
    state.pki_version.fetch_add(1, Ordering::Relaxed);

    // 1. Immediately drop revoked agent's active WS & fail its pending forwards
    let removed_peer = state.peers.write().await.remove(agent_id);
    if let Some(mut peer) = removed_peer {
        peer.ready_notify.notify_waiters();
        if let Some(tx) = peer.shutdown_tx.take() {
            let _ = tx.send(());
        }
        state
            .fail_pending_for_session(&peer.session_id, "peer_revoked")
            .await;
    }

    // 2. Broadcast `pki_revoked` frame to all remaining connected WS peers
    let remaining_txs: Vec<mpsc::Sender<HubServerFrame>> = {
        let peers = state.peers.read().await;
        peers.values().map(|p| p.ws_tx.clone()).collect()
    };
    for tx in remaining_txs {
        let _ = tx
            .send(HubServerFrame::PkiRevoked {
                agent_id: agent_id.to_string(),
                revoked_at: now_ms,
            })
            .await;
    }

    crate::Json(json!({
        "agent_id": agent_id,
        "status": "revoked",
        "revoked_at": now_ms,
        "purged_tasks": purged_tasks
    }))
    .into_response()
}

async fn to_agent_view(state: &RelayState, row: StoredAgentRow) -> HubAgentRecordView {
    let online = row.status == "active" && state.is_agent_online(&row.id).await;
    HubAgentRecordView {
        agent_id: row.id,
        public_key: row.public_key,
        status: row.status,
        egress_hash: row.egress_hash,
        lan_urls: row.lan_urls,
        card: row.card,
        display_name: row.display_name,
        online,
        updated_at: row.updated_at,
    }
}

async fn handle_list_agents(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let connect_info = req.extensions().get::<ConnectInfo<SocketAddr>>().cloned();
    let client_ip = extract_client_ip(&headers, connect_info.as_ref());
    let caller_egress_hash = state.egress_hash_for_ip(&client_ip);

    if let Err(msg) = state
        .authenticate_caller(&headers, b"", Some("hub"), false, true)
        .await
    {
        return unauthorized_response(&msg);
    }

    let rows = match state.store.list_agents(None).await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                crate::Json(json!({ "error": e })),
            )
                .into_response();
        }
    };
    let mut active = Vec::new();
    let mut revoked = Vec::new();
    for row in rows {
        if row.status == "active" {
            active.push(to_agent_view(&state, row).await);
        } else {
            revoked.push(json!({
                "agent_id": row.id,
                "status": row.status,
                "updated_at": row.updated_at,
            }));
        }
    }

    crate::Json(json!({
        "pki_version": state.pki_version.load(Ordering::Relaxed),
        "caller_egress_hash": caller_egress_hash,
        "agents": active,
        "revoked_agents": revoked,
    }))
    .into_response()
}

async fn handle_get_agent(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let connect_info = req.extensions().get::<ConnectInfo<SocketAddr>>().cloned();
    let client_ip = extract_client_ip(&headers, connect_info.as_ref());
    let caller_egress_hash = state.egress_hash_for_ip(&client_ip);

    if let Err(msg) = state
        .authenticate_caller(&headers, b"", Some(&id), true, true)
        .await
    {
        return unauthorized_response(&msg);
    }

    let Some(row) = state.store.get_agent(&id).await.unwrap_or(None) else {
        return (
            StatusCode::NOT_FOUND,
            crate::Json(json!({ "error": format!("agent `{id}` not found") })),
        )
            .into_response();
    };
    let view = to_agent_view(&state, row).await;
    let mut val = serde_json::to_value(view).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert(
            "caller_egress_hash".to_string(),
            Value::String(caller_egress_hash),
        );
    }
    crate::Json(val).into_response()
}

async fn rewrite_hub_base_url(state: &RelayState, headers: &HeaderMap) -> String {
    if let Some(pub_url) = state.config.public_url.as_deref().filter(|s| !s.is_empty()) {
        return pub_url.trim_end_matches('/').to_string();
    }
    if let Some(host) = headers.get("host").and_then(|v| v.to_str().ok()) {
        return format!("http://{host}");
    }
    if let Some(base) = state.listen_url.read().await.as_deref() {
        return base.trim_end_matches('/').to_string();
    }
    String::new()
}

async fn forward_to_peer(
    state: &RelayState,
    target_id: &str,
    method: &str,
    path: &str,
    headers: &HeaderMap,
    body: Vec<u8>,
    caller_id: Option<String>,
    verified_actor: Option<Actor>,
) -> Result<Response, String> {
    let (_aid, session_id, ws_tx) = state
        .active_peer_for(target_id)
        .await
        .ok_or_else(|| format!("agent `{target_id}` is offline"))?;

    let request_id = format!("fwd_{}", uuid::Uuid::new_v4().simple());
    let (head_tx, head_rx) = oneshot::channel::<ForwardDelivery>();
    state.pending_forwards.write().await.insert(
        request_id.clone(),
        PendingForward {
            session_id: session_id.clone(),
            head_tx: Some(head_tx),
            chunk_tx: None,
        },
    );

    let hdr_pairs: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|val| (k.as_str().to_string(), val.to_string()))
        })
        .collect();

    let req_frame = HubServerFrame::ForwardReq {
        request_id: request_id.clone(),
        method: method.to_string(),
        path: path.to_string(),
        headers: hdr_pairs,
        body_b64: STANDARD.encode(&body),
        caller_id,
        verified_actor,
    };

    if ws_tx.send(req_frame).await.is_err() {
        state.pending_forwards.write().await.remove(&request_id);
        return Err(format!("agent `{target_id}` ws tunnel closed"));
    }

    let delivery = match tokio::time::timeout(Duration::from_secs(130), head_rx).await {
        Ok(Ok(d)) => d,
        Ok(Err(_)) => {
            state.pending_forwards.write().await.remove(&request_id);
            return Err("ws tunnel interrupted".to_string());
        }
        Err(_) => {
            state.pending_forwards.write().await.remove(&request_id);
            return Err("forwarded request timed out".to_string());
        }
    };

    match delivery {
        ForwardDelivery::Offline(reason) => Err(reason),
        ForwardDelivery::Unary {
            status,
            headers,
            body,
        } => {
            let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut builder = Response::builder().status(status_code);
            for (k, v) in headers {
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
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
        }
        ForwardDelivery::Stream {
            status,
            headers,
            mut chunks,
        } => {
            let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            let mut builder = Response::builder().status(status_code);
            for (k, v) in headers {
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
                while let Some(item) = chunks.recv().await {
                    match item {
                        Ok(data) if !data.is_empty() => {
                            let _ = sse_tx.send(Ok(Bytes::from(data))).await;
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            });
            Ok(builder
                .body(Body::from_stream(ReceiverStream::new(sse_rx)))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
        }
    }
}

async fn handle_relay_agent_card(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let target_id = match validate_agent_id(&id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    state.wait_for_registering_peer(Some(&target_id)).await;
    let caller = match state
        .authenticate_caller(&headers, b"", Some(&target_id), true, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };

    let Some(agent) = state.store.get_agent(&target_id).await.unwrap_or(None) else {
        return (
            StatusCode::NOT_FOUND,
            crate::Json(json!({ "error": format!("agent `{target_id}` not found") })),
        )
            .into_response();
    };
    if agent.status == "revoked" {
        return (
            StatusCode::FORBIDDEN,
            crate::Json(json!({ "error": format!("peer_revoked: agent `{target_id}` is revoked") })),
        )
            .into_response();
    }

    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let fwd_path = format!("/.well-known/agent-card.json{query}");
    let hub_base = rewrite_hub_base_url(&state, &headers).await;
    let relay_url = format!("{hub_base}/relay/{target_id}");

    if state.is_agent_online(&target_id).await {
        let verified_actor = if caller.via_hub_static_token {
            Some(caller.actor.clone())
        } else {
            None
        };
        if let Ok(resp) = forward_to_peer(
            &state,
            &target_id,
            "GET",
            &fwd_path,
            &headers,
            Vec::new(),
            Some(caller.caller_id.clone()),
            verified_actor,
        )
        .await
        {
            if query.is_empty() && resp.status().is_success() {
                let (parts, body) = resp.into_parts();
                if let Ok(bytes) = axum::body::to_bytes(body, MAX_RELAY_BODY_BYTES).await {
                    if let Ok(mut card) = serde_json::from_slice::<Value>(&bytes) {
                        rewrite_agent_card_url(&mut card, relay_url);
                        let mut out = (parts.status, crate::Json(card)).into_response();
                        *out.headers_mut() = parts.headers;
                        out.headers_mut().remove(header::CONTENT_LENGTH);
                        return out;
                    }
                    let mut out = Response::from_parts(parts, Body::from(bytes));
                    out.headers_mut().remove(header::CONTENT_LENGTH);
                    return out;
                }
                return Response::from_parts(parts, Body::empty());
            } else {
                return resp;
            }
        }
    }

    let cat_opt = state.latest_catalogs.read().await.get(&target_id).cloned();
    let mut card = agent.card;
    if !card.is_object() || card.as_object().is_some_and(|o| o.is_empty()) {
        let name = agent.display_name.unwrap_or_else(|| target_id.clone());
        let version = marklet_core::engine_version().to_string();
        let skills: Vec<AgentCardSkill> = match cat_opt.as_ref() {
            Some(cat) => filter_catalog_workflows_for_caller(cat, None, &caller.actor)
                .unwrap_or_default()
                .into_iter()
                .map(|w| AgentCardSkill {
                    id: w.exposed_name.clone(),
                    name: w.title.clone().unwrap_or_else(|| w.workflow_name.clone()),
                    description: w.description.clone(),
                    can_pause_for_operator: w.can_pause_for_operator,
                    has_conversation: w.has_conversation,
                    input_schema: w.input_schema.clone(),
                    output_schema: w.output_schema.clone(),
                })
                .collect(),
            None => Vec::new(),
        };
        card = build_agent_card(&AgentCardSpec {
            name: &name,
            description: "Marklet Published Workflows A2A Gateway",
            version: &version,
            url: Some(&relay_url),
            skills: &skills,
        });
    } else {
        match cat_opt.as_ref() {
            Some(cat) => {
                let permitted = filter_catalog_workflows_for_caller(cat, None, &caller.actor)
                    .unwrap_or_default();
                let permitted_ids: HashSet<&str> =
                    permitted.iter().map(|w| w.exposed_name.as_str()).collect();
                if let Some(skills_arr) = card.get_mut("skills").and_then(|v| v.as_array_mut()) {
                    skills_arr.retain(|skill| {
                        skill
                            .get("id")
                            .and_then(|v| v.as_str())
                            .is_some_and(|sid| permitted_ids.contains(sid))
                    });
                }
            }
            None => {
                if let Some(skills_arr) = card.get_mut("skills").and_then(|v| v.as_array_mut()) {
                    skills_arr.clear();
                }
            }
        }
        rewrite_agent_card_url(&mut card, relay_url);
    }
    crate::Json(card).into_response()
}

async fn handle_relay_mcp(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let target_id = match validate_agent_id(&id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    if extract_bearer(&headers).is_none() {
        return unauthorized_response("unauthorized: missing bearer token");
    }
    let raw_body = match read_body_with_cap(&headers, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    state.wait_for_registering_peer(Some(&target_id)).await;
    let caller = match state
        .authenticate_caller(&headers, &raw_body, Some(&target_id), false, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };

    let Some(agent) = state.store.get_agent(&target_id).await.unwrap_or(None) else {
        return (
            StatusCode::NOT_FOUND,
            crate::Json(json!({ "error": format!("agent `{target_id}` not found") })),
        )
            .into_response();
    };
    if agent.status == "revoked" {
        return (
            StatusCode::FORBIDDEN,
            crate::Json(json!({ "error": format!("peer_revoked: agent `{target_id}` is revoked") })),
        )
            .into_response();
    }

    let rpc_id = serde_json::from_slice::<Value>(&raw_body)
        .ok()
        .and_then(|v| v.get("id").cloned());

    if state.is_agent_online(&target_id).await {
        let verified_actor = if caller.via_hub_static_token {
            Some(caller.actor.clone())
        } else {
            None
        };
        match forward_to_peer(
            &state,
            &target_id,
            "POST",
            "/mcp",
            &headers,
            raw_body,
            Some(caller.caller_id),
            verified_actor,
        )
        .await
        {
            Ok(resp) => return resp,
            Err(reason) => return peer_offline_response(rpc_id, -32010, &reason),
        }
    }

    peer_offline_response(
        rpc_id,
        -32010,
        &format!("agent `{target_id}` is offline; synchronous MCP calls fail fast"),
    )
}

async fn handle_relay_a2a(
    State(state): State<Arc<RelayState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let target_id = match validate_agent_id(&id) {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": e }))).into_response(),
    };
    if extract_bearer(&headers).is_none() {
        return unauthorized_response("unauthorized: missing bearer token");
    }
    let raw_body = match read_body_with_cap(&headers, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    state.wait_for_registering_peer(Some(&target_id)).await;
    let caller = match state
        .authenticate_caller(&headers, &raw_body, Some(&target_id), false, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };

    let Some(agent) = state.store.get_agent(&target_id).await.unwrap_or(None) else {
        return (
            StatusCode::NOT_FOUND,
            crate::Json(json!({ "error": format!("agent `{target_id}` not found") })),
        )
            .into_response();
    };
    if agent.status == "revoked" {
        return (
            StatusCode::FORBIDDEN,
            crate::Json(json!({ "error": format!("peer_revoked: agent `{target_id}` is revoked") })),
        )
            .into_response();
    }

    handle_a2a_for_target(&state, &target_id, None, &caller, &headers, raw_body, false).await
}

async fn handle_a2a_for_target(
    state: &RelayState,
    target_id: &str,
    workspace_id: Option<&str>,
    caller: &AuthenticatedCaller,
    headers: &HeaderMap,
    raw_body: Vec<u8>,
    legacy_mode: bool,
) -> Response {
    state.reap_expired_tasks_and_stale_peers().await;

    let req: Value = match serde_json::from_slice(&raw_body) {
        Ok(v) => v,
        Err(e) => return jsonrpc_err(None, -32700, &format!("Parse error: {e}"), None),
    };
    let Some(obj) = req.as_object() else {
        return jsonrpc_err(None, -32600, "Invalid Request", None);
    };
    let rpc_id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
        return jsonrpc_err(rpc_id, -32600, "Invalid Request: missing `method`", None);
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    let is_send = matches!(method, "SendMessage" | "message/send" | "tasks/send");
    let is_stream = matches!(
        method,
        "SendStreamingMessage" | "message/stream" | "tasks/sendSubscribe"
    );
    let is_get = matches!(method, "GetTask" | "tasks/get");
    let is_cancel = matches!(method, "CancelTask" | "tasks/cancel");

    if !is_send && !is_stream && !is_get && !is_cancel {
        return jsonrpc_err(rpc_id, -32601, &format!("Method not found: {method}"), None);
    }

    let fwd_path = match workspace_id {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };

    if state.is_agent_online(target_id).await {
        let verified_actor = if caller.via_hub_static_token {
            Some(caller.actor.clone())
        } else {
            None
        };
        if let Ok(resp) = forward_to_peer(
            state,
            target_id,
            "POST",
            &fwd_path,
            headers,
            raw_body.clone(),
            Some(caller.caller_id.clone()),
            verified_actor,
        )
        .await
        {
            if is_get || is_cancel {
                let (parts, body) = resp.into_parts();
                if let Ok(bytes) = axum::body::to_bytes(body, MAX_RELAY_BODY_BYTES).await {
                    let is_not_found = serde_json::from_slice::<Value>(&bytes)
                        .ok()
                        .and_then(|v| v.pointer("/error/code").and_then(|c| c.as_i64()))
                        == Some(-32001);
                    if is_not_found {
                        if let Some(tid) = extract_task_id(&params) {
                            if is_get {
                                return handle_offline_get_task(
                                    state,
                                    target_id,
                                    &caller.caller_id,
                                    rpc_id,
                                    &tid,
                                    legacy_mode,
                                )
                                .await;
                            }
                            return handle_offline_cancel_task(
                                state,
                                target_id,
                                &caller.caller_id,
                                rpc_id,
                                &tid,
                                legacy_mode,
                            )
                            .await;
                        }
                    }
                    if is_get {
                        if let Some(tid) = extract_task_id(&params) {
                            if let Ok(Some(snap)) = state.store.get_task_snapshot(target_id, &tid).await {
                                if snap.caller_id == caller.caller_id {
                                    if let Ok(mut resp_val) = serde_json::from_slice::<Value>(&bytes) {
                                        if let Some(res_obj) = resp_val.get_mut("result").and_then(|r| r.as_object_mut()) {
                                            let ltid = snap
                                                .task_json
                                                .pointer("/metadata/localTraceId")
                                                .and_then(|v| v.as_str())
                                                .map(ToString::to_string)
                                                .or_else(|| {
                                                    res_obj
                                                        .get("id")
                                                        .and_then(|v| v.as_str())
                                                        .map(ToString::to_string)
                                                });
                                            if let Some(ltid) = ltid {
                                                let meta = res_obj
                                                    .entry("metadata".to_string())
                                                    .or_insert_with(|| json!({}));
                                                if let Some(m) = meta.as_object_mut() {
                                                    m.entry("localTraceId".to_string())
                                                        .or_insert_with(|| Value::String(ltid));
                                                }
                                                let mut rebuilt = (parts.status, crate::Json(resp_val)).into_response();
                                                *rebuilt.headers_mut() = parts.headers;
                                                rebuilt.headers_mut().remove(header::CONTENT_LENGTH);
                                                return rebuilt;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let mut rebuilt = Response::builder()
                        .status(parts.status)
                        .body(Body::from(bytes))
                        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                    *rebuilt.headers_mut() = parts.headers;
                    rebuilt.headers_mut().remove(header::CONTENT_LENGTH);
                    return rebuilt;
                }
                return payload_too_large_response(false);
            }
            return resp;
        }
    }

    // Target is OFFLINE
    if is_stream {
        let code = if legacy_mode { -32000 } else { -32010 };
        return peer_offline_response(
            rpc_id,
            code,
            &format!("agent `{target_id}` is offline"),
        );
    }

    if is_get {
        let Some(tid) = extract_task_id(&params) else {
            return jsonrpc_err(rpc_id, -32602, "Invalid params: missing `id` / `taskId`", None);
        };
        return handle_offline_get_task(
            state,
            target_id,
            &caller.caller_id,
            rpc_id,
            &tid,
            legacy_mode,
        )
        .await;
    }

    if is_cancel {
        let Some(tid) = extract_task_id(&params) else {
            return jsonrpc_err(rpc_id, -32602, "Invalid params: missing `id` / `taskId`", None);
        };
        return handle_offline_cancel_task(
            state,
            target_id,
            &caller.caller_id,
            rpc_id,
            &tid,
            legacy_mode,
        )
        .await;
    }

    // SendMessage offline queue
    handle_offline_send_message(
        state,
        target_id,
        workspace_id,
        caller,
        rpc_id,
        &params,
        &raw_body,
        legacy_mode,
    )
    .await
}

fn extract_task_id(params: &Value) -> Option<String> {
    [
        params.get("id"),
        params.pointer("/message/taskId"),
        params.get("taskId"),
        params.pointer("/message/task_id"),
        params.get("task_id"),
    ]
    .into_iter()
    .flatten()
    .find_map(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string)
}

fn extract_send_task_id(params: &Value) -> Result<Option<String>, String> {
    let p_id = params
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let m_id = params
        .pointer("/message/taskId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(a), Some(b)) = (p_id, m_id) {
        if a != b {
            return Err("conflicting `params.id` and `params.message.taskId`".to_string());
        }
    }
    let chosen = p_id
        .or(m_id)
        .or_else(|| {
            params
                .get("taskId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            params
                .get("task_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    if let Some(tid) = chosen {
        if tid.len() > 128
            || !tid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
        {
            return Err("invalid task_id format".to_string());
        }
        return Ok(Some(tid.to_string()));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
async fn handle_offline_send_message(
    state: &RelayState,
    target_id: &str,
    workspace_id: Option<&str>,
    caller: &AuthenticatedCaller,
    rpc_id: Option<Value>,
    params: &Value,
    raw_body: &[u8],
    legacy_mode: bool,
) -> Response {
    if legacy_mode {
        let cats = state.latest_catalogs.read().await;
        if let Some(cat) = cats.get(target_id) {
            if let Some(ws) = workspace_id {
                if !cat.workspace_ids.is_empty() && !cat.workspace_ids.iter().any(|w| w == ws) {
                    return (
                        StatusCode::NOT_FOUND,
                        crate::Json(json!({ "error": format!("workspace `{ws}` not found") })),
                    )
                        .into_response();
                }
            }
            if let Some(sname) = extract_skill_name(params) {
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
                            && (wf.exposed_name == sname
                                || wf.workflow_name == sname
                                || dot == sname
                                || slash == sname)
                    })
                    .collect();
                if matches.is_empty() {
                    return jsonrpc_err(
                        rpc_id,
                        -32004,
                        &format!("not_found: published workflow `{sname}` not found"),
                        Some(json!({ "http_status": 404 })),
                    );
                }
                if matches.len() > 1 {
                    return jsonrpc_err(
                        rpc_id,
                        -32602,
                        &format!("ambiguous published workflow `{sname}` across multiple workspaces"),
                        Some(json!({ "http_status": 400 })),
                    );
                }
                let wf = matches[0];
                let resolved = catalog_actor_for_workspace(cat, &wf.workspace_id, &caller.actor);
                if let Err(acl_err) = check_actor_allowed(&wf.allowed_actors, &resolved) {
                    return jsonrpc_err(
                        rpc_id,
                        -32003,
                        &format!("forbidden: {acl_err}"),
                        Some(json!({ "http_status": 403 })),
                    );
                }
            } else {
                match filter_catalog_workflows_for_caller(cat, workspace_id, &caller.actor) {
                    Ok(p) if p.is_empty() => {
                        return jsonrpc_err(
                            rpc_id,
                            -32004,
                            "not_found: no permitted published workflows available",
                            Some(json!({ "http_status": 404 })),
                        );
                    }
                    Ok(p) if p.len() > 1 => {
                        return jsonrpc_err(
                            rpc_id,
                            -32602,
                            "Invalid params: multiple published workflows available; specify `skillId` or `workflow`",
                            Some(json!({ "http_status": 400 })),
                        );
                    }
                    Err((st, msg)) => {
                        return (st, crate::Json(json!({ "error": msg }))).into_response();
                    }
                    Ok(_) => {}
                }
            }
        }
    }

    let task_id = match extract_send_task_id(params) {
        Ok(Some(tid)) => tid,
        Ok(None) => format!("tsk_{}", uuid::Uuid::new_v4().simple()),
        Err(msg) => return jsonrpc_err(rpc_id, -32602, &format!("Invalid params: {msg}"), None),
    };
    let context_id = extract_context_id(params);
    let now_ms = state.now_ms();
    let now_secs = now_ms.div_euclid(1000);
    let ttl_ms = state.config.task_ttl_ms.max(50) as i64;
    let exp_ms = now_ms.saturating_add(ttl_ms);
    let exp_secs = now_secs.saturating_add((ttl_ms / 1000).max(1));
    let now_iso = state.now_iso();

    let task_json = json!({
        "id": task_id,
        "contextId": context_id,
        "sessionId": context_id,
        "kind": "task",
        "status": {
            "state": "submitted",
            "timestamp": now_iso
        },
        "artifacts": [],
        "metadata": {
            "queuedOffline": true,
            "targetAgentId": target_id
        }
    });

    let payload_str = String::from_utf8_lossy(raw_body).to_string();
    let verified_actor = if caller.via_hub_static_token {
        Some(&caller.actor)
    } else {
        None
    };

    match state
        .store
        .enqueue_offline_task(
            &task_id,
            target_id,
            &caller.caller_id,
            &caller.auth_header,
            &payload_str,
            &task_json,
            now_secs,
            exp_secs,
            exp_ms,
            now_ms,
            workspace_id,
            verified_actor,
        )
        .await
    {
        Ok(EnqueueOfflineResult::Enqueued) => jsonrpc_ok(rpc_id, task_json),
        Ok(EnqueueOfflineResult::DuplicateSameCaller(existing)) => jsonrpc_ok(rpc_id, existing),
        Ok(EnqueueOfflineResult::CallerConflict) => jsonrpc_err(
            rpc_id,
            -32003,
            "forbidden: task_id already exists for a different caller or target",
            Some(json!({ "http_status": 403 })),
        ),
        Err(e) => jsonrpc_err(rpc_id, -32603, &format!("Internal error: {e}"), None),
    }
}

async fn handle_offline_get_task(
    state: &RelayState,
    target_id: &str,
    caller_id: &str,
    rpc_id: Option<Value>,
    task_id: &str,
    legacy_mode: bool,
) -> Response {
    let Some(snap) = state
        .store
        .get_task_snapshot(target_id, task_id)
        .await
        .unwrap_or(None)
    else {
        return jsonrpc_err(
            rpc_id,
            -32001,
            &format!("TaskNotFound: task `{task_id}` not found"),
            Some(json!({ "http_status": 404 })),
        );
    };

    if snap.caller_id != caller_id {
        if legacy_mode {
            return jsonrpc_err(
                rpc_id,
                -32003,
                &format!("forbidden: caller `{caller_id}` does not own task `{task_id}`"),
                Some(json!({ "http_status": 403 })),
            );
        }
        return jsonrpc_err(
            rpc_id,
            -32001,
            &format!("TaskNotFound: task `{task_id}` not found"),
            Some(json!({ "http_status": 404 })),
        );
    }

    let now_ms = state.now_ms();
    if snap.state == "expired" || (snap.expires_at_ms > 0 && now_ms >= snap.expires_at_ms && snap.state == "submitted") {
        return jsonrpc_err(
            rpc_id,
            -32001,
            &format!("TaskNotFound: task `{task_id}` expired in relay inbox after TTL"),
            Some(json!({ "code": "inbox_expired", "expired": true, "http_status": 404 })),
        );
    }

    jsonrpc_ok(rpc_id, snap.task_json)
}

async fn handle_offline_cancel_task(
    state: &RelayState,
    target_id: &str,
    caller_id: &str,
    rpc_id: Option<Value>,
    task_id: &str,
    legacy_mode: bool,
) -> Response {
    let Some(snap) = state
        .store
        .get_task_snapshot(target_id, task_id)
        .await
        .unwrap_or(None)
    else {
        return jsonrpc_err(
            rpc_id,
            -32001,
            &format!("TaskNotFound: task `{task_id}` not found"),
            Some(json!({ "http_status": 404 })),
        );
    };

    if snap.caller_id != caller_id {
        if legacy_mode {
            return jsonrpc_err(
                rpc_id,
                -32003,
                &format!("forbidden: caller `{caller_id}` does not own task `{task_id}`"),
                Some(json!({ "http_status": 403 })),
            );
        }
        return jsonrpc_err(
            rpc_id,
            -32001,
            &format!("TaskNotFound: task `{task_id}` not found"),
            Some(json!({ "http_status": 404 })),
        );
    }

    if is_terminal_state_str(&snap.state) {
        return jsonrpc_err(
            rpc_id,
            -32002,
            &format!("task_not_cancelable: task `{task_id}` is already terminal"),
            Some(json!({ "http_status": 409 })),
        );
    }

    if let Ok(Some(canceled_json)) = state
        .store
        .cancel_pending_task(
            target_id,
            task_id,
            caller_id,
            state.now_ms(),
            &state.now_iso(),
        )
        .await
    {
        return jsonrpc_ok(rpc_id, canceled_json);
    }

    let code = if legacy_mode { -32000 } else { -32010 };
    peer_offline_response(rpc_id, code, &format!("agent `{target_id}` is offline"))
}

// ============================================================================
// Legacy unscoped & workspace-scoped compatibility handlers
// ============================================================================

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
            return Err((StatusCode::NOT_FOUND, format!("workspace `{ws}` not found")));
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

async fn handle_legacy_agent_card_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
) -> Response {
    handle_legacy_agent_card_inner(state, None, headers).await
}

async fn handle_legacy_agent_card_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    handle_legacy_agent_card_inner(state, Some(workspace_id), headers).await
}

async fn handle_legacy_agent_card_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
) -> Response {
    state.wait_for_registering_peer(None).await;
    let target_id = state.resolve_legacy_target_id().await;
    let caller = match state
        .authenticate_caller(&headers, b"", Some(&target_id), true, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };
    let path = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/.well-known/agent.json"),
        None => "/.well-known/agent.json".to_string(),
    };
    if state.is_agent_online(&target_id).await {
        let verified_actor = if caller.via_hub_static_token {
            Some(caller.actor.clone())
        } else {
            None
        };
        if let Ok(resp) = forward_to_peer(
            &state,
            &target_id,
            "GET",
            &path,
            &headers,
            Vec::new(),
            Some(caller.caller_id.clone()),
            verified_actor,
        )
        .await
        {
            return resp;
        }
    }

    let cat = state
        .latest_catalogs
        .read()
        .await
        .get(&target_id)
        .cloned()
        .unwrap_or_default();
    let permitted = match filter_catalog_workflows_for_caller(
        &cat,
        workspace_id.as_deref(),
        &caller.actor,
    ) {
        Ok(list) => list,
        Err((st, msg)) => return (st, crate::Json(json!({ "error": msg }))).into_response(),
    };

    let suffix = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };
    let hub_base = rewrite_hub_base_url(&state, &headers).await;
    let url = format!("{hub_base}{suffix}");

    let skills: Vec<AgentCardSkill> = permitted
        .into_iter()
        .map(|w| AgentCardSkill {
            id: w.exposed_name.clone(),
            name: w.title.clone().unwrap_or_else(|| w.workflow_name.clone()),
            description: w.description.clone(),
            can_pause_for_operator: w.can_pause_for_operator,
            has_conversation: w.has_conversation,
            input_schema: w.input_schema.clone(),
            output_schema: w.output_schema.clone(),
        })
        .collect();
    let name = state
        .config
        .agent_name
        .clone()
        .or(cat.agent_name)
        .unwrap_or_else(|| "Marklet Relay".to_string());
    let description = state
        .config
        .agent_description
        .clone()
        .or(cat.agent_description)
        .unwrap_or_else(|| "Marklet Store-and-Forward Relay".to_string());
    let version = state
        .config
        .agent_version
        .clone()
        .or(cat.agent_version)
        .unwrap_or_else(|| marklet_core::engine_version().to_string());

    crate::Json(build_agent_card(&AgentCardSpec {
        name: &name,
        description: &description,
        version: &version,
        url: Some(&url),
        skills: &skills,
    }))
    .into_response()
}

async fn handle_legacy_mcp_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_legacy_mcp_inner(state, None, headers, body).await
}

async fn handle_legacy_mcp_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_legacy_mcp_inner(state, Some(workspace_id), headers, body).await
}

async fn handle_legacy_mcp_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if extract_bearer(&headers).is_none() {
        return unauthorized_response("unauthorized: missing bearer token");
    }
    let raw_body = match read_body_with_cap(&headers, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    state.wait_for_registering_peer(None).await;
    let target_id = state.resolve_legacy_target_id().await;
    let caller = match state
        .authenticate_caller(&headers, &raw_body, Some(&target_id), false, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };
    let path = match workspace_id.as_deref() {
        Some(ws) => format!("/workspaces/{ws}/mcp"),
        None => "/mcp".to_string(),
    };
    let rpc_id = serde_json::from_slice::<Value>(&raw_body)
        .ok()
        .and_then(|v| v.get("id").cloned());

    if state.is_agent_online(&target_id).await {
        let verified_actor = if caller.via_hub_static_token {
            Some(caller.actor.clone())
        } else {
            None
        };
        match forward_to_peer(
            &state,
            &target_id,
            "POST",
            &path,
            &headers,
            raw_body,
            Some(caller.caller_id),
            verified_actor,
        )
        .await
        {
            Ok(resp) => return resp,
            Err(reason) => return peer_offline_response(rpc_id, -32000, &reason),
        }
    }

    let req_val = serde_json::from_slice::<Value>(&raw_body).ok();
    let method = req_val
        .as_ref()
        .and_then(|v| v.get("method"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if method == "tools/list" {
        if let Some(cat) = state.latest_catalogs.read().await.get(&target_id) {
            match filter_catalog_workflows_for_caller(cat, workspace_id.as_deref(), &caller.actor)
            {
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
                    return jsonrpc_ok(rpc_id, json!({ "tools": tools }));
                }
                Err((st, msg)) => {
                    return (st, crate::Json(json!({ "error": msg }))).into_response();
                }
            }
        }
    }

    peer_offline_response(
        rpc_id,
        -32000,
        "local workbench daemon is offline; synchronous MCP calls cannot be queued",
    )
}

async fn handle_legacy_a2a_unscoped(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_legacy_a2a_inner(state, None, headers, body).await
}

async fn handle_legacy_a2a_scoped(
    State(state): State<Arc<RelayState>>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_legacy_a2a_inner(state, Some(workspace_id), headers, body).await
}

async fn handle_legacy_a2a_inner(
    state: Arc<RelayState>,
    workspace_id: Option<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if extract_bearer(&headers).is_none() {
        return unauthorized_response("unauthorized: missing bearer token");
    }
    let raw_body = match read_body_with_cap(&headers, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    state.wait_for_registering_peer(None).await;
    let target_id = state.resolve_legacy_target_id().await;
    let caller = match state
        .authenticate_caller(&headers, &raw_body, Some(&target_id), false, false)
        .await
    {
        Ok(c) => c,
        Err(msg) => return unauthorized_response(&msg),
    };

    handle_a2a_for_target(
        &state,
        &target_id,
        workspace_id.as_deref(),
        &caller,
        &headers,
        raw_body,
        true,
    )
    .await
}
