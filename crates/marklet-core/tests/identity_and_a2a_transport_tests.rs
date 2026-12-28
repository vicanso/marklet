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
