use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::workflow::DiagnosticSeverity;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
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
pub fn validate_tools_diagnostics(file: &ToolsYamlFile) -> Vec<ToolConfigDiagnostic> {
    let mut diags = Vec::new();
    for tool in &file.tools {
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
    }
    for server in &file.mcp_servers {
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
