use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{
    gateway_token_sha256_hex, load_gateway_runtime, GatewayConfigFile, DEFAULT_PKI_CACHE_TTL_SECS,
};
use marklet_core::config::identity::{
    is_eddsa_jwt_token, sign_request_eddsa_jwt, validate_agent_id,
    verify_offline_eddsa_jwt_with_store, DEFAULT_OFFLINE_TASK_TTL_SECS,
};
use marklet_core::config::networks::discover_advertisable_lan_urls;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::RunEvent;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::gateway::a2a::{
    build_a2a_task_from_detail, build_a2a_task_from_run, detail_waiting_for_operator,
    extract_a2a_input, extract_context_id, is_run_or_descendant, resolve_a2a_target,
    OPERATOR_WAIT_MESSAGE,
};
use crate::gateway::auth::{authenticate_gateway_bearer, extract_bearer_token, GatewayAuthContext};
use crate::gateway::core::{
    collect_workspace_catalog_data, dispatch_published_run_with_trace_id, is_terminal_run_status,
    GatewayError,
};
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
    let skills: Vec<Value> = cat
        .workflows
        .iter()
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

    let card = json!({
        "name": cat.agent_name.clone().unwrap_or_else(|| "Marklet".to_string()),
        "description": cat.agent_description.clone().unwrap_or_else(|| "Marklet Published Workflows A2A Gateway".to_string()),
        "version": cat.agent_version.clone().unwrap_or_else(|| marklet_core::engine_version().to_string()),
        "capabilities": {
            "streaming": true,
            "pushNotifications": false,
            "stateTransitionHistory": true
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "securitySchemes": {
            "agentJwt": {
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "JWT"
            },
            "staticBearer": {
                "type": "http",
                "scheme": "bearer"
            }
        },
        "security": [
            { "agentJwt": [] },
            { "staticBearer": [] }
        ],
        "skills": skills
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
        let base_backoff = config.reconnect_interval.max(Duration::from_millis(25));
        let max_backoff = Duration::from_secs(30).max(base_backoff.saturating_mul(16));
        let mut backoff = base_backoff;

        loop {
            if state.is_shutting_down() || stop_token.is_cancelled() {
                state.hub_connected.store(false, Ordering::Relaxed);
                break;
            }

            let was_connected = run_connected_ws_session(
                &state,
                &config,
                &stop_token,
                &active_pulled,
            )
            .await;

            state.hub_connected.store(false, Ordering::Relaxed);

            if state.is_shutting_down() || stop_token.is_cancelled() {
                break;
            }

            match was_connected {
                Ok(true) => backoff = base_backoff,
                Ok(false) | Err(_) => {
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
) -> Result<bool, String> {
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
    let identity = state.effective_identity().await?;
    let agent_id = match config
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(explicit) => validate_agent_id(explicit)?,
        None => state.effective_agent_id(&cfg).await?,
    };

    let ws_url = build_hub_ws_url(&config.relay_url, &agent_id)?;
    let hub_http_base = build_hub_http_base(&config.relay_url)?;
    let jwt = sign_request_eddsa_jwt(&identity, Some(&agent_id), "hub", b"")?;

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

    state.hub_connected.store(true, Ordering::Relaxed);
    let (mut sink, mut stream) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<HubClientFrame>(128);

    // Send initial `register` frame
    let catalog = build_sanitized_catalog(state).await?;
    let (card, mcp_tools) = build_card_and_mcp_from_catalog(&catalog);
    let lan_urls = resolve_lan_urls_for_registration(state, &cfg, config).await;
    let verifiers = catalog.token_verifiers.clone();
    let _ = out_tx
        .send(HubClientFrame::Register {
            lan_urls,
            card,
            mcp_tools,
            token_verifiers: verifiers,
            catalog: Some(catalog),
        })
        .await;

    // Initial PKI directory sync (best-effort; legacy relays may not enforce PKI)
    let fallback_tok = if config.relay_token.trim().is_empty() {
        None
    } else {
        Some(config.relay_token.trim())
    };
    let _ = state
        .sync_pki_directory_from_hub(&hub_http_base, Some(&agent_id), fallback_tok)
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
    let mut connected_ok = true;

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
            out_opt = out_rx.recv() => {
                let Some(frame) = out_opt else { break };
                let Ok(txt) = serde_json::to_string(&frame) else { continue };
                if txt.len() > 1_048_576 {
                    continue;
                }
                if sink.send(WsMessage::Text(txt.into())).await.is_err() {
                    connected_ok = false;
                    break;
                }
            }
            _ = hb_tick.tick() => {
                if out_tx.send(HubClientFrame::Ping).await.is_err() {
                    connected_ok = false;
                    break;
                }
            }
            _ = pki_tick.tick() => {
                let state_c = state.clone();
                let base_c = hub_http_base.clone();
                let aid_c = agent_id.clone();
                let tok_c = fallback_tok.map(ToString::to_string);
                tokio::spawn(async move {
                    let _ = state_c
                        .sync_pki_directory_from_hub(&base_c, Some(&aid_c), tok_c.as_deref())
                        .await;
                });
            }
            evt_res = events_rx.recv() => {
                if let Ok(RunEvent::WorkspaceChanged { .. }) = evt_res {
                    if let Ok(cat) = build_sanitized_catalog(state).await {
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
                        }).await;
                    }
                }
            }
            in_opt = stream.next() => {
                let Some(msg_res) = in_opt else {
                    connected_ok = false;
                    break;
                };
                let Ok(msg) = msg_res else {
                    connected_ok = false;
                    break;
                };
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(server_frame) = serde_json::from_str::<HubServerFrame>(txt.as_str()) else {
                            continue;
                        };
                        match server_frame {
                            HubServerFrame::Registered { egress_hash, .. } => {
                                state.set_self_egress_hash(Some(egress_hash)).await;
                            }
                            HubServerFrame::Pong => {}
                            HubServerFrame::PkiRevoked { agent_id: revoked_id, revoked_at } => {
                                let _ = state.revoke_pki_entry(&revoked_id, Some(revoked_at)).await;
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
                                tokio::spawn(async move {
                                    handle_forwarded_ws_request(
                                        state_c,
                                        tx_c,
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
                                verified_actor,
                            } => {
                                let state_c = state.clone();
                                let tx_c = out_tx.clone();
                                let base_c = hub_http_base.clone();
                                let aid_c = agent_id.clone();
                                let tok_c = fallback_tok.map(ToString::to_string);
                                let map_c = active_pulled.clone();
                                tokio::spawn(async move {
                                    execute_and_sync_offline_task(
                                        state_c,
                                        tx_c,
                                        base_c,
                                        aid_c,
                                        tok_c,
                                        offline_ttl_secs,
                                        task_id,
                                        caller_id,
                                        auth_header,
                                        payload,
                                        enqueued_at,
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
                        connected_ok = false;
                        break;
                    }
                    WsMessage::Binary(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                }
            }
        }
    }

    Ok(connected_ok)
}

#[allow(clippy::too_many_arguments)]
async fn handle_forwarded_ws_request(
    state: Arc<DaemonState>,
    out_tx: mpsc::Sender<HubClientFrame>,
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
        let _ = out_tx
            .send(HubClientFrame::ForwardRes {
                request_id,
                status: 413,
                headers: vec![("content-type".to_string(), "application/json".to_string())],
                body_b64: STANDARD.encode(&err_bytes),
            })
            .await;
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
        let _ = out_tx
            .send(HubClientFrame::StreamStart {
                request_id: request_id.clone(),
                status,
                headers: resp_headers,
            })
            .await;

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
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        let _ = out_tx
            .send(HubClientFrame::StreamEnd {
                request_id,
                error: None,
            })
            .await;

        if let Some(tid) = observed_task_id {
            if let Ok(Some(detail)) = state.store.get_run_detail(&tid).await {
                let task_json = build_a2a_task_from_detail(&detail);
                let st_str = task_json["status"]["state"]
                    .as_str()
                    .unwrap_or("working")
                    .to_string();
                let terminal = is_terminal_run_status(detail.run.status);
                let _ = out_tx
                    .send(HubClientFrame::TaskSync {
                        task_id: tid.clone(),
                        caller_id: caller_id.clone(),
                        state: st_str,
                        task_json,
                        terminal,
                        local_trace_id: Some(tid.clone()),
                    })
                    .await;
                if !terminal {
                    monitor_run_and_sync(state, out_tx, tid.clone(), tid, caller_id, false).await;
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
            let _ = out_tx
                .send(HubClientFrame::ForwardRes {
                    request_id,
                    status: 413,
                    headers: vec![("content-type".to_string(), "application/json".to_string())],
                    body_b64: STANDARD.encode(&err_bytes),
                })
                .await;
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

    let _ = out_tx
        .send(HubClientFrame::ForwardRes {
            request_id,
            status,
            headers: resp_headers,
            body_b64: STANDARD.encode(&bytes),
        })
        .await;

    if let Some(task_json) = parsed_task {
        if let Some(tid) = task_json["id"].as_str().map(ToString::to_string) {
            let st_str = task_json["status"]["state"]
                .as_str()
                .unwrap_or("working")
                .to_string();
            let terminal = matches!(
                st_str.as_str(),
                "completed" | "failed" | "rejected" | "canceled"
            );
            let _ = out_tx
                .send(HubClientFrame::TaskSync {
                    task_id: tid.clone(),
                    caller_id: caller_id.clone(),
                    state: st_str,
                    task_json,
                    terminal,
                    local_trace_id: Some(tid.clone()),
                })
                .await;
            if !terminal {
                monitor_run_and_sync(state, out_tx, tid.clone(), tid, caller_id, false).await;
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

async fn send_offline_ack(
    out_tx: &mpsc::Sender<HubClientFrame>,
    task_id: &str,
    status: &str,
    task_json: Value,
    terminal: bool,
    local_trace_id: Option<String>,
    error: Option<String>,
) {
    let _ = out_tx
        .send(HubClientFrame::OfflineAck {
            task_id: task_id.to_string(),
            status: status.to_string(),
            task_json,
            terminal,
            local_trace_id,
            error,
        })
        .await;
}

#[allow(clippy::too_many_arguments)]
async fn execute_and_sync_offline_task(
    state: Arc<DaemonState>,
    out_tx: mpsc::Sender<HubClientFrame>,
    hub_http_base: String,
    agent_id: String,
    fallback_bearer: Option<String>,
    offline_task_ttl_secs: i64,
    task_id: String,
    caller_id: String,
    auth_header: String,
    payload: String,
    enqueued_at: i64,
    verified_actor: Option<Actor>,
    active_pulled: Arc<Mutex<HashMap<String, String>>>,
) {
    let parsed_req: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
    let params = parsed_req.get("params").cloned().unwrap_or(Value::Null);
    let context_id = extract_context_id(&params);

    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

    let mut hdr_map = axum::http::HeaderMap::new();
    if let Ok(hv) = axum::http::HeaderValue::from_str(&auth_header) {
        hdr_map.insert(axum::http::header::AUTHORIZATION, hv);
    }
    let Some(bearer) = extract_bearer_token(&hdr_map) else {
        let rej = offline_error_task_json(
            &task_id,
            &context_id,
            "rejected",
            "unauthorized: missing bearer credential on offline task",
        );
        send_offline_ack(&out_tx, &task_id, "rejected", rej, true, None, Some("missing_auth".to_string())).await;
        return;
    };

    let actor = if is_eddsa_jwt_token(bearer) {
        let mut pki = state.get_pki_directory().await;
        if pki.get_active_public_key(&caller_id).is_none() {
            if let Ok(refreshed) = state
                .sync_pki_directory_from_hub(&hub_http_base, Some(&agent_id), fallback_bearer.as_deref())
                .await
            {
                pki = refreshed;
            }
        }
        let expected_aud = state
            .effective_agent_id(&cfg)
            .await
            .unwrap_or_else(|_| agent_id.clone());
        let now_secs = Utc::now().timestamp();
        match verify_offline_eddsa_jwt_with_store(
            bearer,
            &pki,
            &state.store,
            &expected_aud,
            payload.as_bytes(),
            enqueued_at,
            now_secs,
            offline_task_ttl_secs,
        )
        .await
        {
            Ok(Some(claims)) => Actor {
                kind: ActorKind::System,
                id: claims.iss,
                display_name: None,
                groups: Vec::new(),
            },
            Ok(None) => {
                // Duplicate (iss, jti) in durable a2a_processed_jtis: ack without re-executing!
                if let Ok(Some(detail)) = state.store.get_run_detail(&task_id).await {
                    let tj = build_a2a_task_from_detail(&detail);
                    let st = tj["status"]["state"].as_str().unwrap_or("completed").to_string();
                    let terminal = is_terminal_run_status(detail.run.status);
                    let tid_owned = task_id.clone();
                    send_offline_ack(&out_tx, &task_id, &st, tj, terminal, Some(tid_owned), None).await;
                } else {
                    let rej = offline_error_task_json(
                        &task_id,
                        &context_id,
                        "rejected",
                        "replay_detected: duplicate jti",
                    );
                    send_offline_ack(
                        &out_tx,
                        &task_id,
                        "rejected",
                        rej,
                        true,
                        None,
                        Some("replay_detected".to_string()),
                    )
                    .await;
                }
                return;
            }
            Err(err) => {
                let rej = offline_error_task_json(&task_id, &context_id, "rejected", &err);
                send_offline_ack(&out_tx, &task_id, "rejected", rej, true, None, Some(err)).await;
                return;
            }
        }
    } else if let Some(a) = verified_actor {
        if a.is_local() || a.id.eq_ignore_ascii_case("local") {
            let rej = offline_error_task_json(
                &task_id,
                &context_id,
                "rejected",
                "forbidden: local actor rejected",
            );
            send_offline_ack(&out_tx, &task_id, "rejected", rej, true, None, Some("local_actor_forbidden".to_string())).await;
            return;
        }
        a
    } else if let Some((_, a)) = authenticate_gateway_bearer(&state, bearer) {
        a
    } else {
        let rej = offline_error_task_json(
            &task_id,
            &context_id,
            "rejected",
            "unauthorized: invalid static bearer credential on offline task",
        );
        send_offline_ack(&out_tx, &task_id, "rejected", rej, true, None, Some("unauthorized".to_string())).await;
        return;
    };

    if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
        let rej = offline_error_task_json(
            &task_id,
            &context_id,
            "rejected",
            "forbidden: local actor rejected",
        );
        send_offline_ack(&out_tx, &task_id, "rejected", rej, true, None, Some("local_actor_forbidden".to_string())).await;
        return;
    }

    let auth_ctx = GatewayAuthContext { actor, config: cfg };
    let target = match resolve_a2a_target(&state, None, &auth_ctx, &params).await {
        Ok(t) => t,
        Err(err) => {
            let st = if matches!(err, GatewayError::Forbidden(_)) {
                "rejected"
            } else {
                "failed"
            };
            let failed = offline_error_task_json(&task_id, &context_id, st, err.message());
            send_offline_ack(
                &out_tx,
                &task_id,
                st,
                failed,
                true,
                None,
                Some(err.message().to_string()),
            )
            .await;
            return;
        }
    };

    let input = match extract_a2a_input(&params, &target.parsed) {
        Ok(v) => v,
        Err(err) => {
            let failed = offline_error_task_json(&task_id, &context_id, "failed", err.message());
            send_offline_ack(
                &out_tx,
                &task_id,
                "failed",
                failed,
                true,
                None,
                Some(err.message().to_string()),
            )
            .await;
            return;
        }
    };

    let conv_key = if target.has_conversation {
        Some(context_id.clone())
    } else {
        None
    };

    let initial_run = match dispatch_published_run_with_trace_id(
        &state,
        &target,
        input,
        conv_key,
        Some(context_id.clone()),
        "a2a",
        Some(task_id.clone()),
    )
    .await
    {
        Ok(r) => r,
        Err(err) => {
            let failed = offline_error_task_json(&task_id, &context_id, "failed", err.message());
            send_offline_ack(
                &out_tx,
                &task_id,
                "failed",
                failed,
                true,
                None,
                Some(err.message().to_string()),
            )
            .await;
            return;
        }
    };

    let root_trace_id = initial_run.trace_id.clone();
    active_pulled
        .lock()
        .await
        .insert(task_id.clone(), root_trace_id.clone());

    let mut working_json = build_a2a_task_from_run(&initial_run);
    working_json["status"]["state"] = json!("working");
    send_offline_ack(
        &out_tx,
        &task_id,
        "working",
        working_json,
        false,
        Some(root_trace_id.clone()),
        None,
    )
    .await;

    monitor_run_and_sync(state, out_tx, task_id.clone(), root_trace_id, None, true).await;
    active_pulled.lock().await.remove(&task_id);
}

async fn monitor_run_and_sync(
    state: Arc<DaemonState>,
    out_tx: mpsc::Sender<HubClientFrame>,
    task_id: String,
    root_trace_id: String,
    caller_id: Option<String>,
    is_offline_ack: bool,
) {
    let mut rx = state.events_tx.subscribe();
    let mut known_traces = HashSet::from([root_trace_id.clone()]);
    let mut last_wait_op = false;
    let mut poll_tick = tokio::time::interval(Duration::from_millis(120));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let emit = |st_str: String, task_json: Value, terminal: bool| {
        let out_tx = out_tx.clone();
        let task_id = task_id.clone();
        let ltid = Some(root_trace_id.clone());
        let cid = caller_id.clone();
        async move {
            if is_offline_ack {
                send_offline_ack(&out_tx, &task_id, &st_str, task_json, terminal, ltid, None).await;
            } else {
                let _ = out_tx
                    .send(HubClientFrame::TaskSync {
                        task_id,
                        caller_id: cid,
                        state: st_str,
                        task_json,
                        terminal,
                        local_trace_id: ltid,
                    })
                    .await;
            }
        }
    };

    loop {
        if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
            if is_terminal_run_status(detail.run.status) {
                let final_json = build_a2a_task_from_detail(&detail);
                let st_str = final_json["status"]["state"]
                    .as_str()
                    .unwrap_or("completed")
                    .to_string();
                emit(st_str, final_json, true).await;
                break;
            }
            let wait_op = detail_waiting_for_operator(&detail);
            if wait_op != last_wait_op {
                last_wait_op = wait_op;
                let mut mid_json = build_a2a_task_from_detail(&detail);
                if wait_op {
                    mid_json["status"]["message"] = json!({
                        "role": "agent",
                        "parts": [{ "kind": "text", "text": OPERATOR_WAIT_MESSAGE }]
                    });
                }
                emit("working".to_string(), mid_json, false).await;
            }
        }

        tokio::select! {
            _ = poll_tick.tick() => {}
            evt_res = rx.recv() => {
                match evt_res {
                    Ok(RunEvent::ApprovalRequested { approval, .. }) => {
                        if is_run_or_descendant(&state, &root_trace_id, &approval.trace_id, &mut known_traces).await && !last_wait_op {
                            last_wait_op = true;
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                let mid_json = build_a2a_task_from_detail(&detail);
                                emit("working".to_string(), mid_json, false).await;
                            }
                        }
                    }
                    Ok(RunEvent::HumanInputRequested { trace_id, .. }) => {
                        if is_run_or_descendant(&state, &root_trace_id, &trace_id, &mut known_traces).await && !last_wait_op {
                            last_wait_op = true;
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                let mid_json = build_a2a_task_from_detail(&detail);
                                emit("working".to_string(), mid_json, false).await;
                            }
                        }
                    }
                    Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == root_trace_id => {
                        let final_json = match state.store.get_run_detail(&root_trace_id).await {
                            Ok(Some(detail)) => build_a2a_task_from_detail(&detail),
                            _ => build_a2a_task_from_run(&run),
                        };
                        let st_str = final_json["status"]["state"]
                            .as_str()
                            .unwrap_or("completed")
                            .to_string();
                        emit(st_str, final_json, true).await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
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
