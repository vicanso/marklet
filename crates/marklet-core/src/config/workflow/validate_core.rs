use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::config::template::has_partial_syntax;

use super::types::{
    compile_trigger_glob, DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic,
    BRANCH_EMPTY_CASE, BRANCH_NON_EMPTY_CASE,
};
use super::validate_graph::validate_workflow_graph;
use super::validate_steps::validate_steps_matrix_and_targets;

#[derive(Default)]
pub struct WorkflowValidationOptions<'a> {
    pub registered_tools: Option<&'a HashSet<String>>,
    pub approval_gated_tools: Option<&'a HashSet<String>>,
    pub registered_models: Option<&'a HashSet<String>>,
    pub default_model: Option<&'a str>,
    pub available_workflows: Option<&'a HashSet<String>>,
    pub configured_mcp_servers: Option<&'a HashSet<String>>,
    pub workflow_contracts: Option<&'a HashMap<String, ParsedWorkflow>>,
    pub tool_output_schemas: Option<&'a HashMap<String, Value>>,
    pub workspace_dir: Option<&'a Path>,
}

pub(super) fn diag(
    line: u32,
    severity: DiagnosticSeverity,
    code: &str,
    message: impl Into<String>,
) -> WorkflowDiagnostic {
    WorkflowDiagnostic {
        line,
        column: 0,
        end_line: line,
        end_column: 80,
        severity,
        code: code.to_string(),
        message: message.into(),
    }
}

pub(super) fn is_offline_configured_mcp_server(
    server_prefix: &str,
    registered_tools: &HashSet<String>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> bool {
    let Some(servers) = configured_mcp_servers else {
        return false;
    };
    if !servers.contains(server_prefix) {
        return false;
    }
    let dotted = format!("{server_prefix}.");
    !registered_tools.iter().any(|reg| reg.starts_with(&dotted))
}

pub(super) fn mcp_unavailable_diag(
    line: u32,
    step_id: &str,
    server_prefix: &str,
    tool_ref: &str,
) -> WorkflowDiagnostic {
    diag(
        line,
        DiagnosticSeverity::Warning,
        "MCP_SERVER_UNAVAILABLE",
        format!(
            "Step `{step_id}` references MCP server `{server_prefix}` (`{tool_ref}`), which currently has no loaded tools (check MCP server status or reconnect)"
        ),
    )
}

/// Shared Case Map matcher (`branch`, `workflow`, `tool`) preserving `__empty__` / `__non_empty__` / `default` priority.
pub fn resolve_case_map<'a>(
    cases: &'a BTreeMap<String, String>,
    raw_val: &str,
) -> Option<(String, &'a String)> {
    let trimmed = raw_val.trim();
    if let Some(target) = cases.get(trimmed) {
        return Some((trimmed.to_string(), target));
    }
    if trimmed.is_empty() {
        if let Some(target) = cases.get(BRANCH_EMPTY_CASE) {
            return Some((BRANCH_EMPTY_CASE.to_string(), target));
        }
        if let Some(target) = cases.get("default") {
            return Some(("default".to_string(), target));
        }
        return None;
    }
    if let Some(target) = cases.get(BRANCH_NON_EMPTY_CASE) {
        return Some((BRANCH_NON_EMPTY_CASE.to_string(), target));
    }
    if let Some(target) = cases.get("default") {
        return Some(("default".to_string(), target));
    }
    None
}

pub fn validate_workflow(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_workflows(wf, registered_tools, registered_models, None)
}

pub fn validate_workflow_with_workflows(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_context(
        wf,
        registered_tools,
        registered_models,
        available_workflows,
        None,
    )
}

pub fn validate_workflow_with_context(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_options(
        wf,
        &WorkflowValidationOptions {
            registered_tools,
            approval_gated_tools: None,
            registered_models,
            default_model: None,
            available_workflows,
            configured_mcp_servers,
            workflow_contracts: None,
            tool_output_schemas: None,
            workspace_dir: None,
        },
    )
}

pub fn validate_workflow_with_options(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
) -> Vec<WorkflowDiagnostic> {
    let default_model = opts.default_model.map(str::trim).filter(|s| !s.is_empty());
    let wf_model = wf.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut diags = Vec::new();

    if wf.name.trim().is_empty() {
        diags.push(diag(
            1,
            DiagnosticSeverity::Error,
            "EMPTY_NAME",
            "Workflow `name` cannot be empty",
        ));
    }

    if wf.max_depth == 0 {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_MAX_DEPTH",
            "Workflow `max_depth` must be at least 1",
        ));
    }

    if let Some(err) = &wf.timeout_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_TIMEOUT",
            format!("Invalid workflow `timeout`: {err}"),
        ));
    }

    if let Some(err) = &wf.schedule_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_SCHEDULE",
            format!("Invalid workflow `schedule`: {err}"),
        ));
    }

    if let Some(err) = &wf.token_budget_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_TOKEN_BUDGET",
            format!("Invalid workflow `token_budget`: {err}"),
        ));
    }

    if let (Some(dm), Some(models)) = (default_model, opts.registered_models) {
        if !models.contains(dm) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_DEFAULT_MODEL",
                format!("Workspace default model `{dm}` is not registered in models.yaml"),
            ));
        }
    }

    if let (Some(wm), Some(models)) = (wf_model, opts.registered_models) {
        if !models.contains(wm) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_MODEL",
                format!("Default model `{wm}` is not registered in models.yaml"),
            ));
        }
    }

    if let Some(schema) = &wf.input_schema {
        if let Err(err) = jsonschema::validator_for(schema) {
            diags.push(diag(
                3,
                DiagnosticSeverity::Error,
                "INVALID_INPUT_SCHEMA",
                format!("Invalid workflow `input_schema`: {err}"),
            ));
        }
    }

    let mut wf_output_schema_valid = false;
    if let Some(schema) = &wf.output_schema {
        match jsonschema::validator_for(schema) {
            Ok(_) => wf_output_schema_valid = true,
            Err(err) => {
                diags.push(diag(
                    3,
                    DiagnosticSeverity::Error,
                    "INVALID_OUTPUT_SCHEMA",
                    format!("Invalid workflow `output_schema`: {err}"),
                ));
            }
        }
    }

    validate_triggers(wf, &mut diags);

    if wf.steps.is_empty() {
        diags.push(diag(
            wf.frontmatter_end_line.saturating_sub(1),
            DiagnosticSeverity::Error,
            "EMPTY_STEPS",
            "Workflow must declare at least one step in `steps`",
        ));
        return diags;
    }

    let (step_index, branch_targets) =
        validate_steps_matrix_and_targets(wf, opts, wf_model, default_model, &mut diags);

    validate_workflow_graph(
        wf,
        opts,
        wf_output_schema_valid,
        &step_index,
        &branch_targets,
        &mut diags,
    );

    diags
}

fn validate_triggers(wf: &ParsedWorkflow, diags: &mut Vec<WorkflowDiagnostic>) {
    if wf.triggers.is_empty() {
        return;
    }
    let mut seen_trigger_ids: HashSet<String> = HashSet::new();
    for trig in &wf.triggers {
        let tid = trig.effective_id().to_string();
        if !seen_trigger_ids.insert(tid.clone()) {
            diags.push(diag(
                3,
                DiagnosticSeverity::Error,
                "DUPLICATE_TRIGGER_ID",
                format!("Duplicate trigger id `{tid}`"),
            ));
        }
        for v in trig.input.values() {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            if has_partial_syntax(&s) {
                diags.push(diag(
                    3,
                    DiagnosticSeverity::Error,
                    "PARTIAL_NOT_ALLOWED_HERE",
                    "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                ));
            }
        }
        match trig.trigger_type.trim() {
            "webhook" => {
                if trig
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(|s| s.is_empty())
                {
                    diags.push(diag(
                        3,
                        DiagnosticSeverity::Error,
                        "MISSING_WEBHOOK_SECRET",
                        format!("Webhook trigger `{tid}` must specify a `secret`"),
                    ));
                }
            }
            "file_watch" => {
                for ev in &trig.events {
                    let norm = ev.trim().to_ascii_lowercase();
                    if !matches!(norm.as_str(), "create" | "modify" | "delete") {
                        diags.push(diag(
                            3,
                            DiagnosticSeverity::Error,
                            "INVALID_TRIGGER",
                            format!(
                                "Trigger `{tid}` is invalid: unsupported event `{ev}` (expected create, modify, delete)"
                            ),
                        ));
                    }
                }
                if let Err(reason) = trig.debounce_ms() {
                    diags.push(diag(
                        3,
                        DiagnosticSeverity::Error,
                        "INVALID_TRIGGER",
                        format!("Trigger `{tid}` is invalid: {reason}"),
                    ));
                }
                if trig.paths.is_empty() {
                    diags.push(diag(
                        3,
                        DiagnosticSeverity::Error,
                        "INVALID_TRIGGER_GLOB",
                        format!(
                            "File watch trigger `{tid}` has invalid path glob ``: paths cannot be empty"
                        ),
                    ));
                } else {
                    for raw_glob in &trig.paths {
                        if let Err(err) = compile_trigger_glob(raw_glob) {
                            diags.push(diag(
                                3,
                                DiagnosticSeverity::Error,
                                "INVALID_TRIGGER_GLOB",
                                format!(
                                    "File watch trigger `{tid}` has invalid path glob `{raw_glob}`: {err}"
                                ),
                            ));
                        }
                    }
                }
            }
            other => {
                diags.push(diag(
                    3,
                    DiagnosticSeverity::Error,
                    "INVALID_TRIGGER",
                    format!("Trigger `{tid}` is invalid: unknown trigger type `{other}`"),
                ));
            }
        }
    }
}
