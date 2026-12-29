use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures::StreamExt;
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{gateway_file_path, parse_relay_yaml};
use marklet_core::config::identity::{
    load_or_init_identity, pki_directory_path, sign_eddsa_jwt, sign_request_eddsa_jwt,
    verify_offline_eddsa_jwt_with_store, NodeIdentity, DEFAULT_OFFLINE_TASK_TTL_SECS,
};
use marklet_core::config::secrets::SecretResolver;
use marklet_core::store::turso::RunListFilter;
use marklet_daemon::{
    build_sanitized_catalog, start_gateway_server, start_http_server, start_relay_connector,
    start_relay_server, DaemonConfig, DaemonState, RelayCallerToken, RelayConfig,
    RelayConnectorConfig, MAX_RELAY_BODY_BYTES,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

async fn setup_relay_test_daemon() -> (
    TempDir,
    Arc<DaemonState>,
    String,
    tokio::task::JoinHandle<()>,
) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();

    let resolver = SecretResolver::new(home.clone(), None);
    resolver
        .store()
        .set("ALICE_GW_SECRET", "alice-relay-secret-111")
        .unwrap();
    resolver
        .store()
        .set("BOB_GW_SECRET", "bob-relay-secret-222")
        .unwrap();
    resolver
        .store()
        .set("SUPER_SECRET_WORKSPACE_KEY", "do-not-leak-to-relay-999")
        .unwrap();

    std::fs::write(
        gateway_file_path(&home),
        r#"
default_workspace: starter
agent_name: Marklet Relay Test Workbench
tokens:
  - actor: local
    token: forbidden-local
  - actor: user:alice
    display_name: Alice
    token: ${ALICE_GW_SECRET}
  - actor: user:bob
    display_name: Bob
    token: ${BOB_GW_SECRET}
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
    .expect("daemon init");

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);

    std::fs::write(
        ws_dir.join("config/actors.yaml"),
        r#"groups:
  engineering:
    - alice
  ops:
    - bob
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: echo_json
    type: ts
    runtime: sandbox
    description: Echo JSON payload safely
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input, ctx) {
        return {
          echo: input.query ?? "",
          actor: ctx.run?.actor?.id ?? ""
        };
      }
  - name: gated_echo
    type: ts
    runtime: sandbox
    description: Operator-approved echo tool
    require_approval: true
    side_effect: true
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input, ctx) {
        return {
          approved_echo: input.query ?? "",
          actor: ctx.run?.actor?.id ?? ""
        };
      }
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/private_wf.md"),
        r#"---
name: private_wf
description: Private unpublished workflow
allowed_actors:
  - "*"
input_schema:
  type: object
  properties:
    query: { type: string }
output_schema:
  type: object
  properties:
    echo: { type: string }
steps:
  - id: run
    type: tool
    tool: echo_json
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/eng_echo.md"),
        r#"---
name: eng_echo
description: Pause-free echo for engineering
published: true
allowed_actors:
  - group:engineering
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["echo", "actor"]
  properties:
    echo:
      type: string
    actor:
      type: string
steps:
  - id: run
    type: tool
    tool: echo_json
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/ops_echo.md"),
        r#"---
name: ops_echo
description: Pause-free echo for ops
published: true
allowed_actors:
  - group:ops
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  properties:
    echo:
      type: string
steps:
  - id: run
    type: tool
    tool: echo_json
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/gated_approval.md"),
        r#"---
name: gated_approval
description: Operator-gated echo workflow
published: true
allowed_actors:
  - group:engineering
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["approved_echo", "actor"]
  properties:
    approved_echo:
      type: string
    actor:
      type: string
steps:
  - id: gate
    type: tool
    tool: gated_echo
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();
    let (mgmt_addr, mgmt_handle) = start_http_server(state.clone(), "127.0.0.1", 0, false)
        .await
        .unwrap();

    (dir, state, format!("http://{mgmt_addr}"), mgmt_handle)
}

async fn wait_for_relay_online(client: &reqwest::Client, relay_url: &str, expected: bool) {
    for _ in 0..80 {
        if let Ok(resp) = client.get(format!("{relay_url}/_relay/v1/health")).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                if val["peer_online"].as_bool() == Some(expected) {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for relay peer_online={expected}");
}

#[tokio::test]
async fn relay_online_forwarding_offline_mcp_fast_fail_and_a2a_inbox_reconnect_sync() {
    let (_dir, state, mgmt_url, mgmt_handle) = setup_relay_test_daemon().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Verify Relay config rejects `local` caller tokens and sanitized catalog leaks no plaintext secrets
    assert!(parse_relay_yaml("caller_tokens:\n  - actor: user:local\n    token: x\n", "relay.yaml").is_err());
    let catalog = build_sanitized_catalog(&state).await.unwrap();
    let catalog_json = serde_json::to_string(&catalog).unwrap();
    assert!(!catalog_json.contains("alice-relay-secret-111"));
    assert!(!catalog_json.contains("do-not-leak-to-relay-999"));
    assert!(!catalog_json.contains("private_wf"));
    assert!(!catalog_json.contains("export default async function"));
    assert!(catalog.workflows.iter().any(|w| w.workflow_name == "eng_echo" && w.published_mcp_eligible));
    assert!(catalog.workflows.iter().any(|w| w.workflow_name == "gated_approval" && !w.published_mcp_eligible));

    let relay_daemon_tok = "relay-peer-secret-xyz";
    let (relay_addr, relay_state, relay_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        daemon_tokens: vec![relay_daemon_tok.to_string()],
        caller_tokens: Vec::new(),
        task_ttl_ms: 30_000,
        heartbeat_timeout_ms: 5_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let relay_url = format!("http://{relay_addr}");

    // Relay never exposes /api/v1/* management routes
    let mgmt_leak = client
        .get(format!("{relay_url}/api/v1/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(mgmt_leak.status().as_u16(), 404);

    // Connect daemon #1 outbound to Relay
    let stop1 = CancellationToken::new();
    let conn1 = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "workbench-1".to_string(),
            heartbeat_interval: Duration::from_millis(200),
            reconnect_interval: Duration::from_millis(100),
            inbox_poll_interval: Duration::from_millis(100),
            ..Default::default()
        },
        stop1.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    // 1. Online forwarding: AgentCard, MCP tools/list, MCP tools/call, ACL enforcement, and live A2A SSE streaming
    let card_resp = client
        .get(format!("{relay_url}/.well-known/agent.json"))
        .bearer_auth("alice-relay-secret-111")
        .send()
        .await
        .unwrap();
    let card_status = card_resp.status();
    let card_body = card_resp.text().await.unwrap();
    assert_eq!(
        card_status.as_u16(),
        200,
        "expected 200 for /.well-known/agent.json, got {card_status}: {card_body}"
    );
    let card: Value = serde_json::from_str(&card_body)
        .unwrap_or_else(|e| panic!("invalid JSON from /.well-known/agent.json ({e}): {card_body}"));
    let skill_ids: Vec<&str> = card["skills"]
        .as_array()
        .unwrap_or_else(|| panic!("expected `skills` array in agent card, got: {card}"))
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(skill_ids.contains(&"eng_echo"));
    assert!(skill_ids.contains(&"gated_approval"));
    assert!(!skill_ids.contains(&"ops_echo"));
    assert!(!skill_ids.contains(&"private_wf"));

    let mcp_list: Value = client
        .post(format!("{relay_url}/mcp"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mcp_names: Vec<&str> = mcp_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(mcp_names, vec!["eng_echo"]);

    let mcp_call: Value = client
        .post(format!("{relay_url}/mcp"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "eng_echo", "arguments": { "query": "online-via-relay" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mcp_call["result"]["isError"], json!(false), "{mcp_call}");
    assert_eq!(
        mcp_call["result"]["structuredContent"]["echo"],
        json!("online-via-relay")
    );
    assert_eq!(
        mcp_call["result"]["structuredContent"]["actor"],
        json!("alice")
    );

    // Live A2A SSE streaming through Relay -> Daemon -> local approval -> artifact + final
    let sse_resp = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "message/stream",
            "params": {
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "online-stream-approve" } }] }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    let mut byte_stream = sse_resp.bytes_stream();
    let mut buf = String::new();
    let mut approved = false;
    let mut saw_completed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let chunk = tokio::time::timeout(Duration::from_secs(5), byte_stream.next())
            .await
            .unwrap();
        let Some(Ok(bytes)) = chunk else { break };
        buf.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buf.find("\n\n") {
            let block = buf[..pos].to_string();
            buf.drain(..pos + 2);
            for line in block.lines() {
                if let Some(raw) = line.strip_prefix("data:") {
                    let evt: Value = serde_json::from_str(raw.trim()).unwrap();
                    let res = &evt["result"];
                    if res["kind"] == "status-update"
                        && res["status"]["message"]["parts"][0]["text"] == "Waiting for local operator"
                        && !approved
                    {
                        approved = true;
                        let tid = res["taskId"].as_str().unwrap().to_string();
                        let cli_c = client.clone();
                        let mgmt_c = mgmt_url.clone();
                        tokio::spawn(async move {
                            let aprs: Value = cli_c
                                .get(format!("{mgmt_c}/api/v1/approvals"))
                                .send()
                                .await
                                .unwrap()
                                .json()
                                .await
                                .unwrap();
                            if let Some(a) = aprs["approvals"].as_array().unwrap().iter().find(|a| a["trace_id"] == tid) {
                                let aid = a["approval_id"].as_str().unwrap();
                                let _ = cli_c
                                    .post(format!("{mgmt_c}/api/v1/approvals/{aid}/decide"))
                                    .json(&json!({ "approved": true, "decided_by": "op" }))
                                    .send()
                                    .await;
                            }
                        });
                    }
                    if res["kind"] == "status-update"
                        && res["final"] == true
                        && res["status"]["state"] == "completed"
                    {
                        saw_completed = true;
                    }
                }
            }
        }
        if saw_completed {
            break;
        }
    }
    assert!(approved && saw_completed, "expected live relayed A2A SSE completion");

    // 2. Disconnect daemon -> Relay transitions OFFLINE
    stop1.cancel();
    let _ = conn1.await;
    wait_for_relay_online(&client, &relay_url, false).await;

    // Offline MCP synchronous call fails fast immediately with 503 + `peer_offline`
    let offline_mcp = client
        .post(format!("{relay_url}/mcp"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "eng_echo", "arguments": { "query": "fail-fast" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(offline_mcp.status().as_u16(), 503);
    let offline_mcp_json: Value = offline_mcp.json().await.unwrap();
    assert_eq!(
        offline_mcp_json["error"]["data"]["code"],
        json!("peer_offline")
    );

    // Offline catalog discovery still respects ACLs
    let offline_card: Value = client
        .get(format!("{relay_url}/.well-known/agent.json"))
        .bearer_auth("alice-relay-secret-111")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(offline_card["skills"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "eng_echo"));

    // Offline ACL enforcement still rejects ops_echo (403) and private_wf (404)
    let offline_forbidden: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "message/send",
            "params": {
                "skillId": "ops_echo",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "denied" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(offline_forbidden["error"]["code"], json!(-32003));

    // Offline A2A message/send queues into Relay's expiring inbox in `submitted` state
    let queued_resp1: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "message/send",
            "params": {
                "skillId": "eng_echo",
                "message": {
                    "role": "user",
                    "contextId": "offline-ctx-1",
                    "parts": [{ "kind": "data", "data": { "query": "queued-while-offline" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let queued_id1 = queued_resp1["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(queued_resp1["result"]["status"]["state"], json!("submitted"));
    assert_eq!(queued_resp1["result"]["contextId"], json!("offline-ctx-1"));

    let queued_resp2: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tasks/send",
            "params": {
                "skillId": "gated_approval",
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "queued-gated-offline" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let queued_id2 = queued_resp2["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(queued_resp2["result"]["status"]["state"], json!("submitted"));

    // Caller ownership enforced in Relay inbox while offline
    let bob_peek: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("bob-relay-secret-222")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tasks/get",
            "params": { "id": &queued_id1 }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_peek["error"]["code"], json!(-32003));

    // 3. Reconnect daemon -> pulls queued tasks, executes locally, and syncs working -> completed + artifacts
    let stop2 = CancellationToken::new();
    let conn2 = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "workbench-1".to_string(),
            heartbeat_interval: Duration::from_millis(200),
            reconnect_interval: Duration::from_millis(100),
            inbox_poll_interval: Duration::from_millis(100),
            ..Default::default()
        },
        stop2.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    // Task 1 (pause-free) completes automatically
    let mut synced_task1 = Value::Null;
    for _ in 0..60 {
        let get1: Value = client
            .post(format!("{relay_url}/a2a"))
            .bearer_auth("alice-relay-secret-111")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tasks/get",
                "params": { "id": &queued_id1 }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if get1["result"]["status"]["state"] == "completed" {
            synced_task1 = get1["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(synced_task1["id"], json!(queued_id1));
    assert_eq!(synced_task1["contextId"], json!("offline-ctx-1"));
    assert_eq!(
        synced_task1["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("queued-while-offline")
    );
    assert_eq!(
        synced_task1["artifacts"][0]["parts"][0]["data"]["actor"],
        json!("alice")
    );

    // Task 2 (operator-gated) syncs `working` ("Waiting for local operator") -> local approve -> `completed`
    let mut local_gated_trace = String::new();
    for _ in 0..60 {
        let get2: Value = client
            .post(format!("{relay_url}/a2a"))
            .bearer_auth("alice-relay-secret-111")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tasks/get",
                "params": { "id": &queued_id2 }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if get2["result"]["status"]["state"] == "working"
            && get2["result"]["status"]["message"]["parts"][0]["text"]
                == "Waiting for local operator"
        {
            if let Some(ltid) = get2["result"]["metadata"]["localTraceId"].as_str() {
                local_gated_trace = ltid.to_string();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(!local_gated_trace.is_empty(), "expected localTraceId in synced working state");

    let aprs: Value = client
        .get(format!("{mgmt_url}/api/v1/approvals"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let aid = aprs["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["trace_id"] == local_gated_trace)
        .unwrap()["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    client
        .post(format!("{mgmt_url}/api/v1/approvals/{aid}/decide"))
        .json(&json!({ "approved": true, "decided_by": "op" }))
        .send()
        .await
        .unwrap();

    let mut synced_task2 = Value::Null;
    for _ in 0..60 {
        let get2: Value = client
            .post(format!("{relay_url}/a2a"))
            .bearer_auth("alice-relay-secret-111")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "tasks/get",
                "params": { "id": &queued_id2 }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if get2["result"]["status"]["state"] == "completed" {
            synced_task2 = get2["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(
        synced_task2["artifacts"][0]["parts"][0]["data"]["approved_echo"],
        json!("queued-gated-offline")
    );

    // Even after daemon disconnects again, synced result remains retrievable on Relay
    stop2.cancel();
    let _ = conn2.await;
    wait_for_relay_online(&client, &relay_url, false).await;

    let cached_after_offline: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 18,
            "method": "tasks/get",
            "params": { "id": &queued_id1 }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cached_after_offline["result"]["status"]["state"], json!("completed"));

    relay_state.shutdown().await;
    relay_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn relay_cold_offline_inbox_ttl_expiry_and_offline_cancel_never_execute() {
    let (_dir, state, _mgmt_url, mgmt_handle) = setup_relay_test_daemon().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let relay_daemon_tok = "relay-ttl-peer-tok";
    let alice_caller = RelayCallerToken::from_secret(
        Actor {
            kind: ActorKind::User,
            id: "alice".to_string(),
            display_name: Some("Alice".to_string()),
            groups: Vec::new(),
        },
        "relay-cold-alice-token",
    )
    .unwrap();

    // Relay starts cold-offline with 250ms inbox task TTL
    let (relay_addr, relay_state, relay_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        daemon_tokens: vec![relay_daemon_tok.to_string()],
        caller_tokens: vec![alice_caller],
        task_ttl_ms: 250,
        heartbeat_timeout_ms: 2_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let relay_url = format!("http://{relay_addr}");

    // Cold-offline MCP fails fast with 503 + peer_offline
    let mcp_cold = client
        .post(format!("{relay_url}/mcp"))
        .bearer_auth("relay-cold-alice-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "eng_echo", "arguments": { "query": "cold-fail" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mcp_cold.status().as_u16(), 503);

    // Queue task #1 (will expire after 250ms TTL)
    let queued_exp: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("relay-cold-alice-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "message/send",
            "params": {
                "skillId": "eng_echo",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "expire-me" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let exp_tid = queued_exp["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(queued_exp["result"]["status"]["state"], json!("submitted"));

    // Queue task #2 and cancel it while still offline
    let queued_cancel: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("relay-cold-alice-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "message/send",
            "params": {
                "skillId": "eng_echo",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "cancel-me" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cancel_tid = queued_cancel["result"]["id"].as_str().unwrap().to_string();
    let cancel_resp: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("relay-cold-alice-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tasks/cancel",
            "params": { "id": &cancel_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_resp["result"]["status"]["state"], json!("canceled"));

    // Wait past 250ms TTL
    tokio::time::sleep(Duration::from_millis(400)).await;

    // tasks/get on expired task reports expired/not_found (-32001)
    let expired_get: Value = client
        .post(format!("{relay_url}/a2a"))
        .bearer_auth("relay-cold-alice-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tasks/get",
            "params": { "id": &exp_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(expired_get["error"]["code"], json!(-32001), "{expired_get}");
    assert_eq!(
        expired_get["error"]["data"]["code"],
        json!("inbox_expired"),
        "{expired_get}"
    );

    // Connect daemon after TTL expiry -> neither expired task nor canceled task executes locally
    let stop = CancellationToken::new();
    let conn = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "workbench-ttl".to_string(),
            heartbeat_interval: Duration::from_millis(150),
            reconnect_interval: Duration::from_millis(100),
            inbox_poll_interval: Duration::from_millis(80),
            ..Default::default()
        },
        stop.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    let runs = state
        .store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("eng_echo"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        runs.is_empty(),
        "expired/canceled offline inbox tasks must never execute locally: {runs:?}"
    );

    stop.cancel();
    let _ = conn.await;
    relay_state.shutdown().await;
    relay_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

async fn setup_pki_peer_daemon(
    agent_id: &str,
    hub_url: Option<&str>,
) -> (
    TempDir,
    Arc<DaemonState>,
    NodeIdentity,
    String,
    tokio::task::JoinHandle<()>,
) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();
    let identity = load_or_init_identity(&home, Some(agent_id)).unwrap();

    let hub_block = match hub_url {
        Some(url) => format!(
            "hub:\n  enabled: true\n  url: \"{url}\"\n  lan_advertise: false\n  offline_task_ttl: \"24h\"\n"
        ),
        None => String::new(),
    };
    std::fs::write(
        gateway_file_path(&home),
        format!(
            "default_workspace: starter\nagent_id: \"{agent_id}\"\nagent_name: \"Peer {agent_id}\"\n{hub_block}"
        ),
    )
    .unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 30_000,
    })
    .await
    .expect("peer daemon init");

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: echo_json
    type: ts
    runtime: sandbox
    description: Echo JSON payload safely
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input, ctx) {
        return {
          echo: input.query ?? "",
          actor: ctx.run?.actor?.id ?? ""
        };
      }
  - name: slow_stream_echo
    type: ts
    runtime: sandbox
    description: Slow echo for multiplexed SSE stream tests
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
        delay_ms:
          type: integer
    code: |
      export default async function(input, ctx) {
        await new Promise((r) => setTimeout(r, Number(input.delay_ms ?? 30)));
        return {
          streamed_echo: input.query ?? "",
          actor: ctx.run?.actor?.id ?? ""
        };
      }
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/eng_echo.md"),
        r#"---
name: eng_echo
description: Pause-free echo for Ed25519 peers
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
  required: ["echo", "actor"]
  properties:
    echo:
      type: string
    actor:
      type: string
steps:
  - id: run
    type: tool
    tool: echo_json
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/slow_echo.md"),
        r#"---
name: slow_echo
description: Delayed echo workflow for concurrent stream multiplexing
published: true
allowed_actors:
  - "system:*"
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
    delay_ms:
      type: integer
output_schema:
  type: object
  required: ["streamed_echo", "actor"]
  properties:
    streamed_echo:
      type: string
    actor:
      type: string
steps:
  - id: run
    type: tool
    tool: slow_stream_echo
    args:
      query: "{{input.query}}"
      delay_ms: "{{input.delay_ms}}"
---
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();
    let (mgmt_addr, mgmt_handle) = start_http_server(state.clone(), "127.0.0.1", 0, false)
        .await
        .unwrap();

    (dir, state, identity, format!("http://{mgmt_addr}"), mgmt_handle)
}

async fn enroll_hub_agent(
    client: &reqwest::Client,
    hub_url: &str,
    admin_token: &str,
    agent_id: &str,
    public_key: &str,
) {
    let resp = client
        .put(format!("{hub_url}/admin/agents/{agent_id}"))
        .bearer_auth(admin_token)
        .json(&json!({
            "public_key": public_key,
            "status": "active",
            "display_name": agent_id
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "enroll {agent_id}");
}

async fn wait_for_agent_online(
    client: &reqwest::Client,
    hub_url: &str,
    caller: &NodeIdentity,
    target_id: &str,
    expected: bool,
) -> Value {
    for _ in 0..80 {
        let jwt = sign_request_eddsa_jwt(caller, "hub", b"").unwrap();
        if let Ok(resp) = client
            .get(format!("{hub_url}/agents/{target_id}"))
            .bearer_auth(&jwt)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if val["online"].as_bool() == Some(expected) {
                        return val;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for agent `{target_id}` online={expected}");
}

#[tokio::test]
async fn hub_two_stage_offline_jwt_replay_2h_persistence_and_task_snapshots() {
    marklet_core::ensure_tls_provider();
    let db_dir = TempDir::new().unwrap();
    let db_path = db_dir.path().join("hub-state.db");
    let admin_tok = "hub-admin-secret-m2";
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let (hub_addr, hub_state, hub_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: Some(db_path.clone()),
        admin_tokens: vec![admin_tok.to_string()],
        task_ttl_ms: 48 * 3_600_000,
        heartbeat_timeout_ms: 5_000,
        egress_salt: Some("test-salt-1".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let hub_url = format!("http://{hub_addr}");

    let alice_dir = TempDir::new().unwrap();
    let alice_id = load_or_init_identity(alice_dir.path(), Some("agent-alice")).unwrap();
    let charlie_dir = TempDir::new().unwrap();
    let charlie_id = load_or_init_identity(charlie_dir.path(), Some("agent-charlie")).unwrap();

    let (_bob_dir, bob_state, bob_id, _bob_mgmt, bob_mgmt_handle) =
        setup_pki_peer_daemon("agent-bob", Some(&hub_url)).await;

    // Admin endpoint rejects unauthorized calls
    let unauth_put = client
        .put(format!("{hub_url}/admin/agents/agent-alice"))
        .bearer_auth("wrong-admin-token")
        .json(&json!({ "public_key": alice_id.public_key_b64() }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_put.status().as_u16(), 401);

    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-alice", alice_id.public_key_b64()).await;
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-bob", bob_id.public_key_b64()).await;
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-charlie", charlie_id.public_key_b64()).await;

    // Stage 1 rejections while Bob is offline: expired, wrong aud, tampered body
    let payload_ok = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "SendMessage",
        "params": {
            "id": "tsk_stage1_bad",
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "nope" } }] }
        }
    }))
    .unwrap();
    let now_s = Utc::now().timestamp();
    let expired_jwt = sign_eddsa_jwt(&alice_id, "agent-bob", &payload_ok, now_s - 100, 30, None).unwrap();
    assert_eq!(
        client
            .post(format!("{hub_url}/relay/agent-bob"))
            .bearer_auth(&expired_jwt)
            .body(payload_ok.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    let wrong_aud_jwt = sign_eddsa_jwt(&alice_id, "agent-charlie", &payload_ok, now_s, 30, None).unwrap();
    assert_eq!(
        client
            .post(format!("{hub_url}/relay/agent-bob"))
            .bearer_auth(&wrong_aud_jwt)
            .body(payload_ok.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    let tampered_jwt = sign_eddsa_jwt(&alice_id, "agent-bob", b"{}", now_s, 30, None).unwrap();
    assert_eq!(
        client
            .post(format!("{hub_url}/relay/agent-bob"))
            .bearer_auth(&tampered_jwt)
            .body(payload_ok)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // Simulate 2 hours earlier during offline enqueue: 30s JWT expires 2h before target reconnects!
    let t_2h_ago = Utc::now().timestamp() - 7200;
    hub_state.set_test_clock_offset_secs(-7200);

    let body_2h_1 = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "SendMessage",
        "params": {
            "id": "tsk_2h_1",
            "skillId": "eng_echo",
            "message": {
                "role": "user",
                "contextId": "ctx-2h",
                "parts": [{ "kind": "data", "data": { "query": "from-2h-ago" } }]
            }
        }
    }))
    .unwrap();
    let jwt_2h_1 = sign_eddsa_jwt(
        &alice_id,
        "agent-bob",
        &body_2h_1,
        t_2h_ago,
        30,
        Some("jti-offline-2h-1"),
    )
    .unwrap();
    let q1_resp: Value = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&jwt_2h_1)
        .body(body_2h_1.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(q1_resp["result"]["id"], json!("tsk_2h_1"));
    assert_eq!(q1_resp["result"]["status"]["state"], json!("submitted"));
    assert_eq!(q1_resp["result"]["metadata"]["queuedOffline"], json!(true));
    assert_eq!(q1_resp["result"]["metadata"]["targetAgentId"], json!("agent-bob"));

    // Idempotent duplicate SendMessage with same task_id + caller_id returns existing submitted Task
    let jwt_2h_dup = sign_eddsa_jwt(
        &alice_id,
        "agent-bob",
        &body_2h_1,
        t_2h_ago + 1,
        30,
        Some("jti-offline-2h-dup"),
    )
    .unwrap();
    let dup_resp: Value = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&jwt_2h_dup)
        .body(body_2h_1.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dup_resp["result"]["status"]["state"], json!("submitted"));

    // Cross-caller conflict on same task_id is rejected
    let charlie_conflict_jwt = sign_eddsa_jwt(
        &charlie_id,
        "agent-bob",
        &body_2h_1,
        t_2h_ago + 2,
        30,
        None,
    )
    .unwrap();
    let conflict_resp: Value = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&charlie_conflict_jwt)
        .body(body_2h_1.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conflict_resp["error"]["code"], json!(-32003));

    // Queue a second task 1s later and cancel it before Bob reconnects
    let body_cancel = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "SendMessage",
        "params": {
            "id": "tsk_cancel_offline",
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "never-run" } }] }
        }
    }))
    .unwrap();
    let jwt_cancel_send = sign_eddsa_jwt(&alice_id, "agent-bob", &body_cancel, t_2h_ago + 2, 30, None).unwrap();
    let _ = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&jwt_cancel_send)
        .body(body_cancel)
        .send()
        .await
        .unwrap();

    let cancel_req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "CancelTask",
        "params": { "id": "tsk_cancel_offline" }
    }))
    .unwrap();
    let jwt_cancel = sign_eddsa_jwt(&alice_id, "agent-bob", &cancel_req, t_2h_ago + 3, 30, None).unwrap();
    let canceled_resp: Value = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&jwt_cancel)
        .body(cancel_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(canceled_resp["result"]["status"]["state"], json!("canceled"));

    // Queue a task 25 hours ago (exceeds Bob's 24h offline_task_ttl)
    let t_25h_ago = Utc::now().timestamp() - 25 * 3600;
    hub_state.set_test_clock_offset_secs(-25 * 3600);
    let body_old = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "SendMessage",
        "params": {
            "id": "tsk_too_old_25h",
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "expired-ttl" } }] }
        }
    }))
    .unwrap();
    let jwt_old = sign_eddsa_jwt(&alice_id, "agent-bob", &body_old, t_25h_ago, 30, Some("jti-too-old-25h")).unwrap();
    let old_resp: Value = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&jwt_old)
        .body(body_old)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(old_resp["result"]["status"]["state"], json!("submitted"));

    // Advance Hub clock back to present AND restart Hub against the exact same SQLite DB file!
    hub_state.shutdown().await;
    hub_handle.abort();

    let (hub_addr2, hub_state2, hub_handle2) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: Some(db_path.clone()),
        admin_tokens: vec![admin_tok.to_string()],
        task_ttl_ms: 48 * 3_600_000,
        heartbeat_timeout_ms: 5_000,
        egress_salt: Some("test-salt-1".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let hub_url2 = format!("http://{hub_addr2}");

    // Connect Bob using pure EdDSA JWT WS auth (empty relay_token)
    let bob_stop = CancellationToken::new();
    let bob_conn = start_relay_connector(
        bob_state.clone(),
        RelayConnectorConfig {
            relay_url: hub_url2.clone(),
            relay_token: String::new(),
            agent_id: Some("agent-bob".to_string()),
            lan_advertise: false,
            heartbeat_interval: Duration::from_millis(200),
            reconnect_interval: Duration::from_millis(100),
            ..Default::default()
        },
        bob_stop.clone(),
    );
    wait_for_agent_online(&client, &hub_url2, &alice_id, "agent-bob", true).await;

    // Wait for tsk_2h_1 to pass Stage 2 (with 2h-old 30s JWT!) and complete on Bob
    let mut completed_2h = Value::Null;
    for _ in 0..80 {
        let get_body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "GetTask",
            "params": { "id": "tsk_2h_1" }
        }))
        .unwrap();
        let jwt_get = sign_request_eddsa_jwt(&alice_id, "agent-bob", &get_body).unwrap();
        let val: Value = client
            .post(format!("{hub_url2}/relay/agent-bob"))
            .bearer_auth(&jwt_get)
            .body(get_body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if val["result"]["status"]["state"] == "completed" {
            completed_2h = val["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(completed_2h["status"]["state"], json!("completed"));
    assert_eq!(
        completed_2h["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("from-2h-ago")
    );
    assert_eq!(
        completed_2h["artifacts"][0]["parts"][0]["data"]["actor"],
        json!("agent-alice")
    );

    // Durable JTI recorded in Bob's state.db prevents duplicate execution
    assert!(bob_state
        .store
        .is_a2a_jti_processed("agent-alice", "jti-offline-2h-1")
        .await
        .unwrap());
    let pki_bob = bob_state.identity.pki_directory().await;
    let dup_check = verify_offline_eddsa_jwt_with_store(
        &jwt_2h_1,
        &pki_bob,
        &bob_state.store,
        "agent-bob",
        &body_2h_1,
        t_2h_ago + 5,
        Utc::now().timestamp(),
        DEFAULT_OFFLINE_TASK_TTL_SECS,
    )
    .await
    .unwrap();
    assert!(dup_check.is_none(), "duplicate offline (iss, jti) must be rejected");

    // tsk_too_old_25h was rejected by Stage 2 offline_task_ttl (> 24h)
    let mut rejected_25h = Value::Null;
    for _ in 0..60 {
        let get_old = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "GetTask",
            "params": { "id": "tsk_too_old_25h" }
        }))
        .unwrap();
        let jwt_get_old = sign_request_eddsa_jwt(&alice_id, "agent-bob", &get_old).unwrap();
        let val: Value = client
            .post(format!("{hub_url2}/relay/agent-bob"))
            .bearer_auth(&jwt_get_old)
            .body(get_old)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if val["result"]["status"]["state"] == "rejected" {
            rejected_25h = val["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(rejected_25h["status"]["state"], json!("rejected"));

    // Only tsk_2h_1 ran locally (canceled + 25h-expired never ran)
    let ran = bob_state
        .store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("eng_echo"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].trace_id, "tsk_2h_1");

    // Live SendMessage while Bob is online also syncs `task_snapshots` via `task_sync`
    let live_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 22,
        "method": "SendMessage",
        "params": {
            "id": "tsk_live_sync",
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "live-sync-check" } }] }
        }
    }))
    .unwrap();
    let live_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &live_body).unwrap();
    let live_resp: Value = client
        .post(format!("{hub_url2}/relay/agent-bob"))
        .bearer_auth(&live_jwt)
        .body(live_body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(live_resp["result"]["status"]["state"], json!("completed"));

    // Disconnect Bob! Post-completion GetTask still succeeds for Alice via `task_snapshots`
    bob_stop.cancel();
    let _ = bob_conn.await;
    wait_for_agent_online(&client, &hub_url2, &alice_id, "agent-bob", false).await;

    for tid in ["tsk_2h_1", "tsk_live_sync"] {
        let get_after = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "GetTask",
            "params": { "id": tid }
        }))
        .unwrap();
        let alice_get_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &get_after).unwrap();
        let alice_snap: Value = client
            .post(format!("{hub_url2}/relay/agent-bob"))
            .bearer_auth(&alice_get_jwt)
            .body(get_after.clone())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(alice_snap["result"]["status"]["state"], json!("completed"), "tid={tid}");

        // Cross-caller GetTask returns TaskNotFound (-32001)
        let charlie_get_jwt = sign_request_eddsa_jwt(&charlie_id, "agent-bob", &get_after).unwrap();
        let charlie_snap: Value = client
            .post(format!("{hub_url2}/relay/agent-bob"))
            .bearer_auth(&charlie_get_jwt)
            .body(get_after)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(charlie_snap["error"]["code"], json!(-32001), "tid={tid}: {charlie_snap}");
    }

    hub_state2.shutdown().await;
    hub_handle2.abort();
    bob_mgmt_handle.abort();
    bob_state.shutdown().await;
}

#[tokio::test]
async fn hub_real_time_revocation_900kib_cap_sse_multiplexing_and_hub_outage_lan() {
    marklet_core::ensure_tls_provider();
    let admin_tok = "hub-admin-revocation";
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let (hub_addr, hub_state, hub_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        admin_tokens: vec![admin_tok.to_string()],
        task_ttl_ms: 86_400_000,
        heartbeat_timeout_ms: 5_000,
        egress_salt: Some("salt-m2".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let hub_url = format!("http://{hub_addr}");

    let (_alice_dir, alice_state, alice_id, _alice_mgmt, alice_mgmt_handle) =
        setup_pki_peer_daemon("agent-alice", Some(&hub_url)).await;
    let (_bob_dir, bob_state, bob_id, _bob_mgmt, bob_mgmt_handle) =
        setup_pki_peer_daemon("agent-bob", Some(&hub_url)).await;
    let (_charlie_dir, charlie_state, charlie_id, _charlie_mgmt, charlie_mgmt_handle) =
        setup_pki_peer_daemon("agent-charlie", Some(&hub_url)).await;
    let dave_dir = TempDir::new().unwrap();
    let dave_id = load_or_init_identity(dave_dir.path(), Some("agent-dave")).unwrap();

    // Start Bob's direct LAN gateway to verify LAN resilience during Hub outage and revocation rejection
    let (bob_gw_addr, bob_gw_handle) = start_gateway_server(bob_state.clone(), "127.0.0.1", 0)
        .await
        .unwrap();
    let bob_lan_url = format!("http://{bob_gw_addr}");

    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-alice", alice_id.public_key_b64()).await;
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-bob", bob_id.public_key_b64()).await;
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-charlie", charlie_id.public_key_b64()).await;
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-dave", dave_id.public_key_b64()).await;

    // 1. Offline checks: 900 KiB limit (921_601 bytes -> 413), offline /mcp -> 503 -32010, offline SendStreamingMessage -> 503 -32010
    let oversized = vec![b'x'; MAX_RELAY_BODY_BYTES + 1];
    let oversized_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &oversized).unwrap();
    let resp_413 = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&oversized_jwt)
        .body(oversized)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_413.status().as_u16(), 413);
    let err_413: Value = resp_413.json().await.unwrap();
    assert_eq!(err_413["error"]["code"], json!(-32600));
    assert!(err_413["error"]["message"]
        .as_str()
        .unwrap()
        .contains("relay_payload_too_large"));

    let mcp_body = serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap();
    let mcp_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &mcp_body).unwrap();
    let mcp_off = client
        .post(format!("{hub_url}/relay/agent-bob/mcp"))
        .bearer_auth(&mcp_jwt)
        .body(mcp_body)
        .send()
        .await
        .unwrap();
    assert_eq!(mcp_off.status().as_u16(), 503);
    let mcp_off_val: Value = mcp_off.json().await.unwrap();
    assert_eq!(mcp_off_val["error"]["code"], json!(-32010));

    let stream_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "SendStreamingMessage",
        "params": {
            "skillId": "slow_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "offline-stream", "delay_ms": 10 } }] }
        }
    }))
    .unwrap();
    let stream_off_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &stream_body).unwrap();
    let stream_off = client
        .post(format!("{hub_url}/relay/agent-bob"))
        .bearer_auth(&stream_off_jwt)
        .body(stream_body)
        .send()
        .await
        .unwrap();
    assert_eq!(stream_off.status().as_u16(), 503);
    let stream_off_val: Value = stream_off.json().await.unwrap();
    assert_eq!(stream_off_val["error"]["code"], json!(-32010));

    // Queue an offline task for offline `agent-dave`, then revoke `agent-dave`
    let dave_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "SendMessage",
        "params": {
            "id": "tsk_dave_purged",
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "for-dave" } }] }
        }
    }))
    .unwrap();
    let dave_send_jwt = sign_request_eddsa_jwt(&alice_id, "agent-dave", &dave_body).unwrap();
    let dave_queued: Value = client
        .post(format!("{hub_url}/relay/agent-dave"))
        .bearer_auth(&dave_send_jwt)
        .body(dave_body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dave_queued["result"]["status"]["state"], json!("submitted"));

    let revoke_dave = client
        .delete(format!("{hub_url}/admin/agents/agent-dave"))
        .bearer_auth(admin_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_dave.status().as_u16(), 200);
    let revoke_dave_val: Value = revoke_dave.json().await.unwrap();
    assert_eq!(revoke_dave_val["purged_tasks"], json!(1));

    let dave_get_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "GetTask",
        "params": { "id": "tsk_dave_purged" }
    }))
    .unwrap();
    let dave_get_jwt = sign_request_eddsa_jwt(&alice_id, "agent-dave", &dave_get_body).unwrap();
    let dave_revoked_get = client
        .post(format!("{hub_url}/relay/agent-dave"))
        .bearer_auth(&dave_get_jwt)
        .body(dave_get_body)
        .send()
        .await
        .unwrap();
    assert_eq!(dave_revoked_get.status().as_u16(), 403);

    // 2. Connect Bob and Charlie via WS -> check egress_hash, AgentCard, and concurrent multiplexed SSE streams
    let bob_stop = CancellationToken::new();
    let bob_conn = start_relay_connector(
        bob_state.clone(),
        RelayConnectorConfig {
            relay_url: hub_url.clone(),
            agent_id: Some("agent-bob".to_string()),
            lan_port: Some(bob_gw_addr.port()),
            heartbeat_interval: Duration::from_millis(200),
            reconnect_interval: Duration::from_millis(100),
            ..Default::default()
        },
        bob_stop.clone(),
    );
    let charlie_stop = CancellationToken::new();
    let charlie_conn = start_relay_connector(
        charlie_state.clone(),
        RelayConnectorConfig {
            relay_url: hub_url.clone(),
            agent_id: Some("agent-charlie".to_string()),
            lan_advertise: false,
            heartbeat_interval: Duration::from_millis(200),
            reconnect_interval: Duration::from_millis(100),
            ..Default::default()
        },
        charlie_stop.clone(),
    );

    let bob_info = wait_for_agent_online(&client, &hub_url, &alice_id, "agent-bob", true).await;
    wait_for_agent_online(&client, &hub_url, &alice_id, "agent-charlie", true).await;
    assert!(!bob_info["egress_hash"].as_str().unwrap_or("").is_empty());

    // Salted egress_hash comparison using CF-Connecting-IP header
    let jwt_hub_1 = sign_request_eddsa_jwt(&alice_id, "hub", b"").unwrap();
    let same_ip_info: Value = client
        .get(format!("{hub_url}/agents/agent-bob"))
        .header("CF-Connecting-IP", "127.0.0.1")
        .bearer_auth(&jwt_hub_1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jwt_hub_2 = sign_request_eddsa_jwt(&alice_id, "hub", b"").unwrap();
    let diff_ip_info: Value = client
        .get(format!("{hub_url}/agents/agent-bob"))
        .header("CF-Connecting-IP", "203.0.113.99")
        .bearer_auth(&jwt_hub_2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(same_ip_info["egress_hash"], same_ip_info["caller_egress_hash"]);
    assert_ne!(diff_ip_info["egress_hash"], diff_ip_info["caller_egress_hash"]);

    // Relay AgentCard endpoints
    for card_path in [
        format!("{hub_url}/relay/agent-bob/.well-known/agent-card.json"),
        format!("{hub_url}/relay/agent-bob/.well-known/agent.json"),
    ] {
        let jwt_card = sign_request_eddsa_jwt(&alice_id, "agent-bob", b"").unwrap();
        let card: Value = client
            .get(&card_path)
            .bearer_auth(&jwt_card)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(card["url"].as_str().unwrap().ends_with("/relay/agent-bob"));
        assert!(card["securitySchemes"]["agentJwt"].is_object());
    }

    // Concurrent multiplexed SSE streams (`request_id`-multiplexed over Bob's single WS)
    let make_stream_req = |rpc_id: i64, q: &str, delay_ms: i64| {
        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "method": "SendStreamingMessage",
            "params": {
                "skillId": "slow_echo",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": q, "delay_ms": delay_ms } }] }
            }
        }))
        .unwrap();
        let jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &body).unwrap();
        (body, jwt)
    };
    let (sbody1, sjwt1) = make_stream_req(101, "mux-one", 80);
    let (sbody2, sjwt2) = make_stream_req(102, "mux-two", 20);

    let read_sse_final = |body: Vec<u8>, jwt: String| {
        let cli = client.clone();
        let url = format!("{hub_url}/relay/agent-bob");
        async move {
            let resp = cli.post(url).bearer_auth(&jwt).body(body).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 200);
            let mut stream = resp.bytes_stream();
            let mut buf = String::new();
            let mut artifact_echo = None;
            let mut saw_final = false;
            while let Some(Ok(chunk)) = stream.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = buf.find("\n\n") {
                    let block = buf[..pos].to_string();
                    buf.drain(..pos + 2);
                    for line in block.lines() {
                        if let Some(raw) = line.strip_prefix("data:") {
                            let evt: Value = serde_json::from_str(raw.trim()).unwrap();
                            if evt["result"]["kind"] == "artifact-update" {
                                artifact_echo = evt["result"]["artifact"]["parts"][0]["data"]["streamed_echo"]
                                    .as_str()
                                    .map(ToString::to_string);
                            }
                            if evt["result"]["kind"] == "status-update" && evt["result"]["final"] == true {
                                saw_final = evt["result"]["status"]["state"] == "completed";
                            }
                        }
                    }
                }
            }
            assert!(saw_final, "expected final SSE status-update");
            artifact_echo.unwrap()
        }
    };

    let (echo1, echo2) = tokio::join!(read_sse_final(sbody1, sjwt1), read_sse_final(sbody2, sjwt2));
    assert_eq!(echo1, "mux-one");
    assert_eq!(echo2, "mux-two");

    // 3. Real-time revocation of connected `agent-charlie`
    for _ in 0..40 {
        if pki_directory_path(bob_state.marklet_home.as_path()).exists() {
            let snap = bob_state.identity.pki_directory().await;
            if snap.get_active_public_key("agent-charlie").is_some()
                && snap.get_active_public_key("agent-alice").is_some()
            {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let revoke_charlie = client
        .delete(format!("{hub_url}/admin/agents/agent-charlie"))
        .bearer_auth(admin_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_charlie.status().as_u16(), 200);

    // Charlie's active WS is dropped immediately
    wait_for_agent_online(&client, &hub_url, &alice_id, "agent-charlie", false).await;

    // Bob receives `pki_revoked` WS push and evicts Charlie immediately
    let mut bob_evicted_charlie = false;
    for _ in 0..60 {
        let snap = bob_state.identity.pki_directory().await;
        if snap.get_active_public_key("agent-charlie").is_none() {
            bob_evicted_charlie = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bob_evicted_charlie, "Bob must evict Charlie upon pki_revoked WS push");

    // Revoked Charlie is rejected on Hub AND direct LAN gateway
    let charlie_lan_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 900,
        "method": "SendMessage",
        "params": {
            "skillId": "eng_echo",
            "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "revoked-lan" } }] }
        }
    }))
    .unwrap();
    let charlie_lan_jwt = sign_request_eddsa_jwt(&charlie_id, "agent-bob", &charlie_lan_body).unwrap();
    assert_eq!(
        client
            .post(format!("{bob_lan_url}/a2a"))
            .bearer_auth(&charlie_lan_jwt)
            .body(charlie_lan_body.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // 4. Hub outage resilience: shut down Hub; Alice (active in Bob's local pki_directory.json)
    // can still call Bob over direct LAN HTTP!
    bob_stop.cancel();
    charlie_stop.cancel();
    let _ = bob_conn.await;
    let _ = charlie_conn.await;
    hub_state.shutdown().await;
    hub_handle.abort();

    let alice_lan_jwt = sign_request_eddsa_jwt(&alice_id, "agent-bob", &charlie_lan_body).unwrap();
    let alice_lan_resp = client
        .post(format!("{bob_lan_url}/a2a"))
        .bearer_auth(&alice_lan_jwt)
        .body(charlie_lan_body)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_lan_resp.status().as_u16(), 200);
    let alice_lan_val: Value = alice_lan_resp.json().await.unwrap();
    assert_eq!(alice_lan_val["result"]["status"]["state"], json!("completed"));
    assert_eq!(
        alice_lan_val["result"]["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("revoked-lan")
    );

    bob_gw_handle.abort();
    alice_mgmt_handle.abort();
    bob_mgmt_handle.abort();
    charlie_mgmt_handle.abort();
    alice_state.shutdown().await;
    bob_state.shutdown().await;
    charlie_state.shutdown().await;
}

#[tokio::test]
async fn relay_waits_for_ws_register_before_reporting_online_or_authenticating() {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use futures::SinkExt;
    use marklet_core::config::gateway::gateway_token_sha256_hex;
    use marklet_daemon::relay::protocol::{
        HubClientFrame, HubServerFrame, RelayCatalogWorkflow, RelaySanitizedCatalog,
        RelayTokenVerifier,
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    let relay_daemon_tok = "race-daemon-secret";
    let caller_secret = "race-caller-secret";
    let (relay_addr, relay_state, relay_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        daemon_tokens: vec![relay_daemon_tok.to_string()],
        caller_tokens: Vec::new(),
        task_ttl_ms: 30_000,
        heartbeat_timeout_ms: 5_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let relay_url = format!("http://{relay_addr}");
    let ws_url = format!("ws://{relay_addr}/ws?id=race-peer");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let mut req = ws_url.into_client_request().unwrap();
    req.headers_mut().insert(
        tokio_tungstenite::tungstenite::http::header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {relay_daemon_tok}")).unwrap(),
    );
    let (ws_stream, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let (mut sink, mut stream) = ws_stream.split();

    // Even after WS upgrade, peer must NOT be reported online before `HubClientFrame::Register`
    tokio::time::sleep(Duration::from_millis(50)).await;
    let health_before: Value = client
        .get(format!("{relay_url}/_relay/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health_before["peer_online"], json!(false));

    let register_frame = HubClientFrame::Register {
        lan_urls: Vec::new(),
        card: json!({
            "name": "race-peer",
            "skills": [{ "id": "race_echo", "name": "Race Echo" }]
        }),
        mcp_tools: Vec::new(),
        token_verifiers: vec![RelayTokenVerifier {
            actor: Actor {
                kind: ActorKind::User,
                id: "alice".to_string(),
                display_name: Some("Alice".to_string()),
                groups: Vec::new(),
            },
            token_sha256: gateway_token_sha256_hex(caller_secret),
        }],
        catalog: Some(RelaySanitizedCatalog {
            agent_name: Some("race-peer".to_string()),
            workflows: vec![RelayCatalogWorkflow {
                workspace_id: "starter".to_string(),
                workspace_name: "starter".to_string(),
                workflow_name: "race_echo".to_string(),
                exposed_name: "race_echo".to_string(),
                title: Some("Race Echo".to_string()),
                description: "Race test workflow".to_string(),
                input_schema: json!({ "type": "object" }),
                output_schema: json!({ "type": "object" }),
                published_mcp_eligible: true,
                can_pause_for_operator: false,
                has_conversation: false,
                allowed_actors: vec!["user:alice".to_string()],
            }],
            ..Default::default()
        }),
    };

    let ws_task = tokio::spawn(async move {
        // Delay Register to keep the peer in `registered == false` while HTTP requests arrive.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let txt = serde_json::to_string(&register_frame).unwrap();
        sink.send(WsMessage::Text(txt.into())).await.unwrap();

        while let Some(Ok(msg)) = stream.next().await {
            if let WsMessage::Text(raw) = msg {
                if let Ok(HubServerFrame::ForwardReq { request_id, path, .. }) =
                    serde_json::from_str::<HubServerFrame>(raw.as_str())
                {
                    let body = if path == "/mcp" {
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": { "tools": [{ "name": "race_echo" }] }
                        }))
                        .unwrap()
                    } else {
                        serde_json::to_vec(&json!({
                            "name": "race-peer",
                            "skills": [{ "id": "race_echo", "name": "Race Echo" }]
                        }))
                        .unwrap()
                    };
                    let reply = HubClientFrame::ForwardRes {
                        request_id,
                        status: 200,
                        headers: vec![("content-type".to_string(), "application/json".to_string())],
                        body_b64: STANDARD.encode(body),
                    };
                    let reply_txt = serde_json::to_string(&reply).unwrap();
                    if sink.send(WsMessage::Text(reply_txt.into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Fire caller-facing requests BEFORE `Register` arrives; they must wait and succeed with 200.
    let legacy_fut = client
        .get(format!("{relay_url}/.well-known/agent.json"))
        .bearer_auth(caller_secret)
        .send();
    let scoped_fut = client
        .get(format!("{relay_url}/relay/race-peer/.well-known/agent-card.json"))
        .bearer_auth(caller_secret)
        .send();
    let mcp_fut = client
        .post(format!("{relay_url}/relay/race-peer/mcp"))
        .bearer_auth(caller_secret)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send();

    let (legacy_res, scoped_res, mcp_res) = tokio::join!(legacy_fut, scoped_fut, mcp_fut);

    let legacy_resp = legacy_res.unwrap();
    let legacy_status = legacy_resp.status();
    let legacy_body = legacy_resp.text().await.unwrap();
    assert_eq!(
        legacy_status.as_u16(),
        200,
        "legacy card should wait for register, got {legacy_status}: {legacy_body}"
    );
    let legacy_card: Value = serde_json::from_str(&legacy_body).unwrap();
    assert_eq!(legacy_card["skills"][0]["id"], json!("race_echo"));

    let scoped_resp = scoped_res.unwrap();
    let scoped_status = scoped_resp.status();
    let scoped_body = scoped_resp.text().await.unwrap();
    assert_eq!(
        scoped_status.as_u16(),
        200,
        "scoped card should wait for register, got {scoped_status}: {scoped_body}"
    );
    let scoped_card: Value = serde_json::from_str(&scoped_body).unwrap();
    assert_eq!(scoped_card["skills"][0]["id"], json!("race_echo"));

    let mcp_resp = mcp_res.unwrap();
    let mcp_status = mcp_resp.status();
    let mcp_body = mcp_resp.text().await.unwrap();
    assert_eq!(
        mcp_status.as_u16(),
        200,
        "relay mcp should wait for register, got {mcp_status}: {mcp_body}"
    );
    let mcp_json: Value = serde_json::from_str(&mcp_body).unwrap();
    assert_eq!(mcp_json["result"]["tools"][0]["name"], json!("race_echo"));

    let health_after: Value = client
        .get(format!("{relay_url}/_relay/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health_after["peer_online"], json!(true));

    ws_task.abort();
    relay_state.shutdown().await;
    relay_handle.abort();
}

#[tokio::test]
async fn cli_without_agent_id_does_not_poison_override_and_identity_rotation_reconnects_ws() {
    let admin_tok = "adm-rotation-tok";
    let (hub_addr, hub_state, hub_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        admin_tokens: vec![admin_tok.to_string()],
        task_ttl_ms: 60_000,
        heartbeat_timeout_ms: 5_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let hub_url = format!("http://{hub_addr}");
    let client = reqwest::Client::new();

    let alice_dir = TempDir::new().unwrap();
    let alice_id = load_or_init_identity(alice_dir.path(), Some("agent-alice-rot")).unwrap();
    enroll_hub_agent(&client, &hub_url, admin_tok, "agent-alice-rot", alice_id.public_key_b64()).await;

    let (bob_dir, bob_state, bob_id, _bob_mgmt, bob_mgmt_handle) =
        setup_pki_peer_daemon("bob-v1", Some(&hub_url)).await;
    for aid in ["bob-v1", "bob-v2", "bob-v3"] {
        enroll_hub_agent(&client, &hub_url, admin_tok, aid, bob_id.public_key_b64()).await;
    }

    // A.1: Starting connector with `agent_id: None` (simulating `marklet serve` without `--agent-id`)
    // MUST NOT poison `cli_agent_id_override`.
    let bob_stop = CancellationToken::new();
    let bob_conn = start_relay_connector(
        bob_state.clone(),
        RelayConnectorConfig {
            relay_url: hub_url.clone(),
            agent_id: None,
            heartbeat_interval: Duration::from_millis(120),
            reconnect_interval: Duration::from_millis(100),
            ..Default::default()
        },
        bob_stop.clone(),
    );

    wait_for_agent_online(&client, &hub_url, &alice_id, "bob-v1", true).await;
    assert_eq!(
        bob_state.identity.snapshot().cli_agent_id_override,
        None,
        "omitting CLI --agent-id must leave Tier-1 override unset"
    );
    let epoch_v1 = bob_state.identity.snapshot().identity_epoch;

    // A.3 + A.2: Changing `gateway.yaml` `agent_id` ("bob-v1" -> "bob-v2") bumps `identity_epoch`,
    // emits `IdentityRotated`, and immediately reconnects Hub WS under the new identity.
    std::fs::write(
        gateway_file_path(bob_dir.path()),
        format!(
            "default_workspace: starter\nagent_id: \"bob-v2\"\nagent_name: \"Peer bob-v2\"\nhub:\n  enabled: true\n  url: \"{hub_url}\"\n  lan_advertise: false\n  offline_task_ttl: \"24h\"\n"
        ),
    )
    .unwrap();

    wait_for_agent_online(&client, &hub_url, &alice_id, "bob-v2", true).await;
    assert!(
        bob_state.identity.snapshot().identity_epoch > epoch_v1,
        "external gateway.yaml agent_id change must bump identity_epoch"
    );
    assert_eq!(bob_state.identity.snapshot().cli_agent_id_override, None);

    // A.2: `AgentIdOverrideChanged` also reconnects Hub WS immediately, and clearing override reverts to Tier-2.
    bob_state
        .identity
        .set_cli_agent_id_override(Some("bob-v3".to_string()))
        .unwrap();
    wait_for_agent_online(&client, &hub_url, &alice_id, "bob-v3", true).await;

    bob_state
        .identity
        .set_cli_agent_id_override(None)
        .unwrap();
    wait_for_agent_online(&client, &hub_url, &alice_id, "bob-v2", true).await;

    bob_stop.cancel();
    let _ = bob_conn.await;
    bob_mgmt_handle.abort();
    bob_state.shutdown().await;
    hub_state.shutdown().await;
    hub_handle.abort();
}

#[tokio::test]
async fn relay_ws_reconnect_flushes_pending_offline_ack_and_executes_workspace_scoped_offline_task() {
    let (dir, state, mgmt_url, mgmt_handle) = setup_relay_test_daemon().await;
    // Enable multi-workspace catalog exposure by removing `default_workspace: starter`.
    let gw_yaml = std::fs::read_to_string(gateway_file_path(dir.path())).unwrap();
    std::fs::write(
        gateway_file_path(dir.path()),
        gw_yaml.replace("default_workspace: starter\n", ""),
    )
    .unwrap();

    // Register a second non-default workspace `ws_beta` with workflows absent from `starter`.
    let beta_dir = TempDir::new().unwrap();
    std::fs::create_dir_all(beta_dir.path().join("config")).unwrap();
    std::fs::create_dir_all(beta_dir.path().join("workflows")).unwrap();
    std::fs::write(
        beta_dir.path().join("config/actors.yaml"),
        r#"groups:
  engineering:
    - alice
"#,
    )
    .unwrap();
    std::fs::write(
        beta_dir.path().join("config/tools.yaml"),
        r#"tools:
  - name: beta_echo_tool
    type: ts
    runtime: sandbox
    description: Beta echo
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input) {
        return { beta_echo: input.query ?? "" };
      }
  - name: beta_gated_tool
    type: ts
    runtime: sandbox
    description: Beta gated tool
    require_approval: true
    side_effect: true
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input) {
        return { beta_gated: input.query ?? "" };
      }
"#,
    )
    .unwrap();
    std::fs::write(
        beta_dir.path().join("workflows/beta_echo.md"),
        r#"---
name: beta_echo
description: Workspace-scoped echo in ws_beta
published: true
allowed_actors:
  - group:engineering
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["beta_echo"]
  properties:
    beta_echo:
      type: string
steps:
  - id: run
    type: tool
    tool: beta_echo_tool
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();
    std::fs::write(
        beta_dir.path().join("workflows/beta_gated.md"),
        r#"---
name: beta_gated
description: Workspace-scoped gated workflow in ws_beta
published: true
allowed_actors:
  - group:engineering
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["beta_gated"]
  properties:
    beta_gated:
      type: string
steps:
  - id: run
    type: tool
    tool: beta_gated_tool
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    let ws_beta = state
        .register_workspace(
            Some("ws_beta".to_string()),
            &beta_dir.path().to_string_lossy(),
            false,
        )
        .await
        .expect("register ws_beta");
    let ws_beta_id = ws_beta.id.clone();

    let relay_daemon_tok = "relay-d1-d2-secret";
    let (relay_addr, relay_state, relay_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        daemon_tokens: vec![relay_daemon_tok.to_string()],
        caller_tokens: Vec::new(),
        task_ttl_ms: 60_000,
        heartbeat_timeout_ms: 5_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let relay_url = format!("http://{relay_addr}");
    let client = reqwest::Client::new();

    // Prime Relay with initial catalog & disconnect so Relay enters offline inbox mode cleanly.
    let stop0 = CancellationToken::new();
    let conn0 = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "peer-d1-d2".to_string(),
            agent_id: None,
            heartbeat_interval: Duration::from_millis(120),
            reconnect_interval: Duration::from_millis(80),
            inbox_poll_interval: Duration::from_millis(60),
            ..Default::default()
        },
        stop0.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;
    stop0.cancel();
    let _ = conn0.await;
    wait_for_relay_online(&client, &relay_url, false).await;

    // D.2: Enqueue offline task via `/workspaces/{ws_beta_id}/a2a` while daemon is offline.
    let queued_beta: Value = client
        .post(format!("{relay_url}/workspaces/{ws_beta_id}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tasks/send",
            "params": {
                "skillId": "beta_echo",
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "ws-beta-offline-ok" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(queued_beta["result"]["status"]["state"], json!("submitted"), "{queued_beta}");
    let beta_tid = queued_beta["result"]["id"].as_str().unwrap().to_string();

    let stop1 = CancellationToken::new();
    let conn1 = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "peer-d1-d2".to_string(),
            agent_id: None,
            heartbeat_interval: Duration::from_millis(120),
            reconnect_interval: Duration::from_millis(80),
            inbox_poll_interval: Duration::from_millis(60),
            ..Default::default()
        },
        stop1.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    let mut beta_done = Value::Null;
    for _ in 0..80 {
        let got: Value = client
            .post(format!("{relay_url}/workspaces/{ws_beta_id}/a2a"))
            .bearer_auth("alice-relay-secret-111")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tasks/get",
                "params": { "id": &beta_tid }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if got["result"]["status"]["state"] == json!("completed") {
            beta_done = got;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert_eq!(
        beta_done["result"]["status"]["state"],
        json!("completed"),
        "workspace-scoped offline task must execute in {ws_beta_id}: {beta_done}"
    );
    let beta_runs = state
        .store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some(&ws_beta_id),
            workflow_name: Some("beta_echo"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(beta_runs.len(), 1, "expected run inside {ws_beta_id}");

    // D.1: WS reconnect while an offline task is running/completing must not drop terminal OfflineAck.
    stop1.cancel();
    let _ = conn1.await;
    wait_for_relay_online(&client, &relay_url, false).await;

    let queued_gated: Value = client
        .post(format!("{relay_url}/workspaces/{ws_beta_id}/a2a"))
        .bearer_auth("alice-relay-secret-111")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tasks/send",
            "params": {
                "skillId": "beta_gated",
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "flush-across-ws-reconnect" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let gated_tid = queued_gated["result"]["id"].as_str().unwrap().to_string();

    let stop2 = CancellationToken::new();
    let conn2 = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "peer-d1-d2".to_string(),
            agent_id: None,
            heartbeat_interval: Duration::from_millis(120),
            reconnect_interval: Duration::from_millis(80),
            inbox_poll_interval: Duration::from_millis(60),
            ..Default::default()
        },
        stop2.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    let mut aid_opt = None;
    for _ in 0..80 {
        let aprs: Value = client
            .get(format!("{mgmt_url}/api/v1/approvals"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(first) = aprs["approvals"]
            .as_array()
            .and_then(|arr| arr.iter().find(|a| a["status"] == json!("pending")))
        {
            aid_opt = first["approval_id"].as_str().map(ToString::to_string);
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let aid = aid_opt.expect("pending approval for beta_gated");

    // Force an immediate WS reconnect right before resolving approval so OfflineAck bridges the reconnect!
    state.identity.rotate_identity(None, true).await.unwrap();
    client
        .post(format!("{mgmt_url}/api/v1/approvals/{aid}/decide"))
        .json(&json!({ "approved": true, "decided_by": "op" }))
        .send()
        .await
        .unwrap();

    let mut gated_done = Value::Null;
    for _ in 0..80 {
        let got: Value = client
            .post(format!("{relay_url}/workspaces/{ws_beta_id}/a2a"))
            .bearer_auth("alice-relay-secret-111")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tasks/get",
                "params": { "id": &gated_tid }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if got["result"]["status"]["state"] == json!("completed") {
            gated_done = got;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert_eq!(
        gated_done["result"]["status"]["state"],
        json!("completed"),
        "terminal OfflineAck must be delivered across WS reconnect: {gated_done}"
    );

    stop2.cancel();
    let _ = conn2.await;
    relay_state.shutdown().await;
    relay_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn relay_agent_card_forwards_static_token_verified_actor_and_filters_offline_catalog() {
    let (_dir, state, _mgmt_url, mgmt_handle) = setup_relay_test_daemon().await;

    let relay_daemon_tok = "relay-d3-peer-tok";
    // Hub-local static tokens unknown to daemon's gateway.yaml (testing via_hub_static_token).
    let alice_static = RelayCallerToken::from_secret(
        Actor {
            kind: ActorKind::User,
            id: "alice".to_string(),
            display_name: Some("Alice Static".to_string()),
            groups: Vec::new(),
        },
        "alice-hub-static-tok",
    )
    .unwrap();
    let bob_static = RelayCallerToken::from_secret(
        Actor {
            kind: ActorKind::User,
            id: "bob".to_string(),
            display_name: Some("Bob Static".to_string()),
            groups: Vec::new(),
        },
        "bob-hub-static-tok",
    )
    .unwrap();

    let (relay_addr, relay_state, relay_handle) = start_relay_server(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        daemon_tokens: vec![relay_daemon_tok.to_string()],
        caller_tokens: vec![alice_static, bob_static],
        task_ttl_ms: 60_000,
        heartbeat_timeout_ms: 5_000,
        ..Default::default()
    })
    .await
    .unwrap();
    let relay_url = format!("http://{relay_addr}");
    let client = reqwest::Client::new();

    let stop = CancellationToken::new();
    let conn = start_relay_connector(
        state.clone(),
        RelayConnectorConfig {
            relay_url: relay_url.clone(),
            relay_token: relay_daemon_tok.to_string(),
            peer_id: "peer-d3".to_string(),
            agent_id: None,
            heartbeat_interval: Duration::from_millis(120),
            reconnect_interval: Duration::from_millis(80),
            ..Default::default()
        },
        stop.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    let peer_agent_id = state
        .identity
        .resolve_identity(None)
        .await
        .unwrap()
        .agent_id()
        .to_string();

    let extract_skill_ids = |card: &Value| -> Vec<String> {
        card["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["id"].as_str().map(ToString::to_string))
            .collect()
    };

    // Online forward with Hub static token (unknown to daemon gateway.yaml) must still authorize via verified_actor.
    let alice_online_card: Value = client
        .get(format!("{relay_url}/relay/{peer_agent_id}/.well-known/agent-card.json"))
        .bearer_auth("alice-hub-static-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_online_skills = extract_skill_ids(&alice_online_card);
    assert!(alice_online_skills.contains(&"eng_echo".to_string()), "{alice_online_card}");
    assert!(alice_online_skills.contains(&"gated_approval".to_string()), "{alice_online_card}");
    assert!(!alice_online_skills.contains(&"ops_echo".to_string()), "{alice_online_card}");
    assert!(!alice_online_skills.contains(&"private_wf".to_string()), "{alice_online_card}");

    let bob_online_card: Value = client
        .get(format!("{relay_url}/relay/{peer_agent_id}/.well-known/agent-card.json"))
        .bearer_auth("bob-hub-static-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_online_skills = extract_skill_ids(&bob_online_card);
    assert!(bob_online_skills.contains(&"ops_echo".to_string()), "{bob_online_card}");
    assert!(!bob_online_skills.contains(&"eng_echo".to_string()), "{bob_online_card}");
    assert!(!bob_online_skills.contains(&"gated_approval".to_string()), "{bob_online_card}");

    // Ensure CatalogSync settled before disconnecting, then verify offline card ACL filtering against latest_catalogs.
    tokio::time::sleep(Duration::from_millis(150)).await;
    stop.cancel();
    let _ = conn.await;
    wait_for_relay_online(&client, &relay_url, false).await;

    let alice_offline_card: Value = client
        .get(format!("{relay_url}/relay/{peer_agent_id}/.well-known/agent-card.json"))
        .bearer_auth("alice-hub-static-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_offline_skills = extract_skill_ids(&alice_offline_card);
    assert!(alice_offline_skills.contains(&"eng_echo".to_string()), "{alice_offline_card}");
    assert!(alice_offline_skills.contains(&"gated_approval".to_string()), "{alice_offline_card}");
    assert!(!alice_offline_skills.contains(&"ops_echo".to_string()), "{alice_offline_card}");
    assert!(!alice_offline_skills.contains(&"private_wf".to_string()), "{alice_offline_card}");

    let bob_offline_card: Value = client
        .get(format!("{relay_url}/relay/{peer_agent_id}/.well-known/agent-card.json"))
        .bearer_auth("bob-hub-static-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_offline_skills = extract_skill_ids(&bob_offline_card);
    assert!(bob_offline_skills.contains(&"ops_echo".to_string()), "{bob_offline_card}");
    assert!(!bob_offline_skills.contains(&"eng_echo".to_string()), "{bob_offline_card}");
    assert!(!bob_offline_skills.contains(&"gated_approval".to_string()), "{bob_offline_card}");

    relay_state.shutdown().await;
    relay_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}
