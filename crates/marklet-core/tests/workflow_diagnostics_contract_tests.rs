use std::collections::HashSet;

use marklet_core::config::snapshot::WorkspaceSnapshot;
use marklet_core::config::workflow::{
    parse_workflow_markdown, DiagnosticQuickFix, DiagnosticSeverity, DiagnosticTarget,
    WorkflowDiagnostic,
};

fn assert_diag<'a>(
    diags: &'a [WorkflowDiagnostic],
    code: &str,
) -> &'a WorkflowDiagnostic {
    diags
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| {
            panic!(
                "expected diagnostic `{code}`, got: {:#?}",
                diags.iter().map(|d| (&d.code, &d.target, &d.field)).collect::<Vec<_>>()
            )
        })
}

#[test]
fn structured_diagnostics_emit_source_targets_and_legacy_serde_defaults() {
    let broken_yaml = "---\nname: broken\nsteps:\n  - id: [unclosed\n---\n";
    let err_diags = parse_workflow_markdown(broken_yaml).expect_err("broken YAML must fail");
    let yaml_err = assert_diag(&err_diags, "INVALID_YAML_FRONTMATTER");
    assert_eq!(yaml_err.target, DiagnosticTarget::Source);
    assert_eq!(yaml_err.field, None);
    assert_eq!(yaml_err.fix, None);

    let orphan_md = r#"---
name: orphan_prompt_wf
model: mock-smart
steps:
  - id: answer
    type: llm
    terminal: true
---

## answer
Reply clearly.

## unused_section
Orphaned prompt body.
"#;
    let wf = parse_workflow_markdown(orphan_md).expect("valid YAML should parse");
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .check_workflow(&wf);
    let unused = assert_diag(&diags, "UNUSED_PROMPT_SECTION");
    assert_eq!(unused.target, DiagnosticTarget::Source);
    assert_eq!(unused.field, None);
    assert_eq!(unused.severity, DiagnosticSeverity::Warning);

    // Backward-compatible deserialization of legacy 7-field JSON payloads without target/field/fix
    let legacy_json = r#"{
        "line": 3,
        "column": 2,
        "end_line": 3,
        "end_column": 14,
        "severity": "warning",
        "code": "LEGACY_DIAG",
        "message": "Legacy message"
    }"#;
    let parsed_legacy: WorkflowDiagnostic =
        serde_json::from_str(legacy_json).expect("legacy 7-field JSON should deserialize");
    assert_eq!(parsed_legacy.target, DiagnosticTarget::Source);
    assert_eq!(parsed_legacy.field, None);
    assert_eq!(parsed_legacy.fix, None);
    assert_eq!(parsed_legacy.code, "LEGACY_DIAG");
}

#[test]
fn structured_diagnostics_cover_workflow_start_and_output_targets() {
    let md = r#"---
name: wf_start_output_targets
model: missing-model
published: true
token_budget:
  max_tokens: 0
conversation:
  max_turns: 0
  ttl: "0s"
schedule: "not a valid cron"
triggers:
  - id: bad_watch
    type: file_watch
    paths: ["inbox/*.md"]
    events: ["bogus_event"]
allowed_actors:
  - "user:"
input_schema:
  type: "not_a_valid_json_schema_type"
output_schema:
  type: object
  required: ["answer", "confidence"]
  properties:
    answer:
      type: string
    confidence:
      type: number
steps:
  - id: reply_partial
    type: llm
    output_schema:
      type: object
      properties:
        answer:
          type: string
    terminal: true
  - id: reply_untyped
    type: llm
    terminal: true
---

## reply_partial
Return JSON.

## reply_untyped
Plain reply.
"#;

    let wf = parse_workflow_markdown(md).expect("frontmatter parses even with domain errors");
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models.iter().cloned())
        .check_workflow(&wf);

    // Workflow target diagnostics
    let unknown_model = assert_diag(&diags, "UNKNOWN_MODEL");
    assert_eq!(unknown_model.target, DiagnosticTarget::Workflow);
    assert_eq!(unknown_model.field.as_deref(), Some("model"));
    assert_eq!(
        unknown_model.fix,
        Some(DiagnosticQuickFix::OpenModelSettings)
    );

    let bad_budget = assert_diag(&diags, "INVALID_TOKEN_BUDGET");
    assert_eq!(bad_budget.target, DiagnosticTarget::Workflow);
    assert_eq!(bad_budget.field.as_deref(), Some("token_budget"));

    let bad_conv = assert_diag(&diags, "INVALID_CONVERSATION");
    assert_eq!(bad_conv.target, DiagnosticTarget::Workflow);
    assert_eq!(bad_conv.field.as_deref(), Some("conversation"));

    let pub_contract = assert_diag(&diags, "PUBLISHED_WORKFLOW_MISSING_CONTRACT");
    assert_eq!(pub_contract.target, DiagnosticTarget::Workflow);
    assert_eq!(pub_contract.field.as_deref(), Some("published"));

    // Start target diagnostics
    let bad_input = assert_diag(&diags, "INVALID_INPUT_SCHEMA");
    assert_eq!(bad_input.target, DiagnosticTarget::Start);
    assert_eq!(bad_input.field.as_deref(), Some("input_schema"));

    let bad_sched = assert_diag(&diags, "INVALID_SCHEDULE");
    assert_eq!(bad_sched.target, DiagnosticTarget::Start);
    assert_eq!(bad_sched.field.as_deref(), Some("schedule"));

    let bad_trig = assert_diag(&diags, "INVALID_TRIGGER");
    assert_eq!(bad_trig.target, DiagnosticTarget::Start);
    assert_eq!(bad_trig.field.as_deref(), Some("triggers"));

    let bad_actors = assert_diag(&diags, "INVALID_ALLOWED_ACTORS");
    assert_eq!(bad_actors.target, DiagnosticTarget::Start);
    assert_eq!(bad_actors.field.as_deref(), Some("allowed_actors"));

    // Output target diagnostics
    let missing_req = assert_diag(&diags, "OUTPUT_SCHEMA_MISSING_REQUIRED");
    assert_eq!(missing_req.target, DiagnosticTarget::Output);
    assert_eq!(missing_req.field.as_deref(), Some("output_schema"));

    let unverified = assert_diag(&diags, "OUTPUT_SCHEMA_UNVERIFIED");
    assert_eq!(unverified.target, DiagnosticTarget::Output);
    assert_eq!(unverified.field.as_deref(), Some("output_schema"));

    // Published missing actors case too
    let pub_no_actors_md = r#"---
name: pub_no_actors
model: mock-smart
published: true
steps:
  - id: s1
    type: llm
    terminal: true
---

## s1
Hi
"#;
    let wf2 = parse_workflow_markdown(pub_no_actors_md).unwrap();
    let d2 = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .check_workflow(&wf2);
    let missing_actors = assert_diag(&d2, "PUBLISHED_WORKFLOW_MISSING_ACTORS");
    assert_eq!(missing_actors.target, DiagnosticTarget::Workflow);
    assert_eq!(missing_actors.field.as_deref(), Some("published"));
}

#[test]
fn structured_diagnostics_emit_step_targets_quick_fixes_and_accurate_lines() {
    let md = r#"---
name: step_contract_wf
model: mock-smart
steps:
  - id: route
    type: branch
    on: "{{input.flag}}"
    retry: 2
    cases:
      yes: branch_a
      default: branch_b
  - id: branch_a
    type: tool
    tool: crm.list_tickets
  - id: branch_b
    type: llm
    terminal: true
---

## branch_b
Check {{context.ghost_step}} before replying.
"#;

    let lines: Vec<&str> = md.lines().collect();
    let expected_branch_a_line = lines
        .iter()
        .position(|l| l.contains("- id: branch_a"))
        .expect("branch_a line") as u32;
    let expected_prompt_line = lines
        .iter()
        .position(|l| l.trim() == "## branch_b")
        .expect("## branch_b line") as u32;

    let wf = parse_workflow_markdown(md).expect("valid workflow syntax");
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());
    let reg_tools = HashSet::<String>::new();
    let mut mcp_servers = HashSet::new();
    mcp_servers.insert("crm".to_string());

    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .with_tools(reg_tools)
        .with_mcp_servers(mcp_servers)
        .check_workflow(&wf);

    let disallowed = assert_diag(&diags, "STEP_FIELD_NOT_ALLOWED");
    assert_eq!(
        disallowed.target,
        DiagnosticTarget::Step {
            step_id: "route".to_string()
        }
    );
    assert_eq!(disallowed.field.as_deref(), Some("disallowed_fields"));
    assert_eq!(
        disallowed.fix,
        Some(DiagnosticQuickFix::RemoveDisallowedFields {
            step_id: Some("route".to_string())
        })
    );

    let fallthrough = assert_diag(&diags, "BRANCH_FALLTHROUGH_RISK");
    assert_eq!(
        fallthrough.target,
        DiagnosticTarget::Step {
            step_id: "branch_a".to_string()
        }
    );
    assert_eq!(fallthrough.field.as_deref(), Some("next"));
    assert_eq!(
        fallthrough.fix,
        Some(DiagnosticQuickFix::SetTerminal {
            step_id: "branch_a".to_string()
        })
    );
    assert_eq!(fallthrough.line, expected_branch_a_line);

    let mcp = assert_diag(&diags, "MCP_SERVER_UNAVAILABLE");
    assert_eq!(
        mcp.target,
        DiagnosticTarget::Step {
            step_id: "branch_a".to_string()
        }
    );
    assert_eq!(mcp.field.as_deref(), Some("tool"));
    assert_eq!(
        mcp.fix,
        Some(DiagnosticQuickFix::ReconnectMcp {
            server_name: "crm".to_string()
        })
    );

    let bad_ctx = assert_diag(&diags, "UNKNOWN_CONTEXT_STEP");
    assert_eq!(
        bad_ctx.target,
        DiagnosticTarget::Step {
            step_id: "branch_b".to_string()
        }
    );
    assert_eq!(bad_ctx.field.as_deref(), Some("prompt"));
    assert_eq!(bad_ctx.line, expected_prompt_line);
}

#[test]
fn parallel_branch_fallthrough_omits_invalid_set_terminal_quick_fix() {
    let md = r#"---
name: parallel_branch_fallthrough
model: mock-smart
steps:
  - id: route
    type: branch
    on: "{{input.flag}}"
    cases:
      yes: par_a
      default: fallback
  - id: par_a
    type: llm
    parallel: grp
  - id: par_b
    type: llm
    parallel: grp
  - id: fallback
    type: end
---

## par_a
A

## par_b
B

## fallback
Done
"#;
    let wf = parse_workflow_markdown(md).expect("valid workflow syntax");
    let mut reg_models = HashSet::new();
    reg_models.insert("mock-smart".to_string());
    let diags = WorkspaceSnapshot::in_memory()
        .with_models(reg_models)
        .check_workflow(&wf);

    let fallthrough = assert_diag(&diags, "BRANCH_FALLTHROUGH_RISK");
    assert_eq!(
        fallthrough.target,
        DiagnosticTarget::Step {
            step_id: "par_b".to_string()
        }
    );
    assert_eq!(
        fallthrough.fix, None,
        "parallel group member must not suggest SetTerminal quick fix"
    );
}
