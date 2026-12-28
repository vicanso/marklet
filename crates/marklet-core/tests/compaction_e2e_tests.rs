use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use marklet_core::config::models::{ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_file;
use marklet_core::config::workflow::parse_workflow_markdown;
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::RunStatus;
use marklet_core::llm::LiveLlmAdapter;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

async fn read_full_http_json_request(socket: &mut TcpStream) -> Value {
    let mut raw = Vec::with_capacity(65536);
    let mut tmp = [0u8; 8192];
    let mut header_end: Option<usize> = None;
    let mut content_len: usize = 0;

    loop {
        if let Some(he) = header_end {
            if raw.len() >= he + content_len {
                break;
            }
        }
        let Ok(n) = socket.read(&mut tmp).await else {
            break;
        };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let he = pos + 4;
            header_end = Some(he);
            let hdr_str = String::from_utf8_lossy(&raw[..pos]);
            for line in hdr_str.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
        }
    }

    let body_bytes = if let Some(he) = header_end {
        &raw[he..raw.len().min(he + content_len)]
    } else {
        raw.as_slice()
    };
    serde_json::from_slice(body_bytes).unwrap_or_default()
}

fn validate_wire_tool_pairing(messages: &[Value]) {
    let mut declared_ids = HashSet::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg["role"] == "assistant"
            && let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array())
            && !tcs.is_empty()
        {
            let mut expected: HashSet<&str> = tcs
                .iter()
                .filter_map(|tc| tc.get("id").and_then(|v| v.as_str()))
                .collect();
            for id in &expected {
                declared_ids.insert((*id).to_string());
            }
            let mut j = idx + 1;
            while j < messages.len() && messages[j]["role"] == "tool" {
                let tid = messages[j]
                    .get("tool_call_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                assert!(expected.remove(tid), "unexpected tool_call_id `{tid}` at idx {j}");
                j += 1;
            }
            assert!(expected.is_empty(), "missing tool responses for {expected:?}");
        }
    }
    for msg in messages.iter().filter(|m| m["role"] == "tool") {
        let tid = msg.get("tool_call_id").and_then(|v| v.as_str()).unwrap_or("");
        assert!(declared_ids.contains(tid), "orphan tool_call_id `{tid}`");
    }
}

#[tokio::test]
async fn llm_step_proactive_and_reactive_overflow_compaction_e2e() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded_reqs = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log_clone = recorded_reqs.clone();

    tokio::spawn(async move {
        let mut call_num = 0usize;
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            call_num += 1;
            let seq = call_num;
            let log = log_clone.clone();
            tokio::spawn(async move {
                let req = read_full_http_json_request(&mut socket).await;
                let msgs = req
                    .get("messages")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                validate_wire_tool_pairing(&msgs);
                let serialized_len = serde_json::to_string(&msgs).unwrap().len();
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                log.lock().unwrap().push(req);

                let resp = if seq == 1 {
                    let tcs = json!([{
                        "index": 0,
                        "id": "call_big_1",
                        "type": "function",
                        "function": { "name": "big_log_tool", "arguments": "{\"q\":\"first\"}" }
                    }]);
                    if is_stream {
                        let c1 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": { "role": "assistant", "tool_calls": tcs }, "finish_reason": serde_json::Value::Null }] });
                        let c2 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 50, "completion_tokens": 10, "total_tokens": 60 } });
                        let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                    } else {
                        let b = json!({ "id": "c1", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": { "role": "assistant", "tool_calls": tcs }, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 50, "completion_tokens": 10, "total_tokens": 60 } }).to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", b.len(), b)
                    }
                } else if seq == 2 {
                    let tcs = json!([{
                        "index": 0,
                        "id": "call_big_2",
                        "type": "function",
                        "function": { "name": "big_log_tool_2", "arguments": "{\"q\":\"second\"}" }
                    }]);
                    if is_stream {
                        let c1 = json!({ "id": "c2", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": { "role": "assistant", "tool_calls": tcs }, "finish_reason": serde_json::Value::Null }] });
                        let c2 = json!({ "id": "c2", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 4500, "completion_tokens": 10, "total_tokens": 4510 } });
                        let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                    } else {
                        let b = json!({ "id": "c2", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": { "role": "assistant", "tool_calls": tcs }, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 4500, "completion_tokens": 10, "total_tokens": 4510 } }).to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", b.len(), b)
                    }
                } else if seq == 3 {
                    // Simulate upstream provider rejecting Round 2 payload with context_length_exceeded!
                    assert!(serialized_len > 2_500, "expected sizable Round 2 payload before emergency retry, got {serialized_len}");
                    let err_body = json!({
                        "error": {
                            "code": "context_length_exceeded",
                            "message": "This model's maximum context length is exceeded"
                        }
                    })
                    .to_string();
                    format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err_body.len(), err_body)
                } else {
                    //seq == 4: automatic emergency retry must contain folded earlier rounds & preserved TraceId
                    let joined = msgs
                        .iter()
                        .filter_map(|m| m.get("content").and_then(|v| v.as_str()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert!(joined.contains("[Compacted Earlier Tool Rounds]"), "missing folded rounds digest: {joined}");
                    assert!(joined.contains("11111111-2222-3333-4444-555555555555"), "missing preserved TraceId anchor: {joined}");
                    if is_stream {
                        let c1 = json!({ "id": "c3", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "Resolved root cause" }, "finish_reason": serde_json::Value::Null }] });
                        let c2 = json!({ "id": "c3", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 900, "completion_tokens": 8, "total_tokens": 908 } });
                        let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                    } else {
                        let b = json!({ "id": "c3", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": { "role": "assistant", "content": "Resolved root cause" }, "finish_reason": "stop" }], "usage": { "prompt_tokens": 900, "completion_tokens": 8, "total_tokens": 908 } }).to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", b.len(), b)
                    }
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let ws_dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(ws_dir.path().join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("workflows")).unwrap();
    std::fs::write(
        ws_dir.path().join("config/tools.yaml"),
        r#"tools:
  - name: big_log_tool
    type: ts
    max_output_chars: 32000
    description: Returns a large log payload with TraceId anchor
    code: |
      export default async function () {
        const noise = "INFO normal_access_log filler=0123456789abcdef\n".repeat(180);
        return `LOG1_HEAD\n${noise}\nERROR upstream failure TraceId=11111111-2222-3333-4444-555555555555 [S1]\n${noise}\nLOG1_TAIL`;
      }
  - name: big_log_tool_2
    type: ts
    max_output_chars: 32000
    description: Returns a second large log payload
    code: |
      export default async function () {
        const noise = "INFO second_step_payload padding=abcdef0123456789\n".repeat(180);
        return `LOG2_HEAD\n${noise}\nERROR second step detail\n${noise}\nLOG2_TAIL`;
      }
"#,
    )
    .unwrap();

    let wf_md = r#"---
name: compact_llm_wf
model: scripted-ctx
max_tool_steps: 5
steps:
  - id: ask
    type: llm
    tools: ["big_log_tool", "big_log_tool_2"]
    terminal: true
---

## ask
Diagnose the failing trace: {{input.question}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_cmp_1".to_string(),
        name: "CompactLLM".to_string(),
        path: ws_dir.path().display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let tools_file = load_tools_file(ws_dir.path()).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws_dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.path().to_path_buf()));
    registry
        .reload(ws_dir.path(), &tools_file, &resolver, &redactor)
        .await;

    let mut models = BTreeMap::new();
    models.insert(
        "scripted-ctx".to_string(),
        ModelConfig {
            name: "scripted-ctx".to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some(format!("http://{addr}/v1")),
            api_key: Some("dummy".to_string()),
            model_id: "scripted-ctx".to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: Some(0.0),
            context_window: Some(8_192),
            headers: BTreeMap::new(),
            pricing: None,
        },
    );

    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let sup = RunSupervisor::for_test_snapshot_with(
        SupervisorConfig::new(resolver.marklet_home().to_path_buf())
            .with_events_and_broker(events_tx, broker),
        HostWorkspaceSnapshot {
            workspace: ws.clone(),
            workspace_config: Default::default(),
            actors_file: Default::default(),
            models,
            default_model: None,
            registry,
            resolver,
            redactor,
        },
        store,
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );

    let run = sup
        .run(&ws.id, WorkflowTarget::Parsed(wf))
        .trace_id("trc_cmp_llm_1")
        .session_id("sess_cmp_llm_1")
        .input(json!({ "question": "why did login fail?" }))
        .source("test")
        .await
        .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "err={:?}", run.error);
    assert_eq!(run.final_output.as_deref(), Some("Resolved root cause"));

    let reqs = recorded_reqs.lock().unwrap();
    assert_eq!(reqs.len(), 4, "expected 3 rounds + 1 automatic overflow retry");
    let round2_initial_len = serde_json::to_string(&reqs[2]["messages"]).unwrap().len();
    let round2_retry_len = serde_json::to_string(&reqs[3]["messages"]).unwrap().len();
    assert!(
        round2_retry_len < (round2_initial_len * 85) / 100,
        "expected emergency retry shrinkage: initial={round2_initial_len}, retry={round2_retry_len}"
    );
    // Proactive compaction on round 2 (seq=3) must have shrunk big_log_tool output far below 20k chars.
    let round2_tool1 = reqs[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["tool_call_id"] == "call_big_1")
        .and_then(|m| m["content"].as_str())
        .unwrap();
    assert!(
        round2_tool1.len() < 4_000,
        "expected proactive Stage 1/2 compaction on older round tool output, len={}",
        round2_tool1.len()
    );
    assert!(round2_tool1.contains("11111111-2222-3333-4444-555555555555"));
}

#[tokio::test]
async fn conversation_rolling_summary_persists_across_max_turns_and_clears_on_delete() {
    let ws_dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(ws_dir.path().join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("workflows")).unwrap();

    let wf_md = r#"---
name: conv_roll_wf
model: mock-smart
conversation:
  max_turns: 2
  ttl: 1h
  max_chars: 4000
steps:
  - id: echo
    type: end
---

## echo
SUMMARY=[{{conversation.summary}}]
CONV=
{{conversation}}
LAST_IN={{input.msg}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_conv_roll".to_string(),
        name: "ConvRoll".to_string(),
        path: ws_dir.path().display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let registry = Arc::new(ToolRegistry::standalone(ws_dir.path().to_path_buf()));
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws_dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let sup = RunSupervisor::for_test_snapshot_with(
        SupervisorConfig::new(home.path().to_path_buf())
            .with_events_and_broker(events_tx, broker),
        HostWorkspaceSnapshot {
            workspace: ws.clone(),
            workspace_config: Default::default(),
            actors_file: Default::default(),
            models: BTreeMap::new(),
            default_model: None,
            registry,
            resolver,
            redactor,
        },
        store.clone(),
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );

    let payloads = [
        "Turn 1 ticket GFHAL-10001 acct 010180099999 error report",
        "Turn 2 follow up status check",
        "Turn 3 verify upstream deployment",
        "Turn 4 final summary confirmation",
    ];
    let mut last_output = String::new();
    for (idx, msg) in payloads.iter().enumerate() {
        let r = sup
            .run(&ws.id, WorkflowTarget::Parsed(wf.clone()))
            .trace_id(format!("trc_roll_{}", idx + 1))
            .session_id(format!("sess_roll_{}", idx + 1))
            .input(json!({ "msg": msg }))
            .source("test")
            .conversation_key("k-roll")
            .await
            .unwrap();
        assert_eq!(r.status, RunStatus::Completed, "err={:?}", r.error);
        last_output = r.final_output.unwrap_or_default();
    }

    assert_eq!(
        store
            .count_conversation_turns_raw(&ws.id, "conv_roll_wf", "k-roll")
            .await
            .unwrap(),
        2
    );
    assert!(last_output.contains("[Earlier Conversation Summary]"), "{last_output}");
    assert!(last_output.contains("Turn 1"), "{last_output}");
    assert!(last_output.contains("GFHAL-10001"), "{last_output}");
    assert!(last_output.contains("010180099999"), "{last_output}");
    assert!(last_output.contains("Turn 3"), "{last_output}");

    store
        .delete_conversation(&ws.id, "conv_roll_wf", "k-roll")
        .await
        .unwrap();
    assert!(
        store
            .load_conversation_summary(&ws.id, "conv_roll_wf", "k-roll")
            .await
            .unwrap()
            .is_none()
    );
}
