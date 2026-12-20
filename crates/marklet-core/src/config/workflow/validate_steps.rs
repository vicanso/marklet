use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::config::connections::ConnectionKind;
use crate::config::models::ModelKind;
use crate::config::template::has_partial_syntax;

use super::inference::tool_pattern_matches;
use super::js_expr::check_js_expression_syntax;
use super::types::{
    parse_input_step_timeout, parse_step_timeout, CitationMode, DiagnosticSeverity, ParsedWorkflow,
    StepDefinition, StepType, WorkflowDiagnostic, BRANCH_EMPTY_CASE, BRANCH_NON_EMPTY_CASE,
    END_TARGET_ID,
};
use super::validate_citations::step_has_available_sources;
use super::validate_core::{
    a2a_unknown_skill_diag, diag, is_offline_configured_mcp_server,
    is_unfetched_configured_a2a_peer, mcp_unavailable_diag, WorkflowValidationOptions,
};

fn adhoc_not_enabled_diag(
    line: u32,
    step_id: &str,
    tool_name: &str,
    opts: &WorkflowValidationOptions<'_>,
) -> Option<WorkflowDiagnostic> {
    let (conn_name, method) = tool_name.trim().split_once('.')?;
    if !matches!(method, "query" | "describe") {
        return None;
    }
    let conns = opts.connections?;
    let conn = conns
        .iter()
        .find(|c| c.name == conn_name && c.kind == ConnectionKind::Sql)?;
    if conn.is_adhoc_enabled() {
        return None;
    }
    Some(diag(
        line,
        DiagnosticSeverity::Error,
        "ADHOC_NOT_ENABLED",
        format!(
            "Step `{step_id}` references `{tool_name}`, but connection `{conn_name}` does not have `adhoc.enabled: true` on `access: read`"
        ),
    ))
}

fn validate_case_map_targets<'a>(
    step: &'a StepDefinition,
    line: u32,
    static_target: Option<&'a str>,
    missing_code: &str,
    ambiguous_code: &str,
    missing_msg: &str,
    ambiguous_msg: &str,
    diags: &mut Vec<WorkflowDiagnostic>,
) -> Vec<&'a str> {
    let dynamic_on = step
        .on
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_cases = !step.cases.is_empty();
    let has_legacy = step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty();

    let mut targets = Vec::new();
    if static_target.is_none() && dynamic_on.is_none() && !has_cases {
        if step.step_type != StepType::Workflow || !has_legacy {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                missing_code,
                missing_msg,
            ));
        }
    } else if static_target.is_some() && (dynamic_on.is_some() || has_cases) {
        diags.push(diag(
            line,
            DiagnosticSeverity::Error,
            ambiguous_code,
            ambiguous_msg,
        ));
    } else if let Some(target) = static_target {
        targets.push(target);
    } else {
        if dynamic_on.is_none() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "MISSING_CASE_ON",
                format!(
                    "Step `{}` must specify `on` expression alongside `cases`",
                    step.id
                ),
            ));
        }
        if !has_cases {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "EMPTY_CASES",
                format!("Step `{}` must define non-empty `cases`", step.id),
            ));
        } else {
            let has_exhaustive_empty_split = (step.cases.contains_key("")
                || step.cases.contains_key(BRANCH_EMPTY_CASE))
                && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
            if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Warning,
                    "MISSING_CASE_DEFAULT",
                    format!(
                        "Step `{}` has no `default` case; unmatched values will fail at runtime",
                        step.id
                    ),
                ));
            }
            for target_val in step.cases.values() {
                let t = target_val.trim();
                if !t.is_empty() {
                    targets.push(t);
                }
            }
        }
    }
    targets
}

pub(super) fn validate_steps_matrix_and_targets(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    wf_model: Option<&str>,
    default_model: Option<&str>,
    diags: &mut Vec<WorkflowDiagnostic>,
) -> (HashMap<String, usize>, HashSet<String>) {
    let mut step_index: HashMap<String, usize> = HashMap::new();
    for (idx, step) in wf.steps.iter().enumerate() {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        let trimmed_id = step.id.trim();
        if trimmed_id.is_empty() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "EMPTY_STEP_ID",
                "Step `id` cannot be empty",
            ));
        } else {
            if trimmed_id == "prev" || trimmed_id == END_TARGET_ID {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Warning,
                    "RESERVED_STEP_ID",
                    format!(
                        "Step id `{trimmed_id}` shadows a built-in workflow identifier"
                    ),
                ));
            }
            if step_index.insert(step.id.clone(), idx).is_some() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "DUPLICATE_STEP_ID",
                    format!("Duplicate step id `{}`", step.id),
                ));
            }
        }
    }

    let mut prompt_step_ids = HashSet::new();
    let mut branch_targets = HashSet::new();

    for step in &wf.steps {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        validate_step_field_matrix(step, line, &step_index, &mut branch_targets, wf_model, default_model, opts, diags);
        validate_step_type_specific(wf, step, line, opts, &step_index, &mut prompt_step_ids, &mut branch_targets, diags);
    }

    // Warn on orphaned ## sections or prompt sections attached to non-prompt steps
    for (section_id, section) in &wf.prompts {
        if let Some(&idx) = step_index.get(section_id) {
            if !matches!(
                wf.steps[idx].step_type,
                StepType::Llm | StepType::End | StepType::Input
            ) {
                diags.push(diag(
                    section.line,
                    DiagnosticSeverity::Error,
                    "STEP_FIELD_NOT_ALLOWED",
                    format!(
                        "Field `## {section_id}` is not allowed on `type: {}` steps",
                        wf.steps[idx].step_type.as_str()
                    ),
                ));
            }
        } else if !prompt_step_ids.contains(section_id) {
            diags.push(diag(
                section.line,
                DiagnosticSeverity::Warning,
                "UNUSED_PROMPT_SECTION",
                format!(
                    "Section `## {section_id}` does not correspond to any `type: llm`, `type: input`, or `type: end` step"
                ),
            ));
        }
    }

    (step_index, branch_targets)
}

#[allow(clippy::too_many_arguments)]
fn validate_step_field_matrix(
    step: &StepDefinition,
    line: u32,
    step_index: &HashMap<String, usize>,
    branch_targets: &mut HashSet<String>,
    wf_model: Option<&str>,
    default_model: Option<&str>,
    opts: &WorkflowValidationOptions<'_>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    let disallow_diag = |field: &str| {
        diag(
            line,
            DiagnosticSeverity::Error,
            "STEP_FIELD_NOT_ALLOWED",
            format!(
                "Field `{field}` is not allowed on `type: {}` steps",
                step.step_type.as_str()
            ),
        )
    };

    if matches!(step.step_type, StepType::Branch | StepType::End) {
        for (present, name) in [
            (step.foreach.is_some(), "foreach"),
            (step.item_var.is_some(), "item_var"),
            (step.checkpoint_key.is_some(), "checkpoint_key"),
            (step.retry.is_some(), "retry"),
            (step.timeout.is_some(), "timeout"),
            (step.on_error.is_some(), "on_error"),
            (step.append_context, "append_context"),
            (step.next.is_some(), "next"),
            (step.terminal, "terminal"),
            (step.concurrency.is_some(), "concurrency"),
            (step.transform.is_some(), "transform"),
        ] {
            if present {
                diags.push(disallow_diag(name));
            }
        }
        if let Some(grp) = step.parallel.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "PARALLEL_GROUP_CONTROL_STEP",
                format!(
                    "Control step `{}` (`type: {}`) cannot belong to parallel group `{grp}`",
                    step.id,
                    step.step_type.as_str()
                ),
            ));
        }
    } else if let Some(c) = step.concurrency {
        if step.foreach.is_none() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "CONCURRENCY_WITHOUT_FOREACH",
                format!("Step `{}` specifies `concurrency` without `foreach`", step.id),
            ));
        }
        if c == 0 || c > 16 {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "INVALID_CONCURRENCY",
                format!(
                    "Step `{}` `concurrency` must be between 1 and 16 (got {c})",
                    step.id
                ),
            ));
        }
    }

    if step.step_type == StepType::Input {
        for (present, name) in [
            (step.foreach.is_some(), "foreach"),
            (step.item_var.is_some(), "item_var"),
            (step.concurrency.is_some(), "concurrency"),
            (step.checkpoint_key.is_some(), "checkpoint_key"),
            (step.retry.is_some(), "retry"),
            (step.parallel.is_some(), "parallel"),
        ] {
            if present {
                diags.push(disallow_diag(name));
            }
        }
    }
    if step.tool.is_some() && step.step_type != StepType::Tool {
        diags.push(disallow_diag("tool"));
    }
    if step.workflow.is_some() && step.step_type != StepType::Workflow {
        diags.push(disallow_diag("workflow"));
    }
    if step.actor.is_some() && step.step_type != StepType::Workflow {
        diags.push(disallow_diag("actor"));
    }
    if step.conversation.is_some() && step.step_type != StepType::Workflow {
        diags.push(disallow_diag("conversation"));
    }
    if !step.args.is_empty() && !matches!(step.step_type, StepType::Tool | StepType::Workflow) {
        diags.push(disallow_diag("args"));
    }
    if step.on.is_some() && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input) {
        diags.push(disallow_diag("on"));
    }
    if !step.cases.is_empty()
        && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input)
    {
        diags.push(disallow_diag("cases"));
    }
    if step.model.is_some() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("model"));
    }
    if step.temperature.is_some() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("temperature"));
    }
    if !step.tools.is_empty() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("tools"));
    }
    if !step.workflows.is_empty() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("workflows"));
    }
    if !step.images.is_empty() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("images"));
    }
    if step.output_schema.is_some() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("output_schema"));
    }
    if step.citations.is_some() && step.step_type != StepType::Llm {
        diags.push(disallow_diag("citations"));
    }
    if step.form_schema.is_some() && step.step_type != StepType::Input {
        diags.push(disallow_diag("form_schema"));
    }
    if (!step.rules.is_empty() || step.default_target.is_some()) && step.step_type != StepType::Branch {
        if !step.rules.is_empty() {
            diags.push(disallow_diag("rules"));
        }
        if step.default_target.is_some() {
            diags.push(disallow_diag("default"));
        }
    }
    if !matches!(step.step_type, StepType::Branch | StepType::End)
        && let Some(expr) = step.transform.as_deref()
        && let Err(err) = check_js_expression_syntax(
            expr,
            &["output", "raw_output", "input", "steps", "state", "item", "index"],
        )
    {
        diags.push(diag(
            line,
            DiagnosticSeverity::Error,
            "INVALID_TRANSFORM_EXPRESSION",
            format!("Step `{}` has invalid `transform` expression: {err}", step.id),
        ));
    }

    if let Some(retry) = &step.retry {
        if !(1..=10).contains(&retry.max_attempts) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "INVALID_RETRY",
                format!(
                    "Step `{}` has invalid `retry`: `max_attempts` must be between 1 and 10",
                    step.id
                ),
            ));
        } else if let Err(err) = retry.backoff_ms() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "INVALID_RETRY",
                format!("Step `{}` has invalid `retry`: {err}", step.id),
            ));
        }
    }

    if let Some(step_timeout) = step.timeout.as_deref() {
        let parsed = if step.step_type == StepType::Input {
            parse_input_step_timeout(step_timeout)
        } else {
            parse_step_timeout(step_timeout)
        };
        if let Err(err) = parsed {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "INVALID_STEP_TIMEOUT",
                format!("Step `{}` has invalid `timeout`: {err}", step.id),
            ));
        }
    }

    if let Some(err_target) = step.on_error.as_deref() {
        let trimmed = err_target.trim();
        if trimmed.is_empty() || (trimmed != END_TARGET_ID && !step_index.contains_key(trimmed)) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "UNKNOWN_ON_ERROR_TARGET",
                format!(
                    "Step `{}` `on_error` targets missing step `{err_target}`",
                    step.id
                ),
            ));
        }
    }

    if let Some(fe) = step.foreach.as_deref() {
        let trimmed = fe.trim();
        if !trimmed.is_empty() && trimmed != "null" && !trimmed.contains("{{") {
            if !matches!(serde_json::from_str::<Value>(trimmed), Ok(Value::Array(_))) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "FOREACH_NOT_LIST",
                    format!("Step `{}` `foreach` expression `{fe}` is not a list", step.id),
                ));
            }
        }
    }

    if step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty() {
        diags.push(diag(
            line,
            DiagnosticSeverity::Error,
            "LEGACY_WORKFLOW_CASE_MAP",
            format!(
                "Rename `workflow_on`→`on`, `workflow_cases`→`cases` on step `{}`",
                step.id
            ),
        ));
    }

    if let Some(next_id) = &step.next {
        if next_id != END_TARGET_ID && !step_index.contains_key(next_id) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "UNKNOWN_NEXT_STEP",
                format!("Step `{}` references missing `next` target `{next_id}`", step.id),
            ));
        }
    }

    if let Some(0) = step.max_visits {
        diags.push(diag(
            line,
            DiagnosticSeverity::Error,
            "INVALID_MAX_VISITS",
            format!("Step `{}` `max_visits` must be at least 1", step.id),
        ));
    }

    if let Some(limit_target) = &step.on_limit {
        if step.max_visits.is_none() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "ON_LIMIT_WITHOUT_MAX_VISITS",
                format!("Step `{}` specifies `on_limit` without `max_visits`", step.id),
            ));
        }
        if limit_target != END_TARGET_ID {
            if !step_index.contains_key(limit_target) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_ON_LIMIT_TARGET",
                    format!(
                        "Step `{}` `on_limit` targets missing step `{limit_target}`",
                        step.id
                    ),
                ));
            } else {
                branch_targets.insert(limit_target.clone());
            }
        }
    }

    if let Some(model_name) = step.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(models) = opts.registered_models {
            if !models.contains(model_name) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_STEP_MODEL",
                    format!("Step `{}` references unregistered model `{model_name}`", step.id),
                ));
            }
        }
        if let Some(cfgs) = opts.model_configs {
            if cfgs
                .get(model_name)
                .is_some_and(|m| m.kind == ModelKind::Embedding)
            {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "INVALID_STEP_MODEL_KIND",
                    format!(
                        "Workflow/step model `{model_name}` must have `kind: chat`, not `embedding`"
                    ),
                ));
            }
        }
    }

    if step.step_type == StepType::Llm {
        let effective_model = step
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(wf_model)
            .or(default_model);
        if effective_model.is_none() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "NO_MODEL_RESOLVED",
                format!(
                    "Step `{}` requires a model; set step/workflow `model` or workspace default in models.yaml",
                    step.id
                ),
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_step_type_specific(
    wf: &ParsedWorkflow,
    step: &StepDefinition,
    line: u32,
    opts: &WorkflowValidationOptions<'_>,
    step_index: &HashMap<String, usize>,
    prompt_step_ids: &mut HashSet<String>,
    branch_targets: &mut HashSet<String>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    match step.step_type {
        StepType::Tool => {
            let static_tool = step.tool.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let candidate_tools = validate_case_map_targets(
                step,
                line,
                static_tool,
                "MISSING_TOOL_TARGET",
                "AMBIGUOUS_TOOL_TARGET",
                &format!("Tool step `{}` must specify `tool` or `on` + `cases`", step.id),
                &format!("Tool step `{}` cannot combine static `tool` with `on`/`cases`", step.id),
                diags,
            );
            for tool_name in candidate_tools {
                if let Some(d) = adhoc_not_enabled_diag(line, &step.id, tool_name, opts) {
                    diags.push(d);
                    continue;
                }
                if let Some(tools) = opts.registered_tools {
                    if !tools.contains(tool_name) {
                        if let Some((prefix, _)) = tool_name.split_once('.').filter(|(p, _)| {
                            is_offline_configured_mcp_server(p, tools, opts.configured_mcp_servers)
                        }) {
                            diags.push(mcp_unavailable_diag(line, &step.id, prefix, tool_name));
                        } else if let Some((prefix, _)) = tool_name.split_once('.').filter(|(p, _)| {
                            is_unfetched_configured_a2a_peer(p, tools, opts.configured_a2a_peers)
                        }) {
                            diags.push(a2a_unknown_skill_diag(line, &step.id, prefix, tool_name));
                        } else {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_TOOL",
                                format!(
                                    "Step `{}` references unregistered tool `{tool_name}`",
                                    step.id
                                ),
                            ));
                        }
                    }
                }
                if let Some(gated) = opts.approval_gated_tools {
                    if step.retry.as_ref().is_some_and(|r| r.max_attempts > 1)
                        && gated.contains(tool_name)
                    {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "RETRY_REQUESTS_APPROVAL_AGAIN",
                            format!(
                                "Step `{}` uses `retry` with approval-gated tool `{tool_name}`; each retry attempt will request approval again",
                                step.id
                            ),
                        ));
                    }
                }
            }
        }
        StepType::Llm => {
            prompt_step_ids.insert(step.id.clone());
            match wf.prompts.get(&step.id) {
                None => diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "MISSING_PROMPT_SECTION",
                    format!("LLM step `{}` has no matching `## {}` prompt section", step.id, step.id),
                )),
                Some(section) if section.template.trim().is_empty() => diags.push(diag(
                    section.line,
                    DiagnosticSeverity::Warning,
                    "EMPTY_PROMPT_SECTION",
                    format!("Prompt section `## {}` is empty", step.id),
                )),
                Some(_) => {}
            }
            if let Some(schema) = &step.output_schema {
                if let Err(err) = crate::config::schema_cache::cached_validator(schema) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "INVALID_OUTPUT_SCHEMA",
                        format!("Step `{}` has invalid `output_schema`: {err}", step.id),
                    ));
                }
            }
            if step.citations == Some(CitationMode::Required)
                && !step_has_available_sources(wf, &step.id, step_index, opts)
            {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Warning,
                    "CITATIONS_WITHOUT_SOURCES",
                    format!(
                        "Step `{}` sets `citations: required` but neither declares source-producing tools nor follows a source-producing step",
                        step.id
                    ),
                ));
            }
            for t in &step.tools {
                let trimmed = t.trim();
                if let Some(d) = adhoc_not_enabled_diag(line, &step.id, trimmed, opts) {
                    diags.push(d);
                    continue;
                }
                let Some(tools) = opts.registered_tools else {
                    continue;
                };
                if trimmed == "*" {
                    continue;
                }
                if let Some(prefix) = trimmed.strip_suffix(".*") {
                    if prefix.is_empty() || !tools.iter().any(|reg| tool_pattern_matches(trimmed, reg)) {
                        if !prefix.is_empty()
                            && is_offline_configured_mcp_server(prefix, tools, opts.configured_mcp_servers)
                        {
                            diags.push(mcp_unavailable_diag(line, &step.id, prefix, t));
                        } else if !prefix.is_empty()
                            && is_unfetched_configured_a2a_peer(
                                prefix,
                                tools,
                                opts.configured_a2a_peers,
                            )
                        {
                            diags.push(a2a_unknown_skill_diag(line, &step.id, prefix, t));
                        } else {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_ALLOWED_TOOL",
                                format!("Step `{}` wildcard `{t}` matched no registered tools", step.id),
                            ));
                        }
                    }
                    continue;
                }
                if !tools.contains(trimmed) {
                    if let Some((prefix, _)) = trimmed.split_once('.').filter(|(p, _)| {
                        is_offline_configured_mcp_server(p, tools, opts.configured_mcp_servers)
                    }) {
                        diags.push(mcp_unavailable_diag(line, &step.id, prefix, t));
                    } else if let Some((prefix, _)) = trimmed.split_once('.').filter(|(p, _)| {
                        is_unfetched_configured_a2a_peer(p, tools, opts.configured_a2a_peers)
                    }) {
                        diags.push(a2a_unknown_skill_diag(line, &step.id, prefix, t));
                    } else {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_ALLOWED_TOOL",
                            format!("Step `{}` whitelists unregistered tool `{t}`", step.id),
                        ));
                    }
                }
            }
            for img in &step.images {
                let trimmed = img.trim();
                if trimmed.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "INVALID_STEP_IMAGE",
                        format!("Step `{}` contains an empty entry in `images`", step.id),
                    ));
                    continue;
                }
                if !trimmed.contains("{{")
                    && let Some((prefix, _)) = trimmed.split_once(':')
                {
                    let is_win_drive =
                        prefix.len() == 1 && prefix.bytes().all(|b| b.is_ascii_alphabetic());
                    if !is_win_drive
                        && !prefix.eq_ignore_ascii_case("data")
                        && let Some(conns) = opts.connections
                        && let Some(conn) = conns.iter().find(|c| c.name == prefix)
                        && conn.kind != ConnectionKind::Files
                    {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_STEP_IMAGE",
                            format!(
                                "Step `{}` image `{trimmed}` references non-files connection `{prefix}`",
                                step.id
                            ),
                        ));
                    }
                }
            }
            for wf_ref in &step.workflows {
                let trimmed = wf_ref.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(avail) = opts.available_workflows {
                    if !avail.contains(trimmed) {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                step.id
                            ),
                        ));
                        continue;
                    }
                }
                if let Some(contracts) = opts.workflow_contracts {
                    if let Some(callee) = contracts.get(trimmed) {
                        let has_desc = callee
                            .description
                            .as_deref()
                            .is_some_and(|d| !d.trim().is_empty());
                        if !has_desc || callee.input_schema.is_none() || callee.output_schema.is_none() {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "NOT_CALLABLE_WORKFLOW",
                                format!(
                                    "Workflow `{trimmed}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
                                    step.id
                                ),
                            ));
                        }
                    } else if opts.available_workflows.is_none() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                step.id
                            ),
                        ));
                    }
                }
            }
        }
        StepType::Branch => {
            if !step.rules.is_empty() {
                let has_on = step.on.as_deref().is_some_and(|s| !s.trim().is_empty());
                if has_on || !step.cases.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "AMBIGUOUS_BRANCH_MODE",
                        format!(
                            "Branch `{}` cannot combine boolean `rules` with `on`/`cases`",
                            step.id
                        ),
                    ));
                }
                for (r_idx, rule) in step.rules.iter().enumerate() {
                    if let Err(err) =
                        check_js_expression_syntax(&rule.when, &["input", "steps", "state"])
                    {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_BRANCH_RULE",
                            format!(
                                "Branch `{}` rule #{} has invalid `when` expression: {err}",
                                step.id,
                                r_idx + 1
                            ),
                        ));
                    }
                    let target_id = rule.to.trim();
                    if target_id.is_empty() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_BRANCH_TARGET",
                            format!(
                                "Branch `{}` rule #{} must specify non-empty `to` target",
                                step.id,
                                r_idx + 1
                            ),
                        ));
                    } else if target_id != END_TARGET_ID {
                        if !step_index.contains_key(target_id) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` rule #{} targets missing step `{target_id}`",
                                    step.id,
                                    r_idx + 1
                                ),
                            ));
                        } else {
                            branch_targets.insert(target_id.to_string());
                        }
                    }
                }
                match step.default_target.as_deref().map(str::trim) {
                    None => {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "MISSING_CASE_DEFAULT",
                            format!(
                                "Step `{}` has no `default` target; unmatched rules will fail at runtime",
                                step.id
                            ),
                        ));
                    }
                    Some("") => {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_BRANCH_TARGET",
                            format!("Branch `{}` `default` target cannot be empty", step.id),
                        ));
                    }
                    Some(target_id) if target_id != END_TARGET_ID => {
                        if !step_index.contains_key(target_id) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` `default` targets missing step `{target_id}`",
                                    step.id
                                ),
                            ));
                        } else {
                            branch_targets.insert(target_id.to_string());
                        }
                    }
                    Some(_) => {}
                }
            } else {
                if step.default_target.is_some() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "AMBIGUOUS_BRANCH_MODE",
                        format!(
                            "Branch `{}` specifies `default` without `rules`; put `default` inside `cases` or define `rules`",
                            step.id
                        ),
                    ));
                }
                if step.on.as_deref().unwrap_or("").trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_CASE_ON",
                        format!("Step `{}` must specify `on` expression alongside `cases`", step.id),
                    ));
                }
                if step.cases.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "EMPTY_CASES",
                        format!("Step `{}` must define non-empty `cases`", step.id),
                    ));
                } else {
                    let has_exhaustive_empty_split = (step.cases.contains_key("")
                        || step.cases.contains_key(BRANCH_EMPTY_CASE))
                        && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                    if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "MISSING_CASE_DEFAULT",
                            format!(
                                "Step `{}` has no `default` case; unmatched values will fail at runtime",
                                step.id
                            ),
                        ));
                    }
                    for (case_key, target_id) in &step.cases {
                        if target_id == END_TARGET_ID {
                            continue;
                        }
                        if !step_index.contains_key(target_id) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` case `{case_key}` targets missing step `{target_id}`",
                                    step.id
                                ),
                            ));
                        } else {
                            branch_targets.insert(target_id.clone());
                        }
                    }
                }
            }
        }
        StepType::Workflow => {
            if let Some(actor_map) = &step.actor {
                if actor_map.id.trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "INVALID_ACTOR_MAPPING",
                        format!("Workflow step `{}` `actor.id` must be non-empty", step.id),
                    ));
                }
                if has_partial_syntax(&actor_map.id)
                    || actor_map
                        .display_name
                        .as_deref()
                        .is_some_and(has_partial_syntax)
                {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "PARTIAL_NOT_ALLOWED_HERE",
                        "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                    ));
                }
            }
            if let Some(conv_cfg) = &step.conversation {
                if conv_cfg.key.trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "INVALID_CONVERSATION",
                        format!(
                            "Workflow `{}` has invalid `conversation` configuration: step `{}` `conversation.key` must be non-empty",
                            wf.name, step.id
                        ),
                    ));
                }
                if has_partial_syntax(&conv_cfg.key) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "PARTIAL_NOT_ALLOWED_HERE",
                        "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                    ));
                }
            }
            let static_wf = step.workflow.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let candidate_wfs = validate_case_map_targets(
                step,
                line,
                static_wf,
                "MISSING_WORKFLOW_TARGET",
                "AMBIGUOUS_WORKFLOW_TARGET",
                &format!("Workflow step `{}` must specify `workflow` or `on` + `cases`", step.id),
                &format!("Workflow step `{}` cannot combine static `workflow` with `on`/`cases`", step.id),
                diags,
            );
            for wf_target in candidate_wfs {
                if wf_target.contains("{{") {
                    continue;
                }
                if let Some(avail) = opts.available_workflows {
                    if !avail.contains(wf_target) {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{wf_target}`",
                                step.id
                            ),
                        ));
                    }
                }
                if let Some(contracts) = opts.workflow_contracts {
                    if let Some(callee) = contracts.get(wf_target) {
                        if step.conversation.is_some()
                            && callee.conversation.is_none()
                            && callee.conversation_error.is_none()
                        {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "CONVERSATION_NOT_DECLARED",
                                format!(
                                    "Conversation key on `{}` targets workflow `{wf_target}`, which does not declare a `conversation` policy",
                                    step.id
                                ),
                            ));
                        }
                        if let Some(schema_obj) = callee.input_schema.as_ref().and_then(|s| s.as_object()) {
                            if let Some(req_arr) = schema_obj.get("required").and_then(|r| r.as_array()) {
                                for req_key in req_arr.iter().filter_map(|v| v.as_str()) {
                                    if !step.args.contains_key(req_key) {
                                        diags.push(diag(
                                            line,
                                            DiagnosticSeverity::Error,
                                            "MISSING_SUBWORKFLOW_ARG",
                                            format!(
                                                "Step `{}` omits required argument `{req_key}` for sub-workflow `{wf_target}`",
                                                step.id
                                            ),
                                        ));
                                    }
                                }
                            }
                            if schema_obj.get("additionalProperties").and_then(|v| v.as_bool()) == Some(false) {
                                if let Some(props) = schema_obj.get("properties").and_then(|p| p.as_object()) {
                                    for arg_key in step.args.keys() {
                                        if !props.contains_key(arg_key) {
                                            diags.push(diag(
                                                line,
                                                DiagnosticSeverity::Warning,
                                                "UNKNOWN_SUBWORKFLOW_ARG",
                                                format!(
                                                    "Step `{}` passes unknown argument `{arg_key}` to sub-workflow `{wf_target}`",
                                                    step.id
                                                ),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        StepType::Input => {
            prompt_step_ids.insert(step.id.clone());
            match &step.form_schema {
                None => diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "MISSING_FORM_SCHEMA",
                    format!("Human input step `{}` must declare `form_schema`", step.id),
                )),
                Some(schema) => {
                    if !schema.is_object() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_FORM_SCHEMA",
                            format!(
                                "Human input step `{}` has invalid `form_schema`: schema must be an object",
                                step.id
                            ),
                        ));
                    } else if let Err(err) = crate::config::schema_cache::cached_validator(schema) {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_FORM_SCHEMA",
                            format!(
                                "Human input step `{}` has invalid `form_schema`: {err}",
                                step.id
                            ),
                        ));
                    }
                }
            }
        }
        StepType::End => {
            prompt_step_ids.insert(step.id.clone());
        }
    }
}
