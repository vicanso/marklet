use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use marklet_core::config::schedule::{schedule_rule_key, ScheduleKind};
use marklet_core::config::workflow::{
    collect_workspace_workflow_names_and_contracts, infer_input_fields_with_workspace,
    parse_workflow_markdown, validate_workflow_with_options, workflow_can_pause_for_operator,
    DiagnosticSeverity, ParsedWorkflow, TokenBudgetStatus, WorkflowValidationOptions,
};
use marklet_core::config::workspace::{resolve_effective_token_budget, WorkspaceConfig};
use marklet_core::engine::events::{RunEvent, WorkflowAutorunState};
use marklet_core::engine::runner::evaluate_workflow_token_budget;
use marklet_core::testing::{
    discover_workspace_test_files, run_workspace_tests as run_core_workspace_tests,
    save_run_as_test_case, validate_test_file_with_context, validate_workspace_test_files,
    RunTestsSummary, RunWorkspaceTestsOptions, SaveTestCaseResult, TestFileDiagnostic,
    TestValidationContext, WorkflowTestCaseSummary, WorkflowTestSuiteSummary,
};

use crate::types::{ScheduleSummary, WorkflowDetail, WorkflowSummary};
use crate::workspace_runtime::WorkspaceRuntime;
use crate::DaemonState;

impl DaemonState {
    pub(crate) async fn compute_token_budget_status(
        &self,
        workspace_id: &str,
        ws_config: &WorkspaceConfig,
        parsed: &ParsedWorkflow,
    ) -> Option<TokenBudgetStatus> {
        let (budget, inherited) = resolve_effective_token_budget(parsed, ws_config)?;
        let mut status = evaluate_workflow_token_budget(
            &self.store,
            workspace_id,
            &parsed.name,
            budget,
            None,
            0,
        )
        .await
        .ok()?;
        status.inherited = inherited;
        Some(status)
    }

    /// Lists all workflows in `workspace_id` with diagnostics, inferred inputs, and budget state.
    pub async fn list_workflows(&self, workspace_id: &str) -> Result<Vec<WorkflowSummary>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        if !wf_dir.exists() {
            return Ok(Vec::new());
        }
        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let unapproved_host_se = rt.registry.unapproved_host_side_effect_names().await;
        let tool_output_schemas = rt.registry.tool_output_schemas().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let configured_mcp = rt.configured_mcp_servers();
        let configured_a2a = rt.configured_a2a_peers();

        let mut entries: Vec<_> = std::fs::read_dir(&wf_dir)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        let mut avail_wfs = HashSet::new();
        let mut wf_contracts: HashMap<String, ParsedWorkflow> = HashMap::new();
        let mut parsed_entries = Vec::with_capacity(entries.len());
        for entry in entries {
            let file_name = entry.file_name().to_string_lossy().to_string();
            let fallback_name = file_name.trim_end_matches(".md").to_string();
            avail_wfs.insert(fallback_name.clone());
            let raw = std::fs::read_to_string(entry.path()).unwrap_or_default();
            let parsed_res = parse_workflow_markdown(&raw);
            if let Ok(parsed) = &parsed_res {
                if !parsed.name.trim().is_empty() {
                    avail_wfs.insert(parsed.name.clone());
                    wf_contracts.insert(parsed.name.clone(), parsed.clone());
                }
                wf_contracts
                    .entry(fallback_name.clone())
                    .or_insert_with(|| parsed.clone());
            }
            parsed_entries.push((file_name, fallback_name, parsed_res));
        }

        let ws_path = Path::new(&rt.workspace.path);
        let configured_networks = self.load_configured_network_names();
        let autorun_states = self
            .store
            .list_workflow_autorun_states(Some(workspace_id))
            .await
            .unwrap_or_default();
        let mut list = Vec::with_capacity(parsed_entries.len());
        for (file_name, fallback_name, parsed_res) in parsed_entries {
            match parsed_res {
                Ok(parsed) => {
                    let diags = validate_workflow_with_options(
                        &parsed,
                        &WorkflowValidationOptions {
                            registered_tools: Some(&reg_tools),
                            approval_gated_tools: Some(&approval_tools),
                            unapproved_host_side_effect_tools: Some(&unapproved_host_se),
                            registered_models: Some(&reg_models),
                            model_configs: Some(&rt.models),
                            default_model: rt.default_model.as_deref(),
                            available_workflows: Some(&avail_wfs),
                            configured_mcp_servers: Some(&configured_mcp),
                            configured_a2a_peers: Some(&configured_a2a),
                            workflow_contracts: Some(&wf_contracts),
                            tool_output_schemas: Some(&tool_output_schemas),
                            workspace_dir: Some(ws_path),
                            marklet_home: Some(&self.marklet_home),
                            connections: Some(&rt.connections_file.connections),
                            actors: Some(&rt.actors_file),
                            configured_networks: Some(&configured_networks),
                        },
                    );
                    let error_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Error)
                        .count();
                    let warning_count = diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Warning)
                        .count();
                    let inputs = infer_input_fields_with_workspace(&parsed, Some(ws_path));
                    let schedule = parsed.schedule.as_ref().map(|s| ScheduleSummary {
                        expression: s.expression.clone(),
                        enabled: s.enabled,
                        network: s.network.clone(),
                        catch_up: s.catch_up,
                    });
                    let token_budget_status = self
                        .compute_token_budget_status(workspace_id, &rt.workspace_config, &parsed)
                        .await;
                    let callable_as_tool = parsed
                        .description
                        .as_deref()
                        .is_some_and(|d| !d.trim().is_empty())
                        && parsed.input_schema.is_some()
                        && parsed.output_schema.is_some();
                    let published = parsed.published;
                    let published_mcp_eligible = published
                        && error_count == 0
                        && !workflow_can_pause_for_operator(
                            &parsed,
                            &wf_contracts,
                            &approval_tools,
                        );
                    let autorun_state = autorun_states
                        .get(&(workspace_id.to_string(), parsed.name.clone()))
                        .cloned();
                    list.push(WorkflowSummary {
                        name: parsed.name,
                        title: parsed.title,
                        file_name,
                        description: parsed.description,
                        model: parsed.model,
                        step_count: parsed.steps.len(),
                        error_count,
                        warning_count,
                        inputs,
                        schedule,
                        triggers: parsed.triggers,
                        token_budget_status,
                        autorun_state,
                        callable_as_tool,
                        published,
                        published_mcp_eligible,
                    });
                }
                Err(diags) => {
                    let autorun_state = autorun_states
                        .get(&(workspace_id.to_string(), fallback_name.clone()))
                        .cloned();
                    list.push(WorkflowSummary {
                        name: fallback_name,
                        title: None,
                        file_name,
                        description: Some("Syntax error in Markdown frontmatter".to_string()),
                        model: None,
                        step_count: 0,
                        error_count: diags.len(),
                        warning_count: 0,
                        inputs: Vec::new(),
                        schedule: None,
                        triggers: Vec::new(),
                        token_budget_status: None,
                        autorun_state,
                        callable_as_tool: false,
                        published: false,
                        published_mcp_eligible: false,
                    });
                }
            }
        }
        Ok(list)
    }

    /// Reads and validates a single workflow file by workflow name or file name.
    pub async fn get_workflow_detail(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Ok(self
            .validate_workflow_markdown(&rt, workflow_name, &file_name, &raw)
            .await)
    }

    /// Parses and validates raw workflow Markdown against the workspace runtime context.
    pub async fn validate_workflow_markdown(
        &self,
        rt: &WorkspaceRuntime,
        fallback_name: &str,
        file_name: &str,
        raw: &str,
    ) -> WorkflowDetail {
        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let unapproved_host_se = rt.registry.unapproved_host_side_effect_names().await;
        let side_effect_tools = rt.registry.side_effect_names().await;
        let tool_output_schemas = rt.registry.tool_output_schemas().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let (mut avail_wfs, mut wf_contracts) = collect_workspace_workflow_names_and_contracts(&wf_dir);
        let configured_mcp = rt.configured_mcp_servers();
        let configured_a2a = rt.configured_a2a_peers();
        match parse_workflow_markdown(raw) {
            Ok(parsed) => {
                let ws_path = Path::new(&rt.workspace.path);
                let stem = file_name.trim_end_matches(".md").to_string();
                avail_wfs.insert(parsed.name.clone());
                avail_wfs.insert(stem.clone());
                wf_contracts.insert(parsed.name.clone(), parsed.clone());
                wf_contracts.insert(stem.clone(), parsed.clone());

                let configured_networks = self.load_configured_network_names();
                let mut diagnostics = validate_workflow_with_options(
                    &parsed,
                    &WorkflowValidationOptions {
                        registered_tools: Some(&reg_tools),
                        approval_gated_tools: Some(&approval_tools),
                        unapproved_host_side_effect_tools: Some(&unapproved_host_se),
                        registered_models: Some(&reg_models),
                        model_configs: Some(&rt.models),
                        default_model: rt.default_model.as_deref(),
                        available_workflows: Some(&avail_wfs),
                        configured_mcp_servers: Some(&configured_mcp),
                        configured_a2a_peers: Some(&configured_a2a),
                        workflow_contracts: Some(&wf_contracts),
                        tool_output_schemas: Some(&tool_output_schemas),
                        workspace_dir: Some(ws_path),
                        marklet_home: Some(&self.marklet_home),
                        connections: Some(&rt.connections_file.connections),
                        actors: Some(&rt.actors_file),
                        configured_networks: Some(&configured_networks),
                    },
                );
                let tctx = TestValidationContext {
                    available_workflows: &avail_wfs,
                    workflow_contracts: &wf_contracts,
                    registered_tools: &reg_tools,
                    approval_gated_tools: &approval_tools,
                    side_effect_tools: &side_effect_tools,
                    configured_mcp_servers: &configured_mcp,
                };
                for tf in discover_workspace_test_files(ws_path) {
                    if tf.target_workflow == parsed.name
                        || tf.stem == stem
                        || tf.target_workflow == stem
                    {
                        for d in validate_test_file_with_context(&tf, &tctx) {
                            diagnostics.push(d.into_workflow_diagnostic());
                        }
                    }
                }
                let inputs = infer_input_fields_with_workspace(&parsed, Some(ws_path));
                let token_budget_status = self
                    .compute_token_budget_status(&rt.workspace.id, &rt.workspace_config, &parsed)
                    .await;
                let autorun_state = self
                    .store
                    .get_workflow_autorun_state(&rt.workspace.id, &parsed.name)
                    .await
                    .ok()
                    .flatten();
                WorkflowDetail {
                    name: parsed.name.clone(),
                    title: parsed.title.clone(),
                    file_name: file_name.to_string(),
                    raw_markdown: raw.to_string(),
                    parsed: Some(parsed),
                    inputs,
                    diagnostics,
                    token_budget_status,
                    autorun_state,
                }
            }
            Err(diagnostics) => {
                let autorun_state = self
                    .store
                    .get_workflow_autorun_state(&rt.workspace.id, fallback_name)
                    .await
                    .ok()
                    .flatten();
                WorkflowDetail {
                    name: fallback_name.to_string(),
                    title: None,
                    file_name: file_name.to_string(),
                    raw_markdown: raw.to_string(),
                    parsed: None,
                    inputs: Vec::new(),
                    diagnostics,
                    token_budget_status: None,
                    autorun_state,
                }
            }
        }
    }

    /// Saves workflow Markdown to disk, validates it, and refreshes trigger watchers.
    pub async fn save_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        raw_markdown: &str,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        std::fs::create_dir_all(&wf_dir).map_err(|e| e.to_string())?;

        let path = match resolve_workflow_path(&wf_dir, workflow_name) {
            Ok(p) => p,
            Err(_) => {
                let clean = sanitize_filename(workflow_name);
                wf_dir.join(format!("{clean}.md"))
            }
        };
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let old_parsed_meta = std::fs::read_to_string(&path)
            .ok()
            .and_then(|old_raw| parse_workflow_markdown(&old_raw).ok())
            .map(|old_parsed| (old_parsed.name, old_parsed.schedule.is_some_and(|s| s.enabled)));
        let was_schedule_enabled = old_parsed_meta.as_ref().is_some_and(|(_, en)| *en);
        std::fs::write(&path, raw_markdown).map_err(|e| e.to_string())?;
        let detail = self
            .validate_workflow_markdown(&rt, workflow_name, &file_name, raw_markdown)
            .await;
        if let Some(ref parsed) = detail.parsed {
            if let Some((ref old_name, _)) = old_parsed_meta {
                if old_name != &parsed.name {
                    let _ = self
                        .store
                        .delete_schedule_rule_states(workspace_id, old_name)
                        .await;
                    let _ = self
                        .store
                        .delete_workflow_autorun_state(workspace_id, old_name)
                        .await;
                }
            }
            match &parsed.schedule {
                Some(sched) if sched.enabled => {
                    if !was_schedule_enabled {
                        let _ = self
                            .store
                            .delete_schedule_rule_states(workspace_id, &parsed.name)
                            .await;
                    } else {
                        let active_keys: Vec<String> = sched
                            .rules
                            .iter()
                            .enumerate()
                            .map(|(idx, r)| schedule_rule_key(idx, r))
                            .collect();
                        let _ = self
                            .store
                            .prune_stale_schedule_rule_states(
                                workspace_id,
                                &parsed.name,
                                &active_keys,
                            )
                            .await;
                    }
                }
                _ => {
                    let _ = self
                        .store
                        .delete_schedule_rule_states(workspace_id, &parsed.name)
                        .await;
                }
            }
        }
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        self.refresh_trigger_watchers().await;
        Ok(detail)
    }

    /// Deletes a workflow Markdown file (and sibling `.test.yaml`) safely inside `workflows/`.
    pub async fn delete_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<String, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let canon_dir = wf_dir.canonicalize().map_err(|e| e.to_string())?;
        let canon_path = path.canonicalize().map_err(|e| e.to_string())?;
        if !canon_path.starts_with(&canon_dir) {
            return Err(format!(
                "refusing to delete path outside workflows directory: `{workflow_name}`"
            ));
        }
        let deleted_parsed_name = std::fs::read_to_string(&canon_path)
            .ok()
            .and_then(|raw| parse_workflow_markdown(&raw).ok())
            .map(|p| p.name);
        std::fs::remove_file(&canon_path).map_err(|e| e.to_string())?;
        let _ = self
            .store
            .delete_schedule_rule_states(workspace_id, workflow_name)
            .await;
        let _ = self
            .store
            .delete_workflow_autorun_state(workspace_id, workflow_name)
            .await;
        if let Some(ref pname) = deleted_parsed_name {
            if pname != workflow_name {
                let _ = self
                    .store
                    .delete_schedule_rule_states(workspace_id, pname)
                    .await;
                let _ = self
                    .store
                    .delete_workflow_autorun_state(workspace_id, pname)
                    .await;
            }
        }
        if let Some(stem) = canon_path.file_stem().and_then(|s| s.to_str()) {
            let test_path = canon_dir.join(format!("{stem}.test.yaml"));
            let _ = std::fs::remove_file(&test_path);
        }
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        self.refresh_trigger_watchers().await;
        Ok(workflow_name.to_string())
    }

    /// Toggles a workflow's frontmatter `schedule.enabled` flag in place.
    pub async fn toggle_workflow_schedule(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        enabled: bool,
    ) -> Result<WorkflowDetail, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let path = resolve_workflow_path(&wf_dir, workflow_name)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let parsed = parse_workflow_markdown(&raw).map_err(|diags| {
            diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let updated = patch_workflow_schedule_enabled(&raw, &parsed, enabled)?;
        std::fs::write(&path, &updated).map_err(|e| e.to_string())?;
        let _ = self
            .store
            .delete_schedule_rule_states(workspace_id, &parsed.name)
            .await;
        let detail = self
            .validate_workflow_markdown(&rt, workflow_name, &file_name, &updated)
            .await;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(detail)
    }

    /// Lifts Auto-run Suspension for a workflow, resets failure counters and Schedule Rule clocks,
    /// and emits `RunEvent::AutorunStateChanged` without modifying any workspace Markdown file.
    pub async fn resume_workflow_autorun(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<WorkflowAutorunState, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let wf_dir = Path::new(&rt.workspace.path).join("workflows");
        let canonical_name = match resolve_workflow_path(&wf_dir, workflow_name) {
            Ok(path) => std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse_workflow_markdown(&raw).ok())
                .map(|p| p.name)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| workflow_name.to_string()),
            Err(_) => {
                if self
                    .store
                    .get_workflow_autorun_state(workspace_id, workflow_name)
                    .await?
                    .is_some()
                {
                    workflow_name.to_string()
                } else {
                    return Err(format!("workflow `{workflow_name}` not found"));
                }
            }
        };

        let state = self
            .store
            .resume_workflow_autorun(workspace_id, &canonical_name)
            .await?;
        let key = (workspace_id.to_string(), format!("wf:{canonical_name}"));
        {
            let mut fire_guard = self.scheduler_last_fire.write().await;
            fire_guard.remove(&key);
        }
        {
            let mut skip_guard = self.scheduler_last_skip.write().await;
            skip_guard.remove(&key);
        }
        let _ = self.events_tx.send(RunEvent::AutorunStateChanged {
            workspace_id: workspace_id.to_string(),
            workflow_name: canonical_name,
            state: state.clone(),
        });
        Ok(state)
    }

    /// Lists sealed `.test.yaml` suites and static validation diagnostics for `workspace_id`.
    pub async fn list_workspace_tests(
        &self,
        workspace_id: &str,
    ) -> Result<(Vec<WorkflowTestSuiteSummary>, Vec<TestFileDiagnostic>), String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let wf_dir = ws_path.join("workflows");
        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let side_effect_tools = rt.registry.side_effect_names().await;
        let (avail_wfs, wf_contracts) = collect_workspace_workflow_names_and_contracts(&wf_dir);
        let configured_mcp = rt.configured_mcp_servers();

        let diagnostics = validate_workspace_test_files(
            ws_path,
            &TestValidationContext {
                available_workflows: &avail_wfs,
                workflow_contracts: &wf_contracts,
                registered_tools: &reg_tools,
                approval_gated_tools: &approval_tools,
                side_effect_tools: &side_effect_tools,
                configured_mcp_servers: &configured_mcp,
            },
        );

        let suites = discover_workspace_test_files(ws_path)
            .into_iter()
            .filter_map(|tf| {
                let target_wf = tf.target_workflow;
                let file_name = tf.file_name;
                tf.parsed.ok().map(|parsed| WorkflowTestSuiteSummary {
                    workflow: target_wf,
                    file_name,
                    cases: parsed
                        .cases
                        .into_iter()
                        .map(|c| WorkflowTestCaseSummary {
                            name: c.name,
                            description: c.description,
                        })
                        .collect(),
                })
            })
            .collect();

        Ok((suites, diagnostics))
    }

    /// Runs sealed `.test.yaml` test cases for `workspace_id` in isolated sandboxes.
    pub async fn run_workspace_tests(
        &self,
        workspace_id: &str,
        workflow: Option<String>,
        case: Option<String>,
        include_callers: bool,
    ) -> Result<RunTestsSummary, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        run_core_workspace_tests(RunWorkspaceTestsOptions {
            workspace: rt.workspace.clone(),
            workflow_filter: workflow,
            case_filter: case,
            include_callers,
            models: rt.models.clone(),
            default_model: rt.default_model.clone(),
            registry: rt.registry.clone(),
            resolver: rt.resolver.clone(),
            redactor: rt.redactor.clone(),
            persistent_store: self.store.clone(),
        })
        .await
    }

    /// Captures a completed run trace as a sealed test case inside the workflow's `.test.yaml`.
    pub async fn save_run_as_test(
        &self,
        workspace_id: &str,
        trace_id: &str,
    ) -> Result<SaveTestCaseResult, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let saved = save_run_as_test_case(&self.store, &rt.workspace, trace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(saved)
    }
}

fn resolve_workflow_path(wf_dir: &Path, name_or_file: &str) -> Result<PathBuf, String> {
    let direct = wf_dir.join(name_or_file);
    if direct.exists() {
        return Ok(direct);
    }
    let with_ext = wf_dir.join(format!("{}.md", name_or_file.trim_end_matches(".md")));
    if with_ext.exists() {
        return Ok(with_ext);
    }
    if wf_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(wf_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().and_then(|x| x.to_str()) == Some("md") {
                    if let Ok(raw) = std::fs::read_to_string(entry.path()) {
                        if let Ok(parsed) = parse_workflow_markdown(&raw) {
                            if parsed.name == name_or_file {
                                return Ok(entry.path());
                            }
                        }
                    }
                }
            }
        }
    }
    Err(format!("workflow `{name_or_file}` not found"))
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .trim()
        .trim_end_matches(".md")
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "untitled_workflow".to_string()
    } else {
        clean
    }
}

/// Splits a YAML value tail into `(value_trimmed, trailing_comment_with_leading_space)`
/// while respecting single- and double-quoted strings.
fn split_yaml_value_and_comment(raw: &str) -> (&str, &str) {
    let bytes = raw.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'#' => {
                    let preceded_by_ws = i == 0 || bytes[i - 1].is_ascii_whitespace();
                    if preceded_by_ws {
                        let val_slice = raw[..i].trim();
                        let comment_start = raw[..i].trim_end().len();
                        return (val_slice, &raw[comment_start..]);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    (raw.trim(), "")
}

/// Patches only the `schedule` enabled state inside a workflow's YAML frontmatter in place,
/// preserving comments, formatting, schedule expression/input, and the Markdown body.
fn patch_workflow_schedule_enabled(
    raw: &str,
    parsed: &ParsedWorkflow,
    enabled: bool,
) -> Result<String, String> {
    let Some(sched) = &parsed.schedule else {
        return Err(format!(
            "workflow `{}` has no schedule configured",
            parsed.name
        ));
    };

    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_newline = raw.ends_with('\n');
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(ToString::to_string).collect();
    if had_trailing_newline && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    if lines.is_empty() || lines[0].trim() != "---" {
        return Err("workflow is missing opening YAML frontmatter `---`".to_string());
    }
    let Some(fm_end_idx) = lines.iter().enumerate().skip(1).find_map(|(i, l)| {
        if l.trim() == "---" {
            Some(i)
        } else {
            None
        }
    }) else {
        return Err("workflow is missing closing YAML frontmatter `---`".to_string());
    };

    let Some(sched_idx) = (1..fm_end_idx).find(|&i| {
        let line = &lines[i];
        !line.starts_with(' ')
            && !line.starts_with('\t')
            && line
                .strip_prefix("schedule:")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    }) else {
        return Err(format!(
            "could not locate top-level `schedule:` key in `{}` frontmatter",
            parsed.name
        ));
    };

    let after_colon = lines[sched_idx]
        .strip_prefix("schedule:")
        .unwrap_or("")
        .to_string();
    let (val_part, comment_part) = split_yaml_value_and_comment(&after_colon);
    let bool_str = if enabled { "true" } else { "false" };

    if val_part.is_empty() {
        let mut block_end = sched_idx + 1;
        while block_end < fm_end_idx {
            let l = &lines[block_end];
            let trimmed = l.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || l.starts_with(' ')
                || l.starts_with('\t')
            {
                block_end += 1;
            } else {
                break;
            }
        }

        let child_indent = (sched_idx + 1..block_end)
            .find_map(|i| {
                let l = &lines[i];
                let trimmed = l.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    None
                } else {
                    let ws_len = l.len() - l.trim_start_matches([' ', '\t']).len();
                    Some(l[..ws_len].to_string())
                }
            })
            .unwrap_or_else(|| "  ".to_string());

        let enabled_line_idx = (sched_idx + 1..block_end).find(|&i| {
            let l = &lines[i];
            if let Some(rest) = l.strip_prefix(&child_indent) {
                !rest.starts_with(' ')
                    && !rest.starts_with('\t')
                    && rest.strip_prefix("enabled:").is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with(char::is_whitespace)
                    })
            } else {
                false
            }
        });

        if let Some(idx) = enabled_line_idx {
            let existing_tail = lines[idx]
                .strip_prefix(&child_indent)
                .and_then(|s| s.strip_prefix("enabled:"))
                .unwrap_or("")
                .to_string();
            let (_, trailing_comment) = split_yaml_value_and_comment(&existing_tail);
            lines[idx] = format!("{child_indent}enabled: {bool_str}{trailing_comment}");
        } else {
            let insert_at = (sched_idx + 1..block_end)
                .find(|&i| {
                    lines[i].strip_prefix(&child_indent).is_some_and(|rest| {
                        !rest.starts_with(' ')
                            && !rest.starts_with('\t')
                            && (rest.starts_with("every:") || rest.starts_with("cron:"))
                    })
                })
                .map(|i| i + 1)
                .unwrap_or(sched_idx + 1);
            lines.insert(insert_at, format!("{child_indent}enabled: {bool_str}"));
        }
    } else if val_part.starts_with('{') && val_part.ends_with('}') {
        let inner = val_part[1..val_part.len() - 1].trim();
        let new_inner = patch_flow_mapping_enabled(inner, bool_str);
        lines[sched_idx] = format!("schedule: {{ {new_inner} }}{comment_part}");
    } else {
        let kind_key = match sched.kind {
            ScheduleKind::Cron(_) => "cron",
            ScheduleKind::IntervalSecs(_) => "every",
        };
        let quoted_expr =
            serde_json::to_string(&sched.expression).unwrap_or_else(|_| format!("\"{}\"", sched.expression));
        let header = format!("schedule:{comment_part}");
        let expr_line = format!("  {kind_key}: {quoted_expr}");
        let enabled_line = format!("  enabled: {bool_str}");
        lines.splice(sched_idx..=sched_idx, [header, expr_line, enabled_line]);
    }

    let mut updated = lines.join(eol);
    if had_trailing_newline {
        updated.push_str(eol);
    }

    let reparsed = parse_workflow_markdown(&updated).map_err(|diags| {
        format!(
            "toggled workflow failed to re-parse: {}",
            diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ")
        )
    })?;
    if reparsed.schedule.as_ref().map(|s| s.enabled) != Some(enabled) {
        return Err("failed to update workflow schedule enabled state".to_string());
    }
    Ok(updated)
}

fn patch_flow_mapping_enabled(inner: &str, bool_str: &str) -> String {
    if inner.trim().is_empty() {
        return format!("enabled: {bool_str}");
    }
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_single {
            cur.push(ch);
            if ch == '\'' {
                if chars.peek() == Some(&'\'') {
                    if let Some(next_ch) = chars.next() {
                        cur.push(next_ch);
                    }
                } else {
                    in_single = false;
                }
            }
        } else if in_double {
            cur.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else if ch == '"' {
                in_double = false;
            }
        } else {
            match ch {
                '\'' => {
                    in_single = true;
                    cur.push(ch);
                }
                '"' => {
                    in_double = true;
                    cur.push(ch);
                }
                '{' | '[' => {
                    depth += 1;
                    cur.push(ch);
                }
                '}' | ']' => {
                    depth = depth.saturating_sub(1);
                    cur.push(ch);
                }
                ',' if depth == 0 => {
                    parts.push(cur.trim().to_string());
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }

    let mut replaced = false;
    for part in &mut parts {
        if let Some((k, _)) = part.split_once(':') {
            if k.trim() == "enabled" {
                *part = format!("enabled: {bool_str}");
                replaced = true;
            }
        }
    }
    if !replaced {
        parts.push(format!("enabled: {bool_str}"));
    }
    parts.join(", ")
}
