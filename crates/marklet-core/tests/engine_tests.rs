use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::broadcast;

use marklet_core::config::models::load_models_for_workspace;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::template::{render_string, RunContext, StepOutputValue};
use marklet_core::config::tools::load_tools_file;
use marklet_core::config::workflow::{
    infer_input_fields, parse_workflow_markdown, validate_workflow, DiagnosticSeverity,
};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{ApprovalStatus, RunEvent, RunStatus};
use marklet_core::engine::runner::{execute_workflow_run, ExecuteRunParams};
use marklet_core::registry::bash::execute_bash_tool;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::store::starter::seed_workspace_files;

#[test]
fn workflow_parse_and_static_fallthrough_guard() {
    let raw = r#"---
name: fallthrough_test
model: mock-smart
steps:
  - id: classify
    type: llm
  - id: route
    type: branch
    on: "{{steps.classify.output}}"
    cases:
      a: branch_a
      default: branch_b
  - id: branch_a
    type: llm
  - id: branch_b
    type: llm
    terminal: true
---
## classify
Classify input {{input.query}}

## branch_a
Handle A

## branch_b
Handle B
"#;
    let wf = parse_workflow_markdown(raw).expect("parses frontmatter");
    let models = HashSet::from(["mock-smart".to_string()]);
    let diags = validate_workflow(&wf, None, Some(&models));
    assert!(
        diags
            .iter()
            .any(|d| d.code == "BRANCH_FALLTHROUGH_RISK" && d.severity == DiagnosticSeverity::Error),
        "expected BRANCH_FALLTHROUGH_RISK, got: {diags:?}"
    );

    let inferred = infer_input_fields(&wf);
    assert_eq!(inferred.len(), 1);
    assert_eq!(inferred[0].name, "query");
}

#[test]
fn template_nested_lookup_and_secret_redaction() {
    let mut steps = BTreeMap::new();
    steps.insert(
        "analyze".to_string(),
        StepOutputValue {
            raw: r#"{"intent":"refund","meta":{"score":0.98}}"#.to_string(),
            parsed: Some(json!({"intent": "refund", "meta": {"score": 0.98}})),
        },
    );
    let ctx = RunContext {
        input: json!({"order_id": "ORD-123"}),
        steps,
        ..RunContext::default()
    };
    let rendered = render_string(
        "Order {{input.order_id}} -> {{steps.analyze.output.intent}} ({{steps.analyze.output.meta.score}})",
        &ctx,
    )
    .expect("renders");
    assert_eq!(rendered, "Order ORD-123 -> refund (0.98)");

    let redactor = SecretRedactor::new();
    redactor.register("sk-super-secret-token-999");
    let scrubbed = redactor.redact_str("Authorization: Bearer sk-super-secret-token-999");
    assert_eq!(scrubbed, "Authorization: Bearer [REDACTED]");
}

#[tokio::test]
async fn bash_tool_prevents_shell_injection_and_validates_schema() {
    let dir = TempDir::new().unwrap();
    let script = dir.path().join("echo_arg.sh");
    std::fs::write(&script, "#!/bin/sh\nprintf 'ARG=%s' \"$1\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let cfg = marklet_core::config::tools::ToolConfig {
        name: "safe_echo".to_string(),
        display_name: None,
        tool_type: marklet_core::config::tools::ToolType::Bash,
        description: "echo".to_string(),
        command: Some("./echo_arg.sh".to_string()),
        args: vec!["{{val}}".to_string()],
        cwd: None,
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        timeout_ms: 2000,
        max_output_chars: 100,
        require_approval: false,
        parameters: json!({
            "type": "object",
            "properties": { "val": { "type": "string" } },
            "required": ["val"]
        }),
    };

    let resolver = SecretResolver::new(dir.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();

    // Missing required field -> ValidationError
    let invalid = execute_bash_tool(&cfg, &json!({}), dir.path(), &resolver, &redactor).await;
    assert!(!invalid.is_ok());

    // Shell metacharacters are passed literally to argv without sh -c expansion
    let injection_attempt = "hello; echo INJECTED";
    let outcome = execute_bash_tool(
        &cfg,
        &json!({ "val": injection_attempt }),
        dir.path(),
        &resolver,
        &redactor,
    )
    .await;
    assert_eq!(
        outcome.into_tool_content(),
        "ARG=hello; echo INJECTED"
    );
}

#[tokio::test]
async fn end_to_end_workflow_with_mcp_approval_and_jsonl() {
    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let ws_dir = home.path().join("ws");
    seed_workspace_files(&ws_dir).unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "test_ws".to_string(),
        name: "Test WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let wf_raw = std::fs::read_to_string(ws_dir.join("workflows/after_sale_qa.md")).unwrap();
    let wf = parse_workflow_markdown(&wf_raw).unwrap();

    let reg_tools = registry.registered_names().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();
    let diags = validate_workflow(&wf, Some(&reg_tools), Some(&reg_models));
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected errors: {diags:?}"
    );

    let (events_tx, mut events_rx) = broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let broker_clone = broker.clone();
    let approver_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("Verified quality defect".to_string()),
                            decided_by: "test-reviewer".to_string(),
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_e2e_1".to_string(),
        session_id: "sess_e2e_1".to_string(),
        workspace: ws,
        workflow: wf,
        input: json!({
            "order_id": "ORD-2026001",
            "question": "键盘有按键异响，想申请全额退款"
        }),
        source: "test".to_string(),
        models,
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 10_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .expect("run completes");

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert!(
        run.final_output
            .as_deref()
            .unwrap_or("")
            .contains("售后退款已受理"),
        "unexpected output: {:?}",
        run.final_output
    );

    let detail = store.get_run_detail("trace_e2e_1").await.unwrap().unwrap();
    assert_eq!(detail.steps.len(), 4);
    assert_eq!(detail.approvals.len(), 1);
    assert_eq!(detail.approvals[0].status, ApprovalStatus::Approved);

    let logs_dir = ws_dir.join("logs");
    let jsonl_files: Vec<_> = std::fs::read_dir(&logs_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(jsonl_files.len(), 1);
    let log_content = std::fs::read_to_string(jsonl_files[0].path()).unwrap();
    assert_eq!(log_content.lines().count(), 4);
}

#[tokio::test]
async fn approval_rejected_in_llm_loop_returns_graceful_reply() {
    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let ws_dir = home.path().join("ws");
    seed_workspace_files(&ws_dir).unwrap();
    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "test_ws".to_string(),
        name: "Test WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let wf_raw = std::fs::read_to_string(ws_dir.join("workflows/after_sale_qa.md")).unwrap();
    let wf = parse_workflow_markdown(&wf_raw).unwrap();

    let (events_tx, mut events_rx) = broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let broker_clone = broker.clone();
    let approver_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("Exceeds auto-refund limit".to_string()),
                            decided_by: "test-reviewer".to_string(),
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_reject_llm".to_string(),
        session_id: "sess_reject_llm".to_string(),
        workspace: ws,
        workflow: wf,
        input: json!({
            "order_id": "ORD-2026001",
            "question": "我想申请退款"
        }),
        source: "test".to_string(),
        models,
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 10_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .expect("run finishes gracefully");

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert!(
        run.final_output
            .as_deref()
            .unwrap_or("")
            .contains("操作未获批准"),
        "expected graceful denial reply, got: {:?}",
        run.final_output
    );
    let detail = store.get_run_detail("trace_reject_llm").await.unwrap().unwrap();
    assert_eq!(detail.approvals[0].status, ApprovalStatus::Rejected);
}

#[tokio::test]
async fn approval_rejected_in_tool_step_terminates_run_as_rejected() {
    let home = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }
    let ws_dir = home.path().join("ws");
    seed_workspace_files(&ws_dir).unwrap();
    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "test_ws".to_string(),
        name: "Test WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let wf = parse_workflow_markdown(
        r#"---
name: direct_tool_approval
model: mock-smart
steps:
  - id: do_restart
    type: tool
    tool: crm.restart_service
    args:
      service: "{{input.service}}"
      reason: "manual test"
    terminal: true
---
"#,
    )
    .unwrap();

    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let broker_clone = broker.clone();
    let approver_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("Freeze window active".to_string()),
                            decided_by: "sre-lead".to_string(),
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_reject_tool".to_string(),
        session_id: "sess_reject_tool".to_string(),
        workspace: ws,
        workflow: wf,
        input: json!({ "service": "checkout-api" }),
        source: "test".to_string(),
        models,
        registry,
        resolver,
        redactor,
        store,
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 10_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Rejected);
}

#[test]
fn schedule_parser_and_cron_matcher() {
    use chrono::TimeZone;
    use marklet_core::config::schedule::{cron_matches, parse_schedule, ScheduleKind, WorkflowScheduleInput};

    let s1 = parse_schedule(&WorkflowScheduleInput::Shorthand("every 5m".to_string())).unwrap();
    assert_eq!(s1.kind, ScheduleKind::IntervalSecs(300));
    assert!(s1.enabled);

    let s2 = parse_schedule(&WorkflowScheduleInput::Shorthand("every 30s".to_string())).unwrap();
    assert_eq!(s2.kind, ScheduleKind::IntervalSecs(30));

    let s3 = parse_schedule(&WorkflowScheduleInput::Shorthand("*/5 9-18 * * 1-5".to_string())).unwrap();
    assert!(matches!(s3.kind, ScheduleKind::Cron(_)));

    let mon_morning = chrono::Local.with_ymd_and_hms(2026, 11, 30, 9, 15, 0).unwrap();
    assert!(cron_matches("*/5 9-18 * * 1-5", &mon_morning));
    assert!(!cron_matches("*/5 9-18 * * 0", &mon_morning));

    let wf_bad = parse_workflow_markdown(
        r#"---
name: bad_schedule_wf
model: mock-smart
schedule: "bad cron"
steps:
  - id: answer
    type: llm
    terminal: true
---
## answer
hi
"#,
    )
    .unwrap();
    let diags = validate_workflow(&wf_bad, None, None);
    assert!(diags.iter().any(|d| d.code == "INVALID_SCHEDULE"));
}

#[tokio::test]
async fn workflow_loop_with_append_context_and_optional_vars() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    seed_workspace_files(&ws_dir).unwrap();

    // Script returns round 1 -> route team, unsatisfied; round 2 -> route code, satisfied.
    let counter_file = home.path().join("counter.txt");
    let state_script = ws_dir.join("loop_probe.sh");
    std::fs::write(
        &state_script,
        format!(
            "#!/bin/sh\nCOUNT=$(cat \"{}\" 2>/dev/null || echo 0)\nCOUNT=$((COUNT + 1))\necho \"$COUNT\" > \"{}\"\nif [ \"$COUNT\" -eq 1 ]; then\n  printf '{{\"intent\":\"team\",\"satisfied\":\"false\",\"missing_info\":\"need code flow\"}}\n'\nelse\n  printf '{{\"intent\":\"code\",\"satisfied\":\"true\",\"missing_info\":\"\"}}\n'\nfi\n",
            counter_file.display(),
            counter_file.display()
        ),
    )
    .unwrap();
    let gather_script = ws_dir.join("gather_info.sh");
    std::fs::write(
        &gather_script,
        "#!/bin/sh\nprintf 'gathered=%s prev_missing=%s ctx_len=%s' \"$1\" \"$2\" \"${#3}\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&gather_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let tools_path = ws_dir.join("config/tools.yaml");
    std::fs::write(
        &tools_path,
        format!(
            r#"tools:
  - name: loop_probe
    type: bash
    description: probe
    command: "{}"
    args: ["{{{{ctx_preview}}}}", "{{{{prev_missing}}}}"]
    parameters:
      type: object
      properties:
        ctx_preview: {{ type: string }}
        prev_missing: {{ type: string }}
      required: ["ctx_preview", "prev_missing"]
  - name: gather_info
    type: bash
    description: gather
    command: "{}"
    args: ["{{{{tag}}}}", "{{{{prev_missing}}}}", "{{{{ctx_preview}}}}"]
    parameters:
      type: object
      properties:
        tag: {{ type: string }}
        prev_missing: {{ type: string }}
        ctx_preview: {{ type: string }}
      required: ["tag", "prev_missing", "ctx_preview"]
"#,
            state_script.display(),
            gather_script.display()
        ),
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "loop_ws".to_string(),
        name: "Loop WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let wf = parse_workflow_markdown(
        r#"---
name: explicit_loop_test
model: mock-smart
max_workflow_steps: 20
steps:
  - id: classify
    type: tool
    tool: loop_probe
    args:
      ctx_preview: "{{context}}"
      prev_missing: "{{steps.evaluate.output.missing_info?}}"

  - id: route_intent
    type: branch
    on: "{{steps.classify.output.intent}}"
    cases:
      team: fetch_team
      code: analyze_code
      default: fetch_team

  - id: fetch_team
    type: tool
    tool: gather_info
    args:
      tag: "team_data"
      prev_missing: "{{steps.evaluate.output.missing_info?}}"
      ctx_preview: "{{context}}"
    append_context: true
    next: evaluate

  - id: analyze_code
    type: tool
    tool: gather_info
    args:
      tag: "code_flow"
      prev_missing: "{{steps.evaluate.output.missing_info?}}"
      ctx_preview: "{{context}}"
    append_context: true
    next: evaluate

  - id: evaluate
    type: tool
    tool: gather_info
    args:
      tag: "{{steps.classify.output.satisfied}}"
      prev_missing: "{{steps.classify.output.missing_info}}"
      ctx_preview: "{{context}}"
    append_context: true

  - id: route_satisfied
    type: branch
    on: "{{steps.classify.output.satisfied}}"
    cases:
      "true": final_reply
      default: classify

  - id: final_reply
    type: llm
    terminal: true
---

## final_reply
visits={{loop.visits.classify}} steps={{loop.step_count}}
{{context}}
"#,
    )
    .unwrap();

    let diags = validate_workflow(&wf, None, None);
    assert!(
        diags.iter().all(|d| d.severity != marklet_core::config::workflow::DiagnosticSeverity::Error),
        "unexpected diags: {diags:?}"
    );

    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_loop_1".to_string(),
        session_id: "sess_loop_1".to_string(),
        workspace: ws,
        workflow: wf,
        input: json!({}),
        source: "test".to_string(),
        models,
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 10_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed);
    let detail = store.get_run_detail("trace_loop_1").await.unwrap().unwrap();
    let final_step = detail.steps.iter().find(|s| s.step_id == "final_reply").unwrap();
    assert!(final_step.input_summary.contains("visits=2"), "summary: {}", final_step.input_summary);
    assert!(final_step.input_summary.contains("[fetch_team #1]"), "summary: {}", final_step.input_summary);
    assert!(final_step.input_summary.contains("[analyze_code #1]"), "summary: {}", final_step.input_summary);
    assert!(final_step.input_summary.contains("[evaluate #1]"), "summary: {}", final_step.input_summary);
    assert!(final_step.input_summary.contains("[evaluate #2]"), "summary: {}", final_step.input_summary);
}

#[test]
fn multi_protocol_models_and_pricing_yaml_roundtrip() {
    use marklet_core::config::models::{
        parse_models_yaml, serialize_models_yaml, ModelProviderKind, PricingCurrency,
    };

    let raw = r#"models:
  claude-sonnet:
    provider: anthropic
    base_url: https://api.anthropic.com/v1
    api_key: "${ANTHROPIC_API_KEY}"
    model_id: claude-sonnet-4-5
    structured_output: auto
    pricing:
      input_per_1m: 3.0
      output_per_1m: 15.0
      cached_input_per_1m: 0.3
      currency: USD
  gemini-flash:
    provider: gemini
    api_key: "${GEMINI_API_KEY}"
    model_id: gemini-2.5-flash
    pricing:
      input_per_1m: 0.3
      output_per_1m: 2.5
      currency: USD
  deepseek-cny:
    provider: openai_compatible
    base_url: https://api.deepseek.com/v1
    api_key: "${DEEPSEEK_API_KEY}"
    model_id: deepseek-chat
    pricing:
      input_per_1m: 2.0
      output_per_1m: 8.0
      currency: CNY
"#;

    let parsed = parse_models_yaml(raw, "test_models.yaml").expect("valid multi-provider yaml");
    assert_eq!(parsed.models["claude-sonnet"].provider, ModelProviderKind::Anthropic);
    assert_eq!(parsed.models["gemini-flash"].provider, ModelProviderKind::Gemini);
    assert_eq!(
        parsed.models["deepseek-cny"].pricing.as_ref().unwrap().currency,
        PricingCurrency::Cny
    );

    let serialized = serialize_models_yaml(&parsed).expect("serialize models yaml");
    let reparsed = parse_models_yaml(&serialized, "roundtrip.yaml").expect("reparse");
    assert_eq!(reparsed.models.len(), 3);
    assert_eq!(
        reparsed.models["claude-sonnet"]
            .pricing
            .as_ref()
            .unwrap()
            .cached_input_per_1m,
        Some(0.3)
    );

    let bad_pricing = r#"models:
  bad-rate:
    provider: anthropic
    model_id: claude-sonnet-4-5
    pricing:
      input_per_1m: -1.0
      output_per_1m: 5.0
"#;
    assert!(parse_models_yaml(bad_pricing, "bad.yaml").is_err());
}

#[tokio::test]
async fn composable_fanout_checkpoint_state_and_nested_diagram_workflow() {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use marklet_core::config::models::load_models_for_workspace;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::workflow::{collect_workspace_workflow_names, validate_workflow_with_workflows};
    use serde_json::json;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("composable-ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();

    let example_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples")
        .join("composable-qa-workspace");

    // Copy real models.yaml, scripts, and all 6 composable workflows from examples/composable-qa-workspace
    std::fs::copy(
        example_root.join("config/models.yaml"),
        ws_dir.join("config/models.yaml"),
    )
    .unwrap();
    for script in [
        "extract_questions.sh",
        "search_code.sh",
        "query_jira_team.sh",
        "query_logs.sh",
        "reply_wecom.sh",
    ] {
        let dst = ws_dir.join("scripts").join(script);
        std::fs::copy(example_root.join("scripts").join(script), &dst).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    for wf_file in [
        "wecom_qa_watcher.md",
        "qa_intent_router.md",
        "req_analysis_loop.md",
        "diagram_generator.md",
        "jira_query_loop.md",
        "issue_triage_loop.md",
    ] {
        std::fs::copy(
            example_root.join("workflows").join(wf_file),
            ws_dir.join("workflows").join(wf_file),
        )
        .unwrap();
    }

    // Substitute only `capture_wecom_message` with a deterministic snapshot script backed by msgs.json
    let msgs_file = home.path().join("msgs.json");
    let capture_mock = ws_dir.join("scripts/capture_mock.sh");
    std::fs::write(
        &capture_mock,
        format!("#!/bin/sh\ncat \"{}\"\n", msgs_file.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&capture_mock, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let raw_tools = std::fs::read_to_string(example_root.join("config/tools.yaml")).unwrap();
    let replaced_tools = raw_tools.replace(
        "command: capture-wecom-message",
        "command: ./scripts/capture_mock.sh",
    );
    std::fs::write(ws_dir.join("config/tools.yaml"), replaced_tools).unwrap();

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let known_workflows = collect_workspace_workflow_names(&ws_dir.join("workflows"));
    assert_eq!(known_workflows.len(), 6);

    let watcher_raw = std::fs::read_to_string(ws_dir.join("workflows/wecom_qa_watcher.md")).unwrap();
    let watcher_wf = parse_workflow_markdown(&watcher_raw).unwrap();
    let tool_names: std::collections::HashSet<String> =
        tools_file.tools.iter().map(|t| t.name.clone()).collect();
    let model_names: std::collections::HashSet<String> = models.keys().cloned().collect();
    let diags = validate_workflow_with_workflows(
        &watcher_wf,
        Some(&tool_names),
        Some(&model_names),
        Some(&known_workflows),
    );
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected watcher diagnostics: {diags:?}"
    );

    let store = Arc::new(TursoStore::open(&home.path().join("marklet.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_composable_test".to_string(),
        name: "composable-test".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut events_rx = events_tx.subscribe();
    let broker_bg = broker.clone();
    let approver_task = tokio::spawn(async move {
        let mut approved_count = 0usize;
        while let Ok(ev) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval } = ev {
                let _ = broker_bg
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("test auto-approved".to_string()),
                            decided_by: "test-reviewer".to_string(),
                        },
                    )
                    .await;
                approved_count += 1;
            }
        }
        approved_count
    });

    // Run 1: 0 triggered messages -> Fan-out short-circuits with zero LLM/sub-workflow cost.
    std::fs::write(
        &msgs_file,
        r#"[{"id":"m0","sender":"alice","content":"大家早安，今天发布会几点？","timestamp":"09:50"}]"#,
    )
    .unwrap();

    let run1 = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_watch_1".to_string(),
        session_id: "sess_watch_1".to_string(),
        workspace: ws.clone(),
        workflow: watcher_wf.clone(),
        input: json!({
            "group": "客服-智能答疑群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        }),
        source: "test".to_string(),
        models: models.clone(),
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: store.clone(),
        approval_broker: broker.clone(),
        events_tx: events_tx.clone(),
        approval_timeout_ms: 5000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed);
    let runs_after_empty = store.list_runs(Some(&ws.id), None, None, 100).await.unwrap();
    assert_eq!(runs_after_empty.len(), 1);

    // Run 2: 2 triggered messages -> dynamic router + 4-level diagram sub-workflow + approval gate.
    std::fs::write(
        &msgs_file,
        serde_json::to_string(&json!([
            {"id":"m0","sender":"alice","content":"大家早安","timestamp":"09:50"},
            {"id":"m1","sender":"bob","content":"/ask 帮我分析订单退款业务流程并画流程图","timestamp":"10:01"},
            {"id":"m2","sender":"carol","content":"/ask 查一下订单服务 Jira 事项进度","timestamp":"10:02"}
        ]))
        .unwrap(),
    )
    .unwrap();

    let run2 = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_watch_2".to_string(),
        session_id: "sess_watch_2".to_string(),
        workspace: ws.clone(),
        workflow: watcher_wf.clone(),
        input: json!({
            "group": "客服-智能答疑群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        }),
        source: "test".to_string(),
        models: models.clone(),
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        store: store.clone(),
        approval_broker: broker.clone(),
        events_tx: events_tx.clone(),
        approval_timeout_ms: 10000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "run2 error: {:?}", run2.error);
    let detail2 = store.get_run_detail("trace_watch_2").await.unwrap().unwrap();
    let dispatch2 = detail2.steps.iter().find(|s| s.step_id == "dispatch_questions").unwrap();
    let dispatch2_json = dispatch2.output_json.as_ref().unwrap();
    assert_eq!(dispatch2_json["processed"], 2);
    assert_eq!(dispatch2_json["skipped"], 0);
    assert_eq!(dispatch2_json["failed"], 0);

    let runs_after_two = store.list_runs(Some(&ws.id), None, None, 100).await.unwrap();
    // 1 (run1) + 1 watcher (run2) + 2 router + 1 req_analysis + 1 diagram + 1 jira_query = 7 runs
    assert_eq!(runs_after_two.len(), 7, "runs: {runs_after_two:?}");
    let router_children: Vec<_> = runs_after_two
        .iter()
        .filter(|r| r.parent_trace_id.as_deref() == Some("trace_watch_2"))
        .collect();
    assert_eq!(router_children.len(), 2);

    let req_run = runs_after_two
        .iter()
        .find(|r| r.workflow_name == "req_analysis_loop")
        .unwrap();
    assert!(
        req_run.final_output.as_deref().unwrap_or("").contains("```mermaid"),
        "expected mermaid diagram in req_analysis output: {:?}",
        req_run.final_output
    );
    let diagram_run = runs_after_two
        .iter()
        .find(|r| r.workflow_name == "diagram_generator")
        .unwrap();
    assert_eq!(
        diagram_run.parent_trace_id.as_deref(),
        Some(req_run.trace_id.as_str())
    );
    let req_detail = store.get_run_detail(&req_run.trace_id).await.unwrap().unwrap();
    assert_eq!(
        req_detail
            .steps
            .iter()
            .filter(|s| s.step_id == "search_codebase")
            .count(),
        2
    );

    // Run 3: re-poll exact same snapshot -> Checkpoint skips both items cleanly!
    let run3 = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_watch_3".to_string(),
        session_id: "sess_watch_3".to_string(),
        workspace: ws.clone(),
        workflow: watcher_wf,
        input: json!({
            "group": "客服-智能答疑群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        }),
        source: "test".to_string(),
        models: BTreeMap::from_iter(models.into_iter()),
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 5000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();
    assert_eq!(run3.status, RunStatus::Completed);
    let detail3 = store.get_run_detail("trace_watch_3").await.unwrap().unwrap();
    let dispatch3 = detail3.steps.iter().find(|s| s.step_id == "dispatch_questions").unwrap();
    let dispatch3_json = dispatch3.output_json.as_ref().unwrap();
    assert_eq!(dispatch3_json["processed"], 0);
    assert_eq!(dispatch3_json["skipped"], 2);
    assert_eq!(dispatch3_json["failed"], 0);

    let runs_after_dedup = store.list_runs(Some(&ws.id), None, None, 100).await.unwrap();
    assert_eq!(runs_after_dedup.len(), 8);

    drop(run3);
    approver_task.abort();
}

#[tokio::test]
async fn loop_budget_on_limit_degrades_gracefully_with_partial_answer() {
    use std::sync::Arc;
    use marklet_core::config::models::builtin_mock_model;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use serde_json::json;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("budget-ws");
    seed_workspace_files(&ws_dir).unwrap();

    let wf = parse_workflow_markdown(
        r#"---
name: loop_budget_test
model: mock-smart
max_workflow_steps: 12
steps:
  - id: evaluate
    type: llm
    max_visits: 2
    on_limit: partial_reply
    output_schema:
      type: object
      properties:
        satisfied:
          type: boolean
        next_query:
          type: string
      required: ["satisfied", "next_query"]
      additionalProperties: false
  - id: route
    type: branch
    on: "{{steps.evaluate.output.satisfied}}"
    cases:
      "true": partial_reply
      default: evaluate
  - id: partial_reply
    type: llm
    terminal: true
---

## evaluate
请评估证据 FORCE_UNSATISFIED 问题：{{input.question}}

## partial_reply
请总结阶段性结论 [loop_budget={{state.loop_budget_exhausted?}}] 问题：{{input.question}}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("budget.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_budget".to_string(),
        name: "budget".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    let (events_tx, _) = tokio::sync::broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut models = std::collections::BTreeMap::new();
    models.insert("mock-smart".to_string(), builtin_mock_model());

    let run = execute_workflow_run(ExecuteRunParams {
        trace_id: "trace_budget_1".to_string(),
        session_id: "sess_budget_1".to_string(),
        workspace: ws,
        workflow: wf,
        input: json!({ "question": "为什么一直查不完？" }),
        source: "test".to_string(),
        models,
        registry,
        resolver,
        redactor,
        store: store.clone(),
        approval_broker: broker,
        events_tx,
        approval_timeout_ms: 5000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
    assert!(
        run.final_output.as_deref().unwrap_or("").contains("Loop Budget"),
        "final output: {:?}",
        run.final_output
    );
    let detail = store.get_run_detail("trace_budget_1").await.unwrap().unwrap();
    let eval_visits: Vec<_> = detail
        .steps
        .iter()
        .filter(|s| s.step_id == "evaluate")
        .collect();
    assert_eq!(eval_visits.len(), 3);
    let budget_dec = eval_visits[2].branch_decision.as_ref().unwrap();
    assert_eq!(budget_dec.matched_case, "on_limit");
    assert_eq!(budget_dec.target_step_id, "partial_reply");
}
