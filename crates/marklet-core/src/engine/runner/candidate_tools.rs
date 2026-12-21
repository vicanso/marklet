use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use serde_json::{json, Value};

use crate::config::connections::load_connections_yaml;
use crate::config::tools::parse_tools_yaml;
use crate::config::workflow::{
    extract_workflow_call_targets, parse_workflow_markdown, ParsedWorkflow, StepDefinition,
    StepType,
};
use crate::evolution::{
    apply_candidate_changes, approve_candidate_escalation, collect_workspace_mutable_files,
    detect_candidate_escalations, get_candidate, promote_candidate, read_candidate_file,
    verify_candidate, VerifyCandidateOptions,
};
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};
use crate::registry::{ToolDetailedResult, UnifiedToolInfo, UnifiedToolSource};

use super::super::events::RunRecord;
use super::budget_and_input::ExecuteRunParams;

pub const CANDIDATE_INSPECT: &str = "candidate.inspect";
pub const CANDIDATE_READ_FILE: &str = "candidate.read_file";
pub const CANDIDATE_APPLY_CHANGES: &str = "candidate.apply_changes";
pub const CANDIDATE_APPROVE_ESCALATION: &str = "candidate.approve_escalation";
pub const CANDIDATE_VERIFY: &str = "candidate.verify";
pub const CANDIDATE_PROMOTE: &str = "candidate.promote";

pub(super) const FORBIDDEN_CANDIDATE_PRIMITIVE_ERR: &str =
    "forbidden_builtin_primitive: candidate.* tools are restricted to built-in system workflows";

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

fn non_empty_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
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

    if let Some((_, content, parsed_opt)) = target_entry {
        target_content = Some(content.to_string());
        collect_partial_includes(content, &mut referenced_partials);
        match parsed_opt {
            Some(parsed) => {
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
        if is_ref || !target_parse_errors.is_empty() || referenced_tool_names.is_empty() {
            referenced_tools.push(tc.clone());
        }
        if let Some(script_rel) = tc.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = script_rel.replace('\\', "/").trim_start_matches("./").to_string();
            let candidates = [normalized.clone(), format!("scripts/{normalized}")];
            for key in candidates {
                if let Some(script_body) = mutable_files.get(&key) {
                    if is_ref || !target_parse_errors.is_empty() || referenced_tool_names.is_empty() {
                        referenced_scripts.insert(key, script_body.clone());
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
    let expected_test = format!("workflows/{target_stem}.test.yaml");
    let expected_eval = format!("workflows/{target_stem}.eval.yaml");
    for (path, content) in &mutable_files {
        if path == &expected_test
            || path == &expected_eval
            || (path.starts_with("workflows/")
                && (path.ends_with(".test.yaml") || path.ends_with(".eval.yaml"))
                && content.contains(target_workflow))
        {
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
        params
            .store
            .get_run_detail(seed_id)
            .await
            .ok()
            .flatten()
            .map(|det| summarize_run_detail(&det))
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
                params
                    .store
                    .get_run_detail(&fb.run_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|det| summarize_run_detail(&det))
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

fn summarize_run_detail(det: &crate::engine::events::RunDetail) -> Value {
    let steps: Vec<Value> = det
        .steps
        .iter()
        .map(|s| {
            json!({
                "step_id": s.step_id,
                "step_type": s.step_type,
                "status": s.status.as_str(),
                "error": s.error,
                "output_text": crate::registry::bash::truncate_chars(&s.output_text, 1500),
            })
        })
        .collect();
    json!({
        "trace_id": det.run.trace_id,
        "workflow_name": det.run.workflow_name,
        "status": det.run.status.as_str(),
        "error": det.run.error,
        "input_json": det.run.input_json,
        "final_output": det.run.final_output.as_deref().map(|s| crate::registry::bash::truncate_chars(s, 2000)),
        "steps": steps,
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
