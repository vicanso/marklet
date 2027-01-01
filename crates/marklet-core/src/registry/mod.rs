pub mod a2a;
pub mod a2a_transport;
pub mod bash;
pub mod builtins;
mod builtins_search;
mod builtins_table;
mod builtins_time;
mod catalog;
pub mod connections;
mod html_to_md;
pub mod http;
pub mod mcp;
pub mod mcp_demo;
pub mod ports;
pub mod ts;
pub mod ts_conn;
pub(crate) mod ts_conn_knowledge;
pub(crate) mod ts_globals;
pub(crate) mod ts_globals_js;
pub(crate) mod ts_host;
pub mod ts_http;
pub mod ts_http_js;
pub mod ts_modules;
pub(crate) mod ts_sandbox;
pub(crate) mod ts_sandbox_js;
pub(crate) mod ts_std;
mod ts_std_crypto;
mod ts_std_crypto_js;
mod ts_std_data_js;
mod ts_std_time_js;
pub mod ts_strip;
pub mod ts_types;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::config::connections::{
    load_connections_yaml, ConnectionAccess, ConnectionKind, ConnectionsYamlFile,
};
use crate::config::models::{load_models_for_workspace, ModelConfig};
use crate::config::secrets::{extract_env_var_names, SecretRedactor, SecretResolver};
use crate::config::sql_check::{validate_sql_ast, SqlAstError};
use crate::config::tools::{A2aPeerConfig, ToolConfig, ToolsYamlFile, TsRuntime};
use crate::config::workspace::{load_workspace_config, WorkspaceConfig};

use self::a2a::{A2aPeerPool, A2aPeerStatus, A2aRegisteredToolKind};
use self::bash::{execute_bash_tool_with_stream, validate_tool_args, ToolExecOutcome};
use self::builtins::{execute_builtin_tool_with_context, BuiltinExecContext};
use self::catalog::{build_registered_map, RegisteredTool, ToolHandler};
use self::connections::{
    test_connection_with_models, ConnectionCallRecord, ConnectionToolOp, SourceRecord,
    ToolCallCollector,
};
use self::http::execute_http_tool;
use self::mcp::{McpPool, McpServerState, McpServerStatus};
use self::ports::{
    evolution_tool_outside_run_error, is_candidate_primitive,
    step_references_candidate_primitives, workflow_references_candidate_primitives,
    BUILTIN_APPROVAL_NAME, BUILTIN_EVOLVE_NAME, FORBIDDEN_BUILTIN_APPROVAL_ERR,
    FORBIDDEN_BUILTIN_EVOLVE_ERR, FORBIDDEN_CANDIDATE_PRIMITIVE_ERR,
};
use self::ts::{execute_ts_tool_with_context, TsExecContext};
use crate::store::starter::default_marklet_home;
use crate::store::turso::TursoStore;

pub use self::catalog::{register_connection_secrets, DynamicToolMeta, DynamicToolOverlay};
pub(crate) use self::catalog::{derive_static_tool_catalog, StaticToolCatalog};
pub use self::connections::{BufferedSourceCommit, RunSourceSession};
pub use self::mcp::McpRefreshOutcome;
pub use self::ports::{
    DiscoveryPolicy, EvolutionToolKind, EvolutionToolPort, ToolCallContext, ToolConversationMeta,
    ToolRunMeta, ToolRunOrigin, ToolSandboxPort, ToolStreamSink,
};
pub use self::ts_sandbox::{evict_all_sandbox_runtimes, evict_idle_sandbox_runtimes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolVisibility {
    #[default]
    AllWorkflows,
    /// Callable by ordinary user `Workflows`; forbidden inside `Built-in Workflows`.
    UserWorkflowOnly,
    /// Hidden from workspace catalogs and ordinary `Workflows`; callable only inside `Built-in Workflows`.
    BuiltinWorkflowOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedToolSource {
    Bash,
    Http,
    Sql { connection: String },
    Ts { runtime: TsRuntime },
    Connection { connection: String, kind: ConnectionKind },
    Builtin,
    Mcp { server: String },
    A2a { peer: String },
    Workflow { workflow: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedToolInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub source: UnifiedToolSource,
    pub description: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    pub require_approval: bool,
    #[serde(default)]
    pub side_effect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_timeout_ms: Option<u64>,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
}

#[derive(Debug, Clone)]
pub struct ToolDetailedResult {
    pub outcome: ToolExecOutcome,
    pub sources: Vec<SourceRecord>,
    pub logs: Vec<String>,
    pub connection_calls: Vec<ConnectionCallRecord>,
    pub duration_ms: u64,
    pub sql_trace: Option<connections::sql_adhoc::SqlCallTraceMeta>,
}

/// Atomic builder for constructing a fully initialized `ToolRegistry`.
pub struct ToolRegistryBuilder {
    workspace_dir: PathBuf,
    workspace_id: Option<String>,
    marklet_home: Option<PathBuf>,
    store: Option<Arc<TursoStore>>,
    models: BTreeMap<String, ModelConfig>,
    a2a_client: Option<Arc<self::a2a::HybridA2AClient>>,
    widget_change_hook: Option<Arc<dyn Fn(&str, Option<&str>) + Send + Sync>>,
}

impl ToolRegistryBuilder {
    pub fn marklet_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.marklet_home = Some(home.into());
        self
    }

    pub fn workspace_id(mut self, id: impl Into<String>) -> Self {
        let trimmed = id.into();
        if !trimmed.trim().is_empty() {
            self.workspace_id = Some(trimmed);
        }
        self
    }

    /// Atomically binds `workspace_id` and persistent `TursoStore` together.
    pub fn store(mut self, workspace_id: impl Into<String>, store: Arc<TursoStore>) -> Self {
        let id = workspace_id.into();
        if !id.trim().is_empty() {
            self.workspace_id = Some(id);
        }
        self.store = Some(store);
        self
    }

    pub fn models(mut self, models: BTreeMap<String, ModelConfig>) -> Self {
        self.models = models;
        self
    }

    pub fn a2a_client(mut self, client: Arc<self::a2a::HybridA2AClient>) -> Self {
        self.a2a_client = Some(client);
        self
    }

    pub fn widget_change_hook(
        mut self,
        hook: Arc<dyn Fn(&str, Option<&str>) + Send + Sync>,
    ) -> Self {
        self.widget_change_hook = Some(hook);
        self
    }

    pub fn build(self) -> ToolRegistry {
        crate::ensure_tls_provider();
        let workspace_id = self
            .workspace_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ToolRegistry::deterministic_workspace_id(&self.workspace_dir));
        let marklet_home = self.marklet_home.unwrap_or_else(default_marklet_home);
        let initial_tools = build_registered_map(&[], &[], Vec::new(), Vec::new());
        let a2a_pool = match self.a2a_client {
            Some(client) => Arc::new(A2aPeerPool::with_client(client)),
            None => Arc::new(A2aPeerPool::new(marklet_home.clone())),
        };
        ToolRegistry {
            workspace_dir: self.workspace_dir,
            workspace_id,
            marklet_home: marklet_home.clone(),
            store: self.store,
            models: RwLock::new(self.models),
            local_tools: RwLock::new(Vec::new()),
            tools: RwLock::new(initial_tools),
            connections: RwLock::new(ConnectionsYamlFile::default()),
            workspace_config: RwLock::new(WorkspaceConfig::default()),
            sandbox_allowed_hosts: RwLock::new(Vec::new()),
            mcp_pool: Arc::new(McpPool::new()),
            a2a_pool,
            widget_change_hook: self.widget_change_hook,
            http_client: ts_http::shared_http_client(),
            rebuild_lock: AsyncMutex::new(()),
        }
    }
}

pub struct ToolRegistry {
    workspace_dir: PathBuf,
    workspace_id: String,
    marklet_home: PathBuf,
    store: Option<Arc<TursoStore>>,
    models: RwLock<BTreeMap<String, ModelConfig>>,
    local_tools: RwLock<Vec<ToolConfig>>,
    tools: RwLock<BTreeMap<String, RegisteredTool>>,
    connections: RwLock<ConnectionsYamlFile>,
    workspace_config: RwLock<WorkspaceConfig>,
    sandbox_allowed_hosts: RwLock<Vec<String>>,
    mcp_pool: Arc<McpPool>,
    a2a_pool: Arc<A2aPeerPool>,
    widget_change_hook: Option<Arc<dyn Fn(&str, Option<&str>) + Send + Sync>>,
    http_client: reqwest::Client,
    rebuild_lock: AsyncMutex<()>,
}

impl ToolRegistry {
    /// Zero-ceremony atomic constructor for standalone callers and tests (`store: None`).
    pub fn standalone(workspace_dir: impl Into<PathBuf>) -> Self {
        Self::builder(workspace_dir).build()
    }

    /// Builder for daemon runtimes, CLI hosts, and store-backed tests.
    pub fn builder(workspace_dir: impl Into<PathBuf>) -> ToolRegistryBuilder {
        ToolRegistryBuilder {
            workspace_dir: workspace_dir.into(),
            workspace_id: None,
            marklet_home: None,
            store: None,
            models: BTreeMap::new(),
            a2a_client: None,
            widget_change_hook: None,
        }
    }

    pub fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn marklet_home(&self) -> &Path {
        &self.marklet_home
    }

    pub fn store(&self) -> Option<&Arc<TursoStore>> {
        self.store.as_ref()
    }

    pub async fn set_models(&self, models: BTreeMap<String, ModelConfig>) {
        *self.models.write().await = models;
    }

    pub fn deterministic_workspace_id(ws: &Path) -> String {
        use sha2::{Digest, Sha256};
        let canon = std::fs::canonicalize(ws).unwrap_or_else(|_| ws.to_path_buf());
        let digest = Sha256::digest(canon.to_string_lossy().as_bytes());
        format!(
            "ws_{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        )
    }

    async fn effective_models(&self, ws: &Path) -> BTreeMap<String, ModelConfig> {
        let cached = self.models.read().await.clone();
        if !cached.is_empty() {
            return cached;
        }
        load_models_for_workspace(&self.marklet_home, Some(ws)).unwrap_or_default()
    }

    pub fn mcp_pool(&self) -> Arc<McpPool> {
        self.mcp_pool.clone()
    }

    pub fn a2a_pool(&self) -> Arc<A2aPeerPool> {
        self.a2a_pool.clone()
    }

    pub async fn workspace_config(&self) -> WorkspaceConfig {
        self.workspace_config.read().await.clone()
    }

    pub async fn connections_file(&self) -> ConnectionsYamlFile {
        self.connections.read().await.clone()
    }

    /// Registers local tools immediately and seeds configured MCP servers in `Connecting` state.
    pub async fn load_local_and_seed_mcp(&self, workspace_dir: &Path, tools_file: &ToolsYamlFile) {
        let connections = load_connections_yaml(workspace_dir).unwrap_or_default();
        let ws_cfg = load_workspace_config(workspace_dir).unwrap_or_default();
        self.mcp_pool
            .seed_connecting_servers(tools_file.mcp_servers.clone(), workspace_dir)
            .await;
        self.a2a_pool.seed_connecting(&tools_file.a2a_peers).await;

        let _guard = self.rebuild_lock.lock().await;
        let next = build_registered_map(
            &tools_file.tools,
            &connections.connections,
            Vec::new(),
            Vec::new(),
        );
        *self.local_tools.write().await = tools_file.tools.clone();
        *self.connections.write().await = connections;
        *self.workspace_config.write().await = ws_cfg;
        *self.tools.write().await = next;
        *self.sandbox_allowed_hosts.write().await = tools_file.sandbox_network.allowed_hosts.clone();
    }

    pub async fn reload(
        &self,
        workspace_dir: &Path,
        tools_file: &ToolsYamlFile,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        let connections = load_connections_yaml(workspace_dir).unwrap_or_default();
        let ws_cfg = load_workspace_config(workspace_dir).unwrap_or_default();
        self.reload_with_connections(
            workspace_dir,
            tools_file,
            connections,
            ws_cfg,
            resolver,
            redactor,
        )
        .await;
    }

    pub async fn reload_with_connections(
        &self,
        workspace_dir: &Path,
        tools_file: &ToolsYamlFile,
        connections: ConnectionsYamlFile,
        ws_cfg: WorkspaceConfig,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        register_connection_secrets(&connections.connections, resolver, redactor);
        self.mcp_pool
            .reload_servers(tools_file.mcp_servers.clone(), workspace_dir, resolver, redactor)
            .await;
        self.a2a_pool
            .sync_with_configs(&tools_file.a2a_peers, resolver, redactor)
            .await;

        if let Ok(loaded_models) = load_models_for_workspace(&self.marklet_home, Some(workspace_dir)) {
            *self.models.write().await = loaded_models;
        }
        let _guard = self.rebuild_lock.lock().await;
        let next = build_registered_map(
            &tools_file.tools,
            &connections.connections,
            self.mcp_pool.all_discovered_tools().await,
            self.a2a_pool.all_tools().await,
        );
        *self.local_tools.write().await = tools_file.tools.clone();
        *self.connections.write().await = connections;
        *self.workspace_config.write().await = ws_cfg;
        *self.tools.write().await = next;
        *self.sandbox_allowed_hosts.write().await = tools_file.sandbox_network.allowed_hosts.clone();
    }

    /// Synchronizes workspace tools, connections, and MCP servers while preserving unchanged live MCP connections.
    pub async fn sync_with_connections(
        &self,
        workspace_dir: &Path,
        tools_file: &ToolsYamlFile,
        connections: ConnectionsYamlFile,
        ws_cfg: WorkspaceConfig,
        force_reconnect_names: &HashSet<String>,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        register_connection_secrets(&connections.connections, resolver, redactor);
        {
            // Publish updated local tools & connections before awaiting slow MCP handshakes so
            // any concurrent MCP discovery rebuild observes the latest local tool definitions.
            let _guard = self.rebuild_lock.lock().await;
            let next = build_registered_map(
                &tools_file.tools,
                &connections.connections,
                self.mcp_pool.all_discovered_tools().await,
                self.a2a_pool.all_tools().await,
            );
            *self.local_tools.write().await = tools_file.tools.clone();
            *self.connections.write().await = connections.clone();
            *self.workspace_config.write().await = ws_cfg.clone();
            *self.tools.write().await = next;
            *self.sandbox_allowed_hosts.write().await =
                tools_file.sandbox_network.allowed_hosts.clone();
        }
        self.mcp_pool
            .sync_servers_preserving_unchanged(
                tools_file.mcp_servers.clone(),
                workspace_dir,
                force_reconnect_names,
                resolver,
                redactor,
            )
            .await;
        self.a2a_pool
            .sync_with_configs(&tools_file.a2a_peers, resolver, redactor)
            .await;

        let _guard = self.rebuild_lock.lock().await;
        let next = build_registered_map(
            &tools_file.tools,
            &connections.connections,
            self.mcp_pool.all_discovered_tools().await,
            self.a2a_pool.all_tools().await,
        );
        *self.local_tools.write().await = tools_file.tools.clone();
        *self.connections.write().await = connections;
        *self.workspace_config.write().await = ws_cfg;
        *self.tools.write().await = next;
        *self.sandbox_allowed_hosts.write().await = tools_file.sandbox_network.allowed_hosts.clone();
    }

    pub async fn list_tools(&self) -> Vec<UnifiedToolInfo> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .map(|t| t.info.clone())
            .collect()
    }

    pub(crate) async fn list_tools_for_workflow(
        &self,
        is_builtin_workflow: bool,
    ) -> Vec<UnifiedToolInfo> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| match t.visibility {
                ToolVisibility::AllWorkflows => true,
                ToolVisibility::UserWorkflowOnly => !is_builtin_workflow,
                ToolVisibility::BuiltinWorkflowOnly => is_builtin_workflow,
            })
            .map(|t| t.info.clone())
            .collect()
    }

    pub(crate) fn check_tool_visibility_for_workflow(
        &self,
        name: &str,
        is_builtin_workflow: bool,
    ) -> Result<(), String> {
        let trimmed = name.trim();
        if is_candidate_primitive(trimmed) && !is_builtin_workflow {
            return Err(FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string());
        }
        if is_builtin_workflow {
            if trimmed == BUILTIN_EVOLVE_NAME {
                return Err(FORBIDDEN_BUILTIN_EVOLVE_ERR.to_string());
            }
            if trimmed == BUILTIN_APPROVAL_NAME {
                return Err(FORBIDDEN_BUILTIN_APPROVAL_ERR.to_string());
            }
        }
        Ok(())
    }

    pub(crate) fn check_step_tools_visibility(
        &self,
        step: &crate::config::workflow::StepDefinition,
        is_builtin_workflow: bool,
    ) -> Result<(), String> {
        if !is_builtin_workflow && step_references_candidate_primitives(step) {
            return Err(FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string());
        }
        Ok(())
    }

    pub(crate) fn check_workflow_tool_visibility(
        &self,
        wf: &crate::config::workflow::ParsedWorkflow,
    ) -> Result<(), String> {
        if !wf.is_builtin && workflow_references_candidate_primitives(wf) {
            return Err(FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string());
        }
        Ok(())
    }

    pub async fn registered_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn approval_gated_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly && t.info.require_approval)
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn unapproved_host_side_effect_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.is_unapproved_host_side_effect())
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn side_effect_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.is_side_effect())
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn is_side_effect_tool_call(&self, name: &str, args: &Value) -> bool {
        let reg = {
            let guard = self.tools.read().await;
            guard.get(name).cloned()
        };
        let Some(tool) = reg else {
            return false;
        };
        if tool.info.require_approval || tool.info.side_effect {
            return true;
        }
        match &tool.handler {
            ToolHandler::Builtin { .. } => false,
            ToolHandler::Http(cfg) => {
                cfg.connection.is_some()
                    && !is_read_only_http_method(cfg.method.as_deref().unwrap_or("GET"))
            }
            ToolHandler::Sql(cfg) => {
                let Some(cname) = cfg.connection.as_deref() else {
                    return false;
                };
                let conn = {
                    let guard = self.connections.read().await;
                    guard.connections.iter().find(|c| c.name == cname).cloned()
                };
                let Some(conn) = conn else {
                    return false;
                };
                conn.access == ConnectionAccess::ReadWrite
                    && conn.driver.is_some_and(|driver| {
                        cfg.query.as_deref().is_some_and(|q| {
                            matches!(
                                validate_sql_ast(q, driver, false),
                                Err(SqlAstError::WriteOnReadConnection(_))
                            )
                        })
                    })
            }
            ToolHandler::ConnectionDerived(derived) => match derived.op {
                ConnectionToolOp::HttpRequest => {
                    let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
                    !is_read_only_http_method(method)
                }
                ConnectionToolOp::FilesWrite
                | ConnectionToolOp::FilesAppend
                | ConnectionToolOp::FilesMove
                | ConnectionToolOp::FilesDelete
                | ConnectionToolOp::KnowledgeUpsert
                | ConnectionToolOp::KnowledgeDelete => {
                    derived.connection.access == ConnectionAccess::ReadWrite
                }
                ConnectionToolOp::SqlQuery => {
                    derived.connection.access == ConnectionAccess::ReadWrite
                        && derived.connection.driver.is_some_and(|driver| {
                            args.get("sql").and_then(|v| v.as_str()).is_some_and(|sql| {
                                matches!(
                                    validate_sql_ast(sql, driver, false),
                                    Err(SqlAstError::WriteOnReadConnection(_))
                                )
                            })
                        })
                }
                _ => false,
            },
            ToolHandler::A2a { peer_name, kind, .. } => {
                self.a2a_pool.is_side_effect_call(peer_name, kind).await
            }
            _ => false,
        }
    }

    pub async fn tool_requires_approval(&self, name: &str, args: &Value) -> bool {
        let reg = {
            let guard = self.tools.read().await;
            guard.get(name).cloned()
        };
        let Some(tool) = reg else {
            return false;
        };
        if tool.info.require_approval {
            return true;
        }
        if let ToolHandler::A2a { peer_name, kind, .. } = &tool.handler {
            return self
                .a2a_pool
                .tool_requires_approval(peer_name, kind, args)
                .await;
        }
        false
    }

    pub async fn is_a2a_send_tool(&self, name: &str) -> bool {
        if let Some(tool) = self.tools.read().await.get(name).cloned() {
            return matches!(
                tool.handler,
                ToolHandler::A2a {
                    kind: A2aRegisteredToolKind::Skill { .. } | A2aRegisteredToolKind::SendTask,
                    ..
                }
            );
        }
        matches!(
            self.a2a_pool.infer_peer_and_kind_from_tool_name(name).await,
            Some((
                _,
                A2aRegisteredToolKind::Skill { .. } | A2aRegisteredToolKind::SendTask
            ))
        )
    }

    pub async fn get_tool_info(&self, name: &str) -> Option<UnifiedToolInfo> {
        let guard = self.tools.read().await;
        guard
            .get(name)
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .map(|t| t.info.clone())
    }

    async fn rebuild_registered_from_cached(&self) {
        let _guard = self.rebuild_lock.lock().await;
        let local_tools = self.local_tools.read().await.clone();
        let connections = self.connections.read().await.connections.clone();
        let next = build_registered_map(
            &local_tools,
            &connections,
            self.mcp_pool.all_discovered_tools().await,
            self.a2a_pool.all_tools().await,
        );
        *self.tools.write().await = next;
    }

    async fn ensure_mcp_tool_registered(
        &self,
        name: &str,
        discovery: DiscoveryPolicy,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Option<RegisteredTool> {
        if let Some(existing) = self.tools.read().await.get(name).cloned() {
            return Some(existing);
        }
        if discovery == DiscoveryPolicy::CachedOnly {
            return None;
        }
        let (prefix, _) = name.split_once('.')?;
        if self.mcp_pool.has_server(prefix).await {
            if self
                .mcp_pool
                .connect_if_not_connected(prefix, resolver, redactor)
                .await
                .is_ok()
            {
                self.rebuild_registered_from_cached().await;
                return self.tools.read().await.get(name).cloned();
            }
            return None;
        }
        if self.a2a_pool.has_peer(prefix).await {
            if self
                .a2a_pool
                .connect_if_not_connected(prefix, resolver, redactor)
                .await
                .is_ok()
            {
                self.rebuild_registered_from_cached().await;
                return self.tools.read().await.get(name).cloned();
            }
        }
        None
    }

    pub async fn get_tool_info_or_connect(
        &self,
        name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Option<UnifiedToolInfo> {
        self.ensure_mcp_tool_registered(name, DiscoveryPolicy::LazyConnect, resolver, redactor)
            .await
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .map(|t| t.info)
    }

    pub(crate) async fn get_tool_info_for_workflow_or_connect(
        &self,
        name: &str,
        is_builtin_workflow: bool,
        discovery: DiscoveryPolicy,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Option<UnifiedToolInfo>, String> {
        self.check_tool_visibility_for_workflow(name, is_builtin_workflow)?;
        let info = self
            .ensure_mcp_tool_registered(name.trim(), discovery, resolver, redactor)
            .await
            .map(|t| t.info);
        if info.is_none() && is_builtin_workflow && is_candidate_primitive(name) {
            return Err(format!(
                "unknown_candidate_primitive: unknown candidate primitive `{}`",
                name.trim()
            ));
        }
        Ok(info)
    }

    pub async fn ensure_mcp_servers_for_patterns(
        &self,
        patterns: &[String],
        discovery: DiscoveryPolicy,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        if patterns.is_empty() || discovery == DiscoveryPolicy::CachedOnly {
            return;
        }
        let servers = self.mcp_pool.server_names().await;
        let mut refreshed = false;
        for server_name in servers {
            let prefix = format!("{server_name}.");
            let matches_pattern = patterns
                .iter()
                .any(|p| p == "*" || p.starts_with(&prefix));
            if !matches_pattern {
                continue;
            }
            if self
                .mcp_pool
                .connect_if_not_connected(&server_name, resolver, redactor)
                .await
                .is_ok()
            {
                refreshed = true;
            }
        }
        let peers = self.a2a_pool.peer_names().await;
        for peer_name in peers {
            let prefix = format!("{peer_name}.");
            let matches_pattern = patterns
                .iter()
                .any(|p| p == "*" || p.starts_with(&prefix));
            if !matches_pattern {
                continue;
            }
            if self
                .a2a_pool
                .connect_if_not_connected(&peer_name, resolver, redactor)
                .await
                .is_ok()
            {
                refreshed = true;
            }
        }
        if refreshed {
            self.rebuild_registered_from_cached().await;
        }
    }

    pub async fn tool_output_schemas(&self) -> std::collections::HashMap<String, Value> {
        let guard = self.tools.read().await;
        guard
            .iter()
            .filter(|(_, reg)| reg.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .filter_map(|(name, reg)| reg.info.output_schema.clone().map(|s| (name.clone(), s)))
            .collect()
    }

    /// Extracts live connected MCP tools and cached A2A peer skills in one read lock.
    pub async fn dynamic_tool_overlay(&self) -> DynamicToolOverlay {
        let guard = self.tools.read().await;
        let tools = guard
            .values()
            .filter(|reg| {
                reg.visibility != ToolVisibility::BuiltinWorkflowOnly
                    && matches!(
                        reg.info.source,
                        UnifiedToolSource::Mcp { .. } | UnifiedToolSource::A2a { .. }
                    )
            })
            .map(|reg| DynamicToolMeta {
                name: reg.info.name.clone(),
                output_schema: reg.info.output_schema.clone(),
                require_approval: reg.info.require_approval,
                side_effect: reg.info.side_effect,
            })
            .collect();
        DynamicToolOverlay { tools }
    }

    pub(crate) async fn runtime_catalog_parts(
        &self,
    ) -> (Vec<ToolConfig>, ConnectionsYamlFile, DynamicToolOverlay) {
        let local_tools = self.local_tools.read().await.clone();
        let connections = self.connections.read().await.clone();
        let dynamic = self.dynamic_tool_overlay().await;
        (local_tools, connections, dynamic)
    }

    pub async fn mcp_statuses(&self) -> Vec<McpServerStatus> {
        self.mcp_pool.statuses().await
    }

    pub async fn a2a_statuses(&self) -> Vec<A2aPeerStatus> {
        self.a2a_pool.statuses().await
    }

    pub async fn due_a2a_refresh_peers(&self) -> Vec<A2aPeerConfig> {
        self.a2a_pool.due_refresh_peers().await
    }

    pub async fn refresh_a2a_peer(
        &self,
        cfg: &A2aPeerConfig,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<A2aPeerStatus, String> {
        let res = self.a2a_pool.refresh_peer(cfg, resolver, redactor).await;
        self.rebuild_registered_from_cached().await;
        res
    }

    pub async fn refresh_all_a2a_peers(
        &self,
        configs: &[A2aPeerConfig],
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Vec<A2aPeerStatus> {
        self.a2a_pool.seed_connecting(configs).await;
        let _ = self.a2a_pool.sync_with_configs(configs, resolver, redactor).await;
        self.rebuild_registered_from_cached().await;
        self.a2a_pool.statuses().await
    }

    pub fn mcp_list_changed_notify(&self) -> Arc<tokio::sync::Notify> {
        self.mcp_pool.list_changed_notify()
    }

    pub async fn due_mcp_refresh_servers(
        &self,
        now: std::time::Instant,
        interval_override: Option<std::time::Duration>,
    ) -> (Vec<String>, Option<std::time::Duration>) {
        self.mcp_pool
            .due_refresh_servers(now, interval_override)
            .await
    }

    pub async fn refresh_mcp_server_tools(
        &self,
        server_name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> mcp::McpRefreshOutcome {
        let outcome = self
            .mcp_pool
            .refresh_server_tools(server_name, resolver, redactor)
            .await;
        if outcome == mcp::McpRefreshOutcome::ToolsChanged {
            self.rebuild_registered_from_cached().await;
        }
        outcome
    }

    pub async fn reconnect_mcp(
        &self,
        server_name: &str,
        _tools_file: &ToolsYamlFile,
        _workspace_dir: &Path,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        let status = self
            .mcp_pool
            .reconnect(server_name, resolver, redactor)
            .await?;
        self.rebuild_registered_from_cached().await;
        Ok(status)
    }

    /// Connects `server_name` if not yet connected and refreshes the registered tools map.
    pub async fn connect_mcp_if_needed(
        &self,
        server_name: &str,
        _tools_file: &ToolsYamlFile,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        let status = self
            .mcp_pool
            .connect_if_not_connected(server_name, resolver, redactor)
            .await?;
        if status.state == McpServerState::Connected {
            self.rebuild_registered_from_cached().await;
        }
        Ok(status)
    }

    /// Tests a single named connection using the workspace's immutable directory and configured models.
    pub async fn test_connection_by_name(
        &self,
        name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Value, String> {
        let conn = {
            let guard = self.connections.read().await;
            guard.connections.iter().find(|c| c.name == name).cloned()
        }
        .ok_or_else(|| format!("unknown_connection: connection '{name}' does not exist"))?;
        let ws = &self.workspace_dir;
        let models = self.effective_models(ws).await;
        test_connection_with_models(ws, &self.http_client, &conn, &models, resolver, redactor).await
    }

    pub async fn introspect_connection_by_name(
        &self,
        name: &str,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<connections::sql_adhoc::SqlIntrospectResult, String> {
        let conn = {
            let guard = self.connections.read().await;
            guard.connections.iter().find(|c| c.name == name).cloned()
        }
        .ok_or_else(|| format!("unknown_connection: connection '{name}' does not exist"))?;
        connections::sql_adhoc::introspect_live_sql_schema(
            &conn,
            None,
            &self.workspace_dir,
            resolver,
            redactor,
        )
        .await
    }

    /// Creates a scoped invocation builder for executing a tool (standalone by default).
    pub fn call<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
        resolver: &'a SecretResolver,
        redactor: &'a SecretRedactor,
    ) -> ToolCall<'a> {
        ToolCall {
            registry: self,
            name,
            args,
            resolver,
            redactor,
            ctx: ToolCallContext::standalone(),
        }
    }

    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> ToolExecOutcome {
        self.call(name, args, resolver, redactor).outcome().await
    }

    pub async fn execute_with_sources(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> (ToolExecOutcome, Vec<SourceRecord>) {
        self.call(name, args, resolver, redactor)
            .with_sources()
            .await
    }

    #[inline(never)]
    fn execute_call_boxed<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
        resolver: &'a SecretResolver,
        redactor: &'a SecretRedactor,
        ctx: ToolCallContext<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolDetailedResult> + Send + 'a>> {
        Box::pin(self.execute_call_inner(name, args, resolver, redactor, ctx))
    }

    async fn execute_call_inner(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        ctx: ToolCallContext<'_>,
    ) -> ToolDetailedResult {
        let t0 = std::time::Instant::now();
        if let Err(err) = self.check_tool_visibility_for_workflow(name, ctx.is_builtin_workflow) {
            return ToolDetailedResult {
                outcome: ToolExecOutcome::ValidationError(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: 0,
                sql_trace: None,
            };
        }
        let discovery = if ctx.sandbox.as_ref().is_some_and(|s| s.is_test_case()) {
            DiscoveryPolicy::CachedOnly
        } else {
            DiscoveryPolicy::LazyConnect
        };
        let registered = self
            .ensure_mcp_tool_registered(name.trim(), discovery, resolver, redactor)
            .await;
        let Some(tool) = registered else {
            let msg = if ctx.is_builtin_workflow && is_candidate_primitive(name) {
                format!(
                    "unknown_candidate_primitive: unknown candidate primitive `{}`",
                    name.trim()
                )
            } else {
                format!("tool `{name}` is not registered")
            };
            return ToolDetailedResult {
                outcome: if ctx.is_builtin_workflow && is_candidate_primitive(name) {
                    ToolExecOutcome::ValidationError(msg)
                } else {
                    ToolExecOutcome::Error(msg)
                },
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: 0,
                sql_trace: None,
            };
        };
        let resolved_args = match resolve_secret_marked_args(
            &tool.info.parameters,
            args,
            resolver,
            redactor,
            ctx.allowed_secret_keys,
        ) {
            Ok(v) => v,
            Err(msg) => {
                let outcome = if msg.starts_with("secret_scope_denied:") {
                    ToolExecOutcome::ValidationError(msg)
                } else {
                    ToolExecOutcome::Error(msg)
                };
                return ToolDetailedResult {
                    outcome,
                    sources: Vec::new(),
                    logs: Vec::new(),
                    connection_calls: Vec::new(),
                    duration_ms: t0.elapsed().as_millis() as u64,
                    sql_trace: None,
                };
            }
        };
        let args = &resolved_args;
        if let ToolHandler::Evolution(kind) = tool.handler {
            return match ctx.evolution {
                Some(port) => port.execute_evolution_tool(kind, args).await,
                None => evolution_tool_outside_run_error(kind, t0.elapsed().as_millis() as u64),
            };
        }

        let ws = &self.workspace_dir;
        let effective_store = ctx.store_override.or_else(|| self.store.clone());
        let effective_ws_id = ctx
            .run_meta
            .as_ref()
            .map(|m| m.workspace_id.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.workspace_id)
            .to_string();
        let collector = Arc::new(ToolCallCollector::new(ctx.source_session));
        let mut logs = Vec::new();
        let mut sql_trace = None;

        let outcome = match tool.handler {
            ToolHandler::Bash(cfg) => {
                execute_bash_tool_with_stream(
                    &cfg,
                    args,
                    ws,
                    resolver,
                    redactor,
                    ctx.stream_sink.clone(),
                    ctx.cancel_token.clone(),
                )
                .await
            }
            ToolHandler::Http(cfg) => {
                if let Some(conn_name) = cfg.connection.as_deref() {
                    let conn = {
                        let guard = self.connections.read().await;
                        guard
                            .connections
                            .iter()
                            .find(|c| c.name == conn_name)
                            .cloned()
                    };
                    connections::http::execute_connection_http_tool(
                        &self.http_client,
                        &cfg,
                        conn.as_ref(),
                        args,
                        resolver,
                        redactor,
                        &collector,
                    )
                    .await
                } else {
                    execute_http_tool(&self.http_client, &cfg, args, resolver, redactor).await
                }
            }
            ToolHandler::Sql(cfg) => {
                let conn_name = cfg.connection.as_deref().unwrap_or("");
                let conn = {
                    let guard = self.connections.read().await;
                    guard
                        .connections
                        .iter()
                        .find(|c| c.name == conn_name)
                        .cloned()
                };
                let (out, meta) = connections::sql::execute_sql_tool_detailed(
                    &cfg,
                    conn.as_ref(),
                    args,
                    ws,
                    resolver,
                    redactor,
                    Some(&collector),
                )
                .await;
                sql_trace = meta;
                out
            }
            ToolHandler::ConnectionDerived(derived) => match derived.op {
                ConnectionToolOp::HttpRequest => {
                    connections::http::execute_derived_http_request(
                        &self.http_client,
                        &derived.connection,
                        &derived.parameters,
                        args,
                        resolver,
                        redactor,
                        &collector,
                    )
                    .await
                }
                ConnectionToolOp::FilesList
                | ConnectionToolOp::FilesRead
                | ConnectionToolOp::FilesWrite
                | ConnectionToolOp::FilesAppend
                | ConnectionToolOp::FilesMove
                | ConnectionToolOp::FilesDelete => connections::files::execute_files_tool(
                    derived.op,
                    &derived.connection,
                    &derived.parameters,
                    args,
                    ws,
                    resolver,
                    redactor,
                    &collector,
                ),
                ConnectionToolOp::SqlDescribe => connections::sql_adhoc::execute_adhoc_describe(
                    &derived.connection,
                    args,
                    ws,
                    resolver,
                    redactor,
                )
                .await,
                ConnectionToolOp::SqlQuery => {
                    let (out, meta) = connections::sql_adhoc::execute_adhoc_query(
                        &derived.connection,
                        args,
                        ws,
                        resolver,
                        redactor,
                        &collector,
                    )
                    .await;
                    sql_trace = meta;
                    out
                }
                ConnectionToolOp::KnowledgeSearch
                | ConnectionToolOp::KnowledgeUpsert
                | ConnectionToolOp::KnowledgeDelete => {
                    let models = self.effective_models(ws).await;
                    connections::knowledge::execute_knowledge_tool(
                        &derived.op,
                        &derived.connection,
                        args.clone(),
                        &self.marklet_home,
                        &effective_ws_id,
                        ws,
                        &models,
                        resolver,
                        redactor,
                        &collector,
                    )
                    .await
                }
            },
            ToolHandler::Builtin {
                name: bname,
                parameters,
            } => {
                let ws_cfg = self.workspace_config.read().await.clone();
                let ws_allowed = match ctx.workspace_allowed_hosts_override.as_ref() {
                    Some(hosts) => {
                        let mut sorted: Vec<String> = hosts.iter().cloned().collect();
                        sorted.sort();
                        sorted
                    }
                    None => self.sandbox_allowed_hosts.read().await.clone(),
                };
                let bctx = BuiltinExecContext {
                    ws_config: &ws_cfg,
                    workspace_allowed_hosts: &ws_allowed,
                    marklet_home: &self.marklet_home,
                    resolver,
                    redactor,
                    store: effective_store,
                    fallback_workspace_id: &effective_ws_id,
                    collector: Some(&collector),
                    run_meta: ctx.run_meta.as_ref(),
                    sandbox: ctx.sandbox.as_deref(),
                };
                execute_builtin_tool_with_context(bname, &parameters, args, &bctx).await
            }
            ToolHandler::Evolution(_) => unreachable!("handled before dispatch"),
            ToolHandler::Ts(cfg) => {
                let ws_allowed_hosts = match ctx.workspace_allowed_hosts_override.as_ref() {
                    Some(hosts) => {
                        let mut sorted: Vec<String> = hosts.iter().cloned().collect();
                        sorted.sort();
                        sorted
                    }
                    None => self.sandbox_allowed_hosts.read().await.clone(),
                };
                let ws_cfg = self.workspace_config.read().await.clone();
                let models = self.effective_models(ws).await;
                let conn_map = self
                    .connections
                    .read()
                    .await
                    .connections
                    .iter()
                    .map(|c| (c.name.clone(), c.clone()))
                    .collect();
                let res = execute_ts_tool_with_context(
                    &cfg,
                    args,
                    ws,
                    resolver,
                    redactor,
                    &ws_allowed_hosts,
                    None,
                    TsExecContext {
                        workspace_id: effective_ws_id,
                        marklet_home: Some(self.marklet_home.clone()),
                        models,
                        workspace_config: ws_cfg,
                        connections: conn_map,
                        store: effective_store,
                        sandbox: ctx.sandbox,
                        run_meta: ctx.run_meta,
                        collector: collector.clone(),
                        widget_change_hook: self.widget_change_hook.clone(),
                        stream_sink: ctx.stream_sink,
                        cancel_token: ctx.cancel_token,
                    },
                )
                .await;
                logs = res.logs;
                res.outcome
            }
            ToolHandler::Mcp {
                server_name,
                tool_name,
                parameters,
            } => {
                if let Err(err) = validate_tool_args(&parameters, args) {
                    return ToolDetailedResult {
                        outcome: ToolExecOutcome::ValidationError(err),
                        sources: Vec::new(),
                        logs: Vec::new(),
                        connection_calls: Vec::new(),
                        duration_ms: t0.elapsed().as_millis() as u64,
                        sql_trace: None,
                    };
                }
                self.mcp_pool
                    .call_tool(&server_name, &tool_name, args, resolver, redactor)
                    .await
            }
            ToolHandler::A2a {
                peer_name,
                kind,
                parameters,
            } => {
                if let Err(err) = validate_tool_args(&parameters, args) {
                    return ToolDetailedResult {
                        outcome: ToolExecOutcome::ValidationError(err),
                        sources: Vec::new(),
                        logs: Vec::new(),
                        connection_calls: Vec::new(),
                        duration_ms: t0.elapsed().as_millis() as u64,
                        sql_trace: None,
                    };
                }
                let cancel = ctx.cancel_token.unwrap_or_else(CancellationToken::new);
                match self
                    .a2a_pool
                    .execute_tool(
                        &peer_name,
                        &kind,
                        name,
                        args,
                        resolver,
                        redactor,
                        cancel,
                        ctx.a2a_task_id,
                        ctx.step_timeout_ms,
                        false,
                    )
                    .await
                {
                    Ok((outcome, _transport)) => outcome,
                    Err(err) => ToolExecOutcome::Error(err),
                }
            }
        };

        let (sources, connection_calls) = collector.take_parts();
        ToolDetailedResult {
            outcome,
            sources,
            logs,
            connection_calls,
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace,
        }
    }

    async fn recover_a2a_inner(
        &self,
        name: &str,
        task_id: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        ctx: ToolCallContext<'_>,
    ) -> Result<ToolDetailedResult, String> {
        let t0 = std::time::Instant::now();
        let reg = self.tools.read().await.get(name).cloned();
        let (peer_name, kind, params_schema) = match reg {
            Some(tool) => match tool.handler {
                ToolHandler::A2a {
                    peer_name,
                    kind,
                    parameters,
                } => (peer_name, kind, Some(parameters)),
                _ => return Err(format!("Tool `{name}` is not an A2A tool")),
            },
            None => {
                let Some((peer_name, kind)) =
                    self.a2a_pool.infer_peer_and_kind_from_tool_name(name).await
                else {
                    return Err(format!("A2A tool `{name}` is not configured"));
                };
                (peer_name, kind, None)
            }
        };

        let resolved_args = if let Some(ref schema) = params_schema {
            match resolve_secret_marked_args(
                schema,
                args,
                resolver,
                redactor,
                ctx.allowed_secret_keys,
            ) {
                Ok(v) => v,
                Err(msg) => {
                    return Ok(ToolDetailedResult {
                        outcome: ToolExecOutcome::ValidationError(msg),
                        sources: Vec::new(),
                        logs: Vec::new(),
                        connection_calls: Vec::new(),
                        duration_ms: 0,
                        sql_trace: None,
                    });
                }
            }
        } else {
            args.clone()
        };

        let cancel = ctx.cancel_token.unwrap_or_else(CancellationToken::new);
        match self
            .a2a_pool
            .execute_tool(
                &peer_name,
                &kind,
                name,
                &resolved_args,
                resolver,
                redactor,
                cancel,
                Some(task_id),
                ctx.step_timeout_ms,
                true,
            )
            .await
        {
            Ok((outcome, _transport)) => Ok(ToolDetailedResult {
                outcome,
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: t0.elapsed().as_millis() as u64,
                sql_trace: None,
            }),
            Err(err) if err.starts_with("interrupted_side_effect_unknown:") => Err(err),
            Err(err) => Ok(ToolDetailedResult {
                outcome: ToolExecOutcome::Error(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: t0.elapsed().as_millis() as u64,
                sql_trace: None,
            }),
        }
    }
}

/// Fluent scoped tool invocation handle created by `ToolRegistry::call(...)`.
pub struct ToolCall<'a> {
    registry: &'a ToolRegistry,
    name: &'a str,
    args: &'a Value,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
    ctx: ToolCallContext<'a>,
}

impl<'a> ToolCall<'a> {
    pub fn cancel_token(mut self, token: CancellationToken) -> Self {
        self.ctx.cancel_token = Some(token);
        self
    }

    pub fn maybe_cancel_token(mut self, token: Option<CancellationToken>) -> Self {
        self.ctx.cancel_token = token;
        self
    }

    pub fn source_session(mut self, session: RunSourceSession) -> Self {
        self.ctx.source_session = Some(session);
        self
    }

    pub fn with_context(mut self, mut ctx: ToolCallContext<'a>) -> Self {
        if ctx.cancel_token.is_none() {
            ctx.cancel_token = self.ctx.cancel_token.take();
        }
        if ctx.source_session.is_none() {
            ctx.source_session = self.ctx.source_session.take();
        }
        self.ctx = ctx;
        self
    }

    pub async fn detailed(self) -> ToolDetailedResult {
        self.registry
            .execute_call_boxed(self.name, self.args, self.resolver, self.redactor, self.ctx)
            .await
    }

    pub async fn outcome(self) -> ToolExecOutcome {
        self.detailed().await.outcome
    }

    pub async fn with_sources(self) -> (ToolExecOutcome, Vec<SourceRecord>) {
        let detailed = self.detailed().await;
        (detailed.outcome, detailed.sources)
    }

    pub async fn recover_a2a(self, task_id: &'a str) -> Result<ToolDetailedResult, String> {
        self.registry
            .recover_a2a_inner(
                self.name,
                task_id,
                self.args,
                self.resolver,
                self.redactor,
                self.ctx,
            )
            .await
    }
}

pub fn resolve_secret_marked_args(
    schema: &Value,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    allowed_secret_keys: Option<&BTreeSet<String>>,
) -> Result<Value, String> {
    let schema_is_secret = schema
        .get("x-secret")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match args {
        Value::String(raw) if schema_is_secret => {
            let vars = extract_env_var_names(raw);
            if vars.is_empty() {
                return Ok(Value::String(raw.clone()));
            }
            if let Some(allowed) = allowed_secret_keys {
                for var in &vars {
                    if !allowed.contains(var) {
                        return Err(format!(
                            "secret_scope_denied: secret `{var}` is not authorized for LLM tool calls in this run"
                        ));
                    }
                }
            }
            resolver
                .resolve_template(raw, redactor)
                .map(Value::String)
                .map_err(|e| format!("secret_resolution_error: {e}"))
        }
        Value::Object(map) => {
            let props = schema.get("properties").and_then(|v| v.as_object());
            let additional_schema = schema
                .get("additionalProperties")
                .filter(|v| v.is_object());
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let child_schema = props
                    .and_then(|p| p.get(k))
                    .or(additional_schema)
                    .unwrap_or(&Value::Null);
                let resolved_child = resolve_secret_marked_args(
                    child_schema,
                    v,
                    resolver,
                    redactor,
                    allowed_secret_keys,
                )?;
                out.insert(k.clone(), resolved_child);
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            let item_schema = schema.get("items").unwrap_or(&Value::Null);
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_secret_marked_args(
                    item_schema,
                    item,
                    resolver,
                    redactor,
                    allowed_secret_keys,
                )?);
            }
            Ok(Value::Array(out))
        }
        _ => Ok(args.clone()),
    }
}

pub(crate) fn is_read_only_http_method(method: &str) -> bool {
    matches!(
        method.trim().to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS"
    )
}
