use std::collections::{BTreeMap, HashMap};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::schedule::{NormalizedSchedule, WorkflowScheduleInput};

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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorMappingConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationKeyConfig {
    #[serde(default)]
    pub key: String,
}

pub const DEFAULT_CONVERSATION_MAX_TURNS: usize = 10;
pub const DEFAULT_CONVERSATION_TTL: &str = "24h";
pub const DEFAULT_CONVERSATION_MAX_CHARS: usize = 8_000;

fn default_conversation_compact() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationPolicyInput {
    #[serde(default)]
    pub max_turns: Option<i64>,
    #[serde(default)]
    pub ttl: Option<String>,
    #[serde(default)]
    pub max_chars: Option<i64>,
    #[serde(default)]
    pub compact: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationPolicy {
    pub max_turns: usize,
    pub ttl: String,
    pub ttl_ms: u64,
    pub max_chars: usize,
    #[serde(default = "default_conversation_compact")]
    pub compact: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRule {
    #[serde(default)]
    pub when: String,
    #[serde(default)]
    pub to: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepDefinition {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(rename = "type")]
    pub step_type: StepType,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorMappingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ConversationKeyConfig>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_schema: Option<Value>,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub cases: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<BranchRule>,
    #[serde(default, rename = "default", skip_serializing_if = "Option::is_none")]
    pub default_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citations: Option<CitationMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationMode {
    Required,
    Optional,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorMappingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ConversationKeyConfig>,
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

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowFrontmatter {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub published: bool,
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
    pub allowed_actors: Vec<String>,
    #[serde(default)]
    pub conversation: Option<ConversationPolicyInput>,
    #[serde(default)]
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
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
    #[serde(default)]
    pub inherited: bool,
}

/// Parses and validates workflow `token_budget` window and token caps.
pub fn parse_token_budget(spec: &WorkflowTokenBudgetInput) -> Result<NormalizedTokenBudget, String> {
    if matches!(spec.max_tokens, Some(0)) {
        return Err("token_budget.max_tokens must be greater than 0".to_string());
    }
    if matches!(spec.max_run_tokens, Some(0)) {
        return Err("token_budget.max_run_tokens must be greater than 0".to_string());
    }
    if spec.enabled && spec.max_tokens.is_none() && spec.max_run_tokens.is_none() {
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

/// Parses a duration string (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, and optional `<N>d`) and enforces `[min_ms, max_ms]`.
fn parse_duration_ms_inner(
    raw: &str,
    min_ms: u64,
    max_ms: u64,
    allow_days: bool,
) -> Result<(String, u64), String> {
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
    } else if allow_days && lower.ends_with('d') {
        (lower[..lower.len() - 1].trim(), 86_400_000u64)
    } else {
        let expected = if allow_days {
            "`<N>ms`, `<N>s`, `<N>m`, `<N>h`, or `<N>d`"
        } else {
            "`<N>ms`, `<N>s`, `<N>m`, or `<N>h`"
        };
        return Err(format!("invalid duration `{trimmed}` (expected {expected})"));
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

/// Parses a duration string (`<N>ms`, `<N>s`, `<N>m`, `<N>h`) and enforces `[min_ms, max_ms]`.
pub fn parse_duration_ms(raw: &str, min_ms: u64, max_ms: u64) -> Result<(String, u64), String> {
    parse_duration_ms_inner(raw, min_ms, max_ms, false)
}

/// Parses a duration string (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, `<N>d`) and enforces `[min_ms, max_ms]`.
pub fn parse_duration_with_days_ms(
    raw: &str,
    min_ms: u64,
    max_ms: u64,
) -> Result<(String, u64), String> {
    parse_duration_ms_inner(raw, min_ms, max_ms, true)
}

/// Parses and validates a `ctx.kv.set` TTL (`1s`..=`30d`, supporting `ms`, `s`, `m`, `h`, `d`).
pub fn parse_kv_ttl_ms(raw: &str) -> Result<u64, String> {
    if raw.trim().is_empty() {
        return Err("kv_ttl_required: opts.ttl is required".to_string());
    }
    parse_duration_ms_inner(raw, 1_000, 30 * 86_400_000, true)
        .map(|(_, ms)| ms)
        .map_err(|e| format!("kv_invalid_ttl: {e}"))
}

/// Default waiting window for Approval Gates and Human Input Steps without explicit timeout (24h).
pub const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 86_400_000;
/// Maximum allowed waiting window for per-tool `approval_timeout` and `type: input` step `timeout` (7d).
pub const MAX_WAIT_TIMEOUT_MS: u64 = 604_800_000;

/// Parses and validates a step-level attempt timeout (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, min 100ms, max 24h).
pub fn parse_step_timeout(raw: &str) -> Result<(String, u64), String> {
    parse_duration_ms(raw, 100, 86_400_000)
}

/// Parses and validates a `type: input` step wait timeout (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, `<N>d`, min 100ms, max 7d).
pub fn parse_input_step_timeout(raw: &str) -> Result<(String, u64), String> {
    parse_duration_ms_inner(raw, 100, MAX_WAIT_TIMEOUT_MS, true)
}

/// Parses and validates a per-tool `approval_timeout` (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, `<N>d`, min 1s, max 7d).
pub fn parse_approval_timeout(raw: &str) -> Result<(String, u64), String> {
    parse_duration_ms_inner(raw, 1_000, MAX_WAIT_TIMEOUT_MS, true)
}

/// Parses and validates a workflow-level total run timeout (`<N>ms`, `<N>s`, `<N>m`, `<N>h`, min 10s, max 24h).
pub fn parse_workflow_timeout(raw: &str) -> Result<(String, u64), String> {
    let (norm, ms) = parse_duration_ms(raw, 10_000, 86_400_000)?;
    Ok((norm, ms / 1000))
}

/// Parses and validates a conversation `ttl` duration (`1m..=30d`, supporting `ms`, `s`, `m`, `h`, `d`).
pub fn parse_conversation_ttl_ms(raw: &str) -> Result<(String, u64), String> {
    parse_duration_ms_inner(raw, 60_000, 30 * 86_400_000, true)
}

/// Parses and validates workflow frontmatter `conversation:` policy bounds.
pub fn parse_conversation_policy(
    input: &ConversationPolicyInput,
) -> Result<ConversationPolicy, String> {
    let max_turns_i64 = input
        .max_turns
        .unwrap_or(DEFAULT_CONVERSATION_MAX_TURNS as i64);
    if !(1..=50).contains(&max_turns_i64) {
        return Err(format!(
            "`max_turns` must be between 1 and 50 (got {max_turns_i64})"
        ));
    }

    let raw_ttl = match input.ttl.as_deref() {
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err("`ttl` cannot be empty".to_string());
            }
            trimmed
        }
        None => DEFAULT_CONVERSATION_TTL,
    };
    let (norm_ttl, ttl_ms) = parse_conversation_ttl_ms(raw_ttl)
        .map_err(|e| format!("invalid `ttl` (`1m..=30d` allowed): {e}"))?;

    let max_chars_i64 = input
        .max_chars
        .unwrap_or(DEFAULT_CONVERSATION_MAX_CHARS as i64);
    if !(500..=100_000).contains(&max_chars_i64) {
        return Err(format!(
            "`max_chars` must be between 500 and 100000 (got {max_chars_i64})"
        ));
    }

    Ok(ConversationPolicy {
        max_turns: max_turns_i64 as usize,
        ttl: norm_ttl,
        ttl_ms,
        max_chars: max_chars_i64 as usize,
        compact: input.compact.unwrap_or(true),
    })
}

fn default_max_tool_steps() -> usize {
    5
}

fn default_max_workflow_steps() -> usize {
    50
}

pub(super) fn default_max_depth() -> usize {
    6
}

pub(super) fn default_max_context_chars() -> usize {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub published: bool,
    pub model: Option<String>,
    #[serde(default)]
    pub is_single_prompt: bool,
    #[serde(default)]
    pub is_builtin: bool,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_actors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ConversationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_error: Option<String>,
    #[serde(default)]
    pub schedule_has_conversation: bool,
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frontmatter_images: Vec<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticTarget {
    #[default]
    Source,
    Workflow,
    Start,
    Output,
    Step {
        step_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticQuickFix {
    SetTerminal {
        step_id: String,
    },
    RemoveDisallowedFields {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step_id: Option<String>,
    },
    OpenModelSettings,
    ReconnectMcp {
        server_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDiagnostic {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub target: DiagnosticTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<DiagnosticQuickFix>,
}

impl WorkflowDiagnostic {
    pub fn source(
        span: (u32, u32, u32, u32),
        severity: DiagnosticSeverity,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            line: span.0,
            column: span.1,
            end_line: span.2,
            end_column: span.3,
            severity,
            code: code.into(),
            message: message.into(),
            target: DiagnosticTarget::Source,
            field: None,
            fix: None,
        }
    }

    pub fn targeted(
        line: u32,
        severity: DiagnosticSeverity,
        code: impl Into<String>,
        message: impl Into<String>,
        target: DiagnosticTarget,
        field: Option<&str>,
    ) -> Self {
        Self {
            line,
            column: 0,
            end_line: line,
            end_column: 80,
            severity,
            code: code.into(),
            message: message.into(),
            target,
            field: field.map(str::to_string),
            fix: None,
        }
    }

    pub fn at_line(&mut self, line: u32) -> &mut Self {
        self.line = line;
        self.end_line = line;
        self
    }

    pub fn with_fix(&mut self, fix: DiagnosticQuickFix) -> &mut Self {
        self.fix = Some(fix);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferredInputField {
    pub name: String,
    pub title: String,
    pub field_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub required: bool,
    pub description: Option<String>,
    pub default_value: Option<Value>,
    pub enum_values: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub secret: bool,
}
