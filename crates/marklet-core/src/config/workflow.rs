use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schedule::{parse_schedule, NormalizedSchedule, WorkflowScheduleInput};
use super::template::extract_input_fields_from_str;

pub const END_TARGET_ID: &str = "__end__";
pub const BRANCH_EMPTY_CASE: &str = "__empty__";
pub const BRANCH_NON_EMPTY_CASE: &str = "__non_empty__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepType {
    Tool,
    Llm,
    Branch,
    Workflow,
    End,
}

impl StepType {
    pub fn as_str(&self) -> &'static str {
        match self {
            StepType::Tool => "tool",
            StepType::Llm => "llm",
            StepType::Branch => "branch",
            StepType::Workflow => "workflow",
            StepType::End => "end",
        }
    }
}

fn default_retry_backoff() -> String {
    "1s".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetryPolicy {
    pub max_attempts: i64,
    pub backoff: String,
}

impl RetryPolicy {
    pub fn backoff_ms(&self) -> Result<u64, String> {
        parse_duration_ms(&self.backoff, 0, 3_600_000).map(|(_, ms)| ms)
    }
}

impl<'de> Deserialize<'de> for RetryPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RetryRepr {
            Count(i64),
            Full {
                #[serde(default)]
                max_attempts: Option<i64>,
                #[serde(default)]
                backoff: Option<String>,
            },
        }

        match RetryRepr::deserialize(deserializer)? {
            RetryRepr::Count(n) => Ok(RetryPolicy {
                max_attempts: n,
                backoff: default_retry_backoff(),
            }),
            RetryRepr::Full {
                max_attempts,
                backoff,
            } => Ok(RetryPolicy {
                max_attempts: max_attempts.unwrap_or(0),
                backoff: backoff.unwrap_or_else(default_retry_backoff),
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepDefinition {
    pub id: String,
    #[serde(rename = "type")]
    pub step_type: StepType,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default)]
    pub workflow_on: Option<String>,
    #[serde(default)]
    pub workflow_cases: BTreeMap<String, String>,
    #[serde(default)]
    pub foreach: Option<String>,
    #[serde(default)]
    pub item_var: Option<String>,
    #[serde(default)]
    pub checkpoint_key: Option<String>,
    #[serde(default)]
    pub retry: Option<RetryPolicy>,
    #[serde(default)]
    pub timeout: Option<String>,
    #[serde(default)]
    pub on_error: Option<String>,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub parallel: Option<String>,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub cases: BTreeMap<String, String>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub max_visits: Option<usize>,
    #[serde(default)]
    pub on_limit: Option<String>,
    #[serde(default)]
    pub set_state: BTreeMap<String, Value>,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub append_context: bool,
    #[serde(default)]
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowFrontmatter {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub model: String,
    #[serde(default = "default_max_tool_steps")]
    pub max_tool_steps: usize,
    #[serde(default = "default_max_workflow_steps")]
    pub max_workflow_steps: usize,
    #[serde(default = "default_max_depth")]
    pub max_depth: usize,
    #[serde(default = "default_max_context_chars")]
    pub max_context_chars: usize,
    #[serde(default)]
    pub timeout: Option<String>,
    #[serde(default)]
    pub schedule: Option<WorkflowScheduleInput>,
    #[serde(default)]
    pub token_budget: Option<WorkflowTokenBudgetInput>,
    #[serde(default)]
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub steps: Vec<StepDefinition>,
}

fn default_token_budget_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowTokenBudgetInput {
    #[serde(default = "default_token_budget_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub max_run_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedTokenBudget {
    pub enabled: bool,
    pub window: String,
    pub window_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_run_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBudgetStatus {
    pub enabled: bool,
    pub window: String,
    pub window_secs: u64,
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_run_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utilization_pct: Option<u8>,
    pub exceeded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

/// Parses and validates workflow `token_budget` window and token caps.
pub fn parse_token_budget(spec: &WorkflowTokenBudgetInput) -> Result<NormalizedTokenBudget, String> {
    if matches!(spec.max_tokens, Some(0)) {
        return Err("token_budget.max_tokens must be greater than 0".to_string());
    }
    if matches!(spec.max_run_tokens, Some(0)) {
        return Err("token_budget.max_run_tokens must be greater than 0".to_string());
    }
    if spec.max_tokens.is_none() && spec.max_run_tokens.is_none() {
        return Err("token_budget must specify max_tokens and/or max_run_tokens".to_string());
    }

    let raw_window = spec
        .window
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("1h");
    let lower = raw_window.to_ascii_lowercase();
    let (num_str, mult) = if let Some(s) = lower.strip_suffix('s') {
        (s.trim(), 1u64)
    } else if let Some(s) = lower.strip_suffix('m') {
        (s.trim(), 60u64)
    } else if let Some(s) = lower.strip_suffix('h') {
        (s.trim(), 3600u64)
    } else if let Some(s) = lower.strip_suffix('d') {
        (s.trim(), 86_400u64)
    } else {
        return Err(format!(
            "invalid token_budget.window `{raw_window}` (expected `<N>s`, `<N>m`, `<N>h`, or `<N>d`)"
        ));
    };

    let val = num_str.parse::<u64>().map_err(|_| {
        format!("invalid token_budget.window `{raw_window}` (expected positive integer duration)")
    })?;
    let window_secs = val
        .checked_mul(mult)
        .ok_or_else(|| format!("token_budget.window `{raw_window}` overflows"))?;

    if window_secs < 60 {
        return Err(format!(
            "token_budget.window `{raw_window}` is too short (minimum is 1m / 60s)"
        ));
    }
    if window_secs > 365 * 86_400 {
        return Err(format!(
            "token_budget.window `{raw_window}` exceeds maximum allowed 365d"
        ));
    }

    Ok(NormalizedTokenBudget {
        enabled: spec.enabled,
        window: raw_window.to_string(),
        window_secs,
        max_tokens: spec.max_tokens,
        max_run_tokens: spec.max_run_tokens,
    })
}

/// Parses a duration string (`<N>ms`, `<N>s`, `<N>m`, `<N>h`) and enforces `[min_ms, max_ms]`.
pub fn parse_duration_ms(raw: &str, min_ms: u64, max_ms: u64) -> Result<(String, u64), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("duration cannot be empty".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let (num_str, mult) = if let Some(s) = lower.strip_suffix("ms") {
        (s.trim(), 1u64)
    } else if let Some(s) = lower.strip_suffix('s') {
        (s.trim(), 1_000u64)
    } else if let Some(s) = lower.strip_suffix('m') {
        (s.trim(), 60_000u64)
    } else if let Some(s) = lower.strip_suffix('h') {
        (s.trim(), 3_600_000u64)
    } else {
        return Err(format!(
            "invalid duration `{trimmed}` (expected `<N>ms`, `<N>s`, `<N>m`, or `<N>h`)"
        ));
    };

    let val = num_str.parse::<u64>().map_err(|_| {
        format!("invalid duration `{trimmed}` (expected non-negative integer duration)")
    })?;
    let ms = val
        .checked_mul(mult)
        .ok_or_else(|| format!("duration `{trimmed}` overflows"))?;
    if ms < min_ms {
        return Err(format!(
            "duration `{trimmed}` is too short (minimum is {}ms)",
            min_ms
        ));
    }
    if ms > max_ms {
        return Err(format!(
            "duration `{trimmed}` exceeds maximum allowed {}ms",
            max_ms
        ));
    }
    Ok((lower, ms))
}

/// Parses and validates a step-level attempt timeout (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, min 100ms, max 24h).
pub fn parse_step_timeout(raw: &str) -> Result<(String, u64), String> {
    parse_duration_ms(raw, 100, 86_400_000)
}

/// Parses and validates a workflow-level total run timeout (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, min 10s, max 24h).
pub fn parse_workflow_timeout(raw: &str) -> Result<(String, u64), String> {
    let (norm, ms) = parse_duration_ms(raw, 10_000, 86_400_000)?;
    Ok((norm, ms / 1000))
}

fn default_max_tool_steps() -> usize {
    5
}

fn default_max_workflow_steps() -> usize {
    50
}

fn default_max_depth() -> usize {
    6
}

fn default_max_context_chars() -> usize {
    32_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptSection {
    pub step_id: String,
    pub line: u32,
    pub template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedWorkflow {
    pub name: String,
    pub description: Option<String>,
    pub model: String,
    pub max_tool_steps: usize,
    pub max_workflow_steps: usize,
    #[serde(default = "default_max_depth")]
    pub max_depth: usize,
    #[serde(default = "default_max_context_chars")]
    pub max_context_chars: usize,
    #[serde(default)]
    pub timeout: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub timeout_error: Option<String>,
    #[serde(default)]
    pub schedule: Option<NormalizedSchedule>,
    #[serde(default)]
    pub schedule_error: Option<String>,
    #[serde(default)]
    pub token_budget: Option<NormalizedTokenBudget>,
    #[serde(default)]
    pub token_budget_error: Option<String>,
    pub input_schema: Option<Value>,
    pub steps: Vec<StepDefinition>,
    pub prompts: BTreeMap<String, PromptSection>,
    pub raw_markdown: String,
    pub frontmatter_end_line: u32,
    pub step_lines: HashMap<String, u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDiagnostic {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferredInputField {
    pub name: String,
    pub title: String,
    pub field_type: String,
    pub required: bool,
    pub description: Option<String>,
    pub default_value: Option<Value>,
    pub enum_values: Vec<String>,
}

pub fn parse_workflow_markdown(raw: &str) -> Result<ParsedWorkflow, Vec<WorkflowDiagnostic>> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        return Err(vec![WorkflowDiagnostic {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: lines.first().map(|l| l.len() as u32).unwrap_or(1),
            severity: DiagnosticSeverity::Error,
            code: "MISSING_FRONTMATTER".to_string(),
            message: "Workflow Markdown must start with YAML frontmatter `---` on line 1".to_string(),
        }]);
    }

    let mut close_idx = None;
    for (idx, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            close_idx = Some(idx);
            break;
        }
    }

    let Some(fm_end_idx) = close_idx else {
        return Err(vec![WorkflowDiagnostic {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: 3,
            severity: DiagnosticSeverity::Error,
            code: "UNCLOSED_FRONTMATTER".to_string(),
            message: "YAML frontmatter starting on line 1 is missing closing `---`".to_string(),
        }]);
    };

    let yaml_str = lines[1..fm_end_idx].join("\n");
    let fm: WorkflowFrontmatter = match serde_yaml::from_str(&yaml_str) {
        Ok(parsed) => parsed,
        Err(err) => {
            let err_line = err
                .location()
                .map(|loc| loc.line() as u32)
                .unwrap_or(1);
            let err_col = err
                .location()
                .map(|loc| loc.column().saturating_sub(1) as u32)
                .unwrap_or(0);
            return Err(vec![WorkflowDiagnostic {
                line: err_line,
                column: err_col,
                end_line: err_line,
                end_column: err_col + 12,
                severity: DiagnosticSeverity::Error,
                code: "INVALID_YAML_FRONTMATTER".to_string(),
                message: format!("Invalid YAML frontmatter: {err}"),
            }]);
        }
    };

    let mut step_lines = HashMap::new();
    let step_id_re = Regex::new(r#"^\s*-\s*id:\s*["']?([A-Za-z0-9_.-]+)["']?"#).expect("regex");
    for (idx, line) in lines[1..fm_end_idx].iter().enumerate() {
        if let Some(cap) = step_id_re.captures(line) {
            step_lines.insert(cap[1].to_string(), (idx + 1) as u32);
        }
    }

    let mut prompts = BTreeMap::new();
    let heading_re = Regex::new(r"^##\s+([A-Za-z0-9_.-]+)\s*$").expect("regex");
    let mut current_heading: Option<(String, u32, Vec<String>)> = None;

    for (offset, line) in lines[(fm_end_idx + 1)..].iter().enumerate() {
        let abs_line = (fm_end_idx + 1 + offset) as u32;
        if let Some(cap) = heading_re.captures(line) {
            if let Some((prev_id, prev_line, prev_lines)) = current_heading.take() {
                prompts.insert(
                    prev_id.clone(),
                    PromptSection {
                        step_id: prev_id,
                        line: prev_line,
                        template: prev_lines.join("\n").trim().to_string(),
                    },
                );
            }
            current_heading = Some((cap[1].to_string(), abs_line, Vec::new()));
        } else if let Some((_, _, ref mut buf)) = current_heading {
            buf.push((*line).to_string());
        }
    }
    if let Some((prev_id, prev_line, prev_lines)) = current_heading.take() {
        prompts.insert(
            prev_id.clone(),
            PromptSection {
                step_id: prev_id,
                line: prev_line,
                template: prev_lines.join("\n").trim().to_string(),
            },
        );
    }

    let (timeout, timeout_secs, timeout_error) = match fm
        .timeout
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => (None, None, None),
        Some(raw_t) => match parse_workflow_timeout(raw_t) {
            Ok((norm, secs)) => (Some(norm), Some(secs), None),
            Err(e) => (None, None, Some(e)),
        },
    };

    let (schedule, schedule_error) = match fm.schedule {
        None => (None, None),
        Some(spec) => match parse_schedule(&spec) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        },
    };

    let (token_budget, token_budget_error) = match fm.token_budget {
        None => (None, None),
        Some(spec) => match parse_token_budget(&spec) {
            Ok(b) => (Some(b), None),
            Err(e) => (None, Some(e)),
        },
    };

    Ok(ParsedWorkflow {
        name: fm.name,
        description: fm.description,
        model: fm.model,
        max_tool_steps: fm.max_tool_steps,
        max_workflow_steps: fm.max_workflow_steps,
        max_depth: fm.max_depth,
        max_context_chars: fm.max_context_chars,
        timeout,
        timeout_secs,
        timeout_error,
        schedule,
        schedule_error,
        token_budget,
        token_budget_error,
        input_schema: fm.input_schema,
        steps: fm.steps,
        prompts,
        raw_markdown: normalized,
        frontmatter_end_line: fm_end_idx as u32,
        step_lines,
    })
}

fn is_offline_configured_mcp_server(
    server_prefix: &str,
    registered_tools: &HashSet<String>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> bool {
    let Some(servers) = configured_mcp_servers else {
        return false;
    };
    if !servers.contains(server_prefix) {
        return false;
    }
    let dotted = format!("{server_prefix}.");
    !registered_tools.iter().any(|reg| reg.starts_with(&dotted))
}

fn mcp_unavailable_diag(
    line: u32,
    step_id: &str,
    server_prefix: &str,
    tool_ref: &str,
) -> WorkflowDiagnostic {
    diag(
        line,
        DiagnosticSeverity::Warning,
        "MCP_SERVER_UNAVAILABLE",
        format!(
            "Step `{step_id}` references MCP server `{server_prefix}` (`{tool_ref}`), which currently has no loaded tools (check MCP server status or reconnect)"
        ),
    )
}

#[derive(Default)]
pub struct WorkflowValidationOptions<'a> {
    pub registered_tools: Option<&'a HashSet<String>>,
    pub approval_gated_tools: Option<&'a HashSet<String>>,
    pub registered_models: Option<&'a HashSet<String>>,
    pub available_workflows: Option<&'a HashSet<String>>,
    pub configured_mcp_servers: Option<&'a HashSet<String>>,
}

pub fn validate_workflow(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_workflows(wf, registered_tools, registered_models, None)
}

pub fn validate_workflow_with_workflows(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_context(
        wf,
        registered_tools,
        registered_models,
        available_workflows,
        None,
    )
}

pub fn validate_workflow_with_context(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_options(
        wf,
        &WorkflowValidationOptions {
            registered_tools,
            approval_gated_tools: None,
            registered_models,
            available_workflows,
            configured_mcp_servers,
        },
    )
}

pub fn validate_workflow_with_options(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
) -> Vec<WorkflowDiagnostic> {
    let registered_tools = opts.registered_tools;
    let approval_gated_tools = opts.approval_gated_tools;
    let registered_models = opts.registered_models;
    let available_workflows = opts.available_workflows;
    let configured_mcp_servers = opts.configured_mcp_servers;
    let mut diags = Vec::new();

    if wf.name.trim().is_empty() {
        diags.push(diag(1, DiagnosticSeverity::Error, "EMPTY_NAME", "Workflow `name` cannot be empty"));
    }

    if wf.max_depth == 0 {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_MAX_DEPTH",
            "Workflow `max_depth` must be at least 1",
        ));
    }

    if let Some(err) = &wf.timeout_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_TIMEOUT",
            format!("Invalid workflow `timeout`: {err}"),
        ));
    }

    if let Some(err) = &wf.schedule_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_SCHEDULE",
            format!("Invalid workflow `schedule`: {err}"),
        ));
    }

    if let Some(err) = &wf.token_budget_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_TOKEN_BUDGET",
            format!("Invalid workflow `token_budget`: {err}"),
        ));
    }

    if let Some(models) = registered_models {
        if !models.contains(&wf.model) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_MODEL",
                format!("Default model `{}` is not registered in models.yaml", wf.model),
            ));
        }
    }

    if let Some(schema) = &wf.input_schema {
        if let Err(err) = jsonschema::validator_for(schema) {
            diags.push(diag(
                3,
                DiagnosticSeverity::Error,
                "INVALID_INPUT_SCHEMA",
                format!("Invalid workflow `input_schema`: {err}"),
            ));
        }
    }

    if wf.steps.is_empty() {
        diags.push(diag(
            wf.frontmatter_end_line.saturating_sub(1),
            DiagnosticSeverity::Error,
            "EMPTY_STEPS",
            "Workflow must declare at least one step in `steps`",
        ));
        return diags;
    }

    let mut step_index: HashMap<String, usize> = HashMap::new();
    for (idx, step) in wf.steps.iter().enumerate() {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        let trimmed_id = step.id.trim();
        if trimmed_id.is_empty() {
            diags.push(diag(line, DiagnosticSeverity::Error, "EMPTY_STEP_ID", "Step `id` cannot be empty"));
        } else {
            if trimmed_id == "prev" || trimmed_id == END_TARGET_ID {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Warning,
                    "RESERVED_STEP_ID",
                    format!(
                        "Step id `{trimmed_id}` shadows a built-in workflow identifier"
                    ),
                ));
            }
            if step_index.insert(step.id.clone(), idx).is_some() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "DUPLICATE_STEP_ID",
                    format!("Duplicate step id `{}`", step.id),
                ));
            }
        }
    }

    let mut prompt_step_ids = HashSet::new();
    let mut branch_targets = HashSet::new();

    for step in &wf.steps {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);

        // Enforce Action vs. Control step field matrix (Section 4.1)
        let disallow_diag = |field: &str| {
            diag(
                line,
                DiagnosticSeverity::Error,
                "STEP_FIELD_NOT_ALLOWED",
                format!(
                    "Field `{field}` is not allowed on `type: {}` steps",
                    step.step_type.as_str()
                ),
            )
        };

        if matches!(step.step_type, StepType::Branch | StepType::End) {
            if step.foreach.is_some() {
                diags.push(disallow_diag("foreach"));
            }
            if step.item_var.is_some() {
                diags.push(disallow_diag("item_var"));
            }
            if step.checkpoint_key.is_some() {
                diags.push(disallow_diag("checkpoint_key"));
            }
            if step.retry.is_some() {
                diags.push(disallow_diag("retry"));
            }
            if step.timeout.is_some() {
                diags.push(disallow_diag("timeout"));
            }
            if step.on_error.is_some() {
                diags.push(disallow_diag("on_error"));
            }
            if step.append_context {
                diags.push(disallow_diag("append_context"));
            }
            if step.next.is_some() {
                diags.push(disallow_diag("next"));
            }
            if step.terminal {
                diags.push(disallow_diag("terminal"));
            }
            if step.concurrency.is_some() {
                diags.push(disallow_diag("concurrency"));
            }
            if step.parallel.is_some() {
                diags.push(disallow_diag("parallel"));
            }
        } else {
            if step.concurrency.is_some() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "NOT_YET_SUPPORTED",
                    format!(
                        "Field `concurrency` on step `{}` is reserved for Phase 2 and not yet supported",
                        step.id
                    ),
                ));
            }
            if step.parallel.is_some() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "NOT_YET_SUPPORTED",
                    format!(
                        "Field `parallel` on step `{}` is reserved for Phase 2 and not yet supported",
                        step.id
                    ),
                ));
            }
        }

        if step.tool.is_some() && step.step_type != StepType::Tool {
            diags.push(disallow_diag("tool"));
        }
        if step.workflow.is_some() && step.step_type != StepType::Workflow {
            diags.push(disallow_diag("workflow"));
        }
        if !step.args.is_empty() && !matches!(step.step_type, StepType::Tool | StepType::Workflow) {
            diags.push(disallow_diag("args"));
        }
        if step.on.is_some() && matches!(step.step_type, StepType::Llm | StepType::End) {
            diags.push(disallow_diag("on"));
        }
        if !step.cases.is_empty() && matches!(step.step_type, StepType::Llm | StepType::End) {
            diags.push(disallow_diag("cases"));
        }
        if step.model.is_some() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("model"));
        }
        if step.temperature.is_some() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("temperature"));
        }
        if !step.tools.is_empty() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("tools"));
        }
        if step.output_schema.is_some() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("output_schema"));
        }

        if let Some(retry) = &step.retry {
            if !(1..=10).contains(&retry.max_attempts) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "INVALID_RETRY",
                    format!(
                        "Step `{}` has invalid `retry`: `max_attempts` must be between 1 and 10",
                        step.id
                    ),
                ));
            } else if let Err(err) = retry.backoff_ms() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "INVALID_RETRY",
                    format!("Step `{}` has invalid `retry`: {err}", step.id),
                ));
            }
        }

        if let Some(step_timeout) = step.timeout.as_deref() {
            if let Err(err) = parse_step_timeout(step_timeout) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "INVALID_STEP_TIMEOUT",
                    format!("Step `{}` has invalid `timeout`: {err}", step.id),
                ));
            }
        }

        if let Some(err_target) = step.on_error.as_deref() {
            let trimmed = err_target.trim();
            if trimmed.is_empty() || (trimmed != END_TARGET_ID && !step_index.contains_key(trimmed))
            {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_ON_ERROR_TARGET",
                    format!(
                        "Step `{}` `on_error` targets missing step `{err_target}`",
                        step.id
                    ),
                ));
            }
        }

        if let Some(fe) = step.foreach.as_deref() {
            let trimmed = fe.trim();
            if !trimmed.is_empty() && trimmed != "null" && !trimmed.contains("{{") {
                if !matches!(serde_json::from_str::<Value>(trimmed), Ok(Value::Array(_))) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "FOREACH_NOT_LIST",
                        format!("Step `{}` `foreach` expression `{fe}` is not a list", step.id),
                    ));
                }
            }
        }

        if let Some(next_id) = &step.next {
            if next_id != END_TARGET_ID && !step_index.contains_key(next_id) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_NEXT_STEP",
                    format!("Step `{}` references missing `next` target `{next_id}`", step.id),
                ));
            }
        }

        if let Some(0) = step.max_visits {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "INVALID_MAX_VISITS",
                format!("Step `{}` `max_visits` must be at least 1", step.id),
            ));
        }

        if let Some(limit_target) = &step.on_limit {
            if step.max_visits.is_none() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "ON_LIMIT_WITHOUT_MAX_VISITS",
                    format!("Step `{}` specifies `on_limit` without `max_visits`", step.id),
                ));
            }
            if limit_target != END_TARGET_ID {
                if !step_index.contains_key(limit_target) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "UNKNOWN_ON_LIMIT_TARGET",
                        format!(
                            "Step `{}` `on_limit` targets missing step `{limit_target}`",
                            step.id
                        ),
                    ));
                } else {
                    branch_targets.insert(limit_target.clone());
                }
            }
        }

        if let Some(model_name) = &step.model {
            if let Some(models) = registered_models {
                if !models.contains(model_name) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "UNKNOWN_STEP_MODEL",
                        format!("Step `{}` references unregistered model `{model_name}`", step.id),
                    ));
                }
            }
        }

        match step.step_type {
            StepType::Tool => {
                match &step.tool {
                    None => diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_TOOL_NAME",
                        format!("Tool step `{}` must specify `tool`", step.id),
                    )),
                    Some(tool_name) => {
                        if let Some(tools) = registered_tools {
                            if !tools.contains(tool_name) {
                                if let Some((prefix, _)) = tool_name
                                    .split_once('.')
                                    .filter(|(p, _)| {
                                        is_offline_configured_mcp_server(
                                            p,
                                            tools,
                                            configured_mcp_servers,
                                        )
                                    })
                                {
                                    diags.push(mcp_unavailable_diag(
                                        line,
                                        &step.id,
                                        prefix,
                                        tool_name,
                                    ));
                                } else {
                                    diags.push(diag(
                                        line,
                                        DiagnosticSeverity::Error,
                                        "UNKNOWN_TOOL",
                                        format!("Step `{}` references unregistered tool `{tool_name}`", step.id),
                                    ));
                                }
                            }
                        }
                        if let Some(gated) = approval_gated_tools {
                            if step.retry.as_ref().is_some_and(|r| r.max_attempts > 1)
                                && gated.contains(tool_name)
                            {
                                diags.push(diag(
                                    line,
                                    DiagnosticSeverity::Warning,
                                    "RETRY_REQUESTS_APPROVAL_AGAIN",
                                    format!(
                                        "Step `{}` uses `retry` with approval-gated tool `{tool_name}`; each retry attempt will request approval again",
                                        step.id
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
            StepType::Llm => {
                prompt_step_ids.insert(step.id.clone());
                match wf.prompts.get(&step.id) {
                    None => diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_PROMPT_SECTION",
                        format!("LLM step `{}` has no matching `## {}` prompt section", step.id, step.id),
                    )),
                    Some(section) if section.template.trim().is_empty() => diags.push(diag(
                        section.line,
                        DiagnosticSeverity::Warning,
                        "EMPTY_PROMPT_SECTION",
                        format!("Prompt section `## {}` is empty", step.id),
                    )),
                    Some(_) => {}
                }
                if let Some(schema) = &step.output_schema {
                    if let Err(err) = jsonschema::validator_for(schema) {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_OUTPUT_SCHEMA",
                            format!("Step `{}` has invalid `output_schema`: {err}", step.id),
                        ));
                    }
                }
                if let Some(tools) = registered_tools {
                    for t in &step.tools {
                        let trimmed = t.trim();
                        if trimmed == "*" {
                            continue;
                        }
                        if let Some(prefix) = trimmed.strip_suffix(".*") {
                            if prefix.is_empty()
                                || !tools.iter().any(|reg| tool_pattern_matches(trimmed, reg))
                            {
                                if !prefix.is_empty()
                                    && is_offline_configured_mcp_server(
                                        prefix,
                                        tools,
                                        configured_mcp_servers,
                                    )
                                {
                                    diags.push(mcp_unavailable_diag(
                                        line,
                                        &step.id,
                                        prefix,
                                        t,
                                    ));
                                } else {
                                    diags.push(diag(
                                        line,
                                        DiagnosticSeverity::Error,
                                        "UNKNOWN_ALLOWED_TOOL",
                                        format!(
                                            "Step `{}` wildcard `{t}` matched no registered tools",
                                            step.id
                                        ),
                                    ));
                                }
                            }
                            continue;
                        }
                        if !tools.contains(trimmed) {
                            if let Some((prefix, _)) = trimmed
                                .split_once('.')
                                .filter(|(p, _)| {
                                    is_offline_configured_mcp_server(
                                        p,
                                        tools,
                                        configured_mcp_servers,
                                    )
                                })
                            {
                                diags.push(mcp_unavailable_diag(
                                    line,
                                    &step.id,
                                    prefix,
                                    t,
                                ));
                            } else {
                                diags.push(diag(
                                    line,
                                    DiagnosticSeverity::Error,
                                    "UNKNOWN_ALLOWED_TOOL",
                                    format!("Step `{}` whitelists unregistered tool `{t}`", step.id),
                                ));
                            }
                        }
                    }
                }
            }
            StepType::Branch => {
                if step.on.as_deref().unwrap_or("").trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_BRANCH_ON",
                        format!("Branch step `{}` must specify `on` expression", step.id),
                    ));
                }
                if step.cases.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "EMPTY_BRANCH_CASES",
                        format!("Branch step `{}` must define `cases`", step.id),
                    ));
                } else {
                    let has_exhaustive_empty_split = (step.cases.contains_key("")
                        || step.cases.contains_key(BRANCH_EMPTY_CASE))
                        && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                    if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "MISSING_BRANCH_DEFAULT",
                            format!("Branch step `{}` has no `default` case; unmatched values will fail at runtime", step.id),
                        ));
                    }
                    for (case_key, target_id) in &step.cases {
                        if target_id == END_TARGET_ID {
                            continue;
                        }
                        if !step_index.contains_key(target_id) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` case `{case_key}` targets missing step `{target_id}`",
                                    step.id
                                ),
                            ));
                        } else {
                            branch_targets.insert(target_id.clone());
                        }
                    }
                }
            }
            StepType::Workflow => {
                let static_wf = step
                    .workflow
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let dynamic_on = step
                    .workflow_on
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let has_cases = !step.workflow_cases.is_empty();

                if static_wf.is_none() && dynamic_on.is_none() && !has_cases {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_WORKFLOW_TARGET",
                        format!(
                            "Workflow step `{}` must specify `workflow` or `workflow_on` + `workflow_cases`",
                            step.id
                        ),
                    ));
                } else if static_wf.is_some() && (dynamic_on.is_some() || has_cases) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "AMBIGUOUS_WORKFLOW_TARGET",
                        format!(
                            "Workflow step `{}` cannot combine static `workflow` with `workflow_on`/`workflow_cases`",
                            step.id
                        ),
                    ));
                } else if let Some(wf_target) = static_wf {
                    if !wf_target.contains("{{") {
                        if let Some(avail) = available_workflows {
                            if !avail.contains(wf_target) {
                                diags.push(diag(
                                    line,
                                    DiagnosticSeverity::Error,
                                    "UNKNOWN_WORKFLOW",
                                    format!(
                                        "Step `{}` references unregistered sub-workflow `{wf_target}`",
                                        step.id
                                    ),
                                ));
                            }
                        }
                    }
                } else {
                    if dynamic_on.is_none() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "MISSING_WORKFLOW_ON",
                            format!("Workflow step `{}` must specify `workflow_on` expression", step.id),
                        ));
                    }
                    if !has_cases {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "EMPTY_WORKFLOW_CASES",
                            format!("Workflow step `{}` must define `workflow_cases`", step.id),
                        ));
                    } else {
                        if !step.workflow_cases.contains_key("default") {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "MISSING_WORKFLOW_DEFAULT",
                                format!(
                                    "Workflow step `{}` has no `default` case in `workflow_cases`; unmatched values will fail at runtime",
                                    step.id
                                ),
                            ));
                        }
                        if let Some(avail) = available_workflows {
                            for (case_key, target_wf) in &step.workflow_cases {
                                if !target_wf.contains("{{") && !avail.contains(target_wf) {
                                    diags.push(diag(
                                        line,
                                        DiagnosticSeverity::Error,
                                        "UNKNOWN_WORKFLOW",
                                        format!(
                                            "Workflow step `{}` case `{case_key}` references unregistered sub-workflow `{target_wf}`",
                                            step.id
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            StepType::End => {
                prompt_step_ids.insert(step.id.clone());
            }
        }
    }

    // Warn on orphaned ## sections or prompt sections attached to non-prompt steps
    for (section_id, section) in &wf.prompts {
        if let Some(&idx) = step_index.get(section_id) {
            if !matches!(wf.steps[idx].step_type, StepType::Llm | StepType::End) {
                diags.push(diag(
                    section.line,
                    DiagnosticSeverity::Error,
                    "STEP_FIELD_NOT_ALLOWED",
                    format!(
                        "Field `## {section_id}` is not allowed on `type: {}` steps",
                        wf.steps[idx].step_type.as_str()
                    ),
                ));
            }
        } else if !prompt_step_ids.contains(section_id) {
            diags.push(diag(
                section.line,
                DiagnosticSeverity::Warning,
                "UNUSED_PROMPT_SECTION",
                format!("Section `## {section_id}` does not correspond to any `type: llm` or `type: end` step"),
            ));
        }
    }

    // Static fallthrough guard for branch chains:
    // Any chain reachable from a branch target must terminate explicitly (`terminal: true`),
    // use `type: end`, jump explicitly (`next: <step_id>` / `next: __end__`), or route via another `branch`,
    // otherwise linear array fallthrough could spill into an adjacent branch!
    for target_id in &branch_targets {
        let Some(&start_idx) = step_index.get(target_id) else {
            continue;
        };
        let mut cursor = start_idx;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(cursor) {
                break;
            }
            let step = &wf.steps[cursor];
            if step.terminal || step.step_type == StepType::Branch || step.step_type == StepType::End {
                break;
            }
            if let Some(next_id) = &step.next {
                if next_id == END_TARGET_ID {
                    break;
                }
                if let Some(&next_idx) = step_index.get(next_id) {
                    cursor = next_idx;
                    continue;
                }
                break;
            }
            // Linear fallthrough to cursor + 1
            if cursor + 1 >= wf.steps.len() {
                // Reached end of steps array without explicit terminal: true; require explicit terminal on branch chain
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Branch step chain ending at `{}` must explicitly set `terminal: true` or `next: <step_id>`",
                        step.id
                    ),
                ));
                break;
            }
            let next_step = &wf.steps[cursor + 1];
            if branch_targets.contains(&next_step.id) {
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Step `{}` in branch target `{target_id}` would fall through into sibling branch `{}`; add `terminal: true` or `next: <step_id>`",
                        step.id, next_step.id
                    ),
                ));
                break;
            }
            cursor += 1;
        }
    }

    diags
}

pub fn infer_input_fields(wf: &ParsedWorkflow) -> Vec<InferredInputField> {
    if let Some(Value::Object(schema_obj)) = &wf.input_schema {
        let required_set: HashSet<String> = schema_obj
            .get("required")
            .and_then(|r| r.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        if let Some(Value::Object(props)) = schema_obj.get("properties") {
            let mut fields = Vec::with_capacity(props.len());
            for (name, prop_val) in props {
                let obj = prop_val.as_object();
                let title = obj
                    .and_then(|o| o.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(name)
                    .to_string();
                let field_type = obj
                    .and_then(|o| o.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("string")
                    .to_string();
                let description = obj
                    .and_then(|o| o.get("description"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let default_value = obj.and_then(|o| o.get("default")).cloned();
                let enum_values = obj
                    .and_then(|o| o.get("enum"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();

                fields.push(InferredInputField {
                    name: name.clone(),
                    title,
                    field_type,
                    required: required_set.contains(name),
                    description,
                    default_value,
                    enum_values,
                });
            }
            return fields;
        }
    }

    let mut names = HashSet::new();
    for step in &wf.steps {
        for v in step.args.values().chain(step.set_state.values()) {
            if let Some(s) = v.as_str() {
                names.extend(extract_input_fields_from_str(s));
            } else {
                names.extend(extract_input_fields_from_str(&v.to_string()));
            }
        }
        for expr in [
            step.on.as_deref(),
            step.workflow.as_deref(),
            step.workflow_on.as_deref(),
            step.foreach.as_deref(),
            step.checkpoint_key.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            names.extend(extract_input_fields_from_str(expr));
        }
    }
    for section in wf.prompts.values() {
        names.extend(extract_input_fields_from_str(&section.template));
    }

    let mut sorted: Vec<String> = names.into_iter().collect();
    sorted.sort();
    sorted
        .into_iter()
        .map(|name| InferredInputField {
            title: name.clone(),
            name,
            field_type: "string".to_string(),
            required: false,
            description: None,
            default_value: None,
            enum_values: Vec::new(),
        })
        .collect()
}

pub fn collect_workspace_workflow_names(wf_dir: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let Ok(entries) = std::fs::read_dir(wf_dir) else {
        return names;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            names.insert(stem.to_string());
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = parse_workflow_markdown(&raw) {
                if !parsed.name.trim().is_empty() {
                    names.insert(parsed.name);
                }
            }
        }
    }
    names
}

/// Match a step `tools` whitelist entry (`*`, `<mcp>.*`, or exact tool name) against a concrete tool name.
pub fn tool_pattern_matches(pattern: &str, tool_name: &str) -> bool {
    let p = pattern.trim();
    if p == "*" {
        return true;
    }
    if let Some(prefix) = p.strip_suffix(".*") {
        return !prefix.is_empty()
            && tool_name.starts_with(prefix)
            && tool_name.as_bytes().get(prefix.len()) == Some(&b'.');
    }
    p == tool_name
}

/// Return `true` when `tool_name` is permitted by any entry in `patterns`.
pub fn is_allowed_tool(patterns: &[String], tool_name: &str) -> bool {
    patterns.iter().any(|p| tool_pattern_matches(p, tool_name))
}

fn diag(line: u32, severity: DiagnosticSeverity, code: &str, message: impl Into<String>) -> WorkflowDiagnostic {
    WorkflowDiagnostic {
        line,
        column: 0,
        end_line: line,
        end_column: 80,
        severity,
        code: code.to_string(),
        message: message.into(),
    }
}
