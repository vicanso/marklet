use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::actors::{validate_actors_diagnostics, ACTORS_YAML_REL_PATH};
use crate::config::connections::ConnectionsYamlFile;
use crate::config::connections_validate::validate_connections_diagnostics_with_models;
use crate::config::models::validate_default_model_is_chat;
use crate::config::networks::GLOBAL_NETWORKS_REL_PATH;
use crate::config::schedules::check_deprecated_scheduled_jobs;
use crate::config::tools::{
    load_tools_file, validate_tools_diagnostics_with_connections, ToolConfig, ToolType, TsRuntime,
};
use crate::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, workflow_can_pause_for_operator,
    DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic, WorkflowValidationOptions,
};
use crate::config::workspace::validate_workspace_config;
use crate::evals::{discover_workspace_eval_files, validate_eval_file_with_context};
use crate::panels::{discover_workspace_panels, PanelMeta};
use crate::registry::ts::{check_sandbox_bundle_syntax, detect_ts_host_runtime, load_ts_source};
use crate::registry::ts_modules::{resolve_sandbox_bundle, SandboxBundle, TsEntry};
use crate::testing::{
    collect_affected_workflows, discover_workspace_test_files, validate_test_file_with_a2a_peers,
    TestValidationContext,
};

use super::WorkspaceSnapshot;

/// Target slice for `WorkspaceSnapshot::check`.
#[derive(Debug, Clone, Copy)]
pub enum CheckScope<'a> {
    /// Full 11-phase workspace verification (`marklet check`).
    Full { probe_host_runtime: bool },
    /// Scoped `Candidate` L1 / `Revision` revert verification.
    Candidate {
        target_workflow: Option<&'a str>,
        modified_paths: &'a [String],
        full_revert: bool,
    },
}

impl Default for CheckScope<'_> {
    fn default() -> Self {
        Self::Full {
            probe_host_runtime: false,
        }
    }
}

/// Validation result for a single `ParsedWorkflow`.
///
/// Derefs directly to `[WorkflowDiagnostic]` so assertions and formatters consume it seamlessly.
#[derive(Debug, Clone)]
pub struct CheckedWorkflow {
    pub diagnostics: Vec<WorkflowDiagnostic>,
    pub error_count: usize,
    pub warning_count: usize,
    pub callable_as_tool: bool,
    pub published: bool,
    pub can_pause_for_operator: bool,
    /// `published && error_count == 0 && callable_as_tool && !allowed_actors_empty`.
    pub published_ready: bool,
    /// `published_ready && !can_pause_for_operator`.
    pub published_mcp_eligible: bool,
}

impl Deref for CheckedWorkflow {
    type Target = [WorkflowDiagnostic];

    fn deref(&self) -> &[WorkflowDiagnostic] {
        &self.diagnostics
    }
}

impl CheckedWorkflow {
    pub fn has_errors(&self) -> bool {
        self.error_count > 0
    }

    pub fn ensure_runnable(&self, workflow_name: &str) -> Result<(), String> {
        let errors: Vec<&str> = self
            .diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .map(|d| d.message.as_str())
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Workflow `{workflow_name}` failed validation: {}",
                errors.join("; ")
            ))
        }
    }
}

/// Entry produced by `WorkspaceSnapshot::check_workflows` in deterministic `file_name` order.
#[derive(Debug, Clone)]
pub enum CheckedWorkflowEntry {
    Parsed {
        file_name: String,
        stem: String,
        workflow: Arc<ParsedWorkflow>,
        check: CheckedWorkflow,
    },
    ParseError {
        file_name: String,
        stem: String,
        diagnostics: Vec<WorkflowDiagnostic>,
    },
}

/// Validation result for an unsaved `Workflow` Markdown draft plus matching `Test Case`s.
#[derive(Debug, Clone)]
pub struct DraftWorkflowCheck {
    pub parsed: Option<ParsedWorkflow>,
    pub diagnostics: Vec<WorkflowDiagnostic>,
    pub callable_as_tool: bool,
    pub published_mcp_eligible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDiagnostic {
    pub artifact: String,
    pub subject: Option<String>,
    pub include_line_in_cli: bool,
    pub diagnostic: WorkflowDiagnostic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceCheckItem {
    Diagnostic(WorkspaceDiagnostic),
    OkWorkflow { file_name: String },
    OkPanel { file_name: String, title: String },
}

impl fmt::Display for WorkspaceCheckItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diagnostic(d) => {
                let tag = match d.diagnostic.severity {
                    DiagnosticSeverity::Error => "ERR",
                    DiagnosticSeverity::Warning => "WRN",
                    DiagnosticSeverity::Info => "INF",
                };
                if d.include_line_in_cli {
                    write!(
                        f,
                        "{tag} {}:{} [{}] {}",
                        d.artifact,
                        d.diagnostic.line + 1,
                        d.diagnostic.code,
                        d.diagnostic.message
                    )
                } else {
                    write!(
                        f,
                        "{tag} {} [{}] {}",
                        d.artifact, d.diagnostic.code, d.diagnostic.message
                    )
                }
            }
            Self::OkWorkflow { file_name } => write!(f, "OK  {file_name}"),
            Self::OkPanel { file_name, title } => {
                write!(f, "OK  {file_name} (panel: {title})")
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceCheckReport {
    pub items: Vec<WorkspaceCheckItem>,
    pub diagnostics: Vec<WorkspaceDiagnostic>,
    pub panels: Vec<PanelMeta>,
    pub affected_workflows: Vec<String>,
    pub error_count: usize,
    pub warning_count: usize,
}

impl WorkspaceCheckReport {
    pub fn has_errors(&self) -> bool {
        self.error_count > 0
    }

    pub fn into_cli_result(self) -> Result<(), String> {
        if self.error_count > 0 {
            Err(format!("check failed with {} error(s)", self.error_count))
        } else {
            Ok(())
        }
    }

    /// Formats errors and warnings as `[CODE] subject: message` strings matching `CandidateVerificationReport`.
    pub fn into_l1_messages(self) -> (Vec<String>, Vec<String>, Vec<String>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        for item in self.diagnostics {
            let formatted = match item.subject {
                Some(subj) if item.diagnostic.code != "RAW_CONFIG_ERROR" => {
                    format!("[{}] {}: {}", item.diagnostic.code, subj, item.diagnostic.message)
                }
                _ if item.diagnostic.code == "RAW_CONFIG_ERROR" => item.diagnostic.message,
                _ => format!("[{}] {}", item.diagnostic.code, item.diagnostic.message),
            };
            match item.diagnostic.severity {
                DiagnosticSeverity::Error => errors.push(formatted),
                DiagnosticSeverity::Warning | DiagnosticSeverity::Info => warnings.push(formatted),
            }
        }
        (self.affected_workflows, errors, warnings)
    }

    fn push_diag(
        &mut self,
        artifact: impl Into<String>,
        subject: Option<String>,
        include_line_in_cli: bool,
        diagnostic: WorkflowDiagnostic,
    ) {
        match diagnostic.severity {
            DiagnosticSeverity::Error => self.error_count += 1,
            DiagnosticSeverity::Warning => self.warning_count += 1,
            DiagnosticSeverity::Info => {}
        }
        let wd = WorkspaceDiagnostic {
            artifact: artifact.into(),
            subject,
            include_line_in_cli,
            diagnostic,
        };
        self.items.push(WorkspaceCheckItem::Diagnostic(wd.clone()));
        self.diagnostics.push(wd);
    }

    fn push_simple(
        &mut self,
        artifact: impl Into<String>,
        subject: Option<String>,
        severity: DiagnosticSeverity,
        code: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.push_diag(
            artifact,
            subject,
            false,
            WorkflowDiagnostic::source((0, 0, 0, 0), severity, code, message),
        );
    }
}

pub(crate) fn compute_checked_workflow(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
) -> CheckedWorkflow {
    let diagnostics = if wf.is_builtin {
        Vec::new()
    } else {
        validate_workflow_with_options(wf, opts)
    };
    finalize_checked_workflow(wf, diagnostics, opts)
}

pub(crate) fn finalize_checked_workflow(
    wf: &ParsedWorkflow,
    diagnostics: Vec<WorkflowDiagnostic>,
    opts: &WorkflowValidationOptions<'_>,
) -> CheckedWorkflow {
    let error_count = diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .count();
    let warning_count = diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Warning)
        .count();
    let callable_as_tool = wf
        .description
        .as_deref()
        .is_some_and(|d| !d.trim().is_empty())
        && wf.input_schema.is_some()
        && wf.output_schema.is_some();
    let published = wf.published;
    let empty_contracts = HashMap::new();
    let empty_approval = HashSet::new();
    let can_pause_for_operator = if published {
        workflow_can_pause_for_operator(
            wf,
            opts.workflow_contracts.unwrap_or(&empty_contracts),
            opts.approval_gated_tools.unwrap_or(&empty_approval),
        )
    } else {
        false
    };
    let has_actors = wf.allowed_actors.iter().any(|a| !a.trim().is_empty());
    let published_ready = published && error_count == 0 && callable_as_tool && has_actors;
    let published_mcp_eligible = published_ready && !can_pause_for_operator;

    CheckedWorkflow {
        diagnostics,
        error_count,
        warning_count,
        callable_as_tool,
        published,
        can_pause_for_operator,
        published_ready,
        published_mcp_eligible,
    }
}

fn run_ts_tools_checks(
    tools: &[ToolConfig],
    connections_file: &ConnectionsYamlFile,
    ws_dir: &Path,
    marklet_home: Option<&Path>,
    include_global: bool,
    probe_host_runtime: bool,
    report: &mut WorkspaceCheckReport,
) {
    let _ = connections_file;
    let mut warned_missing_host_rt = false;

    for tool in tools {
        if tool.tool_type != ToolType::Ts {
            continue;
        }
        let is_global = tool
            .source_file
            .as_deref()
            .is_some_and(|s| s.starts_with("global:"));
        if is_global && !include_global {
            continue;
        }
        let script_root = if is_global {
            marklet_home.unwrap_or(ws_dir)
        } else {
            ws_dir
        };

        match tool.runtime.unwrap_or_default() {
            TsRuntime::Sandbox => {
                let code_opt = tool.code.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let entry = if let Some(code) = code_opt {
                    TsEntry::Inline { code }
                } else {
                    if let Err(err) = load_ts_source(tool, script_root) {
                        report.push_simple(
                            "tools.yaml",
                            Some(tool.name.clone()),
                            DiagnosticSeverity::Error,
                            "TS_SCRIPT_MISSING",
                            format!("`{}`: {err}", tool.name),
                        );
                        continue;
                    }
                    TsEntry::Script {
                        rel_path: tool.script.as_deref().unwrap_or(""),
                    }
                };

                match resolve_sandbox_bundle(&tool.name, script_root, entry) {
                    Err(issue) => {
                        report.push_simple(
                            "tools.yaml",
                            Some(tool.name.clone()),
                            DiagnosticSeverity::Error,
                            issue.code,
                            issue.message,
                        );
                    }
                    Ok(bundle) => {
                        if let Err(err) = check_sandbox_bundle_syntax(&bundle) {
                            report.push_simple(
                                "tools.yaml",
                                Some(tool.name.clone()),
                                DiagnosticSeverity::Error,
                                "TS_SANDBOX_SYNTAX",
                                format!("`{}`: {err}", tool.name),
                            );
                        } else {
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
                                    report.push_simple(
                                        "tools.yaml",
                                        Some(tool.name.clone()),
                                        DiagnosticSeverity::Error,
                                        "TS_SANDBOX_SYNTAX",
                                        format!("`{}`: {err}", tool.name),
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            TsRuntime::Host => {
                if let Err(err) = load_ts_source(tool, script_root) {
                    report.push_simple(
                        "tools.yaml",
                        Some(tool.name.clone()),
                        DiagnosticSeverity::Error,
                        "TS_SCRIPT_MISSING",
                        format!("`{}`: {err}", tool.name),
                    );
                    continue;
                }
                if probe_host_runtime && !warned_missing_host_rt {
                    if let Err(err) = detect_ts_host_runtime() {
                        warned_missing_host_rt = true;
                        report.push_simple(
                            "tools.yaml",
                            Some(tool.name.clone()),
                            DiagnosticSeverity::Warning,
                            "TS_HOST_RUNTIME_MISSING",
                            format!("`{}`: {err}", tool.name),
                        );
                    }
                }
            }
        }
    }
}

pub(crate) fn run_full_check(
    snap: &WorkspaceSnapshot,
    probe_host_runtime: bool,
) -> WorkspaceCheckReport {
    let mut report = WorkspaceCheckReport::default();

    if let Some(d) = check_deprecated_scheduled_jobs(&snap.workspace_dir) {
        report.push_diag("config/schedules.yaml", None, false, d);
    }

    if let Some(err) = &snap.networks_error {
        report.push_simple(
            GLOBAL_NETWORKS_REL_PATH,
            None,
            DiagnosticSeverity::Error,
            "INVALID_NETWORKS_CONFIG",
            err,
        );
    }

    if let Some(err) = &snap.workspace_config_error {
        report.push_simple(
            "config/workspace.yaml",
            None,
            DiagnosticSeverity::Error,
            "INVALID_WORKSPACE_CONFIG",
            err,
        );
    } else {
        for d in validate_workspace_config(&snap.workspace_config_file) {
            report.push_simple(
                "config/workspace.yaml",
                None,
                d.severity,
                d.code,
                d.message,
            );
        }
    }

    if let Some(err) = &snap.connections_error {
        report.push_simple(
            "config/connections.yaml",
            None,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            err,
        );
    } else {
        let mcp_set: BTreeSet<String> = snap.configured_mcp_servers.iter().cloned().collect();
        for d in validate_connections_diagnostics_with_models(
            &snap.connections_file,
            &snap.workspace_dir,
            &mcp_set,
            Some(&snap.models),
        ) {
            let file_label = d
                .source_file
                .as_deref()
                .unwrap_or("config/connections.yaml");
            report.push_simple(
                file_label,
                Some(d.connection_name),
                d.severity,
                d.code,
                d.message,
            );
        }
    }

    if let Some(err) = &snap.actors_error {
        report.push_simple(
            ACTORS_YAML_REL_PATH,
            None,
            DiagnosticSeverity::Error,
            "INVALID_ACTORS_CONFIG",
            err,
        );
    } else {
        for d in validate_actors_diagnostics(&snap.actors_file) {
            report.push_simple(ACTORS_YAML_REL_PATH, None, d.severity, d.code, d.message);
        }
    }

    if let Some(err) = &snap.tools_error {
        report.push_simple(
            "tools.yaml",
            None,
            DiagnosticSeverity::Error,
            "INVALID_TOOLS_CONFIG",
            err,
        );
    } else {
        for d in
            validate_tools_diagnostics_with_connections(&snap.tools_file, &snap.connections_file)
        {
            report.push_simple(
                "tools.yaml",
                Some(d.tool_name),
                d.severity,
                d.code,
                d.message,
            );
        }
    }

    if let Some(err) = &snap.models_error {
        report.push_simple(
            "config/models.yaml",
            None,
            DiagnosticSeverity::Error,
            "INVALID_MODELS_CONFIG",
            err,
        );
    } else if let Some(dm) = snap
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !snap.registered_models.contains(dm) {
            report.push_simple(
                "models.yaml",
                None,
                DiagnosticSeverity::Error,
                "UNKNOWN_DEFAULT_MODEL",
                format!("Workspace default model `{dm}` is not registered in models.yaml"),
            );
        } else if let Some(msg) = validate_default_model_is_chat(Some(dm), &snap.models) {
            report.push_simple(
                "models.yaml",
                None,
                DiagnosticSeverity::Error,
                "INVALID_DEFAULT_MODEL_KIND",
                msg,
            );
        }
    }

    if snap.tools_error.is_none() {
        run_ts_tools_checks(
            &snap.tools_file.tools,
            &snap.connections_file,
            &snap.workspace_dir,
            snap.marklet_home.as_deref(),
            true,
            probe_host_runtime,
            &mut report,
        );
    }

    for entry in &snap.workflows.entries {
        match &entry.parsed {
            Ok(parsed) => {
                let checked = snap.check_workflow(parsed);
                if checked.diagnostics.is_empty() {
                    report.items.push(WorkspaceCheckItem::OkWorkflow {
                        file_name: entry.file_name.clone(),
                    });
                } else {
                    for d in checked.diagnostics {
                        report.push_diag(
                            entry.file_name.clone(),
                            Some(parsed.name.clone()),
                            true,
                            d,
                        );
                    }
                }
            }
            Err(diags) => {
                for d in diags.iter() {
                    report.push_diag(
                        entry.file_name.clone(),
                        Some(entry.file_name.clone()),
                        true,
                        d.clone(),
                    );
                }
            }
        }
    }

    let test_ctx = snap.test_validation_context();
    for tf in discover_workspace_test_files(&snap.workspace_dir) {
        for d in validate_test_file_with_a2a_peers(&tf, &test_ctx, &snap.configured_a2a_peers) {
            report.push_simple(
                d.file_name.clone(),
                Some(d.file_name),
                d.severity,
                d.code,
                d.message,
            );
        }
    }

    let eval_ctx = snap.eval_validation_context();
    for ef in discover_workspace_eval_files(&snap.workspace_dir) {
        for d in validate_eval_file_with_context(&ef, &eval_ctx) {
            report.push_simple(
                d.file_name.clone(),
                Some(d.file_name),
                d.severity,
                d.code,
                d.message,
            );
        }
    }

    let (panel_bundles, panel_diags) =
        discover_workspace_panels(&snap.workspace_dir, &snap.connections_file);
    let mut panel_errors = HashSet::new();
    for d in panel_diags {
        if d.severity == DiagnosticSeverity::Error {
            panel_errors.insert(d.panel_name.clone());
        }
        report.push_simple(
            d.file_name,
            Some(d.panel_name),
            d.severity,
            d.code,
            d.message,
        );
    }
    for bundle in panel_bundles {
        let failed = panel_errors.contains(&bundle.meta.name);
        if !failed {
            report.items.push(WorkspaceCheckItem::OkPanel {
                file_name: bundle.meta.file_name.clone(),
                title: bundle.meta.title.clone(),
            });
        }
        report.panels.push(bundle.meta);
    }

    report
}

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

pub(crate) fn run_candidate_check(
    snap: &WorkspaceSnapshot,
    target_workflow: Option<&str>,
    modified_paths: &[String],
    full_revert: bool,
) -> WorkspaceCheckReport {
    let mut report = WorkspaceCheckReport::default();
    let target_wf = target_workflow.map(str::trim).unwrap_or("");

    // 1. Validate local candidate config/tools.yaml (if present) and TypeScript Tool modules
    match &snap.local_tools {
        Err(err) => {
            report.push_simple(
                "config/tools.yaml",
                None,
                DiagnosticSeverity::Error,
                "RAW_CONFIG_ERROR",
                format!("Invalid candidate tools config: {err}"),
            );
        }
        Ok(local_tools) => {
            let mut check_tools = local_tools.clone();
            if let Some(home) = snap.marklet_home.as_deref() {
                let extra_hosts: Option<Vec<String>> = if snap.tools_error.is_none() {
                    Some(snap.tools_file.sandbox_network.allowed_hosts.clone())
                } else {
                    let same_dir = match (home.canonicalize(), snap.workspace_dir.canonicalize()) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => home == snap.workspace_dir,
                    };
                    if same_dir {
                        None
                    } else {
                        load_tools_file(home)
                            .ok()
                            .map(|g| g.sandbox_network.allowed_hosts)
                    }
                };
                if let Some(hosts) = extra_hosts {
                    for host in hosts {
                        if !check_tools.sandbox_network.allowed_hosts.contains(&host) {
                            check_tools.sandbox_network.allowed_hosts.push(host);
                        }
                    }
                }
            }
            for d in
                validate_tools_diagnostics_with_connections(&check_tools, &snap.connections_file)
            {
                report.push_simple(
                    "config/tools.yaml",
                    Some(d.tool_name),
                    d.severity,
                    d.code,
                    d.message,
                );
            }
            run_ts_tools_checks(
                &local_tools.tools,
                &snap.connections_file,
                &snap.workspace_dir,
                snap.marklet_home.as_deref(),
                false,
                false,
                &mut report,
            );
        }
    }
    if snap.local_tools.is_ok()
        && let Some(err) = &snap.tools_error
    {
        report.push_simple(
            "config/tools.yaml",
            None,
            DiagnosticSeverity::Error,
            "RAW_CONFIG_ERROR",
            format!("Failed to load workspace tools: {err}"),
        );
    }

    // 2. Parse errors on workflows/**/*.md for modified, target, or full revert
    let wf_dir = snap.workspace_dir.join("workflows");
    let mut alias_to_wf: HashMap<String, ParsedWorkflow> = HashMap::new();
    let mut ordered_entries: Vec<(String, ParsedWorkflow)> = Vec::new();
    for entry in &snap.workflows.entries {
        if let Ok(ref parsed_arc) = entry.parsed {
            let parsed = parsed_arc.as_ref();
            let canonical = if !parsed.name.trim().is_empty() {
                parsed.name.trim().to_string()
            } else {
                entry.stem.clone()
            };
            alias_to_wf.insert(canonical.clone(), parsed.clone());
            alias_to_wf
                .entry(entry.stem.clone())
                .or_insert_with(|| parsed.clone());
            ordered_entries.push((canonical, parsed.clone()));
        }
    }

    let modified_wf_paths: HashSet<&str> = modified_paths
        .iter()
        .map(String::as_str)
        .filter(|p| p.starts_with("workflows/") && p.ends_with(".md"))
        .collect();
    let mut all_md_paths = Vec::new();
    collect_md_paths_recursive(&wf_dir, &mut all_md_paths);
    let mut parse_failed_paths = HashSet::new();

    for md_path in &all_md_paths {
        let rel = md_path
            .strip_prefix(&snap.workspace_dir)
            .unwrap_or(md_path)
            .to_string_lossy()
            .replace('\\', "/");
        let stem = md_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let should_check = full_revert
            || modified_wf_paths.contains(rel.as_str())
            || (!target_wf.is_empty() && stem == target_wf);
        if should_check
            && let Ok(raw) = std::fs::read_to_string(md_path)
            && let Err(parse_diags) = parse_workflow_markdown(&raw)
        {
            parse_failed_paths.insert(rel.clone());
            for d in parse_diags {
                report.push_diag(rel.clone(), Some(rel.clone()), true, d);
            }
        }
    }

    // 3. Determine transitive affected workflows closure
    let mut affected_workflows = Vec::new();
    let mut seen_affected = HashSet::new();
    if full_revert || target_wf.is_empty() {
        for (canonical, _) in &ordered_entries {
            if seen_affected.insert(canonical.clone()) {
                affected_workflows.push(canonical.clone());
            }
        }
    } else {
        for wf_name in collect_affected_workflows(&wf_dir, target_wf) {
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
        if !alias_to_wf.contains_key(target_wf) {
            let expected_rel = format!("workflows/{target_wf}.md");
            if !parse_failed_paths.contains(&expected_rel) {
                report.push_simple(
                    expected_rel,
                    None,
                    DiagnosticSeverity::Error,
                    "MISSING_WORKFLOW",
                    format!("Target workflow `{target_wf}` not found in candidate workflows/"),
                );
            }
        }
    }

    for wf_name in &affected_workflows {
        let Some(wf) = alias_to_wf.get(wf_name) else {
            continue;
        };
        let checked = snap.check_workflow(wf);
        for d in checked.diagnostics {
            report.push_diag(
                format!("workflows/{}.md", wf.name),
                Some(wf.name.clone()),
                true,
                d,
            );
        }
    }

    let affected_set: HashSet<&str> = affected_workflows.iter().map(String::as_str).collect();
    let modified_set: HashSet<&str> = modified_paths.iter().map(String::as_str).collect();

    let test_ctx = snap.test_validation_context();
    for tf in discover_workspace_test_files(&snap.workspace_dir) {
        let canonical = alias_to_wf
            .get(&tf.target_workflow)
            .or_else(|| alias_to_wf.get(&tf.stem))
            .map(|w| w.name.as_str())
            .unwrap_or(tf.target_workflow.as_str());
        let test_rel = format!("workflows/{}", tf.file_name);
        if full_revert
            || affected_set.contains(canonical)
            || affected_set.contains(tf.stem.as_str())
            || modified_set.contains(test_rel.as_str())
        {
            for d in validate_test_file_with_a2a_peers(&tf, &test_ctx, &snap.configured_a2a_peers) {
                report.push_simple(
                    d.file_name.clone(),
                    Some(d.file_name),
                    d.severity,
                    d.code,
                    d.message,
                );
            }
        }
    }

    let eval_ctx = snap.eval_validation_context();
    for ef in discover_workspace_eval_files(&snap.workspace_dir) {
        let canonical = alias_to_wf
            .get(&ef.target_workflow)
            .or_else(|| alias_to_wf.get(&ef.stem))
            .map(|w| w.name.as_str())
            .unwrap_or(ef.target_workflow.as_str());
        let eval_rel = format!("workflows/{}", ef.file_name);
        if full_revert
            || affected_set.contains(canonical)
            || affected_set.contains(ef.stem.as_str())
            || modified_set.contains(eval_rel.as_str())
        {
            for d in validate_eval_file_with_context(&ef, &eval_ctx) {
                report.push_simple(
                    d.file_name.clone(),
                    Some(d.file_name),
                    d.severity,
                    d.code,
                    d.message,
                );
            }
        }
    }

    report.affected_workflows = affected_workflows;
    report
}

pub(crate) fn run_draft_check(
    snap: &WorkspaceSnapshot,
    file_name: &str,
    raw_markdown: &str,
) -> DraftWorkflowCheck {
    match parse_workflow_markdown(raw_markdown) {
        Ok(parsed) => {
            let stem = file_name.trim_end_matches(".md").to_string();

            // Evict any stale name/stem contract previously belonging to `file_name` unless
            // another sibling file on disk uses that same name, then overlay the draft contract.
            let previous_entry = snap
                .workflows
                .entries
                .iter()
                .find(|e| e.file_name == file_name || e.stem == stem);
            let old_name = previous_entry.and_then(|e| match &e.parsed {
                Ok(p) if !p.name.trim().is_empty() => Some(p.name.trim().to_string()),
                _ => None,
            });

            let mut avail_wfs = snap.workflows.available_workflows.clone();
            let mut wf_contracts = snap.workflows.workflow_contracts.clone();

            if let Some(ref prev_name) = old_name
                && prev_name != &parsed.name
            {
                let claimed_elsewhere = snap.workflows.entries.iter().any(|e| {
                    e.file_name != file_name
                        && matches!(&e.parsed, Ok(p) if p.name.trim() == prev_name)
                });
                if !claimed_elsewhere {
                    avail_wfs.remove(prev_name);
                    wf_contracts.remove(prev_name);
                }
            }

            if !parsed.name.trim().is_empty() {
                avail_wfs.insert(parsed.name.clone());
                wf_contracts.insert(parsed.name.clone(), parsed.clone());
            }
            avail_wfs.insert(stem.clone());
            wf_contracts.insert(stem.clone(), parsed.clone());

            let checked = if parsed.is_builtin {
                CheckedWorkflow {
                    diagnostics: Vec::new(),
                    error_count: 0,
                    warning_count: 0,
                    callable_as_tool: parsed
                        .description
                        .as_deref()
                        .is_some_and(|d| !d.trim().is_empty())
                        && parsed.input_schema.is_some()
                        && parsed.output_schema.is_some(),
                    published: parsed.published,
                    can_pause_for_operator: false,
                    published_ready: false,
                    published_mcp_eligible: false,
                }
            } else {
                let vopts = WorkflowValidationOptions {
                    registered_tools: Some(&snap.tool_catalog.registered_tools),
                    approval_gated_tools: Some(&snap.tool_catalog.approval_gated_tools),
                    unapproved_host_side_effect_tools: Some(
                        &snap.tool_catalog.unapproved_host_side_effect_tools,
                    ),
                    registered_models: Some(&snap.registered_models),
                    model_configs: Some(&snap.models),
                    default_model: snap.default_model.as_deref(),
                    available_workflows: Some(&avail_wfs),
                    configured_mcp_servers: Some(&snap.configured_mcp_servers),
                    configured_a2a_peers: Some(&snap.configured_a2a_peers),
                    workflow_contracts: Some(&wf_contracts),
                    tool_output_schemas: Some(&snap.tool_catalog.tool_output_schemas),
                    workspace_dir: Some(&snap.workspace_dir),
                    marklet_home: snap.marklet_home.as_deref(),
                    connections: Some(&snap.connections_file.connections),
                    actors: Some(&snap.actors_file),
                    configured_networks: Some(&snap.configured_networks),
                };
                compute_checked_workflow(&parsed, &vopts)
            };

            let mut diagnostics = checked.diagnostics;
            let tctx = TestValidationContext {
                available_workflows: &avail_wfs,
                workflow_contracts: &wf_contracts,
                registered_tools: &snap.tool_catalog.registered_tools,
                approval_gated_tools: &snap.tool_catalog.approval_gated_tools,
                side_effect_tools: &snap.tool_catalog.side_effect_tools,
                configured_mcp_servers: &snap.configured_mcp_servers,
            };
            for tf in discover_workspace_test_files(&snap.workspace_dir) {
                if tf.target_workflow == parsed.name
                    || tf.stem == stem
                    || tf.target_workflow == stem
                {
                    for d in
                        validate_test_file_with_a2a_peers(&tf, &tctx, &snap.configured_a2a_peers)
                    {
                        diagnostics.push(d.into_workflow_diagnostic());
                    }
                }
            }

            DraftWorkflowCheck {
                parsed: Some(parsed),
                diagnostics,
                callable_as_tool: checked.callable_as_tool,
                published_mcp_eligible: checked.published_mcp_eligible,
            }
        }
        Err(diagnostics) => DraftWorkflowCheck {
            parsed: None,
            diagnostics,
            callable_as_tool: false,
            published_mcp_eligible: false,
        },
    }
}
