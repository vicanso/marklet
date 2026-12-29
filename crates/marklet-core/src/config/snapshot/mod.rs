mod cache;
mod checks;
mod in_memory;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::actors::{load_actors_yaml, ActorsYamlFile};
use crate::config::connections::{load_connections_yaml, ConnectionsYamlFile};
use crate::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig,
};
use crate::config::networks::load_networks_file;
use crate::config::tools::{
    load_tools_file, load_tools_for_workspace, ToolsYamlFile,
};
use crate::config::workflow::{ParsedWorkflow, WorkflowValidationOptions};
use crate::config::workspace::{load_workspace_config_file, WorkspaceConfigFile};
use crate::evals::EvalValidationContext;
use crate::registry::{derive_static_tool_catalog, StaticToolCatalog};
use crate::testing::{
    discover_workspace_test_files, validate_test_file_with_a2a_peers, TestFileDiagnostic,
    TestValidationContext,
};

pub use crate::registry::{DynamicToolMeta, DynamicToolOverlay};
pub use cache::{WorkflowDirCache, WorkflowDirSnapshot, WorkflowFileEntry};
pub use checks::{
    CheckScope, CheckedWorkflow, CheckedWorkflowEntry, DraftWorkflowCheck, WorkspaceCheckItem,
    WorkspaceCheckReport, WorkspaceDiagnostic,
};
pub use in_memory::InMemoryWorkspace;

use checks::{compute_checked_workflow, run_candidate_check, run_draft_check, run_full_check};

/// Borrowed configuration slices supplied by a live `WorkspaceRuntime` or `HostWorkspaceSnapshot`
/// so daemon handlers avoid re-reading YAML files from disk on every request.
pub struct RuntimeSnapshotInputs<'a> {
    pub workspace_dir: &'a Path,
    pub marklet_home: Option<&'a Path>,
    pub tools_file: &'a ToolsYamlFile,
    pub connections_file: &'a ConnectionsYamlFile,
    pub actors_file: &'a ActorsYamlFile,
    pub models: &'a BTreeMap<String, ModelConfig>,
    pub default_model: Option<&'a str>,
    pub configured_networks: HashSet<String>,
    pub workflows: Arc<WorkflowDirSnapshot>,
    pub dynamic_tools: DynamicToolOverlay,
}

/// Authoritative, closed-world, pure-synchronous snapshot of a workspace's static configuration,
/// derived tool catalog (`Built-in Tool`s + `tools.yaml` + `Connection Tool`s), fingerprinted
/// `Workflow`s, and optional live MCP/A2A overlay.
#[derive(Clone)]
pub struct WorkspaceSnapshot {
    pub(crate) workspace_dir: PathBuf,
    pub(crate) marklet_home: Option<PathBuf>,
    pub(crate) workspace_config_file: WorkspaceConfigFile,
    pub(crate) workspace_config_error: Option<String>,
    pub(crate) connections_file: ConnectionsYamlFile,
    pub(crate) connections_error: Option<String>,
    pub(crate) actors_file: ActorsYamlFile,
    pub(crate) actors_error: Option<String>,
    pub(crate) models: BTreeMap<String, ModelConfig>,
    pub(crate) models_error: Option<String>,
    pub(crate) default_model: Option<String>,
    pub(crate) registered_models: HashSet<String>,
    pub(crate) tools_file: ToolsYamlFile,
    pub(crate) tools_error: Option<String>,
    pub(crate) local_tools: Result<ToolsYamlFile, String>,
    pub(crate) configured_mcp_servers: HashSet<String>,
    pub(crate) configured_a2a_peers: HashSet<String>,
    pub(crate) connection_names: HashSet<String>,
    pub(crate) sql_connection_names: HashSet<String>,
    pub(crate) configured_networks: HashSet<String>,
    pub(crate) networks_error: Option<String>,
    pub(crate) workflows: Arc<WorkflowDirSnapshot>,
    static_catalog: StaticToolCatalog,
    dynamic_overlay: DynamicToolOverlay,
    pub(crate) tool_catalog: StaticToolCatalog,
}

impl WorkspaceSnapshot {
    /// Loads workspace and global configs synchronously from disk, reusing the process-wide
    /// `WorkflowDirCache`. Never aborts early on malformed YAML: load errors are captured cleanly
    /// and emitted by `check(...)`.
    pub fn from_disk(workspace_dir: impl AsRef<Path>, marklet_home: Option<&Path>) -> Self {
        Self::from_disk_cached(workspace_dir, marklet_home, WorkflowDirCache::global())
    }

    /// Loads workspace configs synchronously from disk using an explicit `WorkflowDirCache`.
    pub fn from_disk_cached(
        workspace_dir: impl AsRef<Path>,
        marklet_home: Option<&Path>,
        cache: &WorkflowDirCache,
    ) -> Self {
        let ws_dir = workspace_dir.as_ref().to_path_buf();
        let home_buf = marklet_home.map(Path::to_path_buf);

        let (workspace_config_file, workspace_config_error) =
            match load_workspace_config_file(&ws_dir) {
                Ok(cfg) => (cfg, None),
                Err(err) => (WorkspaceConfigFile::default(), Some(err)),
            };

        let (connections_file, connections_error) = match load_connections_yaml(&ws_dir) {
            Ok(cf) => (cf, None),
            Err(err) => (ConnectionsYamlFile::default(), Some(err)),
        };

        let (actors_file, actors_error) = match load_actors_yaml(&ws_dir) {
            Ok(af) => (af, None),
            Err(err) => (ActorsYamlFile::default(), Some(err)),
        };

        let effective_home = home_buf.as_deref().unwrap_or(&ws_dir);
        let (models, mut models_error) =
            match load_models_for_workspace(effective_home, Some(&ws_dir)) {
                Ok(m) => (m, None),
                Err(err) => (
                    BTreeMap::from([(
                        "mock-smart".to_string(),
                        crate::config::models::builtin_mock_model(),
                    )]),
                    Some(err.to_string()),
                ),
            };
        let default_model = match load_default_model_for_workspace(effective_home, Some(&ws_dir)) {
            Ok(dm) => dm,
            Err(err) => {
                if models_error.is_none() {
                    models_error = Some(err.to_string());
                }
                None
            }
        };
        let registered_models: HashSet<String> = models.keys().cloned().collect();

        let (tools_file, tools_error) = match load_tools_for_workspace(home_buf.as_deref(), &ws_dir)
        {
            Ok(tf) => (tf, None),
            Err(err) => (ToolsYamlFile::default(), Some(err.to_string())),
        };
        let local_tools = load_tools_file(&ws_dir).map_err(|e| e.to_string());

        let configured_mcp_servers: HashSet<String> = tools_file
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let configured_a2a_peers: HashSet<String> = tools_file
            .a2a_peers
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let connection_names: HashSet<String> = connections_file
            .connections
            .iter()
            .map(|c| c.name.clone())
            .collect();
        let sql_connection_names: HashSet<String> = connections_file
            .connections
            .iter()
            .filter(|c| c.kind == crate::config::connections::ConnectionKind::Sql)
            .map(|c| c.name.clone())
            .collect();

        let (configured_networks, networks_error) = match home_buf.as_deref() {
            Some(home) => match load_networks_file(home) {
                Ok((nf, _)) => (nf.networks.into_keys().collect(), None),
                Err(err) => (HashSet::new(), Some(err)),
            },
            None => (HashSet::new(), None),
        };

        let mut static_catalog =
            derive_static_tool_catalog(&tools_file.tools, &connections_file.connections);
        static_catalog.apply_static_external_configs(&tools_file.mcp_servers, &tools_file.a2a_peers);
        let workflows = cache.load(&ws_dir.join("workflows"));

        Self {
            workspace_dir: ws_dir,
            marklet_home: home_buf,
            workspace_config_file,
            workspace_config_error,
            connections_file,
            connections_error,
            actors_file,
            actors_error,
            models,
            models_error,
            default_model,
            registered_models,
            tools_file,
            tools_error,
            local_tools,
            configured_mcp_servers,
            configured_a2a_peers,
            connection_names,
            sql_connection_names,
            configured_networks,
            networks_error,
            workflows,
            tool_catalog: static_catalog.clone(),
            static_catalog,
            dynamic_overlay: DynamicToolOverlay::default(),
        }
    }

    /// Constructs directly from live in-memory runtime configs + cached `Workflow`s + dynamic overlay.
    pub fn from_runtime(inputs: RuntimeSnapshotInputs<'_>) -> Self {
        let configured_mcp_servers: HashSet<String> = inputs
            .tools_file
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let configured_a2a_peers: HashSet<String> = inputs
            .tools_file
            .a2a_peers
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let connection_names: HashSet<String> = inputs
            .connections_file
            .connections
            .iter()
            .map(|c| c.name.clone())
            .collect();
        let sql_connection_names: HashSet<String> = inputs
            .connections_file
            .connections
            .iter()
            .filter(|c| c.kind == crate::config::connections::ConnectionKind::Sql)
            .map(|c| c.name.clone())
            .collect();
        let registered_models: HashSet<String> = inputs.models.keys().cloned().collect();
        let mut static_catalog = derive_static_tool_catalog(
            &inputs.tools_file.tools,
            &inputs.connections_file.connections,
        );
        static_catalog.apply_static_external_configs(
            &inputs.tools_file.mcp_servers,
            &inputs.tools_file.a2a_peers,
        );
        let mut tool_catalog = static_catalog.clone();
        tool_catalog.apply_dynamic_overlay(&inputs.dynamic_tools);

        Self {
            workspace_dir: inputs.workspace_dir.to_path_buf(),
            marklet_home: inputs.marklet_home.map(Path::to_path_buf),
            workspace_config_file: WorkspaceConfigFile::default(),
            workspace_config_error: None,
            connections_file: inputs.connections_file.clone(),
            connections_error: None,
            actors_file: inputs.actors_file.clone(),
            actors_error: None,
            models: inputs.models.clone(),
            models_error: None,
            default_model: inputs.default_model.map(str::to_string),
            registered_models,
            tools_file: inputs.tools_file.clone(),
            tools_error: None,
            local_tools: Ok(inputs.tools_file.clone()),
            configured_mcp_servers,
            configured_a2a_peers,
            connection_names,
            sql_connection_names,
            configured_networks: inputs.configured_networks,
            networks_error: None,
            workflows: inputs.workflows,
            static_catalog,
            dynamic_overlay: inputs.dynamic_tools,
            tool_catalog,
        }
    }

    /// Opens an unconstrained zero-disk fixture for unit testing; calling `with_*` closes each dimension.
    pub fn in_memory() -> InMemoryWorkspace {
        InMemoryWorkspace::default()
    }

    /// Overlays live connected MCP tools and cached A2A peer skills onto the static tool catalog.
    #[must_use]
    pub fn with_dynamic_tools(mut self, overlay: DynamicToolOverlay) -> Self {
        let mut merged = self.static_catalog.clone();
        merged.apply_dynamic_overlay(&overlay);
        self.dynamic_overlay = overlay;
        self.tool_catalog = merged;
        self
    }

    /// Merges caller-supplied model configurations and optional default model (`Candidate` L1).
    #[must_use]
    pub fn with_model_overrides(
        mut self,
        models: &BTreeMap<String, ModelConfig>,
        default_model: Option<&str>,
    ) -> Self {
        for (k, v) in models {
            self.models.insert(k.clone(), v.clone());
        }
        self.registered_models = self.models.keys().cloned().collect();
        if let Some(dm) = default_model.map(str::trim).filter(|s| !s.is_empty()) {
            self.default_model = Some(dm.to_string());
        }
        self
    }

    /// Ensures the internal static tool catalog stays merged with the current `dynamic_overlay`.
    #[must_use]
    pub fn with_extra_workflows(mut self, extra: impl IntoIterator<Item = ParsedWorkflow>) -> Self {
        let mut snap = (*self.workflows).clone();
        for wf in extra {
            if !wf.name.trim().is_empty() {
                snap.available_workflows.insert(wf.name.clone());
                snap.workflow_contracts.insert(wf.name.clone(), wf.clone());
            }
        }
        self.workflows = Arc::new(snap);
        self
    }

    pub fn workflows(&self) -> &WorkflowDirSnapshot {
        &self.workflows
    }

    pub fn configured_mcp_servers(&self) -> &HashSet<String> {
        &self.configured_mcp_servers
    }

    pub fn configured_a2a_peers(&self) -> &HashSet<String> {
        &self.configured_a2a_peers
    }

    pub fn models(&self) -> &BTreeMap<String, ModelConfig> {
        &self.models
    }

    pub fn default_model(&self) -> Option<&str> {
        self.default_model.as_deref()
    }

    pub fn connections_file(&self) -> &ConnectionsYamlFile {
        &self.connections_file
    }

    pub fn actors_file(&self) -> &ActorsYamlFile {
        &self.actors_file
    }

    /// 1. Validates a single `ParsedWorkflow` against the closed-world workspace snapshot.
    pub fn check_workflow(&self, wf: &ParsedWorkflow) -> CheckedWorkflow {
        let opts = self.validation_options();
        compute_checked_workflow(wf, &opts)
    }

    /// 2. Validates every `workflows/*.md` entry in deterministic `file_name` order.
    pub fn check_workflows(&self) -> Vec<CheckedWorkflowEntry> {
        self.workflows
            .entries
            .iter()
            .map(|entry| match &entry.parsed {
                Ok(parsed) => CheckedWorkflowEntry::Parsed {
                    file_name: entry.file_name.clone(),
                    stem: entry.stem.clone(),
                    workflow: Arc::clone(parsed),
                    check: self.check_workflow(parsed),
                },
                Err(diags) => CheckedWorkflowEntry::ParseError {
                    file_name: entry.file_name.clone(),
                    stem: entry.stem.clone(),
                    diagnostics: diags.to_vec(),
                },
            })
            .collect()
    }

    /// 3. Replaces `file_name`'s contract in memory with `raw_markdown` and validates it + matching tests.
    pub fn check_workflow_draft(&self, file_name: &str, raw_markdown: &str) -> DraftWorkflowCheck {
        run_draft_check(self, file_name, raw_markdown)
    }

    /// 4. Runs the unified synchronous static validation pipeline over `Full` or `Candidate` scope.
    pub fn check(&self, scope: CheckScope<'_>) -> WorkspaceCheckReport {
        match scope {
            CheckScope::Full { probe_host_runtime } => run_full_check(self, probe_host_runtime),
            CheckScope::Candidate {
                target_workflow,
                modified_paths,
                full_revert,
            } => run_candidate_check(self, target_workflow, modified_paths, full_revert),
        }
    }

    fn validation_options(&self) -> WorkflowValidationOptions<'_> {
        WorkflowValidationOptions {
            registered_tools: Some(&self.tool_catalog.registered_tools),
            approval_gated_tools: Some(&self.tool_catalog.approval_gated_tools),
            unapproved_host_side_effect_tools: Some(
                &self.tool_catalog.unapproved_host_side_effect_tools,
            ),
            registered_models: Some(&self.registered_models),
            model_configs: Some(&self.models),
            default_model: self.default_model.as_deref(),
            available_workflows: Some(&self.workflows.available_workflows),
            configured_mcp_servers: Some(&self.configured_mcp_servers),
            configured_a2a_peers: Some(&self.configured_a2a_peers),
            workflow_contracts: Some(&self.workflows.workflow_contracts),
            tool_output_schemas: Some(&self.tool_catalog.tool_output_schemas),
            workspace_dir: Some(&self.workspace_dir),
            marklet_home: self.marklet_home.as_deref(),
            connections: Some(&self.connections_file.connections),
            actors: Some(&self.actors_file),
            configured_networks: Some(&self.configured_networks),
        }
    }

    pub(crate) fn test_validation_context(&self) -> TestValidationContext<'_> {
        TestValidationContext {
            available_workflows: &self.workflows.available_workflows,
            workflow_contracts: &self.workflows.workflow_contracts,
            registered_tools: &self.tool_catalog.registered_tools,
            approval_gated_tools: &self.tool_catalog.approval_gated_tools,
            side_effect_tools: &self.tool_catalog.side_effect_tools,
            configured_mcp_servers: &self.configured_mcp_servers,
        }
    }

    /// Runs static validation across all workspace `*.test.yaml` files using this snapshot.
    pub fn validate_test_files(&self) -> Vec<TestFileDiagnostic> {
        let tctx = self.test_validation_context();
        discover_workspace_test_files(&self.workspace_dir)
            .into_iter()
            .flat_map(|tf| {
                validate_test_file_with_a2a_peers(&tf, &tctx, &self.configured_a2a_peers)
            })
            .collect()
    }

    pub(crate) fn eval_validation_context(&self) -> EvalValidationContext<'_> {
        EvalValidationContext {
            available_workflows: &self.workflows.available_workflows,
            workflow_contracts: &self.workflows.workflow_contracts,
            models: &self.models,
            default_model: self.default_model.as_deref(),
            connection_names: &self.connection_names,
            sql_connection_names: &self.sql_connection_names,
        }
    }
}
