pub mod files;
mod files_formats;
pub mod http;
pub mod sql;
mod sql_decode;
mod sql_drivers;

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};

static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRecord {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default)]
    pub retrieved_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_applied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Default)]
pub struct BufferedSourceRecorder {
    buf_id: u64,
    next_seq: AtomicUsize,
    records: Mutex<Vec<(String, SourceRecord)>>,
}

impl BufferedSourceRecorder {
    pub fn new() -> Self {
        Self {
            buf_id: NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed),
            next_seq: AtomicUsize::new(1),
            records: Mutex::new(Vec::new()),
        }
    }

    fn record_placeholder(&self, record: &mut SourceRecord) -> String {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let placeholder = format!("__MARKLET_SRC_{}_{}__", self.buf_id, seq);
        record.id = placeholder.clone();
        if let Ok(mut guard) = self.records.lock() {
            guard.push((placeholder.clone(), record.clone()));
        }
        placeholder
    }

    pub fn take_entries(&self) -> Vec<(String, SourceRecord)> {
        self.records
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub enum SourceScope {
    Direct(Arc<AtomicUsize>),
    Buffered(Arc<BufferedSourceRecorder>),
}

impl SourceScope {
    pub fn new_root() -> Self {
        Self::Direct(Arc::new(AtomicUsize::new(1)))
    }

    pub fn new_buffered() -> Self {
        Self::Buffered(Arc::new(BufferedSourceRecorder::new()))
    }
}

#[derive(Debug, Clone)]
pub struct RunTaskState {
    pub source_scope: SourceScope,
    pub run_timezone: String,
    pub run_now: String,
}

tokio::task_local! {
    pub static ACTIVE_RUN_STATE: RunTaskState;
    pub static ACTIVE_CALL_SOURCES: Arc<Mutex<Vec<SourceRecord>>>;
}

pub fn current_run_time() -> Option<(String, String)> {
    ACTIVE_RUN_STATE
        .try_with(|s| (s.run_timezone.clone(), s.run_now.clone()))
        .ok()
        .filter(|(tz, now)| !tz.is_empty() && !now.is_empty())
}

pub fn is_run_state_active() -> bool {
    ACTIVE_RUN_STATE.try_with(|_| ()).is_ok()
}

pub fn with_buffered_source_scope<F>(
    buf: Arc<BufferedSourceRecorder>,
    fut: F,
) -> impl std::future::Future<Output = F::Output>
where
    F: std::future::Future,
{
    let (run_timezone, run_now) = current_run_time().unwrap_or_default();
    let state = RunTaskState {
        source_scope: SourceScope::Buffered(buf),
        run_timezone,
        run_now,
    };
    ACTIVE_RUN_STATE.scope(state, Box::pin(fut))
}

pub fn emit_source(mut record: SourceRecord) -> String {
    if record.retrieved_at.trim().is_empty() {
        record.retrieved_at = jiff::Timestamp::now().to_string();
    }
    let id = match ACTIVE_RUN_STATE.try_with(|state| match &state.source_scope {
        SourceScope::Direct(counter) => {
            format!("S{}", counter.fetch_add(1, Ordering::SeqCst))
        }
        SourceScope::Buffered(buf) => buf.record_placeholder(&mut record),
    }) {
        Ok(id) => id,
        Err(_) => {
            let fallback_seq = ACTIVE_CALL_SOURCES
                .try_with(|list| list.lock().map(|g| g.len() + 1).unwrap_or(1))
                .unwrap_or(1);
            format!("S{fallback_seq}")
        }
    };
    record.id = id.clone();
    let _ = ACTIVE_CALL_SOURCES.try_with(|list| {
        if let Ok(mut guard) = list.lock() {
            guard.push(record);
        }
    });
    id
}

pub fn commit_buffered_sources(buf: &BufferedSourceRecorder) -> Vec<(String, String)> {
    let entries = buf.take_entries();
    if entries.is_empty() {
        return Vec::new();
    }
    let mut replacements = Vec::with_capacity(entries.len());
    for (placeholder, mut rec) in entries {
        let new_id = match ACTIVE_RUN_STATE.try_with(|state| match &state.source_scope {
            SourceScope::Direct(counter) => {
                format!("S{}", counter.fetch_add(1, Ordering::SeqCst))
            }
            SourceScope::Buffered(parent) => parent.record_placeholder(&mut rec),
        }) {
            Ok(id) => id,
            Err(_) => {
                format!("S{}", replacements.len() + 1)
            }
        };
        replacements.push((placeholder, new_id));
    }
    replacements
}

pub fn rewrite_source_ids_in_str(text: &str, replacements: &[(String, String)]) -> String {
    if replacements.is_empty() || !text.contains("__MARKLET_SRC_") {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (from, to) in replacements {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

pub fn rewrite_source_ids_in_value(val: &mut Value, replacements: &[(String, String)]) {
    if replacements.is_empty() {
        return;
    }
    match val {
        Value::String(s) => {
            if s.contains("__MARKLET_SRC_") {
                *s = rewrite_source_ids_in_str(s, replacements);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_source_ids_in_value(item, replacements);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                rewrite_source_ids_in_value(v, replacements);
            }
        }
        _ => {}
    }
}

pub fn redact_json_strings(val: Value, redactor: &SecretRedactor) -> Value {
    match val {
        Value::String(s) => Value::String(redactor.redact_str(&s)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| redact_json_strings(v, redactor))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_strings(v, redactor)))
                .collect(),
        ),
        other => other,
    }
}

pub fn resolve_connection_secret_str(
    raw: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("env:") {
        resolver
            .resolve_secret_ref(trimmed, redactor)
            .map_err(|e| e.to_string())
    } else {
        resolver
            .resolve_template(trimmed, redactor)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub enum ConnectionToolOp {
    HttpRequest,
    FilesList,
    FilesRead,
    FilesWrite,
}

#[derive(Debug, Clone)]
pub struct DerivedConnectionTool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub require_approval: bool,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
    pub connection: ConnectionConfig,
    pub op: ConnectionToolOp,
}

pub fn derive_connection_tools(connections: &[ConnectionConfig]) -> Vec<DerivedConnectionTool> {
    let mut out = Vec::new();
    for conn in connections {
        let timeout_ms = conn.effective_timeout_ms();
        match conn.kind {
            ConnectionKind::Http => {
                out.push(DerivedConnectionTool {
                    name: format!("{}.request", conn.name),
                    description: conn.description.clone().unwrap_or_else(|| {
                        format!("Send HTTP request through '{}' connection", conn.name)
                    }),
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "method": { "type": "string", "description": "HTTP method (default GET)" },
                            "path": { "type": "string", "description": "Path/query relative to base_url" },
                            "query": { "type": "object", "description": "Optional query parameters" },
                            "headers": {
                                "type": "object",
                                "additionalProperties": { "type": "string" }
                            },
                            "body": { "description": "Optional request body (JSON or text)" }
                        },
                        "additionalProperties": false
                    }),
                    require_approval: conn.effective_require_approval_writes(),
                    timeout_ms,
                    max_output_chars: 65_536,
                    connection: conn.clone(),
                    op: ConnectionToolOp::HttpRequest,
                });
            }
            ConnectionKind::Files => {
                out.push(DerivedConnectionTool {
                    name: format!("{}.list", conn.name),
                    description: format!("List files under '{}' connection root", conn.name),
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "Relative subdirectory (default '.')" },
                            "glob": { "type": "string", "description": "Optional relative glob filter" }
                        },
                        "additionalProperties": false
                    }),
                    require_approval: false,
                    timeout_ms,
                    max_output_chars: 65_536,
                    connection: conn.clone(),
                    op: ConnectionToolOp::FilesList,
                });
                out.push(DerivedConnectionTool {
                    name: format!("{}.read", conn.name),
                    description: format!(
                        "Read CSV, XLSX/XLS, JSON, or text file from '{}' connection",
                        conn.name
                    ),
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "Relative file path under root" },
                            "sheet": { "type": "string", "description": "Sheet name or 0-based index for spreadsheets" },
                            "max_rows": { "type": "integer", "minimum": 1, "maximum": 10000 },
                            "max_chars": { "type": "integer", "minimum": 1 }
                        },
                        "required": ["path"],
                        "additionalProperties": false
                    }),
                    require_approval: false,
                    timeout_ms,
                    max_output_chars: 131_072,
                    connection: conn.clone(),
                    op: ConnectionToolOp::FilesRead,
                });
                if conn.access == ConnectionAccess::ReadWrite {
                    out.push(DerivedConnectionTool {
                        name: format!("{}.write", conn.name),
                        description: format!("Write a file inside '{}' connection root", conn.name),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "path": { "type": "string", "description": "Relative file path under root" },
                                "content": { "type": ["string", "object", "array", "number", "boolean"] }
                            },
                            "required": ["path", "content"],
                            "additionalProperties": false
                        }),
                        require_approval: conn.effective_require_approval_writes(),
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::FilesWrite,
                    });
                }
            }
            ConnectionKind::Sql | ConnectionKind::Knowledge => {}
        }
    }
    out
}

pub async fn test_connection(
    workspace_dir: &Path,
    http_client: &reqwest::Client,
    conn: &ConnectionConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    match conn.kind {
        ConnectionKind::Http => http::test_http_connection(http_client, conn, resolver, redactor).await,
        ConnectionKind::Sql => sql::test_sql_connection(workspace_dir, conn, resolver, redactor).await,
        ConnectionKind::Files => files::test_files_connection(workspace_dir, conn, resolver, redactor),
        ConnectionKind::Knowledge => Ok(json!({
            "ok": true,
            "kind": "knowledge",
            "message": "knowledge connection configuration valid"
        })),
    }
}
