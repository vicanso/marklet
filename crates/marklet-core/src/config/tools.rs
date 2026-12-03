use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::template::has_partial_syntax;
use super::workflow::DiagnosticSeverity;
use crate::registry::ts_http::{is_pattern_covered_by, parse_host_pattern};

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
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_output_schemas: BTreeMap<String, Value>,
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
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

fn default_timeout_ms() -> u64 {
    10_000
}

fn default_mcp_timeout_ms() -> u64 {
    15_000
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
        let re = Regex::new(r"\{\{\s*([A-Za-z0-9_.-]+)(\?)?\s*\}\}").expect("regex");
        let mut order = Vec::new();
        let mut required_map = HashMap::new();
        match self.tool_type {
            ToolType::Bash => {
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
    let mut diags = Vec::new();
    let mut seen_tools: HashMap<String, String> = HashMap::new();
    let mut seen_servers: HashMap<String, String> = HashMap::new();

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
                    || tool.cwd.as_deref().is_some_and(has_partial_syntax)
                    || tool.args.iter().any(|a| has_partial_syntax(a))
            }
            ToolType::Http => {
                tool.url.as_deref().is_some_and(has_partial_syntax)
                    || tool.headers.values().any(|v| has_partial_syntax(v))
                    || tool.body.as_ref().is_some_and(json_contains_partial)
            }
            ToolType::Ts => false,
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
            if matches!(tool.tool_type, ToolType::Bash | ToolType::Http) {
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
        if let Some(out_schema) = &tool.output_schema {
            if let Err(err) = jsonschema::validator_for(out_schema) {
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

        for (tool_key, out_schema) in &server.tool_output_schemas {
            if let Err(err) = jsonschema::validator_for(out_schema) {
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
    diags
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
    let mut clean = file.clone();
    for t in &mut clean.tools {
        t.source_file = None;
    }
    for s in &mut clean.mcp_servers {
        s.source_file = None;
    }
    validate_tools_file(&clean)?;
    serde_yaml::to_string(&clean)
        .map_err(|e| ToolsConfigError::Yaml("config/tools.yaml".to_string(), e.to_string()))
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
        for host in part.sandbox_network.allowed_hosts {
            if !merged.sandbox_network.allowed_hosts.contains(&host) {
                merged.sandbox_network.allowed_hosts.push(host);
            }
        }
    }
    Ok(merged)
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
            if tool.tool_type != ToolType::Ts {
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
            jsonschema::validator_for(params).map_err(|e| {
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
    Ok(())
}

fn is_valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.' || c == '-')
}
