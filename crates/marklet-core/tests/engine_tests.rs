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
