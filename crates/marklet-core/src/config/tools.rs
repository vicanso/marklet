use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolType {
    Bash,
    Http,
    Ts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsRuntime {
    #[default]
    Sandbox,
    Host,
}

impl TsRuntime {
    pub fn as_str(&self) -> &'static str {
        match self {
            TsRuntime::Sandbox => "sandbox",
            TsRuntime::Host => "host",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(rename = "type")]
    pub tool_type: ToolType,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<TsRuntime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default = "default_parameters_schema")]
    pub parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    StreamableHttp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub transport: McpTransport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub require_approval_tools: Vec<String>,
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolsYamlFile {
    #[serde(default)]
    pub tools: Vec<ToolConfig>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
}

#[derive(Debug, thiserror::Error)]
pub enum ToolsConfigError {
    #[error("failed to read tools config `{0}`: {1}")]
    Io(String, String),
    #[error("invalid YAML in tools config `{0}`: {1}")]
    Yaml(String, String),
    #[error("invalid tools config: {0}")]
    Validation(String),
}

fn default_timeout_ms() -> u64 {
    10_000
}

fn default_mcp_timeout_ms() -> u64 {
    15_000
}

fn default_max_output_chars() -> usize {
    8_000
}

fn default_parameters_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

pub fn parse_tools_yaml(raw: &str, source_name: &str) -> Result<ToolsYamlFile, ToolsConfigError> {
    if raw.trim().is_empty() {
        return Ok(ToolsYamlFile::default());
    }
    let parsed: ToolsYamlFile = serde_yaml::from_str(raw)
        .map_err(|e| ToolsConfigError::Yaml(source_name.to_string(), e.to_string()))?;
    validate_tools_file(&parsed)?;
    Ok(parsed)
}

pub fn serialize_tools_yaml(file: &ToolsYamlFile) -> Result<String, ToolsConfigError> {
    validate_tools_file(file)?;
    serde_yaml::to_string(file)
        .map_err(|e| ToolsConfigError::Yaml("config/tools.yaml".to_string(), e.to_string()))
}

pub fn load_tools_file(workspace_dir: &Path) -> Result<ToolsYamlFile, ToolsConfigError> {
    let path = workspace_dir.join("config").join("tools.yaml");
    if !path.exists() {
        return Ok(ToolsYamlFile::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| ToolsConfigError::Io(path.display().to_string(), e.to_string()))?;
    parse_tools_yaml(&raw, &path.display().to_string())
}

pub fn validate_tools_file(file: &ToolsYamlFile) -> Result<(), ToolsConfigError> {
    let mut seen_tools = HashSet::new();
    for tool in &file.tools {
        if !is_valid_tool_name(&tool.name) {
            return Err(ToolsConfigError::Validation(format!(
                "tool name `{}` must match [a-z0-9_.]+",
                tool.name
            )));
        }
        if !seen_tools.insert(tool.name.clone()) {
            return Err(ToolsConfigError::Validation(format!(
                "duplicate tool name `{}`",
                tool.name
            )));
        }
        match tool.tool_type {
            ToolType::Bash => {
                if tool.command.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ToolsConfigError::Validation(format!(
                        "bash tool `{}` requires `command`",
                        tool.name
                    )));
                }
            }
            ToolType::Http => {
                if tool.url.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ToolsConfigError::Validation(format!(
                        "http tool `{}` requires `url`",
                        tool.name
                    )));
                }
            }
            ToolType::Ts => {
                let has_script = !tool.script.as_deref().unwrap_or("").trim().is_empty();
                let has_code = !tool.code.as_deref().unwrap_or("").trim().is_empty();
                if has_script == has_code {
                    return Err(ToolsConfigError::Validation(format!(
                        "ts tool `{}` must specify either `script` or `code` (mutually exclusive)",
                        tool.name
                    )));
                }
                let effective_rt = tool.runtime.unwrap_or_default();
                if effective_rt == TsRuntime::Sandbox && !tool.env.is_empty() {
                    return Err(ToolsConfigError::Validation(format!(
                        "ts tool `{}` uses `runtime: sandbox` which does not accept `env` secrets; switch to `runtime: host`",
                        tool.name
                    )));
                }
                for k in tool.env.keys() {
                    if k.trim().is_empty() {
                        return Err(ToolsConfigError::Validation(format!(
                            "ts tool `{}` contains an empty `env` key",
                            tool.name
                        )));
                    }
                }
            }
        }
        jsonschema::validator_for(&tool.parameters).map_err(|e| {
            ToolsConfigError::Validation(format!(
                "invalid JSON schema in tool `{}`: {}",
                tool.name, e
            ))
        })?;
    }

    let mut seen_servers = HashSet::new();
    for server in &file.mcp_servers {
        if !is_valid_tool_name(&server.name) {
            return Err(ToolsConfigError::Validation(format!(
                "mcp server name `{}` must match [a-z0-9_.]+",
                server.name
            )));
        }
        if !seen_servers.insert(server.name.clone()) {
            return Err(ToolsConfigError::Validation(format!(
                "duplicate mcp server `{}`",
                server.name
            )));
        }
        match server.transport {
            McpTransport::Stdio => {
                if server.command.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ToolsConfigError::Validation(format!(
                        "stdio mcp server `{}` requires `command`",
                        server.name
                    )));
                }
            }
            McpTransport::StreamableHttp => {
                if server.url.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ToolsConfigError::Validation(format!(
                        "streamable_http mcp server `{}` requires `url`",
                        server.name
                    )));
                }
            }
        }
    }
    Ok(())
}

fn is_valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.' || c == '-')
}
