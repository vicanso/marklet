use std::collections::HashSet;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use chrono::Utc;
use marklet_core::config::actors::Actor;
use marklet_core::config::identity::{sign_probe_challenge, validate_agent_id, validate_probe_nonce};
use marklet_core::config::workflow::{infer_input_fields_with_workspace, ParsedWorkflow};
use marklet_core::engine::events::{RunDetail, RunEvent, RunRecord, RunStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::DaemonState;

use super::auth::GatewayAuthContext;
use super::core::{
    dispatch_published_run_with_trace_id, extract_run_output, is_terminal_run_status,
    list_published_workflows, resolve_published_target, resolve_workspace_ids, GatewayError,
    PublishedWorkflowView,
};

pub(crate) const OPERATOR_WAIT_MESSAGE: &str = "Waiting for local operator";

pub fn map_run_status_to_a2a_state(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "submitted",
        RunStatus::Running | RunStatus::WaitingApproval | RunStatus::WaitingInput => "working",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Rejected => "rejected",
        RunStatus::Cancelled => "canceled",
    }
}

pub(crate) fn detail_waiting_for_operator(detail: &RunDetail) -> bool {
    matches!(
        detail.run.status,
        RunStatus::WaitingApproval | RunStatus::WaitingInput
    ) || (detail.run.status == RunStatus::Running
        && detail.child_runs.iter().any(|c| {
            matches!(
                c.status,
                RunStatus::WaitingApproval | RunStatus::WaitingInput
            )
        }))
}

fn agent_text_message(text: &str) -> Value {
    json!({
        "role": "agent",
        "parts": [{ "kind": "text", "text": text }]
    })
}

fn build_completed_artifacts(detail: &RunDetail) -> Vec<Value> {
    if detail.run.status != RunStatus::Completed {
        return Vec::new();
    }
    let (json_opt, text) = extract_run_output(detail);
    let mut parts = Vec::new();
    if let Some(val) = json_opt {
        if val.is_object() || val.is_array() {
            parts.push(json!({ "kind": "data", "data": val }));
        }
    }
    if !text.is_empty() || parts.is_empty() {
        parts.push(json!({ "kind": "text", "text": text }));
    }
    vec![json!({
        "artifactId": format!("art_{}", detail.run.trace_id),
        "name": "output",
        "parts": parts
    })]
}

pub fn build_a2a_task_from_detail(detail: &RunDetail) -> Value {
    let state_str = map_run_status_to_a2a_state(detail.run.status);
    let context_id = detail
        .run
        .conversation_key
        .clone()
        .unwrap_or_else(|| detail.run.session_id.clone());
    let timestamp = detail
        .run
        .finished_at
        .clone()
        .unwrap_or_else(|| Utc::now().to_rfc3339());

    let message = if detail_waiting_for_operator(detail) {
        Some(agent_text_message(OPERATOR_WAIT_MESSAGE))
    } else {
        match detail.run.status {
            RunStatus::Completed => {
                let (_, text) = extract_run_output(detail);
                if text.is_empty() {
                    None
                } else {
                    Some(agent_text_message(&text))
                }
            }
            RunStatus::Failed | RunStatus::Rejected => {
                let err_txt = detail
                    .run
                    .error
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| detail.run.status.as_str());
                Some(agent_text_message(err_txt))
            }
            RunStatus::Cancelled => {
                let cancel_txt = detail
                    .run
                    .error
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Canceled");
                Some(agent_text_message(cancel_txt))
            }
            _ => None,
        }
    };

    let mut status_obj = json!({
        "state": state_str,
        "timestamp": timestamp
    });
    if let Some(msg) = message {
        status_obj["message"] = msg;
    }

    let artifacts = build_completed_artifacts(detail);

    json!({
        "id": detail.run.trace_id,
        "contextId": context_id,
        "sessionId": context_id,
        "kind": "task",
        "status": status_obj,
        "artifacts": artifacts,
        "metadata": {
            "workspaceId": detail.run.workspace_id,
            "workflow": detail.run.workflow_name,
            "actor": detail.run.actor.qualified_id()
        }
    })
}

pub fn build_a2a_task_from_run(run: &RunRecord) -> Value {
    let dummy = RunDetail {
        run: run.clone(),
        steps: Vec::new(),
        approvals: Vec::new(),
        sibling_runs: Vec::new(),
        child_runs: Vec::new(),
        definition_changed: false,
        pending_human_inputs: Vec::new(),
    };
    build_a2a_task_from_detail(&dummy)
}

async fn resolve_agent_card_url(
    state: &DaemonState,
    auth: &GatewayAuthContext,
    headers: &HeaderMap,
    workspace_id: Option<&str>,
) -> String {
    let suffix = match workspace_id {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };
    if let Some(public_url) = auth
        .config
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return format!("{}{}", public_url.trim_end_matches('/'), suffix);
    }
    if let Some(host) = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| *s == "http" || *s == "https")
            .unwrap_or("http");
        return format!("{proto}://{host}{suffix}");
    }
    if let Some(base) = state.gateway_listen_url.read().await.as_deref() {
        return format!("{}{}", base.trim_end_matches('/'), suffix);
    }
    suffix
}

pub async fn build_agent_card_json(
    state: &DaemonState,
    auth: &GatewayAuthContext,
    headers: &HeaderMap,
    workspace_id: Option<&str>,
) -> Result<Value, GatewayError> {
    let workflows = list_published_workflows(state, workspace_id, &auth.config, &auth.actor).await?;
    let url = resolve_agent_card_url(state, auth, headers, workspace_id).await;

    let name = auth
        .config
        .agent_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| match workspace_id {
            Some(ws) => format!("Marklet ({ws})"),
            None => "Marklet".to_string(),
        });
    let version = auth
        .config
        .agent_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| marklet_core::engine_version());
    let description = auth
        .config
        .agent_description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Marklet Published Workflows A2A Gateway");

    let skills: Vec<Value> = workflows
        .into_iter()
        .map(|w| {
            let mut tags = vec!["published".to_string()];
            if w.can_pause_for_operator {
                tags.push("operator-gated".to_string());
            } else {
                tags.push("pause-free".to_string());
            }
            if w.has_conversation {
                tags.push("conversational".to_string());
            }
            json!({
                "id": w.exposed_name,
                "name": w.title.unwrap_or_else(|| w.workflow_name),
                "description": w.description,
                "tags": tags,
                "inputModes": ["application/json", "text/plain"],
                "outputModes": ["application/json", "text/plain"],
                "inputSchema": w.input_schema,
                "outputSchema": w.output_schema
            })
        })
        .collect();

    Ok(json!({
        "name": name,
        "description": description,
        "url": url,
        "version": version,
        "capabilities": {
            "streaming": true,
            "pushNotifications": false,
            "stateTransitionHistory": true
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "securitySchemes": {
            "agentJwt": {
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "JWT"
            },
            "staticBearer": {
                "type": "http",
                "scheme": "bearer"
            }
        },
        "security": [
            { "agentJwt": [] },
            { "staticBearer": [] }
        ],
        "skills": skills
    }))
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct AgentCardQuery {
    #[serde(default)]
    challenge: Option<String>,
}

async fn handle_agent_card_inner(
    state: Arc<DaemonState>,
    auth: GatewayAuthContext,
    headers: HeaderMap,
    workspace_id: Option<&str>,
    challenge: Option<String>,
) -> Response {
    if let Some(ref nonce) = challenge {
        if let Err(msg) = validate_probe_nonce(nonce) {
            return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": msg }))).into_response();
        }
    }

    let card = match build_agent_card_json(&state, &auth, &headers, workspace_id).await {
        Ok(card) => card,
        Err(GatewayError::WorkspaceNotFound(m)) => {
            return (StatusCode::NOT_FOUND, crate::Json(json!({ "error": m }))).into_response();
        }
        Err(err) => {
            return (
                StatusCode::from_u16(err.http_status_hint())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                crate::Json(json!({ "error": err.message() })),
            )
                .into_response();
        }
    };

    let mut resp = (StatusCode::OK, crate::Json(card)).into_response();
    if let Some(nonce) = challenge {
        let identity = match state.effective_identity().await {
            Ok(id) => id,
            Err(err) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    crate::Json(json!({ "error": format!("failed to load node identity: {err}") })),
                )
                    .into_response();
            }
        };
        let local_agent_id = match validate_agent_id(auth.config.effective_agent_id(&identity)) {
            Ok(id) => id,
            Err(err) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    crate::Json(json!({ "error": format!("invalid local agent_id: {err}") })),
                )
                    .into_response();
            }
        };
        let sig_b64 = match sign_probe_challenge(&identity, Some(&local_agent_id), &nonce) {
            Ok(sig) => sig,
            Err(err) => {
                return (StatusCode::BAD_REQUEST, crate::Json(json!({ "error": err })))
                    .into_response();
            }
        };
        if let Ok(agent_val) = HeaderValue::from_str(&local_agent_id) {
            resp.headers_mut()
                .insert(HeaderName::from_static("x-marklet-agent-id"), agent_val);
        }
        if let Ok(sig_val) = HeaderValue::from_str(&sig_b64) {
            resp.headers_mut()
                .insert(HeaderName::from_static("x-marklet-probe-signature"), sig_val);
        }
    }
    resp
}

pub(super) async fn handle_agent_card_unscoped(
    State(state): State<Arc<DaemonState>>,
    Extension(auth): Extension<GatewayAuthContext>,
    Query(query): Query<AgentCardQuery>,
    headers: HeaderMap,
) -> Response {
    handle_agent_card_inner(state, auth, headers, None, query.challenge).await
}

pub(super) async fn handle_agent_card_scoped(
    State(state): State<Arc<DaemonState>>,
    Path(workspace_id): Path<String>,
    Extension(auth): Extension<GatewayAuthContext>,
    Query(query): Query<AgentCardQuery>,
    headers: HeaderMap,
) -> Response {
    handle_agent_card_inner(state, auth, headers, Some(&workspace_id), query.challenge).await
}

fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    (
        StatusCode::OK,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": result
        })),
    )
        .into_response()
}

fn jsonrpc_err(id: Option<Value>, code: i64, message: &str) -> Response {
    (
        StatusCode::OK,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

fn gateway_err(id: Option<Value>, err: GatewayError) -> Response {
    (
        StatusCode::OK,
        crate::Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": err.to_jsonrpc_error()
        })),
    )
        .into_response()
}

pub(super) async fn handle_a2a_unscoped(
    State(state): State<Arc<DaemonState>>,
    Extension(auth): Extension<GatewayAuthContext>,
    body: axum::body::Bytes,
) -> Response {
    handle_a2a_inner(state, None, auth, body).await
}

pub(super) async fn handle_a2a_scoped(
    State(state): State<Arc<DaemonState>>,
    Path(workspace_id): Path<String>,
    Extension(auth): Extension<GatewayAuthContext>,
    body: axum::body::Bytes,
) -> Response {
    handle_a2a_inner(state, Some(workspace_id), auth, body).await
}

async fn handle_a2a_inner(
    state: Arc<DaemonState>,
    workspace_id: Option<String>,
    auth: GatewayAuthContext,
    body: axum::body::Bytes,
) -> Response {
    if let Err(err) = resolve_workspace_ids(&state, workspace_id.as_deref(), &auth.config).await {
        if matches!(err, GatewayError::WorkspaceNotFound(_)) {
            return (
                StatusCode::NOT_FOUND,
                crate::Json(json!({ "error": err.message() })),
            )
                .into_response();
        }
        return gateway_err(None, err);
    }

    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return jsonrpc_err(None, -32700, &format!("Parse error: {e}")),
    };
    let Some(obj) = req.as_object() else {
        return jsonrpc_err(
            None,
            -32600,
            "Invalid Request: JSON-RPC payload must be an object",
        );
    };

    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
        return jsonrpc_err(id, -32600, "Invalid Request: missing `method`");
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "message/send" | "tasks/send" | "SendMessage" => {
            handle_a2a_send(state, workspace_id.as_deref(), &auth, id, params).await
        }
        "message/stream" | "tasks/sendSubscribe" | "SendStreamingMessage" => {
            handle_a2a_stream(state, workspace_id.as_deref(), &auth, id, params).await
        }
        "tasks/get" | "GetTask" => {
            handle_a2a_tasks_get(state, workspace_id.as_deref(), &auth, id, params).await
        }
        "tasks/cancel" | "CancelTask" => {
            handle_a2a_tasks_cancel(state, workspace_id.as_deref(), &auth, id, params).await
        }
        other => jsonrpc_err(id, -32601, &format!("Method not found: {other}")),
    }
}

pub(crate) fn extract_skill_name(params: &Value) -> Option<String> {
    let candidates = [
        params.get("skillId"),
        params.get("skill_id"),
        params.get("skill"),
        params.get("workflow"),
        params.get("workflow_name"),
        params.pointer("/metadata/skillId"),
        params.pointer("/metadata/skill_id"),
        params.pointer("/metadata/workflow"),
        params.pointer("/message/metadata/skillId"),
        params.pointer("/message/metadata/skill_id"),
        params.pointer("/message/metadata/workflow"),
    ];
    for c in candidates {
        if let Some(s) = c.and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    None
}

pub(crate) fn extract_context_id(params: &Value) -> String {
    let candidates = [
        params.pointer("/message/contextId"),
        params.get("contextId"),
        params.get("sessionId"),
        params.pointer("/message/sessionId"),
        params.pointer("/metadata/contextId"),
        params.pointer("/metadata/sessionId"),
        params.get("conversation_key"),
    ];
    for c in candidates {
        if let Some(s) = c.and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
            return s.to_string();
        }
    }
    format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

pub(crate) fn extract_a2a_input(params: &Value, wf: &ParsedWorkflow) -> Result<Value, GatewayError> {
    if let Some(explicit_input) = params.get("input") {
        if !explicit_input.is_null() {
            if explicit_input.is_object() {
                return Ok(explicit_input.clone());
            }
            return Err(GatewayError::InvalidParams(
                "Invalid params: `input` must be a JSON object".to_string(),
            ));
        }
    }

    if let Some(parts) = params
        .pointer("/message/parts")
        .and_then(|v| v.as_array())
    {
        for part in parts {
            let kind = part
                .get("kind")
                .or_else(|| part.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if (kind == "data" || (kind.is_empty() && part.get("data").is_some()))
                && part.get("data").is_some_and(|d| d.is_object())
            {
                return Ok(part["data"].clone());
            }
        }
        for part in parts {
            let kind = part
                .get("kind")
                .or_else(|| part.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if kind == "text" || (kind.is_empty() && part.get("text").is_some()) {
                if let Some(raw_text) = part.get("text").and_then(|v| v.as_str()) {
                    let trimmed = raw_text.trim();
                    if trimmed.starts_with('{') {
                        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) {
                            return Ok(Value::Object(obj));
                        }
                    }
                    let inferred = infer_input_fields_with_workspace(wf, None);
                    let str_candidates: Vec<_> = inferred
                        .iter()
                        .filter(|f| {
                            f.field_type == "string" && !f.secret && f.enum_values.is_empty()
                        })
                        .collect();
                    let target_field = str_candidates
                        .iter()
                        .copied()
                        .find(|f| f.required)
                        .or_else(|| str_candidates.first().copied())
                        .map(|f| f.name.clone());
                    if let Some(field) = target_field {
                        return Ok(json!({ field: raw_text }));
                    }
                    if let Some(props) = wf
                        .input_schema
                        .as_ref()
                        .and_then(|s| s.get("properties"))
                        .and_then(|p| p.as_object())
                    {
                        if let Some(first_key) = props.keys().next() {
                            return Ok(json!({ first_key: raw_text }));
                        }
                    }
                    return Ok(json!({ "text": raw_text }));
                }
            }
        }
    }

    Ok(json!({}))
}

pub(crate) async fn resolve_a2a_target(
    state: &DaemonState,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    params: &Value,
) -> Result<PublishedWorkflowView, GatewayError> {
    if let Some(skill_name) = extract_skill_name(params) {
        return resolve_published_target(
            state,
            workspace_id,
            &auth.config,
            &skill_name,
            &auth.actor,
        )
        .await;
    }

    let available =
        list_published_workflows(state, workspace_id, &auth.config, &auth.actor).await?;
    let mut iter = available.into_iter();
    match (iter.next(), iter.next()) {
        (Some(single), None) => Ok(single),
        (None, _) => Err(GatewayError::WorkflowNotFound(
            "not_found: no permitted published workflows available".to_string(),
        )),
        (Some(_), Some(_)) => Err(GatewayError::InvalidParams(
            "Invalid params: multiple published workflows available; specify `skillId` or `workflow`"
                .to_string(),
        )),
    }
}

enum A2aRunStartOutcome {
    Started {
        context_id: String,
        run: RunRecord,
    },
    Existing {
        context_id: String,
        detail: RunDetail,
    },
}

fn validate_caller_task_id(raw: &str) -> Result<String, GatewayError> {
    let trimmed = raw.trim();
    if trimmed.len() > 128 {
        return Err(GatewayError::InvalidParams(
            "Invalid params: task_id cannot exceed 128 characters".to_string(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err(GatewayError::InvalidParams(
            "Invalid params: task_id must contain only `[A-Za-z0-9._:-]`".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn extract_caller_task_id(params: &Value) -> Result<Option<String>, GatewayError> {
    let id_val = params.get("id");
    let msg_task_id_val = params.pointer("/message/taskId");
    let fallback_vals = [
        params.get("taskId"),
        params.pointer("/message/task_id"),
        params.get("task_id"),
    ];

    let parse_opt = |val: Option<&Value>, label: &str| -> Result<Option<String>, GatewayError> {
        match val {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    Ok(None)
                } else {
                    validate_caller_task_id(t).map(Some)
                }
            }
            Some(_) => Err(GatewayError::InvalidParams(format!(
                "Invalid params: `{label}` must be a string"
            ))),
        }
    };

    let p_id = parse_opt(id_val, "id")?;
    let m_tid = parse_opt(msg_task_id_val, "message.taskId")?;
    if let (Some(a), Some(b)) = (&p_id, &m_tid) {
        if a != b {
            return Err(GatewayError::InvalidParams(
                "Invalid params: conflicting `params.id` and `params.message.taskId`".to_string(),
            ));
        }
    }
    if let Some(id) = p_id.or(m_tid) {
        return Ok(Some(id));
    }
    for val in fallback_vals {
        if let Some(id) = parse_opt(val, "taskId")? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn verify_existing_task_ownership(
    detail: &RunDetail,
    workspace_id: Option<&str>,
    actor: &Actor,
    task_id: &str,
) -> Result<(), GatewayError> {
    if detail.run.origin.kind != "a2a"
        || detail.run.actor.is_local()
        || detail.run.actor.id.eq_ignore_ascii_case("local")
        || detail.run.parent_trace_id.is_some()
    {
        return Err(GatewayError::Forbidden(format!(
            "forbidden: task `{task_id}` is not an external A2A task"
        )));
    }
    if let Some(ws) = workspace_id {
        if detail.run.workspace_id != ws {
            return Err(GatewayError::Forbidden(format!(
                "forbidden: task `{task_id}` belongs to a different workspace"
            )));
        }
    }
    if detail.run.actor.kind != actor.kind || detail.run.actor.id != actor.id {
        return Err(GatewayError::Forbidden(format!(
            "forbidden: actor `{}` does not own task `{task_id}`",
            actor.qualified_id()
        )));
    }
    Ok(())
}

async fn start_or_resume_a2a_run(
    state: &Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    params: &Value,
) -> Result<A2aRunStartOutcome, GatewayError> {
    let caller_task_id = extract_caller_task_id(params)?;

    if let Some(ref tid) = caller_task_id {
        if let Some(existing) = state
            .store
            .get_run_detail(tid)
            .await
            .map_err(GatewayError::Internal)?
        {
            verify_existing_task_ownership(&existing, workspace_id, &auth.actor, tid)?;
            if extract_skill_name(params).is_some() {
                let target = resolve_a2a_target(state, workspace_id, auth, params).await?;
                if target.workflow_name != existing.run.workflow_name {
                    return Err(GatewayError::InvalidParams(format!(
                        "Invalid params: task `{tid}` already exists for workflow `{}`",
                        existing.run.workflow_name
                    )));
                }
            }
            let context_id = existing
                .run
                .conversation_key
                .clone()
                .unwrap_or_else(|| existing.run.session_id.clone());
            return Ok(A2aRunStartOutcome::Existing {
                context_id,
                detail: existing,
            });
        }
    }

    let target = resolve_a2a_target(state, workspace_id, auth, params).await?;
    let input = extract_a2a_input(params, &target.parsed)?;
    let context_id = extract_context_id(params);
    let conversation_key = if target.has_conversation {
        Some(context_id.clone())
    } else {
        None
    };

    match dispatch_published_run_with_trace_id(
        state,
        &target,
        input,
        conversation_key,
        Some(context_id.clone()),
        "a2a",
        caller_task_id.clone(),
    )
    .await
    {
        Ok(run) => Ok(A2aRunStartOutcome::Started { context_id, run }),
        Err(err) => {
            if let Some(ref tid) = caller_task_id {
                if let Ok(Some(existing)) = state.store.get_run_detail(tid).await {
                    verify_existing_task_ownership(&existing, workspace_id, &auth.actor, tid)?;
                    if target.workflow_name != existing.run.workflow_name {
                        return Err(GatewayError::InvalidParams(format!(
                            "Invalid params: task `{tid}` already exists for workflow `{}`",
                            existing.run.workflow_name
                        )));
                    }
                    let ctx = existing
                        .run
                        .conversation_key
                        .clone()
                        .unwrap_or_else(|| existing.run.session_id.clone());
                    return Ok(A2aRunStartOutcome::Existing {
                        context_id: ctx,
                        detail: existing,
                    });
                }
            }
            Err(err)
        }
    }
}

pub(crate) async fn is_run_or_descendant(
    state: &DaemonState,
    root_trace_id: &str,
    candidate_trace_id: &str,
    known: &mut HashSet<String>,
) -> bool {
    if known.contains(candidate_trace_id) {
        return true;
    }
    if let Ok(Some(detail)) = state.store.get_run_detail(root_trace_id).await {
        for c in &detail.child_runs {
            known.insert(c.trace_id.clone());
        }
    }
    known.contains(candidate_trace_id)
}

async fn handle_a2a_send(
    state: Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    id: Option<Value>,
    params: Value,
) -> Response {
    let mut rx = state.events_tx.subscribe();
    let initial_run = match start_or_resume_a2a_run(&state, workspace_id, auth, &params).await {
        Ok(A2aRunStartOutcome::Existing { detail, .. }) => {
            if is_terminal_run_status(detail.run.status) || detail_waiting_for_operator(&detail) {
                return jsonrpc_ok(id, build_a2a_task_from_detail(&detail));
            }
            detail.run
        }
        Ok(A2aRunStartOutcome::Started { run, .. }) => run,
        Err(err) => return gateway_err(id, err),
    };

    let blocking = params
        .pointer("/configuration/blocking")
        .and_then(|v| v.as_bool());
    let wait_budget = match blocking {
        Some(false) => Duration::ZERO,
        Some(true) => Duration::from_secs(60),
        None => Duration::from_millis(350),
    };

    if wait_budget.is_zero() {
        return jsonrpc_ok(id, build_a2a_task_from_run(&initial_run));
    }

    let root_trace_id = initial_run.trace_id.clone();
    let mut known_traces = HashSet::from([root_trace_id.clone()]);
    let deadline = Instant::now() + wait_budget;
    let mut poll_tick = tokio::time::interval(Duration::from_millis(40));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
            if is_terminal_run_status(detail.run.status) || detail_waiting_for_operator(&detail) {
                return jsonrpc_ok(id, build_a2a_task_from_detail(&detail));
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            _ = poll_tick.tick() => {}
            evt_res = tokio::time::timeout(remaining, rx.recv()) => {
                match evt_res {
                    Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == root_trace_id => {
                        if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                            return jsonrpc_ok(id, build_a2a_task_from_detail(&detail));
                        }
                        return jsonrpc_ok(id, build_a2a_task_from_run(&run));
                    }
                    Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) => {
                        if is_run_or_descendant(&state, &root_trace_id, &approval.trace_id, &mut known_traces).await {
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                return jsonrpc_ok(id, build_a2a_task_from_detail(&detail));
                            }
                        }
                    }
                    Ok(Ok(RunEvent::HumanInputRequested { trace_id, .. })) => {
                        if is_run_or_descendant(&state, &root_trace_id, &trace_id, &mut known_traces).await {
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                return jsonrpc_ok(id, build_a2a_task_from_detail(&detail));
                            }
                        }
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                    _ => {}
                }
            }
        }
    }

    match state.store.get_run_detail(&root_trace_id).await {
        Ok(Some(detail)) => jsonrpc_ok(id, build_a2a_task_from_detail(&detail)),
        _ => jsonrpc_ok(id, build_a2a_task_from_run(&initial_run)),
    }
}

fn sse_jsonrpc_event(id: &Value, result: Value) -> Result<Event, Infallible> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    });
    let data = serde_json::to_string(&payload).unwrap_or_default();
    Ok(Event::default().data(data))
}

async fn handle_a2a_stream(
    state: Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    id: Option<Value>,
    params: Value,
) -> Response {
    let rx = state.events_tx.subscribe();
    let (context_id, initial_run) =
        match start_or_resume_a2a_run(&state, workspace_id, auth, &params).await {
            Ok(A2aRunStartOutcome::Started { context_id, run }) => (context_id, run),
            Ok(A2aRunStartOutcome::Existing { context_id, detail }) => (context_id, detail.run),
            Err(err) => return gateway_err(id, err),
        };

    let req_id = id.unwrap_or(Value::Null);
    let root_trace_id = initial_run.trace_id.clone();

    let stream = async_stream_channel(state, req_id, root_trace_id, context_id, initial_run, rx);
    Sse::new(stream).keep_alive(KeepAlive::default()).into_response()
}

fn async_stream_channel(
    state: Arc<DaemonState>,
    req_id: Value,
    root_trace_id: String,
    context_id: String,
    initial_run: RunRecord,
    mut rx: tokio::sync::broadcast::Receiver<RunEvent>,
) -> tokio_stream::wrappers::ReceiverStream<Result<Event, Infallible>> {
    let (tx, out_rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);

    tokio::spawn(async move {
        let initial_state = map_run_status_to_a2a_state(initial_run.status);
        if !is_terminal_run_status(initial_run.status) {
            let _ = tx
                .send(sse_jsonrpc_event(
                    &req_id,
                    json!({
                        "kind": "status-update",
                        "taskId": root_trace_id,
                        "contextId": context_id,
                        "status": {
                            "state": initial_state,
                            "timestamp": Utc::now().to_rfc3339()
                        },
                        "final": false
                    }),
                ))
                .await;
        }

        let mut known_traces = HashSet::from([root_trace_id.clone()]);
        let mut last_operator_wait = false;
        let mut last_state = initial_state.to_string();
        let mut poll_tick = tokio::time::interval(Duration::from_millis(120));
        poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                if is_terminal_run_status(detail.run.status) {
                    emit_terminal_sse_events(&tx, &req_id, &context_id, &detail).await;
                    break;
                }
                let waiting_op = detail_waiting_for_operator(&detail);
                let cur_state = map_run_status_to_a2a_state(detail.run.status).to_string();
                if waiting_op != last_operator_wait || cur_state != last_state {
                    last_operator_wait = waiting_op;
                    last_state = cur_state.clone();
                    let mut status = json!({
                        "state": cur_state,
                        "timestamp": Utc::now().to_rfc3339()
                    });
                    if waiting_op {
                        status["message"] = agent_text_message(OPERATOR_WAIT_MESSAGE);
                    }
                    let _ = tx
                        .send(sse_jsonrpc_event(
                            &req_id,
                            json!({
                                "kind": "status-update",
                                "taskId": root_trace_id,
                                "contextId": context_id,
                                "status": status,
                                "final": false
                            }),
                        ))
                        .await;
                }
            }

            tokio::select! {
                _ = tx.closed() => break,
                _ = poll_tick.tick() => {}
                evt_res = rx.recv() => {
                    match evt_res {
                        Ok(RunEvent::RunStarted { run }) if run.trace_id == root_trace_id => {
                            let st = map_run_status_to_a2a_state(run.status).to_string();
                            if st != last_state {
                                last_state = st.clone();
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": st,
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": false
                                }))).await;
                            }
                        }
                        Ok(RunEvent::ApprovalRequested { approval, .. }) => {
                            if is_run_or_descendant(&state, &root_trace_id, &approval.trace_id, &mut known_traces).await && !last_operator_wait {
                                last_operator_wait = true;
                                last_state = "working".to_string();
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": "working",
                                        "message": agent_text_message(OPERATOR_WAIT_MESSAGE),
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": false
                                }))).await;
                            }
                        }
                        Ok(RunEvent::HumanInputRequested { trace_id, .. }) => {
                            if is_run_or_descendant(&state, &root_trace_id, &trace_id, &mut known_traces).await && !last_operator_wait {
                                last_operator_wait = true;
                                last_state = "working".to_string();
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": "working",
                                        "message": agent_text_message(OPERATOR_WAIT_MESSAGE),
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": false
                                }))).await;
                            }
                        }
                        Ok(RunEvent::ApprovalResolved { approval }) => {
                            if is_run_or_descendant(&state, &root_trace_id, &approval.trace_id, &mut known_traces).await {
                                last_operator_wait = false;
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": "working",
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": false
                                }))).await;
                            }
                        }
                        Ok(RunEvent::HumanInputResolved { trace_id, .. }) => {
                            if is_run_or_descendant(&state, &root_trace_id, &trace_id, &mut known_traces).await {
                                last_operator_wait = false;
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": "working",
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": false
                                }))).await;
                            }
                        }
                        Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == root_trace_id => {
                            if let Ok(Some(detail)) = state.store.get_run_detail(&root_trace_id).await {
                                emit_terminal_sse_events(&tx, &req_id, &context_id, &detail).await;
                            } else {
                                let st = map_run_status_to_a2a_state(run.status);
                                let _ = tx.send(sse_jsonrpc_event(&req_id, json!({
                                    "kind": "status-update",
                                    "taskId": root_trace_id,
                                    "contextId": context_id,
                                    "status": {
                                        "state": st,
                                        "timestamp": Utc::now().to_rfc3339()
                                    },
                                    "final": true
                                }))).await;
                            }
                            break;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
            }
        }
    });

    tokio_stream::wrappers::ReceiverStream::new(out_rx)
}

async fn emit_terminal_sse_events(
    tx: &tokio::sync::mpsc::Sender<Result<Event, Infallible>>,
    req_id: &Value,
    context_id: &str,
    detail: &RunDetail,
) {
    let artifacts = build_completed_artifacts(detail);
    for artifact in artifacts {
        let _ = tx
            .send(sse_jsonrpc_event(
                req_id,
                json!({
                    "kind": "artifact-update",
                    "taskId": detail.run.trace_id,
                    "contextId": context_id,
                    "artifact": artifact,
                    "lastChunk": true
                }),
            ))
            .await;
    }
    let task = build_a2a_task_from_detail(detail);
    let _ = tx
        .send(sse_jsonrpc_event(
            req_id,
            json!({
                "kind": "status-update",
                "taskId": detail.run.trace_id,
                "contextId": context_id,
                "status": task["status"],
                "final": true
            }),
        ))
        .await;
}

fn extract_task_id(params: &Value) -> Option<String> {
    [params.get("id"), params.get("taskId"), params.get("task_id")]
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

async fn load_caller_owned_task(
    state: &DaemonState,
    workspace_id: Option<&str>,
    actor: &Actor,
    task_id: &str,
) -> Result<RunDetail, GatewayError> {
    let detail = state
        .store
        .get_run_detail(task_id)
        .await
        .map_err(GatewayError::Internal)?
        .ok_or_else(|| GatewayError::TaskNotFound(format!("task `{task_id}` not found")))?;

    if detail.run.origin.kind != "a2a"
        || detail.run.actor.is_local()
        || detail.run.actor.id.eq_ignore_ascii_case("local")
        || detail.run.parent_trace_id.is_some()
    {
        return Err(GatewayError::TaskNotFound(format!(
            "task `{task_id}` not found"
        )));
    }

    if let Some(ws) = workspace_id {
        if detail.run.workspace_id != ws {
            return Err(GatewayError::TaskNotFound(format!(
                "task `{task_id}` not found in workspace `{ws}`"
            )));
        }
    }

    if detail.run.actor.kind != actor.kind || detail.run.actor.id != actor.id {
        return Err(GatewayError::Forbidden(format!(
            "forbidden: actor `{}` does not own task `{task_id}`",
            actor.qualified_id()
        )));
    }

    Ok(detail)
}

async fn handle_a2a_tasks_get(
    state: Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    id: Option<Value>,
    params: Value,
) -> Response {
    let Some(task_id) = extract_task_id(&params) else {
        return jsonrpc_err(id, -32602, "Invalid params: missing `id` / `taskId`");
    };
    match load_caller_owned_task(&state, workspace_id, &auth.actor, &task_id).await {
        Ok(detail) => jsonrpc_ok(id, build_a2a_task_from_detail(&detail)),
        Err(err) => gateway_err(id, err),
    }
}

async fn handle_a2a_tasks_cancel(
    state: Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    id: Option<Value>,
    params: Value,
) -> Response {
    let Some(task_id) = extract_task_id(&params) else {
        return jsonrpc_err(id, -32602, "Invalid params: missing `id` / `taskId`");
    };
    let detail = match load_caller_owned_task(&state, workspace_id, &auth.actor, &task_id).await {
        Ok(d) => d,
        Err(err) => return gateway_err(id, err),
    };

    if is_terminal_run_status(detail.run.status) {
        return gateway_err(
            id,
            GatewayError::TaskNotCancelable(format!(
                "task_not_cancelable: task `{task_id}` is already in terminal state `{}`",
                map_run_status_to_a2a_state(detail.run.status)
            )),
        );
    }

    if let Err(err) = state.cancel_run(&task_id).await {
        return gateway_err(id, GatewayError::Internal(err));
    }

    match state.store.get_run_detail(&task_id).await {
        Ok(Some(updated)) => jsonrpc_ok(id, build_a2a_task_from_detail(&updated)),
        _ => {
            let mut canceled = detail;
            canceled.run.status = RunStatus::Cancelled;
            jsonrpc_ok(id, build_a2a_task_from_detail(&canceled))
        }
    }
}
