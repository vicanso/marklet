use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::llm::TokenUsage;
use crate::registry::connections::SourceRecord;
use crate::registry::mcp::McpServerStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    WaitingApproval,
    WaitingInput,
    Completed,
    Failed,
    Rejected,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::WaitingApproval => "waiting_approval",
            RunStatus::WaitingInput => "waiting_input",
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Rejected => "rejected",
            RunStatus::Cancelled => "cancelled",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "queued" => RunStatus::Queued,
            "running" => RunStatus::Running,
            "waiting_approval" => RunStatus::WaitingApproval,
            "waiting_input" => RunStatus::WaitingInput,
            "completed" => RunStatus::Completed,
            "rejected" => RunStatus::Rejected,
            "cancelled" => RunStatus::Cancelled,
            _ => RunStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Expired,
}

impl ApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalStatus::Pending => "pending",
            ApprovalStatus::Approved => "approved",
            ApprovalStatus::Rejected => "rejected",
            ApprovalStatus::Expired => "expired",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "pending" => ApprovalStatus::Pending,
            "approved" => ApprovalStatus::Approved,
            "rejected" => ApprovalStatus::Rejected,
            _ => ApprovalStatus::Expired,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolCallTrace {
    pub call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_args: Option<Value>,
    #[serde(default)]
    pub edited: bool,
    pub output_summary: String,
    pub status: String,
    pub latency_ms: u64,
    pub require_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<crate::registry::connections::SourceRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executed_sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_applied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_preview: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieval_empty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchDecision {
    pub on_value: String,
    pub matched_case: String,
    pub target_step_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequestRecord {
    pub approval_id: String,
    pub trace_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub workflow_name: String,
    pub step_id: String,
    pub tool_name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_args: Option<Value>,
    pub status: ApprovalStatus,
    pub reason: Option<String>,
    pub decided_by: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
    pub expires_at: String,
    #[serde(default)]
    pub definition_changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<crate::config::actors::Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<RunOrigin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanInputRequestRecord {
    pub request_id: String,
    pub trace_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub workflow_name: String,
    pub step_id: String,
    pub form_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub expires_at: String,
    pub created_at: String,
    #[serde(default)]
    pub definition_changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<crate::config::actors::Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<RunOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_workflow: Option<String>,
}

fn default_attempts() -> u32 {
    1
}

fn default_citation_valid() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CitationRecord {
    pub id: String,
    pub source: SourceRecord,
    #[serde(default = "default_citation_valid")]
    pub valid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepExecutionRecord {
    pub id: i64,
    pub trace_id: String,
    pub step_index: usize,
    pub step_id: String,
    pub step_type: String,
    pub status: RunStatus,
    pub model: Option<String>,
    pub input_summary: String,
    pub output_text: String,
    pub output_json: Option<Value>,
    pub tool_calls: Vec<ToolCallTrace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<CitationRecord>,
    pub branch_decision: Option<BranchDecision>,
    pub token_usage: TokenUsage,
    #[serde(default)]
    pub reasoning_text: Option<String>,
    #[serde(default = "default_attempts")]
    pub attempts: u32,
    pub latency_ms: u64,
    pub error: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_group: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOrigin {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub catch_up: bool,
}

impl Default for RunOrigin {
    fn default() -> Self {
        Self {
            kind: "manual".to_string(),
            trigger_id: None,
            catch_up: false,
        }
    }
}

pub const AUTO_RUN_SUSPENSION_THRESHOLD: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowAutorunState {
    pub workspace_id: String,
    pub workflow_name: String,
    pub consecutive_failures: u32,
    pub suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure_trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutorunStreakTransition {
    pub consecutive_failures: u32,
    pub suspended: bool,
    pub newly_suspended: bool,
}

impl RunOrigin {
    pub fn new(kind: impl Into<String>, trigger_id: Option<String>) -> Self {
        Self {
            kind: kind.into(),
            trigger_id,
            catch_up: false,
        }
    }

    pub fn is_eval(&self) -> bool {
        self.kind == "eval"
    }

    pub fn is_isolated(&self) -> bool {
        matches!(self.kind.as_str(), "debug" | "eval")
    }

    pub fn is_automatic(&self) -> bool {
        matches!(self.kind.as_str(), "schedule" | "webhook" | "file_watch")
    }

    pub fn from_source(source: &str) -> Self {
        let s = source.trim().to_ascii_lowercase();
        let kind = if s == "schedule" || s.starts_with("schedule") {
            "schedule"
        } else if s == "webhook" {
            "webhook"
        } else if s == "file_watch" {
            "file_watch"
        } else if s == "mcp" {
            "mcp"
        } else if s == "a2a" {
            "a2a"
        } else if s == "api" || s == "http" || s == "cli" || s == "cli-direct" {
            "api"
        } else if s == "debug" {
            "debug"
        } else if s == "eval" {
            "eval"
        } else if s == "workflow_call"
            || s.starts_with("subworkflow:")
            || s.starts_with("workflow_tool:")
        {
            "workflow_call"
        } else {
            "manual"
        };
        Self {
            kind: kind.to_string(),
            trigger_id: None,
            catch_up: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecoveryEvent {
    pub recovered_at: String,
    pub step_id: String,
    pub step_index: usize,
    pub previous_status: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub trace_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub source: String,
    #[serde(default)]
    pub origin: RunOrigin,
    #[serde(default)]
    pub actor: crate::config::actors::Actor,
    #[serde(default)]
    pub parent_trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_owner: Option<String>,
    pub status: RunStatus,
    pub input_json: Value,
    pub final_output: Option<String>,
    pub error: Option<String>,
    pub total_tokens: TokenUsage,
    pub latency_ms: u64,
    pub started_at: String,
    pub finished_at: Option<String>,
    #[serde(default)]
    pub recovery_events: Vec<RunRecoveryEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub latest_trace_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub source: String,
    #[serde(default)]
    pub origin: RunOrigin,
    pub status: RunStatus,
    pub run_count: usize,
    pub pending_approvals: usize,
    pub input_preview: String,
    pub output_preview: String,
    pub total_tokens: TokenUsage,
    pub latency_ms: u64,
    pub started_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDetail {
    pub run: RunRecord,
    pub steps: Vec<StepExecutionRecord>,
    pub approvals: Vec<ApprovalRequestRecord>,
    pub sibling_runs: Vec<RunRecord>,
    #[serde(default)]
    pub child_runs: Vec<RunRecord>,
    #[serde(default)]
    pub definition_changed: bool,
    #[serde(default)]
    pub pending_human_inputs: Vec<HumanInputRequestRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum RunEvent {
    RunStarted {
        run: RunRecord,
    },
    StepStarted {
        trace_id: String,
        session_id: String,
        step_id: String,
        step_type: String,
        step_index: usize,
    },
    StepStreamDelta {
        trace_id: String,
        session_id: String,
        step_id: String,
        delta: String,
    },
    StepFinished {
        trace_id: String,
        session_id: String,
        step: StepExecutionRecord,
    },
    ApprovalRequested {
        approval: ApprovalRequestRecord,
        #[serde(default, skip_serializing_if = "is_false")]
        rearmed: bool,
    },
    ApprovalResolved {
        approval: ApprovalRequestRecord,
    },
    HumanInputRequested {
        request_id: String,
        trace_id: String,
        session_id: String,
        workspace_id: String,
        workflow_name: String,
        step_id: String,
        form_schema: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        expires_at: String,
        #[serde(default, skip_serializing_if = "is_false")]
        rearmed: bool,
    },
    HumanInputResolved {
        request_id: String,
        trace_id: String,
        status: String,
    },
    RunRecovered {
        trace_id: String,
        workspace_id: String,
        workflow_name: String,
        event: RunRecoveryEvent,
    },
    RunFinished {
        run: RunRecord,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        autorun_streak: Option<AutorunStreakTransition>,
    },
    AutorunStateChanged {
        workspace_id: String,
        workflow_name: String,
        state: WorkflowAutorunState,
    },
    McpStatusChanged {
        workspace_id: String,
        servers: Vec<McpServerStatus>,
    },
    A2aPeerStatusChanged {
        workspace_id: String,
        peers: Vec<crate::registry::a2a::A2aPeerStatus>,
    },
    WorkspaceChanged {
        workspace_id: String,
    },
    PanelUpdated {
        workspace_id: String,
        panel_name: String,
        revision: u64,
    },
    PanelDisposed {
        workspace_id: String,
        panel_name: String,
    },
    ServiceStatusChanged {
        workspace_id: String,
        service_id: String,
    },
    WidgetUpdated {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        widget_id: Option<String>,
    },
}
