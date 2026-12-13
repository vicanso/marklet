use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::config::template::{expand_prompt_partials_with_home, has_partial_syntax};

use super::inference::{collect_tool_step_targets, collect_workflow_step_targets};
use super::types::{DiagnosticSeverity, ParsedWorkflow, StepType, WorkflowDiagnostic, END_TARGET_ID};
use super::validate_core::{diag, WorkflowValidationOptions};

pub(super) fn validate_workflow_graph(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    wf_output_schema_valid: bool,
    step_index: &HashMap<String, usize>,
    branch_targets: &HashSet<String>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    validate_branch_fallthrough(wf, step_index, branch_targets, diags);
    validate_parallel_groups(wf, opts, step_index, diags);
    validate_partials_and_field_refs(wf, opts, step_index, diags);
    if wf_output_schema_valid {
        validate_output_schema_compatibility(wf, opts, diags);
    }
}

fn validate_branch_fallthrough(
    wf: &ParsedWorkflow,
    step_index: &HashMap<String, usize>,
    branch_targets: &HashSet<String>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    // Static fallthrough guard for branch chains:
    // Any chain reachable from a branch target must terminate explicitly (`terminal: true`),
    // use `type: end`, jump explicitly (`next: <step_id>` / `next: __end__`), or route via another `branch`,
    // otherwise linear array fallthrough could spill into an adjacent branch!
    for target_id in branch_targets {
        let Some(&start_idx) = step_index.get(target_id) else {
            continue;
        };
        let mut cursor = start_idx;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(cursor) {
                break;
            }
            let step = &wf.steps[cursor];
            if step.terminal || step.step_type == StepType::Branch || step.step_type == StepType::End {
                break;
            }
            if let Some(next_id) = &step.next {
                if next_id == END_TARGET_ID {
                    break;
                }
                if let Some(&next_idx) = step_index.get(next_id) {
                    cursor = next_idx;
                    continue;
                }
                break;
            }
            if cursor + 1 >= wf.steps.len() {
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Branch step chain ending at `{}` must explicitly set `terminal: true` or `next: <step_id>`",
                        step.id
                    ),
                ));
                break;
            }
            let next_step = &wf.steps[cursor + 1];
            if branch_targets.contains(&next_step.id) {
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Step `{}` in branch target `{target_id}` would fall through into sibling branch `{}`; add `terminal: true` or `next: <step_id>`",
                        step.id, next_step.id
                    ),
                ));
                break;
            }
            cursor += 1;
        }
    }
}

fn validate_parallel_groups(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    step_index: &HashMap<String, usize>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    struct ParallelSpanInfo {
        group: String,
        start: usize,
        end: usize,
    }
    let mut parallel_spans: Vec<ParallelSpanInfo> = Vec::new();
    let mut step_parallel_span: Vec<Option<usize>> = vec![None; wf.steps.len()];
    let mut seen_parallel_groups: HashSet<String> = HashSet::new();
    let mut idx = 0usize;
    while idx < wf.steps.len() {
        let step = &wf.steps[idx];
        let grp_opt = if matches!(step.step_type, StepType::Branch | StepType::End) {
            None
        } else {
            step.parallel.as_deref().map(str::trim).filter(|s| !s.is_empty())
        };
        let Some(grp) = grp_opt else {
            idx += 1;
            continue;
        };
        let start = idx;
        while idx + 1 < wf.steps.len() {
            let next_st = &wf.steps[idx + 1];
            let next_grp = if matches!(next_st.step_type, StepType::Branch | StepType::End) {
                None
            } else {
                next_st
                    .parallel
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            if next_grp == Some(grp) {
                idx += 1;
            } else {
                break;
            }
        }
        let end = idx;
        let line = wf.step_lines.get(&wf.steps[start].id).copied().unwrap_or(1);
        if !seen_parallel_groups.insert(grp.to_string()) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "PARALLEL_GROUP_NOT_CONTIGUOUS",
                format!(
                    "Parallel group `{grp}` is split across non-adjacent steps (reappears at `{}`)",
                    wf.steps[start].id
                ),
            ));
        }
        let span_id = parallel_spans.len();
        for s_idx in start..=end {
            step_parallel_span[s_idx] = Some(span_id);
        }
        parallel_spans.push(ParallelSpanInfo {
            group: grp.to_string(),
            start,
            end,
        });
        idx += 1;
    }

    let mut group_total_counts: HashMap<&str, usize> = HashMap::new();
    for sp in &parallel_spans {
        *group_total_counts.entry(sp.group.as_str()).or_insert(0) += sp.end - sp.start + 1;
    }

    static TMPL_BLOCK_RE: OnceLock<Regex> = OnceLock::new();
    static STEP_REF_RE: OnceLock<Regex> = OnceLock::new();
    static CTX_REF_RE: OnceLock<Regex> = OnceLock::new();
    let tmpl_block_re = TMPL_BLOCK_RE.get_or_init(|| Regex::new(r"\{\{([\s\S]*?)\}\}").expect("regex"));
    let step_ref_re = STEP_REF_RE.get_or_init(|| Regex::new(r"\bsteps\.([A-Za-z0-9_-]+)").expect("regex"));
    let ctx_ref_re = CTX_REF_RE.get_or_init(|| Regex::new(r"\bcontext\.([A-Za-z0-9_-]+)").expect("regex"));

    for sp in &parallel_spans {
        let first_id = &wf.steps[sp.start].id;
        if group_total_counts.get(sp.group.as_str()).copied().unwrap_or(0) == 1 {
            let line = wf.step_lines.get(first_id).copied().unwrap_or(1);
            diags.push(diag(
                line,
                DiagnosticSeverity::Warning,
                "PARALLEL_GROUP_SINGLE_MEMBER",
                format!(
                    "Parallel group `{}` has only a single member (`{first_id}`)",
                    sp.group
                ),
            ));
        }

        let group_member_ids: HashSet<&str> = (sp.start..=sp.end)
            .map(|i| wf.steps[i].id.as_str())
            .collect();
        let mut written_state_keys: HashMap<&str, &str> = HashMap::new();

        for i in sp.start..=sp.end {
            let member = &wf.steps[i];
            let m_line = wf.step_lines.get(&member.id).copied().unwrap_or(1);
            if member.next.is_some() {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_MEMBER_FLOW_FIELD",
                    format!(
                        "Parallel group member `{}` cannot set `next`",
                        member.id
                    ),
                ));
            }
            if member.terminal {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_MEMBER_FLOW_FIELD",
                    format!(
                        "Parallel group member `{}` cannot set `terminal`",
                        member.id
                    ),
                ));
            }
            if i > sp.start && (member.max_visits.is_some() || member.on_limit.is_some()) {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_VISITS_ON_NON_FIRST",
                    format!(
                        "Parallel group member `{}` cannot set `max_visits` or `on_limit`; set loop budget on first member `{first_id}`",
                        member.id
                    ),
                ));
            }
            for key in member.set_state.keys() {
                if let Some(prev_id) = written_state_keys.insert(key.as_str(), member.id.as_str()) {
                    diags.push(diag(
                        m_line,
                        DiagnosticSeverity::Error,
                        "PARALLEL_STATE_KEY_CONFLICT",
                        format!(
                            "Parallel group `{}` members `{prev_id}` and `{}` both write `set_state.{key}`",
                            sp.group, member.id
                        ),
                    ));
                }
            }

            let mut member_texts: Vec<(u32, String)> = Vec::new();
            for v in member.args.values().chain(member.set_state.values()) {
                let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                member_texts.push((m_line, s));
            }
            for expr in [
                member.on.as_deref(),
                member.workflow.as_deref(),
                member.foreach.as_deref(),
                member.checkpoint_key.as_deref(),
                member.conversation.as_ref().map(|c| c.key.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                member_texts.push((m_line, expr.to_string()));
            }
            if let Some(section) = wf.prompts.get(&member.id) {
                let expanded = if let Some(ws_dir) = opts.workspace_dir {
                    expand_prompt_partials_with_home(&section.template, ws_dir, opts.marklet_home)
                        .unwrap_or_else(|_| section.template.clone())
                } else {
                    section.template.clone()
                };
                member_texts.push((section.line, expanded));
            }
            let mut reported_siblings: HashSet<String> = HashSet::new();
            for (t_line, text) in &member_texts {
                for block in tmpl_block_re.captures_iter(text) {
                    let inner = &block[1];
                    for cap in step_ref_re
                        .captures_iter(inner)
                        .chain(ctx_ref_re.captures_iter(inner))
                    {
                        let ref_id = &cap[1];
                        if ref_id != member.id
                            && group_member_ids.contains(ref_id)
                            && reported_siblings.insert(ref_id.to_string())
                        {
                            diags.push(diag(
                                *t_line,
                                DiagnosticSeverity::Error,
                                "PARALLEL_SIBLING_REFERENCE",
                                format!(
                                    "Parallel group member `{}` cannot reference sibling `{ref_id}` in the same group `{}`",
                                    member.id, sp.group
                                ),
                            ));
                        }
                    }
                }
            }
            if let Some(transform_expr) = member.transform.as_deref() {
                for cap in step_ref_re.captures_iter(transform_expr) {
                    let ref_id = &cap[1];
                    if ref_id != member.id
                        && group_member_ids.contains(ref_id)
                        && reported_siblings.insert(ref_id.to_string())
                    {
                        diags.push(diag(
                            m_line,
                            DiagnosticSeverity::Error,
                            "PARALLEL_SIBLING_REFERENCE",
                            format!(
                                "Parallel group member `{}` cannot reference sibling `{ref_id}` in the same group `{}`",
                                member.id, sp.group
                            ),
                        ));
                    }
                }
            }
        }
    }

    // Reject jumps (`next`, `on_error`, `on_limit`, `branch.cases`, `branch.rules`, `branch.default`) into non-first parallel members
    for step in &wf.steps {
        let s_line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        let mut jump_targets: Vec<&str> = Vec::new();
        if let Some(t) = step.next.as_deref() {
            jump_targets.push(t);
        }
        if let Some(t) = step.on_error.as_deref() {
            jump_targets.push(t);
        }
        if let Some(t) = step.on_limit.as_deref() {
            jump_targets.push(t);
        }
        if step.step_type == StepType::Branch {
            for t in step.cases.values() {
                jump_targets.push(t.as_str());
            }
            for rule in &step.rules {
                jump_targets.push(rule.to.as_str());
            }
            if let Some(t) = step.default_target.as_deref() {
                jump_targets.push(t);
            }
        }
        for target in jump_targets {
            if let Some(&t_idx) = step_index.get(target) {
                if let Some(span_idx) = step_parallel_span[t_idx] {
                    let sp = &parallel_spans[span_idx];
                    if t_idx > sp.start {
                        diags.push(diag(
                            s_line,
                            DiagnosticSeverity::Error,
                            "PARALLEL_GROUP_JUMP_INTO_MIDDLE",
                            format!(
                                "Step `{}` jumps into the middle of parallel group `{}` at `{target}`; jump to first member `{}` instead",
                                step.id, sp.group, wf.steps[sp.start].id
                            ),
                        ));
                    }
                }
            }
        }
    }
}

fn validate_partials_and_field_refs(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    step_index: &HashMap<String, usize>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    static WF_OUT_FIELD_RE: OnceLock<Regex> = OnceLock::new();
    static CTX_SEL_RE: OnceLock<Regex> = OnceLock::new();
    let wf_out_field_re = WF_OUT_FIELD_RE.get_or_init(|| {
        Regex::new(r"\{\{\s*steps\.([A-Za-z0-9_.-]+)\.output\.([A-Za-z0-9_-]+)").expect("regex")
    });
    let ctx_sel_re = CTX_SEL_RE
        .get_or_init(|| Regex::new(r"\{\{\s*context\.([A-Za-z0-9_.-]+)(\?)?\s*\}\}").expect("regex"));
    let mut yaml_scan_texts: Vec<(u32, String)> = Vec::new();
    for step in &wf.steps {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        for v in step.args.values().chain(step.set_state.values()) {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            yaml_scan_texts.push((line, s));
        }
        for img in &step.images {
            yaml_scan_texts.push((line, img.clone()));
        }
        for expr in [
            step.on.as_deref(),
            step.workflow.as_deref(),
            step.foreach.as_deref(),
            step.checkpoint_key.as_deref(),
            step.transform.as_deref(),
            step.conversation.as_ref().map(|c| c.key.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            yaml_scan_texts.push((line, expr.to_string()));
        }
        for rule in &step.rules {
            yaml_scan_texts.push((line, rule.when.clone()));
        }
    }
    let mut scan_texts: Vec<(u32, String)> = Vec::new();
    for (line, text) in yaml_scan_texts {
        if has_partial_syntax(&text) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "PARTIAL_NOT_ALLOWED_HERE",
                "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
            ));
        }
        scan_texts.push((line, text));
    }
    for section in wf.prompts.values() {
        if let Some(ws_dir) = opts.workspace_dir {
            match expand_prompt_partials_with_home(&section.template, ws_dir, opts.marklet_home) {
                Ok(expanded) => scan_texts.push((section.line, expanded)),
                Err(err) => {
                    diags.push(diag(
                        section.line,
                        DiagnosticSeverity::Error,
                        err.code(),
                        err.to_string(),
                    ));
                    scan_texts.push((section.line, section.template.clone()));
                }
            }
        } else {
            scan_texts.push((section.line, section.template.clone()));
        }
    }

    for (line, text) in &scan_texts {
        for caps in ctx_sel_re.captures_iter(text) {
            let raw = &caps[1];
            if step_index.contains_key(raw) {
                continue;
            }
            if let Some(base) = raw.strip_suffix(".last") {
                if !base.is_empty() && step_index.contains_key(base) {
                    continue;
                }
                let missing_id = if base.is_empty() { raw } else { base };
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_CONTEXT_STEP",
                    format!("Context selector references unknown step `{missing_id}`"),
                ));
            } else {
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_CONTEXT_STEP",
                    format!("Context selector references unknown step `{raw}`"),
                ));
            }
        }
        for caps in wf_out_field_re.captures_iter(text) {
            let ref_step_id = &caps[1];
            let ref_field = &caps[2];
            let Some(&idx) = step_index.get(ref_step_id) else {
                continue;
            };
            let target_step = &wf.steps[idx];
            if target_step.step_type == StepType::Tool && target_step.foreach.is_none() {
                if let Some(tool_schemas) = opts.tool_output_schemas {
                    for tool_name in collect_tool_step_targets(target_step) {
                        if let Some(props) = tool_schemas
                            .get(tool_name)
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            if !props.contains_key(ref_field) {
                                diags.push(diag(
                                    *line,
                                    DiagnosticSeverity::Warning,
                                    "UNKNOWN_TOOL_OUTPUT_FIELD",
                                    format!(
                                        "Referenced field `{ref_field}` is not declared in tool `{tool_name}` output_schema"
                                    ),
                                ));
                            }
                        }
                    }
                }
                continue;
            }
            if target_step.step_type != StepType::Workflow {
                continue;
            }
            if matches!(
                ref_field,
                "output" | "parsed" | "trace_id" | "status" | "workflow"
            ) {
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "LEGACY_SUBWORKFLOW_OUTPUT_PATH",
                    format!(
                        "Legacy sub-workflow path `steps.{ref_step_id}.output.{ref_field}` is removed; use `steps.{ref_step_id}.output` (or `steps.{ref_step_id}.output.<field>`) for data and `steps.{ref_step_id}.meta.{ref_field}` for metadata"
                    ),
                ));
                continue;
            }
            if let Some(contracts) = opts.workflow_contracts {
                for callee_name in collect_workflow_step_targets(target_step) {
                    if let Some(props) = contracts
                        .get(callee_name)
                        .and_then(|c| c.output_schema.as_ref())
                        .and_then(|s| s.get("properties"))
                        .and_then(|p| p.as_object())
                    {
                        if !props.contains_key(ref_field) {
                            diags.push(diag(
                                *line,
                                DiagnosticSeverity::Warning,
                                "UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD",
                                format!(
                                    "Referenced field `{ref_field}` is not declared in `{callee_name}` output_schema"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
}

fn check_schema_props_satisfy_required(
    step_id: &str,
    line: u32,
    props: &serde_json::Map<String, Value>,
    wf_required: &[&str],
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    for req in wf_required {
        if !props.contains_key(*req) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "OUTPUT_SCHEMA_MISSING_REQUIRED",
                format!(
                    "Terminal step `{step_id}` output schema misses required workflow output field `{req}`"
                ),
            ));
        }
    }
}

fn push_unverified_output_schema(
    step_id: &str,
    line: u32,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    diags.push(diag(
        line,
        DiagnosticSeverity::Warning,
        "OUTPUT_SCHEMA_UNVERIFIED",
        format!(
            "Terminal step `{step_id}` has no declared output schema to verify workflow `output_schema`"
        ),
    ));
}

fn validate_output_schema_compatibility(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    let Some(wf_schema) = &wf.output_schema else {
        return;
    };
    let wf_required: Vec<&str> = wf_schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    for (idx, step) in wf.steps.iter().enumerate() {
        let is_producing_terminal = step.terminal
            || step.next.as_deref() == Some(END_TARGET_ID)
            || step.step_type == StepType::End
            || (idx + 1 == wf.steps.len()
                && step.next.is_none()
                && step.step_type != StepType::Branch);
        if !is_producing_terminal {
            continue;
        }
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        if step.transform.is_some() && !matches!(step.step_type, StepType::End | StepType::Branch) {
            push_unverified_output_schema(&step.id, line, diags);
            continue;
        }
        match step.step_type {
            StepType::Llm => {
                if let Some(props) = step
                    .output_schema
                    .as_ref()
                    .and_then(|s| s.get("properties"))
                    .and_then(|p| p.as_object())
                {
                    check_schema_props_satisfy_required(&step.id, line, props, &wf_required, diags);
                } else {
                    push_unverified_output_schema(&step.id, line, diags);
                }
            }
            StepType::Workflow => {
                let mut verified_any = false;
                if let Some(contracts) = opts.workflow_contracts {
                    for callee_name in collect_workflow_step_targets(step) {
                        if let Some(props) = contracts
                            .get(callee_name)
                            .and_then(|c| c.output_schema.as_ref())
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            verified_any = true;
                            check_schema_props_satisfy_required(&step.id, line, props, &wf_required, diags);
                        }
                    }
                }
                if !verified_any {
                    push_unverified_output_schema(&step.id, line, diags);
                }
            }
            StepType::Tool => {
                let mut verified_any = false;
                if let Some(tool_schemas) = opts.tool_output_schemas {
                    for tool_name in collect_tool_step_targets(step) {
                        if let Some(props) = tool_schemas
                            .get(tool_name)
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            verified_any = true;
                            check_schema_props_satisfy_required(&step.id, line, props, &wf_required, diags);
                        }
                    }
                }
                if !verified_any {
                    push_unverified_output_schema(&step.id, line, diags);
                }
            }
            StepType::Input => {
                if let Some(props) = step
                    .form_schema
                    .as_ref()
                    .and_then(|s| s.get("properties"))
                    .and_then(|p| p.as_object())
                {
                    check_schema_props_satisfy_required(&step.id, line, props, &wf_required, diags);
                } else {
                    push_unverified_output_schema(&step.id, line, diags);
                }
            }
            StepType::End => {
                push_unverified_output_schema(&step.id, line, diags);
            }
            StepType::Branch => {}
        }
    }
}
