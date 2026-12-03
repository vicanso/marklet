use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use chrono::Local;
use serde::Serialize;

use crate::config::secrets::SecretRedactor;
use crate::engine::events::{BranchDecision, StepExecutionRecord, ToolCallTrace};
use crate::llm::TokenUsage;

#[derive(Debug, Serialize)]
pub struct JsonlTraceEntry<'a> {
    pub timestamp: String,
    pub trace_id: &'a str,
    pub session_id: &'a str,
    pub workflow: &'a str,
    pub step_id: &'a str,
    pub step_type: &'a str,
    pub input_summary: String,
    pub tool_calls: Vec<ToolCallTrace>,
    pub branch_decision: Option<&'a BranchDecision>,
    pub token_usage: &'a TokenUsage,
    pub latency_ms: u64,
    pub status: &'a str,
    pub error: Option<String>,
}

pub fn append_step_trace(
    workspace_dir: &Path,
    workflow_name: &str,
    session_id: &str,
    step: &StepExecutionRecord,
    redactor: &SecretRedactor,
) -> std::io::Result<()> {
    let logs_dir = workspace_dir.join("logs");
    std::fs::create_dir_all(&logs_dir)?;
    let date_str = Local::now().format("%Y-%m-%d").to_string();
    let file_path = logs_dir.join(format!("traces-{date_str}.jsonl"));

    let redacted_calls = step
        .tool_calls
        .iter()
        .map(|tc| ToolCallTrace {
            call_id: tc.call_id.clone(),
            tool_name: tc.tool_name.clone(),
            arguments: redactor.redact_json(&tc.arguments),
            original_args: tc.original_args.as_ref().map(|v| redactor.redact_json(v)),
            edited: tc.edited,
            output_summary: redactor.redact_str(&tc.output_summary),
            status: tc.status.clone(),
            latency_ms: tc.latency_ms,
            require_approval: tc.require_approval,
            child_trace_id: tc.child_trace_id.clone(),
            sources: tc
                .sources
                .iter()
                .map(|s| {
                    let mut cloned = s.clone();
                    cloned.url = cloned.url.map(|u| redactor.redact_str(&u));
                    cloned.query = cloned.query.map(|q| redactor.redact_str(&q));
                    cloned.label = cloned.label.map(|l| redactor.redact_str(&l));
                    cloned.excerpt = cloned.excerpt.map(|e| redactor.redact_str(&e));
                    cloned
                })
                .collect(),
        })
        .collect();

    let entry = JsonlTraceEntry {
        timestamp: Local::now().to_rfc3339(),
        trace_id: &step.trace_id,
        session_id,
        workflow: workflow_name,
        step_id: &step.step_id,
        step_type: &step.step_type,
        input_summary: redactor.redact_str(&step.input_summary),
        tool_calls: redacted_calls,
        branch_decision: step.branch_decision.as_ref(),
        token_usage: &step.token_usage,
        latency_ms: step.latency_ms,
        status: step.status.as_str(),
        error: step.error.as_deref().map(|e| redactor.redact_str(e)),
    };

    let line = serde_json::to_string(&entry)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file_path)?;
    writeln!(f, "{line}")?;
    Ok(())
}
