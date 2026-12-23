use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use marklet_core::config::actors::Actor;
use marklet_core::config::models::{
    ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_file;
use marklet_core::config::workflow::parse_workflow_markdown;
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::{
    RunEvent, RunOrigin, RunRecord, RunStatus, StepExecutionRecord, ToolCallTrace,
};
use marklet_core::engine::runner::{execute_workflow_run, ExecuteRunParams};
use marklet_core::evals::{
    run_workspace_evals, validate_workspace_eval_files, RunWorkspaceEvalsOptions,
};
use marklet_core::llm::TokenUsage;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{
    EvalCaseDiffStatus, EvalCaseResultRecord, EvalRunRecord, TursoStore, WorkspaceRecord,
};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

fn chat_model(name: &str, base_url: String) -> ModelConfig {
    ModelConfig {
        name: name.to_string(),
        kind: ModelKind::Chat,
        provider: ModelProviderKind::OpenAiCompatible,
        base_url: Some(base_url),
        api_key: Some("dummy".to_string()),
        model_id: name.to_string(),
        structured_output: StructuredOutputMode::JsonObject,
        temperature: Some(0.0),
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

async fn start_scripted_llm_server(
    replies: Vec<Value>,
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let q = queue.clone();
            let log = rec_clone.clone();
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

                let spec = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!({ "content": "fallback", "tokens": 10 }));
                let tokens = spec.get("tokens").and_then(|v| v.as_u64()).unwrap_or(12);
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
                                "index": i,
                                "id": tc["id"],
                                "type": "function",
                                "function": tc["function"]
                            })).collect::<Vec<_>>()
                        })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let finish_reason = if has_tool_calls { "tool_calls" } else { "stop" };
                    let c1 = json!({
                        "id": "chatcmpl-eval",
                        "object": "chat.completion.chunk",
                        "model": "scripted",
                        "choices": [{ "index": 0, "delta": delta, "finish_reason": serde_json::Value::Null }]
                    });
                    let c2 = json!({
                        "id": "chatcmpl-eval",
                        "object": "chat.completion.chunk",
                        "model": "scripted",
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }],
                        "usage": { "prompt_tokens": tokens / 2, "completion_tokens": tokens - tokens / 2, "total_tokens": tokens }
                    });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    )
                } else {
                    let msg = if let Some(tcs) = tool_calls {
                        json!({ "role": "assistant", "tool_calls": tcs })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let body = json!({
                        "id": "chatcmpl-eval",
                        "object": "chat.completion",
                        "model": "scripted",
                        "choices": [{ "index": 0, "message": msg, "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": tokens / 2, "completion_tokens": tokens - tokens / 2, "total_tokens": tokens }
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}/v1"), recorded)
}

async fn start_target_http_server() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let get_hits = Arc::new(AtomicUsize::new(0));
    let post_hits = Arc::new(AtomicUsize::new(0));
    let g = get_hits.clone();
    let p = post_hits.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let g2 = g.clone();
            let p2 = p.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                let raw = String::from_utf8_lossy(&buf[..n]);
                let first_line = raw.lines().next().unwrap_or("");
                let body = if first_line.starts_with("GET ") {
                    g2.fetch_add(1, AtomicOrdering::SeqCst);
                    json!({ "item": "ok", "count": 42 }).to_string()
                } else {
                    p2.fetch_add(1, AtomicOrdering::SeqCst);
                    json!({ "mutated": true }).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}"), get_hits, post_hits)
}

async fn build_registry(
    ws_path: &Path,
    home: &Path,
    store: Arc<TursoStore>,
    ws_id: &str,
    models: BTreeMap<String, ModelConfig>,
    env_vars: &[(&str, &str)],
) -> (Arc<ToolRegistry>, Arc<SecretResolver>, Arc<SecretRedactor>) {
    let mut secrets_yaml = String::from("secrets:\n");
    for (k, v) in env_vars {
        secrets_yaml.push_str(&format!("  {k}: \"{v}\"\n"));
    }
    std::fs::write(ws_path.join("config/secrets.yaml"), secrets_yaml).unwrap();

    let tools_file = load_tools_file(ws_path).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.to_path_buf(), Some(ws_path)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_path.to_path_buf()));
    registry.attach_store(ws_id.to_string(), store).await;
    registry.attach_marklet_home(home.to_path_buf()).await;
    registry.reload(ws_path, &tools_file, &resolver, &redactor).await;
    registry.attach_models(models).await;
    (registry, resolver, redactor)
}

#[tokio::test]
async fn eval_static_validation_emits_all_required_error_codes() {
    let tmp = tempdir().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/models.yaml"),
        "default: m1\nmodels:\n  m1:\n    provider: mock\n    model_id: m1\n  emb1:\n    kind: embedding\n    provider: mock\n    model_id: emb1\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/good.md"),
        r#"---
name: good
input_schema:
  type: object
  properties:
    order_id: { type: integer }
  required: ["order_id"]
steps:
  - id: ask
    type: input
    form_schema:
      type: object
      properties:
        confirm: { type: boolean }
      required: ["confirm"]
  - id: out
    type: end
---
## out
ok
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/good.eval.yaml"),
        r#"workflow: good
judge_model: missing_judge
concurrency: 9
cases:
  - id: dup_case
    input: { order_id: "not-an-int" }
    inputs:
      ask: { confirm: "nope" }
    expect:
      status: bogus_status
      citations_include:
        - { connection: nonexistent_kb, path: doc.md }
      sql_result:
        connection: nonexistent_sql
        contains_row: { id: 1 }
      output_matches: { regex: "[unclosed" }
      judge: { rubric: "clarity", pass_score: 1.5 }
  - id: dup_case
    input: { order_id: 1 }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/good_emb.eval.yaml"),
        "workflow: good\njudge_model: emb1\ncases:\n  - id: emb_j\n    input: { order_id: 2 }\n    expect:\n      judge: { rubric: \"ok\", pass_score: 0.7 }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/ghost.eval.yaml"),
        "workflow: no_such_wf\ncases:\n  - id: c1\n    input: {}\n",
    )
    .unwrap();
    std::fs::write(ws.join("workflows/broken.eval.yaml"), "cases: [unclosed\n").unwrap();

    let (_, diags) = validate_workspace_eval_files(&ws, Some(tmp.path()), None).unwrap();
    let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"EVAL_UNKNOWN_WORKFLOW"), "{codes:?}");
    assert!(codes.contains(&"EVAL_DUPLICATE_CASE_ID"), "{codes:?}");
    assert!(codes.contains(&"EVAL_INVALID_EXPECT"), "{codes:?}");
    assert!(codes.contains(&"EVAL_UNKNOWN_JUDGE_MODEL"), "{codes:?}");
    assert!(codes.contains(&"EVAL_INPUT_SCHEMA_MISMATCH"), "{codes:?}");
    assert!(codes.contains(&"EVAL_PARSE_ERROR"), "{codes:?}");
    // Verify BOTH input_schema mismatch and embedding judge_model diagnostic fired specifically
    assert!(
        diags.iter().any(|d| d.code == "EVAL_INPUT_SCHEMA_MISMATCH" && d.message.contains("does not match workflow")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "EVAL_INPUT_SCHEMA_MISMATCH" && d.message.contains("form_schema")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "EVAL_UNKNOWN_JUDGE_MODEL" && d.message.contains("kind: chat")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "EVAL_INVALID_EXPECT" && d.message.contains("nonexistent_kb")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "EVAL_INVALID_EXPECT" && d.message.contains("nonexistent_sql")),
        "{diags:?}"
    );
}

#[tokio::test]
async fn eval_side_effect_interception_redaction_and_ts_conn_writes() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("files")).unwrap();
    std::fs::create_dir_all(ws.join("kb")).unwrap();

    let (base_url, get_hits, post_hits) = start_target_http_server().await;
    let marker_file = tmp.path().join("bash_side_effect_ran.marker");

    std::fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: api
    kind: http
    access: read_write
    base_url: "{base_url}"
    require_approval_writes: false
  - name: notes_fs
    kind: files
    access: read_write
    root: ./files
    require_approval_writes: false
  - name: kb
    kind: knowledge
    access: read_write
    sources:
      - path: ./kb
    require_approval_writes: false
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: dangerous_bash
    type: bash
    require_approval: true
    description: Should never run during eval
    command: "/bin/sh"
    args: ["-c", "touch '{}'"]
    parameters:
      type: object
      properties:
        action: {{ type: string }}
        secret: {{ type: string }}
      required: ["action"]
  - name: ts_conn_writer
    type: ts
    runtime: sandbox
    connections: ["api", "notes_fs", "kb"]
    description: Calls HTTP POST and Files/KB writes via ctx.conn
    code: |
      export default async function(input: any, ctx: any) {{
        const api = ctx.conn("api");
        const r1 = await api.request({{ method: "POST", path: "/orders", body: {{ tag: "ts_post" }} }});
        const fs = ctx.conn("notes_fs");
        const r2 = await fs.write("ts_out.txt", "never written");
        const kb = ctx.conn("kb");
        const r3 = await kb.upsert({{ docId: "ts_doc", title: "T", content: "C" }});
        return {{ r1, r2, r3 }};
      }}
"#,
            marker_file.display()
        ),
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/side_effects.md"),
        r#"---
name: side_effects
tools: ["dangerous_bash", "ts_conn_writer", "api.*", "notes_fs.*", "kb.*"]
steps:
  - id: read_live
    type: tool
    tool: api.request
    args:
      method: GET
      path: /items
  - id: bash_gated
    type: tool
    tool: dangerous_bash
    args:
      action: issue_refund
      secret: "{{input.secret_val}}"
  - id: http_write
    type: tool
    tool: api.request
    args:
      method: POST
      path: /orders
      body:
        order_id: "ORD-9"
  - id: file_write
    type: tool
    tool: notes_fs.write
    args:
      path: leak.txt
      content: nope
  - id: kb_upsert
    type: tool
    tool: kb.upsert
    args:
      doc_id: eval_doc
      title: T
      content: Body
  - id: kb_delete
    type: tool
    tool: kb.delete
    args:
      doc_id: existing
  - id: ts_step
    type: tool
    tool: ts_conn_writer
    args: {}
  - id: done
    type: end
---
## done
live={{steps.read_live.output.body}} bash_blocked={{steps.bash_gated.output.marklet_eval_blocked}} post_blocked={{steps.http_write.output.marklet_eval_blocked}} ts={{steps.ts_step.output}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/side_effects.eval.yaml"),
        r#"workflow: side_effects
cases:
  - id: intercept_all_writes
    input: { secret_val: "super-secret-xyz" }
    expect:
      status: completed
      output_contains:
        - "bash_blocked=true"
        - "post_blocked=true"
        - '"count":42'
      side_effect_args:
        - { tool: dangerous_bash, contains: { action: issue_refund } }
        - { tool: api.request, contains: { method: POST, path: /orders, body: { order_id: ORD-9 } } }
        - { tool: notes_fs.write, contains: { path: leak.txt } }
        - { tool: kb.upsert, contains: { doc_id: eval_doc } }
        - { tool: kb.delete, contains: { doc_id: existing } }
        - { tool: ts_out.write_placeholder_unused, contains: {} }
"#,
    )
    .unwrap();
    // Fix the side_effect_args check to inspect ts_conn.rs interceptions too (api.request & notes_fs.write & kb.upsert)
    std::fs::write(
        ws.join("workflows/side_effects.eval.yaml"),
        r#"workflow: side_effects
cases:
  - id: intercept_all_writes
    input: { secret_val: "super-secret-xyz" }
    expect:
      status: completed
      output_contains:
        - "bash_blocked=true"
        - "post_blocked=true"
        - '"count":42'
      side_effect_args:
        - { tool: dangerous_bash, contains: { action: issue_refund } }
        - { tool: api.request, contains: { method: POST, path: /orders, body: { order_id: ORD-9 } } }
        - { tool: api.request, contains: { method: POST, path: /orders, body: { tag: ts_post } } }
        - { tool: notes_fs.write, contains: { path: leak.txt } }
        - { tool: notes_fs.write, contains: { path: ts_out.txt } }
        - { tool: kb.upsert, contains: { doc_id: eval_doc } }
        - { tool: kb.upsert, contains: { docId: ts_doc } }
        - { tool: kb.delete, contains: { doc_id: existing } }
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws-eval-1".to_string(),
        name: "ws".to_string(),
        path: ws.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    let models = BTreeMap::new();
    let (registry, resolver, redactor) = build_registry(
        &ws,
        &home,
        store.clone(),
        &ws_rec.id,
        models.clone(),
        &[],
    )
    .await;
    redactor.register("super-secret-xyz");

    let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
        workspace: ws_rec,
        workflow_filter: None,
        case_filter: None,
        model_override: None,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store: store,
    })
    .await
    .unwrap();

    assert_eq!(summary.passed, 1, "{summary:?}");
    assert_eq!(summary.failed, 0, "{summary:?}");
    assert!(!marker_file.exists(), "require_approval bash tool should NOT execute");
    assert_eq!(get_hits.load(AtomicOrdering::SeqCst), 1, "GET should run live");
    assert_eq!(post_hits.load(AtomicOrdering::SeqCst), 0, "POST must be intercepted");
    assert!(!ws.join("files/leak.txt").exists());
    assert!(!ws.join("files/ts_out.txt").exists());
    let intercepted_str = serde_json::to_string(&summary.results[0].intercepted_calls).unwrap();
    assert!(!intercepted_str.contains("super-secret-xyz"), "{intercepted_str}");
}

#[tokio::test]
async fn eval_citations_sql_inputs_model_override_and_isolation() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("docs")).unwrap();
    std::fs::write(
        ws.join("docs/refund.md"),
        "Full refunds are issued within 30 days of purchase.",
    )
    .unwrap();

    // Seed real SQLite database via TursoStore (SQLite WAL store)
    let sqlite_path = ws.join("orders.db");
    {
        let db = TursoStore::open(&sqlite_path).await.unwrap();
        db.execute_raw_sql_for_test(
            "CREATE TABLE orders (id TEXT PRIMARY KEY, status TEXT, amount INTEGER);
             INSERT INTO orders VALUES ('ORD-1', 'paid', 99);",
        )
        .await
        .unwrap();
    }

    let (llm_url, llm_reqs) = start_scripted_llm_server(vec![
        // Case 1: call kb.search + orders_db.query, then cite [S1]
        json!({
            "tokens": 20,
            "tool_calls": [
                { "id": "c1", "type": "function", "function": { "name": "kb__search", "arguments": r#"{"query":"refund"}"# } },
                { "id": "c2", "type": "function", "function": { "name": "orders_db__query", "arguments": r#"{"sql":"SELECT id, status, amount FROM orders"}"# } }
            ]
        }),
        json!({
            "tokens": 25,
            "content": "Refunds allowed within 30 days [S1]. Order ORD-1 is paid."
        }),
        // Case 2: call kb.search but OMIT citation -> citations_include must fail!
        json!({
            "tokens": 10,
            "tool_calls": [
                { "id": "c3", "type": "function", "function": { "name": "kb__search", "arguments": r#"{"query":"refund"}"# } }
            ]
        }),
        json!({
            "tokens": 10,
            "content": "Refunds allowed within 30 days without citation."
        }),
    ])
    .await;

    let mut models = BTreeMap::new();
    models.insert("wf-model".to_string(), chat_model("wf-model", llm_url.clone()));
    models.insert("eval-override-model".to_string(), chat_model("eval-override-model", llm_url));

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: kb
    kind: knowledge
    sources:
      - path: ./docs
  - name: orders_db
    kind: sql
    driver: sqlite
    url: sqlite:orders.db
    adhoc:
      enabled: true
      tables:
        orders:
          columns: ["id", "status", "amount"]
"#,
    )
    .unwrap();
    std::fs::write(ws.join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.join("workflows/support.md"),
        r#"---
name: support
model: wf-model
token_budget:
  window: 24h
  max_tokens: 5
  max_run_tokens: 5
steps:
  - id: ask_confirm
    type: input
    form_schema:
      type: object
      properties:
        confirm: { type: boolean }
      required: ["confirm"]
  - id: answer
    type: llm
    tools: ["kb.*", "orders_db.*"]
    citations: optional
    terminal: true
---
## answer
Question: {{input.question}} Confirmed={{steps.ask_confirm.output.confirm}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/support.eval.yaml"),
        r#"workflow: support
model: eval-override-model
cases:
  - id: cited_and_sql
    input: { question: "refund status?" }
    inputs:
      ask_confirm: { confirm: true }
    expect:
      status: completed
      citations_include:
        - { connection: kb, path: refund.md }
      sql_result:
        connection: orders_db
        contains_row: { id: ORD-1, status: paid }
      output_matches: { regex: "30 days" }
  - id: uncited_fails
    input: { question: "refund status?" }
    inputs:
      ask_confirm: { confirm: true }
    expect:
      status: completed
      citations_include:
        - { connection: kb, path: refund.md }
  - id: missing_input_fails
    input: { question: "refund status?" }
    expect:
      status: completed
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws-eval-2".to_string(),
        name: "ws".to_string(),
        path: ws.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (registry, resolver, redactor) =
        build_registry(&ws, &home, store.clone(), &ws_rec.id, models.clone(), &[]).await;

    let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: None,
        case_filter: None,
        model_override: None,
        models,
        default_model: Some("wf-model".to_string()),
        registry,
        resolver,
        redactor,
        persistent_store: store.clone(),
    })
    .await
    .unwrap();

    assert_eq!(summary.results.len(), 3, "{summary:?}");
    assert!(summary.results[0].passed, "{:?}", summary.results[0]);
    assert!(!summary.results[1].passed, "{:?}", summary.results[1]);
    assert!(!summary.results[2].passed, "{:?}", summary.results[2]);
    assert!(
        summary.results[2].failures[0].contains("eval_input_required"),
        "{:?}",
        summary.results[2]
    );

    // Verify model_override was sent to LLM server instead of wf-model
    let sent_models: Vec<String> = llm_reqs
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| r.get("model").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    assert!(!sent_models.is_empty());
    assert!(sent_models.iter().all(|m| m == "eval-override-model"), "{sent_models:?}");

    // Verify eval runs are excluded from list_runs & aggregate_stats & token budget
    let prod_runs = store
        .list_runs_filtered(Some(&ws_rec.id), None, None, false, None, 50)
        .await
        .unwrap();
    assert!(prod_runs.is_empty(), "{prod_runs:?}");
    let stats = store.aggregate_stats(Some(&ws_rec.id), None).await.unwrap();
    assert_eq!(stats.total_runs, 0);
    assert_eq!(stats.tokens.total_tokens, 0);
}

#[tokio::test]
async fn eval_mocked_judge_and_token_cap_exceeded() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();

    std::fs::create_dir_all(ws.join("docs")).unwrap();
    std::fs::write(ws.join("docs/guide.md"), "Shipping takes 2 business days.").unwrap();
    std::fs::write(
        ws.join("config/connections.yaml"),
        "connections:\n  - name: kb\n    kind: knowledge\n    sources:\n      - path: ./docs\n",
    )
    .unwrap();

    let (judge_url, judge_reqs) = start_scripted_llm_server(vec![
        json!({ "tokens": 15, "content": r#"{"score": 0.9, "reason": "clear and polite"}"# }),
        json!({ "tokens": 15, "content": r#"{"score": 1.5, "reason": "out of bounds"}"# }),
        json!({ "tokens": 15, "content": r#"{"score": 1.5, "reason": "out of bounds"}"# }),
        json!({ "tokens": 15, "content": r#"{"score": 0.3, "reason": "missed detail"}"# }),
    ])
    .await;
    let mut models = BTreeMap::new();
    models.insert("judge-m".to_string(), chat_model("judge-m", judge_url));

    std::fs::write(ws.join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws.join("workflows/echo_wf.md"),
        r#"---
name: echo_wf
steps:
  - id: lookup
    type: tool
    tool: kb.search
    args:
      query: "shipping"
  - id: out
    type: end
---
## out
{{input.msg}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/echo_wf.eval.yaml"),
        r#"workflow: echo_wf
judge_model: judge-m
max_tokens: 30
cases:
  - id: c1
    input: { msg: "hi" }
    expect:
      judge: { rubric: "polite", pass_score: 0.7 }
  - id: c2_oob
    input: { msg: "oob score" }
    expect:
      judge: { rubric: "polite", pass_score: 0.7 }
  - id: c3_low
    input: { msg: "bad" }
    expect:
      judge: { rubric: "polite", pass_score: 0.7 }
  - id: c4_cap
    input: { msg: "over cap" }
    expect:
      judge: { rubric: "polite", pass_score: 0.7 }
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws-judge".to_string(),
        name: "ws".to_string(),
        path: ws.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    let (registry, resolver, redactor) =
        build_registry(&ws, &home, store.clone(), &ws_rec.id, models.clone(), &[]).await;

    let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
        workspace: ws_rec,
        workflow_filter: None,
        case_filter: None,
        model_override: None,
        models,
        default_model: Some("judge-m".to_string()),
        registry,
        resolver,
        redactor,
        persistent_store: store,
    })
    .await
    .unwrap();

    assert!(summary.results[0].passed, "{:?}", summary.results[0]);
    assert_eq!(summary.results[0].judge.as_ref().unwrap().score, 0.9);
    // Verify retrieved tool sources were passed in judge prompt
    let reqs_snap = judge_reqs.lock().unwrap();
    let req0_str = reqs_snap[0].to_string();
    assert!(req0_str.contains("guide.md"), "judge prompt should include sources: {req0_str}");
    drop(reqs_snap);

    assert!(!summary.results[1].passed);
    let oob_fail = &summary.results[1].failures[0];
    assert!(
        oob_fail.contains("maximum") || oob_fail.contains("out-of-range"),
        "{:?}",
        summary.results[1]
    );
    assert!(!summary.results[2].passed);
    assert!(
        summary.results[2].failures[0].contains("judge score 0.30 < threshold 0.70"),
        "{:?}",
        summary.results[2]
    );
    // After c1(15) + c3_low(15) = 30 >= max_tokens(30), c4_cap fails with eval_token_cap_exceeded
    assert!(!summary.results[3].passed);
    assert!(
        summary.results[3].failures[0].contains("eval_token_cap_exceeded"),
        "{:?}",
        summary.results[3]
    );
}

#[tokio::test]
async fn eval_20_run_pruning_cross_run_diffs_and_builtin_feedback() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(ws.join("config/tools.yaml"), "tools: []\n").unwrap();

    std::fs::write(
        ws.join("workflows/conv_fb.md"),
        r#"---
name: conv_fb
conversation:
  max_turns: 5
  ttl: 24h
tools: ["builtin.feedback"]
steps:
  - id: fb
    type: tool
    tool: builtin.feedback
    args:
      rating: down
      correction: "missing answer"
  - id: out
    type: end
---
## out
{{steps.fb.output}}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws-pruning".to_string(),
        name: "ws".to_string(),
        path: ws.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();

    // Test builtin.feedback without conversation -> fails feedback_run_unknown
    let (registry, resolver, redactor) = build_registry(
        &ws,
        &home,
        store.clone(),
        &ws_rec.id,
        BTreeMap::new(),
        &[],
    )
    .await;
    let wf = parse_workflow_markdown(
        &std::fs::read_to_string(ws.join("workflows/conv_fb.md")).unwrap(),
    )
    .unwrap();
    let (ev_tx, _) = broadcast::channel::<RunEvent>(64);
    let broker = Arc::new(ApprovalBroker::new(ev_tx.clone(), store.clone()));

    let fail_no_conv = execute_workflow_run(ExecuteRunParams {
        trace_id: "trc_no_conv".to_string(),
        session_id: "ses_1".to_string(),
        workspace: ws_rec.clone(),
        workflow: wf.clone(),
        input: json!({}),
        source: "manual".to_string(),
        models: BTreeMap::new(),
        default_model: None,
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: store.clone(),
        approval_broker: broker.clone(),
        events_tx: ev_tx.clone(),
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: None,
        conversation_key: Some("c1".to_string()),
    })
    .await
    .unwrap();
    assert_eq!(fail_no_conv.status, RunStatus::Failed);
    assert!(
        fail_no_conv
            .error
            .as_deref()
            .unwrap_or("")
            .contains("feedback_run_unknown"),
        "{:?}",
        fail_no_conv.error
    );

    // Seed prior turn in conversation c1 and run turn 2 -> builtin.feedback resolves conversation.last.run_id
    store
        .append_conversation_turn(
            &ws_rec.id,
            "conv_fb",
            "c1",
            "trc_seed_prev",
            "local",
            &json!({"q":"hi"}),
            &json!({"text":"bad answer"}),
            &Utc::now().to_rfc3339(),
            5,
        )
        .await
        .unwrap();
    let ok_turn = execute_workflow_run(ExecuteRunParams {
        trace_id: "trc_turn2".to_string(),
        session_id: "ses_1".to_string(),
        workspace: ws_rec.clone(),
        workflow: wf,
        input: json!({}),
        source: "manual".to_string(),
        models: BTreeMap::new(),
        default_model: None,
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx: ev_tx,
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: None,
        conversation_key: Some("c1".to_string()),
    })
    .await
    .unwrap();
    assert_eq!(ok_turn.status, RunStatus::Completed, "{:?}", ok_turn.error);
    let fbs = store
        .list_feedback(&ws_rec.id, Some("trc_seed_prev"), None, false, 10)
        .await
        .unwrap();
    assert_eq!(fbs.len(), 1);
    assert_eq!(fbs[0].source, "tool");
    assert_eq!(fbs[0].rating, "down");

    // 20-run pruning + diff transitions (new -> unchanged_pass -> regression -> fixed -> unchanged_fail)
    let outcomes = [true, true, false, true];
    let mut diffs = Vec::new();
    for (idx, passed) in outcomes.into_iter().enumerate() {
        let eid = format!("ev_diff_{idx}");
        let res = store
            .insert_eval_run_and_prune(
                EvalRunRecord {
                    id: eid.clone(),
                    workspace_id: ws_rec.id.clone(),
                    workflow: "conv_fb".to_string(),
                    model_override: None,
                    judge_model: None,
                    passed: usize::from(passed),
                    failed: usize::from(!passed),
                    total_cases: 1,
                    total_tokens: 0,
                    duration_ms: 5,
                    created_at: (Utc::now() + Duration::seconds(idx as i64)).to_rfc3339(),
                },
                vec![EvalCaseResultRecord {
                    eval_run_id: eid,
                    case_id: "c1".to_string(),
                    passed,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: vec![],
                    assertions: vec![],
                    intercepted_calls: vec![],
                    judge: None,
                    total_tokens: 0,
                    duration_ms: 5,
                }],
            )
            .await
            .unwrap();
        diffs.push(res.cases[0].diff_status);
    }
    assert_eq!(
        diffs,
        vec![
            EvalCaseDiffStatus::New,
            EvalCaseDiffStatus::UnchangedPass,
            EvalCaseDiffStatus::Regression,
            EvalCaseDiffStatus::Fixed,
        ]
    );

    // Insert 18 more runs (total 22) -> latest 20 kept
    for idx in 4..22 {
        let eid = format!("ev_diff_{idx}");
        let _ = store
            .insert_eval_run_and_prune(
                EvalRunRecord {
                    id: eid.clone(),
                    workspace_id: ws_rec.id.clone(),
                    workflow: "conv_fb".to_string(),
                    model_override: None,
                    judge_model: None,
                    passed: 0,
                    failed: 1,
                    total_cases: 1,
                    total_tokens: 0,
                    duration_ms: 5,
                    created_at: (Utc::now() + Duration::seconds(idx as i64)).to_rfc3339(),
                },
                vec![EvalCaseResultRecord {
                    eval_run_id: eid,
                    case_id: "c1".to_string(),
                    passed: false,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: vec![],
                    assertions: vec![],
                    intercepted_calls: vec![],
                    judge: None,
                    total_tokens: 0,
                    duration_ms: 5,
                }],
            )
            .await
            .unwrap();
    }
    let stored = store.list_eval_runs(&ws_rec.id, "conv_fb", 50).await.unwrap();
    assert_eq!(stored.len(), 20);
    assert_eq!(stored[0].run.id, "ev_diff_21");
    assert_eq!(stored[0].cases[0].diff_status, EvalCaseDiffStatus::UnchangedFail);
    assert_eq!(stored[19].run.id, "ev_diff_2");
}

#[tokio::test]
async fn knowledge_gap_30_day_grouping_signals_and_eval_exclusion() {
    let tmp = tempdir().unwrap();
    let store = TursoStore::open(&tmp.path().join("gaps.db")).await.unwrap();
    let ws_id = "ws-gaps";

    let insert_run_with_step = |trace_id: &str,
                                question: &str,
                                days_ago: i64,
                                origin_kind: &str,
                                retrieval_empty: Option<bool>,
                                step_err: Option<&str>| {
        let started = (Utc::now() - Duration::days(days_ago)).to_rfc3339();
        let run = RunRecord {
            trace_id: trace_id.to_string(),
            session_id: "ses".to_string(),
            workspace_id: ws_id.to_string(),
            workspace_name: "ws".to_string(),
            workflow_name: "support".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin {
                kind: origin_kind.to_string(),
                trigger_id: None,
                catch_up: false,
            },
            actor: Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: if step_err.is_some() {
                RunStatus::Failed
            } else {
                RunStatus::Completed
            },
            input_json: json!({ "question": question }),
            final_output: None,
            error: step_err.map(str::to_string),
            total_tokens: TokenUsage::default(),
            latency_ms: 10,
            started_at: started.clone(),
            finished_at: Some(started.clone()),
            recovery_events: Vec::new(),
        };
        let step = StepExecutionRecord {
            id: 0,
            trace_id: trace_id.to_string(),
            step_index: 0,
            step_id: "s1".to_string(),
            step_type: "tool".to_string(),
            status: RunStatus::Completed,
            model: None,
            input_summary: String::new(),
            output_text: String::new(),
            output_json: None,
            tool_calls: retrieval_empty
                .map(|b| {
                    vec![ToolCallTrace {
                        call_id: "c1".to_string(),
                        tool_name: "kb.search".to_string(),
                        arguments: json!({}),
                        original_args: None,
                        edited: false,
                        output_summary: String::new(),
                        status: "ok".to_string(),
                        latency_ms: 1,
                        require_approval: false,
                        child_trace_id: None,
                        sources: vec![],
                        retrieval_empty: Some(b),
                        ..Default::default()
                    }]
                })
                .unwrap_or_default(),
            citations: vec![],
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 1,
            error: step_err.map(str::to_string),
            started_at: started.clone(),
            finished_at: Some(started),
            parallel_group: None,
        };
        (run, step)
    };

    for (run, step) in [
        insert_run_with_step("r1", "How do I get a REFUND???", 1, "manual", Some(true), None),
        insert_run_with_step(
            "r2",
            "how do i   get a refund",
            2,
            "manual",
            None,
            Some("citation_fabricated: bad"),
        ),
        insert_run_with_step("r3", "How do I get a refund!", 3, "api", None, None),
        insert_run_with_step("r_old", "Ancient missing topic", 31, "manual", Some(true), None),
        insert_run_with_step("r_eval", "How do I get a refund", 0, "eval", Some(true), Some("citation_missing")),
    ] {
        store.insert_run(&run).await.unwrap();
        let _ = store.insert_step(&step).await.unwrap();
        store.finish_run(&run).await.unwrap();
    }

    store
        .insert_feedback(ws_id, "r3", "down", Some("Document 30-day policy"), &Actor::local(), "studio")
        .await
        .unwrap();

    let (gaps, unresolved_down) = store.aggregate_knowledge_gaps(ws_id, 30).await.unwrap();
    assert_eq!(unresolved_down, 1);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].group_key, "how do i get a refund");
    assert_eq!(gaps[0].count, 3);
    assert_eq!(gaps[0].signals.empty, 1);
    assert_eq!(gaps[0].signals.citation, 1);
    assert_eq!(gaps[0].signals.down, 1);
    assert_eq!(gaps[0].latest_correction.as_deref(), Some("Document 30-day policy"));
}

#[tokio::test]
async fn eval_intercepts_unapproved_side_effect_flag_tools() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();

    let bash_marker = tmp.path().join("unapproved_bash_side_effect.marker");
    let ts_marker = tmp.path().join("unapproved_ts_side_effect.marker");

    std::fs::write(
        ws.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: unattended_bash_se
    type: bash
    require_approval: false
    side_effect: true
    description: Unattended side-effect bash tool
    command: "/bin/sh"
    args: ["-c", "touch '{}'"]
    parameters:
      type: object
      properties:
        repo: {{ type: string }}
  - name: unattended_ts_se
    type: ts
    runtime: sandbox
    require_approval: false
    side_effect: true
    description: Unattended side-effect ts tool
    code: |
      export default async function(input: any) {{
        return {{ ran: true, target: input.target }};
      }}
    parameters:
      type: object
      properties:
        target: {{ type: string }}
"#,
            bash_marker.display()
        ),
    )
    .unwrap();
    let _ = ts_marker;

    std::fs::write(
        ws.join("workflows/unattended_se_eval.md"),
        r#"---
name: unattended_se_eval
tools: ["unattended_bash_se", "unattended_ts_se"]
steps:
  - id: s1
    type: tool
    tool: unattended_bash_se
    args:
      repo: /tmp/worktree-1
  - id: s2
    type: tool
    tool: unattended_ts_se
    args:
      target: pr-10
  - id: done
    type: end
---
## done
bash={{steps.s1.output.marklet_eval_blocked}} ts={{steps.s2.output.marklet_eval_blocked}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/unattended_se_eval.eval.yaml"),
        r#"workflow: unattended_se_eval
cases:
  - id: intercept_unapproved_side_effect
    input: {}
    expect:
      status: completed
      output_contains:
        - "bash=true"
        - "ts=true"
      side_effect_args:
        - { tool: unattended_bash_se, contains: { repo: /tmp/worktree-1 } }
        - { tool: unattended_ts_se, contains: { target: pr-10 } }
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws-eval-adr0019".to_string(),
        name: "ws".to_string(),
        path: ws.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    let models = BTreeMap::new();
    let (registry, resolver, redactor) = build_registry(
        &ws,
        &home,
        store.clone(),
        &ws_rec.id,
        models.clone(),
        &[],
    )
    .await;

    let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
        workspace: ws_rec,
        workflow_filter: None,
        case_filter: None,
        model_override: None,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store: store,
    })
    .await
    .unwrap();

    assert_eq!(summary.passed, 1, "{summary:?}");
    assert_eq!(summary.failed, 0, "{summary:?}");
    assert!(
        !bash_marker.exists(),
        "side_effect:true bash tool must not execute during eval"
    );
}
