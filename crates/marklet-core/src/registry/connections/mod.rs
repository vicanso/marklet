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

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};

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

    pub fn snapshot_sources(&self) -> Vec<SourceRecord> {
        self.records
            .lock()
            .map(|g| g.iter().map(|(_, rec)| rec.clone()).collect())
            .unwrap_or_default()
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

/// Normalizes an http/https URL (stripping any `#fragment`) for same-run `web_fetch` allowlisting.
pub fn normalize_search_allowlist_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// Explicit per-`Run` (or multi-call test) `Source` numbering and `builtin.web_search` URL allowlist.
#[derive(Debug, Clone)]
pub struct RunSourceSession {
    scope: SourceScope,
    root_sources: Arc<Mutex<Vec<SourceRecord>>>,
    allowed_search_urls: Arc<Mutex<HashSet<String>>>,
    extra_sinks: Vec<Arc<Mutex<Vec<SourceRecord>>>>,
}

impl Default for RunSourceSession {
    fn default() -> Self {
        Self::new_root()
    }
}

impl RunSourceSession {
    pub fn new_root() -> Self {
        Self {
            scope: SourceScope::new_root(),
            root_sources: Arc::new(Mutex::new(Vec::new())),
            allowed_search_urls: Arc::new(Mutex::new(HashSet::new())),
            extra_sinks: Vec::new(),
        }
    }

    pub fn is_buffered(&self) -> bool {
        matches!(self.scope, SourceScope::Buffered(_))
    }

    /// Creates a fresh direct `RunSourceSession::new_root()` inheriting this session's `web_search` URL allowlist.
    pub fn new_root_inheriting_search_urls(&self) -> Self {
        let child = Self::new_root();
        child.absorb_search_urls_from(self);
        child
    }

    pub fn absorb_search_urls_from(&self, other: &RunSourceSession) {
        let urls: Vec<String> = other
            .allowed_search_urls
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default();
        if urls.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.allowed_search_urls.lock() {
            guard.extend(urls);
        }
    }

    /// Forks a direct child session sharing `scope`, `root_sources`, and `allowed_search_urls` while
    /// also capturing sources emitted/replayed by that child into an isolated sink.
    pub fn fork_direct_child(&self) -> (Self, Arc<Mutex<Vec<SourceRecord>>>) {
        let sink = Arc::new(Mutex::new(Vec::new()));
        let mut child = self.clone();
        child.extra_sinks.push(sink.clone());
        (child, sink)
    }

    /// Forks a buffered child session sharing `root_sources` and `allowed_search_urls` for concurrent branches.
    pub fn fork_buffered(&self) -> (Self, BufferedSourceCommit) {
        let recorder = Arc::new(BufferedSourceRecorder::new());
        let child = Self {
            scope: SourceScope::Buffered(recorder.clone()),
            root_sources: self.root_sources.clone(),
            allowed_search_urls: self.allowed_search_urls.clone(),
            extra_sinks: self.extra_sinks.clone(),
        };
        let commit = BufferedSourceCommit {
            parent: self.clone(),
            recorder,
        };
        (child, commit)
    }

    fn record_direct_into_sinks(&self, record: &SourceRecord) {
        if let Ok(mut guard) = self.root_sources.lock() {
            guard.push(record.clone());
        }
        for sink in &self.extra_sinks {
            if let Ok(mut guard) = sink.lock() {
                guard.push(record.clone());
            }
        }
    }

    fn assign_and_record(&self, mut record: SourceRecord) -> SourceRecord {
        if record.retrieved_at.trim().is_empty() {
            record.retrieved_at = jiff::Timestamp::now().to_string();
        }
        let (id, is_direct) = match &self.scope {
            SourceScope::Direct(counter) => (
                format!("S{}", counter.fetch_add(1, Ordering::SeqCst)),
                true,
            ),
            SourceScope::Buffered(buf) => (buf.record_placeholder(&mut record), false),
        };
        record.id = id;
        if is_direct {
            self.record_direct_into_sinks(&record);
        }
        record
    }

    pub fn emit_run_source(&self, record: SourceRecord) -> String {
        self.assign_and_record(record).id
    }

    /// Imports child `SourceRecord`s into this session (re-numbering/generating placeholders) and
    /// returns `(child_id -> new_id)` pairs alongside the newly recorded `SourceRecord`s.
    pub fn import_child_sources(
        &self,
        child_sources: &[SourceRecord],
    ) -> (Vec<(String, String)>, Vec<SourceRecord>) {
        let mut replacements = Vec::with_capacity(child_sources.len());
        let mut imported = Vec::with_capacity(child_sources.len());
        for src in child_sources {
            if src.kind == "web_search"
                && let Some(ref url) = src.url
            {
                self.record_search_url(url);
            }
            let assigned = self.assign_and_record(src.clone());
            replacements.push((src.id.clone(), assigned.id.clone()));
            imported.push(assigned);
        }
        (replacements, imported)
    }

    /// Re-registers `SourceRecord`s replayed from `Run Journal` so downstream calls & citations match IDs.
    pub fn replay_recorded_sources(&self, sources: &[SourceRecord]) {
        if sources.is_empty() {
            return;
        }
        for src in sources {
            if src.kind == "web_search"
                && let Some(ref url) = src.url
            {
                self.record_search_url(url);
            }
        }
        match &self.scope {
            SourceScope::Direct(counter) => {
                for src in sources {
                    if let Some(n) = src
                        .id
                        .strip_prefix('S')
                        .and_then(|s| s.parse::<usize>().ok())
                    {
                        counter.fetch_max(n.saturating_add(1), Ordering::SeqCst);
                    } else {
                        counter.fetch_add(1, Ordering::SeqCst);
                    }
                    self.record_direct_into_sinks(src);
                }
            }
            SourceScope::Buffered(buf) => {
                for src in sources {
                    buf.record_replayed(src.clone());
                }
            }
        }
    }

    pub fn record_search_url(&self, raw: &str) {
        let Some(norm) = normalize_search_allowlist_url(raw) else {
            return;
        };
        if let Ok(mut guard) = self.allowed_search_urls.lock() {
            guard.insert(norm);
        }
    }

    pub fn is_search_url_allowed(&self, raw: &str) -> bool {
        let Some(norm) = normalize_search_allowlist_url(raw) else {
            return false;
        };
        self.allowed_search_urls
            .lock()
            .is_ok_and(|guard| guard.contains(&norm))
    }

    pub fn recorded_sources(&self) -> Vec<SourceRecord> {
        self.root_sources
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn pending_buffered_sources(&self) -> Vec<SourceRecord> {
        match &self.scope {
            SourceScope::Direct(_) => Vec::new(),
            SourceScope::Buffered(buf) => buf.snapshot_sources(),
        }
    }
}

/// Guard committing buffered branch `SourceRecord`s into their parent `RunSourceSession` in deterministic order.
pub struct BufferedSourceCommit {
    parent: RunSourceSession,
    recorder: Arc<BufferedSourceRecorder>,
}

impl BufferedSourceCommit {
    pub fn commit(self) -> Vec<(String, String)> {
        let entries = self.recorder.take_entries();
        if entries.is_empty() {
            return Vec::new();
        }
        let mut replacements = Vec::with_capacity(entries.len());
        for (placeholder, mut rec) in entries {
            let new_id = match &self.parent.scope {
                SourceScope::Direct(counter) => {
                    let assigned = format!("S{}", counter.fetch_add(1, Ordering::SeqCst));
                    rec.id = assigned.clone();
                    self.parent.record_direct_into_sinks(&rec);
                    assigned
                }
                SourceScope::Buffered(parent_buf) => parent_buf.record_placeholder(&mut rec),
            };
            replacements.push((placeholder, new_id));
        }
        replacements
    }
}

/// Per-tool-call collector owning local `sources` and `connection_calls` and optionally bridging
/// into a shared `RunSourceSession`.
#[derive(Debug, Default)]
pub struct ToolCallCollector {
    source_session: Option<RunSourceSession>,
    local_next_seq: AtomicUsize,
    call_sources: Mutex<Vec<SourceRecord>>,
    connection_calls: Mutex<Vec<ConnectionCallRecord>>,
}

impl ToolCallCollector {
    pub fn new(source_session: Option<RunSourceSession>) -> Self {
        Self {
            source_session,
            local_next_seq: AtomicUsize::new(1),
            call_sources: Mutex::new(Vec::new()),
            connection_calls: Mutex::new(Vec::new()),
        }
    }

    pub fn standalone() -> Self {
        Self::new(None)
    }

    pub fn emit_source(&self, mut record: SourceRecord) -> String {
        if record.retrieved_at.trim().is_empty() {
            record.retrieved_at = jiff::Timestamp::now().to_string();
        }
        let assigned = if let Some(session) = &self.source_session {
            session.assign_and_record(record)
        } else {
            let seq = self.local_next_seq.fetch_add(1, Ordering::SeqCst);
            record.id = format!("S{seq}");
            record
        };
        let id = assigned.id.clone();
        if let Ok(mut guard) = self.call_sources.lock() {
            guard.push(assigned);
        }
        id
    }

    pub fn record_connection_call(&self, call: ConnectionCallRecord) {
        if let Ok(mut guard) = self.connection_calls.lock() {
            guard.push(call);
        }
    }

    pub fn record_search_url(&self, raw: &str) {
        if let Some(session) = &self.source_session {
            session.record_search_url(raw);
        }
    }

    pub fn is_search_url_allowed(&self, raw: &str) -> bool {
        self.source_session
            .as_ref()
            .is_some_and(|session| session.is_search_url_allowed(raw))
    }

    pub fn sources_snapshot(&self) -> Vec<SourceRecord> {
        self.call_sources
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn connection_calls_snapshot(&self) -> Vec<ConnectionCallRecord> {
        self.connection_calls
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn take_parts(&self) -> (Vec<SourceRecord>, Vec<ConnectionCallRecord>) {
        let sources = self
            .call_sources
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        let calls = self
            .connection_calls
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        (sources, calls)
    }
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

/// Rewrites child `S<n>` source IDs (`[S1]`, JSON `"S1"`, escaped `\"S1\"`, or exact `"S1"`) in a
/// single pass so `S1` never collides with `S10` or prose words.
pub fn rewrite_child_source_ids_in_str(text: &str, replacements: &[(String, String)]) -> String {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    if replacements.is_empty() || !text.contains('S') {
        return text.to_string();
    }
    let map: HashMap<&str, &str> = replacements
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    if let Some(&mapped) = map.get(text) {
        return mapped.to_string();
    }

    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"\[(?P<b_id>S\d+)\]|(?P<q_open>\\?)"(?P<q_id>S\d+)(?P<q_close>\\?)""#)
            .expect("valid child source id regex")
    });
    re.replace_all(text, |caps: &regex::Captures<'_>| {
        if let Some(id_m) = caps.name("b_id")
            && let Some(&mapped) = map.get(id_m.as_str())
        {
            return format!("[{mapped}]");
        }
        if let Some(id_m) = caps.name("q_id")
            && let (Some(qo), Some(qc)) = (caps.name("q_open"), caps.name("q_close"))
            && qo.as_str() == qc.as_str()
            && let Some(&mapped) = map.get(id_m.as_str())
        {
            return format!("{}\"{mapped}\"{}", qo.as_str(), qc.as_str());
        }
        caps.get(0).map_or("", |m| m.as_str()).to_string()
    })
    .into_owned()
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
