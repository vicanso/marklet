use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind, ConnectionsYamlFile, has_secret_reference};
use super::sql_check::{SqlAstError, scan_sql_bind_params, validate_sql_ast};
use super::template::has_partial_syntax;
use super::workflow::{parse_approval_timeout, DiagnosticSeverity};
use crate::registry::ts_http::{is_pattern_covered_by, parse_host_pattern};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolType {
    #[default]
    Bash,
    Http,
    Ts,
    Sql,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpPaginationStrategy {
    Page,
    Offset,
    Cursor,
    NextUrl,
}

fn default_max_pages() -> usize {
    10
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpPaginationConfig {
    pub strategy: HttpPaginationStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_path: Option<String>,
    #[serde(default = "default_max_pages")]
    pub max_pages: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_page: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_url_path: Option<String>,
}

fn default_poll_interval_ms() -> u64 {
    1_000
}

fn default_poll_max_attempts() -> usize {
    10
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpPollConfig {
    pub until_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_values: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fail_in_values: Vec<Value>,
    #[serde(default = "default_poll_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "default_poll_max_attempts")]
    pub max_attempts: usize,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires_bins: Vec<String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pagination: Option<HttpPaginationConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<HttpPollConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub side_effect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_timeout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
}

impl Default for ToolConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            display_name: None,
            tool_type: ToolType::Bash,
            description: String::new(),
            command: None,
            args: Vec::new(),
            requires_bins: Vec::new(),
            cwd: None,
            runtime: None,
            script: None,
            code: None,
            env: BTreeMap::new(),
            allowed_hosts: Vec::new(),
            url: None,
            method: None,
            headers: BTreeMap::new(),
            body: None,
            pagination: None,
            poll: None,
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms: default_timeout_ms(),
            max_output_chars: default_max_output_chars(),
            require_approval: false,
            side_effect: false,
            approval_timeout: None,
            parameters: None,
            output_schema: None,
            source_file: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolConfigDiagnostic {
    pub tool_name: String,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    StreamableHttp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_output_schemas: BTreeMap<String, Value>,
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(
        default = "default_mcp_max_output_chars",
        skip_serializing_if = "is_default_mcp_max_output_chars"
    )]
    pub max_output_chars: usize,
    #[serde(
        default = "default_mcp_refresh_interval_secs",
        skip_serializing_if = "is_default_mcp_refresh_interval_secs"
    )]
    pub refresh_interval_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
}

impl McpServerConfig {
    /// Returns whether this MCP server config references `key` via `${KEY}` or `env:KEY`.
    pub fn references_secret(&self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        self.command
            .iter()
            .chain(self.cwd.iter())
            .chain(self.url.iter())
            .chain(self.args.iter())
            .chain(self.env.values())
            .chain(self.headers.values())
            .any(|raw| value_references_secret(raw, key))
    }
}

fn value_references_secret(raw: &str, key: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.strip_prefix("env:").map(str::trim) == Some(key)
        || (raw.contains("${")
            && super::secrets::extract_env_var_names(raw)
                .iter()
                .any(|name| name == key))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct A2aPeerConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub require_approval_skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_effect_skills: Vec<String>,
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(
        default = "default_mcp_max_output_chars",
        skip_serializing_if = "is_default_mcp_max_output_chars"
    )]
    pub max_output_chars: usize,
    #[serde(
        default = "default_mcp_refresh_interval_secs",
        skip_serializing_if = "is_default_mcp_refresh_interval_secs"
    )]
    pub refresh_interval_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
}

impl A2aPeerConfig {
    /// Returns whether this A2A peer config references `key` via `${KEY}` or `env:KEY`.
    pub fn references_secret(&self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        self.auth_token
            .iter()
            .chain(self.hub_url.iter())
            .chain(self.url.iter())
            .any(|raw| value_references_secret(raw, key))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxNetworkConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
}

impl SandboxNetworkConfig {
    pub fn is_empty(&self) -> bool {
        self.allowed_hosts.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolsYamlFile {
    #[serde(default)]
    pub tools: Vec<ToolConfig>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub a2a_peers: Vec<A2aPeerConfig>,
    #[serde(default, skip_serializing_if = "SandboxNetworkConfig::is_empty")]
    pub sandbox_network: SandboxNetworkConfig,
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

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_timeout_ms() -> u64 {
    10_000
}

fn default_mcp_timeout_ms() -> u64 {
    15_000
}

fn default_mcp_max_output_chars() -> usize {
    32_000
}

fn is_default_mcp_max_output_chars(v: &usize) -> bool {
    *v == default_mcp_max_output_chars()
}

pub const DEFAULT_MCP_REFRESH_INTERVAL_SECS: u64 = 300;

fn default_mcp_refresh_interval_secs() -> u64 {
    DEFAULT_MCP_REFRESH_INTERVAL_SECS
}

fn is_default_mcp_refresh_interval_secs(v: &u64) -> bool {
    *v == DEFAULT_MCP_REFRESH_INTERVAL_SECS
}

fn default_max_output_chars() -> usize {
    8_000
}

fn scan_template_placeholders(
    text: &str,
    re: &Regex,
    order: &mut Vec<String>,
    required_map: &mut HashMap<String, bool>,
) {
    for cap in re.captures_iter(text) {
        let raw_name = cap[1].strip_prefix("input.").unwrap_or(&cap[1]);
        let name = raw_name.split('.').next().unwrap_or(raw_name).trim();
        if name.is_empty() {
            continue;
        }
        let is_required = cap.get(2).is_none();
        if let Some(prev) = required_map.get_mut(name) {
            if is_required {
                *prev = true;
            }
        } else {
            order.push(name.to_string());
            required_map.insert(name.to_string(), is_required);
        }
    }
}

fn scan_json_placeholders(
    val: &Value,
    re: &Regex,
    order: &mut Vec<String>,
    required_map: &mut HashMap<String, bool>,
) {
    match val {
        Value::String(s) => scan_template_placeholders(s, re, order, required_map),
        Value::Array(arr) => {
            for item in arr {
                scan_json_placeholders(item, re, order, required_map);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                scan_json_placeholders(v, re, order, required_map);
            }
        }
        _ => {}
    }
}

impl ToolConfig {
    /// Scan `{{name}}` / `{{name?}}` placeholders for `bash` (`args`) and `http` (`url`, `headers`, `body`).
    pub fn scan_placeholders(&self) -> Vec<(String, bool)> {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| Regex::new(r"\{\{\s*([A-Za-z0-9_.-]+)(\?)?\s*\}\}").expect("regex"));
        let mut order = Vec::new();
        let mut required_map = HashMap::new();
        match self.tool_type {
            ToolType::Bash => {
                if let Some(code) = &self.code {
                    scan_template_placeholders(code, &re, &mut order, &mut required_map);
                }
                for arg in &self.args {
                    scan_template_placeholders(arg, &re, &mut order, &mut required_map);
                }
            }
            ToolType::Http => {
                if let Some(url) = &self.url {
                    scan_template_placeholders(url, &re, &mut order, &mut required_map);
                }
                for val in self.headers.values() {
                    scan_template_placeholders(val, &re, &mut order, &mut required_map);
                }
                if let Some(body) = &self.body {
                    scan_json_placeholders(body, &re, &mut order, &mut required_map);
                }
            }
            ToolType::Ts => {}
            ToolType::Sql => {
                if let Some(query) = &self.query {
                    for p in scan_sql_bind_params(query) {
                        order.push(p.clone());
                        required_map.insert(p, true);
                    }
                }
            }
        }
        order
            .into_iter()
            .map(|name| {
                let req = required_map.get(&name).copied().unwrap_or(true);
                (name, req)
            })
            .collect()
    }

    /// Return explicit `parameters` verbatim when authored, or infer schema from placeholders / tool type.
    pub fn effective_parameters(&self) -> Value {
        if let Some(explicit) = &self.parameters {
            return explicit.clone();
        }
        if self.tool_type == ToolType::Ts {
            return json!({ "type": "object" });
        }
        let scanned = self.scan_placeholders();
        let mut props = serde_json::Map::new();
        let mut required = Vec::new();
        for (name, is_req) in scanned {
            props.insert(name.clone(), json!({ "type": "string" }));
            if is_req {
                required.push(Value::String(name));
            }
        }
        json!({
            "type": "object",
            "properties": props,
            "required": required,
            "additionalProperties": false
        })
    }
}

/// Static validation diagnostics for `config/tools.yaml` (placeholder mismatches and invalid `output_schema`).
fn json_contains_partial(val: &Value) -> bool {
    match val {
        Value::String(s) => has_partial_syntax(s),
        Value::Array(arr) => arr.iter().any(json_contains_partial),
        Value::Object(map) => map.values().any(json_contains_partial),
        _ => false,
    }
}

pub fn validate_tools_diagnostics(file: &ToolsYamlFile) -> Vec<ToolConfigDiagnostic> {
    validate_tools_diagnostics_with_connections(file, &ConnectionsYamlFile::default())
}

pub fn validate_tools_diagnostics_with_workspace(
    file: &ToolsYamlFile,
    connections_file: &ConnectionsYamlFile,
    workspace_dir: &Path,
) -> Vec<ToolConfigDiagnostic> {
    let mut diags = validate_tools_diagnostics_with_connections(file, connections_file);
    for tool in &file.tools {
        diags.extend(crate::registry::ts_modules::validate_ts_tool_imports(
            tool,
            workspace_dir,
        ));
    }
    diags
}

pub fn validate_tools_diagnostics_with_connections(
    file: &ToolsYamlFile,
    connections_file: &ConnectionsYamlFile,
) -> Vec<ToolConfigDiagnostic> {
    let mut diags = Vec::new();
    let mut seen_tools: HashMap<String, String> = HashMap::new();
    let mut seen_servers: HashMap<String, String> = HashMap::new();
    let conn_map: HashMap<&str, &ConnectionConfig> = connections_file
        .connections
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();

    for tool in &file.tools {
        let cur_file = tool
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if let Some(prev_file) = seen_tools.get(&tool.name) {
            diags.push(ToolConfigDiagnostic {
                tool_name: tool.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "DUPLICATE_TOOL_NAME".to_string(),
                message: format!(
                    "Duplicate tool `{}` defined in `{prev_file}` and `{cur_file}`",
                    tool.name
                ),
            });
        } else {
            seen_tools.insert(tool.name.clone(), cur_file);
        }

        let has_partial = match tool.tool_type {
            ToolType::Bash => {
                tool.command.as_deref().is_some_and(has_partial_syntax)
                    || tool.code.as_deref().is_some_and(has_partial_syntax)
                    || tool.cwd.as_deref().is_some_and(has_partial_syntax)
                    || tool.args.iter().any(|a| has_partial_syntax(a))
            }
            ToolType::Http => {
                tool.url.as_deref().is_some_and(has_partial_syntax)
                    || tool.headers.values().any(|v| has_partial_syntax(v))
                    || tool.body.as_ref().is_some_and(json_contains_partial)
            }
            ToolType::Ts | ToolType::Sql => false,
        };
        if has_partial {
            diags.push(ToolConfigDiagnostic {
                tool_name: tool.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "PARTIAL_NOT_ALLOWED_HERE".to_string(),
                message: "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections"
                    .to_string(),
            });
        }

        if let Some(explicit_params) = &tool.parameters {
            if matches!(tool.tool_type, ToolType::Bash | ToolType::Http | ToolType::Sql) {
                let declared = explicit_params
                    .get("properties")
                    .and_then(|v| v.as_object());
                for (name, _) in tool.scan_placeholders() {
                    let exists = declared.is_some_and(|m| m.contains_key(&name));
                    if !exists {
                        diags.push(ToolConfigDiagnostic {
                            tool_name: tool.name.clone(),
                            severity: DiagnosticSeverity::Warning,
                            code: "PLACEHOLDER_NOT_IN_PARAMETERS".to_string(),
                            message: format!(
                                "Tool `{}` placeholder `{name}` is not declared in explicit `parameters.properties`",
                                tool.name
                            ),
                        });
                    }
                }
            }
        }
        if let Some(raw_timeout) = &tool.approval_timeout {
            if let Err(err) = parse_approval_timeout(raw_timeout) {
                diags.push(ToolConfigDiagnostic {
                    tool_name: tool.name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_APPROVAL_TIMEOUT".to_string(),
                    message: format!(
                        "Tool `{}` has invalid `approval_timeout`: {err} (allowed range: 1s..=7d)",
                        tool.name
                    ),
                });
            }
            if !tool.require_approval {
                diags.push(ToolConfigDiagnostic {
                    tool_name: tool.name.clone(),
                    severity: DiagnosticSeverity::Warning,
                    code: "APPROVAL_TIMEOUT_WITHOUT_APPROVAL".to_string(),
                    message: format!(
                        "Tool `{}` sets `approval_timeout` while `require_approval` is false",
                        tool.name
                    ),
                });
            }
        }
        if let Some(out_schema) = &tool.output_schema {
            if let Err(err) = crate::config::schema_cache::cached_validator(out_schema) {
                diags.push(ToolConfigDiagnostic {
                    tool_name: tool.name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_TOOL_OUTPUT_SCHEMA".to_string(),
                    message: format!("Tool `{}` has invalid `output_schema`: {err}", tool.name),
                });
            }
        }
        if tool.tool_type == ToolType::Ts && !tool.allowed_hosts.is_empty() {
            let effective_rt = tool.runtime.unwrap_or_default();
            if effective_rt == TsRuntime::Host {
                diags.push(ToolConfigDiagnostic {
                    tool_name: tool.name.clone(),
                    severity: DiagnosticSeverity::Warning,
                    code: "ALLOWED_HOSTS_IGNORED_ON_HOST_RUNTIME".to_string(),
                    message: format!(
                        "Tool `{}` sets `allowed_hosts` on `runtime: host`; host runtime uses OS networking and ignores sandbox allowlists",
                        tool.name
                    ),
                });
            } else {
                for host in &tool.allowed_hosts {
                    if let Ok(false) =
                        is_pattern_covered_by(host, &file.sandbox_network.allowed_hosts)
                    {
                        diags.push(ToolConfigDiagnostic {
                            tool_name: tool.name.clone(),
                            severity: DiagnosticSeverity::Warning,
                            code: "SANDBOX_HOST_NOT_IN_WORKSPACE_ALLOWLIST".to_string(),
                            message: format!(
                                "Tool `{}` allows `{host}`, which is not permitted by workspace `sandbox_network.allowed_hosts` and will be blocked at runtime",
                                tool.name
                            ),
                        });
                    }
                }
            }
        }

        validate_tool_connection_diagnostics(tool, &conn_map, &mut diags);
        for bin in &tool.requires_bins {
            let trimmed = bin.trim();
            if !trimmed.is_empty() && crate::registry::ts::find_in_effective_path(trimmed).is_none() {
                diags.push(ToolConfigDiagnostic {
                    tool_name: tool.name.clone(),
                    severity: DiagnosticSeverity::Warning,
                    code: "MISSING_REQUIRED_BINARY".to_string(),
                    message: format!(
                        "Tool `{}` requires CLI binary `{trimmed}` which was not found in PATH",
                        tool.name
                    ),
                });
            }
        }
    }
    for server in &file.mcp_servers {
        let cur_file = server
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if let Some(prev_file) = seen_servers.get(&server.name) {
            diags.push(ToolConfigDiagnostic {
                tool_name: server.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "DUPLICATE_MCP_SERVER".to_string(),
                message: format!(
                    "Duplicate MCP server `{}` defined in `{prev_file}` and `{cur_file}`",
                    server.name
                ),
            });
        } else {
            seen_servers.insert(server.name.clone(), cur_file);
        }
        if server.name == "builtin" {
            diags.push(ToolConfigDiagnostic {
                tool_name: server.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "NAMESPACE_COLLISION".to_string(),
                message: "MCP server name `builtin` is reserved for built-in tools".to_string(),
            });
        }

        for (tool_key, out_schema) in &server.tool_output_schemas {
            if let Err(err) = crate::config::schema_cache::cached_validator(out_schema) {
                let qualified = if tool_key.contains('.') {
                    tool_key.clone()
                } else {
                    format!("{}.{}", server.name, tool_key)
                };
                diags.push(ToolConfigDiagnostic {
                    tool_name: qualified.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_TOOL_OUTPUT_SCHEMA".to_string(),
                    message: format!("Tool `{qualified}` has invalid `output_schema`: {err}"),
                });
            }
        }
    }

    let mut seen_a2a_peers: HashMap<String, String> = HashMap::new();
    for peer in &file.a2a_peers {
        let cur_file = peer
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if let Some(prev_file) = seen_a2a_peers.get(&peer.name) {
            diags.push(ToolConfigDiagnostic {
                tool_name: peer.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "DUPLICATE_A2A_PEER".to_string(),
                message: format!(
                    "Duplicate A2A peer name `{}` (defined in `{prev_file}` and `{cur_file}`)",
                    peer.name
                ),
            });
        } else {
            seen_a2a_peers.insert(peer.name.clone(), cur_file);
        }

        if seen_servers.contains_key(&peer.name) || conn_map.contains_key(peer.name.as_str()) {
            diags.push(ToolConfigDiagnostic {
                tool_name: peer.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "CONFLICTING_A2A_PEER_NAME".to_string(),
                message: format!(
                    "A2A peer `{}` conflicts with an existing MCP server or Connection",
                    peer.name
                ),
            });
        }

        if let Err(reason) = validate_a2a_peer_fields(peer) {
            diags.push(ToolConfigDiagnostic {
                tool_name: peer.name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "INVALID_A2A_PEER".to_string(),
                message: format!("A2A peer `{}` is invalid: {reason}", peer.name),
            });
        }
    }
    diags
}

fn validate_a2a_peer_http_url(raw: &str, field_name: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || has_secret_reference(trimmed) {
        return Ok(());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| format!("malformed `{field_name}` `{trimmed}`: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "`{field_name}` `{trimmed}` must use `http://` or `https://`"
        ));
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err(format!("`{field_name}` `{trimmed}` is missing a host"));
    }
    Ok(())
}

fn validate_a2a_peer_fields(peer: &A2aPeerConfig) -> Result<(), String> {
    if !is_valid_tool_name(&peer.name) {
        return Err("name must match [a-z0-9_.-]+".to_string());
    }
    if peer.name == "builtin" {
        return Err("name `builtin` is reserved for built-in tools".to_string());
    }
    let agent_id = peer.agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let url = peer.url.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if agent_id.is_none() && url.is_none() {
        return Err("must provide either `agent_id` or `url`".to_string());
    }
    if let Some(aid) = agent_id {
        crate::config::identity::validate_agent_id(aid)?;
    }
    if let Some(u) = url {
        validate_a2a_peer_http_url(u, "url")?;
    }
    if let Some(hub) = peer.hub_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        validate_a2a_peer_http_url(hub, "hub_url")?;
    }
    if !(1_000..=300_000).contains(&peer.timeout_ms) {
        return Err(format!(
            "`timeout_ms` ({}) must be in 1000..=300000",
            peer.timeout_ms
        ));
    }
    if peer.max_output_chars == 0 {
        return Err("`max_output_chars` must be at least 1".to_string());
    }
    Ok(())
}

fn validate_tool_connection_diagnostics(
    tool: &ToolConfig,
    conn_map: &HashMap<&str, &ConnectionConfig>,
    diags: &mut Vec<ToolConfigDiagnostic>,
) {
    let push_err = |diags: &mut Vec<ToolConfigDiagnostic>, code: &str, msg: String| {
        diags.push(ToolConfigDiagnostic {
            tool_name: tool.name.clone(),
            severity: DiagnosticSeverity::Error,
            code: code.to_string(),
            message: msg,
        });
    };

    match tool.tool_type {
        ToolType::Sql => {
            let conn_name = tool.connection.as_deref().map(str::trim).unwrap_or("");
            let query_raw = tool.query.as_deref().unwrap_or("");
            if conn_name.is_empty()
                || query_raw.trim().is_empty()
                || tool.url.is_some()
                || tool.command.is_some()
                || !tool.allowed_hosts.is_empty()
            {
                push_err(
                    diags,
                    "INVALID_TOOL_CONFIG",
                    format!(
                        "SQL tool `{}` requires `connection` and non-empty `query` and cannot set `url`, `command`, or `allowed_hosts`",
                        tool.name
                    ),
                );
            }
            if query_raw.contains("{{") {
                push_err(
                    diags,
                    "SQL_TEMPLATE_INTERPOLATION",
                    format!(
                        "SQL tool `{}` query contains `{{{{` template interpolation; use `:param` bind placeholders",
                        tool.name
                    ),
                );
            }
            if conn_name.is_empty() {
                return;
            }
            let Some(conn) = conn_map.get(conn_name).copied() else {
                push_err(
                    diags,
                    "UNKNOWN_CONNECTION",
                    format!("SQL tool `{}` references unknown connection `{conn_name}`", tool.name),
                );
                return;
            };
            if conn.kind != ConnectionKind::Sql {
                push_err(
                    diags,
                    "CONNECTION_KIND_MISMATCH",
                    format!(
                        "SQL tool `{}` requires sql connection, got `{}` for `{conn_name}`",
                        tool.name,
                        conn.kind.as_str()
                    ),
                );
                return;
            }
            if !query_raw.trim().is_empty()
                && !query_raw.contains("{{")
                && let Some(driver) = conn.driver
            {
                let allow_write = conn.access == ConnectionAccess::ReadWrite;
                if let Err(err) = validate_sql_ast(query_raw, driver, allow_write) {
                    match err {
                        SqlAstError::ParseError(msg) => {
                            push_err(
                                diags,
                                "SQL_PARSE_ERROR",
                                format!("SQL tool `{}` failed to parse: {msg}", tool.name),
                            );
                        }
                        SqlAstError::WriteOnReadConnection(msg) => {
                            push_err(
                                diags,
                                "SQL_WRITE_ON_READ_CONNECTION",
                                format!("SQL tool `{}` on read connection `{conn_name}`: {msg}", tool.name),
                            );
                        }
                    }
                }
            }
        }
        ToolType::Http => {
            let Some(raw_conn) = tool.connection.as_deref() else {
                return;
            };
            let conn_name = raw_conn.trim();
            if conn_name.is_empty() {
                push_err(
                    diags,
                    "INVALID_TOOL_CONFIG",
                    format!("HTTP tool `{}` has empty `connection` name", tool.name),
                );
                return;
            }
            if !tool.allowed_hosts.is_empty() {
                push_err(
                    diags,
                    "INVALID_TOOL_CONFIG",
                    format!(
                        "HTTP tool `{}` cannot specify both `connection` and `allowed_hosts`",
                        tool.name
                    ),
                );
            }
            let Some(conn) = conn_map.get(conn_name).copied() else {
                push_err(
                    diags,
                    "UNKNOWN_CONNECTION",
                    format!("HTTP tool `{}` references unknown connection `{conn_name}`", tool.name),
                );
                return;
            };
            if conn.kind != ConnectionKind::Http {
                push_err(
                    diags,
                    "CONNECTION_KIND_MISMATCH",
                    format!(
                        "HTTP tool `{}` requires http connection, got `{}` for `{conn_name}`",
                        tool.name,
                        conn.kind.as_str()
                    ),
                );
                return;
            }
            let effective_method = tool
                .method
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("GET");
            if !effective_method.contains("{{") {
                let upper = effective_method.to_ascii_uppercase();
                let allowed = conn.effective_allowed_methods();
                if !allowed.iter().any(|m| m == &upper) {
                    push_err(
                        diags,
                        "INVALID_TOOL_CONFIG",
                        format!(
                            "HTTP tool `{}` method `{upper}` is not allowed by connection `{conn_name}` (allowed: {})",
                            tool.name,
                            allowed.join(", ")
                        ),
                    );
                }
            }
            if let (Some(raw_url), Some(base)) = (tool.url.as_deref(), conn.base_url.as_deref())
                && !raw_url.contains("{{")
                && !has_secret_reference(base)
                && let (Ok(abs), Ok(base_url)) = (
                    reqwest::Url::parse(raw_url.trim()),
                    reqwest::Url::parse(base.trim()),
                )
                && (abs.host_str() != base_url.host_str()
                    || abs.port_or_known_default() != base_url.port_or_known_default())
            {
                push_err(
                    diags,
                    "INVALID_TOOL_CONFIG",
                    format!(
                        "HTTP tool `{}` absolute url `{raw_url}` host does not match connection `{conn_name}` base_url `{base}`",
                        tool.name
                    ),
                );
            }
        }
        ToolType::Ts => {
            if tool.connections.is_empty() {
                return;
            }
            for conn_name in &tool.connections {
                match conn_map.get(conn_name.as_str()).copied() {
                    None => push_err(
                        diags,
                        "UNKNOWN_CONNECTION",
                        format!(
                            "TypeScript tool `{}` references unknown connection `{conn_name}`",
                            tool.name
                        ),
                    ),
                    Some(conn)
                        if conn.access == ConnectionAccess::ReadWrite && !tool.require_approval =>
                    {
                        diags.push(ToolConfigDiagnostic {
                            tool_name: tool.name.clone(),
                            severity: DiagnosticSeverity::Warning,
                            code: "WRITE_CONNECTION_WITHOUT_APPROVAL".to_string(),
                            message: format!(
                                "TypeScript tool `{}` binds read_write connection `{conn_name}` with require_approval: false",
                                tool.name
                            ),
                        });
                    }
                    Some(_) => {}
                }
            }
        }
        ToolType::Bash => {}
    }
    if tool.tool_type != ToolType::Ts && !tool.connections.is_empty() {
        push_err(
            diags,
            "INVALID_TOOL_CONFIG",
            format!(
                "Tool `{}` of type `{}` cannot declare `connections`; only `type: ts` supports `connections`",
                tool.name,
                match tool.tool_type {
                    ToolType::Bash => "bash",
                    ToolType::Http => "http",
                    ToolType::Sql => "sql",
                    ToolType::Ts => "ts",
                }
            ),
        );
    }
}

pub fn parse_tools_yaml(raw: &str, source_name: &str) -> Result<ToolsYamlFile, ToolsConfigError> {
    if raw.trim().is_empty() {
        return Ok(ToolsYamlFile::default());
    }
    let parsed: ToolsYamlFile = crate::config::yaml_util::from_yaml_str(raw)
        .map_err(|e| ToolsConfigError::Yaml(source_name.to_string(), e))?;
    validate_tools_file(&parsed)?;
    Ok(parsed)
}

pub fn serialize_tools_yaml(file: &ToolsYamlFile) -> Result<String, ToolsConfigError> {
    let mut clean = file.clone();
    for t in &mut clean.tools {
        t.source_file = None;
    }
    for s in &mut clean.mcp_servers {
        s.source_file = None;
    }
    for p in &mut clean.a2a_peers {
        p.source_file = None;
    }
    validate_tools_file(&clean)?;
    crate::config::yaml_util::to_yaml_string(&clean)
        .map_err(|e| ToolsConfigError::Yaml("config/tools.yaml".to_string(), e))
}

pub fn validate_rel_tool_config_path(rel_path: &str) -> Result<String, ToolsConfigError> {
    let trimmed = rel_path.trim().replace('\\', "/");
    if trimmed == "config/tools.yaml" {
        return Ok(trimmed);
    }
    if let Some(rest) = trimmed.strip_prefix("config/tools/") {
        if !rest.is_empty()
            && !rest.contains('/')
            && !rest.contains("..")
            && !rest.contains('\0')
            && rest.ends_with(".yaml")
            && rest != ".yaml"
        {
            return Ok(trimmed);
        }
    }
    Err(ToolsConfigError::Validation(format!(
        "invalid tools config path `{rel_path}`; expected `config/tools.yaml` or `config/tools/<name>.yaml`"
    )))
}

pub fn list_tool_config_files(workspace_dir: &Path) -> Result<Vec<String>, ToolsConfigError> {
    let mut files = vec!["config/tools.yaml".to_string()];
    let sub_dir = workspace_dir.join("config").join("tools");
    if sub_dir.is_dir() {
        let mut extras = Vec::new();
        let entries = std::fs::read_dir(&sub_dir)
            .map_err(|e| ToolsConfigError::Io(sub_dir.display().to_string(), e.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    extras.push(format!("config/tools/{name}"));
                }
            }
        }
        extras.sort();
        files.extend(extras);
    }
    Ok(files)
}

pub fn read_single_tools_file(workspace_dir: &Path, rel_path: &str) -> Result<String, ToolsConfigError> {
    let rel = validate_rel_tool_config_path(rel_path)?;
    let full = workspace_dir.join(&rel);
    if !full.exists() {
        return Ok(String::new());
    }
    std::fs::read_to_string(&full)
        .map_err(|e| ToolsConfigError::Io(full.display().to_string(), e.to_string()))
}

pub fn load_single_tools_file(
    workspace_dir: &Path,
    rel_path: &str,
) -> Result<ToolsYamlFile, ToolsConfigError> {
    let rel = validate_rel_tool_config_path(rel_path)?;
    let full = workspace_dir.join(&rel);
    if !full.exists() {
        return Ok(ToolsYamlFile::default());
    }
    let raw = std::fs::read_to_string(&full)
        .map_err(|e| ToolsConfigError::Io(full.display().to_string(), e.to_string()))?;
    let mut parsed = parse_tools_yaml(&raw, &rel)?;
    for t in &mut parsed.tools {
        t.source_file = Some(rel.clone());
    }
    for s in &mut parsed.mcp_servers {
        s.source_file = Some(rel.clone());
    }
    for p in &mut parsed.a2a_peers {
        p.source_file = Some(rel.clone());
    }
    Ok(parsed)
}

pub fn write_single_tools_file(
    workspace_dir: &Path,
    rel_path: &str,
    raw_yaml: &str,
) -> Result<(), ToolsConfigError> {
    let rel = validate_rel_tool_config_path(rel_path)?;
    let full = workspace_dir.join(&rel);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ToolsConfigError::Io(parent.display().to_string(), e.to_string()))?;
    }
    std::fs::write(&full, raw_yaml)
        .map_err(|e| ToolsConfigError::Io(full.display().to_string(), e.to_string()))
}

pub fn load_tools_file(workspace_dir: &Path) -> Result<ToolsYamlFile, ToolsConfigError> {
    let mut candidate_files = Vec::new();
    let main_path = workspace_dir.join("config").join("tools.yaml");
    if main_path.exists() {
        candidate_files.push("config/tools.yaml".to_string());
    }
    let sub_dir = workspace_dir.join("config").join("tools");
    if sub_dir.is_dir() {
        let mut extras = Vec::new();
        let entries = std::fs::read_dir(&sub_dir)
            .map_err(|e| ToolsConfigError::Io(sub_dir.display().to_string(), e.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    extras.push(format!("config/tools/{name}"));
                }
            }
        }
        extras.sort();
        candidate_files.extend(extras);
    }

    let mut merged = ToolsYamlFile::default();
    for rel in candidate_files {
        let part = load_single_tools_file(workspace_dir, &rel)?;
        merged.tools.extend(part.tools);
        merged.mcp_servers.extend(part.mcp_servers);
        merged.a2a_peers.extend(part.a2a_peers);
        for host in part.sandbox_network.allowed_hosts {
            if !merged.sandbox_network.allowed_hosts.contains(&host) {
                merged.sandbox_network.allowed_hosts.push(host);
            }
        }
    }
    Ok(merged)
}

/// Loads tools and MCP servers for `workspace_dir`, inheriting from `<marklet_home>/config/tools.yaml`
/// and `<marklet_home>/config/tools/*.yaml` when `marklet_home` is provided.
///
/// Relative `script` and `cwd` entries on global tools/servers are resolved against `marklet_home`,
/// and workspace definitions override global entries with the same name.
pub fn load_tools_for_workspace(
    marklet_home: Option<&Path>,
    workspace_dir: &Path,
) -> Result<ToolsYamlFile, ToolsConfigError> {
    let local = load_tools_file(workspace_dir)?;
    let Some(home) = marklet_home else {
        return Ok(local);
    };
    let same_dir = match (home.canonicalize(), workspace_dir.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => home == workspace_dir,
    };
    if same_dir
        || (!home.join("config").join("tools.yaml").exists()
            && !home.join("config").join("tools").is_dir())
    {
        return Ok(local);
    }

    let mut global = load_tools_file(home)?;
    for tool in &mut global.tools {
        if let Some(script) = tool.script.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !Path::new(script).is_absolute()
        {
            tool.script = Some(home.join(script).to_string_lossy().to_string());
        }
        if let Some(cwd) = tool.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !Path::new(cwd).is_absolute()
        {
            tool.cwd = Some(home.join(cwd).to_string_lossy().to_string());
        }
        let src = tool.source_file.as_deref().unwrap_or("config/tools.yaml");
        tool.source_file = Some(format!("global:{src}"));
    }
    for srv in &mut global.mcp_servers {
        if let Some(cwd) = srv.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !Path::new(cwd).is_absolute()
        {
            srv.cwd = Some(home.join(cwd).to_string_lossy().to_string());
        }
        let src = srv.source_file.as_deref().unwrap_or("config/tools.yaml");
        srv.source_file = Some(format!("global:{src}"));
    }
    for peer in &mut global.a2a_peers {
        let src = peer.source_file.as_deref().unwrap_or("config/tools.yaml");
        peer.source_file = Some(format!("global:{src}"));
    }

    let mut merged = global;
    for tool in local.tools {
        if let Some(pos) = merged.tools.iter().position(|t| t.name == tool.name) {
            merged.tools[pos] = tool;
        } else {
            merged.tools.push(tool);
        }
    }
    for srv in local.mcp_servers {
        if let Some(pos) = merged.mcp_servers.iter().position(|s| s.name == srv.name) {
            merged.mcp_servers[pos] = srv;
        } else {
            merged.mcp_servers.push(srv);
        }
    }
    for peer in local.a2a_peers {
        if let Some(pos) = merged.a2a_peers.iter().position(|p| p.name == peer.name) {
            merged.a2a_peers[pos] = peer;
        } else {
            merged.a2a_peers.push(peer);
        }
    }
    for host in local.sandbox_network.allowed_hosts {
        if !merged.sandbox_network.allowed_hosts.contains(&host) {
            merged.sandbox_network.allowed_hosts.push(host);
        }
    }
    Ok(merged)
}

pub fn is_unapproved_host_side_effect_tool(tool: &ToolConfig) -> bool {
    tool.side_effect
        && !tool.require_approval
        && matches!(
            (tool.tool_type, tool.runtime.unwrap_or_default()),
            (ToolType::Bash, _) | (ToolType::Ts, TsRuntime::Host)
        )
}

pub fn unapproved_host_side_effect_names(file: &ToolsYamlFile) -> HashSet<String> {
    file.tools
        .iter()
        .filter(|t| is_unapproved_host_side_effect_tool(t))
        .map(|t| t.name.clone())
        .collect()
}

pub fn validate_tools_file(file: &ToolsYamlFile) -> Result<(), ToolsConfigError> {
    for pattern in &file.sandbox_network.allowed_hosts {
        parse_host_pattern(pattern).map_err(|err| {
            ToolsConfigError::Validation(format!(
                "invalid `sandbox_network.allowed_hosts` entry `{pattern}`: {err}"
            ))
        })?;
    }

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
        if !tool.allowed_hosts.is_empty() {
            let allow_conn_http_diag =
                tool.tool_type == ToolType::Http && tool.connection.is_some();
            if tool.tool_type != ToolType::Ts && !allow_conn_http_diag {
                return Err(ToolsConfigError::Validation(format!(
                    "tool `{}` can only configure `allowed_hosts` when `type: ts`",
                    tool.name
                )));
            }
            for pattern in &tool.allowed_hosts {
                parse_host_pattern(pattern).map_err(|err| {
                    ToolsConfigError::Validation(format!(
                        "ts tool `{}` has invalid `allowed_hosts` entry `{pattern}`: {err}",
                        tool.name
                    ))
                })?;
            }
        }
        if (tool.pagination.is_some() || tool.poll.is_some()) && tool.tool_type != ToolType::Http {
            return Err(ToolsConfigError::Validation(format!(
                "tool `{}` can only configure `pagination` or `poll` when `type: http`",
                tool.name
            )));
        }
        if tool.pagination.is_some() && tool.poll.is_some() {
            return Err(ToolsConfigError::Validation(format!(
                "http tool `{}` cannot combine `pagination` and `poll`",
                tool.name
            )));
        }
        if let Some(pag) = &tool.pagination {
            if pag.max_pages == 0 || pag.max_pages > 100 {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `pagination.max_pages` must be between 1 and 100 (got {})",
                    tool.name, pag.max_pages
                )));
            }
            if pag.per_page == Some(0) {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `pagination.per_page` must be at least 1",
                    tool.name
                )));
            }
            if pag.limit == Some(0) {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `pagination.limit` must be at least 1",
                    tool.name
                )));
            }
            if pag.strategy == HttpPaginationStrategy::Cursor
                && pag
                    .next_cursor_path
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
            {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` with `pagination.strategy: cursor` requires `next_cursor_path`",
                    tool.name
                )));
            }
        }
        if let Some(poll) = &tool.poll {
            if poll.until_path.trim().is_empty() {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `poll.until_path` cannot be empty",
                    tool.name
                )));
            }
            if poll.equals.is_none() && poll.in_values.is_empty() {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `poll` must specify `equals` or `in_values`",
                    tool.name
                )));
            }
            if poll.interval_ms < 50 || poll.interval_ms > 60_000 {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `poll.interval_ms` must be between 50 and 60000 (got {})",
                    tool.name, poll.interval_ms
                )));
            }
            if poll.max_attempts == 0 || poll.max_attempts > 120 {
                return Err(ToolsConfigError::Validation(format!(
                    "http tool `{}` `poll.max_attempts` must be between 1 and 120 (got {})",
                    tool.name, poll.max_attempts
                )));
            }
        }
        if !tool.requires_bins.is_empty() {
            let supports_bins = tool.tool_type == ToolType::Bash
                || (tool.tool_type == ToolType::Ts
                    && tool.runtime.unwrap_or_default() == TsRuntime::Host);
            if !supports_bins {
                return Err(ToolsConfigError::Validation(format!(
                    "tool `{}` can only configure `requires_bins` when `type: bash` or `type: ts` with `runtime: host`",
                    tool.name
                )));
            }
            for bin in &tool.requires_bins {
                let trimmed = bin.trim();
                if trimmed.is_empty()
                    || trimmed.chars().any(|c| c.is_whitespace())
                    || trimmed.contains('/')
                    || trimmed.contains('\\')
                {
                    return Err(ToolsConfigError::Validation(format!(
                        "tool `{}` has invalid `requires_bins` entry `{bin}` (expected bare binary name without path or whitespace)",
                        tool.name
                    )));
                }
            }
        }
        match tool.tool_type {
            ToolType::Bash => {
                let has_cmd = !tool.command.as_deref().unwrap_or("").trim().is_empty();
                let has_code = !tool.code.as_deref().unwrap_or("").trim().is_empty();
                if !has_cmd && !has_code {
                    return Err(ToolsConfigError::Validation(format!(
                        "bash tool `{}` requires `command` or `code`",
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
            ToolType::Sql => {}
            ToolType::Ts => {
                let has_script = !tool.script.as_deref().unwrap_or("").trim().is_empty();
                let has_code = !tool.code.as_deref().unwrap_or("").trim().is_empty();
                if has_script == has_code {
                    return Err(ToolsConfigError::Validation(format!(
                        "ts tool `{}` must specify either `script` or `code` (mutually exclusive)",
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
        if let Some(params) = &tool.parameters {
            crate::config::schema_cache::cached_validator(params).map_err(|e| {
                ToolsConfigError::Validation(format!(
                    "invalid JSON schema in tool `{}`: {}",
                    tool.name, e
                ))
            })?;
        }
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

    let mut seen_a2a = HashSet::new();
    for peer in &file.a2a_peers {
        validate_a2a_peer_fields(peer).map_err(|reason| {
            ToolsConfigError::Validation(format!("A2A peer `{}` is invalid: {reason}", peer.name))
        })?;
        if !seen_a2a.insert(peer.name.clone()) {
            return Err(ToolsConfigError::Validation(format!(
                "duplicate a2a peer `{}`",
                peer.name
            )));
        }
        if seen_servers.contains(&peer.name) {
            return Err(ToolsConfigError::Validation(format!(
                "A2A peer `{}` conflicts with an existing MCP server",
                peer.name
            )));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_tool_supports_inline_code_with_optional_shell_and_infers_placeholders() {
        let yaml_no_cmd = r#"
tools:
  - name: inline_pull
    type: bash
    description: Run inline script
    code: |
      echo "prefix={{prefix?}}"
      echo "dir=$1"
    args:
      - "{{dir}}"
"#;
        let parsed =
            parse_tools_yaml(yaml_no_cmd, "config/tools.yaml").expect("bash with inline code should parse");
        assert_eq!(parsed.tools.len(), 1);
        let t = &parsed.tools[0];
        assert!(t.command.is_none());
        assert!(t.code.as_deref().unwrap_or("").contains("echo"));
        assert_eq!(
            t.scan_placeholders(),
            vec![
                ("prefix".to_string(), false),
                ("dir".to_string(), true),
            ]
        );
        let schema = t.effective_parameters();
        assert_eq!(schema["required"], json!(["dir"]));
        assert!(schema["properties"]["prefix"].is_object());
        assert!(schema["properties"]["dir"].is_object());

        let yaml_with_shell = r#"
tools:
  - name: inline_bash
    type: bash
    description: Run with explicit shell
    command: /bin/sh
    code: "echo hello"
"#;
        let parsed_shell = parse_tools_yaml(yaml_with_shell, "config/tools.yaml")
            .expect("bash with shell + code should parse");
        assert_eq!(parsed_shell.tools[0].command.as_deref(), Some("/bin/sh"));

        let yaml_empty = r#"
tools:
  - name: missing_both
    type: bash
    description: Empty bash tool
"#;
        let err = parse_tools_yaml(yaml_empty, "config/tools.yaml")
            .expect_err("bash without command or code must fail");
        assert!(
            err.to_string().contains("requires `command` or `code`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn global_tools_inherit_rewrite_paths_and_allow_workspace_override() {
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws = home.join("workspaces/demo");
        std::fs::create_dir_all(home.join("config/tools")).unwrap();
        std::fs::create_dir_all(home.join("scripts")).unwrap();
        std::fs::create_dir_all(ws.join("config")).unwrap();
        std::fs::create_dir_all(ws.join("scripts")).unwrap();

        std::fs::write(
            home.join("config/tools.yaml"),
            r#"sandbox_network:
  allowed_hosts: ["api.global.example"]
tools:
  - name: shared_helper
    type: ts
    runtime: sandbox
    description: Global helper
    script: ./scripts/shared.ts
  - name: overridable
    type: bash
    description: Global bash
    command: echo
    args: ["global"]
"#,
        )
        .unwrap();
        std::fs::write(
            home.join("config/tools/extra.yaml"),
            r#"tools:
  - name: split_global
    type: bash
    description: Global split tool
    command: echo
    args: ["split"]
    cwd: ./scripts
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("config/tools.yaml"),
            r#"sandbox_network:
  allowed_hosts: ["api.local.example", "api.global.example"]
tools:
  - name: overridable
    type: bash
    description: Workspace override
    command: echo
    args: ["local"]
"#,
        )
        .unwrap();

        let loaded = load_tools_for_workspace(Some(&home), &ws).unwrap();
        validate_tools_file(&loaded).expect("merged tools should validate without duplicates");

        let names: Vec<&str> = loaded.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["shared_helper", "overridable", "split_global"]);

        let shared = loaded.tools.iter().find(|t| t.name == "shared_helper").unwrap();
        assert_eq!(
            shared.script.as_deref(),
            Some(home.join("./scripts/shared.ts").to_string_lossy().as_ref())
        );
        assert_eq!(shared.source_file.as_deref(), Some("global:config/tools.yaml"));

        let split = loaded.tools.iter().find(|t| t.name == "split_global").unwrap();
        assert_eq!(
            split.cwd.as_deref(),
            Some(home.join("./scripts").to_string_lossy().as_ref())
        );
        assert_eq!(
            split.source_file.as_deref(),
            Some("global:config/tools/extra.yaml")
        );

        let over = loaded.tools.iter().find(|t| t.name == "overridable").unwrap();
        assert_eq!(over.description, "Workspace override");
        assert_eq!(over.args, vec!["local"]);
        assert_eq!(over.source_file.as_deref(), Some("config/tools.yaml"));

        assert_eq!(
            loaded.sandbox_network.allowed_hosts,
            vec!["api.global.example", "api.local.example"]
        );
    }

    #[test]
    fn side_effect_yaml_round_trip_decoupled_from_approval() {
        let yaml = r#"tools:
  - name: unattended_coder
    type: bash
    description: Edits git worktree without pausing
    command: echo
    args: ["ok"]
    require_approval: false
    side_effect: true
  - name: readonly_probe
    type: ts
    runtime: host
    description: Read-only host check
    code: "export default async () => 1;"
"#;
        let parsed = parse_tools_yaml(yaml, "config/tools.yaml").unwrap();
        assert_eq!(parsed.tools.len(), 2);
        assert!(!parsed.tools[0].require_approval);
        assert!(parsed.tools[0].side_effect);
        assert!(!parsed.tools[1].require_approval);
        assert!(!parsed.tools[1].side_effect);

        let dumped = serialize_tools_yaml(&parsed).unwrap();
        assert!(dumped.contains("side_effect: true"), "{dumped}");
        // Default false should be omitted by skip_serializing_if
        assert_eq!(dumped.matches("side_effect:").count(), 1, "{dumped}");

        let reparsed = parse_tools_yaml(&dumped, "config/tools.yaml").unwrap();
        assert!(reparsed.tools[0].side_effect);
        assert!(!reparsed.tools[0].require_approval);
        assert!(!reparsed.tools[1].side_effect);
    }
}
