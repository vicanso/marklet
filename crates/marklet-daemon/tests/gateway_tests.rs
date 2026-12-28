use std::collections::BTreeMap;
use std::time::Duration;

use futures::StreamExt;
use marklet_core::config::gateway::{gateway_file_path, load_gateway_config, parse_gateway_yaml};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::{McpServerConfig, McpTransport, DEFAULT_MCP_REFRESH_INTERVAL_SECS};
use marklet_core::engine::events::RunStatus;
use marklet_core::registry::mcp::McpPool;
use marklet_daemon::{start_gateway_server, start_http_server, DaemonConfig, DaemonState};
use serde_json::{json, Value};
use tempfile::TempDir;

async fn setup_gateway_test_env() -> (
    TempDir,
    std::sync::Arc<DaemonState>,
    String,
    String,
    tokio::task::JoinHandle<()>,
    tokio::task::JoinHandle<()>,
) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("config")).unwrap();

    // Store Alice's token via SecretResolver (file-backed secrets.json in tests)
    let resolver = SecretResolver::new(home.clone(), None);
    resolver
        .store()
        .set("ALICE_GW_TOKEN", "secret-alice-token-123")
        .unwrap();
    resolver
        .store()
        .set("BOB_GW_TOKEN", "secret-bob-token-456")
        .unwrap();

    // Configure gateway.yaml including deliberately forbidden `user:local` and `local` entries
    // alongside valid named external actors to verify runtime strict rejection of `local`.
    std::fs::write(
        gateway_file_path(&home),
        r#"
default_workspace: starter
agent_name: Marklet Test Gateway
tokens:
  - actor: local
    token: forbidden-bare-local
  - actor: user:local
    token: forbidden-user-local
  - actor: user:alice
    display_name: Alice Chen
    token: ${ALICE_GW_TOKEN}
  - actor: user:bob
    display_name: Bob Li
    token: env:BOB_GW_TOKEN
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
    - user:bob
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: echo_json
    type: ts
    runtime: sandbox
    description: Echo JSON payload safely in sandbox
    require_approval: false
    side_effect: false
    parameters:
      type: object
      properties:
        query:
          type: string
    code: |
      export default async function(input, ctx) {
        const turns = ctx.run?.conversation?.turns ?? [];
        return {
          echo: input.query ?? "",
          actor: ctx.run?.actor?.id ?? "",
          turn_count: turns.length,
          prev_turns: turns.map(t => t.input?.query ?? "")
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

    // Private unpublished workflow
    std::fs::write(
        ws_dir.join("workflows/private_wf.md"),
        r#"---
name: private_wf
description: Private local-only workflow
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

    // Published workflow with contract errors (missing output_schema and allowed_actors)
    std::fs::write(
        ws_dir.join("workflows/broken_published.md"),
        r#"---
name: broken_published
published: true
description: Missing schema and actors
input_schema:
  type: object
steps:
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    // Pause-free Published Workflow for group:engineering (MCP + A2A eligible)
    std::fs::write(
        ws_dir.join("workflows/eng_echo.md"),
        r#"---
name: eng_echo
title: Engineering Echo
description: Echo query for engineering actors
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
    turn_count:
      type: integer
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

    // Pause-free Published Workflow restricted to group:ops
    std::fs::write(
        ws_dir.join("workflows/ops_echo.md"),
        r#"---
name: ops_echo
description: Echo query for ops actors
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

    // Operator-approval-gated Published Workflow (NOT MCP-eligible, A2A-eligible)
    std::fs::write(
        ws_dir.join("workflows/gated_approval.md"),
        r#"---
name: gated_approval
title: Gated Approval Workflow
description: Requires local operator approval before echoing
published: true
allowed_actors:
  - group:engineering
  - group:ops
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

    // Human-input-gated Published Workflow (NOT MCP-eligible, A2A-eligible)
    std::fs::write(
        ws_dir.join("workflows/human_input_wf.md"),
        r#"---
name: human_input_wf
description: Requires local operator human input form
published: true
allowed_actors:
  - alice
input_schema:
  type: object
  properties:
    topic:
      type: string
output_schema:
  type: object
  required: ["note"]
  properties:
    note:
      type: string
steps:
  - id: ask
    type: input
    prompt: Provide operator note
    form_schema:
      type: object
      required: ["note"]
      properties:
        note:
          type: string
---
"#,
    )
    .unwrap();

    // Child pausing workflow + published parent (NOT MCP-eligible transitively)
    std::fs::write(
        ws_dir.join("workflows/child_pause.md"),
        r#"---
name: child_pause
description: Child pause workflow
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    note: { type: string }
steps:
  - id: ask
    type: input
    form_schema:
      type: object
      properties:
        note: { type: string }
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/sub_pause_pub.md"),
        r#"---
name: sub_pause_pub
description: Published workflow delegating to pausing subworkflow
published: true
allowed_actors:
  - alice
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    note: { type: string }
steps:
  - id: sub
    type: workflow
    workflow: child_pause
---
"#,
    )
    .unwrap();

    // Multi-turn Conversational Published Workflow
    std::fs::write(
        ws_dir.join("workflows/chat_echo.md"),
        r#"---
name: chat_echo
description: Multi-turn conversation echo
published: true
allowed_actors:
  - group:engineering
conversation:
  max_turns: 10
  ttl: 1h
input_schema:
  type: object
  required: ["query"]
  properties:
    query:
      type: string
output_schema:
  type: object
  required: ["echo", "turn_count"]
  properties:
    echo:
      type: string
    turn_count:
      type: integer
    prev_turns:
      type: array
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

    state.reload_workspace("starter").await.unwrap();

    let (mgmt_addr, mgmt_handle) = start_http_server(state.clone(), "127.0.0.1", 0, false)
        .await
        .expect("start management http server");
    let (gw_addr, gw_handle) = start_gateway_server(state.clone(), "127.0.0.1", 0)
        .await
        .expect("start gateway http server");

    (
        dir,
        state,
        format!("http://{mgmt_addr}"),
        format!("http://{gw_addr}"),
        mgmt_handle,
        gw_handle,
    )
}

#[tokio::test]
async fn gateway_isolation_auth_local_rejection_and_default_deny() {
    let (_dir, state, mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Config loader strictly rejects `local` / `user:local`
    assert!(parse_gateway_yaml("tokens:\n  - actor: local\n    token: x\n", "gw").is_err());
    assert!(parse_gateway_yaml("tokens:\n  - actor: user:local\n    token: x\n", "gw").is_err());
    assert!(load_gateway_config(&state.marklet_home).is_err());

    // Missing / invalid / `local` tokens -> 401 Unauthorized on gateway
    for path in ["/.well-known/agent.json", "/mcp", "/a2a"] {
        let resp = client.get(format!("{gw_url}{path}")).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 401, "missing auth on {path}");

        let resp_bad = client
            .post(format!("{gw_url}{path}"))
            .bearer_auth("wrong-token")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_bad.status().as_u16(), 401, "bad auth on {path}");

        let resp_local = client
            .post(format!("{gw_url}{path}"))
            .bearer_auth("forbidden-user-local")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp_local.status().as_u16(),
            401,
            "`user:local` token must be rejected with 401 on {path}"
        );

        let resp_bare_local = client
            .post(format!("{gw_url}{path}"))
            .bearer_auth("forbidden-bare-local")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp_bare_local.status().as_u16(),
            401,
            "bare `local` token must be rejected with 401 on {path}"
        );
    }

    // Zero `/api/v1/*` routes mounted on external gateway (even with valid bearer token)
    for mgmt_path in [
        "/api/v1/health",
        "/api/v1/workspaces",
        "/api/v1/runs",
        "/api/v1/approvals",
        "/api/v1/human-inputs",
    ] {
        let r_unauth = client.get(format!("{gw_url}{mgmt_path}")).send().await.unwrap();
        assert_eq!(r_unauth.status().as_u16(), 404, "{mgmt_path} leaked on gateway");

        let r_authed = client
            .get(format!("{gw_url}{mgmt_path}"))
            .bearer_auth("secret-alice-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(
            r_authed.status().as_u16(),
            404,
            "{mgmt_path} leaked on authed gateway"
        );
    }
    let r_decide = client
        .post(format!("{gw_url}/api/v1/approvals/apr_1/decide"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({"approved": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r_decide.status().as_u16(), 404);

    // Local management plane still works, and has NO gateway routes
    let local_health = client.get(format!("{mgmt_url}/api/v1/health")).send().await.unwrap();
    assert_eq!(local_health.status().as_u16(), 200);
    let local_mcp = client
        .post(format!("{mgmt_url}/mcp"))
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(local_mcp.status().as_u16(), 404);

    // Nonexistent workspace on gateway returns 404
    let missing_ws = client
        .get(format!("{gw_url}/workspaces/does_not_exist/.well-known/agent.json"))
        .bearer_auth("secret-alice-token-123")
        .send()
        .await
        .unwrap();
    assert_eq!(missing_ws.status().as_u16(), 404);

    // Default-Deny: unpublished & broken_published -> 404 (not_found); ops_echo for alice -> 403 (forbidden)
    for (wf_name, expected_code, expected_http_hint) in [
        ("private_wf", -32004, 404),
        ("broken_published", -32004, 404),
        ("ops_echo", -32003, 403),
    ] {
        let mcp_resp: Value = client
            .post(format!("{gw_url}/mcp"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": wf_name, "arguments": { "query": "hi" } }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            mcp_resp["error"]["code"],
            json!(expected_code),
            "MCP {wf_name}: {mcp_resp}"
        );
        assert_eq!(mcp_resp["error"]["data"]["http_status"], json!(expected_http_hint));

        let a2a_resp: Value = client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "message/send",
                "params": {
                    "skillId": wf_name,
                    "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "hi" } }] }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            a2a_resp["error"]["code"],
            json!(expected_code),
            "A2A {wf_name}: {a2a_resp}"
        );
        assert_eq!(a2a_resp["error"]["data"]["http_status"], json!(expected_http_hint));
    }

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn gateway_mcp_pause_filtering_tools_call_and_client_interop() {
    let (_dir, state, _mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. initialize + notifications/initialized + ping
    let init_resp = client
        .post(format!("{gw_url}/mcp"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status().as_u16(), 200);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let init_json: Value = init_resp.json().await.unwrap();
    assert_eq!(init_json["result"]["protocolVersion"], json!("2024-11-05"));

    let notif_resp = client
        .post(format!("{gw_url}/mcp"))
        .bearer_auth("secret-alice-token-123")
        .header("mcp-session-id", &session_id)
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif_resp.status().as_u16(), 202);

    let ping_json: Value = client
        .post(format!("{gw_url}/mcp"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ping_json["result"], json!({}));

    // 2. tools/list filters out pausing workflows (gated_approval, human_input_wf, sub_pause_pub), private_wf, broken_published, and ops_echo
    let list_json: Value = client
        .post(format!("{gw_url}/workspaces/starter/mcp"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tools = list_json["result"]["tools"].as_array().unwrap();
    let tool_names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(tool_names.contains(&"eng_echo"), "{tool_names:?}");
    assert!(tool_names.contains(&"chat_echo"), "{tool_names:?}");
    assert!(!tool_names.contains(&"gated_approval"), "{tool_names:?}");
    assert!(!tool_names.contains(&"human_input_wf"), "{tool_names:?}");
    assert!(!tool_names.contains(&"sub_pause_pub"), "{tool_names:?}");
    assert!(!tool_names.contains(&"private_wf"), "{tool_names:?}");
    assert!(!tool_names.contains(&"broken_published"), "{tool_names:?}");
    assert!(!tool_names.contains(&"ops_echo"), "{tool_names:?}");

    let eng_tool = tools.iter().find(|t| t["name"] == "eng_echo").unwrap();
    assert_eq!(eng_tool["inputSchema"]["type"], json!("object"));
    assert_eq!(eng_tool["outputSchema"]["type"], json!("object"));

    // 3. Direct tools/call on pausing workflows is rejected
    for pausing_name in ["gated_approval", "human_input_wf", "sub_pause_pub"] {
        let reject_call: Value = client
            .post(format!("{gw_url}/mcp"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": pausing_name, "arguments": { "query": "x" } }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reject_call["error"]["code"], json!(-32602), "{reject_call}");
    }

    // 4. Synchronous tools/call on eng_echo succeeds and persists RunOrigin("mcp") + Actor("alice")
    let call_json: Value = client
        .post(format!("{gw_url}/mcp"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "eng_echo",
                "arguments": { "query": "hello mcp" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(call_json["result"]["isError"], json!(false), "{call_json}");
    assert_eq!(
        call_json["result"]["structuredContent"]["echo"],
        json!("hello mcp")
    );
    assert_eq!(
        call_json["result"]["structuredContent"]["actor"],
        json!("alice")
    );

    let runs = state
        .store
        .list_runs_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("eng_echo"),
            origin: Some("mcp"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].origin.kind, "mcp");
    assert_eq!(runs[0].actor.id, "alice");
    assert_eq!(runs[0].status, RunStatus::Completed);

    // 5. Marklet's own McpPool client interoperates with the gateway /mcp endpoint
    let pool = McpPool::new();
    let resolver = SecretResolver::new(state.marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let mut headers = BTreeMap::new();
    headers.insert(
        "Authorization".to_string(),
        "Bearer secret-alice-token-123".to_string(),
    );
    pool.reload_servers(
        vec![McpServerConfig {
            name: "remote_gw".to_string(),
            transport: McpTransport::StreamableHttp,
            command: None,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            url: Some(format!("{gw_url}/mcp")),
            headers,
            require_approval_tools: Vec::new(),
            tool_output_schemas: BTreeMap::new(),
            timeout_ms: 10_000,
            max_output_chars: 32_000,
            refresh_interval_secs: DEFAULT_MCP_REFRESH_INTERVAL_SECS,
            source_file: None,
        }],
        &state.marklet_home,
        &resolver,
        &redactor,
    )
    .await;
    let discovered = pool.all_discovered_tools().await;
    assert!(discovered.iter().any(|t| t.tool_name == "eng_echo"));
    let outcome = pool
        .call_tool(
            "remote_gw",
            "eng_echo",
            &json!({ "query": "via-mcp-pool" }),
            &resolver,
            &redactor,
        )
        .await;
    match outcome {
        marklet_core::registry::bash::ToolExecOutcome::Success(txt) => {
            assert!(txt.contains("via-mcp-pool"), "{txt}");
        }
        other => panic!("expected Success from McpPool call, got {other:?}"),
    }

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn gateway_a2a_agent_card_operator_approval_human_input_conversation_stream_and_scoping() {
    let (_dir, state, mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. AgentCard lists ALL caller-permitted Published Workflows (including operator-gated ones)
    let card_alice: Value = client
        .get(format!("{gw_url}/.well-known/agent.json"))
        .bearer_auth("secret-alice-token-123")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(card_alice["capabilities"]["streaming"], json!(true));
    assert_eq!(card_alice["url"], format!("{gw_url}/a2a"));
    let alice_skills: Vec<&str> = card_alice["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(alice_skills.contains(&"eng_echo"), "{alice_skills:?}");
    assert!(alice_skills.contains(&"gated_approval"), "{alice_skills:?}");
    assert!(alice_skills.contains(&"human_input_wf"), "{alice_skills:?}");
    assert!(alice_skills.contains(&"sub_pause_pub"), "{alice_skills:?}");
    assert!(alice_skills.contains(&"chat_echo"), "{alice_skills:?}");
    assert!(!alice_skills.contains(&"ops_echo"), "{alice_skills:?}");
    assert!(!alice_skills.contains(&"private_wf"), "{alice_skills:?}");

    let card_bob: Value = client
        .get(format!("{gw_url}/workspaces/starter/.well-known/agent.json"))
        .bearer_auth("secret-bob-token-456")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_skills: Vec<&str> = card_bob["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(bob_skills.contains(&"ops_echo"), "{bob_skills:?}");
    assert!(bob_skills.contains(&"gated_approval"), "{bob_skills:?}");
    assert!(!bob_skills.contains(&"eng_echo"), "{bob_skills:?}");

    // 2. Async operator-approval pause: working -> local approve -> completed with artifacts
    let send_gated: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "message/send",
            "params": {
                "skillId": "gated_approval",
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "approve-me" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let task_id = send_gated["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(send_gated["result"]["status"]["state"], json!("working"), "{send_gated}");
    assert_eq!(
        send_gated["result"]["status"]["message"]["parts"][0]["text"],
        json!("Waiting for local operator"),
        "{send_gated}"
    );
    // Ensure zero internal approval IDs leak
    let serialized_task = serde_json::to_string(&send_gated).unwrap();
    assert!(!serialized_task.contains("apr_"), "{serialized_task}");

    // 3. Caller-scoped tasks/get & tasks/cancel: Bob cannot inspect or cancel Alice's task
    let bob_get: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-bob-token-456")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tasks/get",
            "params": { "id": &task_id }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_get["error"]["code"], json!(-32003), "{bob_get}");

    let bob_cancel: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-bob-token-456")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tasks/cancel",
            "params": { "id": &task_id }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_cancel["error"]["code"], json!(-32003), "{bob_cancel}");

    // Local operator approves via 127.0.0.1 management API
    let approvals: Value = client
        .get(format!("{mgmt_url}/api/v1/approvals"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let apr = approvals["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["trace_id"] == task_id)
        .expect("pending approval for gated_approval");
    let apr_id = apr["approval_id"].as_str().unwrap();
    let decide_resp = client
        .post(format!("{mgmt_url}/api/v1/approvals/{apr_id}/decide"))
        .json(&json!({ "approved": true, "reason": "ok", "decided_by": "operator" }))
        .send()
        .await
        .unwrap();
    assert_eq!(decide_resp.status().as_u16(), 200);

    // Alice polls tasks/get until completed with artifacts
    let mut completed_task = Value::Null;
    for _ in 0..40 {
        let get_resp: Value = client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tasks/get",
                "params": { "id": &task_id }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if get_resp["result"]["status"]["state"] == "completed" {
            completed_task = get_resp["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(completed_task["status"]["state"], json!("completed"));
    assert_eq!(
        completed_task["artifacts"][0]["parts"][0]["data"]["approved_echo"],
        json!("approve-me")
    );
    assert_eq!(
        completed_task["artifacts"][0]["parts"][0]["data"]["actor"],
        json!("alice")
    );

    // 4. Local operator Human Input Step pause -> working -> local submit -> completed
    let send_input: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tasks/send",
            "params": {
                "skillId": "human_input_wf",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "topic": "deploy" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let input_task_id = send_input["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(send_input["result"]["status"]["state"], json!("working"));
    assert_eq!(
        send_input["result"]["status"]["message"]["parts"][0]["text"],
        json!("Waiting for local operator")
    );

    let inputs_val: Value = client
        .get(format!("{mgmt_url}/api/v1/human-inputs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let req_id = inputs_val["human_inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["trace_id"] == input_task_id)
        .unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_resp = client
        .post(format!("{mgmt_url}/api/v1/human-inputs/{req_id}/submit"))
        .json(&json!({ "values": { "note": "operator-approved-note" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(sub_resp.status().as_u16(), 200);

    let mut input_done = Value::Null;
    for _ in 0..40 {
        let g: Value = client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tasks/get",
                "params": { "id": &input_task_id }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if g["result"]["status"]["state"] == "completed" {
            input_done = g["result"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(
        input_done["artifacts"][0]["parts"][0]["data"]["note"],
        json!("operator-approved-note")
    );

    // 5. contextId multi-turn Conversation wiring
    let turn1: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "message/send",
            "params": {
                "skillId": "chat_echo",
                "configuration": { "blocking": true },
                "message": {
                    "role": "user",
                    "contextId": "ctx-multi-turn-1",
                    "parts": [{ "kind": "data", "data": { "query": "first question" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(turn1["result"]["status"]["state"], json!("completed"), "{turn1}");
    assert_eq!(turn1["result"]["contextId"], json!("ctx-multi-turn-1"));
    assert_eq!(turn1["result"]["sessionId"], json!("ctx-multi-turn-1"));
    assert_eq!(
        turn1["result"]["artifacts"][0]["parts"][0]["data"]["turn_count"],
        json!(0)
    );

    let turn2: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "message/send",
            "params": {
                "skillId": "chat_echo",
                "sessionId": "ctx-multi-turn-1",
                "configuration": { "blocking": true },
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "second question" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(turn2["result"]["status"]["state"], json!("completed"), "{turn2}");
    assert_eq!(turn2["result"]["contextId"], json!("ctx-multi-turn-1"));
    assert_eq!(
        turn2["result"]["artifacts"][0]["parts"][0]["data"]["turn_count"],
        json!(1)
    );
    assert_eq!(
        turn2["result"]["artifacts"][0]["parts"][0]["data"]["prev_turns"],
        json!(["first question"])
    );

    // 6. SSE Streaming (`message/stream`) through operator pause -> approval -> artifact + final
    let sse_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "message/stream",
            "params": {
                "skillId": "gated_approval",
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": { "query": "streamed-approval" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    assert!(sse_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/event-stream"));

    let mut byte_stream = sse_resp.bytes_stream();
    let mut sse_buf = String::new();
    let mut saw_wait_msg = false;
    let mut saw_artifact = false;
    let mut saw_final_completed = false;
    let mut approved_stream_task = false;
    let mut stream_task_id: Option<String> = None;

    let stream_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < stream_deadline {
        let next_chunk = tokio::time::timeout(Duration::from_secs(5), byte_stream.next())
            .await
            .expect("SSE chunk timeout");
        let Some(Ok(bytes)) = next_chunk else {
            break;
        };
        sse_buf.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = sse_buf.find("\n\n") {
            let block = sse_buf[..pos].to_string();
            sse_buf.drain(..pos + 2);
            for line in block.lines() {
                if let Some(raw_data) = line.strip_prefix("data:") {
                    let trimmed = raw_data.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let evt: Value = serde_json::from_str(trimmed).unwrap();
                    let res = &evt["result"];
                    if let Some(tid) = res["taskId"].as_str() {
                        stream_task_id = Some(tid.to_string());
                    }
                    if res["kind"] == "status-update" {
                        if res["status"]["state"] == "working"
                            && res["status"]["message"]["parts"][0]["text"]
                                == "Waiting for local operator"
                        {
                            saw_wait_msg = true;
                            if !approved_stream_task {
                                approved_stream_task = true;
                                let tid = stream_task_id.clone().unwrap();
                                let mgmt_c = mgmt_url.clone();
                                let cli_c = client.clone();
                                tokio::spawn(async move {
                                    for _ in 0..20 {
                                        let aprs: Value = cli_c
                                            .get(format!("{mgmt_c}/api/v1/approvals"))
                                            .send()
                                            .await
                                            .unwrap()
                                            .json()
                                            .await
                                            .unwrap();
                                        if let Some(found) = aprs["approvals"]
                                            .as_array()
                                            .unwrap()
                                            .iter()
                                            .find(|a| a["trace_id"] == tid)
                                        {
                                            let aid = found["approval_id"].as_str().unwrap();
                                            let _ = cli_c
                                                .post(format!("{mgmt_c}/api/v1/approvals/{aid}/decide"))
                                                .json(&json!({ "approved": true, "decided_by": "op" }))
                                                .send()
                                                .await;
                                            break;
                                        }
                                        tokio::time::sleep(Duration::from_millis(25)).await;
                                    }
                                });
                            }
                        }
                        if res["final"] == true && res["status"]["state"] == "completed" {
                            saw_final_completed = true;
                        }
                    } else if res["kind"] == "artifact-update" {
                        assert_eq!(
                            res["artifact"]["parts"][0]["data"]["approved_echo"],
                            json!("streamed-approval")
                        );
                        saw_artifact = true;
                    }
                }
            }
        }
        if saw_final_completed {
            break;
        }
    }
    assert!(saw_wait_msg, "expected Waiting for local operator status-update");
    assert!(saw_artifact, "expected artifact-update in SSE stream");
    assert!(saw_final_completed, "expected final completed status-update");

    // 7. Caller-owned tasks/cancel (Alice cancels her own waiting task -> canceled; second cancel -> -32002)
    let send_to_cancel: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tasks/send",
            "params": {
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "cancel-me" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cancel_tid = send_to_cancel["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(send_to_cancel["result"]["status"]["state"], json!("working"));

    let alice_cancel: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "tasks/cancel",
            "params": { "id": &cancel_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_cancel["result"]["status"]["state"], json!("canceled"));

    let second_cancel: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tasks/cancel",
            "params": { "id": &cancel_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second_cancel["error"]["code"], json!(-32002), "{second_cancel}");

    // Local private run cannot be inspected via A2A tasks/get
    let local_run_resp: Value = client
        .post(format!("{mgmt_url}/api/v1/runs"))
        .json(&json!({
            "workspace_id": "starter",
            "workflow_name": "eng_echo",
            "input": { "query": "local-only" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let local_tid = local_run_resp["run"]["trace_id"].as_str().unwrap();
    let cross_get: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 43,
            "method": "tasks/get",
            "params": { "id": local_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cross_get["error"]["code"], json!(-32001), "{cross_get}");

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn gateway_a2a_rejection_failure_text_input_queued_and_multiworkspace_scoping() {
    let (dir, state, mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Rejection -> A2A state "rejected"
    let send_rej: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "message/send",
            "params": {
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "reject-me" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let rej_tid = send_rej["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(send_rej["result"]["status"]["state"], json!("working"));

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
        .find(|a| a["trace_id"] == rej_tid)
        .unwrap()["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    client
        .post(format!("{mgmt_url}/api/v1/approvals/{aid}/decide"))
        .json(&json!({ "approved": false, "reason": "denied by operator", "decided_by": "op" }))
        .send()
        .await
        .unwrap();

    let mut rej_state = String::new();
    for _ in 0..40 {
        let g: Value = client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth("secret-alice-token-123")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tasks/get",
                "params": { "taskId": &rej_tid }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let st = g["result"]["status"]["state"].as_str().unwrap().to_string();
        if st == "rejected" {
            rej_state = st;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(rej_state, "rejected");

    // 2. TextPart input mapping + contextId ignored safely on non-conversational workflow
    let text_send: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "message/send",
            "params": {
                "skillId": "eng_echo",
                "configuration": { "blocking": true },
                "message": {
                    "role": "user",
                    "contextId": "non-conv-ctx-1",
                    "parts": [{ "kind": "text", "text": "plain text query" }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(text_send["result"]["status"]["state"], json!("completed"), "{text_send}");
    assert_eq!(
        text_send["result"]["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("plain text query")
    );

    // 3. Queued (`submitted`) when a second A2A task shares a busy conversation contextId
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("workflows/conv_gated.md"),
        r#"---
name: conv_gated
description: Conversational gated workflow
published: true
allowed_actors:
  - alice
conversation:
  max_turns: 5
  ttl: 1h
input_schema:
  type: object
  properties:
    query: { type: string }
output_schema:
  type: object
  properties:
    approved_echo: { type: string }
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

    let first_conv: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "message/send",
            "params": {
                "skillId": "conv_gated",
                "message": {
                    "role": "user",
                    "contextId": "busy-conv-key",
                    "parts": [{ "kind": "data", "data": { "query": "t1" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first_tid = first_conv["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(first_conv["result"]["status"]["state"], json!("working"));

    let second_conv: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "message/send",
            "params": {
                "skillId": "conv_gated",
                "configuration": { "blocking": false },
                "message": {
                    "role": "user",
                    "contextId": "busy-conv-key",
                    "parts": [{ "kind": "data", "data": { "query": "t2" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let second_tid = second_conv["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        second_conv["result"]["status"]["state"],
        json!("submitted"),
        "queued conversation turn must map to A2A `submitted`: {second_conv}"
    );
    let _ = state.cancel_run(&second_tid).await;
    let _ = state.cancel_run(&first_tid).await;

    // 4. Multi-workspace isolation: create second workspace `ws2` and test /workspaces/{id}/...
    let ws2_dir = dir.path().join("ws2");
    std::fs::create_dir_all(ws2_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws2_dir.join("workflows")).unwrap();
    std::fs::write(
        ws2_dir.join("config/tools.yaml"),
        r#"tools:
  - name: ws2_tool
    type: ts
    runtime: sandbox
    description: WS2 tool
    require_approval: false
    code: |
      export default async function(input) { return { ws: "ws2", q: input.q ?? "" }; }
"#,
    )
    .unwrap();
    std::fs::write(
        ws2_dir.join("workflows/ws2_pub.md"),
        r#"---
name: ws2_pub
description: Workspace 2 published workflow
published: true
allowed_actors:
  - alice
input_schema:
  type: object
  properties:
    q: { type: string }
output_schema:
  type: object
  properties:
    ws: { type: string }
steps:
  - id: run
    type: tool
    tool: ws2_tool
    args:
      q: "{{input.q}}"
---
"#,
    )
    .unwrap();
    let ws2_rec = state
        .create_workspace(
            Some("ws2".to_string()),
            Some(&ws2_dir.to_string_lossy()),
            false,
            false,
        )
        .await
        .unwrap();

    let ws2_list: Value = client
        .post(format!("{gw_url}/workspaces/{}/mcp", ws2_rec.id))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws2_tools: Vec<&str> = ws2_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(ws2_tools, vec!["ws2_pub"]);

    let ws2_a2a: Value = client
        .post(format!("{gw_url}/workspaces/{}/a2a", ws2_rec.id))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "message/send",
            "params": {
                "skillId": "ws2_pub",
                "configuration": { "blocking": true },
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "q": "ok" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws2_a2a["result"]["status"]["state"], json!("completed"));
    let ws2_tid = ws2_a2a["result"]["id"].as_str().unwrap();

    // Task created in ws2 cannot be fetched from /workspaces/starter/a2a
    let cross_ws_get: Value = client
        .post(format!("{gw_url}/workspaces/starter/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tasks/get",
            "params": { "id": ws2_tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cross_ws_get["error"]["code"], json!(-32001), "{cross_ws_get}");

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn gateway_eddsa_jwt_auth_body_sha256_and_static_bearer_fallback() {
    use marklet_core::config::identity::{
        load_or_init_identity, sign_eddsa_jwt, sign_eddsa_jwt_with_iss, PkiAgentEntry,
        PkiKeyStatus,
    };

    let (dir, state, mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Management identity API (`GET /api/v1/identity`, `POST /api/v1/identity/init`)
    let id_resp: Value = client
        .get(format!("{mgmt_url}/api/v1/identity"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let local_agent_id = id_resp["agent_id"].as_str().unwrap().to_string();
    let initial_pubkey = id_resp["public_key"].as_str().unwrap().to_string();
    assert!(!local_agent_id.is_empty());
    assert!(!initial_pubkey.is_empty());

    // Init without force fails with 409 Conflict once initialized
    let conflict_resp = client
        .post(format!("{mgmt_url}/api/v1/identity/init"))
        .json(&json!({ "agent_id": "new-node-id", "force": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status().as_u16(), 409);

    // Rotate with force=true updates public key and agent_id
    let rotated_resp = client
        .post(format!("{mgmt_url}/api/v1/identity/init"))
        .json(&json!({ "agent_id": "gateway-node-m1", "force": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(rotated_resp.status().as_u16(), 200);
    let rotated: Value = rotated_resp.json().await.unwrap();
    assert_eq!(rotated["agent_id"], json!("gateway-node-m1"));
    assert_ne!(rotated["public_key"], json!(initial_pubkey));
    let local_agent_id = "gateway-node-m1".to_string();

    // 2. Provision a peer Ed25519 identity (`peer-alice`) and enroll in PKI directory + actors.yaml
    let peer_home = dir.path().join("peer_alice_home");
    let peer_id = load_or_init_identity(&peer_home, Some("peer-alice")).unwrap();
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    std::fs::write(
        std::path::PathBuf::from(&ws.path).join("config/actors.yaml"),
        r#"groups:
  engineering:
    - alice
    - system:peer-alice
  ops:
    - user:bob
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    state
        .identity
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: peer_id.agent_id().to_string(),
            public_key: peer_id.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: Some("Peer Alice".to_string()),
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: Some(chrono::Utc::now().timestamp_millis()),
            revoked_at: None,
        })
        .await
        .unwrap();

    let now = chrono::Utc::now().timestamp();
    let valid_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "SendMessage",
        "params": {
            "skillId": "eng_echo",
            "configuration": { "blocking": true },
            "message": {
                "role": "user",
                "parts": [{ "kind": "data", "data": { "query": "jwt-hello" } }]
            }
        }
    }))
    .unwrap();
    let valid_jwt =
        sign_eddsa_jwt(&peer_id, &local_agent_id, &valid_body, now, 30, Some("jti-ok-1"))
            .unwrap();

    let ok_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth(&valid_jwt)
        .header("content-type", "application/json")
        .body(valid_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status().as_u16(), 200);
    let ok_json: Value = ok_resp.json().await.unwrap();
    assert_eq!(ok_json["result"]["status"]["state"], json!("completed"));
    assert_eq!(
        ok_json["result"]["metadata"]["actor"],
        json!("system:peer-alice")
    );
    assert_eq!(
        ok_json["result"]["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("jwt-hello")
    );
    assert_eq!(
        ok_json["result"]["artifacts"][0]["parts"][0]["data"]["actor"],
        json!("peer-alice")
    );

    // Duplicate jti replay -> 401
    let replay_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth(&valid_jwt)
        .header("content-type", "application/json")
        .body(valid_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(replay_resp.status().as_u16(), 401);

    // Tampered body (body_sha256 mismatch) -> 401
    let tampered_jwt =
        sign_eddsa_jwt(&peer_id, &local_agent_id, b"{}", now, 30, Some("jti-tamper")).unwrap();
    let tampered_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth(&tampered_jwt)
        .header("content-type", "application/json")
        .body(valid_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(tampered_resp.status().as_u16(), 401);

    // Wrong aud -> 401
    let wrong_aud_jwt =
        sign_eddsa_jwt(&peer_id, "wrong-target-node", &valid_body, now, 30, None).unwrap();
    assert_eq!(
        client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth(&wrong_aud_jwt)
            .header("content-type", "application/json")
            .body(valid_body.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // Expired exp -> 401
    let expired_jwt =
        sign_eddsa_jwt(&peer_id, &local_agent_id, &valid_body, now - 50, 30, None).unwrap();
    assert_eq!(
        client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth(&expired_jwt)
            .header("content-type", "application/json")
            .body(valid_body.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // Forbidden `local` / `user:local` iss (even if somehow signed with valid key) -> 401
    let _ = sign_eddsa_jwt_with_iss; // validation rejects `local` at sign time; verify raw crafted JWT too
    {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine as _;
        let hdr = URL_SAFE_NO_PAD.encode(r#"{"alg":"EdDSA","typ":"JWT"}"#);
        let pay = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "iss": "local",
                "aud": local_agent_id,
                "iat": now,
                "exp": now + 30,
                "jti": "local-attempt",
                "body_sha256": marklet_core::config::identity::sha256_hex(&valid_body)
            }))
            .unwrap(),
        );
        let sig = URL_SAFE_NO_PAD.encode(peer_id.sign_bytes(format!("{hdr}.{pay}").as_bytes()));
        let forged_local = format!("{hdr}.{pay}.{sig}");
        assert_eq!(
            client
                .post(format!("{gw_url}/a2a"))
                .bearer_auth(&forged_local)
                .header("content-type", "application/json")
                .body(valid_body.clone())
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            401
        );
    }

    // Revoking peer key in PKI immediately rejects new JWTs with 401
    state
        .identity
        .revoke_pki_entry("peer-alice", Some(now * 1000))
        .await
        .unwrap();
    let after_revoke_jwt =
        sign_eddsa_jwt(&peer_id, &local_agent_id, &valid_body, now, 30, Some("jti-after-rev"))
            .unwrap();
    assert_eq!(
        client
            .post(format!("{gw_url}/a2a"))
            .bearer_auth(&after_revoke_jwt)
            .header("content-type", "application/json")
            .body(valid_body.clone())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // Static Bearer fallback continues working concurrently -> 200
    let static_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .header("content-type", "application/json")
        .body(valid_body)
        .send()
        .await
        .unwrap();
    assert_eq!(static_resp.status().as_u16(), 200);
    let static_json: Value = static_resp.json().await.unwrap();
    assert_eq!(static_json["result"]["status"]["state"], json!("completed"));
    assert_eq!(
        static_json["result"]["metadata"]["actor"],
        json!("user:alice")
    );

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn gateway_a2a_v1_agent_card_challenge_probe_pascalcase_and_deterministic_task_id() {
    use marklet_core::config::identity::{
        load_or_init_identity, sign_eddsa_jwt, verify_probe_challenge, PkiAgentEntry, PkiKeyStatus,
    };

    let (dir, state, mgmt_url, gw_url, mgmt_handle, gw_handle) = setup_gateway_test_env().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let id_resp: Value = client
        .get(format!("{mgmt_url}/api/v1/identity"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let local_agent_id = id_resp["agent_id"].as_str().unwrap().to_string();
    let local_pubkey = id_resp["public_key"].as_str().unwrap().to_string();

    let peer_id =
        load_or_init_identity(&dir.path().join("peer_probe"), Some("peer-probe")).unwrap();
    state
        .identity
        .upsert_pki_entry(PkiAgentEntry {
            agent_id: peer_id.agent_id().to_string(),
            public_key: peer_id.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: None,
            revoked_at: None,
        })
        .await
        .unwrap();
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    std::fs::write(
        std::path::PathBuf::from(&ws.path).join("config/actors.yaml"),
        r#"groups:
  engineering:
    - alice
    - system:peer-probe
  ops:
    - user:bob
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. Both `/.well-known/agent-card.json` and `/.well-known/agent.json` serve A2A v1.0 card + signed `?challenge=`
    let now = chrono::Utc::now().timestamp();
    for path in [
        "/.well-known/agent-card.json?challenge=nonce-alpha-42",
        "/workspaces/starter/.well-known/agent-card.json?challenge=nonce-beta-99",
        "/.well-known/agent.json?challenge=nonce-legacy-7",
    ] {
        let jwt = sign_eddsa_jwt(&peer_id, &local_agent_id, b"", now, 30, None).unwrap();
        let resp = client
            .get(format!("{gw_url}{path}"))
            .bearer_auth(&jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "path={path}");

        let hdr_agent = resp
            .headers()
            .get("x-marklet-agent-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let hdr_sig = resp
            .headers()
            .get("x-marklet-probe-signature")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(hdr_agent, local_agent_id);
        let nonce = path.split("challenge=").nth(1).unwrap();
        verify_probe_challenge(&local_pubkey, &hdr_agent, nonce, &hdr_sig)
            .expect("valid X-Marklet-Probe-Signature");

        let card: Value = resp.json().await.unwrap();
        assert_eq!(
            card["defaultInputModes"],
            json!(["application/json", "text/plain"])
        );
        assert_eq!(
            card["defaultOutputModes"],
            json!(["application/json", "text/plain"])
        );
        assert_eq!(card["securitySchemes"]["agentJwt"]["bearerFormat"], json!("JWT"));
        assert_eq!(card["securitySchemes"]["staticBearer"]["type"], json!("http"));
        assert_eq!(
            card["security"],
            json!([{ "agentJwt": [] }, { "staticBearer": [] }])
        );
    }

    // Invalid empty challenge -> 400 Bad Request
    let bad_chal_jwt = sign_eddsa_jwt(&peer_id, &local_agent_id, b"", now, 30, None).unwrap();
    let bad_chal = client
        .get(format!("{gw_url}/.well-known/agent-card.json?challenge="))
        .bearer_auth(&bad_chal_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_chal.status().as_u16(), 400);

    // 2. Deterministic caller-supplied task_id (`params.id`) idempotency & cross-caller isolation
    let det_id = "tsk_det_m1_approval_01";
    let send_det: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "SendMessage",
            "params": {
                "id": det_id,
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "det-1" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(send_det["result"]["id"], json!(det_id));
    assert_eq!(send_det["result"]["status"]["state"], json!("working"));

    // Retry from same caller returns existing task idempotently without creating duplicate run
    let retry_det: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "SendMessage",
            "params": {
                "id": det_id,
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "det-1" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(retry_det["result"]["id"], json!(det_id));
    assert_eq!(retry_det["result"]["status"]["state"], json!("working"));

    // Different caller reusing Alice's deterministic task_id -> Forbidden (-32003)
    let hijack_det: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-bob-token-456")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "SendMessage",
            "params": {
                "id": det_id,
                "skillId": "gated_approval",
                "message": { "role": "user", "parts": [{ "kind": "data", "data": { "query": "hijack" } }] }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hijack_det["error"]["code"], json!(-32003), "{hijack_det}");

    // PascalCase `GetTask` and `CancelTask`
    let get_det: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "GetTask",
            "params": { "id": det_id }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(get_det["result"]["id"], json!(det_id));
    assert_eq!(get_det["result"]["status"]["state"], json!("working"));

    let cancel_det: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "CancelTask",
            "params": { "id": det_id }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_det["result"]["id"], json!(det_id));
    assert_eq!(cancel_det["result"]["status"]["state"], json!("canceled"));

    // 3. `params.message.taskId` + `SendStreamingMessage` + idempotent terminal replay
    let stream_tid = "tsk_det_m1_stream_01";
    let sse_resp = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "SendStreamingMessage",
            "params": {
                "skillId": "eng_echo",
                "message": {
                    "role": "user",
                    "taskId": stream_tid,
                    "parts": [{ "kind": "data", "data": { "query": "pascal-stream" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    let sse_text = sse_resp.text().await.unwrap();
    assert!(sse_text.contains(stream_tid), "{sse_text}");
    assert!(sse_text.contains("pascal-stream"), "{sse_text}");
    assert!(sse_text.contains("\"final\":true"), "{sse_text}");

    // Retry SendMessage on already-completed deterministic `params.message.taskId` returns completed task idempotently
    let replay_done: Value = client
        .post(format!("{gw_url}/a2a"))
        .bearer_auth("secret-alice-token-123")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "SendMessage",
            "params": {
                "skillId": "eng_echo",
                "message": {
                    "role": "user",
                    "taskId": stream_tid,
                    "parts": [{ "kind": "data", "data": { "query": "pascal-stream" } }]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay_done["result"]["id"], json!(stream_tid));
    assert_eq!(replay_done["result"]["status"]["state"], json!("completed"));
    assert_eq!(
        replay_done["result"]["artifacts"][0]["parts"][0]["data"]["echo"],
        json!("pascal-stream")
    );

    gw_handle.abort();
    mgmt_handle.abort();
    state.shutdown().await;
}

