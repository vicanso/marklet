use std::collections::{BTreeMap, VecDeque};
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
use tokio::net::TcpListener;
use tokio::sync::broadcast;

async fn start_scripted_chat_server(
    replies: Vec<Value>,
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let recorded_reqs = Arc::new(Mutex::new(Vec::new()));
    let req_log = recorded_reqs.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let q = queue.clone();
            let log = req_log.clone();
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
                log.lock().unwrap().push(req);

                let content_val = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!("fallback"));
                let content_str = match content_val {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                let resp = if is_stream {
                    let chunk1 = json!({
                        "id": "chatcmpl-test",
                        "object": "chat.completion.chunk",
                        "model": "test-chat",
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "content": content_str },
                            "finish_reason": serde_json::Value::Null
                        }]
                    });
                    let chunk2 = json!({
                        "id": "chatcmpl-test",
                        "object": "chat.completion.chunk",
                        "model": "test-chat",
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
                    });
                    let sse_body = format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse_body.len(),
                        sse_body
                    )
                } else {
                    let resp_body = json!({
                        "id": "chatcmpl-test",
                        "object": "chat.completion",
                        "model": "test-chat",
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": content_str },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    )
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}/v1"), recorded_reqs)
}

fn chat_model(base_url: String) -> ModelConfig {
    ModelConfig {
        name: "scripted".to_string(),
        kind: ModelKind::Chat,
        provider: ModelProviderKind::OpenAiCompatible,
        base_url: Some(base_url),
        api_key: Some("dummy".to_string()),
        model_id: "test-chat".to_string(),
        structured_output: StructuredOutputMode::Auto,
        temperature: Some(0.0),
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

async fn setup_ws_with_kb(doc_content: &str) -> (tempfile::TempDir, tempfile::TempDir, WorkspaceRecord, Arc<TursoStore>, Arc<ToolRegistry>, Arc<SecretResolver>, Arc<SecretRedactor>) {
    let ws_dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(ws_dir.path().join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("docs")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("workflows")).unwrap();
    std::fs::write(ws_dir.path().join("docs/policy.md"), format!("# Policy\n\n{doc_content}\n")).unwrap();
    std::fs::write(
        ws_dir.path().join("config/connections.yaml"),
        "connections:\n  - name: kb\n    kind: knowledge\n    sources:\n      - path: ./docs\n",
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_cite".to_string(),
        name: "cite-test".to_string(),
        path: ws_dir.path().to_string_lossy().to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws_dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(
        ToolRegistry::builder(ws_dir.path().to_path_buf())
            .store(ws.id.clone(), store.clone())
            .marklet_home(home.path().to_path_buf())
            .build(),
    );
    let tools_file = load_tools_file(ws_dir.path()).unwrap();
    registry.reload(ws_dir.path(), &tools_file, &resolver, &redactor).await;
    (ws_dir, home, ws, store, registry, resolver, redactor)
}

#[tokio::test]
async fn citations_required_valid_structured_json_and_meta_citations() {
    let (_ws_dir, _home, ws, store, registry, resolver, redactor) =
        setup_ws_with_kb("Refunds are processed within 7 days.").await;

    let (base_url, reqs) = start_scripted_chat_server(vec![json!({
        "summary": "Refunds take 7 days [S1].",
        "details": [{ "claim": "7-day turnaround [S1]" }]
    })])
    .await;

    let mut models = BTreeMap::new();
    models.insert("scripted".to_string(), chat_model(base_url));
    let wf = parse_workflow_markdown(
        r#"---
name: cite_json
model: scripted
steps:
  - id: retrieve
    type: tool
    tool: kb.search
    args:
      query: "Refunds"
  - id: answer
    type: llm
    citations: required
    output_schema:
      type: object
      properties:
        summary: { type: string }
        details:
          type: array
          items:
            type: object
            properties:
              claim: { type: string }
    next: done
  - id: done
    type: end
---
## answer
Summarize {{steps.retrieve.output}}
## done
{{steps.answer.meta.citations}}
"#,
    )
    .unwrap();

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
            default_model: Some("scripted".to_string()),
            registry,
            resolver,
            redactor,
        },
        store.clone(),
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );
    let run = sup
        .run(&ws.id, WorkflowTarget::Parsed(wf))
        .trace_id(format!("trc_{}", uuid::Uuid::new_v4().simple()))
        .session_id("s1")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);

    // System instruction injected
    let captured = reqs.lock().unwrap();
    assert!(
        captured[0]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "system" && m["content"].as_str().unwrap().contains("[S1]")),
        "{captured:?}"
    );

    // Persisted citations on StepExecutionRecord and exposed in meta.citations
    let detail = store.get_run_detail(&run.trace_id).await.unwrap().unwrap();
    let ans_step = detail.steps.iter().find(|s| s.step_id == "answer").unwrap();
    assert_eq!(ans_step.citations.len(), 1);
    assert_eq!(ans_step.citations[0].id, "S1");
    assert!(ans_step.citations[0].valid);
    assert_eq!(ans_step.citations[0].source.kind, "knowledge");
    let final_out = run.final_output.unwrap();
    assert!(final_out.contains("docs/policy.md"), "{final_out}");
}

#[tokio::test]
async fn citation_missing_and_unknown_source_errors_and_on_error_routing() {
    let (_ws_dir, _home, ws, store, registry, resolver, redactor) =
        setup_ws_with_kb("Refunds are processed within 7 days.").await;

    let (base_url, _) = start_scripted_chat_server(vec![
        json!("Unmarked claim without brackets"),
        json!("Fabricated claim [S99]"),
        json!("Fabricated claim [S99]"),
    ])
    .await;
    let mut models = BTreeMap::new();
    models.insert("scripted".to_string(), chat_model(base_url));

    // 1. citation_missing -> fails step
    let wf_missing = parse_workflow_markdown(
        r#"---
name: cite_missing
model: scripted
steps:
  - id: retrieve
    type: tool
    tool: kb.search
    args:
      query: "Refunds"
  - id: answer
    type: llm
    citations: required
    terminal: true
---
## answer
Answer
"#,
    )
    .unwrap();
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
            default_model: Some("scripted".to_string()),
            registry,
            resolver,
            redactor,
        },
        store.clone(),
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );
    let r1 = sup
        .run(&ws.id, WorkflowTarget::Parsed(wf_missing))
        .trace_id(format!("trc_{}", uuid::Uuid::new_v4().simple()))
        .session_id("s_miss")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(r1.status, RunStatus::Failed);
    assert!(r1.error.as_deref().unwrap_or("").starts_with("citation_missing:"), "{:?}", r1.error);

    // 2. citation_unknown_source -> routed via on_error, AND invalid flag persisted on StepExecutionRecord
    let wf_unknown_routed = parse_workflow_markdown(
        r#"---
name: cite_unknown
model: scripted
steps:
  - id: retrieve
    type: tool
    tool: kb.search
    args:
      query: "Refunds"
  - id: answer
    type: llm
    citations: optional
    on_error: fallback
    terminal: true
  - id: fallback
    type: end
---
## answer
Answer
## fallback
Recovered safely: {{steps.answer.error}}
"#,
    )
    .unwrap();
    let r2 = sup
        .run(&ws.id, WorkflowTarget::Parsed(wf_unknown_routed))
        .trace_id(format!("trc_{}", uuid::Uuid::new_v4().simple()))
        .session_id("s_unk")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(r2.status, RunStatus::Completed, "{:?}", r2.error);
    assert!(r2.final_output.unwrap().contains("citation_unknown_source:"));
    let detail = store.get_run_detail(&r2.trace_id).await.unwrap().unwrap();
    let ans = detail.steps.iter().find(|s| s.step_id == "answer").unwrap();
    assert_eq!(ans.status, RunStatus::Failed);
    assert_eq!(ans.citations.len(), 1);
    assert!(!ans.citations[0].valid);
    assert_eq!(ans.citations[0].id, "S99");
}

#[tokio::test]
async fn knowledge_search_zero_hits_sets_meta_empty_true() {
    let (_ws_dir, _home, ws, store, registry, resolver, redactor) =
        setup_ws_with_kb("Shipping documentation only.").await;
    let wf = parse_workflow_markdown(
        r#"---
name: kb_empty_branch
steps:
  - id: find
    type: tool
    tool: kb.search
    args:
      query: "nonexistent_term_xyz"
  - id: route
    type: branch
    on: "{{steps.find.meta.empty}}"
    cases:
      "true": no_hits
      default: has_hits
  - id: no_hits
    type: end
  - id: has_hits
    type: end
---
## no_hits
EMPTY_BRANCH
## has_hits
FOUND_BRANCH
"#,
    )
    .unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let sup = RunSupervisor::for_test_snapshot_with(
        SupervisorConfig::new(resolver.marklet_home().to_path_buf())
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
        store,
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );
    let run = sup
        .run(&ws.id, WorkflowTarget::Parsed(wf))
        .trace_id(format!("trc_{}", uuid::Uuid::new_v4().simple()))
        .session_id("s_empty")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    assert_eq!(run.final_output.as_deref(), Some("EMPTY_BRANCH"));
}
