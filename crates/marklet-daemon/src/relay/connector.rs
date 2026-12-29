use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use marklet_core::config::a2a_card::{build_agent_card, AgentCardSkill, AgentCardSpec};
use marklet_core::config::actors::Actor;
use marklet_core::config::gateway::{
    gateway_token_sha256_hex, load_gateway_runtime, GatewayConfigFile, DEFAULT_PKI_CACHE_TTL_SECS,
};
use marklet_core::config::identity::{
    validate_agent_id, IdentityEvent, OfflineAuthOutcome, DEFAULT_OFFLINE_TASK_TTL_SECS,
};
use marklet_core::config::networks::discover_advertisable_lan_urls;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::RunEvent;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex, RwLock};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::gateway::a2a::{
    build_a2a_task_from_detail, extract_context_id, A2aDispatchError, A2aDispatchMode,
    A2aDispatchOutcome, A2aDispatchRequest, A2aRunProgressItem, A2aRunProgressStream,
    PublishedA2aGateway,
};
use crate::gateway::auth::{extract_bearer_token, GatewayAuthContext};
use crate::gateway::core::{collect_workspace_catalog_data, is_terminal_run_status};
use crate::gateway::{router as gateway_router, router_for_relay_actor};
use crate::DaemonState;

use super::protocol::{
    HubClientFrame, HubServerFrame, RelayCatalogWorkflow, RelaySanitizedCatalog,
    RelayTokenVerifier, MAX_RELAY_BODY_BYTES,
};

#[derive(Debug, Clone)]
pub struct RelayConnectorConfig {
    pub relay_url: String,
    pub relay_token: String,
    pub agent_id: Option<String>,
    pub peer_id: String,
    pub lan_advertise: bool,
    pub lan_port: Option<u16>,
    pub exclude_vpn_lan: bool,
    pub offline_task_ttl: Option<Duration>,
    pub pki_cache_ttl: Option<Duration>,
    pub heartbeat_interval: Duration,
    pub reconnect_interval: Duration,
    pub inbox_poll_interval: Duration,
}

impl Default for RelayConnectorConfig {
    fn default() -> Self {
        Self {
            relay_url: String::new(),
            relay_token: String::new(),
            agent_id: None,
            peer_id: "default".to_string(),
            lan_advertise: true,
            lan_port: None,
            exclude_vpn_lan: true,
            offline_task_ttl: None,
            pki_cache_ttl: None,
            heartbeat_interval: Duration::from_secs(10),
            reconnect_interval: Duration::from_secs(2),
            inbox_poll_interval: Duration::from_secs(2),
        }
    }
}

/// Builds a sanitized public catalog from `DaemonState` (never includes workspace secrets,
/// models, connections, step bodies, or `local` actors).
pub async fn build_sanitized_catalog(state: &DaemonState) -> Result<RelaySanitizedCatalog, String> {
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, tokens) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

    let ws_ids = crate::gateway::core::resolve_workspace_ids(state, None, &cfg)
        .await
        .map_err(|e| e.message().to_string())?;
    let ws_data = collect_workspace_catalog_data(state, &ws_ids)
        .await
        .map_err(|e| e.message().to_string())?;

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for ws in &ws_data {
        for wf in &ws.workflows {
            *name_counts.entry(wf.parsed.name.clone()).or_insert(0) += 1;
        }
    }
    let qualify = ws_ids.len() > 1;

    let mut workflows = Vec::new();
    let mut actor_groups: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let token_verifiers: Vec<RelayTokenVerifier> = tokens
        .iter()
        .filter(|t| !t.actor.is_local() && !t.actor.id.eq_ignore_ascii_case("local"))
        .map(|t| RelayTokenVerifier {
            actor: t.actor.clone(),
            token_sha256: gateway_token_sha256_hex(&t.secret),
        })
        .collect();

    for ws in ws_data {
        let mut ws_actor_groups = BTreeMap::new();
        for tok in &tokens {
            if tok.actor.is_local() || tok.actor.id.eq_ignore_ascii_case("local") {
                continue;
            }
            let resolved = tok.actor.clone().with_resolved_groups(&ws.actors_file);
            if !resolved.groups.is_empty() {
                ws_actor_groups.insert(resolved.qualified_id(), resolved.groups);
            }
        }
        actor_groups.insert(ws.workspace_id.clone(), ws_actor_groups);

        for wf in ws.workflows {
            let exposed_name =
                if qualify && name_counts.get(&wf.parsed.name).copied().unwrap_or(0) > 1 {
                    format!("{}.{}", ws.workspace_id, wf.parsed.name)
                } else {
                    wf.parsed.name.clone()
                };
            workflows.push(RelayCatalogWorkflow {
                workspace_id: ws.workspace_id.clone(),
                workspace_name: ws.workspace_name.clone(),
                workflow_name: wf.parsed.name.clone(),
                exposed_name,
                title: wf.parsed.title.clone(),
                description: wf.parsed.description.clone().unwrap_or_default(),
                input_schema: wf
                    .parsed
                    .input_schema
                    .clone()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                output_schema: wf
                    .parsed
                    .output_schema
                    .clone()
                    .unwrap_or_else(|| json!({ "type": "object" })),
                published_mcp_eligible: wf.published_mcp_eligible,
                can_pause_for_operator: wf.can_pause_for_operator,
                has_conversation: wf.parsed.conversation.is_some(),
                allowed_actors: wf.parsed.allowed_actors.clone(),
            });
        }
    }

    Ok(RelaySanitizedCatalog {
        agent_name: cfg.agent_name,
        agent_version: cfg.agent_version,
        agent_description: cfg.agent_description,
        default_workspace: cfg.default_workspace,
        workspace_ids: ws_ids,
        workflows,
        actor_groups,
        token_verifiers,
    })
}

fn build_card_and_mcp_from_catalog(cat: &RelaySanitizedCatalog) -> (Value, Vec<Value>) {
    let skills: Vec<AgentCardSkill> = cat
        .workflows
        .iter()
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

    let name = cat
        .agent_name
        .clone()
        .unwrap_or_else(|| "Marklet".to_string());
    let description = cat
        .agent_description
        .clone()
        .unwrap_or_else(|| "Marklet Published Workflows A2A Gateway".to_string());
    let version = cat
        .agent_version
        .clone()
        .unwrap_or_else(|| marklet_core::engine_version().to_string());

    let card = build_agent_card(&AgentCardSpec {
        name: &name,
        description: &description,
        version: &version,
        url: None,
        skills: &skills,
    });

    let mcp_tools: Vec<Value> = cat
        .workflows
        .iter()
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

    (card, mcp_tools)
}

async fn resolve_lan_urls_for_registration(
    state: &DaemonState,
    cfg: &GatewayConfigFile,
    config: &RelayConnectorConfig,
) -> Vec<String> {
    if !config.lan_advertise {
        return Vec::new();
    }
    let hub_cfg = cfg.effective_hub();
    if let Some(false) = hub_cfg.as_ref().and_then(|h| h.lan_advertise) {
        return Vec::new();
    }
    let exclude_vpn = hub_cfg
        .as_ref()
        .and_then(|h| h.exclude_vpn_lan)
        .unwrap_or(config.exclude_vpn_lan);

    let bound_port = state
        .gateway_listen_url
        .read()
        .await
        .as_deref()
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|parsed| parsed.port());

    let port_opt = config
        .lan_port
        .or_else(|| hub_cfg.as_ref().and_then(|h| h.lan_port))
        .or(bound_port)
        .or(cfg.port);

    let Some(lan_port) = port_opt.filter(|&p| p > 0) else {
        return Vec::new();
    };

    discover_advertisable_lan_urls(lan_port, exclude_vpn)
}

fn build_hub_ws_url(base_url: &str, agent_id: &str) -> Result<url::Url, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let mut parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid hub url `{trimmed}`: {e}"))?;
    match parsed.scheme() {
        "http" => {
            let _ = parsed.set_scheme("ws");
        }
        "https" => {
            let _ = parsed.set_scheme("wss");
        }
        "ws" | "wss" => {}
        other => {
            return Err(format!("unsupported hub url scheme `{other}`"));
        }
    }
    let base_path = parsed.path().trim_end_matches('/').to_string();
    if base_path.ends_with("/ws") {
        parsed.set_path(&base_path);
    } else if base_path.is_empty() {
        parsed.set_path("/ws");
    } else {
        parsed.set_path(&format!("{base_path}/ws"));
    }
    parsed.query_pairs_mut().clear().append_pair("id", agent_id);
    Ok(parsed)
}

fn build_hub_http_base(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let mut parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid hub url `{trimmed}`: {e}"))?;
    match parsed.scheme() {
        "ws" => {
            let _ = parsed.set_scheme("http");
        }
        "wss" => {
            let _ = parsed.set_scheme("https");
        }
        "http" | "https" => {}
        other => return Err(format!("unsupported hub url scheme `{other}`")),
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.to_string().trim_end_matches('/').to_string())
}

async fn dial_hub_ws(
    ws_url: &url::Url,
    bearer: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    (Option<u16>, String),
> {
    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| (None, format!("invalid ws request: {e}")))?;
    let auth_val = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!(
        "Bearer {bearer}"
    ))
    .map_err(|e| (None, format!("invalid auth header: {e}")))?;
    req.headers_mut().insert(
        tokio_tungstenite::tungstenite::http::header::AUTHORIZATION,
        auth_val,
    );

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(1_048_576);
    ws_cfg.max_frame_size = Some(1_048_576);

    match tokio_tungstenite::connect_async_tls_with_config(req, Some(ws_cfg), false, None).await {
        Ok((stream, _resp)) => Ok(stream),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            let status = resp.status().as_u16();
            let body_txt = resp
                .body()
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).to_string())
                .unwrap_or_default();
            Err((Some(status), format!("HTTP {status}: {body_txt}")))
        }
        Err(err) => Err((None, format!("ws connect error: {err}"))),
    }
}

type SharedSessionTx = Arc<RwLock<Option<mpsc::UnboundedSender<HubClientFrame>>>>;
type PendingSyncMap = Arc<Mutex<HashMap<(String, bool), HubClientFrame>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WsSessionExit {
    ReconnectImmediately,
    ConnectedThenSleep,
    Disconnected,
}

fn sync_frame_key(frame: &HubClientFrame) -> Option<(String, bool)> {
    match frame {
        HubClientFrame::TaskSync { task_id, .. } => Some((task_id.clone(), false)),
        HubClientFrame::OfflineAck { task_id, .. } => Some((task_id.clone(), true)),
        _ => None,
    }
}

fn is_terminal_sync_frame(frame: &HubClientFrame) -> bool {
    match frame {
        HubClientFrame::TaskSync { terminal, .. }
        | HubClientFrame::OfflineAck { terminal, .. } => *terminal,
        _ => false,
    }
}

async fn record_pending_sync_frame(pending: &PendingSyncMap, frame: HubClientFrame) {
    let Some(key) = sync_frame_key(&frame) else {
        return;
    };
    let mut guard = pending.lock().await;
    if let Some(existing) = guard.get(&key)
        && is_terminal_sync_frame(existing)
        && !is_terminal_sync_frame(&frame)
    {
        return;
    }
    guard.insert(key, frame);
}

async fn send_sync_frame(
    shared_tx: &SharedSessionTx,
    pending: &PendingSyncMap,
    frame: HubClientFrame,
) {
    let key_opt = sync_frame_key(&frame);
    let frame_terminal = is_terminal_sync_frame(&frame);
    let sent = {
        let guard = shared_tx.read().await;
        match guard.as_ref() {
            Some(tx) => tx.send(frame),
            None => Err(mpsc::error::SendError(frame)),
        }
    };
    match sent {
        Ok(()) => {
            if let Some(key) = key_opt {
                let mut p = pending.lock().await;
                if frame_terminal || !p.get(&key).is_some_and(is_terminal_sync_frame) {
                    p.remove(&key);
                }
            }
        }
        Err(mpsc::error::SendError(unsent)) => {
            record_pending_sync_frame(pending, unsent).await;
        }
    }
}

/// Starts the outbound WebSocket Hub/Relay connector loop with exponential-backoff reconnect,
/// PKI directory synchronization, real-time revocation eviction, Stage 2 offline zero-trust
/// verification, and live `task_sync` updates.
pub fn start_relay_connector(
    state: Arc<DaemonState>,
    config: RelayConnectorConfig,
    stop_token: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        marklet_core::ensure_tls_provider();
        let active_pulled: Arc<Mutex<HashMap<String, String>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let shared_session_tx: SharedSessionTx = Arc::new(RwLock::new(None));
        let pending_sync_frames: PendingSyncMap = Arc::new(Mutex::new(HashMap::new()));
        let mut applied_initial_agent_id = false;
        let base_backoff = config.reconnect_interval.max(Duration::from_millis(25));
        let max_backoff = Duration::from_secs(30).max(base_backoff.saturating_mul(16));
        let mut backoff = base_backoff;

        loop {
            if state.is_shutting_down() || stop_token.is_cancelled() {
                state.identity.set_hub_connected(false);
                break;
            }

            let session_exit = run_connected_ws_session(
                &state,
                &config,
                &stop_token,
                &active_pulled,
                &shared_session_tx,
                &pending_sync_frames,
                &mut applied_initial_agent_id,
            )
            .await;

            state.identity.set_hub_connected(false);

            if state.is_shutting_down() || stop_token.is_cancelled() {
                break;
            }

            match session_exit {
                Ok(WsSessionExit::ReconnectImmediately) => {
                    backoff = base_backoff;
                    continue;
                }
                Ok(WsSessionExit::ConnectedThenSleep) => backoff = base_backoff,
                Ok(WsSessionExit::Disconnected) | Err(_) => {
                    backoff = (backoff.saturating_mul(2)).min(max_backoff);
                }
            }

            tokio::select! {
                _ = stop_token.cancelled() => break,
                _ = tokio::time::sleep(backoff) => {}
            }
        }
    })
}

async fn run_connected_ws_session(
    state: &Arc<DaemonState>,
    config: &RelayConnectorConfig,
    stop_token: &CancellationToken,
    active_pulled: &Arc<Mutex<HashMap<String, String>>>,
    shared_session_tx: &SharedSessionTx,
    pending_sync_frames: &PendingSyncMap,
    applied_initial_agent_id: &mut bool,
) -> Result<WsSessionExit, String> {
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
    if !*applied_initial_agent_id {
        if let Some(explicit) = config
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && state.identity.snapshot().cli_agent_id_override.is_none()
        {
            state
                .identity
                .set_cli_agent_id_override(Some(validate_agent_id(explicit)?))?;
        }
        *applied_initial_agent_id = true;
    }
    let mut identity_events_rx = state.identity.subscribe_events();
    let resolved_id = state.identity.resolve_identity(Some(&cfg)).await?;
    let initial_epoch = resolved_id.identity_epoch();
    let agent_id = resolved_id.agent_id().to_string();

    let ws_url = build_hub_ws_url(&config.relay_url, &agent_id)?;
    let hub_http_base = build_hub_http_base(&config.relay_url)?;
    let jwt = resolved_id.sign_request_jwt("hub", b"")?;

    let ws_stream = match dial_hub_ws(&ws_url, &jwt).await {
        Ok(s) => s,
        Err((Some(401), msg))
            if !msg.to_ascii_lowercase().contains("revoked")
                && !config.relay_token.trim().is_empty() =>
        {
            dial_hub_ws(&ws_url, config.relay_token.trim())
                .await
                .map_err(|(_, e)| e)?
        }
        Err((_, msg)) => return Err(msg),
    };

    state.identity.set_hub_connected(true);
    let (mut sink, mut stream) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<HubClientFrame>();

    // Send initial `register` frame first, then flush any pending TaskSync/OfflineAck frames,
    // then expose `out_tx` in the shared connector slot.
    let catalog = build_sanitized_catalog(state).await?;
    let (card, mcp_tools) = build_card_and_mcp_from_catalog(&catalog);
    let lan_urls = resolve_lan_urls_for_registration(state, &cfg, config).await;
    let verifiers = catalog.token_verifiers.clone();
    let _ = out_tx.send(HubClientFrame::Register {
        lan_urls,
        card,
        mcp_tools,
        token_verifiers: verifiers,
        catalog: Some(catalog),
    });
    {
        let mut pending = pending_sync_frames.lock().await;
        for (_, frame) in pending.drain() {
            let _ = out_tx.send(frame);
        }
    }
    *shared_session_tx.write().await = Some(out_tx.clone());

    // Initial PKI directory sync (best-effort; legacy relays may not enforce PKI)
    let fallback_tok = if config.relay_token.trim().is_empty() {
        None
    } else {
        Some(config.relay_token.trim())
    };
    let _ = state
        .identity
        .sync_pki_from_hub(&hub_http_base, fallback_tok)
        .await;

    let hub_cfg = cfg.effective_hub();
    let offline_ttl_secs = config
        .offline_task_ttl
        .map(|d| d.as_secs() as i64)
        .or_else(|| hub_cfg.as_ref().map(|h| h.effective_offline_task_ttl_secs()))
        .unwrap_or(DEFAULT_OFFLINE_TASK_TTL_SECS);
    let pki_ttl = config
        .pki_cache_ttl
        .or_else(|| {
            hub_cfg
                .as_ref()
                .map(|h| Duration::from_secs(h.effective_pki_cache_ttl_secs()))
        })
        .unwrap_or(Duration::from_secs(DEFAULT_PKI_CACHE_TTL_SECS))
        .max(Duration::from_secs(1));

    let mut hb_tick =
        tokio::time::interval(config.heartbeat_interval.max(Duration::from_millis(50)));
    hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    hb_tick.tick().await;

    let mut pki_tick = tokio::time::interval(pki_ttl);
    pki_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    pki_tick.tick().await;

    let mut events_rx = state.events_tx.subscribe();
    let mut exit_mode = if state.identity.snapshot().identity_epoch != initial_epoch {
        let _ = sink.send(WsMessage::Close(None)).await;
        WsSessionExit::ReconnectImmediately
    } else {
        WsSessionExit::ConnectedThenSleep
    };

    if exit_mode != WsSessionExit::ReconnectImmediately {
        loop {
            if state.is_shutting_down() || stop_token.is_cancelled() {
                let _ = sink.send(WsMessage::Close(None)).await;
                break;
            }

            tokio::select! {
                _ = stop_token.cancelled() => {
                    let _ = sink.send(WsMessage::Close(None)).await;
                    break;
                }
                id_evt = identity_events_rx.recv() => {
                    match id_evt {
                        Ok(
                            IdentityEvent::IdentityRotated { .. }
                            | IdentityEvent::AgentIdOverrideChanged { .. },
                        ) => {
                            let _ = sink.send(WsMessage::Close(None)).await;
                            exit_mode = WsSessionExit::ReconnectImmediately;
                            break;
                        }
                        Ok(IdentityEvent::PeerRevoked { .. }) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if state.identity.snapshot().identity_epoch != initial_epoch {
                                let _ = sink.send(WsMessage::Close(None)).await;
                                exit_mode = WsSessionExit::ReconnectImmediately;
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                out_opt = out_rx.recv() => {
                    let Some(frame) = out_opt else { break };
                    let Ok(txt) = serde_json::to_string(&frame) else { continue };
                    if txt.len() > 1_048_576 {
                        continue;
                    }
                    if sink.send(WsMessage::Text(txt.into())).await.is_err() {
                        record_pending_sync_frame(pending_sync_frames, frame).await;
                        exit_mode = WsSessionExit::Disconnected;
                        break;
                    }
                }
                _ = hb_tick.tick() => {
                    let _ = state.identity.resolve_existing_identity(None).await;
                    if out_tx.send(HubClientFrame::Ping).is_err() {
                        exit_mode = WsSessionExit::Disconnected;
                        break;
                    }
                }
                _ = pki_tick.tick() => {
                    let state_c = state.clone();
                    let base_c = hub_http_base.clone();
                    let tok_c = fallback_tok.map(ToString::to_string);
                    tokio::spawn(async move {
                        let _ = state_c
                            .identity
                            .sync_pki_from_hub(&base_c, tok_c.as_deref())
                            .await;
                    });
                }
                evt_res = events_rx.recv() => {
                    if let Ok(RunEvent::WorkspaceChanged { .. }) = evt_res
                        && let Ok(cat) = build_sanitized_catalog(state).await
                    {
                        let resolver = SecretResolver::new(state.marklet_home.clone(), None);
                        let redactor = SecretRedactor::new();
                        let (cur_cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
                        let (card, mcp_tools) = build_card_and_mcp_from_catalog(&cat);
                        let lan_urls = resolve_lan_urls_for_registration(state, &cur_cfg, config).await;
                        let verifiers = cat.token_verifiers.clone();
                        let _ = out_tx.send(HubClientFrame::Register {
                            lan_urls,
                            card,
                            mcp_tools,
                            token_verifiers: verifiers,
                            catalog: Some(cat),
                        });
                    }
                }
                in_opt = stream.next() => {
                    let Some(msg_res) = in_opt else {
                        exit_mode = WsSessionExit::Disconnected;
                        break;
                    };
                    let Ok(msg) = msg_res else {
                        exit_mode = WsSessionExit::Disconnected;
                        break;
                    };
                    match msg {
                        WsMessage::Text(txt) => {
                            let Ok(server_frame) = serde_json::from_str::<HubServerFrame>(txt.as_str()) else {
                                continue;
                            };
                            match server_frame {
                                HubServerFrame::Registered { egress_hash, .. } => {
                                    state.identity.set_self_egress_hash(Some(egress_hash));
                                }
                                HubServerFrame::Pong => {}
                                HubServerFrame::PkiRevoked { agent_id: revoked_id, revoked_at } => {
                                    let _ = state.identity.revoke_pki_entry(&revoked_id, Some(revoked_at)).await;
                                }
                                HubServerFrame::InboxCancel { task_id, local_trace_id } => {
                                    let trace = match local_trace_id {
                                        Some(t) => Some(t),
                                        None => active_pulled.lock().await.get(&task_id).cloned(),
                                    };
                                    if let Some(tid) = trace {
                                        let _ = state.cancel_run(&tid).await;
                                    }
                                }
                                HubServerFrame::ForwardReq {
                                    request_id,
                                    method,
                                    path,
                                    headers,
                                    body_b64,
                                    caller_id,
                                    verified_actor,
                                } => {
                                    let state_c = state.clone();
                                    let tx_c = out_tx.clone();
                                    let shared_tx_c = shared_session_tx.clone();
                                    let pending_c = pending_sync_frames.clone();
                                    let stop_c = stop_token.clone();
                                    tokio::spawn(async move {
                                        handle_forwarded_ws_request(
                                            state_c,
                                            tx_c,
                                            shared_tx_c,
                                            pending_c,
                                            stop_c,
                                            request_id,
                                            method,
                                            path,
                                            headers,
                                            body_b64,
                                            caller_id,
                                            verified_actor,
                                        )
                                        .await;
                                    });
                                }
                                HubServerFrame::OfflineTask {
                                    task_id,
                                    caller_id,
                                    auth_header,
                                    payload,
                                    enqueued_at,
                                    workspace_id,
                                    verified_actor,
                                } => {
                                    let state_c = state.clone();
                                    let shared_tx_c = shared_session_tx.clone();
                                    let pending_c = pending_sync_frames.clone();
                                    let stop_c = stop_token.clone();
                                    let base_c = hub_http_base.clone();
                                    let aid_c = agent_id.clone();
                                    let tok_c = fallback_tok.map(ToString::to_string);
                                    let map_c = active_pulled.clone();
                                    tokio::spawn(async move {
                                        execute_and_sync_offline_task(
                                            state_c,
                                            shared_tx_c,
                                            pending_c,
                                            stop_c,
                                            base_c,
                                            aid_c,
                                            tok_c,
                                            offline_ttl_secs,
                                            task_id,
                                            caller_id,
                                            auth_header,
                                            payload,
                                            enqueued_at,
                                            workspace_id,
                                            verified_actor,
                                            map_c,
                                        )
                                        .await;
                                    });
                                }
                            }
                        }
                        WsMessage::Ping(p) => {
                            let _ = sink.send(WsMessage::Pong(p)).await;
                        }
                        WsMessage::Close(_) => {
                            exit_mode = WsSessionExit::Disconnected;
                            break;
                        }
                        WsMessage::Binary(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                    }
                }
            }
        }
    }

    {
        let mut guard = shared_session_tx.write().await;
        if guard.as_ref().is_some_and(|cur| cur.same_channel(&out_tx)) {
            *guard = None;
        }
    }
    out_rx.close();
    while let Ok(leftover) = out_rx.try_recv() {
        record_pending_sync_frame(pending_sync_frames, leftover).await;
    }

    Ok(exit_mode)
}

#[allow(clippy::too_many_arguments)]
async fn handle_forwarded_ws_request(
    state: Arc<DaemonState>,
    out_tx: mpsc::UnboundedSender<HubClientFrame>,
    shared_tx: SharedSessionTx,
    pending_sync: PendingSyncMap,
    stop_token: CancellationToken,
    request_id: String,
    method_str: String,
    path: String,
    headers: Vec<(String, String)>,
    body_b64: String,
    caller_id: Option<String>,
    verified_actor: Option<Actor>,
) {
    let raw_body = STANDARD.decode(body_b64.as_bytes()).unwrap_or_default();
    if raw_body.len() > MAX_RELAY_BODY_BYTES {
        let err_bytes = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "relay_payload_too_large: exceeds 900 KiB limit" }
        }))
        .unwrap_or_default();
        let _ = out_tx.send(HubClientFrame::ForwardRes {
            request_id,
            status: 413,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body_b64: STANDARD.encode(&err_bytes),
        });
        return;
    }

    let req_method_name = serde_json::from_slice::<Value>(&raw_body)
        .ok()
        .and_then(|v| v.get("method").and_then(|m| m.as_str()).map(ToString::to_string));

    let method = Method::from_bytes(method_str.as_bytes()).unwrap_or(Method::POST);
    let mut req_builder = Request::builder().method(method).uri(&path);
    for (k, v) in &headers {
        if !k.eq_ignore_ascii_case("host") && !k.eq_ignore_ascii_case("content-length") {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
    }
    let body = if raw_body.is_empty() {
        Body::empty()
    } else {
        Body::from(raw_body)
    };
    let Ok(req) = req_builder.body(body) else {
        return;
    };

    let router = if let Some(actor) = verified_actor {
        let resolver = SecretResolver::new(state.marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
        router_for_relay_actor(state.clone(), actor, cfg)
    } else {
        gateway_router(state.clone())
    };

    let Ok(resp) = router.oneshot(req).await;
    let status = resp.status().as_u16();
    let resp_headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|val| (k.as_str().to_string(), val.to_string()))
        })
        .collect();
    let is_sse = resp_headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("text/event-stream"));

    if is_sse {
        let _ = out_tx.send(HubClientFrame::StreamStart {
            request_id: request_id.clone(),
            status,
            headers: resp_headers,
        });

        let mut observed_task_id: Option<String> = None;
        let mut body_stream = resp.into_body().into_data_stream();
        while let Some(chunk_res) = body_stream.next().await {
            let Ok(chunk) = chunk_res else { break };
            let txt = String::from_utf8_lossy(&chunk).to_string();
            if observed_task_id.is_none() {
                for line in txt.lines() {
                    if let Some(raw) = line.strip_prefix("data:") {
                        if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
                            if let Some(tid) = v.pointer("/result/taskId").and_then(|x| x.as_str()) {
                                observed_task_id = Some(tid.to_string());
                                break;
                            }
                        }
                    }
                }
            }
            for piece in split_str_chunks(&txt, 768 * 1024) {
                if out_tx
                    .send(HubClientFrame::StreamChunk {
                        request_id: request_id.clone(),
                        data: piece,
                    })
                    .is_err()
                {
                    return;
                }
            }
        }
        let _ = out_tx.send(HubClientFrame::StreamEnd {
            request_id,
            error: None,
        });

        if let Some(tid) = observed_task_id {
            let rx = state.events_tx.subscribe();
            if let Ok(Some(detail)) = state.store.get_run_detail(&tid).await {
                let task_json = build_a2a_task_from_detail(&detail);
                let st_str = task_json["status"]["state"]
                    .as_str()
                    .unwrap_or("working")
                    .to_string();
                let terminal = is_terminal_run_status(detail.run.status);
                send_sync_frame(
                    &shared_tx,
                    &pending_sync,
                    HubClientFrame::TaskSync {
                        task_id: tid.clone(),
                        caller_id: caller_id.clone(),
                        state: st_str,
                        task_json,
                        terminal,
                        local_trace_id: Some(tid.clone()),
                    },
                )
                .await;
                if !terminal {
                    let ctx_id = detail
                        .run
                        .conversation_key
                        .clone()
                        .unwrap_or_else(|| detail.run.session_id.clone());
                    let stream = A2aRunProgressStream::observe_existing_run(
                        state.clone(),
                        tid.clone(),
                        ctx_id,
                        &detail,
                        rx,
                    );
                    forward_progress_to_relay(
                        state,
                        stream,
                        shared_tx,
                        pending_sync,
                        stop_token,
                        tid.clone(),
                        tid,
                        caller_id,
                        false,
                    )
                    .await;
                }
            }
        }
        return;
    }

    let bytes = match axum::body::to_bytes(resp.into_body(), MAX_RELAY_BODY_BYTES + 1).await {
        Ok(b) if b.len() <= MAX_RELAY_BODY_BYTES => b.to_vec(),
        _ => {
            let err_bytes = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "relay_payload_too_large: response exceeds 900 KiB limit" }
            }))
            .unwrap_or_default();
            let _ = out_tx.send(HubClientFrame::ForwardRes {
                request_id,
                status: 413,
                headers: vec![("content-type".to_string(), "application/json".to_string())],
                body_b64: STANDARD.encode(&err_bytes),
            });
            return;
        }
    };

    let send_method = req_method_name
        .as_deref()
        .is_some_and(|m| matches!(m, "SendMessage" | "message/send" | "tasks/send"));
    let parsed_task = if send_method && status == 200 {
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get("result").cloned())
            .filter(|r| r.get("id").and_then(|x| x.as_str()).is_some())
    } else {
        None
    };

    let _ = out_tx.send(HubClientFrame::ForwardRes {
        request_id,
        status,
        headers: resp_headers,
        body_b64: STANDARD.encode(&bytes),
    });

    if let Some(task_json) = parsed_task
        && let Some(tid) = task_json["id"].as_str().map(ToString::to_string)
    {
        let st_str = task_json["status"]["state"]
            .as_str()
            .unwrap_or("working")
            .to_string();
        let terminal = matches!(
            st_str.as_str(),
            "completed" | "failed" | "rejected" | "canceled"
        );
        send_sync_frame(
            &shared_tx,
            &pending_sync,
            HubClientFrame::TaskSync {
                task_id: tid.clone(),
                caller_id: caller_id.clone(),
                state: st_str,
                task_json,
                terminal,
                local_trace_id: Some(tid.clone()),
            },
        )
        .await;
        if !terminal {
            let rx = state.events_tx.subscribe();
            if let Ok(Some(detail)) = state.store.get_run_detail(&tid).await {
                if !is_terminal_run_status(detail.run.status) {
                    let ctx_id = detail
                        .run
                        .conversation_key
                        .clone()
                        .unwrap_or_else(|| detail.run.session_id.clone());
                    let stream = A2aRunProgressStream::observe_existing_run(
                        state.clone(),
                        tid.clone(),
                        ctx_id,
                        &detail,
                        rx,
                    );
                    forward_progress_to_relay(
                        state,
                        stream,
                        shared_tx,
                        pending_sync,
                        stop_token,
                        tid.clone(),
                        tid,
                        caller_id,
                        false,
                    )
                    .await;
                } else {
                    let final_json = build_a2a_task_from_detail(&detail);
                    let st = final_json["status"]["state"]
                        .as_str()
                        .unwrap_or("completed")
                        .to_string();
                    send_sync_frame(
                        &shared_tx,
                        &pending_sync,
                        HubClientFrame::TaskSync {
                            task_id: tid.clone(),
                            caller_id,
                            state: st,
                            task_json: final_json,
                            terminal: true,
                            local_trace_id: Some(tid),
                        },
                    )
                    .await;
                }
            }
        }
    }
}

fn split_str_chunks(s: &str, max_bytes: usize) -> Vec<String> {
    if s.len() <= max_bytes {
        return vec![s.to_string()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let mut end = (start + max_bytes).min(s.len());
        while end > start && !s.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = s.len();
        }
        out.push(s[start..end].to_string());
        start = end;
    }
    out
}

fn offline_error_task_json(task_id: &str, context_id: &str, state: &str, msg: &str) -> Value {
    json!({
        "id": task_id,
        "contextId": context_id,
        "sessionId": context_id,
        "kind": "task",
        "status": {
            "state": state,
            "message": { "role": "agent", "parts": [{ "kind": "text", "text": msg }] },
            "timestamp": Utc::now().to_rfc3339()
        },
        "artifacts": []
    })
}

#[allow(clippy::too_many_arguments)]
async fn send_offline_ack(
    shared_tx: &SharedSessionTx,
    pending_sync: &PendingSyncMap,
    task_id: &str,
    status: &str,
    task_json: Value,
    terminal: bool,
    local_trace_id: Option<String>,
    error: Option<String>,
) {
    send_sync_frame(
        shared_tx,
        pending_sync,
        HubClientFrame::OfflineAck {
            task_id: task_id.to_string(),
            status: status.to_string(),
            task_json,
            terminal,
            local_trace_id,
            error,
        },
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn execute_and_sync_offline_task(
    state: Arc<DaemonState>,
    shared_tx: SharedSessionTx,
    pending_sync: PendingSyncMap,
    stop_token: CancellationToken,
    hub_http_base: String,
    _agent_id: String,
    fallback_bearer: Option<String>,
    offline_task_ttl_secs: i64,
    task_id: String,
    _caller_id: String,
    auth_header: String,
    payload: String,
    enqueued_at: i64,
    workspace_id: Option<String>,
    verified_actor: Option<Actor>,
    active_pulled: Arc<Mutex<HashMap<String, String>>>,
) {
    let parsed_req: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
    let params = parsed_req.get("params").cloned().unwrap_or(Value::Null);
    let context_id = extract_context_id(&params);

    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, tokens) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

    let mut hdr_map = axum::http::HeaderMap::new();
    if let Ok(hv) = axum::http::HeaderValue::from_str(&auth_header) {
        hdr_map.insert(axum::http::header::AUTHORIZATION, hv);
    }
    let bearer_opt = extract_bearer_token(&hdr_map);

    let caller = match state
        .identity
        .verify_offline_task_auth(
            bearer_opt,
            payload.as_bytes(),
            enqueued_at,
            offline_task_ttl_secs,
            verified_actor,
            &cfg,
            &tokens,
            Some((&hub_http_base, fallback_bearer.as_deref())),
            &state.store,
        )
        .await
    {
        Ok(OfflineAuthOutcome::Verified(caller)) => caller,
        Ok(OfflineAuthOutcome::DuplicateJti { caller }) => {
            // Duplicate (iss, jti): only ack existing task snapshot if owned by this same caller.
            match PublishedA2aGateway::get_owned_task(
                &state,
                &caller,
                workspace_id.as_deref(),
                &task_id,
            )
            .await
            {
                Ok(detail) => {
                    let tj = build_a2a_task_from_detail(&detail);
                    let st = tj["status"]["state"]
                        .as_str()
                        .unwrap_or("completed")
                        .to_string();
                    let terminal = is_terminal_run_status(detail.run.status);
                    send_offline_ack(
                        &shared_tx,
                        &pending_sync,
                        &task_id,
                        &st,
                        tj,
                        terminal,
                        Some(task_id.clone()),
                        None,
                    )
                    .await;
                }
                Err(_) => {
                    let rej = offline_error_task_json(
                        &task_id,
                        &context_id,
                        "rejected",
                        "replay_detected: duplicate jti",
                    );
                    send_offline_ack(
                        &shared_tx,
                        &pending_sync,
                        &task_id,
                        "rejected",
                        rej,
                        true,
                        None,
                        Some("replay_detected".to_string()),
                    )
                    .await;
                }
            }
            return;
        }
        Err(err) => {
            let err_code = if err.contains("missing bearer credential") {
                "missing_auth".to_string()
            } else if err.contains("local actor") {
                "local_actor_forbidden".to_string()
            } else if err.contains("invalid static bearer") {
                "unauthorized".to_string()
            } else {
                err.clone()
            };
            let rej = offline_error_task_json(&task_id, &context_id, "rejected", &err);
            send_offline_ack(
                &shared_tx,
                &pending_sync,
                &task_id,
                "rejected",
                rej,
                true,
                None,
                Some(err_code),
            )
            .await;
            return;
        }
    };

    let auth_ctx = GatewayAuthContext {
        actor: caller,
        config: cfg,
    };

    match PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &auth_ctx,
            workspace_id: workspace_id.as_deref(),
            envelope_task_id: Some(&task_id),
            mode: A2aDispatchMode::OfflineInbox,
            raw_body: payload.as_bytes(),
        },
    )
    .await
    {
        Ok(A2aDispatchOutcome::SendTask {
            task_id: root_trace_id,
            mut task_json,
            terminal,
            progress,
            ..
        }) => {
            let status_str = if terminal {
                task_json["status"]["state"]
                    .as_str()
                    .unwrap_or("completed")
                    .to_string()
            } else {
                task_json["status"]["state"] = json!("working");
                active_pulled
                    .lock()
                    .await
                    .insert(task_id.clone(), root_trace_id.clone());
                "working".to_string()
            };
            send_offline_ack(
                &shared_tx,
                &pending_sync,
                &task_id,
                &status_str,
                task_json,
                terminal,
                Some(root_trace_id.clone()),
                None,
            )
            .await;

            if !terminal {
                forward_progress_to_relay(
                    state.clone(),
                    progress,
                    shared_tx,
                    pending_sync,
                    stop_token,
                    task_id.clone(),
                    root_trace_id,
                    None,
                    true,
                )
                .await;
                active_pulled.lock().await.remove(&task_id);
            }
        }
        Ok(_) => {
            let failed = offline_error_task_json(
                &task_id,
                &context_id,
                "failed",
                "unexpected gateway outcome for offline task",
            );
            send_offline_ack(
                &shared_tx,
                &pending_sync,
                &task_id,
                "failed",
                failed,
                true,
                None,
                Some("unexpected_gateway_outcome".to_string()),
            )
            .await;
        }
        Err(A2aDispatchError::WorkspaceNotFound(msg)) => {
            let failed = offline_error_task_json(&task_id, &context_id, "failed", &msg);
            send_offline_ack(
                &shared_tx,
                &pending_sync,
                &task_id,
                "failed",
                failed,
                true,
                None,
                Some(msg),
            )
            .await;
        }
        Err(A2aDispatchError::JsonRpc {
            message, forbidden, ..
        }) => {
            let st = if forbidden { "rejected" } else { "failed" };
            let failed = offline_error_task_json(&task_id, &context_id, st, &message);
            send_offline_ack(
                &shared_tx,
                &pending_sync,
                &task_id,
                st,
                failed,
                true,
                None,
                Some(message),
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward_progress_to_relay(
    state: Arc<DaemonState>,
    mut stream: A2aRunProgressStream,
    shared_tx: SharedSessionTx,
    pending_sync: PendingSyncMap,
    stop_token: CancellationToken,
    task_id: String,
    root_trace_id: String,
    caller_id: Option<String>,
    is_offline_ack: bool,
) {
    loop {
        if state.is_shutting_down() || stop_token.is_cancelled() {
            break;
        }
        let item_opt = tokio::select! {
            _ = stop_token.cancelled() => break,
            item = stream.next_item() => item,
        };
        let Some(item) = item_opt else {
            break;
        };
        if let A2aRunProgressItem::StatusUpdate {
            state: st,
            task_json,
            terminal,
            ..
        } = item
        {
            if is_offline_ack {
                send_offline_ack(
                    &shared_tx,
                    &pending_sync,
                    &task_id,
                    &st,
                    task_json,
                    terminal,
                    Some(root_trace_id.clone()),
                    None,
                )
                .await;
            } else {
                send_sync_frame(
                    &shared_tx,
                    &pending_sync,
                    HubClientFrame::TaskSync {
                        task_id: task_id.clone(),
                        caller_id: caller_id.clone(),
                        state: st,
                        task_json,
                        terminal,
                        local_trace_id: Some(root_trace_id.clone()),
                    },
                )
                .await;
            }
            if terminal {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_hub_ws_url_maps_http_and_https_cleanly() {
        let u1 = build_hub_ws_url("http://127.0.0.1:17893/", "agent-bob").unwrap();
        assert_eq!(u1.as_str(), "ws://127.0.0.1:17893/ws?id=agent-bob");

        let u2 = build_hub_ws_url("https://a2a-hub.example.com", "agent-alice").unwrap();
        assert_eq!(u2.as_str(), "wss://a2a-hub.example.com/ws?id=agent-alice");

        let u3 = build_hub_ws_url("wss://a2a-hub.example.com/sub/ws", "node-1").unwrap();
        assert_eq!(u3.as_str(), "wss://a2a-hub.example.com/sub/ws?id=node-1");
    }

    #[test]
    fn split_str_chunks_preserves_utf8_boundaries() {
        let s = "hello-🚀-world";
        let chunks = split_str_chunks(s, 7);
        assert_eq!(chunks.concat(), s);
        assert!(chunks.iter().all(|c| c.len() <= 7));
    }
}
