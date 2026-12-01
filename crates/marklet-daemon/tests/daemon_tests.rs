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
            if let RunEvent::ApprovalRequested { approval } = evt {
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
