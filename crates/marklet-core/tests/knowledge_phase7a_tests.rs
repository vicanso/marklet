use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use marklet_core::config::connections::{
    ConnectionAccess, ConnectionConfig, ConnectionKind, KnowledgeChunkConfig, KnowledgeSourceConfig,
};
use marklet_core::config::models::{ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_file;
use marklet_core::llm::build_provider;
use marklet_core::registry::connections::knowledge::{reindex_connection, search_knowledge};
use marklet_core::registry::ts_types::generate_marklet_env_dts;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::testing::{run_workspace_tests, RunWorkspaceTestsOptions};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn embed_model_cfg(name: &str, base_url: Option<String>, provider: ModelProviderKind) -> ModelConfig {
    ModelConfig {
        name: name.to_string(),
        kind: ModelKind::Embedding,
        provider,
        base_url,
        api_key: None,
        model_id: "mock-embed".to_string(),
        structured_output: StructuredOutputMode::Auto,
        temperature: None,
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

async fn start_mock_openai_embed_server(embed_calls: Arc<AtomicUsize>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let counter = embed_calls.clone();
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
                counter.fetch_add(1, Ordering::SeqCst);

                let inputs: Vec<String> = match &req["input"] {
                    Value::Array(arr) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect(),
                    Value::String(s) => vec![s.clone()],
                    _ => Vec::new(),
                };
                let data: Vec<Value> = inputs
                    .iter()
                    .enumerate()
                    .map(|(i, text)| {
                        let vec = if text.contains("authentication credentials")
                            || text.contains("login token verification")
                        {
                            vec![1.0f32, 0.0, 0.0]
                        } else if text.contains("shipping") {
                            vec![0.0f32, 1.0, 0.0]
                        } else {
                            vec![0.1f32, 0.1, 1.0]
                        };
                        json!({ "object": "embedding", "index": i, "embedding": vec })
                    })
                    .collect();

                let resp_body = json!({ "object": "list", "data": data }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/v1")
}

#[tokio::test]
async fn chinese_bm25_and_corrupt_pdf_handling() {
    let dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::write(
        dir.path().join("docs/refund.md"),
        "---\ntitle: 退款政策说明\n---\n\n支持七天无理由退款，审批通过后原路退回账户。\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("docs/travel.txt"),
        "出差住宿与交通费用报销需附电子发票并在月末前提交。",
    )
    .unwrap();
    std::fs::write(dir.path().join("docs/broken.pdf"), b"%PDF-1.4\nnot valid xref").unwrap();

    let conn = ConnectionConfig {
        name: "docs".to_string(),
        kind: ConnectionKind::Knowledge,
        access: ConnectionAccess::Read,
        sources: vec![KnowledgeSourceConfig {
            path: "./docs".to_string(),
            include: Vec::new(),
        }],
        chunk: Some(KnowledgeChunkConfig {
            max_chars: 400,
            overlap_chars: 50,
        }),
        ..serde_yaml::from_str::<ConnectionConfig>("name: docs\nkind: knowledge").unwrap()
    };

    let models = BTreeMap::new();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();
    let status = reindex_connection(
        home.path(),
        "ws_cn",
        dir.path(),
        &conn,
        &models,
        &resolver,
        &redactor,
    )
    .await
    .unwrap();
    assert_eq!(status.state, "idle");
    assert_eq!(status.doc_count, 2);
    assert_eq!(status.failures.len(), 1);
    assert!(status.failures[0].path.ends_with("broken.pdf"), "{status:?}");

    let hits = search_knowledge(
        home.path(),
        "ws_cn",
        dir.path(),
        &conn,
        &models,
        &resolver,
        &redactor,
        "退款政策",
        Some(5),
        None,
        false,
    )
    .await
    .unwrap();
    assert!(!hits.hits.is_empty());
    assert_eq!(hits.hits[0].title, "退款政策说明");
    assert!(hits.hits[0].score > 0.0);

    let zero = search_knowledge(
        home.path(),
        "ws_cn",
        dir.path(),
        &conn,
        &models,
        &resolver,
        &redactor,
        "完全无关的词组",
        Some(5),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(zero.total_hits, 0);
}

#[tokio::test]
async fn hybrid_rrf_vector_and_incremental_sha256_reindex() {
    let dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("kb")).unwrap();
    std::fs::write(
        dir.path().join("kb/auth.md"),
        "# Auth Spec\n\nRotate bearer authentication credentials every 24 hours.\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("kb/shipping.md"),
        "# Shipping FAQ\n\nStandard shipping takes three business days.\n",
    )
    .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let base_url = start_mock_openai_embed_server(calls.clone()).await;
    let mut models = BTreeMap::new();
    models.insert(
        "embedder".to_string(),
        embed_model_cfg("embedder", Some(base_url), ModelProviderKind::OpenAiCompatible),
    );

    let conn: ConnectionConfig = serde_yaml::from_str(
        r#"
name: kb
kind: knowledge
embedding_model: embedder
sources:
  - path: ./kb
"#,
    )
    .unwrap();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();

    // 1. Initial index embeds all 2 chunks
    let s1 = reindex_connection(home.path(), "ws_rrf", dir.path(), &conn, &models, &resolver, &redactor)
        .await
        .unwrap();
    assert_eq!(s1.doc_count, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 2. Reindex unchanged skips embedding calls completely
    let s2 = reindex_connection(home.path(), "ws_rrf", dir.path(), &conn, &models, &resolver, &redactor)
        .await
        .unwrap();
    assert_eq!(s2.doc_count, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 3. Semantic query with zero keyword overlap recalls auth.md via vector RRF leg
    let search = search_knowledge(
        home.path(),
        "ws_rrf",
        dir.path(),
        &conn,
        &models,
        &resolver,
        &redactor,
        "login token verification",
        Some(5),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(search.hits[0].path, "kb/auth.md");
    let before_mod_calls = calls.load(Ordering::SeqCst);

    // 4. Modifying one file triggers embedding call only for that file; deleting removes from search
    std::fs::write(
        dir.path().join("kb/shipping.md"),
        "# Shipping Updated\n\nExpress shipping takes one day.\n",
    )
    .unwrap();
    reindex_connection(home.path(), "ws_rrf", dir.path(), &conn, &models, &resolver, &redactor)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), before_mod_calls + 1);

    std::fs::remove_file(dir.path().join("kb/shipping.md")).unwrap();
    let after_del =
        reindex_connection(home.path(), "ws_rrf", dir.path(), &conn, &models, &resolver, &redactor)
            .await
            .unwrap();
    assert_eq!(after_del.doc_count, 1);

    let provider = build_provider(&models["embedder"], &resolver, &redactor).unwrap();
    assert!(provider.test_connection().await.unwrap().contains("dim=3"));
}

#[tokio::test]
async fn file_backed_upsert_delete_approval_and_ts_knowledge_conn() {
    let dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::create_dir_all(dir.path().join("workflows")).unwrap();
    std::fs::write(
        dir.path().join("config/connections.yaml"),
        r#"
connections:
  - name: kb_rw
    kind: knowledge
    access: read_write
    sources:
      - path: ./docs
  - name: kb_ro
    kind: knowledge
    access: read
    sources:
      - path: ./docs
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("config/tools.yaml"),
        r#"
tools:
  - name: kb_ts
    type: ts
    runtime: sandbox
    description: Exercise KnowledgeConn
    connections: [kb_rw]
    parameters:
      type: object
      properties: {}
    code: |
      export default async function(_input, ctx) {
        const kb = ctx.conn("kb_rw");
        const up = await kb.upsert({ docId: "ts_doc_1", title: "TS Title", content: "Alpha phoenix body" });
        const found = await kb.search("phoenix", { topK: 5 });
        const del = await kb.delete("ts_doc_1");
        return { up, found, del };
      }
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(dir.path()).unwrap();
    let dts = generate_marklet_env_dts();
    assert!(dts.contains("interface KnowledgeConn"));
    assert!(dts.contains("upsert(doc:"));
    assert!(dts.contains("delete(docId: string)"));

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_kb_test".to_string(),
        name: "kb-test".to_string(),
        path: dir.path().to_string_lossy().to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let registry = Arc::new(ToolRegistry::new(dir.path().to_path_buf()));
    registry.attach_store(ws.id.clone(), store.clone()).await;
    registry.attach_marklet_home(home.path().to_path_buf()).await;
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    registry
        .reload(dir.path(), &tools_file, &resolver, &redactor)
        .await;

    assert!(!registry.get_tool_info("kb_rw.search").await.unwrap().require_approval);
    assert!(registry.get_tool_info("kb_rw.upsert").await.unwrap().require_approval);
    assert!(registry.get_tool_info("kb_rw.delete").await.unwrap().require_approval);
    assert!(registry.get_tool_info("kb_ro.upsert").await.is_none());

    let bad = registry
        .execute_tool_detailed(
            "kb_rw.upsert",
            &json!({"doc_id": "../bad", "title": "x", "content": "y"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert!(format!("{:?}", bad.outcome).contains("invalid_doc_id"), "{:?}", bad.outcome);

    let up = registry
        .execute_tool_detailed(
            "kb_rw.upsert",
            &json!({"doc_id": "runbook_1", "title": "Runbook", "content": "Restart cache cluster safely", "source_url": "https://intranet/rb1"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    let up_str = match up.outcome {
        marklet_core::registry::bash::ToolExecOutcome::Success(s) => s,
        other => panic!("unexpected upsert outcome: {other:?}"),
    };
    let up_json: Value = serde_json::from_str(&up_str).unwrap();
    assert_eq!(up_json["doc_id"], "runbook_1");
    assert!(dir.path().join("docs/_ingested/runbook_1.md").exists());

    let searched = registry
        .execute_tool_detailed(
            "kb_rw.search",
            &json!({"query": "cache cluster"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    assert_eq!(searched.sources.len(), 1);
    assert_eq!(searched.sources[0].kind, "knowledge");
    assert_eq!(searched.sources[0].doc_id.as_deref(), Some("runbook_1"));

    let deleted = registry
        .execute_tool_detailed(
            "kb_rw.delete",
            &json!({"doc_id": "runbook_1"}),
            &resolver,
            &redactor,
            None,
        )
        .await;
    let del_str = match deleted.outcome {
        marklet_core::registry::bash::ToolExecOutcome::Success(s) => s,
        other => panic!("unexpected delete outcome: {other:?}"),
    };
    assert_eq!(serde_json::from_str::<Value>(&del_str).unwrap()["deleted"], true);
    assert!(!dir.path().join("docs/_ingested/runbook_1.md").exists());

    let ts_res = registry
        .execute_tool_detailed("kb_ts", &json!({}), &resolver, &redactor, None)
        .await;
    let ts_str = match ts_res.outcome {
        marklet_core::registry::bash::ToolExecOutcome::Success(s) => s,
        other => panic!("unexpected ts outcome: {other:?}"),
    };
    let ts_val: Value = serde_json::from_str(&ts_str).unwrap();
    assert_eq!(ts_val["up"]["docId"], "ts_doc_1");
    assert_eq!(ts_val["found"]["hits"][0]["docId"], "ts_doc_1");
    assert_eq!(ts_val["del"]["deleted"], true);
    assert_eq!(ts_res.sources.len(), 1);

    std::fs::write(
        dir.path().join("workflows/write_kb.md"),
        r#"---
name: write_kb
model: mock-smart
steps:
  - id: save
    type: tool
    tool: kb_rw.upsert
    args:
      doc_id: d1
      title: T
      content: B
    terminal: true
---
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("workflows/write_kb.test.yaml"),
        "cases:\n  - name: unmocked_fails\n    input: {}\n",
    )
    .unwrap();
    let test_summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws.clone(),
        workflow_filter: Some("write_kb".to_string()),
        case_filter: None,
        include_callers: false,
        models: BTreeMap::new(),
        default_model: None,
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        persistent_store: store.clone(),
    })
    .await
    .unwrap();
    assert!(!test_summary.results[0].passed);
    assert!(
        test_summary.results[0]
            .failures
            .join("\n")
            .contains("unmocked_side_effect_tool"),
        "{:?}",
        test_summary.results[0]
    );
}

#[tokio::test]
async fn uncreated_workspace_relative_knowledge_dir_indexes_empty_without_failure_and_passes_test() {
    use marklet_core::config::connections::resolve_workspace_or_tilde_path;
    use marklet_core::registry::connections::knowledge::test_knowledge_connection;

    let dir = tempdir().unwrap();
    let home = tempdir().unwrap();

    let resolved = resolve_workspace_or_tilde_path(dir.path(), "./knowledge").unwrap();
    assert_eq!(resolved, dir.path().join("knowledge"));
    assert!(!resolved.to_string_lossy().contains("/./"));

    let conn: ConnectionConfig = serde_yaml::from_str(
        r#"
name: kb_corrections
kind: knowledge
access: read_write
sources:
  - path: ./knowledge
    include:
      - "**/*.md"
ingest_dir: ./knowledge/ingested
"#,
    )
    .unwrap();

    let models = BTreeMap::new();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();

    let status = reindex_connection(
        home.path(),
        "ws_empty_kb",
        dir.path(),
        &conn,
        &models,
        &resolver,
        &redactor,
    )
    .await
    .unwrap();
    assert_eq!(status.state, "idle");
    assert_eq!(status.doc_count, 0);
    assert!(status.failures.is_empty(), "{status:?}");
    assert!(dir.path().join("knowledge").is_dir());
    assert!(dir.path().join("knowledge/ingested").is_dir());

    let tested = test_knowledge_connection(dir.path(), &conn, &models, &resolver, &redactor)
        .await
        .expect("workspace-relative empty knowledge dir should pass test");
    assert_eq!(tested["ok"], true);
}
