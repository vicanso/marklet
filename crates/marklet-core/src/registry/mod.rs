pub mod a2a;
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
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, RwLock};

use crate::config::connections::{
    load_connections_yaml, ConnectionAccess, ConnectionKind, ConnectionsYamlFile,
};
use crate::config::models::{load_models_for_workspace, ModelConfig};
use crate::config::secrets::{extract_env_var_names, SecretRedactor, SecretResolver};
use crate::config::sql_check::{validate_sql_ast, SqlAstError};
use crate::config::tools::{A2aPeerConfig, ToolConfig, ToolsYamlFile, TsRuntime};
use crate::config::workspace::{load_workspace_config, WorkspaceConfig};

use self::a2a::{A2aPeerPool, A2aPeerStatus, A2aRegisteredToolKind};
use self::bash::{
    execute_bash_tool_with_stream, validate_tool_args, SubprocessStreamSink, ToolExecOutcome,
};
use self::builtins::{execute_builtin_tool_with_context, BuiltinExecContext};
use self::catalog::{build_registered_map, RegisteredTool, ToolHandler};
use self::connections::{
    current_a2a_task_id, current_run_state, current_step_exec_meta, current_step_timeout_ms,
    test_connection_with_models, ConnectionCallRecord, ConnectionToolOp, SourceRecord,
    ACTIVE_CALL_SOURCES, ACTIVE_CONNECTION_CALLS,
};
use self::http::execute_http_tool;
use self::mcp::{McpPool, McpServerState, McpServerStatus};
use self::ts::{execute_ts_tool_with_context, TsExecContext};
use crate::engine::runner::{current_eval_sandbox, current_test_sandbox};
use crate::evolution::tools::{
    execute_evolution_tool, is_candidate_primitive, BUILTIN_APPROVAL_NAME, BUILTIN_EVOLVE_NAME,
    FORBIDDEN_BUILTIN_APPROVAL_ERR, FORBIDDEN_BUILTIN_EVOLVE_ERR, FORBIDDEN_CANDIDATE_PRIMITIVE_ERR,
};
use crate::store::starter::default_marklet_home;
use crate::store::turso::TursoStore;

pub use self::catalog::register_connection_secrets;
pub use self::mcp::McpRefreshOutcome;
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

pub struct ToolRegistry {
    workspace_dir: RwLock<PathBuf>,
    workspace_id: RwLock<String>,
    marklet_home: RwLock<Option<PathBuf>>,
    models: RwLock<BTreeMap<String, ModelConfig>>,
    local_tools: RwLock<Vec<ToolConfig>>,
    tools: RwLock<BTreeMap<String, RegisteredTool>>,
    connections: RwLock<ConnectionsYamlFile>,
    workspace_config: RwLock<WorkspaceConfig>,
    sandbox_allowed_hosts: RwLock<Vec<String>>,
    mcp_pool: Arc<McpPool>,
    a2a_pool: Arc<A2aPeerPool>,
    http_client: reqwest::Client,
    store: RwLock<Option<Arc<TursoStore>>>,
    rebuild_lock: AsyncMutex<()>,
}

impl ToolRegistry {
    pub fn new(workspace_dir: PathBuf) -> Self {
        crate::ensure_tls_provider();
        Self {
            workspace_dir: RwLock::new(workspace_dir),
            workspace_id: RwLock::new(String::new()),
            marklet_home: RwLock::new(None),
            models: RwLock::new(BTreeMap::new()),
            local_tools: RwLock::new(Vec::new()),
            tools: RwLock::new(BTreeMap::new()),
            connections: RwLock::new(ConnectionsYamlFile::default()),
            workspace_config: RwLock::new(WorkspaceConfig::default()),
            sandbox_allowed_hosts: RwLock::new(Vec::new()),
            mcp_pool: Arc::new(McpPool::new()),
            a2a_pool: Arc::new(A2aPeerPool::new(default_marklet_home())),
            http_client: ts_http::shared_http_client(),
            store: RwLock::new(None),
            rebuild_lock: AsyncMutex::new(()),
        }
    }

    pub async fn attach_store(&self, workspace_id: String, store: Arc<TursoStore>) {
        *self.workspace_id.write().await = workspace_id;
        *self.store.write().await = Some(store);
    }

    pub async fn attach_marklet_home(&self, marklet_home: PathBuf) {
        *self.marklet_home.write().await = Some(marklet_home.clone());
        self.a2a_pool.client().set_marklet_home(marklet_home).await;
    }

    pub async fn attach_models(&self, models: BTreeMap<String, ModelConfig>) {
        *self.models.write().await = models;
    }

    async fn effective_marklet_home(&self) -> PathBuf {
        self.marklet_home
            .read()
            .await
            .clone()
            .unwrap_or_else(default_marklet_home)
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

    async fn effective_workspace_id(&self, ws: &Path) -> String {
        let existing = self.workspace_id.read().await.clone();
        if !existing.trim().is_empty() {
            return existing;
        }
        Self::deterministic_workspace_id(ws)
    }

    async fn effective_models(&self, ws: &Path) -> BTreeMap<String, ModelConfig> {
        let cached = self.models.read().await.clone();
        if !cached.is_empty() {
            return cached;
        }
        let home = self.effective_marklet_home().await;
        load_models_for_workspace(&home, Some(ws)).unwrap_or_default()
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
        {
            let mut ws = self.workspace_dir.write().await;
            *ws = workspace_dir.to_path_buf();
        }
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
        {
            let mut ws = self.workspace_dir.write().await;
            *ws = workspace_dir.to_path_buf();
        }
        register_connection_secrets(&connections.connections, resolver, redactor);
        self.mcp_pool
            .reload_servers(tools_file.mcp_servers.clone(), workspace_dir, resolver, redactor)
            .await;
        self.a2a_pool
            .sync_with_configs(&tools_file.a2a_peers, resolver, redactor)
            .await;

        let marklet_home = self.effective_marklet_home().await;
        if let Ok(loaded_models) = load_models_for_workspace(&marklet_home, Some(workspace_dir)) {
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
        {
            let mut ws = self.workspace_dir.write().await;
            *ws = workspace_dir.to_path_buf();
        }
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
        if !is_builtin_workflow
            && crate::evolution::tools::step_references_candidate_primitives(step)
        {
            return Err(FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string());
        }
        Ok(())
    }

    pub(crate) fn check_workflow_tool_visibility(
        &self,
        wf: &crate::config::workflow::ParsedWorkflow,
    ) -> Result<(), String> {
        if !wf.is_builtin && crate::evolution::tools::workflow_references_candidate_primitives(wf) {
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
            .filter(|t| {
                t.visibility != ToolVisibility::BuiltinWorkflowOnly
                    && t.info.side_effect
                    && !t.info.require_approval
                    && matches!(
                        t.info.source,
                        UnifiedToolSource::Bash
                            | UnifiedToolSource::Ts {
                                runtime: TsRuntime::Host
                            }
                    )
            })
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn side_effect_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| {
                t.visibility != ToolVisibility::BuiltinWorkflowOnly
                    && (t.info.require_approval
                        || t.info.side_effect
                        || matches!(
                            &t.handler,
                            ToolHandler::Http(cfg)
                                if cfg.connection.is_some()
                                    && !is_read_only_http_method(
                                        cfg.method.as_deref().unwrap_or("GET"),
                                    )
                        ))
            })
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
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Option<RegisteredTool> {
        if let Some(existing) = self.tools.read().await.get(name).cloned() {
            return Some(existing);
        }
        if current_test_sandbox().is_some() {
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
        self.ensure_mcp_tool_registered(name, resolver, redactor)
            .await
            .filter(|t| t.visibility != ToolVisibility::BuiltinWorkflowOnly)
            .map(|t| t.info)
    }

    pub(crate) async fn get_tool_info_for_workflow_or_connect(
        &self,
        name: &str,
        is_builtin_workflow: bool,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Option<UnifiedToolInfo>, String> {
        self.check_tool_visibility_for_workflow(name, is_builtin_workflow)?;
        let info = self
            .ensure_mcp_tool_registered(name.trim(), resolver, redactor)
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
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        if patterns.is_empty() || current_test_sandbox().is_some() {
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

    pub async fn recover_a2a_tool_call(
        &self,
        name: &str,
        task_id: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
        allowed_secret_keys: Option<&BTreeSet<String>>,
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
            match resolve_secret_marked_args(schema, args, resolver, redactor, allowed_secret_keys) {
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

        let cancel = cancel_token.unwrap_or_else(tokio_util::sync::CancellationToken::new);
        let step_timeout = current_step_timeout_ms();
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
                step_timeout,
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
        let ws = self.workspace_dir.read().await.clone();
        let models = self.effective_models(&ws).await;
        test_connection_with_models(&ws, &self.http_client, &conn, &models, resolver, redactor)
            .await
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
        let ws = self.workspace_dir.read().await.clone();
        connections::sql_adhoc::introspect_live_sql_schema(&conn, None, &ws, resolver, redactor)
            .await
    }

    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> ToolExecOutcome {
        self.execute_with_sources(name, args, resolver, redactor)
            .await
            .0
    }

    pub async fn execute_with_sources(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> (ToolExecOutcome, Vec<SourceRecord>) {
        let detailed = self
            .execute_tool_detailed(name, args, resolver, redactor, None)
            .await;
        (detailed.outcome, detailed.sources)
    }

    pub async fn execute_tool_detailed(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
    ) -> ToolDetailedResult {
        self.execute_tool_detailed_with_secret_scope(
            name,
            args,
            resolver,
            redactor,
            cancel_token,
            None,
        )
        .await
    }

    pub async fn execute_tool_detailed_with_secret_scope(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
        allowed_secret_keys: Option<&BTreeSet<String>>,
    ) -> ToolDetailedResult {
        self.execute_tool_detailed_with_secret_scope_boxed(
            name,
            false,
            args,
            resolver,
            redactor,
            cancel_token,
            allowed_secret_keys,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_tool_detailed_for_workflow(
        &self,
        name: &str,
        is_builtin_workflow: bool,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
        allowed_secret_keys: Option<&BTreeSet<String>>,
    ) -> ToolDetailedResult {
        self.execute_tool_detailed_with_secret_scope_boxed(
            name,
            is_builtin_workflow,
            args,
            resolver,
            redactor,
            cancel_token,
            allowed_secret_keys,
        )
        .await
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn execute_tool_detailed_with_secret_scope_boxed<'a>(
        &'a self,
        name: &'a str,
        is_builtin_workflow: bool,
        args: &'a Value,
        resolver: &'a SecretResolver,
        redactor: &'a SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
        allowed_secret_keys: Option<&'a BTreeSet<String>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolDetailedResult> + Send + 'a>> {
        Box::pin(self.execute_tool_detailed_with_secret_scope_inner(
            name,
            is_builtin_workflow,
            args,
            resolver,
            redactor,
            cancel_token,
            allowed_secret_keys,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_tool_detailed_with_secret_scope_inner(
        &self,
        name: &str,
        is_builtin_workflow: bool,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
        cancel_token: Option<tokio_util::sync::CancellationToken>,
        allowed_secret_keys: Option<&BTreeSet<String>>,
    ) -> ToolDetailedResult {
        let t0 = std::time::Instant::now();
        if let Err(err) = self.check_tool_visibility_for_workflow(name, is_builtin_workflow) {
            return ToolDetailedResult {
                outcome: ToolExecOutcome::ValidationError(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: 0,
                sql_trace: None,
            };
        }
        let registered = self
            .ensure_mcp_tool_registered(name.trim(), resolver, redactor)
            .await;
        let Some(tool) = registered else {
            let msg = if is_builtin_workflow && is_candidate_primitive(name) {
                format!(
                    "unknown_candidate_primitive: unknown candidate primitive `{}`",
                    name.trim()
                )
            } else {
                format!("tool `{name}` is not registered")
            };
            return ToolDetailedResult {
                outcome: if is_builtin_workflow && is_candidate_primitive(name) {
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
            allowed_secret_keys,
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
            return execute_evolution_tool(kind, args).await;
        }
        let ws = self.workspace_dir.read().await.clone();
        let call_sources = Arc::new(Mutex::new(Vec::new()));
        let call_conns = Arc::new(Mutex::new(Vec::new()));
        let ts_logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sql_trace_ref: Arc<Mutex<Option<connections::sql_adhoc::SqlCallTraceMeta>>> =
            Arc::new(Mutex::new(None));
        let sql_trace_capture = sql_trace_ref.clone();
        let ts_logs_ref = ts_logs.clone();
        let sources_ref = call_sources.clone();
        let conns_ref = call_conns.clone();

        let step_meta = current_step_exec_meta();
        let outcome = ACTIVE_CALL_SOURCES
            .scope(
                sources_ref.clone(),
                ACTIVE_CONNECTION_CALLS.scope(conns_ref.clone(), async move {
                    match tool.handler {
                        ToolHandler::Bash(cfg) => {
                            let stream_sink = SubprocessStreamSink::from_step_meta(step_meta.as_ref());
                            let effective_cancel = cancel_token
                                .or_else(|| step_meta.as_ref().and_then(|m| m.cancel_token.clone()));
                            execute_bash_tool_with_stream(
                                &cfg,
                                args,
                                &ws,
                                resolver,
                                redactor,
                                stream_sink,
                                effective_cancel,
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
                                )
                                .await
                            } else {
                                execute_http_tool(&self.http_client, &cfg, args, resolver, redactor)
                                    .await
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
                                &ws,
                                resolver,
                                redactor,
                            )
                            .await;
                            if let Ok(mut g) = sql_trace_capture.lock() {
                                *g = meta;
                            }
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
                                &ws,
                                resolver,
                                redactor,
                            ),
                            ConnectionToolOp::SqlDescribe => {
                                connections::sql_adhoc::execute_adhoc_describe(
                                    &derived.connection,
                                    args,
                                    &ws,
                                    resolver,
                                    redactor,
                                )
                                .await
                            }
                            ConnectionToolOp::SqlQuery => {
                                let (out, meta) = connections::sql_adhoc::execute_adhoc_query(
                                    &derived.connection,
                                    args,
                                    &ws,
                                    resolver,
                                    redactor,
                                )
                                .await;
                                if let Ok(mut g) = sql_trace_capture.lock() {
                                    *g = meta;
                                }
                                out
                            }
                            ConnectionToolOp::KnowledgeSearch
                            | ConnectionToolOp::KnowledgeUpsert
                            | ConnectionToolOp::KnowledgeDelete => {
                                let marklet_home = self.effective_marklet_home().await;
                                let ws_id = self.effective_workspace_id(&ws).await;
                                let models = self.effective_models(&ws).await;
                                connections::knowledge::execute_knowledge_tool(
                                    &derived.op,
                                    &derived.connection,
                                    args.clone(),
                                    &marklet_home,
                                    &ws_id,
                                    &ws,
                                    &models,
                                    resolver,
                                    redactor,
                                )
                                .await
                            }
                        },
                        ToolHandler::Builtin {
                            name: bname,
                            parameters,
                        } => {
                            let ws_cfg = self.workspace_config.read().await.clone();
                            let ws_allowed = self.sandbox_allowed_hosts.read().await.clone();
                            let store = self.store.read().await.clone();
                            let ws_id = self.effective_workspace_id(&ws).await;
                            let marklet_home = self.effective_marklet_home().await;
                            let ctx = BuiltinExecContext {
                                ws_config: &ws_cfg,
                                workspace_allowed_hosts: &ws_allowed,
                                marklet_home: &marklet_home,
                                resolver,
                                redactor,
                                store,
                                fallback_workspace_id: &ws_id,
                            };
                            execute_builtin_tool_with_context(bname, &parameters, args, &ctx).await
                        }
                        ToolHandler::Evolution(_) => unreachable!("handled before scope setup"),
                        ToolHandler::Ts(cfg) => {
                            let ws_allowed_hosts = self.sandbox_allowed_hosts.read().await.clone();
                            let ws_cfg = self.workspace_config.read().await.clone();
                            let ws_id = self.effective_workspace_id(&ws).await;
                            let marklet_home = self.effective_marklet_home().await;
                            let models = self.effective_models(&ws).await;
                            let store = self.store.read().await.clone();
                            let conn_map = self
                                .connections
                                .read()
                                .await
                                .connections
                                .iter()
                                .map(|c| (c.name.clone(), c.clone()))
                                .collect();
                            let effective_cancel = cancel_token
                                .or_else(|| step_meta.as_ref().and_then(|m| m.cancel_token.clone()));
                            let res = execute_ts_tool_with_context(
                                &cfg,
                                args,
                                &ws,
                                resolver,
                                redactor,
                                &ws_allowed_hosts,
                                None,
                                TsExecContext {
                                    workspace_id: ws_id,
                                    marklet_home: Some(marklet_home),
                                    models,
                                    workspace_config: ws_cfg,
                                    connections: conn_map,
                                    store,
                                    test_sandbox: current_test_sandbox(),
                                    eval_sandbox: current_eval_sandbox(),
                                    run_state: current_run_state(),
                                    step_meta,
                                    call_sources: Some(sources_ref),
                                    connection_calls: Some(conns_ref),
                                    cancel_token: effective_cancel,
                                },
                            )
                            .await;
                            if let Ok(mut g) = ts_logs_ref.lock() {
                                *g = res.logs;
                            }
                            res.outcome
                        }
                        ToolHandler::Mcp {
                            server_name,
                            tool_name,
                            parameters,
                        } => {
                            if let Err(err) = validate_tool_args(&parameters, args) {
                                return ToolExecOutcome::ValidationError(err);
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
                                return ToolExecOutcome::ValidationError(err);
                            }
                            let cancel = cancel_token
                                .unwrap_or_else(tokio_util::sync::CancellationToken::new);
                            let task_id_override = current_a2a_task_id();
                            let step_timeout = current_step_timeout_ms();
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
                                    task_id_override.as_deref(),
                                    step_timeout,
                                    false,
                                )
                                .await
                            {
                                Ok((outcome, _transport)) => outcome,
                                Err(err) => ToolExecOutcome::Error(err),
                            }
                        }
                    }
                }),
            )
            .await;

        let sources = call_sources.lock().map(|g| g.clone()).unwrap_or_default();
        let connection_calls = call_conns.lock().map(|g| g.clone()).unwrap_or_default();
        let logs = ts_logs.lock().map(|g| g.clone()).unwrap_or_default();
        let sql_trace = sql_trace_ref.lock().ok().and_then(|mut g| g.take());
        ToolDetailedResult {
            outcome,
            sources,
            logs,
            connection_calls,
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace,
        }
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
