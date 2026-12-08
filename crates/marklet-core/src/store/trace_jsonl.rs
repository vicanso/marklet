use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use chrono::{Duration, Local, NaiveDate};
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
    append_step_traces(
        workspace_dir,
        workflow_name,
        session_id,
        std::slice::from_ref(step),
        redactor,
    )
}

/// Appends multiple step execution records to the daily JSONL trace file in a single buffered write.
pub fn append_step_traces(
    workspace_dir: &Path,
    workflow_name: &str,
    session_id: &str,
    steps: &[StepExecutionRecord],
    redactor: &SecretRedactor,
) -> std::io::Result<()> {
    if steps.is_empty() {
        return Ok(());
    }
    let logs_dir = workspace_dir.join("logs");
    std::fs::create_dir_all(&logs_dir)?;
    let now = Local::now();
    let date_str = now.format("%Y-%m-%d").to_string();
    let timestamp = now.to_rfc3339();
    let file_path = logs_dir.join(format!("traces-{date_str}.jsonl"));

    let f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file_path)?;
    let mut writer = BufWriter::new(f);

    for step in steps {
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
            timestamp: timestamp.clone(),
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
        writeln!(writer, "{line}")?;
    }
    writer.flush()?;
    Ok(())
}

/// Offloads JSONL step trace serialization and file append onto Tokio's blocking thread pool.
pub async fn append_step_traces_async(
    workspace_dir: PathBuf,
    workflow_name: String,
    session_id: String,
    steps: Vec<StepExecutionRecord>,
    redactor: SecretRedactor,
) -> std::io::Result<()> {
    if steps.is_empty() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        append_step_traces(&workspace_dir, &workflow_name, &session_id, &steps, &redactor)
    })
    .await
    .map_err(|e| std::io::Error::other(e.to_string()))?
}

fn parse_trace_log_date(file_name: &str) -> Option<NaiveDate> {
    let rest = file_name.strip_prefix("traces-")?;
    let date_part = rest.strip_suffix(".jsonl")?;
    if date_part.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()
}

/// Counts `traces-*.jsonl` files and sums their byte size inside `workspace_dir/logs`.
pub fn workspace_trace_logs_usage(workspace_dir: &Path) -> (usize, u64) {
    let logs_dir = workspace_dir.join("logs");
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return (0, 0);
    };
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if parse_trace_log_date(name_str).is_none() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    (files, bytes)
}

/// Deletes `traces-YYYY-MM-DD.jsonl` files older than `keep_days` (`0` keeps forever).
pub fn prune_workspace_trace_logs(workspace_dir: &Path, keep_days: u32) -> (usize, u64) {
    if keep_days == 0 {
        return (0, 0);
    }
    let logs_dir = workspace_dir.join("logs");
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return (0, 0);
    };
    let cutoff = Local::now().date_naive() - Duration::days(i64::from(keep_days.saturating_sub(1)));
    let mut deleted = 0usize;
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(file_date) = parse_trace_log_date(name_str) else {
            continue;
        };
        if file_date >= cutoff {
            continue;
        }
        let path = entry.path();
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if std::fs::remove_file(&path).is_ok() {
            deleted += 1;
            freed = freed.saturating_add(size);
        }
    }
    (deleted, freed)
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

    #[test]
    fn prune_workspace_trace_logs_and_usage_keeps_recent_days() {
        let dir = tempfile::TempDir::new().unwrap();
        let logs_dir = dir.path().join("logs");
        std::fs::create_dir_all(&logs_dir).unwrap();

        let today = chrono::Utc::now().date_naive();
        let d2 = today - chrono::Duration::days(2);
        let d10 = today - chrono::Duration::days(10);

        let f_today = logs_dir.join(format!("traces-{}.jsonl", today.format("%Y-%m-%d")));
        let f_2d = logs_dir.join(format!("traces-{}.jsonl", d2.format("%Y-%m-%d")));
        let f_10d = logs_dir.join(format!("traces-{}.jsonl", d10.format("%Y-%m-%d")));
        let f_other = logs_dir.join("notes.txt");

        std::fs::write(&f_today, b"{\"today\":true}\n").unwrap();
        std::fs::write(&f_2d, b"{\"recent\":true}\n").unwrap();
        std::fs::write(&f_10d, b"{\"expired\":true}\n").unwrap();
        std::fs::write(&f_other, b"keep unrelated file").unwrap();

        let expected_old_bytes = std::fs::metadata(&f_10d).unwrap().len();
        let expected_kept_bytes =
            std::fs::metadata(&f_today).unwrap().len() + std::fs::metadata(&f_2d).unwrap().len();

        let (count, total_bytes) = workspace_trace_logs_usage(dir.path());
        assert_eq!(count, 3);
        assert_eq!(total_bytes, expected_kept_bytes + expected_old_bytes);

        // 0 means keep forever
        assert_eq!(prune_workspace_trace_logs(dir.path(), 0), (0, 0));

        // 7-day retention removes only the 10-day-old traces file
        let (removed_files, removed_bytes) = prune_workspace_trace_logs(dir.path(), 7);
        assert_eq!(removed_files, 1);
        assert_eq!(removed_bytes, expected_old_bytes);
        assert!(f_today.exists());
        assert!(f_2d.exists());
        assert!(!f_10d.exists());
        assert!(f_other.exists());

        let (after_count, after_bytes) = workspace_trace_logs_usage(dir.path());
        assert_eq!(after_count, 2);
        assert_eq!(after_bytes, expected_kept_bytes);
    }
}
