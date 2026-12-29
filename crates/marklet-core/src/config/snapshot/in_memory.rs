use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::actors::ActorsYamlFile;
use crate::config::connections::ConnectionConfig;
use crate::config::models::ModelConfig;
use crate::config::tools::ToolsYamlFile;
use crate::config::workflow::{ParsedWorkflow, WorkflowValidationOptions};
use crate::registry::derive_static_tool_catalog;

use super::cache::WorkflowDirSnapshot;
use super::checks::CheckedWorkflow;

/// Open-by-default zero-disk test fixture builder obtained via `WorkspaceSnapshot::in_memory()`.
///
/// Unconfigured dimensions remain unconstrained; calling any `with_*` method seals that
/// dimension to enforce cross-reference validation cleanly without touching disk.
#[derive(Default, Clone)]
pub struct InMemoryWorkspace {
    explicit_registered_tools: Option<HashSet<String>>,
    tools_file: Option<ToolsYamlFile>,
    approval_tools: Option<HashSet<String>>,
    unapproved_host_tools: Option<HashSet<String>>,
    tool_schemas: Option<HashMap<String, Value>>,
    registered_models: Option<HashSet<String>>,
    model_configs: Option<BTreeMap<String, ModelConfig>>,
    default_model: Option<String>,
    workflow_names: Option<HashSet<String>>,
    workflow_contracts: Option<HashMap<String, ParsedWorkflow>>,
    connections: Option<Vec<ConnectionConfig>>,
    actors: Option<ActorsYamlFile>,
    mcp_servers: Option<HashSet<String>>,
    a2a_peers: Option<HashSet<String>>,
    networks: Option<HashSet<String>>,
    workspace_dir: Option<PathBuf>,
    marklet_home: Option<PathBuf>,
}

impl InMemoryWorkspace {
    pub fn with_tools<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.explicit_registered_tools = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_tools_file(mut self, file: ToolsYamlFile) -> Self {
        let mcp: HashSet<String> = file.mcp_servers.iter().map(|s| s.name.clone()).collect();
        let a2a: HashSet<String> = file.a2a_peers.iter().map(|p| p.name.clone()).collect();
        if !mcp.is_empty() && self.mcp_servers.is_none() {
            self.mcp_servers = Some(mcp);
        }
        if !a2a.is_empty() && self.a2a_peers.is_none() {
            self.a2a_peers = Some(a2a);
        }
        self.tools_file = Some(file);
        self
    }

    pub fn with_approval_tools<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.approval_tools = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_unapproved_host_side_effect_tools<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.unapproved_host_tools = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_tool_schemas<I, S>(mut self, schemas: I) -> Self
    where
        I: IntoIterator<Item = (S, Value)>,
        S: Into<String>,
    {
        self.tool_schemas = Some(schemas.into_iter().map(|(k, v)| (k.into(), v)).collect());
        self
    }

    pub fn with_models<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.registered_models = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_model_configs(mut self, models: BTreeMap<String, ModelConfig>) -> Self {
        let keys: HashSet<String> = models.keys().cloned().collect();
        if let Some(ref mut existing) = self.registered_models {
            existing.extend(keys);
        } else {
            self.registered_models = Some(keys);
        }
        self.model_configs = Some(models);
        self
    }

    pub fn with_default_model(mut self, model: impl Into<String>) -> Self {
        self.default_model = Some(model.into());
        self
    }

    pub fn with_workflow_names<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.workflow_names = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_workflows<I>(mut self, workflows: I) -> Self
    where
        I: IntoIterator<Item = ParsedWorkflow>,
    {
        let wf_snap = WorkflowDirSnapshot::from_workflows_in_memory(workflows);
        match self.workflow_names {
            Some(ref mut names) => names.extend(wf_snap.available_workflows),
            None => self.workflow_names = Some(wf_snap.available_workflows),
        }
        match self.workflow_contracts {
            Some(ref mut map) => map.extend(wf_snap.workflow_contracts),
            None => self.workflow_contracts = Some(wf_snap.workflow_contracts),
        }
        self
    }

    pub fn with_workflow_contracts(mut self, contracts: HashMap<String, ParsedWorkflow>) -> Self {
        let keys: HashSet<String> = contracts.keys().cloned().collect();
        match self.workflow_names {
            Some(ref mut names) => names.extend(keys),
            None => self.workflow_names = Some(keys),
        }
        self.workflow_contracts = Some(contracts);
        self
    }

    pub fn with_connections(mut self, connections: impl Into<Vec<ConnectionConfig>>) -> Self {
        self.connections = Some(connections.into());
        self
    }

    pub fn with_actors(mut self, actors: ActorsYamlFile) -> Self {
        self.actors = Some(actors);
        self
    }

    pub fn with_mcp_servers<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.mcp_servers = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_a2a_peers<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.a2a_peers = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_networks<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.networks = Some(names.into_iter().map(Into::into).collect());
        self
    }

    pub fn with_workspace_dir(mut self, dir: impl AsRef<Path>) -> Self {
        self.workspace_dir = Some(dir.as_ref().to_path_buf());
        self
    }

    pub fn with_marklet_home(mut self, dir: impl AsRef<Path>) -> Self {
        self.marklet_home = Some(dir.as_ref().to_path_buf());
        self
    }

    /// Validates a `ParsedWorkflow` (including built-ins for structural self-tests) directly
    /// against the configured fixture dimensions.
    pub fn check_workflow(&self, wf: &ParsedWorkflow) -> CheckedWorkflow {
        let derived_catalog = self.tools_file.as_ref().map(|tf| {
            let conns = self.connections.as_deref().unwrap_or(&[]);
            let mut cat = derive_static_tool_catalog(&tf.tools, conns);
            cat.apply_static_external_configs(&tf.mcp_servers, &tf.a2a_peers);
            cat
        });

        let reg_tools = match (&self.explicit_registered_tools, &derived_catalog) {
            (Some(explicit), Some(derived)) => {
                let mut merged = derived.registered_tools.clone();
                merged.extend(explicit.iter().cloned());
                Some(merged)
            }
            (Some(explicit), None) => Some(explicit.clone()),
            (None, Some(derived)) => Some(derived.registered_tools.clone()),
            (None, None) => None,
        };
        let approval_tools = match (&self.approval_tools, &derived_catalog) {
            (Some(explicit), Some(derived)) => {
                let mut merged = derived.approval_gated_tools.clone();
                merged.extend(explicit.iter().cloned());
                Some(merged)
            }
            (Some(explicit), None) => Some(explicit.clone()),
            (None, Some(derived)) => Some(derived.approval_gated_tools.clone()),
            (None, None) => None,
        };
        let unapproved_host = match (&self.unapproved_host_tools, &derived_catalog) {
            (Some(explicit), Some(derived)) => {
                let mut merged = derived.unapproved_host_side_effect_tools.clone();
                merged.extend(explicit.iter().cloned());
                Some(merged)
            }
            (Some(explicit), None) => Some(explicit.clone()),
            (None, Some(derived)) => Some(derived.unapproved_host_side_effect_tools.clone()),
            (None, None) => None,
        };
        let schemas = match (&self.tool_schemas, &derived_catalog) {
            (Some(explicit), Some(derived)) => {
                let mut merged = derived.tool_output_schemas.clone();
                for (k, v) in explicit {
                    merged.insert(k.clone(), v.clone());
                }
                Some(merged)
            }
            (Some(explicit), None) => Some(explicit.clone()),
            (None, Some(derived)) => Some(derived.tool_output_schemas.clone()),
            (None, None) => None,
        };

        let opts = WorkflowValidationOptions {
            registered_tools: reg_tools.as_ref(),
            approval_gated_tools: approval_tools.as_ref(),
            unapproved_host_side_effect_tools: unapproved_host.as_ref(),
            registered_models: self.registered_models.as_ref(),
            model_configs: self.model_configs.as_ref(),
            default_model: self.default_model.as_deref(),
            available_workflows: self.workflow_names.as_ref(),
            configured_mcp_servers: self.mcp_servers.as_ref(),
            configured_a2a_peers: self.a2a_peers.as_ref(),
            workflow_contracts: self.workflow_contracts.as_ref(),
            tool_output_schemas: schemas.as_ref(),
            workspace_dir: self.workspace_dir.as_deref(),
            marklet_home: self.marklet_home.as_deref(),
            connections: self.connections.as_deref(),
            actors: self.actors.as_ref(),
            configured_networks: self.networks.as_ref(),
        };

        // Call underlying validator directly (do not bypass `wf.is_builtin`) so unit tests on
        // built-in workflows verify structure through this same seam.
        let diags = crate::config::workflow::validate_workflow_with_options(wf, &opts);
        super::checks::finalize_checked_workflow(wf, diags, &opts)
    }
}
