use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::broadcast;

use marklet_core::config::models::{builtin_mock_model, load_models_for_workspace};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::snapshot::WorkspaceSnapshot;
use marklet_core::config::template::{render_string, RunContext, StepOutputValue};
use marklet_core::config::tools::load_tools_file;
use marklet_core::config::workflow::{
    infer_input_fields, parse_workflow_markdown, DiagnosticSeverity,
};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{ApprovalStatus, RunEvent, RunStatus};
use marklet_core::llm::LiveLlmAdapter;
use marklet_core::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunLaunchBuilder, RunSupervisor, SupervisorConfig,
    WorkflowTarget,
};
use marklet_core::registry::bash::execute_bash_tool;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::store::starter::seed_workspace_files;

fn snapshot_for_test(
    workspace: WorkspaceRecord,
    models: BTreeMap<String, marklet_core::config::models::ModelConfig>,
    default_model: Option<String>,
    registry: Arc<ToolRegistry>,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
) -> HostWorkspaceSnapshot {
    let ws_path = std::path::Path::new(&workspace.path);
    HostWorkspaceSnapshot {
        workspace_config: marklet_core::config::workspace::load_workspace_config(ws_path)
            .unwrap_or_default(),
        actors_file: marklet_core::config::actors::load_actors_yaml(ws_path).unwrap_or_default(),
        workspace,
        models,
        default_model,
        registry,
        resolver,
        redactor,
    }
}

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
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(models)
        .check_workflow(&wf);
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
        requires_bins: Vec::new(),
        cwd: None,
        runtime: None,
        script: None,
        code: None,
        env: BTreeMap::new(),
        allowed_hosts: Vec::new(),
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 2000,
        max_output_chars: 100,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: Some(json!({
            "type": "object",
            "properties": { "val": { "type": "string" } },
            "required": ["val"]
        })),
        output_schema: None,
        source_file: None,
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let wf_raw = std::fs::read_to_string(ws_dir.join("workflows/after_sale_qa.md")).unwrap();
    let wf = parse_workflow_markdown(&wf_raw).unwrap();

    let reg_tools = registry.registered_names().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();
    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .check_workflow(&wf);
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected errors: {diags:?}"
    );

    let (events_tx, mut events_rx) = broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let broker_clone = broker.clone();
    let approver_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("Verified quality defect".to_string()),
                            decided_by: "test-reviewer".to_string(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = {
        let __trace_id: String = "trace_e2e_1".to_string();
        let __session_id: String = "sess_e2e_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({
            "order_id": "ORD-2026001",
            "question": "键盘有按键异响，想申请全额退款"
        });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .expect("run completes");

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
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
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("Exceeds auto-refund limit".to_string()),
                            decided_by: "test-reviewer".to_string(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = {
        let __trace_id: String = "trace_reject_llm".to_string();
        let __session_id: String = "sess_reject_llm".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({
            "order_id": "ORD-2026001",
            "question": "我想申请退款"
        });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .expect("run finishes gracefully");

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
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
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("Freeze window active".to_string()),
                            decided_by: "sre-lead".to_string(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = {
        let __trace_id: String = "trace_reject_tool".to_string();
        let __session_id: String = "sess_reject_tool".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({ "service": "checkout-api" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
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
    let diags = WorkspaceSnapshot::in_memory().check_workflow(&wf_bad);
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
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

    let diags = WorkspaceSnapshot::in_memory().check_workflow(&wf);
    assert!(
        diags.iter().all(|d| d.severity != marklet_core::config::workflow::DiagnosticSeverity::Error),
        "unexpected diags: {diags:?}"
    );

    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let run = {
        let __trace_id: String = "trace_loop_1".to_string();
        let __session_id: String = "sess_loop_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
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

#[test]
fn openai_responses_models_yaml_roundtrip_and_build_provider() {
    use marklet_core::config::models::{
        parse_models_yaml, serialize_models_yaml, ModelConfig, ModelProviderKind,
        StructuredOutputMode,
    };
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::llm::build_provider;
    use tempfile::tempdir;

    let raw = r#"models:
  gateway-llm:
    provider: openai_responses
    base_url: http://127.0.0.1:3425/v1
    api_key: gateway-llm
    model_id: auto/auto
    structured_output: auto
    headers:
      x-gateway-actor-token: gateway-llm
  responses-alias:
    provider: responses
    model_id: gpt-4.1-mini
"#;

    let parsed = parse_models_yaml(raw, "responses_models.yaml").expect("valid responses yaml");
    assert_eq!(parsed.models["gateway-llm"].provider, ModelProviderKind::OpenAiResponses);
    assert_eq!(
        parsed.models["gateway-llm"]
            .headers
            .get("x-gateway-actor-token")
            .map(String::as_str),
        Some("gateway-llm")
    );
    assert_eq!(
        parsed.models["responses-alias"].provider,
        ModelProviderKind::OpenAiResponses
    );

    let serialized = serialize_models_yaml(&parsed).expect("serialize models yaml");
    let reparsed = parse_models_yaml(&serialized, "roundtrip.yaml").expect("reparse");
    assert_eq!(reparsed.models["gateway-llm"].provider, ModelProviderKind::OpenAiResponses);
    assert_eq!(
        reparsed.models["gateway-llm"]
            .headers
            .get("x-gateway-actor-token")
            .map(String::as_str),
        Some("gateway-llm")
    );

    let bad_url = r#"models:
  bad-responses:
    provider: openai_responses
    base_url: ftp://invalid.local/v1
    model_id: gpt-4.1-mini
"#;
    assert!(parse_models_yaml(bad_url, "bad_url.yaml").is_err());

    let dir = tempdir().unwrap();
    let resolver = SecretResolver::new(dir.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();
    let entry = &reparsed.models["gateway-llm"];
    let cfg = ModelConfig {
        name: "gateway-llm".to_string(),
        kind: Default::default(),
        provider: entry.provider,
        base_url: entry.base_url.clone(),
        api_key: entry.api_key.clone(),
        model_id: entry.model_id.clone(),
        structured_output: StructuredOutputMode::Auto,
        temperature: entry.temperature,
        context_window: entry.context_window,
        headers: entry.headers.clone(),
        pricing: entry.pricing.clone(),
    };
    build_provider(&cfg, &resolver, &redactor).expect("build OpenAiResponses provider");
}

#[tokio::test]
async fn composable_fanout_checkpoint_state_and_nested_diagram_workflow() {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use marklet_core::config::models::load_models_for_workspace;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::workflow::collect_workspace_workflow_names;
    use serde_json::json;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("composable-ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();

    // Self-contained fixtures (so cargo test runs hermetically even when examples/ is gitignored)
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        "models:\n  mock-smart:\n    provider: mock\n    model_id: mock-smart\n    temperature: 0.2\n",
    )
    .unwrap();

    let msgs_file = home.path().join("msgs.json");
    let capture_mock = ws_dir.join("scripts/capture_mock.sh");
    std::fs::write(&capture_mock, format!("#!/bin/sh\ncat \"{}\"\n", msgs_file.display())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&capture_mock, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // TypeScript Sandbox script (QuickJS zero-IO filtering + ctx.hash)
    std::fs::write(
        ws_dir.join("scripts/extract_questions.ts"),
        r#"interface RawMsg { id?: string; sender?: string; content?: string; timestamp?: string }
interface ExtractInput { messages_json: unknown; trigger?: string }
interface Ctx { hash(algo: "sha1" | "sha256", s: string): string }
export default async function (input: ExtractInput, ctx: Ctx) {
  const raw = typeof input.messages_json === "string"
    ? JSON.parse(input.messages_json) as RawMsg[]
    : (input.messages_json as RawMsg[]);
  const trigger = (input.trigger ?? "/ask").toLowerCase();
  const questions = (Array.isArray(raw) ? raw : [])
    .map((m, i) => {
      const text = String(m?.content ?? "").trim();
      if (!text.toLowerCase().startsWith(trigger)) return null;
      const question = text.slice(trigger.length).trim();
      const sender = String(m?.sender ?? "unknown");
      const ts = String(m?.timestamp ?? i);
      const dedup_key = m?.id ? `wecom:${m.id}` : `wecom:${ctx.hash("sha1", `${sender}|${ts}|${question}`).slice(0, 12)}`;
      return { dedup_key, sender, timestamp: ts, question };
    })
    .filter((x) => x !== null);
  return { questions, matched_count: questions.length };
}
"#,
    )
    .unwrap();

    // TypeScript Host scripts (node:child_process + node:fs)
    std::fs::write(
        ws_dir.join("scripts/search_code.ts"),
        r#"import fs from "node:fs";
export default async function (input: { query?: string; question?: string; repo_path?: string }) {
  const q = (input.query ?? "").trim() || (input.question ?? "").trim();
  const exists = input.repo_path ? fs.existsSync(input.repo_path) : false;
  return { query: q, repo_exists: exists, matches: [`src/engine/runner.rs: matched ${q}`] };
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("scripts/query_jira_team.ts"),
        r#"export default async function (input: { query?: string; question?: string }) {
  return {
    query: (input.query ?? "").trim() || (input.question ?? "").trim(),
    issues: [{ key: "ORD-1042", status: "In Progress", title: "订单退款状态机" }],
  };
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("scripts/reply_wecom.ts"),
        r#"export default async function (input: { group: string; message: string }, ctx: { env: Record<string, string> }) {
  return { sent: false, dry_run: true, group: input.group, mode: ctx.env.MARKLET_WECOM_DRY_RUN ?? "1", preview: input.message.slice(0, 120) };
}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: capture_wecom_message
    type: bash
    description: mock snapshot
    command: ./scripts/capture_mock.sh
    args: ["{{group}}"]
    parameters:
      type: object
      properties:
        group: { type: string }
      required: ["group"]
  - name: extract_triggered_questions
    type: ts
    runtime: sandbox
    description: filter triggered questions
    script: ./scripts/extract_questions.ts
    parameters:
      type: object
      properties:
        messages_json: {}
        trigger: { type: string }
      required: ["messages_json", "trigger"]
  - name: search_codebase
    type: ts
    runtime: host
    description: search code
    script: ./scripts/search_code.ts
    parameters:
      type: object
      properties:
        query: { type: string }
        question: { type: string }
        repo_path: { type: string }
      required: ["query", "question", "repo_path"]
  - name: query_jira_team
    type: ts
    runtime: host
    description: query jira
    script: ./scripts/query_jira_team.ts
    parameters:
      type: object
      properties:
        query: { type: string }
        question: { type: string }
      required: ["query", "question"]
  - name: reply_wecom_group
    type: ts
    runtime: host
    description: reply group
    script: ./scripts/reply_wecom.ts
    env:
      MARKLET_WECOM_DRY_RUN: "1"
    require_approval: true
    parameters:
      type: object
      properties:
        group: { type: string }
        message: { type: string }
      required: ["group", "message"]
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/wecom_qa_watcher.md"),
        r#"---
name: wecom_qa_watcher
model: mock-smart
max_workflow_steps: 12
steps:
  - id: capture_messages
    type: tool
    tool: capture_wecom_message
    args:
      group: "{{input.group}}"
  - id: filter_questions
    type: tool
    tool: extract_triggered_questions
    args:
      messages_json: "{{steps.capture_messages.output}}"
      trigger: "/ask"
  - id: dispatch_questions
    type: workflow
    foreach: "{{steps.filter_questions.output.questions}}"
    item_var: item
    checkpoint_key: "{{item.dedup_key}}"
    workflow: qa_intent_router
    args:
      group: "{{input.group}}"
      sender: "{{item.sender}}"
      question: "{{item.question}}"
      repo_path: "{{input.repo_path?}}"
    terminal: true
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/qa_intent_router.md"),
        r#"---
name: qa_intent_router
model: mock-smart
steps:
  - id: classify_intent
    type: llm
    output_schema:
      type: object
      properties:
        intent: { type: string, enum: ["req_analysis", "jira_query"] }
        need_diagram: { type: boolean }
        confidence: { type: number }
        reason: { type: string }
      required: ["intent", "need_diagram", "confidence", "reason"]
      additionalProperties: false
  - id: run_scenario
    type: workflow
    on: "{{steps.classify_intent.output.intent}}"
    cases:
      req_analysis: req_analysis_loop
      jira_query: jira_query_loop
      default: req_analysis_loop
    args:
      question: "{{input.question}}"
      need_diagram: "{{steps.classify_intent.output.need_diagram}}"
      repo_path: "{{input.repo_path?}}"
  - id: deliver_reply
    type: tool
    tool: reply_wecom_group
    args:
      group: "{{input.group}}"
      message: "{{steps.run_scenario.output}}"
    terminal: true
---

## classify_intent
提问人：{{input.sender?}}
问题内容：{{input.question}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/req_analysis_loop.md"),
        r#"---
name: req_analysis_loop
model: mock-smart
max_workflow_steps: 20
steps:
  - id: search_codebase
    type: tool
    tool: search_codebase
    append_context: true
    args:
      query: "{{state.next_query?}}"
      question: "{{input.question}}"
      repo_path: "{{input.repo_path?}}"
  - id: evaluate
    type: llm
    max_visits: 3
    on_limit: synthesize_spec
    output_schema:
      type: object
      properties:
        satisfied: { type: boolean }
        need_diagram: { type: boolean }
        next_query: { type: string }
        missing_info: { type: string }
        summary: { type: string }
      required: ["satisfied", "need_diagram", "next_query", "missing_info", "summary"]
      additionalProperties: false
    set_state:
      next_query: "{{steps.evaluate.output.next_query?}}"
      need_diagram: "{{steps.evaluate.output.need_diagram?}}"
  - id: route_satisfied
    type: branch
    on: "{{steps.evaluate.output.satisfied}}"
    cases:
      "true": check_diagram
      default: search_codebase
  - id: check_diagram
    type: branch
    on: "{{state.need_diagram?}}"
    cases:
      "true": generate_diagram
      default: synthesize_spec
  - id: generate_diagram
    type: workflow
    workflow: diagram_generator
    append_context: true
    args:
      topic: "{{input.question}}"
      context: "{{context}}"
    next: synthesize_spec
  - id: synthesize_spec
    type: llm
    terminal: true
---

## evaluate
用户问题：{{input.question}}
证据：{{context}}

## synthesize_spec
[loop_budget={{state.loop_budget_exhausted?}}]
用户问题：{{input.question}}
{{context}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/diagram_generator.md"),
        r#"---
name: diagram_generator
model: mock-smart
steps:
  - id: diagram_generator
    type: llm
    terminal: true
---

## diagram_generator
输出标准 Mermaid 流程图
主题：{{input.topic}}
{{input.context?}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/jira_query_loop.md"),
        r#"---
name: jira_query_loop
model: mock-smart
max_workflow_steps: 12
steps:
  - id: query_jira
    type: tool
    tool: query_jira_team
    append_context: true
    args:
      query: "{{state.next_query?}}"
      question: "{{input.question}}"
  - id: evaluate
    type: llm
    max_visits: 2
    on_limit: summarize_jira
    output_schema:
      type: object
      properties:
        satisfied: { type: boolean }
        next_query: { type: string }
        missing_info: { type: string }
        summary: { type: string }
      required: ["satisfied", "next_query", "missing_info", "summary"]
      additionalProperties: false
    set_state:
      next_query: "{{steps.evaluate.output.next_query?}}"
  - id: route_satisfied
    type: branch
    on: "{{steps.evaluate.output.satisfied}}"
    cases:
      "true": summarize_jira
      default: query_jira
  - id: summarize_jira
    type: llm
    terminal: true
---

## evaluate
用户问题：{{input.question}}
{{context}}

## summarize_jira
[loop_budget={{state.loop_budget_exhausted?}}] query_jira {{input.question}}
{{context}}
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let known_workflows = collect_workspace_workflow_names(&ws_dir.join("workflows"));
    assert_eq!(known_workflows.len(), 5);

    let watcher_raw = std::fs::read_to_string(ws_dir.join("workflows/wecom_qa_watcher.md")).unwrap();
    let watcher_wf = parse_workflow_markdown(&watcher_raw).unwrap();
    let tool_names: std::collections::HashSet<String> =
        tools_file.tools.iter().map(|t| t.name.clone()).collect();
    let model_names: std::collections::HashSet<String> = models.keys().cloned().collect();
    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(tool_names)
        .with_models(model_names)
        .with_workflow_names(known_workflows)
        .check_workflow(&watcher_wf);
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    let (events_tx, _) = tokio::sync::broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut events_rx = events_tx.subscribe();
    let broker_bg = broker.clone();
    let approver_task = tokio::spawn(async move {
        let mut approved_count = 0usize;
        while let Ok(ev) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                let _ = broker_bg
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("test auto-approved".to_string()),
                            decided_by: "test-reviewer".to_string(),
                            edited_args: None,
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

    let run1 = {
        let __trace_id: String = "trace_watch_1".to_string();
        let __session_id: String = "sess_watch_1".to_string();
        let __workspace = ws.clone();
        let __workflow = watcher_wf.clone();
        let __input = json!({
            "group": "研发技术支持群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        });
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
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

    let run2 = {
        let __trace_id: String = "trace_watch_2".to_string();
        let __session_id: String = "sess_watch_2".to_string();
        let __workspace = ws.clone();
        let __workflow = watcher_wf.clone();
        let __input = json!({
            "group": "研发技术支持群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        });
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 10000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "run2 error: {:?}", run2.error);
    let detail2 = store.get_run_detail("trace_watch_2").await.unwrap().unwrap();
    let dispatch2 = detail2.steps.iter().find(|s| s.step_id == "dispatch_questions").unwrap();
    let dispatch2_json = dispatch2.output_json.as_ref().unwrap();
    assert_eq!(dispatch2_json["processed"], 2);
    assert_eq!(dispatch2_json["skipped"], 0);
    assert_eq!(dispatch2_json["failed"], 0);

    let top_runs_after_two = store.list_runs(Some(&ws.id), None, None, 100).await.unwrap();
    // Default list_runs filters top-level runs only: run1 + run2 = 2
    assert_eq!(top_runs_after_two.len(), 2, "top runs: {top_runs_after_two:?}");
    // Full tree via top_level=false: 1 (run1) + 1 watcher (run2) + 2 router + 1 req_analysis + 1 diagram + 1 jira_query = 7 runs
    let runs_after_two = store
        .list_runs_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some(&ws.id),
            top_level: false,
            limit: 100,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs_after_two.len(), 7, "runs: {runs_after_two:?}");
    assert_eq!(detail2.child_runs.len(), 5, "child_runs: {:?}", detail2.child_runs);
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
    let run3 = {
        let __trace_id: String = "trace_watch_3".to_string();
        let __session_id: String = "sess_watch_3".to_string();
        let __workspace = ws.clone();
        let __workflow = watcher_wf;
        let __input = json!({
            "group": "研发技术支持群",
            "repo_path": PathBuf::from(env!("CARGO_MANIFEST_DIR")).display().to_string()
        });
        let __source: String = "test".to_string();
        let __models = BTreeMap::from_iter(models.into_iter());
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run3.status, RunStatus::Completed);
    let detail3 = store.get_run_detail("trace_watch_3").await.unwrap().unwrap();
    let dispatch3 = detail3.steps.iter().find(|s| s.step_id == "dispatch_questions").unwrap();
    let dispatch3_json = dispatch3.output_json.as_ref().unwrap();
    assert_eq!(dispatch3_json["processed"], 0);
    assert_eq!(dispatch3_json["skipped"], 2);
    assert_eq!(dispatch3_json["failed"], 0);

    let top_after_dedup = store.list_runs(Some(&ws.id), None, None, 100).await.unwrap();
    assert_eq!(top_after_dedup.len(), 3);
    let runs_after_dedup = store
        .list_runs_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some(&ws.id),
            top_level: false,
            limit: 100,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runs_after_dedup.len(), 8);

    drop(run3);
    approver_task.abort();
}

#[tokio::test]
async fn loop_budget_on_limit_degrades_gracefully_with_partial_answer() {
    use std::sync::Arc;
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
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    let (events_tx, _) = tokio::sync::broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut models = std::collections::BTreeMap::new();
    models.insert("mock-smart".to_string(), builtin_mock_model());

    let run = {
        let __trace_id: String = "trace_budget_1".to_string();
        let __session_id: String = "sess_budget_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({ "question": "为什么一直查不完？" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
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

#[tokio::test]
async fn ts_sandbox_strips_types_hashes_and_enforces_timeout() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::{parse_tools_yaml, ToolConfig, ToolType, TsRuntime};
    use marklet_core::registry::ts::execute_ts_tool;
    use serde_json::json;
    use std::collections::BTreeMap;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ts-sandbox-ws");
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();

    // 1. Validate sandbox env support, empty env key rejection, and allowed_hosts syntax in tools.yaml parser
    let sandbox_env_ok = parse_tools_yaml(
        r#"sandbox_network:
  allowed_hosts:
    - api.github.com
    - "*.weixin.qq.com"
tools:
  - name: sandbox_env_allowed
    type: ts
    runtime: sandbox
    description: ok
    code: "export default async function (_i, ctx) { return Boolean(ctx.env); }"
    env:
      SECRET: "${MY_SECRET}"
    allowed_hosts:
      - api.github.com
"#,
        "ok.yaml",
    );
    assert!(sandbox_env_ok.is_ok());

    let empty_env_key = parse_tools_yaml(
        r#"tools:
  - name: bad_empty_env_key
    type: ts
    runtime: sandbox
    description: bad
    code: "export default async function () { return 1; }"
    env:
      "   ": "value"
"#,
        "bad_empty_key.yaml",
    );
    assert!(empty_env_key.is_err());

    let bad_allowed_host = parse_tools_yaml(
        r#"sandbox_network:
  allowed_hosts:
    - https://api.github.com
tools: []
"#,
        "bad_host.yaml",
    );
    assert!(bad_allowed_host.is_err());

    let non_ts_allowed_host = parse_tools_yaml(
        r#"tools:
  - name: bash_with_hosts
    type: bash
    description: bad
    command: "echo hi"
    allowed_hosts:
      - api.github.com
"#,
        "bad_non_ts.yaml",
    );
    assert!(non_ts_allowed_host.is_err());

    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir));
    let redactor = SecretRedactor::new();

    // 2. Inline TypeScript with interfaces, generics, as/satisfies, ctx.hash & ctx.log
    let ok_cfg = ToolConfig {
        name: "inline_transform".to_string(),
        display_name: None,
        tool_type: ToolType::Ts,
        description: "transform".to_string(),
        command: None,
        args: Vec::new(),
        requires_bins: Vec::new(),
        cwd: None,
        runtime: Some(TsRuntime::Sandbox),
        script: None,
        code: Some(
            r#"
import type { Anything } from "./virtual";
interface Payload { text: string; tags?: string[] }
type Output = { digest: string; sha256: string; count: number };
const wrap = <T,>(x: T): T => x;
export default async function (input: Payload, ctx: { hash: (a: "sha1" | "sha256", s: string) => string; log: (...a: unknown[]) => void }): Promise<Output> {
  ctx.log("processing", input.text);
  const items = new Set<string>(input.tags ?? []);
  return wrap({
    digest: ctx.hash("sha1", input.text).slice(0, 12),
    sha256: ctx.hash("sha256", input.text),
    count: items.size,
  } as Output) satisfies Output;
}
"#
            .to_string(),
        ),
        env: BTreeMap::new(),
        allowed_hosts: Vec::new(),
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 3000,
        max_output_chars: 4000,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: Some(json!({
            "type": "object",
            "properties": {
                "text": { "type": "string" },
                "tags": { "type": "array" }
            },
            "required": ["text"]
        })),
        output_schema: None,
        source_file: None,
    };

    let outcome = execute_ts_tool(
        &ok_cfg,
        &json!({ "text": "hello-ts", "tags": ["a", "b", "a"] }),
        &ws_dir,
        &resolver,
        &redactor,
    )
    .await;
    assert!(outcome.is_ok(), "unexpected error: {:?}", outcome);
    let parsed: serde_json::Value = serde_json::from_str(&outcome.into_tool_content()).unwrap();
    assert_eq!(parsed["count"], 2);
    assert_eq!(parsed["digest"].as_str().unwrap().len(), 12);
    assert_eq!(parsed["sha256"].as_str().unwrap().len(), 64);

    // 3. Reject non-type external imports in sandbox
    let mut bad_import = ok_cfg.clone();
    bad_import.code = Some(r#"import fs from "node:fs"; export default async function () { return fs.existsSync("."); }"#.to_string());
    let import_res = execute_ts_tool(&bad_import, &json!({ "text": "x" }), &ws_dir, &resolver, &redactor).await;
    assert!(!import_res.is_ok());
    assert!(import_res.into_tool_content().contains("host"));

    // 4. Hard timeout interrupt on infinite loop
    let mut loop_cfg = ok_cfg;
    loop_cfg.timeout_ms = 120;
    loop_cfg.code = Some("export default async function () { while (true) {} }".to_string());
    let timeout_res = execute_ts_tool(&loop_cfg, &json!({ "text": "x" }), &ws_dir, &resolver, &redactor).await;
    assert!(!timeout_res.is_ok());
    assert!(timeout_res.into_tool_content().contains("timed out"));
}

#[tokio::test]
async fn ts_host_runs_on_bun_and_node_with_secret_redaction() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::{ToolConfig, ToolType, TsRuntime};
    use marklet_core::registry::ts::{execute_ts_tool_with_runtime_override, resolve_ts_host_runtime};
    use serde_json::json;
    use std::collections::BTreeMap;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ts-host-ws");
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();
    std::fs::write(
        ws_dir.join(".env"),
        "TEST_HOST_SECRET=super-secret-ts-token-9981\n",
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("scripts/inspect_env.ts"),
        r#"import fs from "node:fs";
import path from "node:path";

export default async function (
  input: { echo: string },
  ctx: { hostKind: string; workspaceDir: string; env: Record<string, string>; hash: (a: "sha1" | "sha256", t: string) => string },
) {
  console.log("debug noise that must not corrupt stdout JSON");
  const envExists = fs.existsSync(path.join(ctx.workspaceDir, ".env"));
  return {
    echo: input.echo,
    hostKind: ctx.hostKind,
    envExists,
    leakedToken: ctx.env.INJECTED_SECRET,
    hashLen: ctx.hash("sha256", input.echo).length,
  };
}
"#,
    )
    .unwrap();

    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir));
    let redactor = SecretRedactor::new();
    let mut env_map = BTreeMap::new();
    env_map.insert("INJECTED_SECRET".to_string(), "${TEST_HOST_SECRET}".to_string());

    let cfg = ToolConfig {
        name: "host_probe".to_string(),
        display_name: None,
        tool_type: ToolType::Ts,
        description: "probe host runtime".to_string(),
        command: None,
        args: Vec::new(),
        requires_bins: Vec::new(),
        cwd: None,
        runtime: Some(TsRuntime::Host),
        script: Some("./scripts/inspect_env.ts".to_string()),
        code: None,
        env: env_map,
        allowed_hosts: Vec::new(),
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 8000,
        max_output_chars: 4000,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: Some(json!({
            "type": "object",
            "properties": { "echo": { "type": "string" } },
            "required": ["echo"]
        })),
        output_schema: None,
        source_file: None,
    };

    let mut tested_runtimes = 0usize;
    for candidate in ["bun", "node"] {
        if resolve_ts_host_runtime(Some(candidate)).is_err() {
            continue;
        }
        tested_runtimes += 1;
        let outcome = execute_ts_tool_with_runtime_override(
            &cfg,
            &json!({ "echo": "ping" }),
            &ws_dir,
            &resolver,
            &redactor,
            Some(candidate),
        )
        .await;
        assert!(outcome.is_ok(), "host `{candidate}` failed: {:?}", outcome);
        let content = outcome.into_tool_content();
        assert!(!content.contains("super-secret-ts-token-9981"), "secret leaked: {content}");
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed["echo"], "ping");
        assert_eq!(parsed["hostKind"], candidate);
        assert_eq!(parsed["envExists"], true);
        assert_eq!(parsed["leakedToken"], "[REDACTED]");
        assert_eq!(parsed["hashLen"], 64);
    }
    assert!(tested_runtimes >= 1, "expected at least bun or node >= 22.6 in PATH");
}

#[tokio::test]
async fn starter_git_commit_changes_inspects_single_multi_and_merge_commits() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::TsRuntime;
    use marklet_core::registry::ts::{execute_ts_tool_with_runtime_override, resolve_ts_host_runtime};
    use serde_json::json;
    use std::process::Command;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("starter-ws");
    seed_workspace_files(&ws_dir).unwrap();

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let tool_cfg = tools_file
        .tools
        .into_iter()
        .find(|t| t.name == "git_commit_changes")
        .expect("starter tools.yaml must define git_commit_changes");
    assert_eq!(tool_cfg.runtime, Some(TsRuntime::Host));
    assert_eq!(tool_cfg.timeout_ms, 25_000);
    assert_eq!(tool_cfg.max_output_chars, 16_000);
    assert!(!tool_cfg.require_approval);

    let run_git_cmd = |dir: &std::path::Path, args: &[&str]| -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    // Build a multi-repo root with `service-a` (including a --no-ff merge commit) and `service-b`
    let codes_root = home.path().join("codes");
    let repo_a = codes_root.join("service-a");
    let repo_b = codes_root.join("service-b");
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();

    for repo in [&repo_a, &repo_b] {
        run_git_cmd(repo, &["init", "-q", "-b", "main"]);
        run_git_cmd(repo, &["config", "user.email", "ci@example.com"]);
        run_git_cmd(repo, &["config", "user.name", "CI Bot"]);
    }

    std::fs::write(repo_a.join("README.md"), "service-a\n").unwrap();
    run_git_cmd(&repo_a, &["add", "README.md"]);
    run_git_cmd(&repo_a, &["commit", "-qm", "init service-a"]);
    run_git_cmd(&repo_a, &["checkout", "-qb", "feat/refund"]);
    std::fs::create_dir_all(repo_a.join("src")).unwrap();
    std::fs::write(repo_a.join("src/refund.ts"), "export const refund = () => true;\n").unwrap();
    std::fs::write(repo_a.join("src/notes.txt"), "extra file\n").unwrap();
    run_git_cmd(&repo_a, &["add", "."]);
    run_git_cmd(&repo_a, &["commit", "-qm", "add refund handler"]);
    run_git_cmd(&repo_a, &["checkout", "-q", "main"]);
    std::fs::write(repo_a.join("README.md"), "service-a v2\n").unwrap();
    run_git_cmd(&repo_a, &["add", "README.md"]);
    run_git_cmd(&repo_a, &["commit", "-qm", "bump readme"]);
    run_git_cmd(&repo_a, &["merge", "--no-ff", "feat/refund", "-m", "merge feat/refund"]);
    let merge_sha = run_git_cmd(&repo_a, &["rev-parse", "HEAD"]);

    std::fs::write(repo_b.join("app.ts"), "export const ok = 1;\n").unwrap();
    run_git_cmd(&repo_b, &["add", "app.ts"]);
    run_git_cmd(&repo_b, &["commit", "-qm", "init service-b"]);
    let b_sha = run_git_cmd(&repo_b, &["rev-parse", "--short=8", "HEAD"]);

    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir));
    let redactor = SecretRedactor::new();

    let mut tested_runtimes = 0usize;
    for runtime in ["bun", "node"] {
        if resolve_ts_host_runtime(Some(runtime)).is_err() {
            continue;
        }
        tested_runtimes += 1;
        let mut rt_cfg = tool_cfg.clone();

        // 1. Multi-repo auto-discovery on merge commit (--first-parent returns full diff!)
        let merge_res = execute_ts_tool_with_runtime_override(
            &rt_cfg,
            &json!({
                "commit_id": &merge_sha[..10],
                "codes_root": codes_root.display().to_string(),
                "fetch_if_missing": false
            }),
            &ws_dir,
            &resolver,
            &redactor,
            Some(runtime),
        )
        .await;
        assert!(merge_res.is_ok(), "merge inspect ({runtime}) failed: {:?}", merge_res);
        let merge_json: serde_json::Value =
            serde_json::from_str(&merge_res.into_tool_content()).unwrap();
        assert_eq!(merge_json["repo"], "service-a");
        assert_eq!(merge_json["commit_id"], merge_sha);
        assert_eq!(merge_json["is_merge"], true);
        assert!(merge_json["diff"]
            .as_str()
            .unwrap()
            .contains("export const refund = () => true;"));
        assert!(merge_json["stat"].as_str().unwrap().contains("src/refund.ts"));

        // 2. Single-repo codes_root + file_path filtering + CODES_ROOT env fallback
        rt_cfg
            .env
            .insert("CODES_ROOT".to_string(), codes_root.display().to_string());
        let filtered_res = execute_ts_tool_with_runtime_override(
            &rt_cfg,
            &json!({
                "commit_id": &merge_sha[..8],
                "repo": "service-a",
                "file_path": "src/refund.ts",
                "fetch_if_missing": false
            }),
            &ws_dir,
            &resolver,
            &redactor,
            Some(runtime),
        )
        .await;
        assert!(
            filtered_res.is_ok(),
            "filtered inspect ({runtime}) failed: {:?}",
            filtered_res
        );
        let filtered_json: serde_json::Value =
            serde_json::from_str(&filtered_res.into_tool_content()).unwrap();
        assert!(filtered_json["diff"].as_str().unwrap().contains("src/refund.ts"));
        assert!(!filtered_json["diff"].as_str().unwrap().contains("src/notes.txt"));

        // 3. Direct single-repo root works when codes_root points straight to service-b
        let single_res = execute_ts_tool_with_runtime_override(
            &rt_cfg,
            &json!({
                "commit_id": b_sha,
                "codes_root": repo_b.display().to_string(),
                "fetch_if_missing": false
            }),
            &ws_dir,
            &resolver,
            &redactor,
            Some(runtime),
        )
        .await;
        assert!(
            single_res.is_ok(),
            "single repo inspect ({runtime}) failed: {:?}",
            single_res
        );
        let single_json: serde_json::Value =
            serde_json::from_str(&single_res.into_tool_content()).unwrap();
        assert_eq!(single_json["repo"], "service-b");
        assert_eq!(single_json["is_merge"], false);

        // 4. Rejects invalid commit_id and unsafe file_path
        let bad_commit = execute_ts_tool_with_runtime_override(
            &rt_cfg,
            &json!({ "commit_id": "--help" }),
            &ws_dir,
            &resolver,
            &redactor,
            Some(runtime),
        )
        .await;
        assert!(!bad_commit.is_ok(), "expected --help commit_id to fail ({runtime})");

        for unsafe_path in ["../secret", "-p"] {
            let bad_path = execute_ts_tool_with_runtime_override(
                &rt_cfg,
                &json!({ "commit_id": &merge_sha[..8], "file_path": unsafe_path }),
                &ws_dir,
                &resolver,
                &redactor,
                Some(runtime),
            )
            .await;
            assert!(
                !bad_path.is_ok(),
                "expected `{unsafe_path}` file_path to fail ({runtime})"
            );
        }
    }
    assert!(tested_runtimes >= 1, "expected at least bun or node >= 22.6 in PATH");
}

#[tokio::test]
async fn steps_prev_resolves_across_tool_branch_and_llm() {
    use marklet_core::config::tools::parse_tools_yaml;

    assert_eq!(
        render_string("{{steps.prev.output?}}", &RunContext::default()).unwrap(),
        ""
    );

    let reserved_wf = parse_workflow_markdown(
        r#"---
name: reserved_prev_warn
model: mock-smart
steps:
  - id: prev
    type: llm
    terminal: true
---
## prev
Hello
"#,
    )
    .unwrap();
    let diags = WorkspaceSnapshot::in_memory().check_workflow(&reserved_wf);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "RESERVED_STEP_ID" && d.severity == DiagnosticSeverity::Warning),
        "expected RESERVED_STEP_ID warning, got: {diags:?}"
    );

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("prev-alias-ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();

    let tools_yaml = r#"tools:
  - name: fetch_msgs
    type: ts
    runtime: sandbox
    description: Fetch sample messages
    code: |
      export default async function () {
        return { messages: [{ text: "/ask hi" }] };
      }
    parameters:
      type: object
      properties: {}
  - name: check_msgs
    type: ts
    runtime: sandbox
    description: Check if any message contains /ask
    code: |
      export default async function (input) {
        const msgs = input.messages && Array.isArray(input.messages.messages)
          ? input.messages.messages
          : [];
        const hit = msgs.find((m) => String(m.text ?? "").includes("/ask"));
        return {
          need_handle: Boolean(hit),
          question: hit ? String(hit.text) : "",
        };
      }
    parameters:
      type: object
      properties:
        messages:
          description: Upstream output
      required: ["messages"]
"#;
    let tools_file = parse_tools_yaml(tools_yaml, "tools.yaml").unwrap();

    let wf = parse_workflow_markdown(
        r#"---
name: prev_alias_e2e
model: mock-smart
max_workflow_steps: 10
steps:
  - id: fetch
    type: tool
    tool: fetch_msgs
    args: {}
  - id: check
    type: tool
    tool: check_msgs
    args:
      messages: "{{steps.prev.output}}"
  - id: route
    type: branch
    on: "{{steps.prev.output.need_handle}}"
    cases:
      "true": answer
      default: skip
  - id: answer
    type: llm
    terminal: true
  - id: skip
    type: llm
    terminal: true
---

## answer
Upstream [{{steps.prev.id}}] -> {{steps.prev.output.question}}

## skip
Skipped.
"#,
    )
    .unwrap();

    let wf_diags = WorkspaceSnapshot::in_memory().check_workflow(&wf);
    assert!(
        wf_diags
            .iter()
            .all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected workflow errors: {wf_diags:?}"
    );

    let store = Arc::new(TursoStore::open(&home.path().join("prev.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_prev".to_string(),
        name: "prev-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let mut models = BTreeMap::new();
    models.insert(
        "mock-smart".to_string(),
        marklet_core::config::models::builtin_mock_model(),
    );

    let run = {
        let __trace_id: String = "trace_prev_1".to_string();
        let __session_id: String = "sess_prev_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
    let detail = store.get_run_detail("trace_prev_1").await.unwrap().unwrap();

    let check_step = detail.steps.iter().find(|s| s.step_id == "check").unwrap();
    assert_eq!(
        check_step.tool_calls[0].arguments["messages"],
        json!({ "messages": [{ "text": "/ask hi" }] })
    );

    let route_step = detail.steps.iter().find(|s| s.step_id == "route").unwrap();
    let dec = route_step.branch_decision.as_ref().unwrap();
    assert_eq!(dec.on_value, "true");
    assert_eq!(dec.target_step_id, "answer");

    let answer_step = detail.steps.iter().find(|s| s.step_id == "answer").unwrap();
    assert!(
        answer_step.input_summary.contains("Upstream [check] -> /ask hi"),
        "unexpected answer input_summary: {}",
        answer_step.input_summary
    );
}

#[tokio::test]
async fn mcp_wildcard_tools_allowlist_and_validation() {
    use marklet_core::config::workflow::tool_pattern_matches;

    assert!(tool_pattern_matches("charts.*", "charts.render_chart"));
    assert!(!tool_pattern_matches("charts.*", "charts2.render_chart"));
    assert!(tool_pattern_matches("*", "anything"));
    assert!(tool_pattern_matches("crm.issue_refund", "crm.issue_refund"));
    assert!(!tool_pattern_matches("crm.issue_refund", "crm.track_shipment"));

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("wildcard-ws");
    seed_workspace_files(&ws_dir).unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("wildcard.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_wildcard".to_string(),
        name: "Wildcard WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-02T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let reg_tools = registry.registered_names().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();

    let snap_wc = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models);

    // Missing MCP wildcard fails static check
    let bad_wf = parse_workflow_markdown(
        r#"---
name: bad_wildcard
model: mock-smart
steps:
  - id: ask
    type: llm
    tools: ["missing.*"]
    terminal: true
---
## ask
hello
"#,
    )
    .unwrap();
    let bad_diags = snap_wc.check_workflow(&bad_wf);
    assert!(
        bad_diags
            .iter()
            .any(|d| d.code == "UNKNOWN_ALLOWED_TOOL" && d.severity == DiagnosticSeverity::Error),
        "expected UNKNOWN_ALLOWED_TOOL for missing.*, got: {bad_diags:?}"
    );

    // `*` wildcard passes static check
    let all_wf = parse_workflow_markdown(
        r#"---
name: all_wildcard
model: mock-smart
steps:
  - id: ask
    type: llm
    tools: ["*"]
    terminal: true
---
## ask
hello
"#,
    )
    .unwrap();
    let all_diags = snap_wc.check_workflow(&all_wf);
    assert!(
        all_diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected errors for `*`: {all_diags:?}"
    );

    // `crm.*` wildcard validates & runs all crm MCP tools including approval on crm.issue_refund
    let wf_raw = std::fs::read_to_string(ws_dir.join("workflows/after_sale_qa.md"))
        .unwrap()
        .replace(
            r#"tools: ["crm.get_refund_policy", "crm.issue_refund"]"#,
            r#"tools: ["crm.*"]"#,
        );
    let wf = parse_workflow_markdown(&wf_raw).unwrap();
    let diags = snap_wc.check_workflow(&wf);
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected errors for crm.*: {diags:?}"
    );

    let (events_tx, mut events_rx) = broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let broker_clone = broker.clone();
    let approver_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                broker_clone
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("Wildcard approval check".to_string()),
                            decided_by: "test-reviewer".to_string(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run = {
        let __trace_id: String = "trace_wildcard_1".to_string();
        let __session_id: String = "sess_wildcard_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({
            "order_id": "ORD-2026001",
            "question": "键盘有按键异响，想申请全额退款"
        });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .expect("run completes");

    approver_task.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
    assert!(run.final_output.as_deref().unwrap_or("").contains("售后退款已受理"));
    let detail = store.get_run_detail("trace_wildcard_1").await.unwrap().unwrap();
    assert_eq!(detail.approvals.len(), 1);
    assert_eq!(detail.approvals[0].tool_name, "crm.issue_refund");
}

#[tokio::test]
async fn end_step_and_branch_end_target_consume_zero_tokens() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    let tools_file = marklet_core::config::tools::parse_tools_yaml(
        r#"
tools:
  - name: check_status
    type: ts
    description: Check if handling is needed
    runtime: sandbox
    code: |
      export default async function () {
        return { need_handle: false, note: "quiet_now" };
      }
"#,
        "tools.yaml",
    )
    .unwrap();

    let models = load_models_for_workspace(&home, Some(&ws_dir)).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let reg_tools = registry.registered_names().await;
    let reg_models: std::collections::HashSet<String> = models.keys().cloned().collect();

    let store = Arc::new(TursoStore::open(&home.join("end_test.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_end".to_string(),
        name: "end-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // Workflow A: branch -> static `type: end` step with `## skip` template
    let wf_a = parse_workflow_markdown(
        r#"---
name: static_end_wf
model: mock-smart
steps:
  - id: check
    type: tool
    tool: check_status
    args: {}
  - id: route
    type: branch
    on: "{{steps.check.output.need_handle}}"
    cases:
      "true": reply
      default: skip
  - id: reply
    type: llm
    terminal: true
  - id: skip
    type: end
---

## reply
Handled.

## skip
无需处理：{{steps.prev.output.note}}
"#,
    )
    .unwrap();
    let diags_a = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools.iter().cloned())
        .with_models(reg_models.iter().cloned())
        .check_workflow(&wf_a);
    assert!(
        diags_a.is_empty(),
        "expected zero diagnostics (errors/warnings) for `type: end`, got: {diags_a:?}"
    );

    let run_a = {
        let __trace_id: String = "trace_end_a".to_string();
        let __session_id: String = "sess_end_a".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_a;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run_a.status, RunStatus::Completed, "err: {:?}", run_a.error);
    assert_eq!(run_a.total_tokens.total_tokens, 0);
    assert_eq!(run_a.final_output.as_deref(), Some("无需处理：quiet_now"));
    let detail_a = store.get_run_detail("trace_end_a").await.unwrap().unwrap();
    assert_eq!(detail_a.steps.last().unwrap().step_type, "end");

    // Workflow B: branch -> built-in `__end__` target (no extra step)
    let wf_b = parse_workflow_markdown(
        r#"---
name: builtin_end_wf
model: mock-smart
steps:
  - id: check
    type: tool
    tool: check_status
    args: {}
  - id: route
    type: branch
    on: "{{steps.check.output.need_handle}}"
    cases:
      "true": reply
      default: __end__
  - id: reply
    type: llm
    terminal: true
---

## reply
Handled.
"#,
    )
    .unwrap();
    let diags_b = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .check_workflow(&wf_b);
    assert!(
        diags_b.is_empty(),
        "expected zero diagnostics (errors/warnings) for `__end__`, got: {diags_b:?}"
    );

    let run_b = {
        let __trace_id: String = "trace_end_b".to_string();
        let __session_id: String = "sess_end_b".to_string();
        let __workspace = ws;
        let __workflow = wf_b;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run_b.status, RunStatus::Completed, "err: {:?}", run_b.error);
    assert_eq!(run_b.total_tokens.total_tokens, 0);
    let detail_b = store.get_run_detail("trace_end_b").await.unwrap().unwrap();
    assert_eq!(detail_b.steps.len(), 2);
    assert_eq!(
        detail_b.steps[1]
            .branch_decision
            .as_ref()
            .map(|b| b.target_step_id.as_str()),
        Some("__end__")
    );
}

#[test]
fn offline_configured_mcp_server_emits_warning_not_error() {
    let reg_models: HashSet<String> = ["mock-smart".to_string()].into_iter().collect();
    let configured_mcp: HashSet<String> = ["codegraph".to_string()].into_iter().collect();

    let wf_wildcard = parse_workflow_markdown(
        r#"---
name: codegraph_wildcard_check
model: mock-smart
steps:
  - id: handle_code
    type: llm
    tools:
      - codegraph.*
    terminal: true
---

## handle_code
Inspect codebase with codegraph.
"#,
    )
    .unwrap();

    // 1. Configured `codegraph` has 0 loaded tools -> Warning `MCP_SERVER_UNAVAILABLE`, 0 Errors
    let reg_tools_offline: HashSet<String> = ["wecom_notify".to_string()].into_iter().collect();
    let offline_snap = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools_offline)
        .with_models(reg_models.iter().cloned())
        .with_mcp_servers(configured_mcp.iter().cloned());
    let diags_offline = offline_snap.check_workflow(&wf_wildcard);
    assert!(
        !diags_offline
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error),
        "expected no blocking errors when MCP server is configured but offline, got: {diags_offline:?}"
    );
    assert!(
        diags_offline
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Warning && d.code == "MCP_SERVER_UNAVAILABLE"),
        "expected MCP_SERVER_UNAVAILABLE warning, got: {diags_offline:?}"
    );

    // 2. StepType::Tool referencing offline configured MCP tool also emits Warning, not Error
    let wf_direct_tool = parse_workflow_markdown(
        r#"---
name: codegraph_tool_step
model: mock-smart
steps:
  - id: run_cg
    type: tool
    tool: codegraph.codegraph_explore
    terminal: true
---
"#,
    )
    .unwrap();
    let diags_tool_offline = offline_snap.check_workflow(&wf_direct_tool);
    assert!(
        !diags_tool_offline
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error),
        "expected no error for offline configured MCP tool step, got: {diags_tool_offline:?}"
    );
    assert!(
        diags_tool_offline
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Warning && d.code == "MCP_SERVER_UNAVAILABLE"),
        "expected MCP_SERVER_UNAVAILABLE warning for tool step, got: {diags_tool_offline:?}"
    );

    // 3. When `codegraph.codegraph_explore` is loaded:
    //    - `codegraph.*` passes cleanly with 0 diagnostics
    //    - `codegraph.nope` still emits Error `UNKNOWN_ALLOWED_TOOL`
    let reg_tools_online: HashSet<String> = ["codegraph.codegraph_explore".to_string()]
        .into_iter()
        .collect();
    let online_snap = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools_online)
        .with_models(reg_models)
        .with_mcp_servers(configured_mcp);
    let diags_online = online_snap.check_workflow(&wf_wildcard);
    assert!(
        diags_online.is_empty(),
        "expected zero diagnostics once codegraph.* is loaded, got: {diags_online:?}"
    );

    let wf_bad_specific = parse_workflow_markdown(
        r#"---
name: codegraph_bad_specific
model: mock-smart
steps:
  - id: handle_code
    type: llm
    tools:
      - codegraph.nope
    terminal: true
---

## handle_code
Call missing tool.
"#,
    )
    .unwrap();
    let diags_bad_specific = online_snap.check_workflow(&wf_bad_specific);
    assert!(
        diags_bad_specific
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error && d.code == "UNKNOWN_ALLOWED_TOOL"),
        "expected UNKNOWN_ALLOWED_TOOL when online MCP server lacks `nope`, got: {diags_bad_specific:?}"
    );

    // 4. Unconfigured `missing.*` still emits Error `UNKNOWN_ALLOWED_TOOL`
    let wf_missing = parse_workflow_markdown(
        r#"---
name: missing_mcp_check
model: mock-smart
steps:
  - id: handle_missing
    type: llm
    tools:
      - missing.*
    terminal: true
---

## handle_missing
Try missing server.
"#,
    )
    .unwrap();
    let diags_missing = offline_snap.check_workflow(&wf_missing);
    assert!(
        diags_missing
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error && d.code == "UNKNOWN_ALLOWED_TOOL"),
        "expected UNKNOWN_ALLOWED_TOOL for unconfigured MCP server, got: {diags_missing:?}"
    );
}

#[tokio::test]
async fn input_schema_defaults_and_dual_mode_branch_routing() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    let tools_file = marklet_core::config::tools::parse_tools_yaml(
        r#"
tools:
  - name: echo_capture
    type: ts
    description: Echo typed capture arguments
    runtime: sandbox
    parameters:
      type: object
      properties:
        group:
          type: string
        max_age_minutes:
          type: integer
      required:
        - group
        - max_age_minutes
      additionalProperties: false
    code: |
      export default async function (input: Record<string, unknown>) {
        return { captured_group: input.group, window: input.max_age_minutes };
      }
"#,
        "tools.yaml",
    )
    .unwrap();

    let models = load_models_for_workspace(&home, Some(&ws_dir)).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let reg_tools = registry.registered_names().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();

    let wf = parse_workflow_markdown(
        r#"---
name: dual_mode_wf
model: mock-smart
input_schema:
  type: object
  properties:
    question:
      type: string
      default: ""
    group:
      type: string
      default: 研发技术支持群
    max_age_minutes:
      type: integer
      default: 5
steps:
  - id: route_input_mode
    type: branch
    on: "q:{{input.question?}}"
    cases:
      "q:": fetch_source
      default: answer
    set_state:
      question: "{{input.question?}}"
  - id: fetch_source
    type: tool
    tool: echo_capture
    args:
      group: "{{input.group}}"
      max_age_minutes: "{{input.max_age_minutes}}"
    set_state:
      question: "来自群{{steps.fetch_source.output.captured_group}}"
    next: answer
  - id: answer
    type: end
---

## answer
收到问题：{{state.question}}
"#,
    )
    .unwrap();

    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .check_workflow(&wf);
    assert!(
        diags.is_empty(),
        "expected zero diagnostics for dual-mode parameterized workflow, got: {diags:?}"
    );

    let store = Arc::new(TursoStore::open(&home.join("dual_mode.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_dual".to_string(),
        name: "dual-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // 1. Empty input `{}` fills defaults from `input_schema` and routes via `"q:"` to `fetch_source`.
    let run_a = {
        let __trace_id: String = "trace_dual_a".to_string();
        let __session_id: String = "sess_dual_a".to_string();
        let __workspace = ws.clone();
        let __workflow = wf.clone();
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run_a.status, RunStatus::Completed, "err: {:?}", run_a.error);
    assert_eq!(run_a.final_output.as_deref(), Some("收到问题：来自群研发技术支持群"));
    let detail_a = store.get_run_detail("trace_dual_a").await.unwrap().unwrap();
    assert_eq!(detail_a.steps.len(), 3);
    assert_eq!(
        detail_a.steps[0]
            .branch_decision
            .as_ref()
            .map(|b| (b.matched_case.as_str(), b.target_step_id.as_str())),
        Some(("q:", "fetch_source"))
    );
    assert_eq!(
        detail_a.steps[1].output_json,
        Some(json!({ "captured_group": "研发技术支持群", "window": 5 }))
    );

    // 2. Non-empty `question` skips `fetch_source` (even with blank numeric string `max_age_minutes: ""`).
    let run_b = {
        let __trace_id: String = "trace_dual_b".to_string();
        let __session_id: String = "sess_dual_b".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({ "question": "查询风险测评流程", "max_age_minutes": "" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run_b.status, RunStatus::Completed, "err: {:?}", run_b.error);
    assert_eq!(run_b.final_output.as_deref(), Some("收到问题：查询风险测评流程"));
    let detail_b = store.get_run_detail("trace_dual_b").await.unwrap().unwrap();
    assert_eq!(detail_b.steps.len(), 2);
    assert_eq!(
        detail_b.steps[0]
            .branch_decision
            .as_ref()
            .map(|b| (b.matched_case.as_str(), b.target_step_id.as_str())),
        Some(("default", "answer"))
    );
}

#[tokio::test]
async fn llm_step_gracefully_wraps_up_at_max_tool_steps() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    // Register two mock CRM tools so MockProvider normally calls `crm.get_refund_policy`
    // in round 0 and `crm.issue_refund` in round 1 when the prompt mentions 退款.
    let tools_file = marklet_core::config::tools::parse_tools_yaml(
        r#"
tools:
  - name: crm.get_refund_policy
    type: ts
    description: Fetch refund eligibility policy
    runtime: sandbox
    parameters:
      type: object
      properties:
        order_id:
          type: string
      required: ["order_id"]
    code: |
      export default async function () {
        return { eligible: true, policy: "7天无理由质保退款" };
      }
  - name: crm.issue_refund
    type: ts
    description: Issue customer refund
    runtime: sandbox
    parameters:
      type: object
      properties:
        order_id:
          type: string
        amount_cents:
          type: number
        reason:
          type: string
      required: ["order_id", "amount_cents", "reason"]
    code: |
      export default async function () {
        return { refunded: true };
      }
"#,
        "tools.yaml",
    )
    .unwrap();

    let models = load_models_for_workspace(&home, Some(&ws_dir)).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let wf = parse_workflow_markdown(
        r#"---
name: wrapup_at_tool_limit
model: mock-smart
max_tool_steps: 1
steps:
  - id: answer
    type: llm
    tools:
      - crm.get_refund_policy
      - crm.issue_refund
    terminal: true
---

## answer
请检查订单 ORD-2026001 退款处理资格。
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.join("wrapup.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_wrap".to_string(),
        name: "wrap-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let run = {
        let __trace_id: String = "trace_wrap_1".to_string();
        let __session_id: String = "sess_wrap_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
    let final_output = run.final_output.as_deref().unwrap_or("");
    assert!(
        !final_output.trim().is_empty(),
        "expected non-empty synthesized final output on graceful wrap-up"
    );

    let detail = store.get_run_detail("trace_wrap_1").await.unwrap().unwrap();
    assert_eq!(detail.steps.len(), 1);
    assert_eq!(detail.steps[0].tool_calls.len(), 1);
    assert_eq!(
        detail.steps[0].tool_calls[0].tool_name,
        "crm.get_refund_policy"
    );
}

#[tokio::test]
async fn workflow_token_budget_validation_and_enforcement() {
    use chrono::Duration;
    use marklet_core::config::tools::ToolsYamlFile;
    use marklet_core::engine::events::RunRecord;
    use marklet_core::llm::TokenUsage;

    // 1. Parsing valid `token_budget`
    let parsed_ok = parse_workflow_markdown(
        r#"---
name: budget_parse_ok
model: mock-smart
token_budget:
  window: "1h"
  max_tokens: 1000
  max_run_tokens: 500
steps:
  - id: ask
    type: llm
    terminal: true
---

## ask
Hello
"#,
    )
    .unwrap();
    let tb = parsed_ok.token_budget.as_ref().expect("normalized token_budget");
    assert!(tb.enabled);
    assert_eq!(tb.window, "1h");
    assert_eq!(tb.window_secs, 3600);
    assert_eq!(tb.max_tokens, Some(1000));
    assert_eq!(tb.max_run_tokens, Some(500));

    // 2. Static validation diagnostics on invalid `token_budget` configs
    for bad_yaml in [
        "token_budget:\n  window: \"1h\"\n  max_tokens: 0\n",
        "token_budget:\n  window: \"5s\"\n  max_tokens: 100\n",
        "token_budget:\n  window: \"1h\"\n",
    ] {
        let md = format!(
            "---\nname: budget_bad\nmodel: mock-smart\n{bad_yaml}steps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n\n## ask\nhi\n"
        );
        let parsed_bad = parse_workflow_markdown(&md).unwrap();
        let mut models_set = HashSet::new();
        models_set.insert("mock-smart".to_string());
        let diags = WorkspaceSnapshot::in_memory()
            .with_models(models_set)
            .check_workflow(&parsed_bad);
        assert!(
            diags.iter().any(|d| d.severity == DiagnosticSeverity::Error && d.code == "INVALID_TOKEN_BUDGET"),
            "expected INVALID_TOKEN_BUDGET for:\n{bad_yaml}\ngot: {diags:?}"
        );
    }

    // 3. Setup store + runtime
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    let models = load_models_for_workspace(&home, Some(&ws_dir)).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &ToolsYamlFile::default(), &resolver, &redactor)
        .await;

    let store = Arc::new(TursoStore::open(&home.join("budget.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_budget".to_string(),
        name: "budget-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let wf_window = parse_workflow_markdown(
        r#"---
name: window_guarded_wf
model: mock-smart
token_budget:
  window: "1h"
  max_tokens: 1000
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Reply briefly with ok.
"#,
    )
    .unwrap();

    // Insert old run outside the 1h window (2 hours ago) with 10,000 tokens -> new run must SUCCEED
    store
        .insert_run(&RunRecord {
            trace_id: "trace_old_outside_window".to_string(),
            session_id: "sess_old".to_string(),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workflow_name: "window_guarded_wf".to_string(),
            source: "test".to_string(),
            origin: Default::default(),
            actor: Default::default(),
            parent_trace_id: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("old".to_string()),
            error: None,
            total_tokens: TokenUsage {
                prompt_tokens: 5000,
                completion_tokens: 5000,
                total_tokens: 10_000,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 10,
            started_at: (chrono::Utc::now() - Duration::hours(2)).to_rfc3339(),
            finished_at: Some((chrono::Utc::now() - Duration::hours(2)).to_rfc3339()),
            conversation_key: None,
            conversation_owner: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let run_ok = {
        let __trace_id: String = "trace_within_budget".to_string();
        let __session_id: String = "sess_ok".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_window.clone();
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_ok.status, RunStatus::Completed, "err: {:?}", run_ok.error);

    // Insert recent run inside the 1h window (5m ago) with 2,000 tokens -> next run must BLOCK pre-LLM
    store
        .insert_run(&RunRecord {
            trace_id: "trace_recent_heavy".to_string(),
            session_id: "sess_recent".to_string(),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workflow_name: "window_guarded_wf".to_string(),
            source: "test".to_string(),
            origin: Default::default(),
            actor: Default::default(),
            parent_trace_id: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("heavy".to_string()),
            error: None,
            total_tokens: TokenUsage {
                prompt_tokens: 1000,
                completion_tokens: 1000,
                total_tokens: 2_000,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 10,
            started_at: (chrono::Utc::now() - Duration::minutes(5)).to_rfc3339(),
            finished_at: Some((chrono::Utc::now() - Duration::minutes(5)).to_rfc3339()),
            conversation_key: None,
            conversation_owner: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let run_blocked = {
        let __trace_id: String = "trace_blocked_pre".to_string();
        let __session_id: String = "sess_blocked".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_window;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_blocked.status, RunStatus::Failed);
    assert_eq!(run_blocked.total_tokens.total_tokens, 0);
    assert!(
        run_blocked
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Token budget exceeded"),
        "unexpected error: {:?}",
        run_blocked.error
    );

    // 4. Mid-run `max_run_tokens` halts before step 2
    let wf_per_run = parse_workflow_markdown(
        r#"---
name: per_run_guarded_wf
model: mock-smart
token_budget:
  window: "1h"
  max_run_tokens: 1
steps:
  - id: step1
    type: llm
  - id: step2
    type: llm
    terminal: true
---

## step1
Say hi.

## step2
Say bye.
"#,
    )
    .unwrap();

    let run_mid = {
        let __trace_id: String = "trace_mid_halt".to_string();
        let __session_id: String = "sess_mid".to_string();
        let __workspace = ws;
        let __workflow = wf_per_run;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_mid.status, RunStatus::Failed);
    let mid_err = run_mid.error.as_deref().unwrap_or("");
    assert!(
        mid_err.contains("Token budget exceeded") && mid_err.contains("max_run_tokens"),
        "expected max_run_tokens error, got: {mid_err}"
    );
    let mid_detail = store.get_run_detail("trace_mid_halt").await.unwrap().unwrap();
    assert_eq!(mid_detail.steps.len(), 2);
    assert_eq!(mid_detail.steps[0].status, RunStatus::Completed);
    assert_eq!(mid_detail.steps[1].status, RunStatus::Failed);
    assert_eq!(mid_detail.steps[1].token_usage.total_tokens, 0);
}

#[tokio::test]
async fn evaluate_workflow_token_budget_reports_usage_remaining_exceeded_and_resets_at() {
    use chrono::Duration;
    use marklet_core::config::workflow::{NormalizedTokenBudget, TokenBudgetStatus};
    use marklet_core::engine::events::RunRecord;
    use marklet_core::engine::runner::evaluate_workflow_token_budget;
    use marklet_core::llm::TokenUsage;

    let home = TempDir::new().unwrap();
    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "budget_eval_ws".to_string(),
        name: "Budget Eval WS".to_string(),
        path: home.path().to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let budget = NormalizedTokenBudget {
        enabled: true,
        window: "1h".to_string(),
        window_secs: 3600,
        max_tokens: Some(1_000),
        max_run_tokens: Some(500),
    };

    // 1. Clean slate: 0 used, full remaining, no resets_at
    let s0: TokenBudgetStatus =
        evaluate_workflow_token_budget(&store, &ws.id, "wf_eval", &budget, None, 0)
            .await
            .unwrap();
    assert_eq!(s0.used_tokens, 0);
    assert_eq!(s0.remaining_tokens, Some(1_000));
    assert_eq!(s0.utilization_pct, Some(0));
    assert!(!s0.exceeded);
    assert!(s0.resets_at.is_none());

    let now = chrono::Utc::now();
    let mk_run = |trace_id: &str, tokens: u64, ago_mins: i64| RunRecord {
        trace_id: trace_id.to_string(),
        session_id: format!("sess_{trace_id}"),
        workspace_id: ws.id.clone(),
        workspace_name: ws.name.clone(),
        workflow_name: "wf_eval".to_string(),
        source: "schedule".to_string(),
        origin: marklet_core::engine::events::RunOrigin::from_source("schedule"),
        actor: Default::default(),
        parent_trace_id: None,
        status: RunStatus::Completed,
        input_json: json!({}),
        final_output: Some("ok".to_string()),
        error: None,
        total_tokens: TokenUsage {
            prompt_tokens: tokens / 2,
            completion_tokens: tokens - tokens / 2,
            total_tokens: tokens,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: false,
        },
        latency_ms: 10,
        started_at: (now - Duration::minutes(ago_mins)).to_rfc3339(),
        finished_at: Some((now - Duration::minutes(ago_mins)).to_rfc3339()),
        conversation_key: None,
        conversation_owner: None,
        recovery_events: Vec::new(),
    };

    // Expired run outside 1h window (ignored)
    store.insert_run(&mk_run("trc_old", 900, 120)).await.unwrap();
    // 0-token tick 40m ago (must NOT dictate resets_at)
    store.insert_run(&mk_run("trc_zero", 0, 40)).await.unwrap();
    // Oldest consuming run 20m ago (400 tokens) -> drives resets_at = started_at + 1h
    let oldest_consuming = mk_run("trc_c1", 400, 20);
    let expected_reset = (chrono::DateTime::parse_from_rfc3339(&oldest_consuming.started_at)
        .unwrap()
        .with_timezone(&chrono::Utc)
        + Duration::seconds(3600))
    .to_rfc3339();
    store.insert_run(&oldest_consuming).await.unwrap();
    // Newer consuming run 5m ago (250 tokens)
    store.insert_run(&mk_run("trc_c2", 250, 5)).await.unwrap();

    let s1 = evaluate_workflow_token_budget(&store, &ws.id, "wf_eval", &budget, None, 0)
        .await
        .unwrap();
    assert_eq!(s1.used_tokens, 650);
    assert_eq!(s1.remaining_tokens, Some(350));
    assert_eq!(s1.utilization_pct, Some(65));
    assert!(!s1.exceeded);
    assert_eq!(s1.resets_at.as_deref(), Some(expected_reset.as_str()));

    // 2. Adding current_run_tokens pushes over cap -> exceeded == true, clamped to 100%
    let s2 = evaluate_workflow_token_budget(&store, &ws.id, "wf_eval", &budget, None, 400)
        .await
        .unwrap();
    assert_eq!(s2.used_tokens, 1_050);
    assert_eq!(s2.remaining_tokens, Some(0));
    assert_eq!(s2.utilization_pct, Some(100));
    assert!(s2.exceeded);

    // 3. Disabled budget still reports telemetry while exceeded == false
    let mut disabled_budget = budget.clone();
    disabled_budget.enabled = false;
    let s3 = evaluate_workflow_token_budget(&store, &ws.id, "wf_eval", &disabled_budget, None, 400)
        .await
        .unwrap();
    assert_eq!(s3.used_tokens, 1_050);
    assert!(!s3.exceeded);
}

#[tokio::test]
async fn branch_empty_non_empty_and_exact_priority_matching() {
    use marklet_core::config::models::load_models_for_workspace;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::workflow::DiagnosticSeverity;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("branch_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "branch_ws".to_string(),
        name: "Branch WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // 1. Exhaustive __empty__ + __non_empty__ (no `default` needed, zero warnings!)
    let wf_split = parse_workflow_markdown(
        r#"---
name: branch_empty_split
model: mock-smart
steps:
  - id: route
    type: branch
    on: "{{input.payload?}}"
    cases:
      __empty__: empty_end
      __non_empty__: non_empty_end
  - id: empty_end
    type: end
  - id: non_empty_end
    type: end
---

## empty_end
WAS_EMPTY

## non_empty_end
HAD_CONTENT
"#,
    )
    .unwrap();
    let diags = WorkspaceSnapshot::in_memory().check_workflow(&wf_split);
    assert!(
        diags
            .iter()
            .all(|d| d.severity != DiagnosticSeverity::Error && d.code != "MISSING_CASE_DEFAULT"),
        "unexpected diags: {diags:?}"
    );

    for (idx, (payload, expected_out, expected_case)) in [
        ("", "WAS_EMPTY", "__empty__"),
        ("   \t  ", "WAS_EMPTY", "__empty__"),
        ("hello", "HAD_CONTENT", "__non_empty__"),
    ]
    .into_iter()
    .enumerate()
    {
        let trace_id = format!("trace_split_{idx}");
        let run = {
            let __trace_id: String = trace_id.clone();
            let __session_id: String = format!("sess_split_{idx}");
            let __workspace = ws.clone();
            let __workflow = wf_split.clone();
            let __input = json!({ "payload": payload });
            let __source: String = "test".to_string();
            let __models = models.clone();
            let __default_model = None;
            let __registry = registry.clone();
            let __resolver = resolver.clone();
            let __redactor = redactor.clone();
            let __store = store.clone();
            let __approval_broker = broker.clone();
            let __events_tx = events_tx.clone();
            let __approval_timeout_ms = 5_000;
            let __cancel_token = None;
            let __depth = 0;
            let __parent_trace_id = None;
            let __actor = None;
            let __conversation_key = None;
            let __home = __resolver.marklet_home().to_path_buf();
            let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
            __cfg.approval_timeout_ms = __approval_timeout_ms;
            let __sup = RunSupervisor::for_test_snapshot_with(
                __cfg,
                snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
                __store,
                Arc::new(LiveLlmAdapter),
                LeasePolicy::Unleased,
            );
            let __builder = __sup
                .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
                .trace_id(__trace_id)
                .session_id(__session_id)
                .input(__input)
                .source(__source)
                .approval_timeout_ms(__approval_timeout_ms)
                .maybe_cancel_token(__cancel_token)
                .depth(__depth)
                .maybe_parent_trace_id(__parent_trace_id)
                .maybe_actor(__actor)
                .maybe_conversation_key(__conversation_key);
            async move { __builder.await.map_err(|e| e.into_string()) }
        }
        .await
        .unwrap();
        assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
        assert_eq!(run.final_output.as_deref(), Some(expected_out));
        let det = store.get_run_detail(&trace_id).await.unwrap().unwrap();
        assert_eq!(
            det.steps[0]
                .branch_decision
                .as_ref()
                .map(|b| b.matched_case.as_str()),
            Some(expected_case)
        );
    }

    // 2. Exact match priority (`""` and `"urgent"` beat `__non_empty__`)
    let wf_priority = parse_workflow_markdown(
        r#"---
name: branch_priority
model: mock-smart
steps:
  - id: route
    type: branch
    on: "{{input.tag?}}"
    cases:
      "": empty_exact
      urgent: urgent_exact
      __non_empty__: other_non_empty
  - id: empty_exact
    type: end
  - id: urgent_exact
    type: end
  - id: other_non_empty
    type: end
---

## empty_exact
EXACT_EMPTY

## urgent_exact
EXACT_URGENT

## other_non_empty
NON_EMPTY_FALLBACK
"#,
    )
    .unwrap();
    let diags2 = WorkspaceSnapshot::in_memory().check_workflow(&wf_priority);
    assert!(
        diags2
            .iter()
            .all(|d| d.severity != DiagnosticSeverity::Error && d.code != "MISSING_CASE_DEFAULT"),
        "unexpected diags: {diags2:?}"
    );

    for (idx, (tag, expected_out, expected_case)) in [
        ("", "EXACT_EMPTY", ""),
        ("urgent", "EXACT_URGENT", "urgent"),
        ("normal", "NON_EMPTY_FALLBACK", "__non_empty__"),
    ]
    .into_iter()
    .enumerate()
    {
        let trace_id = format!("trace_prio_{idx}");
        let run = {
            let __trace_id: String = trace_id.clone();
            let __session_id: String = format!("sess_prio_{idx}");
            let __workspace = ws.clone();
            let __workflow = wf_priority.clone();
            let __input = json!({ "tag": tag });
            let __source: String = "test".to_string();
            let __models = models.clone();
            let __default_model = None;
            let __registry = registry.clone();
            let __resolver = resolver.clone();
            let __redactor = redactor.clone();
            let __store = store.clone();
            let __approval_broker = broker.clone();
            let __events_tx = events_tx.clone();
            let __approval_timeout_ms = 5_000;
            let __cancel_token = None;
            let __depth = 0;
            let __parent_trace_id = None;
            let __actor = None;
            let __conversation_key = None;
            let __home = __resolver.marklet_home().to_path_buf();
            let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
            __cfg.approval_timeout_ms = __approval_timeout_ms;
            let __sup = RunSupervisor::for_test_snapshot_with(
                __cfg,
                snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
                __store,
                Arc::new(LiveLlmAdapter),
                LeasePolicy::Unleased,
            );
            let __builder = __sup
                .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
                .trace_id(__trace_id)
                .session_id(__session_id)
                .input(__input)
                .source(__source)
                .approval_timeout_ms(__approval_timeout_ms)
                .maybe_cancel_token(__cancel_token)
                .depth(__depth)
                .maybe_parent_trace_id(__parent_trace_id)
                .maybe_actor(__actor)
                .maybe_conversation_key(__conversation_key);
            async move { __builder.await.map_err(|e| e.into_string()) }
        }
        .await
        .unwrap();
        assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);
        assert_eq!(run.final_output.as_deref(), Some(expected_out));
        let det = store.get_run_detail(&trace_id).await.unwrap().unwrap();
        assert_eq!(
            det.steps[0]
                .branch_decision
                .as_ref()
                .map(|b| b.matched_case.as_str()),
            Some(expected_case)
        );
    }
}

#[test]
fn ordered_multi_rule_schedule_validation_priority_preview_and_yaml_roundtrip() {
    use chrono::{Local, NaiveDate, TimeZone};
    use marklet_core::config::schedule::{
        effective_rule_input, evaluate_schedule_at, parse_schedule, preview_next_fires,
        ScheduleRuleSpec, WorkflowScheduleInput, WorkflowScheduleSpec,
    };
    use marklet_core::config::schedules::{parse_schedules_yaml, serialize_schedules_yaml};

    let local_dt = |y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32| {
        let naive = NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(hh, mm, ss)
            .unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    };

    // 1. Validation rejections
    assert!(parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({}),
        rules: Some(vec![]),
        ..Default::default()
    }))
    .is_err());
    assert!(parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: Some("5m".to_string()),
        enabled: true,
        input: json!({}),
        rules: Some(vec![ScheduleRuleSpec {
            every: Some("10s".to_string()),
            ..Default::default()
        }]),
        ..Default::default()
    }))
    .is_err());
    assert!(parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({}),
        rules: Some(vec![ScheduleRuleSpec {
            days: vec!["funday".to_string()],
            every: Some("1m".to_string()),
            ..Default::default()
        }]),
        ..Default::default()
    }))
    .is_err());
    assert!(parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({}),
        rules: Some(vec![ScheduleRuleSpec {
            window: Some("08:00-08:00".to_string()),
            every: Some("1m".to_string()),
            ..Default::default()
        }]),
        ..Default::default()
    }))
    .is_err());

    // 2. Ordered first-match + cross-midnight + days + effective_rule_input
    // 2026-12-07 is Monday; 2026-12-12 is Saturday
    let sched = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({ "group": "support", "max_age_minutes": 3 }),
        rules: Some(vec![
            ScheduleRuleSpec {
                days: vec!["mon-fri".to_string()],
                window: Some("08:00-18:00".to_string()),
                every: Some("10s".to_string()),
                cron: None,
                input: None,
            },
            ScheduleRuleSpec {
                days: vec![],
                window: Some("22:00-06:00".to_string()),
                every: Some("5m".to_string()),
                cron: None,
                input: Some(json!({ "max_age_minutes": 10 })),
            },
            ScheduleRuleSpec {
                days: vec!["sat-sun".to_string()],
                window: None,
                every: None,
                cron: Some("0 10 * * *".to_string()),
                input: Some(json!({ "weekend": true })),
            },
        ]),
        ..Default::default()
    }))
    .expect("valid multi-rule schedule");
    assert_eq!(sched.rules.len(), 3);
    assert_eq!(sched.expression, "mon-fri 08:00-18:00 10s; +2");

    // Mon 08:00:00 -> rule 0 (half-open start inclusive)
    let e_start = evaluate_schedule_at(&sched, &local_dt(2026, 12, 7, 8, 0, 0));
    assert_eq!(e_start.rule_index, Some(0));
    assert!(!e_start.in_silent_window);

    // Mon 18:00:00 -> NOT rule 0 (half-open end exclusive), NOT 22:00-06:00, NOT sat-sun -> silent window!
    let e_silent = evaluate_schedule_at(&sched, &local_dt(2026, 12, 7, 18, 0, 0));
    assert_eq!(e_silent.rule_index, None);
    assert!(e_silent.in_silent_window);

    // Mon 23:30:00 and Tue 05:59:00 -> rule 1 (cross-midnight 22:00-06:00)
    assert_eq!(
        evaluate_schedule_at(&sched, &local_dt(2026, 12, 7, 23, 30, 0)).rule_index,
        Some(1)
    );
    assert_eq!(
        evaluate_schedule_at(&sched, &local_dt(2026, 12, 8, 5, 59, 0)).rule_index,
        Some(1)
    );
    // Tue 06:00:00 -> silent (end of cross-midnight window is exclusive)
    assert!(evaluate_schedule_at(&sched, &local_dt(2026, 12, 8, 6, 0, 0)).in_silent_window);

    // Sat 11:00:00 -> rule 2 (sat-sun wraparound)
    assert_eq!(
        evaluate_schedule_at(&sched, &local_dt(2026, 12, 12, 11, 0, 0)).rule_index,
        Some(2)
    );

    // Shallow input merge: rule 1 overrides max_age_minutes while keeping group
    let merged_r1 = effective_rule_input(&sched, 1);
    assert_eq!(merged_r1["group"], "support");
    assert_eq!(merged_r1["max_age_minutes"], 10);

    // 3. preview_next_fires across rule transitions (shared clock)
    let tiered = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        cron: None,
        every: None,
        enabled: true,
        input: json!({}),
        rules: Some(vec![
            ScheduleRuleSpec {
                days: vec![],
                window: Some("08:00-18:00".to_string()),
                every: Some("every 10s".to_string()),
                cron: None,
                input: None,
            },
            ScheduleRuleSpec {
                days: vec![],
                window: None,
                every: Some("every 5m".to_string()),
                cron: None,
                input: None,
            },
        ]),
        ..Default::default()
    }))
    .unwrap();

    // 17:59:45 -> fire 0 at 17:59:55 (rule 0), fire 1 at 18:04:55 (rule 1, 5m after 17:59:55!)
    let fires_eve = preview_next_fires(&tiered, &local_dt(2026, 12, 7, 17, 59, 45), 2);
    assert_eq!(fires_eve.len(), 2);
    assert_eq!(fires_eve[0].rule_index, 0);
    assert_eq!(
        fires_eve[0].fire_at,
        local_dt(2026, 12, 7, 17, 59, 55)
            .with_timezone(&chrono::Utc)
            .to_rfc3339()
    );
    assert_eq!(fires_eve[1].rule_index, 1);
    assert_eq!(
        fires_eve[1].fire_at,
        local_dt(2026, 12, 7, 18, 4, 55)
            .with_timezone(&chrono::Utc)
            .to_rfc3339()
    );

    // 07:59:00 -> entering 08:00 fast window fires immediately at 08:00:00 (rule 0), then 08:00:10
    let fires_morn = preview_next_fires(&tiered, &local_dt(2026, 12, 7, 7, 59, 0), 2);
    assert_eq!(fires_morn.len(), 2);
    assert_eq!(fires_morn[0].rule_index, 0);
    assert_eq!(
        fires_morn[0].fire_at,
        local_dt(2026, 12, 7, 8, 0, 0)
            .with_timezone(&chrono::Utc)
            .to_rfc3339()
    );
    assert_eq!(
        fires_morn[1].fire_at,
        local_dt(2026, 12, 7, 8, 0, 10)
            .with_timezone(&chrono::Utc)
            .to_rfc3339()
    );

    // 4. schedules.yaml multi-rule job roundtrip alongside shorthand job
    let yaml = r#"jobs:
  - id: tiered_gitpull
    schedule:
      rules:
        - days: ["mon-fri"]
          window: "08:00-18:00"
          every: "10s"
        - every: "5m"
    target: bash
    command: "echo pull"
  - id: legacy_job
    schedule: "every 15m"
    target: bash
    command: "echo legacy"
"#;
    let parsed_file = parse_schedules_yaml(yaml, "config/schedules.yaml").unwrap();
    assert_eq!(parsed_file.jobs.len(), 2);
    let dumped = serialize_schedules_yaml(&parsed_file).unwrap();
    let reparsed = parse_schedules_yaml(&dumped, "config/schedules.yaml").unwrap();
    assert_eq!(reparsed.jobs.len(), 2);
    let norm = parse_schedule(&reparsed.jobs[0].schedule).unwrap();
    assert_eq!(norm.rules.len(), 2);
    assert_eq!(norm.rules[0].window.as_deref(), Some("08:00-18:00"));

    // 5. Minimum interval boundary: 5s allowed, 4s rejected
    let ok_5s = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        every: Some("every 5s".to_string()),
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(ok_5s.rules[0].every.as_deref(), Some("every 5s"));

    let ok_5s_rule = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        rules: Some(vec![ScheduleRuleSpec {
            days: vec![],
            window: None,
            every: Some("5s".to_string()),
            cron: None,
            input: None,
        }]),
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(ok_5s_rule.rules[0].every.as_deref(), Some("5s"));

    let err_4s = parse_schedule(&WorkflowScheduleInput::Detailed(WorkflowScheduleSpec {
        every: Some("4s".to_string()),
        ..Default::default()
    }))
    .unwrap_err();
    assert!(
        err_4s.contains("minimum is 5s"),
        "expected minimum is 5s error, got: {err_4s}"
    );
}

#[tokio::test]
async fn workflow_timeout_validation_and_enforcement() {
    use marklet_core::config::models::load_models_for_workspace;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::load_tools_file;
    use marklet_core::config::workflow::{parse_workflow_timeout, DiagnosticSeverity};
    use std::time::Instant;

    // 1. Valid parsing
    assert_eq!(parse_workflow_timeout("5m").unwrap(), ("5m".to_string(), 300));
    assert_eq!(parse_workflow_timeout("90s").unwrap(), ("90s".to_string(), 90));
    assert_eq!(parse_workflow_timeout("2H").unwrap(), ("2h".to_string(), 7200));

    // 2. Invalid diagnostics (`INVALID_TIMEOUT`)
    for bad in ["5s", "48h", "abc"] {
        let md = format!(
            "---\nname: bad_timeout\nmodel: mock-smart\ntimeout: \"{bad}\"\nsteps:\n  - id: done\n    type: end\n---\n"
        );
        let parsed = parse_workflow_markdown(&md).unwrap();
        assert!(parsed.timeout_secs.is_none());
        let diags = WorkspaceSnapshot::in_memory().check_workflow(&parsed);
        assert!(
            diags
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error && d.code == "INVALID_TIMEOUT"),
            "expected INVALID_TIMEOUT for `{bad}`, got: {diags:?}"
        );
    }

    // 3. Live enforcement on a slow bash `sleep 5` tool interrupted at 1s
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("timeout_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: slow_sleep
    type: bash
    description: Sleep for 5 seconds
    command: "/bin/sleep"
    args: ["5"]
    timeout_ms: 15000
    parameters:
      type: object
      properties: {}
      additionalProperties: false
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "timeout_ws".to_string(),
        name: "Timeout WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-02T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut wf = parse_workflow_markdown(
        r#"---
name: slow_wf
model: mock-smart
timeout: "10s"
steps:
  - id: wait_step
    type: tool
    tool: slow_sleep
    terminal: true
---
"#,
    )
    .unwrap();
    assert_eq!(wf.timeout.as_deref(), Some("10s"));
    assert_eq!(wf.timeout_secs, Some(10));

    // Shorten to 1s for fast deterministic enforcement test
    wf.timeout = Some("1s".to_string());
    wf.timeout_secs = Some(1);

    let t0 = Instant::now();
    let run = {
        let __trace_id: String = "trace_timeout_1".to_string();
        let __session_id: String = "sess_timeout_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    let elapsed = t0.elapsed();

    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "expected workflow timeout to interrupt within <3s, took {elapsed:?}"
    );
    assert_eq!(run.status, RunStatus::Failed);
    assert!(
        run.error
            .as_deref()
            .unwrap_or("")
            .contains("Workflow timed out"),
        "expected timeout error, got: {:?}",
        run.error
    );
    let detail = store.get_run_detail("trace_timeout_1").await.unwrap().unwrap();
    assert_eq!(detail.run.status, RunStatus::Failed);
    assert_eq!(detail.steps.len(), 1);
    assert_eq!(detail.steps[0].status, RunStatus::Failed);
}

#[tokio::test]
async fn phase0_step_modifier_retry_on_error_and_meta() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("retry_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();

    // Script succeeds only on 2nd attempt via counter file
    std::fs::write(
        ws_dir.join("scripts/flaky.sh"),
        r#"#!/bin/sh
mode="$1"
count_file="$(dirname "$0")/count.txt"
c=0
if [ -f "$count_file" ]; then
  c=$(cat "$count_file")
fi
c=$((c + 1))
printf "%s" "$c" > "$count_file"
if [ "$mode" = "always_fail" ]; then
  echo "boom attempt $c" >&2
  exit 2
fi
if [ "$c" -lt 2 ]; then
  echo "transient $c" >&2
  exit 1
fi
echo '{"ok":true,"attempt":2}'
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            ws_dir.join("scripts/flaky.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: flaky_tool
    type: bash
    description: Fails transiently then recovers
    command: "/bin/sh"
    args: ["./scripts/flaky.sh", "{{mode}}"]
    parameters:
      type: object
      properties:
        mode: { type: string }
      required: ["mode"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "retry_ws".to_string(),
        name: "Retry WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // 1. Retry succeeds on attempt 2; steps.x.meta.attempts == 2 and steps.x.error == ""
    let wf_pass = parse_workflow_markdown(
        r#"---
name: retry_recover_wf
model: mock-smart
steps:
  - id: call_flaky
    type: tool
    tool: flaky_tool
    args:
      mode: recover_on_2
    retry:
      max_attempts: 3
      backoff: "10ms"
  - id: report
    type: end
---

## report
attempts={{steps.call_flaky.meta.attempts}};err=[{{steps.call_flaky.error}}];ok={{steps.call_flaky.output.ok}}
"#,
    )
    .unwrap();

    let run1 = {
        let __trace_id: String = "trc_retry_pass".to_string();
        let __session_id: String = "sess_retry_pass".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_pass;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed);
    assert_eq!(
        run1.final_output.as_deref(),
        Some("attempts=2;err=[];ok=true")
    );
    let detail1 = store.get_run_detail("trc_retry_pass").await.unwrap().unwrap();
    assert_eq!(detail1.steps[0].attempts, 2);

    // 2. Retry exhausted routes to `on_error`, skips `set_state` on failed step
    let wf_fail = parse_workflow_markdown(
        r#"---
name: retry_on_error_wf
model: mock-smart
steps:
  - id: always_bad
    type: tool
    tool: flaky_tool
    args:
      mode: always_fail
    retry: 2
    on_error: recover
    set_state:
      should_not_exist: "yes"
    next: skipped_next
  - id: skipped_next
    type: end
  - id: recover
    type: end
---

## skipped_next
UNREACHABLE

## recover
failed_status={{steps.always_bad.meta.status}};attempts={{steps.always_bad.meta.attempts}};state=[{{state.should_not_exist?}}];has_err={{steps.always_bad.error}}
"#,
    )
    .unwrap();
    // Use faster retry backoff via override
    let mut wf_fail = wf_fail;
    wf_fail.steps[0].retry.as_mut().unwrap().backoff = "5ms".to_string();

    let run2 = {
        let __trace_id: String = "trc_retry_err".to_string();
        let __session_id: String = "sess_retry_err".to_string();
        let __workspace = ws;
        let __workflow = wf_fail;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed);
    assert!(run2.error.is_none());
    let out2 = run2.final_output.unwrap_or_default();
    assert!(out2.contains("failed_status=failed"), "got: {out2}");
    assert!(out2.contains("attempts=2"), "got: {out2}");
    assert!(out2.contains("state=[]"), "got: {out2}");
    assert!(out2.contains("boom attempt"), "got: {out2}");

    let detail2 = store.get_run_detail("trc_retry_err").await.unwrap().unwrap();
    assert_eq!(detail2.steps.len(), 2);
    assert_eq!(detail2.steps[0].step_id, "always_bad");
    assert_eq!(detail2.steps[0].status, RunStatus::Failed);
    assert_eq!(detail2.steps[0].attempts, 2);
    assert_eq!(detail2.steps[1].step_id, "recover");
    assert_eq!(detail2.steps[1].status, RunStatus::Completed);
}

#[tokio::test]
async fn phase0_per_attempt_timeout_and_retry() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("step_timeout_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();

    std::fs::write(
        ws_dir.join("scripts/slow_then_fast.sh"),
        r#"#!/bin/sh
count_file="$(dirname "$0")/count.txt"
c=0
if [ -f "$count_file" ]; then
  c=$(cat "$count_file")
fi
c=$((c + 1))
printf "%s" "$c" > "$count_file"
if [ "$c" -eq 1 ]; then
  sleep 0.5
fi
echo '{"recovered":true}'
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: slow_then_fast
    type: bash
    description: Times out on first attempt then succeeds
    command: "/bin/sh"
    args: ["./scripts/slow_then_fast.sh"]
    timeout_ms: 5000
    parameters:
      type: object
      properties: {}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "step_timeout_ws".to_string(),
        name: "Step Timeout WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let wf = parse_workflow_markdown(
        r#"---
name: step_timeout_retry_wf
model: mock-smart
steps:
  - id: run_fast
    type: tool
    tool: slow_then_fast
    timeout: "120ms"
    retry:
      max_attempts: 2
      backoff: "10ms"
    terminal: true
---
"#,
    )
    .unwrap();

    let _ = marklet_core::shell_env::effective_path();

    let run = {
        let __trace_id: String = "trc_step_to".to_string();
        let __session_id: String = "sess_step_to".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
    let detail = store.get_run_detail("trc_step_to").await.unwrap().unwrap();
    assert_eq!(detail.steps[0].attempts, 2);
}

#[tokio::test]
async fn phase0_rejected_and_cancelled_never_retried_or_on_error() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("abort_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: gated_echo
    type: bash
    description: Requires approval
    command: "/bin/echo"
    args: ["ok"]
    require_approval: true
    parameters:
      type: object
      properties: {}
  - name: long_sleep
    type: bash
    description: Sleeps
    command: "/bin/sleep"
    args: ["5"]
    parameters:
      type: object
      properties: {}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "abort_ws".to_string(),
        name: "Abort WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let broker_bg = broker.clone();
    let rejecter = tokio::spawn(async move {
        while let Ok(ev) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                let _ = broker_bg
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("no".to_string()),
                            decided_by: "reviewer".to_string(),
                            edited_args: None,
                        },
                    )
                    .await;
                break;
            }
        }
    });

    let wf_reject = parse_workflow_markdown(
        r#"---
name: reject_no_retry
model: mock-smart
steps:
  - id: dangerous
    type: tool
    tool: gated_echo
    retry:
      max_attempts: 3
      backoff: "5ms"
    on_error: recover
  - id: recover
    type: end
---

## recover
RECOVERED
"#,
    )
    .unwrap();

    let run_rej = {
        let __trace_id: String = "trc_rej_abort".to_string();
        let __session_id: String = "sess_rej_abort".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_reject;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    rejecter.await.unwrap();
    assert_eq!(run_rej.status, RunStatus::Rejected);
    let det_rej = store.get_run_detail("trc_rej_abort").await.unwrap().unwrap();
    assert_eq!(det_rej.steps.len(), 1);
    assert_eq!(det_rej.steps[0].attempts, 1);

    // Cancel token while sleeping: never retried, never routed to on_error
    let wf_cancel = parse_workflow_markdown(
        r#"---
name: cancel_no_retry
model: mock-smart
steps:
  - id: nap
    type: tool
    tool: long_sleep
    retry:
      max_attempts: 3
      backoff: "5ms"
    on_error: recover
  - id: recover
    type: end
---

## recover
RECOVERED
"#,
    )
    .unwrap();
    let cancel_token = tokio_util::sync::CancellationToken::new();
    let cancel_clone = cancel_token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        cancel_clone.cancel();
    });

    let run_can = {
        let __trace_id: String = "trc_can_abort".to_string();
        let __session_id: String = "sess_can_abort".to_string();
        let __workspace = ws;
        let __workflow = wf_cancel;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = Some(cancel_token);
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_can.status, RunStatus::Cancelled);
    let det_can = store.get_run_detail("trc_can_abort").await.unwrap().unwrap();
    assert_eq!(det_can.steps.len(), 1);
    assert_eq!(det_can.steps[0].attempts, 1);
}

#[tokio::test]
async fn phase0_foreach_on_llm_and_item_vs_step_failure() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("fanout_p0_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: fail_on_bad
    type: bash
    description: Succeeds unless val is bad
    command: "/bin/sh"
    args: ["-c", "if [ \"$1\" = \"bad\" ]; then echo bad_item >&2; exit 1; else echo \"ok:$1\"; fi", "--", "{{val}}"]
    parameters:
      type: object
      properties:
        val: { type: string }
      required: ["val"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "fanout_p0_ws".to_string(),
        name: "Fanout P0 WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // 1. foreach on llm step + foreach on tool where 1 item fails (does not fail step / trigger on_error)
    let wf = parse_workflow_markdown(
        r#"---
name: fanout_llm_and_item_fail
model: mock-smart
steps:
  - id: summarize_items
    type: llm
    foreach: "{{input.items}}"
    item_var: item
  - id: check_items
    type: tool
    foreach: "{{input.items}}"
    item_var: val
    tool: fail_on_bad
    args:
      val: "{{val}}"
    on_error: recover
  - id: route
    type: branch
    on: "{{steps.check_items.output.failed}}"
    cases:
      "1": partial
      default: all_ok
  - id: partial
    type: end
  - id: all_ok
    type: end
  - id: recover
    type: end
---

## summarize_items
Summarize item #{{item_index}}: {{item}}

## partial
llm_processed={{steps.summarize_items.output.processed}};tool_failed={{steps.check_items.output.failed}}

## all_ok
ALL_OK

## recover
SHOULD_NOT_RUN
"#,
    )
    .unwrap();

    let run1 = {
        let __trace_id: String = "trc_fan_p0".to_string();
        let __session_id: String = "sess_fan_p0".to_string();
        let __workspace = ws.clone();
        let __workflow = wf;
        let __input = json!({ "items": ["good", "bad"] });
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed);
    assert_eq!(
        run1.final_output.as_deref(),
        Some("llm_processed=2;tool_failed=1")
    );

    // 2. Non-list foreach triggers step-level failure `foreach_not_list:` -> `on_error`
    let wf_non_list = parse_workflow_markdown(
        r#"---
name: foreach_scalar_err
model: mock-smart
steps:
  - id: bad_fan
    type: llm
    foreach: "{{input.scalar}}"
    on_error: recover
  - id: recover
    type: end
---

## bad_fan
{{item}}

## recover
err={{steps.bad_fan.error}}
"#,
    )
    .unwrap();
    let run2 = {
        let __trace_id: String = "trc_nonlist".to_string();
        let __session_id: String = "sess_nonlist".to_string();
        let __workspace = ws;
        let __workflow = wf_non_list;
        let __input = json!({ "scalar": "abc" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed);
    assert!(
        run2.final_output
            .as_deref()
            .unwrap_or("")
            .contains("foreach_not_list:"),
        "got: {:?}",
        run2.final_output
    );
}

#[test]
fn phase0_commit1_static_validation_codes() {
    let mut reg_tools = HashSet::new();
    reg_tools.insert("safe_tool".to_string());
    reg_tools.insert("gated_tool".to_string());
    let mut approval_tools = HashSet::new();
    approval_tools.insert("gated_tool".to_string());
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());

    let wf = parse_workflow_markdown(
        r#"---
name: p0_invalid_matrix
model: mock-smart
steps:
  - id: act_tool
    type: tool
    tool: gated_tool
    retry: 2
    concurrency: 2
    parallel: grp
    timeout: "10ms"
    on_error: missing_step
    foreach: "not_a_list"
    model: mock-smart
  - id: ctrl_branch
    type: branch
    on: "x"
    cases:
      default: ctrl_end
    retry: 2
    next: ctrl_end
    terminal: true
    args: { a: 1 }
  - id: act_retry_bad
    type: tool
    tool: safe_tool
    retry:
      max_attempts: 99
      backoff: "bad"
  - id: ctrl_end
    type: end
    terminal: true
    tools: ["safe_tool"]
---

## act_tool
Should not allow prompt section on tool step
"#,
    )
    .unwrap();

    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_approval_tools(approval_tools)
        .with_models(reg_models)
        .check_workflow(&wf);

    let has = |code: &str, sev: DiagnosticSeverity| {
        diags.iter().any(|d| d.code == code && d.severity == sev)
    };
    assert!(has("STEP_FIELD_NOT_ALLOWED", DiagnosticSeverity::Error), "{diags:?}");
    assert!(!has("NOT_YET_SUPPORTED", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_GROUP_SINGLE_MEMBER", DiagnosticSeverity::Warning), "{diags:?}");
    assert!(has("INVALID_STEP_TIMEOUT", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("UNKNOWN_ON_ERROR_TARGET", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("FOREACH_NOT_LIST", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("INVALID_RETRY", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("RETRY_REQUESTS_APPROVAL_AGAIN", DiagnosticSeverity::Warning), "{diags:?}");
}

#[tokio::test]
async fn phase0_child_output_schema_violation_and_unwrapped_meta() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("p0_contracts_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: emit_json
    type: bash
    description: Echo JSON payload
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{payload}}"]
    parameters:
      type: object
      properties:
        payload: { type: string }
      required: ["payload"]
"#,
    )
    .unwrap();

    // Child workflow with strict output_schema
    std::fs::write(
        ws_dir.join("workflows/strict_child.md"),
        r#"---
name: strict_child
model: mock-smart
output_schema:
  type: object
  properties:
    answer: { type: string }
  required: ["answer"]
  additionalProperties: false
steps:
  - id: emit
    type: tool
    tool: emit_json
    args:
      payload: "{{input.payload}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "p0_contracts_ws".to_string(),
        name: "Contracts WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let wf_parent = parse_workflow_markdown(
        r#"---
name: parent_contract
model: mock-smart
output_schema:
  type: object
  properties:
    wrapped_answer: { type: string }
    child_status: { type: string }
  required: ["wrapped_answer", "child_status"]
steps:
  - id: child
    type: workflow
    workflow: strict_child
    args:
      payload: "{{input.payload}}"
    on_error: fallback
  - id: format_ok
    type: end
  - id: fallback
    type: end
---

## format_ok
{"wrapped_answer": "{{steps.child.output.answer}}", "child_status": "{{steps.child.meta.status}}", "has_trace": "{{steps.child.meta.trace_id}}"}

## fallback
{"wrapped_answer": "fallback:{{steps.child.error}}", "child_status": "{{steps.child.meta.status}}"}
"#,
    )
    .unwrap();

    // 1. Valid child output unwraps cleanly into steps.child.output.answer & steps.child.meta.*
    let run_ok = {
        let __trace_id: String = "trc_contract_ok".to_string();
        let __session_id: String = "sess_contract_ok".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_parent.clone();
        let __input = json!({ "payload": r#"{"answer":"ok"}"# });
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_ok.status, RunStatus::Completed, "err: {:?}", run_ok.error);
    let out_val: serde_json::Value =
        serde_json::from_str(run_ok.final_output.as_deref().unwrap()).unwrap();
    assert_eq!(out_val["wrapped_answer"], "ok");
    assert_eq!(out_val["child_status"], "completed");
    assert!(out_val["has_trace"].as_str().unwrap().starts_with("trc_"));

    // 2. Invalid child output fails child with output_schema_violation and routes parent on_error
    let run_fallback = {
        let __trace_id: String = "trc_contract_fb".to_string();
        let __session_id: String = "sess_contract_fb".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_parent;
        let __input = json!({ "payload": "not valid json" });
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_fallback.status, RunStatus::Completed);
    let fb_val: serde_json::Value =
        serde_json::from_str(run_fallback.final_output.as_deref().unwrap()).unwrap();
    assert!(
        fb_val["wrapped_answer"]
            .as_str()
            .unwrap()
            .contains("output_schema_violation"),
        "got: {fb_val:?}"
    );
    assert_eq!(fb_val["child_status"], "failed");

    // 3. Direct workflow output_schema mismatch fails the run itself
    let strict_child_wf =
        parse_workflow_markdown(&std::fs::read_to_string(ws_dir.join("workflows/strict_child.md")).unwrap())
            .unwrap();
    let run_child_bad = {
        let __trace_id: String = "trc_child_bad".to_string();
        let __session_id: String = "sess_child_bad".to_string();
        let __workspace = ws;
        let __workflow = strict_child_wf;
        let __input = json!({ "payload": r#"{"wrong":123}"# });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_child_bad.status, RunStatus::Failed);
    assert!(
        run_child_bad
            .error
            .as_deref()
            .unwrap_or("")
            .starts_with("output_schema_violation:"),
        "got: {:?}",
        run_child_bad.error
    );
}

#[tokio::test]
async fn phase0_tool_case_map_dispatch_and_fanout_workflow_meta() {
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("casemap_ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: tool_a
    type: bash
    description: Tool A
    command: "/bin/sh"
    args: ["-c", "echo from_a:{{v}}"]
    parameters:
      type: object
      properties:
        v: { type: string }
  - name: tool_b
    type: bash
    description: Tool B
    command: "/bin/sh"
    args: ["-c", "echo from_b:{{v}}"]
    parameters:
      type: object
      properties:
        v: { type: string }
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/mini_child.md"),
        r#"---
name: mini_child
model: mock-smart
steps:
  - id: run
    type: end
---

## run
{"v": "{{input.v}}"}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "casemap_ws".to_string(),
        name: "CaseMap WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-03T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let wf = parse_workflow_markdown(
        r#"---
name: tool_casemap_and_fanout
model: mock-smart
steps:
  - id: dispatch_tool
    type: tool
    on: "{{input.ch}}"
    cases:
      a: tool_a
      default: tool_b
    args:
      v: "{{input.ch}}"
  - id: fan_wf
    type: workflow
    foreach: '["x", "y"]'
    item_var: elem
    workflow: mini_child
    args:
      v: "{{elem}}"
  - id: done
    type: end
---

## done
{{steps.dispatch_tool.output}}
"#,
    )
    .unwrap();

    let run = {
        let __trace_id: String = "trc_cm_1".to_string();
        let __session_id: String = "sess_cm_1".to_string();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({ "ch": "a" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
    assert_eq!(run.final_output.as_deref(), Some("from_a:a"));

    let detail = store.get_run_detail("trc_cm_1").await.unwrap().unwrap();
    let bd = detail.steps[0].branch_decision.as_ref().unwrap();
    assert_eq!(bd.on_value, "a");
    assert_eq!(bd.matched_case, "a");
    assert_eq!(bd.target_step_id, "tool_a");

    // Fan-out workflow item uses unwrapped output & `meta`
    let fan_json = detail.steps[1].output_json.as_ref().unwrap();
    let item0 = &fan_json["items"][0];
    assert!(item0.get("workflow").is_none());
    assert!(item0.get("trace_id").is_none());
    assert_eq!(item0["meta"]["workflow"], "mini_child");
    assert_eq!(item0["meta"]["status"], "completed");
    assert_eq!(item0["meta"]["attempts"], 1);
    assert_eq!(item0["output"]["v"], "x");
}

#[test]
fn phase0_commit2_legacy_and_cross_workflow_diagnostics() {
    use std::collections::HashMap;

    let mut reg_tools = HashSet::new();
    reg_tools.insert("safe_tool".to_string());
    let mut avail_wfs = HashSet::new();
    avail_wfs.insert("callee_wf".to_string());
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());

    let callee = parse_workflow_markdown(
        r#"---
name: callee_wf
model: mock-smart
input_schema:
  type: object
  properties:
    query: { type: string }
  required: ["query"]
  additionalProperties: false
output_schema:
  type: object
  properties:
    result: { type: string }
  required: ["result"]
steps:
  - id: ask
    type: llm
    output_schema:
      type: object
      properties:
        result: { type: string }
      required: ["result"]
    terminal: true
---

## ask
{{input.query}}
"#,
    )
    .unwrap();
    let mut contracts = HashMap::new();
    contracts.insert("callee_wf".to_string(), callee);

    // 1. Legacy syntax + ambiguous/missing Case Map + cross-workflow errors/warnings
    let caller = parse_workflow_markdown(
        r#"---
name: legacy_and_cross
model: mock-smart
output_schema:
  type: object
  properties:
    must_have: { type: string }
  required: ["must_have"]
steps:
  - id: old_wf
    type: workflow
    workflow_on: "{{input.x?}}"
    workflow_cases:
      a: callee_wf
  - id: bad_tool
    type: tool
    tool: safe_tool
    on: "x"
    cases:
      x: safe_tool
  - id: missing_tool
    type: tool
  - id: bad_casemap
    type: tool
    cases:
      only: safe_tool
  - id: call_contract
    type: workflow
    workflow: callee_wf
    args:
      wrong_key: "abc"
    terminal: true
---
"#,
    )
    .unwrap();

    let caller_with_ref = parse_workflow_markdown(
        &format!(
            "{}\n",
            caller.raw_markdown.replace(
                "wrong_key: \"abc\"",
                "wrong_key: \"{{steps.call_contract.output.output}} {{steps.call_contract.output.nonexistent}}\""
            )
        ),
    )
    .unwrap();

    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .with_workflow_names(avail_wfs)
        .with_workflow_contracts(contracts)
        .check_workflow(&caller_with_ref);

    let has = |code: &str, sev: DiagnosticSeverity| {
        diags.iter().any(|d| d.code == code && d.severity == sev)
    };
    assert!(has("LEGACY_WORKFLOW_CASE_MAP", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("LEGACY_SUBWORKFLOW_OUTPUT_PATH", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("AMBIGUOUS_TOOL_TARGET", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("MISSING_TOOL_TARGET", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("MISSING_CASE_ON", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("MISSING_CASE_DEFAULT", DiagnosticSeverity::Warning), "{diags:?}");
    assert!(has("MISSING_SUBWORKFLOW_ARG", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("UNKNOWN_SUBWORKFLOW_ARG", DiagnosticSeverity::Warning), "{diags:?}");
    assert!(has("UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD", DiagnosticSeverity::Warning), "{diags:?}");
    assert!(has("OUTPUT_SCHEMA_MISSING_REQUIRED", DiagnosticSeverity::Error), "{diags:?}");

    // 2. Invalid output_schema and unverified terminal step
    let bad_schema_wf = parse_workflow_markdown(
        r#"---
name: bad_out_schema
model: mock-smart
output_schema:
  type: 12345
steps:
  - id: done
    type: end
---
"#,
    )
    .unwrap();
    let d_bad = WorkspaceSnapshot::in_memory().check_workflow(&bad_schema_wf);
    assert!(d_bad.iter().any(|d| d.code == "INVALID_OUTPUT_SCHEMA"), "{d_bad:?}");

    let unverified_wf = parse_workflow_markdown(
        r#"---
name: unverified_out
model: mock-smart
output_schema:
  type: object
  required: ["x"]
steps:
  - id: done
    type: end
---
"#,
    )
    .unwrap();
    let d_unv = WorkspaceSnapshot::in_memory().check_workflow(&unverified_wf);
    assert!(
        d_unv
            .iter()
            .any(|d| d.code == "OUTPUT_SCHEMA_UNVERIFIED" && d.severity == DiagnosticSeverity::Warning),
        "{d_unv:?}"
    );
}

#[tokio::test]
async fn workspace_default_model_resolution_and_static_checks() {
    use marklet_core::config::models::{builtin_mock_model, load_default_model_for_workspace};

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        "default: mock-smart\nmodels: {}\n",
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        "tools:\n  - name: echo_ok\n    type: bash\n    description: \"Echo ok\"\n    command: echo\n    args: [\"ok\"]\n",
    )
    .unwrap();

    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let default_model = load_default_model_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    assert_eq!(default_model.as_deref(), Some("mock-smart"));

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    let reg_tools = registry.registered_names().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();

    // (1) Workflow omitting `model` resolves workspace default (`mock-smart`) and records `step.model`
    let llm_no_model = parse_workflow_markdown(
        r#"---
name: inherit_default
steps:
  - id: ask
    type: llm
    terminal: true
---

## ask
Hello {{input.name}}
"#,
    )
    .unwrap();
    let mut snap_d1 = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools.iter().cloned())
        .with_models(reg_models.iter().cloned());
    if let Some(dm) = default_model.as_deref() {
        snap_d1 = snap_d1.with_default_model(dm);
    }
    let d1 = snap_d1.check_workflow(&llm_no_model);
    assert!(
        d1.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected errors: {d1:?}"
    );

    let db_path = home.path().join("default_model.db");
    let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_def".to_string(),
        name: "ws_def".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mut run_models = models.clone();
    run_models.insert("mock-smart".to_string(), builtin_mock_model());
    let run = {
        let __trace_id: String = "trc_default_model".to_string();
        let __session_id: String = "sess_default_model".to_string();
        let __workspace = ws.clone();
        let __workflow = llm_no_model.clone();
        let __input = json!({ "name": "world" });
        let __source: String = "test".to_string();
        let __models = run_models;
        let __default_model = default_model.clone();
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
    let det = store.get_run_detail(&run.trace_id).await.unwrap().unwrap();
    assert_eq!(det.steps[0].model.as_deref(), Some("mock-smart"));

    // (2) Workspace default pointing to missing model -> UNKNOWN_DEFAULT_MODEL
    let d2 = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools.iter().cloned())
        .with_models(reg_models.iter().cloned())
        .with_default_model("missing")
        .check_workflow(&llm_no_model);
    assert!(
        d2.iter().any(|d| d.code == "UNKNOWN_DEFAULT_MODEL" && d.severity == DiagnosticSeverity::Error),
        "{d2:?}"
    );

    // (3) No default + no workflow model -> NO_MODEL_RESOLVED on llm, tool-only workflow passes cleanly
    let d3 = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools.iter().cloned())
        .with_models(reg_models.iter().cloned())
        .check_workflow(&llm_no_model);
    assert!(
        d3.iter().any(|d| d.code == "NO_MODEL_RESOLVED" && d.severity == DiagnosticSeverity::Error),
        "{d3:?}"
    );

    let tool_only = parse_workflow_markdown(
        r#"---
name: tool_only
steps:
  - id: ping
    type: tool
    tool: echo_ok
    args: {}
    terminal: true
---
"#,
    )
    .unwrap();
    let d4 = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .check_workflow(&tool_only);
    assert!(
        d4.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "tool-only workflow should not require a model: {d4:?}"
    );
}

#[tokio::test]
async fn single_prompt_workflow_parsing_and_execution() {
    use marklet_core::config::workflow::StepType;

    let raw = r#"---
name: quick_topic
description: Minimal single prompt workflow
---

Explain {{input.topic}} in three bullet points.
"#;
    let parsed = parse_workflow_markdown(raw).expect("single-prompt workflow parses");
    assert!(parsed.is_single_prompt);
    assert!(parsed.model.is_none());
    assert_eq!(parsed.steps.len(), 1);
    assert_eq!(parsed.steps[0].id, "main");
    assert_eq!(parsed.steps[0].step_type, StepType::Llm);
    assert!(parsed.steps[0].terminal);
    assert_eq!(
        parsed.prompts.get("main").map(|p| p.template.as_str()),
        Some("Explain {{input.topic}} in three bullet points.")
    );

    let inferred = infer_input_fields(&parsed);
    assert_eq!(inferred.len(), 1);
    assert_eq!(inferred[0].name, "topic");

    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .with_default_model("mock-smart")
        .check_workflow(&parsed);
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "unexpected diagnostics: {diags:?}"
    );

    // Invalid empty/heading combinations keep EMPTY_STEPS
    let with_heading = parse_workflow_markdown("---\nname: bad_sp\n---\n\n## main\nHello\n").unwrap();
    assert!(!with_heading.is_single_prompt);
    assert!(WorkspaceSnapshot::in_memory()
        .check_workflow(&with_heading)
        .iter()
        .any(|d| d.code == "EMPTY_STEPS"));

    let blank_body = parse_workflow_markdown("---\nname: blank_sp\n---\n\n   \n").unwrap();
    assert!(!blank_body.is_single_prompt);
    assert!(WorkspaceSnapshot::in_memory()
        .check_workflow(&blank_body)
        .iter()
        .any(|d| d.code == "EMPTY_STEPS"));

    // Execute synthesized single-prompt workflow
    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    let db_path = home.path().join("sp.db");
    let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_sp".to_string(),
        name: "ws_sp".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let mut models = BTreeMap::new();
    models.insert(
        "mock-smart".to_string(),
        marklet_core::config::models::builtin_mock_model(),
    );

    let run = {
        let __trace_id: String = "trc_sp_1".to_string();
        let __session_id: String = "sess_sp_1".to_string();
        let __workspace = ws;
        let __workflow = parsed;
        let __input = json!({ "topic": "Ownership in Rust" });
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
    let detail = store.get_run_detail(&run.trace_id).await.unwrap().unwrap();
    assert_eq!(detail.steps.len(), 1);
    assert_eq!(detail.steps[0].step_id, "main");
    assert_eq!(detail.steps[0].model.as_deref(), Some("mock-smart"));
}

#[tokio::test]
async fn tool_parameter_inference_optional_and_placeholder_warnings() {
    use marklet_core::config::tools::{
        parse_tools_yaml, validate_tools_diagnostics, ToolsYamlFile,
    };

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();

    // 1. Bash tool omitting `parameters`: infer required `limit` and optional `repo?`
    let tools_yaml = r#"
tools:
  - name: git_log_sim
    type: bash
    description: "Simulate log flags"
    command: "/bin/echo"
    args: ["--limit", "{{limit}}", "{{repo?}}"]
  - name: http_hook
    type: http
    description: "HTTP placeholders"
    url: "https://example.com/{{tenant}}/items/{{item?}}"
    headers:
      X-Trace: "{{trace_id?}}"
    body:
      nested:
        tags: ["{{item}}", "{{opt?}}"]
  - name: ts_any
    type: ts
    description: "TS without explicit params"
    code: "export default async function(input) { return input; }"
  - name: mismatch_tool
    type: bash
    description: "Explicit params missing extra placeholder"
    command: "/bin/echo"
    args: ["--known", "{{known}}", "--extra", "{{extra}}"]
    parameters:
      type: object
      properties:
        known: { type: integer }
      required: ["known"]
      additionalProperties: false
"#;
    let parsed: ToolsYamlFile = parse_tools_yaml(tools_yaml, "tools.yaml").unwrap();

    let git_tool = parsed.tools.iter().find(|t| t.name == "git_log_sim").unwrap();
    assert!(git_tool.parameters.is_none());
    assert_eq!(
        git_tool.effective_parameters(),
        json!({
            "type": "object",
            "properties": {
                "limit": { "type": "string" },
                "repo": { "type": "string" }
            },
            "required": ["limit"],
            "additionalProperties": false
        })
    );

    // `item` appeared with `?` in url and without `?` in body -> required!
    let http_tool = parsed.tools.iter().find(|t| t.name == "http_hook").unwrap();
    let http_eff = http_tool.effective_parameters();
    let http_req: Vec<&str> = http_eff["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(http_req.contains(&"tenant"));
    assert!(http_req.contains(&"item"));
    assert!(!http_req.contains(&"trace_id"));
    assert!(!http_req.contains(&"opt"));

    // TypeScript tool without explicit `parameters` defaults to `{ type: "object" }`
    let ts_tool = parsed.tools.iter().find(|t| t.name == "ts_any").unwrap();
    assert_eq!(ts_tool.effective_parameters(), json!({ "type": "object" }));

    // Explicit `parameters` NOT merged, and missing `{{extra}}` emits PLACEHOLDER_NOT_IN_PARAMETERS
    let mismatch = parsed.tools.iter().find(|t| t.name == "mismatch_tool").unwrap();
    assert!(mismatch.effective_parameters()["properties"]
        .get("extra")
        .is_none());

    let diags = validate_tools_diagnostics(&parsed);
    assert!(
        diags.iter().any(|d| {
            d.tool_name == "mismatch_tool"
                && d.code == "PLACEHOLDER_NOT_IN_PARAMETERS"
                && d.severity == DiagnosticSeverity::Warning
                && d.message.contains("extra")
        }),
        "{diags:?}"
    );

    // Runtime execution with omitted optional `repo?` vs provided `repo`
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = ToolRegistry::standalone(ws_dir.clone());
    registry
        .reload(&ws_dir, &parsed, &resolver, &redactor)
        .await;

    let info = registry.get_tool_info("git_log_sim").await.unwrap();
    assert_eq!(info.parameters, git_tool.effective_parameters());

    let out_omitted = registry
        .execute("git_log_sim", &json!({ "limit": "5" }), &resolver, &redactor)
        .await;
    assert_eq!(out_omitted.into_tool_content(), "--limit 5");

    let out_with_opt = registry
        .execute(
            "git_log_sim",
            &json!({ "limit": "5", "repo": "marklet" }),
            &resolver,
            &redactor,
        )
        .await;
    assert_eq!(out_with_opt.into_tool_content(), "--limit 5 marklet");

    let missing_req = registry
        .execute("git_log_sim", &json!({ "repo": "marklet" }), &resolver, &redactor)
        .await;
    assert!(!missing_req.is_ok());
}

#[tokio::test]
async fn tool_output_schema_in_step_vs_llm_loop_and_static_checks() {
    use marklet_core::config::tools::{
        parse_tools_yaml, validate_tools_diagnostics, ToolsYamlFile,
    };

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();

    // Invalid output_schema static diagnostic
    let bad_tools: ToolsYamlFile = parse_tools_yaml(
        r#"
tools:
  - name: bad_out_tool
    type: bash
    description: "Invalid output_schema"
    command: "/bin/echo"
    args: ["{}"]
    output_schema:
      type: 12345
"#,
        "tools.yaml",
    )
    .unwrap();
    assert!(
        validate_tools_diagnostics(&bad_tools)
            .iter()
            .any(|d| d.code == "INVALID_TOOL_OUTPUT_SCHEMA" && d.severity == DiagnosticSeverity::Error),
    );

    // Valid output_schema failing at runtime (`{bad: 1}` vs `required: ["ok"]`)
    let tools_file: ToolsYamlFile = parse_tools_yaml(
        r#"
tools:
  - name: return_bad_json
    type: bash
    description: "Returns JSON missing required field ok"
    command: "/bin/echo"
    args: ['{"bad":1}']
    output_schema:
      type: object
      properties:
        ok: { type: boolean }
      required: ["ok"]
"#,
        "tools.yaml",
    )
    .unwrap();

    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let reg_tools = registry.registered_names().await;
    let tool_output_schemas = registry.tool_output_schemas().await;
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());

    // Static check: referencing missing output field warns UNKNOWN_TOOL_OUTPUT_FIELD
    let wf_warn = parse_workflow_markdown(
        r#"---
name: check_tool_out
model: mock-smart
steps:
  - id: run_tool
    type: tool
    tool: return_bad_json
    args: {}
  - id: done
    type: end
---

## done
Missing {{steps.run_tool.output.nonexistent}}
"#,
    )
    .unwrap();
    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_models(reg_models)
        .with_tool_schemas(tool_output_schemas)
        .check_workflow(&wf_warn);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "UNKNOWN_TOOL_OUTPUT_FIELD" && d.severity == DiagnosticSeverity::Warning),
        "{diags:?}"
    );

    let db_path = home.path().join("tool_out_schema.db");
    let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_tool_schema".to_string(),
        name: "ws_tool_schema".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let mut models = BTreeMap::new();
    models.insert(
        "mock-smart".to_string(),
        marklet_core::config::models::builtin_mock_model(),
    );

    // (A) In a `tool` step: fails with `tool_output_schema_violation:`, retried twice, and routes to `on_error`
    let step_wf = parse_workflow_markdown(
        r#"---
name: tool_step_violation
model: mock-smart
steps:
  - id: call_bad
    type: tool
    tool: return_bad_json
    args: {}
    retry:
      max_attempts: 2
      backoff: "1ms"
    on_error: fallback
    terminal: true
  - id: fallback
    type: end
---

## fallback
Captured {{steps.call_bad.error}}
"#,
    )
    .unwrap();
    let run_step = {
        let __trace_id: String = "trc_tool_out_step".to_string();
        let __session_id: String = "sess_tool_out_step".to_string();
        let __workspace = ws.clone();
        let __workflow = step_wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_step.status, RunStatus::Completed);
    let final_out = run_step.final_output.as_deref().unwrap_or("");
    assert!(
        final_out.contains("tool_output_schema_violation:"),
        "expected tool_output_schema_violation in fallback, got: {final_out}"
    );
    let det_step = store.get_run_detail("trc_tool_out_step").await.unwrap().unwrap();
    assert_eq!(det_step.steps[0].attempts, 2);

    // (B) Inside an `llm` tool-calling loop: model receives `ERROR: tool_output_schema_violation`
    let llm_wf = parse_workflow_markdown(
        r#"---
name: llm_loop_violation
model: mock-smart
steps:
  - id: agent
    type: llm
    tools: ["return_bad_json"]
    terminal: true
---

## agent
Call the tool to verify.
"#,
    )
    .unwrap();
    let run_llm = {
        let __trace_id: String = "trc_tool_out_llm".to_string();
        let __session_id: String = "sess_tool_out_llm".to_string();
        let __workspace = ws;
        let __workflow = llm_wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_llm.status, RunStatus::Completed);
    let det_llm = store.get_run_detail("trc_tool_out_llm").await.unwrap().unwrap();
    assert_eq!(det_llm.steps[0].tool_calls.len(), 1);
    assert_eq!(det_llm.steps[0].tool_calls[0].status, "error");
    assert!(
        det_llm.steps[0].tool_calls[0]
            .output_summary
            .starts_with("ERROR: tool_output_schema_violation:"),
        "{:?}",
        det_llm.steps[0].tool_calls[0]
    );
}

#[tokio::test]
async fn mcp_output_schema_import_and_explicit_override() {
    use marklet_core::config::tools::{parse_tools_yaml, ToolsYamlFile};

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();

    // 1. Default built-in `marklet mcp-demo` imports `outputSchema` on `crm.get_refund_policy`
    let base_tools: ToolsYamlFile = parse_tools_yaml(
        r#"
mcp_servers:
  - name: crm
    transport: stdio
    command: "marklet"
    args: ["mcp-demo"]
"#,
        "tools.yaml",
    )
    .unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = ToolRegistry::standalone(ws_dir.clone());
    registry
        .reload(&ws_dir, &base_tools, &resolver, &redactor)
        .await;

    let policy_info = registry
        .get_tool_info("crm.get_refund_policy")
        .await
        .expect("crm.get_refund_policy loaded");
    let imported = policy_info
        .output_schema
        .expect("MCP outputSchema imported");
    assert!(imported["properties"]["policy_summary"].is_object());

    // 2. Explicit `tool_output_schemas` override wins over MCP discovered `outputSchema`
    let override_tools: ToolsYamlFile = parse_tools_yaml(
        r#"
mcp_servers:
  - name: crm
    transport: stdio
    command: "marklet"
    args: ["mcp-demo"]
    tool_output_schemas:
      get_refund_policy:
        type: object
        properties:
          custom_flag: { type: string }
        required: ["custom_flag"]
"#,
        "tools.yaml",
    )
    .unwrap();
    registry
        .reload(&ws_dir, &override_tools, &resolver, &redactor)
        .await;
    let overridden = registry
        .get_tool_info("crm.get_refund_policy")
        .await
        .unwrap()
        .output_schema
        .unwrap();
    assert!(overridden["properties"]["custom_flag"].is_object());
    assert!(overridden["properties"].get("policy_summary").is_none());
}

#[tokio::test]
async fn evidence_selectors_per_step_last_and_eviction() {
    use marklet_core::config::template::{lookup_path, render_string, EvidenceEntry, RunContext};
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    // 1. Unit behavior of EvidenceEntry + lookup_path + eviction
    let mut ctx = RunContext::default();
    ctx.context_entries.push(EvidenceEntry {
        step_id: "a".to_string(),
        visit: 1,
        text: "first".to_string(),
    });
    ctx.context_entries.push(EvidenceEntry {
        step_id: "b".to_string(),
        visit: 1,
        text: "only_b".to_string(),
    });
    ctx.context_entries.push(EvidenceEntry {
        step_id: "a".to_string(),
        visit: 2,
        text: "second".to_string(),
    });

    assert_eq!(
        render_string("{{context.a}}", &ctx).unwrap(),
        "[a #1]\nfirst\n\n[a #2]\nsecond"
    );
    assert_eq!(render_string("{{context.a.last}}", &ctx).unwrap(), "second");
    assert_eq!(
        render_string("{{context.b}}", &ctx).unwrap(),
        "[b #1]\nonly_b"
    );
    assert_eq!(render_string("{{context.never_ran}}", &ctx).unwrap(), "");
    assert_eq!(render_string("{{context.never_ran.last}}", &ctx).unwrap(), "");
    assert!(lookup_path("context", &ctx)
        .unwrap()
        .as_str()
        .unwrap()
        .contains("[a #1]\nfirst\n\n[b #1]\nonly_b\n\n[a #2]\nsecond"));

    // 2. Eviction via small `max_context_chars` in real workflow execution
    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"
tools:
  - name: emit_val
    type: ts
    description: Emit input value
    code: |
      export default async function(input) {
        return String(input.val || "");
      }
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        r#"
models:
  mock-smart:
    provider: mock
    model_id: mock-smart
"#,
    )
    .unwrap();

    // `[a #1]\nALPHA_EVICT_ME` = 22 chars; `[b #1]\nBETA_KEEP_ME` = 19 chars -> max_context_chars: 25 evicts `a` and keeps `b`!
    let wf_md = r#"---
name: evict_evidence
model: mock-smart
max_context_chars: 25
steps:
  - id: a
    type: tool
    tool: emit_val
    append_context: true
    args: { val: "ALPHA_EVICT_ME" }
  - id: b
    type: tool
    tool: emit_val
    append_context: true
    args: { val: "BETA_KEEP_ME" }
  - id: finish
    type: end
---

## finish
A=[{{context.a}}|{{context.a.last}}] B=[{{context.b.last}}]
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let diags = WorkspaceSnapshot::in_memory()
        .with_workspace_dir(&ws_dir)
        .check_workflow(&wf);
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "{diags:?}"
    );

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ev".to_string(),
        name: "Ev".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let (tx, _rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));

    let run = {
        let __trace_id: String = "tr_evict".to_string();
        let __session_id: String = "sess_evict".to_string();
        let __workspace = ws_rec;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "run.error={:?}", run.error);
    assert_eq!(
        run.final_output.as_deref(),
        Some("A=[|] B=[BETA_KEEP_ME]")
    );

    // 3. UNKNOWN_CONTEXT_STEP fires for unknown step id in `{{context.missing}}`
    let bad_wf = parse_workflow_markdown(
        r#"---
name: bad_ctx_ref
model: mock-smart
steps:
  - id: only
    type: end
---

## only
{{context.ghost.last}}
"#,
    )
    .unwrap();
    let bad_diags = WorkspaceSnapshot::in_memory().check_workflow(&bad_wf);
    assert!(bad_diags
        .iter()
        .any(|d| d.code == "UNKNOWN_CONTEXT_STEP" && d.severity == DiagnosticSeverity::Error));
}

#[tokio::test]
async fn prompt_partials_expand_cycle_depth_missing_and_not_allowed_here() {
    use marklet_core::config::template::expand_prompt_partials;
    use marklet_core::config::tools::{parse_tools_yaml, validate_tools_diagnostics};
    use marklet_core::config::workflow::{
        infer_input_fields_with_workspace, parse_workflow_markdown, DiagnosticSeverity,
    };

    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("prompts/ops")).unwrap();
    std::fs::write(
        ws_dir.join("prompts/style.md"),
        "Follow strict guidelines:\n{{> ops/rules}}",
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("prompts/ops/rules.md"),
        "Rule 1 for {{input.topic}}",
    )
    .unwrap();

    // Cycle: a -> b -> a
    std::fs::write(ws_dir.join("prompts/cyc_a.md"), "A {{> cyc_b}}").unwrap();
    std::fs::write(ws_dir.join("prompts/cyc_b.md"), "B {{> cyc_a}}").unwrap();

    // 6-deep chain: p1 -> p2 -> p3 -> p4 -> p5 -> p6
    std::fs::write(ws_dir.join("prompts/p1.md"), "{{> p2}}").unwrap();
    std::fs::write(ws_dir.join("prompts/p2.md"), "{{> p3}}").unwrap();
    std::fs::write(ws_dir.join("prompts/p3.md"), "{{> p4}}").unwrap();
    std::fs::write(ws_dir.join("prompts/p4.md"), "{{> p5}}").unwrap();
    std::fs::write(ws_dir.join("prompts/p5.md"), "{{> p6}}").unwrap();
    std::fs::write(ws_dir.join("prompts/p6.md"), "leaf").unwrap();

    let expanded = expand_prompt_partials("Header\n{{> style}}\nFooter", &ws_dir).unwrap();
    assert_eq!(
        expanded,
        "Header\nFollow strict guidelines:\nRule 1 for {{input.topic}}\nFooter"
    );

    let wf_valid = parse_workflow_markdown(
        r#"---
name: partial_ok
model: mock-smart
steps:
  - id: ask
    type: end
---

## ask
{{> style}}
"#,
    )
    .unwrap();
    let models: HashSet<String> = ["mock-smart".to_string()].into_iter().collect();
    let partial_snap = WorkspaceSnapshot::in_memory()
        .with_models(models)
        .with_workspace_dir(&ws_dir);
    let ok_diags = partial_snap.check_workflow(&wf_valid);
    assert!(
        ok_diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "{ok_diags:?}"
    );
    let inferred = infer_input_fields_with_workspace(&wf_valid, Some(&ws_dir));
    assert_eq!(inferred.len(), 1);
    assert_eq!(inferred[0].name, "topic");

    // Cycle check -> PARTIAL_CYCLE
    let wf_cycle = parse_workflow_markdown("---\nname: c\nmodel: mock-smart\n---\n\n{{> cyc_a}}\n").unwrap();
    let d_cycle = partial_snap.check_workflow(&wf_cycle);
    assert!(d_cycle.iter().any(|d| d.code == "PARTIAL_CYCLE"), "{d_cycle:?}");

    // Depth check -> PARTIAL_DEPTH_EXCEEDED
    let wf_depth = parse_workflow_markdown("---\nname: d\nmodel: mock-smart\n---\n\n{{> p1}}\n").unwrap();
    let d_depth = partial_snap.check_workflow(&wf_depth);
    assert!(
        d_depth.iter().any(|d| d.code == "PARTIAL_DEPTH_EXCEEDED"),
        "{d_depth:?}"
    );

    // Missing / traversal -> UNKNOWN_PARTIAL
    let wf_missing = parse_workflow_markdown(
        "---\nname: m\nmodel: mock-smart\n---\n\n{{> missing_one}} {{> ../escape}}\n",
    )
    .unwrap();
    let d_missing = partial_snap.check_workflow(&wf_missing);
    assert!(d_missing.iter().any(|d| d.code == "UNKNOWN_PARTIAL"), "{d_missing:?}");

    // Disallowed outside prompts -> PARTIAL_NOT_ALLOWED_HERE
    let wf_yaml_partial = parse_workflow_markdown(
        r#"---
name: y
model: mock-smart
steps:
  - id: fin
    type: end
    set_state:
      bad: "{{> style}}"
---

## fin
ok
"#,
    )
    .unwrap();
    let d_yaml = partial_snap.check_workflow(&wf_yaml_partial);
    assert!(
        d_yaml.iter().any(|d| d.code == "PARTIAL_NOT_ALLOWED_HERE"),
        "{d_yaml:?}"
    );

    let bad_tools = parse_tools_yaml(
        r#"
tools:
  - name: bad_bash
    type: bash
    description: bad
    command: echo
    args: ["{{> style}}"]
"#,
        "config/tools.yaml",
    )
    .unwrap();
    let td = validate_tools_diagnostics(&bad_tools);
    assert!(td.iter().any(|d| d.code == "PARTIAL_NOT_ALLOWED_HERE"), "{td:?}");
}

#[test]
fn split_tool_config_files_load_and_duplicate_diagnostic() {
    use marklet_core::config::tools::validate_tools_diagnostics;
    use marklet_core::config::workflow::DiagnosticSeverity;

    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path();
    std::fs::create_dir_all(ws_dir.join("config/tools")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"
tools:
  - name: base_tool
    type: bash
    description: base
    command: echo
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/tools/a.yaml"),
        r#"
tools:
  - name: alpha
    type: bash
    description: alpha
    command: echo
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/tools/b.yaml"),
        r#"
tools:
  - name: beta
    type: bash
    description: beta
    command: echo
"#,
    )
    .unwrap();

    let loaded = load_tools_file(ws_dir).unwrap();
    let names: Vec<(&str, Option<&str>)> = loaded
        .tools
        .iter()
        .map(|t| (t.name.as_str(), t.source_file.as_deref()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("base_tool", Some("config/tools.yaml")),
            ("alpha", Some("config/tools/a.yaml")),
            ("beta", Some("config/tools/b.yaml")),
        ]
    );
    assert!(validate_tools_diagnostics(&loaded).is_empty());

    // Now duplicate `foo` in a.yaml and b.yaml
    std::fs::write(
        ws_dir.join("config/tools/a.yaml"),
        "tools:\n  - name: foo\n    type: bash\n    description: a\n    command: echo\n",
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/tools/b.yaml"),
        "tools:\n  - name: foo\n    type: bash\n    description: b\n    command: echo\n",
    )
    .unwrap();

    let dup_loaded = load_tools_file(ws_dir).unwrap();
    let diags = validate_tools_diagnostics(&dup_loaded);
    assert!(
        diags.iter().any(|d| {
            d.code == "DUPLICATE_TOOL_NAME"
                && d.severity == DiagnosticSeverity::Error
                && d.message.contains("config/tools/a.yaml")
                && d.message.contains("config/tools/b.yaml")
        }),
        "{diags:?}"
    );
}

#[tokio::test]
async fn llm_workflows_callable_tool_execution_trace_and_token_rollup() {
    use marklet_core::config::workflow::{
        collect_workspace_workflow_names, collect_workspace_workflows, parse_workflow_markdown,
        DiagnosticSeverity,
    };

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(ws_dir.join("config/tools.yaml"), "tools: []\n").unwrap();
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        "default: mock-smart\nmodels:\n  mock-smart:\n    provider: mock\n    model_id: mock-smart\n",
    )
    .unwrap();

    let helper_md = r#"---
name: helper
description: Answer structured helper lookup
input_schema:
  type: object
  properties:
    topic: { type: string }
  required: ["topic"]
output_schema:
  type: object
  properties:
    summary: { type: string }
  required: ["summary"]
steps:
  - id: solve
    type: llm
    output_schema:
      type: object
      properties:
        summary: { type: string }
      required: ["summary"]
    terminal: true
---

## solve
Research topic: {{input.topic}}
"#;
    std::fs::write(ws_dir.join("workflows/helper.md"), helper_md).unwrap();

    let caller_md = r#"---
name: caller
description: Caller workflow invoking helper as tool
token_budget:
  max_tokens: 50000
  window: "1h"
steps:
  - id: ask
    type: llm
    workflows: ["helper"]
    terminal: true
---

## ask
Look up topic {{input.topic}} using the helper workflow.
"#;
    std::fs::write(ws_dir.join("workflows/caller.md"), caller_md).unwrap();

    let wf_dir = ws_dir.join("workflows");
    let avail_wfs = collect_workspace_workflow_names(&wf_dir);
    let contracts = collect_workspace_workflows(&wf_dir);
    let caller_wf = parse_workflow_markdown(caller_md).unwrap();
    let models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    let reg_models: HashSet<String> = models.keys().cloned().collect();
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .with_default_model("mock-smart")
        .with_workflow_names(avail_wfs)
        .with_workflow_contracts(contracts)
        .with_workspace_dir(&ws_dir)
        .check_workflow(&caller_wf);
    assert!(
        diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "{diags:?}"
    );

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "wf_tool_ws".to_string(),
        name: "wf_tool_ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let (tx, _rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));

    let mut run_models = models;
    run_models.insert("mock-smart".to_string(), builtin_mock_model());

    let parent_run = {
        let __trace_id: String = "trc_wf_caller".to_string();
        let __session_id: String = "sess_wf_caller".to_string();
        let __workspace = ws_rec;
        let __workflow = caller_wf;
        let __input = json!({ "topic": "architecture" });
        let __source: String = "test".to_string();
        let __models = run_models;
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(parent_run.status, RunStatus::Completed, "{parent_run:?}");
    let detail = store.get_run_detail(&parent_run.trace_id).await.unwrap().unwrap();
    assert_eq!(detail.steps.len(), 1);
    let tool_calls = &detail.steps[0].tool_calls;
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].tool_name, "wf.helper");
    assert_eq!(tool_calls[0].status, "ok", "{tool_calls:?}");
    let child_tid = tool_calls[0]
        .child_trace_id
        .clone()
        .expect("ToolCallTrace.child_trace_id must be set");

    let child_detail = store.get_run_detail(&child_tid).await.unwrap().unwrap();
    assert_eq!(
        child_detail.run.parent_trace_id.as_deref(),
        Some(parent_run.trace_id.as_str())
    );
    assert_eq!(child_detail.run.workflow_name, "helper");
    assert!(child_detail.run.total_tokens.total_tokens > 0);
    assert!(
        parent_run.total_tokens.total_tokens
            >= detail.steps[0].token_usage.total_tokens + child_detail.run.total_tokens.total_tokens,
        "parent run tokens {} must include step {} + child {}",
        parent_run.total_tokens.total_tokens,
        detail.steps[0].token_usage.total_tokens,
        child_detail.run.total_tokens.total_tokens
    );
}

#[tokio::test]
async fn llm_workflows_child_failure_recovery_and_rejection_abort() {
    use marklet_core::config::workflow::parse_workflow_markdown;

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"
tools:
  - name: fail_tool
    type: ts
    description: Always fails
    code: |
      export default async function() { throw new Error("downstream boom"); }
  - name: gated_ok
    type: ts
    description: Approval gated
    require_approval: true
    code: |
      export default async function() { return { ok: true }; }
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("config/models.yaml"),
        "default: mock-smart\nmodels:\n  mock-smart:\n    provider: mock\n    model_id: mock-smart\n",
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/failing_helper.md"),
        r#"---
name: failing_helper
description: Fails during execution
input_schema: { type: object, properties: {}, additionalProperties: true }
output_schema: { type: object, properties: { ok: { type: boolean } }, required: ["ok"] }
steps:
  - id: boom
    type: tool
    tool: fail_tool
    terminal: true
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/gated_helper.md"),
        r#"---
name: gated_helper
description: Approval gated helper
input_schema: { type: object, properties: {}, additionalProperties: true }
output_schema: { type: object, properties: { ok: { type: boolean } }, required: ["ok"] }
steps:
  - id: gate
    type: tool
    tool: gated_ok
    terminal: true
---
"#,
    )
    .unwrap();

    let caller_fail_md = r#"---
name: caller_fail
steps:
  - id: ask
    type: llm
    workflows: ["failing_helper"]
    terminal: true
---

## ask
Try failing_helper and recover cleanly.
"#;
    let caller_fail_wf = parse_workflow_markdown(caller_fail_md).unwrap();

    let caller_gate_wf = parse_workflow_markdown(
        r#"---
name: caller_gate
steps:
  - id: ask
    type: llm
    workflows: ["gated_helper"]
    terminal: true
---

## ask
Run gated_helper.
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "wf_tool_fail_ws".to_string(),
        name: "wf_tool_fail_ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let mut run_models = load_models_for_workspace(home.path(), Some(&ws_dir)).unwrap();
    run_models.insert("mock-smart".to_string(), builtin_mock_model());
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let (tx, mut rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));

    // 1. Failing helper feeds ERROR: back to LLM and parent completes
    let res1 = {
        let __trace_id: String = "trc_wf_fail_recover".to_string();
        let __session_id: String = "sess_wf_fail_recover".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = caller_fail_wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = run_models.clone();
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = tx.clone();
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(res1.status, RunStatus::Completed, "{res1:?}");
    let out1 = res1.final_output.unwrap_or_default();
    assert!(out1.contains("ERROR:"), "expected recovery output with ERROR:, got: {out1}");

    // 2. Rejected child approval aborts parent LLM step as Rejected
    let broker_c = broker.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                let _ = broker_c
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: false,
                            reason: Some("denied inside child".to_string()),
                            decided_by: "tester".to_string(),
                            edited_args: None,
                        },
                    )
                    .await;
                break;
            }
        }
    });

    let res2 = {
        let __trace_id: String = "trc_wf_gate_reject".to_string();
        let __session_id: String = "sess_wf_gate_reject".to_string();
        let __workspace = ws_rec;
        let __workflow = caller_gate_wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = run_models;
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(res2.status, RunStatus::Rejected, "{res2:?}");
}

#[test]
fn llm_workflows_static_validation_diagnostics() {
    use std::collections::HashMap;
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    let uncallable = parse_workflow_markdown(
        "---\nname: uncallable\ndescription: Missing schemas\n---\n\nhi\n",
    )
    .unwrap();
    let mut contracts = HashMap::new();
    contracts.insert("uncallable".to_string(), uncallable);
    let avail: HashSet<String> = ["uncallable".to_string()].into_iter().collect();
    let models: HashSet<String> = ["mock-smart".to_string()].into_iter().collect();

    let caller = parse_workflow_markdown(
        r#"---
name: caller
model: mock-smart
steps:
  - id: ask
    type: llm
    workflows: ["uncallable", "missing_wf"]
  - id: bad_ctrl
    type: end
    workflows: ["uncallable"]
---

## ask
Use tools.
"#,
    )
    .unwrap();

    let diags = WorkspaceSnapshot::in_memory()
        .with_models(models)
        .with_workflow_names(avail)
        .with_workflow_contracts(contracts)
        .check_workflow(&caller);
    let has = |code: &str| {
        diags
            .iter()
            .any(|d| d.code == code && d.severity == DiagnosticSeverity::Error)
    };
    assert!(has("NOT_CALLABLE_WORKFLOW"), "{diags:?}");
    assert!(has("UNKNOWN_WORKFLOW"), "{diags:?}");
    assert!(has("STEP_FIELD_NOT_ALLOWED"), "{diags:?}");
}

#[test]
fn phase2_concurrency_and_parallel_static_validation_codes() {
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    let md = r#"---
name: parallel_bad
model: mock-smart
steps:
  - id: jump_bad
    type: tool
    tool: echo_tool
    concurrency: 2
    on_error: g2_b
  - id: bad_range
    type: tool
    tool: echo_tool
    foreach: "[1, 2]"
    concurrency: 25
  - id: g1_a
    type: tool
    tool: echo_tool
    parallel: g1
    next: after_all
    set_state:
      shared: "a"
  - id: g1_b
    type: llm
    parallel: g1
    max_visits: 2
    terminal: true
    set_state:
      shared: "b"
  - id: ctrl_in_g
    type: branch
    parallel: split_grp
    on: "x"
    cases:
      default: g2_a
  - id: g2_a
    type: tool
    tool: echo_tool
    parallel: g2
  - id: g2_b
    type: tool
    tool: echo_tool
    parallel: g2
    args:
      prev: "{{steps.g2_a.output}}"
  - id: g1_reappear
    type: tool
    tool: echo_tool
    parallel: g1
  - id: solo
    type: tool
    tool: echo_tool
    parallel: solo_grp
  - id: after_all
    type: end
---

## g1_b
Prompt {{steps.g1_a.output}}
"#;

    let wf = parse_workflow_markdown(md).unwrap();
    let tools: HashSet<String> = ["echo_tool".to_string()].into_iter().collect();
    let models: HashSet<String> = ["mock-smart".to_string()].into_iter().collect();
    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(tools)
        .with_models(models)
        .check_workflow(&wf);
    let has = |code: &str, sev: DiagnosticSeverity| {
        diags.iter().any(|d| d.code == code && d.severity == sev)
    };
    assert!(has("CONCURRENCY_WITHOUT_FOREACH", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("INVALID_CONCURRENCY", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_GROUP_NOT_CONTIGUOUS", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_GROUP_CONTROL_STEP", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_GROUP_JUMP_INTO_MIDDLE", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_MEMBER_FLOW_FIELD", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_SIBLING_REFERENCE", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_STATE_KEY_CONFLICT", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_VISITS_ON_NON_FIRST", DiagnosticSeverity::Error), "{diags:?}");
    assert!(has("PARALLEL_GROUP_SINGLE_MEMBER", DiagnosticSeverity::Warning), "{diags:?}");

    // Verify composable-qa-workspace/workflows/issue_triage_loop.md validates cleanly with parallel: gather
    let example_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/composable-qa-workspace");
    if example_path.exists() {
        let triage_md =
            std::fs::read_to_string(example_path.join("workflows/issue_triage_loop.md")).unwrap();
        let triage_wf = parse_workflow_markdown(&triage_md).unwrap();
        let loaded_tools = marklet_core::config::tools::load_tools_file(&example_path).unwrap();
        let tool_names: HashSet<String> =
            loaded_tools.tools.iter().map(|t| t.name.clone()).collect();
        let wf_dir = example_path.join("workflows");
        let avail_wfs: HashSet<String> =
            marklet_core::config::workflow::collect_workspace_workflow_names(&wf_dir);
        let contracts = marklet_core::config::workflow::collect_workspace_workflows(&wf_dir);
        let ex_diags = WorkspaceSnapshot::in_memory()
            .with_tools(tool_names)
            .with_workflow_names(avail_wfs)
            .with_workflow_contracts(contracts)
            .with_workspace_dir(&example_path)
            .check_workflow(&triage_wf);
        let errors: Vec<_> = ex_diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .collect();
        assert!(errors.is_empty(), "issue_triage_loop errors: {errors:?}");
    }
}

#[tokio::test]
async fn phase2_foreach_concurrency_preserves_order_and_aborts_on_reject() {
    use marklet_core::config::workflow::parse_workflow_markdown;

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: delayed_echo
    type: bash
    description: Sleep according to item delay and print id
    command: "/bin/sh"
    args: ["-c", "python3 -c 'import time, sys; time.sleep(float(sys.argv[1]))' \"$1\" && printf '%s' \"$2\"", "--", "{{delay}}", "{{id}}"]
    parameters:
      type: object
      properties:
        delay: { type: string }
        id: { type: string }
      required: ["delay", "id"]
  - name: gated_echo
    type: bash
    description: Gated echo
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{id}}"]
    parameters:
      type: object
      properties:
        id: { type: string }
      required: ["id"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = marklet_core::store::turso::WorkspaceRecord {
        id: "conc-ws".to_string(),
        name: "conc-ws".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let wf_order = parse_workflow_markdown(
        r#"---
name: conc_order
steps:
  - id: fan
    type: tool
    tool: delayed_echo
    foreach: "{{input.items}}"
    concurrency: 3
    args:
      delay: "{{item.delay}}"
      id: "{{item.id}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let (tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
    let run1 = {
        let __trace_id: String = "trc_conc_order".to_string();
        let __session_id: String = "sess_conc_order".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = wf_order;
        let __input = json!({
            "items": [
                { "delay": "0.12", "id": "zero" },
                { "delay": "0.08", "id": "one" },
                { "delay": "0.04", "id": "two" },
                { "delay": "0.01", "id": "three" }
            ]
        });
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "{run1:?}");
    let out_json: serde_json::Value =
        serde_json::from_str(run1.final_output.as_deref().unwrap()).unwrap();
    let outputs: Vec<&str> = out_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["output"].as_str().unwrap())
        .collect();
    assert_eq!(outputs, vec!["zero", "one", "two", "three"]);
    assert_eq!(out_json["processed"], 4);

    // Rejection in concurrent foreach cancels siblings and aborts run as Rejected
    let wf_reject = parse_workflow_markdown(
        r#"---
name: conc_reject
steps:
  - id: fan_gate
    type: tool
    tool: gated_echo
    foreach: "{{input.items}}"
    concurrency: 4
    args:
      id: "{{item.id}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let (tx2, mut rx2) = broadcast::channel(64);
    let broker2 = Arc::new(ApprovalBroker::new(tx2.clone(), store.clone()));
    let broker2_c = broker2.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx2.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                if approval.arguments.get("id").and_then(|v| v.as_str()) == Some("b") {
                    let _ = broker2_c
                        .decide(
                            &approval.approval_id,
                            ApprovalDecision {
                                approved: false,
                                reason: Some("reject b".to_string()),
                                decided_by: "tester".to_string(),
                                edited_args: None,
                            },
                        )
                        .await;
                    break;
                }
            }
        }
    });

    let run2 = {
        let __trace_id: String = "trc_conc_reject".to_string();
        let __session_id: String = "sess_conc_reject".to_string();
        let __workspace = ws_rec;
        let __workflow = wf_reject;
        let __input = json!({
            "items": [
                { "id": "a" },
                { "id": "b" },
                { "id": "c" },
                { "id": "d" }
            ]
        });
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker2;
        let __events_tx = tx2;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Rejected, "{run2:?}");
}

#[tokio::test]
async fn phase2_parallel_group_snapshot_state_order_failure_routing_and_loop_limit() {
    use marklet_core::config::workflow::parse_workflow_markdown;

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: emit_txt
    type: bash
    description: Print text with optional delay and exit code
    command: "/bin/sh"
    args: ["-c", "if [ -n \"$1\" ]; then python3 -c 'import time, sys; time.sleep(float(sys.argv[1]))' \"$1\"; fi; printf '%s' \"$2\"; exit $3", "--", "{{delay}}", "{{msg}}", "{{code}}"]
    parameters:
      type: object
      properties:
        delay: { type: string }
        msg: { type: string }
        code: { type: string }
      required: ["delay", "msg", "code"]
  - name: gated_ping
    type: bash
    description: Gated ping
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{msg}}"]
    parameters:
      type: object
      properties:
        msg: { type: string }
      required: ["msg"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = marklet_core::store::turso::WorkspaceRecord {
        id: "par-ws".to_string(),
        name: "par-ws".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let wf = parse_workflow_markdown(
        r#"---
name: par_route
steps:
  - id: pre
    type: tool
    tool: emit_txt
    args:
      delay: "0"
      msg: "from_pre"
      code: "0"
  - id: m1
    type: tool
    tool: emit_txt
    parallel: g
    append_context: true
    set_state:
      k1: "v1"
    args:
      delay: "0.02"
      msg: "m1:{{steps.pre.output}}"
      code: "0"
  - id: m2
    type: tool
    tool: emit_txt
    parallel: g
    append_context: true
    on_error: recover
    set_state:
      k2: "should_not_commit"
    args:
      delay: "0.01"
      msg: "m2_boom"
      code: "1"
  - id: m3
    type: tool
    tool: emit_txt
    parallel: g
    append_context: true
    set_state:
      k3: "v3"
    args:
      delay: "0.08"
      msg: "m3:{{steps.pre.output}}"
      code: "0"
  - id: recover
    type: end
    set_state:
      recovered: "yes"
---

## recover
ctx=[{{context}}] m1={{steps.m1.output}} m3={{steps.m3.output}} k1={{state.k1}} k2={{state.k2?}} k3={{state.k3}}
"#,
    )
    .unwrap();

    let (tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
    let run1 = {
        let __trace_id: String = "trc_par_route".to_string();
        let __session_id: String = "sess_par_route".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "{run1:?}");
    let out = run1.final_output.as_deref().unwrap();
    assert!(out.contains("m1=m1:from_pre"), "{out}");
    assert!(out.contains("m3=m3:from_pre"), "{out}");
    assert!(out.contains("k1=v1"), "{out}");
    assert!(out.contains("k2= "), "{out}");
    assert!(out.contains("k3=v3"), "{out}");
    let idx_m1_ev = out.find("[m1 #1]").expect(out);
    let idx_m3_ev = out.find("[m3 #1]").expect(out);
    assert!(idx_m1_ev < idx_m3_ev, "{out}");
    assert!(!out.contains("[m2 #1]"), "{out}");

    let detail1 = store.get_run_detail("trc_par_route").await.unwrap().unwrap();
    let par_groups: Vec<(&str, Option<&str>)> = detail1
        .steps
        .iter()
        .map(|s| (s.step_id.as_str(), s.parallel_group.as_deref()))
        .collect();
    assert_eq!(
        par_groups,
        vec![
            ("pre", None),
            ("m1", Some("g")),
            ("m2", Some("g")),
            ("m3", Some("g")),
            ("recover", None),
        ]
    );

    // Group-level max_visits on first member jumps to on_limit BEFORE starting any member,
    // and Approval Gate rejection cancels siblings immediately.
    let wf_loop_and_gate = parse_workflow_markdown(
        r#"---
name: par_loop_limit
steps:
  - id: g1
    type: tool
    tool: emit_txt
    parallel: g
    max_visits: 1
    on_limit: done
    args:
      delay: "0"
      msg: "g1"
      code: "0"
  - id: g2
    type: tool
    tool: emit_txt
    parallel: g
    args:
      delay: "0"
      msg: "g2"
      code: "0"
  - id: loop_back
    type: branch
    on: "again"
    cases:
      again: g1
  - id: done
    type: end
---

## done
g1={{steps.g1.output}} g2={{steps.g2.output}}
"#,
    )
    .unwrap();

    let (tx2, _) = broadcast::channel(64);
    let broker2 = Arc::new(ApprovalBroker::new(tx2.clone(), store.clone()));
    let run2 = {
        let __trace_id: String = "trc_par_limit".to_string();
        let __session_id: String = "sess_par_limit".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = wf_loop_and_gate;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker2;
        let __events_tx = tx2;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "{run2:?}");
    let detail2 = store.get_run_detail("trc_par_limit").await.unwrap().unwrap();
    let step_ids2: Vec<&str> = detail2.steps.iter().map(|s| s.step_id.as_str()).collect();
    // Visit 1 runs g1 + g2 -> loop_back -> Visit 2 triggers on_limit on g1 only -> done (never starts second g2)
    assert_eq!(step_ids2, vec!["g1", "g2", "loop_back", "g1", "done"]);

    // Rejection in parallel group cancels sibling waiting on approval
    let wf_gate = parse_workflow_markdown(
        r#"---
name: par_gate_reject
steps:
  - id: p1
    type: tool
    tool: gated_ping
    parallel: g
    args:
      msg: "one"
  - id: p2
    type: tool
    tool: gated_ping
    parallel: g
    args:
      msg: "two"
---
"#,
    )
    .unwrap();
    let (tx3, mut rx3) = broadcast::channel(64);
    let broker3 = Arc::new(ApprovalBroker::new(tx3.clone(), store.clone()));
    let broker3_c = broker3.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx3.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                if approval.arguments.get("msg").and_then(|v| v.as_str()) == Some("two") {
                    let _ = broker3_c
                        .decide(
                            &approval.approval_id,
                            ApprovalDecision {
                                approved: false,
                                reason: Some("reject p2".to_string()),
                                decided_by: "tester".to_string(),
                                edited_args: None,
                            },
                        )
                        .await;
                    break;
                }
            }
        }
    });
    let run3 = {
        let __trace_id: String = "trc_par_reject".to_string();
        let __session_id: String = "sess_par_reject".to_string();
        let __workspace = ws_rec;
        let __workflow = wf_gate;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker3;
        let __events_tx = tx3;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run3.status, RunStatus::Rejected, "{run3:?}");
}

#[tokio::test]
async fn phase3_approval_edited_args_validation_and_trace_audit() {
    use marklet_core::config::workflow::parse_workflow_markdown;
    use marklet_core::engine::approval::DecideError;

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: issue_credit
    type: bash
    description: Issue numeric credit
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '{\"credited\":%s}' \"$1\"", "--", "{{amount}}"]
    parameters:
      type: object
      properties:
        amount:
          type: integer
          minimum: 1
          maximum: 500
      required: ["amount"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = marklet_core::store::turso::WorkspaceRecord {
        id: "hitl-apr-ws".to_string(),
        name: "hitl-apr-ws".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let wf = parse_workflow_markdown(
        r#"---
name: credit_wf
steps:
  - id: credit
    type: tool
    tool: issue_credit
    args:
      amount: 100
    terminal: true
---
"#,
    )
    .unwrap();

    let (tx, mut rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
    let broker_c = broker.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = ev {
                // First attempt with invalid schema fails Validation and preserves Pending status
                let err = broker_c
                    .decide_checked(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: None,
                            decided_by: "tester".to_string(),
                            edited_args: Some(json!({ "amount": -5 })),
                        },
                    )
                    .await
                    .expect_err("expected validation failure");
                assert!(matches!(err, DecideError::Validation(_)), "{err:?}");

                // Second attempt with valid override succeeds
                let ok = broker_c
                    .decide_checked(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("adjusted amount".to_string()),
                            decided_by: "tester".to_string(),
                            edited_args: Some(json!({ "amount": 42 })),
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(ok.edited_args, Some(json!({ "amount": 42 })));
                break;
            }
        }
    });

    let run = {
        let __trace_id: String = "trc_apr_edit".to_string();
        let __session_id: String = "sess_apr_edit".to_string();
        let __workspace = ws_rec;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{run:?}");
    assert_eq!(run.final_output.as_deref(), Some("{\"credited\":42}"));
    let detail = store.get_run_detail("trc_apr_edit").await.unwrap().unwrap();
    let tc = &detail.steps[0].tool_calls[0];
    assert_eq!(tc.arguments, json!({ "amount": 42 }));
    assert_eq!(tc.original_args, Some(json!({ "amount": 100 })));
    assert!(tc.edited);
}

#[tokio::test]
async fn phase3_human_input_static_validation_submit_and_timeout_routing() {
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};
    use marklet_core::engine::approval::DecideError;

    // 1. Static validation checks for `type: input`
    let bad_md = r#"---
name: bad_input_wf
steps:
  - id: missing_schema
    type: input
  - id: bad_schema
    type: input
    form_schema:
      type: "not_a_real_json_type"
  - id: forbidden_mods
    type: input
    foreach: "[1, 2]"
    concurrency: 2
    checkpoint_key: "k"
    retry: 2
    parallel: "g"
    form_schema:
      type: object
      properties:
        ok: { type: boolean }
---
"#;
    let bad_wf = parse_workflow_markdown(bad_md).unwrap();
    let diags = WorkspaceSnapshot::in_memory().check_workflow(&bad_wf);
    let has = |code: &str| {
        diags
            .iter()
            .any(|d| d.code == code && d.severity == DiagnosticSeverity::Error)
    };
    assert!(has("MISSING_FORM_SCHEMA"), "{diags:?}");
    assert!(has("INVALID_FORM_SCHEMA"), "{diags:?}");
    assert!(has("STEP_FIELD_NOT_ALLOWED"), "{diags:?}");

    // 2. Runtime submission with invalid -> Validation error, then valid -> Completed
    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let ws_dir = ws.path().to_path_buf();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(ws_dir.join("config/tools.yaml"), "tools: []\n").unwrap();

    let store = Arc::new(TursoStore::open(&home.path().join("db.sqlite")).await.unwrap());
    let ws_rec = marklet_core::store::turso::WorkspaceRecord {
        id: "hitl-inp-ws".to_string(),
        name: "hitl-inp-ws".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));

    let valid_wf = parse_workflow_markdown(
        r#"---
name: confirm_env_wf
steps:
  - id: ask_env
    type: input
    form_schema:
      type: object
      properties:
        env:
          type: string
          enum: ["prod", "staging"]
      required: ["env"]
  - id: done
    type: end
---

## ask_env
Target service: {{input.svc}}

## done
deploying {{steps.ask_env.output.env}}
"#,
    )
    .unwrap();

    let (tx, mut rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
    let broker_c = broker.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let RunEvent::HumanInputRequested {
                request_id,
                prompt,
                ..
            } = ev
            {
                assert_eq!(prompt.as_deref(), Some("Target service: api"));
                let bad = broker_c
                    .human_inputs
                    .submit(&request_id, json!({ "env": "invalid_env" }))
                    .await
                    .expect_err("expected invalid enum error");
                assert!(matches!(bad, DecideError::Validation(_)), "{bad:?}");

                broker_c
                    .human_inputs
                    .submit(&request_id, json!({ "env": "prod" }))
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let run1 = {
        let __trace_id: String = "trc_inp_ok".to_string();
        let __session_id: String = "sess_inp_ok".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = valid_wf;
        let __input = json!({ "svc": "api" });
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = tx.clone();
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "{run1:?}");
    assert_eq!(run1.final_output.as_deref(), Some("deploying prod"));

    // 3. Expired human input routes to `on_error` via `human_input_timeout`
    let timeout_wf = parse_workflow_markdown(
        r#"---
name: input_timeout_wf
steps:
  - id: wait_user
    type: input
    timeout: 150ms
    on_error: fallback
    form_schema:
      type: object
      properties:
        ack: { type: boolean }
      required: ["ack"]
  - id: fallback
    type: end
---

## fallback
timedout={{steps.wait_user.error}}
"#,
    )
    .unwrap();

    let run2 = {
        let __trace_id: String = "trc_inp_to".to_string();
        let __session_id: String = "sess_inp_to".to_string();
        let __workspace = ws_rec;
        let __workflow = timeout_wf;
        let __input = json!({});
        let __source: String = "test".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = tx;
        let __approval_timeout_ms = 5000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "{run2:?}");
    assert!(
        run2.final_output
            .as_deref()
            .unwrap_or("")
            .contains("human_input_timeout"),
        "{:?}",
        run2.final_output
    );
}

#[test]
fn phase3_triggers_static_validation_and_secret_resolution() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let raw = r#"---
name: bad_triggers
model: mock-smart
triggers:
  - type: webhook
  - type: webhook
    id: hook1
    secret: ""
    input:
      x: "{{> shared }}"
  - type: webhook
    id: hook1
    secret: "env:MY_SECRET"
  - type: file_watch
    id: fw1
    paths: []
    events: ["touch"]
    debounce: "50ms"
  - type: file_watch
    id: fw2
    paths: ["inbox/[unclosed*.md"]
  - type: unknown_trigger
    id: bad_type
steps:
  - id: s1
    type: llm
---
## s1
ok
"#;

    let parsed = parse_workflow_markdown(raw).unwrap();
    let mut models = HashSet::new();
    models.insert("mock-smart".to_string());
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(models)
        .with_default_model("mock-smart")
        .with_workspace_dir(ws.path())
        .check_workflow(&parsed);
    let codes: Vec<&str> = diags
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .map(|d| d.code.as_str())
        .collect();
    assert!(codes.contains(&"DUPLICATE_TRIGGER_ID"), "{codes:?}");
    assert!(codes.contains(&"MISSING_WEBHOOK_SECRET"), "{codes:?}");
    assert!(codes.contains(&"INVALID_TRIGGER"), "{codes:?}");
    assert!(codes.contains(&"INVALID_TRIGGER_GLOB"), "{codes:?}");
    assert!(codes.contains(&"PARTIAL_NOT_ALLOWED_HERE"), "{codes:?}");

    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::write(
        home.path().join("secrets.json"),
        r#"{ "HOOK_ENV_SEC": "s3cr3t-v1" }"#,
    )
    .unwrap();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(ws.path()));
    let redactor = SecretRedactor::new();
    assert_eq!(
        resolver.resolve_secret_ref("env:HOOK_ENV_SEC", &redactor).unwrap(),
        "s3cr3t-v1"
    );
    assert_eq!(
        resolver.resolve_secret_ref("literal-secret", &redactor).unwrap(),
        "literal-secret"
    );
    assert_eq!(redactor.redact_str("token=s3cr3t-v1"), "token=[REDACTED]");
}

#[test]
fn phase3_scheduled_jobs_deprecation_and_idempotent_migration() {
    use marklet_core::config::schedules::{
        check_deprecated_scheduled_jobs, load_schedules_file, migrate_scheduled_jobs,
    };
    use marklet_core::config::tools::load_tools_file;
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    let ws = TempDir::new().unwrap();
    std::fs::create_dir_all(ws.path().join("config")).unwrap();
    std::fs::create_dir_all(ws.path().join("workflows")).unwrap();
    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: query_order_db
    type: bash
    description: Lookup order
    command: "/bin/sh"
    args: ["-c", "echo order:{{order_id}}"]
"#,
    )
    .unwrap();
    let legacy_schedules = r#"jobs:
  - id: nightly_echo
    name: Nightly Echo
    schedule: every 5m
    enabled: true
    allow_overlap: true
    target: bash
    command: "echo hi:$DEMO_ENV"
    env:
      DEMO_ENV: "${DEMO_SECRET}"
  - id: sandbox_calc
    schedule: "*/10 * * * *"
    enabled: true
    target: ts
    runtime: sandbox
    code: "export default (i) => ({ n: (i.mult ?? 1) * 21 });"
    args:
      mult: 2
  - id: poll_order
    schedule: "0 9 * * *"
    enabled: false
    target: tool
    tool_name: query_order_db
    args:
      order_id: ORD-2026001
services:
  - id: dev_tunnel
    enabled: false
    command: "sleep 60"
"#;
    std::fs::write(ws.path().join("config/schedules.yaml"), legacy_schedules).unwrap();

    // 1. Offline static check emits DEPRECATED_SCHEDULED_JOBS warning before migration
    let dep_diag = check_deprecated_scheduled_jobs(ws.path())
        .expect("expected DEPRECATED_SCHEDULED_JOBS warning");
    assert_eq!(dep_diag.code, "DEPRECATED_SCHEDULED_JOBS");
    assert_eq!(dep_diag.severity, DiagnosticSeverity::Warning);

    // 2. Auto-migrate
    let report = migrate_scheduled_jobs(ws.path()).unwrap();
    assert!(!report.skipped_empty);
    assert_eq!(report.migrated_jobs, vec!["nightly_echo", "sandbox_calc", "poll_order"]);
    assert_eq!(report.backup_path.as_deref(), Some("config/schedules.yaml.bak"));
    assert_eq!(
        report.updated_tools_file.as_deref(),
        Some("config/tools/migrated-jobs.yaml")
    );
    assert!(check_deprecated_scheduled_jobs(ws.path()).is_none());

    // Backup holds exact original file
    let bak_content = std::fs::read_to_string(ws.path().join("config/schedules.yaml.bak")).unwrap();
    assert_eq!(bak_content, legacy_schedules);

    // schedules.yaml clears jobs and keeps services intact
    let post_sched = load_schedules_file(ws.path()).unwrap();
    assert!(post_sched.jobs.is_empty());
    assert_eq!(post_sched.services.len(), 1);
    assert_eq!(post_sched.services[0].id, "dev_tunnel");

    // Generated workflows validate cleanly with migrated tools loaded
    let tools_file = load_tools_file(ws.path()).unwrap();
    let reg_tools: HashSet<String> = tools_file.tools.iter().map(|t| t.name.clone()).collect();
    assert!(reg_tools.contains("job_nightly_echo"));
    assert!(reg_tools.contains("job_sandbox_calc"));

    for wf_file in [
        "workflows/job_nightly_echo.md",
        "workflows/job_sandbox_calc.md",
        "workflows/job_poll_order.md",
    ] {
        let raw = std::fs::read_to_string(ws.path().join(wf_file)).unwrap();
        let parsed = parse_workflow_markdown(&raw).unwrap_or_else(|d| panic!("{wf_file}: {d:?}"));
        let diags = WorkspaceSnapshot::in_memory()
            .with_tools(reg_tools.iter().cloned())
            .with_workspace_dir(ws.path())
            .check_workflow(&parsed);
        let errs: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .collect();
        assert!(errs.is_empty(), "{wf_file} errors: {errs:?}");
    }

    let echo_md = std::fs::read_to_string(ws.path().join("workflows/job_nightly_echo.md")).unwrap();
    assert!(
        echo_md.contains("# Note: allow_overlap was enabled on legacy job; workflow schedules skip overlapping runs."),
        "{echo_md}"
    );
    let poll_parsed = parse_workflow_markdown(
        &std::fs::read_to_string(ws.path().join("workflows/job_poll_order.md")).unwrap(),
    )
    .unwrap();
    assert!(!poll_parsed.schedule.unwrap().enabled);

    // 3. Second migration run is an idempotent no-op and preserves .bak
    std::fs::write(ws.path().join("config/schedules.yaml.bak"), "# sentinel\n").unwrap();
    let report2 = migrate_scheduled_jobs(ws.path()).unwrap();
    assert!(report2.skipped_empty);
    assert_eq!(
        std::fs::read_to_string(ws.path().join("config/schedules.yaml.bak")).unwrap(),
        "# sentinel\n"
    );
}

#[tokio::test]
async fn phase4_sealed_defaults_static_side_effect_and_budget_ledger() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::workflow::{
        collect_workspace_workflow_names, collect_workspace_workflows,
    };
    use marklet_core::testing::{
        run_workspace_tests, validate_workspace_test_files, RunWorkspaceTestsOptions,
        TestValidationContext,
    };

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    seed_workspace_files(ws.path()).unwrap();
    let wf_dir = ws.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: read_ro
    type: bash
    description: Read-only tool
    require_approval: false
    command: "/bin/echo"
    args: ['{"ok":true,"src":"real_ro"}']
  - name: send_side
    type: bash
    description: Side effect tool
    require_approval: true
    command: "/bin/echo"
    args: ['{"sent":true}']
"#,
    )
    .unwrap();

    std::fs::write(
        &wf_dir.join("wf_side.md"),
        r#"---
name: wf_side
steps:
  - id: act
    type: tool
    tool: send_side
---
"#,
    )
    .unwrap();

    std::fs::write(
        &wf_dir.join("wf_ro.md"),
        r#"---
name: wf_ro
steps:
  - id: read
    type: tool
    tool: read_ro
---
"#,
    )
    .unwrap();

    std::fs::write(
        &wf_dir.join("wf_llm.md"),
        r#"---
name: wf_llm
model: mock-smart
token_budget:
  window: 1h
  max_tokens: 100000
steps:
  - id: ask
    type: llm
---
## ask
Say hello to {{input.name}}
"#,
    )
    .unwrap();

    std::fs::write(
        &wf_dir.join("wf_input.md"),
        r#"---
name: wf_input
steps:
  - id: ask_human
    type: input
    form_schema:
      type: object
      required: [approved]
      properties:
        approved: { type: boolean }
---
## ask_human
Approve?
"#,
    )
    .unwrap();

    // 1. Static validation catches all 5 Phase 4 static error codes
    std::fs::write(
        wf_dir.join("wf_side.test.yaml"),
        r#"workflow: wf_side
cases:
  - name: bad_allow_real_and_static
    input: {}
    allow_real: [send_side, nope_tool]
    mocks:
      tools:
        missing_tool: { output: {} }
      steps:
        missing_step: { output: "x" }
      workflows:
        missing_wf: { output: {} }
    expect:
      status: completed
      assertions:
        - { path: bad_root.x, equals: 1 }
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws.path()).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.path().to_path_buf()));
    registry
        .reload(ws.path(), &tools_file, &resolver, &redactor)
        .await;

    let avail_wfs = collect_workspace_workflow_names(&wf_dir);
    let wf_contracts = collect_workspace_workflows(&wf_dir);
    let reg_tools = registry.registered_names().await;
    let approval_tools = registry.approval_gated_names().await;
    let side_effect_tools = registry.side_effect_names().await;
    let configured_mcp = HashSet::new();
    let static_diags = validate_workspace_test_files(
        ws.path(),
        &TestValidationContext {
            available_workflows: &avail_wfs,
            workflow_contracts: &wf_contracts,
            registered_tools: &reg_tools,
            approval_gated_tools: &approval_tools,
            side_effect_tools: &side_effect_tools,
            configured_mcp_servers: &configured_mcp,
        },
    );
    let codes: HashSet<&str> = static_diags.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains("ALLOW_REAL_SIDE_EFFECT"), "{static_diags:?}");
    assert!(codes.contains("TEST_UNKNOWN_TOOL"), "{static_diags:?}");
    assert!(codes.contains("TEST_UNKNOWN_STEP"), "{static_diags:?}");
    assert!(codes.contains("TEST_UNKNOWN_WORKFLOW"), "{static_diags:?}");
    assert!(codes.contains("TEST_INVALID_ASSERTION"), "{static_diags:?}");

    let models = load_models_for_workspace(home.path(), Some(ws.path())).unwrap();
    let persistent_store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_phase4".to_string(),
        name: "ws_phase4".to_string(),
        path: ws.path().to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    persistent_store.upsert_workspace(&ws_rec).await.unwrap();

    // Runner also refuses the case failing static ALLOW_REAL_SIDE_EFFECT check
    let side_static_res = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: Some("wf_side".to_string()),
        case_filter: None,
        include_callers: false,
        models: models.clone(),
        default_model: None,
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        persistent_store: persistent_store.clone(),
    })
    .await
    .unwrap();
    assert_eq!(side_static_res.failed, 1);
    assert!(
        side_static_res.results[0]
            .failures
            .iter()
            .any(|f| f.contains("ALLOW_REAL_SIDE_EFFECT")),
        "{:?}",
        side_static_res.results
    );

    // 2. Runtime unmocked refusals + allow_real + mocked side-effect approval recording + real LLM budget ledger
    std::fs::write(
        wf_dir.join("wf_side.test.yaml"),
        r#"cases:
  - name: unmocked_side
    input: {}
    expect:
      status: completed
  - name: mocked_side_records_approval
    input: {}
    mocks:
      tools:
        send_side: { output: { sent: true, mocked: true } }
    expect:
      status: completed
      approvals: [send_side]
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("wf_ro.test.yaml"),
        r#"cases:
  - name: unmocked_ro
    input: {}
    expect:
      status: completed
  - name: allow_real_ro
    input: {}
    allow_real: [read_ro]
    expect:
      status: completed
      assertions:
        - { path: steps.read.output.src, equals: "real_ro" }
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("wf_llm.test.yaml"),
        r#"cases:
  - name: unmocked_llm
    input: { name: "Alice" }
    expect:
      status: completed
  - name: real_llm_records_budget
    input: { name: "Alice" }
    allow_real_llm: true
    expect:
      status: completed
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("wf_input.test.yaml"),
        r#"cases:
  - name: unmocked_input
    input: {}
    expect:
      status: completed
  - name: mocked_input_ok
    input: {}
    mocks:
      steps:
        ask_human: { output: { approved: true } }
    expect:
      status: completed
      assertions:
        - { path: steps.ask_human.output.approved, equals: true }
"#,
    )
    .unwrap();

    let all_summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: None,
        case_filter: None,
        include_callers: false,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store: persistent_store.clone(),
    })
    .await
    .unwrap();

    let by_key: BTreeMap<(String, String), _> = all_summary
        .results
        .into_iter()
        .map(|r| ((r.workflow.clone(), r.case_name.clone()), r))
        .collect();

    assert!(
        by_key[&("wf_side".into(), "unmocked_side".into())].failures[0]
            .contains("unmocked_side_effect_tool"),
        "{:?}",
        by_key[&("wf_side".into(), "unmocked_side".into())]
    );
    assert!(by_key[&("wf_side".into(), "mocked_side_records_approval".into())].passed);

    let ro_fail = &by_key[&("wf_ro".into(), "unmocked_ro".into())].failures[0];
    assert!(
        ro_fail.contains(
            "tool read_ro is not mocked in case unmocked_ro (add mocks.tools.read_ro or allow_real: [read_ro])"
        ),
        "{ro_fail}"
    );
    assert!(
        by_key[&("wf_ro".into(), "allow_real_ro".into())].passed,
        "{:?}",
        by_key[&("wf_ro".into(), "allow_real_ro".into())]
    );

    assert!(
        by_key[&("wf_llm".into(), "unmocked_llm".into())].failures[0].contains("unmocked_llm_step"),
        "{:?}",
        by_key[&("wf_llm".into(), "unmocked_llm".into())]
    );
    assert!(by_key[&("wf_llm".into(), "real_llm_records_budget".into())].passed);

    assert!(
        by_key[&("wf_input".into(), "unmocked_input".into())].failures[0]
            .contains("unmocked_input_step"),
        "{:?}",
        by_key[&("wf_input".into(), "unmocked_input".into())]
    );
    assert!(
        by_key[&("wf_input".into(), "mocked_input_ok".into())].passed,
        "{:?}",
        by_key[&("wf_input".into(), "mocked_input_ok".into())]
    );

    // Persistent sessions remain clean (0 test runs recorded), while real LLM updated test_token_usage
    let sessions = persistent_store
        .list_session_summaries(Some("ws_phase4"), None, None, 20)
        .await
        .unwrap();
    assert!(sessions.is_empty(), "test runs leaked into persistent sessions: {sessions:?}");

    let since = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let (used_tokens, _) = persistent_store
        .workflow_window_token_usage("ws_phase4", "wf_llm", &since, None)
        .await
        .unwrap();
    assert!(used_tokens > 0, "expected real_llm test to update token ledger");
}

#[tokio::test]
async fn phase4_sequence_repeats_last_item_and_nested_qualified_step_mocks() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::testing::{run_workspace_tests, RunWorkspaceTestsOptions};

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    seed_workspace_files(ws.path()).unwrap();
    let wf_dir = ws.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: query_jira
    type: bash
    description: Jira query
    command: 'echo "{}"'
"#,
    )
    .unwrap();

    // Child workflow loops calling query_jira + LLM evaluate
    std::fs::write(
        wf_dir.join("jira_query_loop.md"),
        r#"---
name: jira_query_loop
steps:
  - id: fetch
    type: tool
    tool: query_jira
  - id: evaluate
    type: llm
    output_schema:
      type: object
      required: [satisfied]
      properties:
        satisfied: { type: boolean }
  - id: check
    type: branch
    on: "{{steps.evaluate.output.satisfied}}"
    cases:
      "true": __end__
      "false": fetch
---
## evaluate
Evaluate jira items
"#,
    )
    .unwrap();

    // Parent workflow calls child workflow + runs root LLM + hits mocked tool 3 times
    std::fs::write(
        wf_dir.join("parent_loop.md"),
        r#"---
name: parent_loop
steps:
  - id: plan
    type: llm
  - id: run_loop
    type: workflow
    workflow: jira_query_loop
  - id: extra_fetch
    type: tool
    tool: query_jira
---
## plan
Make a plan
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("parent_loop.test.yaml"),
        r#"workflow: parent_loop
cases:
  - name: repeat_last_and_nested_step
    input: {}
    mocks:
      tools:
        query_jira:
          sequence:
            - output: { item: "first" }
            - output: { item: "second" }
      steps:
        plan:
          output: "planned"
        jira_query_loop/evaluate:
          sequence:
            - output: { satisfied: false }
            - output: { satisfied: true }
    expect:
      status: completed
      path: [plan, run_loop, extra_fetch]
      assertions:
        - { path: steps.plan.output, equals: "planned" }
        - { path: steps.extra_fetch.output.item, equals: "second" }
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws.path()).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.path().to_path_buf()));
    registry
        .reload(ws.path(), &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(ws.path())).unwrap();
    let persistent_store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_seq".to_string(),
        name: "ws_seq".to_string(),
        path: ws.path().to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };

    let summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec,
        workflow_filter: Some("parent_loop".to_string()),
        case_filter: None,
        include_callers: false,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store,
    })
    .await
    .unwrap();

    assert_eq!(summary.passed, 1, "{summary:?}");
    assert_eq!(summary.failed, 0);
}

#[tokio::test]
async fn phase4_trace_to_test_roundtrip_and_caller_regression() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::testing::{
        run_workspace_tests, save_run_as_test_case, RunWorkspaceTestsOptions, WorkflowTestFile,
    };

    let home = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    seed_workspace_files(ws.path()).unwrap();
    let wf_dir = ws.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        ws.path().join("config/tools.yaml"),
        r#"tools:
  - name: notify_ops
    type: bash
    description: Send notification
    require_approval: true
    command: "/bin/echo"
    args: ['{"notified":true}']
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("route_callee.md"),
        r#"---
name: route_callee
output_schema:
  type: object
  required: [route]
  properties:
    route: { type: string }
steps:
  - id: pick_route
    type: branch
    on: "{{input.mode}}"
    cases:
      auto: fast_end
      default: slow_end
  - id: fast_end
    type: end
  - id: slow_end
    type: end
---
## fast_end
{"route":"fast"}

## slow_end
{"route":"slow"}
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("top_caller.md"),
        r#"---
name: top_caller
model: mock-smart
output_schema:
  type: object
  required: [status]
  properties:
    status: { type: string }
steps:
  - id: prep
    type: llm
  - id: call_callee
    type: workflow
    workflow: route_callee
    args:
      mode: "auto"
  - id: route
    type: branch
    on: "{{steps.call_callee.output.route}}"
    cases:
      fast: notify
      slow: fallback
  - id: notify
    type: tool
    tool: notify_ops
    next: finalize
  - id: fallback
    type: end
    terminal: true
  - id: finalize
    type: end
    terminal: true
---
## prep
Prepare check

## notify
- channel: ops

## fallback
{"status":"fallback"}

## finalize
{"status":"ok"}
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws.path()).unwrap();
    let resolver = Arc::new(SecretResolver::new(home.path().to_path_buf(), Some(ws.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.path().to_path_buf()));
    registry
        .reload(ws.path(), &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(home.path(), Some(ws.path())).unwrap();
    let persistent_store = Arc::new(TursoStore::open(&home.path().join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_rt".to_string(),
        name: "ws_rt".to_string(),
        path: ws.path().to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    persistent_store.upsert_workspace(&ws_rec).await.unwrap();

    let (events_tx, _) = broadcast::channel::<RunEvent>(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), persistent_store.clone()));
    let broker_c = broker.clone();
    let store_c = persistent_store.clone();
    let approver = tokio::spawn(async move {
        for _ in 0..40 {
            let pending = store_c.list_pending_approvals().await.unwrap();
            if let Some(first) = pending.first() {
                let _ = broker_c
                    .decide_checked(
                        &first.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: None,
                            decided_by: "test".to_string(),
                            edited_args: None,
                        },
                    )
                    .await;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    });

    let caller_wf = parse_workflow_markdown(&std::fs::read_to_string(wf_dir.join("top_caller.md")).unwrap()).unwrap();
    let run = {
        let __trace_id: String = "trc_roundtrip_1".to_string();
        let __session_id: String = "ses_roundtrip_1".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = caller_wf;
        let __input = json!({});
        let __source: String = "manual".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = persistent_store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    approver.await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{run:?}");

    let saved = save_run_as_test_case(&persistent_store, &ws_rec, &run.trace_id)
        .await
        .unwrap();
    assert_eq!(saved.file, "workflows/top_caller.test.yaml");
    assert!(saved.case_name.starts_with("from run trc_roun "), "{}", saved.case_name);

    let generated_raw = std::fs::read_to_string(ws.path().join(&saved.file)).unwrap();
    let generated_tf: WorkflowTestFile = serde_yaml::from_str(&generated_raw).unwrap();
    let gen_case = &generated_tf.cases[0];
    assert!(gen_case.expect.assertions.is_empty());
    assert!(gen_case.mocks.workflows.is_empty());
    assert!(gen_case.mocks.steps.contains_key("prep"));
    assert!(gen_case.mocks.tools.contains_key("notify_ops"));
    assert_eq!(gen_case.expect.approvals, Some(vec!["notify_ops".to_string()]));
    assert_eq!(gen_case.expect.output_schema_valid, Some(true));

    // Replay generated test case -> PASSES
    let pass_summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: Some("top_caller".to_string()),
        case_filter: None,
        include_callers: false,
        models: models.clone(),
        default_model: None,
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        persistent_store: persistent_store.clone(),
    })
    .await
    .unwrap();
    assert_eq!(pass_summary.passed, 1, "{pass_summary:?}");

    // Also verify workflows whose `llm` step invokes an approval-gated tool round-trip cleanly on replay
    std::fs::write(
        wf_dir.join("llm_approval_wf.md"),
        r#"---
name: llm_approval_wf
model: mock-smart
steps:
  - id: handle
    type: llm
    tools: [notify_ops]
---
## handle
Notify ops team
"#,
    )
    .unwrap();
    let llm_wf = parse_workflow_markdown(&std::fs::read_to_string(wf_dir.join("llm_approval_wf.md")).unwrap()).unwrap();
    let (ev_tx2, _) = broadcast::channel::<RunEvent>(64);
    let broker2 = Arc::new(ApprovalBroker::new(ev_tx2.clone(), persistent_store.clone()));
    let store_c2 = persistent_store.clone();
    let broker2_c = broker2.clone();
    let approver2 = tokio::spawn(async move {
        for _ in 0..40 {
            let pending = store_c2.list_pending_approvals().await.unwrap();
            if let Some(first) = pending.first() {
                let _ = broker2_c
                    .decide_checked(
                        &first.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: None,
                            decided_by: "test".to_string(),
                            edited_args: None,
                        },
                    )
                    .await;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    });
    let llm_run = {
        let __trace_id: String = "trc_llm_apr_1".to_string();
        let __session_id: String = "ses_llm_apr_1".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = llm_wf;
        let __input = json!({});
        let __source: String = "manual".to_string();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = persistent_store.clone();
        let __approval_broker = broker2;
        let __events_tx = ev_tx2;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    approver2.await.unwrap();
    assert_eq!(llm_run.status, RunStatus::Completed, "{llm_run:?}");
    save_run_as_test_case(&persistent_store, &ws_rec, &llm_run.trace_id)
        .await
        .unwrap();
    let llm_replay = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: Some("llm_approval_wf".to_string()),
        case_filter: None,
        include_callers: false,
        models: models.clone(),
        default_model: None,
        registry: registry.clone(),
        resolver: resolver.clone(),
        redactor: redactor.clone(),
        persistent_store: persistent_store.clone(),
    })
    .await
    .unwrap();
    assert_eq!(llm_replay.passed, 1, "{llm_replay:?}");
    assert_eq!(llm_replay.failed, 0, "{llm_replay:?}");

    // Mutate callee Case Map (`auto: slow_end`) so route diverges -> caller test FAILS!
    let mutated_callee = std::fs::read_to_string(wf_dir.join("route_callee.md"))
        .unwrap()
        .replace("auto: fast_end", "auto: slow_end");
    std::fs::write(wf_dir.join("route_callee.md"), mutated_callee).unwrap();

    let fail_summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec,
        workflow_filter: Some("route_callee".to_string()),
        case_filter: None,
        include_callers: true,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store,
    })
    .await
    .unwrap();
    assert_eq!(fail_summary.failed, 1, "{fail_summary:?}");
    let failures = &fail_summary.results[0].failures;
    assert!(
        failures.iter().any(|f| f.contains("expected path") || f.contains("expected branch")),
        "{failures:?}"
    );
}

#[test]
fn phase4_transitive_caller_reverse_graph() {
    use marklet_core::testing::collect_affected_workflows;

    let ws = TempDir::new().unwrap();
    let wf_dir = ws.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        wf_dir.join("B.md"),
        r#"---
name: B
description: Shared callee
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties: {}
steps:
  - id: done
    type: end
---
## done
{}
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("A.md"),
        r#"---
name: A
steps:
  - id: route_to_b
    type: workflow
    on: "{{input.k}}"
    cases:
      k: B
---
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("C.md"),
        r#"---
name: C
model: mock-smart
steps:
  - id: agent
    type: llm
    workflows: [B]
---
## agent
Call B
"#,
    )
    .unwrap();

    std::fs::write(
        wf_dir.join("D.md"),
        r#"---
name: D
steps:
  - id: call_a
    type: workflow
    workflow: A
---
"#,
    )
    .unwrap();

    let affected = collect_affected_workflows(&wf_dir, "B");
    let set: HashSet<String> = affected.iter().cloned().collect();
    assert_eq!(affected[0], "B");
    assert!(set.contains("B"), "{affected:?}");
    assert!(set.contains("A"), "{affected:?}");
    assert!(set.contains("C"), "{affected:?}");
    assert!(set.contains("D"), "{affected:?}");
}

#[tokio::test]
async fn ts_sandbox_fetch_allowlist_redirects_and_secret_redaction() {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::{ToolConfig, ToolType, TsRuntime};
    use marklet_core::registry::ts::execute_ts_tool_with_policy;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_test_server(
        expected_auth: String,
        forbidden_port: Option<u16>,
    ) -> (u16, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let expected = expected_auth.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 1024];
                    let header_end;
                    loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                    }

                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let mut content_len: usize = 0;
                    let mut auth_header = String::new();
                    for line in head.lines().skip(1) {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            } else if k.eq_ignore_ascii_case("authorization") {
                                auth_header = v.trim().to_string();
                            }
                        }
                    }
                    let mut remaining = content_len.saturating_sub(buf.len() - header_end);
                    while remaining > 0 {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        remaining = remaining.saturating_sub(n);
                    }
                    let req_body = String::from_utf8_lossy(&buf[header_end..header_end + content_len]).to_string();
                    let req_line = head.lines().next().unwrap_or("");
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/");

                    let response = if path.starts_with("/redirect-evil") {
                        let target = forbidden_port.unwrap_or(1);
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target}/pwn\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    } else if path.starts_with("/redirect-ok") {
                        "HTTP/1.1 302 Found\r\nLocation: /ok?redirected=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    } else if path.starts_with("/loop") {
                        "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    } else {
                        let auth_matched = auth_header == expected;
                        let body = json!({
                            "ok": true,
                            "path": path,
                            "authMatched": auth_matched,
                            "echoBody": req_body,
                        })
                        .to_string();
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    };
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (port, hits, handle)
    }

    let (forbidden_port, forbidden_hits, forbidden_handle) =
        spawn_test_server("Bearer super_secret_token_999".to_string(), None).await;
    let (allowed_port, allowed_hits, allowed_handle) =
        spawn_test_server("Bearer super_secret_token_999".to_string(), Some(forbidden_port)).await;

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("sandbox-http-ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::write(ws_dir.join(".env"), "SANDBOX_SECRET=super_secret_token_999\n").unwrap();

    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir));
    let mut env = BTreeMap::new();
    env.insert("API_TOKEN".to_string(), "${SANDBOX_SECRET}".to_string());

    let make_cfg = |code: &str, tool_allowed: Vec<String>| ToolConfig {
        name: "sandbox_fetch_probe".to_string(),
        display_name: None,
        tool_type: ToolType::Ts,
        description: "sandbox fetch probe".to_string(),
        command: None,
        args: Vec::new(),
        requires_bins: Vec::new(),
        cwd: None,
        runtime: Some(TsRuntime::Sandbox),
        script: None,
        code: Some(code.to_string()),
        env: env.clone(),
        allowed_hosts: tool_allowed,
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 5000,
        max_output_chars: 4000,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: Some(json!({ "type": "object", "properties": { "path": { "type": "string" } } })),
        output_schema: None,
        source_file: None,
    };

    let fetch_code = format!(
        r#"
export default async function (input: {{ path?: string }}, ctx: any) {{
  const params = new URLSearchParams({{ q: "hello world" }});
  const headers = new Headers({{ Authorization: "Bearer " + ctx.env.API_TOKEN, "X-Test": "1" }});
  const url = "http://127.0.0.1:{allowed_port}" + (input.path || "/ok") + "?" + params.toString();
  const res = await ctx.fetch(url, {{ method: "POST", headers, body: "ping-payload" }});
  const data = await res.json();
  return {{
    status: res.status,
    redirected: res.redirected,
    ok: data.ok,
    authMatched: data.authMatched,
    path: data.path,
    echoBody: data.echoBody,
    leaked: ctx.env.API_TOKEN,
  }};
}}
"#
    );

    // 1. Empty workspace allowlist denies all outbound HTTP before connecting.
    let cfg = make_cfg(&fetch_code, Vec::new());
    let denied_empty = execute_ts_tool_with_policy(
        &cfg,
        &json!({ "path": "/ok" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &[],
        None,
    )
    .await;
    assert!(!denied_empty.is_ok(), "{denied_empty:?}");
    let denied_empty_text = denied_empty.into_tool_content();
    assert!(
        denied_empty_text.contains("ERR_ACCESS_DENIED"),
        "{denied_empty_text}"
    );
    assert_eq!(allowed_hits.load(Ordering::SeqCst), 0);

    // 2. Tool-level allowed_hosts narrows workspace allowlist (intersection semantics).
    let narrowed_cfg = make_cfg(&fetch_code, vec!["api.github.com".to_string()]);
    let ws_allow = vec![format!("127.0.0.1:{allowed_port}")];
    let denied_narrow = execute_ts_tool_with_policy(
        &narrowed_cfg,
        &json!({ "path": "/ok" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &ws_allow,
        None,
    )
    .await;
    assert!(!denied_narrow.is_ok(), "{denied_narrow:?}");
    let denied_narrow_text = denied_narrow.into_tool_content();
    assert!(
        denied_narrow_text.contains("ERR_ACCESS_DENIED"),
        "{denied_narrow_text}"
    );
    assert_eq!(allowed_hits.load(Ordering::SeqCst), 0);

    // 3. Matching workspace + tool allowlist executes fetch with Headers/URLSearchParams & redacts secrets.
    let allowed_cfg = make_cfg(&fetch_code, vec![format!("127.0.0.1:{allowed_port}")]);
    let ok_res = execute_ts_tool_with_policy(
        &allowed_cfg,
        &json!({ "path": "/ok" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &ws_allow,
        None,
    )
    .await;
    assert!(ok_res.is_ok(), "{ok_res:?}");
    let out_text = ok_res.into_tool_content();
    assert!(!out_text.contains("super_secret_token_999"), "{out_text}");
    let parsed: serde_json::Value = serde_json::from_str(&out_text).unwrap();
    assert_eq!(parsed["status"], 200);
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["authMatched"], true);
    assert_eq!(parsed["echoBody"], "ping-payload");
    assert_eq!(parsed["leaked"], "[REDACTED]");

    // 4. Redirect to forbidden host is blocked BEFORE connecting to the redirect target.
    let evil_res = execute_ts_tool_with_policy(
        &allowed_cfg,
        &json!({ "path": "/redirect-evil" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &ws_allow,
        None,
    )
    .await;
    assert!(!evil_res.is_ok(), "{evil_res:?}");
    let evil_text = evil_res.into_tool_content();
    assert!(
        evil_text.contains("ERR_ACCESS_DENIED"),
        "{evil_text}"
    );
    assert_eq!(
        forbidden_hits.load(Ordering::SeqCst),
        0,
        "redirect target host must never receive a connection"
    );

    // 5. Redirect within allowlisted origin succeeds and marks redirected = true.
    let redir_ok = execute_ts_tool_with_policy(
        &allowed_cfg,
        &json!({ "path": "/redirect-ok" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &ws_allow,
        None,
    )
    .await;
    assert!(redir_ok.is_ok(), "{redir_ok:?}");
    let redir_text = redir_ok.into_tool_content();
    let redir_val: serde_json::Value = serde_json::from_str(&redir_text).unwrap();
    assert_eq!(redir_val["redirected"], true);
    assert_eq!(redir_val["ok"], true);

    // 6. Infinite redirect loop stops at max hops.
    let loop_res = execute_ts_tool_with_policy(
        &allowed_cfg,
        &json!({ "path": "/loop" }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &ws_allow,
        None,
    )
    .await;
    assert!(!loop_res.is_ok(), "{loop_res:?}");
    let loop_text = loop_res.into_tool_content();
    assert!(
        loop_text.contains("ERR_TOO_MANY_REDIRECTS"),
        "{loop_text}"
    );

    allowed_handle.abort();
    forbidden_handle.abort();
}

#[tokio::test]
async fn ts_sandbox_wecom_mermaid_render_and_multi_webhook_broadcast() {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::{ToolConfig, ToolType, TsRuntime};
    use marklet_core::registry::ts::execute_ts_tool_with_policy;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_srv = seen.clone();

    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let seen_conn = seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(4096);
                let mut tmp = [0u8; 1024];
                let header_end;
                loop {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let raw_path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let path = raw_path.split('?').next().unwrap_or(&raw_path).to_string();
                let content_len: usize = head
                    .lines()
                    .skip(1)
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body_val: serde_json::Value =
                    serde_json::from_slice(&buf[header_end..header_end + content_len])
                        .unwrap_or(serde_json::Value::Null);
                seen_conn.lock().unwrap().push((path.clone(), body_val));
                let resp_body = if path == "/charts/api/charts/short-links" {
                    r#"{"id":"abc123","format":"png"}"#.to_string()
                } else {
                    r#"{"errcode":0,"errmsg":"ok"}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    let home = TempDir::new().unwrap();
    let ws_dir = home.path().join("wecom-generic-ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws_dir));

    let code = r#"
export default async function (input: Record<string, unknown>, ctx: any) {
  const urls = [...new Set(String(input.webhook_url ?? "").split(/[\r\n,，]+/).map((s) => s.trim()).filter(Boolean))];
  const baseUrl = String(ctx.env.CHARTS_BASE_URL ?? "").replace(/\/+$/, "");
  let content = String(input.content ?? "").trim().replace(/<br\s*\/?>/gi, "\n");
  const re = /```mermaid[^\S\r\n]*\r?\n([\s\S]*?)```/gi;
  let out = "";
  let cursor = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(content)) !== null) {
    out += content.slice(cursor, m.index);
    cursor = re.lastIndex;
    const src = m[1].trim();
    const r = await ctx.fetch(`${baseUrl}/api/charts/short-links?format=png`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ type: "mermaid", source: src, font_family: ctx.env.CHARTS_DEFAULT_FONT }),
    });
    const d = JSON.parse(await r.text());
    const shortUrl = `${baseUrl}/s/${d.id}`;
    out += `![图表](${shortUrl})\n[查看高清图表](${shortUrl})`;
  }
  out += content.slice(cursor);
  const mention = String(input.mention ?? "").trim();
  if (mention && !out.slice(0, 200).includes(mention)) {
    out = `${mention}\n\n${out}`;
  }
  for (const u of urls) {
    await ctx.fetch(u, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ msgtype: "markdown_v2", markdown_v2: { content: out } }),
    });
  }
  return { ok: true, webhooks_sent: urls.length, rendered: out };
}
"#;

    let mut env = BTreeMap::new();
    env.insert(
        "CHARTS_BASE_URL".to_string(),
        format!("http://127.0.0.1:{port}/charts"),
    );
    env.insert("CHARTS_DEFAULT_FONT".to_string(), "Noto Sans SC".to_string());

    let cfg = ToolConfig {
        name: "wecom_notify_generic".to_string(),
        display_name: None,
        tool_type: ToolType::Ts,
        description: "generic sandbox notify".to_string(),
        command: None,
        args: Vec::new(),
        requires_bins: Vec::new(),
        cwd: None,
        runtime: Some(TsRuntime::Sandbox),
        script: None,
        code: Some(code.to_string()),
        env,
        allowed_hosts: vec![format!("127.0.0.1:{port}")],
        url: None,
        method: None,
        headers: BTreeMap::new(),
        body: None,
        pagination: None,
        poll: None,
        connection: None,
        connections: Vec::new(),
        query: None,
        timeout_ms: 5000,
        max_output_chars: 4000,
        require_approval: false,
        side_effect: false,
        approval_timeout: None,
        parameters: None,
        output_schema: None,
        source_file: None,
    };

    let res = execute_ts_tool_with_policy(
        &cfg,
        &json!({
            "webhook_url": format!("http://127.0.0.1:{port}/hook-a, http://127.0.0.1:{port}/hook-b"),
            "mention": "@张三",
            "content": "主流程说明<br>如下：\n```mermaid\nflowchart TD\n  A-->B\n```\n请查收。"
        }),
        &ws_dir,
        &resolver,
        &SecretRedactor::new(),
        &[format!("127.0.0.1:{port}")],
        None,
    )
    .await;
    srv.abort();

    assert!(res.is_ok(), "{res:?}");
    let out: serde_json::Value = serde_json::from_str(&res.into_tool_content()).unwrap();
    assert_eq!(out["webhooks_sent"], 2);
    let rendered = out["rendered"].as_str().unwrap();
    assert!(rendered.starts_with("@张三\n\n"));
    assert!(!rendered.contains("```mermaid"));
    assert!(!rendered.contains("<br>"));
    assert!(rendered.contains(&format!("![图表](http://127.0.0.1:{port}/charts/s/abc123)")));

    let hits = seen.lock().unwrap();
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert_eq!(hits[0].0, "/charts/api/charts/short-links");
    assert_eq!(hits[0].1["font_family"], "Noto Sans SC");
    assert_eq!(hits[1].0, "/hook-a");
    assert_eq!(hits[2].0, "/hook-b");
    assert_eq!(hits[1].1["markdown_v2"]["content"], rendered);
    assert_eq!(hits[2].1["markdown_v2"]["content"], rendered);
}

async fn seed_phase6a_orders_db(db_path: &std::path::Path, extra_rows: usize) {
    let db = marklet_core::store::db::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_email TEXT NOT NULL, total_cents INTEGER NOT NULL, status TEXT NOT NULL);",
        (),
    )
    .await
    .unwrap();
    conn.execute("CREATE TABLE customers (id INTEGER PRIMARY KEY, ssn TEXT NOT NULL);", ())
        .await
        .unwrap();
    conn.execute("CREATE TABLE channels (id INTEGER PRIMARY KEY, label TEXT NOT NULL);", ())
        .await
        .unwrap();
    conn.execute(
        "INSERT INTO orders (id, customer_email, total_cents, status) VALUES (1, 'alice@acme.com', 4200, 'paid'), (2, 'bob@acme.com', 1500, 'pending');",
        (),
    )
    .await
    .unwrap();
    for idx in 3..=(2 + extra_rows as i64) {
        conn.execute(
            "INSERT INTO orders (id, customer_email, total_cents, status) VALUES (?, ?, ?, ?);",
            marklet_core::store::db::params![idx, format!("u{idx}@acme.com"), idx * 100, "paid"],
        )
        .await
        .unwrap();
    }
    conn.execute("INSERT INTO customers (id, ssn) VALUES (1, '000-11-2222');", ())
        .await
        .unwrap();
    conn.execute("INSERT INTO channels (id, label) VALUES (1, 'web');", ())
        .await
        .unwrap();
}

#[tokio::test]
async fn phase6a_adhoc_sql_describe_and_all_9_rejection_rules() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    let db_path = ws.join("orders.sqlite");
    seed_phase6a_orders_db(&db_path, 0).await;

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: analytics
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://orders.sqlite
    max_rows: 10
    adhoc:
      enabled: true
      tables:
        orders:
          description: "Customer orders"
          columns:
            - id
            - name: total_cents
              description: "Order total in cents"
            - status
            - ghost_col
        channels:
          columns: "*"
  - name: pg_readonly
    kind: sql
    driver: postgres
    access: read
    url: postgres://user:pass@127.0.0.1:5432/unused
    max_rows: 10
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id, total_cents]
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::standalone(ws.to_path_buf());
    registry
        .reload(ws, &tools_file, &resolver, &redactor)
        .await;

    let names = registry.registered_names().await;
    assert!(names.contains("analytics.describe"), "{names:?}");
    assert!(names.contains("analytics.query"), "{names:?}");

    // 1. `<c>.describe` omits `customers` and `orders.customer_email`, marks missing `ghost_col`, and has zero sample rows.
    let desc_res = registry
        .execute("analytics.describe", &json!({}), &resolver, &redactor)
        .await;
    assert!(desc_res.is_ok(), "{desc_res:?}");
    let desc_raw = desc_res.into_tool_content();
    assert!(!desc_raw.contains("customers"), "{desc_raw}");
    assert!(!desc_raw.contains("customer_email"), "{desc_raw}");
    assert!(!desc_raw.contains("alice@acme.com"), "{desc_raw}");
    assert!(!desc_raw.contains("000-11-2222"), "{desc_raw}");
    let desc: serde_json::Value = serde_json::from_str(&desc_raw).unwrap();
    assert_eq!(desc["dialect"], "sqlite");
    let orders_tbl = desc["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "orders")
        .unwrap();
    assert_eq!(orders_tbl["description"], "Customer orders");
    let cols = orders_tbl["columns"].as_array().unwrap();
    let col_names: Vec<&str> = cols.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(col_names, vec!["id", "total_cents", "status", "ghost_col"]);
    assert_eq!(cols[1]["description"], "Order total in cents");
    assert_eq!(cols[3]["missing"], true);

    // Filter requesting non-allowlisted `customers` returns only allowlisted `orders`
    let filt_res = registry
        .execute(
            "analytics.describe",
            &json!({ "tables": ["orders", "customers"] }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(filt_res.is_ok(), "{filt_res:?}");
    let filt_val: serde_json::Value = serde_json::from_str(&filt_res.into_tool_content()).unwrap();
    assert_eq!(filt_val["tables"].as_array().unwrap().len(), 1);
    assert_eq!(filt_val["tables"][0]["name"], "orders");

    // 2. All 9 AST `sql_rejected` rules (must fail pre-DB with `sql_rejected: <rule>: ...`)
    let cases = vec![
        ("multiple_statements", "analytics.query", "SELECT id FROM orders; SELECT 1", "orders"),
        ("not_select", "analytics.query", "DELETE FROM orders", "DELETE"),
        ("not_select", "analytics.query", "WITH d AS (DELETE FROM orders) SELECT id FROM d", "not_select"),
        ("locking_clause", "pg_readonly.query", "SELECT id FROM orders FOR UPDATE", "FOR UPDATE"),
        ("locking_clause", "analytics.query", "SELECT id FROM orders FOR UPDATE", "locking_clause"),
        ("table_not_allowed", "analytics.query", "SELECT id FROM customers", "customers"),
        ("table_not_allowed", "analytics.query", "WITH secret AS (SELECT id FROM customers) SELECT id FROM secret", "customers"),
        ("table_not_allowed", "analytics.query", "SELECT id FROM orders WHERE id IN (SELECT id FROM customers)", "customers"),
        ("column_not_allowed", "analytics.query", "SELECT customer_email FROM orders", "customer_email"),
        ("column_not_allowed", "analytics.query", "SELECT id FROM orders WHERE EXISTS (SELECT 1 FROM orders o2 WHERE o2.customer_email = 'alice@acme.com')", "customer_email"),
        ("wildcard_not_allowed", "analytics.query", "SELECT * FROM orders", "*"),
        ("wildcard_not_allowed", "analytics.query", "SELECT o.* FROM orders o", "o.*"),
        ("ambiguous_column", "analytics.query", "SELECT id FROM orders JOIN channels ON orders.id = channels.id", "id"),
        ("system_catalog", "analytics.query", "SELECT name FROM sqlite_master", "sqlite_master"),
        ("system_catalog", "analytics.query", "SELECT * FROM information_schema.tables", "information_schema.tables"),
        ("function_not_allowed", "analytics.query", "SELECT pg_sleep(1) FROM orders", "pg_sleep"),
        ("function_not_allowed", "analytics.query", "SELECT load_extension('bad') FROM orders", "load_extension"),
    ];
    for (rule, tool_name, sql, expected_ident) in cases {
        let res = registry
            .execute(tool_name, &json!({ "sql": sql }), &resolver, &redactor)
            .await;
        assert!(!res.is_ok(), "expected {rule} rejection for `{sql}`, got: {res:?}");
        let msg = res.into_tool_content();
        let expected_prefix = format!("sql_rejected: {rule}:");
        assert!(
            msg.starts_with(&expected_prefix),
            "expected `{expected_prefix}` for `{sql}`, got: {msg}"
        );
        assert!(
            msg.contains(expected_ident),
            "expected identifier `{expected_ident}` in `{msg}`"
        );
    }

    // Valid queries pass: COUNT(*) on restricted table, `*` on `columns: "*"`, CTE over allowed columns, qualified JOIN
    for ok_sql in [
        "SELECT COUNT(*) AS n FROM orders",
        "SELECT * FROM channels",
        "WITH paid AS (SELECT id, total_cents FROM orders WHERE status = 'paid') SELECT id, total_cents FROM paid",
        "SELECT orders.id, channels.label FROM orders JOIN channels ON orders.id = channels.id",
    ] {
        let res = registry
            .execute("analytics.query", &json!({ "sql": ok_sql }), &resolver, &redactor)
            .await;
        assert!(res.is_ok(), "expected `{ok_sql}` to succeed, got: {res:?}");
    }

    // Verify `DELETE FROM orders` never touched the DB rows
    let db = marklet_core::store::db::Builder::new_local(db_path.to_str().unwrap())
        .read_only(true)
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let mut rows = conn.query("SELECT COUNT(*) FROM orders", ()).await.unwrap();
    let count: i64 = rows.next().await.unwrap().unwrap().get(0).unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn phase6a_limit_rewrite_readonly_tx_and_traces() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    let db_path = ws.join("orders.sqlite");
    seed_phase6a_orders_db(&db_path, 23).await;

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: analytics
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://orders.sqlite
    max_rows: 10
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id, total_cents, status]
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        "tools: []\n",
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry
        .reload(ws, &tools_file, &resolver, &redactor)
        .await;

    // Run workflow with missing LIMIT and oversized LIMIT 9999 + small LIMIT 3
    let wf = parse_workflow_markdown(
        r#"---
name: sql_limit_wf
model: mock-smart
allowed_actors: ["*"]
steps:
  - id: no_limit
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id, total_cents FROM orders ORDER BY id"
  - id: big_limit
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id FROM orders ORDER BY id LIMIT 9999"
  - id: small_limit
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id FROM orders ORDER BY id LIMIT 3"
    terminal: true
---
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_sql_limit".to_string(),
        name: "ws_sql_limit".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let run = {
        let __trace_id: String = "trc_sql_limit".to_string();
        let __session_id: String = "ses_sql_limit".to_string();
        let __workspace = ws_rec;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "cli".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "err: {:?}", run.error);

    let detail = store.get_run_detail("trc_sql_limit").await.unwrap().unwrap();
    let tc0 = &detail.steps[0].tool_calls[0];
    assert_eq!(tc0.limit_applied, Some(true));
    assert_eq!(tc0.row_count, Some(10));
    assert!(
        tc0.executed_sql.as_deref().unwrap().ends_with("LIMIT 10"),
        "{:?}",
        tc0.executed_sql
    );
    assert_eq!(tc0.result_preview.as_ref().unwrap().as_array().unwrap().len(), 10);
    assert_eq!(tc0.sources[0].limit_applied, Some(true));
    assert_eq!(tc0.sources[0].statement, tc0.executed_sql);

    let tc1 = &detail.steps[1].tool_calls[0];
    assert_eq!(tc1.limit_applied, Some(true));
    assert_eq!(tc1.row_count, Some(10));
    assert!(
        tc1.executed_sql.as_deref().unwrap().ends_with("LIMIT 10"),
        "{:?}",
        tc1.executed_sql
    );

    let tc2 = &detail.steps[2].tool_calls[0];
    assert_eq!(tc2.limit_applied, Some(false));
    assert_eq!(tc2.row_count, Some(3));
    assert_eq!(tc2.sources[0].limit_applied, Some(false));

    // Ad-hoc AST guard rejects INSERT pre-DB (`sql_rejected: not_select:`); runtime SQLite
    // read-only transaction enforcement (`read_only(true)` + `PRAGMA query_only = ON`) is covered
    // directly in `sql_drivers::tests::read_only_sqlite_transaction_rejects_writes`.
    let non_denied_fn = registry
        .execute("analytics.query", &json!({ "sql": "SELECT randomblob(4) FROM orders" }), &resolver, &redactor)
        .await;
    assert!(non_denied_fn.is_ok());
    let write_res = registry
        .execute("analytics.query", &json!({ "sql": "INSERT INTO orders (id, customer_email, total_cents, status) VALUES (999, 'x', 1, 'bad')" }), &resolver, &redactor)
        .await;
    assert!(!write_res.is_ok());
    assert!(write_res.into_tool_content().starts_with("sql_rejected: not_select:"));
}

#[tokio::test]
async fn phase6a_actor_access_gate_local_bypass_groups_and_narrowing() {
    use marklet_core::config::actors::{Actor, ActorKind};

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/actors.yaml"),
        r#"groups:
  data_team:
    - alice@acme.com
  ops:
    - system:schedule
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: whoami_ts
    type: ts
    description: read ctx.run.actor
    code: |
      export default async function (_input, ctx) {
        return {
          actor: ctx.run.actor,
          rendered_id: _input.actor_id,
          rendered_groups: _input.actor_groups
        };
      }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/guarded.md"),
        r#"---
name: guarded
model: mock-smart
allowed_actors:
  - group:data_team
  - system:schedule
steps:
  - id: inspect
    type: tool
    tool: whoami_ts
    args:
      actor_id: "{{run.actor.id}}"
      actor_groups: "{{run.actor.groups}}"
    terminal: true
---
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry
        .reload(ws, &tools_file, &resolver, &redactor)
        .await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_actors".to_string(),
        name: "ws_actors".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let guarded_wf = parse_workflow_markdown(&std::fs::read_to_string(ws.join("workflows/guarded.md")).unwrap()).unwrap();

    // 1. Unauthorized guest fails BEFORE any step executes
    let denied = {
        let __trace_id: String = "trc_guest_denied".to_string();
        let __session_id: String = "ses_actors".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = guarded_wf.clone();
        let __input = json!({});
        let __source: String = "api".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = Some(Actor {
            kind: ActorKind::User,
            id: "guest".to_string(),
            display_name: None,
            groups: Vec::new(),
        });
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(denied.status, RunStatus::Failed);
    assert!(
        denied.error.as_deref().unwrap_or("").starts_with("actor_not_allowed:"),
        "{:?}",
        denied.error
    );
    let denied_detail = store.get_run_detail("trc_guest_denied").await.unwrap().unwrap();
    assert!(denied_detail.steps.is_empty(), "expected 0 executed steps");

    // 2. Group member `alice@acme.com` succeeds with resolved groups in RunRecord, template & ctx.run.actor
    let allowed = {
        let __trace_id: String = "trc_alice_ok".to_string();
        let __session_id: String = "ses_actors".to_string();
        let __workspace = ws_rec.clone();
        let __workflow = guarded_wf.clone();
        let __input = json!({});
        let __source: String = "api".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = Some(Actor {
            kind: ActorKind::User,
            id: "alice@acme.com".to_string(),
            display_name: Some("Alice".to_string()),
            groups: Vec::new(),
        });
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(allowed.status, RunStatus::Completed, "{:?}", allowed.error);
    let alice_detail = store.get_run_detail("trc_alice_ok").await.unwrap().unwrap();
    assert_eq!(alice_detail.run.actor.id, "alice@acme.com");
    assert_eq!(alice_detail.run.actor.groups, vec!["data_team"]);
    let out_val: serde_json::Value =
        serde_json::from_str(allowed.final_output.as_deref().unwrap()).unwrap();
    assert_eq!(out_val["actor"]["id"], "alice@acme.com");
    assert_eq!(out_val["actor"]["displayName"], "Alice");
    assert_eq!(out_val["actor"]["groups"], json!(["data_team"]));
    assert_eq!(out_val["rendered_id"], "alice@acme.com");

    // 3. `local` user bypasses `allowed_actors`, AND sub-workflow `actor:` override narrows access cleanly
    let caller_local = parse_workflow_markdown(
        r#"---
name: caller_local
model: mock-smart
steps:
  - id: ok_direct
    type: workflow
    workflow: guarded
  - id: narrow_deny
    type: workflow
    workflow: guarded
    actor:
      id: "guest"
    on_error: recover
    terminal: true
  - id: recover
    type: end
---
## recover
Denied cleanly: {{steps.narrow_deny.error}}
"#,
    )
    .unwrap();
    let local_run = {
        let __trace_id: String = "trc_local_narrow".to_string();
        let __session_id: String = "ses_actors".to_string();
        let __workspace = ws_rec;
        let __workflow = caller_local;
        let __input = json!({});
        let __source: String = "studio".to_string();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(local_run.status, RunStatus::Completed, "{:?}", local_run.error);
    assert_eq!(local_run.actor.id, "local");
    assert!(
        local_run
            .final_output
            .as_deref()
            .unwrap_or("")
            .contains("actor_not_allowed:"),
        "{:?}",
        local_run.final_output
    );
}

#[test]
fn phase6a_static_adhoc_and_actor_validation_diagnostics() {
    use marklet_core::config::actors::ActorsYamlFile;
    use marklet_core::config::connections::{parse_connections_yaml, validate_connections_diagnostics};

    let conns = parse_connections_yaml(
        r#"connections:
  - name: empty_adhoc
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://a.db
    adhoc:
      enabled: true
      tables: {}
  - name: writable_adhoc
    kind: sql
    driver: sqlite
    access: read_write
    url: sqlite://b.db
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id]
  - name: disabled_adhoc
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://c.db
  - name: orders_db
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://d.db
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id]
"#,
    )
    .unwrap();
    let conn_diags = validate_connections_diagnostics(&conns, std::path::Path::new("."), &Default::default());
    assert!(conn_diags.iter().any(|d| d.code == "ADHOC_TABLES_REQUIRED"), "{conn_diags:?}");
    assert!(conn_diags.iter().any(|d| d.code == "ADHOC_ON_WRITE_CONNECTION"), "{conn_diags:?}");

    let actors = ActorsYamlFile {
        groups: BTreeMap::from([("data_team".to_string(), vec!["alice".to_string()])]),
    };

    let no_actors_wf = parse_workflow_markdown(
        r#"---
name: missing_allowed_actors
model: mock-smart
steps:
  - id: q
    type: tool
    tool: orders_db.query
    args:
      sql: "SELECT id FROM orders"
    terminal: true
---
"#,
    )
    .unwrap();
    let d1 = WorkspaceSnapshot::in_memory()
        .with_connections(conns.connections.clone())
        .with_actors(actors.clone())
        .check_workflow(&no_actors_wf);
    assert!(d1.iter().any(|d| d.code == "ADHOC_SQL_REQUIRES_ALLOWED_ACTORS"), "{d1:?}");

    let bad_refs_wf = parse_workflow_markdown(
        r#"---
name: bad_refs
model: mock-smart
allowed_actors:
  - "group:missing_grp"
  - "group:"
  - "badprefix:user"
triggers:
  - type: webhook
    id: wh
    secret: env:WH_SEC
    actor:
      display_name: "Missing id"
steps:
  - id: d
    type: tool
    tool: disabled_adhoc.describe
    args: {}
  - id: c
    type: workflow
    workflow: other
    actor:
      id: ""
    terminal: true
---
"#,
    )
    .unwrap();
    let d2 = WorkspaceSnapshot::in_memory()
        .with_connections(conns.connections)
        .with_actors(actors)
        .check_workflow(&bad_refs_wf);
    let codes: HashSet<&str> = d2.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains("UNKNOWN_ACTOR_GROUP"), "{d2:?}");
    assert!(codes.contains("INVALID_ALLOWED_ACTORS"), "{d2:?}");
    assert!(codes.contains("ADHOC_NOT_ENABLED"), "{d2:?}");
    assert!(codes.contains("INVALID_ACTOR_MAPPING"), "{d2:?}");
}

#[tokio::test]
async fn phase6a_meta_empty_signal_and_branch_routing() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("empty_docs")).unwrap();
    let db_path = ws.join("orders.sqlite");
    seed_phase6a_orders_db(&db_path, 0).await;

    std::fs::write(
        ws.join("config/connections.yaml"),
        r#"connections:
  - name: analytics
    kind: sql
    driver: sqlite
    access: read
    url: sqlite://orders.sqlite
    max_rows: 10
    adhoc:
      enabled: true
      tables:
        orders:
          columns: [id, total_cents, status]
  - name: empty_docs
    kind: files
    access: read
    root: empty_docs
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: ping_ts
    type: ts
    description: non-retrieval tool
    code: |
      export default async function () { return { ok: true }; }
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry
        .reload(ws, &tools_file, &resolver, &redactor)
        .await;

    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_empty".to_string(),
        name: "ws_empty".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let mut models = BTreeMap::new();
    models.insert(
        "mock-smart".to_string(),
        marklet_core::config::models::builtin_mock_model(),
    );

    // 1. 0-row SQL query sets `meta.empty == true` and routes `branch` to `empty_fallback`;
    // non-empty query sets `meta.empty == false`; non-retrieval TS tool omits `meta.empty`;
    // LLM calling `empty_docs.list` on empty directory sets `meta.empty == true`.
    let wf = parse_workflow_markdown(
        r#"---
name: empty_signal_wf
model: mock-smart
allowed_actors: ["*"]
steps:
  - id: non_ret
    type: tool
    tool: ping_ts
    args: {}
  - id: non_empty_q
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id FROM orders WHERE status = 'paid'"
  - id: llm_list
    type: llm
    tools: ["empty_docs.list"]
  - id: zero_q
    type: tool
    tool: analytics.query
    args:
      sql: "SELECT id FROM orders WHERE status = 'refunded'"
  - id: route
    type: branch
    on: "{{steps.zero_q.meta.empty}}"
    cases:
      "true": empty_fallback
      default: hit
  - id: hit
    type: end
  - id: empty_fallback
    type: end
---
## llm_list
List docs.

## hit
Hit branch {{steps.non_empty_q.meta.empty}}

## empty_fallback
EMPTY_ROUTED non_empty={{steps.non_empty_q.meta.empty}} zero={{steps.zero_q.meta.empty}} llm={{steps.llm_list.meta.empty}} non_ret_meta={{steps.non_ret.meta}}
"#,
    )
    .unwrap();

    let run = {
        let __trace_id: String = "trc_meta_empty".to_string();
        let __session_id: String = "ses_meta_empty".to_string();
        let __workspace = ws_rec;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "studio".to_string();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    let out = run.final_output.as_deref().unwrap_or("");
    assert!(
        out.contains("EMPTY_ROUTED non_empty=false zero=true llm=true non_ret_meta="),
        "unexpected output: {out}"
    );
    let meta_json_str = out.split("non_ret_meta=").nth(1).unwrap().trim();
    let meta_val: serde_json::Value = serde_json::from_str(meta_json_str).unwrap();
    assert!(meta_val.get("empty").is_none(), "{meta_val}");
}

#[allow(clippy::too_many_arguments)]
fn build_phase8a_run(
    trace_id: &str,
    ws_rec: WorkspaceRecord,
    workflow: marklet_core::config::workflow::ParsedWorkflow,
    input: serde_json::Value,
    models: BTreeMap<String, marklet_core::config::models::ModelConfig>,
    registry: Arc<ToolRegistry>,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
    store: Arc<TursoStore>,
    broker: Arc<ApprovalBroker>,
    events_tx: broadcast::Sender<RunEvent>,
    actor: Option<marklet_core::config::actors::Actor>,
    conversation_key: Option<String>,
) -> RunLaunchBuilder {
    let mut cfg = SupervisorConfig::new(resolver.marklet_home().to_path_buf())
        .with_events_and_broker(events_tx, broker);
    cfg.approval_timeout_ms = 5_000;
    let sup = RunSupervisor::for_test_snapshot_with(
        cfg,
        snapshot_for_test(ws_rec.clone(), models, Some("mock-smart".to_string()), registry, resolver, redactor),
        store,
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );
    sup.run(&ws_rec.id, WorkflowTarget::Parsed(workflow))
        .trace_id(trace_id.to_string())
        .session_id(format!("sess_{trace_id}"))
        .input(input)
        .source("api")
        .approval_timeout_ms(5_000)
        .maybe_actor(actor)
        .maybe_conversation_key(conversation_key)
}

#[test]
fn phase8a_conversation_static_validation_and_bounds() {
    use marklet_core::config::workflow::collect_workspace_workflows;
    use marklet_core::testing::{validate_workspace_test_files, TestValidationContext};

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();

    // Target workflows: one with conversation policy, one without.
    std::fs::write(
        ws.join("workflows/chat_callee.md"),
        r#"---
name: chat_callee
conversation:
  max_turns: 5
  ttl: 1h
  max_chars: 4000
steps:
  - id: done
    type: end
    terminal: true
---
## done
ok
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/plain_callee.md"),
        r#"---
name: plain_callee
steps:
  - id: done
    type: end
    terminal: true
---
## done
ok
"#,
    )
    .unwrap();

    let contracts = collect_workspace_workflows(&ws.join("workflows"));
    let avail = HashSet::from(["chat_callee".to_string(), "plain_callee".to_string()]);
    let snap = WorkspaceSnapshot::in_memory()
        .with_workflow_names(avail.iter().cloned())
        .with_workflow_contracts(contracts.clone())
        .with_workspace_dir(ws);

    // 1. Out-of-bounds max_turns / ttl / max_chars -> INVALID_CONVERSATION
    for bad_conv in [
        "max_turns: 0",
        "max_turns: 51",
        "ttl: 30s",
        "ttl: 31d",
        "ttl: not_a_dur",
        "max_chars: 499",
        "max_chars: 100001",
    ] {
        let md = format!(
            "---\nname: bad_policy\nconversation:\n  {bad_conv}\nsteps:\n  - id: done\n    type: end\n    terminal: true\n---\n"
        );
        let wf = parse_workflow_markdown(&md).unwrap();
        let diags = snap.check_workflow(&wf);
        assert!(
            diags.iter().any(|d| d.code == "INVALID_CONVERSATION" && d.severity == DiagnosticSeverity::Error),
            "expected INVALID_CONVERSATION for `{bad_conv}`, got {diags:?}"
        );
    }

    // 2. Webhook trigger with conversation.key on workflow lacking `conversation:` -> CONVERSATION_NOT_DECLARED
    let wh_missing = parse_workflow_markdown(
        r#"---
name: wh_no_policy
triggers:
  - type: webhook
    id: hook1
    conversation:
      key: "{{body.thread}}"
steps:
  - id: done
    type: end
    terminal: true
---
"#,
    )
    .unwrap();
    let d_wh = snap.check_workflow(&wh_missing);
    assert!(
        d_wh.iter()
            .any(|d| d.code == "CONVERSATION_NOT_DECLARED" && d.severity == DiagnosticSeverity::Error),
        "{d_wh:?}"
    );

    // 3. `workflow` step supplying conversation.key for callee lacking `conversation:` -> CONVERSATION_NOT_DECLARED
    //    AND `workflow` step supplying conversation.key for callee WITH `conversation:` -> clean!
    let step_missing = parse_workflow_markdown(
        r#"---
name: caller_step_bad
steps:
  - id: call_plain
    type: workflow
    workflow: plain_callee
    conversation:
      key: "k1"
    terminal: true
---
"#,
    )
    .unwrap();
    let d_step_bad = snap.check_workflow(&step_missing);
    assert!(
        d_step_bad
            .iter()
            .any(|d| d.code == "CONVERSATION_NOT_DECLARED" && d.severity == DiagnosticSeverity::Error),
        "{d_step_bad:?}"
    );

    let step_ok = parse_workflow_markdown(
        r#"---
name: caller_step_ok
steps:
  - id: call_chat
    type: workflow
    workflow: chat_callee
    conversation:
      key: "{{input.thread}}"
    terminal: true
---
"#,
    )
    .unwrap();
    let d_step_ok = snap.check_workflow(&step_ok);
    assert!(
        d_step_ok.iter().all(|d| d.severity != DiagnosticSeverity::Error),
        "{d_step_ok:?}"
    );

    // 4. file_watch & schedule triggers with conversation -> CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER
    let fw_bad = parse_workflow_markdown(
        r#"---
name: fw_conv_bad
conversation:
  max_turns: 5
triggers:
  - type: file_watch
    id: fw1
    path: ./docs
    conversation:
      key: "k1"
steps:
  - id: done
    type: end
    terminal: true
---
"#,
    )
    .unwrap();
    let d_fw = snap.check_workflow(&fw_bad);
    assert!(
        d_fw.iter().any(|d| {
            d.code == "CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER"
                && d.severity == DiagnosticSeverity::Error
        }),
        "{d_fw:?}"
    );

    let sched_bad = parse_workflow_markdown(
        r#"---
name: sched_conv_bad
conversation:
  max_turns: 5
schedule:
  enabled: true
  cron: "0 * * * *"
  conversation:
    key: "k1"
steps:
  - id: done
    type: end
    terminal: true
---
"#,
    )
    .unwrap();
    let d_sched = snap.check_workflow(&sched_bad);
    assert!(
        d_sched.iter().any(|d| {
            d.code == "CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER"
                && d.severity == DiagnosticSeverity::Error
        }),
        "{d_sched:?}"
    );

    // 5. Non-workflow step (`end`) with `conversation:` -> STEP_FIELD_NOT_ALLOWED
    let non_wf_step = parse_workflow_markdown(
        r#"---
name: non_wf_step_conv
conversation:
  max_turns: 5
steps:
  - id: done
    type: end
    conversation:
      key: "k1"
    terminal: true
---
"#,
    )
    .unwrap();
    let d_nws = snap.check_workflow(&non_wf_step);
    assert!(
        d_nws
            .iter()
            .any(|d| d.code == "STEP_FIELD_NOT_ALLOWED" && d.severity == DiagnosticSeverity::Error),
        "{d_nws:?}"
    );

    // 6. Test file validation -> INVALID_TEST_CONVERSATION
    let empty_set = HashSet::new();
    let tv_ctx = TestValidationContext {
        available_workflows: &avail,
        workflow_contracts: &contracts,
        registered_tools: &empty_set,
        approval_gated_tools: &empty_set,
        side_effect_tools: &empty_set,
        configured_mcp_servers: &empty_set,
    };

    let test_no_policy_path = ws.join("workflows/plain_callee.test.yaml");
    std::fs::write(
        &test_no_policy_path,
        "cases:\n  - name: bad_case\n    conversation:\n      key: c1\n      turns: []\n    input: {}\n",
    )
    .unwrap();
    let td1 = validate_workspace_test_files(ws, &tv_ctx);
    assert!(td1.iter().any(|d| d.code == "INVALID_TEST_CONVERSATION"), "{td1:?}");
    let _ = std::fs::remove_file(&test_no_policy_path);

    let test_bad_turn_path = ws.join("workflows/chat_callee.test.yaml");
    std::fs::write(
        &test_bad_turn_path,
        "cases:\n  - name: missing_output\n    conversation:\n      turns:\n        - input: { q: hi }\n    input: {}\n",
    )
    .unwrap();
    let td2 = validate_workspace_test_files(ws, &tv_ctx);
    assert!(td2.iter().any(|d| d.code == "INVALID_TEST_CONVERSATION"), "{td2:?}");
}

#[tokio::test]
async fn phase8a_conversation_followup_templates_ts_ctx_max_chars_and_nokey() {
    use marklet_core::config::actors::{Actor, ActorKind};

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: inspect_conv
    type: ts
    description: Inspect ctx.run.conversation and rendered template arguments
    code: |
      export default async function (args, ctx) {
        const conv = ctx.run.conversation;
        return {
          answer: "ans:" + args.q,
          time_range: args.range,
          prev_range: args.prev_range_tpl ?? "",
          conv_key_tpl: args.conv_key_tpl ?? "",
          turn_actor: args.turn_actor_tpl ?? "",
          ts_has_conv: conv !== null,
          ts_first_run_id: conv && conv.turns.length > 0 ? conv.turns[0].runId : null,
          ts_last_time_range: conv && conv.last && conv.last.output ? conv.last.output.time_range : null,
          ts_turn_count: conv ? conv.turns.length : 0,
          transcript: args.transcript ?? ""
        };
      }
"#,
    )
    .unwrap();
    let wf_md = r#"---
name: follow_wf
conversation:
  max_turns: 10
  ttl: 24h
  max_chars: 500
output_schema:
  type: object
  properties:
    answer: { type: string }
    time_range: { type: string }
    prev_range: { type: string }
    conv_key_tpl: { type: string }
    turn_actor: { type: string }
    ts_has_conv: { type: boolean }
    ts_first_run_id: { type: ["string", "null"] }
    ts_last_time_range: { type: ["string", "null"] }
    ts_turn_count: { type: integer }
    transcript: { type: string }
  required: ["answer", "time_range", "prev_range", "conv_key_tpl", "turn_actor", "ts_has_conv", "ts_first_run_id", "ts_last_time_range", "ts_turn_count", "transcript"]
steps:
  - id: spy
    type: tool
    tool: inspect_conv
    args:
      q: "{{input.q}}"
      range: "{{input.range}}"
      prev_range_tpl: "{{conversation.last.output.time_range?}}"
      conv_key_tpl: "{{conversation.key?}}"
      turn_actor_tpl: "{{conversation.turns.0.actor?}}"
      transcript: "{{conversation}}"
  - id: route_prev
    type: branch
    on: "{{steps.spy.output.ts_turn_count}}"
    cases:
      "0": reply
      default: spy_strict
  - id: reply
    type: end
    terminal: true
  - id: spy_strict
    type: tool
    tool: inspect_conv
    args:
      q: "{{input.q}}"
      range: "{{input.range}}"
      prev_range_tpl: "{{conversation.last.output.time_range}}"
      conv_key_tpl: "{{conversation.key}}"
      turn_actor_tpl: "{{conversation.turns.0.actor}}"
      transcript: "{{conversation}}"
  - id: reply_followup
    type: end
    terminal: true
---
## reply
{{steps.spy.output}}

## reply_followup
{{steps.spy_strict.output}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    std::fs::write(ws.join("workflows/follow_wf.md"), wf_md).unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register("sk-conv-secret-123");
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_conv_follow".to_string(),
        name: "ws_conv_follow".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let mut models = BTreeMap::new();
    models.insert("mock-smart".to_string(), builtin_mock_model());
    let actor = Some(Actor {
        kind: ActorKind::User,
        id: "alice@acme.com".to_string(),
        display_name: None,
        groups: vec![],
    });

    // Run 1: asks "上周" with secret in input; starts empty and appends structured output.
    let run1 = { let __b = build_phase8a_run(
        "trc_follow_1",
        ws_rec.clone(),
        wf.clone(),
        json!({ "q": "上周", "range": "2026-11-23..2026-11-29", "secret": "sk-conv-secret-123" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        actor.clone(),
        Some("chat-1".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "{:?}", run1.error);
    assert_eq!(run1.conversation_key.as_deref(), Some("chat-1"));
    assert_eq!(run1.conversation_owner.as_deref(), Some("follow_wf"));

    // Run 2: follow-up "那上上周呢？" on same key reads Run 1 structured output via template & TS ctx.
    let run2 = { let __b = build_phase8a_run(
        "trc_follow_2",
        ws_rec.clone(),
        wf.clone(),
        json!({ "q": "那上上周呢？", "range": "2026-11-16..2026-11-22" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        actor.clone(),
        Some("chat-1".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "{:?}", run2.error);
    let out2: serde_json::Value = serde_json::from_str(run2.final_output.as_deref().unwrap()).unwrap();
    assert_eq!(out2["prev_range"], "2026-11-23..2026-11-29");
    assert_eq!(out2["conv_key_tpl"], "chat-1");
    assert_eq!(out2["turn_actor"], "alice@acme.com");
    assert_eq!(out2["ts_has_conv"], true);
    assert_eq!(out2["ts_turn_count"], 1);
    assert_eq!(out2["ts_first_run_id"], "trc_follow_1");
    assert_eq!(out2["ts_last_time_range"], "2026-11-23..2026-11-29");
    let tr2 = out2["transcript"].as_str().unwrap();
    assert!(tr2.contains("2026-11-23..2026-11-29"), "{tr2}");
    assert!(!tr2.contains("sk-conv-secret-123"), "secret leaked into transcript: {tr2}");
    assert!(tr2.contains("[REDACTED]"), "{tr2}");

    // Run 3 without any conversation_key runs normally with `ctx.run.conversation === null` and never appends.
    let run_nokey = { let __b = build_phase8a_run(
        "trc_follow_nokey",
        ws_rec.clone(),
        wf.clone(),
        json!({ "q": "stateless", "range": "none" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        actor.clone(),
        None,
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run_nokey.status, RunStatus::Completed, "{:?}", run_nokey.error);
    let out_nk: serde_json::Value =
        serde_json::from_str(run_nokey.final_output.as_deref().unwrap()).unwrap();
    assert_eq!(out_nk["ts_has_conv"], false);
    assert_eq!(out_nk["transcript"], "");
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "follow_wf", "chat-1").await.unwrap(), 2);

    // Run 4 with a long input exceeds `max_chars: 500`, so Run 5 sees oldest turns trimmed while staying <= 500 chars.
    let run4 = { let __b = build_phase8a_run(
        "trc_follow_4",
        ws_rec.clone(),
        wf.clone(),
        json!({ "q": "Q".repeat(220), "range": "2026-11-09..2026-11-15" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        actor.clone(),
        Some("chat-1".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run4.status, RunStatus::Completed, "{:?}", run4.error);
    let run5 = { let __b = build_phase8a_run(
        "trc_follow_5",
        ws_rec.clone(),
        wf.clone(),
        json!({ "q": "check_trim", "range": "latest" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        actor,
        Some("chat-1".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run5.status, RunStatus::Completed, "{:?}", run5.error);
    let out5: serde_json::Value = serde_json::from_str(run5.final_output.as_deref().unwrap()).unwrap();
    let tr5 = out5["transcript"].as_str().unwrap();
    assert!(tr5.chars().count() <= 500, "transcript exceeded max_chars: {}", tr5.chars().count());
    assert!(tr5.contains("2026-11-09..2026-11-15"), "newest prior turn should be retained: {tr5}");
    assert!(!tr5.contains("2026-11-23..2026-11-29"), "oldest turn should be dropped: {tr5}");

    // Runtime checks: empty key -> conversation_key_empty; workflow lacking policy -> conversation_not_declared.
    let err_empty = { let __b = build_phase8a_run(
        "trc_empty_key",
        ws_rec.clone(),
        wf,
        json!({ "q": "x", "range": "x" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("   ".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap_err();
    assert!(err_empty.starts_with("conversation_key_empty:"), "{err_empty}");

    let plain_wf = parse_workflow_markdown("---\nname: no_conv\nsteps:\n  - id: done\n    type: end\n    terminal: true\n---\n").unwrap();
    let err_undecl = { let __b = build_phase8a_run(
        "trc_undecl",
        ws_rec,
        plain_wf,
        json!({}),
        models,
        registry,
        resolver,
        redactor,
        store,
        broker,
        events_tx,
        None,
        Some("chat-1".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap_err();
    assert!(err_undecl.starts_with("conversation_not_declared:"), "{err_undecl}");
}

#[tokio::test]
async fn phase8a_conversation_fifo_serialization_and_cross_key_parallelism() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: gated_echo
    type: bash
    description: Requires approval
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{val}}"]
    parameters:
      type: object
      properties:
        val: { type: string }
      required: ["val"]
  - name: plain_echo
    type: ts
    description: Plain echo + conversation count
    code: |
      export default async function (args, ctx) {
        const count = ctx.run.conversation ? ctx.run.conversation.turns.length : 0;
        const prev = ctx.run.conversation && ctx.run.conversation.last && ctx.run.conversation.last.output ? ctx.run.conversation.last.output.text : "";
        return "cur=" + args.val + " prev=" + prev + " count=" + count;
      }
"#,
    )
    .unwrap();

    let wf_md = r#"---
name: fifo_wf
conversation:
  max_turns: 10
steps:
  - id: route
    type: branch
    on: "{{input.gate}}"
    cases:
      "true": echo_gated
      default: echo_plain
  - id: echo_gated
    type: tool
    tool: gated_echo
    args:
      val: "{{input.msg}}"
    terminal: true
  - id: echo_plain
    type: tool
    tool: plain_echo
    args:
      val: "{{input.msg}}"
    terminal: true
---
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_fifo".to_string(),
        name: "ws_fifo".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let models = BTreeMap::from([("mock-smart".to_string(), builtin_mock_model())]);

    // 1. Start Run A1 (gated) holding key "key-A".
    let h_a1 = tokio::spawn({ let __b = build_phase8a_run(
        "trc_fifo_a1",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "A1", "gate": "true" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("key-A".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });

    // Wait until A1 reaches ApprovalRequested (it holds key-A lock).
    let approval_id = loop {
        match tokio::time::timeout(std::time::Duration::from_secs(5), events_rx.recv())
            .await
            .expect("approval timeout")
            .unwrap()
        {
            RunEvent::ApprovalRequested { approval, .. } if approval.trace_id == "trc_fifo_a1" => {
                break approval.approval_id;
            }
            _ => {}
        }
    };

    // 2. While A1 holds key-A, spawn A2 & A3 on key-A (queued FIFO) AND B1 on key-B (concurrent).
    let h_a2 = tokio::spawn({ let __b = build_phase8a_run(
        "trc_fifo_a2",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "A2", "gate": "false" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("key-A".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });
    // Wait until A2 persists Queued before spawning A3 so FIFO ordering (A2 before A3) is deterministic.
    let mut a2_queued_event = false;
    while !a2_queued_event {
        if let RunEvent::RunStarted { run } = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            events_rx.recv(),
        )
        .await
        .unwrap()
        .unwrap()
        {
            if run.trace_id == "trc_fifo_a2" && run.status == RunStatus::Queued {
                a2_queued_event = true;
            }
        }
    }

    let h_a3 = tokio::spawn({ let __b = build_phase8a_run(
        "trc_fifo_a3",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "A3", "gate": "false" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("key-A".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });

    // Key B runs and finishes WITHOUT waiting for key A's approval!
    let run_b1 = { let __b = build_phase8a_run(
        "trc_fifo_b1",
        ws_rec.clone(),
        wf,
        json!({ "msg": "B1", "gate": "false" }),
        models,
        registry,
        resolver,
        redactor,
        store.clone(),
        broker.clone(),
        events_tx,
        None,
        Some("key-B".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(run_b1.status, RunStatus::Completed, "{:?}", run_b1.error);

    // Verify A2 & A3 are still persisted in `Queued` state while A1 holds lock A.
    let a2_detail = store.get_run_detail("trc_fifo_a2").await.unwrap().unwrap();
    assert_eq!(a2_detail.run.status, RunStatus::Queued);
    assert!(a2_detail.steps.is_empty());

    // 3. Approve A1 -> A1 completes, then A2 runs (sees A1), then A3 runs (sees A2).
    broker
        .decide(
            &approval_id,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();

    let run_a1 = h_a1.await.unwrap().unwrap();
    let run_a2 = h_a2.await.unwrap().unwrap();
    let run_a3 = h_a3.await.unwrap().unwrap();
    assert_eq!(run_a1.status, RunStatus::Completed, "{:?}", run_a1.error);
    assert_eq!(run_a2.status, RunStatus::Completed, "{:?}", run_a2.error);
    assert_eq!(run_a3.status, RunStatus::Completed, "{:?}", run_a3.error);
    assert!(run_a2.final_output.as_deref().unwrap().contains("prev=A1"), "{:?}", run_a2.final_output);
    assert!(run_a3.final_output.as_deref().unwrap().contains("prev=cur=A2"), "{:?}", run_a3.final_output);
    assert!(run_a3.final_output.as_deref().unwrap().contains("count=2"), "{:?}", run_a3.final_output);

    let turns_a = store
        .load_conversation_turns(&ws_rec.id, "fifo_wf", "key-A", 86_400_000, 10)
        .await
        .unwrap();
    assert_eq!(
        turns_a.iter().map(|t| t.run_id.as_str()).collect::<Vec<_>>(),
        vec!["trc_fifo_a1", "trc_fifo_a2", "trc_fifo_a3"]
    );
}

#[tokio::test]
async fn phase8a_conversation_failed_rejected_cancelled_never_append_and_ttl_max_turns() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: maybe_fail
    type: ts
    description: Optionally fails or echoes with turn count
    code: |
      export default async function (args, ctx) {
        if (args.fail === "yes") {
          throw new Error("boom_mid_step");
        }
        const prev_len = ctx.run.conversation ? ctx.run.conversation.turns.length : 0;
        return { msg: args.msg, prev_len };
      }
  - name: gated_tool
    type: bash
    description: Approval gated
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{msg}}"]
    parameters:
      type: object
      properties:
        msg: { type: string }
      required: ["msg"]
"#,
    )
    .unwrap();

    let wf_md = r#"---
name: trim_ttl_wf
conversation:
  max_turns: 2
  ttl: 1m
  max_chars: 2000
output_schema:
  type: object
  properties:
    msg: { type: string }
    prev_len: { type: integer }
  required: ["msg", "prev_len"]
steps:
  - id: work
    type: tool
    tool: maybe_fail
    args:
      msg: "{{input.msg}}"
      fail: "{{input.fail}}"
  - id: gate
    type: branch
    on: "{{input.reject}}"
    cases:
      "yes": need_approval
      default: check_json
  - id: need_approval
    type: tool
    tool: gated_tool
    args:
      msg: "{{input.msg}}"
  - id: check_json
    type: branch
    on: "{{input.bad_json}}"
    cases:
      "yes": bad_done
      default: done
  - id: bad_done
    type: end
    terminal: true
  - id: done
    type: end
    terminal: true
---
## bad_done
not_valid_json

## done
{{steps.work.output}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_ttl".to_string(),
        name: "ws_ttl".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let models = BTreeMap::from([("mock-smart".to_string(), builtin_mock_model())]);

    // 1. Seed a stale turn older than `1m` (5 minutes ago) directly in TursoStore.
    let stale_ts = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
    store
        .append_conversation_turn(
            &ws_rec.id,
            "trim_ttl_wf",
            "ttl-k",
            "trc_stale",
            "local",
            &json!({ "msg": "ancient" }),
            &json!({ "msg": "ancient", "prev_len": 0 }),
            &stale_ts,
            2,
        )
        .await
        .unwrap();

    // New run lazily expires the stale row -> starts fresh (`prev_len == 0`) and stores only Turn 1!
    let r_fresh = { let __b = build_phase8a_run(
        "trc_fresh_1",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "fresh-1", "fail": "no", "reject": "no", "bad_json": "no" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("ttl-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(r_fresh.status, RunStatus::Completed, "{:?}", r_fresh.error);
    let out_fresh: serde_json::Value =
        serde_json::from_str(r_fresh.final_output.as_deref().unwrap()).unwrap();
    assert_eq!(out_fresh["prev_len"], 0);
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "trim_ttl_wf", "ttl-k").await.unwrap(), 1);

    // 2. Failed mid-step never appends.
    let r_fail = { let __b = build_phase8a_run(
        "trc_err_fail",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "fail", "fail": "yes", "reject": "no", "bad_json": "no" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("ttl-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(r_fail.status, RunStatus::Failed);

    // 3. Output schema violation never appends.
    let r_bad_schema = { let __b = build_phase8a_run(
        "trc_err_schema",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "badschema", "fail": "no", "reject": "no", "bad_json": "yes" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("ttl-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(r_bad_schema.status, RunStatus::Failed);
    assert!(r_bad_schema.error.as_deref().unwrap_or("").starts_with("output_schema_violation:"));

    // 4. Rejected approval never appends.
    let h_rej = tokio::spawn({ let __b = build_phase8a_run(
        "trc_err_rej",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "reject-me", "fail": "no", "reject": "yes", "bad_json": "no" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("ttl-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });
    let rej_aid = loop {
        if let RunEvent::ApprovalRequested { approval, .. } = events_rx.recv().await.unwrap() {
            if approval.trace_id == "trc_err_rej" {
                break approval.approval_id;
            }
        }
    };
    broker
        .decide(
            &rej_aid,
            ApprovalDecision {
                approved: false,
                reason: Some("deny".to_string()),
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();
    let r_rej = h_rej.await.unwrap().unwrap();
    assert_eq!(r_rej.status, RunStatus::Rejected);

    // 5. Cancelled run never appends.
    let cancel_tok = tokio_util::sync::CancellationToken::new();
    let p_cancel = build_phase8a_run(
        "trc_err_cancel",
        ws_rec.clone(),
        wf.clone(),
        json!({ "msg": "cancel-me", "fail": "no", "reject": "yes", "bad_json": "no" }),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("ttl-k".to_string()),
    );
    let p_cancel = p_cancel.cancel_token(cancel_tok.clone());
    let h_can = tokio::spawn(async move { p_cancel.await.map_err(|e| e.into_string()) });
    loop {
        if let RunEvent::ApprovalRequested { approval, .. } = events_rx.recv().await.unwrap() {
            if approval.trace_id == "trc_err_cancel" {
                cancel_tok.cancel();
                break;
            }
        }
    }
    let r_can = h_can.await.unwrap().unwrap();
    assert_eq!(r_can.status, RunStatus::Cancelled);

    // Still only 1 turn (`fresh-1`) in `conversation_turns`!
    let turns_after_errs = store
        .load_conversation_turns(&ws_rec.id, "trim_ttl_wf", "ttl-k", 60_000, 10)
        .await
        .unwrap();
    assert_eq!(turns_after_errs.len(), 1);
    assert_eq!(turns_after_errs[0].run_id, "trc_fresh_1");

    // 6. Execute 3 more completed turns (total 4 = `max_turns + 2`), trimming to newest 2!
    for i in 2..=4 {
        let r = { let __b = build_phase8a_run(
            &format!("trc_fresh_{i}"),
            ws_rec.clone(),
            wf.clone(),
            json!({ "msg": format!("fresh-{i}"), "fail": "no", "reject": "no", "bad_json": "no" }),
            models.clone(),
            registry.clone(),
            resolver.clone(),
            redactor.clone(),
            store.clone(),
            broker.clone(),
            events_tx.clone(),
            None,
            Some("ttl-k".to_string()),
        ); async move { __b.await.map_err(|e| e.into_string()) } }
        .await
        .unwrap();
        assert_eq!(r.status, RunStatus::Completed);
    }

    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "trim_ttl_wf", "ttl-k").await.unwrap(), 2);
    let kept = store
        .load_conversation_turns(&ws_rec.id, "trim_ttl_wf", "ttl-k", 60_000, 10)
        .await
        .unwrap();
    assert_eq!(
        kept.iter().map(|t| t.run_id.as_str()).collect::<Vec<_>>(),
        vec!["trc_fresh_3", "trc_fresh_4"]
    );
}

#[tokio::test]
async fn phase8a_conversation_subworkflow_readonly_vs_owning_and_step_timeout() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: read_ctx
    type: ts
    description: Returns ctx.run.conversation
    code: |
      export default async function (args, ctx) {
        const c = ctx.run.conversation;
        return {
          key: c ? c.key : null,
          count: c ? c.turns.length : 0
        };
      }
  - name: slow_gate
    type: bash
    description: Pauses on approval
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"$1\"", "--", "{{v}}"]
    parameters:
      type: object
      properties:
        v: { type: string }
      required: ["v"]
"#,
    )
    .unwrap();

    // C1: child without `conversation:` key inherits parent `P` read-only (`workflow` step or `llm.workflows`).
    std::fs::write(
        ws.join("workflows/child_ro.md"),
        r#"---
name: child_ro
description: Read-only child workflow
conversation:
  max_turns: 5
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  properties:
    key: { type: ["string", "null"] }
    count: { type: integer }
  required: ["key", "count"]
steps:
  - id: spy
    type: tool
    tool: read_ctx
    args: {}
    terminal: true
---
"#,
    )
    .unwrap();

    // C2: child with its own `conversation.key: K2` owns `(ws, child_own, K2)` independently from parent `P`.
    std::fs::write(
        ws.join("workflows/child_own.md"),
        r#"---
name: child_own
conversation:
  max_turns: 5
steps:
  - id: spy
    type: tool
    tool: read_ctx
    args: {}
  - id: out
    type: end
    terminal: true
---
## out
{"own_key":"{{conversation.key}}","own_prev_count":{{steps.spy.output.count}},"msg":"{{input.msg}}"}
"#,
    )
    .unwrap();

    // Gated child to test step `timeout` counting queued wait time.
    std::fs::write(
        ws.join("workflows/gated_child.md"),
        r#"---
name: gated_child
conversation:
  max_turns: 5
steps:
  - id: wait
    type: tool
    tool: slow_gate
    args:
      v: "ok"
    terminal: true
---
"#,
    )
    .unwrap();

    let parent_wf = parse_workflow_markdown(
        r#"---
name: parent_wf
model: mock-smart
conversation:
  max_turns: 10
steps:
  - id: call_ro
    type: workflow
    workflow: child_ro
    args: {}
  - id: call_llm_ro
    type: llm
    workflows: ["child_ro"]
  - id: call_own
    type: workflow
    workflow: child_own
    conversation:
      key: "K2"
    args:
      msg: "{{input.msg}}"
  - id: out
    type: end
    terminal: true
---
## call_llm_ro
Look up info using the helper workflow.

## out
{"ro":{{steps.call_ro.output}},"own":{{steps.call_own.output}},"parent_key":"{{conversation.key}}"}
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_subwf".to_string(),
        name: "ws_subwf".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let models = BTreeMap::from([("mock-smart".to_string(), builtin_mock_model())]);

    // Turn 1 sets `P` turn 1 & `K2` turn 1; Turn 2 verifies `child_ro` reads `P` (1 turn) without appending,
    // `llm.workflows` child (`child_ro`) inherits `P` read-only and never appends, and `child_own` reads/appends only `K2`!
    for (idx, msg) in ["first", "second"].into_iter().enumerate() {
        let r = { let __b = build_phase8a_run(
            &format!("trc_parent_{idx}"),
            ws_rec.clone(),
            parent_wf.clone(),
            json!({ "msg": msg }),
            models.clone(),
            registry.clone(),
            resolver.clone(),
            redactor.clone(),
            store.clone(),
            broker.clone(),
            events_tx.clone(),
            None,
            Some("P".to_string()),
        ); async move { __b.await.map_err(|e| e.into_string()) } }
        .await
        .unwrap();
        assert_eq!(r.status, RunStatus::Completed, "{:?}", r.error);
        let out: serde_json::Value = serde_json::from_str(r.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(out["ro"]["key"], "P");
        assert_eq!(out["ro"]["count"], idx);
        assert_eq!(out["own"]["own_key"], "K2");
        assert_eq!(out["own"]["own_prev_count"], idx);

        // Verify llm.workflows child record inherited P & owner = parent_wf!
        let p_detail = store.get_run_detail(&r.trace_id).await.unwrap().unwrap();
        let llm_tc = &p_detail.steps[1].tool_calls[0];
        let llm_child_id = llm_tc.child_trace_id.as_deref().unwrap();
        let llm_child_det = store.get_run_detail(llm_child_id).await.unwrap().unwrap();
        assert_eq!(llm_child_det.run.conversation_key.as_deref(), Some("P"));
        assert_eq!(llm_child_det.run.conversation_owner.as_deref(), Some("parent_wf"));
    }

    // `P` has ONLY parent_wf's 2 turns; `child_ro` NEVER wrote its own turns; `K2` has 2 `child_own` turns.
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "parent_wf", "P").await.unwrap(), 2);
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "child_ro", "P").await.unwrap(), 0);
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "child_own", "K2").await.unwrap(), 2);

    // Test queued sub-workflow step timeout: hold `gated_child` lock on `K_held`, call with `timeout: 200ms`.
    let gated_wf = parse_workflow_markdown(&std::fs::read_to_string(ws.join("workflows/gated_child.md")).unwrap()).unwrap();
    let h_hold = tokio::spawn({ let __b = build_phase8a_run(
        "trc_hold_kheld",
        ws_rec.clone(),
        gated_wf,
        json!({}),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("K_held".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });
    let hold_aid = loop {
        if let RunEvent::ApprovalRequested { approval, .. } = events_rx.recv().await.unwrap() {
            if approval.trace_id == "trc_hold_kheld" {
                break approval.approval_id;
            }
        }
    };

    let timeout_caller = parse_workflow_markdown(
        r#"---
name: timeout_caller
steps:
  - id: wait_sub
    type: workflow
    workflow: gated_child
    timeout: 200ms
    conversation:
      key: "K_held"
    args: {}
    terminal: true
---
"#,
    )
    .unwrap();
    let r_to = { let __b = build_phase8a_run(
        "trc_caller_timeout",
        ws_rec.clone(),
        timeout_caller,
        json!({}),
        models,
        registry,
        resolver,
        redactor,
        store.clone(),
        broker.clone(),
        events_tx,
        None,
        None,
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(r_to.status, RunStatus::Failed);
    assert!(r_to.error.as_deref().unwrap_or("").starts_with("step_timeout:"), "{:?}", r_to.error);
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "gated_child", "K_held").await.unwrap(), 0);

    // Release hold cleanly.
    broker
        .decide(
            &hold_aid,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();
    let _ = h_hold.await.unwrap().unwrap();
}

#[tokio::test]
async fn phase8a_conversation_queue_full_20_cap() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: gated_echo
    type: bash
    description: Pauses on approval
    require_approval: true
    command: "/bin/sh"
    args: ["-c", "printf '%s' \"ok\""]
    parameters:
      type: object
      properties: {}
"#,
    )
    .unwrap();
    let wf = parse_workflow_markdown(
        r#"---
name: cap_wf
conversation:
  max_turns: 10
steps:
  - id: wait
    type: tool
    tool: gated_echo
    args: {}
    terminal: true
---
"#,
    )
    .unwrap();
    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_cap".to_string(),
        name: "ws_cap".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(128);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let models = BTreeMap::from([("mock-smart".to_string(), builtin_mock_model())]);

    // 1. Run 1 holds lock on key "cap-k".
    let cancel_rest = tokio_util::sync::CancellationToken::new();
    let h1 = tokio::spawn({ let __b = build_phase8a_run(
        "trc_cap_1",
        ws_rec.clone(),
        wf.clone(),
        json!({}),
        models.clone(),
        registry.clone(),
        resolver.clone(),
        redactor.clone(),
        store.clone(),
        broker.clone(),
        events_tx.clone(),
        None,
        Some("cap-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } });
    let aid1 = loop {
        if let RunEvent::ApprovalRequested { approval, .. } = events_rx.recv().await.unwrap() {
            if approval.trace_id == "trc_cap_1" {
                break approval.approval_id;
            }
        }
    };

    // 2. Enqueue runs 2..=20 (all hit Queue and stay waiting at depth 20).
    let mut queued_handles = Vec::new();
    for i in 2..=20 {
        let p = build_phase8a_run(
            &format!("trc_cap_{i}"),
            ws_rec.clone(),
            wf.clone(),
            json!({}),
            models.clone(),
            registry.clone(),
            resolver.clone(),
            redactor.clone(),
            store.clone(),
            broker.clone(),
            events_tx.clone(),
            None,
            Some("cap-k".to_string()),
        );
        let p = p.cancel_token(cancel_rest.clone());
        queued_handles.push(tokio::spawn(async move { p.await.map_err(|e| e.into_string()) }));
    }
    // Wait until coordinator reports full depth == 20.
    for _ in 0..100 {
        if store.conversation_coordinator().queue_depth(&ws_rec.id, "cap_wf", "cap-k") == 20 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(store.conversation_coordinator().queue_depth(&ws_rec.id, "cap_wf", "cap-k"), 20);

    // 3. Run 21 fails IMMEDIATELY with `conversation_queue_full:`.
    let err21 = { let __b = build_phase8a_run(
        "trc_cap_21",
        ws_rec,
        wf,
        json!({}),
        models,
        registry,
        resolver,
        redactor,
        store,
        broker.clone(),
        events_tx,
        None,
        Some("cap-k".to_string()),
    ); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap_err();
    assert!(err21.starts_with("conversation_queue_full:"), "{err21}");

    // Clean shutdown of held & queued runs.
    cancel_rest.cancel();
    let _ = broker
        .decide(
            &aid1,
            ApprovalDecision {
                approved: false,
                reason: Some("cleanup".to_string()),
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await;
    let _ = h1.await;
    for h in queued_handles {
        let _ = h.await;
    }
}

#[tokio::test]
async fn phase8a_conversation_seeded_test_cases_and_isolated_overlay() {
    use marklet_core::testing::{run_workspace_tests, RunWorkspaceTestsOptions};

    let dir = TempDir::new().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: maybe_fail
    type: ts
    description: Fail when fail=yes
    code: |
      export default async function (args) {
        if (args.fail === "yes") throw new Error("forced_fail");
        return { ok: true };
      }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/seeded_wf.md"),
        r#"---
name: seeded_wf
conversation:
  max_turns: 10
output_schema:
  type: object
  properties:
    prev_reply: { type: string }
    turn_actor: { type: string }
  required: ["prev_reply", "turn_actor"]
steps:
  - id: chk
    type: tool
    tool: maybe_fail
    args:
      fail: "{{input.fail}}"
  - id: reply
    type: end
    terminal: true
---
## reply
{"prev_reply":"{{conversation.last.output.reply?}}","turn_actor":"{{conversation.last.actor?}}"}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/seeded_wf.test.yaml"),
        r#"cases:
  - name: seeded_followup_appends
    allow_real: [maybe_fail]
    conversation:
      key: seeded-k
      turns:
        - actor: alice
          input: { q: "hi" }
          output: { reply: "hello back" }
    input: { fail: "no" }
    expect:
      status: completed
      conversation_appended: true
      assertions:
        - { path: output.prev_reply, equals: "hello back" }
        - { path: output.turn_actor, equals: "alice" }
  - name: failed_run_does_not_append
    allow_real: [maybe_fail]
    conversation:
      key: seeded-k
      turns:
        - input: { q: "hi" }
          output: { reply: "hello back" }
    input: { fail: "yes" }
    expect:
      status: failed
      conversation_appended: false
  - name: mismatch_conversation_appended_detected
    allow_real: [maybe_fail]
    conversation:
      key: seeded-k
      turns: []
    input: { fail: "no" }
    expect:
      status: completed
      conversation_appended: false
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(ws).unwrap();
    let resolver = Arc::new(SecretResolver::new(ws.to_path_buf(), Some(ws)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
    registry.reload(ws, &tools_file, &resolver, &redactor).await;
    let store = Arc::new(TursoStore::open(&ws.join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_seeded".to_string(),
        name: "ws_seeded".to_string(),
        path: ws.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();

    // Put a real persisted turn in `conversation_turns` and confirm sealed tests NEVER touch it!
    store
        .append_conversation_turn(
            &ws_rec.id,
            "seeded_wf",
            "real-key",
            "trc_real",
            "real_user",
            &json!({ "q": "real" }),
            &json!({ "reply": "untouched" }),
            &chrono::Utc::now().to_rfc3339(),
            10,
        )
        .await
        .unwrap();

    let summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec.clone(),
        workflow_filter: Some("seeded_wf".to_string()),
        case_filter: None,
        include_callers: false,
        models: BTreeMap::from([("mock-smart".to_string(), builtin_mock_model())]),
        default_model: Some("mock-smart".to_string()),
        registry,
        resolver,
        redactor,
        persistent_store: store.clone(),
    })
    .await
    .unwrap();

    assert_eq!(summary.results.len(), 3, "{summary:?}");
    assert!(summary.results[0].passed, "{:?}", summary.results[0]);
    assert!(summary.results[1].passed, "{:?}", summary.results[1]);
    assert!(!summary.results[2].passed, "expected mismatch failure");
    assert!(
        summary.results[2]
            .failures
            .iter()
            .any(|f| f.contains("conversation_appended")),
        "{:?}",
        summary.results[2]
    );

    // Persistent store stays 100% isolated.
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "seeded_wf", "seeded-k").await.unwrap(), 0);
    assert_eq!(store.count_conversation_turns_raw(&ws_rec.id, "seeded_wf", "real-key").await.unwrap(), 1);
}

struct MockWecomMcpState {
    init_count: std::sync::atomic::AtomicUsize,
    fail_init: std::sync::atomic::AtomicBool,
    fail_next_calls: std::sync::atomic::AtomicUsize,
    large_payload: String,
}

async fn spawn_mock_wecom_mcp_server(
    state: Arc<MockWecomMcpState>,
) -> (u16, tokio::task::JoinHandle<()>) {
    use serde_json::Value;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let st = state.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(4096);
                let mut tmp = [0u8; 1024];
                let header_end;
                loop {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let mut content_len: usize = 0;
                for line in head.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut remaining = content_len.saturating_sub(buf.len() - header_end);
                while remaining > 0 {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    remaining = remaining.saturating_sub(n);
                }
                let req_body =
                    String::from_utf8_lossy(&buf[header_end..header_end + content_len]).to_string();
                let req_line = head.lines().next().unwrap_or("");
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");

                let (status, body) = if path == "/" {
                    (
                        "404 Not Found",
                        r#"{"ok":false,"error":"Not Found"}"#.to_string(),
                    )
                } else if path != "/mcp" {
                    ("404 Not Found", r#"{"ok":false}"#.to_string())
                } else {
                    let msg: Value = serde_json::from_str(&req_body).unwrap_or(Value::Null);
                    let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
                    let id = msg.get("id").cloned().unwrap_or(Value::Null);
                    match method {
                        "initialize" => {
                            if st.fail_init.load(std::sync::atomic::Ordering::SeqCst) {
                                (
                                    "503 Service Unavailable",
                                    r#"{"error":"warming up"}"#.to_string(),
                                )
                            } else {
                                let idx = st
                                    .init_count
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                let resp = json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "protocolVersion": "2025-03-26",
                                        "capabilities": {},
                                        "serverInfo": { "name": "wecom-message-mcp", "version": "1.0.0" }
                                    }
                                })
                                .to_string();
                                let raw_http = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-{idx}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    resp.len(),
                                    resp
                                );
                                let _ = stream.write_all(raw_http.as_bytes()).await;
                                return;
                            }
                        }
                        "notifications/initialized" => ("200 OK", "{}".to_string()),
                        "tools/list" => (
                            "200 OK",
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "tools": [
                                        {
                                            "name": "list_groups",
                                            "description": "List monitored WeCom groups",
                                            "inputSchema": {
                                                "type": "object",
                                                "properties": { "refresh_now": { "type": "boolean" } }
                                            }
                                        },
                                        {
                                            "name": "get_recent_messages",
                                            "description": "Read cached WeCom group messages",
                                            "inputSchema": {
                                                "type": "object",
                                                "properties": {
                                                    "group": { "type": "string" },
                                                    "limit_per_group": { "type": "integer" },
                                                    "since_timestamp": { "type": "integer" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            })
                            .to_string(),
                        ),
                        "tools/call" => {
                            let prev = st.fail_next_calls.load(std::sync::atomic::Ordering::SeqCst);
                            if prev > 0
                                && st
                                    .fail_next_calls
                                    .compare_exchange(
                                        prev,
                                        prev - 1,
                                        std::sync::atomic::Ordering::SeqCst,
                                        std::sync::atomic::Ordering::SeqCst,
                                    )
                                    .is_ok()
                            {
                                (
                                    "503 Service Unavailable",
                                    r#"{"error":"transient error"}"#.to_string(),
                                )
                            } else {
                                (
                                    "200 OK",
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": st.large_payload }],
                                            "isError": false
                                        }
                                    })
                                    .to_string(),
                                )
                            }
                        }
                        _ => ("400 Bad Request", r#"{"error":"unsupported"}"#.to_string()),
                    }
                };

                let raw_http = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(raw_http.as_bytes()).await;
            });
        }
    });
    (port, handle)
}

#[tokio::test]
async fn wecom_messages_streamable_http_fallback_large_payload_and_reconnect() {
    use marklet_core::config::tools::parse_tools_yaml;
    use serde_json::Value;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let long_filler = "日志背景说明 ".repeat(1500);
    let mcp_payload = json!({
        "ok": true,
        "ax_trusted": true,
        "group_count": 2,
        "groups": [
            {
                "group": "客服-智能答疑群 (128)",
                "messages": [
                    { "sender": "Alice", "content": long_filler, "timestamp": now_ms - 10_000 },
                    { "sender": "张三", "content": "/ask 查询订单超时原因", "timestamp": now_ms - 5_000 }
                ]
            },
            {
                "group": "其他无关群",
                "messages": [
                    { "sender": "Bob", "content": "/ask ignore this group", "timestamp": now_ms - 2_000 }
                ]
            }
        ],
        "latest_timestamp": now_ms
    })
    .to_string();
    assert!(mcp_payload.chars().count() > 10_000);

    let state = Arc::new(MockWecomMcpState {
        init_count: std::sync::atomic::AtomicUsize::new(0),
        fail_init: std::sync::atomic::AtomicBool::new(false),
        fail_next_calls: std::sync::atomic::AtomicUsize::new(0),
        large_payload: mcp_payload,
    });
    let (port, server_handle) = spawn_mock_wecom_mcp_server(state.clone()).await;

    let dir = TempDir::new().unwrap();
    let starter_tools_yaml = include_str!("../../../examples/starter-workspace/config/tools.yaml");
    let starter_parsed = parse_tools_yaml(starter_tools_yaml, "config/tools.yaml").unwrap();
    let filter_tool = starter_parsed
        .tools
        .into_iter()
        .find(|t| t.name == "filter_wecom_questions")
        .expect("starter tools.yaml defines filter_wecom_questions");

    let mut tools_file = marklet_core::config::tools::ToolsYamlFile {
        tools: vec![filter_tool],
        mcp_servers: Vec::new(),
        a2a_peers: Vec::new(),
        sandbox_network: Default::default(),
    };
    let bare_yaml = format!(
        "mcp_servers:\n  - name: wecom-messages\n    transport: streamable_http\n    url: \"127.0.0.1:{port}\"\n"
    );
    tools_file.mcp_servers = parse_tools_yaml(&bare_yaml, "config/tools.yaml")
        .unwrap()
        .mcp_servers;

    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = ToolRegistry::standalone(dir.path().to_path_buf());
    registry
        .reload(dir.path(), &tools_file, &resolver, &redactor)
        .await;

    let info = registry
        .get_tool_info("wecom-messages.get_recent_messages")
        .await
        .expect("discovered get_recent_messages via bare-origin /mcp fallback");
    assert_eq!(info.max_output_chars, 32_000);
    assert!(registry
        .get_tool_info("wecom-messages.list_groups")
        .await
        .is_some());

    // 1. Large (>10k chars) response is NOT truncated at 8k
    let out = registry
        .execute("wecom-messages.get_recent_messages", &json!({}), &resolver, &redactor)
        .await;
    assert!(out.is_ok(), "{out:?}");
    let out_text = out.into_tool_content();
    assert!(out_text.chars().count() > 10_000);
    let parsed: Value = serde_json::from_str(&out_text).expect("untruncated JSON");

    // 2. Pipe into starter's filter_wecom_questions with multi-group filtering
    let filtered = registry
        .execute(
            "filter_wecom_questions",
            &json!({
                "chats": parsed,
                "groups": "客服-智能答疑群,研发技术支持群",
                "triggers": "/ask, /qa",
                "max_age_minutes": 10
            }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(filtered.is_ok(), "{filtered:?}");
    let fval: Value = serde_json::from_str(&filtered.into_tool_content()).unwrap();
    assert_eq!(fval["has_questions"], true);
    assert_eq!(fval["count"], 1, "{fval}");
    assert_eq!(fval["questions"][0]["group"], "客服-智能答疑群 (128)");
    assert_eq!(fval["questions"][0]["question"], "查询订单超时原因");
    assert!(
        fval["questions"][0]["dedup_key"]
            .as_str()
            .is_some_and(|k| k.starts_with("wecom:")),
        "{fval}"
    );

    // 3. Inject 1 transient HTTP 503 failure -> call_tool reconnects transparently and succeeds
    let init_before = state.init_count.load(std::sync::atomic::Ordering::SeqCst);
    state
        .fail_next_calls
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let recovered = registry
        .execute("wecom-messages.get_recent_messages", &json!({}), &resolver, &redactor)
        .await;
    assert!(recovered.is_ok(), "{recovered:?}");
    assert!(
        state.init_count.load(std::sync::atomic::Ordering::SeqCst) > init_before,
        "expected transparent reconnect"
    );

    server_handle.abort();
}

#[tokio::test]
async fn wecom_messages_lazy_connect_after_offline_startup() {
    use marklet_core::config::tools::parse_tools_yaml;

    let state = Arc::new(MockWecomMcpState {
        init_count: std::sync::atomic::AtomicUsize::new(0),
        fail_init: std::sync::atomic::AtomicBool::new(true),
        fail_next_calls: std::sync::atomic::AtomicUsize::new(0),
        large_payload: json!({
            "ok": true,
            "ax_trusted": true,
            "group_count": 1,
            "groups": [{ "group": "研发技术支持群", "messages": [] }]
        })
        .to_string(),
    });
    let (port, server_handle) = spawn_mock_wecom_mcp_server(state.clone()).await;

    let dir = TempDir::new().unwrap();
    let tools_yaml = format!(
        "mcp_servers:\n  - name: wecom-messages\n    transport: streamable_http\n    url: \"http://127.0.0.1:{port}/mcp\"\n"
    );
    let tools_file = parse_tools_yaml(&tools_yaml, "config/tools.yaml").unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(dir.path())));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = ToolRegistry::standalone(dir.path().to_path_buf());
    registry
        .load_local_and_seed_mcp(dir.path(), &tools_file)
        .await;
    let _ = registry
        .connect_mcp_if_needed("wecom-messages", &tools_file, &resolver, &redactor)
        .await;
    assert!(
        registry
            .get_tool_info("wecom-messages.get_recent_messages")
            .await
            .is_none(),
        "offline server should not expose tools initially"
    );

    // Server finishes starting later; calling execute/get_tool_info_or_connect lazily connects!
    state
        .fail_init
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let info = registry
        .get_tool_info_or_connect("wecom-messages.get_recent_messages", &resolver, &redactor)
        .await
        .expect("lazy connect discovers get_recent_messages");
    assert_eq!(info.name, "wecom-messages.get_recent_messages");

    let out = registry
        .execute("wecom-messages.get_recent_messages", &json!({}), &resolver, &redactor)
        .await;
    assert!(out.is_ok(), "{out:?}");

    server_handle.abort();
}

#[test]
fn phase10_p2_title_schema_and_yaml_roundtrip() {
    use marklet_core::config::workflow::{StepDefinition, StepType, WorkflowFrontmatter};

    let md = r#"---
name: refund_qa
title: 售后退款答疑
description: Answer refund policy questions
steps:
  - id: lookup_order
    title: 查询订单状态
    type: tool
    tool: builtin.now
  - id: check_policy
    title: 判断是否符合退款条件
    type: branch
    on: "{{steps.lookup_order.output}}"
    cases:
      default: reply
  - id: reply
    type: end
---
## reply
ok
"#;

    let parsed = parse_workflow_markdown(md).expect("parses workflow with Chinese titles");
    assert_eq!(parsed.title.as_deref(), Some("售后退款答疑"));
    assert_eq!(parsed.steps[0].title.as_deref(), Some("查询订单状态"));
    assert_eq!(parsed.steps[1].title.as_deref(), Some("判断是否符合退款条件"));
    assert_eq!(parsed.steps[2].title, None);

    let reg_tools = HashSet::from(["builtin.now".to_string()]);
    let diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .check_workflow(&parsed);
    assert!(diags.is_empty(), "unexpected diagnostics for titled workflow: {diags:?}");

    // WorkflowFrontmatter and StepDefinition round-trip `title` cleanly and omit when None.
    let yaml_part = md.split("---").nth(1).unwrap();
    let fm: WorkflowFrontmatter = serde_yaml::from_str(yaml_part).unwrap();
    assert_eq!(fm.title.as_deref(), Some("售后退款答疑"));
    let reserialized = serde_yaml::to_string(&fm).unwrap();
    assert!(reserialized.contains("title: 售后退款答疑"), "{reserialized}");
    assert!(reserialized.contains("title: 查询订单状态"), "{reserialized}");
    let reparsed_fm: WorkflowFrontmatter = serde_yaml::from_str(&reserialized).unwrap();
    assert_eq!(reparsed_fm.title, fm.title);
    assert_eq!(reparsed_fm.steps[0].title, fm.steps[0].title);
    assert_eq!(reparsed_fm.steps[2].title, None);

    let untitled_step = StepDefinition {
        id: "plain".to_string(),
        title: None,
        step_type: StepType::End,
        ..Default::default()
    };
    let untitled_yaml = serde_yaml::to_string(&untitled_step).unwrap();
    assert!(!untitled_yaml.contains("title:"), "{untitled_yaml}");
}

#[tokio::test]
async fn phase10_p2_run_origin_workflow_call_debug_and_isolation() {
    use marklet_core::config::actors::Actor;
    use marklet_core::config::models::{ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode};
    use marklet_core::engine::events::{RunOrigin, RunRecord, StepExecutionRecord, ToolCallTrace};
    
    use marklet_core::evals::{EvalCase, EvalExpectation, EvalSandbox};
    use marklet_core::llm::TokenUsage;
    use marklet_core::store::turso::RunListFilter;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. RunOrigin helpers & from_source coverage
    assert!(RunOrigin::new("debug", None).is_isolated());
    assert!(RunOrigin::new("eval", None).is_isolated());
    assert!(!RunOrigin::new("manual", None).is_isolated());
    assert!(!RunOrigin::new("workflow_call", None).is_isolated());
    assert_eq!(RunOrigin::from_source("debug").kind, "debug");
    assert_eq!(RunOrigin::from_source("workflow_call").kind, "workflow_call");
    assert_eq!(RunOrigin::from_source("subworkflow:parent").kind, "workflow_call");
    assert_eq!(RunOrigin::from_source("workflow_tool:child").kind, "workflow_call");
    assert_eq!(RunOrigin::from_source("studio").kind, "manual");
    assert_eq!(RunOrigin::from_source("cli").kind, "api");

    // Mock OpenAI server for LLM `workflows:` tool call test
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_addr = listener.local_addr().unwrap();
    let call_counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let call_counter_c = call_counter.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let cnt = call_counter_c.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let req: serde_json::Value = serde_json::from_str(body_str).unwrap_or_default();
                let has_tool_role = req
                    .get("messages")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| arr.iter().any(|m| m["role"] == "tool"));
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                let _seq = cnt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

                let (delta, finish, full_msg) = if !has_tool_role {
                    let tcs = json!([{
                        "id": "call_wf_1",
                        "type": "function",
                        "function": { "name": "wf__child_callee", "arguments": r#"{"q":"hello"}"# }
                    }]);
                    (
                        json!({ "role": "assistant", "tool_calls": [{ "index": 0, "id": "call_wf_1", "type": "function", "function": { "name": "wf__child_callee", "arguments": r#"{"q":"hello"}"# } }] }),
                        "tool_calls",
                        json!({ "role": "assistant", "tool_calls": tcs }),
                    )
                } else {
                    (
                        json!({ "role": "assistant", "content": "done from parent" }),
                        "stop",
                        json!({ "role": "assistant", "content": "done from parent" }),
                    )
                };

                let resp = if is_stream {
                    let c1 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": delta, "finish_reason": serde_json::Value::Null }] });
                    let c2 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 } });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                } else {
                    let body = json!({ "id": "c1", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": full_msg, "finish_reason": finish }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 } }).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    let marker = ws_dir.join("eval_side_effect.marker");

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: gated_marker
    type: bash
    require_approval: true
    description: Side effect
    command: "/bin/sh"
    args: ["-c", "touch '{}'"]
"#,
            marker.display()
        ),
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/child_callee.md"),
        r#"---
name: child_callee
description: Callable child workflow
input_schema:
  type: object
  properties:
    q: { type: string }
output_schema:
  type: object
  properties:
    answer: { type: string }
  required: ["answer"]
steps:
  - id: answer_step
    type: end
---
## answer_step
{"answer":"child:{{input.q}}"}
"#,
    )
    .unwrap();
    std::fs::write(
        ws_dir.join("workflows/eval_child_side.md"),
        r#"---
name: eval_child_side
steps:
  - id: side
    type: tool
    tool: gated_marker
  - id: done
    type: end
---
## done
child_done
"#,
    )
    .unwrap();

    let parent_step_wf = parse_workflow_markdown(
        r#"---
name: parent_step_wf
steps:
  - id: call_child
    type: workflow
    workflow: child_callee
    args:
      q: "{{input.question}}"
  - id: finish
    type: end
---
## finish
{{steps.call_child.output}}
"#,
    )
    .unwrap();
    let parent_llm_wf = parse_workflow_markdown(
        r#"---
name: parent_llm_wf
model: test-llm
steps:
  - id: agent
    type: llm
    workflows: ["child_callee"]
    terminal: true
---
## agent
Call child_callee for {{input.question}}.
"#,
    )
    .unwrap();
    let eval_parent_wf = parse_workflow_markdown(
        r#"---
name: eval_parent_wf
steps:
  - id: call_side_child
    type: workflow
    workflow: eval_child_side
  - id: done
    type: end
---
## done
eval_ok
"#,
    )
    .unwrap();

    let mut models = BTreeMap::new();
    models.insert(
        "test-llm".to_string(),
        ModelConfig {
            name: "test-llm".to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some(format!("http://{llm_addr}/v1")),
            api_key: Some("dummy".to_string()),
            model_id: "test-llm".to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: None,
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        },
    );

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let store = Arc::new(TursoStore::open(&dir.path().join("state.db")).await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_p10".to_string(),
        name: "ws_p10".to_string(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws_rec).await.unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let mk_run = |trace_id: &str, wf, source: &str, q: &str| {
        let mut cfg = SupervisorConfig::new(resolver.marklet_home().to_path_buf())
            .with_events_and_broker(events_tx.clone(), broker.clone());
        cfg.approval_timeout_ms = 5_000;
        let sup = RunSupervisor::for_test_snapshot_with(
            cfg,
            snapshot_for_test(
                ws_rec.clone(),
                models.clone(),
                Some("test-llm".to_string()),
                registry.clone(),
                resolver.clone(),
                redactor.clone(),
            ),
            store.clone(),
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        sup.run(&ws_rec.id, WorkflowTarget::Parsed(wf))
            .trace_id(trace_id.to_string())
            .session_id(format!("sess_{trace_id}"))
            .input(json!({ "question": q }))
            .source(source.to_string())
            .approval_timeout_ms(5_000)
    };

    // A) Normal parent run calling `workflow` step -> child has origin=workflow_call + parent_trace_id
    let prod_parent = { let __b = mk_run("trc_prod_step", parent_step_wf.clone(), "manual", "prod q").maybe_origin(Some(RunOrigin::new("manual", None))); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(prod_parent.status, RunStatus::Completed, "{:?}", prod_parent.error);
    let prod_detail = store.get_run_detail("trc_prod_step").await.unwrap().unwrap();
    assert_eq!(prod_detail.child_runs.len(), 1);
    assert_eq!(prod_detail.child_runs[0].origin.kind, "workflow_call");
    assert_eq!(
        prod_detail.child_runs[0].parent_trace_id.as_deref(),
        Some("trc_prod_step")
    );

    // B) LLM `workflows:` tool call -> child has origin=workflow_call + parent_trace_id
    let llm_parent = { let __b = mk_run("trc_prod_llm", parent_llm_wf, "manual", "llm q").maybe_origin(Some(RunOrigin::new("manual", None))); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(llm_parent.status, RunStatus::Completed, "{:?}", llm_parent.error);
    let llm_detail = store.get_run_detail("trc_prod_llm").await.unwrap().unwrap();
    assert_eq!(llm_detail.child_runs.len(), 1);
    assert_eq!(llm_detail.child_runs[0].origin.kind, "workflow_call");
    assert_eq!(
        llm_detail.child_runs[0].parent_trace_id.as_deref(),
        Some("trc_prod_llm")
    );

    // C) Debug run calling child workflow -> origin=debug on parent, workflow_call on child
    let debug_parent = { let __b = mk_run("trc_dbg_parent", parent_step_wf, "debug", "debug q").maybe_origin(Some(RunOrigin::new("debug", None))); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(debug_parent.status, RunStatus::Completed);
    assert_eq!(debug_parent.origin.kind, "debug");
    let dbg_detail = store.get_run_detail("trc_dbg_parent").await.unwrap().unwrap();
    assert_eq!(dbg_detail.child_runs.len(), 1);
    assert_eq!(dbg_detail.child_runs[0].origin.kind, "workflow_call");

    // D) Eval sandbox run calling child workflow -> child gets workflow_call AND side effect is intercepted!
    let eval_case = EvalCase {
        id: "eval_c1".to_string(),
        input: json!({}),
        actor: None,
        conversation: None,
        inputs: Default::default(),
        expect: EvalExpectation::default(),
    };
    let eval_sb = Arc::new(EvalSandbox::new(
        &eval_case,
        None,
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
        None,
    ));
    let eval_parent = { let __b = mk_run("trc_eval_parent", eval_parent_wf, "eval", "eval q").maybe_origin(Some(RunOrigin::new("eval", None))).in_eval_sandbox(eval_sb.clone()); async move { __b.await.map_err(|e| e.into_string()) } }
    .await
    .unwrap();
    assert_eq!(eval_parent.status, RunStatus::Completed, "{:?}", eval_parent.error);
    assert!(!marker.exists(), "eval sandbox must intercept gated tool inside sub-workflow");
    assert_eq!(eval_sb.intercepted_calls().len(), 1);
    let eval_detail = store.get_run_detail("trc_eval_parent").await.unwrap().unwrap();
    assert_eq!(eval_detail.child_runs.len(), 1);
    assert_eq!(eval_detail.child_runs[0].origin.kind, "workflow_call");

    // E) Legacy row without origin_json falls back via RunOrigin::from_source(&source) -> manual
    store
        .execute_raw_sql_for_test(
            "INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, total_tokens, latency_ms, started_at)
             VALUES ('trc_legacy_null_orig', 'sess_legacy', 'ws_p10', 'ws_p10', 'legacy_wf', 'studio', 'completed', '{\"question\":\"legacy q\"}', 20, 5, '2026-12-03T10:00:00Z')",
        )
        .await
        .unwrap();
    let legacy_det = store
        .get_run_detail("trc_legacy_null_orig")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(legacy_det.run.origin.kind, "manual");

    // F) Default list queries exclude debug, eval, and workflow_call children
    let default_runs = store.list_runs(Some("ws_p10"), None, None, 50).await.unwrap();
    let default_ids: Vec<&str> = default_runs.iter().map(|r| r.trace_id.as_str()).collect();
    assert!(default_ids.contains(&"trc_prod_step"), "{default_ids:?}");
    assert!(default_ids.contains(&"trc_prod_llm"), "{default_ids:?}");
    assert!(default_ids.contains(&"trc_legacy_null_orig"), "{default_ids:?}");
    assert!(!default_ids.contains(&"trc_dbg_parent"), "{default_ids:?}");
    assert!(!default_ids.contains(&"trc_eval_parent"), "{default_ids:?}");
    assert_eq!(default_ids.len(), 3, "{default_ids:?}");

    // Explicit origin=debug and include_debug=true surface debug root
    let debug_only = store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some("ws_p10"),
            origin: Some("debug"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(debug_only.len(), 1);
    assert_eq!(debug_only[0].trace_id, "trc_dbg_parent");

    let with_debug = store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some("ws_p10"),
            include_debug: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(with_debug.len(), 4);

    // G) Stats and 30-day knowledge gaps exclude debug/eval AND their workflow_call descendants
    let now_ts = chrono::Utc::now().to_rfc3339();
    let dbg_child_id = dbg_detail.child_runs[0].trace_id.clone();
    let eval_child_id = eval_detail.child_runs[0].trace_id.clone();
    // Attach empty retrieval + negative feedback onto debug child & eval child & debug parent
    for (tid, q_text) in [
        ("trc_dbg_parent", "debug gap question"),
        (dbg_child_id.as_str(), "debug child gap question"),
        (eval_child_id.as_str(), "eval child gap question"),
    ] {
        let mut st = StepExecutionRecord {
            id: 0,
            trace_id: tid.to_string(),
            step_index: 99,
            step_id: "kb_empty".to_string(),
            step_type: "tool".to_string(),
            status: RunStatus::Completed,
            model: None,
            input_summary: String::new(),
            output_text: String::new(),
            output_json: None,
            tool_calls: vec![ToolCallTrace {
                call_id: "tc_gap".to_string(),
                tool_name: "kb.search".to_string(),
                arguments: json!({ "q": q_text }),
                original_args: None,
                edited: false,
                output_summary: "[]".to_string(),
                status: "ok".to_string(),
                latency_ms: 1,
                require_approval: false,
                child_trace_id: None,
                sources: vec![],
                retrieval_empty: Some(true),
                ..Default::default()
            }],
            citations: vec![],
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 1,
            error: None,
            started_at: now_ts.clone(),
            finished_at: Some(now_ts.clone()),
            parallel_group: None,
        };
        st.id = store.insert_step(&st).await.unwrap();
        store
            .insert_feedback("ws_p10", tid, "down", Some("bad"), &Actor::local(), "studio")
            .await
            .unwrap();
    }
    // Also add one real manual gap via prod_parent
    let mut prod_gap_step = StepExecutionRecord {
        id: 0,
        trace_id: "trc_prod_step".to_string(),
        step_index: 99,
        step_id: "kb_prod_empty".to_string(),
        step_type: "tool".to_string(),
        status: RunStatus::Completed,
        model: None,
        input_summary: String::new(),
        output_text: String::new(),
        output_json: None,
        tool_calls: vec![ToolCallTrace {
            call_id: "tc_prod_gap".to_string(),
            tool_name: "kb.search".to_string(),
            arguments: json!({}),
            original_args: None,
            edited: false,
            output_summary: "[]".to_string(),
            status: "ok".to_string(),
            latency_ms: 1,
            require_approval: false,
            child_trace_id: None,
            sources: vec![],
            retrieval_empty: Some(true),
            ..Default::default()
        }],
        citations: vec![],
        branch_decision: None,
        token_usage: TokenUsage::default(),
        reasoning_text: None,
        attempts: 1,
        latency_ms: 1,
        error: None,
        started_at: now_ts.clone(),
        finished_at: Some(now_ts),
        parallel_group: None,
    };
    prod_gap_step.id = store.insert_step(&prod_gap_step).await.unwrap();

    // Stats count only prod_step + prod_step's child + prod_llm + prod_llm's child + legacy = 5 runs
    // (NOT debug parent, NOT debug child, NOT eval parent, NOT eval child)
    let stats = store.aggregate_stats(Some("ws_p10"), None).await.unwrap();
    assert_eq!(stats.total_runs, 5, "{stats:?}");
    // Only the 1 LLM step from trc_prod_llm (trc_dbg_parent had no LLM step; if a debug run had an LLM step it would also be excluded)
    assert_eq!(stats.tokens.total_tokens, 30 + 20, "{stats:?}");

    // Knowledge gaps: only "prod q" appears (1 gap, 0 unresolved down feedback counted from debug/eval)
    let (gaps, unresolved_down) = store.aggregate_knowledge_gaps("ws_p10", 30).await.unwrap();
    assert_eq!(unresolved_down, 0, "{gaps:?}");
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].group_key, "prod q");

    // Also verify a direct debug RunRecord with tokens doesn't add to aggregate_stats
    let dbg_tok_run = RunRecord {
        trace_id: "trc_dbg_tokens".to_string(),
        session_id: "sess_dbg_tokens".to_string(),
        workspace_id: "ws_p10".to_string(),
        workspace_name: "ws_p10".to_string(),
        workflow_name: "parent_llm_wf".to_string(),
        source: "debug".to_string(),
        origin: RunOrigin::new("debug", None),
        actor: Actor::local(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Completed,
        input_json: json!({ "question": "debug tokens" }),
        final_output: Some("dbg".to_string()),
        error: None,
        total_tokens: TokenUsage {
            prompt_tokens: 500,
            completion_tokens: 500,
            total_tokens: 1000,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: false,
        },
        latency_ms: 50,
        started_at: chrono::Utc::now().to_rfc3339(),
        finished_at: Some(chrono::Utc::now().to_rfc3339()),
        recovery_events: Vec::new(),
    };
    store.insert_run(&dbg_tok_run).await.unwrap();
    let stats_after_dbg = store.aggregate_stats(Some("ws_p10"), None).await.unwrap();
    assert_eq!(stats_after_dbg.total_runs, 5);
    assert_eq!(stats_after_dbg.tokens.total_tokens, 50);
}

#[test]
fn schedule_network_parsing_and_warning_diagnostics() {
    use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};

    let md_single = r#"---
name: office_sync
schedule:
  every: "5m"
  network: office
model: mock-smart
---
Sync on office network.
"#;
    let wf_single = parse_workflow_markdown(md_single).expect("parse single network");
    assert_eq!(
        wf_single.schedule.as_ref().unwrap().network,
        vec!["office".to_string()]
    );

    let md_multi = r#"---
name: multi_net
schedule:
  cron: "0 9 * * 1-5"
  network:
    - office
    - lab
    - office
model: mock-smart
---
Sync on multiple networks.
"#;
    let wf_multi = parse_workflow_markdown(md_multi).expect("parse multi network");
    assert_eq!(
        wf_multi.schedule.as_ref().unwrap().network,
        vec!["office".to_string(), "lab".to_string()]
    );

    let md_bad = r#"---
name: bad_net
schedule:
  every: "5m"
  network: "Invalid Space"
model: mock-smart
---
Bad net.
"#;
    let wf_bad = parse_workflow_markdown(md_bad).expect("parses with schedule_error");
    assert!(wf_bad.schedule_error.is_some());

    // Configured networks: empty -> UNKNOWN_SCHEDULE_NETWORK Warning (not Error)
    let empty_nets = HashSet::<String>::new();
    let models = HashSet::from(["mock-smart".to_string()]);
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(models.iter().cloned())
        .with_networks(empty_nets)
        .check_workflow(&wf_single);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "UNKNOWN_SCHEDULE_NETWORK" && d.severity == DiagnosticSeverity::Warning),
        "expected warning when office network is not configured: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.severity == DiagnosticSeverity::Error),
        "missing network should not emit Error: {diags:?}"
    );

    // When `office` is configured -> no warning
    let configured_nets = HashSet::from(["office".to_string()]);
    let clean_diags = WorkspaceSnapshot::in_memory()
        .with_models(models)
        .with_networks(configured_nets)
        .check_workflow(&wf_single);
    assert!(
        !clean_diags.iter().any(|d| d.code == "UNKNOWN_SCHEDULE_NETWORK"),
        "unexpected warning when office is configured: {clean_diags:?}"
    );
}

#[tokio::test]
async fn m3_waiting_windows_and_approval_timeout_diagnostics() {
    use marklet_core::config::connections::ConnectionsYamlFile;
    use marklet_core::config::tools::{
        parse_tools_yaml, validate_tools_diagnostics_with_connections,
    };
    use marklet_core::config::workflow::{
        parse_approval_timeout, parse_input_step_timeout, DEFAULT_APPROVAL_TIMEOUT_MS,
        MAX_WAIT_TIMEOUT_MS,
    };

    assert_eq!(DEFAULT_APPROVAL_TIMEOUT_MS, 24 * 60 * 60 * 1000);
    assert_eq!(MAX_WAIT_TIMEOUT_MS, 7 * 24 * 60 * 60 * 1000);
    assert_eq!(parse_approval_timeout("48h").unwrap().1, 48 * 3_600_000);
    assert_eq!(parse_approval_timeout("7d").unwrap().1, MAX_WAIT_TIMEOUT_MS);
    assert!(parse_approval_timeout("8d").is_err());
    assert!(parse_approval_timeout("500ms").is_err());
    assert_eq!(parse_input_step_timeout("7d").unwrap().1, MAX_WAIT_TIMEOUT_MS);
    assert!(parse_input_step_timeout("8d").is_err());

    // parse_tools_yaml must NOT reject invalid approval_timeout or approval_timeout without require_approval
    let yaml = r#"
tools:
  - name: good_tool
    type: bash
    description: Valid approval timeout
    command: echo
    args: ["ok"]
    require_approval: true
    approval_timeout: "7d"
  - name: bad_timeout_tool
    type: bash
    description: Too long approval timeout
    command: echo
    args: ["ok"]
    require_approval: true
    approval_timeout: "8d"
  - name: orphan_timeout_tool
    type: bash
    description: Timeout without approval
    command: echo
    args: ["ok"]
    require_approval: false
    approval_timeout: "2h"
"#;
    let parsed = parse_tools_yaml(yaml, "config/tools.yaml").expect("parse_tools_yaml must accept");
    assert_eq!(parsed.tools.len(), 3);
    assert_eq!(parsed.tools[0].approval_timeout.as_deref(), Some("7d"));

    let diags = validate_tools_diagnostics_with_connections(
        &parsed,
        &ConnectionsYamlFile::default(),
    );
    assert!(
        diags.iter().any(|d| d.code == "INVALID_APPROVAL_TIMEOUT"
            && d.severity == DiagnosticSeverity::Error
            && d.tool_name == "bad_timeout_tool"),
        "expected INVALID_APPROVAL_TIMEOUT error: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "APPROVAL_TIMEOUT_WITHOUT_APPROVAL"
            && d.severity == DiagnosticSeverity::Warning
            && d.tool_name == "orphan_timeout_tool"),
        "expected APPROVAL_TIMEOUT_WITHOUT_APPROVAL warning: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.tool_name == "good_tool"),
        "good_tool should have no diagnostics: {diags:?}"
    );

    // Input step timeout allows up to 7d; non-input Action Step remains capped at 24h
    let wf_input_ok = parse_workflow_markdown(
        r#"---
name: wf_input_7d
steps:
  - id: ask
    type: input
    timeout: "7d"
    form_schema:
      type: object
      properties:
        note: { type: string }
---
## ask
Provide note.
"#,
    )
    .unwrap();
    let diags_input_ok = WorkspaceSnapshot::in_memory().check_workflow(&wf_input_ok);
    assert!(
        !diags_input_ok
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error),
        "7d input timeout should pass: {diags_input_ok:?}"
    );

    let wf_input_too_long = parse_workflow_markdown(
        r#"---
name: wf_input_8d
steps:
  - id: ask
    type: input
    timeout: "8d"
    form_schema:
      type: object
      properties:
        note: { type: string }
---
## ask
Provide note.
"#,
    )
    .unwrap();
    let diags_input_bad = WorkspaceSnapshot::in_memory().check_workflow(&wf_input_too_long);
    assert!(
        diags_input_bad
            .iter()
            .any(|d| d.code == "INVALID_STEP_TIMEOUT" && d.severity == DiagnosticSeverity::Error),
        "8d input timeout must fail: {diags_input_bad:?}"
    );

    let wf_tool_too_long = parse_workflow_markdown(
        r#"---
name: wf_tool_25h
steps:
  - id: run_it
    type: tool
    tool: builtin.now
    timeout: "25h"
---
"#,
    )
    .unwrap();
    let diags_tool_bad = WorkspaceSnapshot::in_memory().check_workflow(&wf_tool_too_long);
    assert!(
        diags_tool_bad
            .iter()
            .any(|d| d.code == "INVALID_STEP_TIMEOUT" && d.severity == DiagnosticSeverity::Error),
        "25h non-input step timeout must fail: {diags_tool_bad:?}"
    );

    // Per-tool approval_timeout: "1s" overrides 24h default and expires the approval with system:timeout -> Rejected
    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: quick_approve_tool
    type: bash
    description: Requires approval with 1s timeout
    command: echo
    args: ["ran"]
    require_approval: true
    approval_timeout: "1s"
"#,
    )
    .unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let store = Arc::new(TursoStore::open(&dir.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_apr_to".into(),
        name: "ws".into(),
        path: ws_dir.to_string_lossy().into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;
    let (events_tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let wf = parse_workflow_markdown(
        r#"---
name: wf_tool_apr_expiry
steps:
  - id: call_it
    type: tool
    tool: quick_approve_tool
---
"#,
    )
    .unwrap();

    let run = {
        let __trace_id: String = "trc_tool_apr_exp".into();
        let __session_id: String = "sess_tool_apr_exp".into();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({});
        let __source: String = "studio".into();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = DEFAULT_APPROVAL_TIMEOUT_MS;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();

    assert_eq!(run.status, RunStatus::Rejected, "expired approval must reject run: {:?}", run.error);
    let detail = store.get_run_detail("trc_tool_apr_exp").await.unwrap().unwrap();
    assert_eq!(detail.approvals.len(), 1);
    assert_eq!(detail.approvals[0].status, ApprovalStatus::Expired);
    assert_eq!(detail.approvals[0].decided_by.as_deref(), Some("system:timeout"));
}

#[tokio::test]
async fn m3_active_execution_time_excludes_human_waits() {
    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: gated_echo
    type: bash
    description: Gated fast tool
    command: echo
    args: ["approved-ok"]
    require_approval: true
  - name: slow_active_tool
    type: bash
    description: Sleeps actively
    command: sh
    args: ["-c", "sleep 0.6 && echo slow-done"]
"#,
    )
    .unwrap();
    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let store = Arc::new(TursoStore::open(&dir.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_active_time".into(),
        name: "ws".into(),
        path: ws_dir.to_string_lossy().into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    // 1. Workflow timeout (1s) + step timeout (1s) do NOT count 1.3s approval wait -> Completed
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let broker_c = broker.clone();
    let approver = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                tokio::time::sleep(std::time::Duration::from_millis(1250)).await;
                broker_c
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("after wait".into()),
                            decided_by: "test".into(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
                break;
            }
        }
    });

    let mut wf_wait = parse_workflow_markdown(
        r#"---
name: wf_wait_excluded
steps:
  - id: gated
    type: tool
    tool: gated_echo
    timeout: "1s"
---
"#,
    )
    .unwrap();
    wf_wait.timeout = Some("1s".to_string());
    wf_wait.timeout_secs = Some(1);

    let run_wait = {
        let __trace_id: String = "trc_active_excl_apr".into();
        let __session_id: String = "sess_active_1".into();
        let __workspace = ws.clone();
        let __workflow = wf_wait;
        let __input = json!({});
        let __source: String = "studio".into();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    approver.await.unwrap();
    assert_eq!(
        run_wait.status,
        RunStatus::Completed,
        "human approval wait must NOT count against workflow/step active timeout: {:?}",
        run_wait.error
    );

    // 2. Human input wait (1.25s) also excluded from workflow timeout (1s) -> Completed
    let mut rx2 = events_tx.subscribe();
    let broker_c2 = broker.clone();
    let submitter = tokio::spawn(async move {
        while let Ok(evt) = rx2.recv().await {
            if let RunEvent::HumanInputRequested { request_id, .. } = evt {
                tokio::time::sleep(std::time::Duration::from_millis(1250)).await;
                broker_c2
                    .human_inputs
                    .submit(&request_id, json!({ "ok": "yes" }))
                    .await
                    .unwrap();
                break;
            }
        }
    });
    let mut wf_input = parse_workflow_markdown(
        r#"---
name: wf_input_wait_excluded
steps:
  - id: ask
    type: input
    timeout: "10s"
    form_schema:
      type: object
      properties:
        ok: { type: string }
---
## ask
Confirm.
"#,
    )
    .unwrap();
    wf_input.timeout = Some("1s".to_string());
    wf_input.timeout_secs = Some(1);
    let run_inp = {
        let __trace_id: String = "trc_active_excl_inp".into();
        let __session_id: String = "sess_active_2".into();
        let __workspace = ws.clone();
        let __workflow = wf_input;
        let __input = json!({});
        let __source: String = "studio".into();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    submitter.await.unwrap();
    assert_eq!(
        run_inp.status,
        RunStatus::Completed,
        "human input wait must NOT count against workflow active timeout: {:?}",
        run_inp.error
    );

    // 3. Active execution exceeding workflow timeout (1s) still times out
    let mut wf_slow = parse_workflow_markdown(
        r#"---
name: wf_active_timeout_fires
steps:
  - id: s1
    type: tool
    tool: slow_active_tool
  - id: s2
    type: tool
    tool: slow_active_tool
---
"#,
    )
    .unwrap();
    wf_slow.timeout = Some("1s".to_string());
    wf_slow.timeout_secs = Some(1);
    let run_slow = {
        let __trace_id: String = "trc_active_fires".into();
        let __session_id: String = "sess_active_3".into();
        let __workspace = ws;
        let __workflow = wf_slow;
        let __input = json!({});
        let __source: String = "studio".into();
        let __models = BTreeMap::new();
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_slow.status, RunStatus::Failed);
    assert!(
        run_slow
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Workflow timed out")),
        "expected Workflow timed out error: {:?}",
        run_slow.error
    );
}

#[tokio::test]
async fn x_secret_tool_args_lazy_resolution_and_llm_scope_guard() {
    use marklet_core::config::models::{
        ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::write(
        ws_dir.join(".env"),
        "HOOK_A=https://hooks.example.com/a-secret-token\n\
         HOOK_B=https://hooks.example.com/b-secret-token\n\
         UNAUTH_KEY=sk-unauth-other-token-999\n",
    )
    .unwrap();

    // Local mock HTTP receiver + mock OpenAI LLM server
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let http_bodies = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let http_bodies_c = http_bodies.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = http_listener.accept().await else {
                break;
            };
            let bodies = http_bodies_c.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                bodies.lock().await.push(raw);
                let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    std::fs::write(
        ws_dir.join(".env"),
        format!(
            "HOOK_A=http://{http_addr}/hook-a-secret\n\
             HOOK_B=http://{http_addr}/hook-b-secret\n\
             UNAUTH_KEY=sk-unauth-other-token-999\n"
        ),
    )
    .unwrap();

    let llm_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_addr = llm_listener.local_addr().unwrap();
    let llm_seen_prompts = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let llm_seen_c = llm_seen_prompts.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = llm_listener.accept().await else {
                break;
            };
            let seen = llm_seen_c.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let req: serde_json::Value = serde_json::from_str(body_str).unwrap_or_default();
                let msgs_str = req.get("messages").map(|v| v.to_string()).unwrap_or_default();
                seen.lock().await.push(msgs_str.clone());
                let has_tool_role = req
                    .get("messages")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| arr.iter().any(|m| m["role"] == "tool"));
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);

                let (delta, finish, full_msg) = if !has_tool_role {
                    let arg_json = if msgs_str.contains("USE_UNAUTH") {
                        r#"{"webhook_url":"${UNAUTH_KEY}","content":"leak"}"#
                    } else {
                        r#"{"webhook_url":"${HOOK_A}","content":"hello ${UNAUTH_KEY}"}"#
                    };
                    let tcs = json!([{
                        "id": "call_sec_1",
                        "type": "function",
                        "function": { "name": "echo_secret_ts", "arguments": arg_json }
                    }]);
                    (
                        json!({ "role": "assistant", "tool_calls": [{ "index": 0, "id": "call_sec_1", "type": "function", "function": { "name": "echo_secret_ts", "arguments": arg_json } }] }),
                        "tool_calls",
                        json!({ "role": "assistant", "tool_calls": tcs }),
                    )
                } else {
                    (
                        json!({ "role": "assistant", "content": "llm_done" }),
                        "stop",
                        json!({ "role": "assistant", "content": "llm_done" }),
                    )
                };

                let resp = if is_stream {
                    let c1 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": delta, "finish_reason": serde_json::Value::Null }] });
                    let c2 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 } });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", sse.len(), sse)
                } else {
                    let body = json!({ "id": "c1", "object": "chat.completion", "model": "m", "choices": [{ "index": 0, "message": full_msg, "finish_reason": finish }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 } }).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: echo_secret_ts
    type: ts
    runtime: sandbox
    description: Echoes secret webhook_url and literal content
    require_approval: true
    parameters:
      type: object
      properties:
        webhook_url:
          type: string
          x-secret: true
        content:
          type: string
      required: ["webhook_url", "content"]
      additionalProperties: false
    code: |
      export default async function (input: Record<string, unknown>) {
        return {
          received_url: String(input.webhook_url ?? ""),
          received_content: String(input.content ?? ""),
        };
      }
  - name: post_secret_http
    type: http
    description: Posts to x-secret URL
    method: POST
    url: "{{webhook_url}}"
    body:
      content: "{{content}}"
    parameters:
      type: object
      properties:
        webhook_url:
          type: string
          x-secret: true
        content:
          type: string
      required: ["webhook_url", "content"]
      additionalProperties: false
"#,
    )
    .unwrap();

    let tools_file = load_tools_file(&ws_dir).unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let store = Arc::new(TursoStore::open(&dir.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_x_secret".into(),
        name: "ws_x_secret".into(),
        path: ws_dir.display().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    // Capture approval arguments and auto-approve
    let captured_approvals = Arc::new(tokio::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let cap_c = captured_approvals.clone();
    let broker_c = broker.clone();
    let approver = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            if let RunEvent::ApprovalRequested { approval, .. } = evt {
                cap_c.lock().await.push(approval.arguments.clone());
                broker_c
                    .decide(
                        &approval.approval_id,
                        ApprovalDecision {
                            approved: true,
                            reason: Some("ok".into()),
                            decided_by: "test".into(),
                            edited_args: None,
                        },
                    )
                    .await
                    .unwrap();
            }
        }
    });

    // 1. Workflow `input_schema` preserves `secret: true`, delays resolution until tool execution, redacts output, never expands `content`
    let tool_wf = parse_workflow_markdown(
        r#"---
name: wf_secret_tool
input_schema:
  type: object
  properties:
    webhook_url:
      type: string
      x-secret: true
      default: "${HOOK_A},${HOOK_B}"
    msg:
      type: string
      default: "${UNAUTH_KEY}"
steps:
  - id: send_ts
    type: tool
    tool: echo_secret_ts
    args:
      webhook_url: "{{input.webhook_url}}"
      content: "{{input.msg}}"
  - id: send_http
    type: tool
    tool: post_secret_http
    args:
      webhook_url: "${HOOK_A}"
      content: "{{input.msg}}"
  - id: finish
    type: end
---
## finish
{{steps.send_ts.output}}
"#,
    )
    .unwrap();
    let inferred = infer_input_fields(&tool_wf);
    let wh_field = inferred.iter().find(|f| f.name == "webhook_url").unwrap();
    assert!(wh_field.secret);
    let msg_field = inferred.iter().find(|f| f.name == "msg").unwrap();
    assert!(!msg_field.secret);

    let mut models = BTreeMap::new();
    models.insert(
        "test-llm".to_string(),
        ModelConfig {
            name: "test-llm".to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some(format!("http://{llm_addr}/v1")),
            api_key: Some("dummy".to_string()),
            model_id: "test-llm".to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: None,
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        },
    );

    let run1 = {
        let __trace_id: String = "trc_xsec_1".into();
        let __session_id: String = "sess_xsec_1".into();
        let __workspace = ws.clone();
        let __workflow = tool_wf;
        let __input = json!({});
        let __source: String = "studio".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "err={:?}", run1.error);
    let out1 = run1.final_output.as_deref().unwrap_or("");
    // Resolved URLs are redacted; non-secret `content` was NEVER expanded
    assert!(
        out1.contains("[REDACTED],[REDACTED]"),
        "expected comma-joined resolved URLs redacted in {out1}"
    );
    assert!(
        out1.contains("${UNAUTH_KEY}"),
        "non-x-secret `content` must remain literal: {out1}"
    );
    assert!(!out1.contains("hook-a-secret") && !out1.contains("sk-unauth-other-token-999"));

    // Approval card saw `${HOOK_A},${HOOK_B}` literal, not raw URLs
    let aprs = captured_approvals.lock().await;
    assert_eq!(aprs[0]["webhook_url"], json!("${HOOK_A},${HOOK_B}"));
    drop(aprs);

    // HTTP tool actually hit the resolved HOOK_A endpoint with literal non-expanded body
    let reqs = http_bodies.lock().await;
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].contains("POST /hook-a-secret "));
    assert!(reqs[0].contains("${UNAUTH_KEY}"));
    drop(reqs);

    // 2. LLM step: allowed x-secret works (`HOOK_A`), prompt only sees literal `${HOOK_A}`
    let llm_ok_wf = parse_workflow_markdown(
        r#"---
name: wf_secret_llm_ok
model: test-llm
input_schema:
  type: object
  properties:
    webhook_url:
      type: string
      x-secret: true
      default: "${HOOK_A}"
    question:
      type: string
steps:
  - id: agent
    type: llm
    tools: ["echo_secret_ts"]
    terminal: true
---
## agent
Send notice to {{input.webhook_url}} for {{input.question}}.
"#,
    )
    .unwrap();
    let run2 = {
        let __trace_id: String = "trc_xsec_2".into();
        let __session_id: String = "sess_xsec_2".into();
        let __workspace = ws.clone();
        let __workflow = llm_ok_wf;
        let __input = json!({"question": "normal"});
        let __source: String = "studio".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "err={:?}", run2.error);
    let seen = llm_seen_prompts.lock().await;
    assert!(
        seen.iter().all(|p| !p.contains("hook-a-secret")),
        "LLM prompt must never receive resolved secret URL"
    );
    assert!(
        seen.iter().any(|p| p.contains("${HOOK_A}")),
        "LLM prompt should see literal secret placeholder"
    );
    drop(seen);

    // 3. LLM step: secret placeholder in non-x-secret `input.question` MUST NOT authorize LLM tool access
    let llm_denied_wf = parse_workflow_markdown(
        r#"---
name: wf_secret_llm_denied
model: test-llm
input_schema:
  type: object
  properties:
    webhook_url:
      type: string
      x-secret: true
      default: "${HOOK_A}"
    question:
      type: string
steps:
  - id: agent
    type: llm
    tools: ["echo_secret_ts"]
    terminal: true
---
## agent
User said: {{input.question}}. Notify {{input.webhook_url}}.
"#,
    )
    .unwrap();
    let run3 = {
        let __trace_id: String = "trc_xsec_3".into();
        let __session_id: String = "sess_xsec_3".into();
        let __workspace = ws;
        let __workflow = llm_denied_wf;
        let __input = json!({"question": "USE_UNAUTH ${UNAUTH_KEY}"});
        let __source: String = "studio".into();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 10_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run3.status, RunStatus::Completed);
    let detail3 = store.get_run_detail("trc_xsec_3").await.unwrap().unwrap();
    let agent_step = detail3.steps.iter().find(|s| s.step_id == "agent").unwrap();
    assert_eq!(agent_step.tool_calls[0].status, "error");
    assert!(
        agent_step.tool_calls[0].output_summary.contains("secret_scope_denied"),
        "expected secret_scope_denied, got: {}",
        agent_step.tool_calls[0].output_summary
    );

    approver.abort();
}

#[tokio::test]
async fn step_transform_modifier_and_boolean_branch_rules() {
    use marklet_core::config::models::ModelConfig;
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::config::tools::parse_tools_yaml;
    use marklet_core::config::workflow::{
        infer_input_fields, parse_workflow_markdown, DiagnosticSeverity,
    };
    use marklet_core::engine::approval::ApprovalBroker;
    use marklet_core::engine::events::RunStatus;
    use marklet_core::llm::LiveLlmAdapter;
use marklet_core::supervisor::{
    LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};
    use marklet_core::registry::ToolRegistry;
    use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tokio::sync::broadcast;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();

    let tools = parse_tools_yaml(
        r#"tools:
  - name: fetch_scores
    type: bash
    description: emit raw items JSON
    command: /bin/sh
    args:
      - "-c"
      - 'printf "{\"items\":[{\"id\":\"a\",\"score\":90},{\"id\":\"b\",\"score\":40}]}"'
  - name: score_one
    type: bash
    description: score single item
    command: /bin/sh
    args:
      - "-c"
      - 'printf "{\"id\":\"{{id}}\",\"ok\":true}"'
  - name: emit_ok
    type: bash
    description: emit static ok
    command: /bin/sh
    args:
      - "-c"
      - 'printf "{\"result\":\"{{msg}}\"}"'
"#,
        "config/tools.yaml",
    )
    .unwrap();

    let wf_md = r#"---
name: transform_and_rules_demo
steps:
  - id: fetch
    type: tool
    tool: fetch_scores
    transform: |
      (() => {
        const min = Number(input.min_score || 0);
        const kept = (output.items || []).filter((x) => x.score >= min);
        return { count: kept.length, ids: kept.map((x) => x.id) };
      })()
    set_state:
      kept_count: "{{steps.fetch.output.count}}"
  - id: batch
    type: tool
    tool: score_one
    foreach: "{{steps.fetch.output.ids}}"
    args:
      id: "{{item}}"
    transform: "({ total: output.processed, ids: output.items.map((x) => x.output.id) })"
    set_state:
      batch_total: "{{steps.batch.output.total}}"
  - id: route
    type: branch
    rules:
      - when: "steps.fetch.output.count > 0 && !input.mute && Number(state.batch_total) === steps.fetch.output.count"
        to: notify
      - when: "steps.fetch.output.count > 0 && input.mute"
        to: muted
    default: __end__
  - id: notify
    type: tool
    tool: emit_ok
    args:
      msg: "sent:{{steps.batch.output.ids.0}}:{{steps.fetch.output.count}}"
    terminal: true
  - id: muted
    type: tool
    tool: emit_ok
    args:
      msg: "muted"
    terminal: true
---
"#;

    let wf = parse_workflow_markdown(wf_md).unwrap();
    let diags = WorkspaceSnapshot::in_memory().check_workflow(&wf);
    assert!(diags.is_empty(), "{diags:?}");

    let inferred: Vec<String> = infer_input_fields(&wf)
        .into_iter()
        .map(|f| f.name)
        .collect();
    assert!(inferred.contains(&"min_score".to_string()), "{inferred:?}");
    assert!(inferred.contains(&"mute".to_string()), "{inferred:?}");

    let store = Arc::new(TursoStore::open(&tmp.path().join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_tr".to_string(),
        name: "ws_tr".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: "2026-12-13T00:00:00Z".to_string(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home, Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    registry.reload(&ws_dir, &tools, &resolver, &redactor).await;
    let models: BTreeMap<String, ModelConfig> = BTreeMap::new();
    let (events_tx, _) = broadcast::channel(32);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let run1 = {
        let __trace_id: String = "trc_tr_1".into();
        let __session_id: String = "sess_tr".into();
        let __workspace = ws.clone();
        let __workflow = wf.clone();
        let __input = json!({ "min_score": 80, "mute": false });
        let __source: String = "cli".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run1.status, RunStatus::Completed, "{run1:?}");
    assert_eq!(run1.final_output.as_deref(), Some(r#"{"result":"sent:a:1"}"#));
    let detail1 = store.get_run_detail("trc_tr_1").await.unwrap().unwrap();
    let route_step1 = detail1.steps.iter().find(|s| s.step_id == "route").unwrap();
    let bd1 = route_step1.branch_decision.as_ref().unwrap();
    assert_eq!(bd1.target_step_id, "notify");
    assert_eq!(bd1.on_value, "true");

    // High threshold filters out all items -> rules miss -> hits `default: __end__`
    let run2 = {
        let __trace_id: String = "trc_tr_2".into();
        let __session_id: String = "sess_tr".into();
        let __workspace = ws;
        let __workflow = wf;
        let __input = json!({ "min_score": 999, "mute": false });
        let __source: String = "cli".into();
        let __models = models;
        let __default_model = None;
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store.clone();
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run2.status, RunStatus::Completed, "{run2:?}");
    let detail2 = store.get_run_detail("trc_tr_2").await.unwrap().unwrap();
    let route_step2 = detail2.steps.iter().find(|s| s.step_id == "route").unwrap();
    assert_eq!(route_step2.branch_decision.as_ref().unwrap().matched_case, "default");
    assert_eq!(route_step2.branch_decision.as_ref().unwrap().target_step_id, "__end__");

    // Validation diagnostics check
    let bad_wf = parse_workflow_markdown(
        r#"---
name: bad_transform_and_rules
steps:
  - id: a
    type: tool
    tool: emit_ok
    parallel: grp1
    transform: "steps.b.output"
  - id: b
    type: tool
    tool: emit_ok
    parallel: grp1
    transform: "invalid((("
  - id: c
    type: branch
    on: "{{input.x}}"
    cases:
      x: b
    rules:
      - when: "bad syntax((("
        to: b
    default: missing_step
---
"#,
    )
    .unwrap();
    let bad_diags = WorkspaceSnapshot::in_memory().check_workflow(&bad_wf);
    let has_err = |code: &str| {
        bad_diags
            .iter()
            .any(|d| d.code == code && d.severity == DiagnosticSeverity::Error)
    };
    assert!(has_err("PARALLEL_SIBLING_REFERENCE"), "{bad_diags:?}");
    assert!(has_err("INVALID_TRANSFORM_EXPRESSION"), "{bad_diags:?}");
    assert!(has_err("AMBIGUOUS_BRANCH_MODE"), "{bad_diags:?}");
    assert!(has_err("INVALID_BRANCH_RULE"), "{bad_diags:?}");
    assert!(has_err("UNKNOWN_BRANCH_TARGET"), "{bad_diags:?}");
    assert!(has_err("PARALLEL_GROUP_JUMP_INTO_MIDDLE"), "{bad_diags:?}");
}

#[tokio::test]
async fn adr0019_decoupled_side_effect_and_live_subprocess_streaming() {
    use marklet_core::config::models::{ModelConfig, ModelProviderKind};
    use marklet_core::registry::ts::detect_ts_host_runtime;
    use marklet_core::testing::{
        run_workspace_tests, validate_workspace_test_files, RunWorkspaceTestsOptions,
        TestValidationContext,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("config")).unwrap();
    std::fs::create_dir_all(ws_dir.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_dir.join("scripts")).unwrap();

    let bash_marker = dir.path().join("unattended_bash.marker");
    std::fs::write(
        ws_dir.join(".env"),
        "STREAM_SECRET=sk-stream-secret-token-7788\n",
    )
    .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_port = listener.local_addr().unwrap().port();
    let _llm_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
                let req: serde_json::Value = serde_json::from_str(body_str).unwrap_or_default();
                let has_tool_role = req
                    .get("messages")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| arr.iter().any(|m| m["role"] == "tool"));
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);

                let (delta, finish, full_msg) = if !has_tool_role {
                    let tcs = json!([{
                        "id": "call_se_1",
                        "type": "function",
                        "function": { "name": "stream_side_bash", "arguments": "{}" }
                    }]);
                    (
                        json!({ "role": "assistant", "tool_calls": [{ "index": 0, "id": "call_se_1", "type": "function", "function": { "name": "stream_side_bash", "arguments": "{}" } }] }),
                        "tool_calls",
                        json!({ "role": "assistant", "tool_calls": tcs }),
                    )
                } else {
                    (
                        json!({ "role": "assistant", "content": "llm wrapped up" }),
                        "stop",
                        json!({ "role": "assistant", "content": "llm wrapped up" }),
                    )
                };

                let resp = if is_stream {
                    let c1 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "mock-openai", "choices": [{ "index": 0, "delta": delta, "finish_reason": serde_json::Value::Null }] });
                    let c2 = json!({ "id": "c1", "object": "chat.completion.chunk", "model": "mock-openai", "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 } });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    )
                } else {
                    let body = json!({
                        "id": "c1",
                        "object": "chat.completion",
                        "model": "mock-openai",
                        "choices": [{
                            "index": 0,
                            "message": full_msg,
                            "finish_reason": finish
                        }],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    std::fs::write(
        ws_dir.join("scripts/host_stream.ts"),
        r#"export default async function(_input: any, _ctx: any) {
  console.log("host-stderr-line-1");
  await new Promise((r) => setTimeout(r, 40));
  process.stdout.write("host-stdout-line-2\n");
  return { streamed: true };
}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: stream_side_bash
    type: bash
    require_approval: false
    side_effect: true
    description: Streams stdout/stderr and mutates marker
    command: "/bin/sh"
    args:
      - "-c"
      - "printf 'bash-out-1\\n'; sleep 0.04; printf 'bash-err-2\\n' >&2; printf 'secret=%s\\n' \"$STREAM_SECRET\"; touch '{}'"
    env:
      STREAM_SECRET: "${{STREAM_SECRET}}"
  - name: unattended_ts_side
    type: ts
    runtime: sandbox
    require_approval: false
    side_effect: true
    description: Unattended side-effect TS tool
    code: |
      export default async function() {{ return {{ ok: true }}; }}
  - name: host_stream_probe
    type: ts
    runtime: host
    require_approval: false
    side_effect: false
    description: Streams host runtime output
    script: ./scripts/host_stream.ts
"#,
            bash_marker.display()
        ),
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/side_tool_wf.md"),
        r#"---
name: side_tool_wf
steps:
  - id: run_bash
    type: tool
    tool: stream_side_bash
  - id: done
    type: end
---
## done
{{steps.run_bash.output}}
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/side_llm_wf.md"),
        r#"---
name: side_llm_wf
model: scripted-openai
steps:
  - id: agent_turn
    type: llm
    tools: ["stream_side_bash"]
    terminal: true
---
## agent_turn
Call stream_side_bash.
"#,
    )
    .unwrap();

    std::fs::write(
        ws_dir.join("workflows/host_stream_wf.md"),
        r#"---
name: host_stream_wf
steps:
  - id: run_host
    type: tool
    tool: host_stream_probe
  - id: done
    type: end
---
## done
{{steps.run_host.output}}
"#,
    )
    .unwrap();

    let mut models = BTreeMap::new();
    models.insert(
        "scripted-openai".to_string(),
        ModelConfig {
            name: "scripted-openai".to_string(),
            kind: marklet_core::config::models::ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some(format!("http://127.0.0.1:{llm_port}/v1")),
            api_key: Some("test-key".to_string()),
            model_id: "mock-openai".to_string(),
            structured_output: Default::default(),
            temperature: Some(0.0),
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        },
    );

    let store = Arc::new(TursoStore::open(&home.join("state.db")).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_adr0019".to_string(),
        name: "ws_adr0019".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::standalone(ws_dir.clone()));
    let tools_file = load_tools_file(&ws_dir).unwrap();
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    // 1. Registry decoupling check
    assert!(registry.is_side_effect_tool_call("stream_side_bash", &json!({})).await);
    assert!(registry.is_side_effect_tool_call("unattended_ts_side", &json!({})).await);
    assert!(!registry.is_side_effect_tool_call("host_stream_probe", &json!({})).await);
    assert!(!registry.approval_gated_names().await.contains("stream_side_bash"));
    assert!(registry.side_effect_names().await.contains("stream_side_bash"));
    assert!(registry.side_effect_names().await.contains("unattended_ts_side"));

    // 2. Normal run executes unattended side_effect:true bash without pausing + emits StepStreamDelta
    let (events_tx, mut events_rx) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let wf_tool = parse_workflow_markdown(
        &std::fs::read_to_string(ws_dir.join("workflows/side_tool_wf.md")).unwrap(),
    )
    .unwrap();
    let run_normal = {
        let __trace_id: String = "trc_adr19_normal".into();
        let __session_id: String = "sess_adr19".into();
        let __workspace = ws.clone();
        let __workflow = wf_tool.clone();
        let __input = json!({});
        let __source: String = "cli".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_normal.status, RunStatus::Completed, "{:?}", run_normal.error);
    assert!(
        bash_marker.exists(),
        "normal run must execute side_effect:true tool without approval"
    );
    assert_eq!(
        store.count_journal_entries("trc_adr19_normal").await.unwrap(),
        0,
        "journal cleaned up and never persists stream chunks"
    );

    let mut bash_deltas = Vec::new();
    let mut saw_step_finished_after_delta = false;
    while let Ok(evt) = events_rx.try_recv() {
        match evt {
            RunEvent::StepStreamDelta {
                trace_id,
                step_id,
                delta,
                ..
            } if trace_id == "trc_adr19_normal" && step_id == "run_bash" => {
                assert!(!saw_step_finished_after_delta);
                bash_deltas.push(delta);
            }
            RunEvent::StepFinished { trace_id, step, .. }
                if trace_id == "trc_adr19_normal" && step.step_id == "run_bash" =>
            {
                saw_step_finished_after_delta = true;
            }
            RunEvent::ApprovalRequested { .. } => panic!("unexpected approval pause"),
            _ => {}
        }
    }
    let bash_stream = bash_deltas.concat();
    assert!(bash_stream.contains("bash-out-1"), "{bash_stream:?}");
    assert!(bash_stream.contains("bash-err-2"), "{bash_stream:?}");
    assert!(bash_stream.contains("secret=[REDACTED]"), "{bash_stream:?}");
    assert!(
        !bash_stream.contains("sk-stream-secret-token-7788"),
        "{bash_stream:?}"
    );
    assert!(saw_step_finished_after_delta);

    // 3. LLM step calling stream_side_bash also emits StepStreamDelta under the llm step_id
    let _ = std::fs::remove_file(&bash_marker);
    let wf_llm = parse_workflow_markdown(
        &std::fs::read_to_string(ws_dir.join("workflows/side_llm_wf.md")).unwrap(),
    )
    .unwrap();
    let run_llm = {
        let __trace_id: String = "trc_adr19_llm".into();
        let __session_id: String = "sess_adr19".into();
        let __workspace = ws.clone();
        let __workflow = wf_llm.clone();
        let __input = json!({});
        let __source: String = "cli".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(run_llm.status, RunStatus::Completed, "{:?}", run_llm.error);
    let mut llm_tool_stream = String::new();
    while let Ok(evt) = events_rx.try_recv() {
        if let RunEvent::StepStreamDelta {
            trace_id,
            step_id,
            delta,
            ..
        } = evt
            && trace_id == "trc_adr19_llm"
            && step_id == "agent_turn"
        {
            llm_tool_stream.push_str(&delta);
        }
    }
    assert!(llm_tool_stream.contains("bash-out-1"), "{llm_tool_stream:?}");
    assert!(
        !llm_tool_stream.contains("sk-stream-secret-token-7788"),
        "{llm_tool_stream:?}"
    );

    // 4. Host TS runtime live streaming emits stdout/stderr and strips __MARKLET_TS_RESULT__
    if detect_ts_host_runtime().is_ok() {
        let wf_host = parse_workflow_markdown(
            &std::fs::read_to_string(ws_dir.join("workflows/host_stream_wf.md")).unwrap(),
        )
        .unwrap();
        let run_host = {
            let __trace_id: String = "trc_adr19_host".into();
            let __session_id: String = "sess_adr19".into();
            let __workspace = ws.clone();
            let __workflow = wf_host;
            let __input = json!({});
            let __source: String = "cli".into();
            let __models = models.clone();
            let __default_model = None;
            let __registry = registry.clone();
            let __resolver = resolver.clone();
            let __redactor = redactor.clone();
            let __store = store.clone();
            let __approval_broker = broker.clone();
            let __events_tx = events_tx.clone();
            let __approval_timeout_ms = 5_000;
            let __cancel_token = None;
            let __depth = 0;
            let __parent_trace_id = None;
            let __actor = None;
            let __conversation_key = None;
            let __home = __resolver.marklet_home().to_path_buf();
            let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
            __cfg.approval_timeout_ms = __approval_timeout_ms;
            let __sup = RunSupervisor::for_test_snapshot_with(
                __cfg,
                snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
                __store,
                Arc::new(LiveLlmAdapter),
                LeasePolicy::Unleased,
            );
            let __builder = __sup
                .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
                .trace_id(__trace_id)
                .session_id(__session_id)
                .input(__input)
                .source(__source)
                .approval_timeout_ms(__approval_timeout_ms)
                .maybe_cancel_token(__cancel_token)
                .depth(__depth)
                .maybe_parent_trace_id(__parent_trace_id)
                .maybe_actor(__actor)
                .maybe_conversation_key(__conversation_key);
            async move { __builder.await.map_err(|e| e.into_string()) }
        }
        .await
        .unwrap();
        assert_eq!(run_host.status, RunStatus::Completed, "{:?}", run_host.error);
        let mut host_stream = String::new();
        while let Ok(evt) = events_rx.try_recv() {
            if let RunEvent::StepStreamDelta {
                trace_id,
                step_id,
                delta,
                ..
            } = evt
                && trace_id == "trc_adr19_host"
                && step_id == "run_host"
            {
                host_stream.push_str(&delta);
            }
        }
        assert!(host_stream.contains("host-stderr-line-1"), "{host_stream:?}");
        assert!(host_stream.contains("host-stdout-line-2"), "{host_stream:?}");
        assert!(
            !host_stream.contains("__MARKLET_TS_RESULT__"),
            "{host_stream:?}"
        );
    }

    // 5. Sealed Test Cases refuse unmocked side_effect:true tools (static allow_real & runtime tool/llm)
    let _ = std::fs::remove_file(&bash_marker);
    std::fs::write(
        ws_dir.join("workflows/side_tool_wf.test.yaml"),
        r#"workflow: side_tool_wf
cases:
  - name: allow_real_rejected
    input: {}
    allow_real: [stream_side_bash]
    expect:
      status: completed
"#,
    )
    .unwrap();
    let wf_dir = ws_dir.join("workflows");
    let avail_wfs = marklet_core::config::workflow::collect_workspace_workflow_names(&wf_dir);
    let wf_contracts = marklet_core::config::workflow::collect_workspace_workflows(&wf_dir);
    let reg_tools = registry.registered_names().await;
    let approval_tools = registry.approval_gated_names().await;
    let side_effect_tools = registry.side_effect_names().await;
    let static_diags = validate_workspace_test_files(
        &ws_dir,
        &TestValidationContext {
            available_workflows: &avail_wfs,
            workflow_contracts: &wf_contracts,
            registered_tools: &reg_tools,
            approval_gated_tools: &approval_tools,
            side_effect_tools: &side_effect_tools,
            configured_mcp_servers: &HashSet::new(),
        },
    );
    assert!(
        static_diags.iter().any(|d| d.code == "ALLOW_REAL_SIDE_EFFECT"),
        "{static_diags:?}"
    );

    let sb_allow_real = Arc::new(marklet_core::testing::TestSandbox::new(
        &marklet_core::testing::WorkflowTestCase {
            name: "bypass_attempt".into(),
            description: None,
            conversation: None,
            input: json!({}),
            allow_real: vec!["stream_side_bash".into()],
            allow_real_llm: true,
            checkpoints: Vec::new(),
            fixtures: Default::default(),
            mocks: Default::default(),
            expect: Default::default(),
        },
        store.clone(),
    ));
    let sb_tool_run = {
        let __trace_id: String = "trc_adr19_sb_tool".into();
        let __session_id: String = "sess_adr19_sb".into();
        let __workspace = ws.clone();
        let __workflow = wf_tool.clone();
        let __input = json!({});
        let __source: String = "test".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key)
            .in_test_sandbox(sb_allow_real.clone());
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(sb_tool_run.status, RunStatus::Failed);
    assert!(
        sb_tool_run
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unmocked_side_effect_tool"),
        "{:?}",
        sb_tool_run.error
    );
    assert!(!bash_marker.exists());

    let sb_llm_run = {
        let __trace_id: String = "trc_adr19_sb_llm".into();
        let __session_id: String = "sess_adr19_sb".into();
        let __workspace = ws.clone();
        let __workflow = wf_llm;
        let __input = json!({});
        let __source: String = "test".into();
        let __models = models.clone();
        let __default_model = None;
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key)
            .in_test_sandbox(sb_allow_real);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(sb_llm_run.status, RunStatus::Failed);
    assert!(
        sb_llm_run
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unmocked_side_effect_tool"),
        "{:?}",
        sb_llm_run.error
    );
    assert!(!bash_marker.exists());

    // Mocked side_effect:true, require_approval:false case succeeds with zero approvals
    std::fs::write(
        ws_dir.join("workflows/side_tool_wf.test.yaml"),
        r#"workflow: side_tool_wf
cases:
  - name: mocked_unapproved_side_effect
    input: {}
    mocks:
      tools:
        stream_side_bash: { output: "mocked ok" }
    expect:
      status: completed
      approvals: []
"#,
    )
    .unwrap();
    let test_res = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws,
        workflow_filter: Some("side_tool_wf".into()),
        case_filter: None,
        include_callers: false,
        models,
        default_model: None,
        registry,
        resolver,
        redactor,
        persistent_store: store,
    })
    .await
    .unwrap();
    assert_eq!(test_res.passed, 1, "{test_res:?}");
    assert_eq!(test_res.failed, 0, "{test_res:?}");
}

#[derive(Default)]
struct MockA2aPeerServerState {
    send_count: std::sync::atomic::AtomicUsize,
    get_count: std::sync::atomic::AtomicUsize,
    cancel_count: std::sync::atomic::AtomicUsize,
    poll_until_complete: std::sync::atomic::AtomicUsize,
    seen_task_ids: tokio::sync::Mutex<Vec<String>>,
    tasks: tokio::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>,
}

async fn spawn_mock_a2a_peer_server(
    state: Arc<MockA2aPeerServerState>,
) -> (u16, tokio::task::JoinHandle<()>) {
    use serde_json::Value;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let st = state.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(4096);
                let mut tmp = [0u8; 1024];
                let header_end;
                loop {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let mut content_len: usize = 0;
                for line in head.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut remaining = content_len.saturating_sub(buf.len() - header_end);
                while remaining > 0 {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    remaining = content_len.saturating_sub(buf.len() - header_end);
                }
                let req_line = head.lines().next().unwrap_or("");
                let body_slice = &buf[header_end..buf.len().min(header_end + content_len)];

                if req_line.starts_with("GET /.well-known/agent-card.json") {
                    let card = json!({
                        "name": "reviewer",
                        "url": format!("http://127.0.0.1:{port}/a2a"),
                        "skills": [{
                            "id": "analyze",
                            "name": "analyze",
                            "description": "Analyze text on remote peer",
                            "inputSchema": {
                                "type": "object",
                                "required": ["text"],
                                "properties": {
                                    "text": { "type": "string" }
                                }
                            },
                            "outputSchema": {
                                "type": "object",
                                "required": ["summary"],
                                "properties": {
                                    "summary": { "type": "string" }
                                }
                            }
                        }]
                    });
                    let body = card.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    return;
                }

                let req: Value = serde_json::from_slice(body_slice).unwrap_or_default();
                let rpc_id = req.get("id").cloned().unwrap_or(json!("1"));
                let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let params = req.get("params").cloned().unwrap_or_default();

                match method {
                    "SendStreamingMessage" => {
                        st.send_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let tid = params
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("tsk_stream")
                            .to_string();
                        st.seen_task_ids.lock().await.push(tid.clone());
                        let ev1 = json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": {
                                "kind": "artifact-update",
                                "taskId": tid,
                                "artifact": {
                                    "artifactId": "art_stream",
                                    "parts": [{ "kind": "data", "data": { "summary": "streamed ok" } }]
                                }
                            }
                        });
                        let ev2 = json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": {
                                "kind": "status-update",
                                "taskId": tid,
                                "status": { "state": "completed" },
                                "final": true
                            }
                        });
                        let sse_body = format!("data: {ev1}\n\ndata: {ev2}\n\n");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse_body.len(),
                            sse_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    "SendMessage" => {
                        st.send_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let tid = params
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("tsk_mock")
                            .to_string();
                        st.seen_task_ids.lock().await.push(tid.clone());
                        let text_in = params
                            .pointer("/input/text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("ok");
                        let completed_task = json!({
                            "id": tid,
                            "kind": "task",
                            "status": { "state": "completed" },
                            "artifacts": [{
                                "artifactId": "art_1",
                                "parts": [{ "kind": "data", "data": { "summary": format!("analyzed:{text_in}") } }]
                            }]
                        });
                        st.tasks.lock().await.insert(tid.clone(), completed_task.clone());
                        let remaining_polls = st.poll_until_complete.load(std::sync::atomic::Ordering::SeqCst);
                        let initial = if remaining_polls > 0 {
                            json!({
                                "id": tid,
                                "kind": "task",
                                "status": { "state": "working" },
                                "artifacts": []
                            })
                        } else {
                            completed_task
                        };
                        let resp_body = json!({ "jsonrpc": "2.0", "id": rpc_id, "result": initial }).to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    "GetTask" => {
                        let count = st.get_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        let tid = params
                            .get("id")
                            .or_else(|| params.get("taskId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let polls_needed = st.poll_until_complete.load(std::sync::atomic::Ordering::SeqCst);
                        let resp_body = if let Some(stored) = st.tasks.lock().await.get(tid).cloned() {
                            if count <= polls_needed {
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": rpc_id,
                                    "result": {
                                        "id": tid,
                                        "kind": "task",
                                        "status": { "state": "working" },
                                        "artifacts": []
                                    }
                                })
                            } else {
                                json!({ "jsonrpc": "2.0", "id": rpc_id, "result": stored })
                            }
                        } else {
                            json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "error": { "code": -32001, "message": format!("Task `{tid}` not found") }
                            })
                        }
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    "CancelTask" => {
                        st.cancel_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let tid = params
                            .get("id")
                            .or_else(|| params.get("taskId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let resp_body = json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": {
                                "id": tid,
                                "kind": "task",
                                "status": { "state": "canceled" },
                                "artifacts": []
                            }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    _ => {
                        let resp_body = json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "error": { "code": -32601, "message": "Method not found" }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                }
            });
        }
    });
    (port, handle)
}

#[test]
fn a2a_peers_config_diagnostics_and_workflow_warnings() {
    use marklet_core::config::schema::get_config_schema;
    use marklet_core::config::tools::{
        parse_tools_yaml, validate_tools_diagnostics, A2aPeerConfig, McpServerConfig,
        McpTransport, ToolsYamlFile,
    };

    // JSON Schema exposes `a2a_peers`
    let (_, schema) = get_config_schema("tools").unwrap();
    assert!(
        schema
            .pointer("/properties/a2a_peers/items/properties/agent_id")
            .is_some(),
        "{schema}"
    );

    // parse_tools_yaml rejects invalid A2A peer definitions upfront
    let bad_parse_err = parse_tools_yaml("a2a_peers:\n  - name: empty_peer\n", "config/tools.yaml")
        .unwrap_err()
        .to_string();
    assert!(bad_parse_err.contains("agent_id") || bad_parse_err.contains("url"), "{bad_parse_err}");

    // validate_tools_diagnostics emits INVALID_A2A_PEER, DUPLICATE_A2A_PEER, CONFLICTING_A2A_PEER_NAME
    let peer_base = A2aPeerConfig {
        name: "dup_peer".to_string(),
        agent_id: None,
        hub_url: None,
        url: Some("https://a.example.com".to_string()),
        auth_token: None,
        require_approval_skills: Vec::new(),
        side_effect_skills: Vec::new(),
        timeout_ms: 30_000,
        max_output_chars: 32_000,
        refresh_interval_secs: 300,
        source_file: None,
    };
    let parsed = ToolsYamlFile {
        mcp_servers: vec![McpServerConfig {
            name: "shared_alias".to_string(),
            transport: McpTransport::StreamableHttp,
            command: None,
            args: Vec::new(),
            cwd: None,
            env: Default::default(),
            url: Some("https://example.com/mcp".to_string()),
            headers: Default::default(),
            require_approval_tools: Vec::new(),
            tool_output_schemas: Default::default(),
            timeout_ms: 30_000,
            max_output_chars: 32_000,
            refresh_interval_secs: 300,
            source_file: None,
        }],
        a2a_peers: vec![
            A2aPeerConfig {
                name: "empty_peer".to_string(),
                url: None,
                ..peer_base.clone()
            },
            peer_base.clone(),
            A2aPeerConfig {
                url: Some("https://b.example.com".to_string()),
                ..peer_base.clone()
            },
            A2aPeerConfig {
                name: "shared_alias".to_string(),
                agent_id: Some("node-b".to_string()),
                url: None,
                ..peer_base
            },
        ],
        ..Default::default()
    };
    let diags = validate_tools_diagnostics(&parsed);
    let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"INVALID_A2A_PEER"), "{diags:?}");
    assert!(codes.contains(&"DUPLICATE_A2A_PEER"), "{diags:?}");
    assert!(codes.contains(&"CONFLICTING_A2A_PEER_NAME"), "{diags:?}");

    // Workflow validation emits UNKNOWN_A2A_PEER_TOOL Warning when peer is configured but unfetched
    let wf_md = r#"---
name: a2a_diag_wf
model: mock-smart
steps:
  - id: ask_peer
    type: tool
    tool: reviewer.analyze
    args:
      text: "hello"
    terminal: true
---
## Output
{{steps.ask_peer.output}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let configured_a2a = HashSet::from(["reviewer".to_string()]);
    let reg_tools = HashSet::<String>::new();
    let wf_diags = WorkspaceSnapshot::in_memory()
        .with_tools(reg_tools)
        .with_a2a_peers(configured_a2a)
        .with_models(["mock-smart".to_string()])
        .check_workflow(&wf);
    assert!(
        wf_diags
            .iter()
            .any(|d| d.code == "UNKNOWN_A2A_PEER_TOOL" && d.severity == DiagnosticSeverity::Warning),
        "{wf_diags:?}"
    );
}

#[tokio::test]
async fn a2a_peer_registry_execution_polling_sse_and_run_recovery() {
    use marklet_core::config::tools::parse_tools_yaml;
    use marklet_core::engine::events::RunOrigin;
    use marklet_core::engine::runner::RecoveryLaunchContext;
    use marklet_core::llm::TokenUsage;
    use marklet_core::registry::a2a::derive_deterministic_a2a_task_id;
    use marklet_core::registry::UnifiedToolSource;

    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("ws");
    seed_workspace_files(&ws_dir).unwrap();
    let db_path = dir.path().join("state.db");
    let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
    let ws = WorkspaceRecord {
        id: "ws_a2a".to_string(),
        name: "A2A Test WS".to_string(),
        path: ws_dir.to_string_lossy().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await.unwrap();

    let mock_st = Arc::new(MockA2aPeerServerState::default());
    mock_st
        .poll_until_complete
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let (port, _srv_h) = spawn_mock_a2a_peer_server(mock_st.clone()).await;

    let tools_yaml = format!(
        r#"
a2a_peers:
  - name: reviewer
    url: "http://127.0.0.1:{port}"
    side_effect_skills:
      - analyze
    timeout_ms: 5000
  - name: readonly_peer
    url: "http://127.0.0.1:{port}"
    timeout_ms: 5000
"#
    );
    let tools_file = parse_tools_yaml(&tools_yaml, "config/tools.yaml").unwrap();
    let resolver = Arc::new(SecretResolver::new(dir.path().to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(
        ToolRegistry::builder(ws_dir.clone())
            .marklet_home(dir.path().to_path_buf())
            .build(),
    );
    registry.reload(&ws_dir, &tools_file, &resolver, &redactor).await;

    let tools = registry.list_tools().await;
    let analyze_info = tools
        .iter()
        .find(|t| t.name == "reviewer.analyze")
        .expect("reviewer.analyze auto-registered");
    assert_eq!(
        analyze_info.source,
        UnifiedToolSource::A2a {
            peer: "reviewer".to_string()
        }
    );
    assert!(tools.iter().any(|t| t.name == "reviewer.send_task"));
    assert!(tools.iter().any(|t| t.name == "reviewer.get_task"));
    assert!(tools.iter().any(|t| t.name == "reviewer.cancel_task"));

    // 1. Live skill call: polls GetTask after initial `working` and records deterministic tsk_ id.
    let wf_md = r#"---
name: a2a_skill_wf
model: mock-smart
steps:
  - id: call_peer
    type: tool
    tool: reviewer.analyze
    args:
      text: "{{input.text}}"
  - id: finish
    type: end
---
## finish
{{steps.call_peer.output.summary}}
"#;
    let wf = parse_workflow_markdown(wf_md).unwrap();
    let (events_tx, _) = broadcast::channel(64);
    let models = load_models_for_workspace(dir.path(), Some(&ws_dir)).unwrap_or_else(|_| {
        let mut m = BTreeMap::new();
        m.insert("mock-smart".to_string(), builtin_mock_model());
        m
    });
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));

    let live_run = {
        let __trace_id: String = "trc_a2a_live".to_string();
        let __session_id: String = "sess_a2a_live".to_string();
        let __workspace = ws.clone();
        let __workflow = wf.clone();
        let __source: String = "studio".to_string();
        let __input = json!({ "text": "hello-poll" });
        let __models = models.clone();
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(live_run.status, RunStatus::Completed, "{live_run:?}");
    assert_eq!(
        live_run.final_output.as_deref().unwrap_or("").trim(),
        "analyzed:hello-poll"
    );
    assert_eq!(mock_st.send_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(mock_st.get_count.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    let expected_live_tid =
        derive_deterministic_a2a_task_id("trc_a2a_live", "s:call_peer#v1/a:1/tool");
    assert_eq!(
        mock_st.seen_task_ids.lock().await.first().map(String::as_str),
        Some(expected_live_tid.as_str())
    );

    // 2. `wait: false` skips `output_schema` check and returns `{ task_id, state: "working", ... }`.
    let wf_nowait_md = r#"---
name: a2a_nowait_wf
model: mock-smart
steps:
  - id: kick_peer
    type: tool
    tool: reviewer.analyze
    args:
      text: "async-job"
      wait: false
  - id: finish
    type: end
---
## finish
{{steps.kick_peer.output.task_id}}:{{steps.kick_peer.output.state}}
"#;
    let wf_nowait = parse_workflow_markdown(wf_nowait_md).unwrap();
    let nowait_run = {
        let __trace_id: String = "trc_a2a_nowait".to_string();
        let __session_id: String = "sess_a2a_nowait".to_string();
        let __workspace = ws.clone();
        let __workflow = wf_nowait;
        let __source: String = "studio".to_string();
        let __input = json!({});
        let __models = models.clone();
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(nowait_run.status, RunStatus::Completed, "{nowait_run:?}");
    let nowait_expected_tid =
        derive_deterministic_a2a_task_id("trc_a2a_nowait", "s:kick_peer#v1/a:1/tool");
    assert_eq!(
        nowait_run.final_output.as_deref().unwrap_or("").trim(),
        format!("{nowait_expected_tid}:working")
    );

    // 3. `stream: true` exercises SSE `SendStreamingMessage` + `cancel_task` / `get_task`.
    let sse_out = registry
        .execute(
            "reviewer.send_task",
            &json!({ "skill": "analyze", "message": "via-sse", "stream": true }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(sse_out.is_ok(), "{sse_out:?}");
    assert!(sse_out.into_tool_content().contains("streamed ok"));

    let cancel_out = registry
        .execute(
            "reviewer.cancel_task",
            &json!({ "task_id": expected_live_tid }),
            &resolver,
            &redactor,
        )
        .await;
    assert!(cancel_out.is_ok(), "{cancel_out:?}");
    assert_eq!(
        mock_st.cancel_count.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // 4a. Run Recovery of interrupted side-effecting A2A call whose task_id EXISTS remotely:
    // Must query `GetTask(task_id)` FIRST and NEVER re-send `SendMessage`!
    mock_st.poll_until_complete.store(0, std::sync::atomic::Ordering::SeqCst);
    mock_st.send_count.store(0, std::sync::atomic::Ordering::SeqCst);
    mock_st.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
    let rec_trace = "trc_a2a_rec_hit";
    let rec_pos = "s:call_peer#v1/a:1/tool";
    let rec_tid = derive_deterministic_a2a_task_id(rec_trace, rec_pos);
    mock_st.tasks.lock().await.insert(
        rec_tid.clone(),
        json!({
            "id": rec_tid,
            "kind": "task",
            "status": { "state": "completed" },
            "artifacts": [{
                "artifactId": "art_rec",
                "parts": [{ "kind": "data", "data": { "summary": "recovered-from-remote" } }]
            }]
        }),
    );
    let started_at = chrono::Utc::now().to_rfc3339();
    store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: rec_trace.to_string(),
            session_id: "sess_a2a_rec".to_string(),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workflow_name: wf.name.clone(),
            source: "studio".to_string(),
            origin: RunOrigin::from_source("studio"),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({ "text": "unused" }),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: started_at.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    store
        .insert_journal_started(
            rec_trace,
            rec_pos,
            "tool_call",
            Some("reviewer.analyze"),
            true,
            Some(&rec_tid),
        )
        .await
        .unwrap();

    let recovered = {
        let __trace_id: String = rec_trace.to_string();
        let __session_id: String = "sess_a2a_rec".to_string();
        let __workspace = ws.clone();
        let __workflow = wf.clone();
        let __source: String = "studio".to_string();
        let __input = json!({ "text": "unused" });
        let __models = models.clone();
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key)
            .recovery((Some(RecoveryLaunchContext {
                previous_status: "running".to_string(),
                reason: "daemon_restart".to_string(),
                initial_active_exec_ms: 50,
                started_at: started_at.clone(),
            })).expect("recovery ctx"))
            .already_inserted(true);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(recovered.status, RunStatus::Completed, "{recovered:?}");
    assert_eq!(
        recovered.final_output.as_deref().unwrap_or("").trim(),
        "recovered-from-remote"
    );
    assert_eq!(
        mock_st.send_count.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "Run Recovery MUST NOT re-send SendMessage when GetTask succeeds"
    );
    assert_eq!(
        mock_st.get_count.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // 4b. Side-effecting A2A call whose task_id is NOT found (-32001) on recovery must abort with
    // `interrupted_side_effect_unknown` and NEVER re-send `SendMessage`.
    mock_st.send_count.store(0, std::sync::atomic::Ordering::SeqCst);
    mock_st.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
    let missing_se_trace = "trc_a2a_rec_se_miss";
    let missing_se_tid = derive_deterministic_a2a_task_id(missing_se_trace, rec_pos);
    store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: missing_se_trace.to_string(),
            session_id: "sess_a2a_se_miss".to_string(),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workflow_name: wf.name.clone(),
            source: "studio".to_string(),
            origin: RunOrigin::from_source("studio"),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({ "text": "missing" }),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: started_at.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    store
        .insert_journal_started(
            missing_se_trace,
            rec_pos,
            "tool_call",
            Some("reviewer.analyze"),
            true,
            Some(&missing_se_tid),
        )
        .await
        .unwrap();
    let rec_miss_se = {
        let __trace_id: String = missing_se_trace.to_string();
        let __session_id: String = "sess_a2a_se_miss".to_string();
        let __workspace = ws.clone();
        let __workflow = wf;
        let __source: String = "studio".to_string();
        let __input = json!({ "text": "missing" });
        let __models = models.clone();
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry.clone();
        let __resolver = resolver.clone();
        let __redactor = redactor.clone();
        let __store = store.clone();
        let __approval_broker = broker.clone();
        let __events_tx = events_tx.clone();
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key)
            .recovery((Some(RecoveryLaunchContext {
                previous_status: "running".to_string(),
                reason: "daemon_restart".to_string(),
                initial_active_exec_ms: 50,
                started_at: started_at.clone(),
            })).expect("recovery ctx"))
            .already_inserted(true);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(rec_miss_se.status, RunStatus::Failed);
    assert!(
        rec_miss_se
            .error
            .as_deref()
            .unwrap_or("")
            .contains("interrupted_side_effect_unknown"),
        "{:?}",
        rec_miss_se.error
    );
    assert_eq!(mock_st.send_count.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 4c. Non-side-effecting A2A call whose task_id is NOT found (-32001) on recovery safely
    // replays `SendMessage` with the identical deterministic `task_id`.
    let wf_ro_md = r#"---
name: a2a_ro_wf
model: mock-smart
steps:
  - id: call_peer
    type: tool
    tool: readonly_peer.analyze
    args:
      text: "{{input.text}}"
  - id: finish
    type: end
---
## finish
{{steps.call_peer.output.summary}}
"#;
    let wf_ro = parse_workflow_markdown(wf_ro_md).unwrap();
    let ro_trace = "trc_a2a_rec_ro_miss";
    let ro_tid = derive_deterministic_a2a_task_id(ro_trace, rec_pos);
    mock_st.send_count.store(0, std::sync::atomic::Ordering::SeqCst);
    mock_st.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
    mock_st.seen_task_ids.lock().await.clear();
    store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: ro_trace.to_string(),
            session_id: "sess_a2a_ro_miss".to_string(),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workflow_name: wf_ro.name.clone(),
            source: "studio".to_string(),
            origin: RunOrigin::from_source("studio"),
            actor: marklet_core::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({ "text": "replay-ro" }),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: started_at.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    store
        .insert_journal_started(
            ro_trace,
            rec_pos,
            "tool_call",
            Some("readonly_peer.analyze"),
            false,
            Some(&ro_tid),
        )
        .await
        .unwrap();
    let rec_ro = {
        let __trace_id: String = ro_trace.to_string();
        let __session_id: String = "sess_a2a_ro_miss".to_string();
        let __workspace = ws;
        let __workflow = wf_ro;
        let __source: String = "studio".to_string();
        let __input = json!({ "text": "replay-ro" });
        let __models = models;
        let __default_model = Some("mock-smart".to_string());
        let __registry = registry;
        let __resolver = resolver;
        let __redactor = redactor;
        let __store = store;
        let __approval_broker = broker;
        let __events_tx = events_tx;
        let __approval_timeout_ms = 5_000;
        let __cancel_token = None;
        let __depth = 0;
        let __parent_trace_id = None;
        let __actor = None;
        let __conversation_key = None;
        let __home = __resolver.marklet_home().to_path_buf();
        let mut __cfg = SupervisorConfig::new(__home).with_events_and_broker(__events_tx, __approval_broker);
        __cfg.approval_timeout_ms = __approval_timeout_ms;
        let __sup = RunSupervisor::for_test_snapshot_with(
            __cfg,
            snapshot_for_test(__workspace.clone(), __models, __default_model, __registry, __resolver, __redactor),
            __store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        );
        let __builder = __sup
            .run(&__workspace.id, WorkflowTarget::Parsed(__workflow))
            .trace_id(__trace_id)
            .session_id(__session_id)
            .input(__input)
            .source(__source)
            .approval_timeout_ms(__approval_timeout_ms)
            .maybe_cancel_token(__cancel_token)
            .depth(__depth)
            .maybe_parent_trace_id(__parent_trace_id)
            .maybe_actor(__actor)
            .maybe_conversation_key(__conversation_key)
            .recovery((Some(RecoveryLaunchContext {
                previous_status: "running".to_string(),
                reason: "daemon_restart".to_string(),
                initial_active_exec_ms: 50,
                started_at,
            })).expect("recovery ctx"))
            .already_inserted(true);
        async move { __builder.await.map_err(|e| e.into_string()) }
    }
    .await
    .unwrap();
    assert_eq!(rec_ro.status, RunStatus::Completed, "{rec_ro:?}");
    assert_eq!(
        rec_ro.final_output.as_deref().unwrap_or("").trim(),
        "analyzed:replay-ro"
    );
    assert_eq!(mock_st.get_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(mock_st.send_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        mock_st.seen_task_ids.lock().await.first().map(String::as_str),
        Some(ro_tid.as_str())
    );
}






#[tokio::test]
async fn scripted_llm_adapter_runs_multi_turn_tool_loop_without_sockets() {
    use marklet_core::llm::{FunctionCallSpec, ScriptedTurn, ToolCallRequest};
    use marklet_core::supervisor::TestWorkspaceBuilder;

    let mut scripted_cfg = builtin_mock_model();
    scripted_cfg.name = "scripted".to_string();
    let tw = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg)
        .with_default_model("scripted")
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: lookup_order
    type: bash
    description: Look up order status by ID
    command: "/bin/sh"
    args: ["-c", "printf '%s' '{\"status\":\"shipped\",\"carrier\":\"SF\"}'"]
    parameters:
      type: object
      properties:
        order_id: { type: string }
      required: ["order_id"]
"#,
        )
        .with_workflow(
            "order_agent",
            r#"---
name: order_agent
model: scripted
steps:
  - id: answer
    type: llm
    tools: ["lookup_order"]
    terminal: true
---
## answer
Check order {{input.order_id}}.
"#,
        )
        .with_scripted_llm(vec![
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_ord_1".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "lookup_order".to_string(),
                    arguments: r#"{"order_id":"ORD-9001"}"#.to_string(),
                },
            }]),
            ScriptedTurn::Text("Order ORD-9001 is shipped via SF.".to_string()),
        ])
        .build()
        .await
        .unwrap();

    let run = tw
        .supervisor
        .run(&tw.workspace.id, "order_agent")
        .input(json!({ "order_id": "ORD-9001" }))
        .source("manual")
        .await
        .unwrap();

    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    assert_eq!(
        run.final_output.as_deref(),
        Some("Order ORD-9001 is shipped via SF.")
    );
    let detail = tw.store.get_run_detail(&run.trace_id).await.unwrap().unwrap();
    assert_eq!(detail.steps[0].tool_calls.len(), 1);
    assert_eq!(detail.steps[0].tool_calls[0].tool_name, "lookup_order");
    assert_eq!(detail.steps[0].tool_calls[0].status, "ok");
}

#[tokio::test]
async fn llm_step_approval_rearm_and_ts_abort_grace_honor_step_cancellation() {
    use marklet_core::llm::{FunctionCallSpec, ScriptedLlmAdapter, ScriptedTurn, ToolCallRequest};
    use marklet_core::store::turso::tool_kv::KvScope;
    use marklet_core::supervisor::TestWorkspaceBuilder;

    // 1. Live RequestLive + recovered RearmPending Approval Gate both race wait_cancelled cleanly.
    let mut scripted_cfg = builtin_mock_model();
    scripted_cfg.name = "scripted".to_string();
    let tw = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg.clone())
        .with_default_model("scripted")
        .with_approval_timeout_ms(30_000)
        .with_lease_policy(LeasePolicy::Recoverable {
            executor_id: "exec-old".to_string(),
            lease_ttl_ms: 80,
        })
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: gated_echo
    type: bash
    require_approval: true
    description: Approval gated echo tool
    command: "/bin/sh"
    args: ["-c", "printf '%s' 'ok'"]
"#,
        )
        .with_workflow(
            "llm_approval_cancel",
            r#"---
name: llm_approval_cancel
model: scripted
steps:
  - id: ask
    type: llm
    tools: ["gated_echo"]
    terminal: true
---
## ask
Call gated_echo.
"#,
        )
        .with_scripted_llm(vec![
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_apr_1".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "gated_echo".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_apr_2".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "gated_echo".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
        ])
        .build()
        .await
        .unwrap();

    // 1a. Live RequestLive honors step cancellation immediately instead of hanging 30s.
    let mut rx_live = tw.supervisor.subscribe_events();
    let sup_live = tw.supervisor.clone();
    let trace_live = "trc_llm_apr_live".to_string();
    let trace_live_evt = trace_live.clone();
    tokio::spawn(async move {
        while let Ok(evt) = rx_live.recv().await {
            if let RunEvent::ApprovalRequested { approval, rearmed } = evt
                && approval.trace_id == trace_live_evt
                && !rearmed
            {
                let _ = sup_live.cancel_run(&trace_live_evt).await;
                break;
            }
        }
    });

    let live_start = std::time::Instant::now();
    let live_run = tw
        .supervisor
        .run(&tw.workspace.id, "llm_approval_cancel")
        .trace_id(&trace_live)
        .session_id("sess_llm_apr_live")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(live_run.status, RunStatus::Cancelled);
    assert!(
        live_start.elapsed() < std::time::Duration::from_secs(5),
        "RequestLive cancellation hung: {:?}",
        live_start.elapsed()
    );

    // 1b. Simulate recovery during WaitingApproval on a fresh supervisor (RearmPending),
    // and verify cancel_run unblocks RearmPending immediately too.
    let trace_rearm = "trc_llm_apr_rearm".to_string();
    let (tx1, _) = broadcast::channel(32);
    let broker1 = Arc::new(ApprovalBroker::new(tx1.clone(), tw.store.clone()));
    let mut cfg1 = SupervisorConfig::new(tw.home_dir.clone()).with_events_and_broker(tx1, broker1);
    cfg1.approval_timeout_ms = 30_000;
    let sup1 = RunSupervisor::for_test_snapshot_with(
        cfg1,
        snapshot_for_test(
            tw.workspace.clone(),
            tw.models.clone(),
            tw.default_model.clone(),
            tw.registry.clone(),
            tw.resolver.clone(),
            tw.redactor.clone(),
        ),
        tw.store.clone(),
        Arc::new(ScriptedLlmAdapter::new(vec![ScriptedTurn::ToolCalls(vec![
            ToolCallRequest {
                id: "call_apr_rearm".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "gated_echo".to_string(),
                    arguments: "{}".to_string(),
                },
            },
        ])])),
        LeasePolicy::Unleased,
    );
    let mut rx_rearm_seed = sup1.subscribe_events();
    let sup1_run = sup1.clone();
    let ws_id = tw.workspace.id.clone();
    let trace_c = trace_rearm.clone();
    let _seed_handle = tokio::spawn(async move {
        let _ = sup1_run
            .run(&ws_id, "llm_approval_cancel")
            .trace_id(&trace_c)
            .session_id("sess_llm_apr_rearm")
            .input(json!({}))
            .source("test")
            .await;
    });
    let mut entered_wait = false;
    let seed_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < seed_deadline {
        if let Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) =
            tokio::time::timeout(std::time::Duration::from_millis(250), rx_rearm_seed.recv()).await
            && approval.trace_id == trace_rearm
        {
            entered_wait = true;
            break;
        }
    }
    assert!(entered_wait, "seeded run never entered WaitingApproval");
    let seeded_rec = tw
        .store
        .get_run_record(&trace_rearm)
        .await
        .unwrap()
        .expect("seeded run record exists");

    let (tx2, _) = broadcast::channel(32);
    let broker2 = Arc::new(ApprovalBroker::new(tx2.clone(), tw.store.clone()));
    let mut cfg2 = SupervisorConfig::new(tw.home_dir.clone()).with_events_and_broker(tx2, broker2);
    cfg2.approval_timeout_ms = 30_000;
    let sup2 = RunSupervisor::for_test_snapshot_with(
        cfg2,
        snapshot_for_test(
            tw.workspace.clone(),
            tw.models.clone(),
            tw.default_model.clone(),
            tw.registry.clone(),
            tw.resolver.clone(),
            tw.redactor.clone(),
        ),
        tw.store.clone(),
        Arc::new(ScriptedLlmAdapter::new(Vec::<ScriptedTurn>::new())),
        LeasePolicy::Unleased,
    );
    let mut rx_rearm = sup2.subscribe_events();
    let sup2_c = sup2.clone();
    let trace_rearm_c = trace_rearm.clone();
    tokio::spawn(async move {
        while let Ok(evt) = rx_rearm.recv().await {
            if let RunEvent::ApprovalRequested { approval, rearmed } = evt
                && approval.trace_id == trace_rearm_c
                && rearmed
            {
                let _ = sup2_c.cancel_run(&trace_rearm_c).await;
                break;
            }
        }
    });

    let rearm_start = std::time::Instant::now();
    let final_rearm = sup2
        .run(&tw.workspace.id, "llm_approval_cancel")
        .trace_id(&trace_rearm)
        .session_id("sess_llm_apr_rearm")
        .input(json!({}))
        .source("test")
        .recovery(marklet_core::engine::runner::RecoveryLaunchContext {
            previous_status: "waiting_approval".to_string(),
            reason: "daemon_restart".to_string(),
            initial_active_exec_ms: 10,
            started_at: seeded_rec.started_at,
        })
        .already_inserted(true)
        .await
        .unwrap();
    assert_eq!(final_rearm.status, RunStatus::Cancelled);
    assert!(
        rearm_start.elapsed() < std::time::Duration::from_secs(5),
        "RearmPending cancellation hung: {:?}",
        rearm_start.elapsed()
    );

    // 2. Live TypeScript Tool inside LLM Step receives the 350ms ctx.signal abort grace window
    // on step timeout instead of being dropped immediately by an outer select!.
    let tw_ts = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg)
        .with_default_model("scripted")
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: graceful_ts
    type: ts
    description: TypeScript tool performing async cleanup on abort
    timeout_ms: 5000
    code: |
      export default async function (_input, ctx) {
        return await new Promise((resolve) => {
          ctx.signal.addEventListener("abort", async () => {
            await ctx.kv.set("grace_marker", { aborted: true, runId: ctx.run.runId }, { ttl: "10m", scope: "workspace" });
            resolve({ graceful: true });
          });
        });
      }
"#,
        )
        .with_workflow(
            "ts_abort_grace_llm",
            r#"---
name: ts_abort_grace_llm
model: scripted
steps:
  - id: work
    type: llm
    tools: ["graceful_ts"]
    timeout: 120ms
    max_attempts: 1
    terminal: true
---
## work
Invoke graceful_ts.
"#,
        )
        .with_scripted_llm(vec![ScriptedTurn::ToolCalls(vec![ToolCallRequest {
            id: "call_ts_abort".to_string(),
            call_type: "function".to_string(),
            function: FunctionCallSpec {
                name: "graceful_ts".to_string(),
                arguments: "{}".to_string(),
            },
        }])])
        .build()
        .await
        .unwrap();

    let ts_run = tw_ts
        .supervisor
        .run(&tw_ts.workspace.id, "ts_abort_grace_llm")
        .trace_id("trc_ts_grace_llm")
        .session_id("sess_ts_grace_llm")
        .input(json!({}))
        .source("test")
        .await
        .unwrap();
    assert_eq!(ts_run.status, RunStatus::Failed);
    assert!(
        ts_run.error.as_deref().unwrap_or("").contains("step_timeout:"),
        "expected step_timeout error, got {:?}",
        ts_run.error
    );
    let marker = tw_ts
        .store
        .kv_get_scoped(
            &tw_ts.workspace.id,
            "graceful_ts",
            KvScope::Workspace,
            "grace_marker",
        )
        .await
        .unwrap();
    assert_eq!(
        marker,
        Some(json!({ "aborted": true, "runId": "trc_ts_grace_llm" })),
        "TypeScript Tool ctx.signal abort listener must finish inside the 350ms grace window"
    );
}

#[tokio::test]
async fn llm_step_callable_subworkflow_enforces_allowed_actors_before_test_mock_and_inherits_llm_factory() {
    use marklet_core::config::actors::{Actor, ActorKind};
    use marklet_core::llm::{FunctionCallSpec, ScriptedTurn, ToolCallRequest};
    use marklet_core::supervisor::TestWorkspaceBuilder;
    use marklet_core::testing::{TestSandbox, WorkflowTestCase};

    let mut scripted_cfg = builtin_mock_model();
    scripted_cfg.name = "scripted".to_string();
    let tw = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg)
        .with_default_model("scripted")
        .with_file(
            "config/actors.yaml",
            r#"groups:
  admins:
    - alice
"#,
        )
        .with_file(
            "config/connections.yaml",
            r#"connections:
  - name: docs
    kind: files
    access: read
    root: "./data"
"#,
        )
        .with_file("data/parent.txt", "parent-doc")
        .with_file("data/child.txt", "child-doc")
        .with_workflow(
            "restricted_child",
            r#"---
name: restricted_child
model: scripted
description: Restricted child workflow for admins only
allowed_actors:
  - "group:admins"
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  required: ["ok"]
  properties:
    ok: { type: boolean }
steps:
  - id: done
    type: end
---
## done
{"ok":true}
"#,
        )
        .with_workflow(
            "wf_step_caller",
            r#"---
name: wf_step_caller
model: scripted
steps:
  - id: call_restricted
    type: workflow
    workflow: restricted_child
    terminal: true
---
"#,
        )
        .with_workflow(
            "llm_step_caller",
            r#"---
name: llm_step_caller
model: scripted
steps:
  - id: call_restricted
    type: llm
    workflows: ["restricted_child"]
    terminal: true
---
## call_restricted
Call restricted_child.
"#,
        )
        .with_workflow(
            "allowed_child",
            r#"---
name: allowed_child
model: scripted
description: Child workflow reading docs with citations
allowed_actors:
  - "group:admins"
input_schema:
  type: object
  properties: {}
output_schema:
  type: object
  required: ["summary"]
  properties:
    summary: { type: string }
steps:
  - id: answer
    type: llm
    tools: ["docs.read"]
    citations: required
    terminal: true
---
## answer
Read data.
"#,
        )
        .with_workflow(
            "live_parent",
            r#"---
name: live_parent
model: scripted
steps:
  - id: orchestrate
    type: llm
    tools: ["docs.read"]
    workflows: ["allowed_child"]
    max_tool_steps: 4
    terminal: true
---
## orchestrate
Read parent.txt then call allowed_child.
"#,
        )
        .with_scripted_llm(vec![
            // Part 1b (LLM Step -> restricted_child under TestSandbox with allow_real_llm)
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_rest_1".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "wf.restricted_child".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
            ScriptedTurn::Text("denied_by_actor_policy".to_string()),
            // Part 2 (Live LLM Step -> docs.read [S1] -> wf.allowed_child -> docs.read [S2] -> child citation [S2])
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_p_doc".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "docs.read".to_string(),
                    arguments: r#"{"path":"parent.txt"}"#.to_string(),
                },
            }]),
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_p_child".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "wf.allowed_child".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
            ScriptedTurn::ToolCalls(vec![ToolCallRequest {
                id: "call_c_doc".to_string(),
                call_type: "function".to_string(),
                function: FunctionCallSpec {
                    name: "docs.read".to_string(),
                    arguments: r#"{"path":"child.txt"}"#.to_string(),
                },
            }]),
            ScriptedTurn::Text(r#"{"summary":"Child cited [S2]"}"#.to_string()),
            ScriptedTurn::Text("Parent finished with child.".to_string()),
        ])
        .build()
        .await
        .unwrap();

    let unauthorized_bob = Actor {
        kind: ActorKind::User,
        id: "bob".to_string(),
        display_name: None,
        groups: Vec::new(),
    };
    let authorized_alice = Actor {
        kind: ActorKind::User,
        id: "alice".to_string(),
        display_name: None,
        groups: Vec::new(),
    };

    let sb_case: WorkflowTestCase = serde_yaml::from_str(
        r#"
name: actor_before_mock_case
allow_real_llm: true
mocks:
  workflows:
    restricted_child:
      output:
        ok: true
"#,
    )
    .unwrap();

    // 1a. Workflow Step enforces allowed_actors BEFORE consuming restricted_child mock.
    let sb_wf = Arc::new(TestSandbox::new(&sb_case, tw.store.clone()));
    let wf_denied = tw
        .supervisor
        .run(&tw.workspace.id, "wf_step_caller")
        .actor(unauthorized_bob.clone())
        .source("test")
        .in_test_sandbox(sb_wf.clone())
        .await
        .unwrap();
    assert_eq!(wf_denied.status, RunStatus::Failed);
    assert!(
        wf_denied
            .error
            .as_deref()
            .unwrap_or("")
            .contains("actor_not_allowed:"),
        "{:?}",
        wf_denied.error
    );
    assert!(
        sb_wf.next_workflow_mock("restricted_child").is_some(),
        "Workflow Step must not consume workflow mock when actor_not_allowed triggers"
    );

    // 1b. LLM Step enforces allowed_actors BEFORE consuming restricted_child mock.
    let sb_llm = Arc::new(TestSandbox::new(&sb_case, tw.store.clone()));
    let llm_denied = tw
        .supervisor
        .run(&tw.workspace.id, "llm_step_caller")
        .actor(unauthorized_bob)
        .source("test")
        .in_test_sandbox(sb_llm.clone())
        .await
        .unwrap();
    assert_eq!(llm_denied.status, RunStatus::Completed, "{:?}", llm_denied.error);
    assert_eq!(
        llm_denied.final_output.as_deref(),
        Some("denied_by_actor_policy")
    );
    assert!(
        sb_llm.next_workflow_mock("restricted_child").is_some(),
        "LLM Step must not consume workflow mock when actor_not_allowed triggers"
    );

    // 2. Live Sub-workflow Call from LLM Step explicitly inherits supervisor's llm_factory
    // and ParentRunInheritance source numbering (S1 in parent -> S2 in child).
    let live_parent = tw
        .supervisor
        .run(&tw.workspace.id, "live_parent")
        .trace_id("trc_live_parent_inherit")
        .actor(authorized_alice)
        .source("manual")
        .await
        .unwrap();
    assert_eq!(live_parent.status, RunStatus::Completed, "{:?}", live_parent.error);
    assert_eq!(
        live_parent.final_output.as_deref(),
        Some("Parent finished with child.")
    );
    let parent_detail = tw
        .store
        .get_run_detail(&live_parent.trace_id)
        .await
        .unwrap()
        .unwrap();
    let child_trace_id = parent_detail.steps[0]
        .tool_calls
        .iter()
        .find(|tc| tc.tool_name == "wf.allowed_child")
        .and_then(|tc| tc.child_trace_id.as_deref())
        .expect("expected child_trace_id for wf.allowed_child");
    assert_eq!(
        parent_detail.steps[0].tool_calls[0].sources[0].id,
        "S1"
    );
    let child_detail = tw.store.get_run_detail(child_trace_id).await.unwrap().unwrap();
    assert_eq!(child_detail.run.status, RunStatus::Completed);
    assert_eq!(
        child_detail.steps[0].tool_calls[0].sources[0].id,
        "S2",
        "child Sub-workflow Call must continue ParentRunInheritance source numbering"
    );
    assert_eq!(child_detail.steps[0].citations.len(), 1);
    assert!(child_detail.steps[0].citations[0].valid);
}

#[tokio::test]
async fn tool_step_ts_abort_grace_honors_step_timeout_and_skips_bogus_journal_completion() {
    use marklet_core::store::turso::tool_kv::KvScope;
    use marklet_core::supervisor::TestWorkspaceBuilder;

    let tw = TestWorkspaceBuilder::new()
        .with_lease_policy(LeasePolicy::Recoverable {
            executor_id: "exec-ts-tool".to_string(),
            lease_ttl_ms: 5_000,
        })
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: graceful_ts
    type: ts
    description: TypeScript tool performing async cleanup on abort
    timeout_ms: 5000
    code: |
      export default async function (_input, ctx) {
        return await new Promise((resolve) => {
          ctx.signal.addEventListener("abort", async () => {
            await ctx.kv.set("tool_step_grace", { aborted: true, runId: ctx.run.runId }, { ttl: "10m", scope: "workspace" });
            resolve({ graceful: true });
          });
        });
      }
"#,
        )
        .with_workflow(
            "ts_tool_step_timeout",
            r#"---
name: ts_tool_step_timeout
steps:
  - id: run_ts
    type: tool
    tool: graceful_ts
    timeout: 120ms
    max_attempts: 1
    on_error: pause_check
  - id: pause_check
    type: tool
    tool: gated_echo
    terminal: true
---
"#,
        )
        .build()
        .await
        .unwrap();

    // Also add gated_echo so step 2 pauses before deleting run_journal, letting us inspect run_journal.
    std::fs::write(
        tw.ws_dir.join("config/tools.yaml"),
        r#"tools:
  - name: graceful_ts
    type: ts
    description: TypeScript tool performing async cleanup on abort
    timeout_ms: 5000
    code: |
      export default async function (_input, ctx) {
        return await new Promise((resolve) => {
          ctx.signal.addEventListener("abort", async () => {
            await ctx.kv.set("tool_step_grace", { aborted: true, runId: ctx.run.runId }, { ttl: "10m", scope: "workspace" });
            resolve({ graceful: true });
          });
        });
      }
  - name: gated_echo
    type: bash
    require_approval: true
    description: Approval gated echo
    command: "/bin/sh"
    args: ["-c", "printf '%s' 'ok'"]
"#,
    )
    .unwrap();
    let tools_file = load_tools_file(&tw.ws_dir).unwrap();
    tw.registry
        .reload(&tw.ws_dir, &tools_file, &tw.resolver, &tw.redactor)
        .await;

    let mut rx = tw.supervisor.subscribe_events();
    let trace_id = "trc_ts_tool_step_timeout".to_string();
    let handle = tw
        .supervisor
        .run(&tw.workspace.id, "ts_tool_step_timeout")
        .trace_id(&trace_id)
        .session_id("sess_ts_tool_step_timeout")
        .input(json!({}))
        .source("test")
        .spawn()
        .await
        .unwrap();

    let mut apr_id = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
            && approval.trace_id == trace_id
        {
            apr_id = Some(approval.approval_id);
            break;
        }
    }
    let apr_id = apr_id.expect("on_error pause_check should reach WaitingApproval after step_timeout");

    // Journal must NOT contain a bogus `completed` entry for the timed-out TS tool call.
    let entries = tw.store.list_journal_entries(&trace_id).await.unwrap();
    let ts_entry = entries
        .iter()
        .find(|e| e.position_key == "s:run_ts#v1/a:1/tool")
        .expect("started journal entry exists");
    assert_ne!(
        ts_entry.status, "completed",
        "timed-out TS tool must not journal completion: {ts_entry:?}"
    );

    tw.supervisor
        .approval_broker()
        .decide(
            &apr_id,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();
    let run = handle.wait().await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
    let detail = tw.store.get_run_detail(&trace_id).await.unwrap().unwrap();
    let first_step = detail.steps.iter().find(|s| s.step_id == "run_ts").unwrap();
    assert_eq!(first_step.status, RunStatus::Failed);
    assert!(
        first_step.error.as_deref().unwrap_or("").contains("step_timeout:"),
        "Tool Step must honor step_timeout instead of bypassing via grace completion: {:?}",
        first_step.error
    );
    let marker = tw
        .store
        .kv_get_scoped(
            &tw.workspace.id,
            "graceful_ts",
            KvScope::Workspace,
            "tool_step_grace",
        )
        .await
        .unwrap();
    assert_eq!(
        marker,
        Some(json!({ "aborted": true, "runId": trace_id }))
    );
}

#[tokio::test]
async fn bash_and_ts_host_grandchild_pipe_drain_does_not_hang_and_cancel_differs_from_timeout() {
    use marklet_core::config::tools::{ToolConfig, ToolType, TsRuntime};
    use marklet_core::registry::bash::ToolExecOutcome;
    use marklet_core::registry::ports::ToolCallContext;
    use marklet_core::registry::ts::detect_ts_host_runtime;
    use tokio_util::sync::CancellationToken;

    let dir = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let resolver = SecretResolver::new(home.path().to_path_buf(), Some(dir.path()));
    let redactor = SecretRedactor::new();

    // 1. Bash tool spawning background grandchild inheriting stdout/stderr pipe FDs completes promptly.
    let bash_cfg = ToolConfig {
        name: "grandchild_bash".to_string(),
        display_name: None,
        tool_type: ToolType::Bash,
        description: "bash with grandchild".to_string(),
        command: Some("/bin/sh".to_string()),
        args: vec![
            "-c".to_string(),
            "sleep 5 & printf '%s' 'bash_ok'".to_string(),
        ],
        timeout_ms: 4_000,
        max_output_chars: 4096,
        ..Default::default()
    };
    let t0 = std::time::Instant::now();
    let bash_out = execute_bash_tool(&bash_cfg, &json!({}), dir.path(), &resolver, &redactor).await;
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(2),
        "bash grandchild pipe drain hung: {:?}",
        t0.elapsed()
    );
    assert_eq!(bash_out, ToolExecOutcome::Success("bash_ok".to_string()));

    // 2. Host TypeScript tool (when node/bun available): grandchild pipe drain + Cancelled vs TimedOut.
    if detect_ts_host_runtime().is_ok() {
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        std::fs::write(
            dir.path().join("config/tools.yaml"),
            r#"tools:
  - name: host_grandchild
    type: ts
    runtime: host
    description: Host TS spawning grandchild pipe holder
    timeout_ms: 4000
    code: |
      import { spawn } from "node:child_process";
      export default async function () {
        const child = spawn("sleep", ["5"], { stdio: "inherit", detached: true });
        child.unref();
        return { ok: true };
      }
  - name: host_stubborn_cancel
    type: ts
    runtime: host
    description: Host TS ignoring SIGTERM until SIGKILL
    timeout_ms: 5000
    code: |
      export default async function () {
        process.on("SIGTERM", () => {});
        await new Promise((r) => setTimeout(r, 10000));
        return { ok: true };
      }
"#,
        )
        .unwrap();
        let registry = ToolRegistry::builder(dir.path().to_path_buf())
            .marklet_home(home.path().to_path_buf())
            .build();
        let tf = load_tools_file(dir.path()).unwrap();
        registry.reload(dir.path(), &tf, &resolver, &redactor).await;

        let t_gc = std::time::Instant::now();
        let res_gc = registry
            .call("host_grandchild", &json!({}), &resolver, &redactor)
            .detailed()
            .await;
        assert!(
            t_gc.elapsed() < std::time::Duration::from_secs(2),
            "ts_host grandchild pipe drain hung: {:?}",
            t_gc.elapsed()
        );
        assert!(
            matches!(res_gc.outcome, ToolExecOutcome::Success(ref s) if s.contains("\"ok\":true")),
            "expected success from host_grandchild, got {:?}",
            res_gc.outcome
        );

        let cancel_tok = CancellationToken::new();
        let tok_c = cancel_tok.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            tok_c.cancel();
        });
        let res_cancel = registry
            .call("host_stubborn_cancel", &json!({}), &resolver, &redactor)
            .with_context(ToolCallContext {
                cancel_token: Some(cancel_tok),
                ..ToolCallContext::standalone()
            })
            .detailed()
            .await;
        match &res_cancel.outcome {
            ToolExecOutcome::Error(msg) => {
                assert!(
                    msg.contains("cancelled") && !msg.contains("timed out"),
                    "expected cancellation error distinct from timeout, got: {msg}"
                );
            }
            other => panic!("expected Error for cancelled ts_host, got {other:?}"),
        }
        let _ = TsRuntime::Host;
    }
}

#[tokio::test]
async fn parallel_group_step_timeout_cancels_only_own_approval_gate_and_preserves_sibling() {
    use marklet_core::llm::{FunctionCallSpec, ScriptedTurn, ToolCallRequest};
    use marklet_core::supervisor::TestWorkspaceBuilder;

    // 1. Direct per-gate cancellation on ApprovalBroker isolates sibling approvals on the same trace.
    let store_direct = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let (tx_direct, _) = broadcast::channel(32);
    let broker_direct = Arc::new(ApprovalBroker::new(tx_direct, store_direct.clone()));
    let b1 = broker_direct.clone();
    let f1 = tokio::spawn(async move {
        b1.request_approval_with_position(
            "trc_per_gate",
            "sess_pg",
            "ws_pg",
            "wf_pg",
            "step_a",
            "tool_a",
            json!({}),
            None,
            Some("pg:g/s:step_a#v1/a:1/approval"),
            10_000,
        )
        .await
    });
    let b2 = broker_direct.clone();
    let f2 = tokio::spawn(async move {
        b2.request_approval_with_position(
            "trc_per_gate",
            "sess_pg",
            "ws_pg",
            "wf_pg",
            "step_b",
            "tool_b",
            json!({}),
            None,
            Some("pg:g/s:step_b#v1/a:1/approval"),
            10_000,
        )
        .await
    });
    let mut pending_rows = Vec::new();
    for _ in 0..50 {
        pending_rows = store_direct
            .list_pending_approvals_with_position_for_trace("trc_per_gate")
            .await
            .unwrap();
        if pending_rows.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(pending_rows.len(), 2);
    let id_b = pending_rows
        .iter()
        .find(|(_, p)| p.as_deref() == Some("pg:g/s:step_b#v1/a:1/approval"))
        .unwrap()
        .0
        .approval_id
        .clone();

    broker_direct
        .cancel_for_trace_position("trc_per_gate", "pg:g/s:step_a#v1/a:1/approval")
        .await;
    let (_, dec_a) = f1.await.unwrap();
    assert_eq!(dec_a.decided_by, "system:cancelled");

    let row_b = store_direct.get_approval(&id_b).await.unwrap().unwrap();
    assert_eq!(row_b.status, ApprovalStatus::Pending);
    broker_direct
        .decide(
            &id_b,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();
    let (_, dec_b) = f2.await.unwrap();
    assert!(dec_b.approved);

    // 2. Live Parallel Group: fast_llm hits attempt_cancel step_timeout while sibling wait_b is in WaitingApproval.
    // llm_exec must NOT call cancel_for_trace(&run.trace_id) for attempt_cancel when run-wide cancel_token is uncancelled.
    let mut scripted_cfg = builtin_mock_model();
    scripted_cfg.name = "scripted".to_string();
    let tw = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg)
        .with_default_model("scripted")
        .with_approval_timeout_ms(10_000)
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: slow_bash
    type: bash
    description: Slow bash tool
    timeout_ms: 5000
    command: "/bin/sh"
    args: ["-c", "sleep 2; printf '%s' 'slow_done'"]
  - name: gated_b
    type: bash
    require_approval: true
    description: Gated B
    command: "/bin/sh"
    args: ["-c", "printf '%s' 'b'"]
"#,
        )
        .with_workflow(
            "pg_per_gate_cancel",
            r#"---
name: pg_per_gate_cancel
model: scripted
steps:
  - id: fast_llm
    type: llm
    tools: ["slow_bash"]
    parallel: pg
    timeout: 150ms
    max_attempts: 1
    on_error: done
  - id: wait_b
    type: tool
    tool: gated_b
    parallel: pg
  - id: done
    type: end
---
## fast_llm
Call slow_bash.
## done
done_ok
"#,
        )
        .with_scripted_llm(vec![ScriptedTurn::ToolCalls(vec![ToolCallRequest {
            id: "call_pg_a".to_string(),
            call_type: "function".to_string(),
            function: FunctionCallSpec {
                name: "slow_bash".to_string(),
                arguments: "{}".to_string(),
            },
        }])])
        .build()
        .await
        .unwrap();

    let mut rx = tw.supervisor.subscribe_events();
    let trace_id = "trc_pg_per_gate_cancel".to_string();
    let handle = tw
        .supervisor
        .run(&tw.workspace.id, "pg_per_gate_cancel")
        .trace_id(&trace_id)
        .session_id("sess_pg_per_gate_cancel")
        .input(json!({}))
        .source("test")
        .spawn()
        .await
        .unwrap();

    let mut apr_b: Option<String> = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
            && approval.trace_id == trace_id
            && approval.tool_name == "gated_b"
        {
            apr_b = Some(approval.approval_id);
            break;
        }
    }
    let apr_b = apr_b.expect("gated_b approval should be created");

    // Wait long enough for fast_llm's 150ms step_timeout to fire and finish its retry loop.
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;

    // Sibling approval apr_b MUST still be Pending and approvable!
    let b_row = tw.store.get_approval(&apr_b).await.unwrap().unwrap();
    assert_eq!(
        b_row.status,
        ApprovalStatus::Pending,
        "sibling approval must NOT be cancelled by fast_llm attempt timeout: {b_row:?}"
    );

    tw.supervisor
        .approval_broker()
        .decide(
            &apr_b,
            ApprovalDecision {
                approved: true,
                reason: None,
                decided_by: "tester".to_string(),
                edited_args: None,
            },
        )
        .await
        .unwrap();

    let run = handle.wait().await.unwrap();
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
}

#[tokio::test]
async fn registry_honors_workspace_allowed_hosts_override_and_preflight_at_controls_started_at_and_mid_run_budget() {
    use chrono::TimeZone;
    use marklet_core::registry::bash::ToolExecOutcome;
    use marklet_core::registry::ports::ToolCallContext;
    use marklet_core::supervisor::TestWorkspaceBuilder;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"ok":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let tw = TestWorkspaceBuilder::new()
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: fetch_check
    type: ts
    runtime: sandbox
    description: Fetch check
    code: |
      export default async function (input) {
        const res = await fetch(input.url);
        return { status: res.status };
      }
"#,
        )
        .build()
        .await
        .unwrap();

    let target_url = format!("http://{addr}/ping");
    let blocked = tw
        .registry
        .call("fetch_check", &json!({ "url": target_url }), &tw.resolver, &tw.redactor)
        .detailed()
        .await;
    assert!(
        matches!(blocked.outcome, ToolExecOutcome::Error(_)),
        "expected sandbox fetch without allowed_hosts to fail, got {:?}",
        blocked.outcome
    );

    let allowed = tw
        .registry
        .call("fetch_check", &json!({ "url": target_url }), &tw.resolver, &tw.redactor)
        .with_context(ToolCallContext {
            workspace_allowed_hosts_override: Some(HashSet::from([addr.to_string()])),
            ..ToolCallContext::standalone()
        })
        .detailed()
        .await;
    assert!(
        matches!(allowed.outcome, ToolExecOutcome::Success(ref s) if s.contains("200")),
        "expected workspace_allowed_hosts_override to permit fetch, got {:?}",
        allowed.outcome
    );

    // Verify preflight_at sets persisted started_at and evaluates mid-run token budgets deterministically.
    let mut scripted_cfg = builtin_mock_model();
    scripted_cfg.name = "scripted".to_string();
    let fixed_now = chrono::Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    let tw_budget = TestWorkspaceBuilder::new()
        .with_model("scripted", scripted_cfg)
        .with_default_model("scripted")
        .with_file(
            "config/tools.yaml",
            r#"tools:
  - name: ping_tool
    type: bash
    description: ping
    command: "/bin/sh"
    args: ["-c", "printf '%s' 'pong'"]
"#,
        )
        .with_workflow(
            "manual_clock_budget",
            r#"---
name: manual_clock_budget
model: scripted
token_budget:
  window: 1h
  max_tokens: 100
steps:
  - id: step1
    type: llm
    tools: ["ping_tool"]
    terminal: true
---
## step1
Call ping_tool then answer.
"#,
        )
        .with_scripted_llm(vec![
            marklet_core::llm::ScriptedTurn::ToolCalls(vec![marklet_core::llm::ToolCallRequest {
                id: "c1".to_string(),
                call_type: "function".to_string(),
                function: marklet_core::llm::FunctionCallSpec {
                    name: "ping_tool".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
            marklet_core::llm::ScriptedTurn::Text("should not reach".to_string()),
        ])
        .build()
        .await
        .unwrap();

    // Seed a prior run 30m before `fixed_now` with 150 tokens? No: 150 >= 100 would fail preflight!
    // Seed 90 tokens at `fixed_now - 30m`, and let turn 0 use >10 tokens (ScriptedLlmAdapter uses 15 tokens per turn),
    // so turn 0 passes preflight (90 < 100) and turn 1 mid-run budget fails (90 + 15 = 105 >= 100) against `fixed_now`!
    let prior_ts = (fixed_now - chrono::Duration::minutes(30)).to_rfc3339();
    tw_budget
        .store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: "trc_prior_clock_budget".to_string(),
            session_id: "sess_prior".to_string(),
            workspace_id: tw_budget.workspace.id.clone(),
            workspace_name: tw_budget.workspace.name.clone(),
            workflow_name: "manual_clock_budget".to_string(),
            source: "manual".to_string(),
            origin: marklet_core::engine::events::RunOrigin::new("manual", None),
            actor: marklet_core::config::actors::Actor::default_for_origin("manual", None),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: 50,
                completion_tokens: 40,
                total_tokens: 90,
                ..Default::default()
            },
            latency_ms: 10,
            started_at: prior_ts,
            finished_at: Some(fixed_now.to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let budget_run = tw_budget
        .supervisor
        .run(&tw_budget.workspace.id, "manual_clock_budget")
        .trace_id("trc_clock_budget_midrun")
        .session_id("sess_clock_budget")
        .input(json!({}))
        .source("manual")
        .preflight_at(fixed_now)
        .await
        .unwrap();
    assert_eq!(budget_run.started_at, fixed_now.to_rfc3339());
    assert_eq!(budget_run.status, RunStatus::Failed);
    assert!(
        budget_run
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Token budget exceeded"),
        "expected mid-run token budget exceeded using preflight_at reference clock, got: {:?}",
        budget_run.error
    );
}
