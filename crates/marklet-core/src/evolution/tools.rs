use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Instant;

use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::config::connections::load_connections_yaml;
use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{parse_tools_yaml, ToolType, TsRuntime};
use crate::config::workflow::{
    extract_workflow_call_targets, parse_workflow_markdown, resolve_builtin_workflow,
    ParsedWorkflow, StepDefinition, StepType, BUILTIN_REVERT_WORKFLOW_NAME,
};
use crate::engine::approval::ApprovalBroker;
use crate::engine::events::RunEvent;
use crate::engine::runner::current_lease_meta;
use crate::evolution::{
    apply_candidate_changes, approve_candidate_escalation, collect_workspace_mutable_files,
    detect_candidate_escalations, discard_candidate, get_candidate, get_revision,
    is_mutable_rel_path, list_revisions, normalize_rel_path, promote_candidate,
    read_candidate_file, stage_revert_candidate, verify_candidate,
    CandidateStatus, RevertMode, RevisionKind, VerifyCandidateOptions,
};
use crate::llm::{current_llm_factory, LiveLlmAdapter, LlmProviderFactory};
use crate::registry::bash::{truncate_chars, validate_tool_args, ToolExecOutcome};
use crate::registry::builtins::{
    builtin_tool_defs, dispatch_desktop_notification, BUILTIN_APPROVAL, BUILTIN_EVOLVE,
};
use crate::registry::ts_modules::{resolve_sandbox_bundle, TsEntry};
use crate::registry::{ToolDetailedResult, ToolRegistry, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::supervisor::{
    ChatNotifyTarget, HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SnapshotSupervisorHost,
    SupervisorConfig,
};

use super::approval_chat::execute_builtin_approval_ctx;
use super::su_chat::{
    format_revert_verification_errors, format_su_help_reply, format_su_history_reply,
    is_sender_allowed, is_su_help_arg, is_su_history_arg, non_empty_str,
    normalize_builtin_optional_args, parse_string_list, parse_su_command, parse_su_query_mode,
    parse_su_revert_arg, required_str, resolve_latest_seed_run_id,
    resolve_workspace_workflow_name, validate_evolve_notify_args, validate_evolve_notify_tool,
};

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

pub use crate::registry::builtins::{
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

#[derive(Clone)]
pub(crate) struct EvolutionRunContext {
    pub workspace: WorkspaceRecord,
    pub workflow_name: String,
    pub workflow_is_builtin: bool,
    pub workflow_model: Option<String>,
    pub run_input: Value,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub store: Arc<TursoStore>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_timeout_ms: u64,
    pub trace_id: String,
    pub supervisor: Option<Weak<RunSupervisor>>,
    pub llm_factory: Option<Arc<dyn LlmProviderFactory>>,
}

tokio::task_local! {
    pub(crate) static ACTIVE_EVOLUTION_RUN_CTX: EvolutionRunContext;
}

pub(crate) fn current_evolution_run_ctx() -> Option<EvolutionRunContext> {
    ACTIVE_EVOLUTION_RUN_CTX.try_with(Clone::clone).ok()
}

pub(crate) fn resolve_active_supervisor(ctx: &EvolutionRunContext) -> Arc<RunSupervisor> {
    if let Some(sup) = ctx.supervisor.as_ref().and_then(Weak::upgrade) {
        return sup;
    }
    let lease_meta = current_lease_meta();
    let policy = match (lease_meta.executor_id, lease_meta.lease_ttl_ms) {
        (Some(exec), Some(ttl)) if exec.starts_with("cli-direct:") => LeasePolicy::Ephemeral {
            executor_id: exec,
            lease_ttl_ms: ttl,
        },
        (Some(exec), Some(ttl)) => LeasePolicy::Recoverable {
            executor_id: exec,
            lease_ttl_ms: ttl,
        },
        _ => LeasePolicy::Unleased,
    };
    let ws_path = Path::new(&ctx.workspace.path);
    let host = Arc::new(SnapshotSupervisorHost::new(
        HostWorkspaceSnapshot {
            workspace: ctx.workspace.clone(),
            workspace_config: crate::config::workspace::load_workspace_config(ws_path)
                .unwrap_or_default(),
            actors_file: crate::config::actors::load_actors_yaml(ws_path).unwrap_or_default(),
            models: ctx.models.clone(),
            default_model: ctx.default_model.clone(),
            registry: ctx.registry.clone(),
            resolver: ctx.resolver.clone(),
            redactor: ctx.redactor.clone(),
        },
        policy,
    ));
    let mut cfg = SupervisorConfig::new(ctx.resolver.marklet_home().to_path_buf())
        .with_events_and_broker(ctx.events_tx.clone(), ctx.approval_broker.clone());
    cfg.approval_timeout_ms = ctx.approval_timeout_ms;
    let llm_factory = ctx
        .llm_factory
        .clone()
        .or_else(current_llm_factory)
        .unwrap_or_else(|| Arc::new(LiveLlmAdapter));
    RunSupervisor::new(cfg, ctx.store.clone(), host, llm_factory)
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
        BUILTIN_EVOLVE => Some(EvolutionToolKind::BuiltinEvolve),
        BUILTIN_APPROVAL => Some(EvolutionToolKind::BuiltinApproval),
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

fn candidate_tool_info(kind: EvolutionToolKind) -> Option<UnifiedToolInfo> {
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

pub(crate) async fn execute_evolution_tool(
    kind: EvolutionToolKind,
    args: &Value,
) -> ToolDetailedResult {
    let t0 = Instant::now();
    let Some(ctx) = current_evolution_run_ctx() else {
        let msg = match kind {
            EvolutionToolKind::BuiltinApproval => {
                "approval_requires_workflow_run: `builtin.approval` must be executed inside a workflow run"
            }
            _ => "evolve_requires_workflow_run: `builtin.evolve` and `candidate.*` tools must be executed inside a workflow run",
        };
        return ToolDetailedResult {
            outcome: ToolExecOutcome::Error(msg.to_string()),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    };

    match kind {
        EvolutionToolKind::BuiltinEvolve => execute_builtin_evolve_ctx(&ctx, args).await,
        EvolutionToolKind::BuiltinApproval => execute_builtin_approval_ctx(&ctx, args).await,
        _ => execute_candidate_tool_ctx(&ctx, kind, args).await,
    }
}

async fn execute_candidate_tool_ctx(
    ctx: &EvolutionRunContext,
    kind: EvolutionToolKind,
    args: &Value,
) -> ToolDetailedResult {
    let t0 = Instant::now();
    if !ctx.workflow_is_builtin {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(FORBIDDEN_CANDIDATE_PRIMITIVE_ERR.to_string()),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let Some(info) = candidate_tool_info(kind) else {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(
                "unknown_candidate_primitive: unknown candidate primitive".to_string(),
            ),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    };

    if let Err(err) = validate_tool_args(&info.parameters, args) {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(err),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let res = match kind {
        EvolutionToolKind::CandidateInspect => exec_candidate_inspect(ctx, args).await,
        EvolutionToolKind::CandidateReadFile => exec_candidate_read_file(ctx, args).await,
        EvolutionToolKind::CandidateApplyChanges => exec_candidate_apply_changes(ctx, args).await,
        EvolutionToolKind::CandidateApproveEscalation => {
            exec_candidate_approve_escalation(ctx, args).await
        }
        EvolutionToolKind::CandidateVerify => exec_candidate_verify(ctx, args).await,
        EvolutionToolKind::CandidatePromote => exec_candidate_promote(ctx, args).await,
        EvolutionToolKind::CandidateDiscard => exec_candidate_discard(ctx, args).await,
        EvolutionToolKind::CandidateWorkspaceCatalog => {
            exec_candidate_workspace_catalog(ctx, args).await
        }
        EvolutionToolKind::CandidateWorkspaceSearch => {
            exec_candidate_workspace_search(ctx, args).await
        }
        EvolutionToolKind::CandidateWorkspaceRead => exec_candidate_workspace_read(ctx, args).await,
        EvolutionToolKind::BuiltinEvolve | EvolutionToolKind::BuiltinApproval => {
            Err("invalid evolution tool dispatch".to_string())
        }
    };

    let outcome = match res {
        Ok(val) => {
            let redacted = ctx.redactor.redact_json(&val);
            let serialized =
                serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| redacted.to_string());
            ToolExecOutcome::Success(serialized)
        }
        Err(err) => ToolExecOutcome::ValidationError(ctx.redactor.redact_str(&err)),
    };

    ToolDetailedResult {
        outcome,
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
        sql_trace: None,
    }
}

fn enforce_run_candidate_scope(ctx: &EvolutionRunContext, candidate_id: &str) -> Result<(), String> {
    if let Some(expected) = ctx
        .run_input
        .get("candidate_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && expected != candidate_id
    {
        return Err(format!(
            "candidate_scope_mismatch: expected candidate `{expected}`, got `{candidate_id}`"
        ));
    }
    Ok(())
}

fn candidate_staging_dir(
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
) -> std::path::PathBuf {
    marklet_home
        .join("candidates")
        .join(workspace_id)
        .join(candidate_id)
}

fn collect_partial_includes(raw: &str, out: &mut BTreeSet<String>) {
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            break;
        };
        let inner = after_open[..end].trim();
        if let Some(partial) = inner.strip_prefix('>') {
            let clean = partial.trim().trim_end_matches(".md");
            if !clean.is_empty() {
                out.insert(clean.to_string());
            }
        }
        rest = &after_open[end + 2..];
    }
}

fn find_target_workflow_entry<'a>(
    mutable_files: &'a BTreeMap<String, String>,
    target_workflow: &str,
) -> Option<(&'a str, &'a str, Option<ParsedWorkflow>)> {
    let clean = target_workflow.trim().trim_end_matches(".md");
    let direct_path = format!("workflows/{clean}.md");
    if let Some((path, content)) = mutable_files.get_key_value(&direct_path) {
        let parsed = parse_workflow_markdown(content).ok();
        return Some((path.as_str(), content.as_str(), parsed));
    }
    for (path, content) in mutable_files {
        if !path.starts_with("workflows/") || !path.ends_with(".md") {
            continue;
        }
        if let Ok(parsed) = parse_workflow_markdown(content)
            && (parsed.name == target_workflow || parsed.name == clean)
        {
            return Some((path.as_str(), content.as_str(), Some(parsed)));
        }
    }
    None
}

fn collect_workflow_referenced_tools(
    parsed: &ParsedWorkflow,
    referenced_tool_names: &mut BTreeSet<String>,
) {
    for step in &parsed.steps {
        if let Some(t) = step.tool.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            referenced_tool_names.insert(t.to_string());
        }
        for v in step.cases.values() {
            let t = v.trim();
            if !t.is_empty() && !t.contains("{{") && step.step_type == StepType::Tool {
                referenced_tool_names.insert(t.to_string());
            }
        }
        for t in &step.tools {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                referenced_tool_names.insert(trimmed.to_string());
            }
        }
    }
}

async fn exec_candidate_inspect(ctx: &EvolutionRunContext, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let target_workflow = required_str(args, "target_workflow")?;
    let marklet_home = ctx.resolver.marklet_home();

    let candidate =
        get_candidate(&ctx.store, marklet_home, &ctx.workspace.id, candidate_id).await?;
    let staging_dir = candidate_staging_dir(marklet_home, &ctx.workspace.id, candidate_id);
    let inspect_root = if staging_dir.is_dir() {
        staging_dir.as_path()
    } else {
        Path::new(&ctx.workspace.path)
    };
    let mutable_files = collect_workspace_mutable_files(inspect_root)?;

    let target_entry = find_target_workflow_entry(&mutable_files, target_workflow);
    let target_path = target_entry.as_ref().map(|(p, _, _)| (*p).to_string());
    let target_stem = target_path
        .as_deref()
        .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
        .unwrap_or_else(|| target_workflow.trim().trim_end_matches(".md"))
        .to_string();

    let mut referenced_tool_names = BTreeSet::new();
    let mut referenced_partials = BTreeSet::new();
    let mut target_parse_errors = Vec::new();
    let mut target_content: Option<String> = None;
    let mut callee_workflows: BTreeMap<String, String> = BTreeMap::new();
    let mut inspected_workflow_identities: Vec<(String, String)> = vec![(
        target_stem.clone(),
        target_workflow.trim().trim_end_matches(".md").to_string(),
    )];
    let mut visited_wf_paths: BTreeSet<String> = BTreeSet::new();
    let mut bfs_queue: VecDeque<String> = VecDeque::new();

    if let Some((t_path, content, parsed_opt)) = target_entry {
        visited_wf_paths.insert(t_path.to_string());
        target_content = Some(content.to_string());
        collect_partial_includes(content, &mut referenced_partials);
        match parsed_opt {
            Some(parsed) => {
                if !parsed.name.trim().is_empty() {
                    inspected_workflow_identities.push((target_stem.clone(), parsed.name.clone()));
                }
                collect_workflow_referenced_tools(&parsed, &mut referenced_tool_names);
                for callee_ref in extract_workflow_call_targets(&parsed) {
                    bfs_queue.push_back(callee_ref);
                }
            }
            None => {
                if let Err(diags) = parse_workflow_markdown(content) {
                    target_parse_errors = diags
                        .into_iter()
                        .map(|d| format!("line {}: [{}] {}", d.line + 1, d.code, d.message))
                        .collect();
                }
            }
        }
    }

    while let Some(callee_ref) = bfs_queue.pop_front() {
        let Some((c_path, c_content, c_parsed_opt)) =
            find_target_workflow_entry(&mutable_files, &callee_ref)
        else {
            continue;
        };
        if !visited_wf_paths.insert(c_path.to_string()) {
            continue;
        }
        callee_workflows.insert(c_path.to_string(), c_content.to_string());
        collect_partial_includes(c_content, &mut referenced_partials);
        let c_stem = Path::new(c_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if let Some(c_parsed) = c_parsed_opt {
            let c_name = if c_parsed.name.trim().is_empty() {
                c_stem.clone()
            } else {
                c_parsed.name.clone()
            };
            inspected_workflow_identities.push((c_stem, c_name));
            collect_workflow_referenced_tools(&c_parsed, &mut referenced_tool_names);
            for next_callee in extract_workflow_call_targets(&c_parsed) {
                bfs_queue.push_back(next_callee);
            }
        } else if !c_stem.is_empty() {
            inspected_workflow_identities.push((c_stem.clone(), c_stem));
        }
    }

    const MAX_INLINE_TOOLS_YAML_CHARS: usize = 24_000;
    let mut tool_yaml_files = BTreeMap::new();
    let mut omitted_large_tools_yaml_files = BTreeMap::new();
    let mut referenced_scripts = BTreeMap::new();
    let mut all_tool_configs = Vec::new();
    for (path, content) in &mutable_files {
        if path == "config/tools.yaml" || (path.starts_with("config/tools/") && path.ends_with(".yaml")) {
            let char_count = content.chars().count();
            let parsed_tf = parse_tools_yaml(content, path).ok();
            if char_count <= MAX_INLINE_TOOLS_YAML_CHARS {
                tool_yaml_files.insert(path.clone(), content.clone());
            } else {
                let tool_count = parsed_tf.as_ref().map(|tf| tf.tools.len()).unwrap_or(0);
                let mcp_servers: Vec<String> = parsed_tf
                    .as_ref()
                    .map(|tf| tf.mcp_servers.iter().map(|m| m.name.clone()).collect())
                    .unwrap_or_default();
                let sandbox_allowed_hosts: Vec<String> = parsed_tf
                    .as_ref()
                    .map(|tf| tf.sandbox_network.allowed_hosts.clone())
                    .unwrap_or_default();
                omitted_large_tools_yaml_files.insert(
                    path.clone(),
                    json!({
                        "chars": char_count,
                        "tool_count": tool_count,
                        "mcp_servers": mcp_servers,
                        "sandbox_allowed_hosts": sandbox_allowed_hosts,
                        "note": "Omitted from inline context because file exceeds inline size cap; referenced tool definitions appear in `referenced_tools`. Add new tools in modular `config/tools/<name>.yaml` files or read targeted files via `candidate.read_file`."
                    }),
                );
            }
            if let Some(tf) = parsed_tf {
                for t in tf.tools {
                    all_tool_configs.push(t);
                }
            }
        }
    }

    let mut referenced_tools = Vec::new();
    for tc in &all_tool_configs {
        let is_ref = referenced_tool_names.iter().any(|pat| {
            pat == "*"
                || pat == &tc.name
                || pat
                    .strip_suffix(".*")
                    .is_some_and(|prefix| tc.name.starts_with(&format!("{prefix}.")))
        });
        let include_tool = is_ref || !target_parse_errors.is_empty() || referenced_tool_names.is_empty();
        if include_tool {
            referenced_tools.push(tc.clone());
        }
        if let Some(script_rel) = tc.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = script_rel.replace('\\', "/").trim_start_matches("./").to_string();
            let candidates = [normalized.clone(), format!("scripts/{normalized}")];
            for key in candidates {
                if let Some(script_body) = mutable_files.get(&key) {
                    if include_tool {
                        referenced_scripts.insert(key.clone(), script_body.clone());
                        if tc.tool_type == ToolType::Ts
                            && tc.runtime.unwrap_or_default() == TsRuntime::Sandbox
                            && let Ok(bundle) = resolve_sandbox_bundle(
                                &tc.name,
                                inspect_root,
                                TsEntry::Script { rel_path: &key },
                            )
                        {
                            for mod_id in bundle.modules.keys() {
                                if let Some(mod_body) = mutable_files.get(mod_id) {
                                    referenced_scripts.insert(mod_id.clone(), mod_body.clone());
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
    }

    let mut prompt_files = BTreeMap::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("prompts/") || !path.ends_with(".md") {
            continue;
        }
        let stem = path
            .strip_prefix("prompts/")
            .unwrap_or(path)
            .trim_end_matches(".md");
        if referenced_partials.is_empty() || referenced_partials.contains(stem) {
            prompt_files.insert(path.clone(), content.clone());
        }
    }

    let mut test_and_eval_files = BTreeMap::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("workflows/")
            || (!path.ends_with(".test.yaml") && !path.ends_with(".eval.yaml"))
        {
            continue;
        }
        let matches_any = inspected_workflow_identities.iter().any(|(stem, wf_name)| {
            (!stem.is_empty()
                && (path == &format!("workflows/{stem}.test.yaml")
                    || path == &format!("workflows/{stem}.eval.yaml")))
                || (!wf_name.is_empty() && content.contains(wf_name))
        });
        if matches_any {
            test_and_eval_files.insert(path.clone(), content.clone());
        }
    }

    let mut reverse_callers = Vec::new();
    for (path, content) in &mutable_files {
        if !path.starts_with("workflows/") || !path.ends_with(".md") {
            continue;
        }
        if target_path.as_deref() == Some(path.as_str()) {
            continue;
        }
        if let Ok(other_wf) = parse_workflow_markdown(content) {
            let targets = extract_workflow_call_targets(&other_wf);
            if targets
                .iter()
                .any(|t| t == target_workflow || t == &target_stem)
            {
                reverse_callers.push(json!({
                    "workflow": other_wf.name,
                    "path": path,
                    "calls": targets,
                }));
            }
        }
    }

    let ws_path = Path::new(&ctx.workspace.path);
    let connections_summary: Vec<Value> = load_connections_yaml(ws_path)
        .map(|cf| {
            cf.connections
                .into_iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "kind": c.kind.as_str(),
                        "access": format!("{:?}", c.access).to_ascii_lowercase(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let seed_run_ctx = if let Some(seed_id) = non_empty_str(args, "seed_run_id") {
        if let Ok(Some(det)) = ctx.store.get_run_detail(seed_id).await {
            Some(summarize_run_with_children(&ctx.store, &det).await)
        } else {
            None
        }
    } else {
        None
    };

    let feedback_ctx = if let Some(fb_id) = non_empty_str(args, "feedback_id") {
        let found = ctx
            .store
            .list_feedback(&ctx.workspace.id, None, None, false, 500)
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|f| f.id == fb_id));
        if let Some(fb) = found {
            let fb_run = if non_empty_str(args, "seed_run_id").is_none() {
                if let Ok(Some(det)) = ctx.store.get_run_detail(&fb.run_id).await {
                    Some(summarize_run_with_children(&ctx.store, &det).await)
                } else {
                    None
                }
            } else {
                None
            };
            Some(json!({
                "feedback": fb,
                "run": fb_run,
            }))
        } else {
            None
        }
    } else {
        None
    };

    let gap_ctx = if let Some(gq) = non_empty_str(args, "gap_query") {
        let q_lower = gq.to_ascii_lowercase();
        let matched = ctx
            .store
            .aggregate_knowledge_gaps(&ctx.workspace.id, 30)
            .await
            .ok()
            .map(|(groups, _)| {
                groups
                    .into_iter()
                    .filter(|g| {
                        g.group_key.to_ascii_lowercase().contains(&q_lower)
                            || g.sample_question.to_ascii_lowercase().contains(&q_lower)
                    })
                    .take(5)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(json!({
            "query": gq,
            "matching_gaps": matched,
        }))
    } else {
        None
    };

    Ok(json!({
        "candidate_id": candidate.candidate_id,
        "target_workflow": target_workflow,
        "target_path": target_path,
        "target_content": target_content,
        "target_parse_errors": target_parse_errors,
        "callee_workflows": callee_workflows,
        "tools_yaml_files": tool_yaml_files,
        "omitted_large_tools_yaml_files": omitted_large_tools_yaml_files,
        "referenced_tools": referenced_tools,
        "referenced_scripts": referenced_scripts,
        "prompt_files": prompt_files,
        "test_and_eval_files": test_and_eval_files,
        "reverse_callers": reverse_callers,
        "mutable_file_paths": mutable_files.keys().cloned().collect::<Vec<_>>(),
        "readonly_context": {
            "default_model": ctx.default_model,
            "optimizer_model": ctx.workflow_model.as_deref().or(ctx.default_model.as_deref()),
            "models": ctx.models.keys().cloned().collect::<Vec<_>>(),
            "connections": connections_summary,
        },
        "seed_run": seed_run_ctx,
        "feedback": feedback_ctx,
        "knowledge_gap": gap_ctx,
    }))
}

fn summarize_steps(steps: &[crate::engine::events::StepExecutionRecord]) -> Vec<Value> {
    steps
        .iter()
        .map(|s| {
            let tool_calls: Vec<Value> = s
                .tool_calls
                .iter()
                .map(|tc| {
                    json!({
                        "tool_name": tc.tool_name,
                        "status": tc.status,
                        "output_summary": truncate_chars(&tc.output_summary, 500),
                        "child_trace_id": tc.child_trace_id,
                    })
                })
                .collect();
            json!({
                "step_id": s.step_id,
                "step_type": s.step_type,
                "status": s.status.as_str(),
                "error": s.error,
                "output_text": truncate_chars(&s.output_text, 1500),
                "tool_calls": tool_calls,
            })
        })
        .collect()
}

async fn summarize_run_with_children(
    store: &TursoStore,
    det: &crate::engine::events::RunDetail,
) -> Value {
    let descendants = store
        .list_descendant_runs(&det.run.trace_id)
        .await
        .unwrap_or_default();
    let child_runs: Vec<Value> = descendants
        .into_iter()
        .map(|(child, child_steps)| {
            json!({
                "trace_id": child.trace_id,
                "parent_trace_id": child.parent_trace_id,
                "workflow_name": child.workflow_name,
                "status": child.status.as_str(),
                "error": child.error,
                "input_json": child.input_json,
                "final_output": child.final_output.as_deref().map(|s| truncate_chars(s, 2000)),
                "steps": summarize_steps(&child_steps),
            })
        })
        .collect();

    json!({
        "trace_id": det.run.trace_id,
        "workflow_name": det.run.workflow_name,
        "status": det.run.status.as_str(),
        "error": det.run.error,
        "input_json": det.run.input_json,
        "final_output": det.run.final_output.as_deref().map(|s| truncate_chars(s, 2000)),
        "steps": summarize_steps(&det.steps),
        "child_runs": child_runs,
    })
}

async fn exec_candidate_read_file(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let path = required_str(args, "path")?;
    let content = read_candidate_file(
        &ctx.store,
        ctx.resolver.marklet_home(),
        &ctx.workspace.id,
        candidate_id,
        path,
    )
    .await?;
    Ok(json!({
        "path": path,
        "content": content,
    }))
}

async fn exec_candidate_apply_changes(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let summary_arg = non_empty_str(args, "summary").map(str::to_string);

    let mut files_to_write = BTreeMap::new();
    if let Some(raw_writes) = args.get("files_to_write") {
        match raw_writes {
            Value::Array(items) => {
                for item in items {
                    let path = item
                        .get("path")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "invalid_args: each item in `files_to_write` must have non-empty `path`"
                                .to_string()
                        })?;
                    let content = item
                        .get("content")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            format!(
                                "invalid_args: `files_to_write` entry `{path}` must have string `content`"
                            )
                        })?;
                    files_to_write.insert(path.to_string(), content.to_string());
                }
            }
            Value::Object(map) => {
                for (path, val) in map {
                    let trimmed = path.trim();
                    if trimmed.is_empty() {
                        return Err(
                            "invalid_args: `files_to_write` map keys cannot be empty".to_string()
                        );
                    }
                    let content = val.as_str().ok_or_else(|| {
                        format!(
                            "invalid_args: `files_to_write.{trimmed}` value must be a string"
                        )
                    })?;
                    files_to_write.insert(trimmed.to_string(), content.to_string());
                }
            }
            Value::Null => {}
            _ => {
                return Err(
                    "invalid_args: `files_to_write` must be an array of {path, content}"
                        .to_string(),
                );
            }
        }
    }

    let mut files_to_delete = Vec::new();
    if let Some(raw_deletes) = args.get("files_to_delete") {
        match raw_deletes {
            Value::Array(items) => {
                for item in items {
                    let p = item
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "invalid_args: `files_to_delete` entries must be non-empty strings"
                                .to_string()
                        })?;
                    files_to_delete.push(p.to_string());
                }
            }
            Value::Null => {}
            _ => {
                return Err("invalid_args: `files_to_delete` must be an array of strings".to_string());
            }
        }
    }

    let marklet_home = ctx.resolver.marklet_home();
    let detail = apply_candidate_changes(
        &ctx.store,
        marklet_home,
        &ctx.workspace.id,
        candidate_id,
        &files_to_write,
        &files_to_delete,
    )
    .await?;
    if detail.diffs.is_empty() {
        return Err(
            "no_effective_changes: candidate has zero file differences against live workspace; modify at least one mutable file or set `action` to `\"cancel\"` if no change is needed"
                .to_string(),
        );
    }
    let escalation = detect_candidate_escalations(
        &ctx.store,
        marklet_home,
        &ctx.workspace.id,
        candidate_id,
    )
    .await?;

    let already_approved = !escalation.items.is_empty()
        && detail.approved_escalation_fingerprint.as_deref()
            == Some(escalation.fingerprint.as_str());
    let needs_escalation_approval = !escalation.items.is_empty() && !already_approved;
    let effective_summary = summary_arg.unwrap_or_else(|| detail.summary.clone());

    Ok(json!({
        "candidate_id": detail.candidate_id,
        "summary": effective_summary,
        "diffs": detail.diffs,
        "escalation": escalation,
        "needs_escalation_approval": needs_escalation_approval,
    }))
}

async fn exec_candidate_approve_escalation(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let fingerprint = required_str(args, "fingerprint")?;
    let detail = approve_candidate_escalation(
        &ctx.store,
        ctx.resolver.marklet_home(),
        &ctx.workspace.id,
        candidate_id,
        fingerprint,
    )
    .await?;
    Ok(json!({
        "approved": true,
        "candidate_id": detail.candidate_id,
        "fingerprint": fingerprint,
        "status": detail.status,
    }))
}

fn parse_optional_trial_input(raw: Option<&Value>, strict: bool) -> Result<Option<Value>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    match val {
        Value::Null => Ok(None),
        Value::Object(_) => Ok(Some(val.clone())),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(parsed) if parsed.is_object() => Ok(Some(parsed)),
                Ok(_) if strict => Err(
                    "invalid_sample_input: sample_input_json must parse to a JSON object"
                        .to_string(),
                ),
                Err(e) if strict => Err(format!(
                    "invalid_sample_input: sample_input_json is not valid JSON: {e}"
                )),
                _ => Ok(None),
            }
        }
        _ if strict => Err(
            "invalid_sample_input: sample_input_json must be a JSON object".to_string(),
        ),
        _ => Ok(None),
    }
}

async fn exec_candidate_verify(ctx: &EvolutionRunContext, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let seed_run_id = non_empty_str(args, "seed_run_id").map(str::to_string);

    let sample_input = parse_optional_trial_input(args.get("sample_input_json"), true)?;
    let trial_input = if sample_input.is_some() {
        sample_input
    } else {
        parse_optional_trial_input(args.get("trial_input_json"), false)?
    };

    let marklet_home = ctx.resolver.marklet_home();
    let report = verify_candidate(
        &ctx.store,
        marklet_home,
        &ctx.workspace,
        &ctx.models,
        ctx.default_model.as_deref(),
        &ctx.resolver,
        &ctx.redactor,
        candidate_id,
        VerifyCandidateOptions {
            trial_input,
            seed_run_id,
            require_l3_trial: true,
        },
    )
    .await?;

    let detail = get_candidate(&ctx.store, marklet_home, &ctx.workspace.id, candidate_id).await?;
    let needs_sample_input =
        report.l1_passed && report.l2_passed && !report.missing_trial_input_fields.is_empty();

    Ok(json!({
        "passed": report.passed,
        "needs_sample_input": needs_sample_input,
        "missing_trial_input_fields": report.missing_trial_input_fields,
        "summary": detail.summary,
        "diffs": detail.diffs,
        "unexecuted_side_effect_scripts": report.unexecuted_side_effect_scripts,
        "report": report,
    }))
}

async fn exec_candidate_promote(ctx: &EvolutionRunContext, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let summary_override = non_empty_str(args, "summary");
    match promote_candidate(
        &ctx.store,
        ctx.resolver.marklet_home(),
        &ctx.workspace,
        candidate_id,
        summary_override,
    )
    .await
    {
        Ok(rev_detail) => serde_json::to_value(&rev_detail.revision).map_err(|e| e.to_string()),
        Err(err) => {
            if ctx.workflow_name == BUILTIN_REVERT_WORKFLOW_NAME {
                let _ = discard_candidate(
                    &ctx.store,
                    ctx.resolver.marklet_home(),
                    &ctx.workspace.id,
                    candidate_id,
                )
                .await;
            }
            Err(err)
        }
    }
}

async fn exec_candidate_discard(ctx: &EvolutionRunContext, args: &Value) -> Result<Value, String> {
    let candidate_id = required_str(args, "candidate_id")?;
    enforce_run_candidate_scope(ctx, candidate_id)?;
    let reason = non_empty_str(args, "reason").unwrap_or("");
    let marklet_home = ctx.resolver.marklet_home();
    let detail = get_candidate(&ctx.store, marklet_home, &ctx.workspace.id, candidate_id).await?;
    if detail.status != CandidateStatus::Discarded {
        discard_candidate(&ctx.store, marklet_home, &ctx.workspace.id, candidate_id).await?;
    }
    Ok(json!({
        "discarded": true,
        "candidate_id": candidate_id,
        "reason": reason,
    }))
}

fn is_tools_config_path(path: &str) -> bool {
    path == "config/tools.yaml" || (path.starts_with("config/tools/") && path.ends_with(".yaml"))
}

fn matches_workspace_search_scope(path: &str, scope: &str) -> bool {
    match scope {
        "workflows" => path.starts_with("workflows/"),
        "tools" => is_tools_config_path(path),
        "scripts" => path.starts_with("scripts/"),
        "prompts" => path.starts_with("prompts/"),
        _ => true,
    }
}

fn extract_yaml_tool_name_near_line(lines: &[&str], line_idx: usize) -> Option<String> {
    let mut pending_name: Option<String> = None;
    for i in (0..=line_idx).rev() {
        let trimmed = lines[i].trim_start();
        if trimmed == "tools:" || trimmed == "mcp_servers:" {
            break;
        }
        if let Some(after) = trimmed.strip_prefix("- name:") {
            let val = after.trim().trim_matches(|c| c == '"' || c == '\'');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        if trimmed.starts_with('-') && pending_name.is_some() {
            return pending_name;
        }
        if let Some(after) = trimmed.strip_prefix("name:") {
            let indent = lines[i].len() - trimmed.len();
            if indent <= 6 {
                let val = after.trim().trim_matches(|c| c == '"' || c == '\'');
                if !val.is_empty() {
                    pending_name = Some(val.to_string());
                }
            }
        }
    }
    pending_name
}

fn read_safe_workspace_text_file(
    ws_path: &Path,
    raw_path: &str,
) -> Result<(String, String), String> {
    let norm = normalize_rel_path(raw_path)?;
    if !is_mutable_rel_path(&norm) {
        return Err(format!(
            "forbidden_read_path: `{norm}` is outside readable workspace workflows/prompts/scripts/tools"
        ));
    }
    let canon_root = ws_path
        .canonicalize()
        .map_err(|e| format!("workspace root unreadable: {e}"))?;
    let target = ws_path.join(&norm);
    let meta = std::fs::symlink_metadata(&target)
        .map_err(|_| format!("file_not_found: `{norm}` does not exist in workspace"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "forbidden_read_path: `{norm}` must be a regular workspace file"
        ));
    }
    let canon_target = target
        .canonicalize()
        .map_err(|e| format!("path resolution failed for `{norm}`: {e}"))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!(
            "unsafe_path: `{norm}` resolves outside workspace root"
        ));
    }
    let content = std::fs::read_to_string(&canon_target)
        .map_err(|e| format!("failed to read `{norm}` as UTF-8 text: {e}"))?;
    Ok((norm, content))
}

fn slice_workspace_file_lines(
    content: &str,
    start_line_arg: Option<usize>,
    end_line_arg: Option<usize>,
) -> (usize, usize, usize, bool, bool, String) {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 {
        return (0, 1, 0, false, false, String::new());
    }
    let start_line = start_line_arg.unwrap_or(1).max(1).min(total_lines);
    let max_window = 400usize;
    let default_end = if start_line_arg.is_none() && end_line_arg.is_none() {
        start_line.saturating_add(249)
    } else {
        start_line.saturating_add(max_window - 1)
    };
    let end_line = end_line_arg
        .unwrap_or(default_end)
        .max(start_line)
        .min(start_line.saturating_add(max_window - 1))
        .min(total_lines);

    let slice = lines[start_line - 1..end_line].join("\n");
    let max_chars = 24_000usize;
    let truncated_chars = slice.chars().count() > max_chars;
    let bounded = if truncated_chars {
        truncate_chars(&slice, max_chars)
    } else {
        slice
    };
    let has_more = end_line < total_lines;
    (
        total_lines,
        start_line,
        end_line,
        has_more,
        truncated_chars,
        bounded,
    )
}

async fn exec_candidate_workspace_catalog(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let ws_path = Path::new(&ctx.workspace.path);
    let mutable_files = collect_workspace_mutable_files(ws_path)?;

    let mut workflow_entries = Vec::new();
    let mut workflow_reverse_callers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut scripts = Vec::new();
    let mut prompts = Vec::new();
    let mut tests_and_evals = Vec::new();
    let mut tools = Vec::new();

    for (path, content) in &mutable_files {
        if path.starts_with("workflows/") && path.ends_with(".md") {
            if let Ok(parsed) = parse_workflow_markdown(content) {
                if resolve_builtin_workflow(&parsed.name).is_some() {
                    continue;
                }
                let callees: Vec<String> =
                    extract_workflow_call_targets(&parsed).into_iter().collect();
                for callee in &callees {
                    workflow_reverse_callers
                        .entry(callee.clone())
                        .or_default()
                        .push(parsed.name.clone());
                }
                let mut ref_tools = BTreeSet::new();
                collect_workflow_referenced_tools(&parsed, &mut ref_tools);
                let ref_tools_vec: Vec<String> = ref_tools.into_iter().collect();
                workflow_entries.push(json!({
                    "name": parsed.name,
                    "path": path,
                    "title": parsed.title,
                    "description": parsed.description.as_deref().map(|s| truncate_chars(s.trim(), 200)),
                    "schedule": parsed.schedule.as_ref().and_then(|_| serde_json::to_value(&parsed.schedule).ok()),
                    "triggers": if parsed.triggers.is_empty() {
                        Value::Array(Vec::new())
                    } else {
                        serde_json::to_value(&parsed.triggers).unwrap_or_else(|_| Value::Array(Vec::new()))
                    },
                    "step_count": parsed.steps.len(),
                    "calls_workflows": callees,
                    "referenced_tools": ref_tools_vec,
                }));
            }
        } else if is_tools_config_path(path) {
            if let Ok(parsed_tools) = parse_tools_yaml(content, path) {
                for tool in parsed_tools.tools {
                    if tools.len() >= 250 {
                        break;
                    }
                    tools.push(json!({
                        "name": tool.name,
                        "display_name": tool.display_name,
                        "type": tool.tool_type,
                        "runtime": tool.runtime,
                        "description": truncate_chars(tool.description.trim(), 160),
                        "script": tool.script,
                        "has_inline_code": tool.code.as_deref().is_some_and(|s| !s.trim().is_empty()),
                        "connection": tool.connection,
                        "source_file": path,
                    }));
                }
            }
        } else if path.starts_with("scripts/") {
            scripts.push(path.clone());
        } else if path.starts_with("prompts/") {
            prompts.push(path.clone());
        } else if path.starts_with("workflows/")
            && (path.ends_with(".test.yaml") || path.ends_with(".eval.yaml"))
        {
            tests_and_evals.push(path.clone());
        }
    }

    let total_workflows = workflow_entries.len();
    if workflow_entries.len() > 120 {
        workflow_entries.truncate(120);
    }

    let focused_workflow = if let Some(target_hint) = non_empty_str(args, "target_workflow") {
        if let Some((wf_path, wf_raw, wf_parsed_opt)) =
            find_target_workflow_entry(&mutable_files, target_hint)
        {
            let callers = wf_parsed_opt
                .as_ref()
                .and_then(|wf| workflow_reverse_callers.get(&wf.name))
                .cloned()
                .unwrap_or_default();
            let step_ids: Vec<String> = wf_parsed_opt
                .as_ref()
                .map(|wf| wf.steps.iter().map(|s| s.id.clone()).collect())
                .unwrap_or_default();
            Some(json!({
                "path": wf_path,
                "name": wf_parsed_opt.as_ref().map(|w| w.name.as_str()).unwrap_or(target_hint),
                "step_ids": step_ids,
                "reverse_callers": callers,
                "content_preview": truncate_chars(wf_raw, 4000),
            }))
        } else {
            Some(json!({
                "requested": target_hint,
                "found": false,
            }))
        }
    } else {
        None
    };

    let seed_run_ctx = if let Some(seed_id) = non_empty_str(args, "seed_run_id") {
        if let Ok(Some(det)) = ctx.store.get_run_detail(seed_id).await {
            Some(summarize_run_with_children(&ctx.store, &det).await)
        } else {
            None
        }
    } else {
        None
    };

    Ok(json!({
        "workspace_id": ctx.workspace.id,
        "workspace_name": ctx.workspace.name,
        "question": non_empty_str(args, "question").unwrap_or(""),
        "total_workflows": total_workflows,
        "workflows": workflow_entries,
        "tools": tools,
        "scripts": scripts,
        "prompts": prompts,
        "tests_and_evals": tests_and_evals,
        "focused_workflow": focused_workflow,
        "seed_run": seed_run_ctx,
    }))
}

async fn exec_candidate_workspace_search(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let query = required_str(args, "query")?;
    let scope = non_empty_str(args, "scope").unwrap_or("all");
    let max_matches = args
        .get("max_matches")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 100))
        .unwrap_or(25);

    let ws_path = Path::new(&ctx.workspace.path);
    let mutable_files = collect_workspace_mutable_files(ws_path)?;
    let query_lower = query.to_ascii_lowercase();

    let mut searched_files = 0usize;
    let mut workflow_names_by_path: BTreeMap<String, String> = BTreeMap::new();
    let mut filtered_files: Vec<(&str, &str)> = Vec::new();
    for (path, content) in &mutable_files {
        if !matches_workspace_search_scope(path, scope) {
            continue;
        }
        if path.starts_with("workflows/")
            && path.ends_with(".md")
            && let Ok(parsed) = parse_workflow_markdown(content)
        {
            if resolve_builtin_workflow(&parsed.name).is_some() {
                continue;
            }
            workflow_names_by_path.insert(path.clone(), parsed.name);
        }
        searched_files += 1;
        filtered_files.push((path.as_str(), content.as_str()));
    }

    let make_hit = |path: &str,
                    lines: &[&str],
                    idx: usize,
                    match_kind: &str,
                    score: usize|
     -> Value {
        let start = idx.saturating_sub(2);
        let end = (idx + 2).min(lines.len().saturating_sub(1));
        let snippet_raw = lines[start..=end].join("\n");
        let hint_tool_name = if is_tools_config_path(path) {
            extract_yaml_tool_name_near_line(lines, idx)
        } else {
            None
        };
        let hint_workflow_name = workflow_names_by_path.get(path).cloned();
        json!({
            "path": path,
            "line": idx + 1,
            "end_line": end + 1,
            "match_kind": match_kind,
            "score": score,
            "hint_workflow_name": hint_workflow_name,
            "hint_tool_name": hint_tool_name,
            "snippet": truncate_chars(&snippet_raw, 800),
        })
    };

    let mut hits: Vec<Value> = Vec::new();
    let mut total_matches = 0usize;

    for (path, content) in &filtered_files {
        let lines: Vec<&str> = content.lines().collect();
        let mut file_hits = 0usize;
        let mut next_allowed_idx = 0usize;
        for (idx, line) in lines.iter().enumerate() {
            if idx < next_allowed_idx {
                continue;
            }
            if line.to_ascii_lowercase().contains(&query_lower) {
                total_matches += 1;
                if file_hits < 6 && hits.len() < max_matches {
                    hits.push(make_hit(path, &lines, idx, "exact", 100));
                    file_hits += 1;
                }
                next_allowed_idx = idx.saturating_add(3);
            }
        }
    }

    if hits.is_empty() {
        let tokens: Vec<String> = query
            .split(|c: char| c.is_whitespace() || matches!(c, '，' | '、' | ',' | ';' | '；'))
            .map(str::trim)
            .filter(|t| t.chars().count() >= 2)
            .map(|t| t.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        if !tokens.is_empty() {
            let mut scored: Vec<(usize, Value)> = Vec::new();
            for (path, content) in &filtered_files {
                let lines: Vec<&str> = content.lines().collect();
                let mut file_hits = 0usize;
                let mut next_allowed_idx = 0usize;
                for (idx, line) in lines.iter().enumerate() {
                    if idx < next_allowed_idx {
                        continue;
                    }
                    let lower_line = line.to_ascii_lowercase();
                    let matched_tokens = tokens
                        .iter()
                        .filter(|tok| lower_line.contains(tok.as_str()))
                        .count();
                    if matched_tokens > 0 {
                        total_matches += 1;
                        if file_hits < 5 {
                            scored.push((
                                matched_tokens,
                                make_hit(path, &lines, idx, "tokens", matched_tokens),
                            ));
                            file_hits += 1;
                        }
                        next_allowed_idx = idx.saturating_add(3);
                    }
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0));
            hits = scored
                .into_iter()
                .take(max_matches)
                .map(|(_, val)| val)
                .collect();
        }
    }

    Ok(json!({
        "query": query,
        "scope": scope,
        "searched_files": searched_files,
        "total_matches": total_matches,
        "truncated": total_matches > hits.len(),
        "matches": hits,
    }))
}

async fn exec_candidate_workspace_read(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, String> {
    let ws_path = Path::new(&ctx.workspace.path);
    let path_arg = non_empty_str(args, "path");
    let tool_name_arg = non_empty_str(args, "tool_name");
    let workflow_name_arg = non_empty_str(args, "workflow_name");
    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);

    if let Some(tool_name) = tool_name_arg {
        let mutable_files = collect_workspace_mutable_files(ws_path)?;
        let mut exact_match: Option<(String, Value)> = None;
        let mut ci_match: Option<(String, Value)> = None;
        let mut partial_names = Vec::new();
        let target_lower = tool_name.to_ascii_lowercase();

        for (path, content) in &mutable_files {
            if !is_tools_config_path(path) {
                continue;
            }
            let Ok(parsed_tools) = parse_tools_yaml(content, path) else {
                continue;
            };
            for tool in parsed_tools.tools {
                if tool.name == tool_name {
                    let val = serde_json::to_value(&tool).map_err(|e| e.to_string())?;
                    exact_match = Some((path.clone(), val));
                    break;
                }
                if ci_match.is_none() && tool.name.eq_ignore_ascii_case(tool_name) {
                    let val = serde_json::to_value(&tool).map_err(|e| e.to_string())?;
                    ci_match = Some((path.clone(), val));
                } else if tool.name.to_ascii_lowercase().contains(&target_lower)
                    && partial_names.len() < 10
                {
                    partial_names.push(tool.name);
                }
            }
            if exact_match.is_some() {
                break;
            }
        }

        if let Some((source_file, tool_val)) = exact_match.or(ci_match) {
            return Ok(json!({
                "mode": "tool",
                "source_file": source_file,
                "tool": tool_val,
            }));
        }
        return Err(format!(
            "tool_not_found: `{tool_name}` not found in `config/tools*.yaml`{}",
            if partial_names.is_empty() {
                String::new()
            } else {
                format!(" (similar tools: {})", partial_names.join(", "))
            }
        ));
    }

    if let Some(raw_path) = path_arg {
        let (norm, content) = read_safe_workspace_text_file(ws_path, raw_path)?;
        let (total_lines, s_line, e_line, has_more, truncated, bounded) =
            slice_workspace_file_lines(&content, start_line, end_line);
        return Ok(json!({
            "mode": "file",
            "path": norm,
            "total_lines": total_lines,
            "start_line": s_line,
            "end_line": e_line,
            "has_more": has_more,
            "truncated": truncated,
            "content": bounded,
        }));
    }

    if let Some(wf_name) = workflow_name_arg {
        if resolve_builtin_workflow(wf_name).is_some() {
            return Err(format!(
                "forbidden_read_path: built-in workflow `{wf_name}` cannot be inspected as a workspace file"
            ));
        }
        let mutable_files = collect_workspace_mutable_files(ws_path)?;
        let Some((wf_path, content, parsed_opt)) =
            find_target_workflow_entry(&mutable_files, wf_name)
        else {
            return Err(format!("workflow `{wf_name}` not found in workspace"));
        };
        let canonical = parsed_opt
            .as_ref()
            .map(|w| w.name.as_str())
            .unwrap_or(wf_name);
        if resolve_builtin_workflow(canonical).is_some() {
            return Err(format!(
                "forbidden_read_path: built-in workflow `{canonical}` cannot be inspected as a workspace file"
            ));
        }
        let (total_lines, s_line, e_line, has_more, truncated, bounded) =
            slice_workspace_file_lines(content, start_line, end_line);
        return Ok(json!({
            "mode": "workflow",
            "workflow_name": canonical,
            "path": wf_path,
            "total_lines": total_lines,
            "start_line": s_line,
            "end_line": e_line,
            "has_more": has_more,
            "truncated": truncated,
            "content": bounded,
        }));
    }

    Err("invalid_args: provide at least one of `path`, `tool_name`, or `workflow_name`".to_string())
}

async fn execute_builtin_evolve_ctx(ctx: &EvolutionRunContext, args: &Value) -> ToolDetailedResult {
    let t0 = Instant::now();
    if ctx.workflow_is_builtin {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(FORBIDDEN_BUILTIN_EVOLVE_ERR.to_string()),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let effective_args = if let Some(def) = builtin_tool_defs()
        .into_iter()
        .find(|d| d.name == BUILTIN_EVOLVE)
    {
        let normalized = normalize_builtin_optional_args(&def.parameters, args);
        if let Err(err) = validate_tool_args(&def.parameters, &normalized) {
            return ToolDetailedResult {
                outcome: ToolExecOutcome::ValidationError(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: t0.elapsed().as_millis() as u64,
                sql_trace: None,
            };
        }
        normalized
    } else {
        args.clone()
    };

    let outcome = match execute_builtin_evolve_inner(ctx, &effective_args).await {
        Ok(val) => {
            let redacted = ctx.redactor.redact_json(&val);
            ToolExecOutcome::Success(redacted.to_string())
        }
        Err((is_validation, msg)) => {
            if is_validation {
                ToolExecOutcome::ValidationError(msg)
            } else {
                ToolExecOutcome::Error(msg)
            }
        }
    };

    ToolDetailedResult {
        outcome,
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
        sql_trace: None,
    }
}

async fn execute_builtin_evolve_inner(
    ctx: &EvolutionRunContext,
    args: &Value,
) -> Result<Value, (bool, String)> {
    let sender = non_empty_str(args, "sender").unwrap_or("").trim().to_string();
    let allowed_senders = parse_string_list(args.get("allowed_senders"));
    if !is_sender_allowed(&sender, &allowed_senders) {
        return Ok(json!({
            "dispatched": false,
            "should_reply": false,
            "action": "skipped",
            "skipped_reason": "unauthorized_sender",
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": "",
            "requirement": "",
            "seed_run_id": "",
            "reply_message": "",
        }));
    }

    let raw_cmd = non_empty_str(args, "command");
    let raw_req = non_empty_str(args, "requirement");
    let parsed = raw_cmd.or(raw_req).map(parse_su_command);
    let cmd_target = parsed.as_ref().and_then(|p| p.target_workflow.as_deref());
    let effective_arg = parsed
        .as_ref()
        .map(|p| p.requirement.trim())
        .unwrap_or("")
        .to_string();

    let wf_dir = Path::new(&ctx.workspace.path).join("workflows");
    let raw_default = non_empty_str(args, "default_workflow").unwrap_or(ctx.workflow_name.as_str());
    let default_target = resolve_workspace_workflow_name(&wf_dir, raw_default)
        .unwrap_or_else(|_| raw_default.to_string());

    if is_su_help_arg(&effective_arg) {
        let reply_message = format_su_help_reply(&wf_dir, &default_target);
        return Ok(json!({
            "dispatched": false,
            "should_reply": true,
            "action": "help",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": default_target,
            "requirement": effective_arg,
            "seed_run_id": "",
            "reply_message": reply_message,
        }));
    }

    if is_su_history_arg(&effective_arg) {
        let (reply_message, pending_count, revision_count) = format_su_history_reply(
            &ctx.store,
            ctx.resolver.marklet_home(),
            &ctx.workspace.id,
        )
        .await
        .map_err(|e| (false, e))?;
        return Ok(json!({
            "dispatched": false,
            "should_reply": true,
            "action": "history",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": "",
            "session_id": "",
            "target_workflow": "",
            "requirement": effective_arg,
            "seed_run_id": "",
            "pending_count": pending_count,
            "revision_count": revision_count,
            "reply_message": reply_message,
        }));
    }

    let (notify_tool, notify_args) = validate_evolve_notify_args(args)?;
    if let Some(ref tool) = notify_tool {
        validate_evolve_notify_tool(&ctx.registry, tool, notify_args.as_ref())
            .await
            .map_err(|e| (true, e))?;
    }
    let build_notify = |label: &str| -> Option<ChatNotifyTarget> {
        notify_tool.as_ref().map(|tool| ChatNotifyTarget {
            label_workflow: label.to_string(),
            notify_tool: tool.clone(),
            notify_args: notify_args.clone(),
        })
    };

    // Mode C — Validated Chat-Gated Revert
    if let Some(explicit_rev_opt) = parse_su_revert_arg(&effective_arg) {
        let (rev_id, mode, rev_summary) = match explicit_rev_opt {
            Some(id) => match get_revision(&ctx.store, &ctx.workspace.id, &id).await {
                Ok(det) => {
                    let m = if matches!(
                        det.revision.kind,
                        RevisionKind::Baseline | RevisionKind::Manual
                    ) {
                        RevertMode::RestoreSnapshot
                    } else {
                        RevertMode::UndoRevision
                    };
                    (det.revision.revision_id, m, det.revision.summary)
                }
                Err(err) => {
                    let reply_message = format!(
                        "### `/su` 版本回退已阻止\n\n目标版本：`{id}`\n原因：{err}\n在线工作流文件未做任何修改；可发送 `/su 历史` 查看可回退版本。\n🌳 [AI]"
                    );
                    return Ok(json!({
                        "dispatched": false,
                        "should_reply": true,
                        "action": "revert_blocked",
                        "skipped_reason": "revision_not_found",
                        "sender": sender,
                        "candidate_id": "",
                        "trace_id": "",
                        "session_id": "",
                        "target_workflow": "",
                        "revision_id": id,
                        "requirement": effective_arg,
                        "seed_run_id": "",
                        "reply_message": reply_message,
                    }));
                }
            },
            None => {
                let revs = list_revisions(&ctx.store, &ctx.workspace.id, None, 50)
                    .await
                    .map_err(|e| (false, e))?;
                let Some(chosen) = revs
                    .iter()
                    .find(|r| r.kind == RevisionKind::Promoted)
                    .or_else(|| revs.first())
                else {
                    let reply_message = "### `/su` 版本回退\n\n当前工作区暂无可回退的修订记录。可先通过 `/su <需求>` 完成优化上线或创建版本快照。\n🌳 [AI]".to_string();
                    return Ok(json!({
                        "dispatched": false,
                        "should_reply": true,
                        "action": "revert_empty",
                        "skipped_reason": "no_revisions",
                        "sender": sender,
                        "candidate_id": "",
                        "trace_id": "",
                        "session_id": "",
                        "target_workflow": "",
                        "revision_id": "",
                        "requirement": effective_arg,
                        "seed_run_id": "",
                        "reply_message": reply_message,
                    }));
                };
                let m = if matches!(chosen.kind, RevisionKind::Baseline | RevisionKind::Manual) {
                    RevertMode::RestoreSnapshot
                } else {
                    RevertMode::UndoRevision
                };
                (chosen.revision_id.clone(), m, chosen.summary.clone())
            }
        };

        let staged = match stage_revert_candidate(
            &ctx.store,
            ctx.resolver.marklet_home(),
            &ctx.workspace,
            &ctx.models,
            ctx.default_model.as_deref(),
            &ctx.resolver,
            &ctx.redactor,
            &rev_id,
            mode,
        )
        .await
        {
            Ok(cand) => cand,
            Err(err) => {
                let skipped = if err.starts_with("revert_conflict:") {
                    "revert_conflict"
                } else {
                    "revert_stage_error"
                };
                let reply_message = format!(
                    "### `/su` 版本回退已阻止\n\n目标版本：`{rev_id}`\n原因：{err}\n在线工作流文件未做任何修改；如因共享脚本被后续修改导致冲突，可先发送 `/su 历史` 查看修订或恢复基准快照。\n🌳 [AI]"
                );
                return Ok(json!({
                    "dispatched": false,
                    "should_reply": true,
                    "action": "revert_blocked",
                    "skipped_reason": skipped,
                    "sender": sender,
                    "candidate_id": "",
                    "trace_id": "",
                    "session_id": "",
                    "target_workflow": "",
                    "revision_id": rev_id,
                    "requirement": effective_arg,
                    "seed_run_id": "",
                    "reply_message": reply_message,
                }));
            }
        };

        let passed = staged.verification.as_ref().is_some_and(|v| v.passed);
        if !passed {
            let err_summary = format_revert_verification_errors(&staged);
            let _ = discard_candidate(
                &ctx.store,
                ctx.resolver.marklet_home(),
                &ctx.workspace.id,
                &staged.candidate_id,
            )
            .await;
            let reply_message = format!(
                "### `/su` 版本回退校验未通过（已拦截）\n\n目标版本：`{rev_id}`\n校验问题：{err_summary}\n在线工作流文件未做任何修改。\n🌳 [AI]"
            );
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "revert_blocked",
                "skipped_reason": "verification_failed",
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": staged.target_workflow,
                "revision_id": rev_id,
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        if staged.diffs.is_empty() {
            let _ = discard_candidate(
                &ctx.store,
                ctx.resolver.marklet_home(),
                &ctx.workspace.id,
                &staged.candidate_id,
            )
            .await;
            let reply_message = format!(
                "### `/su` 版本回退提示\n\n目标版本：`{rev_id}` 与当前工作区文件完全一致，无需变更。\n🌳 [AI]"
            );
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "revert_blocked",
                "skipped_reason": "no_changes",
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": staged.target_workflow,
                "revision_id": rev_id,
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        let target_wf = staged.target_workflow.clone();
        let target_display = if target_wf.trim().is_empty() {
            "(workspace snapshot)".to_string()
        } else {
            target_wf.clone()
        };
        let diff_count = staged.diffs.len();
        let cand_id = staged.candidate_id.clone();

        let sup = resolve_active_supervisor(ctx);
        let handle = sup
            .promote_staged_revert(&ctx.workspace.id, staged, &rev_id, &rev_summary)
            .maybe_notify_chat(build_notify(&target_display))
            .spawn()
            .await
            .map_err(|e| (false, e.to_string()))?;
        let trace_id = handle.initial.trace_id;
        let session_id = handle.initial.session_id;
        let candidate_id = handle.candidate_id.unwrap_or(cand_id);

        let reply_message = format!(
            "已暂存版本回退候选并校验通过（目标版本：`{rev_id}`，目标工作流：`{target_display}`，候选：`{candidate_id}`，变更文件：{diff_count} 个）。\n请管理员回复 `/授权 {candidate_id}`（或 `/授权`）确认回退上线，或回复 `/拒绝` 取消；也可到 Marklet 工作台审批。\n🌳 [AI]"
        );

        if args.get("notify").and_then(|v| v.as_bool()).unwrap_or(true) {
            let subtitle = format!("版本：{rev_id} | 候选：{candidate_id}");
            let _ = dispatch_desktop_notification(
                &candidate_id,
                "Marklet 工作流版本回退待审批",
                &subtitle,
                &reply_message,
                false,
                None,
                &ctx.redactor,
            )
            .await;
        }

        return Ok(json!({
            "dispatched": true,
            "should_reply": true,
            "action": "revert",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": candidate_id,
            "trace_id": trace_id,
            "session_id": session_id,
            "target_workflow": target_wf,
            "revision_id": rev_id,
            "requirement": effective_arg,
            "seed_run_id": "",
            "reply_message": reply_message,
        }));
    }

    // Mode Q — Read-Only Cross-Workspace Search & Logic Q&A
    if let Some(parsed_query) = parse_su_query_mode(&wf_dir, cmd_target, &effective_arg)? {
        if parsed_query.question.trim().is_empty() {
            let reply_message = "### `/su` 只读检索用法\n\n请补充要检索的关键词或问题（不会修改工作区文件，也无需审批），例如：\n- `/su 查 Team 新转派提醒 这个是哪个工作流，大致实现逻辑是什么`\n- `/su @工作流名 查 这个工作流做了什么`\n🌳 [AI]".to_string();
            return Ok(json!({
                "dispatched": false,
                "should_reply": true,
                "action": "query_help",
                "skipped_reason": Value::Null,
                "sender": sender,
                "candidate_id": "",
                "trace_id": "",
                "session_id": "",
                "target_workflow": parsed_query.target_workflow.unwrap_or_default(),
                "requirement": effective_arg,
                "seed_run_id": "",
                "reply_message": reply_message,
            }));
        }

        let explicit_target = if let Some(t) = parsed_query.target_workflow {
            Some(t)
        } else if let Some(arg_target) = non_empty_str(args, "target_workflow") {
            Some(resolve_workspace_workflow_name(&wf_dir, arg_target).map_err(|e| (true, e))?)
        } else {
            None
        };

        let seed_run_id = match non_empty_str(args, "seed_run_id") {
            Some(explicit) => Some(explicit.to_string()),
            None => match explicit_target.as_deref() {
                Some(tw) => {
                    resolve_latest_seed_run_id(&ctx.store, &ctx.workspace.id, tw, &ctx.trace_id)
                        .await
                }
                None => None,
            },
        };

        let model = non_empty_str(args, "model").map(str::to_string);
        let sup = resolve_active_supervisor(ctx);
        let handle = sup
            .query_workspace(&ctx.workspace.id, &parsed_query.question)
            .maybe_target_workflow(explicit_target.clone())
            .maybe_seed_run_id(seed_run_id.clone())
            .maybe_model(model)
            .maybe_notify_chat(build_notify(explicit_target.as_deref().unwrap_or("")))
            .spawn()
            .await
            .map_err(|e| (false, e.to_string()))?;

        let scope_label = explicit_target
            .as_deref()
            .map(|t| format!("目标：`{t}`"))
            .unwrap_or_else(|| "范围：全工作区".to_string());
        let reply_message = format!(
            "已收到工作流只读检索请求（{scope_label}），正在检索工作流与脚本逻辑，完成后将直接回复。\n🌳 [AI]"
        );

        return Ok(json!({
            "dispatched": true,
            "should_reply": true,
            "action": "query",
            "skipped_reason": Value::Null,
            "sender": sender,
            "candidate_id": "",
            "trace_id": handle.initial.trace_id,
            "session_id": handle.initial.session_id,
            "target_workflow": explicit_target.unwrap_or_default(),
            "requirement": parsed_query.question,
            "seed_run_id": seed_run_id.unwrap_or_default(),
            "reply_message": reply_message,
        }));
    }

    // Mode D — Optimization Requirement
    let raw_target = non_empty_str(args, "target_workflow")
        .or(cmd_target)
        .or_else(|| non_empty_str(args, "default_workflow"))
        .unwrap_or(ctx.workflow_name.as_str());

    let target_workflow =
        resolve_workspace_workflow_name(&wf_dir, raw_target).map_err(|e| (true, e))?;

    let seed_run_id = match non_empty_str(args, "seed_run_id") {
        Some(explicit) => Some(explicit.to_string()),
        None => {
            resolve_latest_seed_run_id(&ctx.store, &ctx.workspace.id, &target_workflow, &ctx.trace_id)
                .await
        }
    };

    let model = non_empty_str(args, "model").map(str::to_string);
    let sup = resolve_active_supervisor(ctx);
    let handle = sup
        .evolve(&ctx.workspace.id, &target_workflow, &effective_arg)
        .maybe_seed_run_id(seed_run_id.clone())
        .maybe_model(model)
        .maybe_notify_chat(build_notify(&target_workflow))
        .spawn()
        .await
        .map_err(|e| (false, e.to_string()))?;

    let trace_id = handle.initial.trace_id;
    let session_id = handle.initial.session_id;
    let candidate_id = handle.candidate_id.unwrap_or_default();

    let reply_message = format!(
        "已生成工作流优化任务（目标：{target_workflow}，候选：{candidate_id}），后台校验通过后请到 Marklet 工作台审批切换。"
    );

    if args.get("notify").and_then(|v| v.as_bool()).unwrap_or(true) {
        let subtitle = format!("目标：{target_workflow} | 候选：{candidate_id}");
        let _ = dispatch_desktop_notification(
            &candidate_id,
            "Marklet 工作流优化已触发",
            &subtitle,
            &reply_message,
            false,
            None,
            &ctx.redactor,
        )
        .await;
    }

    Ok(json!({
        "dispatched": true,
        "should_reply": true,
        "action": "evolve",
        "skipped_reason": Value::Null,
        "sender": sender,
        "candidate_id": candidate_id,
        "trace_id": trace_id,
        "session_id": session_id,
        "target_workflow": target_workflow,
        "requirement": effective_arg,
        "seed_run_id": seed_run_id.unwrap_or_default(),
        "reply_message": reply_message,
    }))
}
