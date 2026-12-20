use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use marklet_core::config::actors::{check_actor_allowed, load_actors_yaml, Actor};
use marklet_core::config::gateway::GatewayConfigFile;
use marklet_core::config::workflow::{
    parse_workflow_markdown, validate_workflow_with_options, workflow_can_pause_for_operator,
    DiagnosticSeverity, ParsedWorkflow, WorkflowValidationOptions,
};
use marklet_core::engine::events::{RunDetail, RunOrigin, RunRecord, RunStatus};
use serde_json::{json, Value};

use crate::types::{RunConversationInput, StartRunRequest};
use crate::DaemonState;

#[derive(Debug, Clone)]
pub enum GatewayError {
    WorkspaceNotFound(String),
    WorkflowNotFound(String),
    Forbidden(String),
    McpPauseUnsupported(String),
    InvalidParams(String),
    TaskNotFound(String),
    TaskNotCancelable(String),
    Internal(String),
}

impl GatewayError {
    pub fn jsonrpc_code(&self) -> i64 {
        match self {
            GatewayError::TaskNotFound(_) => -32001,
            GatewayError::TaskNotCancelable(_) => -32002,
            GatewayError::Forbidden(_) => -32003,
            GatewayError::WorkspaceNotFound(_) | GatewayError::WorkflowNotFound(_) => -32004,
            GatewayError::McpPauseUnsupported(_) | GatewayError::InvalidParams(_) => -32602,
            GatewayError::Internal(_) => -32603,
        }
    }

    pub fn http_status_hint(&self) -> u16 {
        match self {
            GatewayError::WorkspaceNotFound(_)
            | GatewayError::WorkflowNotFound(_)
            | GatewayError::TaskNotFound(_) => 404,
            GatewayError::Forbidden(_) => 403,
            GatewayError::McpPauseUnsupported(_) | GatewayError::InvalidParams(_) => 400,
            GatewayError::TaskNotCancelable(_) => 409,
            GatewayError::Internal(_) => 500,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            GatewayError::WorkspaceNotFound(m)
            | GatewayError::WorkflowNotFound(m)
            | GatewayError::Forbidden(m)
            | GatewayError::McpPauseUnsupported(m)
            | GatewayError::InvalidParams(m)
            | GatewayError::TaskNotFound(m)
            | GatewayError::TaskNotCancelable(m)
            | GatewayError::Internal(m) => m,
        }
    }

    pub fn to_jsonrpc_error(&self) -> Value {
        json!({
            "code": self.jsonrpc_code(),
            "message": self.message(),
            "data": {
                "http_status": self.http_status_hint()
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct PublishedWorkflowView {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub exposed_name: String,
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
    pub published_mcp_eligible: bool,
    pub can_pause_for_operator: bool,
    pub has_conversation: bool,
    pub parsed: ParsedWorkflow,
    pub resolved_actor: Actor,
}

#[derive(Clone)]
pub(crate) struct WorkspacePublishedMeta {
    pub parsed: ParsedWorkflow,
    pub published_mcp_eligible: bool,
    pub can_pause_for_operator: bool,
}

#[derive(Clone)]
pub(crate) struct WorkspaceCatalogData {
    pub workspace_id: String,
    pub workspace_name: String,
    pub actors_file: marklet_core::config::actors::ActorsYamlFile,
    pub workflows: Vec<WorkspacePublishedMeta>,
}

#[derive(Clone)]
struct WorkspacePublishedCandidate {
    workspace_id: String,
    workspace_name: String,
    parsed: ParsedWorkflow,
    published_mcp_eligible: bool,
    can_pause_for_operator: bool,
    resolved_actor: Actor,
}

/// Resolves target workspace IDs for an explicit `/workspaces/{id}` route or unscoped gateway route.
pub async fn resolve_workspace_ids(
    state: &DaemonState,
    explicit_workspace_id: Option<&str>,
    cfg: &GatewayConfigFile,
) -> Result<Vec<String>, GatewayError> {
    if let Some(ws_id) = explicit_workspace_id {
        let trimmed = ws_id.trim();
        let ws = state
            .store
            .get_workspace(trimmed)
            .await
            .map_err(GatewayError::Internal)?
            .ok_or_else(|| {
                GatewayError::WorkspaceNotFound(format!("workspace `{trimmed}` not found"))
            })?;
        return Ok(vec![ws.id]);
    }

    let all = state
        .store
        .list_workspaces()
        .await
        .map_err(GatewayError::Internal)?;

    if let Some(default_ws) = cfg
        .default_workspace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let found = all
            .into_iter()
            .find(|w| w.id == default_ws || w.name == default_ws)
            .ok_or_else(|| {
                GatewayError::WorkspaceNotFound(format!(
                    "default_workspace `{default_ws}` not found"
                ))
            })?;
        return Ok(vec![found.id]);
    }

    Ok(all.into_iter().map(|w| w.id).collect())
}

pub(crate) async fn collect_workspace_catalog_data(
    state: &DaemonState,
    workspace_ids: &[String],
) -> Result<Vec<WorkspaceCatalogData>, GatewayError> {
    let mut result = Vec::new();
    let configured_networks = state.load_configured_network_names();

    for ws_id in workspace_ids {
        let rt = state
            .ensure_runtime(ws_id)
            .await
            .map_err(GatewayError::Internal)?;
        let ws_path = Path::new(&rt.workspace.path);
        let actors_file = load_actors_yaml(ws_path).unwrap_or_else(|_| rt.actors_file.clone());
        let wf_dir = ws_path.join("workflows");
        if !wf_dir.exists() {
            result.push(WorkspaceCatalogData {
                workspace_id: rt.workspace.id.clone(),
                workspace_name: rt.workspace.name.clone(),
                actors_file,
                workflows: Vec::new(),
            });
            continue;
        }

        let reg_tools = rt.registry.registered_names().await;
        let approval_tools = rt.registry.approval_gated_names().await;
        let unapproved_host_se = rt.registry.unapproved_host_side_effect_names().await;
        let tool_output_schemas = rt.registry.tool_output_schemas().await;
        let reg_models: HashSet<String> = rt.models.keys().cloned().collect();
        let configured_mcp = rt.configured_mcp_servers();
        let configured_a2a = rt.configured_a2a_peers();

        let mut entries: Vec<_> = std::fs::read_dir(&wf_dir)
            .map_err(|e| GatewayError::Internal(e.to_string()))?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        let mut avail_wfs = HashSet::new();
        let mut wf_contracts: HashMap<String, ParsedWorkflow> = HashMap::new();
        let mut parsed_list = Vec::new();
        for entry in entries {
            let fallback_name = entry
                .file_name()
                .to_string_lossy()
                .trim_end_matches(".md")
                .to_string();
            avail_wfs.insert(fallback_name.clone());
            let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Ok(parsed) = parse_workflow_markdown(&raw) {
                if !parsed.name.trim().is_empty() {
                    avail_wfs.insert(parsed.name.clone());
                    wf_contracts.insert(parsed.name.clone(), parsed.clone());
                }
                wf_contracts
                    .entry(fallback_name)
                    .or_insert_with(|| parsed.clone());
                parsed_list.push(parsed);
            }
        }

        let mut workflows = Vec::new();
        for parsed in parsed_list {
            if !parsed.published {
                continue;
            }
            if parsed.allowed_actors.iter().all(|a| a.trim().is_empty()) {
                continue;
            }
            if parsed
                .description
                .as_deref()
                .map(str::trim)
                .is_none_or(|d| d.is_empty())
                || parsed.input_schema.is_none()
                || parsed.output_schema.is_none()
            {
                continue;
            }

            let diags = validate_workflow_with_options(
                &parsed,
                &WorkflowValidationOptions {
                    registered_tools: Some(&reg_tools),
                    approval_gated_tools: Some(&approval_tools),
                    unapproved_host_side_effect_tools: Some(&unapproved_host_se),
                    registered_models: Some(&reg_models),
                    model_configs: Some(&rt.models),
                    default_model: rt.default_model.as_deref(),
                    available_workflows: Some(&avail_wfs),
                    configured_mcp_servers: Some(&configured_mcp),
                    configured_a2a_peers: Some(&configured_a2a),
                    workflow_contracts: Some(&wf_contracts),
                    tool_output_schemas: Some(&tool_output_schemas),
                    workspace_dir: Some(ws_path),
                    marklet_home: Some(&state.marklet_home),
                    connections: Some(&rt.connections_file.connections),
                    actors: Some(&actors_file),
                    configured_networks: Some(&configured_networks),
                },
            );
            let error_count = diags
                .iter()
                .filter(|d| d.severity == DiagnosticSeverity::Error)
                .count();
            if error_count > 0 {
                continue;
            }

            let can_pause_for_operator =
                workflow_can_pause_for_operator(&parsed, &wf_contracts, &approval_tools);
            workflows.push(WorkspacePublishedMeta {
                parsed,
                published_mcp_eligible: !can_pause_for_operator,
                can_pause_for_operator,
            });
        }

        result.push(WorkspaceCatalogData {
            workspace_id: rt.workspace.id.clone(),
            workspace_name: rt.workspace.name.clone(),
            actors_file,
            workflows,
        });
    }

    Ok(result)
}

async fn collect_valid_published_candidates(
    state: &DaemonState,
    workspace_ids: &[String],
    base_actor: &Actor,
) -> Result<Vec<WorkspacePublishedCandidate>, GatewayError> {
    if base_actor.is_local() || base_actor.id.eq_ignore_ascii_case("local") {
        return Err(GatewayError::Forbidden(
            "external gateway strictly forbids `local` actors".to_string(),
        ));
    }

    let ws_data = collect_workspace_catalog_data(state, workspace_ids).await?;
    let mut out = Vec::new();
    for ws in ws_data {
        let resolved_actor = base_actor.clone().with_resolved_groups(&ws.actors_file);
        for wf in ws.workflows {
            out.push(WorkspacePublishedCandidate {
                workspace_id: ws.workspace_id.clone(),
                workspace_name: ws.workspace_name.clone(),
                parsed: wf.parsed,
                published_mcp_eligible: wf.published_mcp_eligible,
                can_pause_for_operator: wf.can_pause_for_operator,
                resolved_actor: resolved_actor.clone(),
            });
        }
    }

    Ok(out)
}

fn to_published_view(c: WorkspacePublishedCandidate, exposed_name: String) -> PublishedWorkflowView {
    let description = c
        .parsed
        .description
        .clone()
        .unwrap_or_default()
        .trim()
        .to_string();
    let input_schema = c
        .parsed
        .input_schema
        .clone()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let output_schema = c
        .parsed
        .output_schema
        .clone()
        .unwrap_or_else(|| json!({ "type": "object" }));
    let has_conversation = c.parsed.conversation.is_some();
    PublishedWorkflowView {
        workspace_id: c.workspace_id,
        workspace_name: c.workspace_name,
        workflow_name: c.parsed.name.clone(),
        exposed_name,
        title: c.parsed.title.clone(),
        description,
        input_schema,
        output_schema,
        published_mcp_eligible: c.published_mcp_eligible,
        can_pause_for_operator: c.can_pause_for_operator,
        has_conversation,
        parsed: c.parsed,
        resolved_actor: c.resolved_actor,
    }
}

/// Lists all valid `Published Workflows` permitted for `base_actor` in the resolved workspace scope.
pub async fn list_published_workflows(
    state: &DaemonState,
    explicit_workspace_id: Option<&str>,
    cfg: &GatewayConfigFile,
    base_actor: &Actor,
) -> Result<Vec<PublishedWorkflowView>, GatewayError> {
    let ws_ids = resolve_workspace_ids(state, explicit_workspace_id, cfg).await?;
    let candidates = collect_valid_published_candidates(state, &ws_ids, base_actor).await?;

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for c in &candidates {
        *name_counts.entry(c.parsed.name.clone()).or_insert(0) += 1;
    }

    let qualify_collisions = explicit_workspace_id.is_none() && ws_ids.len() > 1;
    let mut views = Vec::new();
    for c in candidates {
        if check_actor_allowed(&c.parsed.allowed_actors, &c.resolved_actor).is_err() {
            continue;
        }
        let exposed_name = if qualify_collisions
            && name_counts.get(&c.parsed.name).copied().unwrap_or(0) > 1
        {
            format!("{}.{}", c.workspace_id, c.parsed.name)
        } else {
            c.parsed.name.clone()
        };
        views.push(to_published_view(c, exposed_name));
    }
    Ok(views)
}

/// Resolves a single `Published Workflow` by name (or `<workspace_id>.<name>` / `<workspace_id>/<name>`),
/// returning `WorkflowNotFound` (`404`) if unpublished/invalid and `Forbidden` (`403`) if ACL rejects.
pub async fn resolve_published_target(
    state: &DaemonState,
    explicit_workspace_id: Option<&str>,
    cfg: &GatewayConfigFile,
    requested_name: &str,
    base_actor: &Actor,
) -> Result<PublishedWorkflowView, GatewayError> {
    let trimmed = requested_name.trim();
    if trimmed.is_empty() {
        return Err(GatewayError::InvalidParams(
            "workflow/tool name must not be empty".to_string(),
        ));
    }

    let ws_ids = resolve_workspace_ids(state, explicit_workspace_id, cfg).await?;
    let candidates = collect_valid_published_candidates(state, &ws_ids, base_actor).await?;

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for c in &candidates {
        *name_counts.entry(c.parsed.name.clone()).or_insert(0) += 1;
    }

    let qualify_collisions = explicit_workspace_id.is_none() && ws_ids.len() > 1;
    let matches: Vec<WorkspacePublishedCandidate> = candidates
        .into_iter()
        .filter(|c| {
            let dot_qual = format!("{}.{}", c.workspace_id, c.parsed.name);
            let slash_qual = format!("{}/{}", c.workspace_id, c.parsed.name);
            c.parsed.name == trimmed || dot_qual == trimmed || slash_qual == trimmed
        })
        .collect();

    if matches.is_empty() {
        return Err(GatewayError::WorkflowNotFound(format!(
            "not_found: published workflow `{trimmed}` not found"
        )));
    }
    if matches.len() > 1 {
        return Err(GatewayError::InvalidParams(format!(
            "ambiguous published workflow `{trimmed}` across multiple workspaces; use `/workspaces/<id>/...` or `<workspace_id>.<workflow>`"
        )));
    }

    let Some(chosen) = matches.into_iter().next() else {
        return Err(GatewayError::WorkflowNotFound(format!(
            "not_found: published workflow `{trimmed}` not found"
        )));
    };
    if let Err(acl_err) = check_actor_allowed(&chosen.parsed.allowed_actors, &chosen.resolved_actor)
    {
        return Err(GatewayError::Forbidden(format!("forbidden: {acl_err}")));
    }

    let exposed_name = if qualify_collisions
        && name_counts.get(&chosen.parsed.name).copied().unwrap_or(0) > 1
    {
        format!("{}.{}", chosen.workspace_id, chosen.parsed.name)
    } else {
        chosen.parsed.name.clone()
    };
    Ok(to_published_view(chosen, exposed_name))
}

/// Dispatches a Published Workflow run through `DaemonState` with explicit authenticated `Actor`,
/// optional `conversation.key`, and `RunOrigin` (`"mcp"` or `"a2a"`).
pub async fn dispatch_published_run(
    state: &Arc<DaemonState>,
    target: &PublishedWorkflowView,
    input: Value,
    conversation_key: Option<String>,
    session_id: Option<String>,
    origin_kind: &str,
) -> Result<RunRecord, GatewayError> {
    dispatch_published_run_with_trace_id(
        state,
        target,
        input,
        conversation_key,
        session_id,
        origin_kind,
        None,
    )
    .await
}

/// Dispatches a Published Workflow run with an optional deterministic `trace_id`.
pub async fn dispatch_published_run_with_trace_id(
    state: &Arc<DaemonState>,
    target: &PublishedWorkflowView,
    input: Value,
    conversation_key: Option<String>,
    session_id: Option<String>,
    origin_kind: &str,
    trace_id: Option<String>,
) -> Result<RunRecord, GatewayError> {
    if target.resolved_actor.is_local() || target.resolved_actor.id.eq_ignore_ascii_case("local") {
        return Err(GatewayError::Forbidden(
            "external gateway strictly forbids `local` actors".to_string(),
        ));
    }
    if !target.parsed.published || target.parsed.allowed_actors.is_empty() {
        return Err(GatewayError::WorkflowNotFound(format!(
            "not_found: published workflow `{}` not found",
            target.workflow_name
        )));
    }
    if let Err(acl_err) = check_actor_allowed(&target.parsed.allowed_actors, &target.resolved_actor)
    {
        return Err(GatewayError::Forbidden(format!("forbidden: {acl_err}")));
    }

    let conversation = conversation_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .map(|key| RunConversationInput { key });

    let req = StartRunRequest {
        workspace_id: target.workspace_id.clone(),
        workflow_name: target.workflow_name.clone(),
        input,
        session_id,
        source: origin_kind.to_string(),
        origin: Some(RunOrigin::new(origin_kind, None)),
        actor: Some(target.resolved_actor.clone()),
        conversation,
    };

    state
        .start_run_with_trace_id(req, trace_id)
        .await
        .map_err(|err| {
            if err.starts_with("input_schema_violation:")
                || err.starts_with("conversation_not_declared:")
                || err.starts_with("conversation_key_empty:")
                || err.starts_with("conversation_queue_full:")
            {
                GatewayError::InvalidParams(err)
            } else if err.contains("actor_not_allowed") {
                GatewayError::Forbidden(format!("forbidden: {err}"))
            } else {
                GatewayError::Internal(err)
            }
        })
}

/// Extracts structured JSON and text representations from a completed `RunDetail` / `RunRecord`.
pub fn extract_run_output(detail: &RunDetail) -> (Option<Value>, String) {
    let final_text = detail.run.final_output.as_deref().map(str::trim);
    if let Some(raw) = final_text {
        if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
            if !parsed.is_null() {
                let text = match &parsed {
                    Value::String(s) => s.clone(),
                    _ => raw.to_string(),
                };
                return (Some(parsed), text);
            }
        }
        return (None, raw.to_string());
    }

    if let Some(step_json) = detail
        .steps
        .iter()
        .rev()
        .find(|s| s.status == RunStatus::Completed && s.output_json.is_some())
        .and_then(|s| s.output_json.clone())
    {
        let text = match &step_json {
            Value::String(s) => s.clone(),
            other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
        };
        return (Some(step_json), text);
    }

    if let Some(step_text) = detail
        .steps
        .iter()
        .rev()
        .find(|s| s.status == RunStatus::Completed && !s.output_text.trim().is_empty())
        .map(|s| s.output_text.clone())
    {
        return (None, step_text);
    }

    (None, String::new())
}

pub fn is_terminal_run_status(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
    )
}
