use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic};
use crate::engine::conversation::{
    fold_turns_into_rolling_summary, ConversationContext, ConversationTurnView,
    DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
};
use crate::registry::ToolRegistry;
use crate::store::turso::tool_kv::{InMemoryKvOverlay, KvScope, KvSetOptions};
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::widgets::{InMemoryWidgetOverlay, WidgetCardRecord, WidgetCardSpec};

fn default_empty_obj() -> Value {
    Value::Object(serde_json::Map::new())
}

fn default_expect_status() -> Option<String> {
    Some("completed".to_string())
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(default)]
    pub cases: Vec<WorkflowTestCase>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestFixtures {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kv: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestConversationTurn {
    #[serde(default)]
    pub input: Option<Value>,
    #[serde(default)]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestConversationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TestConversationTurn>,
}

impl TestConversationConfig {
    pub fn effective_key(&self) -> String {
        self.key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("test-conversation")
            .to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestCase {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<TestConversationConfig>,
    #[serde(default = "default_empty_obj")]
    pub input: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_real: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_real_llm: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoints: Vec<String>,
    #[serde(default, skip_serializing_if = "TestFixtures::is_empty")]
    pub fixtures: TestFixtures,
    #[serde(default)]
    pub mocks: WorkflowTestMocks,
    #[serde(default)]
    pub expect: WorkflowTestExpectation,
}

impl TestFixtures {
    fn is_empty(&self) -> bool {
        self.kv.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkflowTestMocks {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, MockEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub steps: BTreeMap<String, MockEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workflows: BTreeMap<String, MockEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MockEntry {
    Sequence(MockSequenceSpec),
    Outcome(MockOutcomeSpec),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockSequenceSpec {
    pub sequence: Vec<MockOutcomeSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MockOutcomeSpec {
    Output(MockOutputSpec),
    Error(MockErrorSpec),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockOutputSpec {
    pub output: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockErrorSpec {
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestExpectation {
    #[serde(default = "default_expect_status", skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branches: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema_valid: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_appended: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<TestAssertion>,
}

impl Default for WorkflowTestExpectation {
    fn default() -> Self {
        Self {
            status: default_expect_status(),
            path: None,
            branches: None,
            approvals: None,
            output_schema_valid: None,
            conversation_appended: None,
            assertions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestAssertion {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matches: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TestMockOutcome {
    Output(Value),
    Error(String),
}

impl From<&MockOutcomeSpec> for TestMockOutcome {
    fn from(spec: &MockOutcomeSpec) -> Self {
        match spec {
            MockOutcomeSpec::Output(o) => TestMockOutcome::Output(o.output.clone()),
            MockOutcomeSpec::Error(e) => TestMockOutcome::Error(e.error.clone()),
        }
    }
}

#[derive(Debug, Clone)]
struct MockCursor {
    items: Vec<TestMockOutcome>,
    index: usize,
}

impl MockCursor {
    fn from_entry(entry: &MockEntry) -> Self {
        let items = match entry {
            MockEntry::Outcome(spec) => vec![TestMockOutcome::from(spec)],
            MockEntry::Sequence(seq) => seq.sequence.iter().map(TestMockOutcome::from).collect(),
        };
        Self { items, index: 0 }
    }

    fn next(&mut self) -> TestMockOutcome {
        if self.items.is_empty() {
            return TestMockOutcome::Error("Mock sequence is empty".to_string());
        }
        let idx = self.index.min(self.items.len() - 1);
        let outcome = self.items[idx].clone();
        if self.index + 1 < self.items.len() {
            self.index += 1;
        }
        outcome
    }
}

fn build_cursor_map(entries: &BTreeMap<String, MockEntry>) -> HashMap<String, MockCursor> {
    entries
        .iter()
        .map(|(k, v)| (k.clone(), MockCursor::from_entry(v)))
        .collect()
}

pub struct TestSandbox {
    pub case_name: String,
    pub allow_real: HashSet<String>,
    pub allow_real_llm: bool,
    pub persistent_store: Arc<TursoStore>,
    tool_mocks: Mutex<HashMap<String, MockCursor>>,
    step_mocks: Mutex<HashMap<String, MockCursor>>,
    workflow_mocks: Mutex<HashMap<String, MockCursor>>,
    approvals_triggered: Mutex<Vec<String>>,
    captured_root_context: Mutex<Option<Value>>,
    kv_overlay: Mutex<InMemoryKvOverlay>,
    widget_overlay: Mutex<InMemoryWidgetOverlay>,
    conversation_turns: Mutex<HashMap<(String, String), Vec<ConversationTurnView>>>,
    conversation_summaries: Mutex<HashMap<(String, String), String>>,
    root_conversation_appended: Mutex<bool>,
}

impl TestSandbox {
    pub fn new(case: &WorkflowTestCase, persistent_store: Arc<TursoStore>) -> Self {
        Self {
            case_name: case.name.clone(),
            allow_real: case.allow_real.iter().cloned().collect(),
            allow_real_llm: case.allow_real_llm,
            persistent_store,
            tool_mocks: Mutex::new(build_cursor_map(&case.mocks.tools)),
            step_mocks: Mutex::new(build_cursor_map(&case.mocks.steps)),
            workflow_mocks: Mutex::new(build_cursor_map(&case.mocks.workflows)),
            approvals_triggered: Mutex::new(Vec::new()),
            captured_root_context: Mutex::new(None),
            kv_overlay: Mutex::new(InMemoryKvOverlay::new(case.fixtures.kv.clone())),
            widget_overlay: Mutex::new(InMemoryWidgetOverlay::default()),
            conversation_turns: Mutex::new(HashMap::new()),
            conversation_summaries: Mutex::new(HashMap::new()),
            root_conversation_appended: Mutex::new(false),
        }
    }

    pub fn seed_conversation(
        &self,
        workflow_name: &str,
        key: &str,
        turns: &[TestConversationTurn],
    ) {
        let now = Utc::now().to_rfc3339();
        let seeded: Vec<ConversationTurnView> = turns
            .iter()
            .enumerate()
            .map(|(i, t)| ConversationTurnView {
                turn_index: i + 1,
                run_id: t
                    .run_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("test_turn_{}", i + 1)),
                actor: t
                    .actor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("local")
                    .to_string(),
                input: t.input.clone().unwrap_or(Value::Null),
                output: t.output.clone().unwrap_or(Value::Null),
                at: t
                    .at
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| now.clone()),
            })
            .collect();
        let mut guard = self
            .conversation_turns
            .lock()
            .expect("conversation_turns mutex");
        guard.insert((workflow_name.to_string(), key.to_string()), seeded);
    }

    pub fn load_conversation(
        &self,
        workflow_name: &str,
        key: &str,
        max_turns: usize,
        max_chars: usize,
        compact: bool,
    ) -> ConversationContext {
        let scope = (workflow_name.to_string(), key.to_string());
        let guard = self
            .conversation_turns
            .lock()
            .expect("conversation_turns mutex");
        let mut turns = guard.get(&scope).cloned().unwrap_or_default();
        let stored_summary = if compact {
            self.conversation_summaries
                .lock()
                .expect("conversation_summaries mutex")
                .get(&scope)
                .cloned()
        } else {
            None
        };
        let evicted = if max_turns > 0 && turns.len() > max_turns {
            let drain_count = turns.len() - max_turns;
            turns.drain(..drain_count).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let summary = if !compact {
            None
        } else if evicted.is_empty() {
            stored_summary
        } else {
            let folded = fold_turns_into_rolling_summary(
                stored_summary.as_deref(),
                &evicted,
                DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
            );
            if folded.trim().is_empty() {
                None
            } else {
                Some(folded)
            }
        };
        ConversationContext {
            key: key.to_string(),
            owner_workflow: workflow_name.to_string(),
            max_chars,
            turns,
            summary,
            compact,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_conversation_turn(
        &self,
        workflow_name: &str,
        key: &str,
        run_id: &str,
        actor: &str,
        input: &Value,
        output: &Value,
        at: &str,
        max_turns: usize,
        is_root: bool,
    ) {
        let scope = (workflow_name.to_string(), key.to_string());
        let evicted = {
            let mut guard = self
                .conversation_turns
                .lock()
                .expect("conversation_turns mutex");
            let entry = guard.entry(scope.clone()).or_default();
            let next_idx = entry.iter().map(|t| t.turn_index).max().unwrap_or(0) + 1;
            entry.push(ConversationTurnView {
                turn_index: next_idx,
                run_id: run_id.to_string(),
                actor: actor.to_string(),
                input: input.clone(),
                output: output.clone(),
                at: at.to_string(),
            });
            if max_turns > 0 && entry.len() > max_turns {
                let drain_count = entry.len() - max_turns;
                entry.drain(..drain_count).collect::<Vec<_>>()
            } else {
                Vec::new()
            }
        };
        if !evicted.is_empty() {
            let mut sum_guard = self
                .conversation_summaries
                .lock()
                .expect("conversation_summaries mutex");
            let prev = sum_guard.get(&scope).map(String::as_str);
            let next_summary = fold_turns_into_rolling_summary(
                prev,
                &evicted,
                DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
            );
            if !next_summary.is_empty() {
                sum_guard.insert(scope, next_summary);
            }
        }
        if is_root {
            let mut flag = self
                .root_conversation_appended
                .lock()
                .expect("root_conversation_appended mutex");
            *flag = true;
        }
    }

    pub fn root_conversation_appended(&self) -> bool {
        *self
            .root_conversation_appended
            .lock()
            .expect("root_conversation_appended mutex")
    }

    pub fn kv_get_scoped(
        &self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<Option<Value>, String> {
        self.kv_overlay
            .lock()
            .expect("kv_overlay mutex")
            .get(tool_name, scope, key)
    }

    pub fn kv_set_scoped(
        &self,
        tool_name: &str,
        key: &str,
        value: &Value,
        opts: KvSetOptions,
    ) -> Result<bool, String> {
        self.kv_overlay
            .lock()
            .expect("kv_overlay mutex")
            .set(tool_name, key, value, opts)
    }

    pub fn kv_delete_scoped(
        &self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<(), String> {
        self.kv_overlay
            .lock()
            .expect("kv_overlay mutex")
            .delete(tool_name, scope, key)
    }

    pub fn kv_get(&self, tool_name: &str, key: &str) -> Result<Option<Value>, String> {
        self.kv_get_scoped(tool_name, KvScope::Tool, key)
    }

    pub fn kv_set(
        &self,
        tool_name: &str,
        key: &str,
        value: &Value,
        ttl_ms: u64,
    ) -> Result<(), String> {
        let _ = self.kv_set_scoped(
            tool_name,
            key,
            value,
            KvSetOptions {
                ttl_ms,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
        )?;
        Ok(())
    }

    pub fn kv_delete(&self, tool_name: &str, key: &str) -> Result<(), String> {
        self.kv_delete_scoped(tool_name, KvScope::Tool, key)
    }

    pub fn widget_upsert(
        &self,
        workspace_id: &str,
        widget_id: &str,
        spec: &WidgetCardSpec,
    ) -> Result<WidgetCardRecord, String> {
        self.widget_overlay
            .lock()
            .expect("widget_overlay mutex")
            .upsert(workspace_id, widget_id, spec.clone())
    }

    pub fn widget_get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<WidgetCardRecord>, String> {
        self.widget_overlay
            .lock()
            .expect("widget_overlay mutex")
            .get(workspace_id, widget_id)
    }

    pub fn widget_list(&self, workspace_id: &str) -> Result<Vec<WidgetCardRecord>, String> {
        self.widget_overlay
            .lock()
            .expect("widget_overlay mutex")
            .list(workspace_id)
    }

    pub fn widget_remove(&self, workspace_id: &str, widget_id: &str) -> Result<bool, String> {
        self.widget_overlay
            .lock()
            .expect("widget_overlay mutex")
            .remove(workspace_id, widget_id)
    }

    pub fn next_tool_mock(&self, tool_name: &str) -> Option<TestMockOutcome> {
        let mut guard = self.tool_mocks.lock().expect("tool_mocks mutex");
        guard.get_mut(tool_name).map(|c| c.next())
    }

    pub fn next_step_mock(&self, key: &str) -> Option<TestMockOutcome> {
        let mut guard = self.step_mocks.lock().expect("step_mocks mutex");
        guard.get_mut(key).map(|c| c.next())
    }

    pub fn next_workflow_mock(&self, workflow_name: &str) -> Option<TestMockOutcome> {
        let mut guard = self.workflow_mocks.lock().expect("workflow_mocks mutex");
        guard.get_mut(workflow_name).map(|c| c.next())
    }

    pub fn is_tool_allowed_real(&self, tool_name: &str) -> bool {
        self.allow_real
            .iter()
            .any(|pattern| crate::config::workflow::tool_pattern_matches(pattern, tool_name))
    }

    pub fn record_approval(&self, tool_name: &str) {
        let mut guard = self
            .approvals_triggered
            .lock()
            .expect("approvals_triggered mutex");
        guard.push(tool_name.to_string());
    }

    pub fn approvals_triggered(&self) -> Vec<String> {
        self.approvals_triggered
            .lock()
            .expect("approvals_triggered mutex")
            .clone()
    }

    pub fn set_captured_root_context(&self, ctx: Value) {
        let mut guard = self
            .captured_root_context
            .lock()
            .expect("captured_root_context mutex");
        *guard = Some(ctx);
    }

    pub fn captured_root_context(&self) -> Option<Value> {
        self.captured_root_context
            .lock()
            .expect("captured_root_context mutex")
            .clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestFileDiagnostic {
    pub file_name: String,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

impl TestFileDiagnostic {
    pub fn into_workflow_diagnostic(&self) -> WorkflowDiagnostic {
        WorkflowDiagnostic::source((1, 0, 1, 80), self.severity, &self.code, &self.message)
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredTestFile {
    pub file_name: String,
    pub path: PathBuf,
    pub stem: String,
    pub target_workflow: String,
    pub parsed: Result<WorkflowTestFile, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestSuiteSummary {
    pub workflow: String,
    pub file_name: String,
    pub cases: Vec<WorkflowTestCaseSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestCaseSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestCaseResult {
    pub workflow: String,
    #[serde(rename = "case")]
    pub case_name: String,
    pub passed: bool,
    pub failures: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunTestsSummary {
    pub targets: Vec<String>,
    pub diagnostics: Vec<TestFileDiagnostic>,
    pub results: Vec<TestCaseResult>,
    pub passed: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveTestCaseResult {
    pub file: String,
    pub case_name: String,
    pub workflow_name: String,
}

pub struct TestValidationContext<'a> {
    pub available_workflows: &'a HashSet<String>,
    pub workflow_contracts: &'a HashMap<String, ParsedWorkflow>,
    pub registered_tools: &'a HashSet<String>,
    pub approval_gated_tools: &'a HashSet<String>,
    pub side_effect_tools: &'a HashSet<String>,
    pub configured_mcp_servers: &'a HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct WorkspaceWorkflowEntry {
    pub stem: String,
    pub canonical_name: String,
    pub parsed: ParsedWorkflow,
}

pub struct RunWorkspaceTestsOptions {
    pub workspace: WorkspaceRecord,
    pub workflow_filter: Option<String>,
    pub case_filter: Option<String>,
    pub include_callers: bool,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub persistent_store: Arc<TursoStore>,
}
