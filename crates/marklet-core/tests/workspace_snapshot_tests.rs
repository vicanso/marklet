use std::collections::HashSet;
use std::sync::Arc;

use marklet_core::config::snapshot::{
    CheckScope, CheckedWorkflowEntry, DynamicToolMeta, DynamicToolOverlay, WorkflowDirCache,
    WorkspaceSnapshot,
};
use marklet_core::config::workflow::{parse_workflow_markdown, DiagnosticSeverity};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn full_and_candidate_scopes_share_ts_sandbox_and_host_static_rules() {
    let dir = tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("scripts")).unwrap();

    // Valid entry script importing a broken transitive helper + a disallowed import tool + missing host script
    std::fs::write(
        ws.join("scripts/entry.ts"),
        "import { badHelper } from './helper.ts';\nexport default async function() { return badHelper(); }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("scripts/helper.ts"),
        "export function badHelper() { return ((( ; }\n",
    )
    .unwrap();

    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: broken_submod_tool
    type: ts
    runtime: sandbox
    description: Uses broken imported helper
    script: scripts/entry.ts
  - name: disallowed_import_tool
    type: ts
    runtime: sandbox
    description: Uses node:fs in sandbox
    code: |
      import fs from "node:fs";
      export default async function() { return fs.existsSync("."); }
  - name: missing_host_tool
    type: ts
    runtime: host
    description: Missing host script
    script: scripts/missing_host.ts
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("workflows/ping.md"),
        r#"---
name: ping
model: mock-smart
steps:
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();

    let snap = WorkspaceSnapshot::from_disk(ws, None);

    // 1. CheckScope::Full catches transitive sandbox syntax, disallowed import, and missing host script synchronously
    let full_report = snap.check(CheckScope::Full {
        probe_host_runtime: false,
    });
    let full_codes: HashSet<&str> = full_report
        .diagnostics
        .iter()
        .map(|d| d.diagnostic.code.as_str())
        .collect();
    assert!(
        full_codes.contains("TS_SANDBOX_SYNTAX"),
        "Full should catch transitive helper syntax error: {full_codes:?}"
    );
    assert!(
        full_codes.contains("SANDBOX_IMPORT_NOT_ALLOWED"),
        "Full should catch disallowed import: {full_codes:?}"
    );
    assert!(
        full_codes.contains("TS_SCRIPT_MISSING"),
        "Full should catch missing host script: {full_codes:?}"
    );

    // 2. CheckScope::Candidate emits the exact same TS rules on the candidate workspace
    let cand_report = snap.check(CheckScope::Candidate {
        target_workflow: None,
        modified_paths: &[],
        full_revert: true,
    });
    let cand_codes: HashSet<&str> = cand_report
        .diagnostics
        .iter()
        .map(|d| d.diagnostic.code.as_str())
        .collect();
    assert!(
        cand_codes.contains("TS_SANDBOX_SYNTAX"),
        "Candidate should catch transitive helper syntax error: {cand_codes:?}"
    );
    assert!(
        cand_codes.contains("SANDBOX_IMPORT_NOT_ALLOWED"),
        "Candidate should catch disallowed import: {cand_codes:?}"
    );
    assert!(
        cand_codes.contains("TS_SCRIPT_MISSING"),
        "Candidate should catch missing host script: {cand_codes:?}"
    );

    // 3. Broken models.yaml emits INVALID_MODELS_CONFIG in Full check
    std::fs::write(ws.join("config/models.yaml"), "models:\n  broken: [unclosed\n").unwrap();
    let bad_models_snap = WorkspaceSnapshot::from_disk(ws, None);
    let models_report = bad_models_snap.check(CheckScope::Full {
        probe_host_runtime: false,
    });
    assert!(
        models_report
            .diagnostics
            .iter()
            .any(|d| d.diagnostic.code == "INVALID_MODELS_CONFIG"),
        "{:?}",
        models_report.diagnostics
    );

    // 4. Broken config/tools.yaml emits a single (non-duplicated) RAW_CONFIG_ERROR in Candidate check
    std::fs::write(ws.join("config/tools.yaml"), "tools:\n  - name: [unclosed\n").unwrap();
    let bad_tools_snap = WorkspaceSnapshot::from_disk(ws, None);
    let (_, cand_errs, _) = bad_tools_snap
        .check(CheckScope::Candidate {
            target_workflow: None,
            modified_paths: &[],
            full_revert: true,
        })
        .into_l1_messages();
    let raw_tool_err_count = cand_errs
        .iter()
        .filter(|msg| msg.contains("Invalid candidate tools config"))
        .count();
    let dup_global_err_count = cand_errs
        .iter()
        .filter(|msg| msg.contains("Failed to load workspace tools"))
        .count();
    assert_eq!(raw_tool_err_count, 1, "{cand_errs:?}");
    assert_eq!(dup_global_err_count, 0, "{cand_errs:?}");
}

#[test]
fn closed_world_from_disk_vs_open_world_in_memory() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    std::fs::create_dir_all(dir.path().join("workflows")).unwrap();

    let wf = parse_workflow_markdown(
        r#"---
name: sample
model: custom-unregistered-model
steps:
  - id: run
    type: tool
    tool: unregistered_tool
    terminal: true
---
"#,
    )
    .unwrap();

    // Closed-world disk snapshot rejects unregistered model & unregistered tool
    let disk_snap = WorkspaceSnapshot::from_disk(dir.path(), None);
    let disk_checked = disk_snap.check_workflow(&wf);
    let disk_codes: HashSet<&str> = disk_checked.iter().map(|d| d.code.as_str()).collect();
    assert!(disk_codes.contains("UNKNOWN_MODEL"), "{disk_codes:?}");
    assert!(disk_codes.contains("UNKNOWN_TOOL"), "{disk_codes:?}");
    assert!(disk_checked.has_errors());

    // Open-world in-memory snapshot allows unconfigured dimensions
    let open_checked = WorkspaceSnapshot::in_memory().check_workflow(&wf);
    assert!(open_checked.is_empty(), "{:?}", open_checked.diagnostics);

    // Sealing only models catches UNKNOWN_MODEL while keeping tools open
    let model_sealed = WorkspaceSnapshot::in_memory()
        .with_models(["mock-smart"])
        .check_workflow(&wf);
    let model_codes: HashSet<&str> = model_sealed.iter().map(|d| d.code.as_str()).collect();
    assert!(model_codes.contains("UNKNOWN_MODEL"), "{model_codes:?}");
    assert!(!model_codes.contains("UNKNOWN_TOOL"), "{model_codes:?}");
}

#[test]
fn draft_override_evicts_renamed_ghost_validates_tests_and_preserves_cache() {
    let dir = tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::write(ws.join("config/tools.yaml"), "tools: []\n").unwrap();

    std::fs::write(
        ws.join("workflows/custom_triage.md"),
        r#"---
name: legacy_triage
model: mock-smart
steps:
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();

    // Matching test file targeting `triage_v2` referencing a non-existent tool
    std::fs::write(
        ws.join("workflows/custom_triage.test.yaml"),
        r#"workflow: triage_v2
cases:
  - name: checks_draft
    input:
      ticket_id: "T-1"
    mocks:
      tools:
        ghost_tool:
          output: {}
"#,
    )
    .unwrap();

    let cache = WorkflowDirCache::new();
    let snap = WorkspaceSnapshot::from_disk_cached(ws, None, &cache);

    // 1. Draft renames `legacy_triage` -> `triage_v2` and tries to call `legacy_triage`.
    // Stale `legacy_triage` contract must be evicted so `UNKNOWN_WORKFLOW` is emitted,
    // and `custom_triage.test.yaml` should produce `TEST_UNKNOWN_TOOL`.
    let draft_calling_old_name = r#"---
name: triage_v2
description: Updated triage workflow
model: mock-smart
published: true
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    ticket_id: { type: string }
  required: ["ticket_id"]
output_schema:
  type: object
  properties:
    status: { type: string }
steps:
  - id: call_old
    type: workflow
    workflow: legacy_triage
    terminal: true
---
"#;
    let draft_bad = snap.check_workflow_draft("custom_triage.md", draft_calling_old_name);
    let bad_codes: HashSet<&str> = draft_bad
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert!(
        bad_codes.contains("UNKNOWN_WORKFLOW"),
        "expected evicted old workflow name to emit UNKNOWN_WORKFLOW, got: {bad_codes:?}"
    );
    assert!(
        bad_codes.contains("TEST_UNKNOWN_TOOL"),
        "expected matching .test.yaml diagnostic TEST_UNKNOWN_TOOL, got: {bad_codes:?}"
    );
    assert!(draft_bad.callable_as_tool);
    assert!(!draft_bad.published_mcp_eligible);

    // 2. Clean published non-pausing draft has `published_mcp_eligible == true`
    let clean_published_draft = r#"---
name: clean_pub
description: Clean published workflow
model: mock-smart
published: true
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    q: { type: string }
output_schema:
  type: object
  properties:
    a: { type: string }
steps:
  - id: answer
    type: llm
    output_schema:
      type: object
      properties:
        a: { type: string }
    terminal: true
---
## answer
ok
"#;
    let draft_ok = snap.check_workflow_draft("clean_pub.md", clean_published_draft);
    assert!(
        !draft_ok
            .diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error),
        "{:?}",
        draft_ok.diagnostics
    );
    assert!(draft_ok.callable_as_tool);
    assert!(draft_ok.published_mcp_eligible);

    // 3. Published draft with `type: input` pauses for operator -> `published_mcp_eligible == false`
    let pausing_published_draft = r#"---
name: pausing_pub
description: Pausing published workflow
model: mock-smart
published: true
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    q: { type: string }
output_schema:
  type: object
  properties:
    a: { type: string }
steps:
  - id: ask
    type: input
    form_schema:
      type: object
      properties:
        confirm: { type: boolean }
  - id: done
    type: end
---
## ask
Confirm?
## done
ok
"#;
    let draft_pausing = snap.check_workflow_draft("pausing_pub.md", pausing_published_draft);
    assert!(draft_pausing.callable_as_tool);
    assert!(!draft_pausing.published_mcp_eligible);

    // 4. Draft check must not mutate WorkflowDirCache
    let after_cache = cache.load(&ws.join("workflows"));
    assert!(
        after_cache
            .available_workflows
            .contains("legacy_triage"),
        "on-disk cache must still retain `legacy_triage`"
    );
    assert!(!after_cache.available_workflows.contains("triage_v2"));
}

#[test]
fn workflow_dir_cache_reuses_untouched_sibling_arcs_and_retains_parse_errors() {
    let dir = tempdir().unwrap();
    let wf_dir = dir.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();

    std::fs::write(
        wf_dir.join("a.md"),
        "---\nname: a\nmodel: mock-smart\nsteps:\n  - id: s\n    type: end\n---\n",
    )
    .unwrap();
    std::fs::write(
        wf_dir.join("b.md"),
        "---\nname: b\nmodel: mock-smart\nsteps:\n  - id: s\n    type: end\n---\n",
    )
    .unwrap();
    std::fs::write(wf_dir.join("c.md"), "---\nname: [unclosed\n---\n").unwrap();

    let cache = WorkflowDirCache::new();
    let snap1 = WorkspaceSnapshot::from_disk_cached(dir.path(), None, &cache);
    let entries1 = snap1.check_workflows();
    assert_eq!(entries1.len(), 3);

    let a_arc1 = match &entries1[0] {
        CheckedWorkflowEntry::Parsed {
            file_name,
            workflow,
            ..
        } => {
            assert_eq!(file_name, "a.md");
            Arc::clone(workflow)
        }
        other => panic!("expected Parsed a.md, got: {other:?}"),
    };
    assert!(
        matches!(&entries1[2], CheckedWorkflowEntry::ParseError { file_name, .. } if file_name == "c.md"),
        "broken c.md must be retained as ParseError"
    );

    // Edit only `b.md` (changing byte length)
    std::fs::write(
        wf_dir.join("b.md"),
        "---\nname: b\ndescription: Updated description with different byte len\nmodel: mock-smart\nsteps:\n  - id: s\n    type: end\n---\n",
    )
    .unwrap();

    let snap2 = WorkspaceSnapshot::from_disk_cached(dir.path(), None, &cache);
    let entries2 = snap2.check_workflows();
    let a_arc2 = match &entries2[0] {
        CheckedWorkflowEntry::Parsed { workflow, .. } => Arc::clone(workflow),
        other => panic!("expected Parsed a.md, got: {other:?}"),
    };
    let b_desc2 = match &entries2[1] {
        CheckedWorkflowEntry::Parsed { workflow, .. } => workflow.description.clone(),
        other => panic!("expected Parsed b.md, got: {other:?}"),
    };

    assert!(
        Arc::ptr_eq(&a_arc1, &a_arc2),
        "untouched sibling a.md Arc must be reused incrementally"
    );
    assert_eq!(
        b_desc2.as_deref(),
        Some("Updated description with different byte len")
    );
}

#[test]
fn dynamic_tool_overlay_resolves_offline_mcp_and_propagates_schemas_and_approvals() {
    let dir = tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();

    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools: []
mcp_servers:
  - name: crm
    transport: stdio
    command: echo
"#,
    )
    .unwrap();

    let wf = parse_workflow_markdown(
        r#"---
name: create_crm_ticket
description: Creates a ticket in CRM
model: mock-smart
published: true
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    subject: { type: string }
output_schema:
  type: object
  properties:
    ticket: { type: string }
steps:
  - id: call_crm
    type: tool
    tool: crm.create_ticket
    args: {}
  - id: done
    type: end
---
## done
Ticket={{steps.call_crm.output.bad_field}}
"#,
    )
    .unwrap();

    // 1. Offline base snapshot emits MCP_SERVER_UNAVAILABLE
    let base_snap = WorkspaceSnapshot::from_disk(ws, None);
    let before = base_snap.check_workflow(&wf);
    assert!(
        before
            .iter()
            .any(|d| d.code == "MCP_SERVER_UNAVAILABLE" && d.severity == DiagnosticSeverity::Warning),
        "{:?}",
        before.diagnostics
    );

    // 2. Apply DynamicToolOverlay for `crm.create_ticket`
    let overlaid_snap = base_snap.with_dynamic_tools(DynamicToolOverlay {
        tools: vec![DynamicToolMeta {
            name: "crm.create_ticket".to_string(),
            output_schema: Some(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" }
                }
            })),
            require_approval: true,
            side_effect: true,
        }],
    });

    let after = overlaid_snap.check_workflow(&wf);
    assert!(
        !after.iter().any(|d| d.code == "MCP_SERVER_UNAVAILABLE"),
        "overlay should resolve offline MCP server warning: {:?}",
        after.diagnostics
    );
    assert!(
        after
            .iter()
            .any(|d| d.code == "UNKNOWN_TOOL_OUTPUT_FIELD" && d.severity == DiagnosticSeverity::Warning),
        "overlay output_schema should trigger UNKNOWN_TOOL_OUTPUT_FIELD: {:?}",
        after.diagnostics
    );
    assert!(after.published_ready, "{:?}", after.diagnostics);
    assert!(after.can_pause_for_operator);
    assert!(!after.published_mcp_eligible);
}

#[test]
fn static_external_configs_seed_a2a_mcp_catalog_and_test_mocks() {
    use marklet_core::config::tools::{
        A2aPeerConfig, McpServerConfig, McpTransport, ToolsYamlFile,
    };

    let dir = tempdir().unwrap();
    let home = dir.path().join("home");
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("scripts")).unwrap();

    // Global marklet_home sandbox_network.allowed_hosts must merge into Candidate check
    std::fs::write(
        home.join("config/tools.yaml"),
        r#"sandbox_network:
  allowed_hosts:
    - "api.global.example"
tools: []
"#,
    )
    .unwrap();

    std::fs::write(
        ws.join("scripts/fetch_global.ts"),
        "export default async function() { return { ok: true }; }\n",
    )
    .unwrap();

    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: fetch_global
    type: ts
    runtime: sandbox
    description: Uses globally allowed host
    script: scripts/fetch_global.ts
    allowed_hosts:
      - "api.global.example"
mcp_servers:
  - name: crm
    transport: stdio
    command: echo
    require_approval_tools:
      - create_ticket
    tool_output_schemas:
      create_ticket:
        type: object
        properties:
          id: { type: string }
a2a_peers:
  - name: billing
    url: "https://billing.example/a2a"
    require_approval_skills:
      - refund
    side_effect_skills:
      - charge
"#,
    )
    .unwrap();

    // Published workflow using crm.create_ticket (offline MCP) + billing.send_task (built-in A2A)
    std::fs::write(
        ws.join("workflows/order_flow.md"),
        r#"---
name: order_flow
description: Processes order via offline MCP and A2A peer
model: mock-smart
published: true
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    order_id: { type: string }
output_schema:
  type: object
  properties:
    status: { type: string }
steps:
  - id: send_bill
    type: tool
    tool: billing.send_task
    args:
      message: "{{input.order_id}}"
  - id: open_ticket
    type: tool
    tool: crm.create_ticket
    args: {}
  - id: done
    type: end
---
## done
Ticket={{steps.open_ticket.output.nonexistent_field}}
"#,
    )
    .unwrap();

    // .test.yaml mocking A2A peer skills and trying allow_real on billing.send_task / billing.refund / billing.charge / crm.create_ticket / billing.get_task
    std::fs::write(
        ws.join("workflows/order_flow.test.yaml"),
        r#"workflow: order_flow
cases:
  - name: mocks_a2a_peer_and_checks_allow_real
    input:
      order_id: "ord-1"
    allow_real:
      - billing.get_task
      - billing.send_task
      - billing.charge
      - billing.refund
      - crm.create_ticket
    mocks:
      tools:
        billing.refund:
          output: { ok: true }
        "*":
          output: { ok: true }
"#,
    )
    .unwrap();

    let snap = WorkspaceSnapshot::from_disk(&ws, Some(&home));

    // 1. Offline workflow check:
    // - `billing.send_task` must NOT emit UNKNOWN_A2A_PEER_TOOL or UNKNOWN_TOOL
    // - `crm.create_ticket` still warns MCP_SERVER_UNAVAILABLE (not in registered_tools)
    // - `crm.create_ticket` static tool_output_schemas triggers UNKNOWN_TOOL_OUTPUT_FIELD
    let order_wf = snap
        .workflows()
        .workflow_contracts
        .get("order_flow")
        .unwrap()
        .clone();
    let checked = snap.check_workflow(&order_wf);
    let wf_codes: HashSet<&str> = checked.iter().map(|d| d.code.as_str()).collect();
    assert!(!wf_codes.contains("UNKNOWN_A2A_PEER_TOOL"), "{wf_codes:?}");
    assert!(!wf_codes.contains("UNKNOWN_TOOL"), "{wf_codes:?}");
    assert!(wf_codes.contains("MCP_SERVER_UNAVAILABLE"), "{wf_codes:?}");
    assert!(wf_codes.contains("UNKNOWN_TOOL_OUTPUT_FIELD"), "{wf_codes:?}");
    assert!(checked.can_pause_for_operator);
    assert!(!checked.published_mcp_eligible);

    // 2. Test validation recognizes `<peer>.<skill>` and `*` for configured A2A peers,
    //    allows `billing.get_task` in `allow_real`, and rejects side-effect/approval-gated tools
    let test_diags = snap.validate_test_files();
    assert!(
        !test_diags.iter().any(|d| d.code == "TEST_UNKNOWN_TOOL"),
        "A2A peer mocks & wildcard must be recognized: {test_diags:?}"
    );
    let allow_real_msgs: Vec<&str> = test_diags
        .iter()
        .filter(|d| d.code == "ALLOW_REAL_SIDE_EFFECT")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(allow_real_msgs.len(), 4, "{allow_real_msgs:?}");
    assert!(allow_real_msgs.iter().any(|m| m.contains("billing.send_task")));
    assert!(allow_real_msgs.iter().any(|m| m.contains("billing.charge")));
    assert!(allow_real_msgs.iter().any(|m| m.contains("billing.refund")));
    assert!(allow_real_msgs.iter().any(|m| m.contains("crm.create_ticket")));
    assert!(!allow_real_msgs.iter().any(|m| m.contains("billing.get_task")));

    // 3. Candidate L1 check merges global `marklet_home` sandbox_network.allowed_hosts
    //    AND recognizes A2A peer mocks in `.test.yaml`
    let cand_report = snap.check(CheckScope::Candidate {
        target_workflow: Some("order_flow"),
        modified_paths: &["workflows/order_flow.md".to_string()],
        full_revert: false,
    });
    assert!(
        !cand_report
            .diagnostics
            .iter()
            .any(|d| d.diagnostic.code == "SANDBOX_HOST_NOT_IN_WORKSPACE_ALLOWLIST"),
        "global allowed_hosts must merge into Candidate check: {:?}",
        cand_report.diagnostics
    );
    assert!(
        !cand_report
            .diagnostics
            .iter()
            .any(|d| d.diagnostic.code == "TEST_UNKNOWN_TOOL"),
        "Candidate check must recognize A2A peer mocks: {:?}",
        cand_report.diagnostics
    );

    // 4. InMemoryWorkspace::with_tools_file also invokes apply_static_external_configs
    let in_mem_checked = WorkspaceSnapshot::in_memory()
        .with_models(["mock-smart"])
        .with_tools_file(ToolsYamlFile {
            tools: Vec::new(),
            mcp_servers: vec![McpServerConfig {
                name: "crm".to_string(),
                transport: McpTransport::Stdio,
                command: Some("echo".to_string()),
                args: Vec::new(),
                cwd: None,
                env: Default::default(),
                url: None,
                headers: Default::default(),
                require_approval_tools: vec!["create_ticket".to_string()],
                tool_output_schemas: [(
                    "create_ticket".to_string(),
                    json!({ "type": "object", "properties": { "id": { "type": "string" } } }),
                )]
                .into_iter()
                .collect(),
                timeout_ms: 5_000,
                max_output_chars: 8_000,
                refresh_interval_secs: 300,
                source_file: None,
            }],
            a2a_peers: vec![A2aPeerConfig {
                name: "billing".to_string(),
                agent_id: None,
                hub_url: None,
                url: Some("https://billing.example/a2a".to_string()),
                auth_token: None,
                require_approval_skills: vec!["refund".to_string()],
                side_effect_skills: vec!["charge".to_string()],
                timeout_ms: 5_000,
                max_output_chars: 8_000,
                refresh_interval_secs: 300,
                source_file: None,
            }],
            sandbox_network: Default::default(),
        })
        .check_workflow(&order_wf);
    assert!(in_mem_checked.can_pause_for_operator);
    assert!(in_mem_checked
        .iter()
        .any(|d| d.code == "UNKNOWN_TOOL_OUTPUT_FIELD"));
}

#[tokio::test]
async fn candidate_restricts_nested_workflows_and_cleans_stale_mirrored_readonly_files() {
    use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
    use marklet_core::evolution::{
        candidate_dir_path, is_mutable_rel_path, stage_candidate, verify_candidate,
        VerifyCandidateOptions,
    };
    use marklet_core::store::turso::{TursoStore, WorkspaceRecord};

    // 1. Nested paths under `workflows/` must not be mutable
    assert!(is_mutable_rel_path("workflows/main.md"));
    assert!(is_mutable_rel_path("workflows/main.test.yaml"));
    assert!(is_mutable_rel_path("workflows/main.eval.yaml"));
    assert!(!is_mutable_rel_path("workflows/sub/nested.md"));
    assert!(!is_mutable_rel_path("workflows/sub/nested.test.yaml"));

    // 2. Stale mirrored read-only config files removed from ws_dir are cleaned on verify_candidate
    let dir = tempdir().unwrap();
    let home = dir.path().join("home");
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(ws.join("config/connections")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("panels")).unwrap();

    std::fs::write(ws.join("config/actors.yaml"), "groups:\n  eng: [alice]\n").unwrap();
    std::fs::write(ws.join("config/connections.yaml"), "connections: []\n").unwrap();
    std::fs::write(ws.join("config/connections/extra.yaml"), "connections: []\n").unwrap();
    std::fs::write(ws.join("panels/status.tsx"), "export default () => null;\n").unwrap();
    std::fs::write(
        ws.join("workflows/ping.md"),
        "---\nname: ping\nmodel: mock-smart\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n",
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = WorkspaceRecord {
        id: "ws_1".to_string(),
        name: "ws_1".to_string(),
        path: ws.to_string_lossy().to_string(),
        created_at: "2026-12-29T00:00:00Z".to_string(),
    };
    let cand = stage_candidate(&store, &home, &ws_rec, "ping", "mirror check", None)
        .await
        .unwrap();
    let cand_dir = candidate_dir_path(&home, "ws_1", &cand.candidate_id).unwrap();
    assert!(cand_dir.join("config/actors.yaml").exists());
    assert!(cand_dir.join("config/connections/extra.yaml").exists());
    assert!(cand_dir.join("panels/status.tsx").exists());

    // Delete read-only files from ws_dir before re-verifying
    std::fs::remove_file(ws.join("config/actors.yaml")).unwrap();
    std::fs::remove_file(ws.join("config/connections/extra.yaml")).unwrap();
    std::fs::remove_file(ws.join("panels/status.tsx")).unwrap();

    let resolver = SecretResolver::new(home.clone(), None);
    let redactor = SecretRedactor::new();
    let _report = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &Default::default(),
        Some("mock-smart"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();

    assert!(
        !cand_dir.join("config/actors.yaml").exists(),
        "stale config/actors.yaml must be removed from candidate mirror"
    );
    assert!(
        !cand_dir.join("config/connections/extra.yaml").exists(),
        "stale config/connections/extra.yaml must be removed from candidate mirror"
    );
    assert!(
        !cand_dir.join("panels/status.tsx").exists(),
        "stale panels/status.tsx must be removed from candidate mirror"
    );
    assert!(cand_dir.join("config/connections.yaml").exists());
}
