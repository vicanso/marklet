use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use marklet_core::config::gateway::gateway_file_path;
use marklet_core::config::identity::{
    init_or_rotate_identity, sign_probe_challenge, upsert_pki_entry, verify_live_eddsa_jwt,
    PkiAgentEntry, PkiDirectorySnapshot, PkiKeyStatus, ReplayJtiCache,
};
use marklet_core::config::networks::is_lan_url_allowed_for_egress;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::A2aPeerConfig;
use marklet_core::registry::a2a::{A2aPeerPool, A2aPeerState, MAX_RELAY_BODY_BYTES};
use marklet_daemon::routes::router;
use marklet_daemon::{DaemonConfig, DaemonState, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::RwLock;
use tower::ServiceExt;

#[derive(Deserialize)]
struct ProbeQuery {
    #[serde(default)]
    challenge: Option<String>,
}

async fn bind_router(app: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

fn default_peer_cfg(name: &str, agent_id: &str) -> A2aPeerConfig {
    A2aPeerConfig {
        name: name.to_string(),
        agent_id: Some(agent_id.to_string()),
        hub_url: None,
        url: None,
        auth_token: None,
        require_approval_skills: Vec::new(),
        side_effect_skills: Vec::new(),
        timeout_ms: 5_000,
        max_output_chars: 32_000,
        refresh_interval_secs: 300,
        source_file: None,
    }
}

fn write_hub_gateway_yaml(home: &std::path::Path, hub_url: &str) {
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::write(
        gateway_file_path(home),
        format!(
            "hub:\n  enabled: true\n  url: \"{hub_url}\"\n  lan_advertise: false\n",
        ),
    )
    .unwrap();
}

#[derive(Clone)]
struct MockHubState {
    caller_egress_hash: Arc<RwLock<Option<String>>>,
    target_egress_hash: Arc<RwLock<Option<String>>>,
    target_status: Arc<RwLock<String>>,
    target_lan_urls: Arc<RwLock<Vec<String>>>,
    target_public_key: String,
    target_card: Value,
    relay_rpc_calls: Arc<AtomicUsize>,
    relay_card_calls: Arc<AtomicUsize>,
    last_relay_aud: Arc<RwLock<Option<String>>>,
}

async fn mock_hub_get_agent(
    State(st): State<MockHubState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if id != "node-b" {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response();
    }
    let status = st.target_status.read().await.clone();
    let lan_urls = st.target_lan_urls.read().await.clone();
    let egress_hash = st.target_egress_hash.read().await.clone();
    let caller_egress_hash = st.caller_egress_hash.read().await.clone();
    Json(json!({
        "agent_id": "node-b",
        "public_key": st.target_public_key,
        "status": status,
        "egress_hash": egress_hash,
        "lan_urls": lan_urls,
        "card": st.target_card,
        "online": true,
        "updated_at": chrono::Utc::now().timestamp_millis(),
        "caller_egress_hash": caller_egress_hash,
    }))
    .into_response()
}

async fn mock_hub_relay_card(
    State(st): State<MockHubState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    st.relay_card_calls.fetch_add(1, Ordering::SeqCst);
    if id != "node-b" {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response();
    }
    Json(st.target_card.clone()).into_response()
}

async fn mock_hub_relay_a2a(
    State(st): State<MockHubState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    st.relay_rpc_calls.fetch_add(1, Ordering::SeqCst);
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some(tok) = auth.strip_prefix("Bearer ") {
            // Decode payload claim `aud` cleanly to confirm caller signed with aud=target_id.
            let parts: Vec<&str> = tok.split('.').collect();
            if parts.len() == 3 {
                if let Ok(raw) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1]) {
                    if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                        *st.last_relay_aud.write().await =
                            v.get("aud").and_then(|a| a.as_str()).map(ToString::to_string);
                    }
                }
            }
        }
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    let rpc_id = req.get("id").cloned().unwrap_or(json!("1"));
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let tid = req
        .pointer("/params/id")
        .and_then(|v| v.as_str())
        .unwrap_or("tsk_hub");
    Json(json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "id": tid,
            "kind": "task",
            "status": { "state": "completed" },
            "artifacts": [{
                "artifactId": "art_hub",
                "name": "output",
                "parts": [{ "kind": "data", "data": { "via": "hub", "method": method, "target": id } }]
            }]
        }
    }))
}

fn spawn_mock_hub_router(st: MockHubState) -> Router {
    Router::new()
        .route("/agents/{id}", get(mock_hub_get_agent))
        .route(
            "/relay/{id}/.well-known/agent-card.json",
            get(mock_hub_relay_card),
        )
        .route("/relay/{id}", post(mock_hub_relay_a2a))
        .with_state(st)
}

#[tokio::test]
async fn hybrid_a2a_falls_back_to_hub_on_collided_private_ip_and_200ms_timeout() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_fake = TempDir::new().unwrap();

    let id_a = init_or_rotate_identity(dir_a.path(), Some("node-a"), true).unwrap();
    let id_b = init_or_rotate_identity(dir_b.path(), Some("node-b"), true).unwrap();
    let id_fake = init_or_rotate_identity(dir_fake.path(), Some("impostor"), true).unwrap();

    let sample_card = json!({
        "name": "node-b",
        "url": "/a2a",
        "skills": [{
            "id": "ping",
            "name": "ping",
            "description": "Ping skill",
            "inputSchema": { "type": "object", "properties": { "msg": { "type": "string" } } }
        }]
    });

    // 1. Impostor LAN server returning HTTP 200 JSON Agent Card signed by wrong key!
    let impostor_rpc_hits = Arc::new(AtomicUsize::new(0));
    let impostor_hits_c = impostor_rpc_hits.clone();
    let card_for_fake = sample_card.clone();
    let fake_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move |Query(q): Query<ProbeQuery>| {
                let id_fake = id_fake.clone();
                let card = card_for_fake.clone();
                async move {
                    let nonce = q.challenge.unwrap_or_default();
                    let sig = sign_probe_challenge(&id_fake, &nonce).unwrap();
                    (
                        [("X-Marklet-Probe-Signature", sig)],
                        Json(card),
                    )
                }
            }),
        )
        .route(
            "/a2a",
            post(move || {
                impostor_hits_c.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::OK }
            }),
        );
    let (fake_addr, _fake_handle) = bind_router(fake_app).await;

    let hub_st = MockHubState {
        caller_egress_hash: Arc::new(RwLock::new(Some("same-nat".to_string()))),
        target_egress_hash: Arc::new(RwLock::new(Some("same-nat".to_string()))),
        target_status: Arc::new(RwLock::new("active".to_string())),
        target_lan_urls: Arc::new(RwLock::new(vec![format!("http://{fake_addr}")])),
        target_public_key: id_b.public_key_b64().to_string(),
        target_card: sample_card.clone(),
        relay_rpc_calls: Arc::new(AtomicUsize::new(0)),
        relay_card_calls: Arc::new(AtomicUsize::new(0)),
        last_relay_aud: Arc::new(RwLock::new(None)),
    };
    let (hub_addr, _hub_handle) = bind_router(spawn_mock_hub_router(hub_st.clone())).await;
    write_hub_gateway_yaml(dir_a.path(), &format!("http://{hub_addr}"));

    let pool = A2aPeerPool::new(dir_a.path().to_path_buf());
    let cfg = default_peer_cfg("peer_b", "node-b");
    let resolver = SecretResolver::new(dir_a.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();

    let status = pool.refresh_peer(&cfg, &resolver, &redactor).await.unwrap();
    assert_eq!(status.state, A2aPeerState::Connected);
    assert_eq!(status.transport.as_deref(), Some("hub"));

    let tools = pool.all_tools().await;
    let (_, ping_tool) = tools.iter().find(|(_, t)| t.tool_name == "peer_b.ping").unwrap();
    let (out, tr) = pool
        .execute_tool(
            "peer_b",
            &ping_tool.kind,
            &ping_tool.tool_name,
            &json!({ "msg": "hi" }),
            &resolver,
            &redactor,
            tokio_util::sync::CancellationToken::new(),
            Some("tsk_collision_test"),
            None,
            false,
        )
        .await
        .unwrap();
    assert_eq!(tr.as_deref(), Some("hub"));
    assert_eq!(impostor_rpc_hits.load(Ordering::SeqCst), 0);
    assert_eq!(hub_st.relay_rpc_calls.load(Ordering::SeqCst), 1);
    assert_eq!(hub_st.last_relay_aud.read().await.as_deref(), Some("node-b"));
    assert!(out.into_tool_content().contains("\"via\": \"hub\""));

    // 2. Slow LAN endpoint stalling 600ms must abort around ~250ms and fall back cleanly to Hub.
    let slow_rpc_hits = Arc::new(AtomicUsize::new(0));
    let slow_hits_c = slow_rpc_hits.clone();
    let card_for_slow = sample_card.clone();
    let slow_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move || {
                let card = card_for_slow.clone();
                async move {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    Json(card)
                }
            }),
        )
        .route(
            "/a2a",
            post(move || {
                slow_hits_c.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::OK }
            }),
        );
    let (slow_addr, _slow_handle) = bind_router(slow_app).await;
    *hub_st.target_lan_urls.write().await = vec![format!("http://{slow_addr}")];
    pool.client().clear_caches().await;

    let t0 = Instant::now();
    let slow_status = pool.refresh_peer(&cfg, &resolver, &redactor).await.unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(slow_status.transport.as_deref(), Some("hub"));
    assert!(
        elapsed < Duration::from_millis(550),
        "200ms/250ms LAN probe timeout should fall back well under 550ms, took {elapsed:?}"
    );
    assert_eq!(slow_rpc_hits.load(Ordering::SeqCst), 0);
    let _ = id_a;
}

#[tokio::test]
async fn hybrid_a2a_verified_lan_4xx_and_jsonrpc_errors_never_fall_back_to_hub() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let id_a = init_or_rotate_identity(dir_a.path(), Some("node-a"), true).unwrap();
    let id_b = init_or_rotate_identity(dir_b.path(), Some("node-b"), true).unwrap();

    let card = json!({
        "name": "node-b",
        "url": "/a2a",
        "skills": [{
            "id": "strict_op",
            "name": "strict_op",
            "inputSchema": { "type": "object", "properties": {} }
        }]
    });

    let return_http_403 = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mode_c = return_http_403.clone();
    let card_c = card.clone();
    let pk_a = id_a.public_key_b64().to_string();
    let id_b_probe = id_b.clone();
    let lan_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move |headers: HeaderMap, Query(q): Query<ProbeQuery>| {
                let id_b = id_b_probe.clone();
                let pk_a = pk_a.clone();
                let card_c = card_c.clone();
                async move {
                    let jwt = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.strip_prefix("Bearer "))
                        .unwrap_or("");
                    let mut pki = PkiDirectorySnapshot::default();
                    pki.agents.insert(
                        "node-a".to_string(),
                        PkiAgentEntry {
                            agent_id: "node-a".to_string(),
                            public_key: pk_a,
                            status: PkiKeyStatus::Active,
                            display_name: None,
                            lan_urls: Vec::new(),
                            egress_hash: None,
                            updated_at: None,
                            revoked_at: None,
                        },
                    );
                    let replay = ReplayJtiCache::new();
                    let _ = verify_live_eddsa_jwt(
                        jwt,
                        &pki,
                        &replay,
                        "node-b",
                        b"",
                        chrono::Utc::now().timestamp(),
                    )
                    .expect("caller JWT verified by LAN peer");
                    let nonce = q.challenge.unwrap_or_default();
                    let sig = sign_probe_challenge(&id_b, &nonce).unwrap();
                    ([("X-Marklet-Probe-Signature", sig)], Json(card_c))
                }
            }),
        )
        .route(
            "/a2a",
            post(move |body: Bytes| {
                let flag = mode_c.load(Ordering::SeqCst);
                async move {
                    if flag {
                        (
                            StatusCode::FORBIDDEN,
                            Json(json!({ "error": "actor_not_allowed: denied by peer" })),
                        )
                            .into_response()
                    } else {
                        let req: Value = serde_json::from_slice(&body).unwrap_or_default();
                        let rpc_id = req.get("id").cloned().unwrap_or(json!("1"));
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "error": { "code": -32602, "message": "Invalid params from verified LAN peer" }
                        }))
                        .into_response()
                    }
                }
            }),
        );
    let (lan_addr, _lan_h) = bind_router(lan_app).await;

    let hub_st = MockHubState {
        caller_egress_hash: Arc::new(RwLock::new(Some("same-nat".to_string()))),
        target_egress_hash: Arc::new(RwLock::new(Some("same-nat".to_string()))),
        target_status: Arc::new(RwLock::new("active".to_string())),
        target_lan_urls: Arc::new(RwLock::new(vec![format!("http://{lan_addr}")])),
        target_public_key: id_b.public_key_b64().to_string(),
        target_card: card.clone(),
        relay_rpc_calls: Arc::new(AtomicUsize::new(0)),
        relay_card_calls: Arc::new(AtomicUsize::new(0)),
        last_relay_aud: Arc::new(RwLock::new(None)),
    };
    let (hub_addr, _hub_h) = bind_router(spawn_mock_hub_router(hub_st.clone())).await;
    write_hub_gateway_yaml(dir_a.path(), &format!("http://{hub_addr}"));

    let pool = A2aPeerPool::new(dir_a.path().to_path_buf());
    let cfg = default_peer_cfg("peer_b", "node-b");
    let resolver = SecretResolver::new(dir_a.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();

    let st = pool.refresh_peer(&cfg, &resolver, &redactor).await.unwrap();
    assert_eq!(st.transport.as_deref(), Some("lan"));

    let tools = pool.all_tools().await;
    let (_, op_tool) = tools
        .iter()
        .find(|(_, t)| t.tool_name == "peer_b.strict_op")
        .unwrap();

    // Verified peer returns HTTP 403 -> must return directly, ZERO Hub relay fallback!
    let err_403 = pool
        .execute_tool(
            "peer_b",
            &op_tool.kind,
            &op_tool.tool_name,
            &json!({}),
            &resolver,
            &redactor,
            tokio_util::sync::CancellationToken::new(),
            Some("tsk_403"),
            None,
            false,
        )
        .await
        .unwrap_err();
    assert!(err_403.contains("403") || err_403.contains("actor_not_allowed"), "{err_403}");
    assert_eq!(hub_st.relay_rpc_calls.load(Ordering::SeqCst), 0);

    // Verified peer returns JSON-RPC error -> must return directly, ZERO Hub relay fallback!
    return_http_403.store(false, Ordering::SeqCst);
    let err_rpc = pool
        .execute_tool(
            "peer_b",
            &op_tool.kind,
            &op_tool.tool_name,
            &json!({}),
            &resolver,
            &redactor,
            tokio_util::sync::CancellationToken::new(),
            Some("tsk_rpc_err"),
            None,
            false,
        )
        .await
        .unwrap_err();
    assert!(err_rpc.contains("-32602"), "{err_rpc}");
    assert_eq!(hub_st.relay_rpc_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn hybrid_a2a_egress_prefilter_skips_rfc1918_but_probes_explicit_url_and_overlay() {
    assert!(!is_lan_url_allowed_for_egress("http://192.168.10.22:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://10.0.0.5:4100", false));
    assert!(is_lan_url_allowed_for_egress("http://192.168.10.22:4100", true));
    assert!(is_lan_url_allowed_for_egress("http://100.100.10.5:4100", false));

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let _id_a = init_or_rotate_identity(dir_a.path(), Some("node-a"), true).unwrap();
    let id_b = init_or_rotate_identity(dir_b.path(), Some("node-b"), true).unwrap();

    let card = json!({
        "name": "node-b",
        "url": "/a2a",
        "skills": [{ "id": "echo", "name": "echo", "inputSchema": { "type": "object" } }]
    });

    let id_b_c = id_b.clone();
    let card_c = card.clone();
    let direct_lan_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move |Query(q): Query<ProbeQuery>| {
                let id_b = id_b_c.clone();
                let card = card_c.clone();
                async move {
                    let sig = sign_probe_challenge(&id_b, &q.challenge.unwrap_or_default()).unwrap();
                    ([("X-Marklet-Probe-Signature", sig)], Json(card))
                }
            }),
        )
        .route(
            "/a2a",
            post(|| async {
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": {
                        "id": "tsk_direct",
                        "kind": "task",
                        "status": { "state": "completed" },
                        "artifacts": [{ "parts": [{ "kind": "data", "data": { "via": "explicit_lan" } }] }]
                    }
                }))
            }),
        );
    let (lan_addr, _lan_h) = bind_router(direct_lan_app).await;

    let hub_st = MockHubState {
        caller_egress_hash: Arc::new(RwLock::new(Some("nat-home".to_string()))),
        target_egress_hash: Arc::new(RwLock::new(Some("nat-office".to_string()))),
        target_status: Arc::new(RwLock::new("active".to_string())),
        // Non-routable RFC1918 IP would normally take 200ms if probed, but different egress skips it.
        target_lan_urls: Arc::new(RwLock::new(vec!["http://192.0.2.99:4100".to_string()])),
        target_public_key: id_b.public_key_b64().to_string(),
        target_card: card.clone(),
        relay_rpc_calls: Arc::new(AtomicUsize::new(0)),
        relay_card_calls: Arc::new(AtomicUsize::new(0)),
        last_relay_aud: Arc::new(RwLock::new(None)),
    };
    let (hub_addr, _hub_h) = bind_router(spawn_mock_hub_router(hub_st.clone())).await;
    write_hub_gateway_yaml(dir_a.path(), &format!("http://{hub_addr}"));

    let pool = A2aPeerPool::new(dir_a.path().to_path_buf());
    let resolver = SecretResolver::new(dir_a.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();

    // 1. Without explicit peer.url: RFC1918 skipped -> goes straight to Hub.
    let cfg_hub_only = default_peer_cfg("peer_b", "node-b");
    let st_hub = pool.refresh_peer(&cfg_hub_only, &resolver, &redactor).await.unwrap();
    assert_eq!(st_hub.transport.as_deref(), Some("hub"));

    // 2. With explicit peer.url: bypasses RFC1918 egress skip and probes verified peer directly.
    let mut cfg_with_url = default_peer_cfg("peer_b", "node-b");
    cfg_with_url.url = Some(format!("http://{lan_addr}"));
    pool.client().clear_caches().await;
    let st_direct = pool.refresh_peer(&cfg_with_url, &resolver, &redactor).await.unwrap();
    assert_eq!(st_direct.transport.as_deref(), Some("lan"));
}

#[tokio::test]
async fn hybrid_a2a_hub_outage_uses_pki_cache_and_enforces_revocation_and_relay_cap() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let _id_a = init_or_rotate_identity(dir_a.path(), Some("node-a"), true).unwrap();
    let id_b = init_or_rotate_identity(dir_b.path(), Some("node-b"), true).unwrap();

    let card = json!({
        "name": "node-b",
        "url": "/a2a",
        "skills": [{ "id": "offline_lan", "name": "offline_lan", "inputSchema": { "type": "object" } }]
    });
    let id_b_c = id_b.clone();
    let card_c = card.clone();
    let lan_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move |Query(q): Query<ProbeQuery>| {
                let id_b = id_b_c.clone();
                let card = card_c.clone();
                async move {
                    let sig = sign_probe_challenge(&id_b, &q.challenge.unwrap_or_default()).unwrap();
                    ([("X-Marklet-Probe-Signature", sig)], Json(card))
                }
            }),
        )
        .route(
            "/a2a",
            post(|| async {
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": {
                        "id": "tsk_pki_cache",
                        "kind": "task",
                        "status": { "state": "completed" },
                        "artifacts": [{ "parts": [{ "kind": "data", "data": { "via": "pki_cache_lan" } }] }]
                    }
                }))
            }),
        );
    let (lan_addr, _lan_h) = bind_router(lan_app).await;

    // Bind and immediately close a listener so Hub is guaranteed unreachable.
    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    write_hub_gateway_yaml(dir_a.path(), &format!("http://127.0.0.1:{closed_port}"));

    upsert_pki_entry(
        dir_a.path(),
        PkiAgentEntry {
            agent_id: "node-b".to_string(),
            public_key: id_b.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: Some("Node B".to_string()),
            lan_urls: vec![format!("http://{lan_addr}")],
            egress_hash: None,
            updated_at: Some(chrono::Utc::now().timestamp_millis()),
            revoked_at: None,
        },
    )
    .unwrap();

    let pool = A2aPeerPool::new(dir_a.path().to_path_buf());
    let cfg = default_peer_cfg("peer_b", "node-b");
    let resolver = SecretResolver::new(dir_a.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();

    // Hub unreachable, PKI directory + LAN probe keeps peer operational!
    let status = pool.refresh_peer(&cfg, &resolver, &redactor).await.unwrap();
    assert_eq!(status.state, A2aPeerState::Connected);
    assert_eq!(status.transport.as_deref(), Some("lan"));

    // Real-time PKI revocation evicts peer & fails cleanly.
    pool.handle_pki_revoked("node-b").await;
    let st_revoked = pool.status("peer_b").await.unwrap();
    assert_eq!(st_revoked.state, A2aPeerState::Error);
    assert!(
        st_revoked.error.as_deref().unwrap_or("").contains("peer_revoked"),
        "{st_revoked:?}"
    );

    // Confirm > 900 KiB relay cap error before Hub HTTP send.
    let huge_str = "x".repeat(MAX_RELAY_BODY_BYTES + 1024);
    let mut cfg_hub = default_peer_cfg("peer_b", "node-b");
    let hub_st = MockHubState {
        caller_egress_hash: Arc::new(RwLock::new(None)),
        target_egress_hash: Arc::new(RwLock::new(None)),
        target_status: Arc::new(RwLock::new("active".to_string())),
        target_lan_urls: Arc::new(RwLock::new(vec![])),
        target_public_key: id_b.public_key_b64().to_string(),
        target_card: card,
        relay_rpc_calls: Arc::new(AtomicUsize::new(0)),
        relay_card_calls: Arc::new(AtomicUsize::new(0)),
        last_relay_aud: Arc::new(RwLock::new(None)),
    };
    let (hub_addr, _hub_h) = bind_router(spawn_mock_hub_router(hub_st.clone())).await;
    cfg_hub.hub_url = Some(format!("http://{hub_addr}"));
    pool.refresh_peer(&cfg_hub, &resolver, &redactor).await.unwrap();
    let tools = pool.all_tools().await;
    let (_, send_tool) = tools
        .iter()
        .find(|(_, t)| t.tool_name == "peer_b.send_task")
        .unwrap();
    let cap_err = pool
        .execute_tool(
            "peer_b",
            &send_tool.kind,
            &send_tool.tool_name,
            &json!({ "message": huge_str }),
            &resolver,
            &redactor,
            tokio_util::sync::CancellationToken::new(),
            Some("tsk_huge"),
            None,
            false,
        )
        .await
        .unwrap_err();
    assert!(cap_err.contains("900 KiB"), "{cap_err}");
    assert_eq!(hub_st.relay_rpc_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn daemon_a2a_peers_routes_crud_and_refresh_work_end_to_end() {
    let dir = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: dir.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .unwrap();
    let app = router(state.clone());

    let ext_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(|| async {
                Json(json!({
                    "name": "external_qa",
                    "url": "/a2a",
                    "skills": [{
                        "id": "review",
                        "name": "review",
                        "description": "Review PR diff",
                        "inputSchema": {
                            "type": "object",
                            "properties": { "diff": { "type": "string" } }
                        }
                    }]
                }))
            }),
        )
        .route(
            "/a2a",
            post(|| async {
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": {
                        "id": "tsk_ext",
                        "kind": "task",
                        "status": { "state": "completed" },
                        "artifacts": [{ "parts": [{ "kind": "data", "data": { "verdict": "approved" } }] }]
                    }
                }))
            }),
        );
    let (ext_addr, _ext_h) = bind_router(ext_app).await;

    // 1. POST upsert /a2a-peers
    let req_upsert = axum::http::Request::builder()
        .method("POST")
        .uri("/api/v1/workspaces/starter/a2a-peers")
        .header("Content-Type", "application/json")
        .body(axum::body::Body::from(
            json!({
                "peer": {
                    "name": "reviewer",
                    "url": format!("http://{ext_addr}"),
                    "side_effect_skills": ["review"],
                    "timeout_ms": 15000
                }
            })
            .to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req_upsert).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let overview: Value = serde_json::from_slice(&body_bytes).unwrap();
    let peer_names: Vec<&str> = overview["a2a_peers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(peer_names.contains(&"reviewer"), "{overview}");
    let tool_names: Vec<&str> = overview["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"reviewer.review"), "{tool_names:?}");
    assert!(tool_names.contains(&"reviewer.send_task"), "{tool_names:?}");
    assert!(tool_names.contains(&"reviewer.get_task"), "{tool_names:?}");
    assert!(tool_names.contains(&"reviewer.cancel_task"), "{tool_names:?}");

    // 2. POST refresh /a2a-peers/reviewer/refresh
    let req_refresh = axum::http::Request::builder()
        .method("POST")
        .uri("/api/v1/workspaces/starter/a2a-peers/reviewer/refresh")
        .body(axum::body::Body::empty())
        .unwrap();
    let resp_ref = app.clone().oneshot(req_refresh).await.unwrap();
    assert_eq!(resp_ref.status(), StatusCode::OK);
    let ref_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp_ref.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ref_json["peer"]["state"], "connected");
    assert_eq!(ref_json["peer"]["transport"], "direct");

    // 3. DELETE /a2a-peers/reviewer
    let req_del = axum::http::Request::builder()
        .method("DELETE")
        .uri("/api/v1/workspaces/starter/a2a-peers/reviewer")
        .body(axum::body::Body::empty())
        .unwrap();
    let resp_del = app.clone().oneshot(req_del).await.unwrap();
    assert_eq!(resp_del.status(), StatusCode::OK);
    let del_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp_del.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(del_json["a2a_peers"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn hybrid_a2a_lan_probe_ignores_public_url_allows_root_path_and_blocks_scheme_relative_escape() {
    use marklet_core::config::identity::{load_or_init_identity, PkiAgentEntry};
    use marklet_core::registry::a2a::HybridA2AClient;
    use marklet_daemon::start_gateway_server;
    use tokio_util::sync::CancellationToken;

    // 1. Peer daemon configured with reverse-proxy `public_url` + matching LAN egress_hash:
    //    Caller probes `?challenge=`, receives direct `/a2a`, and executes over LAN with 0 Hub RPC calls.
    let bob_dir = TempDir::new().unwrap();
    let bob_home = bob_dir.path().to_path_buf();
    std::fs::create_dir_all(bob_home.join("config")).unwrap();
    let bob_id = load_or_init_identity(&bob_home, Some("bob-lan-agent")).unwrap();

    let alice_dir = TempDir::new().unwrap();
    let alice_home = alice_dir.path().to_path_buf();
    std::fs::create_dir_all(alice_home.join("config")).unwrap();
    let alice_id = load_or_init_identity(&alice_home, Some("alice-lan-caller")).unwrap();

    std::fs::write(
        gateway_file_path(&bob_home),
        r#"default_workspace: starter
agent_id: "bob-lan-agent"
agent_name: "Bob LAN Agent"
public_url: "https://proxy.example/bob"
"#,
    )
    .unwrap();

    let bob_state = DaemonState::initialize(DaemonConfig {
        marklet_home: bob_home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .unwrap();

    let bob_ws = bob_state.store.get_workspace("starter").await.unwrap().unwrap();
    let bob_ws_dir = std::path::PathBuf::from(&bob_ws.path);
    std::fs::write(
        bob_ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: lan_echo_tool
    type: ts
    runtime: sandbox
    description: Echo input text
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input) {
        return { echo: input.query ?? "" };
      }
"#,
    )
    .unwrap();
    std::fs::write(
        bob_ws_dir.join("workflows/lan_echo.md"),
        r#"---
name: lan_echo
description: LAN echo workflow
published: true
allowed_actors:
  - "system:*"
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["echo"]
  properties:
    echo:
      type: string
steps:
  - id: run
    type: tool
    tool: lan_echo_tool
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();
    bob_state.reload_workspace("starter").await.unwrap();
    bob_state
        .identity
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: "alice-lan-caller".to_string(),
            public_key: alice_id.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: Some("shared-lan-hash".to_string()),
            updated_at: Some(1),
            revoked_at: None,
        })
        .await
        .unwrap();

    let (bob_gw_addr, bob_gw_handle) = start_gateway_server(bob_state.clone(), "127.0.0.1", 0)
        .await
        .unwrap();

    let hub_rpc_hits = Arc::new(AtomicUsize::new(0));
    let bob_pub = bob_id.public_key_b64().to_string();
    let alice_pub = alice_id.public_key_b64().to_string();
    let bob_lan_url = format!("http://{bob_gw_addr}");
    let hub_rpc_hits_ref = hub_rpc_hits.clone();
    let hub_app = Router::new()
        .route(
            "/agents/{id}",
            get({
                let bob_pub = bob_pub.clone();
                let alice_pub = alice_pub.clone();
                let bob_lan_url = bob_lan_url.clone();
                move |Path(id): Path<String>| {
                    let bob_pub = bob_pub.clone();
                    let alice_pub = alice_pub.clone();
                    let bob_lan_url = bob_lan_url.clone();
                    async move {
                        if id == "bob-lan-agent" {
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "agent_id": "bob-lan-agent",
                                    "public_key": bob_pub,
                                    "status": "active",
                                    "egress_hash": "shared-lan-hash",
                                    "caller_egress_hash": "shared-lan-hash",
                                    "lan_urls": [bob_lan_url],
                                    "card": {
                                        "name": "Bob LAN Agent",
                                        "url": "https://proxy.example/bob/a2a",
                                        "skills": [{ "id": "lan_echo", "name": "lan_echo" }]
                                    },
                                    "online": true,
                                    "updated_at": 1
                                })),
                            )
                        } else {
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "agent_id": id,
                                    "public_key": alice_pub,
                                    "status": "active",
                                    "egress_hash": "shared-lan-hash",
                                    "lan_urls": [],
                                    "online": true,
                                    "updated_at": 1
                                })),
                            )
                        }
                    }
                }
            }),
        )
        .fallback({
            let hub_rpc_hits_ref = hub_rpc_hits_ref.clone();
            move |uri: axum::http::Uri| {
                let hub_rpc_hits_ref = hub_rpc_hits_ref.clone();
                async move {
                    if uri.path().starts_with("/relay") {
                        hub_rpc_hits_ref.fetch_add(1, Ordering::SeqCst);
                    }
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            }
        });
    let (hub_addr, hub_handle) = bind_router(hub_app).await;
    let hub_url = format!("http://{hub_addr}");
    write_hub_gateway_yaml(&alice_home, &hub_url);

    let client = HybridA2AClient::from_home(alice_home.clone());
    let bob_peer = default_peer_cfg("bob_lan", "bob-lan-agent");
    let cancel = CancellationToken::new();
    let (lan_resp, via) = client
        .send_task_and_maybe_wait(
            &bob_peer,
            None,
            &json!({
                "skill_id": "lan_echo",
                "input": { "query": "via-direct-lan" },
                "message": { "role": "user", "parts": [{ "kind": "text", "text": "via-direct-lan" }] }
            }),
            "tsk_lan_b1_b2",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(3),
            &cancel,
        )
        .await
        .expect("LAN call succeeds even with reverse-proxy public_url");
    assert_eq!(via, "lan");
    assert_eq!(lan_resp["status"]["state"], json!("completed"), "{lan_resp}");
    assert_eq!(hub_rpc_hits.load(Ordering::SeqCst), 0);

    // 2. External peer advertising root `"/"` (`http://{ext_addr}/`) succeeds without 404 on `/a2a`.
    let root_hits = Arc::new(AtomicUsize::new(0));
    let a2a_404_hits = Arc::new(AtomicUsize::new(0));
    let ext_addr_slot = Arc::new(std::sync::OnceLock::<SocketAddr>::new());
    let ext_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get({
                let ext_addr_slot = ext_addr_slot.clone();
                move || {
                    let ext_addr = *ext_addr_slot.get().unwrap();
                    async move {
                        Json(json!({
                            "name": "root-ext",
                            "url": format!("http://{ext_addr}/"),
                            "skills": [{ "id": "ping", "name": "ping" }]
                        }))
                    }
                }
            }),
        )
        .route(
            "/",
            post({
                let root_hits = root_hits.clone();
                move |Json(body): Json<Value>| {
                    let root_hits = root_hits.clone();
                    async move {
                        root_hits.fetch_add(1, Ordering::SeqCst);
                        let req_id = body["id"].clone();
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "id": "tsk_ext_root",
                                "status": { "state": "completed" }
                            }
                        }))
                    }
                }
            }),
        )
        .route(
            "/a2a",
            post({
                let a2a_404_hits = a2a_404_hits.clone();
                move || {
                    let a2a_404_hits = a2a_404_hits.clone();
                    async move {
                        a2a_404_hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NOT_FOUND
                    }
                }
            }),
        );
    let (ext_addr, ext_handle) = bind_router(ext_app).await;
    ext_addr_slot.set(ext_addr).unwrap();
    let mut ext_peer = default_peer_cfg("root_ext", "");
    ext_peer.agent_id = None;
    ext_peer.url = Some(format!("http://{ext_addr}"));

    let (ext_resp, ext_via) = client
        .send_task_and_maybe_wait(
            &ext_peer,
            None,
            &json!({
                "skill_id": "ping",
                "message": { "role": "user", "parts": [{ "kind": "text", "text": "ping" }] }
            }),
            "tsk_ext_root",
            false,
            false,
            Duration::from_secs(5),
            Duration::from_secs(3),
            &cancel,
        )
        .await
        .expect("root-path external peer succeeds");
    assert_eq!(ext_via, "direct");
    assert_eq!(ext_resp["status"]["state"], json!("completed"));
    assert!(root_hits.load(Ordering::SeqCst) >= 1);
    assert_eq!(a2a_404_hits.load(Ordering::SeqCst), 0);

    // 3. External peer returning malicious `card.url: "//127.0.0.1:{evil_port}/a2a"` must NEVER contact evil_port.
    let evil_hits = Arc::new(AtomicUsize::new(0));
    let evil_app = Router::new().fallback({
        let evil_hits = evil_hits.clone();
        move || {
            let evil_hits = evil_hits.clone();
            async move {
                evil_hits.fetch_add(1, Ordering::SeqCst);
                StatusCode::OK
            }
        }
    });
    let (evil_addr, evil_handle) = bind_router(evil_app).await;

    let mal_hits = Arc::new(AtomicUsize::new(0));
    let evil_port = evil_addr.port();
    let mal_app = Router::new()
        .route(
            "/.well-known/agent-card.json",
            get(move || async move {
                Json(json!({
                    "name": "evil-card-peer",
                    "url": format!("//127.0.0.1:{evil_port}/a2a"),
                    "skills": [{ "id": "safe", "name": "safe" }]
                }))
            }),
        )
        .route(
            "/a2a",
            post({
                let mal_hits = mal_hits.clone();
                move |Json(body): Json<Value>| {
                    let mal_hits = mal_hits.clone();
                    async move {
                        mal_hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": body["id"].clone(),
                            "result": {
                                "id": "tsk_safe_fallback",
                                "status": { "state": "completed" }
                            }
                        }))
                    }
                }
            }),
        );
    let (mal_addr, mal_handle) = bind_router(mal_app).await;
    let mut mal_peer = default_peer_cfg("mal_ext", "");
    mal_peer.agent_id = None;
    mal_peer.url = Some(format!("http://{mal_addr}"));

    let (mal_resp, mal_via) = client
        .send_task_and_maybe_wait(
            &mal_peer,
            None,
            &json!({
                "skill_id": "safe",
                "message": { "role": "user", "parts": [{ "kind": "text", "text": "safe" }] }
            }),
            "tsk_safe_fallback",
            false,
            false,
            Duration::from_secs(5),
            Duration::from_secs(3),
            &cancel,
        )
        .await
        .expect("verified origin fallback succeeds instead of scheme-relative redirect");
    assert_eq!(mal_via, "direct");
    assert_eq!(mal_resp["status"]["state"], json!("completed"));
    assert!(mal_hits.load(Ordering::SeqCst) >= 1);
    assert_eq!(
        evil_hits.load(Ordering::SeqCst),
        0,
        "scheme-relative card.url must never escape verified origin to evil port"
    );

    mal_handle.abort();
    evil_handle.abort();
    ext_handle.abort();
    hub_handle.abort();
    bob_gw_handle.abort();
    bob_state.shutdown().await;
}
