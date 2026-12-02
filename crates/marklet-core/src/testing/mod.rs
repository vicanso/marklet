use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use futures::future::join_all;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, Semaphore};

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{
    collect_workspace_workflows, extract_workflow_call_targets, parse_workflow_markdown,
    DiagnosticSeverity, ParsedWorkflow, WorkflowDiagnostic,
};
use crate::engine::approval::ApprovalBroker;
use crate::engine::events::{RunEvent, RunOrigin, RunStatus};
use crate::engine::runner::{execute_workflow_run_in_sandbox, ExecuteRunParams};
use crate::registry::ToolRegistry;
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
    #[serde(default)]
    pub mocks: WorkflowTestMocks,
    #[serde(default)]
    pub expect: WorkflowTestExpectation,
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
        }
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
        self.allow_real.contains(tool_name)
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

pub fn discover_workspace_test_files(ws_dir: &Path) -> Vec<DiscoveredTestFile> {
    let wf_dir = ws_dir.join("workflows");
    let Ok(entries) = std::fs::read_dir(&wf_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.ends_with(".test.yaml"))
        })
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let stem = file_name
            .strip_suffix(".test.yaml")
            .unwrap_or(&file_name)
            .to_string();
        let parsed = match std::fs::read_to_string(&path) {
            Ok(raw) => serde_yaml::from_str::<WorkflowTestFile>(&raw).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let target_workflow = match &parsed {
            Ok(tf) => tf
                .workflow
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&stem)
                .to_string(),
            Err(_) => stem.clone(),
        };
        out.push(DiscoveredTestFile {
            file_name,
            path,
            stem,
            target_workflow,
            parsed,
        });
    }
    out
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

fn is_known_tool(
    tool_name: &str,
    registered_tools: &HashSet<String>,
    configured_mcp_servers: &HashSet<String>,
) -> bool {
    if registered_tools.contains(tool_name) {
        return true;
    }
    if let Some((prefix, rest)) = tool_name.split_once('.') {
        if !rest.is_empty() && configured_mcp_servers.contains(prefix) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
enum PathSegment {
    Key(String),
    Index(usize),
}

fn parse_assertion_path(raw: &str) -> Result<Vec<PathSegment>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("assertion path cannot be empty".to_string());
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0usize;
    let mut segments = Vec::new();

    while i < chars.len() {
        match chars[i] {
            '.' => {
                if segments.is_empty() || i + 1 >= chars.len() || chars[i + 1] == '.' {
                    return Err(format!("malformed path `{trimmed}`"));
                }
                i += 1;
            }
            '[' => {
                if segments.is_empty() {
                    return Err(format!("assertion path `{trimmed}` must start with root field"));
                }
                i += 1;
                if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                    let quote = chars[i];
                    i += 1;
                    let start = i;
                    while i < chars.len() && chars[i] != quote {
                        i += 1;
                    }
                    if i >= chars.len() || i + 1 >= chars.len() || chars[i + 1] != ']' {
                        return Err(format!("unclosed bracket string in path `{trimmed}`"));
                    }
                    let key: String = chars[start..i].iter().collect();
                    if key.is_empty() {
                        return Err(format!("empty bracket key in path `{trimmed}`"));
                    }
                    segments.push(PathSegment::Key(key));
                    i += 2;
                } else {
                    let start = i;
                    while i < chars.len() && chars[i] != ']' {
                        i += 1;
                    }
                    if i >= chars.len() {
                        return Err(format!("unclosed `[` in path `{trimmed}`"));
                    }
                    let idx_str: String = chars[start..i].iter().collect();
                    let idx = idx_str
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| format!("invalid array index `{idx_str}` in path `{trimmed}`"))?;
                    segments.push(PathSegment::Index(idx));
                    i += 1;
                }
                if i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    return Err(format!("expected `.` or `[` after `]` in path `{trimmed}`"));
                }
            }
            _ => {
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    if chars[i] == ']' {
                        return Err(format!("unmatched `]` in path `{trimmed}`"));
                    }
                    i += 1;
                }
                let key: String = chars[start..i].iter().collect();
                if key.is_empty() {
                    return Err(format!("empty segment in path `{trimmed}`"));
                }
                segments.push(PathSegment::Key(key));
            }
        }
    }

    let Some(PathSegment::Key(root)) = segments.first() else {
        return Err(format!("assertion path `{trimmed}` must start with a field name"));
    };
    if !matches!(root.as_str(), "input" | "state" | "steps" | "output") {
        return Err(format!(
            "unsupported root `{root}` in path `{trimmed}` (expected input, state, steps, or output)"
        ));
    }

    Ok(segments)
}

fn resolve_path<'a>(root: &'a Value, segments: &[PathSegment]) -> Option<&'a Value> {
    let mut cur = root;
    for seg in segments {
        match seg {
            PathSegment::Key(k) => {
                cur = match cur {
                    Value::Object(map) => map.get(k)?,
                    Value::Array(arr) => {
                        let idx = k.parse::<usize>().ok()?;
                        arr.get(idx)?
                    }
                    _ => return None,
                };
            }
            PathSegment::Index(idx) => {
                cur = cur.as_array()?.get(*idx)?;
            }
        }
    }
    Some(cur)
}

pub fn validate_test_file_with_context(
    discovered: &DiscoveredTestFile,
    ctx: &TestValidationContext<'_>,
) -> Vec<TestFileDiagnostic> {
    let mut diags = Vec::new();
    let test_file = match &discovered.parsed {
        Ok(tf) => tf,
        Err(err) => {
            diags.push(TestFileDiagnostic {
                file_name: discovered.file_name.clone(),
                severity: DiagnosticSeverity::Error,
                code: "TEST_PARSE_ERROR".to_string(),
                message: format!(
                    "Failed to parse test file `{}`: {err}",
                    discovered.file_name
                ),
            });
            return diags;
        }
    };

    let target_wf_name = discovered.target_workflow.as_str();
    let target_wf = ctx.workflow_contracts.get(target_wf_name);
    if !ctx.available_workflows.contains(target_wf_name) {
        diags.push(TestFileDiagnostic {
            file_name: discovered.file_name.clone(),
            severity: DiagnosticSeverity::Error,
            code: "TEST_UNKNOWN_WORKFLOW".to_string(),
            message: format!(
                "Test file `{}` references unknown workflow `{target_wf_name}`",
                discovered.file_name
            ),
        });
    }

    for case in &test_file.cases {
        for (wf_name, entry) in &case.mocks.workflows {
            if !ctx.available_workflows.contains(wf_name) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_UNKNOWN_WORKFLOW".to_string(),
                    message: format!(
                        "Test file `{}` references unknown workflow `{wf_name}`",
                        discovered.file_name
                    ),
                });
            }
            if matches!(entry, MockEntry::Sequence(s) if s.sequence.is_empty()) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_INVALID_ASSERTION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid assertion: workflow mock `{wf_name}` has empty sequence",
                        case.name
                    ),
                });
            }
        }

        for (tool_name, entry) in &case.mocks.tools {
            if !is_known_tool(tool_name, ctx.registered_tools, ctx.configured_mcp_servers) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_UNKNOWN_TOOL".to_string(),
                    message: format!(
                        "Test case `{}` references unknown tool `{tool_name}`",
                        case.name
                    ),
                });
            }
            if matches!(entry, MockEntry::Sequence(s) if s.sequence.is_empty()) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_INVALID_ASSERTION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid assertion: tool mock `{tool_name}` has empty sequence",
                        case.name
                    ),
                });
            }
        }

        for tool_name in &case.allow_real {
            if !is_known_tool(tool_name, ctx.registered_tools, ctx.configured_mcp_servers) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_UNKNOWN_TOOL".to_string(),
                    message: format!(
                        "Test case `{}` references unknown tool `{tool_name}`",
                        case.name
                    ),
                });
            } else if ctx.approval_gated_tools.contains(tool_name) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "ALLOW_REAL_SIDE_EFFECT".to_string(),
                    message: format!(
                        "Test case `{}` cannot list side-effecting tool `{tool_name}` in `allow_real`; mock it instead",
                        case.name
                    ),
                });
            }
        }

        for (step_key, entry) in &case.mocks.steps {
            if let Some((wf_part, step_part)) = step_key.split_once('/') {
                if !ctx.available_workflows.contains(wf_part) {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "TEST_UNKNOWN_WORKFLOW".to_string(),
                        message: format!(
                            "Test file `{}` references unknown workflow `{wf_part}`",
                            discovered.file_name
                        ),
                    });
                } else if let Some(callee) = ctx.workflow_contracts.get(wf_part) {
                    if !callee.steps.iter().any(|s| s.id == step_part) {
                        diags.push(TestFileDiagnostic {
                            file_name: discovered.file_name.clone(),
                            severity: DiagnosticSeverity::Error,
                            code: "TEST_UNKNOWN_STEP".to_string(),
                            message: format!(
                                "Test case `{}` references unknown step `{step_part}` in `{wf_part}`",
                                case.name
                            ),
                        });
                    }
                }
            } else if let Some(wf) = target_wf {
                if !wf.steps.iter().any(|s| s.id == *step_key) {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "TEST_UNKNOWN_STEP".to_string(),
                        message: format!(
                            "Test case `{}` references unknown step `{step_key}` in `{target_wf_name}`",
                            case.name
                        ),
                    });
                }
            }

            if matches!(entry, MockEntry::Sequence(s) if s.sequence.is_empty()) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_INVALID_ASSERTION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid assertion: step mock `{step_key}` has empty sequence",
                        case.name
                    ),
                });
            }
        }

        if let Some(wf) = target_wf {
            if let Some(exp_path) = &case.expect.path {
                for step_id in exp_path {
                    if !wf.steps.iter().any(|s| s.id == *step_id) {
                        diags.push(TestFileDiagnostic {
                            file_name: discovered.file_name.clone(),
                            severity: DiagnosticSeverity::Error,
                            code: "TEST_UNKNOWN_STEP".to_string(),
                            message: format!(
                                "Test case `{}` references unknown step `{step_id}` in `{target_wf_name}`",
                                case.name
                            ),
                        });
                    }
                }
            }
            if let Some(exp_branches) = &case.expect.branches {
                for step_id in exp_branches.keys() {
                    if !wf.steps.iter().any(|s| s.id == *step_id) {
                        diags.push(TestFileDiagnostic {
                            file_name: discovered.file_name.clone(),
                            severity: DiagnosticSeverity::Error,
                            code: "TEST_UNKNOWN_STEP".to_string(),
                            message: format!(
                                "Test case `{}` references unknown step `{step_id}` in `{target_wf_name}`",
                                case.name
                            ),
                        });
                    }
                }
            }
        }

        for assertion in &case.expect.assertions {
            if let Err(reason) = parse_assertion_path(&assertion.path) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_INVALID_ASSERTION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid assertion: {reason}",
                        case.name
                    ),
                });
                continue;
            }
            let op_count = assertion.equals.is_some() as u8
                + assertion.contains.is_some() as u8
                + assertion.matches.is_some() as u8;
            if op_count != 1 {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_INVALID_ASSERTION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid assertion: `{}` must specify exactly one of `equals`, `contains`, or `matches`",
                        case.name, assertion.path
                    ),
                });
                continue;
            }
            if let Some(pat) = &assertion.matches {
                if let Err(err) = Regex::new(pat) {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "TEST_INVALID_ASSERTION".to_string(),
                        message: format!(
                            "Test case `{}` has invalid assertion: invalid regex `{pat}` ({err})",
                            case.name
                        ),
                    });
                }
            }
        }
    }

    diags
}

pub fn validate_workspace_test_files(
    ws_dir: &Path,
    ctx: &TestValidationContext<'_>,
) -> Vec<TestFileDiagnostic> {
    let files = discover_workspace_test_files(ws_dir);
    let mut diags = Vec::new();
    for file in &files {
        diags.extend(validate_test_file_with_context(file, ctx));
    }
    diags
}

#[derive(Debug, Clone)]
pub struct WorkspaceWorkflowEntry {
    pub stem: String,
    pub canonical_name: String,
    pub parsed: ParsedWorkflow,
}

pub fn load_unique_workspace_workflows(wf_dir: &Path) -> Vec<WorkspaceWorkflowEntry> {
    let Ok(entries) = std::fs::read_dir(wf_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = parse_workflow_markdown(&raw) {
            let canonical_name = if !parsed.name.trim().is_empty() {
                parsed.name.trim().to_string()
            } else {
                stem.clone()
            };
            out.push(WorkspaceWorkflowEntry {
                stem,
                canonical_name,
                parsed,
            });
        }
    }
    out
}

pub fn resolve_workflow_md_stem(wf_dir: &Path, workflow_name: &str) -> Option<String> {
    let entries = load_unique_workspace_workflows(wf_dir);
    for entry in &entries {
        if entry.canonical_name == workflow_name || entry.stem == workflow_name {
            return Some(entry.stem.clone());
        }
    }
    None
}

pub fn build_reverse_call_graph(wf_dir: &Path) -> BTreeMap<String, Vec<String>> {
    let entries = load_unique_workspace_workflows(wf_dir);
    let mut alias_to_canonical: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        alias_to_canonical.insert(entry.canonical_name.clone(), entry.canonical_name.clone());
        alias_to_canonical
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.canonical_name.clone());
    }

    let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &entries {
        let caller = &entry.canonical_name;
        for target in extract_workflow_call_targets(&entry.parsed) {
            let callee = alias_to_canonical
                .get(&target)
                .cloned()
                .unwrap_or(target);
            let list = graph.entry(callee).or_default();
            if !list.contains(caller) {
                list.push(caller.clone());
            }
        }
    }
    graph
}

pub fn collect_affected_workflows(wf_dir: &Path, target_workflow: &str) -> Vec<String> {
    let entries = load_unique_workspace_workflows(wf_dir);
    let mut alias_to_canonical: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        alias_to_canonical.insert(entry.canonical_name.clone(), entry.canonical_name.clone());
        alias_to_canonical
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.canonical_name.clone());
    }

    let root = alias_to_canonical
        .get(target_workflow)
        .cloned()
        .unwrap_or_else(|| target_workflow.to_string());
    let rev_graph = build_reverse_call_graph(wf_dir);

    let mut visited = HashSet::new();
    let mut order = Vec::new();
    let mut queue = VecDeque::from([root.clone()]);
    visited.insert(root);

    while let Some(wf) = queue.pop_front() {
        order.push(wf.clone());
        if let Some(callers) = rev_graph.get(&wf) {
            for caller in callers {
                if visited.insert(caller.clone()) {
                    queue.push_back(caller.clone());
                }
            }
        }
    }
    order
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

fn value_as_display_str(val: &Value) -> String {
    match val {
        Value::Null => "null".to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

async fn evaluate_and_run_case(
    workflow: ParsedWorkflow,
    case: WorkflowTestCase,
    workspace: WorkspaceRecord,
    models: BTreeMap<String, ModelConfig>,
    default_model: Option<String>,
    registry: Arc<ToolRegistry>,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
    persistent_store: Arc<TursoStore>,
) -> TestCaseResult {
    let t0 = Instant::now();
    let wf_name = workflow.name.clone();
    let case_name = case.name.clone();

    let ephemeral_store = match TursoStore::open_in_memory().await {
        Ok(s) => Arc::new(s),
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to initialize ephemeral test store: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    for ckpt in &case.checkpoints {
        if let Err(err) = ephemeral_store
            .commit_checkpoint(&workspace.id, &workflow.name, ckpt, "test_seed")
            .await
        {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to seed checkpoint `{ckpt}`: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    }

    let sandbox = Arc::new(TestSandbox::new(&case, persistent_store));
    let (events_tx, _) = broadcast::channel::<RunEvent>(128);
    let approval_broker = Arc::new(ApprovalBroker::new(events_tx.clone(), ephemeral_store.clone()));
    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!("ses_{}", uuid::Uuid::new_v4().simple());

    let run_res = execute_workflow_run_in_sandbox(
        ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id,
            workspace,
            workflow: workflow.clone(),
            input: case.input.clone(),
            source: "test".to_string(),
            models,
            default_model,
            registry,
            resolver,
            redactor,
            store: ephemeral_store.clone(),
            approval_broker,
            events_tx,
            approval_timeout_ms: 1_000,
            cancel_token: None,
            depth: 0,
            parent_trace_id: None,
        },
        Some(RunOrigin {
            kind: "test".to_string(),
            trigger_id: Some(case_name.clone()),
        }),
        sandbox.clone(),
    )
    .await;

    let run = match run_res {
        Ok(r) => r,
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![err],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    let detail = match ephemeral_store.get_run_detail(&run.trace_id).await {
        Ok(Some(d)) => d,
        Ok(None) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec!["Test run trace was missing from ephemeral store".to_string()],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to load ephemeral trace: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    let mut failures = Vec::new();

    // 1. status expectation
    if let Some(expected_status) = &case.expect.status {
        if run.status.as_str() != expected_status.as_str() {
            match &run.error {
                Some(err) => failures.push(format!(
                    "expected status `{expected_status}`, got `{}`: {err}",
                    run.status.as_str()
                )),
                None => failures.push(format!(
                    "expected status `{expected_status}`, got `{}`",
                    run.status.as_str()
                )),
            }
        }
    }

    // 2. path expectation (exact ordered list of root step IDs)
    if let Some(expected_path) = &case.expect.path {
        let actual_path: Vec<String> = detail.steps.iter().map(|s| s.step_id.clone()).collect();
        if &actual_path != expected_path {
            failures.push(format!(
                "expected path {:?}, got {:?}",
                expected_path, actual_path
            ));
        }
    }

    // 3. branches expectation
    if let Some(expected_branches) = &case.expect.branches {
        for (step_id, expected_case) in expected_branches {
            let matched = detail
                .steps
                .iter()
                .rev()
                .find(|s| s.step_id == *step_id)
                .and_then(|s| s.branch_decision.as_ref())
                .map(|b| b.matched_case.as_str());
            match matched {
                Some(actual) if actual == expected_case.as_str() => {}
                Some(actual) => failures.push(format!(
                    "expected branch `{step_id}` case `{expected_case}`, got `{actual}`"
                )),
                None => failures.push(format!(
                    "expected branch `{step_id}` case `{expected_case}`, but step recorded no branch decision"
                )),
            }
        }
    }

    // 4. approvals expectation (chronological list of approval-gated tool names invoked)
    if let Some(expected_approvals) = &case.expect.approvals {
        let actual_approvals = sandbox.approvals_triggered();
        if &actual_approvals != expected_approvals {
            failures.push(format!(
                "expected approvals {:?}, got {:?}",
                expected_approvals, actual_approvals
            ));
        }
    }

    // 5. output_schema_valid expectation
    if let Some(expected_valid) = case.expect.output_schema_valid {
        match &workflow.output_schema {
            None => {
                if expected_valid {
                    failures.push(
                        "expected output_schema_valid=true, but workflow declares no `output_schema`"
                            .to_string(),
                    );
                }
            }
            Some(schema) => {
                let candidate = run.final_output.as_deref().unwrap_or("");
                let validation_err = if run.status != RunStatus::Completed {
                    run.error.clone().or_else(|| {
                        Some(format!(
                            "workflow ended with `{}` instead of `completed`",
                            run.status.as_str()
                        ))
                    })
                } else {
                    match (
                        serde_json::from_str::<Value>(candidate),
                        jsonschema::validator_for(schema),
                    ) {
                        (Err(e), _) => Some(format!("final output is not valid JSON: {e}")),
                        (_, Err(e)) => Some(format!("invalid output_schema: {e}")),
                        (Ok(parsed), Ok(validator)) => {
                            let errs: Vec<String> = validator
                                .iter_errors(&parsed)
                                .map(|e| format!("{} ({})", e, e.instance_path))
                                .collect();
                            if errs.is_empty() {
                                None
                            } else {
                                Some(errs.join("; "))
                            }
                        }
                    }
                };
                let actual_valid = validation_err.is_none();
                if actual_valid != expected_valid {
                    if let Some(err) = validation_err {
                        failures.push(format!(
                            "expected output_schema_valid={expected_valid}, got {actual_valid}: {err}"
                        ));
                    } else {
                        failures.push(format!(
                            "expected output_schema_valid={expected_valid}, got {actual_valid}"
                        ));
                    }
                }
            }
        }
    }

    // 6. assertions against root context
    if !case.expect.assertions.is_empty() {
        let output_val = match &run.final_output {
            Some(raw) => serde_json::from_str::<Value>(raw)
                .unwrap_or_else(|_| Value::String(raw.clone())),
            None => Value::Null,
        };
        let root_ctx = sandbox.captured_root_context().unwrap_or_else(|| {
            json!({
                "input": case.input,
                "state": {},
                "steps": {},
                "output": output_val
            })
        });

        for assertion in &case.expect.assertions {
            match parse_assertion_path(&assertion.path) {
                Err(reason) => {
                    failures.push(format!("invalid assertion `{}`: {reason}", assertion.path));
                }
                Ok(segments) => match resolve_path(&root_ctx, &segments) {
                    None => {
                        failures.push(format!(
                            "assertion path `{}` could not be resolved",
                            assertion.path
                        ));
                    }
                    Some(actual_val) => {
                        if let Some(expected_val) = &assertion.equals {
                            if actual_val != expected_val {
                                failures.push(format!(
                                    "assertion `{}` expected equals {}, got {}",
                                    assertion.path, expected_val, actual_val
                                ));
                            }
                        }
                        if let Some(needle) = &assertion.contains {
                            let matched = match actual_val {
                                Value::Array(arr) => arr.iter().any(|item| {
                                    item.as_str() == Some(needle.as_str())
                                        || value_as_display_str(item).contains(needle.as_str())
                                }),
                                other => value_as_display_str(other).contains(needle.as_str()),
                            };
                            if !matched {
                                failures.push(format!(
                                    "assertion `{}` expected to contain `{needle}`, got {}",
                                    assertion.path, actual_val
                                ));
                            }
                        }
                        if let Some(pat) = &assertion.matches {
                            match Regex::new(pat) {
                                Err(err) => failures.push(format!(
                                    "assertion `{}` has invalid regex `{pat}`: {err}",
                                    assertion.path
                                )),
                                Ok(re) => {
                                    let txt = value_as_display_str(actual_val);
                                    if !re.is_match(&txt) {
                                        failures.push(format!(
                                            "assertion `{}` expected `{txt}` to match `{pat}`",
                                            assertion.path
                                        ));
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }

    TestCaseResult {
        workflow: wf_name,
        case_name,
        passed: failures.is_empty(),
        failures,
        duration_ms: t0.elapsed().as_millis() as u64,
    }
}

pub async fn run_workspace_tests(opts: RunWorkspaceTestsOptions) -> Result<RunTestsSummary, String> {
    let ws_dir = Path::new(&opts.workspace.path);
    let wf_dir = ws_dir.join("workflows");
    let entries = load_unique_workspace_workflows(&wf_dir);

    let mut alias_to_entry: HashMap<String, WorkspaceWorkflowEntry> = HashMap::new();
    let mut avail_wfs = HashSet::new();
    for entry in &entries {
        avail_wfs.insert(entry.canonical_name.clone());
        avail_wfs.insert(entry.stem.clone());
        alias_to_entry.insert(entry.canonical_name.clone(), entry.clone());
        alias_to_entry
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.clone());
    }

    let targets: Vec<String> = if let Some(filter) = opts
        .workflow_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !avail_wfs.contains(filter) {
            return Err(format!("Workflow `{filter}` not found in workspace"));
        }
        if opts.include_callers {
            collect_affected_workflows(&wf_dir, filter)
        } else {
            let canonical = alias_to_entry
                .get(filter)
                .map(|e| e.canonical_name.clone())
                .unwrap_or_else(|| filter.to_string());
            vec![canonical]
        }
    } else {
        entries.iter().map(|e| e.canonical_name.clone()).collect()
    };

    let target_set: HashSet<String> = targets.iter().cloned().collect();
    let discovered = discover_workspace_test_files(ws_dir);

    let mut selected_files = Vec::new();
    for file in discovered {
        if opts.workflow_filter.is_some() {
            let mapped = alias_to_entry
                .get(&file.target_workflow)
                .map(|e| e.canonical_name.as_str())
                .unwrap_or(file.target_workflow.as_str());
            let mapped_stem = alias_to_entry
                .get(&file.stem)
                .map(|e| e.canonical_name.as_str())
                .unwrap_or(file.stem.as_str());
            if !target_set.contains(mapped)
                && !target_set.contains(mapped_stem)
                && !target_set.contains(&file.target_workflow)
                && !target_set.contains(&file.stem)
            {
                continue;
            }
        }
        selected_files.push(file);
    }

    let wf_contracts = collect_workspace_workflows(&wf_dir);
    let reg_tools = opts.registry.registered_names().await;
    let approval_tools = opts.registry.approval_gated_names().await;
    let tools_file = crate::config::tools::load_tools_file(ws_dir).unwrap_or_default();
    let configured_mcp: HashSet<String> = tools_file
        .mcp_servers
        .iter()
        .map(|s| s.name.clone())
        .collect();

    let vctx = TestValidationContext {
        available_workflows: &avail_wfs,
        workflow_contracts: &wf_contracts,
        registered_tools: &reg_tools,
        approval_gated_tools: &approval_tools,
        configured_mcp_servers: &configured_mcp,
    };

    let mut all_diagnostics = Vec::new();
    let mut executable_suites: Vec<(ParsedWorkflow, String, Vec<WorkflowTestCase>, Vec<String>)> =
        Vec::new();

    for file in &selected_files {
        let file_diags = validate_test_file_with_context(file, &vctx);
        let file_errors: Vec<String> = file_diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect();
        all_diagnostics.extend(file_diags);

        let Ok(tf) = &file.parsed else {
            continue;
        };
        let matching_cases: Vec<WorkflowTestCase> = tf
            .cases
            .iter()
            .filter(|c| {
                opts.case_filter
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none_or(|f| c.name == f)
            })
            .cloned()
            .collect();
        if matching_cases.is_empty() {
            continue;
        }
        if let Some(entry) = alias_to_entry
            .get(&file.target_workflow)
            .or_else(|| alias_to_entry.get(&file.stem))
        {
            executable_suites.push((
                entry.parsed.clone(),
                file.file_name.clone(),
                matching_cases,
                file_errors,
            ));
        }
    }

    if let Some(cf) = opts
        .case_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if executable_suites.is_empty() && all_diagnostics.is_empty() {
            return Err(format!("No test case named `{cf}` found"));
        }
    }

    let semaphore = Arc::new(Semaphore::new(4));
    let suite_futs = executable_suites
        .into_iter()
        .map(|(wf, _file_name, cases, file_errors)| {
            let sem = semaphore.clone();
            let ws = opts.workspace.clone();
            let models = opts.models.clone();
            let default_model = opts.default_model.clone();
            let reg = opts.registry.clone();
            let resolver = opts.resolver.clone();
            let redactor = opts.redactor.clone();
            let persistent_store = opts.persistent_store.clone();
            async move {
                let _permit = sem.acquire_owned().await.expect("semaphore");
                let mut results = Vec::with_capacity(cases.len());
                for case in cases {
                    if !file_errors.is_empty() {
                        results.push(TestCaseResult {
                            workflow: wf.name.clone(),
                            case_name: case.name,
                            passed: false,
                            failures: file_errors.clone(),
                            duration_ms: 0,
                        });
                        continue;
                    }
                    let res = evaluate_and_run_case(
                        wf.clone(),
                        case,
                        ws.clone(),
                        models.clone(),
                        default_model.clone(),
                        reg.clone(),
                        resolver.clone(),
                        redactor.clone(),
                        persistent_store.clone(),
                    )
                    .await;
                    results.push(res);
                }
                results
            }
        });

    let suite_results = join_all(suite_futs).await;
    let mut results = Vec::new();
    for mut chunk in suite_results {
        results.append(&mut chunk);
    }

    let passed = results.iter().filter(|r| r.passed).count();
    let failed = results.len() - passed;

    Ok(RunTestsSummary {
        targets,
        diagnostics: all_diagnostics,
        results,
        passed,
        failed,
    })
}

fn outcome_from_step_or_text(
    output_json: Option<&Value>,
    output_text: &str,
) -> MockOutcomeSpec {
    let val = output_json
        .cloned()
        .or_else(|| serde_json::from_str::<Value>(output_text).ok())
        .unwrap_or_else(|| Value::String(output_text.to_string()));
    MockOutcomeSpec::Output(MockOutputSpec { output: val })
}

fn collapse_mock_sequence(items: Vec<MockOutcomeSpec>) -> MockEntry {
    if items.len() == 1 {
        MockEntry::Outcome(items.into_iter().next().expect("one item"))
    } else {
        MockEntry::Sequence(MockSequenceSpec { sequence: items })
    }
}

pub async fn save_run_as_test_case(
    store: &TursoStore,
    workspace: &WorkspaceRecord,
    trace_id: &str,
) -> Result<SaveTestCaseResult, String> {
    let Some(detail) = store.get_run_detail(trace_id).await? else {
        return Err(format!("Run `{trace_id}` not found"));
    };
    if detail.run.workspace_id != workspace.id {
        return Err(format!(
            "Run `{trace_id}` does not belong to workspace `{}`",
            workspace.id
        ));
    }
    if !matches!(
        detail.run.status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
    ) {
        return Err(format!(
            "Cannot export non-terminal run `{trace_id}` with status `{}`",
            detail.run.status.as_str()
        ));
    }

    let ws_dir = Path::new(&workspace.path);
    let wf_dir = ws_dir.join("workflows");
    std::fs::create_dir_all(&wf_dir).map_err(|e| e.to_string())?;

    let stem = resolve_workflow_md_stem(&wf_dir, &detail.run.workflow_name)
        .unwrap_or_else(|| detail.run.workflow_name.clone());
    let root_wf = collect_workspace_workflows(&wf_dir)
        .get(&detail.run.workflow_name)
        .cloned();
    let test_file_path = wf_dir.join(format!("{stem}.test.yaml"));

    let mut test_file = if test_file_path.exists() {
        let raw = std::fs::read_to_string(&test_file_path).map_err(|e| e.to_string())?;
        serde_yaml::from_str::<WorkflowTestFile>(&raw)
            .map_err(|e| format!("Failed to parse {}: {e}", test_file_path.display()))?
    } else {
        WorkflowTestFile {
            workflow: Some(detail.run.workflow_name.clone()),
            cases: Vec::new(),
        }
    };
    if test_file.workflow.is_none() {
        test_file.workflow = Some(detail.run.workflow_name.clone());
    }

    let short_id: String = detail.run.trace_id.chars().take(8).collect();
    let date_str = detail
        .run
        .started_at
        .get(0..10)
        .filter(|d| {
            d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-'
        })
        .map(str::to_string)
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());
    let base_name = format!("from run {short_id} {date_str}");
    let existing_names: HashSet<String> = test_file.cases.iter().map(|c| c.name.clone()).collect();
    let mut case_name = base_name.clone();
    let mut suffix = 2usize;
    while existing_names.contains(&case_name) {
        case_name = format!("{base_name} ({suffix})");
        suffix += 1;
    }

    let descendants = store.list_descendant_runs(trace_id).await?;
    let mut tool_events: BTreeMap<String, Vec<MockOutcomeSpec>> = BTreeMap::new();
    let mut step_events: BTreeMap<String, Vec<MockOutcomeSpec>> = BTreeMap::new();
    let mut approvals: Vec<String> = Vec::new();

    // Walk root run and descendant child runs chronologically by step start time
    let mut timeline = Vec::new();
    for step in &detail.steps {
        timeline.push((step.started_at.clone(), 0usize, step.step_index, step.id, detail.run.workflow_name.clone(), true, step));
    }
    for (run_ord, (child_run, child_steps)) in descendants.iter().enumerate() {
        for step in child_steps {
            timeline.push((step.started_at.clone(), run_ord + 1, step.step_index, step.id, child_run.workflow_name.clone(), false, step));
        }
    }
    timeline.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });

    for (_ts, _run_ord, _s_idx, _id, wf_name, is_root, step) in timeline {
        if step.step_type == "tool" {
            let item_outputs = step
                .output_json
                .as_ref()
                .and_then(|v| v.as_array())
                .filter(|arr| arr.len() == step.tool_calls.len());
            if step.tool_calls.is_empty() {
                // Step-level fallback if no tool_calls recorded
                continue;
            }
            for (tc_idx, tc) in step.tool_calls.iter().enumerate() {
                if tc.require_approval && tc.status != "rejected" {
                    approvals.push(tc.tool_name.clone());
                }
                if tc.status == "rejected" {
                    continue;
                }
                let spec = if tc.status == "ok" {
                    if let Some(arr) = item_outputs {
                        MockOutcomeSpec::Output(MockOutputSpec {
                            output: arr[tc_idx].clone(),
                        })
                    } else if step.tool_calls.len() == 1 {
                        outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text)
                    } else {
                        outcome_from_step_or_text(None, &tc.output_summary)
                    }
                } else {
                    let msg = if step.tool_calls.len() == 1 {
                        step.error
                            .clone()
                            .unwrap_or_else(|| tc.output_summary.clone())
                    } else {
                        tc.output_summary.clone()
                    };
                    MockOutcomeSpec::Error(MockErrorSpec { error: msg })
                };
                tool_events
                    .entry(tc.tool_name.clone())
                    .or_default()
                    .push(spec);
            }
        } else if step.step_type == "llm" {
            for tc in &step.tool_calls {
                if tc.tool_name.starts_with("wf.") || tc.tool_name.starts_with("wf__") {
                    continue;
                }
                if tc.require_approval && tc.status != "rejected" {
                    approvals.push(tc.tool_name.clone());
                }
                if tc.status == "rejected" {
                    continue;
                }
                let spec = if tc.status == "ok" {
                    outcome_from_step_or_text(None, &tc.output_summary)
                } else {
                    MockOutcomeSpec::Error(MockErrorSpec {
                        error: tc.output_summary.clone(),
                    })
                };
                tool_events
                    .entry(tc.tool_name.clone())
                    .or_default()
                    .push(spec);
            }
            let step_key = if is_root {
                step.step_id.clone()
            } else {
                format!("{wf_name}/{}", step.step_id)
            };
            if step.status == RunStatus::Completed {
                step_events.entry(step_key).or_default().push(
                    outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text),
                );
            } else if step.status == RunStatus::Failed {
                step_events
                    .entry(step_key)
                    .or_default()
                    .push(MockOutcomeSpec::Error(MockErrorSpec {
                        error: step
                            .error
                            .clone()
                            .unwrap_or_else(|| "LLM step failed".to_string()),
                    }));
            }
        } else if step.step_type == "input" {
            let step_key = if is_root {
                step.step_id.clone()
            } else {
                format!("{wf_name}/{}", step.step_id)
            };
            if step.status == RunStatus::Completed {
                step_events.entry(step_key).or_default().push(
                    outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text),
                );
            } else if step.status == RunStatus::Failed {
                step_events
                    .entry(step_key)
                    .or_default()
                    .push(MockOutcomeSpec::Error(MockErrorSpec {
                        error: step
                            .error
                            .clone()
                            .unwrap_or_else(|| "Input step failed".to_string()),
                    }));
            }
        }
    }

    let mut mocks = WorkflowTestMocks::default();
    for (tool, specs) in tool_events {
        mocks.tools.insert(tool, collapse_mock_sequence(specs));
    }
    for (step_key, specs) in step_events {
        mocks.steps.insert(step_key, collapse_mock_sequence(specs));
    }

    let path: Vec<String> = detail.steps.iter().map(|s| s.step_id.clone()).collect();
    let mut branches = BTreeMap::new();
    for step in &detail.steps {
        if let Some(bd) = &step.branch_decision {
            branches.insert(step.step_id.clone(), bd.matched_case.clone());
        }
    }
    let output_schema_valid = if root_wf
        .as_ref()
        .is_some_and(|wf| wf.output_schema.is_some())
        && detail.run.status == RunStatus::Completed
    {
        Some(true)
    } else {
        None
    };

    let case = WorkflowTestCase {
        name: case_name.clone(),
        description: Some(format!("Generated from run {}", detail.run.trace_id)),
        input: detail.run.input_json.clone(),
        allow_real: Vec::new(),
        allow_real_llm: false,
        checkpoints: Vec::new(),
        mocks,
        expect: WorkflowTestExpectation {
            status: Some(detail.run.status.as_str().to_string()),
            path: Some(path),
            branches: (!branches.is_empty()).then_some(branches),
            approvals: Some(approvals),
            output_schema_valid,
            assertions: Vec::new(),
        },
    };
    test_file.cases.push(case);

    let serialized = serde_yaml::to_string(&test_file).map_err(|e| e.to_string())?;
    std::fs::write(&test_file_path, serialized).map_err(|e| e.to_string())?;

    Ok(SaveTestCaseResult {
        file: format!("workflows/{stem}.test.yaml"),
        case_name,
        workflow_name: detail.run.workflow_name,
    })
}
