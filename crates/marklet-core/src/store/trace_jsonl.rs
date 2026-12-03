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
                    cloned.connection = cloned.connection.map(|c| redactor.redact_str(&c));
                    cloned.statement = cloned.statement.map(|st| redactor.redact_str(&st));
                    cloned.params = cloned.params.map(|p| redactor.redact_json(&p));
                    cloned.url = cloned.url.map(|u| redactor.redact_str(&u));
                    cloned.path = cloned.path.map(|p| redactor.redact_str(&p));
                    cloned.sheet = cloned.sheet.map(|sh| redactor.redact_str(&sh));
                    cloned.title = cloned.title.map(|t| redactor.redact_str(&t));
                    cloned.doc_id = cloned.doc_id.map(|d| redactor.redact_str(&d));
                    cloned.chunk_id = cloned.chunk_id.map(|c| redactor.redact_str(&c));
                    cloned.snippet = cloned.snippet.map(|sn| redactor.redact_str(&sn));
                    cloned.updated_at = cloned.updated_at.map(|u| redactor.redact_str(&u));
                    cloned
                })
                .collect(),
            executed_sql: tc.executed_sql.as_deref().map(|s| redactor.redact_str(s)),
            limit_applied: tc.limit_applied,
            row_count: tc.row_count,
            result_preview: tc
                .result_preview
                .as_ref()
                .map(|v| redactor.redact_json(v)),
            retrieval_empty: None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::events::{RunStatus, StepExecutionRecord};
    use crate::registry::connections::SourceRecord;
    use serde_json::{json, Value};

    #[test]
    fn append_step_trace_redacts_source_record_fields() {
        let dir = tempfile::TempDir::new().unwrap();
        let redactor = SecretRedactor::new();
        redactor.register("super-secret-val");

        let step = StepExecutionRecord {
            id: 1,
            trace_id: "trc_1".to_string(),
            step_index: 0,
            step_id: "fetch".to_string(),
            step_type: "tool".to_string(),
            status: RunStatus::Completed,
            model: None,
            input_summary: "ok".to_string(),
            output_text: "ok".to_string(),
            output_json: None,
            citations: Vec::new(),
            tool_calls: vec![ToolCallTrace {
                call_id: "c1".to_string(),
                tool_name: "db_q".to_string(),
                arguments: json!({}),
                original_args: None,
                edited: false,
                output_summary: "ok".to_string(),
                status: "ok".to_string(),
                latency_ms: 1,
                require_approval: false,
                child_trace_id: None,
                sources: vec![SourceRecord {
                    id: "S1".to_string(),
                    kind: "sql".to_string(),
                    connection: Some("db".to_string()),
                    retrieved_at: "2026-01-01T00:00:00Z".to_string(),
                    statement: Some("SELECT * FROM t WHERE k = 'super-secret-val'".to_string()),
                    params: Some(json!({ "tok": "super-secret-val" })),
                    row_count: Some(1),
                    truncated: Some(false),
                    limit_applied: Some(false),
                    method: Some("GET".to_string()),
                    url: Some("https://api.example.com?token=super-secret-val".to_string()),
                    status: Some(200),
                    path: Some("dir/super-secret-val.csv".to_string()),
                    sheet: Some("sheet-super-secret-val".to_string()),
                    title: Some("Title super-secret-val".to_string()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 1,
            error: None,
            started_at: "2026-01-01T00:00:00Z".to_string(),
            finished_at: Some("2026-01-01T00:00:00Z".to_string()),
            parallel_group: None,
        };

        append_step_trace(dir.path(), "wf", "sess", &step, &redactor).unwrap();
        let log_file = std::fs::read_dir(dir.path().join("logs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let raw = std::fs::read_to_string(log_file).unwrap();
        assert!(!raw.contains("super-secret-val"), "{raw}");
        let entry: Value = serde_json::from_str(raw.trim()).unwrap();
        let src = &entry["tool_calls"][0]["sources"][0];
        assert!(src["statement"].as_str().unwrap().contains("[REDACTED]"));
        assert_eq!(src["params"]["tok"], "[REDACTED]");
        assert!(src["url"].as_str().unwrap().contains("[REDACTED]"));
        assert!(src["path"].as_str().unwrap().contains("[REDACTED]"));
        assert!(src["sheet"].as_str().unwrap().contains("[REDACTED]"));
        assert!(src["title"].as_str().unwrap().contains("[REDACTED]"));
    }
}
