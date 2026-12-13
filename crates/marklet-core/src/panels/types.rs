use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::workflow::DiagnosticSeverity;

/// Static metadata declared via `export const panel = { ... }` in `<workspace>/panels/*.tsx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelMeta {
    pub name: String,
    pub file_name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub icon: String,
    pub order: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_width: Option<u32>,
    #[serde(default)]
    pub connections: Vec<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

/// Static or load-time validation issue reported for a workspace panel file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelDiagnostic {
    pub panel_name: String,
    pub file_name: String,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

/// Live workbench selection observed read-only by mounted workspace panels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelWorkbenchState {
    #[serde(default)]
    pub active_section: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_run: Option<String>,
}

/// Live container viewport dimensions and detached window status observed read-only by mounted panels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelViewportState {
    #[serde(default)]
    pub detached: bool,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// Host navigation intent requested by a panel via `ctx.workbench.openRun(...)` / `openWorkflow(...)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PanelNavCommand {
    OpenRun { trace_id: String },
    OpenWorkflow { workflow_name: String },
    OpenUrl { url: String },
}

/// Serialized UI tree node emitted by a mounted QuickJS panel session and rendered natively by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelUiNode {
    pub key: String,
    pub kind: String,
    #[serde(default)]
    pub props: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<PanelUiNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Latest rendered UI snapshot, error, logs, and queued navigation actions for a workspace panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelStateSnapshot {
    pub panel_name: String,
    #[serde(default)]
    pub epoch: u64,
    pub revision: u64,
    pub mounted: bool,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PanelUiNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub logs: Vec<String>,
    #[serde(default)]
    pub nav_commands: Vec<PanelNavCommand>,
}

/// Brief summary of an executable workspace workflow surfaced via `ctx.workflows.list()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelWorkflowSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
