use std::collections::{HashMap, HashSet, VecDeque};

use crate::config::connections::{ConnectionConfig, ConnectionKind};
use crate::registry::builtins::{BUILTIN_WEB_FETCH, BUILTIN_WEB_SEARCH};

use super::types::{ParsedWorkflow, StepDefinition, StepType, END_TARGET_ID};
use super::validate_core::WorkflowValidationOptions;

/// Returns whether a workflow step with `citations: required` has at least one source-producing
/// tool on itself or at least one upstream source-producing step in the workflow.
pub(super) fn step_has_available_sources(
    wf: &ParsedWorkflow,
    target_step_id: &str,
    step_index: &HashMap<String, usize>,
    opts: &WorkflowValidationOptions<'_>,
) -> bool {
    let Some(&target_idx) = step_index.get(target_step_id) else {
        return false;
    };
    let mut visited_wfs = HashSet::new();
    if step_directly_produces_sources(&wf.steps[target_idx], opts, &mut visited_wfs) {
        return true;
    }

    let preds = collect_upstream_step_indices(wf, target_idx, step_index);
    for pred_idx in preds {
        if pred_idx == target_idx {
            continue;
        }
        let mut wf_guard = HashSet::new();
        if step_directly_produces_sources(&wf.steps[pred_idx], opts, &mut wf_guard) {
            return true;
        }
    }
    false
}

fn step_directly_produces_sources(
    step: &StepDefinition,
    opts: &WorkflowValidationOptions<'_>,
    visited_wfs: &mut HashSet<String>,
) -> bool {
    match step.step_type {
        StepType::Tool => {
            if let Some(t) = step.tool.as_deref() {
                if is_source_producing_tool_ref(t, opts) {
                    return true;
                }
            }
            step.cases
                .values()
                .any(|t| is_source_producing_tool_ref(t, opts))
        }
        StepType::Llm => {
            if step
                .tools
                .iter()
                .any(|t| is_source_producing_tool_ref(t, opts))
            {
                return true;
            }
            if let Some(conns) = opts.connections {
                let has_files_image = step.images.iter().any(|raw| {
                    let trimmed = raw.trim();
                    if let Some((prefix, rest)) = trimmed.split_once(':') {
                        let is_win_drive =
                            prefix.len() == 1 && prefix.bytes().all(|b| b.is_ascii_alphabetic());
                        !is_win_drive
                            && !rest.trim().is_empty()
                            && conns
                                .iter()
                                .any(|c| c.name == prefix && c.kind == ConnectionKind::Files)
                    } else {
                        false
                    }
                });
                if has_files_image {
                    return true;
                }
            }
            step.workflows
                .iter()
                .any(|w| workflow_ref_produces_sources(w, opts, visited_wfs))
        }
        StepType::Workflow => {
            let mut targets: Vec<&str> = Vec::new();
            if let Some(w) = step.workflow.as_deref() {
                targets.push(w);
            }
            for w in step.cases.values() {
                targets.push(w);
            }
            for w in step.legacy_workflow_cases.values() {
                targets.push(w);
            }
            targets
                .into_iter()
                .any(|w| workflow_ref_produces_sources(w, opts, visited_wfs))
        }
        StepType::Branch | StepType::Input | StepType::End => false,
    }
}

fn workflow_ref_produces_sources(
    wf_name: &str,
    opts: &WorkflowValidationOptions<'_>,
    visited_wfs: &mut HashSet<String>,
) -> bool {
    let trimmed = wf_name.trim();
    if trimmed.is_empty() || !visited_wfs.insert(trimmed.to_string()) {
        return false;
    }
    let Some(callee) = opts.workflow_contracts.and_then(|c| c.get(trimmed)) else {
        return false;
    };
    callee
        .steps
        .iter()
        .any(|s| step_directly_produces_sources(s, opts, visited_wfs))
}

/// Returns whether a workflow tool name or wildcard pattern can emit citation `Source` records.
pub(super) fn is_source_producing_tool_ref(
    raw_tool: &str,
    opts: &WorkflowValidationOptions<'_>,
) -> bool {
    let trimmed = raw_tool.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "*" {
        return match opts.registered_tools {
            None => true,
            Some(reg) => reg
                .iter()
                .any(|t| is_exact_source_tool(t, opts.connections)),
        };
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        if prefix.is_empty() {
            return false;
        }
        if let Some(conns) = opts.connections {
            if let Some(conn) = conns.iter().find(|c| c.name == prefix) {
                return matches!(
                    conn.kind,
                    ConnectionKind::Knowledge
                        | ConnectionKind::Sql
                        | ConnectionKind::Http
                        | ConnectionKind::Files
                );
            }
        }
        if opts
            .configured_mcp_servers
            .is_some_and(|servers| servers.contains(prefix))
            || opts
                .configured_a2a_peers
                .is_some_and(|peers| peers.contains(prefix))
        {
            return true;
        }
        let dotted = format!("{prefix}.");
        return opts.registered_tools.is_some_and(|reg| {
            reg.iter()
                .any(|t| t.starts_with(&dotted) && is_exact_source_tool(t, opts.connections))
        });
    }
    is_exact_source_tool(trimmed, opts.connections)
}

fn is_exact_source_tool(tool_name: &str, connections: Option<&[ConnectionConfig]>) -> bool {
    if tool_name == BUILTIN_WEB_FETCH || tool_name == BUILTIN_WEB_SEARCH {
        return true;
    }
    if tool_name.starts_with("builtin.") {
        return false;
    }
    if let Some((prefix, method)) = tool_name.split_once('.') {
        if let Some(conns) = connections {
            if let Some(conn) = conns.iter().find(|c| c.name == prefix) {
                return match conn.kind {
                    ConnectionKind::Knowledge => method == "search",
                    ConnectionKind::Sql => matches!(method, "query" | "adhoc_query"),
                    ConnectionKind::Files => matches!(method, "read" | "search"),
                    ConnectionKind::Http => true,
                };
            }
        }
        return matches!(
            method,
            "search" | "query" | "adhoc_query" | "read" | "fetch" | "request"
        );
    }
    false
}

fn collect_upstream_step_indices(
    wf: &ParsedWorkflow,
    target_idx: usize,
    step_index: &HashMap<String, usize>,
) -> HashSet<usize> {
    let mut reverse_adj: Vec<Vec<usize>> = vec![Vec::new(); wf.steps.len()];
    fn push_edge(
        reverse_adj: &mut [Vec<usize>],
        step_index: &HashMap<String, usize>,
        from: usize,
        to_id: &str,
    ) {
        let trimmed = to_id.trim();
        if !trimmed.is_empty() && trimmed != END_TARGET_ID {
            if let Some(&to_idx) = step_index.get(trimmed) {
                reverse_adj[to_idx].push(from);
            }
        }
    }

    for (i, step) in wf.steps.iter().enumerate() {
        if !step.terminal
            && !matches!(step.step_type, StepType::Branch | StepType::End)
            && step.next.is_none()
            && i + 1 < wf.steps.len()
        {
            reverse_adj[i + 1].push(i);
        }
        if let Some(next_id) = &step.next {
            push_edge(&mut reverse_adj, step_index, i, next_id);
        }
        if step.step_type == StepType::Branch {
            for target_id in step.cases.values() {
                push_edge(&mut reverse_adj, step_index, i, target_id);
            }
        }
        if let Some(on_error) = &step.on_error {
            push_edge(&mut reverse_adj, step_index, i, on_error);
        }
        if let Some(on_limit) = &step.on_limit {
            push_edge(&mut reverse_adj, step_index, i, on_limit);
        }
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(target_idx);
    while let Some(cur) = queue.pop_front() {
        for &prev in &reverse_adj[cur] {
            if visited.insert(prev) {
                queue.push_back(prev);
            }
        }
    }
    visited
}
