use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::config::actors::Actor;
use crate::config::connections::load_connections_yaml;
use crate::config::models::ModelKind;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{parse_tools_yaml, ToolType, TsRuntime};
use crate::config::workflow::{
    extract_workflow_call_targets, parse_workflow_markdown, resolve_builtin_workflow,
    ParsedWorkflow, StepDefinition, StepType, BUILTIN_EVOLVE_WORKFLOW_NAME,
    BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME,
};
use crate::evolution::{
    apply_candidate_changes, approve_candidate_escalation, collect_workspace_mutable_files,
    detect_candidate_escalations, discard_candidate, get_candidate, get_revision,
    is_mutable_rel_path, list_revisions, normalize_rel_path, promote_candidate,
    read_candidate_file, stage_candidate, stage_revert_candidate, verify_candidate,
    CandidateDetail, CandidateStatus, RevertMode, RevisionKind, VerifyCandidateOptions,
};
use crate::registry::bash::{truncate_chars, validate_tool_args, ToolExecOutcome};
use crate::registry::builtins::{
    builtin_tool_defs, dispatch_desktop_notification, BUILTIN_APPROVAL, BUILTIN_EVOLVE,
};
use crate::registry::ts_modules::{resolve_sandbox_bundle, TsEntry};
use crate::registry::{ToolDetailedResult, ToolRegistry, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::{RunListFilter, TursoStore, WorkspaceRecord};

use super::super::approval::{ApprovalBroker, ACTIVE_RUN_EVENTS_TX};
use super::super::events::{
    ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunEvent, RunOrigin, RunRecord,
    RunRecoveryEvent, RunStatus, StepExecutionRecord, ToolCallTrace,
};
use super::budget_and_input::{
    apply_input_defaults, current_eval_sandbox, current_evolve_dispatcher, current_lease_meta,
    current_test_sandbox, validate_run_input, EvolveDispatchRequest, EvolveDispatcher,
    EvolveRevertDispatchRequest, ExecuteRunParams, RunExecutionOptions,
    WorkspaceQueryDispatchRequest,
};
use super::orchestrator::execute_workflow_run_with_options;

pub const CANDIDATE_INSPECT: &str = "candidate.inspect";
pub const CANDIDATE_READ_FILE: &str = "candidate.read_file";
pub const CANDIDATE_APPLY_CHANGES: &str = "candidate.apply_changes";
pub const CANDIDATE_APPROVE_ESCALATION: &str = "candidate.approve_escalation";
pub const CANDIDATE_VERIFY: &str = "candidate.verify";
pub const CANDIDATE_PROMOTE: &str = "candidate.promote";
pub const CANDIDATE_DISCARD: &str = "candidate.discard";
pub const CANDIDATE_WORKSPACE_CATALOG: &str = "candidate.workspace_catalog";
pub const CANDIDATE_WORKSPACE_SEARCH: &str = "candidate.workspace_search";
pub const CANDIDATE_WORKSPACE_READ: &str = "candidate.workspace_read";

pub(super) const FORBIDDEN_CANDIDATE_PRIMITIVE_ERR: &str =
    "forbidden_builtin_primitive: candidate.* tools are restricted to built-in system workflows";
pub(super) const FORBIDDEN_BUILTIN_EVOLVE_ERR: &str =
    "forbidden_builtin_evolve: `builtin.evolve` cannot be called from built-in system workflows";
pub(super) const FORBIDDEN_BUILTIN_APPROVAL_ERR: &str =
    "forbidden_builtin_approval: `builtin.approval` cannot be called from built-in system workflows";

pub(super) fn is_candidate_primitive(name: &str) -> bool {
    name.trim().starts_with("candidate.")
}

pub(super) fn step_references_candidate_primitives(step: &StepDefinition) -> bool {
    if step
        .tool
        .as_deref()
        .is_some_and(is_candidate_primitive)
    {
        return true;
    }
    if step.cases.values().any(|v| is_candidate_primitive(v)) {
        return true;
    }
    step.tools.iter().any(|t| is_candidate_primitive(t))
}

pub(super) fn workflow_references_candidate_primitives(wf: &ParsedWorkflow) -> bool {
    wf.steps.iter().any(step_references_candidate_primitives)
}

pub(super) fn candidate_tool_defs() -> Vec<UnifiedToolInfo> {
    vec![
        UnifiedToolInfo {
            name: CANDIDATE_INSPECT.to_string(),
            display_name: Some("Candidate Inspect".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Inspect target workflow, referenced scripts/tools/prompts/tests/evals, reverse callers, and optional seed run/feedback/knowledge-gap context inside an isolated Candidate.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "target_workflow"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "requirement": { "type": "string" },
                    "seed_run_id": { "type": "string" },
                    "feedback_id": { "type": "string" },
                    "gap_query": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_READ_FILE.to_string(),
            display_name: Some("Candidate Read File".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read a mutable file from an isolated Candidate staging directory.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "path"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "path": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 10_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_APPLY_CHANGES.to_string(),
            display_name: Some("Candidate Apply Changes".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Write and/or delete mutable files in an isolated Candidate and check privilege escalations.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "files_to_write": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["path", "content"],
                            "properties": {
                                "path": { "type": "string" },
                                "content": { "type": "string" }
                            }
                        }
                    },
                    "files_to_delete": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_APPROVE_ESCALATION.to_string(),
            display_name: Some("Candidate Approve Privilege Escalation".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Operator Approval Gate required before L3 trial execution when a Candidate expands host, bash, secret env, sandbox network, or approval-gate privileges.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "fingerprint"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "fingerprint": { "type": "string" },
                    "escalations": { "type": "array" }
                }
            }),
            output_schema: None,
            require_approval: true,
            side_effect: true,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 32_768,
        },
        UnifiedToolInfo {
            name: CANDIDATE_VERIFY.to_string(),
            display_name: Some("Candidate Verify (L1+L2+L3)".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Run three-layer verification (L1 static/call-graph, L2 tests/evals, L3 EvalSandbox trial) on a Candidate.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "seed_run_id": { "type": "string" },
                    "sample_input_json": {},
                    "trial_input_json": {}
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 180_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_PROMOTE.to_string(),
            display_name: Some("Candidate Promote to Live Workspace".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Operator Approval Gate required before atomically promoting a verified Candidate to the live workspace and recording a Revision.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "summary": { "type": "string" },
                    "diffs": { "type": "array" },
                    "verification": { "type": "object" },
                    "unexecuted_side_effect_scripts": { "type": "array" }
                }
            }),
            output_schema: None,
            require_approval: true,
            side_effect: true,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_DISCARD.to_string(),
            display_name: Some("Candidate Discard".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Discard an isolated Candidate staging directory when the evolution task is cancelled or no changes are required.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "reason": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 15_000,
            max_output_chars: 16_384,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_CATALOG.to_string(),
            display_name: Some("Workspace Read-Only Catalog".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only catalog of workspace workflows, tools, scripts, prompts, tests/evals, call relationships, and optional run/workflow focus.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "seed_run_id": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 20_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_SEARCH.to_string(),
            display_name: Some("Workspace Read-Only Search".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only case-insensitive search across workflows, inline/config tools (`config/tools*.yaml`), scripts, and prompts.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "scope": {
                        "type": "string",
                        "enum": ["all", "workflows", "tools", "scripts", "prompts"]
                    },
                    "max_matches": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100
                    }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 15_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_READ.to_string(),
            display_name: Some("Workspace Read-Only File & Tool Reader".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only targeted reader for workspace workflow files, scripts, prompts, line ranges, or specific tool definitions in `config/tools*.yaml`.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "tool_name": { "type": "string" },
                    "workflow_name": { "type": "string" },
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 10_000,
            max_output_chars: 65_536,
        },
    ]
}

pub(super) fn candidate_tool_info(name: &str) -> Option<UnifiedToolInfo> {
    let trimmed = name.trim();
    candidate_tool_defs()
        .into_iter()
        .find(|info| info.name == trimmed)
}

pub(super) async fn execute_candidate_tool(
    params: &ExecuteRunParams,
    _run: &RunRecord,
    tool_name: &str,
    args: &Value,
) -> ToolDetailedResult {
    let t0 = Instant::now();
    if !params.workflow.is_builtin {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(
                FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string(),
            ),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let Some(info) = candidate_tool_info(tool_name) else {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(format!(
                "unknown_candidate_primitive: unknown candidate primitive `{tool_name}`"
            )),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    };

    if let Err(err) = validate_tool_args(&info.parameters, args) {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(err),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let res = match info.name.as_str() {
        CANDIDATE_INSPECT => exec_candidate_inspect(params, args).await,
        CANDIDATE_READ_FILE => exec_candidate_read_file(params, args).await,
        CANDIDATE_APPLY_CHANGES => exec_candidate_apply_changes(params, args).await,
        CANDIDATE_APPROVE_ESCALATION => exec_candidate_approve_escalation(params, args).await,
        CANDIDATE_VERIFY => exec_candidate_verify(params, args).await,
        CANDIDATE_PROMOTE => exec_candidate_promote(params, args).await,
        CANDIDATE_DISCARD => exec_candidate_discard(params, args).await,
        CANDIDATE_WORKSPACE_CATALOG => exec_candidate_workspace_catalog(params, args).await,
        CANDIDATE_WORKSPACE_SEARCH => exec_candidate_workspace_search(params, args).await,
        CANDIDATE_WORKSPACE_READ => exec_candidate_workspace_read(params, args).await,
        _ => Err(format!("unknown_candidate_primitive: `{tool_name}`")),
    };

    let outcome = match res {
        Ok(val) => {
            let redacted = params.redactor.redact_json(&val);
            let serialized =
                serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| redacted.to_string());
            ToolExecOutcome::Success(serialized)
        }
        Err(err) => ToolExecOutcome::ValidationError(params.redactor.redact_str(&err)),
    };

    ToolDetailedResult {
        outcome,
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
        sql_trace: None,
    }
}

pub(super) fn non_empty_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn parse_string_list(val: Option<&Value>) -> Vec<String> {
    let Some(v) = val else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match v {
        Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    for part in s.split([',', '，']) {
                        let t = part.trim();
                        if !t.is_empty() {
                            out.push(t.to_string());
                        }
                    }
                }
            }
        }
        Value::String(s) => {
            for part in s.split([',', '，']) {
                let t = part.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
            }
        }
        _ => {}
    }
    out
}

fn required_str<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    non_empty_str(val, key)
        .ok_or_else(|| format!("invalid_args: `{key}` must be a non-empty string"))
}

fn enforce_run_candidate_scope(params: &ExecuteRunParams, candidate_id: &str) -> Result<(), String> {
    if let Some(expected) = params
        .input
        .get("candidate_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if expected != candidate_id {
            return Err(format!(
                "candidate_scope_mismatch: expected candidate `{expected}`, got `{candidate_id}`"
            ));
        }
    }
    Ok(())
}

fn candidate_staging_dir(marklet_home: &Path, workspace_id: &str, candidate_id: &str) -> std::path::PathBuf {
    marklet_home
        .join("candidates")
        .join(workspace_id)
        .join(candidate_id)
}

fn collect_partial_includes(raw: &str, out: &mut BTreeSet<String>) {
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            break;
        };
        let inner = after_open[..end].trim();
        if let Some(partial) = inner.strip_prefix('>') {
            let clean = partial.trim().trim_end_matches(".md");
            if !clean.is_empty() {
                out.insert(clean.to_string());
            }
        }
        rest = &after_open[end + 2..];
    }
}

fn find_target_workflow_entry<'a>(
    mutable_files: &'a BTreeMap<String, String>,
    target_workflow: &str,
) -> Option<(&'a str, &'a str, Option<ParsedWorkflow>)> {
    let clean = target_workflow.trim().trim_end_matches(".md");
    let direct_path = format!("workflows/{clean}.md");
    if let Some((path, content)) = mutable_files.get_key_value(&direct_path) {
        let parsed = parse_workflow_markdown(content).ok();
        return Some((path.as_str(), content.as_str(), parsed));
    }
    for (path, content) in mutable_files {
        if !path.starts_with("workflows/") || !path.ends_with(".md") {
            continue;
        }
        if let Ok(parsed) = parse_workflow_markdown(content) {
            if parsed.name == target_workflow || parsed.name == clean {
                return Some((path.as_str(), content.as_str(), Some(parsed)));
            }
        }
    }
    None
}

fn collect_workflow_referenced_tools(
    parsed: &ParsedWorkflow,
    referenced_tool_names: &mut BTreeSet<String>,
) {
    for step in &parsed.steps {
        if let Some(t) = step.tool.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            referenced_tool_names.insert(t.to_string());
        }
        for v in step.cases.values() {
            let t = v.trim();
            if !t.is_empty() && !t.contains("{{") && step.step_type == StepType::Tool {
                referenced_tool_names.insert(t.to_string());
            }
        }
        for t in &step.tools {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                referenced_tool_names.insert(trimmed.to_string());
            }
        }
    }
}

async fn exec_candidate_inspect(params: &ExecuteRunParams, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let target_workflow = required_str(args, "target_workflow")?;
    let marklet_home = params.resolver.marklet_home();

    let candidate = get_candidate(&params.store, marklet_home, &params.workspace.id, candidate_id).await?;
    let staging_dir = candidate_staging_dir(marklet_home, &params.workspace.id, candidate_id);
    let inspect_root = if staging_dir.is_dir() {
        staging_dir.as_path()
    } else {
        Path::new(&params.workspace.path)
    };
    let mutable_files = collect_workspace_mutable_files(inspect_root)?;

    let target_entry = find_target_workflow_entry(&mutable_files, target_workflow);
    let target_path = target_entry
        .as_ref()
        .map(|(p, _, _)| (*p).to_string());
    let target_stem = target_path
        .as_deref()
        .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
        .unwrap_or_else(|| target_workflow.trim().trim_end_matches(".md"))
        .to_string();

    let mut referenced_tool_names = BTreeSet::new();
    let mut referenced_partials = BTreeSet::new();
    let mut target_parse_errors = Vec::new();
    let mut target_content: Option<String> = None;
    let mut callee_workflows: BTreeMap<String, String> = BTreeMap::new();
    let mut inspected_workflow_identities: Vec<(String, String)> = vec![(
        target_stem.clone(),
        target_workflow.trim().trim_end_matches(".md").to_string(),
    )];
    let mut visited_wf_paths: BTreeSet<String> = BTreeSet::new();
    let mut bfs_queue: VecDeque<String> = VecDeque::new();

    if let Some((t_path, content, parsed_opt)) = target_entry {
        visited_wf_paths.insert(t_path.to_string());
        target_content = Some(content.to_string());
        collect_partial_includes(content, &mut referenced_partials);
        match parsed_opt {
            Some(parsed) => {
                if !parsed.name.trim().is_empty() {
                    inspected_workflow_identities.push((target_stem.clone(), parsed.name.clone()));
                }
                collect_workflow_referenced_tools(&parsed, &mut referenced_tool_names);
                for callee_ref in extract_workflow_call_targets(&parsed) {
                    bfs_queue.push_back(callee_ref);
                }
            }
            None => {
                if let Err(diags) = parse_workflow_markdown(content) {
                    target_parse_errors = diags
                        .into_iter()
                        .map(|d| format!("line {}: [{}] {}", d.line + 1, d.code, d.message))
                        .collect();
                }
            }
        }
    }

    while let Some(callee_ref) = bfs_queue.pop_front() {
        let Some((c_path, c_content, c_parsed_opt)) =
            find_target_workflow_entry(&mutable_files, &callee_ref)
        else {
            continue;
        };
        if !visited_wf_paths.insert(c_path.to_string()) {
            continue;
        }
        callee_workflows.insert(c_path.to_string(), c_content.to_string());
        collect_partial_includes(c_content, &mut referenced_partials);
        let c_stem = Path::new(c_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if let Some(c_parsed) = c_parsed_opt {
            let c_name = if c_parsed.name.trim().is_empty() {
                c_stem.clone()
            } else {
                c_parsed.name.clone()
            };
            inspected_workflow_identities.push((c_stem, c_name));
            collect_workflow_referenced_tools(&c_parsed, &mut referenced_tool_names);
            for next_callee in extract_workflow_call_targets(&c_parsed) {
                bfs_queue.push_back(next_callee);
            }
        } else if !c_stem.is_empty() {
            inspected_workflow_identities.push((c_stem.clone(), c_stem));
        }
    }

    const MAX_INLINE_TOOLS_YAML_CHARS: usize = 24_000;
    let mut tool_yaml_files = BTreeMap::new();
    let mut omitted_large_tools_yaml_files = BTreeMap::new();
    let mut referenced_scripts = BTreeMap::new();
    let mut all_tool_configs = Vec::new();
    for (path, content) in &mutable_files {
        if path == "config/tools.yaml" || (path.starts_with("config/tools/") && path.ends_with(".yaml")) {
            let char_count = content.chars().count();
            let parsed_tf = parse_tools_yaml(content, path).ok();
            if char_count <= MAX_INLINE_TOOLS_YAML_CHARS {
                tool_yaml_files.insert(path.clone(), content.clone());
            } else {
                let tool_count = parsed_tf.as_ref().map(|tf| tf.tools.len()).unwrap_or(0);
                let mcp_servers: Vec<String> = parsed_tf
                    .as_ref()
                    .map(|tf| tf.mcp_servers.iter().map(|m| m.name.clone()).collect())
                    .unwrap_or_default();
                let sandbox_allowed_hosts: Vec<String> = parsed_tf
                    .as_ref()
                    .map(|tf| tf.sandbox_network.allowed_hosts.clone())
                    .unwrap_or_default();
                omitted_large_tools_yaml_files.insert(
                    path.clone(),
                    json!({
                        "chars": char_count,
                        "tool_count": tool_count,
                        "mcp_servers": mcp_servers,
                        "sandbox_allowed_hosts": sandbox_allowed_hosts,
                        "note": "Omitted from inline context because file exceeds inline size cap; referenced tool definitions appear in `referenced_tools`. Add new tools in modular `config/tools/<name>.yaml` files or read targeted files via `candidate.read_file`."
                    }),
                );
            }
            if let Some(tf) = parsed_tf {
                for t in tf.tools {
                    all_tool_configs.push(t);
                }
            }
        }
    }

    let mut referenced_tools = Vec::new();
    for tc in &all_tool_configs {
        let is_ref = referenced_tool_names.iter().any(|pat| {
            pat == "*"
                || pat == &tc.name
                || pat
                    .strip_suffix(".*")
                    .is_some_and(|prefix| tc.name.starts_with(&format!("{prefix}.")))
        });
        let include_tool = is_ref || !target_parse_errors.is_empty() || referenced_tool_names.is_empty();
        if include_tool {
            referenced_tools.push(tc.clone());
        }
        if let Some(script_rel) = tc.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = script_rel.replace('\\', "/").trim_start_matches("./").to_string();
            let candidates = [normalized.clone(), format!("scripts/{normalized}")];
            for key in candidates {
                if let Some(script_body) = mutable_files.get(&key) {
                    if include_tool {
                        referenced_scripts.insert(key.clone(), script_body.clone());
                        if tc.tool_type == ToolType::Ts
                            && tc.runtime.unwrap_or_default() == TsRuntime::Sandbox
                            && let Ok(bundle) = resolve_sandbox_bundle(
                                &tc.name,
                                inspect_root,
                                TsEntry::Script { rel_path: &key },
                            )
                        {
                            for mod_id in bundle.modules.keys() {
                                if let Some(mod_body) = mutable_files.get(mod_id) {
                                    referenced_scripts.insert(mod_id.clone(), mod_body.clone());
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
    }

    let mut prompt_files = BTreeMap::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("prompts/") || !path.ends_with(".md") {
            continue;
        }
        let stem = path
            .strip_prefix("prompts/")
            .unwrap_or(path)
            .trim_end_matches(".md");
        if referenced_partials.is_empty() || referenced_partials.contains(stem) {
            prompt_files.insert(path.clone(), content.clone());
        }
    }

    let mut test_and_eval_files = BTreeMap::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("workflows/")
            || (!path.ends_with(".test.yaml") && !path.ends_with(".eval.yaml"))
        {
            continue;
        }
        let matches_any = inspected_workflow_identities.iter().any(|(stem, wf_name)| {
            (!stem.is_empty()
                && (path == &format!("workflows/{stem}.test.yaml")
                    || path == &format!("workflows/{stem}.eval.yaml")))
                || (!wf_name.is_empty() && content.contains(wf_name))
        });
        if matches_any {
            test_and_eval_files.insert(path.clone(), content.clone());
        }
    }

    let mut reverse_callers = Vec::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("workflows/") || !path.ends_with(".md") {
            continue;
        }
        if target_path.as_deref() == Some(path.as_str()) {
            continue;
        }
        if let Ok(other_wf) = parse_workflow_markdown(content) {
            let targets = extract_workflow_call_targets(&other_wf);
            if targets
                .iter()
                .any(|t| t == target_workflow || t == &target_stem)
            {
                reverse_callers.push(json!({
                    "workflow": other_wf.name,
                    "path": path,
                    "calls": targets,
                }));
            }
        }
    }

    let ws_path = Path::new(&params.workspace.path);
    let connections_summary: Vec<Value> = load_connections_yaml(ws_path)
        .map(|cf| {
            cf.connections
                .into_iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "kind": c.kind.as_str(),
                        "access": format!("{:?}", c.access).to_ascii_lowercase(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let seed_run_ctx = if let Some(seed_id) = non_empty_str(args, "seed_run_id") {
        if let Ok(Some(det)) = params.store.get_run_detail(seed_id).await {
            Some(summarize_run_with_children(&params.store, &det).await)
        } else {
            None
        }
    } else {
        None
    };

    let feedback_ctx = if let Some(fb_id) = non_empty_str(args, "feedback_id") {
        let found = params
            .store
            .list_feedback(&params.workspace.id, None, None, false, 500)
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|f| f.id == fb_id));
        if let Some(fb) = found {
            let fb_run = if non_empty_str(args, "seed_run_id").is_none() {
                if let Ok(Some(det)) = params.store.get_run_detail(&fb.run_id).await {
                    Some(summarize_run_with_children(&params.store, &det).await)
                } else {
                    None
                }
            } else {
                None
            };
            Some(json!({
                "feedback": fb,
                "run": fb_run,
            }))
        } else {
            None
        }
    } else {
        None
    };

    let gap_ctx = if let Some(gq) = non_empty_str(args, "gap_query") {
        let q_lower = gq.to_ascii_lowercase();
        let matched = params
            .store
            .aggregate_knowledge_gaps(&params.workspace.id, 30)
            .await
            .ok()
            .map(|(groups, _)| {
                groups
                    .into_iter()
                    .filter(|g| {
                        g.group_key.to_ascii_lowercase().contains(&q_lower)
                            || g.sample_question.to_ascii_lowercase().contains(&q_lower)
                    })
                    .take(5)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(json!({
            "query": gq,
            "matching_gaps": matched,
        }))
    } else {
        None
    };

    Ok(json!({
        "candidate_id": candidate.candidate_id,
        "target_workflow": target_workflow,
        "target_path": target_path,
        "target_content": target_content,
        "target_parse_errors": target_parse_errors,
        "callee_workflows": callee_workflows,
        "tools_yaml_files": tool_yaml_files,
        "omitted_large_tools_yaml_files": omitted_large_tools_yaml_files,
        "referenced_tools": referenced_tools,
        "referenced_scripts": referenced_scripts,
        "prompt_files": prompt_files,
        "test_and_eval_files": test_and_eval_files,
        "reverse_callers": reverse_callers,
        "mutable_file_paths": mutable_files.keys().cloned().collect::<Vec<_>>(),
        "readonly_context": {
            "models": params.models.keys().cloned().collect::<Vec<_>>(),
            "connections": connections_summary,
        },
        "seed_run": seed_run_ctx,
        "feedback": feedback_ctx,
        "knowledge_gap": gap_ctx,
    }))
}

fn summarize_steps(steps: &[crate::engine::events::StepExecutionRecord]) -> Vec<Value> {
    steps
        .iter()
        .map(|s| {
            let tool_calls: Vec<Value> = s
                .tool_calls
                .iter()
                .map(|tc| {
                    json!({
                        "tool_name": tc.tool_name,
                        "status": tc.status,
                        "output_summary": truncate_chars(&tc.output_summary, 500),
                        "child_trace_id": tc.child_trace_id,
                    })
                })
                .collect();
            json!({
                "step_id": s.step_id,
                "step_type": s.step_type,
                "status": s.status.as_str(),
                "error": s.error,
                "output_text": truncate_chars(&s.output_text, 1500),
                "tool_calls": tool_calls,
            })
        })
        .collect()
}

async fn summarize_run_with_children(
    store: &TursoStore,
    det: &crate::engine::events::RunDetail,
) -> Value {
    let descendants = store
        .list_descendant_runs(&det.run.trace_id)
        .await
        .unwrap_or_default();
    let child_runs: Vec<Value> = descendants
        .into_iter()
        .map(|(child, child_steps)| {
            json!({
                "trace_id": child.trace_id,
                "parent_trace_id": child.parent_trace_id,
                "workflow_name": child.workflow_name,
                "status": child.status.as_str(),
                "error": child.error,
                "input_json": child.input_json,
                "final_output": child.final_output.as_deref().map(|s| truncate_chars(s, 2000)),
                "steps": summarize_steps(&child_steps),
            })
        })
        .collect();

    json!({
        "trace_id": det.run.trace_id,
        "workflow_name": det.run.workflow_name,
        "status": det.run.status.as_str(),
        "error": det.run.error,
        "input_json": det.run.input_json,
        "final_output": det.run.final_output.as_deref().map(|s| truncate_chars(s, 2000)),
        "steps": summarize_steps(&det.steps),
        "child_runs": child_runs,
    })
}

async fn exec_candidate_read_file(params: &ExecuteRunParams, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let path = required_str(args, "path")?;
    let content = read_candidate_file(
        &params.store,
        params.resolver.marklet_home(),
        &params.workspace.id,
        candidate_id,
        path,
    )
    .await?;
    Ok(json!({
        "path": path,
        "content": content,
    }))
}

async fn exec_candidate_apply_changes(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let summary_arg = non_empty_str(args, "summary").map(str::to_string);

    let mut files_to_write = BTreeMap::new();
    if let Some(raw_writes) = args.get("files_to_write") {
        match raw_writes {
            Value::Array(items) => {
                for item in items {
                    let path = item
                        .get("path")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "invalid_args: each item in `files_to_write` must have non-empty `path`"
                                .to_string()
                        })?;
                    let content = item
                        .get("content")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            format!(
                                "invalid_args: `files_to_write` entry `{path}` must have string `content`"
                            )
                        })?;
                    files_to_write.insert(path.to_string(), content.to_string());
                }
            }
            Value::Object(map) => {
                for (path, val) in map {
                    let trimmed = path.trim();
                    if trimmed.is_empty() {
                        return Err(
                            "invalid_args: `files_to_write` map keys cannot be empty".to_string()
                        );
                    }
                    let content = val.as_str().ok_or_else(|| {
                        format!(
                            "invalid_args: `files_to_write.{trimmed}` value must be a string"
                        )
                    })?;
                    files_to_write.insert(trimmed.to_string(), content.to_string());
                }
            }
            Value::Null => {}
            _ => {
                return Err(
                    "invalid_args: `files_to_write` must be an array of {path, content}"
                        .to_string(),
                );
            }
        }
    }

    let mut files_to_delete = Vec::new();
    if let Some(raw_deletes) = args.get("files_to_delete") {
        match raw_deletes {
            Value::Array(items) => {
                for item in items {
                    let p = item
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "invalid_args: `files_to_delete` entries must be non-empty strings"
                                .to_string()
                        })?;
                    files_to_delete.push(p.to_string());
                }
            }
            Value::Null => {}
            _ => {
                return Err("invalid_args: `files_to_delete` must be an array of strings".to_string());
            }
        }
    }

    let marklet_home = params.resolver.marklet_home();
    let detail = apply_candidate_changes(
        &params.store,
        marklet_home,
        &params.workspace.id,
        candidate_id,
        &files_to_write,
        &files_to_delete,
    )
    .await?;
    if detail.diffs.is_empty() {
        return Err(
            "no_effective_changes: candidate has zero file differences against live workspace; modify at least one mutable file or set `action` to `\"cancel\"` if no change is needed"
                .to_string(),
        );
    }
    let escalation = detect_candidate_escalations(
        &params.store,
        marklet_home,
        &params.workspace.id,
        candidate_id,
    )
    .await?;

    let already_approved = !escalation.items.is_empty()
        && detail.approved_escalation_fingerprint.as_deref()
            == Some(escalation.fingerprint.as_str());
    let needs_escalation_approval = !escalation.items.is_empty() && !already_approved;
    let effective_summary = summary_arg.unwrap_or_else(|| detail.summary.clone());

    Ok(json!({
        "candidate_id": detail.candidate_id,
        "summary": effective_summary,
        "diffs": detail.diffs,
        "escalation": escalation,
        "needs_escalation_approval": needs_escalation_approval,
    }))
}

async fn exec_candidate_approve_escalation(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let fingerprint = required_str(args, "fingerprint")?;
    let detail = approve_candidate_escalation(
        &params.store,
        params.resolver.marklet_home(),
        &params.workspace.id,
        candidate_id,
        fingerprint,
    )
    .await?;
    Ok(json!({
        "approved": true,
        "candidate_id": detail.candidate_id,
        "fingerprint": fingerprint,
        "status": detail.status,
    }))
}

fn parse_optional_trial_input(raw: Option<&Value>, strict: bool) -> Result<Option<Value>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    match val {
        Value::Null => Ok(None),
        Value::Object(_) => Ok(Some(val.clone())),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(parsed) if parsed.is_object() => Ok(Some(parsed)),
                Ok(_) if strict => Err(
                    "invalid_sample_input: sample_input_json must parse to a JSON object"
                        .to_string(),
                ),
                Err(e) if strict => Err(format!(
                    "invalid_sample_input: sample_input_json is not valid JSON: {e}"
                )),
                _ => Ok(None),
            }
        }
        _ if strict => Err(
            "invalid_sample_input: sample_input_json must be a JSON object".to_string(),
        ),
        _ => Ok(None),
    }
}

async fn exec_candidate_verify(params: &ExecuteRunParams, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let seed_run_id = non_empty_str(args, "seed_run_id").map(str::to_string);

    let sample_input = parse_optional_trial_input(args.get("sample_input_json"), true)?;
    let trial_input = if sample_input.is_some() {
        sample_input
    } else {
        parse_optional_trial_input(args.get("trial_input_json"), false)?
    };

    let marklet_home = params.resolver.marklet_home();
    let report = verify_candidate(
        &params.store,
        marklet_home,
        &params.workspace,
        &params.models,
        params.default_model.as_deref(),
        &params.resolver,
        &params.redactor,
        candidate_id,
        VerifyCandidateOptions {
            trial_input,
            seed_run_id,
            require_l3_trial: true,
        },
    )
    .await?;

    let detail =
        get_candidate(&params.store, marklet_home, &params.workspace.id, candidate_id).await?;
    let needs_sample_input =
        report.l1_passed && report.l2_passed && !report.missing_trial_input_fields.is_empty();

    Ok(json!({
        "passed": report.passed,
        "needs_sample_input": needs_sample_input,
        "missing_trial_input_fields": report.missing_trial_input_fields,
        "summary": detail.summary,
        "diffs": detail.diffs,
        "unexecuted_side_effect_scripts": report.unexecuted_side_effect_scripts,
        "report": report,
    }))
}

async fn exec_candidate_promote(params: &ExecuteRunParams, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let summary_override = non_empty_str(args, "summary");
    let rev_detail = promote_candidate(
        &params.store,
        params.resolver.marklet_home(),
        &params.workspace,
        candidate_id,
        summary_override,
    )
    .await?;
    serde_json::to_value(&rev_detail.revision).map_err(|e| e.to_string())
}

async fn exec_candidate_discard(params: &ExecuteRunParams, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(params, candidate_id)?;
    let reason = non_empty_str(args, "reason").unwrap_or("");
    let marklet_home = params.resolver.marklet_home();
    let detail =
        get_candidate(&params.store, marklet_home, &params.workspace.id, candidate_id).await?;
    if detail.status != CandidateStatus::Discarded {
        discard_candidate(&params.store, marklet_home, &params.workspace.id, candidate_id).await?;
    }
    Ok(json!({
        "discarded": true,
        "candidate_id": candidate_id,
        "reason": reason,
    }))
}

fn is_tools_config_path(path: &str) -> bool {
    path == "config/tools.yaml" || (path.starts_with("config/tools/") && path.ends_with(".yaml"))
}

fn matches_workspace_search_scope(path: &str, scope: &str) -> bool {
    match scope {
        "workflows" => path.starts_with("workflows/"),
        "tools" => is_tools_config_path(path),
        "scripts" => path.starts_with("scripts/"),
        "prompts" => path.starts_with("prompts/"),
        _ => true,
    }
}

fn extract_yaml_tool_name_near_line(lines: &[&str], line_idx: usize) -> Option<String> {
    let mut pending_name: Option<String> = None;
    for i in (0..=line_idx).rev() {
        let trimmed = lines[i].trim_start();
        if trimmed == "tools:" || trimmed == "mcp_servers:" {
            break;
        }
        if let Some(after) = trimmed.strip_prefix("- name:") {
            let val = after.trim().trim_matches(|c| c == '"' || c == '\'');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        if trimmed.starts_with('-') && pending_name.is_some() {
            return pending_name;
        }
        if let Some(after) = trimmed.strip_prefix("name:") {
            let indent = lines[i].len() - trimmed.len();
            if indent <= 6 {
                let val = after.trim().trim_matches(|c| c == '"' || c == '\'');
                if !val.is_empty() {
                    pending_name = Some(val.to_string());
                }
            }
        }
    }
    pending_name
}

fn read_safe_workspace_text_file(ws_path: &Path, raw_path: &str) -> Result<(String, String), String> {
    let norm = normalize_rel_path(raw_path)?;
    if !is_mutable_rel_path(&norm) {
        return Err(format!(
            "forbidden_read_path: `{norm}` is outside readable workspace workflows/prompts/scripts/tools"
        ));
    }
    let canon_root = ws_path
        .canonicalize()
        .map_err(|e| format!("workspace root unreadable: {e}"))?;
    let target = ws_path.join(&norm);
    let meta = std::fs::symlink_metadata(&target)
        .map_err(|_| format!("file_not_found: `{norm}` does not exist in workspace"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "forbidden_read_path: `{norm}` must be a regular workspace file"
        ));
    }
    let canon_target = target
        .canonicalize()
        .map_err(|e| format!("path resolution failed for `{norm}`: {e}"))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!(
            "unsafe_path: `{norm}` resolves outside workspace root"
        ));
    }
    let content = std::fs::read_to_string(&canon_target)
        .map_err(|e| format!("failed to read `{norm}` as UTF-8 text: {e}"))?;
    Ok((norm, content))
}

fn slice_workspace_file_lines(
    content: &str,
    start_line_arg: Option<usize>,
    end_line_arg: Option<usize>,
) -> (usize, usize, usize, bool, bool, String) {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 {
        return (0, 1, 0, false, false, String::new());
    }
    let start_line = start_line_arg.unwrap_or(1).max(1).min(total_lines);
    let max_window = 400usize;
    let default_end = if start_line_arg.is_none() && end_line_arg.is_none() {
        start_line.saturating_add(249)
    } else {
        start_line.saturating_add(max_window - 1)
    };
    let end_line = end_line_arg
        .unwrap_or(default_end)
        .max(start_line)
        .min(start_line.saturating_add(max_window - 1))
        .min(total_lines);

    let slice = lines[start_line - 1..end_line].join("\n");
    let max_chars = 24_000usize;
    let truncated_chars = slice.chars().count() > max_chars;
    let bounded = if truncated_chars {
        truncate_chars(&slice, max_chars)
    } else {
        slice
    };
    let has_more = end_line < total_lines;
    (
        total_lines,
        start_line,
        end_line,
        has_more,
        truncated_chars,
        bounded,
    )
}

async fn exec_candidate_workspace_catalog(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, String> {
    let ws_path = Path::new(&params.workspace.path);
    let mutable_files = collect_workspace_mutable_files(ws_path)?;

    let mut workflow_entries = Vec::new();
    let mut workflow_reverse_callers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut scripts = Vec::new();
    let mut prompts = Vec::new();
    let mut tests_and_evals = Vec::new();
    let mut tools = Vec::new();

    for (path, content) in &mutable_files {
        if path.starts_with("workflows/") && path.ends_with(".md") {
            if let Ok(parsed) = parse_workflow_markdown(content) {
                if resolve_builtin_workflow(&parsed.name).is_some() {
                    continue;
                }
                let callees: Vec<String> =
                    extract_workflow_call_targets(&parsed).into_iter().collect();
                for callee in &callees {
                    workflow_reverse_callers
                        .entry(callee.clone())
                        .or_default()
                        .push(parsed.name.clone());
                }
                let mut ref_tools = BTreeSet::new();
                collect_workflow_referenced_tools(&parsed, &mut ref_tools);
                let ref_tools_vec: Vec<String> = ref_tools.into_iter().collect();
                workflow_entries.push(json!({
                    "name": parsed.name,
                    "path": path,
                    "title": parsed.title,
                    "description": parsed.description.as_deref().map(|s| truncate_chars(s.trim(), 200)),
                    "schedule": parsed.schedule.as_ref().and_then(|_| serde_json::to_value(&parsed.schedule).ok()),
                    "triggers": if parsed.triggers.is_empty() {
                        Value::Array(Vec::new())
                    } else {
                        serde_json::to_value(&parsed.triggers).unwrap_or_else(|_| Value::Array(Vec::new()))
                    },
                    "step_count": parsed.steps.len(),
                    "calls_workflows": callees,
                    "referenced_tools": ref_tools_vec,
                }));
            }
        } else if is_tools_config_path(path) {
            if let Ok(parsed_tools) = parse_tools_yaml(content, path) {
                for tool in parsed_tools.tools {
                    if tools.len() >= 250 {
                        break;
                    }
                    tools.push(json!({
                        "name": tool.name,
                        "display_name": tool.display_name,
                        "type": tool.tool_type,
                        "runtime": tool.runtime,
                        "description": truncate_chars(tool.description.trim(), 160),
                        "script": tool.script,
                        "has_inline_code": tool.code.as_deref().is_some_and(|s| !s.trim().is_empty()),
                        "connection": tool.connection,
                        "source_file": path,
                    }));
                }
            }
        } else if path.starts_with("scripts/") {
            scripts.push(path.clone());
        } else if path.starts_with("prompts/") {
            prompts.push(path.clone());
        } else if path.starts_with("workflows/")
            && (path.ends_with(".test.yaml") || path.ends_with(".eval.yaml"))
        {
            tests_and_evals.push(path.clone());
        }
    }

    let total_workflows = workflow_entries.len();
    if workflow_entries.len() > 120 {
        workflow_entries.truncate(120);
    }

    let focused_workflow = if let Some(target_hint) = non_empty_str(args, "target_workflow") {
        if let Some((wf_path, wf_raw, wf_parsed_opt)) =
            find_target_workflow_entry(&mutable_files, target_hint)
        {
            let callers = wf_parsed_opt
                .as_ref()
                .and_then(|wf| workflow_reverse_callers.get(&wf.name))
                .cloned()
                .unwrap_or_default();
            let step_ids: Vec<String> = wf_parsed_opt
                .as_ref()
                .map(|wf| wf.steps.iter().map(|s| s.id.clone()).collect())
                .unwrap_or_default();
            Some(json!({
                "path": wf_path,
                "name": wf_parsed_opt.as_ref().map(|w| w.name.as_str()).unwrap_or(target_hint),
                "step_ids": step_ids,
                "reverse_callers": callers,
                "content_preview": truncate_chars(wf_raw, 4000),
            }))
        } else {
            Some(json!({
                "requested": target_hint,
                "found": false,
            }))
        }
    } else {
        None
    };

    let seed_run_ctx = if let Some(seed_id) = non_empty_str(args, "seed_run_id") {
        if let Ok(Some(det)) = params.store.get_run_detail(seed_id).await {
            Some(summarize_run_with_children(&params.store, &det).await)
        } else {
            None
        }
    } else {
        None
    };

    Ok(json!({
        "workspace_id": params.workspace.id,
        "workspace_name": params.workspace.name,
        "question": non_empty_str(args, "question").unwrap_or(""),
        "total_workflows": total_workflows,
        "workflows": workflow_entries,
        "tools": tools,
        "scripts": scripts,
        "prompts": prompts,
        "tests_and_evals": tests_and_evals,
        "focused_workflow": focused_workflow,
        "seed_run": seed_run_ctx,
    }))
}

async fn exec_candidate_workspace_search(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, String> {
    let query = required_str(args, "query")?;
    let scope = non_empty_str(args, "scope").unwrap_or("all");
    let max_matches = args
        .get("max_matches")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 100))
        .unwrap_or(25);

    let ws_path = Path::new(&params.workspace.path);
    let mutable_files = collect_workspace_mutable_files(ws_path)?;
    let query_lower = query.to_ascii_lowercase();

    let mut searched_files = 0usize;
    let mut workflow_names_by_path: BTreeMap<String, String> = BTreeMap::new();
    let mut filtered_files: Vec<(&str, &str)> = Vec::new();
    for (path, content) in &mutable_files {
        if !matches_workspace_search_scope(path, scope) {
            continue;
        }
        if path.starts_with("workflows/")
            && path.ends_with(".md")
            && let Ok(parsed) = parse_workflow_markdown(content)
        {
            if resolve_builtin_workflow(&parsed.name).is_some() {
                continue;
            }
            workflow_names_by_path.insert(path.clone(), parsed.name);
        }
        searched_files += 1;
        filtered_files.push((path.as_str(), content.as_str()));
    }

    let make_hit = |path: &str,
                    lines: &[&str],
                    idx: usize,
                    match_kind: &str,
                    score: usize|
     -> Value {
        let start = idx.saturating_sub(2);
        let end = (idx + 2).min(lines.len().saturating_sub(1));
        let snippet_raw = lines[start..=end].join("\n");
        let hint_tool_name = if is_tools_config_path(path) {
            extract_yaml_tool_name_near_line(lines, idx)
        } else {
            None
        };
        let hint_workflow_name = workflow_names_by_path.get(path).cloned();
        json!({
            "path": path,
            "line": idx + 1,
            "end_line": end + 1,
            "match_kind": match_kind,
            "score": score,
            "hint_workflow_name": hint_workflow_name,
            "hint_tool_name": hint_tool_name,
            "snippet": truncate_chars(&snippet_raw, 800),
        })
    };

    let mut hits: Vec<Value> = Vec::new();
    let mut total_matches = 0usize;

    for (path, content) in &filtered_files {
        let lines: Vec<&str> = content.lines().collect();
        let mut file_hits = 0usize;
        let mut next_allowed_idx = 0usize;
        for (idx, line) in lines.iter().enumerate() {
            if idx < next_allowed_idx {
                continue;
            }
            if line.to_ascii_lowercase().contains(&query_lower) {
                total_matches += 1;
                if file_hits < 6 && hits.len() < max_matches {
                    hits.push(make_hit(path, &lines, idx, "exact", 100));
                    file_hits += 1;
                }
                next_allowed_idx = idx.saturating_add(3);
            }
        }
    }

    if hits.is_empty() {
        let tokens: Vec<String> = query
            .split(|c: char| c.is_whitespace() || matches!(c, '，' | '、' | ',' | ';' | '；'))
            .map(str::trim)
            .filter(|t| t.chars().count() >= 2)
            .map(|t| t.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        if !tokens.is_empty() {
            let mut scored: Vec<(usize, Value)> = Vec::new();
            for (path, content) in &filtered_files {
                let lines: Vec<&str> = content.lines().collect();
                let mut file_hits = 0usize;
                let mut next_allowed_idx = 0usize;
                for (idx, line) in lines.iter().enumerate() {
                    if idx < next_allowed_idx {
                        continue;
                    }
                    let lower_line = line.to_ascii_lowercase();
                    let matched_tokens = tokens
                        .iter()
                        .filter(|tok| lower_line.contains(tok.as_str()))
                        .count();
                    if matched_tokens > 0 {
                        total_matches += 1;
                        if file_hits < 5 {
                            scored.push((
                                matched_tokens,
                                make_hit(path, &lines, idx, "tokens", matched_tokens),
                            ));
                            file_hits += 1;
                        }
                        next_allowed_idx = idx.saturating_add(3);
                    }
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0));
            hits = scored
                .into_iter()
                .take(max_matches)
                .map(|(_, val)| val)
                .collect();
        }
    }

    Ok(json!({
        "query": query,
        "scope": scope,
        "searched_files": searched_files,
        "total_matches": total_matches,
        "truncated": total_matches > hits.len(),
        "matches": hits,
    }))
}

async fn exec_candidate_workspace_read(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, String> {
    let ws_path = Path::new(&params.workspace.path);
    let path_arg = non_empty_str(args, "path");
    let tool_name_arg = non_empty_str(args, "tool_name");
    let workflow_name_arg = non_empty_str(args, "workflow_name");
    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);

    if let Some(tool_name) = tool_name_arg {
        let mutable_files = collect_workspace_mutable_files(ws_path)?;
        let mut exact_match: Option<(String, Value)> = None;
        let mut ci_match: Option<(String, Value)> = None;
        let mut partial_names = Vec::new();
        let target_lower = tool_name.to_ascii_lowercase();

        for (path, content) in &mutable_files {
            if !is_tools_config_path(path) {
                continue;
            }
            let Ok(parsed_tools) = parse_tools_yaml(content, path) else {
                continue;
            };
            for tool in parsed_tools.tools {
                if tool.name == tool_name {
                    let val = serde_json::to_value(&tool).map_err(|e| e.to_string())?;
                    exact_match = Some((path.clone(), val));
                    break;
                }
                if ci_match.is_none() && tool.name.eq_ignore_ascii_case(tool_name) {
                    let val = serde_json::to_value(&tool).map_err(|e| e.to_string())?;
                    ci_match = Some((path.clone(), val));
                } else if tool.name.to_ascii_lowercase().contains(&target_lower)
                    && partial_names.len() < 10
                {
                    partial_names.push(tool.name);
                }
            }
            if exact_match.is_some() {
                break;
            }
        }

        if let Some((source_file, tool_val)) = exact_match.or(ci_match) {
            return Ok(json!({
                "mode": "tool",
                "source_file": source_file,
                "tool": tool_val,
            }));
        }
        return Err(format!(
            "tool_not_found: `{tool_name}` not found in `config/tools*.yaml`{}",
            if partial_names.is_empty() {
                String::new()
            } else {
                format!(" (similar tools: {})", partial_names.join(", "))
            }
        ));
    }

    if let Some(raw_path) = path_arg {
        let (norm, content) = read_safe_workspace_text_file(ws_path, raw_path)?;
        let (total_lines, s_line, e_line, has_more, truncated, bounded) =
            slice_workspace_file_lines(&content, start_line, end_line);
        return Ok(json!({
            "mode": "file",
            "path": norm,
            "total_lines": total_lines,
            "start_line": s_line,
            "end_line": e_line,
            "has_more": has_more,
            "truncated": truncated,
            "content": bounded,
        }));
    }

    if let Some(wf_name) = workflow_name_arg {
        if resolve_builtin_workflow(wf_name).is_some() {
            return Err(format!(
                "forbidden_read_path: built-in workflow `{wf_name}` cannot be inspected as a workspace file"
            ));
        }
        let mutable_files = collect_workspace_mutable_files(ws_path)?;
        let Some((wf_path, content, parsed_opt)) =
            find_target_workflow_entry(&mutable_files, wf_name)
        else {
            return Err(format!("workflow `{wf_name}` not found in workspace"));
        };
        let canonical = parsed_opt
            .as_ref()
            .map(|w| w.name.as_str())
            .unwrap_or(wf_name);
        if resolve_builtin_workflow(canonical).is_some() {
            return Err(format!(
                "forbidden_read_path: built-in workflow `{canonical}` cannot be inspected as a workspace file"
            ));
        }
        let (total_lines, s_line, e_line, has_more, truncated, bounded) =
            slice_workspace_file_lines(content, start_line, end_line);
        return Ok(json!({
            "mode": "workflow",
            "workflow_name": canonical,
            "path": wf_path,
            "total_lines": total_lines,
            "start_line": s_line,
            "end_line": e_line,
            "has_more": has_more,
            "truncated": truncated,
            "content": bounded,
        }));
    }

    Err("invalid_args: provide at least one of `path`, `tool_name`, or `workflow_name`".to_string())
}

/// Parsed representation of a `/su` command message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSuCommand {
    pub had_su_prefix: bool,
    pub target_workflow: Option<String>,
    pub requirement: String,
}

fn is_su_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, ':' | '：')
}

/// Parses an incoming `/su` command or requirement string, extracting optional `@<workflow>`
/// target and normalized requirement text.
pub fn parse_su_command(raw: &str) -> ParsedSuCommand {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedSuCommand {
            had_su_prefix: false,
            target_workflow: None,
            requirement: String::new(),
        };
    }

    let mut had_su_prefix = false;
    let mut rest = trimmed;
    if trimmed
        .as_bytes()
        .get(..3)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"/su"))
    {
        let after = &trimmed[3..];
        let boundary_ok = after.is_empty()
            || after
                .chars()
                .next()
                .is_some_and(|c| is_su_delimiter(c) || matches!(c, '@' | '?' | '？'));
        if boundary_ok {
            had_su_prefix = true;
            rest = after.trim_start_matches(is_su_delimiter).trim();
        }
    }

    if let Some(after_at) = rest.strip_prefix('@') {
        if let Some(delim_idx) = after_at.find(is_su_delimiter) {
            let wf_tok = after_at[..delim_idx].trim();
            let req_part = after_at[delim_idx..]
                .trim_start_matches(is_su_delimiter)
                .trim();
            if !wf_tok.is_empty() {
                return ParsedSuCommand {
                    had_su_prefix,
                    target_workflow: Some(wf_tok.to_string()),
                    requirement: req_part.to_string(),
                };
            }
        } else {
            let wf_tok = after_at.trim();
            if !wf_tok.is_empty() && had_su_prefix {
                return ParsedSuCommand {
                    had_su_prefix,
                    target_workflow: Some(wf_tok.to_string()),
                    requirement: String::new(),
                };
            }
        }
    }

    ParsedSuCommand {
        had_su_prefix,
        target_workflow: None,
        requirement: rest.trim().to_string(),
    }
}

/// Resolves a workspace workflow name (or `.md` stem) against `<workspace>/workflows/*.md`,
/// refusing engine built-in workflows such as `builtin.evolve_workflow` and `builtin.query_workspace`.
pub fn resolve_workspace_workflow_name(wf_dir: &Path, raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("target workflow name is required".to_string());
    }
    if resolve_builtin_workflow(trimmed).is_some() {
        return Err(format!(
            "cannot evolve built-in workflow `{trimmed}`"
        ));
    }
    let clean = trimmed.trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&direct)
            && let Ok(parsed) = parse_workflow_markdown(&raw)
            && !parsed.name.trim().is_empty()
        {
            if resolve_builtin_workflow(&parsed.name).is_some() {
                return Err(format!(
                    "cannot evolve built-in workflow `{}`",
                    parsed.name
                ));
            }
            return Ok(parsed.name);
        }
        return Ok(clean.to_string());
    }
    if wf_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(wf_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p)
                && let Ok(parsed) = parse_workflow_markdown(&raw)
                && (parsed.name == trimmed || parsed.name == clean)
            {
                if resolve_builtin_workflow(&parsed.name).is_some() {
                    return Err(format!(
                        "cannot evolve built-in workflow `{}`",
                        parsed.name
                    ));
                }
                return Ok(parsed.name);
            }
        }
    }
    Err(format!("workflow `{trimmed}` not found in workspace"))
}

pub(super) async fn effective_evolve_dispatcher(
    params: &ExecuteRunParams,
) -> Option<Arc<dyn EvolveDispatcher>> {
    if let Some(d) = current_evolve_dispatcher() {
        return Some(d);
    }
    params.registry.evolve_dispatcher().await
}

pub(crate) fn is_sender_allowed(sender: &str, allowed_senders: &[String]) -> bool {
    let trimmed_sender = sender.trim();
    if trimmed_sender.is_empty() && allowed_senders.is_empty() {
        return true;
    }
    if allowed_senders.iter().any(|entry| entry.trim() == "*") {
        return true;
    }
    if trimmed_sender.is_empty() {
        return false;
    }
    allowed_senders
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(trimmed_sender))
}

/// Validates an optional `notify_tool` name before dispatching background evolution so
/// approval-gated, nonexistent, or recursive evolution tools fail fast.
pub async fn validate_evolve_notify_tool(
    registry: &ToolRegistry,
    notify_tool: &str,
    notify_args: Option<&Value>,
) -> Result<(), String> {
    let clean = notify_tool.trim();
    if clean.is_empty() {
        return Ok(());
    }
    if clean == BUILTIN_EVOLVE || clean == BUILTIN_APPROVAL || is_candidate_primitive(clean) {
        return Err(format!(
            "invalid notify_tool `{clean}`: cannot use `{BUILTIN_EVOLVE}`, `{BUILTIN_APPROVAL}`, or `candidate.*`"
        ));
    }
    let Some(info) = registry.get_tool_info(clean).await else {
        return Err(format!("notify_tool `{clean}` is not registered"));
    };
    let check_args = notify_args
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if info.require_approval || registry.tool_requires_approval(clean, &check_args).await {
        return Err(format!(
            "notify_tool `{clean}` requires approval (`require_approval: true`), which is disallowed for background notifications"
        ));
    }
    Ok(())
}

/// Formats an approval gate prompt (for `candidate.approve_escalation` or `candidate.promote`)
/// prefixed with `[AI]` so external chat watchers ignore their own bot messages.
pub fn format_evolve_approval_chat_message(
    approval: &ApprovalRequestRecord,
    detail: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let cand_id = detail
        .map(|d| d.candidate_id.as_str())
        .or_else(|| approval.arguments.get("candidate_id").and_then(|v| v.as_str()))
        .unwrap_or("-");
    let target = detail
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if detail.is_some_and(|d| d.revert_of_revision_id.is_some()) {
                "(workspace snapshot)"
            } else {
                approval.workflow_name.as_str()
            }
        });

    if approval.tool_name == CANDIDATE_APPROVE_ESCALATION {
        let mut lines = vec![
            "[AI] ⚠️ 工作流优化权限升级审批".to_string(),
            format!("目标工作流: {target}"),
            format!("候选: {cand_id} (approval: {}, trace: {})", approval.approval_id, approval.trace_id),
        ];
        if let Some(items) = detail
            .and_then(|d| d.verification.as_ref())
            .map(|v| &v.escalation.items)
            .filter(|v| !v.is_empty())
        {
            lines.push("权限升级项:".to_string());
            for item in items.iter().take(6) {
                lines.push(format!("- [{}] {}: {}", item.kind.as_str(), item.target, item.detail));
            }
        } else if let Some(fp) = approval.arguments.get("fingerprint").and_then(|v| v.as_str()) {
            lines.push(format!("指纹: {fp}"));
        }
        if let Some(reason) = approval.arguments.get("reason").and_then(|v| v.as_str())
            && !reason.trim().is_empty()
        {
            lines.push(format!("说明: {}", truncate_chars(reason.trim(), 240)));
        }
        lines.push(format!(
            "请管理员回复 /授权 {cand_id} 同意权限升级并继续校验，或回复 /拒绝 {cand_id} [原因] 取消。"
        ));
        return lines.join("\n");
    }

    if approval.tool_name == CANDIDATE_PROMOTE {
        let revert_rev = detail.and_then(|d| d.revert_of_revision_id.as_deref());
        let header = if revert_rev.is_some() {
            "[AI] 🔔 工作流版本回退等待上线审批".to_string()
        } else {
            "[AI] 🔔 工作流优化等待上线审批".to_string()
        };
        let summary = detail
            .map(|d| d.summary.as_str())
            .or_else(|| approval.arguments.get("summary").and_then(|v| v.as_str()))
            .unwrap_or("");
        let mut lines = vec![
            header,
            format!("目标工作流: {target}"),
            format!("候选: {cand_id} (approval: {}, trace: {})", approval.approval_id, approval.trace_id),
        ];
        if let Some(rev_id) = revert_rev {
            lines.push(format!("回退目标版本: {rev_id}"));
        }
        if !summary.trim().is_empty() {
            lines.push(format!("摘要: {}", truncate_chars(summary.trim(), 240)));
        }
        if let Some(verif) = detail.and_then(|d| d.verification.as_ref()) {
            let l1 = if verif.l1_passed {
                "通过".to_string()
            } else {
                format!("未通过 ({} 项错误)", verif.l1_errors.len())
            };
            let l2 = if verif.l2_passed {
                "通过".to_string()
            } else {
                format!("未通过 ({} 项回归)", verif.l2_eval_regressions.len())
            };
            let l3 = if let Some(ref reason) = verif.l3_skipped_reason {
                format!("跳过 ({reason})")
            } else if verif.l3_passed {
                "通过".to_string()
            } else {
                "未通过".to_string()
            };
            lines.push(format!("校验报告: L1={l1} | L2={l2} | L3={l3}"));
            if !verif.unexecuted_side_effect_scripts.is_empty() {
                lines.push(format!(
                    "⚠️ 存在未在沙箱执行的新增/修改副作用脚本: {}",
                    verif.unexecuted_side_effect_scripts.join(", ")
                ));
            }
        }
        if let Some(d) = detail
            && !d.diffs.is_empty()
        {
            let mut diff_buf = String::new();
            for diff in &d.diffs {
                diff_buf.push_str(&format!("--- {}\n{}\n", diff.path, diff.unified_diff.trim()));
                if diff_buf.chars().count() >= 1200 {
                    break;
                }
            }
            lines.push(format!("变更 Diff:\n```diff\n{}\n```", truncate_chars(diff_buf.trim(), 1200)));
        }
        lines.push(format!(
            "请管理员回复 /授权 {cand_id} 切换上线（仅一个待审批时可直接回复 /授权），或回复 /拒绝 {cand_id} [原因] 取消。"
        ));
        return lines.join("\n");
    }

    format!(
        "[AI] 🔔 工作流审批请求\n目标工作流: {target}\n候选: {cand_id}\n步骤: {} ({})\napproval_id: {}\n请回复 /授权 {cand_id} 或 /拒绝 {cand_id} [原因]。",
        approval.step_id, approval.tool_name, approval.approval_id
    )
}

/// Formats a Human Input pause prompt (`ask_clarification` or `ask_sample_input`)
/// prefixed with `[AI]` so external chat watchers ignore their own bot messages.
pub fn format_evolve_human_input_chat_message(
    request_id: &str,
    trace_id: &str,
    step_id: &str,
    prompt: Option<&str>,
    detail: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let cand_id = detail
        .map(|d| d.candidate_id.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("-");
    let target = detail
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or(BUILTIN_EVOLVE_WORKFLOW_NAME);
    let clean_prompt = prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("请提供补充信息以继续优化。");

    if step_id == "ask_sample_input" {
        return format!(
            "[AI] 🧪 工作流优化需要试跑样例输入\n\
目标工作流: {target}\n\
候选: {cand_id} (request: {request_id}, trace: {trace_id})\n\
说明: {}\n\
请管理员回复 /回复 {cand_id} {{\"字段\":\"值\"}}（仅一个待处理时可直接回复 /回复 {{\"字段\":\"值\"}}），或回复 /拒绝 {cand_id} [原因] 取消。",
            truncate_chars(clean_prompt, 500)
        );
    }

    format!(
        "[AI] 💬 工作流优化需要补充说明\n\
目标工作流: {target}\n\
候选: {cand_id} (request: {request_id}, trace: {trace_id})\n\
问题: {}\n\
请管理员回复 /回复 {cand_id} <补充说明>（仅一个待处理时可直接回复 /回复 <补充说明>），或回复 /拒绝 {cand_id} [原因] 取消。",
        truncate_chars(clean_prompt, 500)
    )
}

/// Formats a terminal `RunFinished` chat message for read-only `/su` workspace query runs,
/// prefixed with `[AI]` so chat watchers do not re-trigger on bot replies.
pub fn format_workspace_query_finished_chat_message(
    run: &RunRecord,
    target_workflow: Option<&str>,
) -> String {
    let scope_line = target_workflow
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| format!("检索范围: `{t}`\n"))
        .unwrap_or_else(|| "检索范围: 全工作区工作流/工具/脚本\n".to_string());

    if run.status == RunStatus::Completed {
        let answer = run
            .final_output
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 3500))
            .unwrap_or_else(|| "未在当前工作区检索到明确匹配的实现内容。".to_string());
        return format!(
            "[AI] 🔍 工作流只读检索结果\n{scope_line}trace_id: {}\n\n{answer}",
            run.trace_id
        );
    }

    if run.status == RunStatus::Cancelled {
        return format!(
            "[AI] 🚫 工作流只读检索已取消\n{scope_line}trace_id: {}\n工作区文件未做任何修改。",
            run.trace_id
        );
    }

    let reason = run
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 400))
        .unwrap_or_else(|| format!("status={}", run.status.as_str()));
    format!(
        "[AI] ❌ 工作流只读检索失败\n{scope_line}trace_id: {}\n原因: {reason}",
        run.trace_id
    )
}

/// Formats a terminal `RunFinished` chat message (`✅`, `🚫`, `ℹ️`, or `❌`) prefixed with `[AI]`.
pub fn format_evolve_finished_chat_message(
    run: &RunRecord,
    candidate: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let is_revert = candidate.is_some_and(|d| d.revert_of_revision_id.is_some())
        || run.source == "evolve-revert";
    let target = candidate
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if is_revert {
                "(workspace snapshot)"
            } else {
                run.workflow_name.as_str()
            }
        });
    let cand_id = candidate.map(|d| d.candidate_id.as_str()).unwrap_or("-");
    let promoted = candidate.is_some_and(|d| d.status == CandidateStatus::Promoted);
    let subject = if is_revert { "工作流版本回退" } else { "工作流优化" };

    if run.status == RunStatus::Completed && promoted {
        let summary = candidate
            .map(|d| d.summary.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("候选版本已提升并热加载生效");
        return format!(
            "[AI] ✅ {subject}已上线\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n摘要: {}",
            run.trace_id,
            truncate_chars(summary.trim(), 300)
        );
    }

    if run.status == RunStatus::Rejected {
        return format!(
            "[AI] 🚫 {subject}已拒绝\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n本次候选已放弃，原线上工作流未受影响。",
            run.trace_id
        );
    }

    if run.status == RunStatus::Completed
        && !promoted
        && candidate.is_some_and(|d| d.status == CandidateStatus::Discarded)
    {
        let reason = run
            .final_output
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 300))
            .or_else(|| {
                candidate
                    .map(|d| d.summary.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 300))
            })
            .unwrap_or_else(|| "无需变更，候选已丢弃，原线上工作流未受影响。".to_string());
        return format!(
            "[AI] ℹ️ {subject}已取消（无需变更）\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n说明: {reason}",
            run.trace_id
        );
    }

    let detail_reason = run
        .error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            candidate
                .and_then(|d| d.verification.as_ref())
                .and_then(|v| {
                    v.l1_errors
                        .first()
                        .cloned()
                        .or_else(|| v.l2_eval_regressions.first().cloned())
                        .or_else(|| v.l3_trial_error.clone())
                })
        })
        .or_else(|| {
            run.final_output
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| truncate_chars(s.trim(), 300))
        })
        .unwrap_or_else(|| format!("status={}", run.status.as_str()));

    let headline = if run.status == RunStatus::Cancelled {
        format!("[AI] ❌ {subject}已取消")
    } else if run.status == RunStatus::Completed {
        format!("[AI] ❌ {subject}未上线（校验未通过或预算耗尽）")
    } else {
        format!("[AI] ❌ {subject}失败")
    };
    format!(
        "{headline}\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n原因: {detail_reason}",
        run.trace_id
    )
}

/// Dispatches an `[AI]` progress/result notification via the configured `notify_tool`
/// unless running inside `TestSandbox` or `EvalSandbox`.
pub async fn send_evolve_chat_notification(
    registry: &ToolRegistry,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    notify_tool: &str,
    notify_args: Option<&Value>,
    message: &str,
) -> Result<(), String> {
    if current_test_sandbox().is_some() || current_eval_sandbox().is_some() {
        return Ok(());
    }
    let clean = notify_tool.trim();
    if clean.is_empty() {
        return Ok(());
    }
    let Some(info) = registry.get_tool_info(clean).await else {
        return Err(format!("notify_tool `{clean}` not found"));
    };

    let mut arg_map = notify_args
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let props = info
        .parameters
        .get("properties")
        .and_then(|v| v.as_object());
    let mut injected = false;
    if let Some(p) = props {
        if p.contains_key("message") {
            arg_map.insert("message".to_string(), Value::String(message.to_string()));
            injected = true;
        }
        if p.contains_key("content") {
            arg_map.insert("content".to_string(), Value::String(message.to_string()));
            injected = true;
        }
        if !injected && p.contains_key("text") {
            arg_map.insert("text".to_string(), Value::String(message.to_string()));
            injected = true;
        }
    }
    if !injected {
        arg_map.insert("message".to_string(), Value::String(message.to_string()));
    }

    let res = registry
        .execute_tool_detailed(clean, &Value::Object(arg_map), resolver, redactor, None)
        .await;
    match res.outcome {
        ToolExecOutcome::Success(_) => Ok(()),
        ToolExecOutcome::ValidationError(err) | ToolExecOutcome::Error(err) => Err(err),
    }
}

async fn resolve_latest_seed_run_id(
    store: &TursoStore,
    workspace_id: &str,
    target_workflow: &str,
    exclude_trace_id: &str,
) -> Option<String> {
    let filter = RunListFilter {
        workspace_id: Some(workspace_id),
        workflow_name: Some(target_workflow),
        include_debug: false,
        top_level: true,
        limit: 20,
        ..Default::default()
    };
    let runs = store.list_runs_with_filter(&filter).await.ok()?;
    runs.into_iter()
        .find(|r| {
            r.trace_id != exclude_trace_id
                && r.parent_trace_id.is_none()
                && !r.source.eq_ignore_ascii_case("eval")
                && !r.source.eq_ignore_ascii_case("test")
                && !r.source.eq_ignore_ascii_case("debug")
                && !r.origin.kind.eq_ignore_ascii_case("eval")
                && !r.origin.kind.eq_ignore_ascii_case("debug")
        })
        .map(|r| r.trace_id)
}

fn spawn_in_core_evolve_event_forwarder(
    params: &ExecuteRunParams,
    candidate_id: String,
    target_workflow: String,
    notify_tool: Option<String>,
    notify_args: Option<Value>,
) -> (broadcast::Sender<RunEvent>, tokio::task::JoinHandle<()>) {
    let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(128);
    let store = params.store.clone();
    let marklet_home = params.resolver.marklet_home().to_path_buf();
    let workspace_id = params.workspace.id.clone();
    let registry = params.registry.clone();
    let resolver = params.resolver.clone();
    let redactor = params.redactor.clone();
    let outer_tx = params.events_tx.clone();

    let handle = tokio::spawn(async move {
        loop {
            match inner_rx.recv().await {
                Ok(evt) => {
                    match &evt {
                        RunEvent::ApprovalRequested { approval, .. } => {
                            if let Some(ref tool) = notify_tool {
                                let detail = get_candidate(
                                    &store,
                                    &marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await
                                .ok();
                                let msg = format_evolve_approval_chat_message(
                                    approval,
                                    detail.as_ref(),
                                    Some(&target_workflow),
                                );
                                let _ = send_evolve_chat_notification(
                                    &registry,
                                    &resolver,
                                    &redactor,
                                    tool,
                                    notify_args.as_ref(),
                                    &msg,
                                )
                                .await;
                            }
                        }
                        RunEvent::HumanInputRequested {
                            request_id,
                            trace_id,
                            step_id,
                            prompt,
                            ..
                        } => {
                            if let Some(ref tool) = notify_tool {
                                let detail = get_candidate(
                                    &store,
                                    &marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await
                                .ok();
                                let msg = format_evolve_human_input_chat_message(
                                    request_id,
                                    trace_id,
                                    step_id,
                                    prompt.as_deref(),
                                    detail.as_ref(),
                                    Some(&target_workflow),
                                );
                                let _ = send_evolve_chat_notification(
                                    &registry,
                                    &resolver,
                                    &redactor,
                                    tool,
                                    notify_args.as_ref(),
                                    &msg,
                                )
                                .await;
                            }
                        }
                        RunEvent::RunFinished { run, .. } => {
                            if matches!(run.status, RunStatus::Cancelled | RunStatus::Rejected)
                                && let Ok(det) = get_candidate(
                                    &store,
                                    &marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await
                                && !matches!(
                                    det.status,
                                    CandidateStatus::Promoted | CandidateStatus::Discarded
                                )
                            {
                                let _ = discard_candidate(
                                    &store,
                                    &marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await;
                            }
                            if let Some(ref tool) = notify_tool {
                                let detail = get_candidate(
                                    &store,
                                    &marklet_home,
                                    &workspace_id,
                                    &candidate_id,
                                )
                                .await
                                .ok();
                                let msg = format_evolve_finished_chat_message(
                                    run,
                                    detail.as_ref(),
                                    Some(&target_workflow),
                                );
                                let _ = send_evolve_chat_notification(
                                    &registry,
                                    &resolver,
                                    &redactor,
                                    tool,
                                    notify_args.as_ref(),
                                    &msg,
                                )
                                .await;
                            }
                        }
                        _ => {}
                    }
                    let _ = outer_tx.send(evt);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    (inner_tx, handle)
}

async fn dispatch_in_core_evolve(
    params: &ExecuteRunParams,
    target_workflow: &str,
    requirement: &str,
    seed_run_id: Option<&str>,
    model_override: Option<&str>,
    notify_tool: Option<&str>,
    notify_args: Option<&Value>,
) -> Result<(String, String, String), String> {
    let mut builtin_wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME).ok_or_else(|| {
        format!("built-in workflow `{BUILTIN_EVOLVE_WORKFLOW_NAME}` not available")
    })?;
    if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(cfg) = params.models.get(m) else {
            return Err(format!("unknown model `{m}` in models.yaml"));
        };
        if cfg.kind == ModelKind::Embedding {
            return Err(format!("invalid_model_kind: model `{m}` must have `kind: chat`"));
        }
        builtin_wf.model = Some(m.to_string());
    }

    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let initial_summary = requirement
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 120))
        .unwrap_or_else(|| format!("Evolve {target_workflow}"));

    let candidate = stage_candidate(
        &params.store,
        params.resolver.marklet_home(),
        &params.workspace,
        target_workflow,
        &initial_summary,
        Some(&trace_id),
    )
    .await?;

    let raw_input = json!({
        "candidate_id": candidate.candidate_id,
        "target_workflow": target_workflow,
        "requirement": requirement,
        "seed_run_id": seed_run_id.unwrap_or_default(),
        "feedback_id": "",
        "gap_query": "",
        "sample_input_json": "",
    });
    let input = apply_input_defaults(&builtin_wf, &raw_input);
    validate_run_input(&builtin_wf, &input)?;

    let run_origin = RunOrigin::new("manual", None);
    let actor = Actor::default_for_origin("manual", Some("evolve"));
    let initial_preview = RunRecord {
        trace_id: trace_id.clone(),
        session_id: session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: builtin_wf.name.clone(),
        source: "evolve".to_string(),
        origin: run_origin.clone(),
        actor: actor.clone(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Running,
        input_json: params.redactor.redact_json(&input),
        final_output: None,
        error: None,
        total_tokens: Default::default(),
        latency_ms: 0,
        started_at: Utc::now().to_rfc3339(),
        finished_at: None,
        recovery_events: Vec::new(),
    };

    params.store.insert_run(&initial_preview).await?;

    let lease_meta = current_lease_meta();
    let lease_exp = lease_meta
        .lease_ttl_ms
        .map(|ttl| (Utc::now() + chrono::Duration::milliseconds(ttl as i64)).to_rfc3339());
    let _ = params
        .store
        .set_run_lease_and_meta(
            &initial_preview.trace_id,
            lease_meta.executor_id.as_deref(),
            lease_exp.as_deref(),
            None,
        )
        .await;

    let (events_tx, fwd_handle) = spawn_in_core_evolve_event_forwarder(
        params,
        candidate.candidate_id.clone(),
        target_workflow.to_string(),
        notify_tool.map(str::to_string),
        notify_args.cloned(),
    );

    let child_params = ExecuteRunParams {
        trace_id: trace_id.clone(),
        session_id: session_id.clone(),
        workspace: params.workspace.clone(),
        workflow: builtin_wf,
        input,
        source: "evolve".to_string(),
        models: params.models.clone(),
        default_model: params.default_model.clone(),
        registry: params.registry.clone(),
        resolver: params.resolver.clone(),
        redactor: params.redactor.clone(),
        store: params.store.clone(),
        approval_broker: params.approval_broker.clone(),
        events_tx,
        approval_timeout_ms: params.approval_timeout_ms,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: Some(actor),
        conversation_key: None,
    };
    let child_opts = RunExecutionOptions {
        executor_id: lease_meta.executor_id,
        lease_ttl_ms: lease_meta.lease_ttl_ms,
        recovery: None,
        already_inserted: true,
        rerun_seed: None,
        evolve_dispatcher: effective_evolve_dispatcher(params).await,
    };

    tokio::spawn(async move {
        let _ = execute_workflow_run_with_options(
            child_params,
            Some(run_origin),
            None,
            child_opts,
        )
        .await;
        let _ = fwd_handle.await;
    });

    Ok((trace_id, session_id, candidate.candidate_id))
}

fn spawn_in_core_query_event_forwarder(
    params: &ExecuteRunParams,
    target_workflow: Option<String>,
    notify_tool: Option<String>,
    notify_args: Option<Value>,
) -> (broadcast::Sender<RunEvent>, tokio::task::JoinHandle<()>) {
    let (inner_tx, mut inner_rx) = broadcast::channel::<RunEvent>(128);
    let registry = params.registry.clone();
    let resolver = params.resolver.clone();
    let redactor = params.redactor.clone();
    let outer_tx = params.events_tx.clone();

    let handle = tokio::spawn(async move {
        loop {
            match inner_rx.recv().await {
                Ok(evt) => {
                    if let RunEvent::RunFinished { ref run, .. } = evt
                        && let Some(ref tool) = notify_tool
                    {
                        let msg = format_workspace_query_finished_chat_message(
                            run,
                            target_workflow.as_deref(),
                        );
                        let _ = send_evolve_chat_notification(
                            &registry,
                            &resolver,
                            &redactor,
                            tool,
                            notify_args.as_ref(),
                            &msg,
                        )
                        .await;
                    }
                    let _ = outer_tx.send(evt);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    (inner_tx, handle)
}

async fn dispatch_in_core_workspace_query(
    params: &ExecuteRunParams,
    question: &str,
    target_workflow: Option<&str>,
    seed_run_id: Option<&str>,
    model_override: Option<&str>,
    notify_tool: Option<&str>,
    notify_args: Option<&Value>,
) -> Result<(String, String), String> {
    let mut builtin_wf =
        resolve_builtin_workflow(BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME).ok_or_else(|| {
            format!("built-in workflow `{BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME}` not available")
        })?;
    if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(cfg) = params.models.get(m) else {
            return Err(format!("unknown model `{m}` in models.yaml"));
        };
        if cfg.kind == ModelKind::Embedding {
            return Err(format!("invalid_model_kind: model `{m}` must have `kind: chat`"));
        }
        builtin_wf.model = Some(m.to_string());
    }

    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!(
        "sess_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let raw_input = json!({
        "question": question,
        "target_workflow": target_workflow.unwrap_or_default(),
        "seed_run_id": seed_run_id.unwrap_or_default(),
    });
    let input = apply_input_defaults(&builtin_wf, &raw_input);
    validate_run_input(&builtin_wf, &input)?;

    let run_origin = RunOrigin::new("manual", None);
    let actor = Actor::default_for_origin("manual", Some("query"));
    let initial_preview = RunRecord {
        trace_id: trace_id.clone(),
        session_id: session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: builtin_wf.name.clone(),
        source: "query".to_string(),
        origin: run_origin.clone(),
        actor: actor.clone(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Running,
        input_json: params.redactor.redact_json(&input),
        final_output: None,
        error: None,
        total_tokens: Default::default(),
        latency_ms: 0,
        started_at: Utc::now().to_rfc3339(),
        finished_at: None,
        recovery_events: Vec::new(),
    };

    params.store.insert_run(&initial_preview).await?;

    let lease_meta = current_lease_meta();
    let lease_exp = lease_meta
        .lease_ttl_ms
        .map(|ttl| (Utc::now() + chrono::Duration::milliseconds(ttl as i64)).to_rfc3339());
    let _ = params
        .store
        .set_run_lease_and_meta(
            &initial_preview.trace_id,
            lease_meta.executor_id.as_deref(),
            lease_exp.as_deref(),
            None,
        )
        .await;

    let (events_tx, fwd_handle) = spawn_in_core_query_event_forwarder(
        params,
        target_workflow.map(str::to_string),
        notify_tool.map(str::to_string),
        notify_args.cloned(),
    );

    let child_params = ExecuteRunParams {
        trace_id: trace_id.clone(),
        session_id: session_id.clone(),
        workspace: params.workspace.clone(),
        workflow: builtin_wf,
        input,
        source: "query".to_string(),
        models: params.models.clone(),
        default_model: params.default_model.clone(),
        registry: params.registry.clone(),
        resolver: params.resolver.clone(),
        redactor: params.redactor.clone(),
        store: params.store.clone(),
        approval_broker: params.approval_broker.clone(),
        events_tx,
        approval_timeout_ms: params.approval_timeout_ms,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
        actor: Some(actor),
        conversation_key: None,
    };
    let child_opts = RunExecutionOptions {
        executor_id: lease_meta.executor_id,
        lease_ttl_ms: lease_meta.lease_ttl_ms,
        recovery: None,
        already_inserted: true,
        rerun_seed: None,
        evolve_dispatcher: effective_evolve_dispatcher(params).await,
    };

    tokio::spawn(async move {
        let _ = execute_workflow_run_with_options(
            child_params,
            Some(run_origin),
            None,
            child_opts,
        )
        .await;
        let _ = fwd_handle.await;
    });

    Ok((trace_id, session_id))
}

/// Parameters for driving a `candidate.promote` approval-gated Run (`source = "evolve-revert"`)
/// used by both the in-core fallback and `DaemonState` (including crash recovery).
pub struct CandidatePromoteApprovalParams {
    pub store: Arc<TursoStore>,
    pub marklet_home: PathBuf,
    pub workspace: WorkspaceRecord,
    pub redactor: Arc<SecretRedactor>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_timeout_ms: u64,
    pub cancel_token: Option<CancellationToken>,
    pub candidate: CandidateDetail,
    pub run: RunRecord,
    pub rearm_approval: Option<ApprovalRequestRecord>,
    pub already_decided_approval: Option<ApprovalRequestRecord>,
    pub recovery_info: Option<(String, String)>,
}

async fn wait_optional_cancel(tok: &Option<CancellationToken>) {
    match tok {
        Some(c) => c.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

/// Executes or recovers an approval-gated `candidate.promote` lifecycle recorded under
/// `workflow_name = "builtin.evolve_workflow"` and `source = "evolve-revert"`.
pub async fn run_candidate_promote_approval_run(params: CandidatePromoteApprovalParams) {
    let CandidatePromoteApprovalParams {
        store,
        marklet_home,
        workspace,
        redactor,
        approval_broker,
        events_tx,
        approval_timeout_ms,
        cancel_token,
        candidate,
        mut run,
        rearm_approval,
        already_decided_approval,
        recovery_info,
    } = params;

    ACTIVE_RUN_EVENTS_TX
        .scope(Some(events_tx.clone()), async move {
            let run_start = Instant::now();
            let is_recovering = recovery_info.is_some();

            if let Some((prev_status, reason)) = recovery_info {
                let rec_evt = RunRecoveryEvent {
                    recovered_at: Utc::now().to_rfc3339(),
                    step_id: "promote_changes".to_string(),
                    step_index: 0,
                    previous_status: prev_status,
                    reason,
                };
                let _ = store
                    .append_run_recovery_event(&run.trace_id, &rec_evt)
                    .await;
                let _ = events_tx.send(RunEvent::RunRecovered {
                    trace_id: run.trace_id.clone(),
                    workspace_id: run.workspace_id.clone(),
                    workflow_name: run.workflow_name.clone(),
                    event: rec_evt,
                });
            } else {
                let _ = events_tx.send(RunEvent::RunStarted { run: run.clone() });
            }

            let target_display = if candidate.target_workflow.trim().is_empty() {
                "(workspace snapshot)".to_string()
            } else {
                candidate.target_workflow.clone()
            };
            let unexec = candidate
                .verification
                .as_ref()
                .map(|v| v.unexecuted_side_effect_scripts.clone())
                .unwrap_or_default();
            let promote_args = redactor.redact_json(&json!({
                "candidate_id": candidate.candidate_id,
                "target_workflow": target_display,
                "summary": candidate.summary,
                "diffs": candidate.diffs,
                "verification": candidate.verification,
                "unexecuted_side_effect_scripts": unexec,
            }));
            let promote_schema = candidate_tool_info(CANDIDATE_PROMOTE).map(|t| t.parameters);

            let existing_step = if is_recovering {
                store
                    .list_steps_for_trace(&run.trace_id)
                    .await
                    .ok()
                    .and_then(|steps| steps.into_iter().find(|s| s.step_id == "promote_changes"))
            } else {
                None
            };

            let step_start = Instant::now();
            let mut step_record = if let Some(mut s) = existing_step {
                s.status = RunStatus::Running;
                s
            } else {
                let s = StepExecutionRecord {
                    id: 0,
                    trace_id: run.trace_id.clone(),
                    step_index: 0,
                    step_id: "promote_changes".to_string(),
                    step_type: "tool".to_string(),
                    status: RunStatus::Running,
                    model: None,
                    input_summary: truncate_chars(&candidate.summary, 200),
                    output_text: String::new(),
                    output_json: None,
                    tool_calls: Vec::new(),
                    citations: Vec::new(),
                    branch_decision: None,
                    token_usage: Default::default(),
                    reasoning_text: None,
                    attempts: 1,
                    latency_ms: 0,
                    error: None,
                    started_at: Utc::now().to_rfc3339(),
                    finished_at: None,
                    parallel_group: None,
                };
                let _ = events_tx.send(RunEvent::StepStarted {
                    trace_id: run.trace_id.clone(),
                    session_id: run.session_id.clone(),
                    step_id: s.step_id.clone(),
                    step_type: s.step_type.clone(),
                    step_index: s.step_index,
                });
                let inserted_id = store.insert_step(&s).await.unwrap_or(0);
                let mut s_with_id = s;
                s_with_id.id = inserted_id;
                s_with_id
            };

            let decision_opt = if let Some(decided) = already_decided_approval {
                Some(crate::engine::approval::ApprovalDecision {
                    approved: decided.status == ApprovalStatus::Approved,
                    reason: decided.reason,
                    decided_by: decided.decided_by.unwrap_or_default(),
                    edited_args: decided.edited_args,
                })
            } else {
                let _ = store
                    .update_run_status(&run.trace_id, RunStatus::WaitingApproval)
                    .await;
                let res = if let Some(existing) = rearm_approval {
                    tokio::select! {
                        _ = wait_optional_cancel(&cancel_token) => None,
                        d = approval_broker.rearm_approval(existing, promote_schema) => Some(d),
                    }
                } else {
                    tokio::select! {
                        _ = wait_optional_cancel(&cancel_token) => None,
                        (_, d) = approval_broker.request_approval_with_position(
                            &run.trace_id,
                            &run.session_id,
                            &run.workspace_id,
                            BUILTIN_EVOLVE_WORKFLOW_NAME,
                            "promote_changes",
                            CANDIDATE_PROMOTE,
                            promote_args.clone(),
                            promote_schema,
                            Some("s:promote_changes#v1/a:1/approval"),
                            approval_timeout_ms,
                        ) => Some(d),
                    }
                };
                let _ = store
                    .update_run_status(&run.trace_id, RunStatus::Running)
                    .await;
                res
            };

            let call_id = format!("call_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
            match decision_opt {
                None => {
                    approval_broker.cancel_for_trace(&run.trace_id).await;
                    let _ = discard_candidate(
                        &store,
                        &marklet_home,
                        &workspace.id,
                        &candidate.candidate_id,
                    )
                    .await;
                    let err_msg = "Cancelled by user".to_string();
                    run.status = RunStatus::Cancelled;
                    run.error = Some(err_msg.clone());
                    step_record.status = RunStatus::Cancelled;
                    step_record.error = Some(err_msg);
                }
                Some(decision) if !decision.approved => {
                    let _ = discard_candidate(
                        &store,
                        &marklet_home,
                        &workspace.id,
                        &candidate.candidate_id,
                    )
                    .await;
                    let reason = decision
                        .reason
                        .unwrap_or_else(|| "Rejected by reviewer".to_string());
                    let err_msg = format!("Approval rejected: {reason}");
                    run.status = RunStatus::Rejected;
                    run.error = Some(err_msg.clone());
                    step_record.status = RunStatus::Rejected;
                    step_record.error = Some(err_msg);
                    step_record.tool_calls.push(ToolCallTrace {
                        call_id,
                        tool_name: CANDIDATE_PROMOTE.to_string(),
                        arguments: promote_args,
                        output_summary: format!("APPROVAL_DENIED: {reason}"),
                        status: "rejected".to_string(),
                        latency_ms: step_start.elapsed().as_millis() as u64,
                        require_approval: true,
                        ..Default::default()
                    });
                }
                Some(_) => {
                    match promote_candidate(
                        &store,
                        &marklet_home,
                        &workspace,
                        &candidate.candidate_id,
                        None,
                    )
                    .await
                    {
                        Ok(rev_detail) => {
                            let out_json = serde_json::to_value(&rev_detail.revision).ok();
                            let out_text = serde_json::to_string_pretty(&rev_detail.revision)
                                .unwrap_or_default();
                            let redacted_out = redactor.redact_str(&out_text);
                            run.status = RunStatus::Completed;
                            run.final_output = Some(redacted_out.clone());
                            step_record.status = RunStatus::Completed;
                            step_record.output_text = redacted_out.clone();
                            step_record.output_json = out_json;
                            step_record.tool_calls.push(ToolCallTrace {
                                call_id,
                                tool_name: CANDIDATE_PROMOTE.to_string(),
                                arguments: promote_args,
                                output_summary: truncate_chars(&redacted_out, 300),
                                status: "completed".to_string(),
                                latency_ms: step_start.elapsed().as_millis() as u64,
                                require_approval: true,
                                ..Default::default()
                            });
                        }
                        Err(err) => {
                            let _ = discard_candidate(
                                &store,
                                &marklet_home,
                                &workspace.id,
                                &candidate.candidate_id,
                            )
                            .await;
                            let redacted_err = redactor.redact_str(&err);
                            run.status = RunStatus::Failed;
                            run.error = Some(redacted_err.clone());
                            step_record.status = RunStatus::Failed;
                            step_record.error = Some(redacted_err.clone());
                            step_record.tool_calls.push(ToolCallTrace {
                                call_id,
                                tool_name: CANDIDATE_PROMOTE.to_string(),
                                arguments: promote_args,
                                output_summary: truncate_chars(&redacted_err, 300),
                                status: "failed".to_string(),
                                latency_ms: step_start.elapsed().as_millis() as u64,
                                require_approval: true,
                                ..Default::default()
                            });
                        }
                    }
                }
            }

            step_record.latency_ms = step_start.elapsed().as_millis() as u64;
            step_record.finished_at = Some(Utc::now().to_rfc3339());
            if step_record.id > 0 {
                let _ = store.finish_step(&step_record).await;
            }
            let _ = events_tx.send(RunEvent::StepFinished {
                trace_id: run.trace_id.clone(),
                session_id: run.session_id.clone(),
                step: step_record,
            });

            run.latency_ms = if is_recovering {
                DateTime::parse_from_rfc3339(&run.started_at)
                    .map(|dt| (Utc::now() - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
                    .unwrap_or_else(|_| run_start.elapsed().as_millis() as u64)
            } else {
                run_start.elapsed().as_millis() as u64
            };
            run.finished_at = Some(Utc::now().to_rfc3339());
            if let Ok(Some(latest)) = store.get_run_record(&run.trace_id).await {
                run.recovery_events = latest.recovery_events;
            }
            let _ = store.finish_run(&run).await;
            let _ = events_tx.send(RunEvent::RunFinished {
                run,
                autorun_streak: None,
            });
        })
        .await;
}

async fn dispatch_in_core_evolve_revert(
    params: &ExecuteRunParams,
    candidate: CandidateDetail,
    revision_id: &str,
    revision_summary: &str,
    notify_tool: Option<&str>,
    notify_args: Option<&Value>,
) -> Result<(String, String, String), String> {
    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let target_display = if candidate.target_workflow.trim().is_empty() {
        "(workspace snapshot)".to_string()
    } else {
        candidate.target_workflow.clone()
    };

    let raw_input = json!({
        "candidate_id": candidate.candidate_id,
        "target_workflow": target_display,
        "requirement": format!("Revert revision {revision_id}: {revision_summary}"),
        "revert_of_revision_id": revision_id,
    });
    let run_origin = RunOrigin::new("manual", None);
    let actor = Actor::default_for_origin("manual", Some("evolve-revert"));
    let initial_preview = RunRecord {
        trace_id: trace_id.clone(),
        session_id: session_id.clone(),
        workspace_id: params.workspace.id.clone(),
        workspace_name: params.workspace.name.clone(),
        workflow_name: BUILTIN_EVOLVE_WORKFLOW_NAME.to_string(),
        source: "evolve-revert".to_string(),
        origin: run_origin,
        actor,
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Running,
        input_json: params.redactor.redact_json(&raw_input),
        final_output: None,
        error: None,
        total_tokens: Default::default(),
        latency_ms: 0,
        started_at: Utc::now().to_rfc3339(),
        finished_at: None,
        recovery_events: Vec::new(),
    };

    params.store.insert_run(&initial_preview).await?;
    let lease_meta = current_lease_meta();
    let lease_exp = lease_meta
        .lease_ttl_ms
        .map(|ttl| (Utc::now() + chrono::Duration::milliseconds(ttl as i64)).to_rfc3339());
    let _ = params
        .store
        .set_run_lease_and_meta(
            &initial_preview.trace_id,
            lease_meta.executor_id.as_deref(),
            lease_exp.as_deref(),
            None,
        )
        .await;

    let cand_id = candidate.candidate_id.clone();
    let (events_tx, fwd_handle) = spawn_in_core_evolve_event_forwarder(
        params,
        cand_id.clone(),
        target_display,
        notify_tool.map(str::to_string),
        notify_args.cloned(),
    );

    let approval_params = CandidatePromoteApprovalParams {
        store: params.store.clone(),
        marklet_home: params.resolver.marklet_home().to_path_buf(),
        workspace: params.workspace.clone(),
        redactor: params.redactor.clone(),
        approval_broker: params.approval_broker.clone(),
        events_tx,
        approval_timeout_ms: params.approval_timeout_ms,
        cancel_token: None,
        candidate,
        run: initial_preview,
        rearm_approval: None,
        already_decided_approval: None,
        recovery_info: None,
    };

    tokio::spawn(async move {
        run_candidate_promote_approval_run(approval_params).await;
        let _ = fwd_handle.await;
    });

    Ok((trace_id, session_id, cand_id))
}

fn is_su_help_arg(arg: &str) -> bool {
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        return true;
    }
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "help"
            | "帮助"
            | "说明"
            | "菜单"
            | "命令"
            | "指令"
            | "用法"
            | "使用说明"
            | "?"
            | "？"
            | "-h"
            | "--help"
    )
}

fn is_su_history_arg(arg: &str) -> bool {
    matches!(
        arg.trim().to_ascii_lowercase().as_str(),
        "历史" | "版本" | "修订" | "状态" | "history" | "revisions" | "status"
    )
}

fn parse_su_revert_arg(arg: &str) -> Option<Option<String>> {
    let trimmed = arg.trim();
    for prefix in ["回退", "恢复", "回滚", "revert", "rollback"] {
        let matched = if prefix.is_ascii() {
            trimmed
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
        } else {
            trimmed.starts_with(prefix)
        };
        if !matched {
            continue;
        }
        let rest = &trimmed[prefix.len()..];
        if rest.is_empty() {
            return Some(None);
        }
        let first_ch = rest.chars().next()?;
        if !first_ch.is_whitespace() {
            continue;
        }
        let id_part = rest.trim();
        if id_part.is_empty() {
            return Some(None);
        }
        if id_part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Some(Some(id_part.to_string()));
        }
        return None;
    }
    None
}

fn list_workspace_workflow_names(wf_dir: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    for entry in crate::testing::load_unique_workspace_workflows(wf_dir) {
        let name = entry.canonical_name.trim().to_string();
        if !name.is_empty() && resolve_builtin_workflow(&name).is_none() {
            names.insert(name);
        }
    }
    names.into_iter().collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSuQuery {
    target_workflow: Option<String>,
    question: String,
    explicit: bool,
}

fn looks_like_readonly_su_question(text: &str) -> bool {
    let primary = text
        .split("\n[企微引用消息]")
        .next()
        .unwrap_or(text)
        .trim();
    if primary.is_empty() {
        return false;
    }
    let lower = primary.to_ascii_lowercase();

    let mutation_keywords = [
        "修改",
        "优化",
        "改动",
        "更改",
        "改成",
        "改为",
        "变更",
        "新增",
        "加一个",
        "加个",
        "增加",
        "添加",
        "加上",
        "补充",
        "删除",
        "删掉",
        "移除",
        "去掉",
        "调整",
        "修复",
        "重构",
        "重命名",
        "替换",
        "改一下",
        "优化一下",
        "帮我改",
        "提取出来",
        "末尾补充",
        "modify ",
        "update ",
        "refactor ",
        "fix ",
        "remove ",
        "delete ",
    ];
    if mutation_keywords.iter().any(|kw| lower.contains(kw)) {
        return false;
    }

    let interrogative_phrases = [
        "哪个工作流",
        "哪一个工作流",
        "哪个脚本",
        "哪个工具",
        "是哪个",
        "在哪个",
        "在哪里",
        "在哪",
        "是什么",
        "怎么实现",
        "如何实现",
        "实现逻辑",
        "大致逻辑",
        "大致实现",
        "处理逻辑",
        "工作原理",
        "工作流程",
        "调用链",
        "谁调用",
        "被谁调用",
        "什么时候触发",
        "多久执行",
        "触发条件",
    ];
    if interrogative_phrases.iter().any(|p| primary.contains(p)) {
        return true;
    }

    let query_openers = [
        "帮忙看",
        "帮我看",
        "帮忙查",
        "帮我查",
        "帮忙解释",
        "帮我解释",
        "解释一下",
        "介绍一下",
        "分析一下",
        "what is ",
        "which workflow",
        "how does ",
        "where is ",
    ];
    if query_openers.iter().any(|p| lower.starts_with(p)) {
        return true;
    }

    let ends_with_question = primary.ends_with('?')
        || primary.ends_with('？')
        || primary.ends_with("吗")
        || primary.ends_with("吗？")
        || primary.ends_with("吗?");
    if ends_with_question
        && [
            "逻辑", "流程", "工作流", "怎么", "为什么", "为何", "在哪", "哪个", "哪些",
            "是不是", "对不对", "这样吗", "如何", "what ", "which ", "how ", "where ",
            "why ",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
    {
        return true;
    }

    false
}

fn parse_su_query_mode(
    wf_dir: &Path,
    cmd_target: Option<&str>,
    effective_arg: &str,
) -> Result<Option<ParsedSuQuery>, (bool, String)> {
    let trimmed = effective_arg.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let explicit_prefixes = [
        "查一下",
        "查下",
        "查找",
        "查询",
        "查看",
        "检索",
        "搜索",
        "请问",
        "问一下",
        "问下",
        "找一下",
        "找下",
        "查",
        "问",
        "找",
        "query",
        "search",
        "ask",
        "find",
        "?",
        "？",
    ];

    for prefix in explicit_prefixes {
        let matched = if prefix.is_ascii() {
            trimmed
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
        } else {
            trimmed.starts_with(prefix)
        };
        if !matched {
            continue;
        }
        let after = &trimmed[prefix.len()..];
        let boundary_ok = match prefix {
            "query" | "search" | "ask" | "find" => after.is_empty() || after.chars().next().is_some_and(is_su_delimiter),
            "问" | "找" => after.is_empty() || after.chars().next().is_some_and(|c| is_su_delimiter(c) || c == '@'),
            _ => true,
        };
        if !boundary_ok {
            continue;
        }

        let mut resolved_target = if let Some(raw_t) = cmd_target {
            Some(resolve_workspace_workflow_name(wf_dir, raw_t).map_err(|e| (true, e))?)
        } else {
            None
        };

        let mut rest = after.trim_start_matches(is_su_delimiter).trim().to_string();
        if resolved_target.is_none()
            && let Some(after_at) = rest.strip_prefix('@')
        {
            let (wf_tok, after_wf) = match after_at.find(is_su_delimiter) {
                Some(idx) => (
                    after_at[..idx].trim(),
                    after_at[idx..].trim_start_matches(is_su_delimiter).trim(),
                ),
                None => (after_at.trim(), ""),
            };
            if !wf_tok.is_empty()
                && let Ok(resolved) = resolve_workspace_workflow_name(wf_dir, wf_tok)
            {
                resolved_target = Some(resolved);
                rest = after_wf.to_string();
            }
        }

        if rest.trim().is_empty()
            && let Some(ref wf) = resolved_target
        {
            rest = format!("请说明工作流 `{wf}` 的触发条件、主要步骤与核心实现逻辑。");
        }

        return Ok(Some(ParsedSuQuery {
            target_workflow: resolved_target,
            question: rest,
            explicit: true,
        }));
    }

    if looks_like_readonly_su_question(trimmed) {
        let resolved_target = if let Some(raw_t) = cmd_target {
            Some(resolve_workspace_workflow_name(wf_dir, raw_t).map_err(|e| (true, e))?)
        } else {
            None
        };
        return Ok(Some(ParsedSuQuery {
            target_workflow: resolved_target,
            question: trimmed.to_string(),
            explicit: false,
        }));
    }

    Ok(None)
}

fn format_su_help_reply(wf_dir: &Path, default_target: &str) -> String {
    let workflows = list_workspace_workflow_names(wf_dir);
    let wf_list_str = if workflows.is_empty() {
        format!("`{default_target}`")
    } else {
        workflows
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let sample_wf = workflows
        .iter()
        .find(|n| n.as_str() != default_target)
        .map(String::as_str)
        .unwrap_or(default_target);

    format!(
        "### `/su` 指令使用指南\n\n\
1. **优化默认工作流及下游调用树**（后台隔离修改 + L1/L2/L3 三层校验，需群内或工作台审批切换）\n\
- `/su 把超时日志的 trace_id 也提取出来`\n\
- `/su 回答末尾补充下一步排查建议`\n\n\
2. **指定目标工作流定向优化**（使用 `@工作流名` 精确定位）\n\
- `/su @{sample_wf} 优化输出结构并补充单元测试`\n\
- 当前可用工作流：{wf_list_str}（默认目标：`{default_target}`）\n\n\
3. **只读检索工作区工作流与脚本逻辑**（不修改文件、免审批，直接群内答疑）\n\
- `/su 查 某提醒或功能是哪个工作流，大致实现逻辑是什么`\n\
- `/su 某功能是哪个工作流，大致逻辑这样吗`\n\
- `/su @工作流名 查 这个工作流有哪些步骤和工具`\n\n\
4. **查看修订历史与待审批候选**（免审批，零 Token）\n\
- `/su 历史` / `/su 版本`\n\n\
5. **校验回退历史版本**（先经隔离候选 L1/L2 校验防共享脚本冲突，需审批切换）\n\
- `/su 回退`（回退最近一次变更）\n\
- `/su 回退 <revision_id>`\n\n\
6. **群内回复审批**（仅限管理员本人）\n\
- `/授权` 或 `/授权 <cand_id>`：批准切换上线（或放行提权试跑）\n\
- `/回复 <说明或JSON>` 或 `/回复 <cand_id> <说明或JSON>`：补充需求澄清或试跑样例输入\n\
- `/拒绝` 或 `/拒绝 <原因>`：放弃候选修改，线上保持不变\n\n\
直接发送 `/su` 或 `/su 帮助` 可随时查看本说明。\n🌳 [AI]"
    )
}

fn format_revision_timestamp(raw: &str) -> String {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| {
            dt.with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M:%S UTC")
                .to_string()
        })
        .unwrap_or_else(|_| raw.to_string())
}

pub(super) async fn hydrate_human_input_candidate_fields(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    inp: &mut HumanInputRequestRecord,
) {
    let mut cand_id = inp
        .candidate_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut target_wf = inp
        .target_workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if (cand_id.is_none() || target_wf.is_none())
        && let Ok(Some(run_rec)) = store.get_run_record(&inp.trace_id).await
    {
        if cand_id.is_none() {
            cand_id = run_rec
                .input_json
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if target_wf.is_none() {
            target_wf = run_rec
                .input_json
                .get("target_workflow")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }
    if target_wf.is_none()
        && let Some(ref cid) = cand_id
        && let Ok(det) = get_candidate(store, marklet_home, workspace_id, cid).await
        && !det.target_workflow.trim().is_empty()
    {
        target_wf = Some(det.target_workflow);
    }
    inp.candidate_id = cand_id;
    inp.target_workflow = target_wf;
}

async fn format_su_history_reply(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
) -> Result<(String, usize, usize), String> {
    let now = Utc::now();
    let all_pending = store.list_pending_approvals().await?;
    let pending: Vec<ApprovalRequestRecord> = all_pending
        .into_iter()
        .filter(|apr| {
            apr.workspace_id == workspace_id
                && apr.status == ApprovalStatus::Pending
                && (apr.workflow_name == BUILTIN_EVOLVE_WORKFLOW_NAME
                    || apr.tool_name.starts_with("candidate."))
                && DateTime::parse_from_rfc3339(&apr.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) > now)
                    .unwrap_or(false)
        })
        .collect();

    let all_pending_inputs = store.list_pending_human_inputs().await?;
    let mut pending_inputs: Vec<HumanInputRequestRecord> = all_pending_inputs
        .into_iter()
        .filter(|inp| {
            inp.workspace_id == workspace_id
                && inp.workflow_name == BUILTIN_EVOLVE_WORKFLOW_NAME
                && DateTime::parse_from_rfc3339(&inp.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) > now)
                    .unwrap_or(false)
        })
        .collect();
    for inp in &mut pending_inputs {
        hydrate_human_input_candidate_fields(store, marklet_home, workspace_id, inp).await;
    }

    let total_pending = pending.len() + pending_inputs.len();
    let revisions = list_revisions(store, workspace_id, None, 5).await?;

    let mut lines = vec![
        "### `/su` 工作流修订与审批状态".to_string(),
        String::new(),
        format!("**待审批候选（{total_pending}）**"),
    ];

    if total_pending == 0 {
        lines.push("- 暂无待审批候选".to_string());
    } else {
        for apr in &pending {
            let cand_id = apr
                .arguments
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(apr.approval_id.as_str());
            let mut target_wf = apr
                .arguments
                .get("target_workflow")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if target_wf.is_none()
                && !cand_id.is_empty()
                && let Ok(det) = get_candidate(store, marklet_home, workspace_id, cand_id).await
                && !det.target_workflow.trim().is_empty()
            {
                target_wf = Some(det.target_workflow);
            }
            let target_str = target_wf.unwrap_or_else(|| "-".to_string());
            let stage = match apr.tool_name.as_str() {
                CANDIDATE_PROMOTE => "待上线审批 (candidate.promote)".to_string(),
                CANDIDATE_APPROVE_ESCALATION => {
                    "待权限升级审批 (candidate.approve_escalation)".to_string()
                }
                other => other.to_string(),
            };
            lines.push(format!(
                "- `{cand_id}` | 目标：`{target_str}` | 阶段：{stage}（`/授权 {cand_id}` 或 `/拒绝 {cand_id}`）"
            ));
        }

        for inp in &pending_inputs {
            let display_id = inp
                .candidate_id
                .as_deref()
                .unwrap_or(inp.request_id.as_str());
            let target_str = inp.target_workflow.as_deref().unwrap_or("-");
            let stage = match inp.step_id.as_str() {
                "ask_clarification" => "待补充澄清 (ask_clarification)".to_string(),
                "ask_sample_input" => "待补充试跑入参 (ask_sample_input)".to_string(),
                other => format!("待补充输入 ({other})"),
            };
            lines.push(format!(
                "- `{display_id}` | 目标：`{target_str}` | 阶段：{stage}（`/回复 {display_id} <内容>` 或 `/拒绝 {display_id}`）"
            ));
        }
    }

    lines.push(String::new());
    lines.push(format!("**最近修订历史（{}）**", revisions.len()));
    if revisions.is_empty() {
        lines.push("- 暂无历史修订记录".to_string());
    } else {
        for rev in &revisions {
            let target_str = rev
                .target_workflow
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("-");
            let ts = format_revision_timestamp(&rev.created_at);
            let sum = truncate_chars(rev.summary.trim(), 80);
            lines.push(format!(
                "- `{}` | `{}` | `{}` | {} 文件 | {} | {}",
                rev.revision_id,
                rev.kind.as_str(),
                target_str,
                rev.changed_files.len(),
                ts,
                sum
            ));
        }
    }

    lines.push(String::new());
    lines.push("可使用 `/su 回退` 或 `/su 回退 <revision_id>` 发起校验回退。\n🌳 [AI]".to_string());
    Ok((lines.join("\n"), total_pending, revisions.len()))
}

fn format_revert_verification_errors(cand: &CandidateDetail) -> String {
    let Some(ref v) = cand.verification else {
        return "未生成验证报告".to_string();
    };
    let mut parts = Vec::new();
    if !v.l1_errors.is_empty() {
        parts.push(format!("L1 错误: {}", v.l1_errors.join("; ")));
    }
    if !v.l2_eval_regressions.is_empty() {
        parts.push(format!("L2 回归: {}", v.l2_eval_regressions.join("; ")));
    }
    if !v.l2_passed && v.l2_eval_regressions.is_empty() {
        if let Some(ref s) = v.l2_tests_summary {
            parts.push(format!("L2 测试未通过: {s}"));
        } else {
            parts.push("L2 测试未通过".to_string());
        }
    }
    if let Some(ref err) = v.l3_trial_error {
        parts.push(format!("L3 试跑错误: {err}"));
    } else if let Some(ref reason) = v.l3_skipped_reason
        && !v.l3_passed
    {
        parts.push(format!("L3/校验中止: {reason}"));
    }
    if parts.is_empty() {
        "候选校验未通过".to_string()
    } else {
        truncate_chars(&parts.join(" | "), 500)
    }
}

fn validate_evolve_notify_args(args: &Value) -> Result<(Option<String>, Option<Value>), (bool, String)> {
    let notify_args = match args.get("notify_args") {
        None | Some(Value::Null) => None,
        Some(v) if v.is_object() => Some(v.clone()),
        Some(_) => {
            return Err((true, "notify_args must be a JSON object".to_string()));
        }
    };
    let notify_tool = non_empty_str(args, "notify_tool").map(str::to_string);
    Ok((notify_tool, notify_args))
}

async fn execute_builtin_evolve_inner(
    params: &ExecuteRunParams,
    run: &RunRecord,
    args: &Value,
) -> Result<Value, (bool, String)> {
    let sender = non_empty_str(args, "sender").unwrap_or("").trim().to_string();
    let allowed_senders = parse_string_list(args.get("allowed_senders"));
    if !is_sender_allowed(&sender, &allowed_senders) {
        return Ok(json!({
            "dispatched": false,
            "should_reply": false,
            "action": "skipped",
            "skipped_reason": "unauthorized_sender",
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": "",
            "requirement": "",
            "seed_run_id": "",
            "reply_message": "",
        }));
    }

    // Prioritize parsing `command` (when non-empty) BEFORE falling back to `requirement`
    // so workflow `input_schema` defaults on `question` never clobber bare `command: "/su"`.
    let raw_cmd = non_empty_str(args, "command");
    let raw_req = non_empty_str(args, "requirement");
    let parsed = raw_cmd.or(raw_req).map(parse_su_command);
    let cmd_target = parsed
        .as_ref()
        .and_then(|p| p.target_workflow.as_deref());
    let effective_arg = parsed
        .as_ref()
        .map(|p| p.requirement.trim())
        .unwrap_or("")
        .to_string();

    let wf_dir = Path::new(&params.workspace.path).join("workflows");
    let raw_default = non_empty_str(args, "default_workflow").unwrap_or(run.workflow_name.as_str());
    let default_target = resolve_workspace_workflow_name(&wf_dir, raw_default)
        .unwrap_or_else(|_| raw_default.to_string());

    // Mode A — Help
    if is_su_help_arg(&effective_arg) {
        let reply_message = format_su_help_reply(&wf_dir, &default_target);
        return Ok(json!({
            "dispatched": false,
            "should_reply": true,
            "action": "help",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": default_target,
            "requirement": effective_arg,
            "seed_run_id": "",
            "reply_message": reply_message,
        }));
    }

    // Mode B — History & Pending Status
    if is_su_history_arg(&effective_arg) {
        let (reply_message, pending_count, revision_count) = format_su_history_reply(
            &params.store,
            params.resolver.marklet_home(),
            &params.workspace.id,
        )
        .await
        .map_err(|e| (false, e))?;
        return Ok(json!({
            "dispatched": false,
            "should_reply": true,
            "action": "history",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": "",
            "requirement": effective_arg,
            "seed_run_id": "",
            "pending_count": pending_count,
            "revision_count": revision_count,
            "reply_message": reply_message,
        }));
    }

    let (notify_tool, notify_args) = validate_evolve_notify_args(args)?;
    if let Some(ref tool) = notify_tool {
        validate_evolve_notify_tool(&params.registry, tool, notify_args.as_ref())
            .await
            .map_err(|e| (true, e))?;
    }

    // Mode C — Validated Chat-Gated Revert
    if let Some(explicit_rev_opt) = parse_su_revert_arg(&effective_arg) {
        let (rev_id, mode, rev_summary) = match explicit_rev_opt {
            Some(id) => match get_revision(&params.store, &params.workspace.id, &id).await {
                Ok(det) => {
                    let m = if matches!(
                        det.revision.kind,
                        RevisionKind::Baseline | RevisionKind::Manual
                    ) {
                        RevertMode::RestoreSnapshot
                    } else {
                        RevertMode::UndoRevision
                    };
                    (det.revision.revision_id, m, det.revision.summary)
                }
                Err(err) => {
                    let reply_message = format!(
                        "### `/su` 版本回退已阻止\n\n目标版本：`{id}`\n原因：{err}\n在线工作流文件未做任何修改；可发送 `/su 历史` 查看可回退版本。\n🌳 [AI]"
                    );
                    return Ok(json!({
                        "dispatched": false,
                        "should_reply": true,
                        "action": "revert_blocked",
                        "skipped_reason": "revision_not_found",
                        "sender": sender,
                        "candidate_id": "",
                        "trace_id": "",
                        "session_id": "",
                        "target_workflow": "",
                        "revision_id": id,
                        "requirement": effective_arg,
                        "seed_run_id": "",
                        "reply_message": reply_message,
                    }));
                }
            },
            None => {
                let revs = list_revisions(&params.store, &params.workspace.id, None, 50)
                    .await
                    .map_err(|e| (false, e))?;
                let Some(chosen) = revs
                    .iter()
                    .find(|r| r.kind == RevisionKind::Promoted)
                    .or_else(|| revs.first())
                else {
                    let reply_message = "### `/su` 版本回退\n\n当前工作区暂无可回退的修订记录。可先通过 `/su <需求>` 完成优化上线或创建版本快照。\n🌳 [AI]".to_string();
                    return Ok(json!({
                        "dispatched": false,
                        "should_reply": true,
                        "action": "revert_empty",
                        "skipped_reason": "no_revisions",
                        "sender": sender,
                        "candidate_id": "",
                        "trace_id": "",
                        "session_id": "",
                        "target_workflow": "",
                        "revision_id": "",
                        "requirement": effective_arg,
                        "seed_run_id": "",
                        "reply_message": reply_message,
                    }));
                };
                let m = if matches!(chosen.kind, RevisionKind::Baseline | RevisionKind::Manual) {
                    RevertMode::RestoreSnapshot
                } else {
                    RevertMode::UndoRevision
                };
                (chosen.revision_id.clone(), m, chosen.summary.clone())
            }
        };

        let staged = match stage_revert_candidate(
            &params.store,
            params.resolver.marklet_home(),
            &params.workspace,
            &params.models,
            params.default_model.as_deref(),
            &params.resolver,
            &params.redactor,
            &rev_id,
            mode,
        )
        .await
        {
            Ok(cand) => cand,
            Err(err) => {
                let skipped = if err.starts_with("revert_conflict:") {
                    "revert_conflict"
                } else {
                    "revert_stage_error"
                };
                let reply_message = format!(
                    "### `/su` 版本回退已阻止\n\n目标版本：`{rev_id}`\n原因：{err}\n在线工作流文件未做任何修改；如因共享脚本被后续修改导致冲突，可先发送 `/su 历史` 查看修订或恢复基准快照。\n🌳 [AI]"
                );
                return Ok(json!({
                    "dispatched": false,
                    "should_reply": true,
                    "action": "revert_blocked",
                    "skipped_reason": skipped,
                    "sender": sender,
                    "candidate_id": "",
                    "trace_id": "",
                    "session_id": "",
                    "target_workflow": "",
                    "revision_id": rev_id,
                    "requirement": effective_arg,
                    "seed_run_id": "",
                    "reply_message": reply_message,
                }));
            }
        };

        let passed = staged.verification.as_ref().is_some_and(|v| v.passed);
        if !passed {
            let err_summary = format_revert_verification_errors(&staged);
            let _ = discard_candidate(
                &params.store,
                params.resolver.marklet_home(),
                &params.workspace.id,
                &staged.candidate_id,
            )
            .await;
            let reply_message = format!(
                "### `/su` 版本回退校验未通过（已拦截）\n\n目标版本：`{rev_id}`\n校验问题：{err_summary}\n在线工作流文件未做任何修改。\n🌳 [AI]"
            );
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "revert_blocked",
                "skipped_reason": "verification_failed",
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": staged.target_workflow,
                "revision_id": rev_id,
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        if staged.diffs.is_empty() {
            let _ = discard_candidate(
                &params.store,
                params.resolver.marklet_home(),
                &params.workspace.id,
                &staged.candidate_id,
            )
            .await;
            let reply_message = format!(
                "### `/su` 版本回退提示\n\n目标版本：`{rev_id}` 与当前工作区文件完全一致，无需变更。\n🌳 [AI]"
            );
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "revert_blocked",
                "skipped_reason": "no_changes",
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": staged.target_workflow,
                "revision_id": rev_id,
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        let target_wf = staged.target_workflow.clone();
        let target_display = if target_wf.trim().is_empty() {
            "(workspace snapshot)".to_string()
        } else {
            target_wf.clone()
        };
        let diff_count = staged.diffs.len();
        let cand_id = staged.candidate_id.clone();

        let (trace_id, session_id, candidate_id) =
            if let Some(dispatcher) = effective_evolve_dispatcher(params).await {
                let res = dispatcher
                    .dispatch_evolve_revert(EvolveRevertDispatchRequest {
                        workspace_id: params.workspace.id.clone(),
                        candidate_id: cand_id,
                        target_workflow: target_wf.clone(),
                        revision_id: rev_id.clone(),
                        revision_summary: rev_summary,
                        notify_tool: notify_tool.clone(),
                        notify_args: notify_args.clone(),
                    })
                    .await
                    .map_err(|e| (false, e))?;
                (res.trace_id, res.session_id, res.candidate_id)
            } else {
                dispatch_in_core_evolve_revert(
                    params,
                    staged,
                    &rev_id,
                    &rev_summary,
                    notify_tool.as_deref(),
                    notify_args.as_ref(),
                )
                .await
                .map_err(|e| (false, e))?
            };

        let reply_message = format!(
            "已暂存版本回退候选并校验通过（目标版本：`{rev_id}`，目标工作流：`{target_display}`，候选：`{candidate_id}`，变更文件：{diff_count} 个）。\n请管理员回复 `/授权 {candidate_id}`（或 `/授权`）确认回退上线，或回复 `/拒绝` 取消；也可到 Marklet 工作台审批。\n🌳 [AI]"
        );

        if args.get("notify").and_then(|v| v.as_bool()).unwrap_or(true) {
            let subtitle = format!("版本：{rev_id} | 候选：{candidate_id}");
            let _ = dispatch_desktop_notification(
                &candidate_id,
                "Marklet 工作流版本回退待审批",
                &subtitle,
                &reply_message,
                false,
                None,
                &params.redactor,
            )
            .await;
        }

        return Ok(json!({
            "dispatched": true,
            "should_reply": true,
            "action": "revert",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": candidate_id,
            "trace_id": trace_id,
            "session_id": session_id,
            "target_workflow": target_wf,
            "revision_id": rev_id,
            "requirement": effective_arg,
            "seed_run_id": "",
            "reply_message": reply_message,
        }));
    }

    // Mode Q — Read-Only Cross-Workspace Search & Logic Q&A
    if let Some(parsed_query) = parse_su_query_mode(&wf_dir, cmd_target, &effective_arg)? {
        if parsed_query.question.trim().is_empty() {
            let reply_message = "### `/su` 只读检索用法\n\n请补充要检索的关键词或问题（不会修改工作区文件，也无需审批），例如：\n- `/su 查 Team 新转派提醒 这个是哪个工作流，大致实现逻辑是什么`\n- `/su @工作流名 查 这个工作流做了什么`\n🌳 [AI]".to_string();
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "query_help",
                "skipped_reason": Value::Null,
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": parsed_query.target_workflow.unwrap_or_default(),
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        let explicit_target = if let Some(t) = parsed_query.target_workflow {
            Some(t)
        } else if let Some(arg_target) = non_empty_str(args, "target_workflow") {
            Some(resolve_workspace_workflow_name(&wf_dir, arg_target).map_err(|e| (true, e))?)
        } else {
            None
        };

        let seed_run_id = match non_empty_str(args, "seed_run_id") {
            Some(explicit) => Some(explicit.to_string()),
            None => match explicit_target.as_deref() {
                Some(tw) => resolve_latest_seed_run_id(
                    &params.store,
                    &params.workspace.id,
                    tw,
                    &run.trace_id,
                )
                .await,
                None => None,
            },
        };

        let model = non_empty_str(args, "model").map(str::to_string);
        let (trace_id, session_id) =
            if let Some(dispatcher) = effective_evolve_dispatcher(params).await {
                let res = dispatcher
                    .dispatch_workspace_query(WorkspaceQueryDispatchRequest {
                        workspace_id: params.workspace.id.clone(),
                        question: parsed_query.question.clone(),
                        target_workflow: explicit_target.clone(),
                        seed_run_id: seed_run_id.clone(),
                        model: model.clone(),
                        notify_tool: notify_tool.clone(),
                        notify_args: notify_args.clone(),
                    })
                    .await
                    .map_err(|e| (false, e))?;
                (res.trace_id, res.session_id)
            } else {
                dispatch_in_core_workspace_query(
                    params,
                    &parsed_query.question,
                    explicit_target.as_deref(),
                    seed_run_id.as_deref(),
                    model.as_deref(),
                    notify_tool.as_deref(),
                    notify_args.as_ref(),
                )
                .await
                .map_err(|e| (false, e))?
            };

        let scope_label = explicit_target
            .as_deref()
            .map(|t| format!("目标：`{t}`"))
            .unwrap_or_else(|| "范围：全工作区".to_string());
        let reply_message = format!(
            "已收到工作流只读检索请求（{scope_label}），正在检索工作流与脚本逻辑，完成后将直接回复。\n🌳 [AI]"
        );

        return Ok(json!({
            "dispatched": true,
            "should_reply": true,
            "action": "query",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": trace_id,
            "session_id": session_id,
            "target_workflow": explicit_target.unwrap_or_default(),
            "requirement": parsed_query.question,
            "seed_run_id": seed_run_id.unwrap_or_default(),
            "reply_message": reply_message,
        }));
    }

    // Mode D — Optimization Requirement
    let raw_target = non_empty_str(args, "target_workflow")
        .or(cmd_target)
        .or_else(|| non_empty_str(args, "default_workflow"))
        .unwrap_or(params.workflow.name.as_str());

    let target_workflow = resolve_workspace_workflow_name(&wf_dir, raw_target)
        .map_err(|e| (true, e))?;

    let seed_run_id = match non_empty_str(args, "seed_run_id") {
        Some(explicit) => Some(explicit.to_string()),
        None => {
            resolve_latest_seed_run_id(
                &params.store,
                &params.workspace.id,
                &target_workflow,
                &run.trace_id,
            )
            .await
        }
    };

    let model = non_empty_str(args, "model").map(str::to_string);
    let (trace_id, session_id, candidate_id) =
        if let Some(dispatcher) = effective_evolve_dispatcher(params).await {
            let res = dispatcher
                .dispatch_evolve(EvolveDispatchRequest {
                    workspace_id: params.workspace.id.clone(),
                    target_workflow: target_workflow.clone(),
                    requirement: effective_arg.clone(),
                    seed_run_id: seed_run_id.clone(),
                    model: model.clone(),
                    notify_tool: notify_tool.clone(),
                    notify_args: notify_args.clone(),
                })
                .await
                .map_err(|e| (false, e))?;
            (res.trace_id, res.session_id, res.candidate_id)
        } else {
            dispatch_in_core_evolve(
                params,
                &target_workflow,
                &effective_arg,
                seed_run_id.as_deref(),
                model.as_deref(),
                notify_tool.as_deref(),
                notify_args.as_ref(),
            )
            .await
            .map_err(|e| (false, e))?
        };

    let reply_message = format!(
        "已生成工作流优化任务（目标：{target_workflow}，候选：{candidate_id}），后台校验通过后请到 Marklet 工作台审批切换。"
    );

    if args.get("notify").and_then(|v| v.as_bool()).unwrap_or(true) {
        let subtitle = format!("目标：{target_workflow} | 候选：{candidate_id}");
        let _ = dispatch_desktop_notification(
            &candidate_id,
            "Marklet 工作流优化已触发",
            &subtitle,
            &reply_message,
            false,
            None,
            &params.redactor,
        )
        .await;
    }

    Ok(json!({
        "dispatched": true,
        "should_reply": true,
        "action": "evolve",
        "skipped_reason": Value::Null,
        "sender": sender,
        "candidate_id": candidate_id,
        "trace_id": trace_id,
        "session_id": session_id,
        "target_workflow": target_workflow,
        "requirement": effective_arg,
        "seed_run_id": seed_run_id.unwrap_or_default(),
        "reply_message": reply_message,
    }))
}

pub(super) fn normalize_builtin_optional_args(schema: &Value, args: &Value) -> Value {
    let Some(obj) = args.as_object() else {
        return args.clone();
    };
    let props = schema.get("properties").and_then(|v| v.as_object());
    let mut out = serde_json::Map::with_capacity(obj.len());
    for (k, v) in obj {
        let ptype = props
            .and_then(|p| p.get(k))
            .and_then(|s| s.get("type"))
            .and_then(|t| t.as_str());
        match ptype {
            Some("array") => match v {
                Value::Null => continue,
                Value::String(s) if s.trim().is_empty() => continue,
                Value::String(_) => {
                    let items: Vec<Value> = parse_string_list(Some(v))
                        .into_iter()
                        .map(Value::String)
                        .collect();
                    out.insert(k.clone(), Value::Array(items));
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("boolean") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if t.eq_ignore_ascii_case("true") {
                        out.insert(k.clone(), Value::Bool(true));
                    } else if t.eq_ignore_ascii_case("false") {
                        out.insert(k.clone(), Value::Bool(false));
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("number" | "integer") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if let Ok(n) = t.parse::<f64>()
                        && n.is_finite()
                        && let Some(num) = serde_json::Number::from_f64(n)
                    {
                        out.insert(k.clone(), Value::Number(num));
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("object") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if t.starts_with('{')
                        && let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(t)
                    {
                        out.insert(k.clone(), parsed);
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("string") => {
                if !v.is_null() {
                    out.insert(k.clone(), v.clone());
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

pub(super) async fn execute_builtin_evolve(
    params: &ExecuteRunParams,
    run: &RunRecord,
    args: &Value,
) -> ToolDetailedResult {
    let t0 = Instant::now();
    if params.workflow.is_builtin {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(FORBIDDEN_BUILTIN_EVOLVE_ERR.to_string()),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let effective_args = if let Some(def) = builtin_tool_defs()
        .into_iter()
        .find(|d| d.name == BUILTIN_EVOLVE)
    {
        let normalized = normalize_builtin_optional_args(&def.parameters, args);
        if let Err(err) = validate_tool_args(&def.parameters, &normalized) {
            return ToolDetailedResult {
                outcome: ToolExecOutcome::ValidationError(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: t0.elapsed().as_millis() as u64,
                sql_trace: None,
            };
        }
        normalized
    } else {
        args.clone()
    };

    let outcome = match execute_builtin_evolve_inner(params, run, &effective_args).await {
        Ok(val) => {
            let redacted = params.redactor.redact_json(&val);
            ToolExecOutcome::Success(redacted.to_string())
        }
        Err((is_validation, msg)) => {
            if is_validation {
                ToolExecOutcome::ValidationError(msg)
            } else {
                ToolExecOutcome::Error(msg)
            }
        }
    };

    ToolDetailedResult {
        outcome,
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
        sql_trace: None,
    }
}
