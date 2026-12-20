pub mod files;
mod files_formats;
pub mod http;
pub mod knowledge;
pub mod sql;
pub mod sql_adhoc;
mod sql_adhoc_ast;
mod sql_adhoc_cols;
mod sql_adhoc_expr;
mod sql_adhoc_tables;
mod sql_introspect;
mod sql_decode;
mod sql_drivers;

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::actors::Actor;
use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::engine::events::RunOrigin;

static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionCallRecord {
    pub connection: String,
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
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

    pub fn record_replayed(&self, record: SourceRecord) {
        let placeholder = record.id.clone();
        if let Ok(mut guard) = self.records.lock() {
            guard.push((placeholder, record));
        }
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

impl Default for SourceScope {
    fn default() -> Self {
        Self::new_root()
    }
}

impl SourceScope {
    pub fn new_root() -> Self {
        Self::Direct(Arc::new(AtomicUsize::new(1)))
    }

    pub fn new_buffered() -> Self {
        Self::Buffered(Arc::new(BufferedSourceRecorder::new()))
    }
}

#[derive(Debug, Clone, Default)]
pub struct RunTaskState {
    pub source_scope: SourceScope,
    pub run_sources: Option<Arc<Mutex<Vec<SourceRecord>>>>,
    pub allowed_search_urls: Option<Arc<Mutex<HashSet<String>>>>,
    pub run_timezone: String,
    pub run_now: String,
    pub run_id: String,
    pub workspace_id: String,
    pub workflow_name: String,
    pub origin: Option<RunOrigin>,
    pub actor: Option<Actor>,
    pub conversation: Option<crate::engine::conversation::ConversationContext>,
    pub test_mode: bool,
    pub deferred_trace_steps: Option<Arc<Mutex<Vec<crate::engine::events::StepExecutionRecord>>>>,
}

tokio::task_local! {
    pub static ACTIVE_RUN_STATE: RunTaskState;
    pub static ACTIVE_RUN_STORE: Arc<crate::store::turso::TursoStore>;
    pub static ACTIVE_CALL_SOURCES: Arc<Mutex<Vec<SourceRecord>>>;
    pub static ACTIVE_CONNECTION_CALLS: Arc<Mutex<Vec<ConnectionCallRecord>>>;
    pub static ACTIVE_STEP_EXEC_META: StepExecMeta;
    pub static ACTIVE_A2A_TASK_ID: Option<String>;
}

pub fn current_run_store() -> Option<Arc<crate::store::turso::TursoStore>> {
    ACTIVE_RUN_STORE.try_with(Clone::clone).ok()
}

pub fn current_a2a_task_id() -> Option<String> {
    ACTIVE_A2A_TASK_ID
        .try_with(|v| v.clone())
        .ok()
        .flatten()
}

pub fn current_step_timeout_ms() -> Option<u64> {
    ACTIVE_STEP_EXEC_META
        .try_with(|m| m.step_timeout_ms)
        .ok()
        .flatten()
}

#[derive(Debug, Clone, Default)]
pub struct StepExecMeta {
    pub trace_id: String,
    pub session_id: String,
    pub step_id: String,
    pub attempt: u32,
    pub cancel_token: Option<tokio_util::sync::CancellationToken>,
    pub events_tx: Option<tokio::sync::broadcast::Sender<crate::engine::events::RunEvent>>,
    pub step_timeout_ms: Option<u64>,
}

pub fn current_step_exec_meta() -> Option<StepExecMeta> {
    ACTIVE_STEP_EXEC_META.try_with(Clone::clone).ok()
}

pub fn current_run_time() -> Option<(String, String)> {
    ACTIVE_RUN_STATE
        .try_with(|s| (s.run_timezone.clone(), s.run_now.clone()))
        .ok()
        .filter(|(tz, now)| !tz.is_empty() && !now.is_empty())
}

pub fn current_run_state() -> Option<RunTaskState> {
    ACTIVE_RUN_STATE.try_with(Clone::clone).ok()
}

/// Normalizes an http/https URL (stripping any `#fragment`) for same-run `web_fetch` allowlisting.
pub fn normalize_search_allowlist_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// Records a `builtin.web_search` result URL into the active run's exact-URL allowlist.
pub fn record_run_search_url(raw: &str) {
    let Some(norm) = normalize_search_allowlist_url(raw) else {
        return;
    };
    let _ = ACTIVE_RUN_STATE.try_with(|state| {
        if let Some(urls) = &state.allowed_search_urls
            && let Ok(mut guard) = urls.lock()
        {
            guard.insert(norm);
        }
    });
}

/// Returns `true` iff `raw` matches an exact URL returned earlier by `builtin.web_search` in this run.
pub fn is_run_search_url_allowed(raw: &str) -> bool {
    let Some(norm) = normalize_search_allowlist_url(raw) else {
        return false;
    };
    ACTIVE_RUN_STATE
        .try_with(|state| {
            state
                .allowed_search_urls
                .as_ref()
                .and_then(|urls| urls.lock().ok())
                .is_some_and(|guard| guard.contains(&norm))
        })
        .unwrap_or(false)
}

pub fn current_call_sources_handle() -> Option<Arc<Mutex<Vec<SourceRecord>>>> {
    ACTIVE_CALL_SOURCES.try_with(Clone::clone).ok()
}

pub fn current_connection_calls_handle() -> Option<Arc<Mutex<Vec<ConnectionCallRecord>>>> {
    ACTIVE_CONNECTION_CALLS.try_with(Clone::clone).ok()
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
    let mut state = current_run_state().unwrap_or_default();
    state.source_scope = SourceScope::Buffered(buf);
    ACTIVE_RUN_STATE.scope(state, Box::pin(fut))
}

pub fn emit_connection_call_with_handle(
    handle: Option<&Arc<Mutex<Vec<ConnectionCallRecord>>>>,
    record: ConnectionCallRecord,
) {
    if let Some(list) = handle {
        if let Ok(mut guard) = list.lock() {
            guard.push(record);
        }
        return;
    }
    let _ = ACTIVE_CONNECTION_CALLS.try_with(|list| {
        if let Ok(mut guard) = list.lock() {
            guard.push(record);
        }
    });
}

pub fn emit_source_with_state(
    mut record: SourceRecord,
    run_state: Option<&RunTaskState>,
    call_sources: Option<&Arc<Mutex<Vec<SourceRecord>>>>,
) -> String {
    if record.retrieved_at.trim().is_empty() {
        record.retrieved_at = jiff::Timestamp::now().to_string();
    }
    let (id, record_root_source) = match run_state {
        Some(state) => match &state.source_scope {
            SourceScope::Direct(counter) => (
                format!("S{}", counter.fetch_add(1, Ordering::SeqCst)),
                true,
            ),
            SourceScope::Buffered(buf) => (buf.record_placeholder(&mut record), false),
        },
        None => {
            let fallback_seq = call_sources
                .and_then(|list| list.lock().map(|g| g.len() + 1).ok())
                .unwrap_or(1);
            (format!("S{fallback_seq}"), false)
        }
    };
    record.id = id.clone();
    if record_root_source
        && let Some(state) = run_state
        && let Some(root_list) = &state.run_sources
        && let Ok(mut guard) = root_list.lock()
    {
        guard.push(record.clone());
    }
    if let Some(list) = call_sources
        && let Ok(mut guard) = list.lock()
    {
        guard.push(record);
    }
    id
}

pub fn emit_source(record: SourceRecord) -> String {
    let state = current_run_state();
    let sources = current_call_sources_handle();
    emit_source_with_state(record, state.as_ref(), sources.as_ref())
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
                let assigned = format!("S{}", counter.fetch_add(1, Ordering::SeqCst));
                rec.id = assigned.clone();
                if let Some(root_list) = &state.run_sources
                    && let Ok(mut guard) = root_list.lock()
                {
                    guard.push(rec.clone());
                }
                assigned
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
    redactor.redact_json_strings(val)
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
    FilesAppend,
    FilesMove,
    FilesDelete,
    SqlDescribe,
    SqlQuery,
    KnowledgeSearch,
    KnowledgeUpsert,
    KnowledgeDelete,
}

#[derive(Debug, Clone)]
pub struct DerivedConnectionTool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub require_approval: bool,
    pub side_effect: bool,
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
                    side_effect: false,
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
                    side_effect: false,
                    timeout_ms,
                    max_output_chars: 65_536,
                    connection: conn.clone(),
                    op: ConnectionToolOp::FilesList,
                });
                out.push(DerivedConnectionTool {
                    name: format!("{}.read", conn.name),
                    description: format!(
                        "Read CSV, XLSX/XLS, PDF, JSON, or text file from '{}' connection",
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
                    side_effect: false,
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
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::FilesWrite,
                    });
                    out.push(DerivedConnectionTool {
                        name: format!("{}.append", conn.name),
                        description: format!(
                            "Append content to a file inside '{}' connection root (creates file if missing)",
                            conn.name
                        ),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "path": { "type": "string", "description": "Relative file path under root" },
                                "content": { "type": ["string", "object", "array", "number", "boolean"] },
                                "ensure_newline": { "type": "boolean", "description": "Prepend newline when appending to non-empty file without trailing newline (default true)" }
                            },
                            "required": ["path", "content"],
                            "additionalProperties": false
                        }),
                        require_approval: conn.effective_require_approval_writes(),
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::FilesAppend,
                    });
                    out.push(DerivedConnectionTool {
                        name: format!("{}.move", conn.name),
                        description: format!(
                            "Move or rename a file inside '{}' connection root",
                            conn.name
                        ),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "from": { "type": "string", "description": "Existing relative source file path" },
                                "to": { "type": "string", "description": "Target relative destination file path" },
                                "overwrite": { "type": "boolean", "description": "Replace existing destination file (default false)" }
                            },
                            "required": ["from", "to"],
                            "additionalProperties": false
                        }),
                        require_approval: conn.effective_require_approval_writes(),
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::FilesMove,
                    });
                    out.push(DerivedConnectionTool {
                        name: format!("{}.delete", conn.name),
                        description: format!("Delete a file inside '{}' connection root", conn.name),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "path": { "type": "string", "description": "Relative file path under root" }
                            },
                            "required": ["path"],
                            "additionalProperties": false
                        }),
                        require_approval: conn.effective_require_approval_delete(),
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::FilesDelete,
                    });
                }
            }
            ConnectionKind::Sql => {
                if conn.is_adhoc_enabled() {
                    out.push(DerivedConnectionTool {
                        name: format!("{}.describe", conn.name),
                        description: format!(
                            "Inspect allowlisted SQL schema metadata (no row data) for '{}' connection",
                            conn.name
                        ),
                        parameters: sql_adhoc::describe_input_schema(),
                        require_approval: false,
                        side_effect: false,
                        timeout_ms,
                        max_output_chars: 65_536,
                        connection: conn.clone(),
                        op: ConnectionToolOp::SqlDescribe,
                    });
                    out.push(DerivedConnectionTool {
                        name: format!("{}.query", conn.name),
                        description: format!(
                            "Execute a guarded read-only SELECT SQL query on '{}' connection",
                            conn.name
                        ),
                        parameters: sql_adhoc::query_input_schema(),
                        require_approval: false,
                        side_effect: false,
                        timeout_ms,
                        max_output_chars: 131_072,
                        connection: conn.clone(),
                        op: ConnectionToolOp::SqlQuery,
                    });
                }
            }
            ConnectionKind::Knowledge => {
                out.push(DerivedConnectionTool {
                    name: format!("{}.search", conn.name),
                    description: format!(
                        "Search indexed knowledge documents in '{}' using hybrid BM25 + vector retrieval",
                        conn.name
                    ),
                    parameters: knowledge::search_input_schema(),
                    require_approval: false,
                    side_effect: false,
                    timeout_ms,
                    max_output_chars: 65_536,
                    connection: conn.clone(),
                    op: ConnectionToolOp::KnowledgeSearch,
                });
                if conn.access == ConnectionAccess::ReadWrite {
                    out.push(DerivedConnectionTool {
                        name: format!("{}.upsert", conn.name),
                        description: format!(
                            "Create or update a Markdown knowledge document in '{}'",
                            conn.name
                        ),
                        parameters: knowledge::upsert_input_schema(),
                        require_approval: conn.effective_require_approval_writes(),
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::KnowledgeUpsert,
                    });
                    out.push(DerivedConnectionTool {
                        name: format!("{}.delete", conn.name),
                        description: format!(
                            "Delete an ingested knowledge document from '{}'",
                            conn.name
                        ),
                        parameters: knowledge::delete_input_schema(),
                        require_approval: conn.effective_require_approval_writes(),
                        side_effect: true,
                        timeout_ms,
                        max_output_chars: 16_384,
                        connection: conn.clone(),
                        op: ConnectionToolOp::KnowledgeDelete,
                    });
                }
            }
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
    let empty_models = std::collections::BTreeMap::new();
    test_connection_with_models(
        workspace_dir,
        http_client,
        conn,
        &empty_models,
        resolver,
        redactor,
    )
    .await
}

pub async fn test_connection_with_models(
    workspace_dir: &Path,
    http_client: &reqwest::Client,
    conn: &ConnectionConfig,
    models: &std::collections::BTreeMap<String, crate::config::models::ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    match conn.kind {
        ConnectionKind::Http => http::test_http_connection(http_client, conn, resolver, redactor).await,
        ConnectionKind::Sql => sql::test_sql_connection(workspace_dir, conn, resolver, redactor).await,
        ConnectionKind::Files => files::test_files_connection(workspace_dir, conn, resolver, redactor),
        ConnectionKind::Knowledge => {
            knowledge::test_knowledge_connection(workspace_dir, conn, models, resolver, redactor)
                .await
        }
    }
}
