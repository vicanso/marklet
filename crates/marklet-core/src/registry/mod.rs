pub mod bash;
pub mod http;
pub mod mcp;
pub mod mcp_demo;
pub mod ts;
pub mod ts_http;
pub mod ts_http_js;
pub mod ts_strip;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::RwLock;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{ToolConfig, ToolType, ToolsYamlFile, TsRuntime};

use self::bash::{execute_bash_tool, validate_tool_args, ToolExecOutcome};
use self::http::execute_http_tool;
use self::mcp::{McpDiscoveredTool, McpPool, McpServerStatus};
use self::ts::execute_ts_tool_with_policy;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedToolSource {
    Bash,
    Http,
    Ts { runtime: TsRuntime },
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

#[derive(Clone)]
enum ToolHandler {
    Bash(ToolConfig),
    Http(ToolConfig),
    Ts(ToolConfig),
    Mcp {
        server_name: String,
        tool_name: String,
        parameters: Value,
    },
}

fn tool_config_to_registered(tool: &ToolConfig) -> RegisteredTool {
    let (source, handler) = match tool.tool_type {
        ToolType::Bash => (UnifiedToolSource::Bash, ToolHandler::Bash(tool.clone())),
        ToolType::Http => (UnifiedToolSource::Http, ToolHandler::Http(tool.clone())),
        ToolType::Ts => (
            UnifiedToolSource::Ts {
                runtime: tool.runtime.unwrap_or_default(),
            },
            ToolHandler::Ts(tool.clone()),
        ),
    };
    RegisteredTool {
        info: UnifiedToolInfo {
            name: tool.name.clone(),
            display_name: tool.display_name.clone(),
            source,
            description: tool.description.clone(),
            parameters: tool.effective_parameters(),
            output_schema: tool.output_schema.clone(),
            require_approval: tool.require_approval,
            timeout_ms: tool.timeout_ms,
            max_output_chars: tool.max_output_chars,
        },
        handler,
    }
}

#[derive(Clone)]
struct RegisteredTool {
    info: UnifiedToolInfo,
    handler: ToolHandler,
}

fn build_registered_map(
    tools: &[ToolConfig],
    discovered: Vec<McpDiscoveredTool>,
) -> BTreeMap<String, RegisteredTool> {
    let mut next = BTreeMap::new();
    for tool in tools {
        next.insert(tool.name.clone(), tool_config_to_registered(tool));
    }
    for mcp_tool in discovered {
        let info = UnifiedToolInfo {
            name: mcp_tool.qualified_name.clone(),
            display_name: None,
            source: UnifiedToolSource::Mcp {
                server: mcp_tool.server_name.clone(),
            },
            description: mcp_tool.description,
            parameters: mcp_tool.parameters.clone(),
            output_schema: mcp_tool.output_schema.clone(),
            require_approval: mcp_tool.require_approval,
            timeout_ms: 15_000,
            max_output_chars: 8_000,
        };
        let handler = ToolHandler::Mcp {
            server_name: mcp_tool.server_name,
            tool_name: mcp_tool.tool_name,
            parameters: mcp_tool.parameters,
        };
        next.insert(mcp_tool.qualified_name, RegisteredTool { info, handler });
    }
    next
}

pub struct ToolRegistry {
    workspace_dir: RwLock<PathBuf>,
    tools: RwLock<BTreeMap<String, RegisteredTool>>,
    sandbox_allowed_hosts: RwLock<Vec<String>>,
    mcp_pool: Arc<McpPool>,
    http_client: reqwest::Client,
}

impl ToolRegistry {
    pub fn new(workspace_dir: PathBuf) -> Self {
        Self {
            workspace_dir: RwLock::new(workspace_dir),
            tools: RwLock::new(BTreeMap::new()),
            sandbox_allowed_hosts: RwLock::new(Vec::new()),
            mcp_pool: Arc::new(McpPool::new()),
            http_client: reqwest::Client::new(),
        }
    }

    pub fn mcp_pool(&self) -> Arc<McpPool> {
        self.mcp_pool.clone()
    }

    /// Registers local tools immediately and seeds configured MCP servers in `Connecting` state.
    pub async fn load_local_and_seed_mcp(&self, workspace_dir: &Path, tools_file: &ToolsYamlFile) {
        {
            let mut ws = self.workspace_dir.write().await;
            *ws = workspace_dir.to_path_buf();
        }
        self.mcp_pool
            .seed_connecting_servers(tools_file.mcp_servers.clone(), workspace_dir)
            .await;

        let next = build_registered_map(&tools_file.tools, Vec::new());
        {
            let mut guard = self.tools.write().await;
            *guard = next;
        }
        {
            let mut allowlist = self.sandbox_allowed_hosts.write().await;
            *allowlist = tools_file.sandbox_network.allowed_hosts.clone();
        }
    }

    pub async fn reload(
        &self,
        workspace_dir: &Path,
        tools_file: &ToolsYamlFile,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) {
        {
            let mut ws = self.workspace_dir.write().await;
            *ws = workspace_dir.to_path_buf();
        }

        self.mcp_pool
            .reload_servers(tools_file.mcp_servers.clone(), workspace_dir, resolver, redactor)
            .await;

        let next = build_registered_map(&tools_file.tools, self.mcp_pool.all_discovered_tools().await);
        {
            let mut guard = self.tools.write().await;
            *guard = next;
        }
        {
            let mut allowlist = self.sandbox_allowed_hosts.write().await;
            *allowlist = tools_file.sandbox_network.allowed_hosts.clone();
        }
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
        let next =
            build_registered_map(&tools_file.tools, self.mcp_pool.all_discovered_tools().await);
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

    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> ToolExecOutcome {
        let registered = {
            let guard = self.tools.read().await;
            guard.get(name).cloned()
        };
        let Some(tool) = registered else {
            return ToolExecOutcome::Error(format!("tool `{name}` is not registered"));
        };
        let ws = self.workspace_dir.read().await.clone();

        match tool.handler {
            ToolHandler::Bash(cfg) => execute_bash_tool(&cfg, args, &ws, resolver, redactor).await,
            ToolHandler::Http(cfg) => {
                execute_http_tool(&self.http_client, &cfg, args, resolver, redactor).await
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
    }
}
