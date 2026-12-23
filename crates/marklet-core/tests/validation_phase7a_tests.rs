use std::collections::{BTreeMap, BTreeSet, HashSet};

use marklet_core::config::connections::{
    parse_connections_yaml, validate_connections_diagnostics_with_models,
};
use marklet_core::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig, ModelKind,
    ModelProviderKind, StructuredOutputMode,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, DiagnosticSeverity,
    WorkflowValidationOptions,
};
use marklet_core::llm::build_provider;
use tempfile::tempdir;

#[test]
fn static_validation_models_knowledge_and_citations() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::write(
        dir.path().join("config/models.yaml"),
        r#"
default: embedder
models:
  chat_m:
    provider: mock
    model_id: mock-smart
  embedder:
    kind: embedding
    provider: mock
    model_id: mock-embed
"#,
    )
    .unwrap();

    let models = load_models_for_workspace(dir.path(), Some(dir.path())).unwrap();
    let default_m = load_default_model_for_workspace(dir.path(), Some(dir.path())).unwrap();
    assert_eq!(models["chat_m"].kind, ModelKind::Chat);
    assert_eq!(models["embedder"].kind, ModelKind::Embedding);

    let wf = parse_workflow_markdown(
        r#"---
name: check_kinds
model: embedder
steps:
  - id: fetch
    type: tool
    tool: builtin.now
    citations: required
  - id: ask
    type: llm
    model: embedder
    citations: required
    terminal: true
---
## ask
Answer without sources
"#,
    )
    .unwrap();

    let reg_models: HashSet<String> = models.keys().cloned().collect();
    let reg_tools = HashSet::from(["builtin.now".to_string()]);
    let diags = validate_workflow_with_options(
        &wf,
        &WorkflowValidationOptions {
            registered_tools: Some(&reg_tools),
            registered_models: Some(&reg_models),
            model_configs: Some(&models),
            default_model: default_m.as_deref(),
            workspace_dir: Some(dir.path()),
            ..Default::default()
        },
    );
    let codes: Vec<(&str, DiagnosticSeverity)> = diags
        .iter()
        .map(|d| (d.code.as_str(), d.severity))
        .collect();
    assert!(codes.contains(&("INVALID_DEFAULT_MODEL_KIND", DiagnosticSeverity::Error)), "{diags:?}");
    assert!(codes.contains(&("INVALID_STEP_MODEL_KIND", DiagnosticSeverity::Error)), "{diags:?}");
    assert!(codes.contains(&("STEP_FIELD_NOT_ALLOWED", DiagnosticSeverity::Error)), "{diags:?}");
    assert!(codes.contains(&("CITATIONS_WITHOUT_SOURCES", DiagnosticSeverity::Warning)), "{diags:?}");

    // `builtin.web_fetch` counts as a source-producing tool so CITATIONS_WITHOUT_SOURCES is suppressed.
    let wf_web = parse_workflow_markdown(
        r#"---
name: check_web_fetch_sources
model: chat_m
steps:
  - id: ask
    type: llm
    tools: [builtin.web_fetch]
    citations: required
    terminal: true
---
## ask
Summarize page
"#,
    )
    .unwrap();
    let reg_tools_web = HashSet::from(["builtin.web_fetch".to_string()]);
    let web_diags = validate_workflow_with_options(
        &wf_web,
        &WorkflowValidationOptions {
            registered_tools: Some(&reg_tools_web),
            registered_models: Some(&reg_models),
            model_configs: Some(&models),
            default_model: Some("chat_m"),
            workspace_dir: Some(dir.path()),
            ..Default::default()
        },
    );
    assert!(
        !web_diags.iter().any(|d| d.code == "CITATIONS_WITHOUT_SOURCES"),
        "builtin.web_fetch should satisfy citations: required sources check: {web_diags:?}"
    );

    let bad_conns = parse_connections_yaml(
        r#"
connections:
  - name: bad_kb
    kind: knowledge
    embedding_model: chat_m
    sources: []
    chunk:
      max_chars: 100
      overlap_chars: 150
  - name: escape_kb
    kind: knowledge
    embedding_model: missing_embed
    sources:
      - path: "../outside"
        include: ["[unclosed"]
"#,
    )
    .unwrap();
    let conn_diags = validate_connections_diagnostics_with_models(
        &bad_conns,
        dir.path(),
        &BTreeSet::new(),
        Some(&models),
    );
    assert!(conn_diags.iter().any(|d| d.code == "UNKNOWN_EMBEDDING_MODEL"), "{conn_diags:?}");
    assert!(conn_diags.iter().any(|d| d.code == "INVALID_KNOWLEDGE_SOURCE"), "{conn_diags:?}");
}

#[tokio::test]
async fn mock_provider_embedding_is_deterministic() {
    let dir = tempdir().unwrap();
    let cfg = ModelConfig {
        name: "mock-embed".to_string(),
        kind: ModelKind::Embedding,
        provider: ModelProviderKind::Mock,
        base_url: None,
        api_key: None,
        model_id: "mock-embed".to_string(),
        structured_output: StructuredOutputMode::Auto,
        temperature: None,
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    };
    let resolver = SecretResolver::new(dir.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();
    let provider = build_provider(&cfg, &resolver, &redactor).unwrap();
    let vecs = provider
        .embed(&[
            "退款流程说明".to_string(),
            "退款流程说明".to_string(),
            "unrelated topic".to_string(),
        ])
        .await
        .unwrap();
    assert_eq!(vecs.len(), 3);
    assert_eq!(vecs[0], vecs[1]);
    assert_ne!(vecs[0], vecs[2]);
}
