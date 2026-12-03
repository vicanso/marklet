pub mod bash;
pub mod builtins;
mod builtins_table;
mod builtins_time;
mod catalog;
pub mod connections;
pub mod http;
pub mod mcp;
pub mod mcp_demo;
pub mod ts;
pub mod ts_http;
pub mod ts_http_js;
pub mod ts_strip;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::RwLock;

use crate::config::connections::{
    load_connections_yaml, ConnectionKind, ConnectionsYamlFile,
};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{ToolsYamlFile, TsRuntime};
use crate::config::workspace::{load_workspace_config, WorkspaceConfig};

use self::bash::{execute_bash_tool, validate_tool_args, ToolExecOutcome};
use self::builtins::execute_builtin_tool;
use self::catalog::{build_registered_map, RegisteredTool, ToolHandler};
use self::connections::{
    test_connection, ConnectionToolOp, SourceRecord, ACTIVE_CALL_SOURCES,
};
use self::http::execute_http_tool;
use self::mcp::{McpPool, McpServerStatus};
use self::ts::execute_ts_tool_with_policy;

pub use self::catalog::register_connection_secrets;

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
    pub timeout_ms: u64,
    pub max_output_chars: usize,
}

pub struct ToolRegistry {
    workspace_dir: RwLock<PathBuf>,
    tools: RwLock<BTreeMap<String, RegisteredTool>>,
    connections: RwLock<ConnectionsYamlFile>,
    workspace_config: RwLock<WorkspaceConfig>,
    sandbox_allowed_hosts: RwLock<Vec<String>>,
    mcp_pool: Arc<McpPool>,
    http_client: reqwest::Client,
}

impl ToolRegistry {
    pub fn new(workspace_dir: PathBuf) -> Self {
        Self {
            workspace_dir: RwLock::new(workspace_dir),
            tools: RwLock::new(BTreeMap::new()),
            connections: RwLock::new(ConnectionsYamlFile::default()),
            workspace_config: RwLock::new(WorkspaceConfig::default()),
            sandbox_allowed_hosts: RwLock::new(Vec::new()),
            mcp_pool: Arc::new(McpPool::new()),
            http_client: reqwest::Client::new(),
        }
    }

    pub fn mcp_pool(&self) -> Arc<McpPool> {
        self.mcp_pool.clone()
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

        let next = build_registered_map(&tools_file.tools, &connections.connections, Vec::new());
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

        let next = build_registered_map(
            &tools_file.tools,
            &connections.connections,
            self.mcp_pool.all_discovered_tools().await,
        );
        *self.connections.write().await = connections;
        *self.workspace_config.write().await = ws_cfg;
        *self.tools.write().await = next;
        *self.sandbox_allowed_hosts.write().await = tools_file.sandbox_network.allowed_hosts.clone();
    }

    pub async fn list_tools(&self) -> Vec<UnifiedToolInfo> {
        let guard = self.tools.read().await;
        guard.values().map(|t| t.info.clone()).collect()
    }

    pub async fn registered_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard.keys().cloned().collect()
    }

    pub async fn approval_gated_names(&self) -> HashSet<String> {
        let guard = self.tools.read().await;
        guard
            .values()
            .filter(|t| t.info.require_approval)
            .map(|t| t.info.name.clone())
            .collect()
    }

    pub async fn get_tool_info(&self, name: &str) -> Option<UnifiedToolInfo> {
        let guard = self.tools.read().await;
        guard.get(name).map(|t| t.info.clone())
    }

    pub async fn tool_output_schemas(&self) -> std::collections::HashMap<String, Value> {
        let guard = self.tools.read().await;
        guard
            .iter()
            .filter_map(|(name, reg)| reg.info.output_schema.clone().map(|s| (name.clone(), s)))
            .collect()
    }

    pub async fn mcp_statuses(&self) -> Vec<McpServerStatus> {
        self.mcp_pool.statuses().await
    }

    pub async fn reconnect_mcp(
        &self,
        server_name: &str,
        tools_file: &ToolsYamlFile,
        workspace_dir: &Path,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        let status = self
            .mcp_pool
            .reconnect(server_name, resolver, redactor)
            .await?;
        self.refresh_tools_from_pool(tools_file, workspace_dir)
            .await;
        Ok(status)
    }

    /// Connects `server_name` if not yet connected and refreshes the registered tools map.
    pub async fn connect_mcp_if_needed(
        &self,
        server_name: &str,
        tools_file: &ToolsYamlFile,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<McpServerStatus, String> {
        let status = self
            .mcp_pool
            .connect_if_not_connected(server_name, resolver, redactor)
            .await?;
        let ws = self.workspace_dir.read().await.clone();
        self.refresh_tools_from_pool(tools_file, &ws).await;
        Ok(status)
    }

    async fn refresh_tools_from_pool(&self, tools_file: &ToolsYamlFile, workspace_dir: &Path) {
        let connections = self.connections.read().await.connections.clone();
        let next = build_registered_map(
            &tools_file.tools,
            &connections,
            self.mcp_pool.all_discovered_tools().await,
        );
        let _ = workspace_dir;
        {
            let mut guard = self.tools.write().await;
            *guard = next;
        }
        {
            let mut allowlist = self.sandbox_allowed_hosts.write().await;
            *allowlist = tools_file.sandbox_network.allowed_hosts.clone();
        }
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
        test_connection(&ws, &self.http_client, &conn, resolver, redactor).await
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
        let registered = {
            let guard = self.tools.read().await;
            guard.get(name).cloned()
        };
        let Some(tool) = registered else {
            return (
                ToolExecOutcome::Error(format!("tool `{name}` is not registered")),
                Vec::new(),
            );
        };
        let ws = self.workspace_dir.read().await.clone();
        let call_sources = Arc::new(Mutex::new(Vec::new()));

        let outcome = ACTIVE_CALL_SOURCES
            .scope(call_sources.clone(), async move {
                match tool.handler {
                    ToolHandler::Bash(cfg) => {
                        execute_bash_tool(&cfg, args, &ws, resolver, redactor).await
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
                        connections::sql::execute_sql_tool(
                            &cfg,
                            conn.as_ref(),
                            args,
                            &ws,
                            resolver,
                            redactor,
                        )
                        .await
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
                        | ConnectionToolOp::FilesWrite => connections::files::execute_files_tool(
                            derived.op,
                            &derived.connection,
                            &derived.parameters,
                            args,
                            &ws,
                            resolver,
                            redactor,
                        ),
                    },
                    ToolHandler::Builtin { name: bname, parameters } => {
                        let ws_cfg = self.workspace_config.read().await.clone();
                        let ws_allowed = self.sandbox_allowed_hosts.read().await.clone();
                        execute_builtin_tool(
                            bname,
                            &parameters,
                            args,
                            &ws_cfg,
                            &ws_allowed,
                            redactor,
                        )
                        .await
                    }
                    ToolHandler::Ts(cfg) => {
                        let ws_allowed_hosts = self.sandbox_allowed_hosts.read().await.clone();
                        execute_ts_tool_with_policy(
                            &cfg,
                            args,
                            &ws,
                            resolver,
                            redactor,
                            &ws_allowed_hosts,
                            None,
                        )
                        .await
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
                }
            })
            .await;

        let sources = call_sources
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        (outcome, sources)
    }
}
