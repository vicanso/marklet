use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic};
use crate::registry::ToolRegistry;
use crate::store::turso::tool_kv::{
    serialize_kv_value, validate_kv_key, MAX_KV_KEYS_PER_TOOL,
};
use crate::store::turso::{TursoStore, WorkspaceRecord};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTestCase {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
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

#[derive(Debug, Clone)]
enum InMemoryKvEntry {
    Present {
        value: Value,
        expires_at: DateTime<Utc>,
    },
    Deleted,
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
    seeded_kv: BTreeMap<String, Value>,
    kv_overrides: Mutex<HashMap<(String, String), InMemoryKvEntry>>,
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
            seeded_kv: case.fixtures.kv.clone(),
            kv_overrides: Mutex::new(HashMap::new()),
        }
    }

    pub fn kv_get(&self, tool_name: &str, key: &str) -> Result<Option<Value>, String> {
        validate_kv_key(key)?;
        let now = Utc::now();
        let mut guard = self.kv_overrides.lock().expect("kv_overrides mutex");
        let k = (tool_name.to_string(), key.to_string());
        if let Some(entry) = guard.get(&k).cloned() {
            return match entry {
                InMemoryKvEntry::Deleted => Ok(None),
                InMemoryKvEntry::Present { value, expires_at } => {
                    if expires_at <= now {
                        guard.insert(k, InMemoryKvEntry::Deleted);
                        Ok(None)
                    } else {
                        Ok(Some(value))
                    }
                }
            };
        }
        Ok(self.seeded_kv.get(key).cloned())
    }

    pub fn kv_set(
        &self,
        tool_name: &str,
        key: &str,
        value: &Value,
        ttl_ms: u64,
    ) -> Result<(), String> {
        validate_kv_key(key)?;
        let _ = serialize_kv_value(value)?;
        let now = Utc::now();
        let ttl_i64 = i64::try_from(ttl_ms)
            .map_err(|_| "kv_invalid_ttl: TTL exceeds supported range".to_string())?;
        let expires_at = now + Duration::milliseconds(ttl_i64);
        let mut guard = self.kv_overrides.lock().expect("kv_overrides mutex");

        // Purge expired per-tool entries before evaluating quota.
        guard.retain(|(t, _), entry| {
            if t != tool_name {
                return true;
            }
            match entry {
                InMemoryKvEntry::Deleted => true,
                InMemoryKvEntry::Present { expires_at, .. } => *expires_at > now,
            }
        });

        let target_key = (tool_name.to_string(), key.to_string());
        let already_active = match guard.get(&target_key) {
            Some(InMemoryKvEntry::Present { .. }) => true,
            Some(InMemoryKvEntry::Deleted) => false,
            None => self.seeded_kv.contains_key(key),
        };
        if !already_active {
            let mut active_keys: HashSet<&str> = self
                .seeded_kv
                .keys()
                .map(String::as_str)
                .collect();
            for ((t, k), entry) in guard.iter() {
                if t == tool_name {
                    match entry {
                        InMemoryKvEntry::Deleted => {
                            active_keys.remove(k.as_str());
                        }
                        InMemoryKvEntry::Present { .. } => {
                            active_keys.insert(k.as_str());
                        }
                    }
                }
            }
            if active_keys.len() >= MAX_KV_KEYS_PER_TOOL {
                return Err(format!(
                    "kv_quota_exceeded: tool `{tool_name}` reached limit of {MAX_KV_KEYS_PER_TOOL} keys"
                ));
            }
        }

        guard.insert(
            target_key,
            InMemoryKvEntry::Present {
                value: value.clone(),
                expires_at,
            },
        );
        Ok(())
    }

    pub fn kv_delete(&self, tool_name: &str, key: &str) -> Result<(), String> {
        validate_kv_key(key)?;
        let mut guard = self.kv_overrides.lock().expect("kv_overrides mutex");
        guard.insert(
            (tool_name.to_string(), key.to_string()),
            InMemoryKvEntry::Deleted,
        );
        Ok(())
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
