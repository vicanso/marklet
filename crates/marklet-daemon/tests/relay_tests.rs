use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use marklet_core::config::actors::{Actor, ActorKind};
use marklet_core::config::gateway::{gateway_file_path, parse_relay_yaml};
use marklet_core::config::secrets::SecretResolver;
use marklet_core::store::turso::RunListFilter;
use marklet_daemon::{
    build_sanitized_catalog, start_http_server, start_relay_connector, start_relay_server,
    DaemonConfig, DaemonState, RelayCallerToken, RelayConfig, RelayConnectorConfig,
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
        },
        stop1.clone(),
    );
    wait_for_relay_online(&client, &relay_url, true).await;

    // 1. Online forwarding: AgentCard, MCP tools/list, MCP tools/call, ACL enforcement, and live A2A SSE streaming
    let card: Value = client
        .get(format!("{relay_url}/.well-known/agent.json"))
        .bearer_auth("alice-relay-secret-111")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let skill_ids: Vec<&str> = card["skills"]
        .as_array()
        .unwrap()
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
