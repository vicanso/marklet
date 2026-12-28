use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use chrono::Utc;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::config::actors::{check_actor_allowed, load_actors_yaml, Actor, ActorKind, ActorsYamlFile};
use crate::config::connections::{load_connections_yaml, ConnectionKind};
use crate::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig,
};
use crate::config::networks::load_networks_file;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{
    load_tools_for_workspace, validate_tools_diagnostics_with_workspace, ToolType, TsRuntime,
};
use crate::config::workflow::{
    collect_workspace_workflow_names_and_contracts, parse_workflow_markdown,
    validate_workflow_with_options, DiagnosticSeverity, ParsedWorkflow, WorkflowValidationOptions,
};
use crate::engine::approval::ApprovalBroker;
use crate::engine::events::{RunEvent, RunOrigin, RunStatus};
use crate::engine::runner::{apply_input_defaults, validate_run_input};
use crate::llm::LiveLlmAdapter;
use crate::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};
use crate::evals::{
    discover_workspace_eval_files, run_workspace_evals, validate_eval_file_with_context,
    EvalCase, EvalExpectation, EvalSandbox, EvalValidationContext, RunWorkspaceEvalsOptions,
};
use crate::registry::ts::check_sandbox_bundle_syntax;
use crate::registry::ts_modules::{resolve_sandbox_bundle, SandboxBundle, TsEntry};
use crate::registry::ToolRegistry;
use crate::store::turso::{RunListFilter, TursoStore, WorkspaceRecord};
use crate::testing::{
    collect_affected_workflows, discover_workspace_test_files, load_unique_workspace_workflows,
    run_workspace_tests, validate_test_file_with_context, RunTestsSummary,
    RunWorkspaceTestsOptions, TestCaseResult, TestValidationContext,
};

use super::candidate::{
    build_candidate_diffs, candidate_dir_path, collect_workspace_mutable_files,
    compute_files_fingerprint, load_stored_candidate_checked, mirror_readonly_context,
};
use super::escalation::{detect_escalations_between_tools, parse_tools_from_file_map_strict};
use super::types::{
    CandidateFileDiff, CandidateStatus, CandidateVerificationReport, EscalationReport,
    FileChangeKind, VerifyCandidateOptions,
};

fn collect_md_paths_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_md_paths_recursive(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

pub(crate) fn compute_unexecuted_side_effect_scripts(diffs: &[CandidateFileDiff]) -> Vec<String> {
    let mut scripts: Vec<String> = diffs
        .iter()
        .filter(|d| {
            d.is_side_effect_script
                && d.kind != FileChangeKind::Deleted
                && d.path.starts_with("scripts/")
        })
        .map(|d| d.path.clone())
        .collect();
    scripts.sort();
    scripts.dedup();
    scripts
}

fn check_missing_required_input_fields(wf: &ParsedWorkflow, input: &Value) -> Vec<String> {
    let Some(schema) = &wf.input_schema else {
        return Vec::new();
    };
    let Some(required) = schema.get("required").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let obj = input.as_object();
    let mut missing = Vec::new();
    for req in required {
        let Some(field) = req.as_str() else {
            continue;
        };
        let is_missing = match obj.and_then(|m| m.get(field)) {
            None | Some(Value::Null) => true,
            _ => false,
        };
        if is_missing {
            missing.push(field.to_string());
        }
    }
    missing
}

pub(crate) async fn resolve_trial_input_for_workflow(
    store: &Arc<TursoStore>,
    workspace_id: &str,
    wf: &ParsedWorkflow,
    target_workflow_hint: &str,
    trial_input: Option<&Value>,
    seed_run_id: Option<&str>,
) -> Result<(Value, bool), String> {
    let explicit = trial_input.filter(|v| !v.is_null());
    if let Some(raw) = explicit {
        return Ok((apply_input_defaults(wf, raw), true));
    }

    if let Some(rid) = seed_run_id.map(str::trim).filter(|s| !s.is_empty()) {
        let run = store
            .get_run_record(rid)
            .await?
            .ok_or_else(|| format!("seed_run_id `{rid}` not found"))?;
        if run.workspace_id != workspace_id {
            return Err(format!(
                "seed_run_id `{rid}` belongs to workspace `{}`, expected `{workspace_id}`",
                run.workspace_id
            ));
        }
        return Ok((apply_input_defaults(wf, &run.input_json), true));
    }

    let mut runs = store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: Some(workspace_id),
            workflow_name: Some(&wf.name),
            include_debug: false,
            top_level: true,
            limit: 1,
            ..Default::default()
        })
        .await?;
    if runs.is_empty() && !target_workflow_hint.is_empty() && target_workflow_hint != wf.name {
        runs = store
            .list_runs_with_filter(&RunListFilter {
                workspace_id: Some(workspace_id),
                workflow_name: Some(target_workflow_hint),
                include_debug: false,
                top_level: true,
                limit: 1,
                ..Default::default()
            })
            .await?;
    }
    if let Some(latest) = runs.into_iter().next() {
        return Ok((apply_input_defaults(wf, &latest.input_json), true));
    }

    let empty = Value::Object(serde_json::Map::new());
    let defaulted = apply_input_defaults(wf, &empty);
    let has_defaults = defaulted
        .as_object()
        .is_some_and(|m| !m.is_empty());
    Ok((defaulted, has_defaults))
}

fn actor_from_pattern(pat: &str, actors_file: &ActorsYamlFile) -> Option<Actor> {
    let trimmed = pat.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "*" {
        return Some(Actor::local());
    }
    if trimmed == "system:*" {
        return Some(Actor {
            kind: ActorKind::System,
            id: "eval".to_string(),
            display_name: None,
            groups: Vec::new(),
        });
    }
    if let Some(group) = trimmed.strip_prefix("group:") {
        let member = actors_file.groups.get(group.trim())?.first()?;
        return actor_from_pattern(member, actors_file);
    }
    if let Some(sys_id) = trimmed.strip_prefix("system:") {
        return Some(Actor {
            kind: ActorKind::System,
            id: sys_id.trim().to_string(),
            display_name: None,
            groups: Vec::new(),
        });
    }
    let user_id = trimmed.strip_prefix("user:").unwrap_or(trimmed).trim();
    Some(Actor {
        kind: ActorKind::User,
        id: user_id.to_string(),
        display_name: None,
        groups: Vec::new(),
    })
}

fn resolve_trial_actor(wf: &ParsedWorkflow, actors_file: &ActorsYamlFile) -> Option<Actor> {
    if wf.allowed_actors.is_empty() {
        return None;
    }
    let local = Actor::local().with_resolved_groups(actors_file);
    if check_actor_allowed(&wf.allowed_actors, &local).is_ok() {
        return None;
    }
    for pat in &wf.allowed_actors {
        if let Some(cand) = actor_from_pattern(pat, actors_file) {
            let resolved = cand.with_resolved_groups(actors_file);
            if check_actor_allowed(&wf.allowed_actors, &resolved).is_ok() {
                return Some(resolved);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub async fn verify_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    models: &BTreeMap<String, ModelConfig>,
    default_model: Option<&str>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    candidate_id: &str,
    opts: VerifyCandidateOptions,
) -> Result<CandidateVerificationReport, String> {
    verify_candidate_boxed(
        store,
        marklet_home,
        workspace,
        models,
        default_model,
        resolver,
        redactor,
        candidate_id,
        opts,
    )
    .await
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn verify_candidate_boxed<'a>(
    store: &'a Arc<TursoStore>,
    marklet_home: &'a Path,
    workspace: &'a WorkspaceRecord,
    models: &'a BTreeMap<String, ModelConfig>,
    default_model: Option<&'a str>,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
    candidate_id: &'a str,
    opts: VerifyCandidateOptions,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<CandidateVerificationReport, String>> + Send + 'a>,
> {
    Box::pin(verify_candidate_inner(
        store,
        marklet_home,
        workspace,
        models,
        default_model,
        resolver,
        redactor,
        candidate_id,
        opts,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn verify_candidate_inner(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    models: &BTreeMap<String, ModelConfig>,
    default_model: Option<&str>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    candidate_id: &str,
    opts: VerifyCandidateOptions,
) -> Result<CandidateVerificationReport, String> {
    let stored = load_stored_candidate_checked(store, &workspace.id, candidate_id).await?;
    if matches!(
        stored.status,
        CandidateStatus::Promoted | CandidateStatus::Discarded
    ) {
        return Err(format!(
            "cannot verify candidate `{candidate_id}` in status `{}`",
            stored.status.as_str()
        ));
    }

    let ws_dir = Path::new(&workspace.path);
    let cand_dir = candidate_dir_path(marklet_home, &workspace.id, candidate_id)?;
    if !cand_dir.is_dir() {
        return Err(format!(
            "candidate directory `{}` does not exist",
            cand_dir.display()
        ));
    }
    if ws_dir.is_dir() {
        mirror_readonly_context(ws_dir, &cand_dir)?;
    }

    let cand_files = collect_workspace_mutable_files(&cand_dir)?;
    let content_fingerprint = compute_files_fingerprint(&cand_files);
    let diffs = build_candidate_diffs(Some(&cand_dir), &stored.base_files, &cand_files);
    let unexecuted_side_effect_scripts = compute_unexecuted_side_effect_scripts(&diffs);

    let mut l1_errors = Vec::new();
    let mut l1_warnings = Vec::new();

    let base_tools = parse_tools_from_file_map_strict(&stored.base_files).unwrap_or_default();
    let cand_tools_res = parse_tools_from_file_map_strict(&cand_files);
    let (escalation, local_tools_opt) = match cand_tools_res {
        Ok(cand_tools) => {
            let esc = detect_escalations_between_tools(&base_tools, &cand_tools);
            (esc, Some(cand_tools))
        }
        Err(err) => {
            l1_errors.push(format!("Invalid candidate tools config: {err}"));
            (EscalationReport::default(), None)
        }
    };

    let escalation_approved = escalation.items.is_empty()
        || stored.approved_escalation_fingerprint.as_deref()
            == Some(escalation.fingerprint.as_str());

    let connections_file = load_connections_yaml(&cand_dir).unwrap_or_default();
    let actors_file = load_actors_yaml(&cand_dir).unwrap_or_default();

    let mut effective_models = load_models_for_workspace(marklet_home, Some(&cand_dir))
        .unwrap_or_default();
    for (k, v) in models {
        effective_models.insert(k.clone(), v.clone());
    }
    let effective_default_model = default_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            load_default_model_for_workspace(marklet_home, Some(&cand_dir))
                .ok()
                .flatten()
        });

    if let Some(ref local_tools) = local_tools_opt {
        for d in validate_tools_diagnostics_with_workspace(local_tools, &connections_file, &cand_dir) {
            let msg = format!("[{}] {}: {}", d.code, d.tool_name, d.message);
            match d.severity {
                DiagnosticSeverity::Error => l1_errors.push(msg),
                DiagnosticSeverity::Warning | DiagnosticSeverity::Info => l1_warnings.push(msg),
            }
        }
        for tool in &local_tools.tools {
            if tool.tool_type == ToolType::Ts && tool.runtime.unwrap_or_default() == TsRuntime::Sandbox {
                let entry_code = tool.code.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let entry_script = tool.script.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let entry_opt = match (entry_code, entry_script) {
                    (Some(code), _) => Some(TsEntry::Inline { code }),
                    (None, Some(rel_path)) => Some(TsEntry::Script { rel_path }),
                    (None, None) => None,
                };
                if let Some(entry) = entry_opt
                    && let Ok(bundle) = resolve_sandbox_bundle(&tool.name, &cand_dir, entry)
                {
                    if let Err(err) = check_sandbox_bundle_syntax(&bundle) {
                        l1_errors.push(format!(
                            "[SANDBOX_SYNTAX_ERROR] {}: {}",
                            tool.name, err
                        ));
                    }
                    let mut mod_ids: Vec<&String> = bundle.modules.keys().collect();
                    mod_ids.sort();
                    for mod_id in mod_ids {
                        if mod_id == &bundle.entry_id {
                            continue;
                        }
                        let sub_bundle = SandboxBundle {
                            entry_id: mod_id.clone(),
                            modules: bundle.modules.clone(),
                            edges: bundle.edges.clone(),
                            used_std: bundle.used_std.clone(),
                        };
                        if let Err(err) = check_sandbox_bundle_syntax(&sub_bundle) {
                            l1_errors.push(format!(
                                "[SANDBOX_SYNTAX_ERROR] {}: {}",
                                tool.name, err
                            ));
                        }
                    }
                }
            }
        }
    }

    let effective_tools_file = match load_tools_for_workspace(Some(marklet_home), &cand_dir) {
        Ok(tf) => Some(tf),
        Err(err) => {
            if local_tools_opt.is_some() {
                l1_errors.push(format!("Failed to load workspace tools: {err}"));
            }
            None
        }
    };

    let cand_registry = Arc::new(ToolRegistry::new(cand_dir.clone()));
    if let Some(ref tf) = effective_tools_file {
        cand_registry.load_local_and_seed_mcp(&cand_dir, tf).await;
    }
    let reg_tools = cand_registry.registered_names().await;
    let approval_gated_tools = cand_registry.approval_gated_names().await;
    let unapproved_host_side_effect_tools = cand_registry.unapproved_host_side_effect_names().await;
    let side_effect_tools = cand_registry.side_effect_names().await;
    let tool_output_schemas = cand_registry.tool_output_schemas().await;
    let configured_mcp_servers: HashSet<String> = effective_tools_file
        .as_ref()
        .map(|tf| tf.mcp_servers.iter().map(|s| s.name.clone()).collect())
        .unwrap_or_default();
    let configured_a2a_peers: HashSet<String> = effective_tools_file
        .as_ref()
        .map(|tf| tf.a2a_peers.iter().map(|p| p.name.clone()).collect())
        .unwrap_or_default();
    let configured_networks: HashSet<String> = load_networks_file(marklet_home)
        .ok()
        .map(|(nf, _)| nf.networks.keys().cloned().collect())
        .unwrap_or_default();

    let wf_dir = cand_dir.join("workflows");
    let entries = load_unique_workspace_workflows(&wf_dir);
    let mut alias_to_wf: HashMap<String, ParsedWorkflow> = HashMap::new();
    for entry in &entries {
        alias_to_wf.insert(entry.canonical_name.clone(), entry.parsed.clone());
        alias_to_wf
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.parsed.clone());
    }

    let modified_wf_paths: HashSet<String> = diffs
        .iter()
        .filter(|d| d.kind != FileChangeKind::Deleted && d.path.starts_with("workflows/") && d.path.ends_with(".md"))
        .map(|d| d.path.clone())
        .collect();

    // Check raw Markdown parse errors on target, modified, or all (for snapshot revert) workflows.
    let mut all_md_paths = Vec::new();
    collect_md_paths_recursive(&wf_dir, &mut all_md_paths);
    let mut wf_stem_by_canon: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        wf_stem_by_canon.insert(entry.canonical_name.clone(), entry.stem.clone());
    }
    let mut parse_failed_paths: HashSet<String> = HashSet::new();
    for md_path in &all_md_paths {
        let rel = md_path
            .strip_prefix(&cand_dir)
            .unwrap_or(md_path)
            .to_string_lossy()
            .replace('\\', "/");
        let stem = md_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let should_check = stored.is_snapshot_revert
            || modified_wf_paths.contains(&rel)
            || (!stored.target_workflow.is_empty() && stem == stored.target_workflow);
        if should_check && let Ok(raw) = std::fs::read_to_string(md_path) {
            if let Err(parse_diags) = parse_workflow_markdown(&raw) {
                parse_failed_paths.insert(rel.clone());
                for d in parse_diags {
                    let msg = format!("[{}] {}: {}", d.code, rel, d.message);
                    match d.severity {
                        DiagnosticSeverity::Error => l1_errors.push(msg),
                        DiagnosticSeverity::Warning | DiagnosticSeverity::Info => {
                            l1_warnings.push(msg)
                        }
                    }
                }
            }
        }
    }

    let mut affected_workflows: Vec<String> = Vec::new();
    let mut seen_affected: HashSet<String> = HashSet::new();
    if stored.is_snapshot_revert || stored.target_workflow.trim().is_empty() {
        for entry in &entries {
            if seen_affected.insert(entry.canonical_name.clone()) {
                affected_workflows.push(entry.canonical_name.clone());
            }
        }
    } else {
        for wf_name in collect_affected_workflows(&wf_dir, &stored.target_workflow) {
            if seen_affected.insert(wf_name.clone()) {
                affected_workflows.push(wf_name);
            }
        }
        for mod_rel in &modified_wf_paths {
            if let Some(stem) = Path::new(mod_rel).file_stem().and_then(|s| s.to_str())
                && let Some(parsed) = alias_to_wf.get(stem)
            {
                for wf_name in collect_affected_workflows(&wf_dir, &parsed.name) {
                    if seen_affected.insert(wf_name.clone()) {
                        affected_workflows.push(wf_name);
                    }
                }
            }
        }
        if !alias_to_wf.contains_key(&stored.target_workflow) {
            let expected_rel = format!("workflows/{}.md", stored.target_workflow);
            if !parse_failed_paths.contains(&expected_rel) {
                l1_errors.push(format!(
                    "[MISSING_WORKFLOW] Target workflow `{}` not found in candidate workflows/",
                    stored.target_workflow
                ));
            }
        }
    }

    let (avail_wfs, wf_contracts) = collect_workspace_workflow_names_and_contracts(&wf_dir);
    let reg_models: HashSet<String> = effective_models.keys().cloned().collect();
    let vopts = WorkflowValidationOptions {
        registered_tools: Some(&reg_tools),
        approval_gated_tools: Some(&approval_gated_tools),
        unapproved_host_side_effect_tools: Some(&unapproved_host_side_effect_tools),
        registered_models: Some(&reg_models),
        model_configs: Some(&effective_models),
        default_model: effective_default_model.as_deref(),
        available_workflows: Some(&avail_wfs),
        configured_mcp_servers: Some(&configured_mcp_servers),
        configured_a2a_peers: Some(&configured_a2a_peers),
        workflow_contracts: Some(&wf_contracts),
        tool_output_schemas: Some(&tool_output_schemas),
        workspace_dir: Some(&cand_dir),
        marklet_home: Some(marklet_home),
        connections: Some(&connections_file.connections),
        actors: Some(&actors_file),
        configured_networks: Some(&configured_networks),
    };

    for wf_name in &affected_workflows {
        let Some(wf) = alias_to_wf.get(wf_name) else {
            continue;
        };
        for d in validate_workflow_with_options(wf, &vopts) {
            let msg = format!("[{}] {}: {}", d.code, wf.name, d.message);
            match d.severity {
                DiagnosticSeverity::Error => l1_errors.push(msg),
                DiagnosticSeverity::Warning | DiagnosticSeverity::Info => l1_warnings.push(msg),
            }
        }
    }

    let affected_set: HashSet<String> = affected_workflows.iter().cloned().collect();
    let modified_paths_set: HashSet<String> = diffs
        .iter()
        .filter(|d| d.kind != FileChangeKind::Deleted)
        .map(|d| d.path.clone())
        .collect();

    let test_ctx = TestValidationContext {
        available_workflows: &avail_wfs,
        workflow_contracts: &wf_contracts,
        registered_tools: &reg_tools,
        approval_gated_tools: &approval_gated_tools,
        side_effect_tools: &side_effect_tools,
        configured_mcp_servers: &configured_mcp_servers,
    };
    let discovered_tests = discover_workspace_test_files(&cand_dir);
    for tf in &discovered_tests {
        let canonical = alias_to_wf
            .get(&tf.target_workflow)
            .or_else(|| alias_to_wf.get(&tf.stem))
            .map(|w| w.name.as_str())
            .unwrap_or(tf.target_workflow.as_str());
        let test_rel = format!("workflows/{}", tf.file_name);
        if stored.is_snapshot_revert
            || affected_set.contains(canonical)
            || affected_set.contains(&tf.stem)
            || modified_paths_set.contains(&test_rel)
        {
            for d in validate_test_file_with_context(tf, &test_ctx) {
                let msg = format!("[{}] {}: {}", d.code, d.file_name, d.message);
                match d.severity {
                    DiagnosticSeverity::Error => l1_errors.push(msg),
                    DiagnosticSeverity::Warning | DiagnosticSeverity::Info => l1_warnings.push(msg),
                }
            }
        }
    }

    let conn_names: HashSet<String> = connections_file
        .connections
        .iter()
        .map(|c| c.name.clone())
        .collect();
    let sql_conn_names: HashSet<String> = connections_file
        .connections
        .iter()
        .filter(|c| c.kind == ConnectionKind::Sql)
        .map(|c| c.name.clone())
        .collect();
    let eval_ctx = EvalValidationContext {
        available_workflows: &avail_wfs,
        workflow_contracts: &wf_contracts,
        models: &effective_models,
        default_model: effective_default_model.as_deref(),
        connection_names: &conn_names,
        sql_connection_names: &sql_conn_names,
    };
    let discovered_evals = discover_workspace_eval_files(&cand_dir);
    for ef in &discovered_evals {
        let canonical = alias_to_wf
            .get(&ef.target_workflow)
            .or_else(|| alias_to_wf.get(&ef.stem))
            .map(|w| w.name.as_str())
            .unwrap_or(ef.target_workflow.as_str());
        let eval_rel = format!("workflows/{}", ef.file_name);
        if stored.is_snapshot_revert
            || affected_set.contains(canonical)
            || affected_set.contains(&ef.stem)
            || modified_paths_set.contains(&eval_rel)
        {
            for d in validate_eval_file_with_context(ef, &eval_ctx) {
                let msg = format!("[{}] {}: {}", d.code, d.file_name, d.message);
                match d.severity {
                    DiagnosticSeverity::Error => l1_errors.push(msg),
                    DiagnosticSeverity::Warning | DiagnosticSeverity::Info => l1_warnings.push(msg),
                }
            }
        }
    }

    let l1_passed = l1_errors.is_empty();
    let now = Utc::now().to_rfc3339();

    if !escalation_approved {
        let report = CandidateVerificationReport {
            passed: false,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed,
            l1_errors,
            l1_warnings,
            l2_passed: false,
            l2_tests_summary: None,
            l2_eval_regressions: Vec::new(),
            l3_passed: false,
            l3_skipped_reason: Some("escalation_approval_required".to_string()),
            l3_trial_input: None,
            l3_trial_status: None,
            l3_trial_output: None,
            l3_trial_error: None,
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved: false,
            missing_trial_input_fields: Vec::new(),
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Failed,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    if !l1_passed {
        let report = CandidateVerificationReport {
            passed: false,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed: false,
            l1_errors,
            l1_warnings,
            l2_passed: false,
            l2_tests_summary: None,
            l2_eval_regressions: Vec::new(),
            l3_passed: false,
            l3_skipped_reason: Some("l1_failed".to_string()),
            l3_trial_input: None,
            l3_trial_status: None,
            l3_trial_output: None,
            l3_trial_error: None,
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved,
            missing_trial_input_fields: Vec::new(),
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Failed,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    // L2 & L3 use an ephemeral TursoStore so production runs, eval history, and checkpoints remain clean.
    let ephemeral_store = Arc::new(TursoStore::open_in_memory().await?);
    let cand_ws_record = WorkspaceRecord {
        id: workspace.id.clone(),
        name: workspace.name.clone(),
        path: cand_dir.to_string_lossy().to_string(),
        created_at: workspace.created_at.clone(),
    };
    let live_registry = Arc::new(ToolRegistry::new(cand_dir.clone()));
    live_registry
        .attach_store(workspace.id.clone(), ephemeral_store.clone())
        .await;
    live_registry
        .attach_marklet_home(marklet_home.to_path_buf())
        .await;
    if let Some(ref tf) = effective_tools_file {
        live_registry
            .reload(&cand_dir, tf, resolver, redactor)
            .await;
    }
    live_registry.attach_models(effective_models.clone()).await;

    let resolver_arc = Arc::new(resolver.clone());
    let redactor_arc = Arc::new(redactor.clone());

    // L2 Tests
    let mut l2_passed = true;
    let mut merged_test_targets: Vec<String> = Vec::new();
    let mut merged_test_results: Vec<TestCaseResult> = Vec::new();
    let mut merged_test_diags = Vec::new();
    let mut l2_test_run_errors: Vec<String> = Vec::new();

    let test_workflows_to_run: Vec<Option<String>> = if stored.is_snapshot_revert
        || stored.target_workflow.trim().is_empty()
    {
        if discovered_tests.is_empty() {
            Vec::new()
        } else {
            vec![None]
        }
    } else {
        let mut wf_roots: Vec<String> = Vec::new();
        for tf in &discovered_tests {
            let canonical = alias_to_wf
                .get(&tf.target_workflow)
                .or_else(|| alias_to_wf.get(&tf.stem))
                .map(|w| w.name.clone())
                .unwrap_or_else(|| tf.target_workflow.clone());
            if (affected_set.contains(&canonical) || affected_set.contains(&tf.stem))
                && !wf_roots.contains(&canonical)
            {
                wf_roots.push(canonical);
            }
        }
        wf_roots.into_iter().map(Some).collect()
    };

    for wf_filter in test_workflows_to_run {
        match run_workspace_tests(RunWorkspaceTestsOptions {
            workspace: cand_ws_record.clone(),
            workflow_filter: wf_filter.clone(),
            case_filter: None,
            include_callers: wf_filter.is_none(),
            models: effective_models.clone(),
            default_model: effective_default_model.clone(),
            registry: live_registry.clone(),
            resolver: resolver_arc.clone(),
            redactor: redactor_arc.clone(),
            persistent_store: ephemeral_store.clone(),
        })
        .await
        {
            Ok(summary) => {
                for t in summary.targets {
                    if !merged_test_targets.contains(&t) {
                        merged_test_targets.push(t);
                    }
                }
                merged_test_diags.extend(summary.diagnostics);
                if summary.failed > 0 {
                    l2_passed = false;
                }
                merged_test_results.extend(summary.results);
            }
            Err(err) => {
                l2_passed = false;
                l2_test_run_errors.push(err);
            }
        }
    }

    let tests_passed_cnt = merged_test_results.iter().filter(|r| r.passed).count();
    let tests_failed_cnt = merged_test_results.len() - tests_passed_cnt;
    let combined_test_summary = RunTestsSummary {
        targets: merged_test_targets,
        diagnostics: merged_test_diags,
        results: merged_test_results,
        passed: tests_passed_cnt,
        failed: tests_failed_cnt,
    };

    // L2 Evals
    let mut l2_eval_regressions: Vec<String> = Vec::new();
    let mut eval_summary_json: Option<Value> = None;
    let target_canon = alias_to_wf
        .get(&stored.target_workflow)
        .map(|w| w.name.clone())
        .unwrap_or_else(|| stored.target_workflow.clone());
    let target_stem = wf_stem_by_canon
        .get(&target_canon)
        .cloned()
        .unwrap_or_else(|| stored.target_workflow.clone());

    let eval_suites_to_run: Vec<String> = if stored.is_snapshot_revert
        || stored.target_workflow.trim().is_empty()
    {
        discovered_evals
            .iter()
            .map(|e| e.target_workflow.clone())
            .collect()
    } else {
        discovered_evals
            .iter()
            .filter(|e| {
                e.target_workflow == target_canon
                    || e.target_workflow == stored.target_workflow
                    || e.stem == target_stem
                    || e.stem == stored.target_workflow
            })
            .map(|e| e.target_workflow.clone())
            .collect()
    };

    let mut eval_cases_total = 0usize;
    let mut eval_cases_passed = 0usize;
    let mut eval_cases_failed = 0usize;
    for eval_wf_name in eval_suites_to_run {
        match run_workspace_evals(RunWorkspaceEvalsOptions {
            workspace: cand_ws_record.clone(),
            workflow_filter: Some(eval_wf_name.clone()),
            case_filter: None,
            model_override: None,
            models: effective_models.clone(),
            default_model: effective_default_model.clone(),
            registry: live_registry.clone(),
            resolver: resolver_arc.clone(),
            redactor: redactor_arc.clone(),
            persistent_store: ephemeral_store.clone(),
        })
        .await
        {
            Ok(eval_sum) => {
                eval_cases_total += eval_sum.results.len();
                eval_cases_passed += eval_sum.passed;
                eval_cases_failed += eval_sum.failed;

                let baseline_runs = store
                    .list_eval_runs(&workspace.id, &eval_wf_name, 1)
                    .await?;
                let mut prev_passed_map: HashMap<String, bool> = HashMap::new();
                if let Some(prev_run) = baseline_runs.into_iter().next() {
                    for c in prev_run.cases {
                        prev_passed_map.insert(c.case_id, c.passed);
                    }
                }
                for cr in &eval_sum.results {
                    if prev_passed_map.get(&cr.case_id).copied() == Some(true) && !cr.passed {
                        l2_passed = false;
                        l2_eval_regressions.push(format!(
                            "{}::{}: {}",
                            eval_wf_name,
                            cr.case_id,
                            cr.failures.join("; ")
                        ));
                    }
                }
                eval_summary_json = Some(json!({
                    "passed": eval_cases_passed,
                    "failed": eval_cases_failed,
                    "total": eval_cases_total,
                    "regressions": l2_eval_regressions,
                }));
            }
            Err(err) => {
                l2_passed = false;
                l2_eval_regressions.push(format!("{eval_wf_name}: eval execution failed: {err}"));
            }
        }
    }

    let l2_tests_summary = if combined_test_summary.results.is_empty()
        && combined_test_summary.targets.is_empty()
        && eval_summary_json.is_none()
        && l2_test_run_errors.is_empty()
    {
        None
    } else {
        let mut val = serde_json::to_value(&combined_test_summary).unwrap_or_else(|_| json!({}));
        if let Some(obj) = val.as_object_mut() {
            if let Some(ev) = eval_summary_json {
                obj.insert("eval".to_string(), ev);
            }
            if !l2_test_run_errors.is_empty() {
                obj.insert("errors".to_string(), json!(l2_test_run_errors));
            }
        }
        Some(val)
    };

    if !l2_passed {
        let report = CandidateVerificationReport {
            passed: false,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed: true,
            l1_errors,
            l1_warnings,
            l2_passed: false,
            l2_tests_summary,
            l2_eval_regressions,
            l3_passed: false,
            l3_skipped_reason: Some("l2_failed".to_string()),
            l3_trial_input: None,
            l3_trial_status: None,
            l3_trial_output: None,
            l3_trial_error: None,
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved,
            missing_trial_input_fields: Vec::new(),
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Failed,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    // L3: Sandboxed Live Trial
    if !opts.require_l3_trial {
        let report = CandidateVerificationReport {
            passed: true,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed: true,
            l1_errors,
            l1_warnings,
            l2_passed: true,
            l2_tests_summary,
            l2_eval_regressions,
            l3_passed: true,
            l3_skipped_reason: Some("l3_not_required".to_string()),
            l3_trial_input: None,
            l3_trial_status: None,
            l3_trial_output: None,
            l3_trial_error: None,
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved,
            missing_trial_input_fields: Vec::new(),
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Verified,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    let Some(target_wf) = alias_to_wf.get(&stored.target_workflow).cloned() else {
        return Err(format!(
            "target workflow `{}` missing from candidate workspace",
            stored.target_workflow
        ));
    };

    let (resolved_input, _) = resolve_trial_input_for_workflow(
        store,
        &workspace.id,
        &target_wf,
        &stored.target_workflow,
        opts.trial_input.as_ref(),
        opts.seed_run_id.as_deref(),
    )
    .await?;

    let missing_trial_input_fields = check_missing_required_input_fields(&target_wf, &resolved_input);
    let redacted_trial_input = redactor.redact_json(&resolved_input);

    if !missing_trial_input_fields.is_empty() {
        let report = CandidateVerificationReport {
            passed: false,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed: true,
            l1_errors,
            l1_warnings,
            l2_passed: true,
            l2_tests_summary,
            l2_eval_regressions,
            l3_passed: false,
            l3_skipped_reason: Some("missing_trial_input".to_string()),
            l3_trial_input: Some(redacted_trial_input),
            l3_trial_status: None,
            l3_trial_output: None,
            l3_trial_error: Some(format!(
                "Missing required trial input fields: {}",
                missing_trial_input_fields.join(", ")
            )),
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved,
            missing_trial_input_fields,
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Failed,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    if let Err(err) = validate_run_input(&target_wf, &resolved_input) {
        let report = CandidateVerificationReport {
            passed: false,
            verified_at: now.clone(),
            content_fingerprint,
            affected_workflows,
            l1_passed: true,
            l1_errors,
            l1_warnings,
            l2_passed: true,
            l2_tests_summary,
            l2_eval_regressions,
            l3_passed: false,
            l3_skipped_reason: Some("invalid_trial_input".to_string()),
            l3_trial_input: Some(redacted_trial_input),
            l3_trial_status: Some("failed".to_string()),
            l3_trial_output: None,
            l3_trial_error: Some(err),
            l3_intercepted_side_effects: Vec::new(),
            unexecuted_side_effect_scripts,
            escalation,
            escalation_approved,
            missing_trial_input_fields: Vec::new(),
        };
        store
            .update_candidate_state(
                &workspace.id,
                candidate_id,
                CandidateStatus::Failed,
                &diffs,
                Some(&report),
                stored.approved_escalation_fingerprint.as_deref(),
                &now,
            )
            .await?;
        return Ok(report);
    }

    let eval_case = EvalCase {
        id: format!("l3_trial_{candidate_id}"),
        input: resolved_input.clone(),
        actor: None,
        conversation: None,
        inputs: BTreeMap::new(),
        expect: EvalExpectation::default(),
    };
    let sandbox = Arc::new(EvalSandbox::new(
        &eval_case,
        None,
        Arc::new(AtomicU64::new(0)),
        None,
    ));
    let (events_tx, _) = broadcast::channel::<RunEvent>(128);
    let conversation_key = target_wf
        .conversation
        .as_ref()
        .map(|_| format!("cand-l3-{candidate_id}"));

    let trial_actor = resolve_trial_actor(&target_wf, &actors_file);

    let broker = Arc::new(ApprovalBroker::new(
        events_tx.clone(),
        ephemeral_store.clone(),
    ));
    let snapshot = HostWorkspaceSnapshot {
        workspace: cand_ws_record.clone(),
        workspace_config: crate::config::workspace::load_workspace_config(Path::new(
            &cand_ws_record.path,
        ))
        .unwrap_or_default(),
        actors_file: actors_file.clone(),
        models: effective_models,
        default_model: effective_default_model,
        registry: live_registry,
        resolver: resolver_arc.clone(),
        redactor: redactor_arc.clone(),
    };
    let mut cfg = SupervisorConfig::new(resolver_arc.marklet_home().to_path_buf())
        .with_events_and_broker(events_tx, broker);
    cfg.approval_timeout_ms = 5_000;
    let sup = RunSupervisor::for_test_snapshot_with(
        cfg,
        snapshot,
        ephemeral_store,
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );

    let run_res = sup
        .run(&cand_ws_record.id, WorkflowTarget::Parsed(target_wf))
        .trace_id(format!("trc_cand_{}", uuid::Uuid::new_v4().simple()))
        .session_id(format!("ses_cand_{}", uuid::Uuid::new_v4().simple()))
        .input(resolved_input)
        .source("eval")
        .origin(RunOrigin {
            kind: "eval".to_string(),
            trigger_id: Some(format!("candidate:{candidate_id}")),
            catch_up: false,
        })
        .maybe_actor(trial_actor)
        .maybe_conversation_key(conversation_key)
        .approval_timeout_ms(5_000)
        .in_eval_sandbox(sandbox.clone())
        .await;

    let l3_intercepted_side_effects: Vec<String> = sandbox
        .intercepted_calls()
        .into_iter()
        .map(|c| c.tool)
        .collect();

    let (l3_passed, l3_trial_status, l3_trial_output, l3_trial_error) = match run_res {
        Ok(run) => (
            run.status == RunStatus::Completed,
            Some(run.status.as_str().to_string()),
            run.final_output,
            run.error,
        ),
        Err(err) => (
            false,
            Some("failed".to_string()),
            None,
            Some(redactor.redact_str(err.as_str())),
        ),
    };

    let overall_passed = l1_passed && l2_passed && l3_passed && escalation_approved;
    let final_status = if overall_passed {
        CandidateStatus::Verified
    } else {
        CandidateStatus::Failed
    };
    let report = CandidateVerificationReport {
        passed: overall_passed,
        verified_at: now.clone(),
        content_fingerprint,
        affected_workflows,
        l1_passed,
        l1_errors,
        l1_warnings,
        l2_passed,
        l2_tests_summary,
        l2_eval_regressions,
        l3_passed,
        l3_skipped_reason: None,
        l3_trial_input: Some(redacted_trial_input),
        l3_trial_status,
        l3_trial_output,
        l3_trial_error,
        l3_intercepted_side_effects,
        unexecuted_side_effect_scripts,
        escalation,
        escalation_approved,
        missing_trial_input_fields: Vec::new(),
    };

    store
        .update_candidate_state(
            &workspace.id,
            candidate_id,
            final_status,
            &diffs,
            Some(&report),
            stored.approved_escalation_fingerprint.as_deref(),
            &now,
        )
        .await?;

    Ok(report)
}
