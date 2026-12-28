use super::parser::parse_workflow_markdown;
use super::types::ParsedWorkflow;

/// Name of the engine-embedded Built-in Workflow for ADR-0021 workflow evolution.
pub const BUILTIN_EVOLVE_WORKFLOW_NAME: &str = "builtin.evolve_workflow";

/// Name of the engine-embedded Built-in Workflow for read-only `/su` workspace search & Q&A.
pub const BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME: &str = "builtin.query_workspace";

/// Name of the engine-embedded tool-only Built-in Workflow for operator-gated Revision reverts.
pub const BUILTIN_REVERT_WORKFLOW_NAME: &str = "builtin.revert_workflow";

/// Returns `true` when `name` refers to any engine-embedded `Built-in Workflow`.
pub fn is_builtin_workflow_name(name: &str) -> bool {
    name.trim().starts_with("builtin.")
}

/// Embedded Markdown definition for `builtin.evolve_workflow`.
pub const BUILTIN_EVOLVE_WORKFLOW_MD: &str = r#"---
name: builtin.evolve_workflow
title: Evolve Workflow
description: Built-in system workflow for proposing, verifying (L1/L2/L3), and operator-gated promotion of isolated workflow candidates.
max_tool_steps: 6
max_workflow_steps: 50
max_context_chars: 120000
input_schema:
  type: object
  required:
    - candidate_id
    - target_workflow
    - requirement
  properties:
    candidate_id:
      type: string
    target_workflow:
      type: string
    requirement:
      type: string
    seed_run_id:
      type: string
      default: ""
    feedback_id:
      type: string
      default: ""
    gap_query:
      type: string
      default: ""
    sample_input_json:
      type: string
      default: ""
steps:
  - id: inspect_workspace
    type: tool
    tool: candidate.inspect
    args:
      candidate_id: "{{input.candidate_id}}"
      target_workflow: "{{input.target_workflow}}"
      requirement: "{{input.requirement}}"
      seed_run_id: "{{input.seed_run_id?}}"
      feedback_id: "{{input.feedback_id?}}"
      gap_query: "{{input.gap_query?}}"
    set_state:
      sample_input_json: "{{input.sample_input_json?}}"
      clarification_answer: ""
      trial_input_json: ""

  - id: propose_changes
    type: llm
    max_visits: 4
    on_limit: budget_exhausted
    output_schema:
      type: object
      additionalProperties: false
      required:
        - action
        - clarification_question
        - summary
        - files_to_write
        - files_to_delete
        - trial_input_json
      properties:
        action:
          type: string
          enum: ["apply", "clarify", "cancel"]
        clarification_question:
          type: string
        summary:
          type: string
        files_to_write:
          type: array
          items:
            type: object
            additionalProperties: false
            required:
              - path
              - content
            properties:
              path:
                type: string
              content:
                type: string
        files_to_delete:
          type: array
          items:
            type: string
        trial_input_json:
          type: string

  - id: route_proposal
    type: branch
    on: "{{steps.propose_changes.output.action}}"
    cases:
      clarify: ask_clarification
      cancel: discard_cancelled
      default: apply_changes

  - id: discard_cancelled
    type: tool
    tool: candidate.discard
    next: cancelled_no_changes
    args:
      candidate_id: "{{input.candidate_id}}"
      reason: "{{steps.propose_changes.output.summary}}"

  - id: cancelled_no_changes
    type: end

  - id: ask_clarification
    type: input
    next: propose_changes
    append_context: true
    form_schema:
      type: object
      required:
        - answer
      properties:
        answer:
          type: string
          title: Clarification
          description: Provide additional clarification to guide workflow changes
    set_state:
      clarification_answer: "{{steps.ask_clarification.output.answer}}"

  - id: apply_changes
    type: tool
    tool: candidate.apply_changes
    append_context: true
    on_error: propose_changes
    args:
      candidate_id: "{{input.candidate_id}}"
      summary: "{{steps.propose_changes.output.summary}}"
      files_to_write: "{{steps.propose_changes.output.files_to_write}}"
      files_to_delete: "{{steps.propose_changes.output.files_to_delete}}"
    set_state:
      trial_input_json: "{{steps.propose_changes.output.trial_input_json?}}"

  - id: route_escalation
    type: branch
    on: "{{steps.apply_changes.output.needs_escalation_approval}}"
    cases:
      "true": approve_escalation
      default: verify_changes

  - id: approve_escalation
    type: tool
    tool: candidate.approve_escalation
    next: verify_changes
    args:
      candidate_id: "{{input.candidate_id}}"
      target_workflow: "{{input.target_workflow}}"
      fingerprint: "{{steps.apply_changes.output.escalation.fingerprint}}"
      escalations: "{{steps.apply_changes.output.escalation.items}}"

  - id: verify_changes
    type: tool
    tool: candidate.verify
    append_context: true
    args:
      candidate_id: "{{input.candidate_id}}"
      target_workflow: "{{input.target_workflow}}"
      seed_run_id: "{{input.seed_run_id?}}"
      sample_input_json: "{{state.sample_input_json?}}"
      trial_input_json: "{{state.trial_input_json?}}"

  - id: route_verify
    type: branch
    rules:
      - when: "steps.verify_changes && steps.verify_changes.output && steps.verify_changes.output.needs_sample_input === true"
        to: ask_sample_input
      - when: "steps.verify_changes && steps.verify_changes.output && steps.verify_changes.output.passed === true"
        to: promote_changes
    default: propose_changes

  - id: ask_sample_input
    type: input
    next: verify_changes
    append_context: true
    max_visits: 3
    on_limit: budget_exhausted
    form_schema:
      type: object
      required:
        - sample_input_json
      properties:
        sample_input_json:
          type: string
          title: Sample Input JSON
          description: JSON object matching the target workflow input_schema for the L3 trial run
    set_state:
      sample_input_json: "{{steps.ask_sample_input.output.sample_input_json}}"

  - id: promote_changes
    type: tool
    tool: candidate.promote
    terminal: true
    args:
      candidate_id: "{{input.candidate_id}}"
      target_workflow: "{{input.target_workflow}}"
      summary: "{{steps.apply_changes.output.summary}}"
      diffs: "{{steps.apply_changes.output.diffs}}"
      verification: "{{steps.verify_changes.output.report}}"
      unexecuted_side_effect_scripts: "{{steps.verify_changes.output.report.unexecuted_side_effect_scripts}}"

  - id: budget_exhausted
    type: end
---

## propose_changes
You are evolving a Marklet workspace workflow inside an isolated Candidate (`{{input.candidate_id}}`).

Target workflow: `{{input.target_workflow}}`
Operator requirement: {{input.requirement}}
Operator clarification (if provided): {{state.clarification_answer?}}
Sample trial input (if provided): {{state.sample_input_json?}}
Previous apply_changes error (if any): {{steps.apply_changes.error?}}

Workspace context and existing files:
{{steps.inspect_workspace.output}}

Prior clarification, apply, and verification loop history (if any):
{{context}}

Instructions:
1. Only edit or create mutable workspace paths (`workflows/*.md`, `workflows/*.test.yaml`, `workflows/*.eval.yaml`, `prompts/*.md`, `scripts/*`, `config/tools.yaml`, `config/tools/*.yaml`).
2. Never attempt to modify read-only files (`config/connections*.yaml`, `config/actors.yaml`, `config/models.yaml`, `config/workspace.yaml`, `panels/**`) or alter `published` / `allowed_actors` on workflows.
3. If `omitted_large_tools_yaml_files` lists an oversized `config/tools.yaml`, add any new tool definitions in modular `config/tools/<name>.yaml` files (or read targeted files via `candidate.read_file`) rather than overwriting `config/tools.yaml`.
4. When `target_workflow` is a composed router workflow that delegates to sub-workflows, inspect `callee_workflows` (all transitively called `workflows/*.md`), their `referenced_tools`, `referenced_scripts`, `prompt_files`, `test_and_eval_files`, and `seed_run.child_runs` in the context above; edit the relevant `callee_workflows` and their `referenced_scripts` / `config/tools*.yaml` / tests directly when the requirement targets downstream behavior of a router workflow.
5. Provide complete file contents for every entry in `files_to_write`.
6. If the requirement is genuinely ambiguous and cannot be safely resolved from workspace context and no clarification has been given yet, set `action` to `"clarify"` and ask a concise `clarification_question` with empty `files_to_write` and `files_to_delete`.
7. If the requirement or operator clarification states that this request was a test, should be ignored/cancelled, or requires no workflow modifications, set `action` to `"cancel"`, explain why in `summary`, and leave `files_to_write` and `files_to_delete` empty. Never submit empty `files_to_write` and `files_to_delete` with `action: "apply"`.
8. Otherwise set `action` to `"apply"`, supply a clear `summary`, populate `files_to_write` and `files_to_delete`, and optionally provide a JSON object string in `trial_input_json` for L3 trial verification (or `""` if existing run inputs or schema defaults suffice). If `readonly_context.default_model` is `null`, ensure any created or modified workflow or step of `type: llm` explicitly declares `model` (such as `readonly_context.optimizer_model`).
9. If prior verification reported L1, L2, or L3 failures in the context above, fix every reported error in your next proposal.

## ask_clarification
{{steps.propose_changes.output.clarification_question}}

## ask_sample_input
L3 trial verification needs sample input values for `{{input.target_workflow}}`.
Missing required fields: {{steps.verify_changes.output.missing_trial_input_fields?}}
Please enter a JSON object matching the workflow input schema.

## cancelled_no_changes
Evolution cancelled without modifying live workspace files for `{{input.target_workflow}}` (candidate `{{input.candidate_id}}`): {{steps.propose_changes.output.summary}}

## budget_exhausted
Evolution stopped after reaching the repair budget without passing L1/L2/L3 verification for `{{input.target_workflow}}` (candidate `{{input.candidate_id}}`). Live workspace files were not modified.
"#;

/// Embedded Markdown definition for `builtin.query_workspace` (read-only cross-workspace search & Q&A).
pub const BUILTIN_QUERY_WORKSPACE_WORKFLOW_MD: &str = r#"---
name: builtin.query_workspace
title: Query Workspace Workflows
description: Built-in read-only workflow for searching across workspace workflows, tools, and implementation logic.
max_tool_steps: 12
max_workflow_steps: 20
max_context_chars: 120000
input_schema:
  type: object
  required:
    - question
  properties:
    question:
      type: string
    target_workflow:
      type: string
      default: ""
    seed_run_id:
      type: string
      default: ""
steps:
  - id: catalog_workspace
    type: tool
    tool: candidate.workspace_catalog
    args:
      question: "{{input.question}}"
      target_workflow: "{{input.target_workflow?}}"
      seed_run_id: "{{input.seed_run_id?}}"

  - id: investigate_and_answer
    type: llm
    tools:
      - candidate.workspace_search
      - candidate.workspace_read
    next: answer_ready

  - id: answer_ready
    type: end
---
## investigate_and_answer
You are inspecting a Marklet workspace in strict READ-ONLY mode to answer the user's question accurately.

User question:
{{input.question}}

Optional workflow scope hint:
{{input.target_workflow?}}

Workspace catalog and run context:
{{steps.catalog_workspace.output}}

Instructions:
1. Never propose edits, diffs, or mutations—only inspect what actually exists in this workspace.
2. Remember that many Marklet tools have inline implementations embedded inside `config/tools.yaml` or `config/tools/*.yaml` (`code`, `url`, `command`, `query`, `headers`) in addition to separate scripts (`scripts/...`) and `workflows/*.md`.
3. Use `candidate.workspace_search` with concrete keywords from the user's question (alert titles, Chinese/English phrases, endpoints, tool names, cache/dedupe keys, or step names) to locate relevant workflows, inline tools, and scripts.
4. Before explaining any logic, use `candidate.workspace_read` (by `path` and optional `start_line`/`end_line`, or by `tool_name` in `config/tools*.yaml`, or by `workflow_name`) to inspect the actual definitions and trace the call chain (`workflow`, `tool`, triggers, filters, dedupe/state persistence, notification targets).
5. Output a clear, accurate, concise Markdown answer directly in Chinese (unless the user asked in English) covering:
   - Which workflow(s) handle it (`workflows/<file>.md` + canonical workflow name)
   - Trigger / schedule / upstream callers
   - Step-by-step data flow and core implementation logic (including inline `config/tools*.yaml` tools or external scripts)
   - Exact file paths and symbol/tool/step names referenced
6. If nothing in the workspace matches after searching, clearly list the searched keywords and conclude that no matching implementation was found without guessing.

## answer_ready
{{steps.investigate_and_answer.output}}
"#;

/// Embedded Markdown definition for `builtin.revert_workflow` (tool-only operator-gated revert).
pub const BUILTIN_REVERT_WORKFLOW_MD: &str = r#"---
name: builtin.revert_workflow
title: Revert Workspace Revision
description: Built-in tool-only workflow for operator-gated promotion of an isolated revert Candidate.
max_workflow_steps: 5
input_schema:
  type: object
  required:
    - candidate_id
    - target_workflow
  properties:
    candidate_id:
      type: string
    target_workflow:
      type: string
    summary:
      type: string
      default: ""
    diffs:
      type: array
      default: []
    verification:
      type: ["object", "null"]
      default: null
    unexecuted_side_effect_scripts:
      type: array
      default: []
    requirement:
      type: string
      default: ""
    revert_of_revision_id:
      type: string
      default: ""
steps:
  - id: promote_changes
    type: tool
    tool: candidate.promote
    terminal: true
    args:
      candidate_id: "{{input.candidate_id}}"
      target_workflow: "{{input.target_workflow}}"
      summary: "{{input.summary}}"
      diffs: "{{input.diffs}}"
      verification: "{{input.verification}}"
      unexecuted_side_effect_scripts: "{{input.unexecuted_side_effect_scripts}}"
---
"#;

/// Resolves an engine-embedded Built-in Workflow by name, setting `is_builtin = true`.
pub fn resolve_builtin_workflow(name: &str) -> Option<ParsedWorkflow> {
    let trimmed = name.trim();
    match trimmed {
        BUILTIN_EVOLVE_WORKFLOW_NAME => {
            let mut parsed = parse_workflow_markdown(BUILTIN_EVOLVE_WORKFLOW_MD).ok()?;
            parsed.is_builtin = true;
            Some(parsed)
        }
        BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME => {
            let mut parsed = parse_workflow_markdown(BUILTIN_QUERY_WORKSPACE_WORKFLOW_MD).ok()?;
            parsed.is_builtin = true;
            Some(parsed)
        }
        BUILTIN_REVERT_WORKFLOW_NAME => {
            let mut parsed = parse_workflow_markdown(BUILTIN_REVERT_WORKFLOW_MD).ok()?;
            parsed.is_builtin = true;
            Some(parsed)
        }
        _ => None,
    }
}

/// Lists all engine-embedded Built-in Workflows.
pub fn list_builtin_workflows() -> Vec<ParsedWorkflow> {
    [
        BUILTIN_EVOLVE_WORKFLOW_NAME,
        BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME,
        BUILTIN_REVERT_WORKFLOW_NAME,
    ]
    .into_iter()
    .filter_map(resolve_builtin_workflow)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::snapshot::WorkspaceSnapshot;
    use crate::config::workflow::DiagnosticSeverity;

    #[test]
    fn builtin_evolve_workflow_parses_and_passes_structural_validation() {
        for (expected_name, desc, default_model) in [
            (BUILTIN_EVOLVE_WORKFLOW_NAME, "builtin.evolve_workflow", Some("mock-smart")),
            (BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME, "builtin.query_workspace", Some("mock-smart")),
            (BUILTIN_REVERT_WORKFLOW_NAME, "builtin.revert_workflow", None),
        ] {
            let wf = resolve_builtin_workflow(expected_name)
                .unwrap_or_else(|| panic!("{desc} must resolve"));
            assert!(wf.is_builtin);
            assert_eq!(wf.name, expected_name);
            assert!(is_builtin_workflow_name(&wf.name));

            let snap = match default_model {
                Some(dm) => WorkspaceSnapshot::in_memory().with_default_model(dm),
                None => WorkspaceSnapshot::in_memory(),
            };
            let diags = snap.check_workflow(&wf);
            let errs_or_warns: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.severity, DiagnosticSeverity::Error | DiagnosticSeverity::Warning))
                .collect();
            assert!(
                errs_or_warns.is_empty(),
                "{desc} should have zero errors/warnings, got: {errs_or_warns:?}"
            );
        }

        assert_eq!(list_builtin_workflows().len(), 3);
        assert!(!is_builtin_workflow_name("normal"));

        let normal = parse_workflow_markdown("---\nname: normal\nsteps:\n  - id: a\n    type: end\n---\n")
            .expect("parse normal");
        assert!(!normal.is_builtin);
    }
}
