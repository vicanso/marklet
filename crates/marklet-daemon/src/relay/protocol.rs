use std::collections::BTreeMap;

use marklet_core::config::actors::Actor;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayRegisterRequest {
    pub peer_id: String,
    pub catalog: RelaySanitizedCatalog,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayRegisterResponse {
    pub session_id: String,
    pub inbox_pending: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayHeartbeatRequest {
    pub peer_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<RelaySanitizedCatalog>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayDisconnectRequest {
    pub peer_id: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayForwardRequest {
    pub request_id: String,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_actor: Option<Actor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayForwardResponse {
    pub request_id: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayForwardStreamHead {
    pub request_id: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayForwardStreamChunk {
    pub request_id: String,
    pub data: String,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RelayTunnelEvent {
    ForwardRequest(RelayForwardRequest),
    InboxAvailable { pending: usize },
    InboxCancel { task_id: String, local_trace_id: Option<String> },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayInboxPullRequest {
    pub peer_id: String,
    pub session_id: String,
    #[serde(default = "default_pull_limit")]
    pub limit: usize,
}

fn default_pull_limit() -> usize {
    16
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayPulledTask {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
    pub context_id: String,
    pub actor: Actor,
    pub params: Value,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayInboxPullResponse {
    pub tasks: Vec<RelayPulledTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayInboxSyncRequest {
    pub peer_id: String,
    pub session_id: String,
    pub task_id: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_trace_id: Option<String>,
    pub task_json: Value,
    pub terminal: bool,
}
