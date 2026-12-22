use std::collections::BTreeMap;
use std::path::PathBuf;

use marklet_core::config::actors::Actor;
use marklet_core::config::models::{ModelConfig, ModelProviderKind, PricingCurrency};
use marklet_core::config::networks::{LocalNetInterface, NetworkProfileTestResult};
use marklet_core::config::schedule::{NormalizedScheduleRule, ScheduleFirePreview};
use marklet_core::config::schedules::ManagedServiceConfig;
use marklet_core::config::tools::{A2aPeerConfig, McpServerConfig, ToolConfig};
use marklet_core::config::workflow::{
    InferredInputField, ParsedWorkflow, TokenBudgetStatus, TriggerConfig, WorkflowDiagnostic,
};
use marklet_core::engine::events::{
    ApprovalRequestRecord, RunOrigin, RunStatus, WorkflowAutorunState,
};
use marklet_core::llm::TokenUsage;
use marklet_core::registry::a2a::A2aPeerStatus;
use marklet_core::registry::mcp::McpServerStatus;
use marklet_core::registry::UnifiedToolInfo;
use marklet_core::store::turso::{ActiveRunSummary, DailyStatsPoint, WorkflowUsageStats};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::services::ManagedServiceStatus;

pub const DEFAULT_DAEMON_PORT: u16 = 17890;
pub const DEFAULT_DEV_DAEMON_PORT: u16 = 17891;

/// Returns the default daemon port, keeping dev/test separated from production `17890`.
pub fn default_daemon_port() -> u16 {
    if let Some(port) = std::env::var("MARKLET_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
    {
        return port;
    }
    if marklet_core::store::starter::is_dev_or_test_env() {
        DEFAULT_DEV_DAEMON_PORT
    } else {
        DEFAULT_DAEMON_PORT
    }
}

/// Startup configuration for initializing `DaemonState`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub marklet_home: PathBuf,
    pub host: String,
    pub port: u16,
    pub approval_timeout_ms: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            marklet_home: marklet_core::store::starter::default_marklet_home(),
            host: "127.0.0.1".to_string(),
            port: default_daemon_port(),
            approval_timeout_ms: marklet_core::config::workflow::DEFAULT_APPROVAL_TIMEOUT_MS,
        }
    }
}

/// Metadata written to `daemon.json` for CLI and UI discovery of a running daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonDiscovery {
    pub pid: u32,
    pub url: String,
    pub port: u16,
    pub started_at: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Compact summary of a workflow's schedule configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleSummary {
    pub expression: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub catch_up: bool,
}

/// Directory listing entry for a workspace workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub file_name: String,
    pub description: Option<String>,
    pub model: Option<String>,
    pub step_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub inputs: Vec<InferredInputField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSummary>,
    #[serde(default)]
    pub triggers: Vec<TriggerConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autorun_state: Option<WorkflowAutorunState>,
    #[serde(default)]
    pub callable_as_tool: bool,
    #[serde(default)]
    pub published: bool,
    #[serde(default)]
    pub published_mcp_eligible: bool,
}

/// Full parsed markdown, diagnostics, inferred inputs, and budget state for one workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDetail {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub file_name: String,
    pub raw_markdown: String,
    pub parsed: Option<ParsedWorkflow>,
    pub inputs: Vec<InferredInputField>,
    pub diagnostics: Vec<WorkflowDiagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autorun_state: Option<WorkflowAutorunState>,
}

/// Combined registry tools, MCP statuses, A2A peers, config items, and raw YAML for a workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsOverview {
    pub tools: Vec<UnifiedToolInfo>,
    pub mcp_servers: Vec<McpServerStatus>,
    #[serde(default)]
    pub a2a_peers: Vec<A2aPeerStatus>,
    pub tool_configs: Vec<ToolConfig>,
    pub mcp_server_configs: Vec<McpServerConfig>,
    #[serde(default)]
    pub a2a_peer_configs: Vec<A2aPeerConfig>,
    pub raw_yaml: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub sandbox_allowed_hosts: Vec<String>,
    #[serde(default)]
    pub tool_used_by: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub mcp_used_by: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub a2a_used_by: BTreeMap<String, Vec<String>>,
}

/// Effective default model, configured models, and raw `models.yaml` for a workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsOverview {
    pub default: Option<String>,
    pub models: Vec<ModelConfig>,
    pub raw_yaml: String,
}

/// Per-model token usage and estimated cost rollup for `StatsOverview`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageStats {
    pub model: String,
    pub provider: Option<ModelProviderKind>,
    pub calls: usize,
    pub tokens: TokenUsage,
    pub estimated_cost: Option<f64>,
    pub currency: Option<PricingCurrency>,
}

/// Aggregated dashboard metrics across runs, tokens, costs, approvals, and daily history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsOverview {
    pub range: String,
    pub scope: String,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub rejected_runs: usize,
    pub cancelled_runs: usize,
    pub running_runs: usize,
    #[serde(default)]
    pub queued_runs: usize,
    pub waiting_approval_runs: usize,
    pub avg_latency_ms: u64,
    pub tokens: TokenUsage,
    pub estimated_cost_usd: f64,
    pub estimated_cost_cny: f64,
    pub active_runs: Vec<ActiveRunSummary>,
    pub pending_approvals: Vec<ApprovalRequestRecord>,
    pub daily: Vec<DailyStatsPoint>,
    pub by_model: Vec<ModelUsageStats>,
    pub by_workflow: Vec<WorkflowUsageStats>,
}

/// Kind discriminant for scheduled items returned by `/api/v1/schedules`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleItemKind {
    Workflow,
}

/// Configured background services, live statuses, and raw `schedules.yaml` for a workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedServicesOverview {
    pub services: Vec<ManagedServiceConfig>,
    pub service_statuses: Vec<ManagedServiceStatus>,
    pub raw_yaml: String,
}

/// Live network-gate state for a scheduled workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleNetworkStatus {
    Matched,
    Waiting,
    Unconfigured,
}

/// Configured global network profile with workflow references and current evaluation state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkProfileOverviewItem {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub cidrs: Vec<String>,
    #[serde(default)]
    pub probes: Vec<String>,
    #[serde(default)]
    pub exclude_vpn: bool,
    #[serde(default)]
    pub referenced_by: Vec<String>,
    pub status: NetworkProfileTestResult,
}

/// Machine-local network profile overview backed by `<marklet_home>/config/networks.yaml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworksOverview {
    pub path: String,
    pub raw_yaml: String,
    #[serde(default)]
    pub interfaces: Vec<LocalNetInterface>,
    #[serde(default)]
    pub networks: Vec<NetworkProfileOverviewItem>,
}

/// Live schedule status, active rule preview, and budget state for a scheduled workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleStatusItem {
    pub kind: ScheduleItemKind,
    pub item_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub target_label: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub expression: String,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub last_run_status: Option<RunStatus>,
    pub last_trace_id: Option<String>,
    pub next_run_at: Option<String>,
    #[serde(default)]
    pub rules: Vec<NormalizedScheduleRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_rule_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_rule_label: Option<String>,
    #[serde(default)]
    pub in_silent_window: bool,
    #[serde(default)]
    pub upcoming_runs: Vec<ScheduleFirePreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_skip_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_status: Option<ScheduleNetworkStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_network: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unconfigured_networks: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub catch_up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autorun_state: Option<WorkflowAutorunState>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunConversationInput {
    pub key: String,
}

/// Request payload to start a workflow run via HTTP or daemon triggers.
#[derive(Debug, Clone, Deserialize)]
pub struct StartRunRequest {
    pub workspace_id: String,
    pub workflow_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default, deserialize_with = "deserialize_optional_run_origin")]
    pub origin: Option<RunOrigin>,
    #[serde(default)]
    pub actor: Option<Actor>,
    #[serde(default)]
    pub conversation: Option<RunConversationInput>,
}

/// HTTP payload for `POST /api/v1/runs`, adding optional debug rerun-from-step fields.
#[derive(Debug, Clone, Deserialize)]
pub struct StartRunHttpRequest {
    pub workspace_id: String,
    pub workflow_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default, deserialize_with = "deserialize_optional_run_origin")]
    pub origin: Option<RunOrigin>,
    #[serde(default)]
    pub actor: Option<Actor>,
    #[serde(default)]
    pub conversation: Option<RunConversationInput>,
    #[serde(default)]
    pub from_trace_id: Option<String>,
    #[serde(default)]
    pub from_step_id: Option<String>,
}

impl StartRunHttpRequest {
    pub fn into_parts(
        self,
    ) -> Result<(StartRunRequest, Option<marklet_core::engine::runner::DebugRerunSeed>), String> {
        let trace = self
            .from_trace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let step = self
            .from_step_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let seed = match (trace, step) {
            (None, None) => None,
            (Some(from_trace_id), Some(from_step_id)) => Some(
                marklet_core::engine::runner::DebugRerunSeed {
                    from_trace_id,
                    from_step_id,
                },
            ),
            _ => {
                return Err(
                    "rerun_invalid_args: `from_trace_id` and `from_step_id` must be provided together"
                        .to_string(),
                )
            }
        };
        Ok((
            StartRunRequest {
                workspace_id: self.workspace_id,
                workflow_name: self.workflow_name,
                input: self.input,
                session_id: self.session_id,
                source: self.source,
                origin: self.origin,
                actor: self.actor,
                conversation: self.conversation,
            },
            seed,
        ))
    }
}

fn deserialize_optional_run_origin<'de, D>(deserializer: D) -> Result<Option<RunOrigin>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OriginInput {
        Kind(String),
        Full(RunOrigin),
    }

    let opt = Option::<OriginInput>::deserialize(deserializer)?;
    Ok(match opt {
        None => None,
        Some(OriginInput::Kind(raw)) => {
            let trimmed = raw.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                None
            } else {
                Some(RunOrigin {
                    kind: trimmed,
                    trigger_id: None,
                    catch_up: false,
                })
            }
        }
        Some(OriginInput::Full(mut o)) => {
            let trimmed = o.kind.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                None
            } else {
                o.kind = trimmed;
                Some(o)
            }
        }
    })
}

fn default_source() -> String {
    "http".to_string()
}

pub(crate) fn normalize_opt_string(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Snapshot of SQLite database and JSONL trace log storage consumption.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageStatsOverview {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub trace_logs_bytes: u64,
    pub trace_log_files: usize,
    pub total_bytes: u64,
    pub runs_count: usize,
    pub empty_patrol_runs_count: usize,
    pub steps_count: usize,
}

/// Summary returned after executing history pruning, trace log cleanup, and optional VACUUM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageCleanupResult {
    pub deleted_runs: usize,
    pub deleted_steps: usize,
    pub deleted_log_files: usize,
    pub freed_bytes: u64,
    pub vacuumed: bool,
    pub storage: StorageStatsOverview,
}

/// Priority-ordered state discriminant for Overview "Problem workflows" rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemWorkflowKind {
    AutorunSuspended,
    TokenBudgetExceeded,
    UnconfiguredNetwork,
    FailingStreak,
}

/// One state-derived row in Overview "Problem workflows" (strictly 1 row per Workflow).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProblemWorkflowItem {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    pub kind: ProblemWorkflowKind,
    pub consecutive_failures: u32,
    pub suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_run_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_actor: Option<Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_origin_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_status: Option<TokenBudgetStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unconfigured_networks: Vec<String>,
    #[serde(default)]
    pub has_schedule: bool,
    #[serde(default)]
    pub trigger_kinds: Vec<String>,
}

/// One healthy scheduled or trigger-only Workflow rendered under Overview "Healthy auto-runs".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthyAutorunItem {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    #[serde(default)]
    pub has_schedule: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_expression: Option<String>,
    #[serde(default)]
    pub schedule_enabled: bool,
    #[serde(default)]
    pub trigger_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_status: Option<RunStatus>,
    #[serde(default)]
    pub in_silent_window: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_status: Option<ScheduleNetworkStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
}

/// Combined state-derived problem workflows and healthy auto-runs for Overview, Sidebar, and Tray.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewProblemsResponse {
    pub problems: Vec<ProblemWorkflowItem>,
    pub healthy_autoruns: Vec<HealthyAutorunItem>,
}

/// Request payload for `POST /api/v1/workspaces/{id}/workflows/{name}/evolve`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EvolveWorkflowRequest {
    pub requirement: String,
    #[serde(default)]
    pub seed_run_id: Option<String>,
    #[serde(default)]
    pub feedback_id: Option<String>,
    #[serde(default)]
    pub gap_query: Option<String>,
    #[serde(default)]
    pub sample_input: Option<Value>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub notify_tool: Option<String>,
    #[serde(default)]
    pub notify_args: Option<Value>,
}

/// Response payload for `POST /api/v1/workspaces/{id}/workflows/{name}/evolve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvolveWorkflowResponse {
    pub trace_id: String,
    pub session_id: String,
    pub candidate_id: String,
    pub target_workflow: String,
}
