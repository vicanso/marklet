use std::collections::{BTreeSet, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::config::actors::Actor;
use crate::config::workflow::{ParsedWorkflow, StepDefinition};
use crate::store::turso::tool_kv::{KvScope, KvSetOptions};
use crate::store::turso::TursoStore;

use super::bash::ToolExecOutcome;
use super::connections::RunSourceSession;
use super::{ToolDetailedResult, UnifiedToolInfo, UnifiedToolSource};

pub const CANDIDATE_INSPECT: &str = "candidate.inspect";
pub const CANDIDATE_READ_FILE: &str = "candidate.read_file";
pub const CANDIDATE_APPLY_CHANGES: &str = "candidate.apply_changes";
pub const CANDIDATE_APPROVE_ESCALATION: &str = "candidate.approve_escalation";
pub const CANDIDATE_VERIFY: &str = "candidate.verify";
pub const CANDIDATE_PROMOTE: &str = "candidate.promote";
pub const CANDIDATE_DISCARD: &str = "candidate.discard";
pub const CANDIDATE_WORKSPACE_CATALOG: &str = "candidate.workspace_catalog";
pub const CANDIDATE_WORKSPACE_SEARCH: &str = "candidate.workspace_search";
pub const CANDIDATE_WORKSPACE_READ: &str = "candidate.workspace_read";

pub use super::builtins::{
    BUILTIN_APPROVAL as BUILTIN_APPROVAL_NAME, BUILTIN_EVOLVE as BUILTIN_EVOLVE_NAME,
};

pub(crate) const FORBIDDEN_CANDIDATE_PRIMITIVE_ERR: &str =
    "forbidden_builtin_primitive: candidate.* tools are restricted to built-in system workflows";
pub(crate) const FORBIDDEN_BUILTIN_EVOLVE_ERR: &str =
    "forbidden_builtin_evolve: `builtin.evolve` cannot be called from built-in system workflows";
pub(crate) const FORBIDDEN_BUILTIN_APPROVAL_ERR: &str =
    "forbidden_builtin_approval: `builtin.approval` cannot be called from built-in system workflows";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvolutionToolKind {
    CandidateInspect,
    CandidateReadFile,
    CandidateApplyChanges,
    CandidateApproveEscalation,
    CandidateVerify,
    CandidatePromote,
    CandidateDiscard,
    CandidateWorkspaceCatalog,
    CandidateWorkspaceSearch,
    CandidateWorkspaceRead,
    BuiltinEvolve,
    BuiltinApproval,
}

pub fn is_candidate_primitive(name: &str) -> bool {
    name.trim().starts_with("candidate.")
}

pub(crate) fn step_references_candidate_primitives(step: &StepDefinition) -> bool {
    if step.tool.as_deref().is_some_and(is_candidate_primitive) {
        return true;
    }
    if step.cases.values().any(|v| is_candidate_primitive(v)) {
        return true;
    }
    step.tools.iter().any(|t| is_candidate_primitive(t))
}

pub fn workflow_references_candidate_primitives(wf: &ParsedWorkflow) -> bool {
    wf.steps.iter().any(step_references_candidate_primitives)
}

pub fn evolution_tool_kind(name: &str) -> Option<EvolutionToolKind> {
    match name.trim() {
        CANDIDATE_INSPECT => Some(EvolutionToolKind::CandidateInspect),
        CANDIDATE_READ_FILE => Some(EvolutionToolKind::CandidateReadFile),
        CANDIDATE_APPLY_CHANGES => Some(EvolutionToolKind::CandidateApplyChanges),
        CANDIDATE_APPROVE_ESCALATION => Some(EvolutionToolKind::CandidateApproveEscalation),
        CANDIDATE_VERIFY => Some(EvolutionToolKind::CandidateVerify),
        CANDIDATE_PROMOTE => Some(EvolutionToolKind::CandidatePromote),
        CANDIDATE_DISCARD => Some(EvolutionToolKind::CandidateDiscard),
        CANDIDATE_WORKSPACE_CATALOG => Some(EvolutionToolKind::CandidateWorkspaceCatalog),
        CANDIDATE_WORKSPACE_SEARCH => Some(EvolutionToolKind::CandidateWorkspaceSearch),
        CANDIDATE_WORKSPACE_READ => Some(EvolutionToolKind::CandidateWorkspaceRead),
        BUILTIN_EVOLVE_NAME => Some(EvolutionToolKind::BuiltinEvolve),
        BUILTIN_APPROVAL_NAME => Some(EvolutionToolKind::BuiltinApproval),
        _ => None,
    }
}

pub fn candidate_tool_defs() -> Vec<UnifiedToolInfo> {
    vec![
        UnifiedToolInfo {
            name: CANDIDATE_INSPECT.to_string(),
            display_name: Some("Candidate Inspect".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Inspect target workflow, referenced scripts/tools/prompts/tests/evals, reverse callers, and optional seed run/feedback/knowledge-gap context inside an isolated Candidate.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "target_workflow"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "requirement": { "type": "string" },
                    "seed_run_id": { "type": "string" },
                    "feedback_id": { "type": "string" },
                    "gap_query": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_READ_FILE.to_string(),
            display_name: Some("Candidate Read File".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read a mutable file from an isolated Candidate staging directory.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "path"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "path": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 10_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_APPLY_CHANGES.to_string(),
            display_name: Some("Candidate Apply Changes".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Write and/or delete mutable files in an isolated Candidate and check privilege escalations.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "files_to_write": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["path", "content"],
                            "properties": {
                                "path": { "type": "string" },
                                "content": { "type": "string" }
                            }
                        }
                    },
                    "files_to_delete": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_APPROVE_ESCALATION.to_string(),
            display_name: Some("Candidate Approve Privilege Escalation".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Operator Approval Gate required before L3 trial execution when a Candidate expands host, bash, secret env, sandbox network, or approval-gate privileges.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id", "fingerprint"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "fingerprint": { "type": "string" },
                    "escalations": { "type": "array" }
                }
            }),
            output_schema: None,
            require_approval: true,
            side_effect: true,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 32_768,
        },
        UnifiedToolInfo {
            name: CANDIDATE_VERIFY.to_string(),
            display_name: Some("Candidate Verify (L1+L2+L3)".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Run three-layer verification (L1 static/call-graph, L2 tests/evals, L3 EvalSandbox trial) on a Candidate.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "seed_run_id": { "type": "string" },
                    "sample_input_json": {},
                    "trial_input_json": {}
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 180_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_PROMOTE.to_string(),
            display_name: Some("Candidate Promote to Live Workspace".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Operator Approval Gate required before atomically promoting a verified Candidate to the live workspace and recording a Revision.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "summary": { "type": "string" },
                    "diffs": { "type": "array" },
                    "verification": { "type": ["object", "null"] },
                    "unexecuted_side_effect_scripts": { "type": "array" }
                }
            }),
            output_schema: None,
            require_approval: true,
            side_effect: true,
            approval_timeout_ms: None,
            timeout_ms: 30_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_DISCARD.to_string(),
            display_name: Some("Candidate Discard".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Discard an isolated Candidate staging directory when the evolution task is cancelled or no changes are required.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["candidate_id"],
                "properties": {
                    "candidate_id": { "type": "string" },
                    "reason": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 15_000,
            max_output_chars: 16_384,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_CATALOG.to_string(),
            display_name: Some("Workspace Read-Only Catalog".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only catalog of workspace workflows, tools, scripts, prompts, tests/evals, call relationships, and optional run/workflow focus.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "target_workflow": { "type": "string" },
                    "seed_run_id": { "type": "string" }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 20_000,
            max_output_chars: 120_000,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_SEARCH.to_string(),
            display_name: Some("Workspace Read-Only Search".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only case-insensitive search across workflows, inline/config tools (`config/tools*.yaml`), scripts, and prompts.".to_string(),
            parameters: json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "scope": {
                        "type": "string",
                        "enum": ["all", "workflows", "tools", "scripts", "prompts"]
                    },
                    "max_matches": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100
                    }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 15_000,
            max_output_chars: 65_536,
        },
        UnifiedToolInfo {
            name: CANDIDATE_WORKSPACE_READ.to_string(),
            display_name: Some("Workspace Read-Only File & Tool Reader".to_string()),
            source: UnifiedToolSource::Builtin,
            description: "Read-only targeted reader for workspace workflow files, scripts, prompts, line ranges, or specific tool definitions in `config/tools*.yaml`.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "tool_name": { "type": "string" },
                    "workflow_name": { "type": "string" },
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 }
                }
            }),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 10_000,
            max_output_chars: 65_536,
        },
    ]
}

pub fn candidate_tool_info(kind: EvolutionToolKind) -> Option<UnifiedToolInfo> {
    let target_name = match kind {
        EvolutionToolKind::CandidateInspect => CANDIDATE_INSPECT,
        EvolutionToolKind::CandidateReadFile => CANDIDATE_READ_FILE,
        EvolutionToolKind::CandidateApplyChanges => CANDIDATE_APPLY_CHANGES,
        EvolutionToolKind::CandidateApproveEscalation => CANDIDATE_APPROVE_ESCALATION,
        EvolutionToolKind::CandidateVerify => CANDIDATE_VERIFY,
        EvolutionToolKind::CandidatePromote => CANDIDATE_PROMOTE,
        EvolutionToolKind::CandidateDiscard => CANDIDATE_DISCARD,
        EvolutionToolKind::CandidateWorkspaceCatalog => CANDIDATE_WORKSPACE_CATALOG,
        EvolutionToolKind::CandidateWorkspaceSearch => CANDIDATE_WORKSPACE_SEARCH,
        EvolutionToolKind::CandidateWorkspaceRead => CANDIDATE_WORKSPACE_READ,
        EvolutionToolKind::BuiltinEvolve | EvolutionToolKind::BuiltinApproval => return None,
    };
    candidate_tool_defs()
        .into_iter()
        .find(|info| info.name == target_name)
}

/// Controls whether `ToolRegistry` initiates live MCP/A2A handshakes on cache miss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoveryPolicy {
    #[default]
    LazyConnect,
    /// Enforced during `Test Case` runs so unmocked lookups never dial external peers.
    CachedOnly,
}

/// Port decoupling `Test Case` (`TestSandbox`) and `Eval Suite` (`EvalSandbox`) isolation
/// from `registry` without importing `testing` or `evals`.
pub trait ToolSandboxPort: Send + Sync {
    /// True inside a `Test Case` (`ctx.run.testMode = true` and `DiscoveryPolicy::CachedOnly`).
    fn is_test_case(&self) -> bool {
        false
    }

    /// True when host notifications (`builtin.notify`, etc.) must dry-run (`Test Case` & `Eval Suite`).
    fn dry_run_notifications(&self) -> bool {
        true
    }

    fn kv_get(&self, tool: &str, scope: KvScope, key: &str) -> Result<Option<Value>, String>;
    fn kv_set(&self, tool: &str, key: &str, val: &Value, opts: KvSetOptions) -> Result<bool, String>;
    fn kv_delete(&self, tool: &str, scope: KvScope, key: &str) -> Result<(), String>;

    fn widget_upsert(
        &self,
        workspace_id: &str,
        widget_id: &str,
        spec: &crate::widgets::WidgetCardSpec,
    ) -> Result<crate::widgets::WidgetCardRecord, String>;
    fn widget_get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<crate::widgets::WidgetCardRecord>, String>;
    fn widget_list(&self, workspace_id: &str) -> Result<Vec<crate::widgets::WidgetCardRecord>, String>;
    fn widget_remove(&self, workspace_id: &str, widget_id: &str) -> Result<bool, String>;

    /// `Eval Suite` write barrier for `TypeScript Tool` `ctx.conn(...)` mutations.
    fn intercept_connection_write(&self, _qualified_op: String, _redacted_args: Value) -> bool {
        false
    }

    /// Captures SQL rows returned by `TypeScript Tool` `ctx.conn(...).query` for `Eval Suite` checks.
    fn record_sql_rows(&self, _connection: &str, _rows: &[Value]) {}
}

/// Port decoupling `builtin.evolve`, `builtin.approval`, and `candidate.*` dispatch out of `registry`.
pub trait EvolutionToolPort: Send + Sync {
    fn execute_evolution_tool<'a>(
        &'a self,
        kind: EvolutionToolKind,
        args: &'a Value,
    ) -> Pin<Box<dyn Future<Output = ToolDetailedResult> + Send + 'a>>;
}

/// Returns the deterministic fallback error when evolution primitives are invoked outside a `Run`.
pub fn evolution_tool_outside_run_error(
    kind: EvolutionToolKind,
    duration_ms: u64,
) -> ToolDetailedResult {
    let msg = match kind {
        EvolutionToolKind::BuiltinApproval => {
            "approval_requires_workflow_run: `builtin.approval` must be executed inside a workflow run"
        }
        _ => "evolve_requires_workflow_run: `builtin.evolve` and `candidate.*` tools must be executed inside a workflow run",
    };
    ToolDetailedResult {
        outcome: ToolExecOutcome::Error(msg.to_string()),
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms,
        sql_trace: None,
    }
}

/// Port decoupling live subprocess stdout/stderr deltas (`Bash` & `Host Runtime` `TypeScript Tool`)
/// from `engine::events::RunEvent`.
pub trait ToolStreamSink: Send + Sync {
    fn on_stream_delta(&self, redacted_delta: String);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRunOrigin {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ToolConversationMeta {
    pub last_turn_run_id: Option<String>,
    pub ts_value: Value,
}

/// Explicit `Run` and `Action Step` metadata projected into `Built-in Tool`s and `TypeScript Tool` `ctx.run`.
#[derive(Debug, Clone)]
pub struct ToolRunMeta {
    pub run_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub workflow_name: String,
    pub step_id: String,
    pub attempt: u32,
    pub run_timezone: String,
    pub run_now: String,
    pub origin: Option<ToolRunOrigin>,
    pub actor: Option<Actor>,
    pub conversation: Option<ToolConversationMeta>,
    pub test_mode: bool,
}

/// Explicit per-call capability context passed into `ToolRegistry::call(...).with_context(...)`.
#[derive(Default)]
pub struct ToolCallContext<'a> {
    pub is_builtin_workflow: bool,
    /// `None` allows template secrets (`Tool Step` / standalone); `Some` enforces authorized keys (`LLM Step`).
    pub allowed_secret_keys: Option<&'a BTreeSet<String>>,
    pub a2a_task_id: Option<&'a str>,
    pub step_timeout_ms: Option<u64>,
    pub cancel_token: Option<CancellationToken>,
    pub run_meta: Option<ToolRunMeta>,
    pub source_session: Option<RunSourceSession>,
    pub store_override: Option<Arc<TursoStore>>,
    pub sandbox: Option<Arc<dyn ToolSandboxPort>>,
    pub evolution: Option<&'a dyn EvolutionToolPort>,
    pub stream_sink: Option<Arc<dyn ToolStreamSink>>,
    pub workspace_allowed_hosts_override: Option<HashSet<String>>,
}

impl<'a> ToolCallContext<'a> {
    pub fn standalone() -> Self {
        Self::default()
    }
}
