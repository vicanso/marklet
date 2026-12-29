use std::collections::HashSet;
use std::path::Path;

use regex::Regex;
use serde_json::{json, Value};

use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow};
use crate::engine::events::{RunDetail, RunRecord, RunStatus};

use super::runner::discover_workspace_test_files;
use super::types::{
    DiscoveredTestFile, MockEntry, TestFileDiagnostic, TestSandbox, TestValidationContext,
    WorkflowTestCase,
};

fn is_known_tool_with_a2a(
    tool_name: &str,
    registered_tools: &HashSet<String>,
    configured_mcp_servers: &HashSet<String>,
    configured_a2a_peers: &HashSet<String>,
) -> bool {
    if registered_tools.contains(tool_name)
        || registered_tools
            .iter()
            .any(|reg| crate::config::workflow::tool_pattern_matches(tool_name, reg))
    {
        return true;
    }
    if tool_name.trim() == "*"
        && (!configured_mcp_servers.is_empty() || !configured_a2a_peers.is_empty())
    {
        return true;
    }
    if let Some((prefix, rest)) = tool_name.split_once('.')
        && !rest.is_empty()
        && (configured_mcp_servers.contains(prefix)
            || configured_a2a_peers.contains(prefix))
    {
        return true;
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
    validate_test_file_with_a2a_peers(discovered, ctx, &HashSet::new())
}

pub(crate) fn validate_test_file_with_a2a_peers(
    discovered: &DiscoveredTestFile,
    ctx: &TestValidationContext<'_>,
    configured_a2a_peers: &HashSet<String>,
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
        if let Some(conv) = &case.conversation {
            if let Some(wf) = target_wf
                && wf.conversation.is_none()
                && wf.conversation_error.is_none()
            {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_TEST_CONVERSATION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid `conversation` fixture: workflow `{target_wf_name}` does not declare a `conversation` policy",
                        case.name
                    ),
                });
            }
            if conv.key.as_deref().is_some_and(|k| k.trim().is_empty()) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_TEST_CONVERSATION".to_string(),
                    message: format!(
                        "Test case `{}` has invalid `conversation` fixture: `conversation.key` cannot be empty",
                        case.name
                    ),
                });
            }
            for (idx, turn) in conv.turns.iter().enumerate() {
                let turn_num = idx + 1;
                if turn.input.is_none() {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "INVALID_TEST_CONVERSATION".to_string(),
                        message: format!(
                            "Test case `{}` has invalid `conversation` fixture: turn #{turn_num} is missing `input`",
                            case.name
                        ),
                    });
                }
                if turn.output.is_none() {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "INVALID_TEST_CONVERSATION".to_string(),
                        message: format!(
                            "Test case `{}` has invalid `conversation` fixture: turn #{turn_num} is missing `output`",
                            case.name
                        ),
                    });
                }
                if turn.actor.as_deref().is_some_and(|a| a.trim().is_empty()) {
                    diags.push(TestFileDiagnostic {
                        file_name: discovered.file_name.clone(),
                        severity: DiagnosticSeverity::Error,
                        code: "INVALID_TEST_CONVERSATION".to_string(),
                        message: format!(
                            "Test case `{}` has invalid `conversation` fixture: turn #{turn_num} has empty `actor`",
                            case.name
                        ),
                    });
                }
            }
        }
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
            if !is_known_tool_with_a2a(
                tool_name,
                ctx.registered_tools,
                ctx.configured_mcp_servers,
                configured_a2a_peers,
            ) {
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
            if !is_known_tool_with_a2a(
                tool_name,
                ctx.registered_tools,
                ctx.configured_mcp_servers,
                configured_a2a_peers,
            ) {
                diags.push(TestFileDiagnostic {
                    file_name: discovered.file_name.clone(),
                    severity: DiagnosticSeverity::Error,
                    code: "TEST_UNKNOWN_TOOL".to_string(),
                    message: format!(
                        "Test case `{}` references unknown tool `{tool_name}`",
                        case.name
                    ),
                });
            } else if ctx
                .approval_gated_tools
                .iter()
                .chain(ctx.side_effect_tools.iter())
                .any(|gated| {
                    crate::config::workflow::tool_pattern_matches(tool_name, gated)
                        || crate::config::workflow::tool_pattern_matches(gated, tool_name)
                })
            {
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

fn value_as_display_str(val: &Value) -> String {
    match val {
        Value::Null => "null".to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

pub(super) fn evaluate_case_expectations(
    workflow: &ParsedWorkflow,
    case: &WorkflowTestCase,
    run: &RunRecord,
    detail: &RunDetail,
    sandbox: &TestSandbox,
) -> Vec<String> {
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
                        crate::config::schema_cache::cached_validator(schema),
                    ) {
                        (Err(e), _) => Some(format!("final output is not valid JSON: {e}")),
                        (_, Err(e)) => Some(format!("invalid output_schema: {e}")),
                        (Ok(parsed), Ok(validator)) => {
                            let errs: Vec<String> = validator
                                .iter_errors(&parsed)
                                .map(|e| format!("{} ({})", e, e.instance_path()))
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

    // 5b. conversation_appended expectation
    if let Some(expected_appended) = case.expect.conversation_appended {
        let actual_appended = sandbox.root_conversation_appended();
        if actual_appended != expected_appended {
            failures.push(format!(
                "expected conversation_appended={expected_appended}, got {actual_appended}"
            ));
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

    failures
}
