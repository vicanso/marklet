use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use marklet_core::config::a2a_card::{build_agent_card, AgentCardSkill, AgentCardSpec};
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{gateway_file_path, load_gateway_runtime};
use marklet_core::config::identity::{
    init_or_rotate_identity, load_or_init_identity, sign_probe_challenge, verify_live_eddsa_jwt,
    verify_probe_challenge, IdentityAuthority, PkiAgentEntry, PkiDirectorySnapshot, PkiKeyStatus,
    ReplayJtiCache, VerifiedExternalActor,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::A2aPeerConfig;
use marklet_core::registry::a2a::{A2aPeerPool, A2aPeerState, HybridA2AClient};
use marklet_core::registry::a2a_transport::{
    InMemoryA2aTransport, TransportFault, TransportMethod, TransportResponse,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn extract_query_param(url: &str, key: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn decode_jwt_iss(auth_header: &str) -> Option<String> {
    let tok = auth_header.strip_prefix("Bearer ")?.trim();
    let payload = tok.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    val.get("iss").and_then(|v| v.as_str()).map(ToString::to_string)
}

fn sample_card(name: &str, url: Option<&str>) -> Value {
    let skills = vec![AgentCardSkill {
        id: "echo".to_string(),
        name: "Echo".to_string(),
        description: "Echo skill".to_string(),
        can_pause_for_operator: false,
        has_conversation: false,
        input_schema: json!({
            "type": "object",
            "properties": { "msg": { "type": "string" } }
        }),
        output_schema: json!({ "type": "object" }),
    }];
    build_agent_card(&AgentCardSpec {
        name,
        description: "Test peer card",
        version: "0.1.0",
        url,
        skills: &skills,
    })
}

fn make_peer_cfg(name: &str, agent_id: &str, hub_url: &str) -> A2aPeerConfig {
    A2aPeerConfig {
        name: name.to_string(),
        agent_id: Some(agent_id.to_string()),
        hub_url: Some(hub_url.to_string()),
        url: None,
        auth_token: None,
        require_approval_skills: Vec::new(),
        side_effect_skills: Vec::new(),
        timeout_ms: 5_000,
        max_output_chars: 16_000,
        refresh_interval_secs: 60,
        source_file: None,
    }
}

#[tokio::test]
async fn identity_authority_enforces_agent_id_override_precedence_and_epoch_invalidation() {
    let dir = TempDir::new().unwrap();
    let disk_id = load_or_init_identity(dir.path(), Some("persisted-node")).unwrap();
    assert_eq!(disk_id.agent_id(), "persisted-node");

    std::fs::create_dir_all(gateway_file_path(dir.path()).parent().unwrap()).unwrap();
    std::fs::write(gateway_file_path(dir.path()), "agent_id: yaml-node\n").unwrap();

    let authority = IdentityAuthority::open(dir.path());

    // Without CLI override -> gateway.yaml wins over persisted identity.json
    let r1 = authority.resolve_identity(None).await.unwrap();
    assert_eq!(r1.agent_id(), "yaml-node");
    assert_eq!(r1.persisted_agent_id(), "persisted-node");
    assert_eq!(r1.identity_epoch(), 1);

    // With CLI override -> --agent-id wins over both gateway.yaml and identity.json, bumping epoch
    authority
        .set_cli_agent_id_override(Some("cli-override-node".to_string()))
        .unwrap();
    let snap2 = authority.snapshot();
    assert_eq!(snap2.identity_epoch, 2);

    let r2 = authority.resolve_identity(None).await.unwrap();
    assert_eq!(r2.agent_id(), "cli-override-node");
    assert_eq!(r2.persisted_agent_id(), "persisted-node");
    assert_eq!(r2.identity_epoch(), 2);

    let jwt = authority
        .sign_request_jwt(None, "peer-bob", b"{}")
        .await
        .unwrap();
    assert_eq!(
        decode_jwt_iss(&format!("Bearer {jwt}")).as_deref(),
        Some("cli-override-node")
    );

    let (probe_agent_id, probe_sig) = authority.sign_lan_probe(None, "nonce-xyz").await.unwrap();
    assert_eq!(probe_agent_id, "cli-override-node");
    verify_probe_challenge(
        disk_id.public_key_b64(),
        "cli-override-node",
        "nonce-xyz",
        &probe_sig,
    )
    .expect("probe signature must verify under cli override agent_id");

    // Clearing CLI override falls back to gateway.yaml and bumps epoch again
    authority.set_cli_agent_id_override(None).unwrap();
    let r3 = authority.resolve_identity(None).await.unwrap();
    assert_eq!(r3.agent_id(), "yaml-node");
    assert_eq!(r3.identity_epoch(), 3);

    // Uninitialized directory does not auto-generate identity on resolve_existing_identity
    let fresh_dir = TempDir::new().unwrap();
    let fresh_auth = IdentityAuthority::open(fresh_dir.path());
    assert!(fresh_auth
        .resolve_existing_identity(None)
        .await
        .unwrap()
        .is_none());
    assert!(!marklet_core::config::identity::identity_dir(fresh_dir.path()).exists());

    // Sealed VerifiedExternalActor strictly rejects local/user:local/system:local
    assert!(VerifiedExternalActor::from_relay_preverified(Actor::local()).is_err());
    assert!(VerifiedExternalActor::from_relay_preverified(Actor {
        kind: ActorKind::System,
        id: "local".to_string(),
        display_name: None,
        groups: Vec::new(),
    })
    .is_err());

    std::fs::write(
        gateway_file_path(dir.path()),
        r#"
agent_id: yaml-node
tokens:
  - actor: local
    token: local-secret
  - actor: user:alice
    token: alice-secret
"#,
    )
    .unwrap();
    let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
    let redactor = SecretRedactor::new();
    let (_, resolved_tokens) = load_gateway_runtime(dir.path(), &resolver, &redactor);
    assert!(VerifiedExternalActor::from_static_bearer("local-secret", &resolved_tokens).is_none());
    let alice =
        VerifiedExternalActor::from_static_bearer("alice-secret", &resolved_tokens).unwrap();
    assert_eq!(alice.id, "alice");
}

#[tokio::test]
async fn in_memory_transport_verifies_lan_probe_egress_filter_connect_fallback_and_no_500_double_send(
) {
    let dir_alice = TempDir::new().unwrap();
    let dir_bob = TempDir::new().unwrap();
    let dir_carol = TempDir::new().unwrap();
    let dir_imp = TempDir::new().unwrap();

    // Persist disk-alice first + yaml-alice in gateway.yaml, then override with runtime-alice
    let alice_disk = init_or_rotate_identity(dir_alice.path(), Some("disk-alice"), true).unwrap();
    std::fs::create_dir_all(gateway_file_path(dir_alice.path()).parent().unwrap()).unwrap();
    std::fs::write(gateway_file_path(dir_alice.path()), "agent_id: yaml-alice\n").unwrap();

    let bob_id = init_or_rotate_identity(dir_bob.path(), Some("agent-bob"), true).unwrap();
    let carol_id = init_or_rotate_identity(dir_carol.path(), Some("agent-carol"), true).unwrap();
    let impostor_id = init_or_rotate_identity(dir_imp.path(), Some("impostor"), true).unwrap();

    let transport = Arc::new(InMemoryA2aTransport::new());
    let authority = IdentityAuthority::with_transport(dir_alice.path(), transport.clone());
    authority
        .set_cli_agent_id_override(Some("runtime-alice".to_string()))
        .unwrap();
    authority.set_self_egress_hash(Some("egress-shared".to_string()));

    // Verify peer sees caller iss == "runtime-alice" (Bug #1 regression)
    let mut verifier_pki = PkiDirectorySnapshot::default();
    verifier_pki
        .upsert_entry(PkiAgentEntry {
            agent_id: "runtime-alice".to_string(),
            public_key: alice_disk.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: None,
            revoked_at: None,
        })
        .unwrap();
    let verifier_replay = Arc::new(ReplayJtiCache::new());

    // 1. Impostor probe on RFC1918 IP fails Ed25519 verification -> clean Hub fallback with 0 RPC calls
    let bob_pk = bob_id.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents/agent-bob", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agent_id": "agent-bob",
                "public_key": bob_pk,
                "status": "active",
                "egress_hash": "egress-shared",
                "lan_urls": ["http://192.168.1.99:17892/a2a"],
                "online": true,
            }),
        ))
    });

    let impostor_hits = Arc::new(AtomicUsize::new(0));
    let imp_id_c = impostor_id.clone();
    transport.on_get_prefix(
        "http://192.168.1.99:17892/.well-known/agent-card.json",
        move |req| {
            let auth_hdr = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            assert_eq!(decode_jwt_iss(auth_hdr).as_deref(), Some("runtime-alice"));
            let nonce = extract_query_param(&req.url, "challenge").unwrap();
            let sig = sign_probe_challenge(&imp_id_c, &nonce).unwrap();
            Ok(
                TransportResponse::json(200, &sample_card("agent-bob", Some("/a2a")))
                    .with_header("x-marklet-agent-id", "agent-bob")
                    .with_header("x-marklet-probe-signature", sig),
            )
        },
    );
    let imp_hits_c = impostor_hits.clone();
    transport.on_post("http://192.168.1.99:17892/a2a", move |_| {
        imp_hits_c.fetch_add(1, Ordering::SeqCst);
        Ok(TransportResponse::json(200, &json!({})))
    });

    transport.on_get(
        "https://hub.test/relay/agent-bob/.well-known/agent-card.json",
        |_| Ok(TransportResponse::json(200, &sample_card("agent-bob", Some("https://hub.test/relay/agent-bob")))),
    );
    let vpki = verifier_pki.clone();
    let vrep = verifier_replay.clone();
    transport.on_post("https://hub.test/relay/agent-bob", move |req| {
        let tok = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .and_then(|(_, v)| v.strip_prefix("Bearer "))
            .unwrap();
        let claims = verify_live_eddsa_jwt(
            tok,
            &vpki,
            &vrep,
            "agent-bob",
            &req.body,
            chrono::Utc::now().timestamp(),
        )
        .expect("Hub RPC JWT must verify with runtime-alice iss");
        assert_eq!(claims.iss, "runtime-alice");
        Ok(TransportResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": {
                    "id": "tsk_hub_1",
                    "contextId": "ctx_1",
                    "kind": "task",
                    "status": { "state": "completed" },
                    "artifacts": []
                }
            }),
        ))
    });

    let client = HybridA2AClient::new(authority.clone(), transport.clone());
    let pool = A2aPeerPool::with_client(client.clone());
    let bob_cfg = make_peer_cfg("bob", "agent-bob", "https://hub.test");
    pool.sync_with_configs(
        std::slice::from_ref(&bob_cfg),
        &SecretResolver::new(dir_alice.path().to_path_buf(), None),
        &SecretRedactor::new(),
    )
    .await;
    assert_eq!(
        pool.status("bob").await.unwrap().transport.as_deref(),
        Some("hub")
    );
    assert_eq!(impostor_hits.load(Ordering::SeqCst), 0);

    let (hub_task, hub_tx) = client
        .send_task_and_maybe_wait(
            &bob_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "hi"}]}}),
            "tsk_hub_1",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(hub_tx, "hub");
    assert_eq!(hub_task["status"]["state"], json!("completed"));
    assert_eq!(impostor_hits.load(Ordering::SeqCst), 0);

    // 2. Egress mismatch skips RFC1918 (192.168.x.x) while probing CGNAT (100.64.x.x)
    client.clear_caches().await;
    authority.set_self_egress_hash(Some("egress-caller-other".to_string()));
    transport.clear_recorded();

    let bob_pk2 = bob_id.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents/agent-bob", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agent_id": "agent-bob",
                "public_key": bob_pk2,
                "status": "active",
                "egress_hash": "egress-bob-different",
                "lan_urls": ["http://192.168.2.50:17892/a2a"],
                "online": true,
            }),
        ))
    });
    let (status_bob_diff, _) = client.discover_peer(&bob_cfg, None, true).await.unwrap();
    assert_eq!(status_bob_diff.transport.as_deref(), Some("hub"));
    assert_eq!(transport.call_count_matching("192.168.2.50"), 0);

    let carol_pk = carol_id.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents/agent-carol", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agent_id": "agent-carol",
                "public_key": carol_pk,
                "status": "active",
                "egress_hash": "egress-carol-different",
                "lan_urls": ["http://100.64.0.42:17892/a2a"],
                "online": true,
            }),
        ))
    });
    let carol_id_c = carol_id.clone();
    transport.on_get_prefix(
        "http://100.64.0.42:17892/.well-known/agent-card.json",
        move |req| {
            let nonce = extract_query_param(&req.url, "challenge").unwrap();
            let sig = sign_probe_challenge(&carol_id_c, &nonce).unwrap();
            Ok(
                TransportResponse::json(200, &sample_card("agent-carol", Some("/a2a")))
                    .with_header("x-marklet-agent-id", "agent-carol")
                    .with_header("x-marklet-probe-signature", sig),
            )
        },
    );
    let carol_cfg = make_peer_cfg("carol", "agent-carol", "https://hub.test");
    let (status_carol, _) = client.discover_peer(&carol_cfg, None, true).await.unwrap();
    assert_eq!(status_carol.transport.as_deref(), Some("lan"));

    // 3. Verified LAN 500 never falls back to Hub; Connect fault evicts cache & falls back
    client.clear_caches().await;
    authority.set_self_egress_hash(Some("egress-shared".to_string()));
    let bob_pk3 = bob_id.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents/agent-bob", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agent_id": "agent-bob",
                "public_key": bob_pk3,
                "status": "active",
                "egress_hash": "egress-shared",
                "lan_urls": ["http://192.168.1.10:17892/a2a"],
                "online": true,
            }),
        ))
    });
    let bob_id_c = bob_id.clone();
    transport.on_get_prefix(
        "http://192.168.1.10:17892/.well-known/agent-card.json",
        move |req| {
            let nonce = extract_query_param(&req.url, "challenge").unwrap();
            let sig = sign_probe_challenge(&bob_id_c, &nonce).unwrap();
            Ok(
                TransportResponse::json(200, &sample_card("agent-bob", Some("/a2a")))
                    .with_header("x-marklet-agent-id", "agent-bob")
                    .with_header("x-marklet-probe-signature", sig),
            )
        },
    );
    transport.on_post("http://192.168.1.10:17892/a2a", |_| {
        Ok(TransportResponse::plain(500, "internal server error"))
    });

    transport.clear_recorded();
    let err = client
        .send_task_and_maybe_wait(
            &bob_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "err500"}]}}),
            "tsk_500",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(err.from_verified_peer);
    assert_eq!(err.http_status, Some(500));
    let hub_post_count = transport
        .recorded_requests()
        .into_iter()
        .filter(|r| r.method == TransportMethod::Post && r.url == "https://hub.test/relay/agent-bob")
        .count();
    assert_eq!(hub_post_count, 0, "verified 500 must NEVER double-send via Hub");

    // Now simulate cached LAN peer dying (TransportFault::connect) -> evicts route_cache & falls back to Hub
    transport.on_post("http://192.168.1.10:17892/a2a", |_| {
        Err(TransportFault::connect("connection refused"))
    });
    let (fb_task, fb_tx) = client
        .send_task_and_maybe_wait(
            &bob_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "fb"}]}}),
            "tsk_fb",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(fb_tx, "hub");
    assert_eq!(fb_task["id"], json!("tsk_hub_1"));

    // 4. Instant revocation propagation through IdentityAuthority -> HybridA2AClient & A2aPeerPool
    authority.revoke_pki_entry("agent-bob", Some(1_700_000_000_000)).await.unwrap();
    let bob_status = pool.status("bob").await.unwrap();
    assert_eq!(bob_status.state, A2aPeerState::Error);
    assert!(bob_status.error.as_deref().unwrap_or("").contains("peer_revoked"));
    let rev_err = client
        .resolve_target_metadata("agent-bob", Some("https://hub.test"), false)
        .await
        .unwrap_err();
    assert!(rev_err.message.contains("peer_revoked"));
}

#[tokio::test]
async fn resolve_existing_identity_detects_external_rotation_and_gateway_yaml_changes() {
    use marklet_core::config::identity::IdentityEvent;

    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let initial = load_or_init_identity(home, Some("disk-node-1")).unwrap();
    std::fs::create_dir_all(gateway_file_path(home).parent().unwrap()).unwrap();
    std::fs::write(gateway_file_path(home), "agent_id: yaml-node-1\n").unwrap();

    let authority = IdentityAuthority::open(home);
    let mut events_rx = authority.subscribe_events();

    // Baseline load keeps epoch=1 and emits no IdentityRotated event
    let r1 = authority.resolve_existing_identity(None).await.unwrap().unwrap();
    assert_eq!(r1.agent_id(), "yaml-node-1");
    assert_eq!(r1.public_key_b64(), initial.public_key_b64());
    assert_eq!(r1.identity_epoch(), 1);
    assert!(events_rx.try_recv().is_err());

    // Repeated call with no changes keeps epoch=1
    let r1_again = authority.resolve_existing_identity(None).await.unwrap().unwrap();
    assert_eq!(r1_again.identity_epoch(), 1);
    assert!(events_rx.try_recv().is_err());

    // External gateway.yaml agent_id edit bumps epoch and emits IdentityRotated
    std::fs::write(gateway_file_path(home), "agent_id: yaml-node-2\n").unwrap();
    let r2 = authority.resolve_existing_identity(None).await.unwrap().unwrap();
    assert_eq!(r2.agent_id(), "yaml-node-2");
    assert_eq!(r2.identity_epoch(), 2);
    assert_eq!(
        events_rx.try_recv().unwrap(),
        IdentityEvent::IdentityRotated {
            effective_agent_id: "yaml-node-2".to_string(),
            public_key: initial.public_key_b64().to_string(),
            identity_epoch: 2,
        }
    );

    // External on-disk key rotation bumps epoch and emits IdentityRotated with new public_key
    let rotated_disk = init_or_rotate_identity(home, Some("disk-node-2"), true).unwrap();
    let r3 = authority.resolve_existing_identity(None).await.unwrap().unwrap();
    assert_eq!(r3.agent_id(), "yaml-node-2");
    assert_eq!(r3.public_key_b64(), rotated_disk.public_key_b64());
    assert_eq!(r3.identity_epoch(), 3);
    assert_eq!(
        events_rx.try_recv().unwrap(),
        IdentityEvent::IdentityRotated {
            effective_agent_id: "yaml-node-2".to_string(),
            public_key: rotated_disk.public_key_b64().to_string(),
            identity_epoch: 3,
        }
    );

    // In-process rotate_identity must not double-bump on subsequent resolve_existing_identity
    let r4 = authority.rotate_identity(None, true).await.unwrap();
    assert_eq!(r4.identity_epoch(), 4);
    let _ = events_rx.try_recv().unwrap();
    let r4_check = authority.resolve_existing_identity(None).await.unwrap().unwrap();
    assert_eq!(r4_check.identity_epoch(), 4);
    assert!(events_rx.try_recv().is_err());
}

#[tokio::test]
async fn rpc_url_from_origin_and_card_blocks_scheme_relative_escape_cross_origin_graft_and_allows_root() {
    let dir_alice = TempDir::new().unwrap();
    let dir_bob = TempDir::new().unwrap();
    let _alice = init_or_rotate_identity(dir_alice.path(), Some("agent-alice"), true).unwrap();
    let bob = init_or_rotate_identity(dir_bob.path(), Some("agent-bob"), true).unwrap();

    let transport = Arc::new(InMemoryA2aTransport::new());
    let authority = IdentityAuthority::with_transport(dir_alice.path(), transport.clone());
    authority.set_self_egress_hash(Some("shared".to_string()));
    let client = HybridA2AClient::new(authority.clone(), transport.clone());

    // 1. Scheme-relative `//attacker:9000/a2a` AND cross-origin `https://proxy.example/bob/a2a`
    //    must NEVER hijack or graft onto a verified LAN origin
    let bob_pk = bob.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents/agent-bob", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agent_id": "agent-bob",
                "public_key": bob_pk,
                "status": "active",
                "egress_hash": "shared",
                "lan_urls": ["http://192.168.1.50:17892/a2a"],
                "online": true,
            }),
        ))
    });

    let bob_c1 = bob.clone();
    transport.on_get_prefix(
        "http://192.168.1.50:17892/.well-known/agent-card.json",
        move |req| {
            let nonce = extract_query_param(&req.url, "challenge").unwrap();
            let sig = sign_probe_challenge(&bob_c1, &nonce).unwrap();
            Ok(
                TransportResponse::json(200, &sample_card("agent-bob", Some("//attacker:9000/a2a")))
                    .with_header("x-marklet-agent-id", "agent-bob")
                    .with_header("x-marklet-probe-signature", sig),
            )
        },
    );
    let attacker_hits = Arc::new(AtomicUsize::new(0));
    let attacker_hits_c = attacker_hits.clone();
    transport.on_post("http://attacker:9000/a2a", move |_| {
        attacker_hits_c.fetch_add(1, Ordering::SeqCst);
        Ok(TransportResponse::json(200, &json!({})))
    });
    transport.on_post("http://192.168.1.50:17892/a2a", |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": {
                    "id": "tsk_lan_safe",
                    "kind": "task",
                    "status": { "state": "completed" },
                    "artifacts": []
                }
            }),
        ))
    });

    let bob_cfg = make_peer_cfg("bob", "agent-bob", "https://hub.test");
    let (res, tr) = client
        .send_task_and_maybe_wait(
            &bob_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "hi"}]}}),
            "tsk_lan_safe",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(tr, "lan");
    assert_eq!(res["id"], json!("tsk_lan_safe"));
    assert_eq!(attacker_hits.load(Ordering::SeqCst), 0);

    // Cross-origin `public_url` inside card.url (`https://proxy.example/bob/a2a`) must not graft `/bob/a2a` onto LAN
    client.clear_caches().await;
    let bob_c2 = bob.clone();
    transport.on_get_prefix(
        "http://192.168.1.50:17892/.well-known/agent-card.json",
        move |req| {
            let nonce = extract_query_param(&req.url, "challenge").unwrap();
            let sig = sign_probe_challenge(&bob_c2, &nonce).unwrap();
            Ok(
                TransportResponse::json(
                    200,
                    &sample_card("agent-bob", Some("https://proxy.example/bob/a2a")),
                )
                .with_header("x-marklet-agent-id", "agent-bob")
                .with_header("x-marklet-probe-signature", sig),
            )
        },
    );
    let grafted_hits = Arc::new(AtomicUsize::new(0));
    let grafted_hits_c = grafted_hits.clone();
    transport.on_post("http://192.168.1.50:17892/bob/a2a", move |_| {
        grafted_hits_c.fetch_add(1, Ordering::SeqCst);
        Ok(TransportResponse::json(404, &json!({})))
    });
    let (_, tr2) = client
        .send_task_and_maybe_wait(
            &bob_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "hi"}]}}),
            "tsk_lan_safe",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(tr2, "lan");
    assert_eq!(grafted_hits.load(Ordering::SeqCst), 0);

    // 2. External peer explicitly setting same-origin root `"/"` path in `card.url` posts to `"/"` (not `/a2a`)
    transport.on_get("https://root-peer.example/.well-known/agent-card.json", |_| {
        Ok(TransportResponse::json(
            200,
            &sample_card("root-peer", Some("https://root-peer.example/")),
        ))
    });
    transport.on_post("https://root-peer.example/", |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": {
                    "id": "tsk_root_ok",
                    "kind": "task",
                    "status": { "state": "completed" },
                    "artifacts": []
                }
            }),
        ))
    });
    let ext_cfg = A2aPeerConfig {
        name: "root_peer".to_string(),
        agent_id: None,
        hub_url: None,
        url: Some("https://root-peer.example".to_string()),
        auth_token: None,
        require_approval_skills: Vec::new(),
        side_effect_skills: Vec::new(),
        timeout_ms: 5_000,
        max_output_chars: 16_000,
        refresh_interval_secs: 60,
        source_file: None,
    };
    let (ext_res, ext_tr) = client
        .send_task_and_maybe_wait(
            &ext_cfg,
            None,
            &json!({"skillId": "echo", "message": {"role": "user", "parts": [{"kind": "text", "text": "hi"}]}}),
            "tsk_root_ok",
            true,
            false,
            Duration::from_secs(5),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(ext_tr, "direct");
    assert_eq!(ext_res["id"], json!("tsk_root_ok"));
}

#[tokio::test]
async fn pki_miss_flood_protection_revoked_stampede_jti_cap_and_offline_ttl() {
    use marklet_core::config::gateway::GatewayConfigFile;
    use marklet_core::config::identity::{sign_eddsa_jwt, OfflineAuthOutcome, MAX_REPLAY_JTI_CACHE_ENTRIES};
    use marklet_core::store::turso::TursoStore;

    // 1. ReplayJtiCache hard cap (16,384) fails closed when full and sweeps when time advances
    let cache = ReplayJtiCache::new();
    let t0 = 1_700_000_000i64;
    for i in 0..MAX_REPLAY_JTI_CACHE_ENTRIES {
        cache
            .check_and_insert("iss-a", &format!("jti-{i}"), t0, 90)
            .expect("under cap");
    }
    assert_eq!(cache.len(), MAX_REPLAY_JTI_CACHE_ENTRIES);
    let cap_err = cache
        .check_and_insert("iss-a", "jti-overflow", t0, 90)
        .unwrap_err();
    assert!(cap_err.contains("replay_cache_full"), "{cap_err}");
    // Advancing time past TTL sweeps expired entries and admits new JTIs
    cache
        .check_and_insert("iss-a", "jti-after-ttl", t0 + 100, 90)
        .expect("expired entries must be swept when now_secs advances");

    // 2. refresh_pki_from_hub_on_miss hard entry cap (512) & semaphore saturation (4 permits)
    let dir = TempDir::new().unwrap();
    let local = init_or_rotate_identity(dir.path(), Some("node-bob"), true).unwrap();
    let peer_alice = init_or_rotate_identity(&dir.path().join("alice"), Some("peer-alice"), true).unwrap();
    let peer_revoked = init_or_rotate_identity(&dir.path().join("rev"), Some("peer-revoked"), true).unwrap();

    let transport = Arc::new(InMemoryA2aTransport::new());
    let authority = IdentityAuthority::with_transport(dir.path(), transport.clone());
    authority
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: "peer-revoked".to_string(),
            public_key: peer_revoked.public_key_b64().to_string(),
            status: PkiKeyStatus::Revoked,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: Some(t0 * 1000),
            revoked_at: Some(t0 * 1000),
        })
        .await
        .unwrap();

    let gw_cfg: GatewayConfigFile = serde_yaml::from_str(
        "hub:\n  enabled: true\n  url: \"https://hub.test\"\n",
    )
    .unwrap();

    // Fill pki_miss_cooldown to 512 distinct issuers; 513th must NOT hit Hub HTTP!
    transport.on_get_prefix("https://hub.test/agents/", |_| {
        Ok(TransportResponse::json(404, &json!({ "error": "not found" })))
    });
    let body = b"{}";
    let now_secs = chrono::Utc::now().timestamp();
    let flood_jwts: Vec<String> = (0..512)
        .map(|i| {
            marklet_core::config::identity::sign_eddsa_jwt_with_iss(
                &peer_alice,
                &format!("unk-{i}"),
                "node-bob",
                body,
                now_secs,
                30,
                None,
            )
            .unwrap()
        })
        .collect();
    for jwt in &flood_jwts {
        let _ = authority.refresh_pki_from_hub_on_miss(&gw_cfg, jwt).await;
    }
    let count_at_512 = transport.call_count_matching("https://hub.test/agents/");
    assert_eq!(count_at_512, 512);

    let extra_jwt = sign_eddsa_jwt(&peer_alice, "node-bob", body, now_secs, 30, None).unwrap();
    let _ = authority.refresh_pki_from_hub_on_miss(&gw_cfg, &extra_jwt).await;
    assert_eq!(
        transport.call_count_matching("https://hub.test/agents/"),
        512,
        "513th distinct unknown issuer must fail closed without Hub HTTP when cooldown map hits cap"
    );

    // 3. verify_offline_task_auth:
    //    - Known Revoked tombstone never triggers Hub GET /agents
    //    - Concurrent unknown-issuer pickups coalesce into 1 Hub GET /agents
    //    - Offline JWT shares jti_replay_cache with live verification
    //    - Non-JWT offline task exceeding offline_task_ttl_secs fails closed
    let store = TursoStore::open_in_memory().await.unwrap();
    transport.clear_recorded();
    let alice_pk = peer_alice.public_key_b64().to_string();
    transport.on_get("https://hub.test/agents", move |_| {
        Ok(TransportResponse::json(
            200,
            &json!({
                "agents": [{
                    "agent_id": "peer-alice",
                    "public_key": alice_pk,
                    "status": "active",
                    "lan_urls": [],
                    "updated_at": chrono::Utc::now().timestamp_millis(),
                }],
                "revoked_agents": []
            }),
        ))
    });

    let rev_jwt = sign_eddsa_jwt(&peer_revoked, "node-bob", body, now_secs, 30, Some("rev-jti-1")).unwrap();
    let rev_err = authority
        .verify_offline_task_auth(
            Some(&rev_jwt),
            body,
            now_secs + 1,
            86_400,
            None,
            &gw_cfg,
            &[],
            Some(("https://hub.test", None)),
            &store,
        )
        .await
        .unwrap_err();
    assert!(rev_err.contains("revoked") || rev_err.contains("unknown"), "{rev_err}");
    assert_eq!(
        transport.call_count_matching("https://hub.test/agents"),
        0,
        "known Revoked tombstone must NEVER trigger Hub sync"
    );

    // 8 concurrent offline tasks for unknown `peer-alice` coalesce to 1 Hub GET /agents
    let futs: Vec<_> = (0..8)
        .map(|i| {
            let auth = authority.clone();
            let cfg = gw_cfg.clone();
            let st = &store;
            let jwt = sign_eddsa_jwt(
                &peer_alice,
                "node-bob",
                body,
                now_secs,
                30,
                Some(&format!("coalesce-jti-{i}")),
            )
            .unwrap();
            async move {
                auth.verify_offline_task_auth(
                    Some(&jwt),
                    body,
                    now_secs + 1,
                    86_400,
                    None,
                    &cfg,
                    &[],
                    Some(("https://hub.test", None)),
                    st,
                )
                .await
            }
        })
        .collect();
    let results = futures::future::join_all(futs).await;
    for r in results {
        assert!(matches!(r.unwrap(), OfflineAuthOutcome::Verified(_)));
    }
    assert_eq!(
        transport.call_count_matching("https://hub.test/agents"),
        1,
        "concurrent unknown-issuer offline tasks must coalesce behind mutex + cooldown"
    );

    // Live replay of an offline JWT is rejected via shared jti_replay_cache
    let shared_jwt = sign_eddsa_jwt(&peer_alice, "node-bob", body, now_secs, 30, Some("shared-jti-1")).unwrap();
    let off_ok = authority
        .verify_offline_task_auth(
            Some(&shared_jwt),
            body,
            now_secs + 1,
            86_400,
            None,
            &gw_cfg,
            &[],
            None,
            &store,
        )
        .await
        .unwrap();
    assert!(matches!(off_ok, OfflineAuthOutcome::Verified(_)));
    let live_replay_err = authority
        .verify_live_bearer(&shared_jwt, body, &gw_cfg, &[], now_secs + 2)
        .await
        .unwrap_err();
    assert!(live_replay_err.contains("replay_detected"), "{live_replay_err}");

    // Non-JWT relay_preverified offline task older than offline_task_ttl_secs fails closed
    let expired_static_err = authority
        .verify_offline_task_auth(
            Some("hub-static-bearer"),
            body,
            now_secs - 100,
            60,
            Some(Actor {
                kind: ActorKind::User,
                id: "alice".to_string(),
                display_name: None,
                groups: Vec::new(),
            }),
            &gw_cfg,
            &[],
            None,
            &store,
        )
        .await
        .unwrap_err();
    assert!(expired_static_err.contains("offline_task_ttl"), "{expired_static_err}");
    let _ = local;
}

#[tokio::test]
async fn reqwest_transport_caps_bodies_blocks_unsafe_external_redirects_and_network_egress_is_strict() {
    use marklet_core::config::networks::{
        evaluate_network_profile_with_probe, is_lan_url_allowed_for_egress, InMemoryNetworkProbe,
        LocalNetInterface, NetworkProfileEntry,
    };
    use marklet_core::registry::a2a_transport::{
        A2aTransport, ReqwestA2aTransport, TransportProfile, TransportRequest,
        MAX_LAN_PROBE_RESPONSE_BYTES,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // 1. Egress URL filter edge cases
    assert!(!is_lan_url_allowed_for_egress("ftp://100.64.0.1:4100", true));
    assert!(!is_lan_url_allowed_for_egress("file:///etc/passwd", false));
    assert!(!is_lan_url_allowed_for_egress("http://127.0.0.1:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://169.254.169.254/latest", false));
    assert!(!is_lan_url_allowed_for_egress("http://0.0.0.0:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://224.0.0.1:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://255.255.255.255:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://172.16.5.5:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[::1]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[::]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[fe80::1]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[fc00::1]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[fd12::1]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://[::ffff:127.0.0.1]:4100", false));
    assert!(!is_lan_url_allowed_for_egress("http://internal.corp.local:4100", false));
    assert!(is_lan_url_allowed_for_egress("http://100.64.12.5:17892/a2a", false));
    assert!(is_lan_url_allowed_for_egress("http://192.0.2.99:4100/a2a", false));
    assert!(is_lan_url_allowed_for_egress("http://192.168.1.42:17892/a2a", true));

    // 2. evaluate_network_profile_with_probe fails closed on exclude_vpn when outbound_ip is None
    let probe = InMemoryNetworkProbe::new(vec![LocalNetInterface {
        name: "en0".to_string(),
        ip: IpAddr::V4(Ipv4Addr::new(10, 20, 1, 5)),
        is_vpn: false,
    }]);
    probe.set_http_status("https://intra.corp/health", 200, None);
    let profile = NetworkProfileEntry {
        cidrs: vec!["10.20.0.0/16".to_string()],
        probes: vec!["https://intra.corp/health".to_string()],
        exclude_vpn: true,
        ..Default::default()
    };
    let eval_res = evaluate_network_profile_with_probe(
        &profile,
        &marklet_core::config::networks::NetworkProbePort::list_interfaces(&probe),
        Duration::from_millis(500),
        &probe,
    )
    .await;
    assert!(!eval_res.matched, "exclude_vpn must fail closed when outbound_ip is None");
    assert!(eval_res.probe_results[0].detail.contains("outbound source IP unknown"));

    // 3. ReqwestA2aTransport caps LanProbe response at 1 MiB and blocks External redirects to 127.0.0.1/169.254/192.168
    let transport = ReqwestA2aTransport::new();

    let big_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let big_addr = big_listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = big_listener.accept().await {
            let mut req_buf = [0u8; 512];
            let _ = sock.read(&mut req_buf).await;
            let len = MAX_LAN_PROBE_RESPONSE_BYTES + 4096;
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(hdr.as_bytes()).await;
            let chunk = vec![b'a'; 65536];
            let mut sent = 0;
            while sent < len {
                let to_send = (len - sent).min(chunk.len());
                if sock.write_all(&chunk[..to_send]).await.is_err() {
                    break;
                }
                sent += to_send;
            }
        }
    });

    let big_err = transport
        .exchange(TransportRequest {
            profile: TransportProfile::LanProbe,
            method: TransportMethod::Get,
            url: format!("http://{big_addr}/.well-known/agent-card.json"),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(2),
            stream_sse: false,
        })
        .await
        .unwrap_err();
    assert!(big_err.message.contains("exceeds"), "{big_err}");

    let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redir_addr = redir_listener.local_addr().unwrap();
    tokio::spawn(async move {
        for loc in [
            "http://169.254.169.254/latest/meta-data",
            "http://192.168.1.1/admin",
            "http://127.0.0.1:9/secret",
        ] {
            if let Ok((mut sock, _)) = redir_listener.accept().await {
                let mut req_buf = [0u8; 512];
                let _ = sock.read(&mut req_buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        }
    });

    for _ in 0..3 {
        let redir_err = transport
            .exchange(TransportRequest {
                profile: TransportProfile::External,
                method: TransportMethod::Get,
                url: format!("http://{redir_addr}/.well-known/agent-card.json"),
                headers: Vec::new(),
                body: Vec::new(),
                timeout: Duration::from_secs(2),
                stream_sse: false,
            })
            .await
            .unwrap_err();
        assert!(
            redir_err.message.contains("redirect") || redir_err.message.contains("disallowed"),
            "{redir_err}"
        );
    }
}
