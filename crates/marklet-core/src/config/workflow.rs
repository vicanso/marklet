use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schedule::{parse_schedule, NormalizedSchedule, WorkflowScheduleInput};
use super::template::{
    expand_prompt_partials, extract_input_fields_from_str, has_partial_syntax,
};

pub const END_TARGET_ID: &str = "__end__";
pub const BRANCH_EMPTY_CASE: &str = "__empty__";
pub const BRANCH_NON_EMPTY_CASE: &str = "__non_empty__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepType {
    #[default]
    Tool,
    Llm,
    Branch,
    Workflow,
    Input,
    End,
}

impl StepType {
    pub fn as_str(&self) -> &'static str {
        match self {
            StepType::Tool => "tool",
            StepType::Llm => "llm",
            StepType::Branch => "branch",
            StepType::Workflow => "workflow",
            StepType::Input => "input",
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepDefinition {
    pub id: String,
    #[serde(rename = "type")]
    pub step_type: StepType,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default, rename = "workflow_on", skip_serializing)]
    pub legacy_workflow_on: Option<String>,
    #[serde(default, rename = "workflow_cases", skip_serializing)]
    pub legacy_workflow_cases: BTreeMap<String, String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_schema: Option<Value>,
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

fn default_trigger_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerConfig {
    #[serde(rename = "type")]
    pub trigger_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default = "default_trigger_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debounce: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input: BTreeMap<String, Value>,
}

impl TriggerConfig {
    pub fn effective_id(&self) -> &str {
        self.id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
    }

    pub fn effective_events(&self) -> Vec<String> {
        if self.events.is_empty() {
            vec!["create".to_string(), "modify".to_string()]
        } else {
            self.events
                .iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        }
    }

    pub fn debounce_ms(&self) -> Result<u64, String> {
        let raw = self
            .debounce
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("1s");
        let (_, ms) = parse_step_timeout(raw)?;
        if ms < 100 {
            return Err(format!(
                "`debounce` must be at least 100ms (got `{raw}`)"
            ));
        }
        Ok(ms)
    }
}

pub fn expand_tilde_path(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") {
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        if trimmed == "~" {
            return home;
        }
        return home.join(trimmed.trim_start_matches("~/"));
    }
    std::path::PathBuf::from(trimmed)
}

pub type TriggerGlobRegex = Regex;

pub fn compile_trigger_glob(raw_pattern: &str) -> Result<Regex, String> {
    let normalized = raw_pattern
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string();
    if normalized.is_empty() {
        return Err("glob pattern cannot be empty".to_string());
    }
    let chars: Vec<char> = normalized.chars().collect();
    let mut re = String::from("^");
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        i += 1;
                        re.push_str("(?:.*/)?");
                    } else {
                        re.push_str(".*");
                    }
                } else {
                    i += 1;
                    re.push_str("[^/]*");
                }
            }
            '?' => {
                i += 1;
                re.push_str("[^/]");
            }
            '[' => {
                i += 1;
                let mut cls = String::new();
                if i < chars.len() && (chars[i] == '!' || chars[i] == '^') {
                    cls.push('^');
                    i += 1;
                }
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == ']' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    cls.push(chars[i]);
                    i += 1;
                }
                if !closed || cls.is_empty() || cls == "^" {
                    return Err(format!("unclosed or empty character class in `{raw_pattern}`"));
                }
                re.push('[');
                re.push_str(&cls);
                re.push(']');
            }
            '{' => {
                i += 1;
                let start = i;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '}' {
                        closed = true;
                        break;
                    }
                    if chars[i] == '{' {
                        return Err(format!("nested brace group not supported in `{raw_pattern}`"));
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!("unclosed `{{` in `{raw_pattern}`"));
                }
                let inner: String = chars[start..i].iter().collect();
                i += 1;
                let parts: Vec<String> = inner
                    .split(',')
                    .map(|p| regex::escape(p.trim()))
                    .collect();
                re.push_str("(?:");
                re.push_str(&parts.join("|"));
                re.push(')');
            }
            '}' => {
                return Err(format!("unmatched `}}` in `{raw_pattern}`"));
            }
            ch => {
                i += 1;
                re.push_str(&regex::escape(&ch.to_string()));
            }
        }
    }
    re.push('$');
    Regex::new(&re).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowFrontmatter {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
    pub triggers: Vec<TriggerConfig>,
    #[serde(default)]
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub output_schema: Option<Value>,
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
    pub model: Option<String>,
    #[serde(default)]
    pub is_single_prompt: bool,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<TriggerConfig>,
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub output_schema: Option<Value>,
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
    let h2_any_re = Regex::new(r"^\s*##\s+").expect("regex");
    let mut has_h2_heading = false;
    let mut current_heading: Option<(String, u32, Vec<String>)> = None;

    for (offset, line) in lines[(fm_end_idx + 1)..].iter().enumerate() {
        let abs_line = (fm_end_idx + 1 + offset) as u32;
        if h2_any_re.is_match(line) {
            has_h2_heading = true;
        }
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

    let mut steps = fm.steps;
    let mut is_single_prompt = false;
    if steps.is_empty() && !has_h2_heading {
        let body_slice = &lines[(fm_end_idx + 1)..];
        let trimmed_body = body_slice.join("\n");
        let trimmed_body = trimmed_body.trim();
        if !trimmed_body.is_empty() {
            let first_body_line = body_slice
                .iter()
                .enumerate()
                .find(|(_, l)| !l.trim().is_empty())
                .map(|(offset, _)| (fm_end_idx + 1 + offset) as u32)
                .unwrap_or((fm_end_idx + 1) as u32);
            steps.push(StepDefinition {
                id: "main".to_string(),
                step_type: StepType::Llm,
                terminal: true,
                ..Default::default()
            });
            step_lines.insert("main".to_string(), first_body_line);
            prompts.insert(
                "main".to_string(),
                PromptSection {
                    step_id: "main".to_string(),
                    line: first_body_line,
                    template: trimmed_body.to_string(),
                },
            );
            is_single_prompt = true;
        }
    }

    let model = fm.model.and_then(|s| {
        let trimmed = s.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });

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
        model,
        is_single_prompt,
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
        triggers: fm.triggers,
        input_schema: fm.input_schema,
        output_schema: fm.output_schema,
        steps,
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
    pub default_model: Option<&'a str>,
    pub available_workflows: Option<&'a HashSet<String>>,
    pub configured_mcp_servers: Option<&'a HashSet<String>>,
    pub workflow_contracts: Option<&'a HashMap<String, ParsedWorkflow>>,
    pub tool_output_schemas: Option<&'a HashMap<String, Value>>,
    pub workspace_dir: Option<&'a Path>,
}

/// Shared Case Map matcher (`branch`, `workflow`, `tool`) preserving `__empty__` / `__non_empty__` / `default` priority.
pub fn resolve_case_map<'a>(
    cases: &'a BTreeMap<String, String>,
    raw_val: &str,
) -> Option<(String, &'a String)> {
    let trimmed = raw_val.trim();
    if let Some(target) = cases.get(trimmed) {
        return Some((trimmed.to_string(), target));
    }
    if trimmed.is_empty() {
        if let Some(target) = cases.get(BRANCH_EMPTY_CASE) {
            return Some((BRANCH_EMPTY_CASE.to_string(), target));
        }
        if let Some(target) = cases.get("default") {
            return Some(("default".to_string(), target));
        }
        return None;
    }
    if let Some(target) = cases.get(BRANCH_NON_EMPTY_CASE) {
        return Some((BRANCH_NON_EMPTY_CASE.to_string(), target));
    }
    if let Some(target) = cases.get("default") {
        return Some(("default".to_string(), target));
    }
    None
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
            default_model: None,
            available_workflows,
            configured_mcp_servers,
            workflow_contracts: None,
            tool_output_schemas: None,
            workspace_dir: None,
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
    let default_model = opts.default_model.map(str::trim).filter(|s| !s.is_empty());
    let wf_model = wf.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let available_workflows = opts.available_workflows;
    let configured_mcp_servers = opts.configured_mcp_servers;
    let workflow_contracts = opts.workflow_contracts;
    let tool_output_schemas = opts.tool_output_schemas;
    let workspace_dir = opts.workspace_dir;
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

    if let (Some(dm), Some(models)) = (default_model, registered_models) {
        if !models.contains(dm) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_DEFAULT_MODEL",
                format!("Workspace default model `{dm}` is not registered in models.yaml"),
            ));
        }
    }

    if let (Some(wm), Some(models)) = (wf_model, registered_models) {
        if !models.contains(wm) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_MODEL",
                format!("Default model `{wm}` is not registered in models.yaml"),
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

    let mut wf_output_schema_valid = false;
    if let Some(schema) = &wf.output_schema {
        match jsonschema::validator_for(schema) {
            Ok(_) => wf_output_schema_valid = true,
            Err(err) => {
                diags.push(diag(
                    3,
                    DiagnosticSeverity::Error,
                    "INVALID_OUTPUT_SCHEMA",
                    format!("Invalid workflow `output_schema`: {err}"),
                ));
            }
        }
    }

    if !wf.triggers.is_empty() {
        let mut seen_trigger_ids: HashSet<String> = HashSet::new();
        for trig in &wf.triggers {
            let tid = trig.effective_id().to_string();
            if !seen_trigger_ids.insert(tid.clone()) {
                diags.push(diag(
                    3,
                    DiagnosticSeverity::Error,
                    "DUPLICATE_TRIGGER_ID",
                    format!("Duplicate trigger id `{tid}`"),
                ));
            }
            for v in trig.input.values() {
                let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                if has_partial_syntax(&s) {
                    diags.push(diag(
                        3,
                        DiagnosticSeverity::Error,
                        "PARTIAL_NOT_ALLOWED_HERE",
                        "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                    ));
                }
            }
            match trig.trigger_type.trim() {
                "webhook" => {
                    if trig
                        .secret
                        .as_deref()
                        .map(str::trim)
                        .is_none_or(|s| s.is_empty())
                    {
                        diags.push(diag(
                            3,
                            DiagnosticSeverity::Error,
                            "MISSING_WEBHOOK_SECRET",
                            format!("Webhook trigger `{tid}` must specify a `secret`"),
                        ));
                    }
                }
                "file_watch" => {
                    for ev in &trig.events {
                        let norm = ev.trim().to_ascii_lowercase();
                        if !matches!(norm.as_str(), "create" | "modify" | "delete") {
                            diags.push(diag(
                                3,
                                DiagnosticSeverity::Error,
                                "INVALID_TRIGGER",
                                format!(
                                    "Trigger `{tid}` is invalid: unsupported event `{ev}` (expected create, modify, delete)"
                                ),
                            ));
                        }
                    }
                    if let Err(reason) = trig.debounce_ms() {
                        diags.push(diag(
                            3,
                            DiagnosticSeverity::Error,
                            "INVALID_TRIGGER",
                            format!("Trigger `{tid}` is invalid: {reason}"),
                        ));
                    }
                    if trig.paths.is_empty() {
                        diags.push(diag(
                            3,
                            DiagnosticSeverity::Error,
                            "INVALID_TRIGGER_GLOB",
                            format!(
                                "File watch trigger `{tid}` has invalid path glob ``: paths cannot be empty"
                            ),
                        ));
                    } else {
                        for raw_glob in &trig.paths {
                            if let Err(err) = compile_trigger_glob(raw_glob) {
                                diags.push(diag(
                                    3,
                                    DiagnosticSeverity::Error,
                                    "INVALID_TRIGGER_GLOB",
                                    format!(
                                        "File watch trigger `{tid}` has invalid path glob `{raw_glob}`: {err}"
                                    ),
                                ));
                            }
                        }
                    }
                }
                other => {
                    diags.push(diag(
                        3,
                        DiagnosticSeverity::Error,
                        "INVALID_TRIGGER",
                        format!("Trigger `{tid}` is invalid: unknown trigger type `{other}`"),
                    ));
                }
            }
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
            if let Some(grp) = step.parallel.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_GROUP_CONTROL_STEP",
                    format!(
                        "Control step `{}` (`type: {}`) cannot belong to parallel group `{grp}`",
                        step.id,
                        step.step_type.as_str()
                    ),
                ));
            }
        } else {
            if let Some(c) = step.concurrency {
                if step.foreach.is_none() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "CONCURRENCY_WITHOUT_FOREACH",
                        format!("Step `{}` specifies `concurrency` without `foreach`", step.id),
                    ));
                }
                if c == 0 || c > 16 {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "INVALID_CONCURRENCY",
                        format!(
                            "Step `{}` `concurrency` must be between 1 and 16 (got {c})",
                            step.id
                        ),
                    ));
                }
            }
        }

        if step.step_type == StepType::Input {
            if step.foreach.is_some() {
                diags.push(disallow_diag("foreach"));
            }
            if step.item_var.is_some() {
                diags.push(disallow_diag("item_var"));
            }
            if step.concurrency.is_some() {
                diags.push(disallow_diag("concurrency"));
            }
            if step.checkpoint_key.is_some() {
                diags.push(disallow_diag("checkpoint_key"));
            }
            if step.retry.is_some() {
                diags.push(disallow_diag("retry"));
            }
            if step.parallel.is_some() {
                diags.push(disallow_diag("parallel"));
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
        if step.on.is_some() && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input) {
            diags.push(disallow_diag("on"));
        }
        if !step.cases.is_empty()
            && matches!(step.step_type, StepType::Llm | StepType::End | StepType::Input)
        {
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
        if !step.workflows.is_empty() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("workflows"));
        }
        if step.output_schema.is_some() && step.step_type != StepType::Llm {
            diags.push(disallow_diag("output_schema"));
        }
        if step.form_schema.is_some() && step.step_type != StepType::Input {
            diags.push(disallow_diag("form_schema"));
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

        if step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "LEGACY_WORKFLOW_CASE_MAP",
                format!(
                    "Rename `workflow_on`→`on`, `workflow_cases`→`cases` on step `{}`",
                    step.id
                ),
            ));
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

        if let Some(model_name) = step.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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

        if step.step_type == StepType::Llm {
            let effective_model = step
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(wf_model)
                .or(default_model);
            if effective_model.is_none() {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "NO_MODEL_RESOLVED",
                    format!(
                        "Step `{}` requires a model; set step/workflow `model` or workspace default in models.yaml",
                        step.id
                    ),
                ));
            }
        }

        match step.step_type {
            StepType::Tool => {
                let static_tool = step
                    .tool
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let dynamic_on = step
                    .on
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let has_cases = !step.cases.is_empty();

                let mut candidate_tools: Vec<&str> = Vec::new();
                if static_tool.is_none() && dynamic_on.is_none() && !has_cases {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_TOOL_TARGET",
                        format!("Tool step `{}` must specify `tool` or `on` + `cases`", step.id),
                    ));
                } else if static_tool.is_some() && (dynamic_on.is_some() || has_cases) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "AMBIGUOUS_TOOL_TARGET",
                        format!(
                            "Tool step `{}` cannot combine static `tool` with `on`/`cases`",
                            step.id
                        ),
                    ));
                } else if let Some(tool_name) = static_tool {
                    candidate_tools.push(tool_name);
                } else {
                    if dynamic_on.is_none() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "MISSING_CASE_ON",
                            format!(
                                "Step `{}` must specify `on` expression alongside `cases`",
                                step.id
                            ),
                        ));
                    }
                    if !has_cases {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "EMPTY_CASES",
                            format!("Step `{}` must define non-empty `cases`", step.id),
                        ));
                    } else {
                        let has_exhaustive_empty_split = (step.cases.contains_key("")
                            || step.cases.contains_key(BRANCH_EMPTY_CASE))
                            && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                        if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "MISSING_CASE_DEFAULT",
                                format!(
                                    "Step `{}` has no `default` case; unmatched values will fail at runtime",
                                    step.id
                                ),
                            ));
                        }
                        for target_tool in step.cases.values() {
                            let t = target_tool.trim();
                            if !t.is_empty() {
                                candidate_tools.push(t);
                            }
                        }
                    }
                }

                for tool_name in candidate_tools {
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
                                    format!(
                                        "Step `{}` references unregistered tool `{tool_name}`",
                                        step.id
                                    ),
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
                for wf_ref in &step.workflows {
                    let trimmed = wf_ref.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(avail) = available_workflows {
                        if !avail.contains(trimmed) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_WORKFLOW",
                                format!(
                                    "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                    step.id
                                ),
                            ));
                            continue;
                        }
                    }
                    if let Some(contracts) = workflow_contracts {
                        if let Some(callee) = contracts.get(trimmed) {
                            let has_desc = callee
                                .description
                                .as_deref()
                                .is_some_and(|d| !d.trim().is_empty());
                            if !has_desc || callee.input_schema.is_none() || callee.output_schema.is_none() {
                                diags.push(diag(
                                    line,
                                    DiagnosticSeverity::Error,
                                    "NOT_CALLABLE_WORKFLOW",
                                    format!(
                                        "Workflow `{trimmed}` in `workflows` of step `{}` must declare `description`, `input_schema`, and `output_schema`",
                                        step.id
                                    ),
                                ));
                            }
                        } else if available_workflows.is_none() {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_WORKFLOW",
                                format!(
                                    "Step `{}` references unregistered sub-workflow `{trimmed}`",
                                    step.id
                                ),
                            ));
                        }
                    }
                }
            }
            StepType::Branch => {
                if step.on.as_deref().unwrap_or("").trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_CASE_ON",
                        format!(
                            "Step `{}` must specify `on` expression alongside `cases`",
                            step.id
                        ),
                    ));
                }
                if step.cases.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "EMPTY_CASES",
                        format!("Step `{}` must define non-empty `cases`", step.id),
                    ));
                } else {
                    let has_exhaustive_empty_split = (step.cases.contains_key("")
                        || step.cases.contains_key(BRANCH_EMPTY_CASE))
                        && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                    if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "MISSING_CASE_DEFAULT",
                            format!(
                                "Step `{}` has no `default` case; unmatched values will fail at runtime",
                                step.id
                            ),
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
                    .on
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let has_cases = !step.cases.is_empty();
                let has_legacy =
                    step.legacy_workflow_on.is_some() || !step.legacy_workflow_cases.is_empty();

                let mut candidate_wfs: Vec<&str> = Vec::new();
                if static_wf.is_none() && dynamic_on.is_none() && !has_cases {
                    if !has_legacy {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "MISSING_WORKFLOW_TARGET",
                            format!(
                                "Workflow step `{}` must specify `workflow` or `on` + `cases`",
                                step.id
                            ),
                        ));
                    }
                } else if static_wf.is_some() && (dynamic_on.is_some() || has_cases) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "AMBIGUOUS_WORKFLOW_TARGET",
                        format!(
                            "Workflow step `{}` cannot combine static `workflow` with `on`/`cases`",
                            step.id
                        ),
                    ));
                } else if let Some(wf_target) = static_wf {
                    candidate_wfs.push(wf_target);
                } else {
                    if dynamic_on.is_none() {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "MISSING_CASE_ON",
                            format!(
                                "Step `{}` must specify `on` expression alongside `cases`",
                                step.id
                            ),
                        ));
                    }
                    if !has_cases {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "EMPTY_CASES",
                            format!("Step `{}` must define non-empty `cases`", step.id),
                        ));
                    } else {
                        let has_exhaustive_empty_split = (step.cases.contains_key("")
                            || step.cases.contains_key(BRANCH_EMPTY_CASE))
                            && step.cases.contains_key(BRANCH_NON_EMPTY_CASE);
                        if !step.cases.contains_key("default") && !has_exhaustive_empty_split {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "MISSING_CASE_DEFAULT",
                                format!(
                                    "Step `{}` has no `default` case; unmatched values will fail at runtime",
                                    step.id
                                ),
                            ));
                        }
                        for target_wf in step.cases.values() {
                            let t = target_wf.trim();
                            if !t.is_empty() {
                                candidate_wfs.push(t);
                            }
                        }
                    }
                }

                for wf_target in candidate_wfs {
                    if wf_target.contains("{{") {
                        continue;
                    }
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
                    if let Some(contracts) = workflow_contracts {
                        if let Some(callee) = contracts.get(wf_target) {
                            if let Some(schema_obj) =
                                callee.input_schema.as_ref().and_then(|s| s.as_object())
                            {
                                if let Some(req_arr) =
                                    schema_obj.get("required").and_then(|r| r.as_array())
                                {
                                    for req_key in req_arr.iter().filter_map(|v| v.as_str()) {
                                        if !step.args.contains_key(req_key) {
                                            diags.push(diag(
                                                line,
                                                DiagnosticSeverity::Error,
                                                "MISSING_SUBWORKFLOW_ARG",
                                                format!(
                                                    "Step `{}` omits required argument `{req_key}` for sub-workflow `{wf_target}`",
                                                    step.id
                                                ),
                                            ));
                                        }
                                    }
                                }
                                if schema_obj.get("additionalProperties").and_then(|v| v.as_bool())
                                    == Some(false)
                                {
                                    if let Some(props) =
                                        schema_obj.get("properties").and_then(|p| p.as_object())
                                    {
                                        for arg_key in step.args.keys() {
                                            if !props.contains_key(arg_key) {
                                                diags.push(diag(
                                                    line,
                                                    DiagnosticSeverity::Warning,
                                                    "UNKNOWN_SUBWORKFLOW_ARG",
                                                    format!(
                                                        "Step `{}` passes unknown argument `{arg_key}` to sub-workflow `{wf_target}`",
                                                        step.id
                                                    ),
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            StepType::Input => {
                prompt_step_ids.insert(step.id.clone());
                match &step.form_schema {
                    None => diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_FORM_SCHEMA",
                        format!("Human input step `{}` must declare `form_schema`", step.id),
                    )),
                    Some(schema) => {
                        if !schema.is_object() {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "INVALID_FORM_SCHEMA",
                                format!(
                                    "Human input step `{}` has invalid `form_schema`: schema must be an object",
                                    step.id
                                ),
                            ));
                        } else if let Err(err) = jsonschema::validator_for(schema) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "INVALID_FORM_SCHEMA",
                                format!(
                                    "Human input step `{}` has invalid `form_schema`: {err}",
                                    step.id
                                ),
                            ));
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
            if !matches!(
                wf.steps[idx].step_type,
                StepType::Llm | StepType::End | StepType::Input
            ) {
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
                format!(
                    "Section `## {section_id}` does not correspond to any `type: llm`, `type: input`, or `type: end` step"
                ),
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

    // Parallel group structural invariants & sibling reference checks
    struct ParallelSpanInfo {
        group: String,
        start: usize,
        end: usize,
    }
    let mut parallel_spans: Vec<ParallelSpanInfo> = Vec::new();
    let mut step_parallel_span: Vec<Option<usize>> = vec![None; wf.steps.len()];
    let mut seen_parallel_groups: HashSet<String> = HashSet::new();
    let mut idx = 0usize;
    while idx < wf.steps.len() {
        let step = &wf.steps[idx];
        let grp_opt = if matches!(step.step_type, StepType::Branch | StepType::End) {
            None
        } else {
            step.parallel.as_deref().map(str::trim).filter(|s| !s.is_empty())
        };
        let Some(grp) = grp_opt else {
            idx += 1;
            continue;
        };
        let start = idx;
        while idx + 1 < wf.steps.len() {
            let next_st = &wf.steps[idx + 1];
            let next_grp = if matches!(next_st.step_type, StepType::Branch | StepType::End) {
                None
            } else {
                next_st
                    .parallel
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            if next_grp == Some(grp) {
                idx += 1;
            } else {
                break;
            }
        }
        let end = idx;
        let line = wf.step_lines.get(&wf.steps[start].id).copied().unwrap_or(1);
        if !seen_parallel_groups.insert(grp.to_string()) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "PARALLEL_GROUP_NOT_CONTIGUOUS",
                format!(
                    "Parallel group `{grp}` is split across non-adjacent steps (reappears at `{}`)",
                    wf.steps[start].id
                ),
            ));
        }
        let span_id = parallel_spans.len();
        for s_idx in start..=end {
            step_parallel_span[s_idx] = Some(span_id);
        }
        parallel_spans.push(ParallelSpanInfo {
            group: grp.to_string(),
            start,
            end,
        });
        idx += 1;
    }

    let mut group_total_counts: HashMap<&str, usize> = HashMap::new();
    for sp in &parallel_spans {
        *group_total_counts.entry(sp.group.as_str()).or_insert(0) += sp.end - sp.start + 1;
    }

    let tmpl_block_re = Regex::new(r"\{\{([\s\S]*?)\}\}").expect("regex");
    let step_ref_re = Regex::new(r"\bsteps\.([A-Za-z0-9_-]+)").expect("regex");
    let ctx_ref_re = Regex::new(r"\bcontext\.([A-Za-z0-9_-]+)").expect("regex");

    for sp in &parallel_spans {
        let first_id = &wf.steps[sp.start].id;
        if group_total_counts.get(sp.group.as_str()).copied().unwrap_or(0) == 1 {
            let line = wf.step_lines.get(first_id).copied().unwrap_or(1);
            diags.push(diag(
                line,
                DiagnosticSeverity::Warning,
                "PARALLEL_GROUP_SINGLE_MEMBER",
                format!(
                    "Parallel group `{}` has only a single member (`{first_id}`)",
                    sp.group
                ),
            ));
        }

        let group_member_ids: HashSet<&str> = (sp.start..=sp.end)
            .map(|i| wf.steps[i].id.as_str())
            .collect();
        let mut written_state_keys: HashMap<&str, &str> = HashMap::new();

        for i in sp.start..=sp.end {
            let member = &wf.steps[i];
            let m_line = wf.step_lines.get(&member.id).copied().unwrap_or(1);
            if member.next.is_some() {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_MEMBER_FLOW_FIELD",
                    format!(
                        "Parallel group member `{}` cannot set `next`",
                        member.id
                    ),
                ));
            }
            if member.terminal {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_MEMBER_FLOW_FIELD",
                    format!(
                        "Parallel group member `{}` cannot set `terminal`",
                        member.id
                    ),
                ));
            }
            if i > sp.start && (member.max_visits.is_some() || member.on_limit.is_some()) {
                diags.push(diag(
                    m_line,
                    DiagnosticSeverity::Error,
                    "PARALLEL_VISITS_ON_NON_FIRST",
                    format!(
                        "Parallel group member `{}` cannot set `max_visits` or `on_limit`; set loop budget on first member `{first_id}`",
                        member.id
                    ),
                ));
            }
            for key in member.set_state.keys() {
                if let Some(prev_id) = written_state_keys.insert(key.as_str(), member.id.as_str()) {
                    diags.push(diag(
                        m_line,
                        DiagnosticSeverity::Error,
                        "PARALLEL_STATE_KEY_CONFLICT",
                        format!(
                            "Parallel group `{}` members `{prev_id}` and `{}` both write `set_state.{key}`",
                            sp.group, member.id
                        ),
                    ));
                }
            }

            let mut member_texts: Vec<(u32, String)> = Vec::new();
            for v in member.args.values().chain(member.set_state.values()) {
                let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                member_texts.push((m_line, s));
            }
            for expr in [
                member.on.as_deref(),
                member.workflow.as_deref(),
                member.foreach.as_deref(),
                member.checkpoint_key.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                member_texts.push((m_line, expr.to_string()));
            }
            if let Some(section) = wf.prompts.get(&member.id) {
                let expanded = if let Some(ws_dir) = workspace_dir {
                    expand_prompt_partials(&section.template, ws_dir)
                        .unwrap_or_else(|_| section.template.clone())
                } else {
                    section.template.clone()
                };
                member_texts.push((section.line, expanded));
            }
            let mut reported_siblings: HashSet<String> = HashSet::new();
            for (t_line, text) in &member_texts {
                for block in tmpl_block_re.captures_iter(text) {
                    let inner = &block[1];
                    for cap in step_ref_re
                        .captures_iter(inner)
                        .chain(ctx_ref_re.captures_iter(inner))
                    {
                        let ref_id = &cap[1];
                        if ref_id != member.id
                            && group_member_ids.contains(ref_id)
                            && reported_siblings.insert(ref_id.to_string())
                        {
                            diags.push(diag(
                                *t_line,
                                DiagnosticSeverity::Error,
                                "PARALLEL_SIBLING_REFERENCE",
                                format!(
                                    "Parallel group member `{}` cannot reference sibling `{ref_id}` in the same group `{}`",
                                    member.id, sp.group
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    // Reject jumps (`next`, `on_error`, `on_limit`, `branch.cases`) into non-first parallel members
    for step in &wf.steps {
        let s_line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        let mut jump_targets: Vec<&str> = Vec::new();
        if let Some(t) = step.next.as_deref() {
            jump_targets.push(t);
        }
        if let Some(t) = step.on_error.as_deref() {
            jump_targets.push(t);
        }
        if let Some(t) = step.on_limit.as_deref() {
            jump_targets.push(t);
        }
        if step.step_type == StepType::Branch {
            for t in step.cases.values() {
                jump_targets.push(t.as_str());
            }
        }
        for target in jump_targets {
            if let Some(&t_idx) = step_index.get(target) {
                if let Some(span_idx) = step_parallel_span[t_idx] {
                    let sp = &parallel_spans[span_idx];
                    if t_idx > sp.start {
                        diags.push(diag(
                            s_line,
                            DiagnosticSeverity::Error,
                            "PARALLEL_GROUP_JUMP_INTO_MIDDLE",
                            format!(
                                "Step `{}` jumps into the middle of parallel group `{}` at `{target}`; jump to first member `{}` instead",
                                step.id, sp.group, wf.steps[sp.start].id
                            ),
                        ));
                    }
                }
            }
        }
    }

    // Legacy sub-workflow output path, cross-workflow/tool output field, partial includes, & context selectors
    let wf_out_field_re =
        Regex::new(r"\{\{\s*steps\.([A-Za-z0-9_.-]+)\.output\.([A-Za-z0-9_-]+)").expect("regex");
    let ctx_sel_re = Regex::new(r"\{\{\s*context\.([A-Za-z0-9_.-]+)(\?)?\s*\}\}").expect("regex");
    let mut yaml_scan_texts: Vec<(u32, String)> = Vec::new();
    for step in &wf.steps {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        for v in step.args.values().chain(step.set_state.values()) {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            yaml_scan_texts.push((line, s));
        }
        for expr in [
            step.on.as_deref(),
            step.workflow.as_deref(),
            step.foreach.as_deref(),
            step.checkpoint_key.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            yaml_scan_texts.push((line, expr.to_string()));
        }
    }
    let mut scan_texts: Vec<(u32, String)> = Vec::new();
    for (line, text) in yaml_scan_texts {
        if has_partial_syntax(&text) {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "PARTIAL_NOT_ALLOWED_HERE",
                "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
            ));
        }
        scan_texts.push((line, text));
    }
    for section in wf.prompts.values() {
        if let Some(ws_dir) = workspace_dir {
            match expand_prompt_partials(&section.template, ws_dir) {
                Ok(expanded) => scan_texts.push((section.line, expanded)),
                Err(err) => {
                    diags.push(diag(
                        section.line,
                        DiagnosticSeverity::Error,
                        err.code(),
                        err.to_string(),
                    ));
                    scan_texts.push((section.line, section.template.clone()));
                }
            }
        } else {
            scan_texts.push((section.line, section.template.clone()));
        }
    }

    for (line, text) in &scan_texts {
        for caps in ctx_sel_re.captures_iter(text) {
            let raw = &caps[1];
            if step_index.contains_key(raw) {
                continue;
            }
            if let Some(base) = raw.strip_suffix(".last") {
                if !base.is_empty() && step_index.contains_key(base) {
                    continue;
                }
                let missing_id = if base.is_empty() { raw } else { base };
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_CONTEXT_STEP",
                    format!("Context selector references unknown step `{missing_id}`"),
                ));
            } else {
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_CONTEXT_STEP",
                    format!("Context selector references unknown step `{raw}`"),
                ));
            }
        }
        for caps in wf_out_field_re.captures_iter(text) {
            let ref_step_id = &caps[1];
            let ref_field = &caps[2];
            let Some(&idx) = step_index.get(ref_step_id) else {
                continue;
            };
            let target_step = &wf.steps[idx];
            if target_step.step_type == StepType::Tool && target_step.foreach.is_none() {
                if let Some(tool_schemas) = tool_output_schemas {
                    for tool_name in collect_tool_step_targets(target_step) {
                        if let Some(props) = tool_schemas
                            .get(tool_name)
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            if !props.contains_key(ref_field) {
                                diags.push(diag(
                                    *line,
                                    DiagnosticSeverity::Warning,
                                    "UNKNOWN_TOOL_OUTPUT_FIELD",
                                    format!(
                                        "Referenced field `{ref_field}` is not declared in tool `{tool_name}` output_schema"
                                    ),
                                ));
                            }
                        }
                    }
                }
                continue;
            }
            if target_step.step_type != StepType::Workflow {
                continue;
            }
            if matches!(
                ref_field,
                "output" | "parsed" | "trace_id" | "status" | "workflow"
            ) {
                diags.push(diag(
                    *line,
                    DiagnosticSeverity::Error,
                    "LEGACY_SUBWORKFLOW_OUTPUT_PATH",
                    format!(
                        "Legacy sub-workflow path `steps.{ref_step_id}.output.{ref_field}` is removed; use `steps.{ref_step_id}.output` (or `steps.{ref_step_id}.output.<field>`) for data and `steps.{ref_step_id}.meta.{ref_field}` for metadata"
                    ),
                ));
                continue;
            }
            if let Some(contracts) = workflow_contracts {
                let candidates = collect_workflow_step_targets(target_step);
                for callee_name in candidates {
                    if let Some(callee) = contracts.get(callee_name) {
                        if let Some(props) = callee
                            .output_schema
                            .as_ref()
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            if !props.contains_key(ref_field) {
                                diags.push(diag(
                                    *line,
                                    DiagnosticSeverity::Warning,
                                    "UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD",
                                    format!(
                                        "Referenced field `{ref_field}` is not declared in `{callee_name}` output_schema"
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    // Workflow-level output_schema compatibility check against terminal-producing steps
    if wf_output_schema_valid {
        if let Some(wf_schema) = &wf.output_schema {
            let wf_required: Vec<&str> = wf_schema
                .get("required")
                .and_then(|r| r.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();

            for (idx, step) in wf.steps.iter().enumerate() {
                let is_producing_terminal = step.terminal
                    || step.next.as_deref() == Some(END_TARGET_ID)
                    || step.step_type == StepType::End
                    || (idx + 1 == wf.steps.len()
                        && step.next.is_none()
                        && step.step_type != StepType::Branch);
                if !is_producing_terminal {
                    continue;
                }
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                match step.step_type {
                    StepType::Llm => {
                        if let Some(props) = step
                            .output_schema
                            .as_ref()
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            for req in &wf_required {
                                if !props.contains_key(*req) {
                                    diags.push(diag(
                                        line,
                                        DiagnosticSeverity::Error,
                                        "OUTPUT_SCHEMA_MISSING_REQUIRED",
                                        format!(
                                            "Terminal step `{}` output schema misses required workflow output field `{req}`",
                                            step.id
                                        ),
                                    ));
                                }
                            }
                        } else {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "OUTPUT_SCHEMA_UNVERIFIED",
                                format!(
                                    "Terminal step `{}` has no declared output schema to verify workflow `output_schema`",
                                    step.id
                                ),
                            ));
                        }
                    }
                    StepType::Workflow => {
                        let candidates = collect_workflow_step_targets(step);
                        let mut verified_any = false;
                        if let Some(contracts) = workflow_contracts {
                            for callee_name in &candidates {
                                if let Some(props) = contracts
                                    .get(*callee_name)
                                    .and_then(|c| c.output_schema.as_ref())
                                    .and_then(|s| s.get("properties"))
                                    .and_then(|p| p.as_object())
                                {
                                    verified_any = true;
                                    for req in &wf_required {
                                        if !props.contains_key(*req) {
                                            diags.push(diag(
                                                line,
                                                DiagnosticSeverity::Error,
                                                "OUTPUT_SCHEMA_MISSING_REQUIRED",
                                                format!(
                                                    "Terminal step `{}` output schema misses required workflow output field `{req}`",
                                                    step.id
                                                ),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                        if !verified_any {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "OUTPUT_SCHEMA_UNVERIFIED",
                                format!(
                                    "Terminal step `{}` has no declared output schema to verify workflow `output_schema`",
                                    step.id
                                ),
                            ));
                        }
                    }
                    StepType::Tool => {
                        let candidates = collect_tool_step_targets(step);
                        let mut verified_any = false;
                        if let Some(tool_schemas) = tool_output_schemas {
                            for tool_name in &candidates {
                                if let Some(props) = tool_schemas
                                    .get(*tool_name)
                                    .and_then(|s| s.get("properties"))
                                    .and_then(|p| p.as_object())
                                {
                                    verified_any = true;
                                    for req in &wf_required {
                                        if !props.contains_key(*req) {
                                            diags.push(diag(
                                                line,
                                                DiagnosticSeverity::Error,
                                                "OUTPUT_SCHEMA_MISSING_REQUIRED",
                                                format!(
                                                    "Terminal step `{}` output schema misses required workflow output field `{req}`",
                                                    step.id
                                                ),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                        if !verified_any {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "OUTPUT_SCHEMA_UNVERIFIED",
                                format!(
                                    "Terminal step `{}` has no declared output schema to verify workflow `output_schema`",
                                    step.id
                                ),
                            ));
                        }
                    }
                    StepType::Input => {
                        if let Some(props) = step
                            .form_schema
                            .as_ref()
                            .and_then(|s| s.get("properties"))
                            .and_then(|p| p.as_object())
                        {
                            for req in &wf_required {
                                if !props.contains_key(*req) {
                                    diags.push(diag(
                                        line,
                                        DiagnosticSeverity::Error,
                                        "OUTPUT_SCHEMA_MISSING_REQUIRED",
                                        format!(
                                            "Terminal step `{}` output schema misses required workflow output field `{req}`",
                                            step.id
                                        ),
                                    ));
                                }
                            }
                        } else {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Warning,
                                "OUTPUT_SCHEMA_UNVERIFIED",
                                format!(
                                    "Terminal step `{}` has no declared output schema to verify workflow `output_schema`",
                                    step.id
                                ),
                            ));
                        }
                    }
                    StepType::End => {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "OUTPUT_SCHEMA_UNVERIFIED",
                            format!(
                                "Terminal step `{}` has no declared output schema to verify workflow `output_schema`",
                                step.id
                            ),
                        ));
                    }
                    StepType::Branch => {}
                }
            }
        }
    }

    diags
}

fn collect_tool_step_targets(step: &StepDefinition) -> Vec<&str> {
    if let Some(static_tool) = step
        .tool
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("{{"))
    {
        return vec![static_tool];
    }
    step.cases
        .values()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.contains("{{"))
        .collect()
}

fn collect_workflow_step_targets(step: &StepDefinition) -> Vec<&str> {
    if let Some(static_wf) = step
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("{{"))
    {
        return vec![static_wf];
    }
    step.cases
        .values()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.contains("{{"))
        .collect()
}

pub fn infer_input_fields(wf: &ParsedWorkflow) -> Vec<InferredInputField> {
    infer_input_fields_with_workspace(wf, None)
}

pub fn infer_input_fields_with_workspace(
    wf: &ParsedWorkflow,
    workspace_dir: Option<&Path>,
) -> Vec<InferredInputField> {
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
        let text = if let Some(ws_dir) = workspace_dir {
            expand_prompt_partials(&section.template, ws_dir)
                .unwrap_or_else(|_| section.template.clone())
        } else {
            section.template.clone()
        };
        names.extend(extract_input_fields_from_str(&text));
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

pub fn collect_workspace_workflows(wf_dir: &Path) -> HashMap<String, ParsedWorkflow> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(wf_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = parse_workflow_markdown(&raw) {
                if !parsed.name.trim().is_empty() {
                    map.insert(parsed.name.clone(), parsed.clone());
                }
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    map.entry(stem.to_string()).or_insert(parsed);
                }
            }
        }
    }
    map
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

/// Extract all statically declared sub-workflow call targets referenced by `wf`,
/// covering `type: workflow` (`workflow:`, `cases`, `workflow_cases`) and `type: llm` (`workflows:`).
pub fn extract_workflow_call_targets(wf: &ParsedWorkflow) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    let mut push_target = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == END_TARGET_ID || trimmed.contains("{{") {
            return;
        }
        if seen.insert(trimmed.to_string()) {
            targets.push(trimmed.to_string());
        }
    };

    for step in &wf.steps {
        match step.step_type {
            StepType::Workflow => {
                if let Some(target) = step.workflow.as_deref() {
                    push_target(target);
                }
                for target in step.cases.values() {
                    push_target(target);
                }
                for target in step.legacy_workflow_cases.values() {
                    push_target(target);
                }
            }
            StepType::Llm => {
                for target in &step.workflows {
                    push_target(target);
                }
            }
            _ => {}
        }
    }
    targets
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
