use std::collections::{HashMap, HashSet, VecDeque};

use super::inference::{
    collect_tool_step_targets, collect_workflow_step_targets, is_allowed_tool,
};
use super::types::{
    DiagnosticSeverity, ParsedWorkflow, StepDefinition, StepType, WorkflowDiagnostic,
    BRANCH_EMPTY_CASE, BRANCH_NON_EMPTY_CASE, END_TARGET_ID,
};
use super::validate_core::{diag, WorkflowValidationOptions};

/// Returns `true` when `wf` (or any transitively callable sub-workflow via `type: workflow`
/// or `llm.workflows`) can pause for the local operator via a `type: input` step or a
/// `require_approval: true` tool.
pub fn workflow_can_pause_for_operator(
    wf: &ParsedWorkflow,
    workflow_contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
) -> bool {
    let mut visited = HashSet::new();
    can_pause_recursive(wf, workflow_contracts, approval_gated_tools, &mut visited)
}

fn can_pause_recursive(
    wf: &ParsedWorkflow,
    workflow_contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
    visited: &mut HashSet<String>,
) -> bool {
    if !visited.insert(wf.name.clone()) {
        return false;
    }

    for step in &wf.steps {
        match step.step_type {
            StepType::Input => return true,
            StepType::Tool => {
                let has_dynamic_target = step
                    .tool
                    .as_deref()
                    .is_some_and(|s| s.contains("{{"))
                    || step.cases.values().any(|v| v.contains("{{"));
                if has_dynamic_target && !approval_gated_tools.is_empty() {
                    return true;
                }
                if collect_tool_step_targets(step)
                    .into_iter()
                    .any(|t| approval_gated_tools.contains(t))
                {
                    return true;
                }
            }
            StepType::Llm => {
                if approval_gated_tools
                    .iter()
                    .any(|gated| is_allowed_tool(&step.tools, gated))
                {
                    return true;
                }
                for wf_ref in &step.workflows {
                    let target = wf_ref.trim();
                    if target.is_empty() {
                        continue;
                    }
                    let Some(callee) = workflow_contracts.get(target) else {
                        return true;
                    };
                    if can_pause_recursive(callee, workflow_contracts, approval_gated_tools, visited)
                    {
                        return true;
                    }
                }
            }
            StepType::Workflow => {
                let targets = collect_workflow_step_targets(step);
                if targets.is_empty() {
                    return true;
                }
                for target in targets {
                    let Some(callee) = workflow_contracts.get(target) else {
                        return true;
                    };
                    if can_pause_recursive(callee, workflow_contracts, approval_gated_tools, visited)
                    {
                        return true;
                    }
                }
            }
            StepType::Branch | StepType::End => {}
        }
    }

    false
}

fn find_frontmatter_key_line(wf: &ParsedWorkflow, key: &str) -> u32 {
    for (idx, line) in wf.raw_markdown.lines().enumerate().skip(1) {
        if idx as u32 >= wf.frontmatter_end_line {
            break;
        }
        if !line.starts_with(' ')
            && !line.starts_with('\t')
            && line
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix(':'))
                .is_some_and(|after| after.is_empty() || after.starts_with(char::is_whitespace))
        {
            return idx as u32;
        }
    }
    2.min(wf.frontmatter_end_line.saturating_sub(1))
}

/// Validates `published: true` contract requirements and ADR-0019 Decision 5 host side-effect
/// operator-gate rules.
pub(super) fn validate_published_workflow(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    approval_gated_tools: &HashSet<String>,
    unapproved_host_tools: &HashSet<String>,
    diags: &mut Vec<WorkflowDiagnostic>,
) {
    if !wf.published {
        return;
    }

    let pub_line = find_frontmatter_key_line(wf, "published");
    let mut missing_contract = Vec::new();
    if wf
        .description
        .as_deref()
        .map(str::trim)
        .is_none_or(|d| d.is_empty())
    {
        missing_contract.push("description");
    }
    if wf.input_schema.is_none() {
        missing_contract.push("input_schema");
    }
    if wf.output_schema.is_none() {
        missing_contract.push("output_schema");
    }
    if !missing_contract.is_empty() {
        diags.push(diag(
            pub_line,
            DiagnosticSeverity::Error,
            "PUBLISHED_WORKFLOW_MISSING_CONTRACT",
            format!(
                "Published workflow `{}` must declare {}",
                wf.name,
                missing_contract.join(", ")
            ),
        ));
    }

    if wf.allowed_actors.iter().all(|a| a.trim().is_empty()) {
        diags.push(diag(
            pub_line,
            DiagnosticSeverity::Error,
            "PUBLISHED_WORKFLOW_MISSING_ACTORS",
            format!(
                "Published workflow `{}` must declare non-empty `allowed_actors`",
                wf.name
            ),
        ));
    }

    if wf.steps.is_empty() || unapproved_host_tools.is_empty() {
        return;
    }

    let empty_contracts = HashMap::new();
    let contracts = opts.workflow_contracts.unwrap_or(&empty_contracts);
    let hits = collect_unapproved_host_side_effect_hits(
        wf,
        contracts,
        approval_gated_tools,
        unapproved_host_tools,
    );
    for hit in hits {
        diags.push(diag(
            hit.line,
            DiagnosticSeverity::Warning,
            "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT",
            format!(
                "Published workflow `{}` step `{}` can reach unapproved side-effecting host tool `{}` without passing through a prior operator pause (`type: input` or `require_approval: true`)",
                wf.name, hit.step_id, hit.detail
            ),
        ));
    }
}

struct UnapprovedHostHit {
    line: u32,
    step_id: String,
    detail: String,
}

fn step_is_unconditional_operator_pause(
    step: &StepDefinition,
    approval_gated_tools: &HashSet<String>,
) -> bool {
    match step.step_type {
        StepType::Input => true,
        StepType::Tool => {
            let targets = collect_tool_step_targets(step);
            if targets.is_empty() {
                return false;
            }
            if !targets.iter().all(|t| approval_gated_tools.contains(*t)) {
                return false;
            }
            if step.tool.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) {
                return true;
            }
            step.cases.contains_key("default")
                || ((step.cases.contains_key("") || step.cases.contains_key(BRANCH_EMPTY_CASE))
                    && step.cases.contains_key(BRANCH_NON_EMPTY_CASE))
        }
        _ => false,
    }
}

fn step_on_error_requires_no_extra_check(
    step: &StepDefinition,
    approval_gated_tools: &HashSet<String>,
) -> bool {
    step.step_type == StepType::Tool
        && step
            .tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains("{{"))
            .is_some_and(|t| approval_gated_tools.contains(t))
}

fn push_target_idx(
    target: Option<&str>,
    step_index: &HashMap<&str, usize>,
    queue: &mut VecDeque<usize>,
) {
    let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if raw == END_TARGET_ID {
        return;
    }
    if let Some(&idx) = step_index.get(raw) {
        queue.push_back(idx);
    }
}

fn parallel_group_end_idx(wf: &ParsedWorkflow, start_idx: usize) -> Option<usize> {
    let step = &wf.steps[start_idx];
    if matches!(step.step_type, StepType::Branch | StepType::End) {
        return None;
    }
    let grp = step
        .parallel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let mut end = start_idx;
    while end + 1 < wf.steps.len() {
        let next_st = &wf.steps[end + 1];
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
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

fn inspect_step_unapproved_host_tools(
    wf: &ParsedWorkflow,
    step: &StepDefinition,
    contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
    unapproved_host_tools: &HashSet<String>,
    call_stack: &mut HashSet<String>,
) -> Vec<UnapprovedHostHit> {
    let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
    let mut hits = Vec::new();
    match step.step_type {
        StepType::Tool => {
            for tool_name in collect_tool_step_targets(step) {
                if unapproved_host_tools.contains(tool_name) {
                    hits.push(UnapprovedHostHit {
                        line,
                        step_id: step.id.clone(),
                        detail: tool_name.to_string(),
                    });
                }
            }
        }
        StepType::Llm => {
            let mut matched_tools: Vec<&String> = unapproved_host_tools
                .iter()
                .filter(|t| is_allowed_tool(&step.tools, t))
                .collect();
            matched_tools.sort();
            for tool_name in matched_tools {
                hits.push(UnapprovedHostHit {
                    line,
                    step_id: step.id.clone(),
                    detail: tool_name.clone(),
                });
            }
            for wf_ref in &step.workflows {
                let target = wf_ref.trim();
                if target.is_empty() {
                    continue;
                }
                if let Some(callee) = contracts.get(target)
                    && let Some(sub_detail) = callee_reaches_unapproved_host_tool(
                        callee,
                        contracts,
                        approval_gated_tools,
                        unapproved_host_tools,
                        call_stack,
                    )
                {
                    hits.push(UnapprovedHostHit {
                        line,
                        step_id: step.id.clone(),
                        detail: format!("{target} -> {sub_detail}"),
                    });
                }
            }
        }
        StepType::Workflow => {
            for target in collect_workflow_step_targets(step) {
                if let Some(callee) = contracts.get(target)
                    && let Some(sub_detail) = callee_reaches_unapproved_host_tool(
                        callee,
                        contracts,
                        approval_gated_tools,
                        unapproved_host_tools,
                        call_stack,
                    )
                {
                    hits.push(UnapprovedHostHit {
                        line,
                        step_id: step.id.clone(),
                        detail: format!("{target} -> {sub_detail}"),
                    });
                }
            }
        }
        StepType::Input | StepType::Branch | StepType::End => {}
    }
    hits
}

fn callee_reaches_unapproved_host_tool(
    callee: &ParsedWorkflow,
    contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
    unapproved_host_tools: &HashSet<String>,
    call_stack: &mut HashSet<String>,
) -> Option<String> {
    if !call_stack.insert(callee.name.clone()) {
        return None;
    }
    let hits = walk_pre_pause_cfg(
        callee,
        contracts,
        approval_gated_tools,
        unapproved_host_tools,
        call_stack,
        true,
    );
    call_stack.remove(&callee.name);
    hits.into_iter().next().map(|h| h.detail)
}

fn collect_unapproved_host_side_effect_hits(
    wf: &ParsedWorkflow,
    contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
    unapproved_host_tools: &HashSet<String>,
) -> Vec<UnapprovedHostHit> {
    let mut call_stack = HashSet::new();
    call_stack.insert(wf.name.clone());
    walk_pre_pause_cfg(
        wf,
        contracts,
        approval_gated_tools,
        unapproved_host_tools,
        &mut call_stack,
        false,
    )
}

/// Traverses reachable control-flow paths from step 0 that have NOT yet passed through
/// a prior operator pause (`type: input` or unconditional `require_approval: true` `type: tool`).
fn walk_pre_pause_cfg(
    wf: &ParsedWorkflow,
    contracts: &HashMap<String, ParsedWorkflow>,
    approval_gated_tools: &HashSet<String>,
    unapproved_host_tools: &HashSet<String>,
    call_stack: &mut HashSet<String>,
    stop_on_first: bool,
) -> Vec<UnapprovedHostHit> {
    if wf.steps.is_empty() {
        return Vec::new();
    }
    let step_index: HashMap<&str, usize> = wf
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    let mut hits = Vec::new();
    queue.push_back(0usize);

    while let Some(cursor) = queue.pop_front() {
        if cursor >= wf.steps.len() || !visited.insert(cursor) {
            continue;
        }

        if let Some(end_idx) = parallel_group_end_idx(wf, cursor) {
            for i in cursor..=end_idx {
                visited.insert(i);
                let member = &wf.steps[i];
                hits.extend(inspect_step_unapproved_host_tools(
                    wf,
                    member,
                    contracts,
                    approval_gated_tools,
                    unapproved_host_tools,
                    call_stack,
                ));
                if stop_on_first && !hits.is_empty() {
                    return hits;
                }
                if !step_on_error_requires_no_extra_check(member, approval_gated_tools) {
                    push_target_idx(member.on_error.as_deref(), &step_index, &mut queue);
                }
            }
            push_target_idx(wf.steps[cursor].on_limit.as_deref(), &step_index, &mut queue);

            let group_pauses = (cursor..=end_idx)
                .any(|i| step_is_unconditional_operator_pause(&wf.steps[i], approval_gated_tools));
            if !group_pauses && end_idx + 1 < wf.steps.len() {
                queue.push_back(end_idx + 1);
            }
            continue;
        }

        let step = &wf.steps[cursor];
        hits.extend(inspect_step_unapproved_host_tools(
            wf,
            step,
            contracts,
            approval_gated_tools,
            unapproved_host_tools,
            call_stack,
        ));
        if stop_on_first && !hits.is_empty() {
            return hits;
        }

        if step_is_unconditional_operator_pause(step, approval_gated_tools) {
            // Normal completion passes an operator pause, so downstream steps are guarded.
            if !step_on_error_requires_no_extra_check(step, approval_gated_tools) {
                push_target_idx(step.on_error.as_deref(), &step_index, &mut queue);
            }
            push_target_idx(step.on_limit.as_deref(), &step_index, &mut queue);
            continue;
        }

        match step.step_type {
            StepType::Branch => {
                if !step.rules.is_empty() {
                    for rule in &step.rules {
                        push_target_idx(Some(&rule.to), &step_index, &mut queue);
                    }
                    push_target_idx(step.default_target.as_deref(), &step_index, &mut queue);
                } else {
                    for target in step.cases.values() {
                        push_target_idx(Some(target), &step_index, &mut queue);
                    }
                }
            }
            StepType::End => {}
            _ => {
                if !step.terminal {
                    if let Some(next_id) = step.next.as_deref() {
                        push_target_idx(Some(next_id), &step_index, &mut queue);
                    } else if cursor + 1 < wf.steps.len() {
                        queue.push_back(cursor + 1);
                    }
                }
                push_target_idx(step.on_error.as_deref(), &step_index, &mut queue);
                push_target_idx(step.on_limit.as_deref(), &step_index, &mut queue);
            }
        }
    }

    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::workflow::{parse_workflow_markdown, validate_workflow_with_options};

    fn base_published_frontmatter(extra_fm: &str, steps_body: &str) -> ParsedWorkflow {
        let raw = format!(
            r#"---
name: pub_wf
published: true
{extra_fm}
steps:
{steps_body}
---
"#
        );
        parse_workflow_markdown(&raw).unwrap()
    }

    #[test]
    fn published_contract_and_allowed_actors_enforced_only_when_published() {
        let private_wf = parse_workflow_markdown(
            r#"---
name: priv_wf
steps:
  - id: s1
    type: end
---
"#,
        )
        .unwrap();
        assert!(!private_wf.published);
        let priv_diags = validate_workflow_with_options(&private_wf, &WorkflowValidationOptions::default());
        assert!(
            priv_diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
            "{priv_diags:?}"
        );

        let missing_all = base_published_frontmatter(
            "",
            "  - id: s1\n    type: end",
        );
        assert!(missing_all.published);
        let diags = validate_workflow_with_options(&missing_all, &WorkflowValidationOptions::default());
        let codes: HashSet<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains("PUBLISHED_WORKFLOW_MISSING_CONTRACT"), "{diags:?}");
        assert!(codes.contains("PUBLISHED_WORKFLOW_MISSING_ACTORS"), "{diags:?}");

        let valid_pub = base_published_frontmatter(
            r#"description: Valid published workflow
allowed_actors: ["alice"]
input_schema:
  type: object
  properties:
    q: { type: string }
output_schema:
  type: object
  properties:
    ok: { type: boolean }"#,
            "  - id: s1\n    type: end",
        );
        let ok_diags = validate_workflow_with_options(&valid_pub, &WorkflowValidationOptions::default());
        assert!(
            ok_diags.iter().all(|d| d.severity != DiagnosticSeverity::Error),
            "{ok_diags:?}"
        );
    }

    #[test]
    fn published_unapproved_host_side_effect_and_mcp_pause_analysis() {
        let approval_tools = HashSet::from(["git_push_gate".to_string()]);
        let unapproved_host = HashSet::from(["unattended_coder".to_string()]);
        let reg_tools = HashSet::from([
            "git_push_gate".to_string(),
            "unattended_coder".to_string(),
            "ro_bash".to_string(),
            "sandbox_se".to_string(),
        ]);

        let private_coder = parse_workflow_markdown(
            r#"---
name: private_coder
steps:
  - id: code
    type: tool
    tool: unattended_coder
---
"#,
        )
        .unwrap();
        let gated_sub = parse_workflow_markdown(
            r#"---
name: gated_sub
steps:
  - id: ask
    type: input
    form_schema:
      type: object
      properties:
        ok: { type: boolean }
  - id: code
    type: tool
    tool: unattended_coder
---
"#,
        )
        .unwrap();
        let contracts = HashMap::from([
            ("private_coder".to_string(), private_coder.clone()),
            ("gated_sub".to_string(), gated_sub),
        ]);
        let avail = HashSet::from(["private_coder".to_string(), "gated_sub".to_string()]);

        let opts = WorkflowValidationOptions {
            registered_tools: Some(&reg_tools),
            approval_gated_tools: Some(&approval_tools),
            unapproved_host_side_effect_tools: Some(&unapproved_host),
            available_workflows: Some(&avail),
            workflow_contracts: Some(&contracts),
            ..Default::default()
        };

        // 0. Private workflow calling unattended_coder emits no PUBLISHED_* warning
        let priv_diags = validate_workflow_with_options(&private_coder, &opts);
        assert!(
            !priv_diags
                .iter()
                .any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{priv_diags:?}"
        );

        let contract_header = r#"description: Test published
allowed_actors: ["alice"]
input_schema:
  type: object
output_schema:
  type: object"#;

        // 1. Direct unapproved host tool -> warning
        let direct_bad = base_published_frontmatter(
            contract_header,
            "  - id: run\n    type: tool\n    tool: unattended_coder",
        );
        let d1 = validate_workflow_with_options(&direct_bad, &opts);
        assert!(
            d1.iter().any(|d| {
                d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"
                    && d.severity == DiagnosticSeverity::Warning
            }),
            "{d1:?}"
        );
        assert!(!workflow_can_pause_for_operator(&direct_bad, &contracts, &approval_tools));

        // 2. Transitive subworkflow without prior pause -> warning
        let sub_bad = base_published_frontmatter(
            contract_header,
            "  - id: sub\n    type: workflow\n    workflow: private_coder",
        );
        let d2 = validate_workflow_with_options(&sub_bad, &opts);
        assert!(
            d2.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d2:?}"
        );

        // 3. Prior type:input step before private_coder -> NO warning, and can_pause = true
        let input_gated = base_published_frontmatter(
            contract_header,
            r#"  - id: confirm
    type: input
    form_schema:
      type: object
      properties:
        go: { type: boolean }
  - id: sub
    type: workflow
    workflow: private_coder"#,
        );
        let d3 = validate_workflow_with_options(&input_gated, &opts);
        assert!(
            !d3.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d3:?}"
        );
        assert!(workflow_can_pause_for_operator(&input_gated, &contracts, &approval_tools));

        // 4. Prior require_approval tool before private_coder -> NO warning, and can_pause = true
        let tool_gated = base_published_frontmatter(
            contract_header,
            "  - id: gate\n    type: tool\n    tool: git_push_gate\n  - id: sub\n    type: workflow\n    workflow: private_coder",
        );
        let d4 = validate_workflow_with_options(&tool_gated, &opts);
        assert!(
            !d4.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d4:?}"
        );
        assert!(workflow_can_pause_for_operator(&tool_gated, &contracts, &approval_tools));

        // 5. Callee gated internally -> NO warning, and can_pause = true transitively
        let sub_gated = base_published_frontmatter(
            contract_header,
            "  - id: sub\n    type: workflow\n    workflow: gated_sub",
        );
        let d5 = validate_workflow_with_options(&sub_gated, &opts);
        assert!(
            !d5.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d5:?}"
        );
        assert!(workflow_can_pause_for_operator(&sub_gated, &contracts, &approval_tools));

        // 6. Branch bypassing gate onto unattended_coder -> warning
        let branch_bypass = base_published_frontmatter(
            contract_header,
            r#"  - id: route
    type: branch
    rules:
      - when: "input.fast"
        to: code
    default: gate
  - id: gate
    type: input
    form_schema:
      type: object
      properties:
        ok: { type: boolean }
  - id: code
    type: tool
    tool: unattended_coder
    terminal: true"#,
        );
        let d6 = validate_workflow_with_options(&branch_bypass, &opts);
        assert!(
            d6.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d6:?}"
        );

        // 7. Read-only bash and sandbox TS tool without host side effects -> NO warning, pause-free
        let readonly_pub = base_published_frontmatter(
            contract_header,
            "  - id: ro\n    type: tool\n    tool: ro_bash\n  - id: sb\n    type: tool\n    tool: sandbox_se",
        );
        let d7 = validate_workflow_with_options(&readonly_pub, &opts);
        assert!(
            !d7.iter().any(|d| d.code == "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT"),
            "{d7:?}"
        );
        assert!(!workflow_can_pause_for_operator(&readonly_pub, &contracts, &approval_tools));
    }
}
