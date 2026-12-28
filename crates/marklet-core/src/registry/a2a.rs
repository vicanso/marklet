use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::config::gateway::load_gateway_config;
use crate::config::identity::{
    sha256_hex, validate_agent_id, verify_probe_challenge, IdentityAuthority, PkiAgentEntry,
    PkiKeyStatus, ResolvedNodeIdentity,
};
use crate::config::networks::is_lan_url_allowed_for_egress;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::A2aPeerConfig;
use crate::registry::a2a_transport::{
    A2aTransport, ReqwestA2aTransport, TransportBody, TransportFaultKind, TransportMethod,
    TransportProfile, TransportRequest, TransportResponse,
};
use crate::registry::connections::resolve_connection_secret_str;
use crate::registry::ToolExecOutcome;

pub const A2A_METADATA_CACHE_TTL_SECS: u64 = 60;
pub const A2A_ROUTE_CACHE_TTL_SECS: u64 = 60;
pub const LAN_PROBE_CONNECT_TIMEOUT_MS: u64 = 200;
pub const LAN_PROBE_TOTAL_TIMEOUT_MS: u64 = 250;
pub const MAX_RELAY_BODY_BYTES: usize = 921_600;
pub const MAX_A2A_WAIT_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
pub const A2A_RPC_NOT_FOUND_CODE: i64 = -32001;
const MIN_POLL_INTERVAL_MS: u64 = 500;
const MAX_POLL_INTERVAL_MS: u64 = 5_000;

/// Derive the deterministic idempotent A2A `task_id` for a workflow step / LLM tool call.
pub fn derive_deterministic_a2a_task_id(trace_id: &str, call_position: &str) -> String {
    let digest = sha256_hex(format!("{trace_id}:{call_position}").as_bytes());
    format!("tsk_{}", &digest[..32])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum A2aPeerState {
    Connected,
    Connecting,
    Offline,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aSkillSummary {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub side_effect: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aPeerStatus {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_url: Option<String>,
    pub state: A2aPeerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub tool_count: usize,
    #[serde(default)]
    pub skills: Vec<A2aSkillSummary>,
    pub last_updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum A2aRegisteredToolKind {
    Skill { skill_id: String },
    SendTask,
    GetTask,
    CancelTask,
}

#[derive(Debug, Clone)]
pub struct A2aDiscoveredTool {
    pub tool_name: String,
    pub kind: A2aRegisteredToolKind,
    pub description: String,
    pub parameters_schema: Value,
    pub output_schema: Option<Value>,
    pub side_effect: bool,
    pub requires_approval: bool,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
}

#[derive(Debug, Clone)]
pub struct TargetAgentMetadata {
    pub agent_id: String,
    pub public_key: String,
    pub egress_hash: Option<String>,
    pub lan_urls: Vec<String>,
    pub card: Option<Value>,
    pub status: PkiKeyStatus,
    pub online: Option<bool>,
    pub hub_base: Option<String>,
    pub hub_token: Option<String>,
}

#[derive(Debug, Clone)]
struct CachedTargetMetadata {
    meta: TargetAgentMetadata,
    fetched_at: Instant,
    identity_epoch: u64,
}

#[derive(Debug, Clone)]
pub enum VerifiedEndpoint {
    VerifiedLan {
        origin: String,
        rpc_url: String,
        card: Option<Value>,
    },
    HubRelay {
        hub_base: String,
        relay_url: String,
    },
    DirectExternal {
        rpc_url: String,
        card: Option<Value>,
    },
}

impl VerifiedEndpoint {
    pub fn transport_label(&self) -> &'static str {
        match self {
            VerifiedEndpoint::VerifiedLan { .. } => "lan",
            VerifiedEndpoint::HubRelay { .. } => "hub",
            VerifiedEndpoint::DirectExternal { .. } => "direct",
        }
    }
}

#[derive(Debug, Clone)]
struct CachedRoute {
    endpoint: VerifiedEndpoint,
    cached_at: Instant,
    identity_epoch: u64,
}

#[derive(Debug, Clone)]
pub struct A2aTransportError {
    pub message: String,
    pub code: Option<i64>,
    pub http_status: Option<u16>,
    pub from_verified_peer: bool,
}

impl A2aTransportError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            http_status: None,
            from_verified_peer: false,
        }
    }

    pub fn is_task_not_found(&self) -> bool {
        if self.code == Some(A2A_RPC_NOT_FOUND_CODE) {
            return true;
        }
        let lower = self.message.to_ascii_lowercase();
        lower.contains("-32001")
            || lower.contains("task_not_found")
            || (lower.contains("task") && lower.contains("not found"))
    }
}

impl std::fmt::Display for A2aTransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

#[derive(Debug, Deserialize)]
struct HubAgentResponse {
    agent_id: String,
    public_key: String,
    status: String,
    #[serde(default)]
    egress_hash: Option<String>,
    #[serde(default)]
    lan_urls: Vec<String>,
    #[serde(default)]
    card: Option<Value>,
    #[serde(default)]
    online: Option<bool>,
    #[serde(default)]
    updated_at: Option<i64>,
    #[serde(default)]
    caller_egress_hash: Option<String>,
}

#[derive(Debug, Clone)]
struct ResolvedHubTarget {
    url: String,
    token: Option<String>,
}

/// Shared hybrid A2A transport client handling PKI metadata resolution, egress
/// pre-filtering, identity-verified 200ms LAN probes, Hub relay fallback, and
/// streaming/polling task lifecycles.
pub struct HybridA2AClient {
    authority: Arc<IdentityAuthority>,
    transport: Arc<dyn A2aTransport>,
    metadata_cache: RwLock<HashMap<String, CachedTargetMetadata>>,
    route_cache: RwLock<HashMap<String, CachedRoute>>,
}

impl HybridA2AClient {
    pub fn new(authority: Arc<IdentityAuthority>, transport: Arc<dyn A2aTransport>) -> Arc<Self> {
        Arc::new(Self {
            authority,
            transport,
            metadata_cache: RwLock::new(HashMap::new()),
            route_cache: RwLock::new(HashMap::new()),
        })
    }

    pub fn with_authority(authority: Arc<IdentityAuthority>) -> Arc<Self> {
        let transport = authority.transport().clone();
        Self::new(authority, transport)
    }

    pub fn from_home(marklet_home: PathBuf) -> Arc<Self> {
        let transport: Arc<dyn A2aTransport> = Arc::new(ReqwestA2aTransport::new());
        let authority = IdentityAuthority::with_transport(marklet_home, transport.clone());
        Self::new(authority, transport)
    }

    pub fn authority(&self) -> &Arc<IdentityAuthority> {
        &self.authority
    }

    pub async fn invalidate_agent(&self, agent_id: &str) {
        let suffix = format!("::{agent_id}");
        let prefix = format!("{agent_id}::");
        self.metadata_cache
            .write()
            .await
            .retain(|k, _| !k.ends_with(&suffix));
        self.route_cache
            .write()
            .await
            .retain(|k, _| !k.starts_with(&prefix) && k != agent_id);
    }

    pub async fn clear_caches(&self) {
        self.metadata_cache.write().await.clear();
        self.route_cache.write().await.clear();
    }

    async fn resolve_hub_config(&self, hub_override: Option<&str>) -> Option<ResolvedHubTarget> {
        let (gw_cfg, _) = load_gateway_config(self.authority.marklet_home()).unwrap_or_default();
        let configured = gw_cfg.effective_hub().and_then(|c| {
            let url = c
                .url
                .as_deref()
                .map(str::trim)
                .map(|s| s.trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())?;
            Some(ResolvedHubTarget {
                url,
                token: c.token.filter(|t| !t.trim().is_empty()),
            })
        });
        if let Some(raw_override) = hub_override.map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = raw_override.trim_end_matches('/').to_string();
            let same_base = configured.as_ref().is_some_and(|c| c.url == normalized);
            return Some(ResolvedHubTarget {
                url: normalized,
                token: if same_base {
                    configured.and_then(|c| c.token)
                } else {
                    None
                },
            });
        }
        configured
    }

    /// Resolve target agent metadata (`lan_urls`, `public_key`, `egress_hash`, `card`)
    /// from Hub `GET /agents/{id}` with a 60s cache, falling back to `<marklet_home>/cache/pki_directory.json`
    /// when the Hub is unreachable or unconfigured.
    pub async fn resolve_target_metadata(
        &self,
        raw_agent_id: &str,
        hub_override: Option<&str>,
        force_refresh: bool,
    ) -> Result<TargetAgentMetadata, A2aTransportError> {
        let target_id = validate_agent_id(raw_agent_id)
            .map_err(|e| A2aTransportError::new(format!("Invalid A2A peer agent_id: {e}")))?;
        let auth_snap = self.authority.snapshot();
        if auth_snap
            .pki
            .agents
            .get(&target_id)
            .is_some_and(|e| e.status == PkiKeyStatus::Revoked)
        {
            return Err(A2aTransportError::new(format!(
                "peer_revoked: agent `{target_id}` is revoked"
            )));
        }

        let hub = self.resolve_hub_config(hub_override).await;
        let hub_key = hub.as_ref().map(|h| h.url.clone()).unwrap_or_default();
        let cache_key = format!("{hub_key}::{target_id}");

        if !force_refresh {
            let guard = self.metadata_cache.read().await;
            if let Some(cached) = guard.get(&cache_key) {
                if cached.identity_epoch == auth_snap.identity_epoch
                    && cached.fetched_at.elapsed() < Duration::from_secs(A2A_METADATA_CACHE_TTL_SECS)
                {
                    if cached.meta.status == PkiKeyStatus::Revoked {
                        return Err(A2aTransportError::new(format!(
                            "peer_revoked: agent `{target_id}` is revoked"
                        )));
                    }
                    return Ok(cached.meta.clone());
                }
            }
        }

        let resolved_id = self
            .authority
            .resolve_identity(None)
            .await
            .map_err(|e| A2aTransportError::new(format!("Failed to load node identity: {e}")))?;
        let mut hub_fetch_error: Option<String> = None;

        if let Some(ref hub_cfg) = hub {
            let hub_base = hub_cfg.url.as_str();
            let endpoint = format!("{hub_base}/agents/{target_id}");
            let mut headers = Vec::new();
            if let Ok(jwt) = resolved_id.sign_request_jwt(&target_id, b"") {
                headers.push(("authorization".to_string(), format!("Bearer {jwt}")));
            } else if let Some(tok) = hub_cfg.token.as_deref() {
                headers.push(("authorization".to_string(), format!("Bearer {tok}")));
            }

            let resp_res = self
                .transport
                .exchange(TransportRequest {
                    profile: TransportProfile::Hub,
                    method: TransportMethod::Get,
                    url: endpoint.clone(),
                    headers,
                    body: Vec::new(),
                    timeout: Duration::from_secs(8),
                    stream_sse: false,
                })
                .await;

            match resp_res {
                Ok(mut resp) => {
                    if resp.status == 401 {
                        if let Some(tok) = hub_cfg.token.as_deref() {
                            if let Ok(retry_resp) = self
                                .transport
                                .exchange(TransportRequest {
                                    profile: TransportProfile::Hub,
                                    method: TransportMethod::Get,
                                    url: endpoint.clone(),
                                    headers: vec![(
                                        "authorization".to_string(),
                                        format!("Bearer {tok}"),
                                    )],
                                    body: Vec::new(),
                                    timeout: Duration::from_secs(8),
                                    stream_sse: false,
                                })
                                .await
                            {
                                resp = retry_resp;
                            }
                        }
                    }

                    let status = resp.status;
                    if resp.is_success() {
                        let bytes = resp.into_bytes().await.map_err(|e| {
                            A2aTransportError::new(format!("Hub /agents/{target_id} read error: {e}"))
                        })?;
                        match serde_json::from_slice::<HubAgentResponse>(&bytes) {
                            Ok(body) => {
                                if let Some(caller_hash) = body.caller_egress_hash.clone() {
                                    self.authority.set_self_egress_hash(Some(caller_hash));
                                }
                                let key_status = if body.status.eq_ignore_ascii_case("revoked") {
                                    let _ = self
                                        .authority
                                        .revoke_pki_entry(&body.agent_id, body.updated_at)
                                        .await;
                                    PkiKeyStatus::Revoked
                                } else {
                                    let _ = self
                                        .authority
                                        .upsert_pki_entry(PkiAgentEntry {
                                            agent_id: body.agent_id.clone(),
                                            public_key: body.public_key.clone(),
                                            status: PkiKeyStatus::Active,
                                            display_name: None,
                                            lan_urls: body.lan_urls.clone(),
                                            egress_hash: body.egress_hash.clone(),
                                            updated_at: body.updated_at,
                                            revoked_at: None,
                                        })
                                        .await;
                                    PkiKeyStatus::Active
                                };

                                let meta = TargetAgentMetadata {
                                    agent_id: body.agent_id,
                                    public_key: body.public_key,
                                    egress_hash: body.egress_hash,
                                    lan_urls: body.lan_urls,
                                    card: body.card,
                                    status: key_status,
                                    online: body.online,
                                    hub_base: Some(hub_base.to_string()),
                                    hub_token: hub_cfg.token.clone(),
                                };
                                self.metadata_cache.write().await.insert(
                                    cache_key.clone(),
                                    CachedTargetMetadata {
                                        meta: meta.clone(),
                                        fetched_at: Instant::now(),
                                        identity_epoch: resolved_id.identity_epoch(),
                                    },
                                );
                                if meta.status == PkiKeyStatus::Revoked {
                                    return Err(A2aTransportError::new(format!(
                                        "peer_revoked: agent `{target_id}` is revoked"
                                    )));
                                }
                                return Ok(meta);
                            }
                            Err(e) => {
                                hub_fetch_error = Some(format!("invalid Hub /agents/{target_id} JSON: {e}"));
                            }
                        }
                    } else if status == 403 {
                        let bytes = resp.into_bytes().await.unwrap_or_default();
                        let msg = String::from_utf8_lossy(&bytes).to_string();
                        if msg.contains("revoked") {
                            let _ = self.authority.revoke_pki_entry(&target_id, None).await;
                            return Err(A2aTransportError::new(format!(
                                "peer_revoked: agent `{target_id}` is revoked"
                            )));
                        }
                        hub_fetch_error = Some(format!("Hub /agents/{target_id} returned {status}: {msg}"));
                    } else {
                        let bytes = resp.into_bytes().await.unwrap_or_default();
                        let msg = String::from_utf8_lossy(&bytes).to_string();
                        hub_fetch_error = Some(format!("Hub /agents/{target_id} returned {status}: {msg}"));
                    }
                }
                Err(e) => {
                    hub_fetch_error = Some(format!("Hub unreachable: {e}"));
                }
            }
        }

        // Fall back to local `<marklet_home>/cache/pki_directory.json`.
        let pki = self.authority.pki_directory().await;
        if let Some(entry) = pki.agents.get(&target_id) {
            if entry.status == PkiKeyStatus::Revoked {
                return Err(A2aTransportError::new(format!(
                    "peer_revoked: agent `{target_id}` is revoked in local PKI directory"
                )));
            }
            let meta = TargetAgentMetadata {
                agent_id: entry.agent_id.clone(),
                public_key: entry.public_key.clone(),
                egress_hash: entry.egress_hash.clone(),
                lan_urls: entry.lan_urls.clone(),
                card: None,
                status: entry.status,
                online: None,
                hub_base: hub.as_ref().map(|h| h.url.clone()),
                hub_token: hub.as_ref().and_then(|h| h.token.clone()),
            };
            self.metadata_cache.write().await.insert(
                cache_key,
                CachedTargetMetadata {
                    meta: meta.clone(),
                    fetched_at: Instant::now(),
                    identity_epoch: resolved_id.identity_epoch(),
                },
            );
            return Ok(meta);
        }

        let detail = hub_fetch_error
            .map(|e| format!(" ({e})"))
            .unwrap_or_else(|| " (Hub is not configured and agent is absent from local PKI cache)".to_string());
        Err(A2aTransportError::new(format!(
            "Failed to resolve A2A peer `{target_id}`{detail}"
        )))
    }

    async fn probe_lan_origin(
        &self,
        raw_url: &str,
        target_id: &str,
        public_key_b64: &str,
        resolved_id: &ResolvedNodeIdentity,
    ) -> Result<(String, Value), String> {
        let origin = origin_from_url(raw_url)?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let probe_url = format!("{origin}/.well-known/agent-card.json?challenge={nonce}");
        let jwt = resolved_id
            .sign_request_jwt(target_id, b"")
            .map_err(|e| format!("JWT signing failed: {e}"))?;

        let resp = self
            .transport
            .exchange(TransportRequest {
                profile: TransportProfile::LanProbe,
                method: TransportMethod::Get,
                url: probe_url,
                headers: vec![("authorization".to_string(), format!("Bearer {jwt}"))],
                body: Vec::new(),
                timeout: Duration::from_millis(LAN_PROBE_TOTAL_TIMEOUT_MS),
                stream_sse: false,
            })
            .await
            .map_err(|e| format!("LAN probe error for {origin}: {e}"))?;

        if !resp.is_success() {
            return Err(format!("LAN probe HTTP {} for {origin}", resp.status));
        }

        let content_type = resp
            .header("content-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        if !content_type.is_empty() && !content_type.contains("json") {
            return Err(format!(
                "LAN probe returned non-JSON Content-Type `{content_type}` for {origin}"
            ));
        }

        if let Some(hdr_agent_id) = resp
            .header("x-marklet-agent-id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if hdr_agent_id != target_id {
                return Err(format!(
                    "LAN probe agent_id mismatch for {origin}: expected `{target_id}`, got `{hdr_agent_id}`"
                ));
            }
        }

        let sig_b64 = resp
            .header("x-marklet-probe-signature")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("LAN probe missing X-Marklet-Probe-Signature from {origin}"))?
            .to_string();

        let body_bytes = resp
            .into_bytes()
            .await
            .map_err(|e| format!("LAN probe body read error for {origin}: {e}"))?;
        let card: Value = serde_json::from_slice(&body_bytes)
            .map_err(|e| format!("LAN probe returned non-JSON body from {origin}: {e}"))?;

        verify_probe_challenge(public_key_b64, target_id, &nonce, &sig_b64)
            .map_err(|e| format!("LAN probe signature verification failed for {origin}: {e}"))?;

        let rpc_url = rpc_url_from_origin_and_card(&origin, Some(raw_url), Some(&card));
        Ok((rpc_url, card))
    }

    async fn resolve_verified_route_and_card(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        force_refresh: bool,
    ) -> Result<(VerifiedEndpoint, Option<Value>, Option<bool>), A2aTransportError> {
        let Some(raw_agent_id) = peer.agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        else {
            let raw_url = peer
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    A2aTransportError::new(format!(
                        "A2A peer `{}` requires `agent_id` or `url`",
                        peer.name
                    ))
                })?;
            return self
                .resolve_external_route_and_card(peer, raw_url, resolved_auth_token, force_refresh)
                .await;
        };

        let target_id = validate_agent_id(raw_agent_id)
            .map_err(|e| A2aTransportError::new(format!("Invalid peer agent_id: {e}")))?;
        let meta = self
            .resolve_target_metadata(&target_id, peer.hub_url.as_deref(), force_refresh)
            .await?;

        let auth_snap = self.authority.snapshot();
        if auth_snap
            .pki
            .agents
            .get(&target_id)
            .is_some_and(|e| e.status == PkiKeyStatus::Revoked)
        {
            return Err(A2aTransportError::new(format!(
                "peer_revoked: agent `{target_id}` is revoked"
            )));
        }

        let route_key = route_cache_key(&target_id, peer.url.as_deref());
        if !force_refresh {
            let guard = self.route_cache.read().await;
            if let Some(cached) = guard.get(&route_key) {
                if cached.identity_epoch == auth_snap.identity_epoch
                    && cached.cached_at.elapsed() < Duration::from_secs(A2A_ROUTE_CACHE_TTL_SECS)
                {
                    let cached_card = match &cached.endpoint {
                        VerifiedEndpoint::VerifiedLan { card, .. } => {
                            card.clone().or_else(|| meta.card.clone())
                        }
                        VerifiedEndpoint::HubRelay { .. } => meta.card.clone(),
                        VerifiedEndpoint::DirectExternal { card, .. } => card.clone(),
                    };
                    return Ok((cached.endpoint.clone(), cached_card, meta.online));
                }
            }
        }

        let resolved_id = self
            .authority
            .resolve_identity(None)
            .await
            .map_err(|e| A2aTransportError::new(format!("Failed to load node identity: {e}")))?;
        let self_egress = self.authority.snapshot().self_egress_hash;
        let same_egress = match (self_egress.as_deref(), meta.egress_hash.as_deref()) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };

        let mut candidates: Vec<String> = Vec::new();
        let mut seen_origins: HashSet<String> = HashSet::new();
        for lan_url in &meta.lan_urls {
            if is_lan_url_allowed_for_egress(lan_url, same_egress) {
                if let Ok(origin) = origin_from_url(lan_url) {
                    if seen_origins.insert(origin) {
                        candidates.push(lan_url.clone());
                    }
                }
            }
        }
        // Explicit `peer.url` is always probed (bypasses RFC1918 egress pre-filter).
        if let Some(explicit_url) = peer.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(origin) = origin_from_url(explicit_url) {
                if seen_origins.insert(origin) {
                    candidates.push(explicit_url.to_string());
                }
            }
        }

        let mut probe_failures = Vec::new();
        for cand in &candidates {
            match self
                .probe_lan_origin(cand, &target_id, &meta.public_key, &resolved_id)
                .await
            {
                Ok((rpc_url, card)) => {
                    let origin = origin_from_url(cand).unwrap_or_else(|_| cand.clone());
                    let endpoint = VerifiedEndpoint::VerifiedLan {
                        origin,
                        rpc_url,
                        card: Some(card.clone()),
                    };
                    self.route_cache.write().await.insert(
                        route_key,
                        CachedRoute {
                            endpoint: endpoint.clone(),
                            cached_at: Instant::now(),
                            identity_epoch: resolved_id.identity_epoch(),
                        },
                    );
                    return Ok((endpoint, Some(card), Some(true)));
                }
                Err(err) => probe_failures.push(err),
            }
        }

        // Probe failed or skipped; fall back cleanly to Hub `/relay/{target_id}`.
        if let Some(hub_base) = meta.hub_base.as_deref() {
            let hub_base_trimmed = hub_base.trim_end_matches('/');
            let relay_url = format!("{hub_base_trimmed}/relay/{target_id}");
            let endpoint = VerifiedEndpoint::HubRelay {
                hub_base: hub_base_trimmed.to_string(),
                relay_url,
            };

            // If we don't already have the Agent Card cached from `GET /agents/{id}`, fetch via relay.
            let mut resolved_card = meta.card.clone();
            let mut online_flag = meta.online;
            if resolved_card.is_none() || force_refresh {
                let card_url = format!("{hub_base_trimmed}/relay/{target_id}/.well-known/agent-card.json");
                let jwt = resolved_id
                    .sign_request_jwt(&target_id, b"")
                    .map_err(|e| A2aTransportError::new(format!("JWT signing failed: {e}")))?;
                if let Ok(resp) = self
                    .transport
                    .exchange(TransportRequest {
                        profile: TransportProfile::Hub,
                        method: TransportMethod::Get,
                        url: card_url,
                        headers: vec![("authorization".to_string(), format!("Bearer {jwt}"))],
                        body: Vec::new(),
                        timeout: Duration::from_secs(10),
                        stream_sse: false,
                    })
                    .await
                {
                    let st = resp.status;
                    if resp.is_success() {
                        if let Ok(bytes) = resp.into_bytes().await {
                            if let Ok(card) = serde_json::from_slice::<Value>(&bytes) {
                                resolved_card = Some(card);
                                online_flag = Some(true);
                            }
                        }
                    } else if meta.online.is_none() && st == 502 {
                        online_flag = Some(false);
                    }
                }
            }

            if resolved_card.is_some() || meta.online != Some(false) {
                self.route_cache.write().await.insert(
                    route_key,
                    CachedRoute {
                        endpoint: endpoint.clone(),
                        cached_at: Instant::now(),
                        identity_epoch: resolved_id.identity_epoch(),
                    },
                );
            }
            return Ok((endpoint, resolved_card, online_flag));
        }

        let probe_summary = if probe_failures.is_empty() {
            "no reachable LAN URLs".to_string()
        } else {
            probe_failures.join("; ")
        };
        Err(A2aTransportError::new(format!(
            "A2A peer `{}` ({target_id}) unreachable: {probe_summary}, and no Hub is configured",
            peer.name
        )))
    }

    async fn resolve_external_route_and_card(
        &self,
        peer: &A2aPeerConfig,
        raw_url: &str,
        resolved_auth_token: Option<&str>,
        force_refresh: bool,
    ) -> Result<(VerifiedEndpoint, Option<Value>, Option<bool>), A2aTransportError> {
        let origin = origin_from_url(raw_url).map_err(A2aTransportError::new)?;
        let auth_snap = self.authority.snapshot();
        let cache_key = format!("external::{origin}");
        if !force_refresh {
            let guard = self.route_cache.read().await;
            if let Some(cached) = guard.get(&cache_key) {
                if cached.identity_epoch == auth_snap.identity_epoch
                    && cached.cached_at.elapsed() < Duration::from_secs(A2A_ROUTE_CACHE_TTL_SECS)
                {
                    if let VerifiedEndpoint::DirectExternal { card, .. } = &cached.endpoint {
                        return Ok((cached.endpoint.clone(), card.clone(), Some(true)));
                    }
                }
            }
        }

        let card_candidates = [
            format!("{origin}/.well-known/agent-card.json"),
            format!("{origin}/.well-known/agent.json"),
        ];
        let mut last_err = None;
        for card_url in &card_candidates {
            let mut headers = Vec::new();
            if let Some(tok) = resolved_auth_token.map(str::trim).filter(|s| !s.is_empty()) {
                headers.push(("authorization".to_string(), format!("Bearer {tok}")));
            }
            match self
                .transport
                .exchange(TransportRequest {
                    profile: TransportProfile::External,
                    method: TransportMethod::Get,
                    url: card_url.clone(),
                    headers,
                    body: Vec::new(),
                    timeout: Duration::from_secs(10),
                    stream_sse: false,
                })
                .await
            {
                Ok(resp) if resp.is_success() => {
                    let bytes = resp.into_bytes().await.map_err(|e| {
                        A2aTransportError::new(format!(
                            "Failed reading Agent Card from `{}`: {e}",
                            peer.name
                        ))
                    })?;
                    let card: Value = serde_json::from_slice(&bytes).map_err(|e| {
                        A2aTransportError::new(format!(
                            "Invalid Agent Card JSON from `{}`: {e}",
                            peer.name
                        ))
                    })?;
                    let rpc_url = rpc_url_from_origin_and_card(&origin, Some(raw_url), Some(&card));
                    let endpoint = VerifiedEndpoint::DirectExternal {
                        rpc_url,
                        card: Some(card.clone()),
                    };
                    self.route_cache.write().await.insert(
                        cache_key,
                        CachedRoute {
                            endpoint: endpoint.clone(),
                            cached_at: Instant::now(),
                            identity_epoch: auth_snap.identity_epoch,
                        },
                    );
                    return Ok((endpoint, Some(card), Some(true)));
                }
                Ok(resp) if resp.status == 404 => {
                    last_err = Some(format!("{card_url} returned 404"));
                }
                Ok(resp) => {
                    let status = resp.status;
                    let bytes = resp.into_bytes().await.unwrap_or_default();
                    let text = String::from_utf8_lossy(&bytes).to_string();
                    return Err(A2aTransportError {
                        message: format!("External A2A peer `{}` card fetch HTTP {status}: {text}", peer.name),
                        code: None,
                        http_status: Some(status),
                        from_verified_peer: true,
                    });
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                }
            }
        }

        Err(A2aTransportError::new(format!(
            "External A2A peer `{}` unreachable: {}",
            peer.name,
            last_err.unwrap_or_else(|| "card fetch failed".to_string())
        )))
    }

    /// Discover peer connectivity and registered tools (`<peer>.<skill>`,
    /// `<peer>.send_task`, `<peer>.get_task`, `<peer>.cancel_task`).
    pub async fn discover_peer(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        force_refresh: bool,
    ) -> Result<(A2aPeerStatus, Vec<A2aDiscoveredTool>), A2aTransportError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (endpoint, card_opt, online_opt) = self
            .resolve_verified_route_and_card(peer, resolved_auth_token, force_refresh)
            .await?;

        let transport = Some(endpoint.transport_label().to_string());
        let tools = build_peer_tools(peer, card_opt.as_ref());
        let skills = card_opt
            .as_ref()
            .map(|c| extract_skill_summaries(peer, c))
            .unwrap_or_default();

        let (state, error) = if online_opt == Some(false) {
            (
                A2aPeerState::Offline,
                Some("Peer is currently offline on Hub (tasks can still be queued via Hub if supported)".to_string()),
            )
        } else {
            (A2aPeerState::Connected, None)
        };

        let status = A2aPeerStatus {
            name: peer.name.clone(),
            agent_id: peer.agent_id.clone(),
            url: peer.url.clone(),
            hub_url: peer.hub_url.clone(),
            state,
            transport,
            error,
            tool_count: tools.len(),
            skills,
            last_updated_ms: now_ms,
        };
        Ok((status, tools))
    }

    /// Execute a JSON-RPC request against a peer following the strict fallback matrix:
    /// - Probe failures / uncached unreachable LAN endpoints fall back cleanly to Hub `/relay/{id}`.
    /// - Once peer identity is verified via LAN probe or active LAN route cache, any HTTP `4xx`/`5xx`
    ///   or JSON-RPC error is returned directly to the caller and NEVER falls back to Hub.
    async fn send_rpc_json(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        method: &str,
        params: &Value,
        rpc_timeout: Duration,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        let (endpoint, _, _) = self
            .resolve_verified_route_and_card(peer, resolved_auth_token, false)
            .await?;

        let rpc_body = json!({
            "jsonrpc": "2.0",
            "id": format!("rpc_{}", uuid::Uuid::new_v4().simple()),
            "method": method,
            "params": params,
        });
        let body_bytes = serde_json::to_vec(&rpc_body)
            .map_err(|e| A2aTransportError::new(format!("JSON-RPC encode failed: {e}")))?;

        match &endpoint {
            VerifiedEndpoint::VerifiedLan { rpc_url, .. } => {
                match self
                    .post_signed_json_rpc(
                        TransportProfile::LanRpc,
                        rpc_url,
                        peer.agent_id.as_deref(),
                        resolved_auth_token,
                        &body_bytes,
                        rpc_timeout,
                        true,
                    )
                    .await
                {
                    Ok(val) => Ok((val, "lan")),
                    Err(err) => {
                        // Strict rule: if verified LAN peer replied with HTTP status or JSON-RPC
                        // error or timed out mid-call, return directly and NEVER fall back to Hub.
                        if err.from_verified_peer {
                            return Err(err);
                        }
                        // Only if the cached LAN TCP socket failed to connect, evict route cache
                        // and try Hub relay fallback.
                        if let Some(target_id) = peer.agent_id.as_deref() {
                            self.invalidate_route_cache(target_id, peer.url.as_deref()).await;
                            if let Ok(meta) = self
                                .resolve_target_metadata(target_id, peer.hub_url.as_deref(), false)
                                .await
                            {
                                if let Some(hub_base) = meta.hub_base.as_deref() {
                                    let relay_url =
                                        format!("{}/relay/{target_id}", hub_base.trim_end_matches('/'));
                                    self.enforce_relay_size_cap(&body_bytes)?;
                                    let res = self
                                        .post_signed_json_rpc(
                                            TransportProfile::Hub,
                                            &relay_url,
                                            Some(target_id),
                                            resolved_auth_token,
                                            &body_bytes,
                                            rpc_timeout,
                                            true,
                                        )
                                        .await?;
                                    return Ok((res, "hub"));
                                }
                            }
                        }
                        Err(err)
                    }
                }
            }
            VerifiedEndpoint::HubRelay { relay_url, .. } => {
                self.enforce_relay_size_cap(&body_bytes)?;
                let res = self
                    .post_signed_json_rpc(
                        TransportProfile::Hub,
                        relay_url,
                        peer.agent_id.as_deref(),
                        resolved_auth_token,
                        &body_bytes,
                        rpc_timeout,
                        true,
                    )
                    .await?;
                Ok((res, "hub"))
            }
            VerifiedEndpoint::DirectExternal { rpc_url, .. } => {
                let res = self
                    .post_signed_json_rpc(
                        TransportProfile::External,
                        rpc_url,
                        None,
                        resolved_auth_token,
                        &body_bytes,
                        rpc_timeout,
                        true,
                    )
                    .await?;
                Ok((res, "direct"))
            }
        }
    }

    async fn invalidate_route_cache(&self, target_id: &str, explicit_url: Option<&str>) {
        self.route_cache
            .write()
            .await
            .remove(&route_cache_key(target_id, explicit_url));
    }

    fn enforce_relay_size_cap(&self, body_bytes: &[u8]) -> Result<(), A2aTransportError> {
        if body_bytes.len() > MAX_RELAY_BODY_BYTES {
            return Err(A2aTransportError::new(format!(
                "A2A payload ({} bytes) exceeds Hub relay limit ({} bytes / 900 KiB)",
                body_bytes.len(),
                MAX_RELAY_BODY_BYTES
            )));
        }
        Ok(())
    }

    async fn build_rpc_headers(
        &self,
        target_agent_id: Option<&str>,
        resolved_auth_token: Option<&str>,
        body_bytes: &[u8],
        accept_sse: bool,
    ) -> Result<Vec<(String, String)>, A2aTransportError> {
        let mut headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            (
                "accept".to_string(),
                if accept_sse {
                    "text/event-stream, application/json"
                } else {
                    "application/json"
                }
                .to_string(),
            ),
        ];
        if let Some(target_id) = target_agent_id.map(str::trim).filter(|s| !s.is_empty()) {
            let jwt = self
                .authority
                .sign_request_jwt(None, target_id, body_bytes)
                .await
                .map_err(|e| A2aTransportError::new(format!("EdDSA JWT signing failed: {e}")))?;
            headers.push(("authorization".to_string(), format!("Bearer {jwt}")));
        } else if let Some(tok) = resolved_auth_token.map(str::trim).filter(|s| !s.is_empty()) {
            headers.push(("authorization".to_string(), format!("Bearer {tok}")));
        }
        Ok(headers)
    }

    async fn post_signed_json_rpc(
        &self,
        profile: TransportProfile,
        url: &str,
        target_agent_id: Option<&str>,
        resolved_auth_token: Option<&str>,
        body_bytes: &[u8],
        timeout: Duration,
        mark_verified: bool,
    ) -> Result<Value, A2aTransportError> {
        let headers = self
            .build_rpc_headers(target_agent_id, resolved_auth_token, body_bytes, false)
            .await?;
        let resp = self
            .transport
            .exchange(TransportRequest {
                profile,
                method: TransportMethod::Post,
                url: url.to_string(),
                headers,
                body: body_bytes.to_vec(),
                timeout,
                stream_sse: false,
            })
            .await
            .map_err(|e| A2aTransportError {
                message: format!("A2A request to {url} failed: {e}"),
                code: None,
                http_status: None,
                // If TCP connect failed (`TransportFaultKind::Connect`), no request left to the
                // peer, so route cache eviction + Hub fallback is safe. Otherwise mark
                // `from_verified_peer` to prevent duplicate sends to Hub.
                from_verified_peer: mark_verified && e.kind != TransportFaultKind::Connect,
            })?;

        let status = resp.status;
        let success = resp.is_success();
        let bytes = resp.into_bytes().await.map_err(|e| A2aTransportError {
            message: format!("A2A response read error from {url}: {e}"),
            code: None,
            http_status: Some(status),
            from_verified_peer: mark_verified,
        })?;

        let parsed: Option<Value> = serde_json::from_slice(&bytes).ok();
        if let Some(ref val) = parsed {
            if let Some(err_val) = val.get("error").filter(|v| !v.is_null()) {
                return Err(extract_json_rpc_or_http_error(
                    err_val,
                    Some(status),
                    mark_verified,
                ));
            }
            if success {
                if let Some(res) = val.get("result") {
                    return Ok(res.clone());
                }
                return Ok(val.clone());
            }
        }

        if !success {
            let text = String::from_utf8_lossy(&bytes);
            let snippet: String = text.chars().take(400).collect();
            return Err(A2aTransportError {
                message: format!("A2A peer HTTP {status}: {snippet}"),
                code: None,
                http_status: Some(status),
                from_verified_peer: mark_verified,
            });
        }

        Err(A2aTransportError {
            message: "A2A peer returned empty or non-JSON response".to_string(),
            code: None,
            http_status: Some(status),
            from_verified_peer: mark_verified,
        })
    }

    async fn send_streaming_message(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        params: &Value,
        wait_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(Option<Value>, &'static str), A2aTransportError> {
        let (endpoint, _, _) = self
            .resolve_verified_route_and_card(peer, resolved_auth_token, false)
            .await?;

        let rpc_body = json!({
            "jsonrpc": "2.0",
            "id": format!("rpc_{}", uuid::Uuid::new_v4().simple()),
            "method": "SendStreamingMessage",
            "params": params,
        });
        let body_bytes = serde_json::to_vec(&rpc_body)
            .map_err(|e| A2aTransportError::new(format!("JSON-RPC encode failed: {e}")))?;

        let (profile, target_url, transport_label, is_hub) = match &endpoint {
            VerifiedEndpoint::VerifiedLan { rpc_url, .. } => {
                (TransportProfile::LanRpc, rpc_url.clone(), "lan", false)
            }
            VerifiedEndpoint::HubRelay { relay_url, .. } => {
                self.enforce_relay_size_cap(&body_bytes)?;
                (TransportProfile::Hub, relay_url.clone(), "hub", true)
            }
            VerifiedEndpoint::DirectExternal { rpc_url, .. } => {
                (TransportProfile::External, rpc_url.clone(), "direct", false)
            }
        };

        let headers = self
            .build_rpc_headers(peer.agent_id.as_deref(), resolved_auth_token, &body_bytes, true)
            .await?;

        let resp_res = self
            .transport
            .exchange(TransportRequest {
                profile,
                method: TransportMethod::Post,
                url: target_url,
                headers,
                body: body_bytes.clone(),
                timeout: wait_timeout,
                stream_sse: true,
            })
            .await;

        let resp = match resp_res {
            Ok(r) => r,
            Err(e) if !is_hub && e.kind == TransportFaultKind::Connect && peer.agent_id.is_some() => {
                // Unreachable cached LAN socket: evict cache and try Hub fallback.
                let Some(target_id) = peer.agent_id.as_deref() else {
                    return Err(A2aTransportError {
                        message: format!("A2A streaming request failed: {e}"),
                        code: None,
                        http_status: None,
                        from_verified_peer: false,
                    });
                };
                self.invalidate_route_cache(target_id, peer.url.as_deref()).await;
                let meta = self
                    .resolve_target_metadata(target_id, peer.hub_url.as_deref(), false)
                    .await?;
                let hub_base = meta.hub_base.as_deref().ok_or_else(|| {
                    A2aTransportError::new(format!("A2A streaming connect failed: {e}"))
                })?;
                self.enforce_relay_size_cap(&body_bytes)?;
                let relay_url = format!("{}/relay/{target_id}", hub_base.trim_end_matches('/'));
                let hub_headers = self
                    .build_rpc_headers(Some(target_id), resolved_auth_token, &body_bytes, true)
                    .await?;
                let hub_resp = self
                    .transport
                    .exchange(TransportRequest {
                        profile: TransportProfile::Hub,
                        method: TransportMethod::Post,
                        url: relay_url,
                        headers: hub_headers,
                        body: body_bytes,
                        timeout: wait_timeout,
                        stream_sse: true,
                    })
                    .await
                    .map_err(|he| A2aTransportError {
                        message: format!("A2A Hub streaming request failed: {he}"),
                        code: None,
                        http_status: None,
                        from_verified_peer: he.kind != TransportFaultKind::Connect,
                    })?;
                return self
                    .consume_streaming_response(hub_resp, "hub", wait_timeout, cancel)
                    .await;
            }
            Err(e) => {
                return Err(A2aTransportError {
                    message: format!("A2A streaming request failed: {e}"),
                    code: None,
                    http_status: None,
                    from_verified_peer: e.kind != TransportFaultKind::Connect,
                });
            }
        };

        self.consume_streaming_response(resp, transport_label, wait_timeout, cancel)
            .await
    }

    async fn consume_streaming_response(
        &self,
        resp: TransportResponse,
        transport: &'static str,
        wait_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(Option<Value>, &'static str), A2aTransportError> {
        let status = resp.status;
        let success = resp.is_success();
        let content_type = resp
            .header("content-type")
            .unwrap_or("")
            .to_ascii_lowercase();

        if !success
            || !content_type.contains("text/event-stream")
            || !matches!(resp.body, TransportBody::Streaming(_))
        {
            let bytes = resp.into_bytes().await.map_err(|e| A2aTransportError {
                message: format!("A2A streaming body error: {e}"),
                code: None,
                http_status: Some(status),
                from_verified_peer: true,
            })?;
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(err_val) = val.get("error").filter(|v| !v.is_null()) {
                    return Err(extract_json_rpc_or_http_error(err_val, Some(status), true));
                }
                if success {
                    let res = val.get("result").cloned().unwrap_or(val);
                    return Ok((Some(res), transport));
                }
            }
            let snippet: String = String::from_utf8_lossy(&bytes).chars().take(400).collect();
            return Err(A2aTransportError {
                message: format!("A2A streaming HTTP {status}: {snippet}"),
                code: None,
                http_status: Some(status),
                from_verified_peer: true,
            });
        }

        let TransportBody::Streaming(mut stream) = resp.body else {
            unreachable!()
        };

        let deadline = tokio::time::Instant::now() + wait_timeout;
        let mut buf = String::new();
        let mut last_task_id: Option<String> = None;
        let mut last_context_id: Option<String> = None;
        let mut latest_status: Option<Value> = None;
        let mut artifacts: Vec<Value> = Vec::new();
        let mut terminal_reached = false;

        loop {
            let chunk_res = tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(A2aTransportError::new("Cancelled while awaiting A2A SSE stream"));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    return Err(A2aTransportError {
                        message: format!("Timed out waiting for A2A task after {}ms", wait_timeout.as_millis()),
                        code: None,
                        http_status: None,
                        from_verified_peer: true,
                    });
                }
                next = stream.next() => next,
            };

            let Some(item) = chunk_res else {
                break;
            };
            let bytes = item.map_err(|e| A2aTransportError {
                message: format!("A2A SSE stream read error: {e}"),
                code: None,
                http_status: Some(status),
                from_verified_peer: true,
            })?;
            buf.push_str(&String::from_utf8_lossy(&bytes).replace("\r\n", "\n"));

            while let Some(sep_idx) = buf.find("\n\n") {
                let frame = buf[..sep_idx].to_string();
                buf.drain(..sep_idx + 2);
                if let Some(payload_str) = extract_sse_data_lines(&frame) {
                    if let Ok(val) = serde_json::from_str::<Value>(&payload_str) {
                        if let Some(err_val) = val.get("error").filter(|v| !v.is_null()) {
                            return Err(extract_json_rpc_or_http_error(err_val, Some(status), true));
                        }
                        let ev = val.get("result").unwrap_or(&val);
                        if let Some(tid) = ev
                            .get("taskId")
                            .or_else(|| ev.get("id"))
                            .and_then(|v| v.as_str())
                        {
                            last_task_id = Some(tid.to_string());
                        }
                        if let Some(cid) = ev.get("contextId").and_then(|v| v.as_str()) {
                            last_context_id = Some(cid.to_string());
                        }
                        let kind = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                        match kind {
                            "artifact-update" => {
                                if let Some(art) = ev.get("artifact") {
                                    merge_sse_artifact(&mut artifacts, art.clone());
                                }
                            }
                            "status-update" => {
                                if let Some(st) = ev.get("status") {
                                    latest_status = Some(st.clone());
                                }
                                let is_final = ev.get("final").and_then(|v| v.as_bool()).unwrap_or(false);
                                let st_str = ev
                                    .pointer("/status/state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if is_final || is_terminal_a2a_state(st_str) {
                                    terminal_reached = true;
                                }
                            }
                            _ => {
                                // Snapshot Task object
                                if let Some(st) = ev.get("status") {
                                    latest_status = Some(st.clone());
                                }
                                if let Some(arts) = ev.get("artifacts").and_then(|v| v.as_array()) {
                                    for a in arts {
                                        merge_sse_artifact(&mut artifacts, a.clone());
                                    }
                                }
                                let st_str = ev
                                    .pointer("/status/state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if is_terminal_a2a_state(st_str) {
                                    terminal_reached = true;
                                }
                            }
                        }
                        if terminal_reached {
                            break;
                        }
                    }
                }
            }
            if terminal_reached {
                break;
            }
        }

        if terminal_reached {
            if let Some(tid) = last_task_id {
                let task_obj = json!({
                    "id": tid,
                    "contextId": last_context_id,
                    "kind": "task",
                    "status": latest_status.unwrap_or_else(|| json!({ "state": "completed" })),
                    "artifacts": artifacts,
                });
                return Ok((Some(task_obj), transport));
            }
        }

        // Stream closed cleanly before terminal state (e.g., proxy idle timeout); caller falls back to polling GetTask.
        Ok((None, transport))
    }

    /// Fetch an existing A2A task via `GetTask`.
    pub async fn get_task(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        task_id: &str,
        rpc_timeout: Duration,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        let params = json!({ "id": task_id, "taskId": task_id });
        self.send_rpc_json(peer, resolved_auth_token, "GetTask", &params, rpc_timeout)
            .await
    }

    /// Cancel an active A2A task via `CancelTask`.
    pub async fn cancel_task(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        task_id: &str,
        rpc_timeout: Duration,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        let params = json!({ "id": task_id, "taskId": task_id });
        self.send_rpc_json(peer, resolved_auth_token, "CancelTask", &params, rpc_timeout)
            .await
    }

    /// Poll `GetTask(task_id)` with exponential backoff (`500ms -> 5s`) until terminal state,
    /// `wait_timeout`, or cancellation.
    pub async fn wait_for_terminal_task(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        task_id: &str,
        initial_task: Option<Value>,
        wait_timeout: Duration,
        per_rpc_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        let deadline = tokio::time::Instant::now() + wait_timeout;
        if let Some(ref task) = initial_task {
            let st = task_state(task);
            if is_terminal_a2a_state(&st) {
                return Ok((task.clone(), peer_transport_hint(peer)));
            }
        }

        let mut interval_ms = MIN_POLL_INTERVAL_MS;
        loop {
            if cancel.is_cancelled() {
                return Err(A2aTransportError::new(format!(
                    "Cancelled while waiting for A2A task `{task_id}`"
                )));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(A2aTransportError {
                    message: format!(
                        "Timed out waiting for A2A task `{task_id}` after {}ms",
                        wait_timeout.as_millis()
                    ),
                    code: None,
                    http_status: None,
                    from_verified_peer: true,
                });
            }

            let sleep_dur = Duration::from_millis(interval_ms).min(deadline - now);
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(A2aTransportError::new(format!(
                        "Cancelled while waiting for A2A task `{task_id}`"
                    )));
                }
                _ = tokio::time::sleep(sleep_dur) => {}
            }

            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let call_timeout = per_rpc_timeout.min(remaining.max(Duration::from_secs(1)));
            match self
                .get_task(peer, resolved_auth_token, task_id, call_timeout)
                .await
            {
                Ok((task, tr)) => {
                    let st = task_state(&task);
                    if is_terminal_a2a_state(&st) {
                        return Ok((task, tr));
                    }
                }
                Err(err) => {
                    // Fail fast if task does not exist or peer rejected the GetTask call directly.
                    if err.is_task_not_found()
                        || err.http_status.is_some_and(|s| s == 401 || s == 403 || s == 404)
                    {
                        return Err(err);
                    }
                    // Transient poll failure while awaiting remote node: keep polling until deadline.
                    if tokio::time::Instant::now() >= deadline {
                        return Err(err);
                    }
                }
            }
            interval_ms = (interval_ms * 2).min(MAX_POLL_INTERVAL_MS);
        }
    }

    /// Send a new A2A task (`SendMessage` or SSE `SendStreamingMessage`) and optionally await terminal state.
    pub async fn send_task_and_maybe_wait(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        params: &Value,
        task_id: &str,
        wait: bool,
        stream: bool,
        wait_timeout: Duration,
        per_rpc_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        if wait && stream {
            let (stream_task_opt, tr) = self
                .send_streaming_message(peer, resolved_auth_token, params, wait_timeout, cancel)
                .await?;
            if let Some(task) = stream_task_opt {
                if task_state(&task) == "completed"
                    && task
                        .get("artifacts")
                        .and_then(|v| v.as_array())
                        .is_none_or(|a| a.is_empty())
                {
                    if let Ok((full_task, gt)) = self
                        .get_task(peer, resolved_auth_token, task_id, per_rpc_timeout)
                        .await
                    {
                        return Ok((full_task, gt));
                    }
                }
                return Ok((task, tr));
            }
            return self
                .wait_for_terminal_task(
                    peer,
                    resolved_auth_token,
                    task_id,
                    None,
                    wait_timeout,
                    per_rpc_timeout,
                    cancel,
                )
                .await;
        }

        let rpc_budget = per_rpc_timeout.min(wait_timeout);
        let (task, tr) = self
            .send_rpc_json(peer, resolved_auth_token, "SendMessage", params, rpc_budget)
            .await?;
        let resolved_tid = task_id_from_task(&task).unwrap_or_else(|| task_id.to_string());
        if !wait || is_terminal_a2a_state(&task_state(&task)) {
            return Ok((task, tr));
        }

        self.wait_for_terminal_task(
            peer,
            resolved_auth_token,
            &resolved_tid,
            Some(task),
            wait_timeout,
            per_rpc_timeout,
            cancel,
        )
        .await
    }

    /// Run Recovery entrypoint for an interrupted A2A call whose deterministic `task_id` was
    /// persisted before execution: always query `GetTask(task_id)` first!
    pub async fn recover_task(
        &self,
        peer: &A2aPeerConfig,
        resolved_auth_token: Option<&str>,
        task_id: &str,
        params: &Value,
        wait: bool,
        side_effect: bool,
        wait_timeout: Duration,
        per_rpc_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(Value, &'static str), A2aTransportError> {
        match self
            .get_task(peer, resolved_auth_token, task_id, per_rpc_timeout)
            .await
        {
            Ok((task, tr)) => {
                if !wait || is_terminal_a2a_state(&task_state(&task)) {
                    return Ok((task, tr));
                }
                self.wait_for_terminal_task(
                    peer,
                    resolved_auth_token,
                    task_id,
                    Some(task),
                    wait_timeout,
                    per_rpc_timeout,
                    cancel,
                )
                .await
            }
            Err(err) if err.is_task_not_found() => {
                if side_effect {
                    return Err(A2aTransportError {
                        message: format!(
                            "interrupted_side_effect_unknown: A2A task `{task_id}` not found on peer `{}` during run recovery",
                            peer.name
                        ),
                        code: Some(A2A_RPC_NOT_FOUND_CODE),
                        http_status: err.http_status,
                        from_verified_peer: true,
                    });
                }
                // Safe to replay non-side-effecting skill with deterministic `task_id`.
                self.send_task_and_maybe_wait(
                    peer,
                    resolved_auth_token,
                    params,
                    task_id,
                    wait,
                    false,
                    wait_timeout,
                    per_rpc_timeout,
                    cancel,
                )
                .await
            }
            Err(err) => Err(err),
        }
    }
}

/// Manages configured A2A peers for a workspace, tracking connectivity/health,
/// discovered skill tools, and executing tool calls via `HybridA2AClient`.
pub struct A2aPeerPool {
    client: Arc<HybridA2AClient>,
    peers: RwLock<HashMap<String, ManagedA2aPeer>>,
}

struct ManagedA2aPeer {
    config: A2aPeerConfig,
    state: A2aPeerState,
    transport: Option<String>,
    error: Option<String>,
    skills: Vec<A2aSkillSummary>,
    tools: Vec<A2aDiscoveredTool>,
    last_updated_ms: i64,
    last_attempt: Instant,
}

impl A2aPeerPool {
    pub fn new(marklet_home: PathBuf) -> Self {
        Self {
            client: HybridA2AClient::from_home(marklet_home),
            peers: RwLock::new(HashMap::new()),
        }
    }

    pub fn with_client(client: Arc<HybridA2AClient>) -> Self {
        Self {
            client,
            peers: RwLock::new(HashMap::new()),
        }
    }

    pub fn client(&self) -> &Arc<HybridA2AClient> {
        &self.client
    }

    pub async fn seed_connecting(&self, configs: &[A2aPeerConfig]) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let now_inst = Instant::now();
        let mut guard = self.peers.write().await;
        let desired: HashSet<&str> = configs.iter().map(|c| c.name.as_str()).collect();
        guard.retain(|k, _| desired.contains(k.as_str()));
        for cfg in configs {
            if let Some(existing) = guard.get_mut(&cfg.name) {
                if !a2a_peer_config_connection_eq(&existing.config, cfg) {
                    existing.config = cfg.clone();
                    existing.state = A2aPeerState::Connecting;
                    existing.transport = None;
                    existing.error = None;
                    existing.skills.clear();
                    existing.tools.clear();
                    existing.last_updated_ms = now_ms;
                } else {
                    existing.config = cfg.clone();
                }
            } else {
                guard.insert(
                    cfg.name.clone(),
                    ManagedA2aPeer {
                        config: cfg.clone(),
                        state: A2aPeerState::Connecting,
                        transport: None,
                        error: None,
                        skills: Vec::new(),
                        tools: Vec::new(),
                        last_updated_ms: now_ms,
                        last_attempt: now_inst,
                    },
                );
            }
        }
    }

    pub async fn sync_with_configs(
        &self,
        configs: &[A2aPeerConfig],
        secret_resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> bool {
        let desired: HashSet<&str> = configs.iter().map(|c| c.name.as_str()).collect();
        let mut to_refresh = Vec::new();
        {
            let mut guard = self.peers.write().await;
            let before_len = guard.len();
            guard.retain(|k, _| desired.contains(k.as_str()));
            let removed = guard.len() != before_len;
            for cfg in configs {
                match guard.get_mut(&cfg.name) {
                    Some(existing) if a2a_peer_config_connection_eq(&existing.config, cfg) => {
                        existing.config = cfg.clone();
                    }
                    _ => {
                        to_refresh.push(cfg.clone());
                    }
                }
            }
            if to_refresh.is_empty() {
                return removed;
            }
        }

        for cfg in to_refresh {
            let _ = self
                .connect_or_refresh_one(&cfg, secret_resolver, redactor, true)
                .await;
        }
        true
    }

    pub async fn has_peer(&self, peer_name: &str) -> bool {
        self.peers.read().await.contains_key(peer_name)
    }

    pub async fn connect_if_not_connected(
        &self,
        peer_name: &str,
        secret_resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<A2aPeerStatus, String> {
        let existing = {
            let guard = self.peers.read().await;
            guard.get(peer_name).map(|p| (p.config.clone(), p.state, p.tools.is_empty()))
        };
        let Some((cfg, state, tools_empty)) = existing else {
            return Err(format!("A2A peer `{peer_name}` is not configured"));
        };
        if state == A2aPeerState::Connected && !tools_empty {
            if let Some(st) = self.status(peer_name).await {
                return Ok(st);
            }
        }
        self.connect_or_refresh_one(&cfg, secret_resolver, redactor, true)
            .await
    }

    pub async fn refresh_peer(
        &self,
        cfg: &A2aPeerConfig,
        secret_resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<A2aPeerStatus, String> {
        self.connect_or_refresh_one(cfg, secret_resolver, redactor, true)
            .await
    }

    async fn connect_or_refresh_one(
        &self,
        cfg: &A2aPeerConfig,
        secret_resolver: &SecretResolver,
        redactor: &SecretRedactor,
        force_refresh: bool,
    ) -> Result<A2aPeerStatus, String> {
        let resolved_token = resolve_peer_auth_token(cfg, secret_resolver, redactor);
        let now_inst = Instant::now();
        let now_ms = chrono::Utc::now().timestamp_millis();

        match self
            .client
            .discover_peer(cfg, resolved_token.as_deref(), force_refresh)
            .await
        {
            Ok((status, tools)) => {
                let mut guard = self.peers.write().await;
                guard.insert(
                    cfg.name.clone(),
                    ManagedA2aPeer {
                        config: cfg.clone(),
                        state: status.state,
                        transport: status.transport.clone(),
                        error: status.error.clone(),
                        skills: status.skills.clone(),
                        tools,
                        last_updated_ms: status.last_updated_ms,
                        last_attempt: now_inst,
                    },
                );
                Ok(status)
            }
            Err(err) => {
                let state = if err.message.contains("unreachable") || err.message.contains("timed out") {
                    A2aPeerState::Offline
                } else {
                    A2aPeerState::Error
                };
                let _status = A2aPeerStatus {
                    name: cfg.name.clone(),
                    agent_id: cfg.agent_id.clone(),
                    url: cfg.url.clone(),
                    hub_url: cfg.hub_url.clone(),
                    state,
                    transport: None,
                    error: Some(err.message.clone()),
                    tool_count: 0,
                    skills: Vec::new(),
                    last_updated_ms: now_ms,
                };
                let mut guard = self.peers.write().await;
                guard.insert(
                    cfg.name.clone(),
                    ManagedA2aPeer {
                        config: cfg.clone(),
                        state,
                        transport: None,
                        error: Some(err.message.clone()),
                        skills: Vec::new(),
                        tools: Vec::new(),
                        last_updated_ms: now_ms,
                        last_attempt: now_inst,
                    },
                );
                Err(err.message)
            }
        }
    }

    pub async fn statuses(&self) -> Vec<A2aPeerStatus> {
        let pki = self.client.authority().snapshot().pki;
        let guard = self.peers.read().await;
        let mut out: Vec<A2aPeerStatus> = guard
            .values()
            .map(|p| project_peer_status(p, &pki))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub async fn status(&self, peer_name: &str) -> Option<A2aPeerStatus> {
        let pki = self.client.authority().snapshot().pki;
        let guard = self.peers.read().await;
        guard.get(peer_name).map(|p| project_peer_status(p, &pki))
    }

    pub async fn all_tools(&self) -> Vec<(String, A2aDiscoveredTool)> {
        let guard = self.peers.read().await;
        let mut out = Vec::new();
        for (peer_name, peer) in guard.iter() {
            for t in &peer.tools {
                out.push((peer_name.clone(), t.clone()));
            }
        }
        out.sort_by(|a, b| a.1.tool_name.cmp(&b.1.tool_name));
        out
    }

    pub async fn peer_config(&self, peer_name: &str) -> Option<A2aPeerConfig> {
        self.peers
            .read()
            .await
            .get(peer_name)
            .map(|p| p.config.clone())
    }

    /// Infer an A2A tool kind directly from a tool name (`<peer>.<skill_or_action>`) even if
    /// discovery hasn't populated `self.tools` yet (e.g. during startup Run Recovery).
    pub async fn infer_peer_and_kind_from_tool_name(
        &self,
        full_tool_name: &str,
    ) -> Option<(String, A2aRegisteredToolKind)> {
        let (peer_name, seg) = full_tool_name.split_once('.')?;
        let guard = self.peers.read().await;
        let peer = guard.get(peer_name)?;
        if let Some(found) = peer.tools.iter().find(|t| t.tool_name == full_tool_name) {
            return Some((peer_name.to_string(), found.kind.clone()));
        }
        let kind = match seg {
            "send_task" => A2aRegisteredToolKind::SendTask,
            "get_task" => A2aRegisteredToolKind::GetTask,
            "cancel_task" => A2aRegisteredToolKind::CancelTask,
            other => A2aRegisteredToolKind::Skill {
                skill_id: other.to_string(),
            },
        };
        Some((peer_name.to_string(), kind))
    }

    pub async fn peer_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.peers.read().await.keys().cloned().collect();
        names.sort();
        names
    }

    pub async fn is_side_effect_call(&self, peer_name: &str, kind: &A2aRegisteredToolKind) -> bool {
        match kind {
            A2aRegisteredToolKind::SendTask | A2aRegisteredToolKind::CancelTask => true,
            A2aRegisteredToolKind::GetTask => false,
            A2aRegisteredToolKind::Skill { skill_id } => {
                let Some(cfg) = self.peer_config(peer_name).await else {
                    return false;
                };
                skill_matches_list(&cfg.side_effect_skills, skill_id, &format!("{peer_name}.{skill_id}"))
            }
        }
    }

    pub async fn tool_requires_approval(&self, peer_name: &str, kind: &A2aRegisteredToolKind, args: &Value) -> bool {
        let Some(cfg) = self.peer_config(peer_name).await else {
            return false;
        };
        match kind {
            A2aRegisteredToolKind::Skill { skill_id } => skill_matches_list(
                &cfg.require_approval_skills,
                skill_id,
                &format!("{peer_name}.{skill_id}"),
            ),
            A2aRegisteredToolKind::SendTask => args
                .get("skill")
                .or_else(|| args.get("skill_id"))
                .and_then(|v| v.as_str())
                .is_some_and(|s| {
                    skill_matches_list(&cfg.require_approval_skills, s, &format!("{peer_name}.{s}"))
                }),
            A2aRegisteredToolKind::GetTask | A2aRegisteredToolKind::CancelTask => false,
        }
    }

    pub async fn due_refresh_peers(&self) -> Vec<A2aPeerConfig> {
        let now = Instant::now();
        let guard = self.peers.read().await;
        guard
            .values()
            .filter(|p| {
                let interval = p.config.refresh_interval_secs.max(15);
                now.duration_since(p.last_attempt) >= Duration::from_secs(interval)
            })
            .map(|p| p.config.clone())
            .collect()
    }

    /// Evict cached metadata & routes when a PKI key revocation event arrives over WS/SSE.
    pub async fn handle_pki_revoked(&self, revoked_agent_id: &str) {
        self.client.invalidate_agent(revoked_agent_id).await;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.peers.write().await;
        for peer in guard.values_mut() {
            if peer.config.agent_id.as_deref() == Some(revoked_agent_id) {
                peer.state = A2aPeerState::Error;
                peer.transport = None;
                peer.error = Some(format!("peer_revoked: agent `{revoked_agent_id}` is revoked"));
                peer.last_updated_ms = now_ms;
            }
        }
    }

    /// Execute an A2A tool call (either live or in Run Recovery mode when `recover_task_id` is provided).
    pub async fn execute_tool(
        &self,
        peer_name: &str,
        kind: &A2aRegisteredToolKind,
        tool_name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel: CancellationToken,
        task_id_override: Option<&str>,
        step_timeout_ms: Option<u64>,
        recovery_mode: bool,
    ) -> Result<(ToolExecOutcome, Option<String>), String> {
        let cfg = self
            .peer_config(peer_name)
            .await
            .ok_or_else(|| format!("A2A peer `{peer_name}` is not configured"))?;
        let resolved_token = resolve_peer_auth_token(&cfg, resolver, redactor);
        let per_rpc_timeout = Duration::from_millis(cfg.timeout_ms.max(1_000));
        let wait_timeout_ms = step_timeout_ms
            .unwrap_or(cfg.timeout_ms)
            .clamp(1_000, MAX_A2A_WAIT_TIMEOUT_MS);
        let wait_timeout = Duration::from_millis(wait_timeout_ms);

        match kind {
            A2aRegisteredToolKind::Skill { skill_id } => {
                let wait = args.get("wait").and_then(|v| v.as_bool()).unwrap_or(true);
                let stream = args.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                let task_id = task_id_override
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("tsk_{}", uuid::Uuid::new_v4().simple()));
                let params = build_skill_send_params(&cfg, skill_id, args, &task_id);
                let side_effect = skill_matches_list(
                    &cfg.side_effect_skills,
                    skill_id,
                    &format!("{peer_name}.{skill_id}"),
                );

                let rpc_res = if recovery_mode {
                    self.client
                        .recover_task(
                            &cfg,
                            resolved_token.as_deref(),
                            &task_id,
                            &params,
                            wait,
                            side_effect,
                            wait_timeout,
                            per_rpc_timeout,
                            &cancel,
                        )
                        .await
                } else {
                    self.client
                        .send_task_and_maybe_wait(
                            &cfg,
                            resolved_token.as_deref(),
                            &params,
                            &task_id,
                            wait,
                            stream,
                            wait_timeout,
                            per_rpc_timeout,
                            &cancel,
                        )
                        .await
                };

                let (task, transport) = rpc_res.map_err(|e| e.message)?;
                Ok((
                    format_skill_task_outcome(
                        tool_name,
                        &task,
                        wait,
                        cfg.max_output_chars,
                        redactor,
                    ),
                    Some(transport.to_string()),
                ))
            }
            A2aRegisteredToolKind::SendTask => {
                let wait = args.get("wait").and_then(|v| v.as_bool()).unwrap_or(true);
                let stream = args.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| {
                        task_id_override
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .unwrap_or_else(|| format!("tsk_{}", uuid::Uuid::new_v4().simple()));
                let params = build_generic_send_params(args, &task_id)?;

                let rpc_res = if recovery_mode {
                    self.client
                        .recover_task(
                            &cfg,
                            resolved_token.as_deref(),
                            &task_id,
                            &params,
                            wait,
                            true,
                            wait_timeout,
                            per_rpc_timeout,
                            &cancel,
                        )
                        .await
                } else {
                    self.client
                        .send_task_and_maybe_wait(
                            &cfg,
                            resolved_token.as_deref(),
                            &params,
                            &task_id,
                            wait,
                            stream,
                            wait_timeout,
                            per_rpc_timeout,
                            &cancel,
                        )
                        .await
                };

                let (task, transport) = rpc_res.map_err(|e| e.message)?;
                Ok((
                    format_generic_task_outcome(
                        &task,
                        wait,
                        cfg.max_output_chars,
                        redactor,
                    ),
                    Some(transport.to_string()),
                ))
            }
            A2aRegisteredToolKind::GetTask => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Missing required `task_id` parameter".to_string())?;
                let (task, transport) = self
                    .client
                    .get_task(&cfg, resolved_token.as_deref(), task_id, per_rpc_timeout)
                    .await
                    .map_err(|e| e.message)?;
                Ok((
                    format_generic_task_outcome(
                        &task,
                        false,
                        cfg.max_output_chars,
                        redactor,
                    ),
                    Some(transport.to_string()),
                ))
            }
            A2aRegisteredToolKind::CancelTask => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Missing required `task_id` parameter".to_string())?;
                let (task, transport) = self
                    .client
                    .cancel_task(&cfg, resolved_token.as_deref(), task_id, per_rpc_timeout)
                    .await
                    .map_err(|e| e.message)?;
                Ok((
                    format_generic_task_outcome(
                        &task,
                        false,
                        cfg.max_output_chars,
                        redactor,
                    ),
                    Some(transport.to_string()),
                ))
            }
        }
    }
}

fn a2a_peer_config_connection_eq(a: &A2aPeerConfig, b: &A2aPeerConfig) -> bool {
    a.name == b.name
        && a.agent_id == b.agent_id
        && a.hub_url == b.hub_url
        && a.url == b.url
        && a.auth_token == b.auth_token
        && a.require_approval_skills == b.require_approval_skills
        && a.side_effect_skills == b.side_effect_skills
        && a.timeout_ms == b.timeout_ms
        && a.max_output_chars == b.max_output_chars
        && a.refresh_interval_secs == b.refresh_interval_secs
}

fn resolve_peer_auth_token(
    cfg: &A2aPeerConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Option<String> {
    let raw = cfg.auth_token.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(secret_name) = raw.strip_prefix("secret:") {
        let name = secret_name.trim();
        let val = resolver.resolve_var(name).0?;
        redactor.register(&val);
        return Some(val);
    }
    resolve_connection_secret_str(raw, resolver, redactor).ok()
}

fn route_cache_key(target_id: &str, explicit_url: Option<&str>) -> String {
    let url_part = explicit_url.map(str::trim).unwrap_or("");
    format!("{target_id}::{url_part}")
}

pub fn origin_from_url(raw: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(raw.trim()).map_err(|e| format!("Invalid URL `{raw}`: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("Unsupported URL scheme `{scheme}` in `{raw}`"));
    }
    if parsed.host_str().is_none() {
        return Err(format!("URL `{raw}` is missing host"));
    }
    Ok(parsed.origin().ascii_serialization())
}

fn rpc_url_from_origin_and_card(origin: &str, configured_url: Option<&str>, card: Option<&Value>) -> String {
    if let Some(card_url_raw) = card
        .and_then(|c| c.get("url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(origin_parsed) = reqwest::Url::parse(origin) {
            if card_url_raw.starts_with('/') {
                if let Ok(joined) = origin_parsed.join(card_url_raw) {
                    return joined.to_string();
                }
            } else if let Ok(card_parsed) = reqwest::Url::parse(card_url_raw) {
                // Keep same origin as probed peer (never trust stale bind IPs inside card.url).
                if card_parsed.origin() == origin_parsed.origin() {
                    let path = card_parsed.path();
                    if path != "/" && !path.is_empty() {
                        return card_parsed.to_string();
                    }
                } else {
                    let path = card_parsed.path();
                    if !path.is_empty() && path != "/" && !path.ends_with(".json") {
                        if let Ok(mut rebuilt) = reqwest::Url::parse(origin) {
                            rebuilt.set_path(path);
                            return rebuilt.to_string();
                        }
                    }
                }
            }
        }
    }
    if let Some(raw) = configured_url {
        if let Ok(parsed) = reqwest::Url::parse(raw.trim()) {
            let path = parsed.path();
            if !path.is_empty() && path != "/" && !path.ends_with("agent-card.json") && !path.ends_with("agent.json") {
                return format!("{origin}{path}");
            }
        }
    }
    format!("{origin}/a2a")
}

fn peer_transport_hint(peer: &A2aPeerConfig) -> &'static str {
    if peer.agent_id.is_some() {
        "hub"
    } else {
        "direct"
    }
}

pub fn is_terminal_a2a_state(state: &str) -> bool {
    matches!(
        state.trim().to_ascii_lowercase().as_str(),
        "completed" | "failed" | "canceled" | "cancelled" | "rejected"
    )
}

fn extract_json_rpc_or_http_error(
    err_val: &Value,
    status: Option<u16>,
    from_verified_peer: bool,
) -> A2aTransportError {
    let code = err_val.get("code").and_then(|v| v.as_i64());
    let msg = if let Some(s) = err_val.as_str() {
        s.to_string()
    } else if let Some(s) = err_val.get("message").and_then(|v| v.as_str()) {
        s.to_string()
    } else {
        err_val.to_string()
    };
    let status_prefix = status
        .filter(|s| !(200..300).contains(s))
        .map(|s| format!("HTTP {s} "))
        .unwrap_or_default();
    let formatted = match code {
        Some(c) => format!("A2A {status_prefix}error ({c}): {msg}"),
        None => format!("A2A {status_prefix}error: {msg}"),
    };
    A2aTransportError {
        message: formatted,
        code,
        http_status: status,
        from_verified_peer,
    }
}

fn project_peer_status(
    p: &ManagedA2aPeer,
    pki: &crate::config::identity::PkiDirectorySnapshot,
) -> A2aPeerStatus {
    let revoked_id = p.config.agent_id.as_deref().filter(|aid| {
        pki.agents
            .get(*aid)
            .is_some_and(|e| e.status == PkiKeyStatus::Revoked)
    });
    if let Some(aid) = revoked_id {
        return A2aPeerStatus {
            name: p.config.name.clone(),
            agent_id: p.config.agent_id.clone(),
            url: p.config.url.clone(),
            hub_url: p.config.hub_url.clone(),
            state: A2aPeerState::Error,
            transport: None,
            error: Some(format!("peer_revoked: agent `{aid}` is revoked")),
            tool_count: p.tools.len(),
            skills: p.skills.clone(),
            last_updated_ms: p.last_updated_ms,
        };
    }
    A2aPeerStatus {
        name: p.config.name.clone(),
        agent_id: p.config.agent_id.clone(),
        url: p.config.url.clone(),
        hub_url: p.config.hub_url.clone(),
        state: p.state,
        transport: p.transport.clone(),
        error: p.error.clone(),
        tool_count: p.tools.len(),
        skills: p.skills.clone(),
        last_updated_ms: p.last_updated_ms,
    }
}

fn task_state(task: &Value) -> String {
    task.pointer("/status/state")
        .or_else(|| task.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_ascii_lowercase()
}

fn task_id_from_task(task: &Value) -> Option<String> {
    task.get("id")
        .or_else(|| task.get("taskId"))
        .or_else(|| task.get("task_id"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

fn extract_sse_data_lines(frame: &str) -> Option<String> {
    let mut data_lines = Vec::new();
    for line in frame.lines() {
        let trimmed = line.trim_end_matches('\r');
        if let Some(rest) = trimmed.strip_prefix("data:") {
            data_lines.push(rest.trim_start());
        }
    }
    if data_lines.is_empty() {
        None
    } else {
        Some(data_lines.join("\n"))
    }
}

fn merge_sse_artifact(artifacts: &mut Vec<Value>, artifact: Value) {
    let new_id = artifact.get("artifactId").and_then(|v| v.as_str());
    if let Some(id) = new_id {
        if let Some(existing) = artifacts
            .iter_mut()
            .find(|a| a.get("artifactId").and_then(|v| v.as_str()) == Some(id))
        {
            *existing = artifact;
            return;
        }
    }
    artifacts.push(artifact);
}

fn skill_matches_list(list: &[String], skill_id: &str, qualified: &str) -> bool {
    list.iter()
        .any(|entry| entry == "*" || entry == skill_id || entry == qualified)
}

fn sanitize_skill_segment(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "skill".to_string();
    }
    trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn extract_skill_summaries(peer: &A2aPeerConfig, card: &Value) -> Vec<A2aSkillSummary> {
    let Some(skills) = card.get("skills").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    skills
        .iter()
        .filter_map(|sk| {
            let raw_id = sk
                .get("id")
                .or_else(|| sk.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let id = sanitize_skill_segment(raw_id);
            let name = sk
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(raw_id)
                .to_string();
            let description = sk
                .get("description")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let qualified = format!("{}.{id}", peer.name);
            let side_effect = skill_matches_list(&peer.side_effect_skills, raw_id, &qualified)
                || skill_matches_list(&peer.side_effect_skills, &id, &qualified)
                || sk
                    .get("sideEffect")
                    .or_else(|| sk.get("side_effect"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            Some(A2aSkillSummary {
                id,
                name,
                description,
                side_effect,
            })
        })
        .collect()
}

fn augment_skill_parameters_schema(raw_schema: Value) -> Value {
    let mut obj = match raw_schema {
        Value::Object(map) => map,
        _ => {
            let mut m = serde_json::Map::new();
            m.insert("type".to_string(), json!("object"));
            m.insert("properties".to_string(), json!({}));
            m
        }
    };
    if !obj.contains_key("type") {
        obj.insert("type".to_string(), json!("object"));
    }
    let props_val = obj.entry("properties").or_insert_with(|| json!({}));
    if let Value::Object(props) = props_val {
        props.entry("wait").or_insert_with(|| {
            json!({
                "type": "boolean",
                "default": true,
                "description": "Wait for the remote task to reach a terminal state (default: true). Set false to return immediately with task_id."
            })
        });
        props.entry("stream").or_insert_with(|| {
            json!({
                "type": "boolean",
                "default": false,
                "description": "Use SSE SendStreamingMessage while waiting (default: false)."
            })
        });
        props.entry("context_id").or_insert_with(|| {
            json!({
                "type": "string",
                "description": "Optional remote conversation context ID."
            })
        });
    }
    Value::Object(obj)
}

fn build_peer_tools(peer: &A2aPeerConfig, card: Option<&Value>) -> Vec<A2aDiscoveredTool> {
    let mut out = Vec::new();
    let mut seen_names = HashSet::new();

    if let Some(skills) = card.and_then(|c| c.get("skills")).and_then(|v| v.as_array()) {
        for sk in skills {
            let Some(raw_id) = sk
                .get("id")
                .or_else(|| sk.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let safe_seg = sanitize_skill_segment(raw_id);
            if matches!(safe_seg.as_str(), "send_task" | "get_task" | "cancel_task") {
                continue;
            }
            let tool_name = format!("{}.{safe_seg}", peer.name);
            if !seen_names.insert(tool_name.clone()) {
                continue;
            }
            let description = sk
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Invoke remote A2A skill `{raw_id}` on peer `{}`", peer.name));

            let input_schema = sk
                .get("inputSchema")
                .or_else(|| sk.get("input_schema"))
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let output_schema = sk
                .get("outputSchema")
                .or_else(|| sk.get("output_schema"))
                .cloned()
                .filter(|v| v.is_object());

            let side_effect = skill_matches_list(&peer.side_effect_skills, raw_id, &tool_name)
                || skill_matches_list(&peer.side_effect_skills, &safe_seg, &tool_name)
                || sk
                    .get("sideEffect")
                    .or_else(|| sk.get("side_effect"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let requires_approval =
                skill_matches_list(&peer.require_approval_skills, raw_id, &tool_name)
                    || skill_matches_list(&peer.require_approval_skills, &safe_seg, &tool_name);

            out.push(A2aDiscoveredTool {
                tool_name,
                kind: A2aRegisteredToolKind::Skill {
                    skill_id: raw_id.to_string(),
                },
                description,
                parameters_schema: augment_skill_parameters_schema(input_schema),
                output_schema,
                side_effect,
                requires_approval,
                timeout_ms: peer.timeout_ms,
                max_output_chars: peer.max_output_chars,
            });
        }
    }

    let send_name = format!("{}.send_task", peer.name);
    if seen_names.insert(send_name.clone()) {
        out.push(A2aDiscoveredTool {
            tool_name: send_name,
            kind: A2aRegisteredToolKind::SendTask,
            description: format!("Send an A2A task or message to peer `{}`.", peer.name),
            parameters_schema: json!({
                "type": "object",
                "properties": {
                    "skill": { "type": "string", "description": "Optional target skill ID / workflow name." },
                    "input": { "type": "object", "description": "Structured JSON input arguments." },
                    "message": { "type": "string", "description": "Natural language prompt message." },
                    "task_id": { "type": "string", "description": "Optional caller-supplied task_id." },
                    "context_id": { "type": "string", "description": "Optional conversation context ID." },
                    "wait": { "type": "boolean", "default": true, "description": "Wait for terminal task state (default: true)." },
                    "stream": { "type": "boolean", "default": false, "description": "Stream status/artifact updates via SSE while waiting." }
                }
            }),
            output_schema: None,
            side_effect: true,
            requires_approval: false,
            timeout_ms: peer.timeout_ms,
            max_output_chars: peer.max_output_chars,
        });
    }

    let get_name = format!("{}.get_task", peer.name);
    if seen_names.insert(get_name.clone()) {
        out.push(A2aDiscoveredTool {
            tool_name: get_name,
            kind: A2aRegisteredToolKind::GetTask,
            description: format!("Fetch status and artifacts for an A2A task on peer `{}`.", peer.name),
            parameters_schema: json!({
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string", "description": "Target task ID." }
                }
            }),
            output_schema: None,
            side_effect: false,
            requires_approval: false,
            timeout_ms: peer.timeout_ms,
            max_output_chars: peer.max_output_chars,
        });
    }

    let cancel_name = format!("{}.cancel_task", peer.name);
    if seen_names.insert(cancel_name.clone()) {
        out.push(A2aDiscoveredTool {
            tool_name: cancel_name,
            kind: A2aRegisteredToolKind::CancelTask,
            description: format!("Cancel an in-flight A2A task on peer `{}`.", peer.name),
            parameters_schema: json!({
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string", "description": "Target task ID to cancel." }
                }
            }),
            output_schema: None,
            side_effect: true,
            requires_approval: false,
            timeout_ms: peer.timeout_ms,
            max_output_chars: peer.max_output_chars,
        });
    }

    out
}

fn build_skill_send_params(
    _cfg: &A2aPeerConfig,
    skill_id: &str,
    args: &Value,
    task_id: &str,
) -> Value {
    let mut input_map = args.as_object().cloned().unwrap_or_default();
    let context_id = input_map
        .remove("context_id")
        .or_else(|| input_map.get("contextId").cloned())
        .and_then(|v| v.as_str().map(ToString::to_string));
    // Remove A2A control flags injected only as tool wrappers.
    input_map.remove("wait");
    input_map.remove("stream");
    let input_val = Value::Object(input_map);

    let mut message_obj = serde_json::Map::new();
    message_obj.insert("role".to_string(), json!("user"));
    message_obj.insert(
        "messageId".to_string(),
        json!(format!("msg_{}", uuid::Uuid::new_v4().simple())),
    );
    message_obj.insert("taskId".to_string(), json!(task_id));
    if let Some(cid) = context_id.as_deref() {
        message_obj.insert("contextId".to_string(), json!(cid));
    }
    message_obj.insert(
        "parts".to_string(),
        json!([{ "kind": "data", "data": input_val }]),
    );

    let mut params = serde_json::Map::new();
    params.insert("id".to_string(), json!(task_id));
    params.insert("skillId".to_string(), json!(skill_id));
    params.insert("input".to_string(), input_val);
    params.insert("message".to_string(), Value::Object(message_obj));
    if let Some(cid) = context_id {
        params.insert("contextId".to_string(), json!(cid));
    }
    Value::Object(params)
}

fn build_generic_send_params(args: &Value, task_id: &str) -> Result<Value, String> {
    let skill_id = args
        .get("skill")
        .or_else(|| args.get("skill_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let context_id = args
        .get("context_id")
        .or_else(|| args.get("contextId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_input = args.get("input").filter(|v| !v.is_null());
    if let Some(inp) = explicit_input {
        if !inp.is_object() {
            return Err("`input` parameter must be a JSON object".to_string());
        }
    }
    let message_text = args
        .get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut parts = Vec::new();
    if let Some(inp) = explicit_input {
        parts.push(json!({ "kind": "data", "data": inp }));
    }
    if let Some(txt) = message_text {
        parts.push(json!({ "kind": "text", "text": txt }));
    }
    if parts.is_empty() {
        parts.push(json!({ "kind": "data", "data": {} }));
    }

    let mut message_obj = serde_json::Map::new();
    message_obj.insert("role".to_string(), json!("user"));
    message_obj.insert(
        "messageId".to_string(),
        json!(format!("msg_{}", uuid::Uuid::new_v4().simple())),
    );
    message_obj.insert("taskId".to_string(), json!(task_id));
    if let Some(cid) = context_id {
        message_obj.insert("contextId".to_string(), json!(cid));
    }
    message_obj.insert("parts".to_string(), Value::Array(parts));

    let mut params = serde_json::Map::new();
    params.insert("id".to_string(), json!(task_id));
    if let Some(sk) = skill_id {
        params.insert("skillId".to_string(), json!(sk));
    }
    if let Some(inp) = explicit_input {
        params.insert("input".to_string(), inp.clone());
    }
    if let Some(cid) = context_id {
        params.insert("contextId".to_string(), json!(cid));
    }
    params.insert("message".to_string(), Value::Object(message_obj));
    Ok(Value::Object(params))
}

fn extract_task_output_parts(task: &Value) -> (Option<Value>, String) {
    let mut first_data: Option<Value> = None;
    let mut texts: Vec<String> = Vec::new();

    if let Some(artifacts) = task.get("artifacts").and_then(|v| v.as_array()) {
        for art in artifacts {
            if let Some(parts) = art.get("parts").and_then(|v| v.as_array()) {
                for p in parts {
                    let kind = p.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if (kind == "data" || (kind.is_empty() && p.get("data").is_some()))
                        && first_data.is_none()
                    {
                        if let Some(d) = p.get("data").filter(|v| !v.is_null()) {
                            first_data = Some(d.clone());
                        }
                    } else if kind == "text" || (kind.is_empty() && p.get("text").is_some()) {
                        if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                            if !t.is_empty() {
                                texts.push(t.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let status_msg = extract_status_message(task);
    let combined_text = if !texts.is_empty() {
        texts.join("\n")
    } else if let Some(ref d) = first_data {
        serde_json::to_string_pretty(d).unwrap_or_else(|_| d.to_string())
    } else {
        status_msg.unwrap_or_default()
    };

    (first_data, combined_text)
}

fn extract_status_message(task: &Value) -> Option<String> {
    if let Some(s) = task
        .pointer("/status/message/parts/0/text")
        .and_then(|v| v.as_str())
    {
        return Some(s.to_string());
    }
    if let Some(parts) = task.pointer("/status/message/parts").and_then(|v| v.as_array()) {
        let joined: Vec<&str> = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("\n"));
        }
    }
    task.pointer("/status/message")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

fn build_task_envelope_json(task: &Value, output_data: Option<&Value>, text: &str) -> Value {
    let tid = task_id_from_task(task).unwrap_or_default();
    let state = task_state(task);
    let context_id = task.get("contextId").cloned().unwrap_or(Value::Null);
    let artifacts = task.get("artifacts").cloned().unwrap_or_else(|| json!([]));
    let status_message = extract_status_message(task);
    let output_val = output_data
        .cloned()
        .unwrap_or_else(|| Value::String(text.to_string()));
    json!({
        "task_id": tid,
        "state": state,
        "context_id": context_id,
        "output": output_val,
        "artifacts": artifacts,
        "status_message": status_message,
    })
}

fn truncate_text(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw.to_string();
    }
    let truncated: String = raw.chars().take(max_chars).collect();
    format!("{truncated}\n...[truncated]")
}

fn format_skill_task_outcome(
    tool_name: &str,
    task: &Value,
    wait: bool,
    max_output_chars: usize,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let state = task_state(task);
    let tid = task_id_from_task(task).unwrap_or_default();
    let status_msg = extract_status_message(task);

    if wait && is_terminal_a2a_state(&state) && state != "completed" {
        let detail = status_msg.unwrap_or_else(|| format!("task entered `{state}` state"));
        let msg = redactor.redact_str(&format!(
            "A2A skill `{tool_name}` {state} (task `{tid}`): {detail}"
        ));
        return ToolExecOutcome::Error(msg);
    }

    let (data_opt, raw_text) = extract_task_output_parts(task);
    if !wait {
        let envelope = build_task_envelope_json(task, data_opt.as_ref(), &raw_text);
        let serialized =
            serde_json::to_string_pretty(&envelope).unwrap_or_else(|_| envelope.to_string());
        let redacted = redactor.redact_str(&serialized);
        return ToolExecOutcome::Success(truncate_text(&redacted, max_output_chars));
    }

    if let Some(data_val) = data_opt {
        let serialized =
            serde_json::to_string_pretty(&data_val).unwrap_or_else(|_| data_val.to_string());
        let redacted = redactor.redact_str(&serialized);
        return ToolExecOutcome::Success(truncate_text(&redacted, max_output_chars));
    }

    let redacted_text = redactor.redact_str(&raw_text);
    ToolExecOutcome::Success(truncate_text(&redacted_text, max_output_chars))
}

fn format_generic_task_outcome(
    task: &Value,
    wait: bool,
    max_output_chars: usize,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let state = task_state(task);
    let tid = task_id_from_task(task).unwrap_or_default();
    let status_msg = extract_status_message(task);

    if wait && is_terminal_a2a_state(&state) && state != "completed" {
        let detail = status_msg.unwrap_or_else(|| format!("task entered `{state}` state"));
        return ToolExecOutcome::Error(redactor.redact_str(&format!(
            "A2A task `{tid}` {state}: {detail}"
        )));
    }

    let (data_opt, raw_text) = extract_task_output_parts(task);
    let envelope = build_task_envelope_json(task, data_opt.as_ref(), &raw_text);
    let serialized =
        serde_json::to_string_pretty(&envelope).unwrap_or_else(|_| envelope.to_string());
    let redacted = redactor.redact_str(&serialized);
    ToolExecOutcome::Success(truncate_text(&redacted, max_output_chars))
}
