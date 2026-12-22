use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::Utc;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::config::actors::Actor;
use crate::config::models::ModelConfig;
use crate::config::secrets::{extract_env_var_names, SecretRedactor, SecretResolver};
use crate::config::template::{RunContext, StepOutputValue, TemplateScope};
use crate::config::workflow::{
    NormalizedTokenBudget, ParsedWorkflow, StepDefinition, StepType, TokenBudgetStatus,
};
use crate::engine::recovery::PausableActiveTimer;
use crate::evals::EvalSandbox;
use crate::registry::{ToolRegistry, UnifiedToolInfo, UnifiedToolSource};
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::testing::TestSandbox;

use super::super::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use super::control_and_state::eval_set_state_entries;
use super::orchestrator::execute_workflow_run_with_origin;

tokio::task_local! {
    static ACTIVE_TEST_SANDBOX: Arc<TestSandbox>;
    static ACTIVE_EVAL_SANDBOX: Arc<EvalSandbox>;
    pub(super) static ACTIVE_ANCESTOR_TIMERS: Vec<Arc<PausableActiveTimer>>;
    pub(super) static ACTIVE_LEASE_META: RunLeaseMeta;
    pub(super) static ACTIVE_EVOLVE_DISPATCHER: Option<Arc<dyn EvolveDispatcher>>;
}

/// Request passed to an attached daemon `EvolveDispatcher` hook.
#[derive(Debug, Clone)]
pub struct EvolveDispatchRequest {
    pub workspace_id: String,
    pub target_workflow: String,
    pub requirement: String,
    pub seed_run_id: Option<String>,
    pub model: Option<String>,
    pub notify_tool: Option<String>,
    pub notify_args: Option<Value>,
}

/// Request passed to `EvolveDispatcher::dispatch_evolve_revert` after a revert candidate
/// has been staged and passed L1/L2 verification.
#[derive(Debug, Clone)]
pub struct EvolveRevertDispatchRequest {
    pub workspace_id: String,
    pub candidate_id: String,
    pub target_workflow: String,
    pub revision_id: String,
    pub revision_summary: String,
    pub notify_tool: Option<String>,
    pub notify_args: Option<Value>,
}

/// Result returned by an attached daemon `EvolveDispatcher` hook.
#[derive(Debug, Clone)]
pub struct EvolveDispatchResult {
    pub trace_id: String,
    pub session_id: String,
    pub candidate_id: String,
    pub target_workflow: String,
}

/// Request passed to `EvolveDispatcher::dispatch_workspace_query` for read-only `/su` Q&A.
#[derive(Debug, Clone)]
pub struct WorkspaceQueryDispatchRequest {
    pub workspace_id: String,
    pub question: String,
    pub target_workflow: Option<String>,
    pub seed_run_id: Option<String>,
    pub model: Option<String>,
    pub notify_tool: Option<String>,
    pub notify_args: Option<Value>,
}

/// Result returned by `EvolveDispatcher::dispatch_workspace_query`.
#[derive(Debug, Clone)]
pub struct WorkspaceQueryDispatchResult {
    pub trace_id: String,
    pub session_id: String,
    pub target_workflow: String,
}

/// Hook allowing `DaemonState` to manage `builtin.evolve` async runs and post-promotion hot-reloads.
pub trait EvolveDispatcher: Send + Sync {
    fn dispatch_evolve<'a>(
        &'a self,
        req: EvolveDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<EvolveDispatchResult, String>> + Send + 'a>>;

    fn dispatch_evolve_revert<'a>(
        &'a self,
        req: EvolveRevertDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<EvolveDispatchResult, String>> + Send + 'a>>;

    fn dispatch_workspace_query<'a>(
        &'a self,
        _req: WorkspaceQueryDispatchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<WorkspaceQueryDispatchResult, String>> + Send + 'a>>
    {
        Box::pin(async {
            Err("dispatch_workspace_query not supported by this dispatcher".to_string())
        })
    }

    fn reload_workspace<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

    fn cancel_run<'a>(
        &'a self,
        _trace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async { Err("cancel_run not supported by this dispatcher".to_string()) })
    }
}

pub(super) fn current_evolve_dispatcher() -> Option<Arc<dyn EvolveDispatcher>> {
    ACTIVE_EVOLVE_DISPATCHER
        .try_with(|v| v.clone())
        .ok()
        .flatten()
}

#[derive(Debug, Clone, Default)]
pub(super) struct RunLeaseMeta {
    pub(super) executor_id: Option<String>,
    pub(super) lease_ttl_ms: Option<u64>,
}

pub(super) fn current_ancestor_timers() -> Vec<Arc<PausableActiveTimer>> {
    ACTIVE_ANCESTOR_TIMERS
        .try_with(Clone::clone)
        .unwrap_or_default()
}

pub(super) fn current_lease_meta() -> RunLeaseMeta {
    ACTIVE_LEASE_META
        .try_with(Clone::clone)
        .unwrap_or_default()
}

/// Recovery metadata passed when the daemon resumes an interrupted Run via journal replay.
#[derive(Debug, Clone)]
pub struct RecoveryLaunchContext {
    pub previous_status: String,
    pub reason: String,
    pub initial_active_exec_ms: u64,
    pub started_at: String,
}

/// Debug rerun seed specifying a prior recorded run trace and target step ID to resume from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugRerunSeed {
    pub from_trace_id: String,
    pub from_step_id: String,
}

/// Seeded upstream outputs and execution cursor reconstructed by `load_debug_rerun_seed`.
#[derive(Debug, Clone)]
pub struct LoadedRerunSeed {
    pub merged_input: Value,
    pub start_cursor: usize,
    pub steps: BTreeMap<String, StepOutputValue>,
    pub step_meta: BTreeMap<String, Value>,
    pub state: serde_json::Map<String, Value>,
    pub last_output: Option<String>,
}

/// Optional lease, recovery, and daemon hook configuration for `execute_workflow_run_with_options`.
#[derive(Clone, Default)]
pub struct RunExecutionOptions {
    pub executor_id: Option<String>,
    pub lease_ttl_ms: Option<u64>,
    pub recovery: Option<RecoveryLaunchContext>,
    pub already_inserted: bool,
    pub rerun_seed: Option<DebugRerunSeed>,
    pub evolve_dispatcher: Option<Arc<dyn EvolveDispatcher>>,
}

impl fmt::Debug for RunExecutionOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunExecutionOptions")
            .field("executor_id", &self.executor_id)
            .field("lease_ttl_ms", &self.lease_ttl_ms)
            .field("recovery", &self.recovery)
            .field("already_inserted", &self.already_inserted)
            .field("rerun_seed", &self.rerun_seed)
            .field("evolve_dispatcher", &self.evolve_dispatcher.is_some())
            .finish()
    }
}

/// Loads recorded upstream step outputs from `seed.from_trace_id` up to `seed.from_step_id`
/// for debug partial replay without re-running prior steps.
pub async fn load_debug_rerun_seed(
    store: &TursoStore,
    workspace_id: &str,
    workflow: &ParsedWorkflow,
    seed: &DebugRerunSeed,
    override_input: &Value,
) -> Result<LoadedRerunSeed, String> {
    let trace_id = seed.from_trace_id.trim();
    let step_id = seed.from_step_id.trim();
    if trace_id.is_empty() || step_id.is_empty() {
        return Err("rerun_invalid_args: `from_trace_id` and `from_step_id` are required".to_string());
    }

    let step_index_map: HashMap<&str, usize> = workflow
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let Some(&start_cursor) = step_index_map.get(step_id) else {
        return Err(format!(
            "rerun_step_not_found: workflow `{}` has no step `{step_id}`",
            workflow.name
        ));
    };

    let target_step = &workflow.steps[start_cursor];
    if !matches!(target_step.step_type, StepType::Branch | StepType::End)
        && let Some(grp) = target_step.parallel.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && start_cursor > 0
        && workflow.steps[start_cursor - 1]
            .parallel
            .as_deref()
            .map(str::trim)
            == Some(grp)
    {
        return Err(format!(
            "rerun_parallel_middle: step `{step_id}` is not the first member of parallel group `{grp}`"
        ));
    }

    let detail = store
        .get_run_detail(trace_id)
        .await?
        .ok_or_else(|| format!("rerun_trace_not_found: run `{trace_id}` not found"))?;
    if detail.run.workspace_id != workspace_id || detail.run.workflow_name != workflow.name {
        return Err(format!(
            "rerun_scope_mismatch: run `{trace_id}` belongs to `{}/{}` (expected `{}/{}`)",
            detail.run.workspace_id, detail.run.workflow_name, workspace_id, workflow.name
        ));
    }

    let mut merged_input = if detail.run.input_json.is_object() {
        detail.run.input_json.clone()
    } else {
        Value::Object(serde_json::Map::new())
    };
    if let (Value::Object(base_map), Value::Object(ov_map)) = (&mut merged_input, override_input) {
        for (k, v) in ov_map {
            base_map.insert(k.clone(), v.clone());
        }
    }

    let cutoff_pos = detail.steps.iter().position(|rec| rec.step_id == step_id);
    let mut seed_ctx = RunContext {
        input: merged_input.clone(),
        ..RunContext::default()
    };
    let mut last_output: Option<String> = None;

    for (idx, rec) in detail.steps.iter().enumerate() {
        if let Some(cut) = cutoff_pos {
            if idx >= cut {
                break;
            }
        } else if step_index_map
            .get(rec.step_id.as_str())
            .is_none_or(|&wi| wi >= start_cursor)
        {
            continue;
        }
        if rec.status != RunStatus::Completed {
            continue;
        }
        let parsed = rec
            .output_json
            .clone()
            .or_else(|| serde_json::from_str::<Value>(&rec.output_text).ok());
        seed_ctx.record_step_output(
            rec.step_id.clone(),
            StepOutputValue {
                raw: rec.output_text.clone(),
                parsed,
            },
        );
        seed_ctx.record_step_meta(
            rec.step_id.clone(),
            json!({
                "status": rec.status.as_str(),
                "attempts": rec.attempts,
                "duration_ms": rec.latency_ms,
                "sources": Vec::<Value>::new(),
                "citations": rec.citations,
            }),
        );
        if !rec.output_text.is_empty() {
            last_output = Some(rec.output_text.clone());
        }
        if let Some(step_def) = step_index_map
            .get(rec.step_id.as_str())
            .and_then(|&wi| workflow.steps.get(wi))
            && !step_def.set_state.is_empty()
            && let Ok(entries) =
                eval_set_state_entries(&step_def.set_state, &TemplateScope::new(&seed_ctx))
        {
            for (k, v) in entries {
                seed_ctx.state.insert(k, v);
            }
        }
    }

    Ok(LoadedRerunSeed {
        merged_input,
        start_cursor,
        steps: seed_ctx.steps,
        step_meta: seed_ctx.step_meta,
        state: seed_ctx.state,
        last_output,
    })
}

/// Returns the active workflow test sandbox for the current async task, if any.
pub fn current_test_sandbox() -> Option<Arc<TestSandbox>> {
    ACTIVE_TEST_SANDBOX.try_with(|sb| sb.clone()).ok()
}

/// Returns the active workflow eval sandbox for the current async task, if any.
pub fn current_eval_sandbox() -> Option<Arc<EvalSandbox>> {
    ACTIVE_EVAL_SANDBOX.try_with(|eb| eb.clone()).ok()
}

/// Executes a workflow run inside the provided sealed test sandbox task-local scope.
pub async fn execute_workflow_run_in_sandbox(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    sandbox: Arc<TestSandbox>,
) -> Result<RunRecord, String> {
    ACTIVE_TEST_SANDBOX
        .scope(sandbox, Box::pin(execute_workflow_run_with_origin(params, origin)))
        .await
}

/// Executes a workflow run inside the provided live eval sandbox task-local scope.
pub async fn execute_workflow_run_in_eval_sandbox(
    params: ExecuteRunParams,
    origin: Option<RunOrigin>,
    sandbox: Arc<EvalSandbox>,
) -> Result<RunRecord, String> {
    ACTIVE_EVAL_SANDBOX
        .scope(sandbox, Box::pin(execute_workflow_run_with_origin(params, origin)))
        .await
}

pub(super) fn is_test_isolation_error(err: &str) -> bool {
    err.starts_with("unmocked_tool:")
        || err.starts_with("unmocked_side_effect_tool:")
        || err.starts_with("unmocked_llm_step:")
        || err.starts_with("unmocked_input_step:")
}

/// Runtime parameters required to execute a single workflow or sub-workflow run.
#[derive(Clone)]
pub struct ExecuteRunParams {
    pub trace_id: String,
    pub session_id: String,
    pub workspace: WorkspaceRecord,
    pub workflow: ParsedWorkflow,
    pub input: Value,
    pub source: String,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub store: Arc<TursoStore>,
    pub approval_broker: Arc<super::super::approval::ApprovalBroker>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_timeout_ms: u64,
    pub cancel_token: Option<CancellationToken>,
    pub depth: usize,
    pub parent_trace_id: Option<String>,
    pub actor: Option<Actor>,
    pub conversation_key: Option<String>,
}

fn is_json_value_empty(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

pub(super) fn classify_retrieval_empty(
    tool_name: &str,
    tool_info: Option<&UnifiedToolInfo>,
    ok: bool,
    content: &str,
) -> Option<bool> {
    if !ok {
        return None;
    }
    let trimmed = tool_name.trim();
    let is_sql = tool_info.is_some_and(|t| matches!(t.source, UnifiedToolSource::Sql { .. }))
        || (trimmed.ends_with(".query")
            && tool_info.is_none_or(|t| matches!(t.source, UnifiedToolSource::Connection { .. })));
    if is_sql {
        let parsed = serde_json::from_str::<Value>(content).ok()?;
        let empty = parsed.get("row_count").and_then(|v| v.as_u64()) == Some(0)
            || parsed
                .get("rows")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty);
        return Some(empty);
    }

    let is_conn =
        tool_info.is_none_or(|t| matches!(t.source, UnifiedToolSource::Connection { .. }));
    if is_conn && trimmed.ends_with(".list") {
        let parsed = serde_json::from_str::<Value>(content).ok()?;
        let empty = parsed.get("count").and_then(|v| v.as_u64()) == Some(0)
            || parsed
                .get("entries")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty);
        return Some(empty);
    }

    if is_conn && trimmed.ends_with(".read") {
        let Ok(parsed) = serde_json::from_str::<Value>(content) else {
            return Some(content.trim().is_empty());
        };
        let empty = match parsed.get("kind").and_then(|v| v.as_str()) {
            Some("table") => {
                parsed.get("row_count").and_then(|v| v.as_u64()) == Some(0)
                    || parsed
                        .get("rows")
                        .and_then(|v| v.as_array())
                        .is_some_and(Vec::is_empty)
            }
            Some("text") => parsed
                .get("content")
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.trim().is_empty()),
            Some("json") => is_json_value_empty(parsed.get("value").unwrap_or(&Value::Null)),
            _ => {
                if let Some(rc) = parsed.get("row_count").and_then(|v| v.as_u64()) {
                    rc == 0
                } else if let Some(rows) = parsed.get("rows").and_then(|v| v.as_array()) {
                    rows.is_empty()
                } else if let Some(txt) = parsed.get("content").and_then(|v| v.as_str()) {
                    txt.trim().is_empty()
                } else {
                    is_json_value_empty(&parsed)
                }
            }
        };
        return Some(empty);
    }

    if trimmed == "builtin.web_fetch" {
        let parsed = serde_json::from_str::<Value>(content).ok()?;
        let empty = parsed
            .get("markdown")
            .and_then(|v| v.as_str())
            .is_none_or(|s| s.trim().is_empty());
        return Some(empty);
    }

    if trimmed == "builtin.web_search" {
        let parsed = serde_json::from_str::<Value>(content).ok()?;
        let empty = parsed.get("count").and_then(|v| v.as_u64()) == Some(0)
            || parsed
                .get("results")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty);
        return Some(empty);
    }

    if is_conn && trimmed.ends_with(".search") {
        let parsed = serde_json::from_str::<Value>(content).ok()?;
        let empty = parsed.get("count").and_then(|v| v.as_u64()) == Some(0)
            || parsed
                .get("hits")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty)
            || parsed
                .get("results")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty)
            || parsed
                .get("items")
                .and_then(|v| v.as_array())
                .is_some_and(Vec::is_empty);
        return Some(empty);
    }

    None
}

pub(super) fn should_validate_tool_output_schema<'a>(
    tool_info: Option<&'a crate::registry::UnifiedToolInfo>,
    args: &Value,
) -> Option<&'a Value> {
    let info = tool_info?;
    let schema = info.output_schema.as_ref()?;
    if matches!(
        info.source,
        crate::registry::UnifiedToolSource::A2a { .. }
    ) && args.get("wait").and_then(|v| v.as_bool()) == Some(false)
    {
        return None;
    }
    Some(schema)
}

pub(super) fn validate_tool_output_against_schema(
    tool_name: &str,
    schema: &Value,
    raw_text: &str,
) -> Result<Value, String> {
    let validator = crate::config::schema_cache::cached_validator(schema).map_err(|e| {
        format!("tool_output_schema_violation: invalid output_schema on tool `{tool_name}`: {e}")
    })?;
    let parsed: Value = serde_json::from_str(raw_text).map_err(|e| {
        format!("tool_output_schema_violation: tool `{tool_name}` output is not valid JSON: {e}")
    })?;
    let errors: Vec<String> = validator
        .iter_errors(&parsed)
        .map(|err| format!("{} ({})", err, err.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(format!(
            "tool_output_schema_violation: tool `{tool_name}` output failed output_schema: {}",
            errors.join("; ")
        ))
    }
}

pub(super) fn resolve_step_llm_model<'a>(
    step_def: &'a StepDefinition,
    workflow: &'a ParsedWorkflow,
    default_model: Option<&'a str>,
) -> Option<&'a str> {
    step_def
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            workflow
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| default_model.map(str::trim).filter(|s| !s.is_empty()))
}

pub(super) fn is_cancelled(token: &Option<CancellationToken>) -> bool {
    token.as_ref().map(|t| t.is_cancelled()).unwrap_or(false)
}

pub(super) async fn wait_cancelled(token: &Option<CancellationToken>) {
    if let Some(t) = token {
        t.cancelled().await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Fills missing or null object input fields from defaults declared in `workflow.input_schema`.
pub fn apply_input_defaults(workflow: &ParsedWorkflow, input: &Value) -> Value {
    let mut map = match input {
        Value::Object(m) => m.clone(),
        Value::Null => serde_json::Map::new(),
        other => return other.clone(),
    };

    if let Some(props) = workflow
        .input_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(|p| p.as_object())
    {
        for (prop_name, prop_def) in props {
            let Some(default_val) = prop_def.get("default") else {
                continue;
            };
            let is_numeric = matches!(
                prop_def.get("type").and_then(|t| t.as_str()),
                Some("number" | "integer")
            );
            let should_fill = match map.get(prop_name) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) if is_numeric && s.trim().is_empty() => true,
                _ => false,
            };
            if should_fill {
                map.insert(prop_name.clone(), default_val.clone());
            }
        }
    }

    Value::Object(map)
}

fn collect_secret_names_from_json(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::String(s) => {
            for key in extract_env_var_names(s) {
                out.insert(key);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_secret_names_from_json(item, out);
            }
        }
        Value::Object(map) => {
            for child in map.values() {
                collect_secret_names_from_json(child, out);
            }
        }
        _ => {}
    }
}

fn collect_secret_names_for_props(
    val: &Value,
    secret_props: &BTreeSet<&str>,
    out: &mut BTreeSet<String>,
) {
    if let Some(obj) = val.as_object() {
        for prop_name in secret_props {
            if let Some(prop_val) = obj.get(*prop_name) {
                collect_secret_names_from_json(prop_val, out);
            }
        }
    }
}

/// Collects `${SECRET}` variable names authorized by workflow configuration or secret-marked inputs.
pub fn collect_authorized_secret_keys(
    workflow: &ParsedWorkflow,
    run_input: &Value,
) -> BTreeSet<String> {
    let mut allowed = BTreeSet::new();
    let mut secret_props: BTreeSet<&str> = BTreeSet::new();

    if let Some(props) = workflow
        .input_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(|p| p.as_object())
    {
        for (prop_name, prop_def) in props {
            let is_secret = prop_def
                .get("x-secret")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !is_secret {
                continue;
            }
            secret_props.insert(prop_name.as_str());
            if let Some(def_val) = prop_def.get("default") {
                collect_secret_names_from_json(def_val, &mut allowed);
            }
            if let Some(run_val) = run_input.get(prop_name) {
                collect_secret_names_from_json(run_val, &mut allowed);
            }
        }
    }

    for step in &workflow.steps {
        for val in step.args.values() {
            collect_secret_names_from_json(val, &mut allowed);
        }
    }

    if !secret_props.is_empty() {
        if let Some(sched) = &workflow.schedule {
            collect_secret_names_for_props(&sched.input, &secret_props, &mut allowed);
            for rule in &sched.rules {
                if let Some(rule_input) = &rule.input {
                    collect_secret_names_for_props(rule_input, &secret_props, &mut allowed);
                }
            }
        }
        for trig in &workflow.triggers {
            for (k, val) in &trig.input {
                if secret_props.contains(k.as_str()) {
                    collect_secret_names_from_json(val, &mut allowed);
                }
            }
        }
    }

    allowed
}

/// Validates run input against `workflow.input_schema` when declared.
pub fn validate_run_input(workflow: &ParsedWorkflow, input: &Value) -> Result<(), String> {
    let Some(schema) = &workflow.input_schema else {
        return Ok(());
    };
    let validator =
        crate::config::schema_cache::cached_validator(schema).map_err(|e| format!("invalid input_schema: {e}"))?;
    let errors: Vec<String> = validator
        .iter_errors(input)
        .map(|err| format!("{} ({})", err, err.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("Input validation failed: {}", errors.join("; ")))
    }
}

/// Evaluates live rolling-window and per-run token budget status for a workflow.
pub async fn evaluate_workflow_token_budget(
    store: &TursoStore,
    workspace_id: &str,
    workflow_name: &str,
    budget: &NormalizedTokenBudget,
    current_trace_id: Option<&str>,
    current_run_tokens: u64,
) -> Result<TokenBudgetStatus, String> {
    let now = Utc::now();
    let window_dur = chrono::Duration::seconds(budget.window_secs as i64);
    let since = (now - window_dur).to_rfc3339();
    let (prior, oldest_started_at) = store
        .workflow_window_token_usage(workspace_id, workflow_name, &since, current_trace_id)
        .await?;
    let used_tokens = prior.saturating_add(current_run_tokens);
    let remaining_tokens = budget.max_tokens.map(|cap| cap.saturating_sub(used_tokens));
    let utilization_pct = budget.max_tokens.map(|cap| {
        if cap == 0 {
            100u8
        } else {
            (((used_tokens as f64 / cap as f64) * 100.0).round() as u64).min(100) as u8
        }
    });
    let window_exceeded = budget.enabled && budget.max_tokens.is_some_and(|cap| used_tokens >= cap);
    let run_exceeded =
        budget.enabled && budget.max_run_tokens.is_some_and(|cap| current_run_tokens >= cap);
    let resets_at = if budget.max_tokens.is_some() && used_tokens > 0 {
        oldest_started_at
            .as_deref()
            .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
            .map(|dt| (dt.with_timezone(&Utc) + window_dur).to_rfc3339())
            .or_else(|| {
                if current_run_tokens > 0 {
                    Some((now + window_dur).to_rfc3339())
                } else {
                    None
                }
            })
    } else {
        None
    };

    Ok(TokenBudgetStatus {
        enabled: budget.enabled,
        window: budget.window.clone(),
        window_secs: budget.window_secs,
        used_tokens,
        max_tokens: budget.max_tokens,
        remaining_tokens,
        max_run_tokens: budget.max_run_tokens,
        utilization_pct,
        exceeded: window_exceeded || run_exceeded,
        resets_at,
        inherited: false,
    })
}

/// Checks whether a workflow is within its configured rolling-window and per-run token budgets.
pub async fn check_workflow_token_budget(
    store: &TursoStore,
    workspace_id: &str,
    workflow_name: &str,
    budget: &NormalizedTokenBudget,
    current_trace_id: Option<&str>,
    current_run_tokens: u64,
) -> Result<(), String> {
    if !budget.enabled {
        return Ok(());
    }
    if let Some(run_cap) = budget.max_run_tokens {
        if current_run_tokens >= run_cap {
            return Err(format!(
                "Token budget exceeded: current run used {current_run_tokens} / {run_cap} tokens (max_run_tokens)"
            ));
        }
    }
    if budget.max_tokens.is_some() {
        let status = evaluate_workflow_token_budget(
            store,
            workspace_id,
            workflow_name,
            budget,
            current_trace_id,
            current_run_tokens,
        )
        .await?;
        if let Some(win_cap) = status.max_tokens {
            if status.used_tokens >= win_cap {
                return Err(format!(
                    "Token budget exceeded: workflow `{workflow_name}` used {} / {win_cap} tokens in the last {}",
                    status.used_tokens, budget.window
                ));
            }
        }
    }
    Ok(())
}

pub(super) async fn maybe_intercept_eval_tool(
    registry: &ToolRegistry,
    tool_name: &str,
    args: &Value,
    redactor: &SecretRedactor,
) -> Option<String> {
    let eb = current_eval_sandbox()?;
    if !registry.is_side_effect_tool_call(tool_name, args).await {
        return None;
    }
    let redacted = redactor.redact_json(args);
    eb.record_intercepted_call(tool_name.to_string(), redacted);
    Some(r#"{"marklet_eval_blocked":true}"#.to_string())
}

pub(super) fn maybe_record_eval_sql_rows(
    tool_info: Option<&UnifiedToolInfo>,
    content: &str,
) {
    let Some(eb) = current_eval_sandbox() else {
        return;
    };
    let Some(conn_name) = tool_info.and_then(|info| match &info.source {
        UnifiedToolSource::Sql { connection } => Some(connection.clone()),
        UnifiedToolSource::Connection {
            connection,
            kind: crate::config::connections::ConnectionKind::Sql,
        } => Some(connection.clone()),
        _ => None,
    }) else {
        return;
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(content)
        && let Some(rows) = parsed.get("rows").and_then(|v| v.as_array())
    {
        eb.record_sql_rows(conn_name, rows.clone());
    }
}
