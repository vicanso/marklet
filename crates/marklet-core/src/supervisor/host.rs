use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use crate::config::actors::{load_actors_yaml, Actor, ActorsYamlFile};
use crate::config::connections::load_connections_yaml;
use crate::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig,
};
use crate::config::networks::load_networks_file;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::snapshot::{RuntimeSnapshotInputs, WorkflowDirCache, WorkspaceSnapshot};
use crate::config::tools::{load_tools_for_workspace, ToolsYamlFile};
use crate::config::workflow::{
    is_builtin_workflow_name, parse_workflow_markdown, resolve_builtin_workflow, ParsedWorkflow,
};
use crate::config::workspace::{load_workspace_config, WorkspaceConfig};
use crate::engine::events::RunRecord;
use crate::registry::ToolRegistry;
use crate::store::turso::{TursoStore, WorkspaceRecord};

/// Lease policy governing executor heartbeats and crash recovery eligibility for a supervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeasePolicy {
    /// No executor leases are written or renewed (used in unit/sandbox tests).
    Unleased,
    /// Process-bound lease (e.g. `cli-direct:<pid>`) whose in-flight runs must fail cleanly rather
    /// than be resumed by a background daemon after process exit.
    Ephemeral {
        executor_id: String,
        lease_ttl_ms: u64,
    },
    /// Durable daemon lease whose expired runs can be adopted and resumed via `Run Journal` replay.
    Recoverable {
        executor_id: String,
        lease_ttl_ms: u64,
    },
}

impl LeasePolicy {
    pub fn executor_id(&self) -> Option<&str> {
        match self {
            Self::Unleased => None,
            Self::Ephemeral { executor_id, .. } | Self::Recoverable { executor_id, .. } => {
                Some(executor_id.as_str())
            }
        }
    }

    pub fn lease_ttl_ms(&self) -> Option<u64> {
        match self {
            Self::Unleased => None,
            Self::Ephemeral { lease_ttl_ms, .. } | Self::Recoverable { lease_ttl_ms, .. } => {
                Some(*lease_ttl_ms)
            }
        }
    }

    pub fn is_ephemeral(&self) -> bool {
        matches!(self, Self::Ephemeral { .. })
    }
}

/// Controls whether workflow resolution applies live pre-flight static checks or tolerant recovery lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowPrepareMode {
    Live,
    Recovery,
}

/// Typed errors returned by `RunSupervisor` and `SupervisorHost` while preserving verbatim error prefixes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorError {
    NotFound(String),
    BadRequest(String),
    Conflict(String),
    Internal(String),
}

impl SupervisorError {
    pub fn as_str(&self) -> &str {
        match self {
            Self::NotFound(s)
            | Self::BadRequest(s)
            | Self::Conflict(s)
            | Self::Internal(s) => s.as_str(),
        }
    }

    pub fn into_string(self) -> String {
        match self {
            Self::NotFound(s)
            | Self::BadRequest(s)
            | Self::Conflict(s)
            | Self::Internal(s) => s,
        }
    }
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for SupervisorError {}

impl From<SupervisorError> for String {
    fn from(value: SupervisorError) -> Self {
        value.into_string()
    }
}

/// Runtime dependencies and resolved workspace configuration supplied by a `SupervisorHost`.
#[derive(Clone)]
pub struct HostWorkspaceSnapshot {
    pub workspace: WorkspaceRecord,
    pub workspace_config: WorkspaceConfig,
    pub actors_file: ActorsYamlFile,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
}

/// Environment adapter port decoupling `RunSupervisor` from daemon runtime caches vs offline disk loading.
pub trait SupervisorHost: Send + Sync {
    fn lease_policy(&self) -> &LeasePolicy;

    fn load_workspace_snapshot<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>>;

    fn prepare_workflow<'a>(
        &'a self,
        workspace_id: &'a str,
        workflow_name: &'a str,
        mode: WorkflowPrepareMode,
    ) -> Pin<Box<dyn Future<Output = Result<ParsedWorkflow, SupervisorError>> + Send + 'a>>;

    fn resolve_actor<'a>(
        &'a self,
        _workspace_id: &'a str,
        _wf: &'a ParsedWorkflow,
        explicit: Option<Actor>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Actor>, SupervisorError>> + Send + 'a>> {
        Box::pin(async move { Ok(explicit) })
    }

    fn on_candidate_promoted<'a>(
        &'a self,
        _workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    fn on_run_finished<'a>(
        &'a self,
        _run: &'a RunRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

/// Resolves a workspace Markdown workflow by stem or declared frontmatter name.
pub fn resolve_workspace_workflow_from_dir(
    ws_dir: &Path,
    workflow_name: &str,
) -> Result<ParsedWorkflow, SupervisorError> {
    let clean = workflow_name.trim().trim_end_matches(".md");
    if is_builtin_workflow_name(workflow_name) {
        return resolve_builtin_workflow(workflow_name).ok_or_else(|| {
            SupervisorError::NotFound(format!("Built-in workflow `{workflow_name}` not found"))
        });
    }
    if clean.is_empty() {
        return Err(SupervisorError::BadRequest(
            "workflow_name cannot be empty".to_string(),
        ));
    }

    let wf_dir = ws_dir.join("workflows");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        let raw = std::fs::read_to_string(&direct).map_err(|e| {
            SupervisorError::Internal(format!("failed to read `{}`: {e}", direct.display()))
        })?;
        return parse_workflow_markdown(&raw).map_err(|diags| {
            let msg = diags
                .into_iter()
                .map(|d| format!("line {}: {}", d.line + 1, d.message))
                .collect::<Vec<_>>()
                .join("; ");
            SupervisorError::BadRequest(format!("Workflow `{clean}` failed parsing: {msg}"))
        });
    }

    if let Ok(entries) = std::fs::read_dir(&wf_dir) {
        let mut fallback_raw: Option<String> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&path)
                && let Ok(parsed) = parse_workflow_markdown(&raw)
                && (parsed.name == clean || parsed.name == workflow_name.trim())
            {
                return Ok(parsed);
            }
            if path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem == clean)
            {
                fallback_raw = std::fs::read_to_string(&path).ok();
            }
        }
        if let Some(raw) = fallback_raw {
            return parse_workflow_markdown(&raw).map_err(|diags| {
                let msg = diags
                    .into_iter()
                    .map(|d| format!("line {}: {}", d.line + 1, d.message))
                    .collect::<Vec<_>>()
                    .join("; ");
                SupervisorError::BadRequest(format!("Workflow `{clean}` failed parsing: {msg}"))
            });
        }
    }

    Err(SupervisorError::NotFound(format!(
        "Workflow `{clean}` not found"
    )))
}

/// Validates a parsed workspace workflow against the loaded workspace snapshot, failing on errors.
pub async fn validate_workflow_with_snapshot(
    snapshot: &HostWorkspaceSnapshot,
    marklet_home: Option<&Path>,
    configured_mcp: &HashSet<String>,
    configured_a2a: &HashSet<String>,
    workflow: &ParsedWorkflow,
) -> Result<(), SupervisorError> {
    if workflow.is_builtin {
        return Ok(());
    }
    let ws_path = Path::new(&snapshot.workspace.path);
    let (local_tools, connections_file, dynamic_tools) = snapshot.registry.runtime_catalog_parts().await;
    let tools_file = ToolsYamlFile {
        tools: local_tools,
        mcp_servers: configured_mcp
            .iter()
            .map(|name| crate::config::tools::McpServerConfig {
                name: name.clone(),
                transport: crate::config::tools::McpTransport::Stdio,
                command: None,
                args: Vec::new(),
                cwd: None,
                env: BTreeMap::new(),
                url: None,
                headers: BTreeMap::new(),
                require_approval_tools: Vec::new(),
                tool_output_schemas: BTreeMap::new(),
                timeout_ms: 15_000,
                max_output_chars: 32_000,
                refresh_interval_secs: 300,
                source_file: None,
            })
            .collect(),
        a2a_peers: configured_a2a
            .iter()
            .map(|name| crate::config::tools::A2aPeerConfig {
                name: name.clone(),
                agent_id: None,
                hub_url: None,
                url: None,
                auth_token: None,
                require_approval_skills: Vec::new(),
                side_effect_skills: Vec::new(),
                timeout_ms: 15_000,
                max_output_chars: 32_000,
                refresh_interval_secs: 300,
                source_file: None,
            })
            .collect(),
        sandbox_network: Default::default(),
    };
    let workflows = WorkflowDirCache::global().load(&ws_path.join("workflows"));
    let configured_networks: HashSet<String> = marklet_home
        .and_then(|h| load_networks_file(h).ok())
        .map(|(file, _)| file.networks.into_keys().collect())
        .unwrap_or_default();

    let validation_snap = WorkspaceSnapshot::from_runtime(RuntimeSnapshotInputs {
        workspace_dir: ws_path,
        marklet_home,
        tools_file: &tools_file,
        connections_file: &connections_file,
        actors_file: &snapshot.actors_file,
        models: &snapshot.models,
        default_model: snapshot.default_model.as_deref(),
        configured_networks,
        workflows,
        dynamic_tools,
    });
    validation_snap
        .check_workflow(workflow)
        .ensure_runnable(&workflow.name)
        .map_err(SupervisorError::BadRequest)
}

async fn load_disk_snapshot_with_tools(
    marklet_home: &Path,
    store: &Arc<TursoStore>,
    workspace: WorkspaceRecord,
) -> Result<(HostWorkspaceSnapshot, HashSet<String>, HashSet<String>), SupervisorError> {
    let ws_dir = PathBuf::from(&workspace.path);
    let resolver = Arc::new(SecretResolver::new(
        marklet_home.to_path_buf(),
        Some(&ws_dir),
    ));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file =
        load_tools_for_workspace(Some(marklet_home), &ws_dir).map_err(|e| {
            SupervisorError::Internal(format!("failed to load workspace tools: {e}"))
        })?;
    let connections = load_connections_yaml(&ws_dir).map_err(SupervisorError::Internal)?;
    let ws_cfg = load_workspace_config(&ws_dir).unwrap_or_default();
    let actors_file = load_actors_yaml(&ws_dir).unwrap_or_default();
    let models = load_models_for_workspace(marklet_home, Some(&ws_dir))
        .map_err(|e| SupervisorError::Internal(format!("failed to load models: {e}")))?;
    let default_model = load_default_model_for_workspace(marklet_home, Some(&ws_dir))
        .map_err(|e| SupervisorError::Internal(format!("failed to load default model: {e}")))?;

    let configured_mcp: HashSet<String> = tools_file
        .mcp_servers
        .iter()
        .map(|s| s.name.clone())
        .collect();
    let configured_a2a: HashSet<String> = tools_file
        .a2a_peers
        .iter()
        .map(|p| p.name.clone())
        .collect();

    let registry = Arc::new(
        ToolRegistry::builder(ws_dir.clone())
            .store(workspace.id.clone(), store.clone())
            .marklet_home(marklet_home.to_path_buf())
            .models(models.clone())
            .build(),
    );
    registry
        .sync_with_connections(
            &ws_dir,
            &tools_file,
            connections,
            ws_cfg.clone(),
            &HashSet::new(),
            &resolver,
            &redactor,
        )
        .await;

    let snapshot = HostWorkspaceSnapshot {
        workspace,
        workspace_config: ws_cfg,
        actors_file,
        models,
        default_model,
        registry,
        resolver,
        redactor,
    };
    Ok((snapshot, configured_mcp, configured_a2a))
}

/// Disk-backed `SupervisorHost` for standalone CLI execution and offline tools.
pub struct LocalSupervisorHost {
    marklet_home: PathBuf,
    store: Arc<TursoStore>,
    lease_policy: LeasePolicy,
}

impl LocalSupervisorHost {
    pub fn new(marklet_home: PathBuf, store: Arc<TursoStore>, lease_policy: LeasePolicy) -> Self {
        Self {
            marklet_home,
            store,
            lease_policy,
        }
    }

    async fn fetch_workspace(&self, workspace_id: &str) -> Result<WorkspaceRecord, SupervisorError> {
        self.store
            .get_workspace(workspace_id)
            .await
            .map_err(SupervisorError::Internal)?
            .ok_or_else(|| SupervisorError::NotFound(format!("Workspace `{workspace_id}` not found")))
    }
}

impl SupervisorHost for LocalSupervisorHost {
    fn lease_policy(&self) -> &LeasePolicy {
        &self.lease_policy
    }

    fn load_workspace_snapshot<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>>
    {
        Box::pin(async move {
            let ws = self.fetch_workspace(workspace_id).await?;
            let (snapshot, _, _) =
                load_disk_snapshot_with_tools(&self.marklet_home, &self.store, ws).await?;
            Ok(snapshot)
        })
    }

    fn prepare_workflow<'a>(
        &'a self,
        workspace_id: &'a str,
        workflow_name: &'a str,
        mode: WorkflowPrepareMode,
    ) -> Pin<Box<dyn Future<Output = Result<ParsedWorkflow, SupervisorError>> + Send + 'a>> {
        Box::pin(async move {
            if is_builtin_workflow_name(workflow_name) {
                return resolve_builtin_workflow(workflow_name).ok_or_else(|| {
                    SupervisorError::NotFound(format!(
                        "Built-in workflow `{workflow_name}` not found"
                    ))
                });
            }
            let ws = self.fetch_workspace(workspace_id).await?;
            let ws_dir = PathBuf::from(&ws.path);
            let wf = resolve_workspace_workflow_from_dir(&ws_dir, workflow_name)?;
            if mode == WorkflowPrepareMode::Live {
                let (snapshot, mcp, a2a) =
                    load_disk_snapshot_with_tools(&self.marklet_home, &self.store, ws).await?;
                validate_workflow_with_snapshot(
                    &snapshot,
                    Some(&self.marklet_home),
                    &mcp,
                    &a2a,
                    &wf,
                )
                .await?;
            }
            Ok(wf)
        })
    }
}

/// Fixed in-memory workspace snapshot adapter for deterministic tests and sandboxed runners.
pub struct SnapshotSupervisorHost {
    snapshot: HostWorkspaceSnapshot,
    lease_policy: LeasePolicy,
    strict_validation: bool,
}

impl SnapshotSupervisorHost {
    pub fn new(snapshot: HostWorkspaceSnapshot, lease_policy: LeasePolicy) -> Self {
        Self {
            snapshot,
            lease_policy,
            strict_validation: false,
        }
    }

    pub fn with_strict_validation(mut self, strict: bool) -> Self {
        self.strict_validation = strict;
        self
    }
}

impl SupervisorHost for SnapshotSupervisorHost {
    fn lease_policy(&self) -> &LeasePolicy {
        &self.lease_policy
    }

    fn load_workspace_snapshot<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>>
    {
        Box::pin(async move {
            if workspace_id != self.snapshot.workspace.id {
                return Err(SupervisorError::NotFound(format!(
                    "Workspace `{workspace_id}` not found"
                )));
            }
            Ok(self.snapshot.clone())
        })
    }

    fn prepare_workflow<'a>(
        &'a self,
        workspace_id: &'a str,
        workflow_name: &'a str,
        mode: WorkflowPrepareMode,
    ) -> Pin<Box<dyn Future<Output = Result<ParsedWorkflow, SupervisorError>> + Send + 'a>> {
        Box::pin(async move {
            if workspace_id != self.snapshot.workspace.id {
                return Err(SupervisorError::NotFound(format!(
                    "Workspace `{workspace_id}` not found"
                )));
            }
            if is_builtin_workflow_name(workflow_name) {
                return resolve_builtin_workflow(workflow_name).ok_or_else(|| {
                    SupervisorError::NotFound(format!(
                        "Built-in workflow `{workflow_name}` not found"
                    ))
                });
            }
            let wf = resolve_workspace_workflow_from_dir(
                Path::new(&self.snapshot.workspace.path),
                workflow_name,
            )?;
            if mode == WorkflowPrepareMode::Live && self.strict_validation {
                let tools_file = load_tools_for_workspace(
                    Some(self.snapshot.resolver.marklet_home()),
                    Path::new(&self.snapshot.workspace.path),
                )
                .unwrap_or_default();
                let mcp: HashSet<String> = tools_file
                    .mcp_servers
                    .iter()
                    .map(|s| s.name.clone())
                    .collect();
                let a2a: HashSet<String> = tools_file
                    .a2a_peers
                    .iter()
                    .map(|p| p.name.clone())
                    .collect();
                validate_workflow_with_snapshot(
                    &self.snapshot,
                    Some(self.snapshot.resolver.marklet_home()),
                    &mcp,
                    &a2a,
                    &wf,
                )
                .await?;
            }
            Ok(wf)
        })
    }
}
