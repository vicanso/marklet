use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::config::actors::Actor;
use crate::config::connections::load_connections_yaml;
use crate::config::models::ModelKind;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{parse_tools_yaml, ToolType, TsRuntime};
use crate::config::workflow::{
    extract_workflow_call_targets, parse_workflow_markdown, resolve_builtin_workflow,
    ParsedWorkflow, StepDefinition, StepType, BUILTIN_EVOLVE_WORKFLOW_NAME,
};
use crate::evolution::{
    apply_candidate_changes, approve_candidate_escalation, collect_workspace_mutable_files,
    detect_candidate_escalations, get_candidate, promote_candidate, read_candidate_file,
    stage_candidate, verify_candidate, CandidateDetail, CandidateStatus, VerifyCandidateOptions,
};
use crate::registry::bash::{truncate_chars, validate_tool_args, ToolExecOutcome};
use crate::registry::builtins::{
    builtin_tool_defs, dispatch_desktop_notification, BUILTIN_APPROVAL, BUILTIN_EVOLVE,
};
use crate::registry::ts_modules::{resolve_sandbox_bundle, TsEntry};
use crate::registry::{ToolDetailedResult, ToolRegistry, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::{RunListFilter, TursoStore};

use super::super::events::{ApprovalRequestRecord, RunEvent, RunOrigin, RunRecord, RunStatus};
use super::budget_and_input::{
    apply_input_defaults, current_eval_sandbox, current_evolve_dispatcher, current_lease_meta,
    current_test_sandbox, validate_run_input, EvolveDispatchRequest, EvolveDispatcher,
    ExecuteRunParams, RunExecutionOptions,
};
use super::orchestrator::execute_workflow_run_with_options;

pub const CANDIDATE_INSPECT: &str = "candidate.inspect";
pub const CANDIDATE_READ_FILE: &str = "candidate.read_file";
pub const CANDIDATE_APPLY_CHANGES: &str = "candidate.apply_changes";
pub const CANDIDATE_APPROVE_ESCALATION: &str = "candidate.approve_escalation";
pub const CANDIDATE_VERIFY: &str = "candidate.verify";
pub const CANDIDATE_PROMOTE: &str = "candidate.promote";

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

    let mut tool_yaml_files = BTreeMap::new();
    let mut referenced_scripts = BTreeMap::new();
    let mut all_tool_configs = Vec::new();
    for (path, content) in &mutable_files {
        if path == "config/tools.yaml" || (path.starts_with("config/tools/") && path.ends_with(".yaml")) {
            tool_yaml_files.insert(path.clone(), content.clone());
            if let Ok(tf) = parse_tools_yaml(content, path) {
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
                .is_some_and(|c| is_su_delimiter(c) || c == '@');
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
/// refusing built-in workflows such as `builtin.evolve_workflow`.
pub fn resolve_workspace_workflow_name(wf_dir: &Path, raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("target workflow name is required".to_string());
    }
    if trimmed == BUILTIN_EVOLVE_WORKFLOW_NAME {
        return Err(format!(
            "cannot evolve built-in workflow `{BUILTIN_EVOLVE_WORKFLOW_NAME}`"
        ));
    }
    let clean = trimmed.trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&direct)
            && let Ok(parsed) = parse_workflow_markdown(&raw)
            && !parsed.name.trim().is_empty()
        {
            if parsed.name == BUILTIN_EVOLVE_WORKFLOW_NAME {
                return Err(format!(
                    "cannot evolve built-in workflow `{BUILTIN_EVOLVE_WORKFLOW_NAME}`"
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
                if parsed.name == BUILTIN_EVOLVE_WORKFLOW_NAME {
                    return Err(format!(
                        "cannot evolve built-in workflow `{BUILTIN_EVOLVE_WORKFLOW_NAME}`"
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
        .or(target_workflow)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(approval.workflow_name.as_str());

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
        let summary = detail
            .map(|d| d.summary.as_str())
            .or_else(|| approval.arguments.get("summary").and_then(|v| v.as_str()))
            .unwrap_or("");
        let mut lines = vec![
            "[AI] 🔔 工作流优化等待上线审批".to_string(),
            format!("目标工作流: {target}"),
            format!("候选: {cand_id} (approval: {}, trace: {})", approval.approval_id, approval.trace_id),
        ];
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

/// Formats a terminal `RunFinished` chat message (`✅`, `🚫`, or `❌`) prefixed with `[AI]`.
pub fn format_evolve_finished_chat_message(
    run: &RunRecord,
    candidate: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let target = candidate
        .map(|d| d.target_workflow.as_str())
        .or(target_workflow)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(run.workflow_name.as_str());
    let cand_id = candidate.map(|d| d.candidate_id.as_str()).unwrap_or("-");
    let promoted = candidate.is_some_and(|d| d.status == CandidateStatus::Promoted);

    if run.status == RunStatus::Completed && promoted {
        let summary = candidate
            .map(|d| d.summary.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("候选版本已提升并热加载生效");
        return format!(
            "[AI] ✅ 工作流优化已上线\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n摘要: {}",
            run.trace_id,
            truncate_chars(summary.trim(), 300)
        );
    }

    if run.status == RunStatus::Rejected {
        return format!(
            "[AI] 🚫 工作流优化已拒绝\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n本次候选已放弃，原线上工作流未受影响。",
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
        "[AI] ❌ 工作流优化已取消"
    } else if run.status == RunStatus::Completed {
        "[AI] ❌ 工作流优化未上线（校验未通过或预算耗尽）"
    } else {
        "[AI] ❌ 工作流优化失败"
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
                        RunEvent::RunFinished { run, .. } => {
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

    let raw_cmd = non_empty_str(args, "command");
    let raw_req = non_empty_str(args, "requirement");
    let parsed_cmd = raw_cmd.map(parse_su_command);
    let parsed_req = raw_req.map(parse_su_command);

    let cmd_target = parsed_cmd
        .as_ref()
        .and_then(|p| p.target_workflow.as_deref())
        .or_else(|| parsed_req.as_ref().and_then(|p| p.target_workflow.as_deref()));

    let requirement = if let Some(p_req) = parsed_req.as_ref() {
        if p_req.requirement.is_empty() {
            parsed_cmd
                .as_ref()
                .map(|p| p.requirement.clone())
                .unwrap_or_default()
        } else {
            p_req.requirement.clone()
        }
    } else {
        parsed_cmd
            .as_ref()
            .map(|p| p.requirement.clone())
            .unwrap_or_default()
    };

    let raw_target = non_empty_str(args, "target_workflow")
        .or(cmd_target)
        .or_else(|| non_empty_str(args, "default_workflow"))
        .unwrap_or(params.workflow.name.as_str());

    let wf_dir = Path::new(&params.workspace.path).join("workflows");
    let target_workflow = resolve_workspace_workflow_name(&wf_dir, raw_target)
        .map_err(|e| (true, e))?;

    let trimmed_req = requirement.trim().to_string();
    if trimmed_req.is_empty() {
        return Err((
            true,
            "optimization requirement is required (provide non-empty `command` or `requirement`)"
                .to_string(),
        ));
    }

    let notify_args = match args.get("notify_args") {
        None | Some(Value::Null) => None,
        Some(v) if v.is_object() => Some(v.clone()),
        Some(_) => {
            return Err((true, "notify_args must be a JSON object".to_string()));
        }
    };
    let notify_tool = non_empty_str(args, "notify_tool").map(str::to_string);
    if let Some(ref tool) = notify_tool {
        validate_evolve_notify_tool(&params.registry, tool, notify_args.as_ref())
            .await
            .map_err(|e| (true, e))?;
    }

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
                    requirement: trimmed_req.clone(),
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
                &trimmed_req,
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
        "skipped_reason": Value::Null,
        "sender": sender,
        "candidate_id": candidate_id,
        "trace_id": trace_id,
        "session_id": session_id,
        "target_workflow": target_workflow,
        "requirement": trimmed_req,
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
