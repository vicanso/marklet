use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use marklet_core::attachments::{
    detect_image_mime_and_ext, normalize_input_data_images, resolve_attachment_file,
    spool_data_uri_image, spool_image_bytes, validate_image_bytes, MAX_IMAGE_BYTES,
};
use marklet_core::config::actors::Actor;
use marklet_core::config::connections::{load_connections_yaml, ConnectionsYamlFile};
use marklet_core::config::models::{
    ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode,
};
use marklet_core::config::preferences::RetentionPolicyConfig;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_file;
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, DiagnosticSeverity,
    WorkflowValidationOptions,
};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::{RunOrigin, RunStatus};
use marklet_core::engine::runner::{
    execute_workflow_run, execute_workflow_run_with_origin, ExecuteRunParams,
};
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{prune_expired_attachments, TursoStore, WorkspaceRecord};
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

fn tiny_png_bytes() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(TINY_PNG_B64)
        .expect("valid png base64")
}

async fn start_vision_mock_server() -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded_reqs = Arc::new(Mutex::new(Vec::new()));
    let req_log = recorded_reqs.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let log = req_log.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if raw.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let he = header_end.unwrap_or(raw.len());
                let body_str = String::from_utf8_lossy(&raw[he..]);
                let req: Value = serde_json::from_str(&body_str).unwrap_or_default();
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                log.lock().unwrap().push(req);

                let reply = "Receipt verified [S1].";
                let resp = if is_stream {
                    let chunk1 = json!({
                        "id": "chatcmpl-vision",
                        "object": "chat.completion.chunk",
                        "model": "vision-chat",
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "content": reply },
                            "finish_reason": serde_json::Value::Null
                        }]
                    });
                    let chunk2 = json!({
                        "id": "chatcmpl-vision",
                        "object": "chat.completion.chunk",
                        "model": "vision-chat",
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 12, "completion_tokens": 6, "total_tokens": 18 }
                    });
                    let sse_body =
                        format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse_body.len(),
                        sse_body
                    )
                } else {
                    let resp_body = json!({
                        "id": "chatcmpl-vision",
                        "object": "chat.completion",
                        "model": "vision-chat",
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": reply },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 12, "completion_tokens": 6, "total_tokens": 18 }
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
        name: "vision-model".to_string(),
        kind: ModelKind::Chat,
        provider: ModelProviderKind::OpenAiCompatible,
        base_url: Some(base_url),
        api_key: Some("dummy".to_string()),
        model_id: "vision-chat".to_string(),
        structured_output: StructuredOutputMode::Auto,
        temperature: Some(0.0),
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

#[test]
fn attachments_magic_bytes_spooling_normalization_and_pruning() {
    assert_eq!(
        detect_image_mime_and_ext(&tiny_png_bytes()),
        Some(("image/png", "png"))
    );
    assert_eq!(
        detect_image_mime_and_ext(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
        Some(("image/jpeg", "jpg"))
    );
    assert_eq!(
        detect_image_mime_and_ext(b"GIF89a\x01\x00"),
        Some(("image/gif", "gif"))
    );
    assert_eq!(
        detect_image_mime_and_ext(b"RIFF\x24\x00\x00\x00WEBPVP8 "),
        Some(("image/webp", "webp"))
    );

    // Reject spoofed extension / SVG / HTML / empty / >10 MiB payloads
    let err_svg = validate_image_bytes(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>")
        .unwrap_err();
    assert!(err_svg.contains("unsupported_image_format"), "{err_svg}");

    let mut oversized = tiny_png_bytes();
    oversized.resize(MAX_IMAGE_BYTES + 1, 0);
    let err_big = validate_image_bytes(&oversized).unwrap_err();
    assert!(err_big.contains("image_too_large"), "{err_big}");

    let home = tempdir().unwrap();
    let png = tiny_png_bytes();
    let spooled = spool_image_bytes(home.path(), &png).unwrap();
    assert_eq!(spooled.mime, "image/png");
    assert!(spooled.filename.ends_with(".png"));
    assert_eq!(spooled.size_bytes, png.len());

    let (resolved, mime) = resolve_attachment_file(home.path(), &spooled.filename).unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(std::fs::read(&resolved).unwrap(), png);
    assert!(resolve_attachment_file(home.path(), "../state.db").is_err());

    // Normalize nested data:image/* inside run input JSON (including multi-byte UTF-8 fields)
    let data_uri = format!("data:image/png;base64,{TINY_PNG_B64}");
    let mut input = json!({
        "screenshot": data_uri,
        "text": "hello",
        "cjk": "订单商品按键异响，请协助退款",
        "nested": [format!("data:image/png;base64,{TINY_PNG_B64}")]
    });
    normalize_input_data_images(home.path(), &mut input).unwrap();
    assert_eq!(input["cjk"], "订单商品按键异响，请协助退款");
    assert_eq!(
        input["screenshot"].as_str().unwrap(),
        spooled.path.to_string_lossy()
    );
    assert_eq!(input["text"], "hello");
    assert_eq!(
        input["nested"][0].as_str().unwrap(),
        spooled.path.to_string_lossy()
    );

    // Reject disguised SVG data URI
    let mut bad_input = json!({
        "screenshot": "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="
    });
    assert!(normalize_input_data_images(home.path(), &mut bad_input).is_err());

    // Retention pruning deletes stale attachment and keeps fresh one
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    let stale = spool_image_bytes(home.path(), &jpeg).unwrap();
    let stale_file = std::fs::OpenOptions::new()
        .write(true)
        .open(&stale.path)
        .unwrap();
    stale_file
        .set_modified(SystemTime::now() - Duration::from_secs(40 * 86_400))
        .unwrap();
    drop(stale_file);

    let (removed, freed) = prune_expired_attachments(
        home.path(),
        &RetentionPolicyConfig {
            run_retention_days: 30,
            ..Default::default()
        },
    );
    assert_eq!(removed, 1);
    assert_eq!(freed as usize, jpeg.len());
    assert!(!stale.path.exists());
    assert!(spooled.path.exists());
}

#[test]
fn workflow_parser_and_validator_handle_multimodal_images_and_citations() {
    let single_md = r#"---
name: receipt_single
images:
  - "{{input.receipt}}"
  - "docs:sample.png"
input_schema:
  type: object
  properties:
    receipt:
      type: string
      format: image
---
Inspect the receipt.
"#;
    let parsed_single = parse_workflow_markdown(single_md).unwrap();
    assert!(parsed_single.is_single_prompt);
    assert_eq!(parsed_single.steps.len(), 1);
    assert_eq!(
        parsed_single.steps[0].images,
        vec!["{{input.receipt}}".to_string(), "docs:sample.png".to_string()]
    );
    assert_eq!(
        parsed_single.frontmatter_images,
        vec!["{{input.receipt}}".to_string(), "docs:sample.png".to_string()]
    );

    let inferred = marklet_core::config::workflow::infer_input_fields(&parsed_single);
    assert_eq!(inferred.len(), 1);
    assert_eq!(inferred[0].format.as_deref(), Some("image"));

    // Top-level images + explicit steps emits FRONTMATTER_IMAGES_WITH_STEPS
    let bad_multi = r#"---
name: bad_multi
images:
  - "docs:sample.png"
steps:
  - id: ask
    type: llm
---
## ask
Hello
"#;
    let parsed_bad = parse_workflow_markdown(bad_multi).unwrap();
    let diags = validate_workflow_with_options(&parsed_bad, &WorkflowValidationOptions::default());
    assert!(
        diags
            .iter()
            .any(|d| d.code == "FRONTMATTER_IMAGES_WITH_STEPS" && d.severity == DiagnosticSeverity::Error),
        "{diags:?}"
    );

    // images on tool step disallowed
    let bad_tool_step = r#"---
name: bad_tool
steps:
  - id: end_step
    type: end
    images: ["docs:a.png"]
---
## end_step
Done
"#;
    let parsed_tool = parse_workflow_markdown(bad_tool_step).unwrap();
    let tool_diags =
        validate_workflow_with_options(&parsed_tool, &WorkflowValidationOptions::default());
    assert!(
        tool_diags
            .iter()
            .any(|d| d.code == "STEP_FIELD_NOT_ALLOWED" && d.message.contains("images")),
        "{tool_diags:?}"
    );

    // files connection image satisfies citations: required on LLM step without extra tools
    let cite_files_wf = r#"---
name: cite_files_img
steps:
  - id: analyze
    type: llm
    citations: required
    images:
      - "docs:receipt.png"
---
## analyze
Read receipt [S1].
"#;
    let parsed_cite = parse_workflow_markdown(cite_files_wf).unwrap();
    let conns = serde_yaml::from_str::<ConnectionsYamlFile>(
        "connections:\n  - name: docs\n    kind: files\n    root: ./files\n",
    )
    .unwrap()
    .connections;
    let cite_diags = validate_workflow_with_options(
        &parsed_cite,
        &WorkflowValidationOptions {
            connections: Some(&conns),
            ..Default::default()
        },
    );
    assert!(
        !cite_diags.iter().any(|d| d.code == "CITATIONS_WITHOUT_SOURCES"),
        "{cite_diags:?}"
    );
}

#[tokio::test]
async fn runner_delivers_multimodal_images_emits_files_source_and_enforces_webhook_boundary() {
    let ws_dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    std::fs::create_dir_all(ws_dir.path().join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("files")).unwrap();
    std::fs::create_dir_all(ws_dir.path().join("workflows")).unwrap();
    std::fs::write(ws_dir.path().join("files/receipt.png"), tiny_png_bytes()).unwrap();
    std::fs::write(ws_dir.path().join("local_photo.png"), tiny_png_bytes()).unwrap();
    std::fs::write(
        ws_dir.path().join("config/connections.yaml"),
        "connections:\n  - name: receipts\n    kind: files\n    root: ./files\n",
    )
    .unwrap();
    let _ = load_connections_yaml(ws_dir.path()).unwrap();

    let (base_url, reqs) = start_vision_mock_server().await;
    let mut models = BTreeMap::new();
    models.insert("vision-model".to_string(), chat_model(base_url));

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_mm".to_string(),
        name: "mm-test".to_string(),
        path: ws_dir.path().to_string_lossy().to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws_dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_dir.path().to_path_buf()));
    registry.attach_store(ws.id.clone(), store.clone()).await;
    registry.attach_marklet_home(home.path().to_path_buf()).await;
    let tools_file = load_tools_file(ws_dir.path()).unwrap();
    registry.reload(ws_dir.path(), &tools_file, &resolver, &redactor).await;

    // 1. Local trusted actor reads `<files_conn>:receipt.png` (emitting S1) + local workspace PNG
    let wf_local = parse_workflow_markdown(
        r#"---
name: receipt_local
model: vision-model
steps:
  - id: main
    type: llm
    citations: required
    images:
      - "receipts:receipt.png"
      - "local_photo.png"
    terminal: true
---
## main
Describe the images with citation.
"#,
    )
    .unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let run_local = execute_workflow_run(ExecuteRunParams {
        trace_id: format!("trc_{}", uuid::Uuid::new_v4().simple()),
        workspace: ws.clone(),
        workflow: wf_local,
        input: json!({}),
        session_id: "s_mm_1".to_string(),
        source: "studio".to_string(),
        actor: None,
        models: models.clone(),
        default_model: Some("vision-model".to_string()),
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: store.clone(),
        approval_broker: broker.clone(),
        events_tx: events_tx.clone(),
        approval_timeout_ms: 5_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        conversation_key: None,
    })
    .await
    .unwrap();
    assert_eq!(run_local.status, RunStatus::Completed, "{:?}", run_local.error);

    let captured = reqs.lock().unwrap();
    assert_eq!(captured.len(), 1);
    let user_msg = captured[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap();
    let content_parts = user_msg["content"].as_array().unwrap();
    // text + 2 image_url parts
    assert_eq!(content_parts.len(), 3, "{user_msg}");
    let image_parts: Vec<&Value> = content_parts
        .iter()
        .filter(|p| p["type"] == "image_url")
        .collect();
    assert_eq!(image_parts.len(), 2, "{content_parts:?}");
    drop(captured);

    let detail = store.get_run_detail(&run_local.trace_id).await.unwrap().unwrap();
    assert_eq!(detail.steps[0].citations.len(), 1);
    assert_eq!(detail.steps[0].citations[0].id, "S1");
    assert_eq!(
        detail.steps[0].citations[0].source.path.as_deref(),
        Some("receipt.png")
    );

    // 2. Webhook external trigger: spooled data:image/* succeeds, arbitrary local path is forbidden
    let spooled =
        spool_data_uri_image(home.path(), &format!("data:image/png;base64,{TINY_PNG_B64}"))
            .unwrap();
    let wf_input = parse_workflow_markdown(
        r#"---
name: webhook_img
model: vision-model
images:
  - "{{input.img}}"
---
Inspect uploaded image.
"#,
    )
    .unwrap();

    let run_spooled = execute_workflow_run_with_origin(
        ExecuteRunParams {
            trace_id: format!("trc_{}", uuid::Uuid::new_v4().simple()),
            workspace: ws.clone(),
            workflow: wf_input.clone(),
            input: json!({ "img": spooled.path.to_string_lossy() }),
            session_id: "s_mm_wh_ok".to_string(),
            source: "trigger".to_string(),
            actor: Some(Actor::default_for_origin("webhook", Some("/hooks/test"))),
            models: models.clone(),
            default_model: Some("vision-model".to_string()),
            registry: registry.clone(),
            resolver: resolver.clone(),
            redactor: redactor.clone(),
            store: store.clone(),
            approval_broker: broker.clone(),
            events_tx: events_tx.clone(),
            approval_timeout_ms: 5_000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            conversation_key: None,
        },
        Some(RunOrigin::new("webhook", Some("/hooks/test".into()))),
    )
    .await
    .unwrap();
    assert_eq!(
        run_spooled.status,
        RunStatus::Completed,
        "{:?}",
        run_spooled.error
    );

    let run_blocked = execute_workflow_run_with_origin(
        ExecuteRunParams {
            trace_id: format!("trc_{}", uuid::Uuid::new_v4().simple()),
            workspace: ws,
            workflow: wf_input,
            input: json!({ "img": ws_dir.path().join("local_photo.png").to_string_lossy() }),
            session_id: "s_mm_wh_deny".to_string(),
            source: "trigger".to_string(),
            actor: Some(Actor::default_for_origin("webhook", Some("/hooks/test"))),
            models,
            default_model: Some("vision-model".to_string()),
            registry,
            resolver,
            redactor,
            store,
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: 5_000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
            conversation_key: None,
        },
        Some(RunOrigin::new("webhook", Some("/hooks/test".into()))),
    )
    .await
    .unwrap();
    assert_eq!(run_blocked.status, RunStatus::Failed);
    assert!(
        run_blocked
            .error
            .as_deref()
            .is_some_and(|e| e.contains("image_path_forbidden")),
        "{:?}",
        run_blocked.error
    );
}
