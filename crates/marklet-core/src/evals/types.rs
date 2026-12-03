use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::actors::Actor;
use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic};
use crate::registry::ToolRegistry;
use crate::store::turso::{EvalCaseDiffStatus, EvalRunWithCases, TursoStore, WorkspaceRecord};
use crate::testing::TestConversationTurn;

pub use super::sandbox::EvalSandbox;

fn default_empty_obj() -> Value {
    Value::Object(serde_json::Map::new())
}

fn default_concurrency() -> usize {
    1
}

fn default_expect_status() -> Option<String> {
    Some("completed".to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvalDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
}

impl EvalDefaults {
    pub fn is_empty(&self) -> bool {
        self.actor.is_none()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvalConversationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TestConversationTurn>,
}

impl EvalConversationConfig {
    pub fn effective_key(&self) -> String {
        self.key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("eval-conversation")
            .to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCitationExpect {
    pub connection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSqlResultExpect {
    pub connection: String,
    #[serde(default)]
    pub contains_row: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalOutputMatchesExpect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub regex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalOutputEqualsExpect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSideEffectArgCheck {
    pub tool: String,
    pub contains: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EvalSideEffectArgsField {
    Single(EvalSideEffectArgCheck),
    Many(Vec<EvalSideEffectArgCheck>),
}

impl EvalSideEffectArgsField {
    pub fn as_slice(&self) -> &[EvalSideEffectArgCheck] {
        match self {
            Self::Single(item) => std::slice::from_ref(item),
            Self::Many(items) => items.as_slice(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalJudgeExpect {
    pub rubric: String,
    pub pass_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalExpectation {
    #[serde(default = "default_expect_status", skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations_include: Vec<EvalCitationExpect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql_result: Option<EvalSqlResultExpect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_contains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_matches: Option<EvalOutputMatchesExpect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_equals: Option<EvalOutputEqualsExpect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_effect_args: Option<EvalSideEffectArgsField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<EvalJudgeExpect>,
}

impl Default for EvalExpectation {
    fn default() -> Self {
        Self {
            status: default_expect_status(),
            citations_include: Vec::new(),
            sql_result: None,
            output_contains: Vec::new(),
            output_matches: None,
            output_equals: None,
            side_effect_args: None,
            judge: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCase {
    pub id: String,
    #[serde(default = "default_empty_obj")]
    pub input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<EvalConversationConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, Value>,
    #[serde(default)]
    pub expect: EvalExpectation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSuiteFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "EvalDefaults::is_empty")]
    pub defaults: EvalDefaults,
    #[serde(default)]
    pub cases: Vec<EvalCase>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalInterceptedCall {
    pub tool: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalFileDiagnostic {
    pub file_name: String,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

impl EvalFileDiagnostic {
    pub fn into_workflow_diagnostic(&self) -> WorkflowDiagnostic {
        WorkflowDiagnostic {
            line: 1,
            column: 0,
            end_line: 1,
            end_column: 80,
            severity: self.severity,
            code: self.code.clone(),
            message: self.message.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredEvalFile {
    pub file_name: String,
    pub path: PathBuf,
    pub stem: String,
    pub target_workflow: String,
    pub parsed: Result<EvalSuiteFile, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalAssertionOutcome {
    pub kind: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalJudgeResult {
    pub score: f64,
    pub pass_score: f64,
    pub passed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCaseResult {
    pub workflow: String,
    pub case_id: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub diff_status: EvalCaseDiffStatus,
    pub failures: Vec<String>,
    pub assertions: Vec<EvalAssertionOutcome>,
    pub intercepted_calls: Vec<EvalInterceptedCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<EvalJudgeResult>,
    pub total_tokens: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSuiteInfo {
    pub workflow: String,
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_model: Option<String>,
    pub concurrency: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    pub cases: Vec<EvalCase>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunEvalsSummary {
    pub targets: Vec<String>,
    pub diagnostics: Vec<EvalFileDiagnostic>,
    pub runs: Vec<EvalRunWithCases>,
    pub results: Vec<EvalCaseResult>,
    pub passed: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveEvalCaseResult {
    pub file: String,
    pub case_id: String,
    pub workflow_name: String,
    pub case: EvalCase,
}

pub struct EvalValidationContext<'a> {
    pub available_workflows: &'a HashSet<String>,
    pub workflow_contracts: &'a HashMap<String, ParsedWorkflow>,
    pub models: &'a BTreeMap<String, ModelConfig>,
    pub default_model: Option<&'a str>,
    pub connection_names: &'a HashSet<String>,
    pub sql_connection_names: &'a HashSet<String>,
}

pub struct RunWorkspaceEvalsOptions {
    pub workspace: WorkspaceRecord,
    pub workflow_filter: Option<String>,
    pub case_filter: Option<String>,
    pub model_override: Option<String>,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub persistent_store: Arc<TursoStore>,
}
