use std::collections::BTreeMap;

use marklet_core::config::actors::Actor;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum raw JSON-RPC payload size on `/relay/{id}` and WebSocket forward/offline frames (`900 KiB`),
/// leaving safe headroom beneath Cloudflare Durable Object's `1 MiB` WebSocket Hibernation frame limit.
pub const MAX_RELAY_BODY_BYTES: usize = 921_600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayTokenVerifier {
    pub actor: Actor,
    pub token_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayCatalogWorkflow {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub exposed_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
    pub published_mcp_eligible: bool,
    pub can_pause_for_operator: bool,
    pub has_conversation: bool,
    pub allowed_actors: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RelaySanitizedCatalog {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace: Option<String>,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub workflows: Vec<RelayCatalogWorkflow>,
    /// Resolved group memberships keyed by `workspace_id -> actor.qualified_id() -> groups`.
    #[serde(default)]
    pub actor_groups: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// SHA-256 digests of non-`local` gateway caller bearer tokens (never plaintext secrets).
    #[serde(default)]
    pub token_verifiers: Vec<RelayTokenVerifier>,
}

/// WebSocket JSON frames sent from a Marklet daemon (`connector`) to the Hub (`GET /ws?id={agent_id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubClientFrame {
    Register {
        #[serde(default)]
        lan_urls: Vec<String>,
        #[serde(default)]
        card: Value,
        #[serde(default)]
        mcp_tools: Vec<Value>,
        #[serde(default)]
        token_verifiers: Vec<RelayTokenVerifier>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog: Option<RelaySanitizedCatalog>,
    },
    ForwardRes {
        request_id: String,
        status: u16,
        #[serde(default)]
        headers: Vec<(String, String)>,
        body_b64: String,
    },
    StreamStart {
        request_id: String,
        status: u16,
        #[serde(default)]
        headers: Vec<(String, String)>,
    },
    StreamChunk {
        request_id: String,
        data: String,
    },
    StreamEnd {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    OfflineAck {
        task_id: String,
        status: String,
        task_json: Value,
        terminal: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_trace_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    TaskSync {
        task_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_id: Option<String>,
        state: String,
        task_json: Value,
        terminal: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_trace_id: Option<String>,
    },
    Ping,
}

/// WebSocket JSON frames sent from the Hub to a connected Marklet daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubServerFrame {
    Registered {
        agent_id: String,
        egress_hash: String,
        inbox_pending: usize,
        pki_version: u64,
    },
    ForwardReq {
        request_id: String,
        method: String,
        path: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
        body_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_id: Option<String>,
        /// Populated ONLY when Hub verified a Hub-local static `RelayCallerToken`.
        /// Always `None` for EdDSA JWT callers so the target performs full local verification.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verified_actor: Option<Actor>,
    },
    OfflineTask {
        task_id: String,
        caller_id: String,
        auth_header: String,
        payload: String,
        enqueued_at: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<String>,
        /// Populated ONLY when Hub verified a Hub-local static `RelayCallerToken`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verified_actor: Option<Actor>,
    },
    PkiRevoked {
        agent_id: String,
        revoked_at: i64,
    },
    InboxCancel {
        task_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_trace_id: Option<String>,
    },
    Pong,
}

/// Request payload for `PUT /admin/agents/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAgentUpsertRequest {
    pub public_key: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// Sanitized agent metadata returned by `GET /agents` and `GET /agents/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubAgentRecordView {
    pub agent_id: String,
    pub public_key: String,
    pub status: String,
    pub egress_hash: String,
    pub lan_urls: Vec<String>,
    pub card: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub online: bool,
    pub updated_at: i64,
}
