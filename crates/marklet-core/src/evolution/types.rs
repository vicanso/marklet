use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const BUILTIN_EVOLVE_WORKFLOW_NAME: &str = "builtin.evolve_workflow";
pub const BUILTIN_REVERT_WORKFLOW_NAME: &str = "builtin.revert_workflow";
pub const BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME: &str = "builtin.query_workspace";
pub const DEFAULT_MAX_REVISIONS_PER_WORKSPACE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionKind {
    Baseline,
    Manual,
    Promoted,
    Reverted,
}

impl RevisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Manual => "manual",
            Self::Promoted => "promoted",
            Self::Reverted => "reverted",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw.trim() {
            "baseline" => Self::Baseline,
            "manual" => Self::Manual,
            "promoted" => Self::Promoted,
            "reverted" => Self::Reverted,
            _ => Self::Manual,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    Staged,
    Verified,
    Promoted,
    Discarded,
    Failed,
}

impl CandidateStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Verified => "verified",
            Self::Promoted => "promoted",
            Self::Discarded => "discarded",
            Self::Failed => "failed",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw.trim() {
            "staged" => Self::Staged,
            "verified" => Self::Verified,
            "promoted" => Self::Promoted,
            "discarded" => Self::Discarded,
            "failed" => Self::Failed,
            _ => Self::Staged,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevertMode {
    UndoRevision,
    RestoreSnapshot,
}

impl RevertMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UndoRevision => "undo_revision",
            Self::RestoreSnapshot => "restore_snapshot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateFileDiff {
    pub path: String,
    pub kind: FileChangeKind,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    pub unified_diff: String,
    #[serde(default)]
    pub is_side_effect_script: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationKind {
    NewHostOrBashTool,
    RuntimeUpgradedToHost,
    NewSecretEnvBinding,
    SandboxAllowedHostsWidened,
    ApprovalGateRelaxed,
    SideEffectFlagRelaxed,
}

impl EscalationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewHostOrBashTool => "new_host_or_bash_tool",
            Self::RuntimeUpgradedToHost => "runtime_upgraded_to_host",
            Self::NewSecretEnvBinding => "new_secret_env_binding",
            Self::SandboxAllowedHostsWidened => "sandbox_allowed_hosts_widened",
            Self::ApprovalGateRelaxed => "approval_gate_relaxed",
            Self::SideEffectFlagRelaxed => "side_effect_flag_relaxed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EscalationItem {
    pub kind: EscalationKind,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscalationReport {
    #[serde(default)]
    pub items: Vec<EscalationItem>,
    #[serde(default)]
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateVerificationReport {
    pub passed: bool,
    pub verified_at: String,
    pub content_fingerprint: String,
    #[serde(default)]
    pub affected_workflows: Vec<String>,
    pub l1_passed: bool,
    #[serde(default)]
    pub l1_errors: Vec<String>,
    #[serde(default)]
    pub l1_warnings: Vec<String>,
    pub l2_passed: bool,
    #[serde(default)]
    pub l2_tests_summary: Option<Value>,
    #[serde(default)]
    pub l2_eval_regressions: Vec<String>,
    pub l3_passed: bool,
    #[serde(default)]
    pub l3_skipped_reason: Option<String>,
    #[serde(default)]
    pub l3_trial_input: Option<Value>,
    #[serde(default)]
    pub l3_trial_status: Option<String>,
    #[serde(default)]
    pub l3_trial_output: Option<String>,
    #[serde(default)]
    pub l3_trial_error: Option<String>,
    #[serde(default)]
    pub l3_intercepted_side_effects: Vec<String>,
    #[serde(default)]
    pub unexecuted_side_effect_scripts: Vec<String>,
    #[serde(default)]
    pub escalation: EscalationReport,
    pub escalation_approved: bool,
    #[serde(default)]
    pub missing_trial_input_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateDetail {
    pub candidate_id: String,
    pub workspace_id: String,
    pub target_workflow: String,
    pub status: CandidateStatus,
    pub summary: String,
    #[serde(default)]
    pub source_trace_id: Option<String>,
    #[serde(default)]
    pub revert_of_revision_id: Option<String>,
    #[serde(default)]
    pub base_revision_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub approved_escalation_fingerprint: Option<String>,
    #[serde(default)]
    pub diffs: Vec<CandidateFileDiff>,
    #[serde(default)]
    pub verification: Option<CandidateVerificationReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionSummary {
    pub revision_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub target_workflow: Option<String>,
    pub kind: RevisionKind,
    pub summary: String,
    #[serde(default)]
    pub source_trace_id: Option<String>,
    #[serde(default)]
    pub candidate_id: Option<String>,
    #[serde(default)]
    pub reverted_from_revision_id: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    pub verification_passed: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevisionDetail {
    pub revision: RevisionSummary,
    #[serde(default)]
    pub diffs: Vec<CandidateFileDiff>,
    #[serde(default)]
    pub verification: Option<CandidateVerificationReport>,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerifyCandidateOptions {
    #[serde(default)]
    pub trial_input: Option<Value>,
    #[serde(default)]
    pub seed_run_id: Option<String>,
    #[serde(default)]
    pub require_l3_trial: bool,
}
