use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use marklet_core::engine::events::{RunEvent, RunStatus};
use serde_json::{json, Value};

use crate::DaemonState;

use super::auth::GatewayAuthContext;
use super::core::{
    dispatch_published_run, extract_run_output, is_terminal_run_status, list_published_workflows,
    resolve_published_target, resolve_workspace_ids, GatewayError,
};

const MCP_SESSION_HEADER: &str = "mcp-session-id";

fn session_header_value(headers: &HeaderMap) -> HeaderValue {
    if let Some(existing) = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(hv) = HeaderValue::from_str(existing) {
            return hv;
        }
    }
    let fresh = format!("mcp_{}", uuid::Uuid::new_v4().simple());
    HeaderValue::from_str(&fresh).unwrap_or_else(|_| HeaderValue::from_static("mcp_default"))
}

fn jsonrpc_ok_response(id: Option<Value>, result: Value, session_hdr: HeaderValue) -> Response {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result
    });
    let mut resp = (StatusCode::OK, crate::Json(body)).into_response();
    resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
    resp
}

fn jsonrpc_err_response(
    id: Option<Value>,
    code: i64,
    message: &str,
    data: Option<Value>,
    session_hdr: HeaderValue,
) -> Response {
    let mut err_obj = json!({
        "code": code,
        "message": message
    });
    if let Some(d) = data {
        err_obj["data"] = d;
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": err_obj
    });
    let mut resp = (StatusCode::OK, crate::Json(body)).into_response();
    resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
    resp
}

fn gateway_err_response(
    id: Option<Value>,
    err: GatewayError,
    session_hdr: HeaderValue,
) -> Response {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": err.to_jsonrpc_error()
    });
    let mut resp = (StatusCode::OK, crate::Json(body)).into_response();
    resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
    resp
}

pub(super) async fn handle_mcp_method_not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

pub(super) async fn handle_mcp_unscoped(
    State(state): State<Arc<DaemonState>>,
    Extension(auth): Extension<GatewayAuthContext>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_mcp_inner(state, None, auth, headers, body).await
}

pub(super) async fn handle_mcp_scoped(
    State(state): State<Arc<DaemonState>>,
    Path(workspace_id): Path<String>,
    Extension(auth): Extension<GatewayAuthContext>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_mcp_inner(state, Some(workspace_id), auth, headers, body).await
}

async fn handle_mcp_inner(
    state: Arc<DaemonState>,
    workspace_id: Option<String>,
    auth: GatewayAuthContext,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let session_hdr = session_header_value(&headers);

    if let Err(err) = resolve_workspace_ids(&state, workspace_id.as_deref(), &auth.config).await {
        if matches!(err, GatewayError::WorkspaceNotFound(_)) {
            return (
                StatusCode::NOT_FOUND,
                crate::Json(json!({ "error": err.message() })),
            )
                .into_response();
        }
        return gateway_err_response(None, err, session_hdr);
    }

    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return jsonrpc_err_response(
                None,
                -32700,
                &format!("Parse error: {e}"),
                None,
                session_hdr,
            );
        }
    };
    let Some(obj) = req.as_object() else {
        return jsonrpc_err_response(
            None,
            -32600,
            "Invalid Request: JSON-RPC payload must be an object",
            None,
            session_hdr,
        );
    };

    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
        return jsonrpc_err_response(id, -32600, "Invalid Request: missing `method`", None, session_hdr);
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => jsonrpc_ok_response(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "marklet-gateway",
                    "version": marklet_core::engine_version()
                }
            }),
            session_hdr,
        ),
        "notifications/initialized" => {
            if let Some(req_id) = id {
                jsonrpc_ok_response(Some(req_id), json!({}), session_hdr)
            } else {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::ACCEPTED;
                resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
                resp
            }
        }
        m if m.starts_with("notifications/") && id.is_none() => {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::ACCEPTED;
            resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
            resp
        }
        "ping" => jsonrpc_ok_response(id, json!({}), session_hdr),
        "tools/list" => {
            match list_published_workflows(
                &state,
                workspace_id.as_deref(),
                &auth.config,
                &auth.actor,
            )
            .await
            {
                Ok(workflows) => {
                    let tools: Vec<Value> = workflows
                        .into_iter()
                        .filter(|w| w.published_mcp_eligible)
                        .map(|w| {
                            json!({
                                "name": w.exposed_name,
                                "description": w.description,
                                "inputSchema": w.input_schema,
                                "outputSchema": w.output_schema
                            })
                        })
                        .collect();
                    jsonrpc_ok_response(id, json!({ "tools": tools }), session_hdr)
                }
                Err(err) => gateway_err_response(id, err, session_hdr),
            }
        }
        "tools/call" => {
            handle_mcp_tools_call(
                state,
                workspace_id.as_deref(),
                &auth,
                id,
                params,
                session_hdr,
            )
            .await
        }
        other => {
            if id.is_none() {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::ACCEPTED;
                resp.headers_mut().insert(MCP_SESSION_HEADER, session_hdr);
                resp
            } else {
                jsonrpc_err_response(
                    id,
                    -32601,
                    &format!("Method not found: {other}"),
                    None,
                    session_hdr,
                )
            }
        }
    }
}

async fn handle_mcp_tools_call(
    state: Arc<DaemonState>,
    workspace_id: Option<&str>,
    auth: &GatewayAuthContext,
    id: Option<Value>,
    params: Value,
    session_hdr: HeaderValue,
) -> Response {
    let Some(tool_name) = params
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return jsonrpc_err_response(
            id,
            -32602,
            "Invalid params: missing `name`",
            None,
            session_hdr,
        );
    };

    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v) if v.is_object() => v.clone(),
        Some(_) => {
            return jsonrpc_err_response(
                id,
                -32602,
                "Invalid params: `arguments` must be a JSON object",
                None,
                session_hdr,
            );
        }
    };

    let conv_key = params
        .get("conversation_key")
        .or_else(|| params.pointer("/_meta/conversation_key"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let target = match resolve_published_target(
        &state,
        workspace_id,
        &auth.config,
        tool_name,
        &auth.actor,
    )
    .await
    {
        Ok(t) => t,
        Err(err) => return gateway_err_response(id, err, session_hdr),
    };

    if !target.published_mcp_eligible {
        return gateway_err_response(
            id,
            GatewayError::McpPauseUnsupported(format!(
                "mcp_pause_unsupported: published workflow `{}` can pause for local operator approval or input and is not callable via MCP; use A2A",
                target.workflow_name
            )),
            session_hdr,
        );
    }

    let mut rx = state.events_tx.subscribe();
    let run = match dispatch_published_run(
        &state,
        &target,
        arguments,
        conv_key,
        None,
        "mcp",
    )
    .await
    {
        Ok(r) => r,
        Err(err) => return gateway_err_response(id, err, session_hdr),
    };

    let trace_id = run.trace_id.clone();
    let wait_budget = Duration::from_secs(target.parsed.timeout_secs.unwrap_or(120).saturating_add(5));
    let deadline = Instant::now() + wait_budget;
    let mut poll_tick = tokio::time::interval(Duration::from_millis(100));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if let Ok(Some(detail)) = state.store.get_run_detail(&trace_id).await {
            if is_terminal_run_status(detail.run.status) {
                return mcp_tool_result_from_detail(id, &detail, session_hdr);
            }
            if matches!(
                detail.run.status,
                RunStatus::WaitingApproval | RunStatus::WaitingInput
            ) || detail.child_runs.iter().any(|c| {
                matches!(
                    c.status,
                    RunStatus::WaitingApproval | RunStatus::WaitingInput
                )
            }) {
                let _ = state.cancel_run(&trace_id).await;
                return jsonrpc_ok_response(
                    id,
                    json!({
                        "content": [{
                            "type": "text",
                            "text": "mcp_pause_unsupported: workflow attempted to pause for local operator approval or input"
                        }],
                        "isError": true
                    }),
                    session_hdr,
                );
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = state.cancel_run(&trace_id).await;
            return jsonrpc_err_response(
                id,
                -32603,
                "MCP tool execution timed out waiting for workflow completion",
                None,
                session_hdr,
            );
        }

        tokio::select! {
            _ = poll_tick.tick() => {}
            evt_res = tokio::time::timeout(remaining, rx.recv()) => {
                match evt_res {
                    Ok(Ok(RunEvent::RunFinished { run: finished, .. })) if finished.trace_id == trace_id => {
                        if let Ok(Some(detail)) = state.store.get_run_detail(&trace_id).await {
                            return mcp_tool_result_from_detail(id, &detail, session_hdr);
                        }
                        break;
                    }
                    Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) if approval.trace_id == trace_id => {
                        let _ = state.cancel_run(&trace_id).await;
                        return jsonrpc_ok_response(
                            id,
                            json!({
                                "content": [{
                                    "type": "text",
                                    "text": "mcp_pause_unsupported: workflow attempted to pause for local operator approval"
                                }],
                                "isError": true
                            }),
                            session_hdr,
                        );
                    }
                    Ok(Ok(RunEvent::HumanInputRequested { trace_id: t, .. })) if t == trace_id => {
                        let _ = state.cancel_run(&trace_id).await;
                        return jsonrpc_ok_response(
                            id,
                            json!({
                                "content": [{
                                    "type": "text",
                                    "text": "mcp_pause_unsupported: workflow attempted to pause for local operator input"
                                }],
                                "isError": true
                            }),
                            session_hdr,
                        );
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                    _ => {}
                }
            }
        }
    }

    match state.store.get_run_detail(&trace_id).await {
        Ok(Some(detail)) => mcp_tool_result_from_detail(id, &detail, session_hdr),
        _ => jsonrpc_err_response(
            id,
            -32603,
            "workflow run finished without retrievable trace detail",
            None,
            session_hdr,
        ),
    }
}

fn mcp_tool_result_from_detail(
    id: Option<Value>,
    detail: &marklet_core::engine::events::RunDetail,
    session_hdr: HeaderValue,
) -> Response {
    if detail.run.status == RunStatus::Completed {
        let (json_opt, text) = extract_run_output(detail);
        let mut result = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        });
        if let Some(val) = json_opt {
            if val.is_object() {
                result["structuredContent"] = val;
            }
        }
        let mut resp = jsonrpc_ok_response(id, result, session_hdr);
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        resp
    } else {
        let err_msg = detail
            .run
            .error
            .clone()
            .unwrap_or_else(|| format!("workflow run ended with status `{}`", detail.run.status.as_str()));
        jsonrpc_ok_response(
            id,
            json!({
                "content": [{ "type": "text", "text": err_msg }],
                "isError": true
            }),
            session_hdr,
        )
    }
}
