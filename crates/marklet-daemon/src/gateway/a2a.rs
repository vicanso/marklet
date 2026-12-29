use std::collections::{HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use chrono::Utc;
use marklet_core::config::a2a_card::{build_agent_card, AgentCardSkill, AgentCardSpec};
use marklet_core::config::actors::Actor;
use marklet_core::config::identity::{validate_probe_nonce, VerifiedExternalActor};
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
    omit_public_url: bool,
) -> String {
    let suffix = match workspace_id {
        Some(ws) => format!("/workspaces/{ws}/a2a"),
        None => "/a2a".to_string(),
    };
    if !omit_public_url
        && let Some(public_url) = auth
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
    build_agent_card_json_inner(state, auth, headers, workspace_id, false).await
}

async fn build_agent_card_json_inner(
    state: &DaemonState,
    auth: &GatewayAuthContext,
    headers: &HeaderMap,
    workspace_id: Option<&str>,
    omit_public_url: bool,
) -> Result<Value, GatewayError> {
    let workflows = list_published_workflows(state, workspace_id, &auth.config, &auth.actor).await?;
    let url = resolve_agent_card_url(state, auth, headers, workspace_id, omit_public_url).await;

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

    let skills: Vec<AgentCardSkill> = workflows
        .into_iter()
        .map(|w| AgentCardSkill {
            id: w.exposed_name,
            name: w.title.unwrap_or_else(|| w.workflow_name),
            description: w.description,
            can_pause_for_operator: w.can_pause_for_operator,
            has_conversation: w.has_conversation,
            input_schema: w.input_schema,
            output_schema: w.output_schema,
        })
        .collect();

    Ok(build_agent_card(&AgentCardSpec {
        name: &name,
        description,
        version,
        url: Some(&url),
        skills: &skills,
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

    let card = match build_agent_card_json_inner(
        &state,
        &auth,
        &headers,
        workspace_id,
        challenge.is_some(),
    )
    .await
    {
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
        let (local_agent_id, sig_b64) = match state
            .identity
            .sign_lan_probe(Some(&auth.config), &nonce)
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let status = if err.starts_with("invalid_challenge:") {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                return (status, crate::Json(json!({ "error": err }))).into_response();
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A2aDispatchMode {
    Live,
    OfflineInbox,
}

pub struct A2aDispatchRequest<'a> {
    pub auth: &'a GatewayAuthContext,
    pub workspace_id: Option<&'a str>,
    pub envelope_task_id: Option<&'a str>,
    pub mode: A2aDispatchMode,
    pub raw_body: &'a [u8],
}

pub enum A2aDispatchOutcome {
    SendTask {
        rpc_id: Value,
        task_id: String,
        context_id: String,
        task_json: Value,
        terminal: bool,
        progress: A2aRunProgressStream,
    },
    Stream {
        rpc_id: Value,
        progress: A2aRunProgressStream,
    },
    TaskSnapshot {
        rpc_id: Value,
        task_json: Value,
    },
}

#[derive(Debug)]
pub enum A2aDispatchError {
    WorkspaceNotFound(String),
    JsonRpc {
        id: Option<Value>,
        code: i64,
        message: String,
        data: Option<Value>,
        forbidden: bool,
    },
}

impl A2aDispatchError {
    fn from_gateway(id: Option<Value>, err: GatewayError) -> Self {
        let forbidden = matches!(err, GatewayError::Forbidden(_));
        let rpc = err.to_jsonrpc_error();
        let code = rpc["code"].as_i64().unwrap_or(-32603);
        let message = rpc["message"]
            .as_str()
            .unwrap_or_else(|| err.message())
            .to_string();
        let data = rpc.get("data").cloned();
        Self::JsonRpc {
            id,
            code,
            message,
            data,
            forbidden,
        }
    }

    pub fn into_response(self) -> Response {
        match self {
            Self::WorkspaceNotFound(msg) => (
                StatusCode::NOT_FOUND,
                crate::Json(json!({ "error": msg })),
            )
                .into_response(),
            Self::JsonRpc {
                id,
                code,
                message,
                data,
                ..
            } => {
                let mut err_obj = json!({ "code": code, "message": message });
                if let Some(d) = data {
                    err_obj["data"] = d;
                }
                (
                    StatusCode::OK,
                    crate::Json(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "error": err_obj
                    })),
                )
                    .into_response()
            }
        }
    }
}

pub struct PublishedA2aGateway;

impl PublishedA2aGateway {
    pub async fn dispatch(
        state: &Arc<DaemonState>,
        req: A2aDispatchRequest<'_>,
    ) -> Result<A2aDispatchOutcome, A2aDispatchError> {
        if let Err(err) = resolve_workspace_ids(state, req.workspace_id, &req.auth.config).await {
            if let GatewayError::WorkspaceNotFound(m) = err {
                return Err(A2aDispatchError::WorkspaceNotFound(m));
            }
            return Err(A2aDispatchError::from_gateway(None, err));
        }

        let payload: Value = serde_json::from_slice(req.raw_body).map_err(|e| {
            A2aDispatchError::JsonRpc {
                id: None,
                code: -32700,
                message: format!("Parse error: {e}"),
                data: None,
                forbidden: false,
            }
        })?;
        let Some(obj) = payload.as_object() else {
            return Err(A2aDispatchError::JsonRpc {
                id: None,
                code: -32600,
                message: "Invalid Request: JSON-RPC payload must be an object".to_string(),
                data: None,
                forbidden: false,
            });
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
            return Err(A2aDispatchError::JsonRpc {
                id,
                code: -32600,
                message: "Invalid Request: missing `method`".to_string(),
                data: None,
                forbidden: false,
            });
        };
        let mut params = obj.get("params").cloned().unwrap_or(Value::Null);

        let is_send = matches!(method, "message/send" | "tasks/send" | "SendMessage");
        let is_stream = matches!(
            method,
            "message/stream" | "tasks/sendSubscribe" | "SendStreamingMessage"
        );
        let is_get = matches!(method, "tasks/get" | "GetTask");
        let is_cancel = matches!(method, "tasks/cancel" | "CancelTask");

        match (req.mode, is_send, is_stream, is_get, is_cancel) {
            (A2aDispatchMode::OfflineInbox, false, _, _, _) => {
                return Err(A2aDispatchError::JsonRpc {
                    id,
                    code: -32601,
                    message: format!("Method not found: {method}"),
                    data: None,
                    forbidden: false,
                });
            }
            (A2aDispatchMode::Live, false, false, false, false) => {
                return Err(A2aDispatchError::JsonRpc {
                    id,
                    code: -32601,
                    message: format!("Method not found: {method}"),
                    data: None,
                    forbidden: false,
                });
            }
            _ => {}
        }

        if is_get {
            let Some(task_id) = extract_task_id(&params) else {
                return Err(A2aDispatchError::JsonRpc {
                    id,
                    code: -32602,
                    message: "Invalid params: missing `id` / `taskId`".to_string(),
                    data: None,
                    forbidden: false,
                });
            };
            let detail = Self::get_owned_task(
                state,
                &req.auth.actor,
                req.workspace_id,
                &task_id,
            )
            .await
            .map_err(|e| A2aDispatchError::from_gateway(id.clone(), e))?;
            return Ok(A2aDispatchOutcome::TaskSnapshot {
                rpc_id: id.unwrap_or(Value::Null),
                task_json: build_a2a_task_from_detail(&detail),
            });
        }

        if is_cancel {
            let Some(task_id) = extract_task_id(&params) else {
                return Err(A2aDispatchError::JsonRpc {
                    id,
                    code: -32602,
                    message: "Invalid params: missing `id` / `taskId`".to_string(),
                    data: None,
                    forbidden: false,
                });
            };
            let detail = Self::get_owned_task(
                state,
                &req.auth.actor,
                req.workspace_id,
                &task_id,
            )
            .await
            .map_err(|e| A2aDispatchError::from_gateway(id.clone(), e))?;

            if is_terminal_run_status(detail.run.status) {
                return Err(A2aDispatchError::from_gateway(
                    id,
                    GatewayError::TaskNotCancelable(format!(
                        "task_not_cancelable: task `{task_id}` is already in terminal state `{}`",
                        map_run_status_to_a2a_state(detail.run.status)
                    )),
                ));
            }

            if let Err(err) = state.cancel_run(&task_id).await {
                return Err(A2aDispatchError::from_gateway(id, GatewayError::Internal(err)));
            }

            let task_json = match state.store.get_run_detail(&task_id).await {
                Ok(Some(updated)) => build_a2a_task_from_detail(&updated),
                _ => {
                    let mut canceled = detail;
                    canceled.run.status = RunStatus::Cancelled;
                    build_a2a_task_from_detail(&canceled)
                }
            };
            return Ok(A2aDispatchOutcome::TaskSnapshot {
                rpc_id: id.unwrap_or(Value::Null),
                task_json,
            });
        }

        if let Some(env_raw) = req.envelope_task_id {
            let env_tid = validate_caller_task_id(env_raw)
                .map_err(|e| A2aDispatchError::from_gateway(id.clone(), e))?;
            let body_tid = extract_caller_task_id(&params)
                .map_err(|e| A2aDispatchError::from_gateway(id.clone(), e))?;
            if body_tid.as_deref().is_some_and(|b| b != env_tid) {
                return Err(A2aDispatchError::from_gateway(
                    id,
                    GatewayError::InvalidParams(
                        "Invalid params: conflicting envelope `task_id` and payload `taskId`"
                            .to_string(),
                    ),
                ));
            }
            if body_tid.is_none() {
                if !params.is_object() {
                    params = json!({});
                }
                if let Some(map) = params.as_object_mut() {
                    map.insert("id".to_string(), Value::String(env_tid));
                }
            }
        }

        let rx = state.events_tx.subscribe();
        let started = start_or_resume_a2a_run(state, req.workspace_id, req.auth, &params)
            .await
            .map_err(|e| A2aDispatchError::from_gateway(id.clone(), e))?;

        let (context_id, initial_run, initial_detail) = match started {
            A2aRunStartOutcome::Started { context_id, run } => (context_id, run, None),
            A2aRunStartOutcome::Existing { context_id, detail } => {
                let run = detail.run.clone();
                (context_id, run, Some(detail))
            }
        };

        let task_id = initial_run.trace_id.clone();
        let mut progress = A2aRunProgressStream::new(
            state.clone(),
            task_id.clone(),
            context_id.clone(),
            initial_run.clone(),
            initial_detail.as_ref(),
            rx,
        );
        let rpc_id = id.unwrap_or(Value::Null);

        if is_stream {
            return Ok(A2aDispatchOutcome::Stream { rpc_id, progress });
        }

        let mut task_json = match initial_detail.as_ref() {
            Some(detail) => build_a2a_task_from_detail(detail),
            None => build_a2a_task_from_run(&initial_run),
        };
        let already_paused_or_done = initial_detail.as_ref().is_some_and(|detail| {
            is_terminal_run_status(detail.run.status) || detail_waiting_for_operator(detail)
        });

        let wait_budget = match req.mode {
            A2aDispatchMode::OfflineInbox => Duration::ZERO,
            A2aDispatchMode::Live if already_paused_or_done => Duration::ZERO,
            A2aDispatchMode::Live => match params
                .pointer("/configuration/blocking")
                .and_then(|v| v.as_bool())
            {
                Some(false) => Duration::ZERO,
                Some(true) => Duration::from_secs(60),
                None => Duration::from_millis(350),
            },
        };

        if !wait_budget.is_zero() {
            task_json = progress
                .wait_for_pause_or_terminal(wait_budget, task_json)
                .await;
        }

        let terminal = matches!(
            task_json["status"]["state"].as_str(),
            Some("completed" | "failed" | "rejected" | "canceled")
        );

        Ok(A2aDispatchOutcome::SendTask {
            rpc_id,
            task_id,
            context_id,
            task_json,
            terminal,
            progress,
        })
    }

    pub async fn get_owned_task(
        state: &DaemonState,
        caller: &VerifiedExternalActor,
        workspace_id: Option<&str>,
        task_id: &str,
    ) -> Result<RunDetail, GatewayError> {
        load_caller_owned_task(state, workspace_id, caller, task_id).await
    }
}

async fn handle_a2a_inner(
    state: Arc<DaemonState>,
    workspace_id: Option<String>,
    auth: GatewayAuthContext,
    body: axum::body::Bytes,
) -> Response {
    match PublishedA2aGateway::dispatch(
        &state,
        A2aDispatchRequest {
            auth: &auth,
            workspace_id: workspace_id.as_deref(),
            envelope_task_id: None,
            mode: A2aDispatchMode::Live,
            raw_body: &body,
        },
    )
    .await
    {
        Ok(A2aDispatchOutcome::SendTask {
            rpc_id, task_json, ..
        }) => jsonrpc_ok(Some(rpc_id), task_json),
        Ok(A2aDispatchOutcome::Stream { rpc_id, progress }) => {
            Sse::new(progress.into_axum_sse(rpc_id))
                .keep_alive(KeepAlive::default())
                .into_response()
        }
        Ok(A2aDispatchOutcome::TaskSnapshot { rpc_id, task_json }) => {
            jsonrpc_ok(Some(rpc_id), task_json)
        }
        Err(err) => err.into_response(),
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

#[derive(Debug, Clone)]
pub(crate) enum A2aRunProgressItem {
    StatusUpdate {
        task_id: String,
        context_id: String,
        status: Value,
        task_json: Value,
        state: String,
        terminal: bool,
    },
    ArtifactUpdate {
        task_id: String,
        context_id: String,
        artifact: Value,
    },
}

/// Pre-subscribed live progress stream for a Published Workflow A2A `Run`, shared across direct
/// blocking waits, Axum SSE streams, and Hub Relay `TaskSync` / `OfflineAck` forwarders.
pub struct A2aRunProgressStream {
    state: Arc<DaemonState>,
    root_trace_id: String,
    context_id: String,
    initial_run: RunRecord,
    rx: tokio::sync::broadcast::Receiver<RunEvent>,
    known_traces: HashSet<String>,
    last_operator_wait: bool,
    last_state: String,
    queued: VecDeque<A2aRunProgressItem>,
    poll_tick: tokio::time::Interval,
    finished: bool,
}

impl A2aRunProgressStream {
    fn new(
        state: Arc<DaemonState>,
        root_trace_id: String,
        context_id: String,
        initial_run: RunRecord,
        initial_detail: Option<&RunDetail>,
        rx: tokio::sync::broadcast::Receiver<RunEvent>,
    ) -> Self {
        let mut poll_tick = tokio::time::interval(Duration::from_millis(120));
        poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let last_operator_wait = initial_detail.is_some_and(detail_waiting_for_operator);
        let last_state = map_run_status_to_a2a_state(initial_run.status).to_string();
        let known_traces = HashSet::from([root_trace_id.clone()]);
        Self {
            state,
            root_trace_id,
            context_id,
            initial_run,
            rx,
            known_traces,
            last_operator_wait,
            last_state,
            queued: VecDeque::new(),
            poll_tick,
            finished: false,
        }
    }

    pub fn observe_existing_run(
        state: Arc<DaemonState>,
        root_trace_id: String,
        context_id: String,
        initial_detail: &RunDetail,
        rx: tokio::sync::broadcast::Receiver<RunEvent>,
    ) -> Self {
        Self::new(
            state,
            root_trace_id,
            context_id,
            initial_detail.run.clone(),
            Some(initial_detail),
            rx,
        )
    }

    pub async fn wait_for_pause_or_terminal(
        &mut self,
        wait_budget: Duration,
        initial_task: Value,
    ) -> Value {
        if wait_budget.is_zero() {
            return initial_task;
        }
        let deadline = Instant::now() + wait_budget;
        let mut fast_tick = tokio::time::interval(Duration::from_millis(40));
        fast_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            if let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await {
                if is_terminal_run_status(detail.run.status)
                    || detail_waiting_for_operator(&detail)
                {
                    return build_a2a_task_from_detail(&detail);
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::select! {
                _ = fast_tick.tick() => {}
                evt_res = tokio::time::timeout(remaining, self.rx.recv()) => {
                    match evt_res {
                        Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == self.root_trace_id => {
                            if let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await {
                                return build_a2a_task_from_detail(&detail);
                            }
                            return build_a2a_task_from_run(&run);
                        }
                        Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &approval.trace_id, &mut self.known_traces).await {
                                if let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await {
                                    return build_a2a_task_from_detail(&detail);
                                }
                            }
                        }
                        Ok(Ok(RunEvent::HumanInputRequested { trace_id, .. })) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &trace_id, &mut self.known_traces).await {
                                if let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await {
                                    return build_a2a_task_from_detail(&detail);
                                }
                            }
                        }
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                        _ => {}
                    }
                }
            }
        }

        match self.state.store.get_run_detail(&self.root_trace_id).await {
            Ok(Some(detail)) => build_a2a_task_from_detail(&detail),
            _ => initial_task,
        }
    }

    fn enqueue_terminal_detail(&mut self, detail: &RunDetail) {
        self.finished = true;
        for artifact in build_completed_artifacts(detail) {
            self.queued.push_back(A2aRunProgressItem::ArtifactUpdate {
                task_id: detail.run.trace_id.clone(),
                context_id: self.context_id.clone(),
                artifact,
            });
        }
        let task_json = build_a2a_task_from_detail(detail);
        let state = map_run_status_to_a2a_state(detail.run.status).to_string();
        self.last_state = state.clone();
        self.last_operator_wait = false;
        self.queued.push_back(A2aRunProgressItem::StatusUpdate {
            task_id: detail.run.trace_id.clone(),
            context_id: self.context_id.clone(),
            status: task_json["status"].clone(),
            task_json,
            state,
            terminal: true,
        });
    }

    async fn reconcile_from_store(&mut self) {
        let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await else {
            return;
        };
        if is_terminal_run_status(detail.run.status) {
            self.enqueue_terminal_detail(&detail);
            return;
        }
        let waiting_op = detail_waiting_for_operator(&detail);
        let cur_state = map_run_status_to_a2a_state(detail.run.status).to_string();
        if waiting_op != self.last_operator_wait || cur_state != self.last_state {
            self.last_operator_wait = waiting_op;
            self.last_state = cur_state.clone();
            let mut status = json!({
                "state": cur_state,
                "timestamp": Utc::now().to_rfc3339()
            });
            if waiting_op {
                status["message"] = agent_text_message(OPERATOR_WAIT_MESSAGE);
            }
            let task_json = build_a2a_task_from_detail(&detail);
            self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                task_id: self.root_trace_id.clone(),
                context_id: self.context_id.clone(),
                status,
                task_json,
                state: cur_state,
                terminal: false,
            });
        }
    }

    pub(crate) async fn next_item(&mut self) -> Option<A2aRunProgressItem> {
        loop {
            if let Some(item) = self.queued.pop_front() {
                return Some(item);
            }
            if self.finished {
                return None;
            }

            self.reconcile_from_store().await;
            if let Some(item) = self.queued.pop_front() {
                return Some(item);
            }

            tokio::select! {
                _ = self.poll_tick.tick() => {}
                evt_res = self.rx.recv() => {
                    match evt_res {
                        Ok(RunEvent::RunStarted { run }) if run.trace_id == self.root_trace_id => {
                            let st = map_run_status_to_a2a_state(run.status).to_string();
                            if st != self.last_state {
                                self.last_state = st.clone();
                                let status = json!({
                                    "state": st,
                                    "timestamp": Utc::now().to_rfc3339()
                                });
                                let task_json = build_a2a_task_from_run(&run);
                                self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                    task_id: self.root_trace_id.clone(),
                                    context_id: self.context_id.clone(),
                                    status,
                                    task_json,
                                    state: st,
                                    terminal: false,
                                });
                            }
                        }
                        Ok(RunEvent::ApprovalRequested { approval, .. }) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &approval.trace_id, &mut self.known_traces).await && !self.last_operator_wait {
                                self.last_operator_wait = true;
                                self.last_state = "working".to_string();
                                let status = json!({
                                    "state": "working",
                                    "message": agent_text_message(OPERATOR_WAIT_MESSAGE),
                                    "timestamp": Utc::now().to_rfc3339()
                                });
                                let task_json = match self.state.store.get_run_detail(&self.root_trace_id).await {
                                    Ok(Some(d)) => build_a2a_task_from_detail(&d),
                                    _ => {
                                        let mut tj = build_a2a_task_from_run(&self.initial_run);
                                        tj["status"] = status.clone();
                                        tj
                                    }
                                };
                                self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                    task_id: self.root_trace_id.clone(),
                                    context_id: self.context_id.clone(),
                                    status,
                                    task_json,
                                    state: "working".to_string(),
                                    terminal: false,
                                });
                            }
                        }
                        Ok(RunEvent::HumanInputRequested { trace_id, .. }) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &trace_id, &mut self.known_traces).await && !self.last_operator_wait {
                                self.last_operator_wait = true;
                                self.last_state = "working".to_string();
                                let status = json!({
                                    "state": "working",
                                    "message": agent_text_message(OPERATOR_WAIT_MESSAGE),
                                    "timestamp": Utc::now().to_rfc3339()
                                });
                                let task_json = match self.state.store.get_run_detail(&self.root_trace_id).await {
                                    Ok(Some(d)) => build_a2a_task_from_detail(&d),
                                    _ => {
                                        let mut tj = build_a2a_task_from_run(&self.initial_run);
                                        tj["status"] = status.clone();
                                        tj
                                    }
                                };
                                self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                    task_id: self.root_trace_id.clone(),
                                    context_id: self.context_id.clone(),
                                    status,
                                    task_json,
                                    state: "working".to_string(),
                                    terminal: false,
                                });
                            }
                        }
                        Ok(RunEvent::ApprovalResolved { approval }) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &approval.trace_id, &mut self.known_traces).await {
                                let still_waiting = matches!(
                                    self.state.store.get_run_detail(&self.root_trace_id).await,
                                    Ok(Some(ref d)) if detail_waiting_for_operator(d)
                                );
                                if !still_waiting && self.last_operator_wait {
                                    self.last_operator_wait = false;
                                    self.last_state = "working".to_string();
                                    let status = json!({
                                        "state": "working",
                                        "timestamp": Utc::now().to_rfc3339()
                                    });
                                    let task_json = match self.state.store.get_run_detail(&self.root_trace_id).await {
                                        Ok(Some(d)) => build_a2a_task_from_detail(&d),
                                        _ => {
                                            let mut tj = build_a2a_task_from_run(&self.initial_run);
                                            tj["status"] = status.clone();
                                            tj
                                        }
                                    };
                                    self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                        task_id: self.root_trace_id.clone(),
                                        context_id: self.context_id.clone(),
                                        status,
                                        task_json,
                                        state: "working".to_string(),
                                        terminal: false,
                                    });
                                }
                            }
                        }
                        Ok(RunEvent::HumanInputResolved { trace_id, .. }) => {
                            if is_run_or_descendant(&self.state, &self.root_trace_id, &trace_id, &mut self.known_traces).await {
                                let still_waiting = matches!(
                                    self.state.store.get_run_detail(&self.root_trace_id).await,
                                    Ok(Some(ref d)) if detail_waiting_for_operator(d)
                                );
                                if !still_waiting && self.last_operator_wait {
                                    self.last_operator_wait = false;
                                    self.last_state = "working".to_string();
                                    let status = json!({
                                        "state": "working",
                                        "timestamp": Utc::now().to_rfc3339()
                                    });
                                    let task_json = match self.state.store.get_run_detail(&self.root_trace_id).await {
                                        Ok(Some(d)) => build_a2a_task_from_detail(&d),
                                        _ => {
                                            let mut tj = build_a2a_task_from_run(&self.initial_run);
                                            tj["status"] = status.clone();
                                            tj
                                        }
                                    };
                                    self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                        task_id: self.root_trace_id.clone(),
                                        context_id: self.context_id.clone(),
                                        status,
                                        task_json,
                                        state: "working".to_string(),
                                        terminal: false,
                                    });
                                }
                            }
                        }
                        Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == self.root_trace_id => {
                            if let Ok(Some(detail)) = self.state.store.get_run_detail(&self.root_trace_id).await {
                                self.enqueue_terminal_detail(&detail);
                            } else {
                                self.finished = true;
                                let st = map_run_status_to_a2a_state(run.status).to_string();
                                let status = json!({
                                    "state": st,
                                    "timestamp": Utc::now().to_rfc3339()
                                });
                                let task_json = build_a2a_task_from_run(&run);
                                self.queued.push_back(A2aRunProgressItem::StatusUpdate {
                                    task_id: self.root_trace_id.clone(),
                                    context_id: self.context_id.clone(),
                                    status,
                                    task_json,
                                    state: st,
                                    terminal: true,
                                });
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            self.finished = true;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    pub fn into_axum_sse(
        mut self,
        rpc_id: Value,
    ) -> tokio_stream::wrappers::ReceiverStream<Result<Event, Infallible>> {
        let (tx, out_rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);
        tokio::spawn(async move {
            let initial_state = map_run_status_to_a2a_state(self.initial_run.status);
            if !is_terminal_run_status(self.initial_run.status) {
                let _ = tx
                    .send(sse_jsonrpc_event(
                        &rpc_id,
                        json!({
                            "kind": "status-update",
                            "taskId": self.root_trace_id,
                            "contextId": self.context_id,
                            "status": {
                                "state": initial_state,
                                "timestamp": Utc::now().to_rfc3339()
                            },
                            "final": false
                        }),
                    ))
                    .await;
            }

            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    item_opt = self.next_item() => {
                        let Some(item) = item_opt else { break; };
                        let ev = match item {
                            A2aRunProgressItem::ArtifactUpdate { task_id, context_id, artifact } => {
                                sse_jsonrpc_event(&rpc_id, json!({
                                    "kind": "artifact-update",
                                    "taskId": task_id,
                                    "contextId": context_id,
                                    "artifact": artifact,
                                    "lastChunk": true
                                }))
                            }
                            A2aRunProgressItem::StatusUpdate { task_id, context_id, status, terminal, .. } => {
                                sse_jsonrpc_event(&rpc_id, json!({
                                    "kind": "status-update",
                                    "taskId": task_id,
                                    "contextId": context_id,
                                    "status": status,
                                    "final": terminal
                                }))
                            }
                        };
                        if tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        tokio_stream::wrappers::ReceiverStream::new(out_rx)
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
