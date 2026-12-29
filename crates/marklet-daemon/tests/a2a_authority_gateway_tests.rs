use std::path::PathBuf;

use chrono::Utc;
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{gateway_file_path, load_gateway_runtime};
use marklet_core::config::identity::{
    load_or_init_identity, sign_eddsa_jwt, verify_probe_challenge, OfflineAuthOutcome,
    PkiAgentEntry, PkiKeyStatus, VerifiedExternalActor,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_daemon::gateway::a2a::{
    A2aDispatchError, A2aDispatchMode, A2aDispatchOutcome, A2aDispatchRequest, PublishedA2aGateway,
};
use marklet_daemon::gateway::auth::GatewayAuthContext;
use marklet_daemon::gateway::core::GatewayError;
use marklet_daemon::{start_gateway_server, start_http_server, DaemonConfig, DaemonState, StartRunRequest};
use serde_json::{json, Value};
use tempfile::TempDir;

#[tokio::test]
async fn cli_agent_id_override_applies_to_identity_route_gateway_aud_and_lan_probe_signature() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();

    // Persist disk identity FIRST (`disk-node`) and configure `gateway.yaml` (`yaml-node`).
    let _disk_id = load_or_init_identity(&home, Some("disk-node")).unwrap();
    std::fs::write(
        gateway_file_path(&home),
        r#"
default_workspace: starter
agent_id: yaml-node
tokens:
  - actor: user:alice
    token: alice-tok
"#,
    )
    .unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .unwrap();

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("workflows/ping_pub.md"),
        r#"---
name: ping_pub
title: Ping Published
description: Simple published workflow
published: true
allowed_actors:
  - "*"
input_schema:
  type: object
  properties:
    msg: { type: string }
output_schema:
  type: object
  properties:
    reply: { type: string }
steps:
  - id: done
    type: end
    output:
      reply: "pong"
---
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // Enroll peer-alice in PKI directory
    let peer_alice = load_or_init_identity(&dir.path().join("peer_alice"), Some("peer-alice")).unwrap();
    state
        .identity
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: "peer-alice".to_string(),
            public_key: peer_alice.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: None,
            revoked_at: None,
        })
        .await
        .unwrap();

    // Apply `--agent-id` runtime override AFTER disk identity already exists (Bugs #2 & #3)
    state
        .identity
        .set_cli_agent_id_override(Some("runtime-override-node".to_string()))
        .unwrap();

    let (mgmt_addr, mgmt_handle) = start_http_server(state.clone(), "127.0.0.1", 0, false)
        .await
        .unwrap();
    let (gw_addr, gw_handle) = start_gateway_server(state.clone(), "127.0.0.1", 0)
        .await
        .unwrap();

    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. `/api/v1/identity` must reflect runtime override as `agent_id` while preserving `identity_agent_id`
    let id_resp: Value = client
        .get(format!("http://{mgmt_addr}/api/v1/identity"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(id_resp["agent_id"], json!("runtime-override-node"));
    assert_eq!(id_resp["identity_agent_id"], json!("disk-node"));
    let local_pubkey = id_resp["public_key"].as_str().unwrap().to_string();

    // 2. Gateway JWT verifier must require `aud == "runtime-override-node"`, rejecting stale `yaml-node` and `disk-node`
    let now = Utc::now().timestamp();
    let wrong_yaml_jwt =
        sign_eddsa_jwt(&peer_alice, "yaml-node", b"", now, 30, Some("jti-wrong-yaml")).unwrap();
    assert_eq!(
        client
            .get(format!("http://{gw_addr}/.well-known/agent-card.json"))
            .bearer_auth(&wrong_yaml_jwt)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    let wrong_disk_jwt =
        sign_eddsa_jwt(&peer_alice, "disk-node", b"", now, 30, Some("jti-wrong-disk")).unwrap();
    assert_eq!(
        client
            .get(format!("http://{gw_addr}/.well-known/agent-card.json"))
            .bearer_auth(&wrong_disk_jwt)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // 3. LAN probe `?challenge=...` must emit `x-marklet-agent-id == runtime-override-node` and valid Ed25519 sig
    let ok_jwt = sign_eddsa_jwt(
        &peer_alice,
        "runtime-override-node",
        b"",
        now,
        30,
        Some("jti-ok-probe"),
    )
    .unwrap();
    let probe_resp = client
        .get(format!(
            "http://{gw_addr}/.well-known/agent-card.json?challenge=nonce-override-77"
        ))
        .bearer_auth(&ok_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(probe_resp.status().as_u16(), 200);
    assert_eq!(
        probe_resp
            .headers()
            .get("x-marklet-agent-id")
            .and_then(|v| v.to_str().ok()),
        Some("runtime-override-node")
    );
    let sig_b64 = probe_resp
        .headers()
        .get("x-marklet-probe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    let card: Value = probe_resp.json().await.unwrap();
    assert_eq!(
        card["capabilities"]["stateTransitionHistory"],
        json!(true)
    );
    verify_probe_challenge(
        &local_pubkey,
        "runtime-override-node",
        "nonce-override-77",
        &sig_b64,
    )
    .expect("LAN probe challenge signature must verify for runtime-override-node");

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn offline_relay_pickup_enforces_method_allowlist_task_id_ownership_and_duplicate_jti_isolation(
) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();
    let _local = load_or_init_identity(&home, Some("node-bob")).unwrap();
    std::fs::write(gateway_file_path(&home), "default_workspace: starter\n").unwrap();

    let alice_id = load_or_init_identity(&dir.path().join("alice"), Some("peer-alice")).unwrap();
    let charlie_id =
        load_or_init_identity(&dir.path().join("charlie"), Some("peer-charlie")).unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .unwrap();

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("workflows/ping_pub.md"),
        r#"---
name: ping_pub
title: Ping Published
description: Simple published workflow
published: true
allowed_actors:
  - "*"
input_schema:
  type: object
  properties:
    msg: { type: string }
output_schema:
  type: object
  properties:
    reply: { type: string }
steps:
  - id: done
    type: end
    output:
      reply: "pong"
---
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    for peer in [&alice_id, &charlie_id] {
        state
            .identity
            .upsert_pki_entry(PkiAgentEntry {
                agent_id: peer.agent_id().to_string(),
                public_key: peer.public_key_b64().to_string(),
                status: PkiKeyStatus::Active,
                display_name: None,
                lan_urls: Vec::new(),
                egress_hash: None,
                updated_at: None,
                revoked_at: None,
            })
            .await
            .unwrap();
    }

    let resolver = SecretResolver::new(home.clone(), None);
    let redactor = SecretRedactor::new();
    let (cfg, tokens) = load_gateway_runtime(&home, &resolver, &redactor);

    let alice_actor = VerifiedExternalActor::from_relay_preverified(Actor {
        kind: ActorKind::System,
        id: "peer-alice".to_string(),
        display_name: None,
        groups: Vec::new(),
    })
    .unwrap();
    let charlie_actor = VerifiedExternalActor::from_relay_preverified(Actor {
        kind: ActorKind::System,
        id: "peer-charlie".to_string(),
        display_name: None,
        groups: Vec::new(),
    })
    .unwrap();

    let alice_auth = GatewayAuthContext {
        actor: alice_actor.clone(),
        config: cfg.clone(),
    };
    let charlie_auth = GatewayAuthContext {
        actor: charlie_actor.clone(),
        config: cfg.clone(),
    };

    // 1. OfflineInbox strictly rejects non-send methods (`GetTask`, `CancelTask`, `SendStreamingMessage`)
    for method in ["GetTask", "tasks/get", "CancelTask", "SendStreamingMessage"] {
        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": { "id": "tsk_any" }
        }))
        .unwrap();
        let err = PublishedA2aGateway::dispatch(
            &state,
            A2aDispatchRequest {
                auth: &alice_auth,
                workspace_id: None,
                envelope_task_id: Some("tsk_any"),
                mode: A2aDispatchMode::OfflineInbox,
                raw_body: &body,
            },
        )
        .await
        .err()
        .expect("non-send method must fail in OfflineInbox");
        assert!(matches!(err, A2aDispatchError::JsonRpc { code: -32601, .. }));
    }

    // 2. Conflicting envelope_task_id vs body params.id fails with -32602
    let conflict_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "SendMessage",
        "params": { "id": "tsk_body", "skillId": "ping_pub" }
    }))
    .unwrap();
    let conflict_err = PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &alice_auth,
            workspace_id: None,
            envelope_task_id: Some("tsk_envelope"),
            mode: A2aDispatchMode::OfflineInbox,
            raw_body: &conflict_body,
        },
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(
        conflict_err,
        A2aDispatchError::JsonRpc { code: -32602, .. }
    ));

    // 3. Collision against an existing `local` Run is rejected with `forbidden: true`
    let local_run = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "ping_pub".to_string(),
            input: json!({ "msg": "local" }),
            session_id: Some("local_sess".to_string()),
            source: "cli".to_string(),
            origin: None,
            actor: Some(Actor::local()),
            conversation: None,
        })
        .await
        .unwrap();
    let send_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "SendMessage",
        "params": { "skillId": "ping_pub", "message": { "role": "user", "parts": [{ "kind": "text", "text": "hi" }] } }
    }))
    .unwrap();
    let local_collision = PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &alice_auth,
            workspace_id: None,
            envelope_task_id: Some(&local_run.trace_id),
            mode: A2aDispatchMode::OfflineInbox,
            raw_body: &send_body,
        },
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(
        local_collision,
        A2aDispatchError::JsonRpc {
            forbidden: true,
            ..
        }
    ));

    // 4. Alice starts `tsk_alice_owned`, then Charlie collides on `tsk_alice_owned` -> forbidden
    let alice_res = PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &alice_auth,
            workspace_id: None,
            envelope_task_id: Some("tsk_alice_owned"),
            mode: A2aDispatchMode::OfflineInbox,
            raw_body: &send_body,
        },
    )
    .await
    .unwrap();
    assert!(matches!(alice_res, A2aDispatchOutcome::SendTask { .. }));

    let cross_actor_collision = PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &charlie_auth,
            workspace_id: None,
            envelope_task_id: Some("tsk_alice_owned"),
            mode: A2aDispatchMode::OfflineInbox,
            raw_body: &send_body,
        },
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(
        cross_actor_collision,
        A2aDispatchError::JsonRpc {
            forbidden: true,
            ..
        }
    ));

    // 5. Duplicate JTI offline pickup from Charlie referencing `tsk_alice_owned` must NOT leak Alice's Task
    let now = Utc::now().timestamp();
    let charlie_jwt = sign_eddsa_jwt(
        &charlie_id,
        "node-bob",
        &send_body,
        now,
        30,
        Some("jti-charlie-dup"),
    )
    .unwrap();
    let first = state
        .identity
        .verify_offline_task_auth(
            Some(&charlie_jwt),
            &send_body,
            now + 5,
            86_400,
            None,
            &cfg,
            &tokens,
            None,
            &state.store,
        )
        .await
        .unwrap();
    assert!(matches!(first, OfflineAuthOutcome::Verified(_)));

    let dup = state
        .identity
        .verify_offline_task_auth(
            Some(&charlie_jwt),
            &send_body,
            now + 5,
            86_400,
            None,
            &cfg,
            &tokens,
            None,
            &state.store,
        )
        .await
        .unwrap();
    let OfflineAuthOutcome::DuplicateJti { caller } = dup else {
        panic!("expected DuplicateJti outcome");
    };
    let leak_check = PublishedA2aGateway::get_owned_task(&state, &caller, None, "tsk_alice_owned")
        .await
        .err()
        .expect("Charlie duplicate-JTI pickup must never read Alice's task");
    assert!(matches!(leak_check, GatewayError::Forbidden(_)));
    assert!(
        PublishedA2aGateway::get_owned_task(&state, &alice_actor, None, "tsk_alice_owned")
            .await
            .is_ok()
    );

    state.shutdown().await;
}

#[tokio::test]
async fn agent_card_uses_public_url_unless_answering_lan_challenge_probe() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();
    let identity = load_or_init_identity(&home, Some("bob-proxy-agent")).unwrap();

    std::fs::write(
        gateway_file_path(&home),
        r#"default_workspace: starter
agent_id: "bob-proxy-agent"
agent_name: "Bob Proxy"
public_url: "https://proxy.example/bob"
"#,
    )
    .unwrap();

    let peer_dir = TempDir::new().unwrap();
    let peer_alice = load_or_init_identity(peer_dir.path(), Some("peer-alice-probe")).unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .expect("daemon init");
    state
        .identity
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: "peer-alice-probe".to_string(),
            public_key: peer_alice.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: Some(Utc::now().timestamp_millis()),
            revoked_at: None,
        })
        .await
        .unwrap();

    let (gw_addr, gw_handle) = start_gateway_server(state.clone(), "127.0.0.1", 0)
        .await
        .expect("gateway server");
    let client = reqwest::Client::new();
    let now = Utc::now().timestamp();

    // Unprobed public cards must preserve the reverse-proxy `public_url` base.
    let jwt1 =
        sign_eddsa_jwt(&peer_alice, "bob-proxy-agent", b"", now, 30, Some("jti-pub-1")).unwrap();
    let card_public: Value = client
        .get(format!("http://{gw_addr}/.well-known/agent-card.json"))
        .bearer_auth(&jwt1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(card_public["url"], json!("https://proxy.example/bob/a2a"));

    let jwt2 =
        sign_eddsa_jwt(&peer_alice, "bob-proxy-agent", b"", now, 30, Some("jti-pub-2")).unwrap();
    let card_ws_public: Value = client
        .get(format!(
            "http://{gw_addr}/workspaces/starter/.well-known/agent-card.json"
        ))
        .bearer_auth(&jwt2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        card_ws_public["url"],
        json!("https://proxy.example/bob/workspaces/starter/a2a")
    );

    // Direct LAN `?challenge=` probes must omit `public_url` so LAN peers get the direct `/a2a` path.
    let jwt3 =
        sign_eddsa_jwt(&peer_alice, "bob-proxy-agent", b"", now, 30, Some("jti-probe-1")).unwrap();
    let probe_resp = client
        .get(format!(
            "http://{gw_addr}/.well-known/agent-card.json?challenge=lan-probe-1"
        ))
        .bearer_auth(&jwt3)
        .send()
        .await
        .unwrap();
    assert_eq!(probe_resp.status(), 200);
    let sig = probe_resp
        .headers()
        .get("x-marklet-probe-signature")
        .expect("probe signature header")
        .to_str()
        .unwrap()
        .to_string();
    verify_probe_challenge(
        identity.public_key_b64(),
        "bob-proxy-agent",
        "lan-probe-1",
        &sig,
    )
    .expect("valid probe signature");
    let card_probe: Value = probe_resp.json().await.unwrap();
    assert_eq!(card_probe["url"], json!(format!("http://{gw_addr}/a2a")));

    let jwt4 =
        sign_eddsa_jwt(&peer_alice, "bob-proxy-agent", b"", now, 30, Some("jti-probe-2")).unwrap();
    let ws_probe_resp = client
        .get(format!(
            "http://{gw_addr}/workspaces/starter/.well-known/agent-card.json?challenge=lan-probe-2"
        ))
        .bearer_auth(&jwt4)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_probe_resp.status(), 200);
    let ws_sig = ws_probe_resp
        .headers()
        .get("x-marklet-probe-signature")
        .expect("scoped probe signature header")
        .to_str()
        .unwrap()
        .to_string();
    verify_probe_challenge(
        identity.public_key_b64(),
        "bob-proxy-agent",
        "lan-probe-2",
        &ws_sig,
    )
    .expect("valid scoped probe signature");
    let card_ws_probe: Value = ws_probe_resp.json().await.unwrap();
    assert_eq!(
        card_ws_probe["url"],
        json!(format!("http://{gw_addr}/workspaces/starter/a2a"))
    );

    gw_handle.abort();
    state.shutdown().await;
}
