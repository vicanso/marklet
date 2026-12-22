use super::parser::parse_workflow_markdown;
use super::types::ParsedWorkflow;

/// Name of the engine-embedded Built-in Workflow for ADR-0021 workflow evolution.
pub const BUILTIN_EVOLVE_WORKFLOW_NAME: &str = "builtin.evolve_workflow";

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
    append_context: true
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
          enum: ["apply", "clarify"]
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
      default: apply_changes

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

Workspace context, existing files, and any prior verification diagnostics:
{{context}}

Instructions:
1. Only edit or create mutable workspace paths (`workflows/*.md`, `workflows/*.test.yaml`, `workflows/*.eval.yaml`, `prompts/*.md`, `scripts/*`, `config/tools.yaml`, `config/tools/*.yaml`).
2. Never attempt to modify read-only files (`config/connections*.yaml`, `config/actors.yaml`, `config/models.yaml`, `config/workspace.yaml`, `panels/**`) or alter `published` / `allowed_actors` on workflows.
3. When `target_workflow` is a composed router workflow that delegates to sub-workflows, inspect `callee_workflows` (all transitively called `workflows/*.md`), their `referenced_tools`, `referenced_scripts`, `prompt_files`, `test_and_eval_files`, and `seed_run.child_runs` in the context above; edit the relevant `callee_workflows` and their `referenced_scripts` / `config/tools*.yaml` / tests directly when the requirement targets downstream behavior of a router workflow.
4. Provide complete file contents for every entry in `files_to_write`.
5. If the requirement is genuinely ambiguous and cannot be safely resolved from workspace context and no clarification has been given yet, set `action` to `"clarify"` and ask a concise `clarification_question` with empty `files_to_write` and `files_to_delete`.
6. Otherwise set `action` to `"apply"`, supply a clear `summary`, populate `files_to_write` and `files_to_delete`, and optionally provide a JSON object string in `trial_input_json` for L3 trial verification (or `""` if existing run inputs or schema defaults suffice).
7. If prior verification reported L1, L2, or L3 failures in the context above, fix every reported error in your next proposal.

## ask_clarification
{{steps.propose_changes.output.clarification_question}}

## ask_sample_input
L3 trial verification needs sample input values for `{{input.target_workflow}}`.
Missing required fields: {{steps.verify_changes.output.missing_trial_input_fields?}}
Please enter a JSON object matching the workflow input schema.

## budget_exhausted
Evolution stopped after reaching the repair budget without passing L1/L2/L3 verification for `{{input.target_workflow}}` (candidate `{{input.candidate_id}}`). Live workspace files were not modified.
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
        _ => None,
    }
}

/// Lists all engine-embedded Built-in Workflows.
pub fn list_builtin_workflows() -> Vec<ParsedWorkflow> {
    resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME)
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::workflow::{validate_workflow_with_options, DiagnosticSeverity, WorkflowValidationOptions};

    #[test]
    fn builtin_evolve_workflow_parses_and_passes_structural_validation() {
        let wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME)
            .expect("builtin.evolve_workflow must resolve");
        assert!(wf.is_builtin);
        assert_eq!(wf.name, BUILTIN_EVOLVE_WORKFLOW_NAME);

        let diags = validate_workflow_with_options(
            &wf,
            &WorkflowValidationOptions {
                default_model: Some("mock-smart"),
                ..Default::default()
            },
        );
        let errs_or_warns: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d.severity, DiagnosticSeverity::Error | DiagnosticSeverity::Warning))
            .collect();
        assert!(
            errs_or_warns.is_empty(),
            "builtin.evolve_workflow should have zero errors/warnings, got: {errs_or_warns:?}"
        );

        let normal = parse_workflow_markdown("---\nname: normal\nsteps:\n  - id: a\n    type: end\n---\n")
            .expect("parse normal");
        assert!(!normal.is_builtin);
    }
}
