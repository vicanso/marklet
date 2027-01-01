mod connections;
mod conversations;
mod evals_and_feedback;
mod evolution;
mod identity;
mod networks;
mod panels;
mod registry_and_secrets;
mod runs_and_schedules;
mod widgets;
mod workspaces_and_workflows;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post, put};
use axum::Router;
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;

use crate::{DaemonState, Json};

use connections::{
    delete_connection_route, delete_knowledge_doc_route, get_actors_route, get_connections_route,
    get_knowledge_index_status_route, get_workspace_config_route, introspect_connection_route,
    reindex_knowledge_route, save_actors_route, save_connections_route,
    save_workspace_config_route, search_knowledge_preview_route, test_connection_route,
    upsert_connection_route, upsert_knowledge_doc_route,
};
use conversations::{delete_conversation_route, get_conversation_route};
use evals_and_feedback::{
    add_eval_case_route, dismiss_knowledge_gap_route, get_eval_results_route,
    list_knowledge_gaps_route, list_workspace_evals_route, list_workspace_feedback_route,
    run_workspace_eval_route, submit_feedback_route,
};
use evolution::{
    create_revision_snapshot_route, discard_candidate_route, evolve_workflow_route,
    get_candidate_route, get_revision_route, list_revisions_route, promote_candidate_route,
    revert_revision_route,
};
use identity::{get_identity_route, init_identity_route};
use networks::{
    delete_network_profile_route, get_networks_route, save_networks_yaml_route,
    test_network_profile_route, upsert_network_profile_route,
};
use panels::{
    create_panel_route, delete_panel_route, dispatch_panel_event_route, dispose_panels_route,
    get_panel_snapshot_route, get_panel_source_route, list_panels_route, mount_panel_route,
    reload_panel_route, save_panel_source_route, update_panel_viewport_route,
    update_panel_workbench_route,
};

use registry_and_secrets::{
    clear_default_model_route, delete_a2a_peer_route, delete_mcp_route, delete_model_route,
    delete_secret, delete_tool_route, generate_workspace_types, get_marklet_env_dts, get_models,
    get_preferences_route, get_tools, get_tools_raw, list_secrets, reconnect_mcp,
    refresh_a2a_peer_route, save_models, save_preferences_route, save_sandbox_network_route,
    save_tools, save_tools_raw, set_default_model_route, set_secret, test_kv_cache_route,
    test_model, test_tool, upsert_a2a_peer_route, upsert_mcp_route, upsert_model_route,
    upsert_tool_route,
};
use runs_and_schedules::{
    cancel_run_route, cleanup_storage_route, decide_approval, delete_service_route,
    get_attachment_route, get_overview_problems_route, get_overview_since_route, get_run_detail,
    get_session_detail, get_stats_route, get_storage_stats_route, list_approvals,
    list_human_inputs, list_schedules_route, list_services_route, list_sessions,
    preview_schedule_route, restart_service_route, save_schedules_yaml_route, start_run,
    start_service_route, stop_service_route, submit_human_input, toggle_service_route,
    upload_attachment_route, upsert_service_route, webhook_trigger_route,
};
use widgets::{
    delete_widget_card_route, get_widget_card_route, get_widget_snapshot_route,
    list_widgets_route, refresh_widget_card_route, reload_widgets_route, run_widget_preset_route,
    upsert_widget_card_route,
};
use workspaces_and_workflows::{
    create_workflow, create_workspace, delete_workflow_route, delete_workspace, events_sse,
    get_workflow, health, list_autorun_skips_route, list_workflows, list_workspace_tests_route,
    list_workspaces, resume_workflow_autorun_route, run_workspace_tests_route,
    save_run_as_test_route, save_workflow, toggle_workflow_schedule_route, update_workspace,
    validate_workflow_draft,
};

/// Builds the Axum HTTP/SSE router for the Marklet daemon API.
pub fn router(state: Arc<DaemonState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/events", get(events_sse))
        .route("/api/v1/identity", get(get_identity_route))
        .route("/api/v1/identity/init", post(init_identity_route))
        .route("/api/v1/workspaces", get(list_workspaces).post(create_workspace))
        .route(
            "/api/v1/workspaces/{id}",
            patch(update_workspace).delete(delete_workspace),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows",
            get(list_workflows).post(create_workflow),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/validate",
            post(validate_workflow_draft),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}",
            get(get_workflow)
                .put(save_workflow)
                .delete(delete_workflow_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}/schedule/toggle",
            post(toggle_workflow_schedule_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}/autorun/resume",
            post(resume_workflow_autorun_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}/evolve",
            post(evolve_workflow_route),
        )
        .route(
            "/api/v1/workspaces/{id}/candidates/{candidate_id}",
            get(get_candidate_route).delete(discard_candidate_route),
        )
        .route(
            "/api/v1/workspaces/{id}/candidates/{candidate_id}/promote",
            post(promote_candidate_route),
        )
        .route(
            "/api/v1/workspaces/{id}/revisions",
            get(list_revisions_route),
        )
        .route(
            "/api/v1/workspaces/{id}/revisions/snapshot",
            post(create_revision_snapshot_route),
        )
        .route(
            "/api/v1/workspaces/{id}/revisions/{revision_id}",
            get(get_revision_route),
        )
        .route(
            "/api/v1/workspaces/{id}/revisions/{revision_id}/revert",
            post(revert_revision_route),
        )
        .route(
            "/api/v1/workspaces/{id}/autorun/skips",
            get(list_autorun_skips_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workflows/{name}/conversations/{key}",
            get(get_conversation_route).delete(delete_conversation_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tests",
            get(list_workspace_tests_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tests/run",
            post(run_workspace_tests_route),
        )
        .route(
            "/api/v1/workspaces/{id}/runs/{trace_id}/save-test",
            post(save_run_as_test_route),
        )
        .route(
            "/api/v1/workspaces/{id}/evals",
            get(list_workspace_evals_route),
        )
        .route(
            "/api/v1/workspaces/{id}/evals/{workflow}/run",
            post(run_workspace_eval_route),
        )
        .route(
            "/api/v1/workspaces/{id}/evals/{workflow}/results",
            get(get_eval_results_route),
        )
        .route(
            "/api/v1/workspaces/{id}/evals/{workflow}/cases",
            post(add_eval_case_route),
        )
        .route("/api/v1/runs/{run_id}/feedback", post(submit_feedback_route))
        .route(
            "/api/v1/workspaces/{id}/feedback",
            get(list_workspace_feedback_route),
        )
        .route(
            "/api/v1/workspaces/{id}/knowledge-gaps",
            get(list_knowledge_gaps_route),
        )
        .route(
            "/api/v1/workspaces/{id}/knowledge-gaps/dismiss",
            post(dismiss_knowledge_gap_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools",
            get(get_tools).put(save_tools),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/raw",
            get(get_tools_raw).put(save_tools_raw),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/sandbox-network",
            put(save_sandbox_network_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/item",
            post(upsert_tool_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/item/{tool_name}",
            delete(delete_tool_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp",
            post(upsert_mcp_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp/{server}",
            delete(delete_mcp_route),
        )
        .route(
            "/api/v1/workspaces/{id}/mcp/{server}/reconnect",
            post(reconnect_mcp),
        )
        .route(
            "/api/v1/workspaces/{id}/a2a-peers",
            post(upsert_a2a_peer_route),
        )
        .route(
            "/api/v1/workspaces/{id}/a2a-peers/{peer}",
            delete(delete_a2a_peer_route),
        )
        .route(
            "/api/v1/workspaces/{id}/a2a-peers/{peer}/refresh",
            post(refresh_a2a_peer_route),
        )
        .route(
            "/api/v1/workspaces/{id}/tools/{tool_name}/test",
            post(test_tool),
        )
        .route(
            "/api/v1/workspaces/{id}/connections",
            get(get_connections_route).put(save_connections_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/item",
            post(upsert_connection_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/item/{name}",
            delete(delete_connection_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/test",
            post(test_connection_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/introspect",
            post(introspect_connection_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/index-status",
            get(get_knowledge_index_status_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/reindex",
            post(reindex_knowledge_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/search-preview",
            post(search_knowledge_preview_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/documents",
            post(upsert_knowledge_doc_route),
        )
        .route(
            "/api/v1/workspaces/{id}/connections/{name}/documents/{doc_id}",
            delete(delete_knowledge_doc_route),
        )
        .route(
            "/api/v1/workspaces/{id}/actors",
            get(get_actors_route).put(save_actors_route),
        )
        .route(
            "/api/v1/workspaces/{id}/workspace-config",
            get(get_workspace_config_route).put(save_workspace_config_route),
        )
        .route(
            "/api/v1/workspaces/{id}/types/generate",
            post(generate_workspace_types),
        )
        .route(
            "/api/v1/types/marklet-env.d.ts",
            get(get_marklet_env_dts),
        )
        .route(
            "/api/v1/workspaces/{id}/models",
            get(get_models).put(save_models),
        )
        .route(
            "/api/v1/workspaces/{id}/models/default",
            delete(clear_default_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/{name}/default",
            post(set_default_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/item",
            post(upsert_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/item/{name}",
            delete(delete_model_route),
        )
        .route(
            "/api/v1/workspaces/{id}/models/{name}/test",
            post(test_model),
        )
        .route("/api/v1/workspaces/{id}/secrets", get(list_secrets))
        .route(
            "/api/v1/secrets/{key}",
            put(set_secret).delete(delete_secret),
        )
        .route(
            "/api/v1/preferences",
            get(get_preferences_route).put(save_preferences_route),
        )
        .route(
            "/api/v1/networks",
            get(get_networks_route).put(save_networks_yaml_route),
        )
        .route("/api/v1/networks/item", put(upsert_network_profile_route))
        .route(
            "/api/v1/networks/item/{name}",
            delete(delete_network_profile_route),
        )
        .route("/api/v1/networks/test", post(test_network_profile_route))
        .route("/api/v1/kv-cache/test", post(test_kv_cache_route))
        .route("/api/v1/storage", get(get_storage_stats_route))
        .route("/api/v1/storage/cleanup", post(cleanup_storage_route))
        .route(
            "/api/v1/attachments",
            post(upload_attachment_route).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/api/v1/attachments/{filename}", get(get_attachment_route))
        .route("/api/v1/sessions", get(list_sessions))
        .route("/api/v1/sessions/{session_id}", get(get_session_detail))
        .route("/api/v1/runs", get(list_sessions).post(start_run))
        .route(
            "/hooks/{workspace_id}/{workflow}/{trigger_id}",
            post(webhook_trigger_route),
        )
        .route("/api/v1/runs/{trace_id}", get(get_run_detail))
        .route("/api/v1/runs/{trace_id}/cancel", post(cancel_run_route))
        .route("/api/v1/stats", get(get_stats_route))
        .route("/api/v1/overview/problems", get(get_overview_problems_route))
        .route("/api/v1/overview/since", get(get_overview_since_route))
        .route("/api/v1/schedules", get(list_schedules_route))
        .route("/api/v1/schedules/preview", post(preview_schedule_route))
        .route(
            "/api/v1/workspaces/{id}/services",
            get(list_services_route).put(save_schedules_yaml_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item",
            post(upsert_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}",
            delete(delete_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/toggle",
            post(toggle_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/start",
            post(start_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/stop",
            post(stop_service_route),
        )
        .route(
            "/api/v1/workspaces/{id}/services/item/{service_id}/restart",
            post(restart_service_route),
        )
        .route("/api/v1/approvals", get(list_approvals))
        .route("/api/v1/approvals/{approval_id}/decide", post(decide_approval))
        .route("/api/v1/human-inputs", get(list_human_inputs))
        .route(
            "/api/v1/human-inputs/{request_id}/submit",
            post(submit_human_input),
        )
        .route(
            "/api/v1/workspaces/{id}/panels",
            get(list_panels_route).post(create_panel_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/workbench",
            post(update_panel_workbench_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/source",
            get(get_panel_source_route).put(save_panel_source_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}",
            delete(delete_panel_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/mount",
            post(mount_panel_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/reload",
            post(reload_panel_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/snapshot",
            get(get_panel_snapshot_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/event",
            post(dispatch_panel_event_route),
        )
        .route(
            "/api/v1/workspaces/{id}/panels/{name}/viewport",
            post(update_panel_viewport_route),
        )
        .route("/api/v1/panels/dispose", post(dispose_panels_route))
        .route("/api/v1/widgets", get(list_widgets_route))
        .route("/api/v1/widgets/snapshot", get(get_widget_snapshot_route))
        .route("/api/v1/widgets/reload", post(reload_widgets_route))
        .route(
            "/api/v1/widgets/actions/run-preset",
            post(run_widget_preset_route),
        )
        .route(
            "/api/v1/widgets/actions/refresh-card",
            post(refresh_widget_card_route),
        )
        .route(
            "/api/v1/workspaces/{id}/widgets/{widget_id}",
            get(get_widget_card_route)
                .put(upsert_widget_card_route)
                .delete(delete_widget_card_route),
        )
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub(self) fn api_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

pub(self) fn autorun_api_err(err: crate::AutorunError) -> (StatusCode, Json<Value>) {
    match err {
        crate::AutorunError::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        crate::AutorunError::Unauthorized(m) => api_err(StatusCode::UNAUTHORIZED, m),
        crate::AutorunError::Suspended(m) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": m,
                "code": "autorun_suspended"
            })),
        ),
        crate::AutorunError::InvalidTriggerInput(m) => {
            api_err(StatusCode::UNPROCESSABLE_ENTITY, m)
        }
        crate::AutorunError::ConversationQueueFull(m) => api_err(StatusCode::TOO_MANY_REQUESTS, m),
        crate::AutorunError::InvalidConfig(m) => api_err(StatusCode::BAD_REQUEST, m),
        crate::AutorunError::Internal(m) => api_err(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}
