use std::sync::Arc;

use marklet_core::engine::events::{RunEvent, RunStatus};
use serde_json::{json, Value};
use tempfile::TempDir;

use marklet_daemon::{DaemonConfig, DaemonState};

#[tokio::test]
async fn daemon_in_process_workflow_run_and_approval_flow() {
    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let (status, health_raw) = state
        .in_process_request("GET", "/api/v1/health", None)
        .await
        .unwrap();
    assert_eq!(status, 200);
    let health: Value = serde_json::from_str(&health_raw).unwrap();
    assert_eq!(health["status"], "ok");

    let (status, wf_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(status, 200);
    let wfs: Value = serde_json::from_str(&wf_raw).unwrap();
    assert!(wfs["workflows"].as_array().unwrap().len() >= 2);

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let approver = tokio::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                let body = json!({
                    "approved": true,
                    "reason": "Approved in daemon test",
                    "decided_by": "daemon-tester"
                })
                .to_string();
                let (st, _) = state_c
                    .in_process_request(
                        "POST",
                        &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                        Some(body),
                    )
                    .await
                    .unwrap();
                assert_eq!(st, 200);
                break;
            }
        }
    });

    let run_req = json!({
        "workspace_id": "starter",
        "workflow_name": "after_sale_qa",
        "session_id": "sess_daemon_1",
        "source": "http",
        "input": {
            "order_id": "ORD-2026001",
            "question": "我想申请退款"
        }
    })
    .to_string();

    let (st, run_raw) = state
        .in_process_request("POST", "/api/v1/runs", Some(run_req))
        .await
        .unwrap();
    assert_eq!(st, 202);
    let run_val: Value = serde_json::from_str(&run_raw).unwrap();
    let trace_id = run_val["run"]["trace_id"].as_str().unwrap().to_string();

    approver.await.unwrap();

    // Poll until completed
    let mut final_status = RunStatus::Running;
    for _ in 0..40 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        if det["detail"]["run"]["status"] == "completed" {
            final_status = RunStatus::Completed;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(final_status, RunStatus::Completed);

    let (st, sess_raw) = state
        .in_process_request("GET", "/api/v1/sessions", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sess: Value = serde_json::from_str(&sess_raw).unwrap();
    assert!(sess["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["session_id"] == "sess_daemon_1"));

    let _ = Arc::strong_count(&state);
}

#[tokio::test]
async fn daemon_tools_and_mcp_crud_roundtrip() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. Reject invalid tool name
    let bad_req = json!({
        "tool": {
            "name": "Bad Name!",
            "type": "bash",
            "description": "invalid",
            "command": "echo",
            "args": ["hi"]
        }
    })
    .to_string();
    let (st, _) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/tools/item", Some(bad_req))
        .await
        .unwrap();
    assert_eq!(st, 400);

    // 2. Create bash tool with quoted args and Chinese display_name
    let create_req = json!({
        "tool": {
            "name": "fetch_logs",
            "display_name": "服务日志查询",
            "type": "bash",
            "description": "Fetch recent service logs",
            "command": "fetch-logs",
            "args": ["Support Team", "--all", "--json", "--limit", "5"],
            "timeout_ms": 30000,
            "max_output_chars": 16000,
            "require_approval": false,
            "parameters": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/tools/item", Some(create_req))
        .await
        .unwrap();
    assert_eq!(st, 200, "create tool failed: {raw}");
    let created: Value = serde_json::from_str(&raw).unwrap();
    assert!(created["tool_configs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "fetch_logs"
            && t["display_name"] == "服务日志查询"
            && t["args"][0] == "Support Team"
            && t["timeout_ms"] == 30000));
    assert!(created["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "fetch_logs" && t["display_name"] == "服务日志查询"));
    assert!(created["raw_yaml"]
        .as_str()
        .unwrap()
        .contains("fetch_logs"));

    // 3. Edit existing tool
    let edit_req = json!({
        "original_name": "fetch_logs",
        "tool": {
            "name": "fetch_logs",
            "type": "bash",
            "description": "Fetch latest filtered logs",
            "command": "fetch-logs",
            "args": ["Support Team", "--all", "--json", "--limit", "5"],
            "timeout_ms": 45000,
            "max_output_chars": 16000,
            "require_approval": true,
            "parameters": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/tools/item", Some(edit_req))
        .await
        .unwrap();
    assert_eq!(st, 200);
    let edited: Value = serde_json::from_str(&raw).unwrap();
    let found = edited["tool_configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "fetch_logs")
        .unwrap();
    assert_eq!(found["timeout_ms"], 45000);
    assert_eq!(found["require_approval"], true);

    // 4. Delete tool
    let (st, raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/tools/item/fetch_logs",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200);
    let deleted: Value = serde_json::from_str(&raw).unwrap();
    assert!(!deleted["tool_configs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "fetch_logs"));

    // 5. Upsert & delete MCP server
    let mcp_req = json!({
        "server": {
            "name": "dummy_http",
            "transport": "streamable_http",
            "url": "http://127.0.0.1:9999/mcp",
            "timeout_ms": 5000
        }
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/mcp", Some(mcp_req))
        .await
        .unwrap();
    assert_eq!(st, 200);
    let mcp_created: Value = serde_json::from_str(&raw).unwrap();
    assert!(mcp_created["mcp_server_configs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "dummy_http"));

    let (st, raw) = state
        .in_process_request("DELETE", "/api/v1/workspaces/starter/mcp/dummy_http", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let mcp_deleted: Value = serde_json::from_str(&raw).unwrap();
    assert!(!mcp_deleted["mcp_server_configs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "dummy_http"));
}

#[tokio::test]
async fn daemon_scheduled_workflow_summary_and_validation() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let wf_ok = json!({
        "name": "scheduled_poll_wf",
        "content": "---\nname: scheduled_poll_wf\ndescription: scheduled wf\nmodel: mock-smart\nschedule: \"every 5m\"\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\nhello\n"
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(wf_ok))
        .await
        .unwrap();
    assert_eq!(st, 200, "create scheduled workflow failed: {raw}");

    let (st, list_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let list_val: Value = serde_json::from_str(&list_raw).unwrap();
    let summary = list_val["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "scheduled_poll_wf")
        .unwrap();
    assert_eq!(summary["schedule"]["expression"], "every 5m");
    assert_eq!(summary["schedule"]["enabled"], true);
    assert_eq!(summary["error_count"], 0);

    let wf_bad = json!({
        "name": "bad_sched_wf",
        "content": "---\nname: bad_sched_wf\nmodel: mock-smart\nschedule: \"not-a-cron\"\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\nhello\n"
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(wf_bad))
        .await
        .unwrap();
    assert_eq!(st, 200, "save invalid workflow failed: {raw}");
    let det: Value = serde_json::from_str(&raw).unwrap();
    assert!(det["workflow"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "INVALID_SCHEDULE"));
}

#[tokio::test]
async fn daemon_models_crud_and_workflow_delete_roundtrip() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 0. Health reports uptime_ms in in-process mode
    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    let (st, health_raw) = state
        .in_process_request("GET", "/api/v1/health", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let health: Value = serde_json::from_str(&health_raw).unwrap();
    assert!(health["uptime_ms"].as_u64().unwrap_or(0) >= 10);

    // 1. Reject invalid model name and invalid temperature
    let bad_name_req = json!({
        "model": {
            "name": "bad model/name",
            "provider": "openai_compatible",
            "base_url": "https://api.example.com/v1",
            "model_id": "test-1",
            "structured_output": "auto"
        }
    })
    .to_string();
    let (st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(bad_name_req),
        )
        .await
        .unwrap();
    assert_eq!(st, 400);

    let bad_temp_req = json!({
        "model": {
            "name": "bad-temp",
            "provider": "openai_compatible",
            "base_url": "https://api.example.com/v1",
            "model_id": "test-1",
            "structured_output": "auto",
            "temperature": 3.5
        }
    })
    .to_string();
    let (st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(bad_temp_req),
        )
        .await
        .unwrap();
    assert_eq!(st, 400);

    // 2. Create a new model with temperature & headers
    let create_req = json!({
        "model": {
            "name": "openrouter-mini",
            "provider": "openai_compatible",
            "base_url": "https://openrouter.ai/api/v1",
            "api_key": "${OPENROUTER_API_KEY}",
            "model_id": "openai/gpt-4o-mini",
            "structured_output": "json_schema",
            "temperature": 0.2,
            "headers": {
                "HTTP-Referer": "https://marklet.local"
            }
        }
    })
    .to_string();
    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(create_req.clone()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "create model failed: {raw}");
    let created: Value = serde_json::from_str(&raw).unwrap();
    let found = created["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "openrouter-mini")
        .expect("created model should be returned");
    assert_eq!(found["model_id"], "openai/gpt-4o-mini");
    assert_eq!(found["structured_output"], "json_schema");
    assert_eq!(found["headers"]["HTTP-Referer"], "https://marklet.local");
    assert!(created["raw_yaml"]
        .as_str()
        .unwrap()
        .contains("openrouter-mini"));

    // Duplicate create should fail
    let (st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(create_req),
        )
        .await
        .unwrap();
    assert_eq!(st, 400);

    // 3. Rename & update the model
    let rename_req = json!({
        "original_name": "openrouter-mini",
        "model": {
            "name": "openrouter-fast",
            "provider": "openai_compatible",
            "base_url": "https://openrouter.ai/api/v1",
            "api_key": "${OPENROUTER_API_KEY}",
            "model_id": "openai/gpt-4.1-mini",
            "structured_output": "auto",
            "temperature": 0.5
        }
    })
    .to_string();
    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(rename_req),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "rename model failed: {raw}");
    let renamed: Value = serde_json::from_str(&raw).unwrap();
    assert!(!renamed["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "openrouter-mini"));
    assert!(renamed["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "openrouter-fast" && m["model_id"] == "openai/gpt-4.1-mini"));

    // 4. Protect built-in `mock-smart` from deletion and renaming
    let (st, raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/models/item/mock-smart",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 400, "mock-smart delete should be rejected: {raw}");

    let rename_mock = json!({
        "original_name": "mock-smart",
        "model": {
            "name": "mock-renamed",
            "provider": "mock",
            "model_id": "mock-smart",
            "structured_output": "json_schema"
        }
    })
    .to_string();
    let (st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/item",
            Some(rename_mock),
        )
        .await
        .unwrap();
    assert_eq!(st, 400);

    // 5. Delete the renamed model
    let (st, raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/models/item/openrouter-fast",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "delete model failed: {raw}");
    let deleted: Value = serde_json::from_str(&raw).unwrap();
    assert!(!deleted["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "openrouter-fast"));

    // 6. Create and delete a workflow
    let wf_create = json!({
        "name": "temp_delete_me",
        "content": "---\nname: temp_delete_me\nmodel: mock-smart\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\nhi\n"
    })
    .to_string();
    let (st, _) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(wf_create))
        .await
        .unwrap();
    assert_eq!(st, 200);

    let (st, del_raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/workflows/temp_delete_me",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "delete workflow failed: {del_raw}");
    let del_val: Value = serde_json::from_str(&del_raw).unwrap();
    assert_eq!(del_val["deleted"], "temp_delete_me");

    let (st, _) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/temp_delete_me",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 404);

    // Deleting a non-existent workflow returns 400
    let (st, _) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/workflows/temp_delete_me",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 400);
}

#[tokio::test]
async fn daemon_stats_schedules_and_cancel_active_run() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 15_000,
    })
    .await
    .expect("daemon init");

    // 1. Add a scheduled workflow and verify /api/v1/schedules
    let sched_wf = json!({
        "name": "nightly_health_watch",
        "content": "---\nname: nightly_health_watch\ndescription: periodic check\nmodel: mock-smart\nschedule: \"every 5m\"\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\ncheck system health\n"
    })
    .to_string();
    let (st, _) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(sched_wf))
        .await
        .unwrap();
    assert_eq!(st, 200);

    let (st, sched_raw) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_val: Value = serde_json::from_str(&sched_raw).unwrap();
    let sched_item = sched_val["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "nightly_health_watch")
        .expect("scheduled workflow should appear");
    assert_eq!(sched_item["enabled"], true);
    assert!(sched_item["next_run_at"].as_str().is_some());

    // 2. Start a run that pauses on approval, verify active_runs in /api/v1/stats, then cancel it
    let start_req = json!({
        "workspace_id": "starter",
        "workflow_name": "after_sale_qa",
        "input": {
            "order_id": "ORD-2026001",
            "question": "键盘有按键异响，想申请全额退款"
        },
        "source": "studio"
    })
    .to_string();
    let (st, start_raw) = state
        .in_process_request("POST", "/api/v1/runs", Some(start_req))
        .await
        .unwrap();
    assert_eq!(st, 202, "start_run failed: {start_raw}");
    let started: Value = serde_json::from_str(&start_raw).unwrap();
    let trace_id = started["run"]["trace_id"].as_str().unwrap().to_string();

    // Poll until approval is pending
    let mut reached_waiting = false;
    for _ in 0..80 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (_, stats_raw) = state
            .in_process_request("GET", "/api/v1/stats?range=today&workspace_id=starter", None)
            .await
            .unwrap();
        let stats_val: Value = serde_json::from_str(&stats_raw).unwrap();
        let active = stats_val["stats"]["active_runs"].as_array().unwrap();
        if active.iter().any(|r| r["trace_id"] == trace_id && r["status"] == "waiting_approval") {
            reached_waiting = true;
            break;
        }
    }
    assert!(reached_waiting, "run should reach waiting_approval inside /api/v1/stats");

    // 3. Cancel via POST /api/v1/runs/{trace_id}/cancel
    let (st, cancel_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/runs/{trace_id}/cancel"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "cancel failed: {cancel_raw}");
    let cancelled_val: Value = serde_json::from_str(&cancel_raw).unwrap();
    assert_eq!(cancelled_val["run"]["status"], "cancelled");

    // Approvals should no longer be pending, and stats should record the cancelled run & tokens
    let (st, apr_raw) = state
        .in_process_request("GET", "/api/v1/approvals", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let aprs: Value = serde_json::from_str(&apr_raw).unwrap();
    assert_eq!(aprs["approvals"].as_array().unwrap().len(), 0);

    let (st, stats_raw) = state
        .in_process_request("GET", "/api/v1/stats?range=all", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let final_stats: Value = serde_json::from_str(&stats_raw).unwrap();
    assert_eq!(final_stats["stats"]["total_runs"], 1);
    assert_eq!(final_stats["stats"]["cancelled_runs"], 1);
    assert_eq!(final_stats["stats"]["active_runs"].as_array().unwrap().len(), 0);
    assert!(final_stats["stats"]["tokens"]["total_tokens"].as_u64().unwrap_or(0) > 0);
}

#[tokio::test]
async fn phase3_scheduled_job_auto_migration_execution_and_routes_removed() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 15_000,
    })
    .await
    .expect("daemon init");

    let starter_ws = state
        .store
        .get_workspace("starter")
        .await
        .unwrap()
        .expect("starter workspace");
    let ws_path = std::path::PathBuf::from(&starter_ws.path);
    std::fs::write(ws_path.join(".env"), "DEMO_SECRET=topsecret123\n").unwrap();
    let legacy_schedules = r#"jobs:
  - id: bash_hello
    name: Bash Hello
    description: Checks inline bash + env secret redaction
    schedule: every 5m
    enabled: true
    allow_overlap: true
    target: bash
    command: "echo \"hello_cron:$DEMO_ENV\""
    env:
      DEMO_ENV: "${DEMO_SECRET}"
    timeout_ms: 10000
    max_output_chars: 8000
  - id: ts_calc
    name: TS Sandbox Calc
    schedule: "*/10 * * * *"
    enabled: true
    target: ts
    runtime: sandbox
    code: "export default (input: { mult?: number }) => ({ ok: true, n: (input.mult ?? 1) * 21 });"
    args:
      mult: 2
    timeout_ms: 5000
    max_output_chars: 8000
    allow_overlap: false
  - id: poll_order
    name: Poll Order DB
    schedule: "0 9 * * *"
    enabled: false
    target: tool
    tool_name: query_order_db
    args:
      order_id: ORD-2026001
    timeout_ms: 10000
    max_output_chars: 8000
services:
  - id: preserved_svc
    enabled: false
    command: "sleep 60"
"#;
    std::fs::write(ws_path.join("config/schedules.yaml"), legacy_schedules).unwrap();

    // 1. Auto-migration on workspace reload
    state.reload_workspace("starter").await.unwrap();

    assert!(ws_path.join("config/schedules.yaml.bak").exists());
    assert!(ws_path.join("config/tools/migrated-jobs.yaml").exists());
    assert!(ws_path.join("workflows/job_bash_hello.md").exists());
    assert!(ws_path.join("workflows/job_ts_calc.md").exists());
    assert!(ws_path.join("workflows/job_poll_order.md").exists());

    // Legacy /scheduled-jobs endpoints are removed (404)
    let (st_gone, _) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/scheduled-jobs", None)
        .await
        .unwrap();
    assert_eq!(st_gone, 404);

    // Managed services preserved intact
    let (st_svc, svc_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/services", None)
        .await
        .unwrap();
    assert_eq!(st_svc, 200);
    let svc_val: Value = serde_json::from_str(&svc_raw).unwrap();
    assert_eq!(svc_val["services"][0]["id"], "preserved_svc");

    // Schedules list reports migrated workflows cleanly
    let (st, sched_raw) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_val: Value = serde_json::from_str(&sched_raw).unwrap();
    let sched_list = sched_val["schedules"].as_array().unwrap();
    let bash_sched = sched_list
        .iter()
        .find(|s| s["workflow_name"] == "job_bash_hello")
        .expect("migrated job_bash_hello workflow");
    assert_eq!(bash_sched["enabled"], true);
    let poll_sched = sched_list
        .iter()
        .find(|s| s["workflow_name"] == "job_poll_order")
        .expect("migrated job_poll_order workflow");
    assert_eq!(poll_sched["enabled"], false);
    assert!(poll_sched["next_run_at"].is_null());

    // 2. Trigger migrated workflows via /api/v1/runs
    let (st, run_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "job_bash_hello",
                    "input": {},
                    "source": "studio"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "run job_bash_hello failed: {run_raw}");
    let bash_trace_id = serde_json::from_str::<Value>(&run_raw).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut bash_detail: Option<Value> = None;
    for _ in 0..80 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{bash_trace_id}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        if det["detail"]["run"]["status"] == "completed"
            || det["detail"]["run"]["status"] == "failed"
        {
            bash_detail = Some(det);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let bash_detail = bash_detail.expect("job_bash_hello should complete");
    assert_eq!(bash_detail["detail"]["run"]["status"], "completed");
    let final_out = bash_detail["detail"]["run"]["final_output"]
        .as_str()
        .unwrap_or("");
    assert!(final_out.contains("hello_cron:"), "got: {final_out}");
    assert!(final_out.contains("[REDACTED]"), "got: {final_out}");
    assert!(!final_out.contains("topsecret123"));

    let (st, ts_run_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "job_ts_calc",
                    "input": {},
                    "source": "studio"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "run job_ts_calc failed: {ts_run_raw}");
    let ts_trace_id = serde_json::from_str::<Value>(&ts_run_raw).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut ts_detail: Option<Value> = None;
    for _ in 0..80 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{ts_trace_id}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        if det["detail"]["run"]["status"] == "completed"
            || det["detail"]["run"]["status"] == "failed"
        {
            ts_detail = Some(det);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let ts_detail = ts_detail.expect("job_ts_calc should complete");
    assert_eq!(ts_detail["detail"]["run"]["status"], "completed");
    assert_eq!(ts_detail["detail"]["steps"][0]["output_json"]["ok"], true);
    assert_eq!(ts_detail["detail"]["steps"][0]["output_json"]["n"], 42);

    // 3. Second reload is idempotent
    state.reload_workspace("starter").await.unwrap();
    state.shutdown().await;
}

#[tokio::test]
async fn daemon_managed_services_lifecycle_logs_and_shutdown() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 15_000,
    })
    .await
    .expect("daemon init");

    let starter_ws = state
        .store
        .get_workspace("starter")
        .await
        .unwrap()
        .expect("starter workspace");
    let ws_path = std::path::Path::new(&starter_ws.path);
    std::fs::write(ws_path.join(".env"), "DEMO_SECRET=topsecret123\n").unwrap();
    state.reload_workspace("starter").await.unwrap();

    let marker_path = ws_path.join("stop_ran.txt");

    // 1. Upsert an auto-starting service with env secret + custom stop_command
    let svc_req = json!({
        "service": {
            "id": "demo_daemon",
            "name": "Demo Background Watcher",
            "description": "Starts with Marklet and stops cleanly on exit",
            "enabled": true,
            "command": "echo \"svc_ready:$SVC_ENV\"; sleep 60",
            "stop_command": "echo stopped_marker > stop_ran.txt",
            "env": { "SVC_ENV": "${DEMO_SECRET}" },
            "restart_policy": "never",
            "stop_timeout_ms": 2000
        }
    })
    .to_string();
    let (st, upsert_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/services/item",
            Some(svc_req),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "upsert service failed: {upsert_raw}");

    // 2. Poll until service is running and captured redacted log line
    let mut first_pid: Option<u64> = None;
    for _ in 0..80 {
        let (st, list_raw) = state
            .in_process_request("GET", "/api/v1/workspaces/starter/services", None)
            .await
            .unwrap();
        assert_eq!(st, 200);
        let val: Value = serde_json::from_str(&list_raw).unwrap();
        let svc = val["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "demo_daemon")
            .unwrap();
        let logs = svc["recent_logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if svc["state"] == "running" && logs.contains("svc_ready:[REDACTED]") {
            first_pid = svc["pid"].as_u64();
            assert!(!logs.contains("topsecret123"));
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let first_pid = first_pid.expect("service should auto-start and log redacted stdout");

    // 3. Manual stop -> verify stop_command ran, state == stopped, old PID dead
    let (st, stop_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/services/item/demo_daemon/stop",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "stop failed: {stop_raw}");
    let stop_val: Value = serde_json::from_str(&stop_raw).unwrap();
    assert_eq!(stop_val["status"]["state"], "stopped");
    assert!(marker_path.exists(), "stop_command should create stop_ran.txt");
    let kill_check = std::process::Command::new("/bin/kill")
        .args(["-0", &first_pid.to_string()])
        .status()
        .unwrap();
    assert!(!kill_check.success(), "first PID should no longer exist after stop");

    // 4. Manual start -> verify running again with a fresh PID
    let _ = std::fs::remove_file(&marker_path);
    let (st, start_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/services/item/demo_daemon/start",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "start failed: {start_raw}");
    let mut second_pid: Option<u64> = None;
    for _ in 0..60 {
        let (_, list_raw) = state
            .in_process_request("GET", "/api/v1/workspaces/starter/services", None)
            .await
            .unwrap();
        let val: Value = serde_json::from_str(&list_raw).unwrap();
        let svc = &val["services"][0];
        if svc["state"] == "running" && svc["pid"].as_u64().is_some() {
            second_pid = svc["pid"].as_u64();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let second_pid = second_pid.expect("service should restart cleanly");
    assert_ne!(second_pid, first_pid);

    // 5. Daemon shutdown -> verify stop_command executes, state == stopped, and PID exits cleanly
    state.shutdown().await;
    assert!(marker_path.exists(), "stop_command should run during daemon shutdown");
    let kill_check_2 = std::process::Command::new("/bin/kill")
        .args(["-0", &second_pid.to_string()])
        .status()
        .unwrap();
    assert!(!kill_check_2.success(), "second PID should exit on daemon shutdown");

    let (_, final_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/services", None)
        .await
        .unwrap();
    let final_val: Value = serde_json::from_str(&final_raw).unwrap();
    assert_eq!(final_val["services"][0]["state"], "stopped");
}

#[tokio::test]
async fn daemon_auto_reconnects_mcp_after_managed_service_startup() {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    use axum::{routing::post, Router};
    use marklet_daemon::Json;

    // Reserve a free local port, then drop it so the initial MCP discovery fails.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 15_000,
    })
    .await
    .expect("daemon init");

    let starter_ws = state
        .store
        .get_workspace("starter")
        .await
        .unwrap()
        .expect("starter workspace");
    let ws_path = std::path::Path::new(&starter_ws.path);

    // Configure an enabled managed service and a streamable_http MCP server pointing at `port`.
    std::fs::write(
        ws_path.join("config/schedules.yaml"),
        r#"jobs: []
services:
  - id: codegraph_host
    name: Mock Codegraph Service
    enabled: true
    command: "sleep 60"
    restart_policy: never
    stop_timeout_ms: 1000
"#,
    )
    .unwrap();
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        format!(
            r#"tools: []
mcp_servers:
  - name: codegraph
    transport: streamable_http
    url: http://127.0.0.1:{port}/mcp
    timeout_ms: 2000
"#
        ),
    )
    .unwrap();

    // Reload while port is still closed -> MCP enters error state and schedules background reconnect.
    state.reload_workspace("starter").await.unwrap();

    let (st, tools_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let tools_val: Value = serde_json::from_str(&tools_raw).unwrap();
    let cg = tools_val["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "codegraph")
        .expect("codegraph entry");
    assert_eq!(cg["state"], "error");

    // Start mock Streamable HTTP + SSE MCP server on `port` simulating delayed service startup.
    let mcp_router = Router::new().route(
        "/mcp",
        post(|Json(body): Json<Value>| async move {
            let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let id = body.get("id").cloned().unwrap_or(Value::Null);
            let payload = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "codegraph", "version": "1.0.0" }
                    }
                }),
                "tools/list" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "codegraph_explore",
                            "description": "Explore indexed codebase symbols",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "query": { "type": "string" } },
                                "required": ["query"]
                            }
                        }]
                    }
                }),
                _ => {
                    return (StatusCode::ACCEPTED, "").into_response();
                }
            };
            let sse_body = format!("event: message\ndata: {}\n\n", payload);
            (
                StatusCode::OK,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/event-stream"),
                )],
                sse_body,
            )
                .into_response()
        }),
    );

    let async_listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("bind mock MCP listener");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(async_listener, mcp_router).await;
    });

    // Wait for background reconnect loop to pick up `codegraph.codegraph_explore`.
    let mut reconnected = false;
    for _ in 0..50 {
        let (st, raw) = state
            .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
            .await
            .unwrap();
        assert_eq!(st, 200);
        let val: Value = serde_json::from_str(&raw).unwrap();
        let cg = val["mcp_servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "codegraph")
            .unwrap();
        let has_tool = val["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "codegraph.codegraph_explore");
        if cg["state"] == "connected" && has_tool {
            reconnected = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    server_handle.abort();
    state.shutdown().await;
    assert!(
        reconnected,
        "codegraph MCP server should automatically reconnect once managed service comes up"
    );
}

#[tokio::test]
async fn daemon_token_budget_blocks_start_run_when_exceeded() {
    use chrono::Duration;
    use marklet_core::engine::events::RunRecord;
    use marklet_core::llm::TokenUsage;
    use marklet_daemon::StartRunRequest;

    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let ws_path = home.path().join("workspaces/starter");
    std::fs::write(
        ws_path.join("workflows/budget_guard.md"),
        r#"---
name: budget_guard
model: mock-smart
token_budget:
  window: "1h"
  max_tokens: 500
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Reply ok.
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    state
        .store
        .insert_run(&RunRecord {
            trace_id: "trace_daemon_prior".to_string(),
            session_id: "sess_daemon_prior".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "starter".to_string(),
            workflow_name: "budget_guard".to_string(),
            source: "schedule".to_string(),
            origin: marklet_core::engine::events::RunOrigin::from_source("schedule"),
            actor: Default::default(),
            parent_trace_id: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("done".to_string()),
            error: None,
            total_tokens: TokenUsage {
                prompt_tokens: 300,
                completion_tokens: 300,
                total_tokens: 600,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 5,
            started_at: (chrono::Utc::now() - Duration::minutes(2)).to_rfc3339(),
            finished_at: Some((chrono::Utc::now() - Duration::minutes(2)).to_rfc3339()),
            conversation_key: None,
            conversation_owner: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let err = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "budget_guard".to_string(),
            input: json!({}),
            session_id: None,
            source: "http".to_string(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .expect_err("expected start_run to block over-budget workflow");

    assert!(
        err.contains("Token budget exceeded"),
        "expected Token budget exceeded error, got: {err}"
    );
    state.shutdown().await;
}

#[tokio::test]
async fn daemon_token_budget_status_schedule_toggle_and_session_filters() {
    use chrono::Duration;
    use marklet_core::engine::events::RunRecord;
    use marklet_core::llm::TokenUsage;

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let ws_path = home.path().join("workspaces/starter");

    // 1. Seed a scheduled workflow with block-style schedule (including comments & input),
    //    input_schema defaults, and token_budget.
    let block_wf_raw = r#"---
name: polled_support
description: Periodic support monitor
model: mock-smart
# keep top comment
schedule:
  # keep schedule comment
  every: "every 10s"
  enabled: true # inline comment
  input:
    channel: "support-vip"
token_budget:
  window: "1h"
  max_tokens: 1000
  max_run_tokens: 400
input_schema:
  type: object
  properties:
    channel:
      type: string
      default: "general"
    max_age_minutes:
      type: integer
      default: 15
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Keep body intact: {{input.channel}} / {{input.max_age_minutes}}
"#;
    std::fs::write(ws_path.join("workflows/polled_support.md"), block_wf_raw).unwrap();

    // Also seed a shorthand-schedule workflow to test in-place shorthand -> detailed conversion
    let shorthand_wf_raw = r#"---
name: shorthand_poll
model: mock-smart
schedule: "every 5m" # shorthand comment
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Shorthand body untouched.
"#;
    std::fs::write(ws_path.join("workflows/shorthand_poll.md"), shorthand_wf_raw).unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 2. Insert runs: 1 manual (300 tok), 1 empty scheduled (0 tok), 1 failed scheduled (0 tok), 1 heavy scheduled (800 tok)
    let now = chrono::Utc::now();
    let mk_run = |trace_id: &str,
                  session_id: &str,
                  source: &str,
                  status: RunStatus,
                  tokens: u64,
                  ago_secs: i64| RunRecord {
        trace_id: trace_id.to_string(),
        session_id: session_id.to_string(),
        workspace_id: "starter".to_string(),
        workspace_name: "Starter Workspace".to_string(),
        workflow_name: "polled_support".to_string(),
        source: source.to_string(),
        origin: marklet_core::engine::events::RunOrigin::from_source(source),
        actor: Default::default(),
        parent_trace_id: None,
        status,
        input_json: json!({ "channel": "support-vip" }),
        final_output: if status == RunStatus::Completed {
            Some("ok".to_string())
        } else {
            None
        },
        error: if status == RunStatus::Failed {
            Some("boom".to_string())
        } else {
            None
        },
        total_tokens: TokenUsage {
            prompt_tokens: tokens / 2,
            completion_tokens: tokens - tokens / 2,
            total_tokens: tokens,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: false,
        },
        latency_ms: 12,
        started_at: (now - Duration::seconds(ago_secs)).to_rfc3339(),
        finished_at: Some((now - Duration::seconds(ago_secs)).to_rfc3339()),
        conversation_key: None,
        conversation_owner: None,
        recovery_events: Vec::new(),
    };

    state
        .store
        .insert_run(&mk_run("trc_m1", "sess_m1", "studio", RunStatus::Completed, 300, 600))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_run("trc_s_empty", "sess_s_empty", "schedule", RunStatus::Completed, 0, 300))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_run("trc_s_fail", "sess_s_fail", "schedule", RunStatus::Failed, 0, 200))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_run("trc_s_heavy", "sess_s_heavy", "schedule", RunStatus::Completed, 800, 100))
        .await
        .unwrap();

    // Trigger a scheduled tick across the token-budget threshold via `AutorunEngine::tick_at`
    let t_skip = chrono::Local::now();
    state.autorun.tick_at(t_skip).await;
    state
        .autorun
        .tick_at(t_skip + chrono::Duration::seconds(11))
        .await;

    // 3. Verify live token_budget_status on WorkflowSummary, WorkflowDetail, and ScheduleStatusItem
    let (st, list_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let list_val: Value = serde_json::from_str(&list_raw).unwrap();
    let wf_sum = list_val["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "polled_support")
        .expect("polled_support summary");
    let sum_budget = &wf_sum["token_budget_status"];
    assert_eq!(sum_budget["used_tokens"], 1100);
    assert_eq!(sum_budget["max_tokens"], 1000);
    assert_eq!(sum_budget["remaining_tokens"], 0);
    assert_eq!(sum_budget["utilization_pct"], 100);
    assert_eq!(sum_budget["exceeded"], true);
    assert!(sum_budget["resets_at"].as_str().is_some());

    let (st, det_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/polled_support", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let det_val: Value = serde_json::from_str(&det_raw).unwrap();
    assert_eq!(det_val["workflow"]["token_budget_status"]["used_tokens"], 1100);
    assert_eq!(det_val["workflow"]["token_budget_status"]["exceeded"], true);

    let (st, sched_raw) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_val: Value = serde_json::from_str(&sched_raw).unwrap();
    let sched_item = sched_val["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "workflow" && s["workflow_name"] == "polled_support")
        .expect("polled_support schedule item");
    assert_eq!(sched_item["enabled"], true);
    assert_eq!(sched_item["token_budget_status"]["exceeded"], true);
    assert_eq!(sched_item["default_input"]["channel"], "support-vip");
    assert_eq!(sched_item["default_input"]["max_age_minutes"], 15);
    assert!(sched_item["last_skip_reason"]
        .as_str()
        .unwrap_or("")
        .contains("Token budget exceeded"));

    // 4. Toggle block-style workflow schedule OFF then ON, verifying frontmatter comments/input/body stay intact
    let (st, toggle_off_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/polled_support/schedule/toggle",
            Some(json!({ "enabled": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "toggle off failed: {toggle_off_raw}");
    let toggle_off: Value = serde_json::from_str(&toggle_off_raw).unwrap();
    assert_eq!(toggle_off["workflow"]["parsed"]["schedule"]["enabled"], false);
    let off_md = toggle_off["workflow"]["raw_markdown"].as_str().unwrap();
    assert!(off_md.contains("# keep top comment"));
    assert!(off_md.contains("# keep schedule comment"));
    assert!(off_md.contains("# inline comment"));
    assert!(off_md.contains("support-vip"));
    assert!(off_md.contains("Keep body intact:"));
    let off_sched = toggle_off["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "polled_support")
        .unwrap();
    assert_eq!(off_sched["enabled"], false);
    assert!(off_sched["next_run_at"].is_null());

    let (st, toggle_on_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/polled_support/schedule/toggle",
            Some(json!({ "enabled": true }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "toggle on failed: {toggle_on_raw}");
    let toggle_on: Value = serde_json::from_str(&toggle_on_raw).unwrap();
    assert_eq!(toggle_on["workflow"]["parsed"]["schedule"]["enabled"], true);

    // Toggle shorthand workflow OFF -> converts cleanly while keeping expression, comment & body
    let (st, sh_off_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/shorthand_poll/schedule/toggle",
            Some(json!({ "enabled": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "shorthand toggle failed: {sh_off_raw}");
    let sh_off: Value = serde_json::from_str(&sh_off_raw).unwrap();
    assert_eq!(sh_off["workflow"]["parsed"]["schedule"]["enabled"], false);
    assert_eq!(sh_off["workflow"]["parsed"]["schedule"]["expression"], "every 5m");
    let sh_md = sh_off["workflow"]["raw_markdown"].as_str().unwrap();
    assert!(sh_md.contains("# shorthand comment"));
    assert!(sh_md.contains("Shorthand body untouched."));

    // 5. Verify GET /api/v1/sessions `source` + `hide_empty` filters
    let (st, manual_raw) = state
        .in_process_request("GET", "/api/v1/sessions?workspace_id=starter&source=manual", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let manual_val: Value = serde_json::from_str(&manual_raw).unwrap();
    let manual_ids: Vec<&str> = manual_val["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(manual_ids, vec!["trc_m1"]);

    let (st, sched_runs_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&source=schedule&hide_empty=true",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_runs_val: Value = serde_json::from_str(&sched_runs_raw).unwrap();
    let filtered_run_ids: Vec<&str> = sched_runs_val["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(filtered_run_ids, vec!["trc_s_heavy", "trc_s_fail"]);
    let filtered_sess_ids: Vec<&str> = sched_runs_val["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(filtered_sess_ids, vec!["sess_s_heavy", "sess_s_fail"]);

    // 6. Verify hide_empty=true retains the global latest run if it is an empty tick,
    // ignores background debug / child workflow_call runs, and clears it once a newer eligible run arrives.
    let mut r_empty_latest = mk_run(
        "trc_s_empty_latest",
        "sess_s_empty_latest",
        "schedule",
        RunStatus::Completed,
        0,
        50,
    );
    r_empty_latest.origin = marklet_core::engine::events::RunOrigin::new("schedule", None);
    state.store.insert_run(&r_empty_latest).await.unwrap();

    // Background debug run & child workflow_call run newer than trc_s_empty_latest must NOT hide it
    let mut r_debug_newer = mk_run(
        "trc_dbg_newer",
        "sess_dbg_newer",
        "studio",
        RunStatus::Completed,
        120,
        20,
    );
    r_debug_newer.origin = marklet_core::engine::events::RunOrigin::new("debug", None);
    state.store.insert_run(&r_debug_newer).await.unwrap();

    let mut r_child_newer = mk_run(
        "trc_child_newer",
        "sess_s_heavy",
        "subworkflow:polled_support",
        RunStatus::Completed,
        80,
        10,
    );
    r_child_newer.parent_trace_id = Some("trc_s_heavy".to_string());
    r_child_newer.origin = marklet_core::engine::events::RunOrigin::new("workflow_call", None);
    state.store.insert_run(&r_child_newer).await.unwrap();

    let (st, latest_kept_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&hide_empty=true",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200);
    let latest_kept: Value = serde_json::from_str(&latest_kept_raw).unwrap();
    let kept_ids: Vec<&str> = latest_kept["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        kept_ids,
        vec!["trc_s_empty_latest", "trc_s_heavy", "trc_s_fail", "trc_m1"]
    );
    let kept_sess_ids: Vec<&str> = latest_kept["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        kept_sess_ids,
        vec!["sess_s_empty_latest", "sess_s_heavy", "sess_s_fail", "sess_m1"]
    );

    // Filtering by schedule also keeps trc_s_empty_latest while still hiding older trc_s_empty
    let (st, sched_latest_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&source=schedule&hide_empty=true",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_latest: Value = serde_json::from_str(&sched_latest_raw).unwrap();
    let sched_latest_ids: Vec<&str> = sched_latest["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        sched_latest_ids,
        vec!["trc_s_empty_latest", "trc_s_heavy", "trc_s_fail"]
    );

    // Once a newer eligible top-level run arrives, trc_s_empty_latest is hidden automatically
    let mut r_empty_next = mk_run(
        "trc_s_empty_next",
        "sess_s_empty_next",
        "schedule",
        RunStatus::Completed,
        0,
        5,
    );
    r_empty_next.origin = marklet_core::engine::events::RunOrigin::new("schedule", None);
    state.store.insert_run(&r_empty_next).await.unwrap();

    let (st, replaced_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&hide_empty=true",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200);
    let replaced: Value = serde_json::from_str(&replaced_raw).unwrap();
    let replaced_ids: Vec<&str> = replaced["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        replaced_ids,
        vec!["trc_s_empty_next", "trc_s_heavy", "trc_s_fail", "trc_m1"]
    );

    // 7. Scheduled patrol with 0 direct parent tokens that delegated LLM work to a subworkflow child
    // must NOT be hidden by hide_empty=true and must surface the rolled-up child token usage.
    let mut r_subwf_router = mk_run(
        "trc_s_subwf_router",
        "sess_s_subwf_router",
        "schedule",
        RunStatus::Completed,
        0,
        80,
    );
    r_subwf_router.origin = marklet_core::engine::events::RunOrigin::new("schedule", None);
    state.store.insert_run(&r_subwf_router).await.unwrap();

    let mut r_subwf_worker = mk_run(
        "trc_s_subwf_worker",
        "sess_s_subwf_router",
        "subworkflow:polled_support",
        RunStatus::Completed,
        640,
        79,
    );
    r_subwf_worker.parent_trace_id = Some("trc_s_subwf_router".to_string());
    r_subwf_worker.origin = marklet_core::engine::events::RunOrigin::new("workflow_call", None);
    state.store.insert_run(&r_subwf_worker).await.unwrap();

    let (st_subwf, subwf_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&source=schedule&hide_empty=true",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_subwf, 200, "{subwf_raw}");
    let subwf_val: Value = serde_json::from_str(&subwf_raw).unwrap();
    let router_run = subwf_val["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["trace_id"] == "trc_s_subwf_router")
        .expect("0-token parent patrol with subworkflow child must remain visible");
    assert_eq!(router_run["total_tokens"]["total_tokens"], 640, "{router_run}");
    let router_sess = subwf_val["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "sess_s_subwf_router")
        .expect("session summary for subworkflow patrol must remain visible");
    assert_eq!(router_sess["total_tokens"]["total_tokens"], 640, "{router_sess}");

    // 8. Verify limit + offset pagination and has_more flag
    let (st_p1, raw_p1) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&limit=2&offset=0",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_p1, 200, "{raw_p1}");
    let p1: Value = serde_json::from_str(&raw_p1).unwrap();
    assert_eq!(p1["has_more"], true, "{p1}");
    let p1_ids: Vec<&str> = p1["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(p1_ids.len(), 2, "{p1_ids:?}");

    let (st_p2, raw_p2) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&limit=2&offset=2",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_p2, 200, "{raw_p2}");
    let p2: Value = serde_json::from_str(&raw_p2).unwrap();
    let p2_ids: Vec<&str> = p2["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap())
        .collect();
    assert_eq!(p2_ids.len(), 2, "{p2_ids:?}");
    assert!(
        p2_ids.iter().all(|id| !p1_ids.contains(id)),
        "page 2 must not overlap page 1: p1={p1_ids:?}, p2={p2_ids:?}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_persistent_and_ondemand_mcp_reconnect_clears_workflow_warnings() {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    use axum::{routing::post, Router};
    use marklet_daemon::Json;

    fn build_mock_charts_router(server_name: &'static str) -> Router {
        Router::new().route(
            "/mcp",
            post(move |Json(body): Json<Value>| async move {
                let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let id = body.get("id").cloned().unwrap_or(Value::Null);
                let payload = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": server_name, "version": "1.0.0" }
                        }
                    }),
                    "tools/list" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [{
                                "name": "render_chart",
                                "description": "Render chart image",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "title": { "type": "string" } },
                                    "required": ["title"]
                                }
                            }]
                        }
                    }),
                    "tools/call" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": "CHART_OK" }]
                        }
                    }),
                    _ => return (StatusCode::ACCEPTED, "").into_response(),
                };
                let sse_body = format!("event: message\ndata: {}\n\n", payload);
                (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/event-stream"),
                    )],
                    sse_body,
                )
                    .into_response()
            }),
        )
    }

    // Reserve two free local ports and drop them so both servers start offline.
    let l1 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port_steady = l1.local_addr().unwrap().port();
    drop(l1);
    let l2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port_ondemand = l2.local_addr().unwrap().port();
    drop(l2);

    // Part A: Steady-state persistent reconnect (NO managed services; server comes up AFTER >5 initial retries)
    let home1 = TempDir::new().unwrap();
    let state1 = DaemonState::initialize(DaemonConfig {
        marklet_home: home1.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon1 init");
    state1
        .set_mcp_reconnect_interval(std::time::Duration::from_millis(75))
        .await;

    let ws1 = home1.path().join("workspaces/starter");
    std::fs::write(
        ws1.join("config/tools.yaml"),
        format!(
            r#"tools: []
mcp_servers:
  - name: charts
    transport: streamable_http
    url: http://127.0.0.1:{port_steady}/mcp
    timeout_ms: 1000
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws1.join("workflows/chart_report.md"),
        r#"---
name: chart_report
model: mock-smart
steps:
  - id: draw
    type: tool
    tool: charts.render_chart
    args:
      title: "Latency"
    terminal: true
---
"#,
    )
    .unwrap();

    state1.reload_workspace("starter").await.unwrap();

    // Workflow detail must initially report MCP_SERVER_UNAVAILABLE warning
    let (st, det_raw) = state1
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/chart_report", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let det: Value = serde_json::from_str(&det_raw).unwrap();
    assert!(
        det["workflow"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "MCP_SERVER_UNAVAILABLE"),
        "expected MCP_SERVER_UNAVAILABLE initially: {det_raw}"
    );

    // Wait past all 5 initial backoff slots (5 * 75ms = 375ms -> wait 550ms) so steady-state polling is active
    tokio::time::sleep(std::time::Duration::from_millis(550)).await;

    // Now bring remote `charts` MCP server online (simulating late VPN recovery)
    let listener1 = tokio::net::TcpListener::bind(("127.0.0.1", port_steady))
        .await
        .expect("bind charts listener");
    let srv1 = tokio::spawn(async move {
        let _ = axum::serve(listener1, build_mock_charts_router("charts")).await;
    });

    // Steady-state loop should automatically reconnect and clear MCP_SERVER_UNAVAILABLE
    let mut cleared = false;
    for _ in 0..40 {
        let (_, wf_raw) = state1
            .in_process_request("GET", "/api/v1/workspaces/starter/workflows/chart_report", None)
            .await
            .unwrap();
        let wf_val: Value = serde_json::from_str(&wf_raw).unwrap();
        let has_warn = wf_val["workflow"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "MCP_SERVER_UNAVAILABLE");
        if !has_warn {
            cleared = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    srv1.abort();
    state1.shutdown().await;
    assert!(
        cleared,
        "steady-state MCP reconnect should recover `charts` and clear MCP_SERVER_UNAVAILABLE"
    );

    // Part B: On-demand fast reconnect inside `start_run` (without waiting for slow background interval)
    let home2 = TempDir::new().unwrap();
    let state2 = DaemonState::initialize(DaemonConfig {
        marklet_home: home2.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon2 init");
    state2
        .set_mcp_reconnect_interval(std::time::Duration::from_secs(600))
        .await;

    let ws2 = home2.path().join("workspaces/starter");
    std::fs::write(
        ws2.join("config/tools.yaml"),
        format!(
            r#"tools: []
mcp_servers:
  - name: charts2
    transport: streamable_http
    url: http://127.0.0.1:{port_ondemand}/mcp
    timeout_ms: 1000
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws2.join("workflows/chart_ondemand.md"),
        r#"---
name: chart_ondemand
model: mock-smart
steps:
  - id: draw
    type: tool
    tool: charts2.render_chart
    args:
      title: "OnDemand"
    terminal: true
---
"#,
    )
    .unwrap();

    state2.reload_workspace("starter").await.unwrap();

    // Bring `charts2` online right before calling start_run (before background 500ms retry even fires)
    let listener2 = tokio::net::TcpListener::bind(("127.0.0.1", port_ondemand))
        .await
        .expect("bind charts2 listener");
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, build_mock_charts_router("charts2")).await;
    });

    let run_req = json!({
        "workspace_id": "starter",
        "workflow_name": "chart_ondemand",
        "input": {},
        "source": "studio"
    })
    .to_string();
    let (st, run_raw) = state2
        .in_process_request("POST", "/api/v1/runs", Some(run_req))
        .await
        .unwrap();
    assert_eq!(st, 202, "on-demand start_run failed: {run_raw}");
    let run_val: Value = serde_json::from_str(&run_raw).unwrap();
    let trace_id = run_val["run"]["trace_id"].as_str().unwrap().to_string();

    let mut finished_out: Option<String> = None;
    for _ in 0..60 {
        let (_, det_raw) = state2
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        let st_str = det["detail"]["run"]["status"].as_str().unwrap_or("");
        if st_str == "completed" {
            finished_out = det["detail"]["run"]["final_output"]
                .as_str()
                .map(ToString::to_string);
            break;
        }
        assert_ne!(
            st_str, "failed",
            "on-demand run should not fail once charts2 is online: {det_raw}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }

    // Confirm workflow diagnostics also cleared immediately
    let (_, wf2_raw) = state2
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/chart_ondemand", None)
        .await
        .unwrap();
    let wf2_val: Value = serde_json::from_str(&wf2_raw).unwrap();
    assert!(
        wf2_val["workflow"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["code"] != "MCP_SERVER_UNAVAILABLE"),
        "expected MCP_SERVER_UNAVAILABLE cleared after on-demand reconnect: {wf2_raw}"
    );

    srv2.abort();
    state2.shutdown().await;
    assert_eq!(finished_out.as_deref(), Some("CHART_OK"));
}

#[tokio::test]
async fn daemon_periodic_mcp_refresh_discovers_new_tools_and_clears_workflow_errors() {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    use axum::{routing::post, Router};
    use marklet_daemon::Json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    let team_has_wiki = Arc::new(AtomicBool::new(false));
    let team_list_calls = Arc::new(AtomicUsize::new(0));
    let static_list_calls = Arc::new(AtomicUsize::new(0));

    let team_has_wiki_srv = team_has_wiki.clone();
    let team_list_calls_srv = team_list_calls.clone();
    let team_router = Router::new().route(
        "/mcp",
        post(move |Json(body): Json<Value>| {
            let has_wiki = team_has_wiki_srv.clone();
            let calls = team_list_calls_srv.clone();
            async move {
                let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let id = body.get("id").cloned().unwrap_or(Value::Null);
                let payload = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "team", "version": "1.0.0" }
                        }
                    }),
                    "tools/list" => {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let mut tools = vec![json!({
                            "name": "search_items",
                            "description": "Search Team items",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "iql": { "type": "string" } }
                            }
                        })];
                        if has_wiki.load(Ordering::SeqCst) {
                            tools.push(json!({
                                "name": "link_item_wiki",
                                "description": "Link wiki page to Team item",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": {
                                        "item": { "type": "string" },
                                        "wiki_url": { "type": "string" }
                                    },
                                    "required": ["item", "wiki_url"]
                                }
                            }));
                        }
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "tools": tools }
                        })
                    }
                    _ => return (StatusCode::ACCEPTED, "").into_response(),
                };
                let sse_body = format!("event: message\ndata: {}\n\n", payload);
                (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/event-stream"),
                    )],
                    sse_body,
                )
                    .into_response()
            }
        }),
    );

    let static_list_calls_srv = static_list_calls.clone();
    let static_router = Router::new().route(
        "/mcp",
        post(move |Json(body): Json<Value>| {
            let calls = static_list_calls_srv.clone();
            async move {
                let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let id = body.get("id").cloned().unwrap_or(Value::Null);
                let payload = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "static_srv", "version": "1.0.0" }
                        }
                    }),
                    "tools/list" => {
                        calls.fetch_add(1, Ordering::SeqCst);
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "tools": [{
                                    "name": "ping",
                                    "description": "Ping static server",
                                    "inputSchema": { "type": "object", "properties": {} }
                                }]
                            }
                        })
                    }
                    _ => return (StatusCode::ACCEPTED, "").into_response(),
                };
                let sse_body = format!("event: message\ndata: {}\n\n", payload);
                (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/event-stream"),
                    )],
                    sse_body,
                )
                    .into_response()
            }
        }),
    );

    let team_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let team_port = team_listener.local_addr().unwrap().port();
    let team_srv = tokio::spawn(async move {
        let _ = axum::serve(team_listener, team_router).await;
    });

    let static_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let static_port = static_listener.local_addr().unwrap().port();
    let static_srv = tokio::spawn(async move {
        let _ = axum::serve(static_listener, static_router).await;
    });

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");
    state
        .set_mcp_refresh_interval(Some(std::time::Duration::from_millis(80)))
        .await;

    let ws = home.path().join("workspaces/starter");
    std::fs::write(
        ws.join("config/tools.yaml"),
        format!(
            r#"tools: []
mcp_servers:
  - name: team
    transport: streamable_http
    url: http://127.0.0.1:{team_port}/mcp
    require_approval_tools:
      - link_item_wiki
    timeout_ms: 1000
  - name: static_srv
    transport: streamable_http
    url: http://127.0.0.1:{static_port}/mcp
    refresh_interval_secs: 0
    timeout_ms: 1000
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/team_wiki.md"),
        r#"---
name: team_wiki
model: mock-smart
steps:
  - id: act
    type: llm
    tools:
      - "team.link_item_wiki"
    terminal: true
---

## act
link wiki
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();

    let (st_wf0, raw_wf0) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/team_wiki", None)
        .await
        .unwrap();
    assert_eq!(st_wf0, 200);
    let wf0: Value = serde_json::from_str(&raw_wf0).unwrap();
    assert!(
        wf0["workflow"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "UNKNOWN_ALLOWED_TOOL"),
        "expected UNKNOWN_ALLOWED_TOOL before remote MCP upgrade: {raw_wf0}"
    );

    let (st_tools0, raw_tools0) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
        .await
        .unwrap();
    assert_eq!(st_tools0, 200);
    let tools0: Value = serde_json::from_str(&raw_tools0).unwrap();
    let names0: Vec<&str> = tools0["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names0.contains(&"team.search_items"), "{names0:?}");
    assert!(!names0.contains(&"team.link_item_wiki"), "{names0:?}");

    // Remote `team` MCP upgrades without restarting listener or calling /reconnect
    team_has_wiki.store(true, Ordering::SeqCst);

    let mut discovered_and_cleared = false;
    for _ in 0..40 {
        let (_, raw_tools) = state
            .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
            .await
            .unwrap();
        let tools_val: Value = serde_json::from_str(&raw_tools).unwrap();
        let wiki_tool = tools_val["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "team.link_item_wiki")
            .cloned();
        if let Some(tool_entry) = wiki_tool {
            assert_eq!(tool_entry["require_approval"], true, "{tool_entry}");
            let (_, raw_wf) = state
                .in_process_request("GET", "/api/v1/workspaces/starter/workflows/team_wiki", None)
                .await
                .unwrap();
            let wf_val: Value = serde_json::from_str(&raw_wf).unwrap();
            let diags = wf_val["workflow"]["diagnostics"].as_array().unwrap();
            if diags.is_empty() {
                discovered_and_cleared = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    assert!(
        discovered_and_cleared,
        "periodic MCP refresh should discover `team.link_item_wiki` and clear workflow diagnostics (team tools/list calls={})",
        team_list_calls.load(Ordering::SeqCst)
    );
    assert_eq!(
        static_list_calls.load(Ordering::SeqCst),
        1,
        "refresh_interval_secs: 0 server must not be polled periodically"
    );

    team_srv.abort();
    static_srv.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn daemon_multi_rule_schedule_preview_toggle_jobs_and_shared_clock() {
    use chrono::{Local, NaiveDate, TimeZone, Utc};
    use marklet_core::config::schedule::{
        parse_schedule, ScheduleRuleSpec, WorkflowScheduleInput, WorkflowScheduleSpec,
    };
    use marklet_daemon::{evaluate_schedule_rule_due, ScheduleRuleTickDecision};

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. POST /api/v1/schedules/preview valid multi-rule schedule and invalid rejection
    let preview_req = json!({
        "schedule": {
            "enabled": true,
            "rules": [
                { "window": "08:00-18:00", "every": "10s" },
                { "every": "5m", "input": { "max_age_minutes": 10 } }
            ]
        },
        "count": 5
    })
    .to_string();
    let (st, raw) = state
        .in_process_request("POST", "/api/v1/schedules/preview", Some(preview_req))
        .await
        .unwrap();
    assert_eq!(st, 200, "preview failed: {raw}");
    let prev: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(prev["ok"], true);
    assert_eq!(prev["in_silent_window"], false);
    assert!(prev["active_rule_index"].as_u64().is_some());
    assert!(prev["active_rule_label"].as_str().is_some());
    assert_eq!(prev["upcoming_runs"].as_array().unwrap().len(), 5);

    let bad_preview = json!({
        "schedule": {
            "enabled": true,
            "rules": [
                { "window": "08:00-08:00", "every": "10s" }
            ]
        }
    })
    .to_string();
    let (st, bad_raw) = state
        .in_process_request("POST", "/api/v1/schedules/preview", Some(bad_preview))
        .await
        .unwrap();
    assert_eq!(st, 400, "invalid preview should 400: {bad_raw}");

    // 2. Multi-rule scheduled workflow + ScheduleStatusItem + toggle roundtrip preserving rules
    let ws_path = home.path().join("workspaces/starter");
    let wf_raw = r#"---
name: tiered_qa
description: Work-hours fast poll + off-hours slow poll
model: mock-smart
schedule:
  # keep multi-rule comment
  enabled: true
  rules:
    - window: "08:00-18:00"
      every: "10s"
    - every: "5m"
      input:
        max_age_minutes: 10
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Tiered body untouched.
"#;
    std::fs::write(ws_path.join("workflows/tiered_qa.md"), wf_raw).unwrap();
    state.reload_workspace("starter").await.unwrap();

    let (st, sched_raw) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_val: Value = serde_json::from_str(&sched_raw).unwrap();
    let wf_item = sched_val["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "workflow" && s["workflow_name"] == "tiered_qa")
        .expect("tiered_qa schedule item");
    assert_eq!(wf_item["enabled"], true);
    assert_eq!(wf_item["expression"], "08:00-18:00 10s; +1");
    assert_eq!(wf_item["rules"].as_array().unwrap().len(), 2);
    assert_eq!(wf_item["upcoming_runs"].as_array().unwrap().len(), 5);
    assert!(wf_item["next_run_at"].as_str().is_some());
    assert_eq!(wf_item["in_silent_window"], false);
    assert!(wf_item["active_rule_label"].as_str().is_some());

    // Toggle OFF then ON and verify rules + comments + body survive intact
    let (st, off_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/tiered_qa/schedule/toggle",
            Some(json!({ "enabled": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "toggle off failed: {off_raw}");
    let off_val: Value = serde_json::from_str(&off_raw).unwrap();
    assert_eq!(off_val["workflow"]["parsed"]["schedule"]["enabled"], false);
    assert_eq!(
        off_val["workflow"]["parsed"]["schedule"]["rules"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let off_md = off_val["workflow"]["raw_markdown"].as_str().unwrap();
    assert!(off_md.contains("# keep multi-rule comment"));
    assert!(off_md.contains("max_age_minutes: 10"));
    assert!(off_md.contains("Tiered body untouched."));

    let (st, on_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/tiered_qa/schedule/toggle",
            Some(json!({ "enabled": true }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "toggle on failed: {on_raw}");
    let on_val: Value = serde_json::from_str(&on_raw).unwrap();
    assert_eq!(on_val["workflow"]["parsed"]["schedule"]["enabled"], true);
    assert_eq!(
        on_val["workflow"]["parsed"]["schedule"]["rules"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 3. Multi-rule legacy job auto-migrates into a multi-rule scheduled workflow
    let starter_ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    std::fs::write(
        std::path::Path::new(&starter_ws.path).join("config/schedules.yaml"),
        r#"jobs:
  - id: tiered_job
    name: Tiered Git Pull
    enabled: true
    target: bash
    command: "echo ok"
    timeout_ms: 5000
    max_output_chars: 4000
    allow_overlap: false
    schedule:
      enabled: true
      rules:
        - window: "08:00-18:00"
          every: "30s"
        - every: "10m"
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    let (st, sched_raw2) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let sched_val2: Value = serde_json::from_str(&sched_raw2).unwrap();
    let job_item = sched_val2["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "workflow" && s["workflow_name"] == "job_tiered_job")
        .expect("migrated job_tiered_job workflow schedule item");
    assert_eq!(job_item["rules"].as_array().unwrap().len(), 2);
    assert_eq!(job_item["upcoming_runs"].as_array().unwrap().len(), 5);
    assert!(job_item["active_rule_label"].as_str().is_some());

    // 4. Shared-clock window transitions:
    //    - 07:59 (5m) -> 08:00 (10s): 60s elapsed >= 10s -> fires immediately (rule 0)
    //    - 17:59:55 (10s) -> 18:00:05 (5m): 10s elapsed < 300s -> waits until 18:04:55 (rule 1)
    let sched = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({}),
        rules: Some(vec![
            ScheduleRuleSpec {
                days: vec![],
                window: Some("08:00-18:00".to_string()),
                every: Some("10s".to_string()),
                cron: None,
                input: None,
            },
            ScheduleRuleSpec {
                days: vec![],
                window: None,
                every: Some("5m".to_string()),
                cron: None,
                input: None,
            },
        ]),
        ..Default::default()
    }))
    .unwrap();
    let local_dt = |hh: u32, mm: u32, ss: u32| {
        let naive = NaiveDate::from_ymd_opt(2026, 12, 7)
            .unwrap()
            .and_hms_opt(hh, mm, ss)
            .unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    };

    // Per-rule wall-clock state (ADR-0017): rule 0 (`every 10s`, 08:00-18:00) and rule 1 (`every 5m`, fallback).
    // Seed rule 0 last_fire at 07:59:00; at 08:00:00 (60s later) rule 0 is overdue and catches up immediately.
    let t_0759_utc = local_dt(7, 59, 0).with_timezone(&Utc);
    let t_0800 = local_dt(8, 0, 0);
    assert!(
        matches!(
            evaluate_schedule_rule_due(&sched, Some(t_0759_utc), &t_0800),
            ScheduleRuleTickDecision::Due {
                rule_index: 0,
                is_catch_up: true,
                ..
            }
        ),
        "overdue 10s rule at 08:00 after 07:59 last_fire must fire immediately as catch-up"
    );

    // Seed rule 1 last_fire at 17:59:55; at 18:00:05 (10s later) rule 1 (`every 5m`) must wait.
    let t_175955_utc = local_dt(17, 59, 55).with_timezone(&Utc);
    let t_180005 = local_dt(18, 0, 5);
    assert!(
        matches!(
            evaluate_schedule_rule_due(&sched, Some(t_175955_utc), &t_180005),
            ScheduleRuleTickDecision::NotDue { rule_index: 1, .. }
        ),
        "10s after 17:59:55 last_fire, 5m rule at 18:00:05 must wait"
    );
    let t_180455 = local_dt(18, 4, 55);
    assert!(
        matches!(
            evaluate_schedule_rule_due(&sched, Some(t_175955_utc), &t_180455),
            ScheduleRuleTickDecision::Due {
                rule_index: 1,
                is_catch_up: false,
                ..
            }
        ),
        "5m after 17:59:55 fire at 18:04:55 must trigger rule 1 on time"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_default_model_and_single_prompt_workflow_roundtrip() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. Set workspace default model to `mock-smart` via POST .../default
    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/models/mock-smart/default",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "set default failed: {raw}");
    let ov: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(ov["default"], "mock-smart");
    assert!(ov["raw_yaml"].as_str().unwrap().contains("default: mock-smart"));

    // 2. Create a single-prompt workflow without `model` in frontmatter
    let create_req = json!({
        "name": "sp_note",
        "content": "---\nname: sp_note\ndescription: Summarize input\n---\n\nSummarize {{input.notes}} briefly.\n"
    })
    .to_string();
    let (st, wf_raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(create_req))
        .await
        .unwrap();
    assert_eq!(st, 200, "create single prompt failed: {wf_raw}");
    let det_env: Value = serde_json::from_str(&wf_raw).unwrap();
    let det = &det_env["workflow"];
    assert_eq!(det["parsed"]["is_single_prompt"], true);
    assert!(det["parsed"]["model"].is_null());
    assert_eq!(det["parsed"]["steps"].as_array().unwrap().len(), 1);
    assert_eq!(det["parsed"]["steps"][0]["id"], "main");
    assert!(det["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d["severity"] != "error"), "unexpected diagnostics: {det}");

    // 3. Clear default model via DELETE .../models/default and confirm NO_MODEL_RESOLVED appears on re-validate
    let (st, raw) = state
        .in_process_request("DELETE", "/api/v1/workspaces/starter/models/default", None)
        .await
        .unwrap();
    assert_eq!(st, 200, "clear default failed: {raw}");
    let ov2: Value = serde_json::from_str(&raw).unwrap();
    assert!(ov2["default"].is_null());

    let (st, det2_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/sp_note", None)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let det2_env: Value = serde_json::from_str(&det2_raw).unwrap();
    let det2 = &det2_env["workflow"];
    assert!(det2["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "NO_MODEL_RESOLVED"), "expected NO_MODEL_RESOLVED: {det2}");

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_split_tool_configs_writeback_and_raw_routes() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let starter_path = home.path().join("workspaces/starter");
    std::fs::create_dir_all(starter_path.join("config/tools")).unwrap();
    std::fs::write(
        starter_path.join("config/tools/a.yaml"),
        "tools:\n  - name: tool_a\n    type: bash\n    description: from a\n    command: echo\n",
    )
    .unwrap();
    std::fs::write(
        starter_path.join("config/tools/b.yaml"),
        "tools:\n  - name: tool_b\n    type: bash\n    description: from b\n    command: echo\n",
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. GET /tools lists files and tags source_file
    let (st, raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
        .await
        .unwrap();
    assert_eq!(st, 200, "get tools failed: {raw}");
    let ov: Value = serde_json::from_str(&raw).unwrap();
    let files = ov["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec!["config/tools.yaml", "config/tools/a.yaml", "config/tools/b.yaml"]
    );
    let b_cfg = ov["tool_configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "tool_b")
        .unwrap();
    assert_eq!(b_cfg["source_file"], "config/tools/b.yaml");

    // 2. Editing `tool_b` via POST .../tools/item writes back strictly to `config/tools/b.yaml`
    let mut updated_b = b_cfg.clone();
    updated_b["description"] = json!("updated inside b.yaml");
    let upsert_body = json!({
        "original_name": "tool_b",
        "tool": updated_b
    })
    .to_string();
    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/item",
            Some(upsert_body),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "upsert tool_b failed: {raw}");

    let b_disk = std::fs::read_to_string(starter_path.join("config/tools/b.yaml")).unwrap();
    let main_disk = std::fs::read_to_string(starter_path.join("config/tools.yaml")).unwrap();
    assert!(b_disk.contains("updated inside b.yaml"), "{b_disk}");
    assert!(!b_disk.contains("source_file"), "{b_disk}");
    assert!(!main_disk.contains("tool_b"), "{main_disk}");

    // 3. GET /tools/raw?file=... returns `b.yaml`; PUT introducing duplicate rejects 400
    let (st, raw_b) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/tools/raw?file=config/tools/b.yaml",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "get raw b failed: {raw_b}");
    let raw_b_json: Value = serde_json::from_str(&raw_b).unwrap();
    assert_eq!(raw_b_json["file"], "config/tools/b.yaml");
    assert!(raw_b_json["raw_yaml"]
        .as_str()
        .unwrap()
        .contains("updated inside b.yaml"));

    let dup_put = json!({
        "raw_yaml": "tools:\n  - name: tool_a\n    type: bash\n    description: dup\n    command: echo\n"
    })
    .to_string();
    let (st, dup_err) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/tools/raw?file=config/tools/b.yaml",
            Some(dup_put),
        )
        .await
        .unwrap();
    assert_eq!(st, 400, "expected duplicate error: {dup_err}");
    assert!(dup_err.contains("Duplicate tool `tool_a`"), "{dup_err}");

    state.shutdown().await;
}

#[tokio::test]
async fn phase3_approval_edited_args_and_human_input_http_endpoints() {
    let home = TempDir::new().unwrap();
    let config = DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    };
    let state = DaemonState::initialize(config).await.unwrap();
    let starter_path = home.path().join("workspaces/starter");

    std::fs::write(
        starter_path.join("config/tools.yaml"),
        r#"tools:
  - name: credit_tool
    type: bash
    description: Apply numeric credit
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '{\"applied\":%s}' \"$1\"", "--", "{{amount}}"]
    parameters:
      type: object
      properties:
        amount:
          type: integer
          minimum: 1
      required: ["amount"]
"#,
    )
    .unwrap();

    let hitl_md = r#"---
name: hitl_http_wf
steps:
  - id: ask_env
    type: input
    form_schema:
      type: object
      properties:
        env:
          type: string
          enum: ["prod", "staging"]
      required: ["env"]
  - id: apply_credit
    type: tool
    tool: credit_tool
    args:
      amount: 100
  - id: done
    type: end
---

## ask_env
Confirm environment for {{input.svc}}

## done
env={{steps.ask_env.output.env}} credit={{steps.apply_credit.output.applied}}
"#;
    std::fs::write(starter_path.join("workflows/hitl_http_wf.md"), hitl_md).unwrap();
    state.reload_workspace("starter").await.unwrap();

    // Start run
    let (st, start_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "hitl_http_wf",
                    "input": { "svc": "checkout" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "start run failed: {start_raw}");
    let start_val: Value = serde_json::from_str(&start_raw).unwrap();
    let trace_id = start_val["run"]["trace_id"].as_str().unwrap().to_string();

    // Poll GET /api/v1/human-inputs until pending request appears
    let mut req_id = String::new();
    for _ in 0..40 {
        let (gst, raw) = state
            .in_process_request("GET", "/api/v1/human-inputs", None)
            .await
            .unwrap();
        assert_eq!(gst, 200);
        let v: Value = serde_json::from_str(&raw).unwrap();
        if let Some(found) = v["human_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["trace_id"] == trace_id)
        {
            assert_eq!(found["prompt"], "Confirm environment for checkout");
            req_id = found["request_id"].as_str().unwrap().to_string();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!req_id.is_empty(), "human input request did not appear");

    // Invalid human input returns 422 and stays pending
    let (st, err_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/human-inputs/{req_id}/submit"),
            Some(json!({ "values": { "env": "dev" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 422, "expected 422 on invalid form values: {err_raw}");

    let (_, list_after_422) = state
        .in_process_request("GET", "/api/v1/human-inputs", None)
        .await
        .unwrap();
    assert!(list_after_422.contains(&req_id), "{list_after_422}");

    // Valid submit advances to approval gate
    let (st, ok_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/human-inputs/{req_id}/submit"),
            Some(json!({ "values": { "env": "staging" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "valid submit failed: {ok_raw}");

    // Poll GET /api/v1/approvals for pending credit approval
    let mut approval_id = String::new();
    for _ in 0..40 {
        let (gst, raw) = state
            .in_process_request("GET", "/api/v1/approvals", None)
            .await
            .unwrap();
        assert_eq!(gst, 200);
        let v: Value = serde_json::from_str(&raw).unwrap();
        if let Some(found) = v["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["trace_id"] == trace_id)
        {
            approval_id = found["approval_id"].as_str().unwrap().to_string();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!approval_id.is_empty(), "approval request did not appear");

    // Invalid edited_args returns 422 and leaves approval pending
    let (st, apr_err) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{approval_id}/decide"),
            Some(
                json!({
                    "approved": true,
                    "decided_by": "reviewer",
                    "edited_args": { "amount": -10 }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st, 422, "expected 422 on invalid edited_args: {apr_err}");

    // Valid edited_args completes run with edited argument + audit trail
    let (st, apr_ok) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{approval_id}/decide"),
            Some(
                json!({
                    "approved": true,
                    "decided_by": "reviewer",
                    "edited_args": { "amount": 75 }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "valid decide failed: {apr_ok}");

    let mut last_det = Value::Null;
    for _ in 0..80 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        let st_str = det["detail"]["run"]["status"].as_str().unwrap_or("");
        last_det = det.clone();
        if matches!(st_str, "completed" | "failed" | "rejected" | "cancelled") {
            assert_eq!(st_str, "completed", "unexpected status: {det}");
            assert_eq!(det["detail"]["run"]["final_output"], "env=staging credit=75");
            let tc = &det["detail"]["steps"][1]["tool_calls"][0];
            assert_eq!(tc["arguments"], json!({ "amount": 75 }));
            assert_eq!(tc["original_args"], json!({ "amount": 100 }));
            assert_eq!(tc["edited"], true);
            assert_eq!(det["detail"]["approvals"][0]["edited_args"], json!({ "amount": 75 }));
            state.shutdown().await;
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    state.shutdown().await;
    panic!("hitl_http_wf did not complete in time: {last_det}");
}

#[tokio::test]
async fn phase3_webhook_trigger_status_codes_mapping_and_failed_record() {
    let home = TempDir::new().unwrap();
    let config = DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    };
    let state = DaemonState::initialize(config).await.unwrap();
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_path = std::path::PathBuf::from(&ws.path);

    std::fs::write(
        ws_path.join("workflows/wh_demo.md"),
        r#"---
name: wh_demo
model: mock-smart
triggers:
  - type: webhook
    id: jira
    secret: "my-hook-secret"
    enabled: true
    input:
      q: "{{body.issue.summary}}"
      hdr: "{{headers.x-event-kind}}"
  - type: webhook
    id: disabled_hook
    secret: "s2"
    enabled: false
input_schema:
  type: object
  properties:
    q:
      type: string
      minLength: 1
    hdr:
      type: string
  required: ["q"]
steps:
  - id: s1
    type: llm
    terminal: true
---
## s1
Answer {{input.q}} ({{input.hdr}}).
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. 404 on unknown trigger and disabled trigger
    let (st_missing, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/nope",
            &[("X-Marklet-Secret", "my-hook-secret")],
            Some(r#"{"issue":{"summary":"ok"}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_missing, 404);

    let (st_dis, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/disabled_hook",
            &[("X-Marklet-Secret", "s2")],
            Some(r#"{"q":"ok"}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_dis, 404);

    // 2. 401 on missing / wrong secret
    let (st_no_sec, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/jira",
            &[],
            Some(r#"{"issue":{"summary":"ok"}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_no_sec, 401);

    let (st_bad_sec, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/jira",
            &[("Authorization", "Bearer wrong")],
            Some(r#"{"issue":{"summary":"ok"}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_bad_sec, 401);

    // 3. 413 on payload > 1 MiB
    let huge_body = format!("{{\"pad\":\"{}\"}}", "x".repeat(1_048_600));
    let (st_huge, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/jira",
            &[("X-Marklet-Secret", "my-hook-secret")],
            Some(huge_body),
        )
        .await
        .unwrap();
    assert_eq!(st_huge, 413);

    // 4. 422 on invalid input + Failed RunRecord recorded
    let (st_422, txt_422) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/jira",
            &[("X-Marklet-Secret", "my-hook-secret")],
            Some(r#"{"issue":{"summary":""}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_422, 422, "{txt_422}");

    let (st_sess, sess_txt) = state
        .in_process_request("GET", "/api/v1/sessions?workspace_id=starter&limit=20", None)
        .await
        .unwrap();
    assert_eq!(st_sess, 200);
    let sess_json: Value = serde_json::from_str(&sess_txt).unwrap();
    let failed_sess = sess_json["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "wh_demo" && s["status"] == "failed")
        .expect("expected failed RunRecord recorded on 422 webhook input");
    assert_eq!(failed_sess["origin"]["kind"], "webhook");
    assert_eq!(failed_sess["origin"]["trigger_id"], "jira");

    let failed_trace = failed_sess["latest_trace_id"].as_str().unwrap();
    let (st_fdet, fdet_txt) = state
        .in_process_request("GET", &format!("/api/v1/runs/{failed_trace}"), None)
        .await
        .unwrap();
    assert_eq!(st_fdet, 200);
    let fdet: Value = serde_json::from_str(&fdet_txt).unwrap();
    assert!(
        fdet["detail"]["run"]["error"]
            .as_str()
            .unwrap_or("")
            .starts_with("invalid_trigger_input:"),
        "{fdet}"
    );

    // 5. 202 on valid Bearer secret + body/headers template mapping -> completes with origin
    let (st_ok, ok_txt) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/wh_demo/jira",
            &[
                ("Authorization", "Bearer my-hook-secret"),
                ("X-Event-Kind", "issue_created"),
            ],
            Some(r#"{"issue":{"summary":"login broken"}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_ok, 202, "{ok_txt}");
    let ok_json: Value = serde_json::from_str(&ok_txt).unwrap();
    let trace_id = ok_json["trace_id"].as_str().unwrap().to_string();

    let mut finished = false;
    for _ in 0..40 {
        let (_, d_txt) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let d: Value = serde_json::from_str(&d_txt).unwrap();
        if d["detail"]["run"]["status"] == "completed" {
            assert_eq!(d["detail"]["run"]["origin"]["kind"], "webhook");
            assert_eq!(d["detail"]["run"]["origin"]["trigger_id"], "jira");
            assert_eq!(d["detail"]["run"]["input_json"]["q"], "login broken");
            assert_eq!(d["detail"]["run"]["input_json"]["hdr"], "issue_created");
            finished = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(finished, "webhook run did not complete in time");

    state.shutdown().await;
}

#[tokio::test]
async fn phase3_file_watch_trigger_debounce_coalesces_writes() {
    let home = TempDir::new().unwrap();
    let config = DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    };
    let state = DaemonState::initialize(config).await.unwrap();
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_path = std::path::PathBuf::from(&ws.path);
    let inbox_dir = ws_path.join("inbox");
    std::fs::create_dir_all(&inbox_dir).unwrap();

    std::fs::write(
        ws_path.join("workflows/watch_inbox.md"),
        r#"---
name: watch_inbox
model: mock-smart
triggers:
  - type: file_watch
    id: inbox_md
    paths: ["inbox/*.md"]
    events: [create, modify]
    debounce: "200ms"
input_schema:
  type: object
  properties:
    path:
      type: string
    event:
      type: string
  required: ["path", "event"]
steps:
  - id: handle
    type: llm
    terminal: true
---
## handle
Process {{input.path}} on {{input.event}}.
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    let target = inbox_dir.join("note.md");
    std::fs::write(&target, "v1").unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    std::fs::write(&target, "v2").unwrap();

    for _ in 0..40 {
        let (_, sess_txt) = state
            .in_process_request("GET", "/api/v1/sessions?workspace_id=starter&limit=20", None)
            .await
            .unwrap();
        let sess_json: Value = serde_json::from_str(&sess_txt).unwrap();
        let completed_count = sess_json["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["workflow_name"] == "watch_inbox" && s["status"] == "completed")
            .count();
        if completed_count > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    // Give a brief window to confirm two rapid writes didn't trigger two runs
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    let (_, sess_txt) = state
        .in_process_request("GET", "/api/v1/sessions?workspace_id=starter&limit=20", None)
        .await
        .unwrap();
    let sess_json: Value = serde_json::from_str(&sess_txt).unwrap();
    let all_watch: Vec<Value> = sess_json["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["workflow_name"] == "watch_inbox")
        .cloned()
        .collect();
    assert_eq!(all_watch.len(), 1, "expected 1 coalesced run, got: {all_watch:?}");
    let trc = all_watch[0]["latest_trace_id"].as_str().unwrap();
    let (_, d_txt) = state
        .in_process_request("GET", &format!("/api/v1/runs/{trc}"), None)
        .await
        .unwrap();
    let d: Value = serde_json::from_str(&d_txt).unwrap();
    assert_eq!(d["detail"]["run"]["status"], "completed", "{d}");
    assert_eq!(d["detail"]["run"]["origin"]["kind"], "file_watch");
    assert_eq!(d["detail"]["run"]["origin"]["trigger_id"], "inbox_md");
    assert_eq!(d["detail"]["run"]["input_json"]["path"], "inbox/note.md");
    let ev_kind = d["detail"]["run"]["input_json"]["event"].as_str().unwrap();
    assert!(ev_kind == "create" || ev_kind == "modify", "{d}");

    state.shutdown().await;
}

#[tokio::test]
async fn phase4_daemon_tests_endpoints_save_test_and_caller_regression() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let wf_dir = std::path::Path::new(&ws.path).join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        wf_dir.join("b_shared.md"),
        r#"---
name: b_shared
description: Shared callee
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  required: [ok]
  properties:
    ok: { type: boolean }
steps:
  - id: done
    type: end
---
## done
{"ok":true}
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("a_casemap.md"),
        r#"---
name: a_casemap
steps:
  - id: call_b
    type: workflow
    on: "{{input.route}}"
    cases:
      main: b_shared
---
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("c_llm.md"),
        r#"---
name: c_llm
model: mock-smart
steps:
  - id: agent
    type: llm
    workflows: [b_shared]
---
## agent
Use b_shared if needed
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("b_shared.test.yaml"),
        r#"cases:
  - name: shared_ok
    input: {}
    expect:
      status: completed
      output_schema_valid: true
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("c_llm.test.yaml"),
        r#"cases:
  - name: c_mocked
    input: {}
    mocks:
      steps:
        agent: { output: "done" }
    expect:
      status: completed
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();

    // Run a_casemap once to generate a real trace
    let (status, start_txt) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "a_casemap",
                    "input": { "route": "main" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(status, 202, "{start_txt}");
    let start_json: Value = serde_json::from_str(&start_txt).unwrap();
    let trace_id = start_json["run"]["trace_id"].as_str().unwrap().to_string();

    for _ in 0..40 {
        let (_, d_txt) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let d: Value = serde_json::from_str(&d_txt).unwrap();
        if d["detail"]["run"]["status"] == "completed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }

    // Export run to workflows/a_casemap.test.yaml via save-test endpoint
    let (save_st, save_txt) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/starter/runs/{trace_id}/save-test"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(save_st, 200, "{save_txt}");
    let save_json: Value = serde_json::from_str(&save_txt).unwrap();
    assert_eq!(save_json["file"], "workflows/a_casemap.test.yaml");
    assert_eq!(save_json["workflow_name"], "a_casemap");

    // GET /tests lists suites
    let (list_st, list_txt) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tests", None)
        .await
        .unwrap();
    assert_eq!(list_st, 200, "{list_txt}");
    let list_json: Value = serde_json::from_str(&list_txt).unwrap();
    let suite_wfs: Vec<&str> = list_json["suites"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["workflow"].as_str())
        .collect();
    assert!(suite_wfs.contains(&"a_casemap"), "{list_json}");
    assert!(suite_wfs.contains(&"b_shared"), "{list_json}");
    assert!(suite_wfs.contains(&"c_llm"), "{list_json}");

    // POST /tests/run with include_callers=true on b_shared executes b_shared, a_casemap, and c_llm
    let (run_st, run_txt) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tests/run",
            Some(
                json!({
                    "workflow": "b_shared",
                    "include_callers": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(run_st, 200, "{run_txt}");
    let run_json: Value = serde_json::from_str(&run_txt).unwrap();
    let targets: Vec<&str> = run_json["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(targets.contains(&"b_shared"), "{run_json}");
    assert!(targets.contains(&"a_casemap"), "{run_json}");
    assert!(targets.contains(&"c_llm"), "{run_json}");
    assert_eq!(run_json["passed"], 3, "{run_json}");
    assert_eq!(run_json["failed"], 0, "{run_json}");

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_create_workflow_preserves_unicode_filename() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows",
            Some(json!({ "name": "技术支持测试" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "{raw}");
    let body: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(body["workflow"]["file_name"], "技术支持测试.md");
    assert_eq!(body["workflow"]["name"], "技术支持测试");

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_sandbox_network_allowlist_roundtrip_and_tool_test() {
    use axum::routing::get;
    use axum::Router;
    use marklet_daemon::Json;
    use std::collections::BTreeMap;

    let app = Router::new().route(
        "/ping",
        get(|headers: axum::http::HeaderMap| async move {
            let auth = headers
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            Json(json!({ "pong": true, "hasKey": auth == "secret_abc_123" }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // Set secret used by sandbox TS tool env
    let (sec_st, sec_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/SANDBOX_API_KEY",
            Some(json!({ "value": "secret_abc_123" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(sec_st, 200, "{sec_raw}");

    // 1. Reject invalid pattern containing URL scheme
    let (bad_st, _) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/tools/sandbox-network",
            Some(json!({ "allowed_hosts": ["https://api.github.com"] }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(bad_st, 400);

    // 2. Save workspace sandbox_network allowlist and verify persistence
    let host_entry = format!("127.0.0.1:{port}");
    let (put_st, put_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/tools/sandbox-network",
            Some(
                json!({
                    "allowed_hosts": [host_entry, "*.weixin.qq.com", "*.WEIXIN.qq.com"]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(put_st, 200, "{put_raw}");
    let overview: Value = serde_json::from_str(&put_raw).unwrap();
    assert_eq!(
        overview["sandbox_allowed_hosts"],
        json!([format!("127.0.0.1:{port}"), "*.weixin.qq.com"])
    );

    let (get_st, get_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
        .await
        .unwrap();
    assert_eq!(get_st, 200, "{get_raw}");
    let fetched: Value = serde_json::from_str(&get_raw).unwrap();
    assert_eq!(
        fetched["sandbox_allowed_hosts"],
        json!([format!("127.0.0.1:{port}"), "*.weixin.qq.com"])
    );

    // 3. Create sandbox TS tool with `env` + `allowed_hosts` and execute via `/tools/{name}/test`
    let mut tool_env = BTreeMap::new();
    tool_env.insert("API_KEY".to_string(), "${SANDBOX_API_KEY}".to_string());
    let (up_st, up_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/item",
            Some(
                json!({
                    "tool": {
                        "name": "sandbox_ping_ts",
                        "type": "ts",
                        "runtime": "sandbox",
                        "description": "sandbox fetch ping",
                        "code": format!(
                            "export default async function (_input, ctx) {{\n  const r = await ctx.fetch(\"http://127.0.0.1:{port}/ping\", {{ headers: {{ \"X-Api-Key\": ctx.env.API_KEY }} }});\n  return await r.json();\n}}\n"
                        ),
                        "env": tool_env,
                        "allowed_hosts": [format!("127.0.0.1:{port}")],
                        "timeout_ms": 5000,
                        "max_output_chars": 4000,
                        "require_approval": false
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(up_st, 200, "{up_raw}");

    let (test_st, test_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/sandbox_ping_ts/test",
            Some(json!({ "args": {} }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(test_st, 200, "{test_raw}");
    let test_json: Value = serde_json::from_str(&test_raw).unwrap();
    assert_eq!(test_json["ok"], true, "{test_json}");
    let out: Value = serde_json::from_str(test_json["output"].as_str().unwrap()).unwrap();
    assert_eq!(out["pong"], true);
    assert_eq!(out["hasKey"], true);

    srv_handle.abort();
    state.shutdown().await;
}

#[tokio::test]
async fn preferences_api_persists_to_yaml_config_without_database() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    let (st0, raw0) = state
        .in_process_request("GET", "/api/v1/preferences", None)
        .await
        .unwrap();
    assert_eq!(st0, 200, "{raw0}");
    let v0: Value = serde_json::from_str(&raw0).unwrap();
    assert_eq!(v0["exists"], false);
    assert_eq!(v0["preferences"]["sessions_hide_empty"], false);

    let payload = json!({
        "language": "zh",
        "theme": "dark",
        "sessions_hide_empty": true,
        "sessions_source_filter": "schedule",
        "sessions_status_filter": "failed",
        "stats_range": "30d",
        "stats_scope": "all",
        "schedules_filter": "workflows",
        "tools_source_filter": "mcp",
        "sidebar_open": false,
        "sidebar_recent_open": false,
    });
    let (st1, raw1) = state
        .in_process_request("PUT", "/api/v1/preferences", Some(payload.to_string()))
        .await
        .unwrap();
    assert_eq!(st1, 200, "{raw1}");
    let v1: Value = serde_json::from_str(&raw1).unwrap();
    assert_eq!(v1["exists"], true);
    assert_eq!(v1["preferences"]["sessions_hide_empty"], true);
    assert_eq!(v1["preferences"]["sessions_source_filter"], "schedule");
    assert_eq!(v1["preferences"]["stats_range"], "30d");

    let prefs_path = home.path().join("config").join("preferences.yaml");
    assert!(prefs_path.exists(), "expected config/preferences.yaml on disk");
    let yaml_text = std::fs::read_to_string(&prefs_path).unwrap();
    assert!(yaml_text.contains("sessions_hide_empty: true"));
    assert!(yaml_text.contains("sessions_source_filter: schedule"));
    assert!(yaml_text.contains("stats_range: 30d"));

    state.shutdown().await;

    let state2 = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();
    let (st2, raw2) = state2
        .in_process_request("GET", "/api/v1/preferences", None)
        .await
        .unwrap();
    assert_eq!(st2, 200, "{raw2}");
    let v2: Value = serde_json::from_str(&raw2).unwrap();
    assert_eq!(v2["exists"], true);
    assert_eq!(v2["preferences"]["language"], "zh");
    assert_eq!(v2["preferences"]["sessions_hide_empty"], true);
    assert_eq!(v2["preferences"]["sessions_source_filter"], "schedule");
    assert_eq!(v2["preferences"]["schedules_filter"], "workflows");
    assert_eq!(v2["preferences"]["tools_source_filter"], "mcp");
    assert_eq!(v2["preferences"]["sidebar_open"], false);
    assert_eq!(v2["preferences"]["sidebar_recent_open"], false);

    state2.shutdown().await;
}

#[tokio::test]
async fn daemon_connections_and_workspace_config_routes_roundtrip() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // 1. Workspace time config GET/PUT + invalid timezone/week_start rejection
    let (wc0_st, wc0_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workspace-config", None)
        .await
        .unwrap();
    assert_eq!(wc0_st, 200, "{wc0_raw}");
    let wc0: Value = serde_json::from_str(&wc0_raw).unwrap();
    assert_eq!(wc0["week_start"], "monday");
    assert!(!wc0["timezone"].as_str().unwrap().is_empty());
    assert_eq!(wc0["default_token_budget"]["enabled"], true);
    assert_eq!(wc0["default_token_budget"]["max_tokens"], 2_000_000);
    assert_eq!(wc0["default_token_budget"]["max_run_tokens"], 300_000);

    // Starter workflow without explicit token_budget inherits workspace default
    let (det0_st, det0_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/after_sale_qa", None)
        .await
        .unwrap();
    assert_eq!(det0_st, 200, "{det0_raw}");
    let det0: Value = serde_json::from_str(&det0_raw).unwrap();
    assert_eq!(det0["workflow"]["token_budget_status"]["enabled"], true);
    assert_eq!(det0["workflow"]["token_budget_status"]["inherited"], true);
    assert_eq!(det0["workflow"]["token_budget_status"]["max_tokens"], 2_000_000);

    let (wc_bad_st, wc_bad_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(json!({ "timezone": "Not/A_Zone", "week_start": "friday" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(wc_bad_st, 400, "{wc_bad_raw}");
    assert!(wc_bad_raw.contains("INVALID_TIMEZONE"), "{wc_bad_raw}");

    let (wc_ok_st, wc_ok_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(
                json!({
                    "timezone": "America/New_York",
                    "week_start": "sunday",
                    "default_token_budget": {
                        "enabled": true,
                        "window": "1h",
                        "max_tokens": 500,
                        "max_run_tokens": 200
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(wc_ok_st, 200, "{wc_ok_raw}");
    let wc_ok: Value = serde_json::from_str(&wc_ok_raw).unwrap();
    assert_eq!(wc_ok["timezone"], "America/New_York");
    assert_eq!(wc_ok["week_start"], "sunday");
    assert_eq!(wc_ok["default_token_budget"]["max_tokens"], 500);
    assert_eq!(wc_ok["default_token_budget"]["max_run_tokens"], 200);

    // Seed usage exceeding workspace default 500 tokens and verify run is blocked unless workflow opts out
    let (_, create_inh_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows",
            Some(
                json!({
                    "name": "wf_ws_budget_inherit",
                    "content": "---\nname: wf_ws_budget_inherit\nmodel: mock-smart\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nSay hi\n"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    let _: Value = serde_json::from_str(&create_inh_raw).unwrap();
    let run_id_seed = format!("run_ws_seed_{}", chrono::Utc::now().timestamp_millis());
    state
        .store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: run_id_seed,
            session_id: "sess_ws_seed".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "wf_ws_budget_inherit".to_string(),
            source: "studio".to_string(),
            origin: marklet_core::engine::events::RunOrigin::from_source("studio"),
            actor: Default::default(),
            parent_trace_id: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: 400,
                completion_tokens: 200,
                total_tokens: 600,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 5,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: Some(chrono::Utc::now().to_rfc3339()),
            conversation_key: None,
            conversation_owner: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    let blocked_err = state
        .start_run(marklet_daemon::StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "wf_ws_budget_inherit".to_string(),
            input: json!({}),
            session_id: None,
            source: "http".to_string(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .expect_err("workspace default budget should block exceeded inherited workflow");
    assert!(
        blocked_err.contains("Token budget exceeded"),
        "{blocked_err}"
    );

    let (optout_st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows",
            Some(
                json!({
                    "name": "wf_ws_budget_optout",
                    "content": "---\nname: wf_ws_budget_optout\nmodel: mock-smart\ntoken_budget:\n  enabled: false\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nSay hi\n"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(optout_st, 200);
    let (optout_det_st, optout_det_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/wf_ws_budget_optout",
            None,
        )
        .await
        .unwrap();
    assert_eq!(optout_det_st, 200, "{optout_det_raw}");
    let optout_det: Value = serde_json::from_str(&optout_det_raw).unwrap();
    assert_eq!(optout_det["workflow"]["token_budget_status"]["enabled"], false);
    assert_eq!(optout_det["workflow"]["token_budget_status"]["inherited"], false);

    // Restore starter default budget so subsequent test steps aren't capped at 500
    let (restore_st, _) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(json!({ "timezone": "America/New_York", "week_start": "sunday" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(restore_st, 200);

    // 2. Connections PUT validation rejects `builtin` collision and bad names
    let (bad_conn_st, bad_conn_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/connections",
            Some(
                json!({
                    "connections": [{
                        "name": "builtin",
                        "kind": "http",
                        "base_url": "https://example.com"
                    }]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(bad_conn_st, 400, "{bad_conn_raw}");
    assert!(bad_conn_raw.contains("NAMESPACE_COLLISION"), "{bad_conn_raw}");

    // 3. POST /connections/item creates SQLite & HTTP connections and lists secret refs
    let rt = state.ensure_runtime("starter").await.unwrap();
    let db_file = std::path::Path::new(&rt.workspace.path).join("test.sqlite");
    drop(
        marklet_core::store::turso::TursoStore::open(&db_file)
            .await
            .unwrap(),
    );

    let (up1_st, up1_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/item",
            Some(
                json!({
                    "connection": {
                        "name": "app_db",
                        "kind": "sql",
                        "driver": "sqlite",
                        "url": "sqlite:test.sqlite"
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(up1_st, 200, "{up1_raw}");

    let (up2_st, up2_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/item",
            Some(
                json!({
                    "connection": {
                        "name": "ext_api",
                        "kind": "http",
                        "base_url": "http://127.0.0.1:9",
                        "headers": { "Authorization": "Bearer ${EXT_CONN_TOKEN}" }
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(up2_st, 200, "{up2_raw}");

    // GET /connections + GET /tools reflects auto-derived `ext_api.request` & `builtin.*`
    let (get_c_st, get_c_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/connections", None)
        .await
        .unwrap();
    assert_eq!(get_c_st, 200, "{get_c_raw}");
    let get_c: Value = serde_json::from_str(&get_c_raw).unwrap();
    assert_eq!(get_c["connections"].as_array().unwrap().len(), 2);

    let (_, tools_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/tools", None)
        .await
        .unwrap();
    let tools_val: Value = serde_json::from_str(&tools_raw).unwrap();
    let tool_names: Vec<_> = tools_val["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(tool_names.contains(&"ext_api.request"), "{tool_names:?}");
    assert!(tool_names.contains(&"builtin.now"), "{tool_names:?}");

    // GET /secrets surfaces ${EXT_CONN_TOKEN} from connections.yaml
    let (sec_st, sec_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    assert_eq!(sec_st, 200, "{sec_raw}");
    let sec_val: Value = serde_json::from_str(&sec_raw).unwrap();
    assert!(
        sec_val["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["key"] == "EXT_CONN_TOKEN"),
        "{sec_raw}"
    );

    // 4. POST /connections/{name}/test
    let (t1_st, t1_raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/connections/app_db/test", None)
        .await
        .unwrap();
    assert_eq!(t1_st, 200, "{t1_raw}");
    let t1_val: Value = serde_json::from_str(&t1_raw).unwrap();
    assert_eq!(t1_val["ok"], true);

    let (t_missing_st, _) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/connections/missing/test", None)
        .await
        .unwrap();
    assert_eq!(t_missing_st, 404);

    // 5. DELETE /connections/item/{name}
    let (del_st, del_raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/connections/item/ext_api",
            None,
        )
        .await
        .unwrap();
    assert_eq!(del_st, 200, "{del_raw}");
    let del_val: Value = serde_json::from_str(&del_raw).unwrap();
    assert_eq!(del_val["connections"].as_array().unwrap().len(), 1);

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_types_generate_get_and_extended_tool_test_route() {
    let tmp = tempfile::tempdir().unwrap();
    let marklet_home = tmp.path().join("home");
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home,
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // Configure an HTTP mock connection + TS tool using ctx.kv & ctx.conn & ctx.log
    let ws = state.ensure_runtime("starter").await.unwrap();
    let ws_path = std::path::Path::new(&ws.workspace.path);
    std::fs::write(
        ws_path.join("config/connections.yaml"),
        "connections:\n  - name: local_files\n    kind: files\n    root: ./docs\n",
    )
    .unwrap();
    std::fs::create_dir_all(ws_path.join("docs")).unwrap();
    std::fs::write(ws_path.join("docs/note.txt"), "hello daemon").unwrap();
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        r#"tools:
  - name: phase5b_probe
    type: ts
    description: phase 5b probe
    connections: [local_files]
    code: |
      import * as text from "marklet:std/text";
      export default async function (_input, ctx) {
        ctx.log("probe-log");
        const prev = await ctx.kv.get("hits");
        const hits = (typeof prev === "number" ? prev : 0) + 1;
        await ctx.kv.set("hits", hits, { ttl: "1h" });
        const doc = await ctx.conn("local_files").read("note.txt");
        return { hits, preview: text.escapeMarkdown(doc.content), sourceId: doc.sourceId };
      }
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. GET /api/v1/types/marklet-env.d.ts
    let (get_st, get_raw) = state
        .in_process_request("GET", "/api/v1/types/marklet-env.d.ts", None)
        .await
        .unwrap();
    assert_eq!(get_st, 200, "{get_raw}");
    let get_val: Value = serde_json::from_str(&get_raw).unwrap();
    let dts = get_val["content"].as_str().unwrap();
    assert!(dts.contains("interface MarkletCtx"), "{get_raw}");
    assert!(dts.contains(r#"declare module "marklet:std/time""#));

    // 2. POST /api/v1/workspaces/starter/types/generate writes scripts/marklet-env.d.ts
    let (gen_st, gen_raw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/types/generate", None)
        .await
        .unwrap();
    assert_eq!(gen_st, 200, "{gen_raw}");
    let gen_val: Value = serde_json::from_str(&gen_raw).unwrap();
    assert_eq!(gen_val["content"].as_str().unwrap(), dts);
    let written = std::fs::read_to_string(ws_path.join("scripts/marklet-env.d.ts")).unwrap();
    assert_eq!(written, dts);

    // 3. POST /tools/{tool_name}/test returns logs, duration_ms, connection_calls, and persists ctx.kv
    let (t1_st, t1_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/phase5b_probe/test",
            Some(r#"{"args":{}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(t1_st, 200, "{t1_raw}");
    let t1_val: Value = serde_json::from_str(&t1_raw).unwrap();
    assert_eq!(t1_val["ok"], true, "{t1_raw}");
    assert_eq!(t1_val["logs"], json!(["probe-log"]));
    assert!(t1_val["duration_ms"].as_u64().is_some());
    assert_eq!(t1_val["connection_calls"].as_array().unwrap().len(), 1);
    assert_eq!(
        t1_val["connection_calls"][0]["operation"],
        "files.read"
    );
    let out1: Value = serde_json::from_str(t1_val["output"].as_str().unwrap()).unwrap();
    assert_eq!(out1["hits"], 1);

    let (t2_st, t2_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/phase5b_probe/test",
            Some(r#"{"args":{}}"#.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(t2_st, 200, "{t2_raw}");
    let t2_val: Value = serde_json::from_str(&t2_raw).unwrap();
    let out2: Value = serde_json::from_str(t2_val["output"].as_str().unwrap()).unwrap();
    assert_eq!(out2["hits"], 2);

    state.shutdown().await;
}

#[tokio::test]
async fn phase6a_daemon_introspect_actors_runs_and_webhook_actor() {
    use marklet_core::config::connections::{
        ConnectionAccess, ConnectionConfig, ConnectionKind, SqlDriver,
    };
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::ToolConfig;
    use marklet_core::registry::connections::sql::execute_sql_tool;

    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    let starter = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_path = std::path::PathBuf::from(&starter.path);

    // Seed SQLite DB inside workspace using read_write SQL tool helper (pure Rust, zero row leaks via /introspect)
    let rw_conn = ConnectionConfig {
        name: "seed_rw".to_string(),
        kind: ConnectionKind::Sql,
        access: ConnectionAccess::ReadWrite,
        driver: Some(SqlDriver::Sqlite),
        url: Some("sqlite://analytics.sqlite".to_string()),
        require_approval_writes: None,
        allow_unapproved_delete: None,
        description: None,
        base_url: None,
        headers: Default::default(),
        allowed_methods: Vec::new(),
        max_response_bytes: None,
        timeout_ms: None,
        allowed_hosts: Vec::new(),
        max_rows: None,
        statement_timeout_ms: None,
        adhoc: None,
        root: None,
        include: Vec::new(),
        max_file_bytes: None,
        sources: Vec::new(),
        ingest_dir: None,
        embedding_model: None,
        chunk: None,
        source_file: None,
    };
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_path));
    let redactor = SecretRedactor::new();
    for sql in [
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, email TEXT NOT NULL, total_cents INTEGER NOT NULL);",
        "CREATE TABLE secrets_tbl (id INTEGER PRIMARY KEY, api_token TEXT NOT NULL);",
        "INSERT INTO orders (id, email, total_cents) VALUES (1, 'sensitive@acme.com', 9900);",
        "INSERT INTO secrets_tbl (id, api_token) VALUES (1, 'super-secret-row-val');",
    ] {
        let tcfg: ToolConfig = serde_json::from_value(json!({
            "name": "seed",
            "type": "sql",
            "description": "seed",
            "connection": "seed_rw",
            "query": sql,
        }))
        .unwrap();
        let out = execute_sql_tool(
            &tcfg,
            Some(&rw_conn),
            &json!({}),
            &ws_path,
            &resolver,
            &redactor,
        )
        .await;
        assert!(out.is_ok(), "{out:?}");
    }

    std::fs::write(
        ws_path.join("config/connections.yaml"),
        r#"connections:
  - name: analytics
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://analytics.sqlite
    max_rows: 10
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id, total_cents]
  - name: local_files
    kind: files
    access: read
    root: .
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. POST /introspect returns all user tables/columns (UI browser) with ZERO row values and excludes sqlite_*
    let (in_st, in_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/analytics/introspect",
            None,
        )
        .await
        .unwrap();
    assert_eq!(in_st, 200, "{in_raw}");
    assert!(!in_raw.contains("sensitive@acme.com"), "{in_raw}");
    assert!(!in_raw.contains("super-secret-row-val"), "{in_raw}");
    assert!(!in_raw.contains("sqlite_"), "{in_raw}");
    let in_val: Value = serde_json::from_str(&in_raw).unwrap();
    assert_eq!(in_val["dialect"], "sqlite");
    let tbl_names: Vec<&str> = in_val["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(tbl_names.contains(&"orders") && tbl_names.contains(&"secrets_tbl"), "{tbl_names:?}");

    let (non_sql_st, _) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/local_files/introspect",
            None,
        )
        .await
        .unwrap();
    assert_eq!(non_sql_st, 400);

    // 2. GET/PUT /actors
    let (ga_st, ga_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/actors", None)
        .await
        .unwrap();
    assert_eq!(ga_st, 200, "{ga_raw}");
    let (pa_st, pa_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/actors",
            Some(json!({ "groups": { "data_team": ["alice@acme.com"] } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(pa_st, 200, "{pa_raw}");
    let pa_val: Value = serde_json::from_str(&pa_raw).unwrap();
    assert_eq!(pa_val["groups"]["data_team"], json!(["alice@acme.com"]));

    // 3. Create guarded workflow with webhook actor mapping
    std::fs::write(
        ws_path.join("workflows/wh_actor_wf.md"),
        r#"---
name: wh_actor_wf
model: mock-smart
allowed_actors:
  - group:data_team
triggers:
  - type: webhook
    id: hook1
    secret: literal-wh-sec
    actor:
      id: "{{body.user}}"
      display_name: "{{body.name}}"
    input:
      msg: "{{body.msg}}"
steps:
  - id: q
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id, total_cents FROM orders"
    terminal: true
---
"#,
    )
    .unwrap();

    // 4. POST /api/v1/runs with unauthorized actor -> fails with actor_not_allowed and 0 steps
    let (r1_st, r1_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "wh_actor_wf",
                    "input": {},
                    "actor": { "kind": "user", "id": "guest" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(r1_st, 202, "{r1_raw}");
    let r1_val: Value = serde_json::from_str(&r1_raw).unwrap();
    let trc1 = r1_val["run"]["trace_id"].as_str().unwrap().to_string();
    let mut run1_detail = Value::Null;
    for _ in 0..40 {
        let (det_st, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trc1}"), None)
            .await
            .unwrap();
        if det_st == 200 {
            let det: Value = serde_json::from_str(&det_raw).unwrap();
            let d = &det["detail"];
            if d["run"]["status"].as_str().is_some_and(|s| s != "running") {
                run1_detail = d.clone();
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(run1_detail["run"]["status"], "failed", "{run1_detail}");
    assert!(
        run1_detail["run"]["error"]
            .as_str()
            .unwrap_or("")
            .starts_with("actor_not_allowed:"),
        "{run1_detail}"
    );
    assert_eq!(run1_detail["steps"].as_array().unwrap().len(), 0);

    // 5. Webhook with valid actor mapping succeeds and sets RunRecord.actor
    let mut ok_headers = axum::http::HeaderMap::new();
    ok_headers.insert("x-marklet-secret", "literal-wh-sec".parse().unwrap());
    ok_headers.insert("content-type", "application/json".parse().unwrap());
    let wh_trc = state
        .autorun
        .dispatch_trigger(
            "starter",
            "wh_actor_wf",
            "hook1",
            marklet_daemon::TriggerRequest::Webhook(marklet_daemon::WebhookPayload::from_http(
                &ok_headers,
                Default::default(),
                br#"{"user":"alice@acme.com","name":"Alice","msg":"hi"}"#,
            )),
        )
        .await
        .unwrap()
        .trace_id;
    let mut wh_detail = Value::Null;
    for _ in 0..40 {
        let (det_st, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{wh_trc}"), None)
            .await
            .unwrap();
        if det_st == 200 {
            let det: Value = serde_json::from_str(&det_raw).unwrap();
            let d = &det["detail"];
            if d["run"]["status"].as_str().is_some_and(|s| s != "running") {
                wh_detail = d.clone();
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(wh_detail["run"]["status"], "completed", "{wh_detail}");
    assert_eq!(wh_detail["run"]["actor"]["id"], "alice@acme.com");
    assert_eq!(wh_detail["run"]["actor"]["display_name"], "Alice");
    assert_eq!(wh_detail["run"]["actor"]["groups"], json!(["data_team"]));

    // 6. Webhook rendering empty actor.id returns 422 AND persists failed RunRecord (`invalid_trigger_input: ...`)
    let before_runs = state
        .store
        .list_runs(Some("starter"), None, None, 50)
        .await
        .unwrap()
        .len();
    let bad_res = state
        .autorun
        .dispatch_trigger(
            "starter",
            "wh_actor_wf",
            "hook1",
            marklet_daemon::TriggerRequest::Webhook(marklet_daemon::WebhookPayload::from_http(
                &ok_headers,
                Default::default(),
                br#"{"user":"   ","msg":"hi"}"#,
            )),
        )
        .await;
    assert!(
        matches!(bad_res, Err(marklet_daemon::AutorunError::InvalidTriggerInput(_))),
        "{bad_res:?}"
    );
    let after_runs = state
        .store
        .list_runs(Some("starter"), None, None, 50)
        .await
        .unwrap();
    assert_eq!(after_runs.len(), before_runs + 1);
    let newest = &after_runs[0];
    assert_eq!(newest.status, RunStatus::Failed);
    assert!(
        newest
            .error
            .as_deref()
            .unwrap_or("")
            .starts_with("invalid_trigger_input:"),
        "{:?}",
        newest.error
    );

    state.shutdown().await;
}

#[tokio::test]
async fn phase8a_daemon_conversations_runs_webhook_queue_full_and_reset() {
    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .unwrap();

    let ws_path = home.path().join("workspaces/starter");
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        r#"tools:
  - name: gated_echo
    type: bash
    description: Requires approval
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{msg}}"]
    parameters:
      type: object
      properties:
        msg: { type: string }
      required: ["msg"]
"#,
    )
    .unwrap();

    std::fs::write(
        ws_path.join("workflows/conv_api_wf.md"),
        r#"---
name: conv_api_wf
model: mock-smart
conversation:
  max_turns: 5
  ttl: 24h
  max_chars: 4000
triggers:
  - type: webhook
    id: hook_conv
    secret: wh-conv-secret
    conversation:
      key: "{{body.thread}}"
    input:
      msg: "{{body.msg}}"
      gate: "{{body.gate}}"
steps:
  - id: route
    type: branch
    on: "{{input.gate}}"
    cases:
      "true": echo_gated
      default: out
  - id: echo_gated
    type: tool
    tool: gated_echo
    args:
      msg: "{{input.msg}}"
    terminal: true
  - id: out
    type: end
---
## out
cur={{input.msg}} prev={{conversation.last.output.text?}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_path.join("workflows/plain_api_wf.md"),
        r#"---
name: plain_api_wf
model: mock-smart
steps:
  - id: out
    type: end
---
## out
plain
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();

    // 1. POST /api/v1/runs with conversation key on workflow lacking policy -> 422
    let (st_undecl, raw_undecl) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "plain_api_wf",
                    "input": {},
                    "conversation": { "key": "k1" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_undecl, 422, "{raw_undecl}");
    assert!(raw_undecl.contains("conversation_not_declared"), "{raw_undecl}");

    // 2. POST /api/v1/runs with whitespace conversation key -> 422
    let (st_empty, raw_empty) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "conv_api_wf",
                    "input": { "msg": "x", "gate": "false" },
                    "conversation": { "key": "   " }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_empty, 422, "{raw_empty}");
    assert!(raw_empty.contains("conversation_key_empty"), "{raw_empty}");

    // 3. POST /api/v1/runs with conversation key succeeds and stores conversation metadata & turn 1.
    let (st_r1, raw_r1) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "conv_api_wf",
                    "input": { "msg": "turn1", "gate": "false" },
                    "conversation": { "key": "api-k1" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_r1, 202, "{raw_r1}");
    let r1_val: Value = serde_json::from_str(&raw_r1).unwrap();
    let trc1 = r1_val["run"]["trace_id"].as_str().unwrap().to_string();
    assert_eq!(r1_val["run"]["conversation_key"], "api-k1");
    assert_eq!(r1_val["run"]["conversation_owner"], "conv_api_wf");

    for _ in 0..40 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trc1}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        if det["detail"]["run"]["status"] == "completed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // 4. GET conversations route returns 1 turn; webhook appends turn 2; empty webhook key -> 422 + failed RunRecord.
    let (st_get1, raw_get1) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/conv_api_wf/conversations/api-k1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_get1, 200, "{raw_get1}");
    let get1: Value = serde_json::from_str(&raw_get1).unwrap();
    assert_eq!(get1["turns"].as_array().unwrap().len(), 1);
    assert_eq!(get1["turns"][0]["input"]["msg"], "turn1");

    let mut wh_headers = axum::http::HeaderMap::new();
    wh_headers.insert("x-marklet-secret", "wh-conv-secret".parse().unwrap());
    let wh_trc = state
        .autorun
        .dispatch_trigger(
            "starter",
            "conv_api_wf",
            "hook_conv",
            marklet_daemon::TriggerRequest::Webhook(marklet_daemon::WebhookPayload::from_http(
                &wh_headers,
                Default::default(),
                br#"{"thread":"api-k1","msg":"turn2","gate":"false"}"#,
            )),
        )
        .await
        .unwrap()
        .trace_id;

    for _ in 0..40 {
        let (_, det_raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{wh_trc}"), None)
            .await
            .unwrap();
        let det: Value = serde_json::from_str(&det_raw).unwrap();
        if det["detail"]["run"]["status"] == "completed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let (st_get2, raw_get2) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/conv_api_wf/conversations/api-k1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_get2, 200, "{raw_get2}");
    let get2: Value = serde_json::from_str(&raw_get2).unwrap();
    assert_eq!(get2["turns"].as_array().unwrap().len(), 2);
    assert!(
        get2["turns"][1]["output"]["text"]
            .as_str()
            .unwrap()
            .contains("prev=cur=turn1"),
        "{get2}"
    );

    let before_wh_fail = state
        .store
        .list_runs(Some("starter"), None, None, 50)
        .await
        .unwrap()
        .len();
    let wh_empty_res = state
        .autorun
        .dispatch_trigger(
            "starter",
            "conv_api_wf",
            "hook_conv",
            marklet_daemon::TriggerRequest::Webhook(marklet_daemon::WebhookPayload::from_http(
                &wh_headers,
                Default::default(),
                br#"{"thread":"   ","msg":"bad","gate":"false"}"#,
            )),
        )
        .await;
    assert!(
        matches!(wh_empty_res, Err(marklet_daemon::AutorunError::InvalidTriggerInput(_))),
        "{wh_empty_res:?}"
    );
    let after_wh_fail = state
        .store
        .list_runs(Some("starter"), None, None, 50)
        .await
        .unwrap();
    assert_eq!(after_wh_fail.len(), before_wh_fail + 1);
    assert_eq!(after_wh_fail[0].status, RunStatus::Failed);
    assert!(
        after_wh_fail[0]
            .error
            .as_deref()
            .unwrap_or("")
            .starts_with("conversation_key_empty:"),
        "{:?}",
        after_wh_fail[0].error
    );

    // 5. Hold key `"q-cap"` with approval gate, fill queue to 20 -> verify `queued` status & stats,
    //    and verify 21st request returns HTTP 429 (`conversation_queue_full`).
    let mut rx = state.events_tx.subscribe();
    let (st_hold, raw_hold) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "conv_api_wf",
                    "input": { "msg": "hold", "gate": "true" },
                    "conversation": { "key": "q-cap" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_hold, 202, "{raw_hold}");
    let hold_trc = serde_json::from_str::<Value>(&raw_hold).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let hold_aid = loop {
        if let RunEvent::ApprovalRequested { approval, .. } = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            rx.recv(),
        )
        .await
        .unwrap()
        .unwrap()
        {
            if approval.trace_id == hold_trc {
                break approval.approval_id;
            }
        }
    };

    let mut queued_traces = Vec::new();
    for i in 2..=20 {
        let (st_q, raw_q) = state
            .in_process_request(
                "POST",
                "/api/v1/runs",
                Some(
                    json!({
                        "workspace_id": "starter",
                        "workflow_name": "conv_api_wf",
                        "input": { "msg": format!("q{i}"), "gate": "false" },
                        "conversation": { "key": "q-cap" }
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(st_q, 202, "{raw_q}");
        let qv: Value = serde_json::from_str(&raw_q).unwrap();
        assert_eq!(qv["run"]["status"], "queued", "{qv}");
        queued_traces.push(qv["run"]["trace_id"].as_str().unwrap().to_string());
    }

    let (st_stats, raw_stats) = state
        .in_process_request("GET", "/api/v1/stats", None)
        .await
        .unwrap();
    assert_eq!(st_stats, 200, "{raw_stats}");
    let stats_v: Value = serde_json::from_str(&raw_stats).unwrap();
    assert!(
        stats_v["stats"]["queued_runs"].as_u64().unwrap_or(0) >= 19,
        "{stats_v}"
    );

    let (st_429, raw_429) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "conv_api_wf",
                    "input": { "msg": "overflow", "gate": "false" },
                    "conversation": { "key": "q-cap" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_429, 429, "{raw_429}");
    assert!(raw_429.contains("conversation_queue_full"), "{raw_429}");

    let wh_429 = state
        .autorun
        .dispatch_trigger(
            "starter",
            "conv_api_wf",
            "hook_conv",
            marklet_daemon::TriggerRequest::Webhook(marklet_daemon::WebhookPayload::from_http(
                &wh_headers,
                Default::default(),
                br#"{"thread":"q-cap","msg":"overflow","gate":"false"}"#,
            )),
        )
        .await;
    assert!(
        matches!(wh_429, Err(marklet_daemon::AutorunError::ConversationQueueFull(_))),
        "{wh_429:?}"
    );

    // Cancel queued runs & reject held run cleanly.
    for qt in queued_traces {
        let _ = state
            .in_process_request("POST", &format!("/api/v1/runs/{qt}/cancel"), None)
            .await;
    }
    let _ = state
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{hold_aid}/decide"),
            Some(json!({ "approved": false, "reason": "cleanup", "decided_by": "tester" }).to_string()),
        )
        .await;

    // 6. DELETE conversation resets stored turns for "api-k1".
    let (st_del, raw_del) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/workflows/conv_api_wf/conversations/api-k1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_del, 200, "{raw_del}");
    let del_v: Value = serde_json::from_str(&raw_del).unwrap();
    assert_eq!(del_v["deleted"], 2);

    let (st_after, raw_after) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/conv_api_wf/conversations/api-k1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_after, 200, "{raw_after}");
    let after_v: Value = serde_json::from_str(&raw_after).unwrap();
    assert_eq!(after_v["turns"].as_array().unwrap().len(), 0);

    state.shutdown().await;
}

#[tokio::test]
async fn phase9a_evals_feedback_knowledge_gaps_and_remediation_api() {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let replies = Arc::new(Mutex::new(VecDeque::from(vec![
        // Turn 1: answer directly without KB search
        json!({ "content": "Hello! Ask me your policy question." }),
        // Turn 2: call kb.search, then cite [S1]
        json!({
            "tool_calls": [
                { "id": "tc1", "type": "function", "function": { "name": "kb__search", "arguments": r#"{"query":"refund"}"# } }
            ]
        }),
        json!({ "content": "Refunds are within 30 days [S1]." }),
        // Re-run via Eval case (turn2_from_run): calls kb.search + side_effect gated_tool -> cites [S1]
        json!({
            "tool_calls": [
                { "id": "tc2", "type": "function", "function": { "name": "kb__search", "arguments": r#"{"query":"refund"}"# } },
                { "id": "tc3", "type": "function", "function": { "name": "gated_note", "arguments": r#"{"note":"audit"}"# } }
            ]
        }),
        json!({ "content": "Eval answer: refunds are within 30 days [S1]." }),
        // Turn with empty retrieval -> empty signal gap
        json!({
            "tool_calls": [
                { "id": "tc4", "type": "function", "function": { "name": "kb__search", "arguments": r#"{"query":"unicorn_policy_zzz","path_prefix":"nonexistent/"}"# } }
            ]
        }),
        json!({ "content": "No policy found for unicorn_policy_zzz." }),
    ])));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_addr = listener.local_addr().unwrap();
    let q_clone = replies.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let q = q_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let req: Value = serde_json::from_str(body_str).unwrap_or_default();
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                let spec = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!({ "content": "fallback" }));
                let tool_calls = spec.get("tool_calls").and_then(|v| v.as_array()).cloned();
                let has_tool_calls = tool_calls.is_some();
                let content = spec
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let resp = if is_stream {
                    let delta = if let Some(tcs) = tool_calls {
                        json!({
                            "role": "assistant",
                            "tool_calls": tcs.into_iter().enumerate().map(|(i, tc)| json!({
                                "index": i, "id": tc["id"], "type": "function", "function": tc["function"]
                            })).collect::<Vec<_>>()
                        })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let finish_reason = if has_tool_calls { "tool_calls" } else { "stop" };
                    let c1 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": delta, "finish_reason": serde_json::Value::Null }] });
                    let c2 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }], "usage": { "prompt_tokens": 5, "completion_tokens": 5, "total_tokens": 10 } });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                } else {
                    let msg = if let Some(tcs) = tool_calls {
                        json!({ "role": "assistant", "tool_calls": tcs })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let b = json!({ "id": "c1", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": msg, "finish_reason": "stop" }], "usage": { "prompt_tokens": 5, "completion_tokens": 5, "total_tokens": 10 } }).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", b.len(), b)
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .unwrap();

    let ws_path = home.path().join("workspaces/starter");
    std::fs::create_dir_all(ws_path.join("kb")).unwrap();
    std::fs::write(
        ws_path.join("kb/refund.md"),
        "Refund policy: full refunds within 30 days.",
    )
    .unwrap();
    std::fs::write(
        ws_path.join("config/models.yaml"),
        format!(
            "default: chat\nmodels:\n  chat:\n    provider: openai_compatible\n    base_url: \"http://{llm_addr}/v1\"\n    api_key: dummy\n    model_id: chat\n"
        ),
    )
    .unwrap();
    std::fs::write(
        ws_path.join("config/connections.yaml"),
        "connections:\n  - name: kb\n    kind: knowledge\n    access: read_write\n    sources:\n      - path: ./kb\n",
    )
    .unwrap();
    let side_marker = home.path().join("gated_executed.marker");
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: gated_note
    type: bash
    require_approval: true
    description: Side effect gated tool
    command: "/bin/sh"
    args: ["-c", "touch '{}'"]
    parameters:
      type: object
      properties:
        note: {{ type: string }}
"#,
            side_marker.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_path.join("workflows/kb_chat_wf.md"),
        r#"---
name: kb_chat_wf
model: chat
conversation:
  max_turns: 5
  ttl: 24h
steps:
  - id: reply
    type: llm
    tools: ["kb.*", "gated_note"]
    citations: optional
    terminal: true
---
## reply
Prev={{conversation.last.output.text?}} Question={{input.question}}
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // Wait for Turn 1 and Turn 2 via /api/v1/runs
    let mut rx = state.events_tx.subscribe();
    async fn wait_done(
        trace_id: &str,
        rx: &mut tokio::sync::broadcast::Receiver<RunEvent>,
    ) -> marklet_core::engine::events::RunRecord {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == trace_id => break run,
                Ok(Ok(_)) => continue,
                _ => panic!("timed out waiting for {trace_id}"),
            }
        }
    }

    let (st1, raw1) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "kb_chat_wf",
                    "input": { "question": "Hello" },
                    "conversation": { "key": "c_p9" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st1, 202, "{raw1}");
    let trc1 = serde_json::from_str::<Value>(&raw1).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r1 = wait_done(&trc1, &mut rx).await;
    assert_eq!(r1.status, RunStatus::Completed, "{:?}", r1.error);

    let (st2, raw2) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "kb_chat_wf",
                    "input": { "question": "How do I get a refund?" },
                    "conversation": { "key": "c_p9" },
                    "actor": { "kind": "user", "id": "alice" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st2, 202, "{raw2}");
    let trc2 = serde_json::from_str::<Value>(&raw2).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r2 = wait_done(&trc2, &mut rx).await;
    assert_eq!(r2.status, RunStatus::Completed, "{:?}", r2.error);

    // 1. Save Turn 2 as eval case -> prefills input, actor, conversation turn 1, status=completed, citations_include
    let (st_save, raw_save) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/evals/kb_chat_wf/cases",
            Some(json!({ "run_id": trc2, "case_id": "turn2_from_run" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_save, 200, "{raw_save}");
    let saved_v: Value = serde_json::from_str(&raw_save).unwrap();
    assert_eq!(saved_v["case_id"], "turn2_from_run");
    assert_eq!(saved_v["case"]["actor"]["id"], "alice");
    assert_eq!(saved_v["case"]["conversation"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(saved_v["case"]["expect"]["status"], "completed");
    assert!(
        !saved_v["case"]["expect"]["citations_include"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{saved_v}"
    );

    // 2. GET evals, POST evals/{wf}/run, GET results
    let (st_list, raw_list) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/evals", None)
        .await
        .unwrap();
    assert_eq!(st_list, 200, "{raw_list}");
    assert_eq!(
        serde_json::from_str::<Value>(&raw_list).unwrap()["suites"][0]["workflow"],
        "kb_chat_wf"
    );

    let (st_run, raw_run) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/evals/kb_chat_wf/run",
            Some("{}".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_run, 200, "{raw_run}");
    let eval_run_v: Value = serde_json::from_str(&raw_run).unwrap();
    assert_eq!(eval_run_v["passed"], 1, "{eval_run_v}");
    assert_eq!(eval_run_v["failed"], 0, "{eval_run_v}");
    assert_eq!(
        eval_run_v["results"][0]["intercepted_calls"][0]["tool"],
        "gated_note"
    );
    assert!(!side_marker.exists(), "gated_note must be intercepted in eval");

    let (st_res, raw_res) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/evals/kb_chat_wf/results", None)
        .await
        .unwrap();
    assert_eq!(st_res, 200, "{raw_res}");
    assert_eq!(
        serde_json::from_str::<Value>(&raw_res).unwrap()["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Eval runs excluded from /api/v1/sessions and /api/v1/stats
    let (_, raw_sess) = state
        .in_process_request("GET", "/api/v1/sessions?workspace_id=starter", None)
        .await
        .unwrap();
    let sess_v: Value = serde_json::from_str(&raw_sess).unwrap();
    let runs_arr = sess_v["runs"].as_array().unwrap();
    assert!(
        runs_arr.iter().all(|r| r["origin"]["kind"] != "eval"),
        "{runs_arr:?}"
    );

    // 3. Feedback validation & multi-feedback per run
    let (st_400, _) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/runs/{trc2}/feedback"),
            Some(json!({ "rating": "neutral" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_400, 400);

    let (st_404, _) = state
        .in_process_request(
            "POST",
            "/api/v1/runs/trc_does_not_exist/feedback",
            Some(json!({ "rating": "down" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_404, 404);

    let (st_fb1, _) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/runs/{trc2}/feedback"),
            Some(json!({ "rating": "up", "source": "studio" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_fb1, 200);
    let (st_fb2, raw_fb2) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/runs/{trc2}/feedback"),
            Some(
                json!({
                    "rating": "down",
                    "correction": "Include international refund rules",
                    "source": "api"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_fb2, 200, "{raw_fb2}");
    let fb2_id = serde_json::from_str::<Value>(&raw_fb2).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st_fblist, raw_fblist) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/starter/feedback?run_id={trc2}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_fblist, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&raw_fblist).unwrap()["feedback"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 4. Knowledge gaps & KB write remediation resolving down feedback
    let (st_gaps, raw_gaps) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/knowledge-gaps", None)
        .await
        .unwrap();
    assert_eq!(st_gaps, 200, "{raw_gaps}");
    let gaps_v: Value = serde_json::from_str(&raw_gaps).unwrap();
    assert_eq!(gaps_v["total_unresolved_down"], 1);
    let gap = &gaps_v["gaps"][0];
    assert_eq!(gap["group_key"], "how do i get a refund");
    assert_eq!(gap["signals"]["down"], 1);
    let gap_key = gap["group_key"].as_str().unwrap().to_string();

    let (st_doc, raw_doc) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb/documents",
            Some(
                json!({
                    "doc_id": "intl_refunds",
                    "title": "International Refunds",
                    "content": "International refunds take 5 business days.",
                    "resolve_gap_key": gap_key,
                    "feedback_ids": [fb2_id]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_doc, 200, "{raw_doc}");

    let (_, raw_gaps_after) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/knowledge-gaps", None)
        .await
        .unwrap();
    let gaps_after: Value = serde_json::from_str(&raw_gaps_after).unwrap();
    assert_eq!(gaps_after["total_unresolved_down"], 0, "{gaps_after}");
    assert!(gaps_after["gaps"].as_array().unwrap().is_empty(), "{gaps_after}");

    // 5. Empty retrieval run creates gap, then POST .../knowledge-gaps/dismiss clears it
    let (st3, raw3) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "kb_chat_wf",
                    "input": { "question": "Unicorn policy?" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st3, 202, "{raw3}");
    let trc3 = serde_json::from_str::<Value>(&raw3).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = wait_done(&trc3, &mut rx).await;

    let (_, raw_gaps2) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/knowledge-gaps", None)
        .await
        .unwrap();
    let gaps2: Value = serde_json::from_str(&raw_gaps2).unwrap();
    assert_eq!(gaps2["gaps"].as_array().unwrap().len(), 1, "{gaps2}");
    let gk2 = gaps2["gaps"][0]["group_key"].as_str().unwrap().to_string();

    let (st_dis, raw_dis) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/knowledge-gaps/dismiss",
            Some(json!({ "gap_key": gk2 }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_dis, 200, "{raw_dis}");

    let (_, raw_gaps3) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/knowledge-gaps", None)
        .await
        .unwrap();
    assert!(
        serde_json::from_str::<Value>(&raw_gaps3).unwrap()["gaps"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{raw_gaps3}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn phase10_p2_runs_origin_isolation_and_workflow_titles() {
    use marklet_core::config::actors::Actor;
    use marklet_core::engine::events::{RunOrigin, RunRecord};
    use marklet_core::llm::TokenUsage;

    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .unwrap();

    let ws_path = home.path().join("workspaces/starter");
    std::fs::write(
        ws_path.join("workflows/titled_child.md"),
        r#"---
name: titled_child
title: 订单明细查询
steps:
  - id: step_one
    title: 返回订单结果
    type: end
---
## step_one
child:{{input.q}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws_path.join("workflows/titled_parent.md"),
        r#"---
name: titled_parent
title: 售后退款答疑
steps:
  - id: call_sub
    title: 调用子流程
    type: workflow
    workflow: titled_child
    args:
      q: "{{input.q}}"
  - id: done
    title: 输出回复
    type: end
---
## done
parent:{{steps.call_sub.output}}
"#,
    )
    .unwrap();
    state.reload_workspace("starter").await.unwrap();

    // 1. WorkflowSummary & WorkflowDetail expose Chinese `title` and step `title`s
    let (st_wfs, raw_wfs) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st_wfs, 200, "{raw_wfs}");
    let wfs_v: Value = serde_json::from_str(&raw_wfs).unwrap();
    let parent_sum = wfs_v["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "titled_parent")
        .expect("titled_parent in summary");
    assert_eq!(parent_sum["title"], "售后退款答疑");

    let (st_wfd, raw_wfd) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/workflows/titled_parent",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_wfd, 200, "{raw_wfd}");
    let wfd_v: Value = serde_json::from_str(&raw_wfd).unwrap();
    assert_eq!(wfd_v["workflow"]["title"], "售后退款答疑");
    assert_eq!(wfd_v["workflow"]["parsed"]["title"], "售后退款答疑");
    assert_eq!(
        wfd_v["workflow"]["parsed"]["steps"][0]["title"],
        "调用子流程"
    );

    // 2. POST /api/v1/runs without session_id (optional) with manual & debug origins
    let (st_man, raw_man) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "titled_child",
                    "source": "studio",
                    "input": { "q": "manual-q" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_man, 202, "{raw_man}");
    let trc_manual = serde_json::from_str::<Value>(&raw_man).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st_dbg, raw_dbg) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": "starter",
                    "workflow_name": "titled_parent",
                    "origin": "debug",
                    "input": { "q": "debug-q" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_dbg, 202, "{raw_dbg}");
    let dbg_resp: Value = serde_json::from_str(&raw_dbg).unwrap();
    assert_eq!(dbg_resp["run"]["origin"]["kind"], "debug");
    let trc_debug = dbg_resp["run"]["trace_id"].as_str().unwrap().to_string();

    for tid in [&trc_manual, &trc_debug] {
        let mut done = false;
        for _ in 0..50 {
            let (_, d_raw) = state
                .in_process_request("GET", &format!("/api/v1/runs/{tid}"), None)
                .await
                .unwrap();
            let d: Value = serde_json::from_str(&d_raw).unwrap();
            if d["detail"]["run"]["status"] == "completed" {
                done = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(done, "run {tid} did not complete");
    }

    // Seed schedule (with workflow_call child) and eval (with workflow_call child)
    let now = chrono::Utc::now();
    let mk_seeded = |trace_id: &str,
                     wf: &str,
                     source: &str,
                     origin_kind: &str,
                     parent: Option<&str>,
                     tokens: u64,
                     ago_secs: i64| RunRecord {
        trace_id: trace_id.to_string(),
        session_id: format!("sess_{}", parent.unwrap_or(trace_id)),
        workspace_id: "starter".to_string(),
        workspace_name: "Starter Workspace".to_string(),
        workflow_name: wf.to_string(),
        source: source.to_string(),
        origin: RunOrigin::new(origin_kind, None),
        actor: Actor::local(),
        parent_trace_id: parent.map(str::to_string),
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Completed,
        input_json: json!({ "q": trace_id }),
        final_output: Some("ok".to_string()),
        error: None,
        total_tokens: TokenUsage {
            prompt_tokens: tokens / 2,
            completion_tokens: tokens - tokens / 2,
            total_tokens: tokens,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: false,
        },
        latency_ms: 15,
        started_at: (now - chrono::Duration::seconds(ago_secs)).to_rfc3339(),
        finished_at: Some((now - chrono::Duration::seconds(ago_secs)).to_rfc3339()),
        recovery_events: Vec::new(),
    };
    state
        .store
        .insert_run(&mk_seeded(
            "trc_sched_root",
            "titled_parent",
            "schedule",
            "schedule",
            None,
            100,
            30,
        ))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_seeded(
            "trc_sched_child",
            "titled_child",
            "subworkflow:titled_parent",
            "workflow_call",
            Some("trc_sched_root"),
            40,
            29,
        ))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_seeded(
            "trc_eval_root",
            "titled_parent",
            "eval",
            "eval",
            None,
            500,
            20,
        ))
        .await
        .unwrap();
    state
        .store
        .insert_run(&mk_seeded(
            "trc_eval_child",
            "titled_child",
            "subworkflow:titled_parent",
            "workflow_call",
            Some("trc_eval_root"),
            200,
            19,
        ))
        .await
        .unwrap();

    // 3. Default GET /api/v1/runs and GET /api/v1/sessions return ONLY top-level manual + schedule
    for endpoint in [
        "/api/v1/runs?workspace_id=starter",
        "/api/v1/sessions?workspace_id=starter",
    ] {
        let (st, raw) = state.in_process_request("GET", endpoint, None).await.unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        let ids: Vec<&str> = v["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["trace_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 2, "{endpoint}: {ids:?}");
        assert!(ids.contains(&trc_manual.as_str()));
        assert!(ids.contains(&"trc_sched_root"));
    }

    // 4. origin=schedule returns only schedule parent root (not workflow_call child)
    let (st_so, raw_so) = state
        .in_process_request("GET", "/api/v1/runs?workspace_id=starter&origin=schedule", None)
        .await
        .unwrap();
    assert_eq!(st_so, 200);
    let sched_ids: Vec<String> = serde_json::from_str::<Value>(&raw_so).unwrap()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(sched_ids, vec!["trc_sched_root"]);

    // Filter by workflow name & search by workflow Chinese display title
    let (st_wf_filter, raw_wf_filter) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&workflow=titled_parent",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_wf_filter, 200, "{raw_wf_filter}");
    let wf_filter_ids: Vec<String> = serde_json::from_str::<Value>(&raw_wf_filter).unwrap()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(wf_filter_ids, vec!["trc_sched_root"]);

    let (st_title_q, raw_title_q) = state
        .in_process_request(
            "GET",
            "/api/v1/sessions?workspace_id=starter&q=%E5%94%AE%E5%90%8E%E9%80%80%E6%AC%BE",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_title_q, 200, "{raw_title_q}");
    let title_q_val: Value = serde_json::from_str(&raw_title_q).unwrap();
    let title_q_ids: Vec<String> = title_q_val["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(title_q_ids, vec!["trc_sched_root"]);
    assert_eq!(title_q_val["sessions"].as_array().unwrap().len(), 1, "{title_q_val}");

    // Comma-separated origin filter
    let (_, raw_multi) = state
        .in_process_request(
            "GET",
            "/api/v1/runs?workspace_id=starter&origin=manual,schedule",
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&raw_multi).unwrap()["runs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 5. origin=debug and include_debug=true surface debug root
    let (_, raw_do) = state
        .in_process_request("GET", "/api/v1/runs?workspace_id=starter&origin=debug", None)
        .await
        .unwrap();
    let dbg_ids: Vec<String> = serde_json::from_str::<Value>(&raw_do).unwrap()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(dbg_ids, vec![trc_debug.clone()]);

    let (_, raw_idbg) = state
        .in_process_request(
            "GET",
            "/api/v1/runs?workspace_id=starter&include_debug=true",
            None,
        )
        .await
        .unwrap();
    let idbg_ids: Vec<String> = serde_json::from_str::<Value>(&raw_idbg).unwrap()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(idbg_ids.len(), 3, "{idbg_ids:?}");
    assert!(idbg_ids.contains(&trc_debug));

    // top_level=false includes schedule's workflow_call child, still excludes debug/eval & their children
    let (_, raw_flat) = state
        .in_process_request(
            "GET",
            "/api/v1/runs?workspace_id=starter&top_level=false",
            None,
        )
        .await
        .unwrap();
    let flat_ids: Vec<String> = serde_json::from_str::<Value>(&raw_flat).unwrap()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["trace_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(flat_ids.len(), 3, "{flat_ids:?}");
    assert!(flat_ids.contains(&"trc_sched_child".to_string()));

    // 6. RunDetail populates child_runs while keeping sibling_runs
    let (st_det, raw_det) = state
        .in_process_request("GET", "/api/v1/runs/trc_sched_root", None)
        .await
        .unwrap();
    assert_eq!(st_det, 200);
    let det_v: Value = serde_json::from_str(&raw_det).unwrap();
    assert_eq!(
        det_v["detail"]["child_runs"][0]["trace_id"],
        "trc_sched_child"
    );
    assert_eq!(
        det_v["detail"]["child_runs"][0]["origin"]["kind"],
        "workflow_call"
    );
    assert!(!det_v["detail"]["sibling_runs"].as_array().unwrap().is_empty());

    // 7. GET /api/v1/stats excludes debug, eval, and their workflow_call descendants
    let (st_stats, raw_stats) = state
        .in_process_request("GET", "/api/v1/stats?range=7d&workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_stats, 200, "{raw_stats}");
    let stats_v: Value = serde_json::from_str(&raw_stats).unwrap();
    // manual (1) + trc_sched_root (1) + trc_sched_child (1) = 3; debug & eval trees excluded
    assert_eq!(stats_v["stats"]["total_runs"], 3, "{stats_v}");
    assert_eq!(stats_v["stats"]["tokens"]["total_tokens"], 140, "{stats_v}");

    // 8. Negative feedback on debug/eval runs does not pollute /api/v1/workspaces/starter/knowledge-gaps
    for isolated_tid in [&trc_debug, "trc_eval_root", "trc_eval_child"] {
        let (st_fb, _) = state
            .in_process_request(
                "POST",
                &format!("/api/v1/runs/{isolated_tid}/feedback"),
                Some(json!({ "rating": "down", "correction": "ignore me", "source": "studio" }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st_fb, 200);
    }
    let (st_gaps, raw_gaps) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/knowledge-gaps", None)
        .await
        .unwrap();
    assert_eq!(st_gaps, 200);
    let gaps_v: Value = serde_json::from_str(&raw_gaps).unwrap();
    assert_eq!(gaps_v["total_unresolved_down"], 0, "{gaps_v}");
    assert!(gaps_v["gaps"].as_array().unwrap().is_empty(), "{gaps_v}");

    state.shutdown().await;
}

#[tokio::test]
async fn storage_retention_pruning_skip_empty_jsonl_and_vacuum() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. Create empty_patrol (0 tokens) and alert_patrol (LLM >0 tokens) in starter workspace
    let empty_wf = json!({
        "name": "empty_patrol",
        "content": "---\nname: empty_patrol\nmodel: mock-smart\nsteps:\n  - id: done\n    type: end\n---\n\n## done\nok\n"
    })
    .to_string();
    let (st_ew, raw_ew) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(empty_wf))
        .await
        .unwrap();
    assert_eq!(st_ew, 200, "create empty_patrol failed: {raw_ew}");

    let alert_wf = json!({
        "name": "alert_patrol",
        "content": "---\nname: alert_patrol\nmodel: mock-smart\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\n\n## answer\nInspect alert {{input.msg}}\n"
    })
    .to_string();
    let (st_aw, raw_aw) = state
        .in_process_request("POST", "/api/v1/workspaces/starter/workflows", Some(alert_wf))
        .await
        .unwrap();
    assert_eq!(st_aw, 200, "create alert_patrol failed: {raw_aw}");

    let poll_completed = |tid: String| {
        let state_c = state.clone();
        async move {
            for _ in 0..60 {
                let (_, det_raw) = state_c
                    .in_process_request("GET", &format!("/api/v1/runs/{tid}"), None)
                    .await
                    .unwrap();
                let det: Value = serde_json::from_str(&det_raw).unwrap();
                if det["detail"]["run"]["status"] == "completed" {
                    return det;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            panic!("run {tid} did not complete in time");
        }
    };

    // 2. Execute empty_patrol 2 times as schedule -> must succeed with 0 tokens and write NO JSONL logs
    for idx in 0..2 {
        let run_req = json!({
            "workspace_id": "starter",
            "workflow_name": "empty_patrol",
            "source": "schedule",
            "origin": { "kind": "schedule", "trigger_id": "empty_patrol" },
            "input": { "tick": idx }
        })
        .to_string();
        let (st, raw) = state
            .in_process_request("POST", "/api/v1/runs", Some(run_req))
            .await
            .unwrap();
        assert_eq!(st, 202, "{raw}");
        let tid = serde_json::from_str::<Value>(&raw).unwrap()["run"]["trace_id"]
            .as_str()
            .unwrap()
            .to_string();
        let det = poll_completed(tid).await;
        assert_eq!(det["detail"]["run"]["total_tokens"]["total_tokens"], 0);
    }

    // Seed 2 older (30h ago) empty patrols on empty_patrol and 1 older (30h ago) >0-token patrol on alert_patrol
    let now = chrono::Utc::now();
    for (tid, wf, tokens) in [
        ("trc_seed_ep_old_1", "empty_patrol", 0u64),
        ("trc_seed_ep_old_2", "empty_patrol", 0u64),
        ("trc_seed_alert_old", "alert_patrol", 25u64),
    ] {
        let started = (now - chrono::Duration::hours(30)).to_rfc3339();
        let finished = (now - chrono::Duration::hours(30) + chrono::Duration::seconds(1)).to_rfc3339();
        let run = marklet_core::engine::events::RunRecord {
            trace_id: tid.to_string(),
            session_id: format!("sess_{tid}"),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: wf.to_string(),
            source: "schedule".to_string(),
            origin: marklet_core::engine::events::RunOrigin::new(
                "schedule",
                Some(wf.to_string()),
            ),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "seeded": tid }),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: tokens,
                completion_tokens: 0,
                total_tokens: tokens,
                ..Default::default()
            },
            latency_ms: 5,
            started_at: started.clone(),
            finished_at: Some(finished.clone()),
            recovery_events: Vec::new(),
        };
        let mut step = marklet_core::engine::events::StepExecutionRecord {
            id: 0,
            trace_id: tid.to_string(),
            step_index: 0,
            step_id: "done".to_string(),
            step_type: "end".to_string(),
            status: RunStatus::Completed,
            model: None,
            input_summary: "in".to_string(),
            output_text: "ok".to_string(),
            output_json: None,
            tool_calls: Vec::new(),
            citations: Vec::new(),
            branch_decision: None,
            token_usage: marklet_core::llm::TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 2,
            error: None,
            started_at: started,
            finished_at: Some(finished),
            parallel_group: None,
        };
        state.store.insert_run(&run).await.unwrap();
        step.id = state.store.insert_step(&step).await.unwrap();
        state.store.finish_step(&step).await.unwrap();
        state.store.finish_run(&run).await.unwrap();
    }

    let starter_ws = state
        .store
        .list_workspaces()
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == "starter")
        .expect("starter workspace");
    let logs_dir = std::path::PathBuf::from(&starter_ws.path).join("logs");
    let (empty_log_files, _) =
        marklet_core::store::trace_jsonl::workspace_trace_logs_usage(std::path::Path::new(
            &starter_ws.path,
        ));
    assert_eq!(
        empty_log_files, 0,
        "empty scheduled patrols should skip writing traces-*.jsonl"
    );

    // 3. Execute alert_patrol once as schedule -> consumes >0 tokens and DOES write traces-*.jsonl
    let alert_req = json!({
        "workspace_id": "starter",
        "workflow_name": "alert_patrol",
        "source": "schedule",
        "origin": { "kind": "schedule", "trigger_id": "alert_patrol" },
        "input": { "msg": "cpu high" }
    })
    .to_string();
    let (st_al, raw_al) = state
        .in_process_request("POST", "/api/v1/runs", Some(alert_req))
        .await
        .unwrap();
    assert_eq!(st_al, 202, "{raw_al}");
    let alert_tid = serde_json::from_str::<Value>(&raw_al).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let alert_det = poll_completed(alert_tid).await;
    assert!(
        alert_det["detail"]["run"]["total_tokens"]["total_tokens"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "alert_patrol should consume >0 tokens: {alert_det}"
    );

    let (after_alert_files, _) =
        marklet_core::store::trace_jsonl::workspace_trace_logs_usage(std::path::Path::new(
            &starter_ws.path,
        ));
    assert_eq!(
        after_alert_files, 1,
        "non-empty scheduled patrol should flush traces-*.jsonl"
    );

    // 4. Plant an expired JSONL file and verify GET /api/v1/storage
    std::fs::create_dir_all(&logs_dir).unwrap();
    let expired_log = logs_dir.join("traces-2020-01-01.jsonl");
    std::fs::write(&expired_log, b"{\"expired\":true}\n").unwrap();

    let (st_stor1, raw_stor1) = state
        .in_process_request("GET", "/api/v1/storage", None)
        .await
        .unwrap();
    assert_eq!(st_stor1, 200, "{raw_stor1}");
    let stor1: Value = serde_json::from_str(&raw_stor1).unwrap();
    assert_eq!(stor1["storage"]["runs_count"], 6, "{stor1}");
    assert_eq!(stor1["storage"]["empty_patrol_runs_count"], 4, "{stor1}");
    assert_eq!(stor1["storage"]["trace_log_files"], 2, "{stor1}");

    // 5. Verify default 24h retention and round-trip PUT /api/v1/preferences
    let (st_pref, raw_pref) = state
        .in_process_request("GET", "/api/v1/preferences", None)
        .await
        .unwrap();
    assert_eq!(st_pref, 200, "{raw_pref}");
    let mut prefs_val = serde_json::from_str::<Value>(&raw_pref).unwrap()["preferences"].clone();
    assert_eq!(
        prefs_val["retention"]["empty_patrol_retention_hours"], 2,
        "{prefs_val}"
    );
    prefs_val["retention"]["empty_patrol_retention_hours"] = json!(24);
    prefs_val["retention"]["trace_log_retention_days"] = json!(7);

    let (st_save_pref, raw_save_pref) = state
        .in_process_request("PUT", "/api/v1/preferences", Some(prefs_val.to_string()))
        .await
        .unwrap();
    assert_eq!(st_save_pref, 200, "{raw_save_pref}");

    // 6. POST /api/v1/storage/cleanup with vacuum: true compacts DB & prunes >24h empty patrols + expired log
    let (st_clean, raw_clean) = state
        .in_process_request(
            "POST",
            "/api/v1/storage/cleanup",
            Some(json!({ "vacuum": true }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_clean, 200, "{raw_clean}");
    let clean_v: Value = serde_json::from_str(&raw_clean).unwrap();
    assert_eq!(clean_v["result"]["vacuumed"], true, "{clean_v}");
    assert_eq!(
        clean_v["result"]["storage"]["empty_patrol_runs_count"], 2,
        "{clean_v}"
    );
    assert_eq!(clean_v["result"]["storage"]["runs_count"], 4, "{clean_v}");
    assert_eq!(
        clean_v["result"]["storage"]["trace_log_files"], 1,
        "{clean_v}"
    );
    assert!(!expired_log.exists());

    state.shutdown().await;
}

#[tokio::test]
async fn kv_cache_inheritance_override_preservation_and_test_connection() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. Default workspace-config inherits global local KV cache
    let (st0, raw0) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workspace-config", None)
        .await
        .unwrap();
    assert_eq!(st0, 200, "{raw0}");
    let v0: Value = serde_json::from_str(&raw0).unwrap();
    assert_eq!(v0["kv_cache"]["backend"], "local", "{v0}");
    assert_eq!(v0["kv_cache"]["inherited"], true, "{v0}");

    // 2. Update global preferences KV cache -> starter workspace inherits it & secret ref is discovered
    let (st_pref, raw_pref) = state
        .in_process_request(
            "PUT",
            "/api/v1/preferences",
            Some(
                json!({
                    "kv_cache": {
                        "backend": "redis",
                        "redis_url": "${KV_REDIS_SECRET}",
                        "key_prefix": "acme",
                        "timeout_ms": 2200,
                        "fallback": "local"
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_pref, 200, "{raw_pref}");

    let (st1, raw1) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workspace-config", None)
        .await
        .unwrap();
    assert_eq!(st1, 200, "{raw1}");
    let v1: Value = serde_json::from_str(&raw1).unwrap();
    assert_eq!(v1["kv_cache"]["backend"], "redis", "{v1}");
    assert_eq!(v1["kv_cache"]["redis_url"], "${KV_REDIS_SECRET}", "{v1}");
    assert_eq!(v1["kv_cache"]["key_prefix"], "acme", "{v1}");
    assert_eq!(v1["kv_cache"]["timeout_ms"], 2200, "{v1}");
    assert_eq!(v1["kv_cache"]["fallback"], "local", "{v1}");
    assert_eq!(v1["kv_cache"]["inherited"], true, "{v1}");

    let (st_sec, raw_sec) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    assert_eq!(st_sec, 200, "{raw_sec}");
    assert!(raw_sec.contains("KV_REDIS_SECRET"), "{raw_sec}");

    // 3. Workspace override to local -> inherited == false, preserved on partial timezone-only PUT
    let (st2, raw2) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(json!({ "kv_cache": { "mode": "local" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st2, 200, "{raw2}");
    let v2: Value = serde_json::from_str(&raw2).unwrap();
    assert_eq!(v2["kv_cache"]["backend"], "local", "{v2}");
    assert_eq!(v2["kv_cache"]["inherited"], false, "{v2}");

    let (st3, raw3) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(json!({ "timezone": "Asia/Tokyo" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st3, 200, "{raw3}");
    let v3: Value = serde_json::from_str(&raw3).unwrap();
    assert_eq!(v3["timezone"], "Asia/Tokyo", "{v3}");
    assert_eq!(v3["kv_cache"]["backend"], "local", "{v3}");
    assert_eq!(v3["kv_cache"]["inherited"], false, "{v3}");

    // 4. Reset workspace back to inherit -> global redis takes over again
    let (st4, raw4) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(json!({ "kv_cache": { "mode": "inherit" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st4, 200, "{raw4}");
    let v4: Value = serde_json::from_str(&raw4).unwrap();
    assert_eq!(v4["kv_cache"]["backend"], "redis", "{v4}");
    assert_eq!(v4["kv_cache"]["inherited"], true, "{v4}");

    // 5. POST /api/v1/kv-cache/test validates local & failed redis connectivity safely
    let (st_test_local, raw_test_local) = state
        .in_process_request(
            "POST",
            "/api/v1/kv-cache/test",
            Some(json!({ "backend": "local" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_test_local, 200, "{raw_test_local}");
    let tl: Value = serde_json::from_str(&raw_test_local).unwrap();
    assert_eq!(tl["ok"], true, "{tl}");

    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let (st_test_err, raw_test_err) = state
        .in_process_request(
            "POST",
            "/api/v1/kv-cache/test",
            Some(
                json!({
                    "workspace_id": "starter",
                    "backend": "redis",
                    "redis_url": format!("redis://:secret_pw@127.0.0.1:{dead_port}/0"),
                    "timeout_ms": 200
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_test_err, 200, "{raw_test_err}");
    let te: Value = serde_json::from_str(&raw_test_err).unwrap();
    assert_eq!(te["ok"], false, "{te}");
    assert!(!raw_test_err.contains("secret_pw"), "{te}");

    state.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_panels_crud_mount_events_workflow_origin_and_dispose() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let ws_dir = std::path::PathBuf::from(
        state
            .store
            .list_workspaces()
            .await
            .unwrap()
            .into_iter()
            .find(|w| w.id == "starter")
            .unwrap()
            .path,
    );
    std::fs::write(
        ws_dir.join("workflows/panel_target.md"),
        r#"---
name: panel_target
description: Triggered from a workspace panel
steps:
  - id: finish
    type: end
---
## finish
{"from_panel": "{{input.topic}}"}
"#,
    )
    .unwrap();

    // 1. Initially starter workspace has 0 panels
    let (st0, raw0) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels", None)
        .await
        .unwrap();
    assert_eq!(st0, 200, "{raw0}");
    let v0: Value = serde_json::from_str(&raw0).unwrap();
    assert_eq!(v0["panels"].as_array().unwrap().len(), 0, "{v0}");

    // 2. Scaffold starter panel via POST /panels
    let (st_c, raw_c) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels",
            Some(json!({ "name": "ops", "title": "Ops Companion" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_c, 201, "{raw_c}");
    assert!(ws_dir.join("panels/ops.tsx").exists());
    assert!(ws_dir.join("panels/marklet-panel.d.ts").exists());

    // 3. Save custom TSX that sets shared workspace KV and triggers a workflow run
    let custom_tsx = r#"import { signal, Text, View } from "nsh";
import { Button } from "marklet:ui";

export const panel = {
  title: "Ops Companion",
  icon: "panel-right",
  order: 1,
};

export default function OpsPanel(ctx: PanelCtx) {
  const trace = signal<string>("none");
  return (
    <View>
      <Text testID="ops-trace">{trace()}</Text>
      <Button
        testID="ops-run-btn"
        label="Trigger WF"
        onPress={async () => {
          const started = await ctx.workflows.run("panel_target", { topic: "health" });
          trace.set(started.traceId);
          ctx.workbench.openRun(started.traceId);
        }}
      />
    </View>
  );
}
"#;
    let (st_put, raw_put) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/panels/ops/source",
            Some(json!({ "content": custom_tsx }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_put, 200, "{raw_put}");

    // 4. Mount and trigger event -> verify Run created with origin.kind="manual" & origin.trigger_id="panel:ops"
    let (st_m, raw_m) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/ops/mount",
            Some(json!({ "workbench": { "active_section": "overview" }, "paused": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_m, 200, "{raw_m}");
    let vm: Value = serde_json::from_str(&raw_m).unwrap();
    let cb_id = vm["snapshot"]["root"]["children"][1]["props"]["onPress"]["__cb"]
        .as_str()
        .expect("onPress cb handle")
        .to_string();

    let (st_ev, raw_ev) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/ops/event",
            Some(json!({ "handler_id": cb_id }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_ev, 200, "{raw_ev}");
    let ev_v: Value = serde_json::from_str(&raw_ev).unwrap();

    let mut all_navs: Vec<Value> = ev_v["snapshot"]["nav_commands"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut triggered_trace = ev_v["snapshot"]["root"]["children"][0]["children"][0]["text"]
        .as_str()
        .filter(|s| s.starts_with("trc_"))
        .map(str::to_string);

    if triggered_trace.is_none() || all_navs.is_empty() {
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            let (_st_s, raw_s) = state
                .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
                .await
                .unwrap();
            let vs: Value = serde_json::from_str(&raw_s).unwrap();
            if let Some(arr) = vs["snapshot"]["nav_commands"].as_array() {
                all_navs.extend(arr.iter().cloned());
            }
            if triggered_trace.is_none() {
                triggered_trace = vs["snapshot"]["root"]["children"][0]["children"][0]["text"]
                    .as_str()
                    .filter(|s| s.starts_with("trc_"))
                    .map(str::to_string);
            }
            if triggered_trace.is_some() && !all_navs.is_empty() {
                break;
            }
        }
    }

    let trace_id = triggered_trace.expect("panel workflow run traceId");
    assert_eq!(all_navs.len(), 1, "{all_navs:?}");
    assert_eq!(all_navs[0]["kind"], "open_run", "{all_navs:?}");
    assert_eq!(all_navs[0]["trace_id"], trace_id, "{all_navs:?}");

    // Confirm once-only delivery: a subsequent snapshot poll has no duplicate nav_commands
    let (_st_s2, raw_s2) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
        .await
        .unwrap();
    let vs2: Value = serde_json::from_str(&raw_s2).unwrap();
    assert!(
        vs2["snapshot"]["nav_commands"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "{vs2}"
    );

    let (st_run, raw_run) = state
        .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
        .await
        .unwrap();
    assert_eq!(st_run, 200, "{raw_run}");
    let run_v: Value = serde_json::from_str(&raw_run).unwrap();
    assert_eq!(run_v["detail"]["run"]["origin"]["kind"], "manual", "{run_v}");
    assert_eq!(
        run_v["detail"]["run"]["origin"]["trigger_id"],
        "panel:ops",
        "{run_v}"
    );

    // 5. Dispose & delete panel
    let (st_disp, raw_disp) = state
        .in_process_request("POST", "/api/v1/panels/dispose", Some("{}".to_string()))
        .await
        .unwrap();
    assert_eq!(st_disp, 200, "{raw_disp}");
    let disp_v: Value = serde_json::from_str(&raw_disp).unwrap();
    assert_eq!(disp_v["disposed"], 1, "{disp_v}");

    let (st_del, _) = state
        .in_process_request("DELETE", "/api/v1/workspaces/starter/panels/ops", None)
        .await
        .unwrap();
    assert_eq!(st_del, 200);
    assert!(!ws_dir.join("panels/ops.tsx").exists());

    state.shutdown().await;
}

#[tokio::test]
async fn networks_crud_live_test_and_schedule_gating() {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = DaemonConfig::default();
    cfg.marklet_home = home.path().to_path_buf();
    let state = DaemonState::initialize(cfg).await.unwrap();

    // 1. Write two scheduled workflows gated by `office` (`every 10s` and `cron * * * * *`)
    let interval_md = r#"---
name: office_interval
model: mock-smart
schedule:
  every: "10s"
  enabled: true
  network: office
---
Interval office check.
"#;
    let cron_md = r#"---
name: office_cron
model: mock-smart
schedule:
  cron: "* * * * *"
  enabled: true
  network: office
---
Cron office check.
"#;
    for (wf_name, md) in [("office_interval", interval_md), ("office_cron", cron_md)] {
        let (st, raw) = state
            .in_process_request(
                "PUT",
                &format!("/api/v1/workspaces/starter/workflows/{wf_name}"),
                Some(serde_json::json!({ "content": md }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
    }

    // 2. While `office` is unconfigured, `list_schedules` reports `unconfigured` and workflow detail emits Warning
    let detail = state
        .get_workflow_detail("starter", "office_interval")
        .await
        .unwrap();
    assert!(
        detail
            .diagnostics
            .iter()
            .any(|d| d.code == "UNKNOWN_SCHEDULE_NETWORK"),
        "expected UNKNOWN_SCHEDULE_NETWORK warning: {:?}",
        detail.diagnostics
    );

    let (st_sched0, raw_sched0) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_sched0, 200, "{raw_sched0}");
    let v_sched0: Value = serde_json::from_str(&raw_sched0).unwrap();
    let s0 = v_sched0["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "office_interval")
        .unwrap();
    assert_eq!(s0["network_status"], "unconfigured", "{s0}");
    assert_eq!(s0["unconfigured_networks"], json!(["office"]), "{s0}");

    // 3. Configure `office` with an unreachable closed port -> `waiting`, and test scheduler skips without updating interval fire
    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);

    let (st_up1, raw_up1) = state
        .in_process_request(
            "PUT",
            "/api/v1/networks/item",
            Some(
                json!({
                    "name": "office",
                    "label": "Office LAN",
                    "cidrs": [],
                    "probes": [format!("tcp://127.0.0.1:{closed_port}")],
                    "exclude_vpn": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_up1, 200, "{raw_up1}");
    let up1_v: Value = serde_json::from_str(&raw_up1).unwrap();
    let office_item = up1_v["networks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "office")
        .unwrap();
    assert_eq!(office_item["status"]["matched"], false, "{office_item}");
    assert!(
        office_item["referenced_by"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r.as_str().unwrap_or("").contains("office_interval")),
        "{office_item}"
    );

    let (st_sched1, raw_sched1) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_sched1, 200, "{raw_sched1}");
    let v_sched1: Value = serde_json::from_str(&raw_sched1).unwrap();
    let s1 = v_sched1["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "office_interval")
        .unwrap();
    assert_eq!(s1["network_status"], "waiting", "{s1}");

    // Scheduler tick while waiting: seed interval 30s overdue in `schedule_rule_state`; neither interval nor cron should launch
    let fixed_now = chrono::Local::now();
    let overdue_utc = (fixed_now.with_timezone(&chrono::Utc) - chrono::Duration::seconds(30)).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "office_interval", "r0:every:10s", &overdue_utc)
        .await
        .unwrap();
    state.autorun.tick_at(fixed_now).await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    assert!(
        state
            .store
            .latest_run_for_workflow("starter", "office_interval")
            .await
            .unwrap()
            .is_none(),
        "overdue interval run must wait until office network matches"
    );
    assert!(
        state
            .store
            .latest_run_for_workflow("starter", "office_cron")
            .await
            .unwrap()
            .is_none(),
        "cron run must skip when office network does not match"
    );
    // Cron minute was marked as skipped in `schedule_rule_state`; interval timestamp was left overdue for immediate catch-up
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "office_interval", "r0:every:10s")
            .await
            .unwrap(),
        Some(overdue_utc)
    );
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "office_cron", "r0:cron:* * * * *")
            .await
            .unwrap()
            .is_some(),
        "cron minute should be recorded in schedule_rule_state when skipped"
    );

    // 4. Bring up a real local TCP listener & update `office` -> `matched`
    let open_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open_port = open_listener.local_addr().unwrap().port();
    let accept_handle = std::thread::spawn(move || {
        for _ in 0..8 {
            if let Ok((_sock, _)) = open_listener.accept() {}
        }
    });

    let (st_up2, raw_up2) = state
        .in_process_request(
            "PUT",
            "/api/v1/networks/item",
            Some(
                json!({
                    "previous_name": "office",
                    "name": "office",
                    "label": "Office LAN",
                    "cidrs": [],
                    "probes": [format!("tcp://127.0.0.1:{open_port}")],
                    "exclude_vpn": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_up2, 200, "{raw_up2}");

    let (st_test, raw_test) = state
        .in_process_request(
            "POST",
            "/api/v1/networks/test",
            Some(json!({ "name": "office" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_test, 200, "{raw_test}");
    let test_v: Value = serde_json::from_str(&raw_test).unwrap();
    assert_eq!(test_v["matched"], true, "{test_v}");

    let (st_sched2, raw_sched2) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_sched2, 200, "{raw_sched2}");
    let v_sched2: Value = serde_json::from_str(&raw_sched2).unwrap();
    let s2 = v_sched2["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "office_interval")
        .unwrap();
    assert_eq!(s2["network_status"], "matched", "{s2}");
    assert_eq!(s2["matched_network"], "office", "{s2}");

    // Scheduler tick after network recovery: overdue `every` catches up immediately; missed `cron` minute does not
    state.autorun.tick_at(fixed_now).await;
    let mut caught_up = false;
    for _ in 0..20 {
        if state
            .store
            .latest_run_for_workflow("starter", "office_interval")
            .await
            .unwrap()
            .is_some()
        {
            caught_up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(caught_up, "overdue interval schedule should catch up immediately upon network recovery");
    assert!(
        state
            .store
            .latest_run_for_workflow("starter", "office_cron")
            .await
            .unwrap()
            .is_none(),
        "skipped cron minute should not retroactively run in the same minute"
    );

    // 5. Toggling schedule enabled preserves `network: office`
    let toggled_off = state
        .toggle_workflow_schedule("starter", "office_interval", false)
        .await
        .unwrap();
    assert_eq!(toggled_off.parsed.as_ref().unwrap().schedule.as_ref().unwrap().enabled, false);
    assert_eq!(
        toggled_off.parsed.as_ref().unwrap().schedule.as_ref().unwrap().network,
        vec!["office".to_string()]
    );

    // 6. Delete network profile cleanup
    let (st_del, raw_del) = state
        .in_process_request("DELETE", "/api/v1/networks/item/office", None)
        .await
        .unwrap();
    assert_eq!(st_del, 200, "{raw_del}");
    let del_v: Value = serde_json::from_str(&raw_del).unwrap();
    assert!(del_v["networks"].as_array().unwrap().is_empty(), "{del_v}");

    drop(accept_handle);
    state.shutdown().await;
}

#[tokio::test]
async fn daemon_rename_workspace_updates_db_runtime_and_validates() {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = DaemonConfig::default();
    cfg.marklet_home = home.path().to_path_buf();
    let state = DaemonState::initialize(cfg).await.unwrap();

    let orig_path = {
        let guard = state.runtimes.read().await;
        guard.get("starter").unwrap().workspace.path.clone()
    };

    let (st_ok, raw_ok) = state
        .in_process_request(
            "PATCH",
            "/api/v1/workspaces/starter",
            Some(serde_json::json!({ "name": "  Ops Control  " }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_ok, 200, "{raw_ok}");
    let v_ok: Value = serde_json::from_str(&raw_ok).unwrap();
    assert_eq!(v_ok["workspace"]["id"], "starter", "{v_ok}");
    assert_eq!(v_ok["workspace"]["name"], "Ops Control", "{v_ok}");
    assert_eq!(v_ok["workspace"]["path"], orig_path, "{v_ok}");

    let (st_list, raw_list) = state
        .in_process_request("GET", "/api/v1/workspaces", None)
        .await
        .unwrap();
    assert_eq!(st_list, 200, "{raw_list}");
    let v_list: Value = serde_json::from_str(&raw_list).unwrap();
    let starter = v_list["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "starter")
        .unwrap();
    assert_eq!(starter["name"], "Ops Control", "{starter}");

    {
        let guard = state.runtimes.read().await;
        assert_eq!(guard.get("starter").unwrap().workspace.name, "Ops Control");
    }

    let (st_empty, raw_empty) = state
        .in_process_request(
            "PATCH",
            "/api/v1/workspaces/starter",
            Some(serde_json::json!({ "name": "   " }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_empty, 400, "{raw_empty}");

    let (st_missing, raw_missing) = state
        .in_process_request(
            "PATCH",
            "/api/v1/workspaces/does_not_exist",
            Some(serde_json::json!({ "name": "Valid" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_missing, 404, "{raw_missing}");

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_detached_panels_survive_workspace_switch_pause_and_partial_dispose() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    // 1. Register a second workspace
    let ws2_dir = home.path().join("ws2");
    std::fs::create_dir_all(&ws2_dir).unwrap();
    let (st_ws2, raw_ws2) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "path": ws2_dir.to_string_lossy().to_string(),
                    "name": "Second WS",
                    "seed_if_empty": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(st_ws2 == 200 || st_ws2 == 201, "{st_ws2}: {raw_ws2}");
    let v_ws2: Value = serde_json::from_str(&raw_ws2).unwrap();
    let ws2_id = v_ws2["workspace"]["id"].as_str().unwrap().to_string();

    // 2. Create panels in starter (ops, local) and ws2 (beta)
    for (ws, name, title) in [
        ("starter", "ops", "Ops"),
        ("starter", "local", "Local"),
        (ws2_id.as_str(), "beta", "Beta"),
    ] {
        let (st, raw) = state
            .in_process_request(
                "POST",
                &format!("/api/v1/workspaces/{ws}/panels"),
                Some(json!({ "name": name, "title": title }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st, 201, "{raw}");
    }

    // 3. Mount starter::ops and starter::local
    for name in ["ops", "local"] {
        let (st, raw) = state
            .in_process_request(
                "POST",
                &format!("/api/v1/workspaces/starter/panels/{name}/mount"),
                Some(
                    json!({
                        "workbench": { "active_section": "overview" },
                        "paused": false
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
    }

    // 4. Switch active workspace to ws2 and mount ws2::beta while protecting starter::ops
    let (st_mount_beta, raw_mount_beta) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws2_id}/panels/beta/mount"),
            Some(
                json!({
                    "workbench": { "active_section": "overview" },
                    "paused": false,
                    "keep_panels": [
                        { "workspace_id": "starter", "panel_name": "ops" }
                    ]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_mount_beta, 200, "{raw_mount_beta}");

    let (st_ops_alive, raw_ops_alive) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_ops_alive, 200, "{raw_ops_alive}");

    let (st_local_gone, raw_local_gone) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/local/snapshot", None)
        .await
        .unwrap();
    assert_ne!(st_local_gone, 200, "unprotected panel should be disposed: {raw_local_gone}");

    // 5. Update workbench with paused: true while keeping both starter::ops and ws2::beta protected
    let (st_wb, raw_wb) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws2_id}/panels/workbench"),
            Some(
                json!({
                    "active_section": "settings",
                    "paused": true,
                    "keep_panels": [
                        { "workspace_id": "starter", "panel_name": "ops" },
                        { "workspace_id": ws2_id, "panel_name": "beta" }
                    ]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wb, 200, "{raw_wb}");

    let (st_beta_snap, raw_beta_snap) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws2_id}/panels/beta/snapshot"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_beta_snap, 200, "{raw_beta_snap}");
    let v_beta_snap: Value = serde_json::from_str(&raw_beta_snap).unwrap();
    assert_eq!(v_beta_snap["snapshot"]["paused"], false, "{v_beta_snap}");

    let (st_ops_still, raw_ops_still) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_ops_still, 200, "{raw_ops_still}");

    // 5b. Viewport update endpoint pushes container width/height & detached status to mounted panel
    let (st_vp, raw_vp) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/ops/viewport",
            Some(
                json!({
                    "detached": true,
                    "width": 1120,
                    "height": 740
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_vp, 200, "{raw_vp}");
    let v_vp: Value = serde_json::from_str(&raw_vp).unwrap();
    assert_eq!(v_vp["snapshot"]["mounted"], true, "{v_vp}");

    // 6. Partial dispose keeping starter::ops should dispose only ws2::beta
    let (st_disp_partial, raw_disp_partial) = state
        .in_process_request(
            "POST",
            "/api/v1/panels/dispose",
            Some(
                json!({
                    "keep_panels": [
                        { "workspace_id": "starter", "panel_name": "ops" }
                    ]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_disp_partial, 200, "{raw_disp_partial}");
    let v_disp_partial: Value = serde_json::from_str(&raw_disp_partial).unwrap();
    assert_eq!(v_disp_partial["disposed"], 1, "{v_disp_partial}");

    let (st_ops_kept, _) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_ops_kept, 200);

    let (st_beta_gone, raw_beta_gone) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws2_id}/panels/beta/snapshot"),
            None,
        )
        .await
        .unwrap();
    assert_ne!(st_beta_gone, 200, "{raw_beta_gone}");

    // 7. Targeted single-panel dispose of starter::ops
    let (st_disp_single, raw_disp_single) = state
        .in_process_request(
            "POST",
            "/api/v1/panels/dispose",
            Some(
                json!({
                    "workspace_id": "starter",
                    "panel_name": "ops"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_disp_single, 200, "{raw_disp_single}");
    let v_disp_single: Value = serde_json::from_str(&raw_disp_single).unwrap();
    assert_eq!(v_disp_single["disposed"], 1, "{v_disp_single}");

    let (st_ops_final, raw_ops_final) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/ops/snapshot", None)
        .await
        .unwrap();
    assert_ne!(st_ops_final, 200, "{raw_ops_final}");

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_pauses_hidden_workspace_tabs_and_disposes_idle_paused_panels() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let mut events_rx = state.events_tx.subscribe();

    for (name, title) in [("p1", "Panel One"), ("p2", "Panel Two")] {
        let (st, raw) = state
            .in_process_request(
                "POST",
                "/api/v1/workspaces/starter/panels",
                Some(json!({ "name": name, "title": title }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st, 201, "{raw}");
    }

    // Mount both tabs in the starter workspace
    for name in ["p1", "p2"] {
        let (st, raw) = state
            .in_process_request(
                "POST",
                &format!("/api/v1/workspaces/starter/panels/{name}/mount"),
                Some(
                    json!({
                        "workbench": { "active_section": "overview" },
                        "paused": false
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
    }

    // Update workbench keeping only starter::p1 active -> p2 (inactive tab) must be paused
    let (st_wb, raw_wb) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/workbench",
            Some(
                json!({
                    "active_section": "overview",
                    "paused": false,
                    "keep_panels": [
                        { "workspace_id": "starter", "panel_name": "p1" }
                    ]
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wb, 200, "{raw_wb}");

    let (st_p1, raw_p1) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/p1/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_p1, 200, "{raw_p1}");
    let v_p1: Value = serde_json::from_str(&raw_p1).unwrap();
    assert_eq!(v_p1["snapshot"]["paused"], false, "{v_p1}");

    let (st_p2, raw_p2) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/p2/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_p2, 200, "{raw_p2}");
    let v_p2: Value = serde_json::from_str(&raw_p2).unwrap();
    assert_eq!(v_p2["snapshot"]["paused"], true, "{v_p2}");

    // Idle sweep with threshold > 0 does not dispose freshly paused panel yet
    assert_eq!(
        state
            .dispose_idle_paused_panels(std::time::Duration::from_secs(60))
            .await,
        0
    );

    // Idle sweep with Duration::ZERO disposes ONLY paused p2 and emits PanelDisposed
    let disposed = state
        .dispose_idle_paused_panels(std::time::Duration::ZERO)
        .await;
    assert_eq!(disposed, 1);

    let (st_p2_gone, raw_p2_gone) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/p2/snapshot", None)
        .await
        .unwrap();
    assert_ne!(st_p2_gone, 200, "{raw_p2_gone}");

    let (st_p1_alive, raw_p1_alive) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/panels/p1/snapshot", None)
        .await
        .unwrap();
    assert_eq!(st_p1_alive, 200, "{raw_p1_alive}");

    let mut saw_panel_disposed = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(100), events_rx.recv()).await {
            Ok(Ok(marklet_core::engine::events::RunEvent::PanelDisposed {
                workspace_id,
                panel_name,
            })) => {
                if workspace_id == "starter" && panel_name == "p2" {
                    saw_panel_disposed = true;
                    break;
                }
            }
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }
    assert!(saw_panel_disposed, "expected RunEvent::PanelDisposed for starter::p2");

    state.shutdown().await;
}

#[tokio::test]
async fn wall_clock_schedule_catch_up_and_first_run_seeding() {
    use chrono::{Duration as ChronoDuration, Local, NaiveDate, TimeZone, Utc};
    use marklet_core::store::turso::RunListFilter;

    let home = tempfile::tempdir().unwrap();
    let mut cfg = DaemonConfig::default();
    cfg.marklet_home = home.path().to_path_buf();
    let state = DaemonState::initialize(cfg).await.unwrap();

    let local_dt = |day: u32, hh: u32, mm: u32, ss: u32| {
        let naive = NaiveDate::from_ymd_opt(2026, 12, day)
            .unwrap()
            .and_hms_opt(hh, mm, ss)
            .unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    };

    // Helper to save a simple fast `end`-step workflow with a given schedule YAML block
    let put_wf = |name: &'static str, sched_yaml: String| {
        let st_ref = state.clone();
        async move {
            let md = format!(
                "---\nname: {name}\nschedule:\n{sched_yaml}\nsteps:\n  - id: done\n    type: end\n---\n\n## done\nok\n"
            );
            let (st, raw) = st_ref
                .in_process_request(
                    "PUT",
                    &format!("/api/v1/workspaces/starter/workflows/{name}"),
                    Some(json!({ "content": md }).to_string()),
                )
                .await
                .unwrap();
            assert_eq!(st, 200, "save {name}: {raw}");
        }
    };

    let wait_for_runs = |wf: &'static str, expected: usize| {
        let st_ref = state.clone();
        async move {
            for _ in 0..40 {
                let runs = st_ref
                    .store
                    .list_runs_with_filter(&RunListFilter {
                        workspace_id: Some("starter"),
                        workflow_name: Some(wf),
                        limit: 20,
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                if runs.len() >= expected {
                    return runs;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            st_ref
                .store
                .list_runs_with_filter(&RunListFilter {
                    workspace_id: Some("starter"),
                    workflow_name: Some(wf),
                    limit: 20,
                    ..Default::default()
                })
                .await
                .unwrap()
        }
    };

    // 1. First-run rule seeding: new `every: 1h` rule seeds cleanly without spurious catch-up across two ticks 5s apart
    put_wf("wf_hourly", "  every: \"1h\"\n  enabled: true".to_string()).await;
    let t0 = local_dt(10, 10, 0, 0);
    state.autorun.tick_at(t0).await;
    state
        .autorun
        .tick_at(t0 + ChronoDuration::seconds(5))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    let seeded_at = state
        .store
        .get_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s")
        .await
        .unwrap();
    assert!(
        seeded_at.is_some(),
        "first tick must seed schedule_rule_state"
    );
    assert!(
        state
            .store
            .latest_run_for_workflow("starter", "wf_hourly")
            .await
            .unwrap()
            .is_none(),
        "brand new every:1h rule must not fire spurious catch-up on first ticks"
    );

    // 2. `every` wall-clock catch-up across restart/sleep: backdate last_fire_at 3h ago -> fires ONCE with catch_up=true
    let three_hours_ago = (t0.with_timezone(&Utc) - ChronoDuration::hours(3)).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s", &three_hours_ago)
        .await
        .unwrap();
    let t_wake = t0 + ChronoDuration::seconds(10);
    state.autorun.tick_at(t_wake).await;
    let hourly_runs = wait_for_runs("wf_hourly", 1).await;
    assert_eq!(hourly_runs.len(), 1, "overdue every:1h must fire once");
    assert!(
        hourly_runs[0].origin.catch_up,
        "overdue every:1h run must be tagged with origin.catch_up=true"
    );
    // Verify SQLite `is_catch_up` column persisted as 1
    let detail = state
        .store
        .get_run_detail(&hourly_runs[0].trace_id)
        .await
        .unwrap()
        .unwrap();
    assert!(detail.run.origin.catch_up);
    let updated_last_fire = state
        .store
        .get_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated_last_fire, t_wake.with_timezone(&Utc).to_rfc3339());
    // Subsequent tick 5s later must not fire again
    state
        .autorun
        .tick_at(t_wake + ChronoDuration::seconds(5))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(wait_for_runs("wf_hourly", 1).await.len(), 1);

    // 3. Cron default skip vs opt-in `catch_up: true` across multiple missed days
    put_wf(
        "wf_cron_default",
        "  cron: \"0 9 * * *\"\n  enabled: true".to_string(),
    )
    .await;
    put_wf(
        "wf_cron_catchup",
        "  cron: \"0 9 * * *\"\n  enabled: true\n  catch_up: true".to_string(),
    )
    .await;
    let three_days_before = local_dt(7, 8, 0, 0).with_timezone(&Utc).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire(
            "starter",
            "wf_cron_default",
            "r0:cron:0 9 * * *",
            &three_days_before,
        )
        .await
        .unwrap();
    state
        .store
        .upsert_schedule_rule_last_fire(
            "starter",
            "wf_cron_catchup",
            "r0:cron:0 9 * * *",
            &three_days_before,
        )
        .await
        .unwrap();

    let t_0930 = local_dt(10, 9, 30, 0);
    state.autorun.tick_at(t_0930).await;
    let catchup_runs = wait_for_runs("wf_cron_catchup", 1).await;
    assert_eq!(
        catchup_runs.len(),
        1,
        "catch_up:true cron must fire once across multiple missed days"
    );
    assert!(
        catchup_runs[0].origin.catch_up,
        "cron catch-up run must be tagged with origin.catch_up=true"
    );
    assert!(
        state
            .store
            .latest_run_for_workflow("starter", "wf_cron_default")
            .await
            .unwrap()
            .is_none(),
        "default cron without catch_up:true must skip missed 09:00 slot"
    );
    // Next tick at 09:35 must not re-fire
    state
        .autorun
        .tick_at(local_dt(10, 9, 35, 0))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(wait_for_runs("wf_cron_catchup", 1).await.len(), 1);

    // 4. Rule window & network gate composition
    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    let (st_net1, raw_net1) = state
        .in_process_request(
            "PUT",
            "/api/v1/networks/item",
            Some(
                json!({
                    "name": "office",
                    "label": "Office LAN",
                    "cidrs": [],
                    "probes": [format!("tcp://127.0.0.1:{closed_port}")],
                    "exclude_vpn": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_net1, 200, "{raw_net1}");

    put_wf(
        "wf_win_net_every",
        "  enabled: true\n  network: office\n  rules:\n    - window: \"09:00-18:00\"\n      every: \"1h\""
            .to_string(),
    )
    .await;
    put_wf(
        "wf_win_net_cron",
        "  enabled: true\n  catch_up: true\n  network: office\n  rules:\n    - window: \"09:00-18:00\"\n      cron: \"0 9 * * *\""
            .to_string(),
    )
    .await;
    let before_win = local_dt(10, 7, 0, 0).with_timezone(&Utc).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire(
            "starter",
            "wf_win_net_every",
            "r0:every:3600s",
            &before_win,
        )
        .await
        .unwrap();
    state
        .store
        .upsert_schedule_rule_last_fire(
            "starter",
            "wf_win_net_cron",
            "r0:cron:0 9 * * *",
            &before_win,
        )
        .await
        .unwrap();

    // Outside window (20:00): must NOT fire and must NOT touch schedule_rule_state
    state.autorun.tick_at(local_dt(10, 20, 0, 0)).await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(state
        .store
        .latest_run_for_workflow("starter", "wf_win_net_every")
        .await
        .unwrap()
        .is_none());
    assert!(state
        .store
        .latest_run_for_workflow("starter", "wf_win_net_cron")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_win_net_every", "r0:every:3600s")
            .await
            .unwrap()
            .as_deref(),
        Some(before_win.as_str())
    );
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_win_net_cron", "r0:cron:0 9 * * *")
            .await
            .unwrap()
            .as_deref(),
        Some(before_win.as_str())
    );

    // Inside window (10:00) while off-network: must NOT fire and must keep last_fire_at unchanged
    state.autorun.tick_at(local_dt(10, 10, 0, 0)).await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(state
        .store
        .latest_run_for_workflow("starter", "wf_win_net_every")
        .await
        .unwrap()
        .is_none());
    assert!(state
        .store
        .latest_run_for_workflow("starter", "wf_win_net_cron")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_win_net_every", "r0:every:3600s")
            .await
            .unwrap()
            .as_deref(),
        Some(before_win.as_str())
    );
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_win_net_cron", "r0:cron:0 9 * * *")
            .await
            .unwrap()
            .as_deref(),
        Some(before_win.as_str())
    );

    // Match `office` network profile -> inside window (10:05) both catch up once with catch_up=true
    let open_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open_port = open_listener.local_addr().unwrap().port();
    let accept_handle = std::thread::spawn(move || {
        for _ in 0..16 {
            if let Ok((_sock, _)) = open_listener.accept() {}
        }
    });
    let (st_net2, raw_net2) = state
        .in_process_request(
            "PUT",
            "/api/v1/networks/item",
            Some(
                json!({
                    "previous_name": "office",
                    "name": "office",
                    "label": "Office LAN",
                    "cidrs": [],
                    "probes": [format!("tcp://127.0.0.1:{open_port}")],
                    "exclude_vpn": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_net2, 200, "{raw_net2}");

    state.autorun.tick_at(local_dt(10, 10, 5, 0)).await;
    let win_every_runs = wait_for_runs("wf_win_net_every", 1).await;
    let win_cron_runs = wait_for_runs("wf_win_net_cron", 1).await;
    assert_eq!(win_every_runs.len(), 1);
    assert!(win_every_runs[0].origin.catch_up);
    assert_eq!(win_cron_runs.len(), 1);
    assert!(win_cron_runs[0].origin.catch_up);

    // 5. Toggling schedule off -> on clears schedule_rule_state and preserves `catch_up: true`
    let toggled_off = state
        .toggle_workflow_schedule("starter", "wf_cron_catchup", false)
        .await
        .unwrap();
    assert!(!toggled_off.parsed.as_ref().unwrap().schedule.as_ref().unwrap().enabled);
    assert!(toggled_off.parsed.as_ref().unwrap().schedule.as_ref().unwrap().catch_up);
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_cron_catchup", "r0:cron:0 9 * * *")
            .await
            .unwrap()
            .is_none(),
        "toggling schedule off must clear schedule_rule_state"
    );

    let toggled_on = state
        .toggle_workflow_schedule("starter", "wf_cron_catchup", true)
        .await
        .unwrap();
    assert!(toggled_on.parsed.as_ref().unwrap().schedule.as_ref().unwrap().enabled);
    assert!(toggled_on.parsed.as_ref().unwrap().schedule.as_ref().unwrap().catch_up);
    // Tick at 11:00 after re-enabling seeds cleanly instead of firing a stale catch-up
    state.autorun.tick_at(local_dt(10, 11, 0, 0)).await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(
        wait_for_runs("wf_cron_catchup", 1).await.len(),
        1,
        "re-enabling paused catch_up cron must seed cleanly without firing stale catch-up"
    );

    // 6. Clock rollback guard: future last_fire_at resets to now without firing
    let runs_before_rollback = wait_for_runs("wf_hourly", 1).await.len();
    let future_ts = local_dt(10, 14, 0, 0).with_timezone(&Utc).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s", &future_ts)
        .await
        .unwrap();
    let t_rollback = local_dt(10, 12, 0, 0);
    state.autorun.tick_at(t_rollback).await;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(
        wait_for_runs("wf_hourly", runs_before_rollback).await.len(),
        runs_before_rollback,
        "clock rollback must not fire a run"
    );
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s")
            .await
            .unwrap()
            .as_deref(),
        Some(t_rollback.with_timezone(&Utc).to_rfc3339().as_str()),
        "clock rollback must reset last_fire_at to now"
    );

    // 7. API contract: GET /api/v1/schedules, GET /api/v1/workspaces/starter/workflows, POST /api/v1/schedules/preview
    let (st_sched, raw_sched) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_sched, 200, "{raw_sched}");
    let sched_json: serde_json::Value = serde_json::from_str(&raw_sched).unwrap();
    let sched_items = sched_json["schedules"].as_array().unwrap();
    let catchup_item = sched_items
        .iter()
        .find(|s| s["workflow_name"] == "wf_cron_catchup")
        .expect("wf_cron_catchup in GET /api/v1/schedules");
    assert_eq!(catchup_item["catch_up"], json!(true));
    assert!(catchup_item["last_run_at"].as_str().is_some());
    let default_item = sched_items
        .iter()
        .find(|s| s["workflow_name"] == "wf_cron_default")
        .expect("wf_cron_default in GET /api/v1/schedules");
    assert!(default_item.get("catch_up").is_none() || default_item["catch_up"] == json!(false));

    let (st_wfs, raw_wfs) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st_wfs, 200, "{raw_wfs}");
    let wfs_json: serde_json::Value = serde_json::from_str(&raw_wfs).unwrap();
    let wf_entry = wfs_json["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "wf_cron_catchup")
        .expect("wf_cron_catchup in workflows list");
    assert_eq!(wf_entry["schedule"]["catch_up"], json!(true));

    let (st_prev, raw_prev) = state
        .in_process_request(
            "POST",
            "/api/v1/schedules/preview",
            Some(
                json!({
                    "schedule": {
                        "cron": "0 9 * * *",
                        "enabled": true,
                        "catch_up": true
                    },
                    "count": 3
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_prev, 200, "{raw_prev}");
    let prev_json: serde_json::Value = serde_json::from_str(&raw_prev).unwrap();
    assert_eq!(prev_json["ok"], json!(true));
    assert_eq!(prev_json["upcoming_runs"].as_array().unwrap().len(), 3);

    // 8. Editing rules prunes stale rule_key; deleting workflow clears schedule_rule_state
    put_wf("wf_hourly", "  every: \"2h\"\n  enabled: true".to_string()).await;
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "saving edited schedule rules must prune stale rule_key rows"
    );
    state
        .store
        .upsert_schedule_rule_last_fire(
            "starter",
            "wf_hourly",
            "r0:every:7200s",
            &t_rollback.with_timezone(&Utc).to_rfc3339(),
        )
        .await
        .unwrap();
    let (st_del, raw_del) = state
        .in_process_request("DELETE", "/api/v1/workspaces/starter/workflows/wf_hourly", None)
        .await
        .unwrap();
    assert_eq!(st_del, 200, "{raw_del}");
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "wf_hourly", "r0:every:7200s")
            .await
            .unwrap()
            .is_none(),
        "deleting workflow must clear schedule_rule_state"
    );

    drop(accept_handle);
    state.shutdown().await;
}

#[tokio::test]
async fn phase11_m2_auto_run_suspension_streak_triggers_and_resume() {
    use chrono::{Local, TimeZone, Utc};
    use marklet_core::engine::events::{RunEvent, RunOrigin, RunStatus};
    use marklet_daemon::StartRunRequest;

    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_path = std::path::PathBuf::from(&ws.path);
    let inbox_dir = ws_path.join("inbox_m2");
    std::fs::create_dir_all(&inbox_dir).unwrap();

    // Configure tools: a bash tool that fails when flag file exists and succeeds otherwise,
    // plus an approval-gated tool for testing Rejected runs, and a slow tool for Cancelled runs.
    let fail_flag = ws_path.join("should_fail.flag");
    std::fs::write(&fail_flag, "1").unwrap();
    let tools_yaml = format!(
        r#"tools:
  - name: m2.maybe_fail
    type: bash
    description: Fails while flag file exists
    command: "sh"
    args: ["-c", "if [ -f '{}' ]; then echo 'boom from tool' >&2; exit 1; fi; echo 'all_good'"]
    timeout_ms: 5000
    max_output_chars: 4000
  - name: m2.gated_action
    type: bash
    description: Approval gated tool
    command: "sh"
    args: ["-c", "echo approved_ok"]
    require_approval: true
    timeout_ms: 5000
    max_output_chars: 4000
  - name: m2.slow_action
    type: bash
    description: Slow tool for cancel test
    command: "sh"
    args: ["-c", "sleep 5; echo done"]
    timeout_ms: 10000
    max_output_chars: 4000
"#,
        fail_flag.display()
    );
    std::fs::write(ws_path.join("config/tools.yaml"), tools_yaml).unwrap();

    // Set webhook secret in workspace .env
    std::fs::write(ws_path.join(".env"), "M2_HOOK_SECRET=super_secret_m2\n").unwrap();

    // Workflow supporting schedule, webhook, file_watch, and mode routing (fail / reject / cancel)
    let wf_md = r#"---
name: m2_auto_wf
title: M2 Auto Workflow
model: mock-smart
schedule:
  every: "1h"
  enabled: true
triggers:
  - type: webhook
    id: hook_m2
    secret: "${M2_HOOK_SECRET}"
  - type: file_watch
    id: watch_m2
    paths: ["inbox_m2/*.txt"]
    events: [create, modify]
    debounce: "120ms"
input_schema:
  type: object
  properties:
    mode:
      type: string
      default: "work"
    path:
      type: string
    event:
      type: string
steps:
  - id: route
    type: branch
    on: "{{input.mode}}"
    cases:
      reject: gated
      cancel: slow
      default: work
  - id: gated
    type: tool
    tool: m2.gated_action
    terminal: true
  - id: slow
    type: tool
    tool: m2.slow_action
    terminal: true
  - id: work
    type: tool
    tool: m2.maybe_fail
    terminal: true
---
"#;
    let wf_file = ws_path.join("workflows/m2_auto_wf.md");
    std::fs::write(&wf_file, wf_md).unwrap();

    // Also add a Test Case file to verify sandbox tests never mutate workflow_autorun_state
    let test_yaml = r#"workflow: m2_auto_wf
cases:
  - name: sandbox_failure_does_not_affect_streak
    input:
      mode: work
    mocks:
      tools:
        m2.maybe_fail:
          error: "mocked test error"
    expect:
      status: failed
"#;
    std::fs::write(ws_path.join("workflows/m2_auto_wf.test.yaml"), test_yaml).unwrap();
    state.reload_workspace("starter").await.unwrap();

    let mut events_rx = state.events_tx.subscribe();

    let wait_terminal = |trace_id: String| {
        let state_c = state.clone();
        async move {
            for _ in 0..100 {
                if let Ok(Some(det)) = state_c.store.get_run_detail(&trace_id).await {
                    if matches!(
                        det.run.status,
                        RunStatus::Completed
                            | RunStatus::Failed
                            | RunStatus::Rejected
                            | RunStatus::Cancelled
                    ) {
                        return det.run;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            panic!("run {trace_id} did not reach terminal status");
        }
    };

    // 0. Running sealed Test Case sandbox (failing) must NOT create or mutate workflow_autorun_state
    let (st_t, raw_t) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tests/run",
            Some(json!({ "workflow": "m2_auto_wf" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_t, 200, "{raw_t}");
    assert!(
        state
            .store
            .get_workflow_autorun_state("starter", "m2_auto_wf")
            .await
            .unwrap()
            .is_none(),
        "test sandbox must not mutate workflow_autorun_state"
    );

    // 1. Failure #1 (schedule): streak = 1, not suspended
    let run1 = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "work" }),
            session_id: None,
            source: "schedule".to_string(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let r1 = wait_terminal(run1.trace_id.clone()).await;
    assert_eq!(r1.status, RunStatus::Failed);
    assert!(
        r1.error.as_deref().unwrap_or("").contains("boom from tool"),
        "expected tool failure error, got {:?}",
        r1.error
    );

    let mut saw_r1_streak = None;
    while let Ok(evt) = events_rx.try_recv() {
        if let RunEvent::RunFinished {
            run,
            autorun_streak,
        } = evt
            && run.trace_id == r1.trace_id
        {
            saw_r1_streak = autorun_streak;
        }
    }
    let st_tr1 = saw_r1_streak.expect("run1 should emit autorun_streak");
    assert_eq!(st_tr1.consecutive_failures, 1);
    assert!(!st_tr1.suspended);
    assert!(!st_tr1.newly_suspended);

    // 2. Interleave a Rejected schedule run (via approval rejection) -> streak stays 1
    let run_rej = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "reject" }),
            session_id: None,
            source: "schedule".to_string(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let mut apr_id = None;
    for _ in 0..60 {
        let pending = state.store.list_pending_approvals().await.unwrap();
        if let Some(a) = pending.into_iter().find(|a| a.trace_id == run_rej.trace_id) {
            apr_id = Some(a.approval_id);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let apr_id = apr_id.expect("approval should become pending");
    let (st_dec, raw_dec) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{apr_id}/decide"),
            Some(json!({ "approved": false, "reason": "operator rejected" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_dec, 200, "{raw_dec}");
    let r_rej = wait_terminal(run_rej.trace_id.clone()).await;
    assert_eq!(r_rej.status, RunStatus::Rejected);

    // 3. Interleave a Cancelled schedule run -> streak still stays 1
    let run_can = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "cancel" }),
            session_id: None,
            source: "schedule".to_string(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let cancelled = state.cancel_run(&run_can.trace_id).await.unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelled);

    let mid_state = state
        .store
        .get_workflow_autorun_state("starter", "m2_auto_wf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mid_state.consecutive_failures, 1);
    assert!(!mid_state.suspended);

    // 4. Failure #2 & Failure #3 via schedule -> places workflow under Auto-run Suspension
    let run2 = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "work" }),
            session_id: None,
            source: "schedule".to_string(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    assert_eq!(wait_terminal(run2.trace_id.clone()).await.status, RunStatus::Failed);

    let run3 = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "work" }),
            session_id: None,
            source: "schedule".to_string(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let r3 = wait_terminal(run3.trace_id.clone()).await;
    assert_eq!(r3.status, RunStatus::Failed);

    let mut saw_r3_streak = None;
    let mut saw_suspend_event = false;
    while let Ok(evt) = events_rx.try_recv() {
        match evt {
            RunEvent::RunFinished {
                run,
                autorun_streak,
            } if run.trace_id == r3.trace_id => {
                saw_r3_streak = autorun_streak;
            }
            RunEvent::AutorunStateChanged {
                workspace_id,
                workflow_name,
                state: st,
            } if workspace_id == "starter" && workflow_name == "m2_auto_wf" && st.suspended => {
                saw_suspend_event = true;
            }
            _ => {}
        }
    }
    let st_tr3 = saw_r3_streak.expect("run3 should emit autorun_streak");
    assert_eq!(st_tr3.consecutive_failures, 3);
    assert!(st_tr3.suspended);
    assert!(st_tr3.newly_suspended);
    assert!(saw_suspend_event, "expected AutorunStateChanged suspended=true");

    // Workflow Markdown file must NEVER be modified by Auto-run Suspension
    let md_after_suspend = std::fs::read_to_string(&wf_file).unwrap();
    assert_eq!(md_after_suspend, wf_md, "suspension must not edit workflow .md");

    // 5. While suspended: 4th scheduler tick does NOT fire, leaves schedule_rule_state untouched, writes 0 skips
    let stale_fire = (Utc::now() - chrono::Duration::hours(3)).to_rfc3339();
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s", &stale_fire)
        .await
        .unwrap();
    let runs_before_tick = state
        .store
        .list_runs_and_sessions_page_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("m2_auto_wf"),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap()
        .0
        .len();
    let t_tick = Local.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).earliest().unwrap();
    state.autorun.tick_at(t_tick).await;
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let runs_after_tick = state
        .store
        .list_runs_and_sessions_page_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("m2_auto_wf"),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap()
        .0
        .len();
    assert_eq!(
        runs_after_tick, runs_before_tick,
        "suspended schedule must not fire on scheduler tick"
    );
    assert_eq!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s")
            .await
            .unwrap()
            .as_deref(),
        Some(stale_fire.as_str()),
        "suspended schedule tick must leave schedule_rule_state untouched"
    );
    assert!(
        state
            .store
            .list_trigger_skip_events("starter", None, Some("m2_auto_wf"), 50)
            .await
            .unwrap()
            .is_empty(),
        "suspended schedule tick must not log trigger_skip_events"
    );

    // Toggling schedule.enabled off -> on does NOT lift Auto-run Suspension
    state
        .toggle_workflow_schedule("starter", "m2_auto_wf", false)
        .await
        .unwrap();
    state
        .toggle_workflow_schedule("starter", "m2_auto_wf", true)
        .await
        .unwrap();
    assert!(
        state
            .store
            .is_autorun_suspended("starter", "m2_auto_wf")
            .await
            .unwrap(),
        "toggling schedule.enabled must not lift Auto-run Suspension"
    );

    // 6. Suspended webhook: invalid secret -> 401; unknown trigger -> 404; valid secret -> 409 + skip log
    let (st_unauth, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/m2_auto_wf/hook_m2",
            &[("x-marklet-secret", "wrong_secret")],
            Some(json!({ "mode": "work" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_unauth, 401, "invalid secret must still return 401 when suspended");

    let (st_404, _) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/m2_auto_wf/nonexistent_hook",
            &[("x-marklet-secret", "super_secret_m2")],
            Some(json!({ "mode": "work" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_404, 404, "unknown trigger must still return 404 when suspended");

    let (st_409, raw_409) = state
        .in_process_request_with_headers(
            "POST",
            "/hooks/starter/m2_auto_wf/hook_m2",
            &[("x-marklet-secret", "super_secret_m2")],
            Some(json!({ "mode": "work" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_409, 409, "suspended webhook must return 409 Conflict: {raw_409}");
    let v_409: Value = serde_json::from_str(&raw_409).unwrap();
    assert_eq!(v_409["code"], json!("autorun_suspended"));
    assert!(
        v_409["error"]
            .as_str()
            .unwrap_or("")
            .starts_with("autorun_suspended:"),
        "{v_409}"
    );

    // Suspended file_watch: touch watched file -> skipped + logged in trigger_skip_events, no Run started
    std::fs::write(inbox_dir.join("incoming.txt"), "hello").unwrap();
    let mut found_fw_skip = false;
    for _ in 0..40 {
        let skips = state
            .store
            .list_trigger_skip_events("starter", None, Some("m2_auto_wf"), 50)
            .await
            .unwrap();
        if skips.iter().any(|s| s.origin_kind == "file_watch") {
            found_fw_skip = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(found_fw_skip, "suspended file_watch must record a trigger_skip_events row");

    // Verify GET /api/v1/workspaces/starter/autorun/skips returns both webhook and file_watch skips
    let (st_skips, raw_skips) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/autorun/skips?workflow=m2_auto_wf&limit=10",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_skips, 200, "{raw_skips}");
    let skips_v: Value = serde_json::from_str(&raw_skips).unwrap();
    let skips_arr = skips_v["skips"].as_array().unwrap();
    assert!(skips_arr
        .iter()
        .any(|s| s["origin_kind"] == "webhook" && s["reason"] == "autorun_suspended"));
    assert!(skips_arr.iter().any(|s| {
        s["origin_kind"] == "file_watch"
            && s["reason"] == "autorun_suspended"
            && s["detail"] == "inbox_m2/incoming.txt"
    }));

    // Confirm neither webhook nor file_watch created a new Run or incremented streak beyond 3
    let runs_after_skips = state
        .store
        .list_runs_and_sessions_page_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("m2_auto_wf"),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap()
        .0
        .len();
    assert_eq!(runs_after_skips, runs_before_tick);
    assert_eq!(
        state
            .store
            .get_workflow_autorun_state("starter", "m2_auto_wf")
            .await
            .unwrap()
            .unwrap()
            .consecutive_failures,
        3
    );

    // 7. API visibility: schedules, workflows list, and workflow detail expose autorun_state
    let (st_sc, raw_sc) = state
        .in_process_request("GET", "/api/v1/schedules?workspace_id=starter", None)
        .await
        .unwrap();
    assert_eq!(st_sc, 200, "{raw_sc}");
    let sc_item = serde_json::from_str::<Value>(&raw_sc).unwrap()["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["workflow_name"] == "m2_auto_wf")
        .cloned()
        .expect("m2_auto_wf in schedules");
    assert_eq!(sc_item["autorun_state"]["suspended"], json!(true));
    assert_eq!(sc_item["autorun_state"]["consecutive_failures"], json!(3));

    let (st_wfl, raw_wfl) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st_wfl, 200, "{raw_wfl}");
    let wf_sum = serde_json::from_str::<Value>(&raw_wfl).unwrap()["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "m2_auto_wf")
        .cloned()
        .expect("m2_auto_wf in workflows list");
    assert_eq!(wf_sum["autorun_state"]["suspended"], json!(true));

    let (st_wfd, raw_wfd) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows/m2_auto_wf", None)
        .await
        .unwrap();
    assert_eq!(st_wfd, 200, "{raw_wfd}");
    let wfd_v: Value = serde_json::from_str(&raw_wfd).unwrap();
    assert_eq!(wfd_v["workflow"]["autorun_state"]["suspended"], json!(true));

    // 8. Lifting suspension: debug Completed does NOT lift; /autorun/resume DOES lift + reset schedule_rule_state
    std::fs::remove_file(&fail_flag).unwrap(); // make workflow succeed now

    let dbg_run = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "work" }),
            session_id: None,
            source: "debug".to_string(),
            origin: Some(RunOrigin::new("debug", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let dbg_done = wait_terminal(dbg_run.trace_id).await;
    assert_eq!(dbg_done.status, RunStatus::Completed, "dbg_done={dbg_done:?}");
    assert!(
        state
            .store
            .is_autorun_suspended("starter", "m2_auto_wf")
            .await
            .unwrap(),
        "debug run must NOT lift Auto-run Suspension"
    );

    // Seed stale schedule_rule_state before resume
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s", &stale_fire)
        .await
        .unwrap();
    let (st_res, raw_res) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/workflows/m2_auto_wf/autorun/resume",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_res, 200, "{raw_res}");
    let res_v: Value = serde_json::from_str(&raw_res).unwrap();
    assert_eq!(res_v["ok"], json!(true));
    assert_eq!(res_v["autorun_state"]["suspended"], json!(false));
    assert_eq!(res_v["autorun_state"]["consecutive_failures"], json!(0));
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "resume must clear schedule_rule_state"
    );

    // 9. Re-suspend via 3 webhook failures, then lift via successful manual Run
    std::fs::write(&fail_flag, "1").unwrap();
    for _ in 0..3 {
        let (st_wh, raw_wh) = state
            .in_process_request_with_headers(
                "POST",
                "/hooks/starter/m2_auto_wf/hook_m2",
                &[("x-marklet-secret", "super_secret_m2")],
                Some(json!({ "mode": "work" }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st_wh, 202, "{raw_wh}");
        let tid = serde_json::from_str::<Value>(&raw_wh).unwrap()["trace_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(wait_terminal(tid).await.status, RunStatus::Failed);
    }
    assert!(state
        .store
        .is_autorun_suspended("starter", "m2_auto_wf")
        .await
        .unwrap());
    state
        .store
        .upsert_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s", &stale_fire)
        .await
        .unwrap();

    std::fs::remove_file(&fail_flag).unwrap();
    let man_run = state
        .start_run(StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "m2_auto_wf".to_string(),
            input: json!({ "mode": "work" }),
            session_id: None,
            source: "studio".to_string(),
            origin: Some(RunOrigin::new("manual", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    assert_eq!(
        wait_terminal(man_run.trace_id).await.status,
        RunStatus::Completed
    );
    let after_manual = state
        .store
        .get_workflow_autorun_state("starter", "m2_auto_wf")
        .await
        .unwrap()
        .unwrap();
    assert!(!after_manual.suspended);
    assert_eq!(after_manual.consecutive_failures, 0);
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "m2_auto_wf", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "manual completion lifting suspension must clear schedule_rule_state"
    );

    // 10. Renaming workflow cleans up old workflow's autorun state; deleting cleans up new name
    let renamed_md = wf_md.replace("name: m2_auto_wf", "name: m2_auto_wf_renamed");
    let (st_ren, raw_ren) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workflows/m2_auto_wf",
            Some(json!({ "content": renamed_md }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_ren, 200, "{raw_ren}");
    assert!(
        state
            .store
            .get_workflow_autorun_state("starter", "m2_auto_wf")
            .await
            .unwrap()
            .is_none(),
        "renaming workflow must clean up old workflow_autorun_state"
    );
    assert!(
        state
            .store
            .list_trigger_skip_events("starter", None, Some("m2_auto_wf"), 50)
            .await
            .unwrap()
            .is_empty(),
        "renaming workflow must clean up old trigger_skip_events"
    );

    // Seed autorun state on renamed workflow, then delete it and confirm cleanup
    state
        .store
        .resume_workflow_autorun("starter", "m2_auto_wf_renamed")
        .await
        .unwrap();
    let (st_del, raw_del) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/workflows/m2_auto_wf_renamed",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_del, 200, "{raw_del}");
    assert!(state
        .store
        .get_workflow_autorun_state("starter", "m2_auto_wf_renamed")
        .await
        .unwrap()
        .is_none());

    state.shutdown().await;
}

mod m3_tests {
    use super::*;
    use marklet_core::engine::approval::ApprovalDecision;
    use marklet_core::engine::events::{ApprovalStatus, RunOrigin, RunRecord};
    use marklet_core::llm::TokenUsage;
    use marklet_core::store::turso::TursoStore;
    use marklet_daemon::StartRunRequest;

async fn wait_for_run_status(
    state: &std::sync::Arc<DaemonState>,
    trace_id: &str,
    want: &[RunStatus],
    timeout_ms: u64,
) -> marklet_core::engine::events::RunDetail {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if let Ok(Some(detail)) = state.store.get_run_detail(trace_id).await {
            if want.contains(&detail.run.status) {
                return detail;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for trace `{trace_id}` to reach one of {want:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

fn count_lines_in_file(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

#[tokio::test]
async fn m3_recovery_llm_tool_loop_and_human_input_across_restart() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let policy_log = dir.path().join("policy_calls.log");
    let refund_log = dir.path().join("refund_calls.log");
    let final_log = dir.path().join("final_calls.log");

    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    // Boot Daemon A and seed tools + workflow
    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: crm.get_refund_policy
    type: bash
    description: Fetch refund policy
    command: sh
    args: ["-c", "echo policy >> '{}' && echo policy-ok"]
    parameters:
      type: object
      properties:
        order_id: {{ type: string }}
  - name: crm.issue_refund
    type: bash
    description: Issue refund (approval gated)
    command: sh
    args: ["-c", "echo refund >> '{}' && echo refund-ok"]
    require_approval: true
    parameters:
      type: object
      properties:
        order_id: {{ type: string }}
        amount_cents: {{ type: integer }}
        reason: {{ type: string }}
  - name: record_final
    type: bash
    description: Final recording step
    command: sh
    args: ["-c", "echo final >> '{}' && echo final-ok"]
"#,
            policy_log.display(),
            refund_log.display(),
            final_log.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_recover_loop.md"),
        r#"---
name: m3_recover_loop
model: mock-smart
steps:
  - id: agent
    type: llm
    tools:
      - crm.get_refund_policy
      - crm.issue_refund
  - id: confirm_note
    type: input
    timeout: "48h"
    form_schema:
      type: object
      required: [note]
      properties:
        note: { type: string }
  - id: finish
    type: tool
    tool: record_final
---
## agent
Please process a refund for order ORD-2026001.

## confirm_note
Provide confirmation note.
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    // 1. Start run on Daemon A and wait until paused at approval gate (turn 2 of LLM loop)
    let started = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_recover_loop".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let trace_id = started.trace_id.clone();

    let paused_a = wait_for_run_status(&state_a, &trace_id, &[RunStatus::WaitingApproval], 8_000).await;
    assert_eq!(paused_a.approvals.len(), 1);
    let orig_approval_id = paused_a.approvals[0].approval_id.clone();
    assert_eq!(count_lines_in_file(&policy_log), 1, "turn 1 tool called once");
    assert_eq!(count_lines_in_file(&refund_log), 0, "gated tool not yet executed");

    // 2. Clean shutdown of Daemon A (releases lease immediately)
    state_a.shutdown().await;
    drop(state_a);

    // 3. Boot Daemon B — adopts run, replays LLM turn 1 + policy tool from journal, re-arms SAME approval_id
    let state_b = DaemonState::initialize(cfg()).await.unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        if let Ok(Some(d)) = state_b.store.get_run_detail(&trace_id).await {
            if !d.run.recovery_events.is_empty() && d.run.status == RunStatus::WaitingApproval {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "Daemon B did not recover waiting_approval");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(
        count_lines_in_file(&policy_log),
        1,
        "policy tool must NOT be re-executed during recovery replay"
    );
    assert_eq!(count_lines_in_file(&refund_log), 0);

    // Approve SAME approval_id via HTTP route on Daemon B
    let (st_dec, raw_dec) = state_b
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{orig_approval_id}/decide"),
            Some(json!({ "approved": true, "reason": "ok", "decided_by": "reviewer" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_dec, 200, "{raw_dec}");

    // Wait until run reaches WaitingInput
    let paused_b = wait_for_run_status(&state_b, &trace_id, &[RunStatus::WaitingInput], 8_000).await;
    assert_eq!(count_lines_in_file(&refund_log), 1, "refund tool executed exactly once");
    assert_eq!(paused_b.pending_human_inputs.len(), 1);
    let orig_request_id = paused_b.pending_human_inputs[0].request_id.clone();

    // 4. Clean shutdown of Daemon B and boot Daemon C
    state_b.shutdown().await;
    drop(state_b);

    let state_c = DaemonState::initialize(cfg()).await.unwrap();
    let deadline2 = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        if let Ok(Some(d)) = state_c.store.get_run_detail(&trace_id).await {
            if d.run.recovery_events.len() >= 2 && d.run.status == RunStatus::WaitingInput {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline2, "Daemon C did not recover waiting_input");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(count_lines_in_file(&policy_log), 1, "policy tool still called once");
    assert_eq!(count_lines_in_file(&refund_log), 1, "refund tool still called once");

    // Verify GET /api/v1/human-inputs returns the persisted request_id
    let (st_hi, raw_hi) = state_c
        .in_process_request("GET", "/api/v1/human-inputs", None)
        .await
        .unwrap();
    assert_eq!(st_hi, 200, "{raw_hi}");
    let hi_json: Value = serde_json::from_str(&raw_hi).unwrap();
    assert!(
        hi_json["human_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["request_id"] == orig_request_id),
        "persisted human input missing: {raw_hi}"
    );

    // Submit human input via HTTP route on Daemon C
    let (st_sub, raw_sub) = state_c
        .in_process_request(
            "POST",
            &format!("/api/v1/human-inputs/{orig_request_id}/submit"),
            Some(json!({ "values": { "note": "all good" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_sub, 200, "{raw_sub}");

    let done = wait_for_run_status(&state_c, &trace_id, &[RunStatus::Completed], 8_000).await;
    assert_eq!(count_lines_in_file(&policy_log), 1);
    assert_eq!(count_lines_in_file(&refund_log), 1);
    assert_eq!(count_lines_in_file(&final_log), 1);

    // Verify recovery_events persisted on Run detail API (Decision 9) and run_journal deleted
    let (st_det, raw_det) = state_c
        .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
        .await
        .unwrap();
    assert_eq!(st_det, 200, "{raw_det}");
    let det_json: Value = serde_json::from_str(&raw_det).unwrap();
    let rec_evts = det_json["detail"]["run"]["recovery_events"]
        .as_array()
        .expect("recovery_events array");
    assert_eq!(rec_evts.len(), 2, "{rec_evts:?}");
    assert_eq!(rec_evts[0]["previous_status"], "waiting_approval");
    assert_eq!(rec_evts[1]["previous_status"], "waiting_input");
    assert_eq!(done.run.recovery_events.len(), 2);

    assert_eq!(
        state_c.store.count_journal_entries(&trace_id).await.unwrap(),
        0,
        "run_journal must be deleted once root run reaches terminal status"
    );

    state_c.shutdown().await;
}

#[tokio::test]
async fn m3_recovery_expired_pauses_resolve_immediately() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: gated_act
    type: bash
    description: Gated tool
    command: echo
    args: ["should-not-run"]
    require_approval: true
  - name: fallback_echo
    type: bash
    description: Fallback step
    command: echo
    args: ["fallback-ran"]
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_exp_apr.md"),
        r#"---
name: m3_exp_apr
steps:
  - id: gate
    type: tool
    tool: gated_act
---
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_exp_inp.md"),
        r#"---
name: m3_exp_inp
steps:
  - id: ask
    type: input
    timeout: "1h"
    on_error: fallback
    form_schema:
      type: object
      properties:
        answer: { type: string }
  - id: fallback
    type: tool
    tool: fallback_echo
---
## ask
Answer please.
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    let r_apr = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_exp_apr".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let r_inp = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_exp_inp".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();

    wait_for_run_status(&state_a, &r_apr.trace_id, &[RunStatus::WaitingApproval], 6_000).await;
    wait_for_run_status(&state_a, &r_inp.trace_id, &[RunStatus::WaitingInput], 6_000).await;

    state_a.shutdown().await;
    drop(state_a);

    // Backdate both expires_at deadlines to the past while daemon is down
    let past = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
    {
        let store = TursoStore::open(&home.join("state.db")).await.unwrap();
        store
            .set_pending_pause_expires_at(&r_apr.trace_id, &past)
            .await
            .unwrap();
        store
            .set_pending_pause_expires_at(&r_inp.trace_id, &past)
            .await
            .unwrap();
    }

    // Boot Daemon B — both expired pauses resolve immediately
    let state_b = DaemonState::initialize(cfg()).await.unwrap();
    let d_apr = wait_for_run_status(&state_b, &r_apr.trace_id, &[RunStatus::Rejected], 6_000).await;
    assert_eq!(d_apr.approvals[0].status, ApprovalStatus::Expired);
    assert_eq!(d_apr.approvals[0].decided_by.as_deref(), Some("system:timeout"));
    assert_eq!(
        state_b.store.count_journal_entries(&r_apr.trace_id).await.unwrap(),
        0
    );

    let d_inp = wait_for_run_status(&state_b, &r_inp.trace_id, &[RunStatus::Completed], 6_000).await;
    assert!(
        d_inp
            .steps
            .iter()
            .any(|s| s.step_id == "fallback" && s.output_text.contains("fallback-ran")),
        "expired human input must route via on_error to fallback: {:?}",
        d_inp.steps
    );
    assert_eq!(
        state_b.store.count_journal_entries(&r_inp.trace_id).await.unwrap(),
        0
    );

    state_b.shutdown().await;
}

#[tokio::test]
async fn m3_recovery_divergence_definition_changed_and_m2_streak() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let live_log = dir.path().join("live_calls.log");
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: step_a_tool
    type: bash
    description: Step A
    command: sh
    args: ["-c", "echo a >> '{}' && echo step-a"]
  - name: gated_mid
    type: bash
    description: Gated middle tool
    command: sh
    args: ["-c", "echo mid:{{{{tag}}}} >> '{}' && echo mid-ok"]
    require_approval: true
  - name: after_tool
    type: bash
    description: Downstream tool
    command: echo
    args: ["{{{{msg}}}}"]
"#,
            live_log.display(),
            live_log.display()
        ),
    )
    .unwrap();
    let wf_downstream_path = ws_dir.join("workflows/m3_edit_after.md");
    std::fs::write(
        &wf_downstream_path,
        r#"---
name: m3_edit_after
steps:
  - id: prep
    type: tool
    tool: step_a_tool
  - id: gate
    type: tool
    tool: gated_mid
    args:
      tag: v1
  - id: after
    type: tool
    tool: after_tool
    args:
      msg: old-downstream
---
"#,
    )
    .unwrap();
    let wf_diverge_path = ws_dir.join("workflows/m3_diverge_auto.md");
    std::fs::write(
        &wf_diverge_path,
        r#"---
name: m3_diverge_auto
schedule:
  every: "1h"
steps:
  - id: prep
    type: tool
    tool: step_a_tool
  - id: gate
    type: tool
    tool: gated_mid
    args:
      tag: v1
---
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    let r_after = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_edit_after".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let r_div = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_diverge_auto".into(),
            input: json!({}),
            session_id: None,
            source: "schedule".into(),
            origin: Some(RunOrigin::new("schedule", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();

    let paused_after =
        wait_for_run_status(&state_a, &r_after.trace_id, &[RunStatus::WaitingApproval], 6_000).await;
    let after_apr_id = paused_after.approvals[0].approval_id.clone();
    wait_for_run_status(&state_a, &r_div.trace_id, &[RunStatus::WaitingApproval], 6_000).await;
    let calls_before_restart = count_lines_in_file(&live_log);
    assert_eq!(calls_before_restart, 2, "prep called once per run");

    state_a.shutdown().await;
    drop(state_a);

    // (a) Edit downstream step AFTER the pause in m3_edit_after -> recovers with definition_changed: true and runs NEW downstream step
    std::fs::write(
        &wf_downstream_path,
        r#"---
name: m3_edit_after
steps:
  - id: prep
    type: tool
    tool: step_a_tool
  - id: gate
    type: tool
    tool: gated_mid
    args:
      tag: v1
  - id: after
    type: tool
    tool: after_tool
    args:
      msg: NEW-DOWNSTREAM-V2
---
"#,
    )
    .unwrap();

    // (b) Edit args AT the pause in m3_diverge_auto -> fails with replay_diverged, zero live calls, increments M2 autorun streak
    std::fs::write(
        &wf_diverge_path,
        r#"---
name: m3_diverge_auto
schedule:
  every: "1h"
steps:
  - id: prep
    type: tool
    tool: step_a_tool
  - id: gate
    type: tool
    tool: gated_mid
    args:
      tag: CHANGED_V2
---
"#,
    )
    .unwrap();

    let state_b = DaemonState::initialize(cfg()).await.unwrap();

    // Verify (b) fails with replay_diverged naming `gate` and increments M2 streak
    let div_done = wait_for_run_status(&state_b, &r_div.trace_id, &[RunStatus::Failed], 6_000).await;
    assert!(
        div_done
            .run
            .error
            .as_deref()
            .is_some_and(|e| e.contains("replay_diverged") && e.contains("gate")),
        "expected replay_diverged naming gate: {:?}",
        div_done.run.error
    );
    assert_eq!(
        count_lines_in_file(&live_log),
        calls_before_restart,
        "diverged replay must execute ZERO live tool calls"
    );
    let autorun_st = state_b
        .store
        .get_workflow_autorun_state("starter", "m3_diverge_auto")
        .await
        .unwrap()
        .expect("M2 autorun state should be created on replay_diverged failure");
    assert_eq!(autorun_st.consecutive_failures, 1);

    // Verify (a) reports definition_changed == true on GET /api/v1/approvals & GET /api/v1/runs/{id}
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        if let Ok(Some(d)) = state_b.store.get_run_detail(&r_after.trace_id).await {
            if !d.run.recovery_events.is_empty() && d.run.status == RunStatus::WaitingApproval {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let (st_aprs, raw_aprs) = state_b
        .in_process_request("GET", "/api/v1/approvals", None)
        .await
        .unwrap();
    assert_eq!(st_aprs, 200, "{raw_aprs}");
    let aprs_json: Value = serde_json::from_str(&raw_aprs).unwrap();
    let matching = aprs_json["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["approval_id"] == after_apr_id)
        .expect("re-armed approval present");
    assert_eq!(matching["definition_changed"], json!(true));

    let (st_det, raw_det) = state_b
        .in_process_request("GET", &format!("/api/v1/runs/{}", r_after.trace_id), None)
        .await
        .unwrap();
    assert_eq!(st_det, 200, "{raw_det}");
    let det_json: Value = serde_json::from_str(&raw_det).unwrap();
    assert_eq!(det_json["detail"]["definition_changed"], json!(true));

    // Approve (a) and confirm it runs NEW-DOWNSTREAM-V2!
    let (st_ok, raw_ok) = state_b
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{after_apr_id}/decide"),
            Some(json!({ "approved": true, "decided_by": "tester" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_ok, 200, "{raw_ok}");
    let after_done =
        wait_for_run_status(&state_b, &r_after.trace_id, &[RunStatus::Completed], 6_000).await;
    assert!(
        after_done
            .run
            .final_output
            .as_deref()
            .is_some_and(|s| s.contains("NEW-DOWNSTREAM-V2")),
        "expected updated downstream step output: {:?}",
        after_done.run.final_output
    );

    state_b.shutdown().await;
}

#[tokio::test]
async fn m3_recovery_in_flight_side_effect_vs_retry_safe() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_init = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_init.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: write_ticket
    type: bash
    description: Mutating tool
    command: echo
    args: ["mutated"]
  - name: readonly_fetch
    type: bash
    description: Read-only tool
    command: echo
    args: ["readonly-reissued-ok"]
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_side_effect_wf.md"),
        r#"---
name: m3_side_effect_wf
schedule:
  every: "1h"
steps:
  - id: mutate
    type: tool
    tool: write_ticket
---
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_retry_safe_wf.md"),
        r#"---
name: m3_retry_safe_wf
steps:
  - id: fetch
    type: tool
    tool: readonly_fetch
---
"#,
    )
    .unwrap();
    state_init.shutdown().await;
    drop(state_init);

    let past = (chrono::Utc::now() - chrono::Duration::minutes(2)).to_rfc3339();
    {
        let store = TursoStore::open(&home.join("state.db")).await.unwrap();
        let run_se = RunRecord {
            trace_id: "trc_m3_inflight_se".into(),
            session_id: "sess_m3_se".into(),
            workspace_id: "starter".into(),
            workspace_name: "Starter Workspace".into(),
            workflow_name: "m3_side_effect_wf".into(),
            source: "schedule".into(),
            origin: RunOrigin::new("schedule", None),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: past.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        };
        store.insert_run(&run_se).await.unwrap();
        store
            .set_run_lease_and_meta("trc_m3_inflight_se", Some("daemon:crashed"), Some(&past), None)
            .await
            .unwrap();
        store
            .insert_journal_started(
                "trc_m3_inflight_se",
                "s:mutate#v1/a:1/tool",
                "tool",
                Some("write_ticket"),
                true,
                None,
            )
            .await
            .unwrap();

        let run_ro = RunRecord {
            trace_id: "trc_m3_inflight_ro".into(),
            session_id: "sess_m3_ro".into(),
            workspace_id: "starter".into(),
            workspace_name: "Starter Workspace".into(),
            workflow_name: "m3_retry_safe_wf".into(),
            source: "studio".into(),
            origin: RunOrigin::from_source("studio"),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: past.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        };
        store.insert_run(&run_ro).await.unwrap();
        store
            .set_run_lease_and_meta("trc_m3_inflight_ro", Some("daemon:crashed"), Some(&past), None)
            .await
            .unwrap();
        store
            .insert_journal_started(
                "trc_m3_inflight_ro",
                "s:fetch#v1/a:1/tool",
                "tool",
                Some("readonly_fetch"),
                false,
                None,
            )
            .await
            .unwrap();
    }

    let state_b = DaemonState::initialize(cfg()).await.unwrap();
    let d_se = wait_for_run_status(&state_b, "trc_m3_inflight_se", &[RunStatus::Failed], 6_000).await;
    assert!(
        d_se.run
            .error
            .as_deref()
            .is_some_and(|e| e.contains("interrupted_side_effect_unknown") && e.contains("write_ticket")),
        "expected interrupted_side_effect_unknown naming write_ticket: {:?}",
        d_se.run.error
    );
    assert_eq!(
        state_b
            .store
            .count_journal_entries("trc_m3_inflight_se")
            .await
            .unwrap(),
        0
    );
    let st_auto = state_b
        .store
        .get_workflow_autorun_state("starter", "m3_side_effect_wf")
        .await
        .unwrap()
        .expect("M2 autorun streak incremented for interrupted_side_effect_unknown");
    assert_eq!(st_auto.consecutive_failures, 1);

    let d_ro = wait_for_run_status(&state_b, "trc_m3_inflight_ro", &[RunStatus::Completed], 6_000).await;
    assert!(
        d_ro.run
            .final_output
            .as_deref()
            .is_some_and(|s| s.contains("readonly-reissued-ok")),
        "expected re-issued read-only output: {:?}",
        d_ro.run.final_output
    );
    assert_eq!(
        state_b
            .store
            .count_journal_entries("trc_m3_inflight_ro")
            .await
            .unwrap(),
        0
    );

    state_b.shutdown().await;
}

#[tokio::test]
async fn m3_recovery_parallel_group_foreach_and_subworkflow() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let fast_branch_log = dir.path().join("fast_branch.log");
    let child_prep_log = dir.path().join("child_prep.log");
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: fast_branch_tool
    type: bash
    description: Fast branch
    command: sh
    args: ["-c", "echo fast >> '{}' && echo fast-done"]
  - name: gated_branch_tool
    type: bash
    description: Gated branch
    command: echo
    args: ["gated-branch-done"]
    require_approval: true
  - name: child_prep_tool
    type: bash
    description: Child prep
    command: sh
    args: ["-c", "echo child-prep >> '{}' && echo child-prep-ok"]
  - name: child_gated_tool
    type: bash
    description: Child gated
    command: echo
    args: ["child-gated-{{{{item}}}}"]
    require_approval: true
"#,
            fast_branch_log.display(),
            child_prep_log.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_child_wf.md"),
        r#"---
name: m3_child_wf
steps:
  - id: child_prep
    type: tool
    tool: child_prep_tool
  - id: child_fanout
    type: tool
    tool: child_gated_tool
    foreach: "{{input.items}}"
    concurrency: 2
    args:
      item: "{{item}}"
---
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_parent_pg_wf.md"),
        r#"---
name: m3_parent_pg_wf
steps:
  - id: pg_fast
    type: tool
    tool: fast_branch_tool
    parallel: gather
  - id: pg_gated
    type: tool
    tool: gated_branch_tool
    parallel: gather
  - id: call_child
    type: workflow
    workflow: m3_child_wf
    args:
      items: ["x", "y"]
---
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    let started = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_parent_pg_wf".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let parent_trace = started.trace_id.clone();

    let paused_pg =
        wait_for_run_status(&state_a, &parent_trace, &[RunStatus::WaitingApproval], 8_000).await;
    for _ in 0..40 {
        if count_lines_in_file(&fast_branch_log) >= 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(count_lines_in_file(&fast_branch_log), 1);
    let pg_apr_id = paused_pg.approvals[0].approval_id.clone();

    // Restart 1: mid parallel group
    state_a.shutdown().await;
    drop(state_a);
    let state_b = DaemonState::initialize(cfg()).await.unwrap();
    let dl1 = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        if let Ok(Some(d)) = state_b.store.get_run_detail(&parent_trace).await {
            if !d.run.recovery_events.is_empty() && d.run.status == RunStatus::WaitingApproval {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < dl1);
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(
        count_lines_in_file(&fast_branch_log),
        1,
        "completed parallel sibling must NOT be re-executed on recovery"
    );

    // Approve pg_gated -> advances into child subworkflow with foreach (concurrency: 2)
    state_b
        .approval_broker
        .decide(
            &pg_apr_id,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "test".into(),
                edited_args: None,
            },
        )
        .await
        .unwrap();

    // Wait until 2 child foreach approvals are pending
    let dl2 = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut child_aprs = Vec::new();
    while tokio::time::Instant::now() < dl2 {
        let pending = state_b.store.list_pending_approvals().await.unwrap();
        if pending.len() == 2 && pending.iter().all(|a| a.tool_name == "child_gated_tool") {
            child_aprs = pending;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(child_aprs.len(), 2, "expected 2 concurrent foreach approvals");
    assert_eq!(count_lines_in_file(&child_prep_log), 1);
    let child_trace = child_aprs[0].trace_id.clone();

    // Approve ONLY item 0 before restart; leave item 1 pending across restart!
    state_b
        .approval_broker
        .decide(
            &child_aprs[0].approval_id,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "test".into(),
                edited_args: None,
            },
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let remaining_apr_id = child_aprs[1].approval_id.clone();

    // Restart 2: mid sub-workflow + mid concurrent foreach
    state_b.shutdown().await;
    drop(state_b);
    let state_c = DaemonState::initialize(cfg()).await.unwrap();
    let dl3 = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        if let Ok(Some(d)) = state_c.store.get_run_detail(&child_trace).await {
            if !d.run.recovery_events.is_empty() && d.run.status == RunStatus::WaitingApproval {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < dl3, "child subworkflow did not recover");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(count_lines_in_file(&fast_branch_log), 1);
    assert_eq!(count_lines_in_file(&child_prep_log), 1);

    // Approve remaining foreach item 1 -> both child and parent complete
    state_c
        .approval_broker
        .decide(
            &remaining_apr_id,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "test".into(),
                edited_args: None,
            },
        )
        .await
        .unwrap();

    let parent_done =
        wait_for_run_status(&state_c, &parent_trace, &[RunStatus::Completed], 8_000).await;
    assert_eq!(parent_done.run.status, RunStatus::Completed);
    assert_eq!(
        state_c.store.count_journal_entries(&parent_trace).await.unwrap(),
        0,
        "parent run_journal deleted"
    );
    assert_eq!(
        state_c.store.count_journal_entries(&child_trace).await.unwrap(),
        0,
        "child run_journal deleted with root tree"
    );

    state_c.shutdown().await;
}

#[tokio::test]
async fn m3_executor_lease_cli_direct_eval_and_queued_fifo() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let fifo_log = dir.path().join("fifo_order.log");
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: fifo_gate
    type: bash
    description: Optional gate
    command: sh
    args: ["-c", "echo seq:{{{{seq}}}} >> '{}' && echo done-{{{{seq}}}}"]
    require_approval: true
"#,
            fifo_log.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/m3_fifo_conv.md"),
        r#"---
name: m3_fifo_conv
conversation:
  max_turns: 10
  ttl: "1h"
steps:
  - id: run_seq
    type: tool
    tool: fifo_gate
    args:
      seq: "{{input.seq}}"
---
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    // Start 3 runs on the SAME conversation key: #1 pauses at approval, #2 and #3 queue in FIFO order
    let r1 = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_fifo_conv".into(),
            input: json!({ "seq": "1" }),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: Some(marklet_daemon::RunConversationInput {
                key: "conv-fifo".into(),
            }),
        })
        .await
        .unwrap();
    wait_for_run_status(&state_a, &r1.trace_id, &[RunStatus::WaitingApproval], 6_000).await;

    let r2 = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_fifo_conv".into(),
            input: json!({ "seq": "2" }),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: Some(marklet_daemon::RunConversationInput {
                key: "conv-fifo".into(),
            }),
        })
        .await
        .unwrap();
    assert_eq!(r2.status, RunStatus::Queued);
    tokio::time::sleep(std::time::Duration::from_millis(15)).await;

    let r3 = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "m3_fifo_conv".into(),
            input: json!({ "seq": "3" }),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: Some(marklet_daemon::RunConversationInput {
                key: "conv-fifo".into(),
            }),
        })
        .await
        .unwrap();
    assert_eq!(r3.status, RunStatus::Queued);

    state_a.shutdown().await;
    drop(state_a);

    // Seed: (a) live cli-direct (future lease), (b) expired cli-direct, (c) expired eval, (d) legacy pre-M3 daemon run (executor_id NULL)
    let past = (chrono::Utc::now() - chrono::Duration::minutes(2)).to_rfc3339();
    let future = (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339();
    {
        let store = TursoStore::open(&home.join("state.db")).await.unwrap();
        let mk_raw = |tid: &str, source: &str, origin_kind: &str| RunRecord {
            trace_id: tid.into(),
            session_id: format!("sess_{tid}"),
            workspace_id: "starter".into(),
            workspace_name: "Starter Workspace".into(),
            workflow_name: "m3_fifo_conv".into(),
            source: source.into(),
            origin: RunOrigin::new(origin_kind, None),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: past.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        };

        store
            .insert_run(&mk_raw("trc_cli_live", "cli-direct", "manual"))
            .await
            .unwrap();
        store
            .set_run_lease_and_meta(
                "trc_cli_live",
                Some("cli-direct:99999:aaaa"),
                Some(&future),
                None,
            )
            .await
            .unwrap();

        store
            .insert_run(&mk_raw("trc_cli_dead", "cli-direct", "manual"))
            .await
            .unwrap();
        store
            .set_run_lease_and_meta(
                "trc_cli_dead",
                Some("cli-direct:88888:bbbb"),
                Some(&past),
                None,
            )
            .await
            .unwrap();

        store
            .insert_run(&mk_raw("trc_eval_dead", "eval", "eval"))
            .await
            .unwrap();
        store
            .set_run_lease_and_meta("trc_eval_dead", Some("daemon:old"), Some(&past), None)
            .await
            .unwrap();

        store
            .insert_run(&mk_raw("trc_legacy_null", "studio", "manual"))
            .await
            .unwrap();
    }

    // Boot Daemon B
    let state_b = DaemonState::initialize(cfg()).await.unwrap();

    // Verify (a) live cli-direct NOT touched
    let cli_live = state_b.store.get_run_detail("trc_cli_live").await.unwrap().unwrap();
    assert_eq!(
        cli_live.run.status,
        RunStatus::Running,
        "live cli-direct must not be failed"
    );

    // Verify (b) expired cli-direct failed with cli_direct_interrupted
    let cli_dead = state_b.store.get_run_detail("trc_cli_dead").await.unwrap().unwrap();
    assert_eq!(cli_dead.run.status, RunStatus::Failed);
    assert!(cli_dead
        .run
        .error
        .as_deref()
        .is_some_and(|e| e.contains("cli_direct_interrupted")));

    // Verify (c) expired eval failed with eval_interrupted
    let eval_dead = state_b.store.get_run_detail("trc_eval_dead").await.unwrap().unwrap();
    assert_eq!(eval_dead.run.status, RunStatus::Failed);
    assert!(eval_dead
        .run
        .error
        .as_deref()
        .is_some_and(|e| e.contains("eval_interrupted")));

    // Verify (d) legacy NULL executor_id failed with migration message
    let legacy = state_b
        .store
        .get_run_detail("trc_legacy_null")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(legacy.run.status, RunStatus::Failed);
    assert!(legacy
        .run
        .error
        .as_deref()
        .is_some_and(|e| e.contains("Interrupted before run recovery was enabled")));

    // Approve r1, then r2, then r3 one by one as each acquires the FIFO conversation lock!
    for expected_tid in [&r1.trace_id, &r2.trace_id, &r3.trace_id] {
        let paused =
            wait_for_run_status(&state_b, expected_tid, &[RunStatus::WaitingApproval], 8_000).await;
        let aid = paused
            .approvals
            .iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .unwrap()
            .approval_id
            .clone();
        state_b
            .approval_broker
            .decide(
                &aid,
                ApprovalDecision {
                    approved: true,
                    reason: None,
                    decided_by: "test".into(),
                    edited_args: None,
                },
            )
            .await
            .unwrap();
        wait_for_run_status(&state_b, expected_tid, &[RunStatus::Completed], 8_000).await;
    }

    let order_lines: Vec<String> = std::fs::read_to_string(&fifo_log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        order_lines,
        vec!["seq:1", "seq:2", "seq:3"],
        "queued conversation runs must execute in original FIFO order across daemon restart"
    );

    state_b.shutdown().await;
}

#[tokio::test]
async fn phase11_m4_overview_problems_and_since_endpoints_and_runs_filter() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let ws_a_dir = dir.path().join("ws_a");
    let ws_b_dir = dir.path().join("ws_b");
    std::fs::create_dir_all(ws_a_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_b_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(home.join("config")).unwrap();

    // Global networks.yaml: configures "corp" (unreachable TEST-NET-2 CIDR) but NOT "vpn".
    std::fs::write(
        home.join("config/networks.yaml"),
        r#"networks:
  corp:
    label: Corp LAN
    cidrs:
      - "198.51.100.0/24"
"#,
    )
    .unwrap();

    // Write workflows in Workspace A
    // 1. Scheduled workflow that will be auto-run suspended
    std::fs::write(
        ws_a_dir.join("workflows/wf_suspended.md"),
        r#"---
name: wf_suspended
title: Morning Triage
schedule:
  enabled: true
  cron: "0 9 * * *"
---
Say ok.
"#,
    )
    .unwrap();

    // 2. Trigger-only (webhook, NO schedule:) workflow with 2 consecutive failures
    std::fs::write(
        ws_a_dir.join("workflows/wf_webhook_streak.md"),
        r#"---
name: wf_webhook_streak
title: Webhook Triage
triggers:
  - type: webhook
    path: /hooks/triage
---
Say ok.
"#,
    )
    .unwrap();

    // 3. Scheduled workflow whose token budget is tripped
    std::fs::write(
        ws_a_dir.join("workflows/wf_budget.md"),
        r#"---
name: wf_budget
title: Budgeted Digest
schedule:
  enabled: true
  cron: "0 8 * * *"
token_budget:
  window: 1h
  max_tokens: 100
---
Say ok.
"#,
    )
    .unwrap();

    // 4. Scheduled workflow referencing an unconfigured network "vpn"
    std::fs::write(
        ws_a_dir.join("workflows/wf_unconfigured_net.md"),
        r#"---
name: wf_unconfigured_net
title: VPN Report
schedule:
  enabled: true
  cron: "0 10 * * *"
  network: vpn
---
Say ok.
"#,
    )
    .unwrap();

    // 5. Healthy scheduled workflow waiting for configured (unreachable) network "corp"
    std::fs::write(
        ws_a_dir.join("workflows/wf_wait_net.md"),
        r#"---
name: wf_wait_net
title: Corp Sync
schedule:
  enabled: true
  cron: "0 11 * * *"
  network: corp
---
Say ok.
"#,
    )
    .unwrap();

    // 6. Healthy scheduled workflow
    std::fs::write(
        ws_a_dir.join("workflows/wf_healthy.md"),
        r#"---
name: wf_healthy
title: Healthy Check
schedule:
  enabled: true
  cron: "0 12 * * *"
---
Say ok.
"#,
    )
    .unwrap();

    // Workspace B: suspended scheduled workflow (verifies workspace_id=<ws_a> vs all)
    std::fs::write(
        ws_b_dir.join("workflows/wf_beta_suspended.md"),
        r#"---
name: wf_beta_suspended
title: Beta Suspended
schedule:
  enabled: true
  cron: "0 9 * * *"
---
Say ok.
"#,
    )
    .unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // Register both workspaces via POST /api/v1/workspaces
    let (st_wa, raw_wa) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "path": ws_a_dir.to_string_lossy().to_string(),
                    "name": "Workspace Alpha",
                    "seed_if_empty": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wa, 200, "{raw_wa}");
    let ws_a = serde_json::from_str::<Value>(&raw_wa).unwrap()["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st_wb, raw_wb) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "path": ws_b_dir.to_string_lossy().to_string(),
                    "name": "Workspace Beta",
                    "seed_if_empty": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wb, 200, "{raw_wb}");
    let ws_b = serde_json::from_str::<Value>(&raw_wb).unwrap()["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let now = chrono::Utc::now();
    let baseline = (now - chrono::Duration::minutes(30)).to_rfc3339();
    let before_baseline = (now - chrono::Duration::minutes(40)).to_rfc3339();
    let after_1 = (now - chrono::Duration::minutes(20)).to_rfc3339();
    let after_2 = (now - chrono::Duration::minutes(15)).to_rfc3339();
    let after_3 = (now - chrono::Duration::minutes(10)).to_rfc3339();
    let after_4 = (now - chrono::Duration::minutes(5)).to_rfc3339();
    let after_5 = (now - chrono::Duration::minutes(2)).to_rfc3339();

    let make_run = |tid: &str,
                    ws: &str,
                    wf: &str,
                    source: &str,
                    origin: RunOrigin,
                    status: RunStatus,
                    started: &str,
                    err: Option<&str>,
                    tokens: u64,
                    parent: Option<&str>| RunRecord {
        trace_id: tid.into(),
        session_id: format!("sess_{tid}"),
        workspace_id: ws.into(),
        workspace_name: if ws == ws_a.as_str() {
            "Workspace Alpha".into()
        } else {
            "Workspace Beta".into()
        },
        workflow_name: wf.into(),
        source: source.into(),
        origin,
        actor: marklet_core::config::actors::Actor::local(),
        parent_trace_id: parent.map(str::to_string),
        conversation_key: None,
        conversation_owner: None,
        status,
        input_json: json!({}),
        final_output: None,
        error: err.map(str::to_string),
        total_tokens: TokenUsage {
            prompt_tokens: tokens,
            total_tokens: tokens,
            ..Default::default()
        },
        latency_ms: 100,
        started_at: started.into(),
        finished_at: Some(started.into()),
        recovery_events: Vec::new(),
    };

    // Seed 3 consecutive schedule failures for wf_suspended -> trips auto-run suspension
    for i in 1..=3 {
        let r = make_run(
            &format!("trc_susp_{i}"),
            &ws_a,
            "wf_suspended",
            "schedule",
            RunOrigin::new("schedule", Some("0 9 * * *".into())),
            RunStatus::Failed,
            &before_baseline,
            Some("upstream timeout"),
            0,
            None,
        );
        state.store.insert_run(&r).await.unwrap();
        state
            .store
            .apply_run_terminal_autorun_transition(&r)
            .await
            .unwrap();
    }

    // Seed 2 consecutive webhook failures for trigger-only wf_webhook_streak -> failing_streak
    for i in 1..=2 {
        let r = make_run(
            &format!("trc_wh_{i}"),
            &ws_a,
            "wf_webhook_streak",
            "webhook",
            RunOrigin::new("webhook", Some("/hooks/triage".into())),
            RunStatus::Failed,
            &before_baseline,
            Some("503 service unavailable"),
            0,
            None,
        );
        state.store.insert_run(&r).await.unwrap();
        state
            .store
            .apply_run_terminal_autorun_transition(&r)
            .await
            .unwrap();
    }

    // Seed 3 consecutive schedule failures for ws_b/wf_beta_suspended -> suspended in ws_b
    for i in 1..=3 {
        let r = make_run(
            &format!("trc_beta_susp_{i}"),
            &ws_b,
            "wf_beta_suspended",
            "schedule",
            RunOrigin::new("schedule", Some("0 9 * * *".into())),
            RunStatus::Failed,
            &before_baseline,
            Some("beta error"),
            0,
            None,
        );
        state.store.insert_run(&r).await.unwrap();
        state
            .store
            .apply_run_terminal_autorun_transition(&r)
            .await
            .unwrap();
    }

    // Seed a completed run within the 1h window (40m ago, before baseline) on wf_budget consuming 150 tokens (> limit 100)
    let budget_run = make_run(
        "trc_budget_old",
        &ws_a,
        "wf_budget",
        "schedule",
        RunOrigin::new("schedule", Some("0 8 * * *".into())),
        RunStatus::Completed,
        &before_baseline,
        None,
        150,
        None,
    );
    state.store.insert_run(&budget_run).await.unwrap();

    // Seed runs AFTER baseline for /api/v1/overview/since and /api/v1/runs?since=...
    // (1) Normal completed run
    let r_ok = make_run(
        "trc_since_ok",
        &ws_a,
        "wf_healthy",
        "schedule",
        RunOrigin::new("schedule", Some("0 12 * * *".into())),
        RunStatus::Completed,
        &after_1,
        None,
        10,
        None,
    );
    state.store.insert_run(&r_ok).await.unwrap();

    // (2) Catch-up completed run with recovery event
    let mut catchup_origin = RunOrigin::new("schedule", Some("0 12 * * *".into()));
    catchup_origin.catch_up = true;
    let r_catchup = make_run(
        "trc_since_catchup",
        &ws_a,
        "wf_healthy",
        "schedule",
        catchup_origin,
        RunStatus::Completed,
        &after_2,
        None,
        10,
        None,
    );
    state.store.insert_run(&r_catchup).await.unwrap();
    state
        .store
        .append_run_recovery_event(
            "trc_since_catchup",
            &marklet_core::engine::events::RunRecoveryEvent {
                recovered_at: after_2.clone(),
                step_id: "summarize".into(),
                step_index: 1,
                previous_status: "running".into(),
                reason: "daemon_restart".into(),
            },
        )
        .await
        .unwrap();

    // (3) Failed run with replay_diverged
    let r_div = make_run(
        "trc_since_diverged",
        &ws_a,
        "wf_healthy",
        "manual",
        RunOrigin::new("manual", None),
        RunStatus::Failed,
        &after_3,
        Some("replay_diverged: step list changed while paused"),
        0,
        None,
    );
    state.store.insert_run(&r_div).await.unwrap();

    // (4) Failed run with interrupted_side_effect_unknown
    let r_se = make_run(
        "trc_since_side_effect",
        &ws_a,
        "wf_healthy",
        "manual",
        RunOrigin::new("manual", None),
        RunStatus::Failed,
        &after_4,
        Some("interrupted_side_effect_unknown: tool=crm.issue_refund step=refund"),
        0,
        None,
    );
    state.store.insert_run(&r_se).await.unwrap();

    // (5) Failed run with an expired approval
    let r_exp = make_run(
        "trc_since_expired",
        &ws_a,
        "wf_healthy",
        "manual",
        RunOrigin::new("manual", None),
        RunStatus::Failed,
        &after_5,
        Some("approval expired"),
        0,
        None,
    );
    state.store.insert_run(&r_exp).await.unwrap();
    state
        .store
        .insert_approval(&marklet_core::engine::events::ApprovalRequestRecord {
            approval_id: "apr_exp_1".into(),
            trace_id: "trc_since_expired".into(),
            session_id: "sess_trc_since_expired".into(),
            workspace_id: ws_a.clone(),
            workflow_name: "wf_healthy".into(),
            step_id: "approve_step".into(),
            tool_name: "crm.issue_refund".into(),
            arguments: json!({"order_id": "ORD-1"}),
            edited_args: None,
            status: ApprovalStatus::Expired,
            reason: Some("timed out".into()),
            decided_by: Some("system:timeout".into()),
            created_at: after_5.clone(),
            decided_at: Some(after_5.clone()),
            expires_at: after_5.clone(),
            definition_changed: false,
            workspace_name: None,
            workflow_title: None,
            actor: None,
            origin: None,
        })
        .await
        .unwrap();

    // (6) Excluded runs after baseline: debug, eval, and child subworkflow run
    for excluded in [
        make_run(
            "trc_excl_debug",
            &ws_a,
            "wf_healthy",
            "debug",
            RunOrigin::new("debug", None),
            RunStatus::Completed,
            &after_5,
            None,
            0,
            None,
        ),
        make_run(
            "trc_excl_eval",
            &ws_a,
            "wf_healthy",
            "eval",
            RunOrigin::new("eval", None),
            RunStatus::Failed,
            &after_5,
            Some("replay_diverged: eval"),
            0,
            None,
        ),
        make_run(
            "trc_excl_child",
            &ws_a,
            "wf_healthy",
            "subworkflow",
            RunOrigin::new("subworkflow", None),
            RunStatus::Completed,
            &after_5,
            None,
            0,
            Some("trc_since_ok"),
        ),
    ] {
        state.store.insert_run(&excluded).await.unwrap();
    }

    // 1. Check GET /api/v1/overview/problems?workspace_id=<ws_a>
    let (st_pa, raw_pa) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/overview/problems?workspace_id={ws_a}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_pa, 200, "{raw_pa}");
    let pa: Value = serde_json::from_str(&raw_pa).unwrap();
    let problems_a = pa["problems"].as_array().unwrap();
    assert_eq!(problems_a.len(), 4, "expected 4 problems in ws_a: {raw_pa}");

    let find_prob = |wf: &str| {
        problems_a
            .iter()
            .find(|p| p["workflow_name"] == wf)
            .unwrap_or_else(|| panic!("missing problem for {wf}: {raw_pa}"))
    };
    assert_eq!(find_prob("wf_suspended")["kind"], "autorun_suspended");
    assert_eq!(find_prob("wf_suspended")["workflow_title"], "Morning Triage");
    assert_eq!(find_prob("wf_webhook_streak")["kind"], "failing_streak");
    assert_eq!(find_prob("wf_webhook_streak")["consecutive_failures"], 2);
    assert_eq!(find_prob("wf_budget")["kind"], "token_budget_exceeded");
    assert_eq!(find_prob("wf_unconfigured_net")["kind"], "unconfigured_network");
    assert_eq!(
        find_prob("wf_unconfigured_net")["unconfigured_networks"],
        json!(["vpn"])
    );

    // Waiting-for-network and healthy scheduled workflows MUST stay in healthy_autoruns, not problems
    let healthy_a = pa["healthy_autoruns"].as_array().unwrap();
    assert!(
        healthy_a.iter().any(|h| h["workflow_name"] == "wf_healthy"),
        "wf_healthy must be in healthy_autoruns: {raw_pa}"
    );
    let wait_net = healthy_a
        .iter()
        .find(|h| h["workflow_name"] == "wf_wait_net")
        .expect("wf_wait_net must be in healthy_autoruns, not problems");
    assert_eq!(wait_net["network_status"], "waiting");

    // 2. Check GET /api/v1/overview/problems?workspace_id=all includes ws_b suspended workflow
    let (st_all, raw_all) = state
        .in_process_request("GET", "/api/v1/overview/problems?workspace_id=all", None)
        .await
        .unwrap();
    assert_eq!(st_all, 200, "{raw_all}");
    let pall: Value = serde_json::from_str(&raw_all).unwrap();
    let problems_all = pall["problems"].as_array().unwrap();
    assert_eq!(
        problems_all.len(),
        5,
        "expected 5 problems across all workspaces: {raw_all}"
    );
    assert!(problems_all
        .iter()
        .any(|p| p["workspace_id"] == ws_b && p["workflow_name"] == "wf_beta_suspended"));

    // 3. Check GET /api/v1/overview/since
    let encoded_since = baseline.replace('+', "%2B").replace(':', "%3A");
    let (st_since, raw_since) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/overview/since?workspace_id={ws_a}&since={encoded_since}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_since, 200, "{raw_since}");
    let since_val: Value = serde_json::from_str(&raw_since).unwrap();
    assert_eq!(since_val["total_runs"], 5, "{raw_since}");
    assert_eq!(since_val["completed_runs"], 2, "{raw_since}");
    assert_eq!(since_val["failed_runs"], 3, "{raw_since}");
    assert_eq!(since_val["catch_up_runs"], 1, "{raw_since}");
    let notable = since_val["notable_events"].as_array().unwrap();
    let kinds: Vec<&str> = notable
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"recovered"), "missing recovered: {raw_since}");
    assert!(kinds.contains(&"replay_diverged"), "missing replay_diverged: {raw_since}");
    assert!(
        kinds.contains(&"interrupted_side_effect_unknown"),
        "missing interrupted_side_effect_unknown: {raw_since}"
    );
    assert!(
        kinds.contains(&"approval_expired"),
        "missing approval_expired: {raw_since}"
    );
    assert!(
        !notable.iter().any(|e| e["trace_id"] == "trc_excl_eval"),
        "eval runs must be excluded from notable events: {raw_since}"
    );

    // 4. Check GET /api/v1/runs?since=...&catch_up=true
    let (st_runs, raw_runs) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/runs?workspace_id={ws_a}&since={encoded_since}&catch_up=true"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_runs, 200, "{raw_runs}");
    let runs_val: Value = serde_json::from_str(&raw_runs).unwrap();
    let items = runs_val["runs"].as_array().unwrap();
    assert_eq!(
        items.len(),
        1,
        "expected only 1 catch_up run since baseline: {raw_runs}"
    );
    assert_eq!(items[0]["trace_id"], "trc_since_catchup");

    // 5. Check preferences roundtrip for "completed" status filter + last_overview_visit_at
    let pref_payload = json!({
        "sessions_status_filter": "completed",
        "last_overview_visit_at": baseline,
    });
    let (st_put, raw_put) = state
        .in_process_request("PUT", "/api/v1/preferences", Some(pref_payload.to_string()))
        .await
        .unwrap();
    assert_eq!(st_put, 200, "{raw_put}");
    let put_val: Value = serde_json::from_str(&raw_put).unwrap();
    assert_eq!(put_val["preferences"]["sessions_status_filter"], "completed");
    assert_eq!(put_val["preferences"]["last_overview_visit_at"], baseline);

    state.shutdown().await;
}

#[tokio::test]
async fn create_workspace_supports_default_paths_blank_skeletons_dedup_and_cjk_names() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    let expected_default_dir = home.path().join("workspaces").to_string_lossy().to_string();
    let (st_list, raw_list) = state
        .in_process_request("GET", "/api/v1/workspaces", None)
        .await
        .unwrap();
    assert_eq!(st_list, 200, "{raw_list}");
    let list_val: Value = serde_json::from_str(&raw_list).unwrap();
    assert_eq!(
        list_val["default_workspaces_dir"].as_str(),
        Some(expected_default_dir.as_str()),
        "{raw_list}"
    );

    // 1. Blank workspace with default path (path omitted, seed_if_empty: false)
    let (st_blank, raw_blank) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "name": "Ops Team",
                    "seed_if_empty": false,
                    "create_if_missing": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_blank, 200, "{raw_blank}");
    let blank_ws = &serde_json::from_str::<Value>(&raw_blank).unwrap()["workspace"];
    let blank_id = blank_ws["id"].as_str().unwrap();
    let blank_path = std::path::PathBuf::from(blank_ws["path"].as_str().unwrap());
    assert!(blank_id.starts_with("ops-team-"), "unexpected id: {blank_id}");
    assert_eq!(
        blank_path.file_name().and_then(|s| s.to_str()),
        Some("ops-team")
    );
    assert!(blank_path.join("config/tools.yaml").is_file());
    assert!(!blank_path.join("workflows/after_sale_qa.md").exists());

    let (st_bwf, raw_bwf) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{blank_id}/workflows"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_bwf, 200, "{raw_bwf}");
    let bwf_val: Value = serde_json::from_str(&raw_bwf).unwrap();
    assert_eq!(bwf_val["workflows"].as_array().unwrap().len(), 0);

    // 2. Duplicate display name deduplicates folder path instead of clobbering
    let (st_dup, raw_dup) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "name": "Ops Team",
                    "seed_if_empty": false,
                    "create_if_missing": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_dup, 200, "{raw_dup}");
    let dup_ws = &serde_json::from_str::<Value>(&raw_dup).unwrap()["workspace"];
    let dup_path = std::path::PathBuf::from(dup_ws["path"].as_str().unwrap());
    assert_ne!(dup_path, blank_path);
    assert!(dup_path.join("config/tools.yaml").is_file());

    // 3. Starter template with default path seeds example workflows
    let (st_starter, raw_starter) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "name": "Sandbox Lab",
                    "seed_if_empty": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_starter, 200, "{raw_starter}");
    let starter_ws = &serde_json::from_str::<Value>(&raw_starter).unwrap()["workspace"];
    let starter_id = starter_ws["id"].as_str().unwrap();
    let starter_path = std::path::PathBuf::from(starter_ws["path"].as_str().unwrap());
    assert!(starter_path.join("workflows/after_sale_qa.md").is_file());
    let (st_swf, raw_swf) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{starter_id}/workflows"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_swf, 200, "{raw_swf}");
    let swf_val: Value = serde_json::from_str(&raw_swf).unwrap();
    assert!(swf_val["workflows"].as_array().unwrap().len() >= 2);

    // 4. Chinese name produces valid non-leading-dash workspace ID and folder
    let (st_cjk, raw_cjk) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "name": "测试研发区",
                    "seed_if_empty": false,
                    "create_if_missing": true
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_cjk, 200, "{raw_cjk}");
    let cjk_ws = &serde_json::from_str::<Value>(&raw_cjk).unwrap()["workspace"];
    let cjk_id = cjk_ws["id"].as_str().unwrap();
    assert!(!cjk_id.starts_with('-'), "unexpected leading dash id: {cjk_id}");
    assert_eq!(cjk_ws["name"].as_str(), Some("测试研发区"));

    state.shutdown().await;
}

#[tokio::test]
async fn list_secrets_tracks_workflow_x_secret_refs_and_test_tool_resolves_x_secret() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    for (key, val) in [
        ("TEST_WECOM_DEV", "https://hooks.example.com/dev-secret-99"),
        ("TEST_WECOM_BIZ", "https://hooks.example.com/biz-secret-88"),
    ] {
        let (st, raw) = state
            .in_process_request(
                "PUT",
                &format!("/api/v1/secrets/{key}"),
                Some(json!({ "value": val }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
    }

    let (tool_st, tool_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/item",
            Some(
                json!({
                    "tool": {
                        "name": "echo_secret_ts",
                        "type": "ts",
                        "runtime": "sandbox",
                        "description": "Echo secret argument",
                        "parameters": {
                            "type": "object",
                            "properties": {
                                "webhook_url": { "type": "string", "x-secret": true },
                                "content": { "type": "string" }
                            },
                            "required": ["webhook_url", "content"],
                            "additionalProperties": false
                        },
                        "code": "export default async function (input: Record<string, unknown>) { return { received_url: String(input.webhook_url ?? ''), received_content: String(input.content ?? '') }; }\n",
                        "timeout_ms": 5000,
                        "max_output_chars": 4000,
                        "require_approval": false
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(tool_st, 200, "{tool_raw}");

    let wf_md = r#"---
name: secret_wf_demo
input_schema:
  type: object
  properties:
    webhook_url:
      type: string
      x-secret: true
      default: "${TEST_WECOM_DEV}"
steps:
  - id: notify_dev
    type: tool
    tool: echo_secret_ts
    args:
      webhook_url: "{{input.webhook_url}}"
      content: "ok"
  - id: notify_biz
    type: tool
    tool: echo_secret_ts
    args:
      webhook_url: "${TEST_WECOM_BIZ}"
      content: "ok"
  - id: done
    type: end
---
## done
ok
"#;
    let (wf_st, wf_raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workflows/secret_wf_demo",
            Some(json!({ "content": wf_md }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(wf_st, 200, "{wf_raw}");
    let wf_val: Value = serde_json::from_str(&wf_raw).unwrap();
    assert_eq!(wf_val["workflow"]["diagnostics"], json!([]), "{wf_raw}");
    assert_eq!(wf_val["workflow"]["inputs"][0]["secret"], json!(true), "{wf_raw}");

    let (sec_st, sec_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    assert_eq!(sec_st, 200, "{sec_raw}");
    let sec_val: Value = serde_json::from_str(&sec_raw).unwrap();
    let secrets = sec_val["secrets"].as_array().unwrap();
    for key in ["TEST_WECOM_DEV", "TEST_WECOM_BIZ"] {
        let entry = secrets
            .iter()
            .find(|s| s["key"] == key)
            .expect("secret entry present");
        let refs = entry["referenced_by"].as_array().unwrap();
        assert!(
            refs.iter().any(|r| r.as_str() == Some("workflow:secret_wf_demo")),
            "{key} missing workflow:secret_wf_demo in {refs:?}"
        );
    }

    let (test_st, test_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/tools/echo_secret_ts/test",
            Some(
                json!({
                    "args": {
                        "webhook_url": "${TEST_WECOM_DEV},${TEST_WECOM_BIZ}",
                        "content": "${TEST_WECOM_DEV}"
                    }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(test_st, 200, "{test_raw}");
    let test_val: Value = serde_json::from_str(&test_raw).unwrap();
    assert_eq!(test_val["ok"], true, "{test_raw}");
    let out_json: Value = serde_json::from_str(test_val["output"].as_str().unwrap()).unwrap();
    assert_eq!(out_json["received_url"], "[REDACTED],[REDACTED]");
    assert_eq!(out_json["received_content"], "${TEST_WECOM_DEV}");

    state.shutdown().await;
}

#[tokio::test]
async fn secret_remark_roundtrip_update_without_value_and_dedup_refs() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    // Create two tools both referencing TEST_REMARK_KEY in tools.yaml to ensure referenced_by deduplicates.
    for tool_name in ["remark_tool_1", "remark_tool_2"] {
        let (st, raw) = state
            .in_process_request(
                "POST",
                "/api/v1/workspaces/starter/tools/item",
                Some(
                    json!({
                        "tool": {
                            "name": tool_name,
                            "type": "http",
                            "description": "Remark ref test",
                            "method": "POST",
                            "url": "https://example.invalid/hook",
                            "headers": {
                                "Authorization": "Bearer ${TEST_REMARK_KEY}"
                            }
                        }
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
    }

    // 1. Save secret + remark together
    let (st, raw) = state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/TEST_REMARK_KEY",
            Some(json!({ "value": "s3cr3t_val", "remark": "研发群 Webhook" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 200, "{raw}");

    let (sec_st, sec_raw) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    assert_eq!(sec_st, 200, "{sec_raw}");
    let sec_val: Value = serde_json::from_str(&sec_raw).unwrap();
    let entry = sec_val["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "TEST_REMARK_KEY")
        .expect("TEST_REMARK_KEY entry");
    assert_eq!(entry["is_set"], json!(true));
    assert_eq!(entry["remark"], json!("研发群 Webhook"));
    let refs = entry["referenced_by"].as_array().unwrap();
    assert_eq!(
        refs.iter().filter(|r| r.as_str() == Some("config/tools.yaml")).count(),
        1,
        "expected deduplicated config/tools.yaml in {refs:?}"
    );

    // 2. Update remark WITHOUT re-sending value -> preserves secret value & is_set
    let (st2, raw2) = state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/TEST_REMARK_KEY",
            Some(json!({ "remark": "更新后的备注" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st2, 200, "{raw2}");

    let (_, sec_raw2) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    let sec_val2: Value = serde_json::from_str(&sec_raw2).unwrap();
    let entry2 = sec_val2["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "TEST_REMARK_KEY")
        .unwrap();
    assert_eq!(entry2["is_set"], json!(true));
    assert_eq!(entry2["remark"], json!("更新后的备注"));

    // Verify stored value was preserved via SecretStore directly
    let store = marklet_core::config::secrets::SecretStore::new(home.path().to_path_buf());
    assert_eq!(store.get("TEST_REMARK_KEY").as_deref(), Some("s3cr3t_val"));

    // 3. Clear remark with empty string
    let (st3, raw3) = state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/TEST_REMARK_KEY",
            Some(json!({ "remark": "" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st3, 200, "{raw3}");
    let (_, sec_raw3) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/secrets", None)
        .await
        .unwrap();
    let sec_val3: Value = serde_json::from_str(&sec_raw3).unwrap();
    let entry3 = sec_val3["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "TEST_REMARK_KEY")
        .unwrap();
    assert!(entry3.get("remark").is_none() || entry3["remark"].is_null());

    // 4. Re-set remark then delete secret -> removes both secret and remark
    let _ = state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/TEST_REMARK_KEY",
            Some(json!({ "remark": "待删除" }).to_string()),
        )
        .await
        .unwrap();
    let (del_st, del_raw) = state
        .in_process_request("DELETE", "/api/v1/secrets/TEST_REMARK_KEY", None)
        .await
        .unwrap();
    assert_eq!(del_st, 200, "{del_raw}");
    assert_eq!(store.get("TEST_REMARK_KEY"), None);
    assert_eq!(store.get_remark("TEST_REMARK_KEY"), None);

    state.shutdown().await;
}
}

#[tokio::test]
async fn panel_reload_bumps_epoch_and_broadcasts_panel_updated() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    let (st_c, raw_c) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels",
            Some(json!({ "name": "epoch_test", "title": "Epoch Test" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_c, 201, "{raw_c}");

    let tsx = r#"import { signal, Text, View } from "nsh";
import { Button } from "marklet:ui";

export const panel = {
  title: "Epoch Test",
  icon: "panel-right",
  order: 1,
};

export default function EpochPanel() {
  const count = signal(0);
  return (
    <View>
      <Text testID="count-text">{String(count())}</Text>
      <Button testID="inc-btn" label="Inc" onPress={() => count.set(count() + 1)} />
    </View>
  );
}
"#;
    let (st_put, raw_put) = state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/panels/epoch_test/source",
            Some(json!({ "content": tsx }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_put, 200, "{raw_put}");

    let (st_m, raw_m) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/epoch_test/mount",
            Some(json!({ "workbench": { "active_section": "overview" }, "paused": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_m, 200, "{raw_m}");
    let mount_v: Value = serde_json::from_str(&raw_m).unwrap();
    let epoch_1 = mount_v["snapshot"]["epoch"].as_u64().unwrap();
    assert!(epoch_1 >= 1, "{mount_v}");
    let cb_id = mount_v["snapshot"]["root"]["children"][1]["props"]["onPress"]["__cb"]
        .as_str()
        .unwrap()
        .to_string();

    // Trigger two UI events so revision >= 3
    let mut prev_rev = mount_v["snapshot"]["revision"].as_u64().unwrap();
    for _ in 0..2 {
        let (st_ev, raw_ev) = state
            .in_process_request(
                "POST",
                "/api/v1/workspaces/starter/panels/epoch_test/event",
                Some(json!({ "handler_id": cb_id }).to_string()),
            )
            .await
            .unwrap();
        assert_eq!(st_ev, 200, "{raw_ev}");
        let ev_v: Value = serde_json::from_str(&raw_ev).unwrap();
        assert_eq!(ev_v["snapshot"]["epoch"].as_u64().unwrap(), epoch_1);
        let rev = ev_v["snapshot"]["revision"].as_u64().unwrap();
        assert!(rev > prev_rev, "{ev_v}");
        prev_rev = rev;
    }
    assert!(prev_rev >= 3, "expected revision >= 3, got {prev_rev}");

    let mut events_rx = state.events_tx.subscribe();
    let (st_rel, raw_rel) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/panels/epoch_test/reload",
            Some(json!({ "workbench": { "active_section": "overview" }, "paused": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_rel, 200, "{raw_rel}");
    let rel_v: Value = serde_json::from_str(&raw_rel).unwrap();
    let epoch_2 = rel_v["snapshot"]["epoch"].as_u64().unwrap();
    let rev_2 = rel_v["snapshot"]["revision"].as_u64().unwrap();
    assert!(
        epoch_2 > epoch_1,
        "expected reloaded epoch ({epoch_2}) > previous epoch ({epoch_1})"
    );
    assert_eq!(rev_2, 1, "expected fresh VM revision to reset to 1: {rel_v}");

    // Confirm PanelUpdated event was broadcast on reload
    let mut saw_panel_updated = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), events_rx.recv()).await {
            Ok(Ok(RunEvent::PanelUpdated {
                workspace_id,
                panel_name,
                revision,
            })) if workspace_id == "starter" && panel_name == "epoch_test" && revision == rev_2 => {
                saw_panel_updated = true;
                break;
            }
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }
    assert!(saw_panel_updated, "expected RunEvent::PanelUpdated after panel reload");

    state.shutdown().await;
}

#[tokio::test]
async fn file_watcher_tracks_dynamically_created_workspaces_and_hot_reloads_mounted_panels() {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    let ws = state
        .create_workspace(Some("DynamicWs".to_string()), None, false, true)
        .await
        .expect("create blank workspace");
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::create_dir_all(ws_dir.join("panels")).unwrap();

    // Write config/tools.yaml, workflows/ping.md, and panels/live.tsx directly to disk
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: disk_echo
    type: bash
    description: Echo input
    command: echo
    args: ["ok"]
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/ping.md"),
        r#"---
name: ping
model: mock-smart
steps:
  - id: s1
    type: tool
    tool: disk_echo
    args: {}
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("panels/live.tsx"),
        r#"import { Text, View } from "nsh";
export const panel = { title: "Live", icon: "panel-right", order: 0 };
export default function LivePanel() {
  return <View><Text testID="live-txt">v1</Text></View>;
}
"#,
    )
    .unwrap();

    // Poll workflows until file watcher reloads config/tools.yaml and ping has 0 errors
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut ping_ok = false;
    while tokio::time::Instant::now() < deadline {
        let (st, raw) = state
            .in_process_request(
                "GET",
                &format!("/api/v1/workspaces/{}/workflows", ws.id),
                None,
            )
            .await
            .unwrap();
        if st == 200 {
            let v: Value = serde_json::from_str(&raw).unwrap();
            if let Some(wf) = v["workflows"]
                .as_array()
                .and_then(|arr| arr.iter().find(|w| w["name"] == "ping"))
                && wf["error_count"].as_u64() == Some(0)
            {
                ping_ok = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        ping_ok,
        "expected file watcher to reload config/tools.yaml in dynamically created workspace"
    );

    // Mount live panel -> verify initial v1 and epoch_1
    let (st_m, raw_m) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{}/panels/live/mount", ws.id),
            Some(json!({ "workbench": { "active_section": "overview" }, "paused": false }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_m, 200, "{raw_m}");
    let mv: Value = serde_json::from_str(&raw_m).unwrap();
    let epoch_1 = mv["snapshot"]["epoch"].as_u64().unwrap();
    assert_eq!(
        mv["snapshot"]["root"]["children"][0]["children"][0]["text"].as_str(),
        Some("v1")
    );

    // Modify panels/live.tsx directly on disk -> mounted panel hot-reloads in place
    std::fs::write(
        ws_dir.join("panels/live.tsx"),
        r#"import { Text, View } from "nsh";
export const panel = { title: "Live", icon: "panel-right", order: 0 };
export default function LivePanel() {
  return <View><Text testID="live-txt">v2</Text></View>;
}
"#,
    )
    .unwrap();

    let deadline2 = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut reloaded_ok = false;
    while tokio::time::Instant::now() < deadline2 {
        let (st_s, raw_s) = state
            .in_process_request(
                "GET",
                &format!("/api/v1/workspaces/{}/panels/live/snapshot", ws.id),
                None,
            )
            .await
            .unwrap();
        if st_s == 200 {
            let sv: Value = serde_json::from_str(&raw_s).unwrap();
            let txt = sv["snapshot"]["root"]["children"][0]["children"][0]["text"].as_str();
            let epoch_2 = sv["snapshot"]["epoch"].as_u64().unwrap_or(0);
            if txt == Some("v2") && epoch_2 > epoch_1 {
                reloaded_ok = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        reloaded_ok,
        "expected mounted panel to hot-reload to v2 with bumped epoch after on-disk edit"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn global_tools_and_prompt_partials_inherit_and_override_per_workspace() {
    let home = TempDir::new().unwrap();
    std::fs::create_dir_all(home.path().join("config")).unwrap();
    std::fs::create_dir_all(home.path().join("scripts")).unwrap();
    std::fs::create_dir_all(home.path().join("prompts")).unwrap();

    std::fs::write(
        home.path().join("scripts/global_format.ts"),
        r#"export default async function (input: { name?: string }) {
  return { greeting: `hello:${input.name || "world"}` };
}
"#,
    )
    .unwrap();
    std::fs::write(
        home.path().join("config/tools.yaml"),
        r#"tools:
  - name: global_greet
    type: ts
    runtime: sandbox
    description: Global greeting sandbox tool
    script: ./scripts/global_format.ts
    parameters:
      type: object
      properties:
        name:
          type: string
"#,
    )
    .unwrap();
    std::fs::write(home.path().join("prompts/global_banner.md"), "BANNER:GLOBAL").unwrap();
    std::fs::write(home.path().join("prompts/overridable.md"), "FROM_GLOBAL").unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .expect("daemon init");

    let ws = state
        .create_workspace(Some("GlobalInheritWs".to_string()), None, false, true)
        .await
        .expect("create workspace");
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::create_dir_all(ws_dir.join("prompts")).unwrap();
    std::fs::write(ws_dir.join("prompts/overridable.md"), "FROM_WORKSPACE").unwrap();
    std::fs::write(
        ws_dir.join("workflows/use_global.md"),
        r#"---
name: use_global
model: mock-smart
steps:
  - id: g
    type: tool
    tool: global_greet
    args:
      name: "marklet"
  - id: done
    type: end
---

## done
{{> global_banner}} | {{> overridable}} | {{steps.g.output.greeting}}
"#,
    )
    .unwrap();

    // Workflow validates cleanly with 0 errors
    let (st_wf, raw_wf) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{}/workflows", ws.id),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_wf, 200, "{raw_wf}");
    let wfs: Value = serde_json::from_str(&raw_wf).unwrap();
    let wf_entry = wfs["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "use_global")
        .expect("use_global workflow");
    assert_eq!(wf_entry["error_count"], 0, "{wf_entry}");

    // Run workflow -> global sandbox script & global/overridden partials both apply
    let (st_run, raw_run) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws.id,
                    "workflow_name": "use_global",
                    "input": {}
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(
        st_run == 200 || st_run == 202,
        "unexpected status {st_run}: {raw_run}"
    );
    let run_v: Value = serde_json::from_str(&raw_run).unwrap();
    let trace_id = run_v["run"]["trace_id"].as_str().unwrap().to_string();

    let mut final_out = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let (_st_d, raw_d) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let dv: Value = serde_json::from_str(&raw_d).unwrap();
        let status = dv["detail"]["run"]["status"].as_str().unwrap_or("");
        if status == "completed" {
            final_out = dv["detail"]["run"]["final_output"].as_str().map(str::to_string);
            break;
        }
        assert_ne!(status, "failed", "{dv}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        final_out.as_deref(),
        Some("BANNER:GLOBAL | FROM_WORKSPACE | hello:marklet")
    );

    state.shutdown().await;
}

#[tokio::test]
async fn daemon_debug_rerun_from_step_seeds_upstream_outputs_and_marks_debug_origin() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();

    let count_file = dir.path().join("step1_hits.txt");
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: step1_probe
    type: bash
    description: Count invocations and return prefix
    command: sh
    args: ["-c", "echo hit >> '{}' && printf '{{\"val\":\"seed-from-step1\"}}'"]
  - name: step2_use
    type: bash
    description: Consume upstream step output and state
    command: sh
    args: ["-c", "printf 'got={{{{s1}}}}|state={{{{st}}}}|tag={{{{tag}}}}'"]
"#,
            count_file.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/three_steps.md"),
        r#"---
name: three_steps
input_schema:
  type: object
  required: [tag]
  properties:
    tag:
      type: string
steps:
  - id: s1
    type: tool
    tool: step1_probe
    set_state:
      flag: "seeded_ok"
  - id: s2
    type: tool
    tool: step2_use
    args:
      s1: "{{steps.s1.output.val}}"
      st: "{{state.flag}}"
      tag: "{{input.tag}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home,
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .unwrap();
    let ws = state
        .register_workspace(Some("rerun_ws".to_string()), ws_dir.to_str().unwrap(), false)
        .await
        .unwrap();

    // 1. Run full workflow normally
    let (st1, raw1) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws.id,
                    "workflow_name": "three_steps",
                    "input": { "tag": "v1" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(st1 == 200 || st1 == 202, "{st1}: {raw1}");
    let trc1 = serde_json::from_str::<Value>(&raw1).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut st1_done = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let (_, rd) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trc1}"), None)
            .await
            .unwrap();
        let dv: Value = serde_json::from_str(&rd).unwrap();
        if dv["detail"]["run"]["status"] == "completed" {
            assert_eq!(dv["detail"]["run"]["final_output"], "got=seed-from-step1|state=seeded_ok|tag=v1");
            st1_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(st1_done);
    assert_eq!(std::fs::read_to_string(&count_file).unwrap().lines().count(), 1);

    // 2. Partial rerun starting at `s2` with input override -> `s1` MUST NOT re-execute!
    let (st2, raw2) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws.id,
                    "workflow_name": "three_steps",
                    "input": { "tag": "v2_override" },
                    "from_trace_id": trc1,
                    "from_step_id": "s2"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(st2 == 200 || st2 == 202, "{st2}: {raw2}");
    let trc2_val: Value = serde_json::from_str(&raw2).unwrap();
    assert_eq!(trc2_val["run"]["origin"]["kind"], "debug", "{trc2_val}");
    let trc2 = trc2_val["run"]["trace_id"].as_str().unwrap().to_string();

    let mut trc2_detail: Option<Value> = None;
    let deadline2 = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline2 {
        let (_, rd) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trc2}"), None)
            .await
            .unwrap();
        let dv: Value = serde_json::from_str(&rd).unwrap();
        if dv["detail"]["run"]["status"] == "completed" {
            trc2_detail = Some(dv["detail"].clone());
            break;
        }
        assert_ne!(dv["detail"]["run"]["status"], "failed", "{dv}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let detail2 = trc2_detail.expect("rerun completed");
    assert_eq!(
        detail2["run"]["final_output"],
        "got=seed-from-step1|state=seeded_ok|tag=v2_override"
    );
    let executed_ids: Vec<&str> = detail2["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step_id"].as_str().unwrap())
        .collect();
    assert_eq!(executed_ids, vec!["s2"], "{executed_ids:?}");
    // step1_probe still only hit once!
    assert_eq!(std::fs::read_to_string(&count_file).unwrap().lines().count(), 1);

    // 3. Invalid half-specified rerun returns HTTP 400
    let (st_bad, _) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws.id,
                    "workflow_name": "three_steps",
                    "from_trace_id": trc1
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_bad, 400);

    state.shutdown().await;
}

#[tokio::test]
async fn attachments_upload_get_and_run_input_normalization() {
    let dir = TempDir::new().unwrap();
    let cfg = DaemonConfig {
        marklet_home: dir.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    };
    let state = DaemonState::initialize(cfg).await.unwrap();
    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("workflows/vision_echo.md"),
        r#"---
name: vision_echo
model: mock-smart
images:
  - "{{input.screenshot}}"
input_schema:
  type: object
  properties:
    screenshot:
      type: string
      format: image
---
Examine the screenshot.
"#,
    )
    .unwrap();
    state.reload_workspace(&ws.id).await.unwrap();

    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let data_uri = format!("data:image/png;base64,{tiny_png_b64}");

    // 1. POST /api/v1/attachments spools PNG and returns hash filename + path
    let (st_up, raw_up) = state
        .in_process_request(
            "POST",
            "/api/v1/attachments",
            Some(json!({ "data_url": data_uri }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_up, 200, "{raw_up}");
    let up_val: Value = serde_json::from_str(&raw_up).unwrap();
    let filename = up_val["filename"].as_str().unwrap().to_string();
    let spooled_path = up_val["path"].as_str().unwrap().to_string();
    assert_eq!(up_val["mime"], "image/png");
    assert!(filename.ends_with(".png"));

    // Reject spoofed non-image bytes
    let (st_bad_img, _) = state
        .in_process_request(
            "POST",
            "/api/v1/attachments",
            Some(json!({ "data_url": "data:image/png;base64,PHN2Zz48L3N2Zz4=" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st_bad_img, 400);

    // 2. GET /api/v1/attachments/{filename}?format=json returns data URL preview
    let (st_get, raw_get) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/attachments/{filename}?format=json"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_get, 200, "{raw_get}");
    let get_val: Value = serde_json::from_str(&raw_get).unwrap();
    assert_eq!(get_val["mime"], "image/png");
    assert!(get_val["data_url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));

    // Traversal rejected
    let (st_trav, _) = state
        .in_process_request("GET", "/api/v1/attachments/..%2Fstate.db", None)
        .await
        .unwrap();
    assert_eq!(st_trav, 404);

    // 3. POST /api/v1/runs normalizes data:image/* to spooled path before persistence
    let (st_run, raw_run) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws.id,
                    "workflow_name": "vision_echo",
                    "input": { "screenshot": data_uri },
                    "source": "studio"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(st_run == 200 || st_run == 202, "{st_run}: {raw_run}");
    let run_val: Value = serde_json::from_str(&raw_run).unwrap();
    let trace_id = run_val["run"]["trace_id"].as_str().unwrap().to_string();
    assert_eq!(
        run_val["run"]["input_json"]["screenshot"].as_str(),
        Some(spooled_path.as_str())
    );

    let mut detail_val: Option<Value> = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        let (_, rd) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        let dv: Value = serde_json::from_str(&rd).unwrap();
        if dv["detail"]["run"]["status"] == "completed" {
            detail_val = Some(dv["detail"].clone());
            break;
        }
        assert_ne!(dv["detail"]["run"]["status"], "failed", "{dv}");
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    let detail = detail_val.expect("multimodal run completed");
    assert!(
        detail["run"]["final_output"]
            .as_str()
            .is_some_and(|out| out.contains("[attached_images: 1]")),
        "{detail}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn adr0019_recovery_unapproved_side_effect_tool_interrupted_unknown() {
    use marklet_core::engine::events::{RunOrigin, RunRecord};
    use marklet_core::llm::TokenUsage;
    use marklet_core::store::turso::TursoStore;
    use marklet_daemon::StartRunRequest;

    async fn wait_for_run_status(
        state: &std::sync::Arc<DaemonState>,
        trace_id: &str,
        want: &[RunStatus],
        timeout_ms: u64,
    ) -> marklet_core::engine::events::RunDetail {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        loop {
            if let Ok(Some(detail)) = state.store.get_run_detail(trace_id).await {
                if want.contains(&detail.run.status) {
                    return detail;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for trace `{trace_id}` to reach one of {want:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let cfg = || DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    };

    let state_a = DaemonState::initialize(cfg()).await.unwrap();
    let ws = state_a.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: unattended_coder
    type: bash
    description: Slow unattended coding subprocess with side_effect:true and require_approval:false
    require_approval: false
    side_effect: true
    command: sh
    args: ["-c", "sleep 2 && echo done"]
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/adr19_recovery_wf.md"),
        r#"---
name: adr19_recovery_wf
steps:
  - id: code
    type: tool
    tool: unattended_coder
---
"#,
    )
    .unwrap();
    state_a.reload_workspace("starter").await.unwrap();

    // Verify live run records side_effect=true in run_journal even when require_approval=false
    let started = state_a
        .start_run(StartRunRequest {
            workspace_id: "starter".into(),
            workflow_name: "adr19_recovery_wf".into(),
            input: json!({}),
            session_id: None,
            source: "studio".into(),
            origin: None,
            actor: None,
            conversation: None,
        })
        .await
        .unwrap();
    let trace_id = started.trace_id.clone();

    let mut observed_side_effect_journal = false;
    for _ in 0..80 {
        let entries = state_a
            .store
            .list_journal_entries(&trace_id)
            .await
            .unwrap();
        if entries
            .iter()
            .any(|e| e.tool_name.as_deref() == Some("unattended_coder") && e.status == "started" && e.side_effect)
        {
            observed_side_effect_journal = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        observed_side_effect_journal,
        "expected live run_journal started entry with side_effect=true for require_approval:false, side_effect:true"
    );

    let _ = state_a.cancel_run(&trace_id).await;
    let _ = wait_for_run_status(&state_a, &trace_id, &[RunStatus::Cancelled, RunStatus::Failed], 5_000).await;
    state_a.shutdown().await;
    drop(state_a);

    // Simulate daemon crash mid-flight during unattended_coder and verify recovery fails safely
    let past = (chrono::Utc::now() - chrono::Duration::minutes(2)).to_rfc3339();
    {
        let store = TursoStore::open(&home.join("state.db")).await.unwrap();
        let crashed_run = RunRecord {
            trace_id: "trc_adr19_crash".into(),
            session_id: "sess_adr19_crash".into(),
            workspace_id: "starter".into(),
            workspace_name: "Starter Workspace".into(),
            workflow_name: "adr19_recovery_wf".into(),
            source: "studio".into(),
            origin: RunOrigin::from_source("studio"),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: past.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        };
        store.insert_run(&crashed_run).await.unwrap();
        store
            .set_run_lease_and_meta("trc_adr19_crash", Some("daemon:crashed"), Some(&past), None)
            .await
            .unwrap();
        store
            .insert_journal_started(
                "trc_adr19_crash",
                "s:code#v1/a:1/tool",
                "tool_call",
                Some("unattended_coder"),
                true,
                None,
            )
            .await
            .unwrap();
    }

    let state_b = DaemonState::initialize(cfg()).await.unwrap();
    let recovered =
        wait_for_run_status(&state_b, "trc_adr19_crash", &[RunStatus::Failed], 6_000).await;
    assert!(
        recovered
            .run
            .error
            .as_deref()
            .is_some_and(|e| e.contains("interrupted_side_effect_unknown") && e.contains("unattended_coder")),
        "expected interrupted_side_effect_unknown for unattended_coder: {:?}",
        recovered.run.error
    );
    state_b.shutdown().await;
}

#[tokio::test]
async fn published_workflow_contracts_mcp_eligibility_and_unapproved_host_side_effect_warnings() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_path_buf();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 60_000,
    })
    .await
    .unwrap();

    let ws = state.store.get_workspace("starter").await.unwrap().unwrap();
    let ws_dir = std::path::PathBuf::from(&ws.path);
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: read_status
    type: bash
    description: Read-only host command
    require_approval: false
    side_effect: false
    command: echo
    args: ["ok"]
  - name: unattended_coder
    type: bash
    description: Unapproved side-effecting host command
    require_approval: false
    side_effect: true
    command: echo
    args: ["mutated"]
  - name: approve_gate
    type: bash
    description: Approval-gated operator checkpoint
    require_approval: true
    side_effect: true
    command: echo
    args: ["approved"]
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pub_missing_contract.md"),
        r#"---
name: pub_missing_contract
published: true
steps:
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pub_mcp_ready.md"),
        r#"---
name: pub_mcp_ready
description: Clean pause-free published workflow
published: true
allowed_actors:
  - alice@acme.com
input_schema:
  type: object
  properties:
    query:
      type: string
output_schema:
  type: object
  properties:
    result:
      type: string
steps:
  - id: check
    type: tool
    tool: read_status
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pause_helper.md"),
        r#"---
name: pause_helper
description: Child workflow that asks operator for input
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    ok:
      type: boolean
steps:
  - id: ask
    type: input
    prompt: Please confirm
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pub_sub_pause.md"),
        r#"---
name: pub_sub_pause
description: Published workflow delegating to pausing subworkflow
published: true
allowed_actors:
  - alice@acme.com
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    ok:
      type: boolean
steps:
  - id: call_child
    type: workflow
    workflow: pause_helper
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pub_unapproved_host.md"),
        r#"---
name: pub_unapproved_host
description: Published workflow calling unapproved host side-effecting tool directly
published: true
allowed_actors:
  - alice@acme.com
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    ok:
      type: boolean
steps:
  - id: code
    type: tool
    tool: unattended_coder
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/pub_gated_host.md"),
        r#"---
name: pub_gated_host
description: Published workflow gated by prior operator approval
published: true
allowed_actors:
  - alice@acme.com
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    ok:
      type: boolean
steps:
  - id: gate
    type: tool
    tool: approve_gate
  - id: code
    type: tool
    tool: unattended_coder
  - id: done
    type: end
---
"#,
    )
    .unwrap();

    state.reload_workspace("starter").await.unwrap();

    let (st_list, raw_list) = state
        .in_process_request("GET", "/api/v1/workspaces/starter/workflows", None)
        .await
        .unwrap();
    assert_eq!(st_list, 200, "{raw_list}");
    let list_val: Value = serde_json::from_str(&raw_list).unwrap();
    let summaries = list_val["workflows"].as_array().unwrap();
    let find_summary = |name: &str| -> &Value {
        summaries
            .iter()
            .find(|w| w["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("missing workflow summary for {name}"))
    };

    let s_missing = find_summary("pub_missing_contract");
    assert_eq!(s_missing["published"], json!(true));
    assert_eq!(s_missing["published_mcp_eligible"], json!(false));
    assert!(s_missing["error_count"].as_u64().unwrap() >= 2);

    let s_mcp = find_summary("pub_mcp_ready");
    assert_eq!(s_mcp["published"], json!(true));
    assert_eq!(s_mcp["published_mcp_eligible"], json!(true));
    assert_eq!(s_mcp["error_count"], json!(0));

    let s_sub_pause = find_summary("pub_sub_pause");
    assert_eq!(s_sub_pause["published"], json!(true));
    assert_eq!(s_sub_pause["published_mcp_eligible"], json!(false));
    assert_eq!(s_sub_pause["error_count"], json!(0));

    let s_unapproved = find_summary("pub_unapproved_host");
    assert_eq!(s_unapproved["published"], json!(true));
    assert_eq!(s_unapproved["published_mcp_eligible"], json!(true));
    assert_eq!(s_unapproved["error_count"], json!(0));
    assert!(s_unapproved["warning_count"].as_u64().unwrap() >= 1);

    let s_gated = find_summary("pub_gated_host");
    assert_eq!(s_gated["published"], json!(true));
    assert_eq!(s_gated["published_mcp_eligible"], json!(false));
    assert_eq!(s_gated["error_count"], json!(0));

    let get_diag_codes = |wf_name: &str| {
        let state = state.clone();
        let name = wf_name.to_string();
        async move {
            let (st, raw) = state
                .in_process_request(
                    "GET",
                    &format!("/api/v1/workspaces/starter/workflows/{name}"),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(st, 200, "{raw}");
            let v: Value = serde_json::from_str(&raw).unwrap();
            v["workflow"]["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| (d["code"].as_str().unwrap().to_string(), d["severity"].as_str().unwrap().to_string()))
                .collect::<Vec<_>>()
        }
    };

    let d_missing = get_diag_codes("pub_missing_contract").await;
    assert!(
        d_missing
            .iter()
            .any(|(c, s)| c == "PUBLISHED_WORKFLOW_MISSING_CONTRACT" && s == "error"),
        "{d_missing:?}"
    );
    assert!(
        d_missing
            .iter()
            .any(|(c, s)| c == "PUBLISHED_WORKFLOW_MISSING_ACTORS" && s == "error"),
        "{d_missing:?}"
    );

    let d_unapproved = get_diag_codes("pub_unapproved_host").await;
    assert!(
        d_unapproved
            .iter()
            .any(|(c, s)| c == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT" && s == "warning"),
        "{d_unapproved:?}"
    );

    let d_gated = get_diag_codes("pub_gated_host").await;
    assert!(
        !d_gated
            .iter()
            .any(|(c, _)| c == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
        "expected no PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT after approval gate: {d_gated:?}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn cross_workspace_pending_hydration_and_overview_since_external_delegations() {
    use marklet_core::config::actors::{Actor, ActorKind};
    use marklet_core::engine::events::{
        ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunOrigin, RunRecord,
    };
    use marklet_core::llm::TokenUsage;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let ws_a_dir = dir.path().join("ws_a");
    let ws_b_dir = dir.path().join("ws_b");
    std::fs::create_dir_all(ws_a_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_b_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(home.join("config")).unwrap();

    std::fs::write(
        ws_a_dir.join("workflows/wf_alpha_intake.md"),
        r#"---
name: wf_alpha_intake
title: Alpha Intake
---
Say ok.
"#,
    )
    .unwrap();
    std::fs::write(
        ws_a_dir.join("workflows/wf_alpha_sched.md"),
        r#"---
name: wf_alpha_sched
title: Alpha Scheduled
schedule:
  enabled: true
  cron: "0 9 * * *"
---
Say ok.
"#,
    )
    .unwrap();
    std::fs::write(
        ws_b_dir.join("workflows/wf_beta_escalation.md"),
        r#"---
name: wf_beta_escalation
title: Beta Escalation
---
Say ok.
"#,
    )
    .unwrap();
    std::fs::write(
        ws_b_dir.join("workflows/wf_beta_webhook.md"),
        r#"---
name: wf_beta_webhook
title: Beta Webhook
triggers:
  - type: webhook
    path: /hooks/beta
---
Say ok.
"#,
    )
    .unwrap();

    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.clone(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 5_000,
    })
    .await
    .unwrap();

    // 1. Default preferences must set stats_scope = "all"
    let (st_pref, raw_pref) = state
        .in_process_request("GET", "/api/v1/preferences", None)
        .await
        .unwrap();
    assert_eq!(st_pref, 200, "{raw_pref}");
    let pref_val: Value = serde_json::from_str(&raw_pref).unwrap();
    assert_eq!(pref_val["preferences"]["stats_scope"], "all");

    let (st_wa, raw_wa) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "path": ws_a_dir.to_string_lossy().to_string(),
                    "name": "Workspace Alpha",
                    "seed_if_empty": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wa, 200, "{raw_wa}");
    let ws_a = serde_json::from_str::<Value>(&raw_wa).unwrap()["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st_wb, raw_wb) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces",
            Some(
                json!({
                    "path": ws_b_dir.to_string_lossy().to_string(),
                    "name": "Workspace Beta",
                    "seed_if_empty": false
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(st_wb, 200, "{raw_wb}");
    let ws_b = serde_json::from_str::<Value>(&raw_wb).unwrap()["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let now = chrono::Utc::now();
    let baseline = (now - chrono::Duration::minutes(30)).to_rfc3339();
    let t1 = (now - chrono::Duration::minutes(20)).to_rfc3339();
    let t2 = (now - chrono::Duration::minutes(15)).to_rfc3339();
    let t3 = (now - chrono::Duration::minutes(10)).to_rfc3339();
    let t4 = (now - chrono::Duration::minutes(5)).to_rfc3339();
    let expires_future = (now + chrono::Duration::minutes(30)).to_rfc3339();

    let mcp_actor = Actor {
        kind: ActorKind::User,
        id: "claude_mcp".into(),
        display_name: Some("Claude Desktop".into()),
        groups: vec!["eng".into()],
    };
    let a2a_actor = Actor {
        kind: ActorKind::User,
        id: "partner_agent".into(),
        display_name: Some("Partner Agent".into()),
        groups: Vec::new(),
    };
    let webhook_actor = Actor {
        kind: ActorKind::User,
        id: "wh_ops".into(),
        display_name: Some("PagerDuty Relay".into()),
        groups: Vec::new(),
    };
    let sched_sys_actor = Actor {
        kind: ActorKind::System,
        id: "schedule".into(),
        display_name: Some("Schedule".into()),
        groups: Vec::new(),
    };

    let make_run = |tid: &str,
                    ws_id: &str,
                    ws_name: &str,
                    wf: &str,
                    source: &str,
                    origin: RunOrigin,
                    actor: Actor,
                    status: RunStatus,
                    ts: &str,
                    err: Option<&str>| RunRecord {
        trace_id: tid.into(),
        session_id: format!("sess_{tid}"),
        workspace_id: ws_id.into(),
        workspace_name: ws_name.into(),
        workflow_name: wf.into(),
        source: source.into(),
        origin,
        actor,
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status,
        input_json: json!({}),
        final_output: None,
        error: err.map(str::to_string),
        total_tokens: TokenUsage::default(),
        latency_ms: 50,
        started_at: ts.into(),
        finished_at: if matches!(status, RunStatus::Completed | RunStatus::Failed) {
            Some(ts.into())
        } else {
            None
        },
        recovery_events: Vec::new(),
    };

    // Pending human input (MCP external actor in ws_a)
    let r_inp = make_run(
        "trc_inp_mcp",
        &ws_a,
        "Workspace Alpha",
        "wf_alpha_intake",
        "mcp",
        RunOrigin::new("mcp", Some("claude".into())),
        mcp_actor.clone(),
        RunStatus::WaitingInput,
        &t1,
        None,
    );
    state.store.insert_run(&r_inp).await.unwrap();
    state
        .store
        .insert_human_input(
            &HumanInputRequestRecord {
                request_id: "inp_cross_1".into(),
                trace_id: "trc_inp_mcp".into(),
                session_id: "sess_trc_inp_mcp".into(),
                workspace_id: ws_a.clone(),
                workflow_name: "wf_alpha_intake".into(),
                step_id: "ask_user".into(),
                form_schema: json!({"type": "object"}),
                prompt: Some("Provide case details".into()),
                expires_at: expires_future.clone(),
                created_at: t1.clone(),
                definition_changed: false,
                workspace_name: None,
                workflow_title: None,
                actor: None,
                origin: None,
                candidate_id: None,
                target_workflow: None,
            },
            "0",
        )
        .await
        .unwrap();

    // Pending approval + failing external runs in ws_b
    let r_apr_wait = make_run(
        "trc_ext_a2a_wait",
        &ws_b,
        "Workspace Beta",
        "wf_beta_escalation",
        "a2a",
        RunOrigin::new("a2a", Some("partner".into())),
        a2a_actor.clone(),
        RunStatus::WaitingApproval,
        &t2,
        None,
    );
    state.store.insert_run(&r_apr_wait).await.unwrap();
    state
        .store
        .insert_approval(&ApprovalRequestRecord {
            approval_id: "apr_cross_1".into(),
            trace_id: "trc_ext_a2a_wait".into(),
            session_id: "sess_trc_ext_a2a_wait".into(),
            workspace_id: ws_b.clone(),
            workflow_name: "wf_beta_escalation".into(),
            step_id: "refund_gate".into(),
            tool_name: "billing.refund".into(),
            arguments: json!({"amount": 42}),
            edited_args: None,
            status: ApprovalStatus::Pending,
            reason: None,
            decided_by: None,
            created_at: t2.clone(),
            decided_at: None,
            expires_at: expires_future,
            definition_changed: false,
            workspace_name: None,
            workflow_title: None,
            actor: None,
            origin: None,
        })
        .await
        .unwrap();

    let r_mcp_ok = make_run(
        "trc_ext_mcp_ok",
        &ws_a,
        "Workspace Alpha",
        "wf_alpha_intake",
        "mcp",
        RunOrigin::new("mcp", Some("claude".into())),
        mcp_actor.clone(),
        RunStatus::Completed,
        &t2,
        None,
    );
    state.store.insert_run(&r_mcp_ok).await.unwrap();

    let r_a2a_fail = make_run(
        "trc_ext_a2a_fail",
        &ws_b,
        "Workspace Beta",
        "wf_beta_escalation",
        "a2a",
        RunOrigin::new("a2a", Some("partner".into())),
        a2a_actor.clone(),
        RunStatus::Failed,
        &t3,
        Some("downstream timeout"),
    );
    state.store.insert_run(&r_a2a_fail).await.unwrap();

    // Local + system schedule completed runs (must NOT become external_delegation)
    let r_local_ok = make_run(
        "trc_local_ok",
        &ws_a,
        "Workspace Alpha",
        "wf_alpha_intake",
        "manual",
        RunOrigin::new("studio", None),
        Actor::local(),
        RunStatus::Completed,
        &t3,
        None,
    );
    state.store.insert_run(&r_local_ok).await.unwrap();

    let r_sched_ok = make_run(
        "trc_sched_ok",
        &ws_a,
        "Workspace Alpha",
        "wf_alpha_sched",
        "schedule",
        RunOrigin::new("schedule", Some("0 9 * * *".into())),
        sched_sys_actor.clone(),
        RunStatus::Completed,
        &t1,
        None,
    );
    state.store.insert_run(&r_sched_ok).await.unwrap();

    // 3 consecutive schedule failures in ws_a -> trips autorun_suspended after baseline
    for i in 1..=3 {
        let r_s = make_run(
            &format!("trc_alpha_sched_{i}"),
            &ws_a,
            "Workspace Alpha",
            "wf_alpha_sched",
            "schedule",
            RunOrigin::new("schedule", Some("0 9 * * *".into())),
            Actor::local(),
            RunStatus::Failed,
            &t4,
            Some("cron boom"),
        );
        state.store.insert_run(&r_s).await.unwrap();
        state
            .store
            .apply_run_terminal_autorun_transition(&r_s)
            .await
            .unwrap();
    }

    // 2 consecutive webhook failures from wh_ops in ws_b -> failing_streak with latest_actor/origin
    for i in 1..=2 {
        let r_w = make_run(
            &format!("trc_beta_wh_{i}"),
            &ws_b,
            "Workspace Beta",
            "wf_beta_webhook",
            "webhook",
            RunOrigin::new("webhook", Some("/hooks/beta".into())),
            webhook_actor.clone(),
            RunStatus::Failed,
            &t4,
            Some("webhook 502"),
        );
        state.store.insert_run(&r_w).await.unwrap();
        state
            .store
            .apply_run_terminal_autorun_transition(&r_w)
            .await
            .unwrap();
    }

    // 2. GET /api/v1/approvals hydrates workspace_name, workflow_title, actor, origin
    let (st_apr, raw_apr) = state
        .in_process_request("GET", "/api/v1/approvals", None)
        .await
        .unwrap();
    assert_eq!(st_apr, 200, "{raw_apr}");
    let apr_val: Value = serde_json::from_str(&raw_apr).unwrap();
    let apr = apr_val["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["approval_id"] == "apr_cross_1")
        .unwrap_or_else(|| panic!("missing apr_cross_1: {raw_apr}"));
    assert_eq!(apr["workspace_name"], "Workspace Beta");
    assert_eq!(apr["workflow_title"], "Beta Escalation");
    assert_eq!(apr["actor"]["id"], "partner_agent");
    assert_eq!(apr["actor"]["display_name"], "Partner Agent");
    assert_eq!(apr["origin"]["kind"], "a2a");

    // 3. GET /api/v1/human-inputs hydrates workspace_name, workflow_title, actor, origin
    let (st_inp, raw_inp) = state
        .in_process_request("GET", "/api/v1/human-inputs", None)
        .await
        .unwrap();
    assert_eq!(st_inp, 200, "{raw_inp}");
    let inp_val: Value = serde_json::from_str(&raw_inp).unwrap();
    let inp = inp_val["human_inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["request_id"] == "inp_cross_1")
        .unwrap_or_else(|| panic!("missing inp_cross_1: {raw_inp}"));
    assert_eq!(inp["workspace_name"], "Workspace Alpha");
    assert_eq!(inp["workflow_title"], "Alpha Intake");
    assert_eq!(inp["actor"]["id"], "claude_mcp");
    assert_eq!(inp["actor"]["display_name"], "Claude Desktop");
    assert_eq!(inp["origin"]["kind"], "mcp");

    // 4. GET /api/v1/overview/problems?workspace_id=all includes ws_b actor & origin attribution
    let (st_prob, raw_prob) = state
        .in_process_request("GET", "/api/v1/overview/problems?workspace_id=all", None)
        .await
        .unwrap();
    assert_eq!(st_prob, 200, "{raw_prob}");
    let prob_val: Value = serde_json::from_str(&raw_prob).unwrap();
    let problems = prob_val["problems"].as_array().unwrap();
    let wh_prob = problems
        .iter()
        .find(|p| p["workflow_name"] == "wf_beta_webhook")
        .unwrap_or_else(|| panic!("missing wf_beta_webhook problem: {raw_prob}"));
    assert_eq!(wh_prob["workspace_name"], "Workspace Beta");
    assert_eq!(wh_prob["latest_actor"]["id"], "wh_ops");
    assert_eq!(wh_prob["latest_actor"]["display_name"], "PagerDuty Relay");
    assert_eq!(wh_prob["latest_origin_kind"], "webhook");

    // 5. GET /api/v1/overview/since?workspace_id=all&since=... includes external_delegation & autorun_suspended
    let encoded_since = baseline.replace('+', "%2B").replace(':', "%3A");
    let (st_since_all, raw_since_all) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/overview/since?workspace_id=all&since={encoded_since}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_since_all, 200, "{raw_since_all}");
    let since_all: Value = serde_json::from_str(&raw_since_all).unwrap();
    let events_all = since_all["notable_events"].as_array().unwrap();

    let find_ev = |kind: &str, tid: &str| {
        events_all
            .iter()
            .find(|e| e["kind"] == kind && e["trace_id"] == tid)
            .unwrap_or_else(|| panic!("missing {kind}/{tid}: {raw_since_all}"))
    };

    let mcp_ev = find_ev("external_delegation", "trc_ext_mcp_ok");
    assert_eq!(mcp_ev["workspace_name"], "Workspace Alpha");
    assert_eq!(mcp_ev["workflow_title"], "Alpha Intake");
    assert_eq!(mcp_ev["origin_kind"], "mcp");
    assert_eq!(mcp_ev["actor"]["id"], "claude_mcp");
    assert_eq!(mcp_ev["run_status"], "completed");

    let a2a_fail_ev = find_ev("external_delegation", "trc_ext_a2a_fail");
    assert_eq!(a2a_fail_ev["workspace_name"], "Workspace Beta");
    assert_eq!(a2a_fail_ev["workflow_title"], "Beta Escalation");
    assert_eq!(a2a_fail_ev["origin_kind"], "a2a");
    assert_eq!(a2a_fail_ev["actor"]["id"], "partner_agent");
    assert_eq!(a2a_fail_ev["run_status"], "failed");

    let a2a_wait_ev = find_ev("external_delegation", "trc_ext_a2a_wait");
    assert_eq!(a2a_wait_ev["run_status"], "waiting_approval");
    assert_eq!(a2a_wait_ev["workspace_name"], "Workspace Beta");

    let susp_ev = events_all
        .iter()
        .find(|e| e["kind"] == "autorun_suspended" && e["workflow_name"] == "wf_alpha_sched")
        .unwrap_or_else(|| panic!("missing autorun_suspended: {raw_since_all}"));
    assert_eq!(susp_ev["workspace_name"], "Workspace Alpha");
    assert_eq!(susp_ev["workflow_title"], "Alpha Scheduled");
    assert_eq!(susp_ev["trace_id"], "trc_alpha_sched_3");

    assert!(
        !events_all
            .iter()
            .any(|e| e["trace_id"] == "trc_local_ok" || e["trace_id"] == "trc_sched_ok"),
        "local studio and default system:schedule runs must not emit external_delegation: {raw_since_all}"
    );

    // 6. Workspace-scoped /overview/since?workspace_id=<ws_a> isolates ws_a from ws_b
    let (st_since_a, raw_since_a) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/overview/since?workspace_id={ws_a}&since={encoded_since}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_since_a, 200, "{raw_since_a}");
    let since_a: Value = serde_json::from_str(&raw_since_a).unwrap();
    let events_a = since_a["notable_events"].as_array().unwrap();
    assert!(events_a.iter().any(|e| e["trace_id"] == "trc_ext_mcp_ok"));
    assert!(events_a
        .iter()
        .any(|e| e["kind"] == "autorun_suspended" && e["workflow_name"] == "wf_alpha_sched"));
    assert!(
        !events_a.iter().any(|e| e["workspace_id"] == ws_b),
        "workspace_id={ws_a} must exclude ws_b events: {raw_since_a}"
    );

    state.shutdown().await;
}



