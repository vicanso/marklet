use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::config::connections::ConnectionKind;
use crate::config::models::ModelKind;
use crate::config::template::has_partial_syntax;

use super::diag_sink::{StepDiag, WorkflowDiagSink};
use super::inference::tool_pattern_matches;
use super::js_expr::check_js_expression_syntax;
use super::types::{
    parse_input_step_timeout, parse_step_timeout, CitationMode, DiagnosticQuickFix,
    ParsedWorkflow, StepDefinition, StepType, BRANCH_EMPTY_CASE, BRANCH_NON_EMPTY_CASE,
    END_TARGET_ID,
};
use super::validate_citations::step_has_available_sources;
use super::validate_core::{
    is_offline_configured_mcp_server, is_unfetched_configured_a2a_peer, WorkflowValidationOptions,
};

fn emit_adhoc_not_enabled(
    s: &mut StepDiag<'_, '_, '_>,
    field: &str,
    tool_name: &str,
    opts: &WorkflowValidationOptions<'_>,
) -> bool {
    let Some((conn_name, method)) = tool_name.trim().split_once('.') else {
        return false;
    };
    if !matches!(method, "query" | "describe") {
        return false;
    }
    let Some(conns) = opts.connections else {
        return false;
    };
    let Some(conn) = conns
        .iter()
        .find(|c| c.name == conn_name && c.kind == ConnectionKind::Sql)
    else {
        return false;
    };
    if conn.is_adhoc_enabled() {
        return false;
    }
    let step_id = s.step.id.clone();
    s.err(
        field,
        "ADHOC_NOT_ENABLED",
        format!(
            "Step `{step_id}` references `{tool_name}`, but connection `{conn_name}` does not have `adhoc.enabled: true` on `access: read`"
        ),
    );
    true
}

fn validate_case_map_targets<'step>(
    s: &mut StepDiag<'_, 'step, '_>,
    static_field: &str,
    static_target: Option<&'step str>,
    missing_code: &str,
    ambiguous_code: &str,
    missing_msg: &str,
    ambiguous_msg: &str,
) -> Vec<&'step str> {
    let step = s.step;
    let dynamic_on = step
        .on
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let has_cases = !step.cases.is_empty();
    let has_legacy = step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty();

    let mut targets = Vec::new();
    if static_target.is_none() && dynamic_on.is_none() && !has_cases {
        if step.step_type != StepType::Workflow || !has_legacy {
            s.err(static_field, missing_code, missing_msg);
        }
    } else if static_target.is_some() && (dynamic_on.is_some() || has_cases) {
        s.err(static_field, ambiguous_code, ambiguous_msg);
    } else if let Some(target) = static_target {
        targets.push(target);
    } else {
        if dynamic_on.is_none() {
            s.err(
                "on",
                "MISSING_CASE_ON",
                format!(
                    "Step `{}` must specify `on` expression alongside `cases`",
                    step.id
                ),
            );
        }
        if !has_cases {
            s.err(
                "cases",
                "EMPTY_CASES",
                format!("Step `{}` must define non-empty `cases`", step.id),
            );
        } else {
            let has_exhaustive_empty_split = (step.cases.contains_key("")
                || step.cases.contains_key(BRANCH_EMPTY_CASE))
                && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
            if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                s.warn(
                    "cases",
                    "MISSING_CASE_DEFAULT",
                    format!(
                        "Step `{}` has no `default` case; unmatched values will fail at runtime",
                        step.id
                    ),
                );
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
    sink: &mut WorkflowDiagSink<'_>,
) -> (HashMap<String, usize>, HashSet<String>) {
    let mut step_index: HashMap<String, usize> = HashMap::new();
    for (idx, step) in wf.steps.iter().enumerate() {
        let trimmed_id = step.id.trim();
        if trimmed_id.is_empty() {
            let line = sink.step_line(&step.id, "id");
            sink.workflow_err("steps", "EMPTY_STEP_ID", "Step `id` cannot be empty")
                .at_line(line);
        } else {
            if trimmed_id == "prev" || trimmed_id == END_TARGET_ID {
                sink.step(step).warn(
                    "id",
                    "RESERVED_STEP_ID",
                    format!("Step id `{trimmed_id}` shadows a built-in workflow identifier"),
                );
            }
            if step_index.insert(step.id.clone(), idx).is_some() {
                sink.step(step).err(
                    "id",
                    "DUPLICATE_STEP_ID",
                    format!("Duplicate step id `{}`", step.id),
                );
            }
        }
    }

    let mut prompt_step_ids = HashSet::new();
    let mut branch_targets = HashSet::new();

    for step in &wf.steps {
        validate_step_field_matrix(
            step,
            &step_index,
            &mut branch_targets,
            wf_model,
            default_model,
            opts,
            sink,
        );
        validate_step_type_specific(
            wf,
            step,
            opts,
            &step_index,
            &mut prompt_step_ids,
            &mut branch_targets,
            sink,
        );
    }

    // Warn on orphaned ## sections or prompt sections attached to non-prompt steps
    for (section_id, section) in &wf.prompts {
        if let Some(&idx) = step_index.get(section_id) {
            if !matches!(
                wf.steps[idx].step_type,
                StepType::Llm | StepType::End | StepType::Input
            ) {
                sink.step_err(
                    section_id,
                    "disallowed_fields",
                    "STEP_FIELD_NOT_ALLOWED",
                    format!(
                        "Field `## {section_id}` is not allowed on `type: {}` steps",
                        wf.steps[idx].step_type.as_str()
                    ),
                )
                .at_line(section.line)
                .with_fix(DiagnosticQuickFix::RemoveDisallowedFields {
                    step_id: Some(section_id.clone()),
                });
            }
        } else if !prompt_step_ids.contains(section_id) {
            sink.source_warn(
                section.line,
                "UNUSED_PROMPT_SECTION",
                format!(
                    "Section `## {section_id}` does not correspond to any `type: llm`, `type: input`, or `type: end` step"
                ),
            );
        }
    }

    (step_index, branch_targets)
}

#[allow(clippy::too_many_arguments)]
fn validate_step_field_matrix(
    step: &StepDefinition,
    step_index: &HashMap<String, usize>,
    branch_targets: &mut HashSet<String>,
    wf_model: Option<&str>,
    default_model: Option<&str>,
    opts: &WorkflowValidationOptions<'_>,
    sink: &mut WorkflowDiagSink<'_>,
) {
    let mut s = sink.step(step);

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
                s.disallow(name);
            }
        }
        if let Some(grp) = step.parallel.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            s.err(
                "parallel",
                "PARALLEL_GROUP_CONTROL_STEP",
                format!(
                    "Control step `{}` (`type: {}`) cannot belong to parallel group `{grp}`",
                    step.id,
                    step.step_type.as_str()
                ),
            );
        }
    } else if let Some(c) = step.concurrency {
        if step.foreach.is_none() {
            s.err(
                "concurrency",
                "CONCURRENCY_WITHOUT_FOREACH",
                format!("Step `{}` specifies `concurrency` without `foreach`", step.id),
            );
        }
        if c == 0 || c > 16 {
            s.err(
                "concurrency",
                "INVALID_CONCURRENCY",
                format!(
                    "Step `{}` `concurrency` must be between 1 and 16 (got {c})",
                    step.id
                ),
            );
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
                s.disallow(name);
            }
        }
    }
    if step.tool.is_some() && step.step_type != StepType::Tool {
        s.disallow("tool");
    }
    if step.workflow.is_some() && step.step_type != StepType::Workflow {
        s.disallow("workflow");
    }
    if step.actor.is_some() && step.step_type != StepType::Workflow {
        s.disallow("actor");
    }
    if step.conversation.is_some() && step.step_type != StepType::Workflow {
        s.disallow("conversation");
    }
    if !step.args.is_empty() && !matches!(step.step_type, StepType::Tool | StepType::Workflow) {
        s.disallow("args");
    }
    if step.on.is_some() && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input) {
        s.disallow("on");
    }
    if !step.cases.is_empty()
        && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input)
    {
        s.disallow("cases");
    }
    if step.model.is_some() && step.step_type != StepType::Llm {
        s.disallow("model");
    }
    if step.temperature.is_some() && step.step_type != StepType::Llm {
        s.disallow("temperature");
    }
    if !step.tools.is_empty() && step.step_type != StepType::Llm {
        s.disallow("tools");
    }
    if !step.workflows.is_empty() && step.step_type != StepType::Llm {
        s.disallow("workflows");
    }
    if !step.images.is_empty() && step.step_type != StepType::Llm {
        s.disallow("images");
    }
    if step.output_schema.is_some() && step.step_type != StepType::Llm {
        s.disallow("output_schema");
    }
    if step.citations.is_some() && step.step_type != StepType::Llm {
        s.disallow("citations");
    }
    if step.form_schema.is_some() && step.step_type != StepType::Input {
        s.disallow("form_schema");
    }
    if (!step.rules.is_empty() || step.default_target.is_some()) && step.step_type != StepType::Branch {
        if !step.rules.is_empty() {
            s.disallow("rules");
        }
        if step.default_target.is_some() {
            s.disallow("default");
        }
    }
    if !matches!(step.step_type, StepType::Branch | StepType::End)
        && let Some(expr) = step.transform.as_deref()
        && let Err(err) = check_js_expression_syntax(
            expr,
            &["output", "raw_output", "input", "steps", "state", "item", "index"],
        )
    {
        s.err(
            "general",
            "INVALID_TRANSFORM_EXPRESSION",
            format!("Step `{}` has invalid `transform` expression: {err}", step.id),
        );
    }

    if let Some(retry) = &step.retry {
        if !(1..=10).contains(&retry.max_attempts) {
            s.err(
                "retry",
                "INVALID_RETRY",
                format!(
                    "Step `{}` has invalid `retry`: `max_attempts` must be between 1 and 10",
                    step.id
                ),
            );
        } else if let Err(err) = retry.backoff_ms() {
            s.err(
                "retry",
                "INVALID_RETRY",
                format!("Step `{}` has invalid `retry`: {err}", step.id),
            );
        }
    }

    if let Some(step_timeout) = step.timeout.as_deref() {
        let parsed = if step.step_type == StepType::Input {
            parse_input_step_timeout(step_timeout)
        } else {
            parse_step_timeout(step_timeout)
        };
        if let Err(err) = parsed {
            s.err(
                "timeout",
                "INVALID_STEP_TIMEOUT",
                format!("Step `{}` has invalid `timeout`: {err}", step.id),
            );
        }
    }

    if let Some(err_target) = step.on_error.as_deref() {
        let trimmed = err_target.trim();
        if trimmed.is_empty() || (trimmed != END_TARGET_ID && !step_index.contains_key(trimmed)) {
            s.err(
                "on_error",
                "UNKNOWN_ON_ERROR_TARGET",
                format!(
                    "Step `{}` `on_error` targets missing step `{err_target}`",
                    step.id
                ),
            );
        }
    }

    if let Some(fe) = step.foreach.as_deref() {
        let trimmed = fe.trim();
        if !trimmed.is_empty() && trimmed != "null" && !trimmed.contains("{{") {
            if !matches!(serde_json::from_str::<Value>(trimmed), Ok(Value::Array(_))) {
                s.err(
                    "foreach",
                    "FOREACH_NOT_LIST",
                    format!("Step `{}` `foreach` expression `{fe}` is not a list", step.id),
                );
            }
        }
    }

    if step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty() {
        s.err(
            "cases",
            "LEGACY_WORKFLOW_CASE_MAP",
            format!(
                "Rename `workflow_on`→`on`, `workflow_cases`→`cases` on step `{}`",
                step.id
            ),
        );
    }

    if let Some(next_id) = &step.next {
        if next_id != END_TARGET_ID && !step_index.contains_key(next_id) {
            s.err(
                "next",
                "UNKNOWN_NEXT_STEP",
                format!("Step `{}` references missing `next` target `{next_id}`", step.id),
            );
        }
    }

    if let Some(0) = step.max_visits {
        s.err(
            "max_visits",
            "INVALID_MAX_VISITS",
            format!("Step `{}` `max_visits` must be at least 1", step.id),
        );
    }

    if let Some(limit_target) = &step.on_limit {
        if step.max_visits.is_none() {
            s.err(
                "on_limit",
                "ON_LIMIT_WITHOUT_MAX_VISITS",
                format!("Step `{}` specifies `on_limit` without `max_visits`", step.id),
            );
        }
        if limit_target != END_TARGET_ID {
            if !step_index.contains_key(limit_target) {
                s.err(
                    "on_limit",
                    "UNKNOWN_ON_LIMIT_TARGET",
                    format!(
                        "Step `{}` `on_limit` targets missing step `{limit_target}`",
                        step.id
                    ),
                );
            } else {
                branch_targets.insert(limit_target.clone());
            }
        }
    }

    if let Some(model_name) = step.model.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(models) = opts.registered_models {
            if !models.contains(model_name) {
                s.err(
                    "model",
                    "UNKNOWN_STEP_MODEL",
                    format!("Step `{}` references unregistered model `{model_name}`", step.id),
                )
                .with_fix(DiagnosticQuickFix::OpenModelSettings);
            }
        }
        if let Some(cfgs) = opts.model_configs {
            if cfgs
                .get(model_name)
                .is_some_and(|m| m.kind == ModelKind::Embedding)
            {
                s.err(
                    "model",
                    "INVALID_STEP_MODEL_KIND",
                    format!(
                        "Workflow/step model `{model_name}` must have `kind: chat`, not `embedding`"
                    ),
                )
                .with_fix(DiagnosticQuickFix::OpenModelSettings);
            }
        }
    }

    if step.step_type == StepType::Llm {
        let effective_model = step
            .model
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or(wf_model)
            .or(default_model);
        if effective_model.is_none() {
            s.err(
                "model",
                "NO_MODEL_RESOLVED",
                format!(
                    "Step `{}` requires a model; set step/workflow `model` or workspace default in models.yaml",
                    step.id
                ),
            )
            .with_fix(DiagnosticQuickFix::OpenModelSettings);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_step_type_specific(
    wf: &ParsedWorkflow,
    step: &StepDefinition,
    opts: &WorkflowValidationOptions<'_>,
    step_index: &HashMap<String, usize>,
    prompt_step_ids: &mut HashSet<String>,
    branch_targets: &mut HashSet<String>,
    sink: &mut WorkflowDiagSink<'_>,
) {
    let mut s = sink.step(step);
    match step.step_type {
        StepType::Tool => {
            let static_tool = step.tool.as_deref().map(str::trim).filter(|v| !v.is_empty());
            let target_field = if step.on.is_some() || !step.cases.is_empty() {
                "cases"
            } else {
                "tool"
            };
            let candidate_tools = validate_case_map_targets(
                &mut s,
                "tool",
                static_tool,
                "MISSING_TOOL_TARGET",
                "AMBIGUOUS_TOOL_TARGET",
                &format!("Tool step `{}` must specify `tool` or `on` + `cases`", step.id),
                &format!("Tool step `{}` cannot combine static `tool` with `on`/`cases`", step.id),
            );
            for tool_name in candidate_tools {
                if emit_adhoc_not_enabled(&mut s, target_field, tool_name, opts) {
                    continue;
                }
                if let Some(tools) = opts.registered_tools {
                    if !tools.contains(tool_name) {
                        if let Some((prefix, _)) = tool_name.split_once('.').filter(|(p, _)| {
                            is_offline_configured_mcp_server(p, tools, opts.configured_mcp_servers)
                        }) {
                            s.mcp_unavailable(target_field, prefix, tool_name);
                        } else if let Some((prefix, _)) = tool_name.split_once('.').filter(|(p, _)| {
                            is_unfetched_configured_a2a_peer(p, tools, opts.configured_a2a_peers)
                        }) {
                            s.a2a_unknown_skill(target_field, prefix, tool_name);
                        } else {
                            s.err(
                                target_field,
                                "UNKNOWN_TOOL",
                                format!(
                                    "Step `{}` references unregistered tool `{tool_name}`",
                                    step.id
                                ),
                            );
                        }
                    }
                }
                if let Some(gated) = opts.approval_gated_tools {
                    if step.retry.as_ref().is_some_and(|r| r.max_attempts > 1)
                        && gated.contains(tool_name)
                    {
                        s.warn(
                            "retry",
                            "RETRY_REQUESTS_APPROVAL_AGAIN",
                            format!(
                                "Step `{}` uses `retry` with approval-gated tool `{tool_name}`; each retry attempt will request approval again",
                                step.id
                            ),
                        );
                    }
                }
            }
        }
        StepType::Llm => {
            prompt_step_ids.insert(step.id.clone());
            match wf.prompts.get(&step.id) {
                None => {
                    s.err(
                        "prompt",
                        "MISSING_PROMPT_SECTION",
                        format!("LLM step `{}` has no matching `## {}` prompt section", step.id, step.id),
                    );
                }
                Some(section) if section.template.trim().is_empty() => {
                    s.warn(
                        "prompt",
                        "EMPTY_PROMPT_SECTION",
                        format!("Prompt section `## {}` is empty", step.id),
                    );
                }
                Some(_) => {}
            }
            if let Some(schema) = &step.output_schema {
                if let Err(err) = crate::config::schema_cache::cached_validator(schema) {
                    s.err(
                        "output_schema",
                        "INVALID_OUTPUT_SCHEMA",
                        format!("Step `{}` has invalid `output_schema`: {err}", step.id),
                    );
                }
            }
            if step.citations == Some(CitationMode::Required)
                && !step_has_available_sources(wf, &step.id, step_index, opts)
            {
                s.warn(
                    "prompt",
                    "CITATIONS_WITHOUT_SOURCES",
                    format!(
                        "Step `{}` sets `citations: required` but neither declares source-producing tools nor follows a source-producing step",
                        step.id
                    ),
                );
            }
            for t in &step.tools {
                let trimmed = t.trim();
                if emit_adhoc_not_enabled(&mut s, "tools", trimmed, opts) {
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
                            s.mcp_unavailable("tools", prefix, t);
                        } else if !prefix.is_empty()
                            && is_unfetched_configured_a2a_peer(
                                prefix,
                                tools,
                                opts.configured_a2a_peers,
                            )
                        {
                            s.a2a_unknown_skill("tools", prefix, t);
                        } else {
                            s.err(
                                "tools",
                                "UNKNOWN_ALLOWED_TOOL",
                                format!("Step `{}` wildcard `{t}` matched no registered tools", step.id),
                            );
                        }
                    }
                    continue;
                }
                if !tools.contains(trimmed) {
                    if let Some((prefix, _)) = trimmed.split_once('.').filter(|(p, _)| {
                        is_offline_configured_mcp_server(p, tools, opts.configured_mcp_servers)
                    }) {
                        s.mcp_unavailable("tools", prefix, t);
                    } else if let Some((prefix, _)) = trimmed.split_once('.').filter(|(p, _)| {
                        is_unfetched_configured_a2a_peer(p, tools, opts.configured_a2a_peers)
                    }) {
                        s.a2a_unknown_skill("tools", prefix, t);
                    } else {
                        s.err(
                            "tools",
                            "UNKNOWN_ALLOWED_TOOL",
                            format!("Step `{}` whitelists unregistered tool `{t}`", step.id),
                        );
                    }
                }
            }
            for img in &step.images {
                let trimmed = img.trim();
                if trimmed.is_empty() {
                    s.err(
                        "images",
                        "INVALID_STEP_IMAGE",
                        format!("Step `{}` contains an empty entry in `images`", step.id),
                    );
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
                        s.err(
                            "images",
                            "INVALID_STEP_IMAGE",
                            format!(
                                "Step `{}` image `{trimmed}` references non-files connection `{prefix}`",
                                step.id
                            ),
                        );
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
                        s.err(
                            "workflows",
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                step.id
                            ),
                        );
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
                            s.err(
                                "workflows",
                                "NOT_CALLABLE_WORKFLOW",
                                format!(
                                    "Workflow `{trimmed}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
                                    step.id
                                ),
                            );
                        }
                    } else if opts.available_workflows.is_none() {
                        s.err(
                            "workflows",
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                step.id
                            ),
                        );
                    }
                }
            }
        }
        StepType::Branch => {
            if !step.rules.is_empty() {
                let has_on = step.on.as_deref().is_some_and(|v| !v.trim().is_empty());
                if has_on || !step.cases.is_empty() {
                    s.err(
                        "cases",
                        "AMBIGUOUS_BRANCH_MODE",
                        format!(
                            "Branch `{}` cannot combine boolean `rules` with `on`/`cases`",
                            step.id
                        ),
                    );
                }
                for (r_idx, rule) in step.rules.iter().enumerate() {
                    if let Err(err) =
                        check_js_expression_syntax(&rule.when, &["input", "steps", "state"])
                    {
                        s.err(
                            "cases",
                            "INVALID_BRANCH_RULE",
                            format!(
                                "Branch `{}` rule #{} has invalid `when` expression: {err}",
                                step.id,
                                r_idx + 1
                            ),
                        );
                    }
                    let target_id = rule.to.trim();
                    if target_id.is_empty() {
                        s.err(
                            "then",
                            "UNKNOWN_BRANCH_TARGET",
                            format!(
                                "Branch `{}` rule #{} must specify non-empty `to` target",
                                step.id,
                                r_idx + 1
                            ),
                        );
                    } else if target_id != END_TARGET_ID {
                        if !step_index.contains_key(target_id) {
                            s.err(
                                "then",
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` rule #{} targets missing step `{target_id}`",
                                    step.id,
                                    r_idx + 1
                                ),
                            );
                        } else {
                            branch_targets.insert(target_id.to_string());
                        }
                    }
                }
                match step.default_target.as_deref().map(str::trim) {
                    None => {
                        s.warn(
                            "cases",
                            "MISSING_CASE_DEFAULT",
                            format!(
                                "Step `{}` has no `default` target; unmatched rules will fail at runtime",
                                step.id
                            ),
                        );
                    }
                    Some("") => {
                        s.err(
                            "then",
                            "UNKNOWN_BRANCH_TARGET",
                            format!("Branch `{}` `default` target cannot be empty", step.id),
                        );
                    }
                    Some(target_id) if target_id != END_TARGET_ID => {
                        if !step_index.contains_key(target_id) {
                            s.err(
                                "then",
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` `default` targets missing step `{target_id}`",
                                    step.id
                                ),
                            );
                        } else {
                            branch_targets.insert(target_id.to_string());
                        }
                    }
                    Some(_) => {}
                }
            } else {
                if step.default_target.is_some() {
                    s.err(
                        "cases",
                        "AMBIGUOUS_BRANCH_MODE",
                        format!(
                            "Branch `{}` specifies `default` without `rules`; put `default` inside `cases` or define `rules`",
                            step.id
                        ),
                    );
                }
                if step.on.as_deref().unwrap_or("").trim().is_empty() {
                    s.err(
                        "on",
                        "MISSING_CASE_ON",
                        format!("Step `{}` must specify `on` expression alongside `cases`", step.id),
                    );
                }
                if step.cases.is_empty() {
                    s.err(
                        "cases",
                        "EMPTY_CASES",
                        format!("Step `{}` must define non-empty `cases`", step.id),
                    );
                } else {
                    let has_exhaustive_empty_split = (step.cases.contains_key("")
                        || step.cases.contains_key(BRANCH_EMPTY_CASE))
                        && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                    if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                        s.warn(
                            "cases",
                            "MISSING_CASE_DEFAULT",
                            format!(
                                "Step `{}` has no `default` case; unmatched values will fail at runtime",
                                step.id
                            ),
                        );
                    }
                    for (case_key, target_id) in &step.cases {
                        if target_id == END_TARGET_ID {
                            continue;
                        }
                        if !step_index.contains_key(target_id) {
                            s.err(
                                "cases",
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` case `{case_key}` targets missing step `{target_id}`",
                                    step.id
                                ),
                            );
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
                    s.err(
                        "workflow",
                        "INVALID_ACTOR_MAPPING",
                        format!("Workflow step `{}` `actor.id` must be non-empty", step.id),
                    );
                }
                if has_partial_syntax(&actor_map.id)
                    || actor_map
                        .display_name
                        .as_deref()
                        .is_some_and(has_partial_syntax)
                {
                    s.err(
                        "workflow",
                        "PARTIAL_NOT_ALLOWED_HERE",
                        "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                    );
                }
            }
            if let Some(conv_cfg) = &step.conversation {
                if conv_cfg.key.trim().is_empty() {
                    s.err(
                        "workflow",
                        "INVALID_CONVERSATION",
                        format!(
                            "Workflow `{}` has invalid `conversation` configuration: step `{}` `conversation.key` must be non-empty",
                            wf.name, step.id
                        ),
                    );
                }
                if has_partial_syntax(&conv_cfg.key) {
                    s.err(
                        "workflow",
                        "PARTIAL_NOT_ALLOWED_HERE",
                        "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                    );
                }
            }
            let static_wf = step.workflow.as_deref().map(str::trim).filter(|v| !v.is_empty());
            let target_field = if step.on.is_some() || !step.cases.is_empty() {
                "cases"
            } else {
                "workflow"
            };
            let candidate_wfs = validate_case_map_targets(
                &mut s,
                "workflow",
                static_wf,
                "MISSING_WORKFLOW_TARGET",
                "AMBIGUOUS_WORKFLOW_TARGET",
                &format!("Workflow step `{}` must specify `workflow` or `on` + `cases`", step.id),
                &format!("Workflow step `{}` cannot combine static `workflow` with `on`/`cases`", step.id),
            );
            for wf_target in candidate_wfs {
                if wf_target.contains("{{") {
                    continue;
                }
                if let Some(avail) = opts.available_workflows {
                    if !avail.contains(wf_target) {
                        s.err(
                            target_field,
                            "UNKNOWN_WORKFLOW",
                            format!(
                                "Step `{}` references unregistered sub-workflow `{wf_target}`",
                                step.id
                            ),
                        );
                    }
                }
                if let Some(contracts) = opts.workflow_contracts {
                    if let Some(callee) = contracts.get(wf_target) {
                        if step.conversation.is_some()
                            && callee.conversation.is_none()
                            && callee.conversation_error.is_none()
                        {
                            s.err(
                                "workflow",
                                "CONVERSATION_NOT_DECLARED",
                                format!(
                                    "Conversation key on `{}` targets workflow `{wf_target}`, which does not declare a `conversation` policy",
                                    step.id
                                ),
                            );
                        }
                        if let Some(schema_obj) = callee.input_schema.as_ref().and_then(|v| v.as_object()) {
                            if let Some(req_arr) = schema_obj.get("required").and_then(|r| r.as_array()) {
                                for req_key in req_arr.iter().filter_map(|v| v.as_str()) {
                                    if !step.args.contains_key(req_key) {
                                        s.err(
                                            "args",
                                            "MISSING_SUBWORKFLOW_ARG",
                                            format!(
                                                "Step `{}` omits required argument `{req_key}` for sub-workflow `{wf_target}`",
                                                step.id
                                            ),
                                        );
                                    }
                                }
                            }
                            if schema_obj.get("additionalProperties").and_then(|v| v.as_bool()) == Some(false) {
                                if let Some(props) = schema_obj.get("properties").and_then(|p| p.as_object()) {
                                    for arg_key in step.args.keys() {
                                        if !props.contains_key(arg_key) {
                                            s.warn(
                                                "args",
                                                "UNKNOWN_SUBWORKFLOW_ARG",
                                                format!(
                                                    "Step `{}` passes unknown argument `{arg_key}` to sub-workflow `{wf_target}`",
                                                    step.id
                                                ),
                                            );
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
                None => {
                    s.err(
                        "form_schema",
                        "MISSING_FORM_SCHEMA",
                        format!("Human input step `{}` must declare `form_schema`", step.id),
                    );
                }
                Some(schema) => {
                    if !schema.is_object() {
                        s.err(
                            "form_schema",
                            "INVALID_FORM_SCHEMA",
                            format!(
                                "Human input step `{}` has invalid `form_schema`: schema must be an object",
                                step.id
                            ),
                        );
                    } else if let Err(err) = crate::config::schema_cache::cached_validator(schema) {
                        s.err(
                            "form_schema",
                            "INVALID_FORM_SCHEMA",
                            format!(
                                "Human input step `{}` has invalid `form_schema`: {err}",
                                step.id
                            ),
                        );
                    }
                }
            }
        }
        StepType::End => {
            prompt_step_ids.insert(step.id.clone());
        }
    }
}
