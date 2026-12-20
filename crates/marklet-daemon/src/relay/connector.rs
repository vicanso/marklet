use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request};
use futures::StreamExt;
use marklet_core::config::gateway::{
    gateway_token_sha256_hex, load_gateway_runtime, GatewayConfigFile,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::RunEvent;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::gateway::a2a::{
    build_a2a_task_from_detail, build_a2a_task_from_run, detail_waiting_for_operator,
    extract_a2a_input, is_run_or_descendant, OPERATOR_WAIT_MESSAGE,
};
use crate::gateway::core::{
    collect_workspace_catalog_data, dispatch_published_run, is_terminal_run_status,
    resolve_published_target, resolve_workspace_ids, GatewayError, PublishedWorkflowView,
};
use crate::gateway::{router as gateway_router, router_for_relay_actor};
use crate::DaemonState;

use super::protocol::{
    RelayCatalogWorkflow, RelayDisconnectRequest, RelayForwardRequest, RelayForwardResponse,
    RelayForwardStreamChunk, RelayForwardStreamHead, RelayHeartbeatRequest,
    RelayInboxPullRequest, RelayInboxPullResponse, RelayInboxSyncRequest, RelayPulledTask,
    RelayRegisterRequest, RelayRegisterResponse, RelaySanitizedCatalog, RelayTokenVerifier,
    RelayTunnelEvent,
};

#[derive(Debug, Clone)]
pub struct RelayConnectorConfig {
    pub relay_url: String,
    pub relay_token: String,
    pub peer_id: String,
    pub heartbeat_interval: Duration,
    pub reconnect_interval: Duration,
    pub inbox_poll_interval: Duration,
}

impl Default for RelayConnectorConfig {
    fn default() -> Self {
        Self {
            relay_url: String::new(),
            relay_token: String::new(),
            peer_id: "default".to_string(),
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

    let ws_ids = resolve_workspace_ids(state, None, &cfg)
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

/// Starts the outbound `RelayConnector` loop that registers with `Relay`, maintains the SSE tunnel,
/// forwards live MCP/A2A traffic, and pulls/executes/syncs offline A2A inbox tasks.
pub fn start_relay_connector(
    state: Arc<DaemonState>,
    config: RelayConnectorConfig,
    stop_token: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let relay_base = config.relay_url.trim_end_matches('/').to_string();
        let active_pulled: Arc<Mutex<HashMap<String, String>>> =
            Arc::new(Mutex::new(HashMap::new()));

        loop {
            if state.is_shutting_down() || stop_token.is_cancelled() {
                break;
            }

            let session_res = run_connected_session(
                &state,
                &client,
                &relay_base,
                &config,
                &stop_token,
                &active_pulled,
            )
            .await;

            if state.is_shutting_down() || stop_token.is_cancelled() {
                break;
            }

            let _ = session_res;
            tokio::select! {
                _ = stop_token.cancelled() => break,
                _ = tokio::time::sleep(config.reconnect_interval.max(Duration::from_millis(25))) => {}
            }
        }
    })
}

async fn run_connected_session(
    state: &Arc<DaemonState>,
    client: &reqwest::Client,
    relay_base: &str,
    config: &RelayConnectorConfig,
    stop_token: &CancellationToken,
    active_pulled: &Arc<Mutex<HashMap<String, String>>>,
) -> Result<(), String> {
    let catalog = build_sanitized_catalog(state).await?;
    let reg_resp = client
        .post(format!("{relay_base}/_relay/v1/register"))
        .bearer_auth(&config.relay_token)
        .json(&RelayRegisterRequest {
            peer_id: config.peer_id.clone(),
            catalog,
        })
        .send()
        .await
        .map_err(|e| format!("relay register error: {e}"))?;
    if !reg_resp.status().is_success() {
        let txt = reg_resp.text().await.unwrap_or_default();
        return Err(format!("relay register rejected: {txt}"));
    }
    let reg: RelayRegisterResponse = reg_resp
        .json()
        .await
        .map_err(|e| format!("invalid relay register response: {e}"))?;
    let session_id = reg.session_id;

    let mut tunnel_url = reqwest::Url::parse(&format!("{relay_base}/_relay/v1/tunnel"))
        .map_err(|e| format!("invalid relay url: {e}"))?;
    tunnel_url
        .query_pairs_mut()
        .append_pair("peer_id", &config.peer_id)
        .append_pair("session_id", &session_id);

    let tunnel_resp = client
        .get(tunnel_url)
        .bearer_auth(&config.relay_token)
        .send()
        .await
        .map_err(|e| format!("relay tunnel connect error: {e}"))?;
    if !tunnel_resp.status().is_success() {
        let txt = tunnel_resp.text().await.unwrap_or_default();
        return Err(format!("relay tunnel rejected: {txt}"));
    }

    // Pull any pending offline inbox tasks right after tunnel opens
    pull_and_spawn_inbox_tasks(
        state,
        client,
        relay_base,
        config,
        &session_id,
        active_pulled,
    )
    .await;

    let mut byte_stream = tunnel_resp.bytes_stream();
    let mut sse_buf = String::new();
    let mut hb_tick = tokio::time::interval(config.heartbeat_interval.max(Duration::from_millis(25)));
    hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    hb_tick.tick().await;

    let mut pull_tick =
        tokio::time::interval(config.inbox_poll_interval.max(Duration::from_millis(25)));
    pull_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    pull_tick.tick().await;

    let mut events_rx = state.events_tx.subscribe();

    loop {
        if state.is_shutting_down() || stop_token.is_cancelled() {
            let _ = client
                .post(format!("{relay_base}/_relay/v1/disconnect"))
                .bearer_auth(&config.relay_token)
                .json(&RelayDisconnectRequest {
                    peer_id: config.peer_id.clone(),
                    session_id: session_id.clone(),
                })
                .send()
                .await;
            break;
        }

        tokio::select! {
            _ = stop_token.cancelled() => {
                let _ = client
                    .post(format!("{relay_base}/_relay/v1/disconnect"))
                    .bearer_auth(&config.relay_token)
                    .json(&RelayDisconnectRequest {
                        peer_id: config.peer_id.clone(),
                        session_id: session_id.clone(),
                    })
                    .send()
                    .await;
                break;
            }
            _ = hb_tick.tick() => {
                let resp = client
                    .post(format!("{relay_base}/_relay/v1/heartbeat"))
                    .bearer_auth(&config.relay_token)
                    .json(&RelayHeartbeatRequest {
                        peer_id: config.peer_id.clone(),
                        session_id: session_id.clone(),
                        catalog: None,
                    })
                    .send()
                    .await;
                if resp.is_err() || resp.as_ref().is_ok_and(|r| !r.status().is_success()) {
                    return Err("relay heartbeat failed".to_string());
                }
            }
            _ = pull_tick.tick() => {
                pull_and_spawn_inbox_tasks(
                    state,
                    client,
                    relay_base,
                    config,
                    &session_id,
                    active_pulled,
                ).await;
            }
            evt_res = events_rx.recv() => {
                if let Ok(RunEvent::WorkspaceChanged { .. }) = evt_res {
                    if let Ok(cat) = build_sanitized_catalog(state).await {
                        let _ = client
                            .post(format!("{relay_base}/_relay/v1/heartbeat"))
                            .bearer_auth(&config.relay_token)
                            .json(&RelayHeartbeatRequest {
                                peer_id: config.peer_id.clone(),
                                session_id: session_id.clone(),
                                catalog: Some(cat),
                            })
                            .send()
                            .await;
                    }
                }
            }
            chunk_opt = byte_stream.next() => {
                let Some(chunk_res) = chunk_opt else {
                    return Err("relay tunnel SSE stream ended".to_string());
                };
                let bytes = chunk_res.map_err(|e| format!("relay tunnel read error: {e}"))?;
                sse_buf.push_str(&String::from_utf8_lossy(&bytes));
                while let Some(pos) = sse_buf.find("\n\n") {
                    let block = sse_buf[..pos].to_string();
                    sse_buf.drain(..pos + 2);
                    for line in block.lines() {
                        let Some(raw) = line.strip_prefix("data:") else { continue };
                        let trimmed = raw.trim();
                        if trimmed.is_empty() { continue; }
                        let Ok(tunnel_evt) = serde_json::from_str::<RelayTunnelEvent>(trimmed) else { continue };
                        match tunnel_evt {
                            RelayTunnelEvent::ForwardRequest(fwd) => {
                                let state_c = state.clone();
                                let client_c = client.clone();
                                let base_c = relay_base.to_string();
                                let tok_c = config.relay_token.clone();
                                tokio::spawn(async move {
                                    handle_forwarded_request(state_c, client_c, base_c, tok_c, fwd).await;
                                });
                            }
                            RelayTunnelEvent::InboxAvailable { .. } => {
                                pull_and_spawn_inbox_tasks(
                                    state,
                                    client,
                                    relay_base,
                                    config,
                                    &session_id,
                                    active_pulled,
                                ).await;
                            }
                            RelayTunnelEvent::InboxCancel { task_id, local_trace_id } => {
                                let trace = match local_trace_id {
                                    Some(t) => Some(t),
                                    None => active_pulled.lock().await.get(&task_id).cloned(),
                                };
                                if let Some(tid) = trace {
                                    let _ = state.cancel_run(&tid).await;
                                }
                            }
                            RelayTunnelEvent::Ping => {}
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

async fn handle_forwarded_request(
    state: Arc<DaemonState>,
    client: reqwest::Client,
    relay_base: String,
    relay_token: String,
    fwd: RelayForwardRequest,
) {
    let method = Method::from_bytes(fwd.method.as_bytes()).unwrap_or(Method::POST);
    let mut req_builder = Request::builder().method(method).uri(&fwd.path);
    for (k, v) in &fwd.headers {
        if !k.eq_ignore_ascii_case("host") && !k.eq_ignore_ascii_case("content-length") {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
    }
    let body = if fwd.body.is_empty() {
        Body::empty()
    } else {
        Body::from(fwd.body)
    };
    let Ok(req) = req_builder.body(body) else {
        return;
    };

    let router = if let Some(actor) = fwd.verified_actor {
        let resolver = SecretResolver::new(state.marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);
        router_for_relay_actor(state.clone(), actor, cfg)
    } else {
        gateway_router(state.clone())
    };

    let Ok(resp) = router.oneshot(req).await;
    let status = resp.status().as_u16();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|val| (k.as_str().to_string(), val.to_string()))
        })
        .collect();
    let is_sse = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("text/event-stream"));

    if is_sse {
        let _ = client
            .post(format!("{relay_base}/_relay/v1/tunnel/respond_head"))
            .bearer_auth(&relay_token)
            .json(&RelayForwardStreamHead {
                request_id: fwd.request_id.clone(),
                status,
                headers,
            })
            .send()
            .await;
        let mut body_stream = resp.into_body().into_data_stream();
        while let Some(chunk_res) = body_stream.next().await {
            let Ok(chunk) = chunk_res else { break };
            let txt = String::from_utf8_lossy(&chunk).to_string();
            let _ = client
                .post(format!("{relay_base}/_relay/v1/tunnel/respond_chunk"))
                .bearer_auth(&relay_token)
                .json(&RelayForwardStreamChunk {
                    request_id: fwd.request_id.clone(),
                    data: txt,
                    done: false,
                })
                .send()
                .await;
        }
        let _ = client
            .post(format!("{relay_base}/_relay/v1/tunnel/respond_chunk"))
            .bearer_auth(&relay_token)
            .json(&RelayForwardStreamChunk {
                request_id: fwd.request_id,
                data: String::new(),
                done: true,
            })
            .send()
            .await;
    } else {
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .map(|b| b.to_vec())
            .unwrap_or_default();
        let _ = client
            .post(format!("{relay_base}/_relay/v1/tunnel/respond"))
            .bearer_auth(&relay_token)
            .json(&RelayForwardResponse {
                request_id: fwd.request_id,
                status,
                headers,
                body: bytes,
            })
            .send()
            .await;
    }
}

async fn pull_and_spawn_inbox_tasks(
    state: &Arc<DaemonState>,
    client: &reqwest::Client,
    relay_base: &str,
    config: &RelayConnectorConfig,
    session_id: &str,
    active_pulled: &Arc<Mutex<HashMap<String, String>>>,
) {
    let Ok(resp) = client
        .post(format!("{relay_base}/_relay/v1/inbox/pull"))
        .bearer_auth(&config.relay_token)
        .json(&RelayInboxPullRequest {
            peer_id: config.peer_id.clone(),
            session_id: session_id.to_string(),
            limit: 16,
        })
        .send()
        .await
    else {
        return;
    };
    if !resp.status().is_success() {
        return;
    }
    let Ok(pulled) = resp.json::<RelayInboxPullResponse>().await else {
        return;
    };
    for task in pulled.tasks {
        let state_c = state.clone();
        let client_c = client.clone();
        let base_c = relay_base.to_string();
        let cfg_c = config.clone();
        let sid_c = session_id.to_string();
        let map_c = active_pulled.clone();
        tokio::spawn(async move {
            execute_and_sync_pulled_task(state_c, client_c, base_c, cfg_c, sid_c, task, map_c)
                .await;
        });
    }
}

async fn resolve_pulled_target(
    state: &DaemonState,
    cfg: &GatewayConfigFile,
    task: &RelayPulledTask,
) -> Result<PublishedWorkflowView, GatewayError> {
    let ws_opt = task.workspace_id.as_deref();
    if let Some(ref skill) = task.skill_id {
        return resolve_published_target(state, ws_opt, cfg, skill, &task.actor).await;
    }
    let available =
        crate::gateway::core::list_published_workflows(state, ws_opt, cfg, &task.actor).await?;
    if available.len() == 1 {
        return Ok(available.into_iter().next().expect("single workflow"));
    }
    if available.is_empty() {
        return Err(GatewayError::WorkflowNotFound(
            "not_found: no permitted published workflows available".to_string(),
        ));
    }
    Err(GatewayError::InvalidParams(
        "missing skillId/workflow for pulled offline task".to_string(),
    ))
}

async fn send_inbox_sync(
    client: &reqwest::Client,
    relay_base: &str,
    config: &RelayConnectorConfig,
    session_id: &str,
    task_id: &str,
    state_str: &str,
    local_trace_id: Option<String>,
    task_json: Value,
    terminal: bool,
) {
    let _ = client
        .post(format!("{relay_base}/_relay/v1/inbox/sync"))
        .bearer_auth(&config.relay_token)
        .json(&RelayInboxSyncRequest {
            peer_id: config.peer_id.clone(),
            session_id: session_id.to_string(),
            task_id: task_id.to_string(),
            state: state_str.to_string(),
            local_trace_id,
            task_json,
            terminal,
        })
        .send()
        .await;
}

async fn execute_and_sync_pulled_task(
    state: Arc<DaemonState>,
    client: reqwest::Client,
    relay_base: String,
    config: RelayConnectorConfig,
    session_id: String,
    task: RelayPulledTask,
    active_pulled: Arc<Mutex<HashMap<String, String>>>,
) {
    if task.actor.is_local() || task.actor.id.eq_ignore_ascii_case("local") {
        let failed = json!({
            "id": task.task_id,
            "contextId": task.context_id,
            "sessionId": task.context_id,
            "kind": "task",
            "status": {
                "state": "failed",
                "message": { "role": "agent", "parts": [{ "kind": "text", "text": "forbidden: local actor rejected" }] },
                "timestamp": chrono::Utc::now().to_rfc3339()
            },
            "artifacts": []
        });
        send_inbox_sync(
            &client,
            &relay_base,
            &config,
            &session_id,
            &task.task_id,
            "failed",
            None,
            failed,
            true,
        )
        .await;
        return;
    }

    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, _) = load_gateway_runtime(&state.marklet_home, &resolver, &redactor);

    let target = match resolve_pulled_target(&state, &cfg, &task).await {
        Ok(t) => t,
        Err(err) => {
            let failed = json!({
                "id": task.task_id,
                "contextId": task.context_id,
                "sessionId": task.context_id,
                "kind": "task",
                "status": {
                    "state": "failed",
                    "message": { "role": "agent", "parts": [{ "kind": "text", "text": err.message() }] },
                    "timestamp": chrono::Utc::now().to_rfc3339()
                },
                "artifacts": []
            });
            send_inbox_sync(
                &client,
                &relay_base,
                &config,
                &session_id,
                &task.task_id,
                "failed",
                None,
                failed,
                true,
            )
            .await;
            return;
        }
    };

    let input = match extract_a2a_input(&task.params, &target.parsed) {
        Ok(v) => v,
        Err(err) => {
            let failed = json!({
                "id": task.task_id,
                "contextId": task.context_id,
                "sessionId": task.context_id,
                "kind": "task",
                "status": {
                    "state": "failed",
                    "message": { "role": "agent", "parts": [{ "kind": "text", "text": err.message() }] },
                    "timestamp": chrono::Utc::now().to_rfc3339()
                },
                "artifacts": []
            });
            send_inbox_sync(
                &client,
                &relay_base,
                &config,
                &session_id,
                &task.task_id,
                "failed",
                None,
                failed,
                true,
            )
            .await;
            return;
        }
    };

    let conv_key = if target.has_conversation {
        Some(task.context_id.clone())
    } else {
        None
    };

    let mut rx = state.events_tx.subscribe();
    let initial_run = match dispatch_published_run(
        &state,
        &target,
        input,
        conv_key,
        Some(task.context_id.clone()),
        "a2a",
    )
    .await
    {
        Ok(r) => r,
        Err(err) => {
            let failed = json!({
                "id": task.task_id,
                "contextId": task.context_id,
                "sessionId": task.context_id,
                "kind": "task",
                "status": {
                    "state": "failed",
                    "message": { "role": "agent", "parts": [{ "kind": "text", "text": err.message() }] },
                    "timestamp": chrono::Utc::now().to_rfc3339()
                },
                "artifacts": []
            });
            send_inbox_sync(
                &client,
                &relay_base,
                &config,
                &session_id,
                &task.task_id,
                "failed",
                None,
                failed,
                true,
            )
            .await;
            return;
        }
    };

    let root_trace_id = initial_run.trace_id.clone();
    active_pulled
        .lock()
        .await
        .insert(task.task_id.clone(), root_trace_id.clone());

    let mut working_json = build_a2a_task_from_run(&initial_run);
    working_json["status"]["state"] = json!("working");
    send_inbox_sync(
        &client,
        &relay_base,
        &config,
        &session_id,
        &task.task_id,
        "working",
        Some(root_trace_id.clone()),
        working_json,
        false,
    )
    .await;

    let mut known_traces = HashSet::from([root_trace_id.clone()]);
    let mut last_wait_op = false;
    let mut poll_tick = tokio::time::interval(Duration::from_millis(120));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
            if is_terminal_run_status(detail.run.status) {
                let final_json = build_a2a_task_from_detail(&detail);
                let st_str = final_json["status"]["state"]
                    .as_str()
                    .unwrap_or("completed")
                    .to_string();
                send_inbox_sync(
                    &client,
                    &relay_base,
                    &config,
                    &session_id,
                    &task.task_id,
                    &st_str,
                    Some(root_trace_id.clone()),
                    final_json,
                    true,
                )
                .await;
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
                send_inbox_sync(
                    &client,
                    &relay_base,
                    &config,
                    &session_id,
                    &task.task_id,
                    "working",
                    Some(root_trace_id.clone()),
                    mid_json,
                    false,
                )
                .await;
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
                                send_inbox_sync(
                                    &client,
                                    &relay_base,
                                    &config,
                                    &session_id,
                                    &task.task_id,
                                    "working",
                                    Some(root_trace_id.clone()),
                                    mid_json,
                                    false,
                                ).await;
                            }
                        }
                    }
                    Ok(RunEvent::HumanInputRequested { trace_id, .. }) => {
                        if is_run_or_descendant(&state, &root_trace_id, &trace_id, &mut known_traces).await && !last_wait_op {
                            last_wait_op = true;
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                let mid_json = build_a2a_task_from_detail(&detail);
                                send_inbox_sync(
                                    &client,
                                    &relay_base,
                                    &config,
                                    &session_id,
                                    &task.task_id,
                                    "working",
                                    Some(root_trace_id.clone()),
                                    mid_json,
                                    false,
                                ).await;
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
                        send_inbox_sync(
                            &client,
                            &relay_base,
                            &config,
                            &session_id,
                            &task.task_id,
                            &st_str,
                            Some(root_trace_id.clone()),
                            final_json,
                            true,
                        )
                        .await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        }
    }

    active_pulled.lock().await.remove(&task.task_id);
}
