use std::sync::Arc;

use marklet_daemon::{DaemonConfig, DaemonState};
use serde_json::{json, Value};
use tempfile::TempDir;

#[tokio::test]
async fn phase7a_daemon_knowledge_routes_and_file_watch() {
    let home = TempDir::new().unwrap();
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
    std::fs::create_dir_all(ws_path.join("docs")).unwrap();
    std::fs::write(
        ws_path.join("docs/intro.md"),
        "---\ntitle: 平台介绍\n---\n\n支持本地混合检索与引用校验。\n",
    )
    .unwrap();
    std::fs::write(ws_path.join("docs/corrupt.pdf"), b"%PDF-1.4\ncorrupt").unwrap();
    std::fs::write(
        ws_path.join("config/connections.yaml"),
        r#"connections:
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

    state.reload_workspace("starter").await.unwrap();

    // 1. POST .../reindex + GET .../index-status
    let (re_st, re_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/reindex",
            None,
        )
        .await
        .unwrap();
    assert_eq!(re_st, 200, "{re_raw}");
    let re_val: Value = serde_json::from_str(&re_raw).unwrap();
    assert_eq!(re_val["state"], "idle");
    assert_eq!(re_val["doc_count"], 1);
    assert_eq!(re_val["failures"].as_array().unwrap().len(), 1);

    let (st_code, st_raw) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/connections/kb_rw/index-status",
            None,
        )
        .await
        .unwrap();
    assert_eq!(st_code, 200, "{st_raw}");
    let st_val: Value = serde_json::from_str(&st_raw).unwrap();
    assert_eq!(st_val["doc_count"], 1);

    // 2. POST .../search-preview (Chinese query)
    let (sp_st, sp_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/search-preview",
            Some(json!({ "query": "混合检索", "top_k": 5 }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(sp_st, 200, "{sp_raw}");
    let sp_val: Value = serde_json::from_str(&sp_raw).unwrap();
    assert_eq!(sp_val["total_hits"], 1);
    assert_eq!(sp_val["hits"][0]["title"], "平台介绍");

    // 3. POST .../documents -> upsert -> search -> DELETE .../documents/{doc_id}
    let (bad_id_st, bad_id_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/documents",
            Some(json!({ "doc_id": "bad/id", "title": "x", "content": "y" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(bad_id_st, 400, "{bad_id_raw}");

    let (ro_st, ro_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_ro/documents",
            Some(json!({ "doc_id": "doc1", "title": "x", "content": "y" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(ro_st, 403, "{ro_raw}");

    let (up_st, up_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/documents",
            Some(
                json!({
                    "doc_id": "faq_refund",
                    "title": "退款常见问题",
                    "content": "订单退款在两个工作日内到账。",
                    "source_url": "https://docs.example.com/refund"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(up_st, 200, "{up_raw}");
    let up_val: Value = serde_json::from_str(&up_raw).unwrap();
    assert_eq!(up_val["doc_id"], "faq_refund");
    assert!(ws_path.join("docs/_ingested/faq_refund.md").exists());

    let (sp2_st, sp2_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/search-preview",
            Some(json!({ "query": "两个工作日", "top_k": 5 }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(sp2_st, 200, "{sp2_raw}");
    let sp2_val: Value = serde_json::from_str(&sp2_raw).unwrap();
    assert_eq!(sp2_val["hits"][0]["doc_id"], "faq_refund");

    let (del_st, del_raw) = state
        .in_process_request(
            "DELETE",
            "/api/v1/workspaces/starter/connections/kb_rw/documents/faq_refund",
            None,
        )
        .await
        .unwrap();
    assert_eq!(del_st, 200, "{del_raw}");
    assert_eq!(serde_json::from_str::<Value>(&del_raw).unwrap()["deleted"], true);

    let (sp3_st, sp3_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/workspaces/starter/connections/kb_rw/search-preview",
            Some(json!({ "query": "两个工作日", "top_k": 5 }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(sp3_st, 200, "{sp3_raw}");
    assert_eq!(serde_json::from_str::<Value>(&sp3_raw).unwrap()["total_hits"], 0);

    // 4. Knowledge directory file_watch (2s debounce) indexes newly written file automatically
    std::fs::write(
        ws_path.join("docs/watched_note.md"),
        "---\ntitle: Watched Note\n---\n\nUnique sentinel phrase nebula42zebra.\n",
    )
    .unwrap();
    let mut watched_found = false;
    for _ in 0..25 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let (st, raw) = state
            .in_process_request(
                "POST",
                "/api/v1/workspaces/starter/connections/kb_rw/search-preview",
                Some(json!({ "query": "nebula42zebra", "top_k": 5 }).to_string()),
            )
            .await
            .unwrap();
        if st == 200 {
            let v: Value = serde_json::from_str(&raw).unwrap();
            if v["total_hits"].as_u64() == Some(1) {
                watched_found = true;
                break;
            }
        }
    }
    assert!(watched_found, "expected 2s-debounced watcher to index watched_note.md");

    // 5. Non-knowledge connection rejected cleanly
    let (bad_kind_st, _) = state
        .in_process_request(
            "GET",
            "/api/v1/workspaces/starter/connections/missing/index-status",
            None,
        )
        .await
        .unwrap();
    assert_eq!(bad_kind_st, 404);

    let _ = Arc::strong_count(&state);
    state.shutdown().await;
}
