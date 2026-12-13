use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use reqwest::Url;

use super::connections::{
    resolve_workspace_or_tilde_path, AdhocColumnsConfig, ConnectionAccess, ConnectionConfig,
    ConnectionConfigDiagnostic, ConnectionKind, ConnectionsYamlFile, SqlDriver, MAX_SQL_MAX_ROWS,
    MIN_TIMEOUT_MS,
};
use super::models::{ModelConfig, ModelKind};
use super::workflow::DiagnosticSeverity;

pub const MIN_KNOWLEDGE_CHUNK_CHARS: usize = 200;
pub const MAX_KNOWLEDGE_CHUNK_CHARS: usize = 8000;

pub fn is_valid_connection_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 48
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

pub fn has_secret_reference(raw: &str) -> bool {
    let t = raw.trim();
    t.starts_with("env:") || t.contains("${")
}

pub fn has_parent_escape(raw_rel: &str) -> bool {
    let mut depth: isize = 0;
    for comp in Path::new(raw_rel).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(_) => depth += 1,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSqliteTarget {
    Memory,
    File(PathBuf),
}

pub fn expand_tilde_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map_err(|_| {
                "cannot expand '~' path: HOME environment variable is not set".to_string()
            })?;
        let home_trimmed = home.trim();
        if home_trimmed.is_empty() {
            return Err("cannot expand '~' path: HOME environment variable is empty".to_string());
        }
        if trimmed == "~" {
            return Ok(PathBuf::from(home_trimmed));
        }
        let rest = &trimmed[2..];
        if has_parent_escape(rest) {
            return Err(format!("tilde path '{raw}' escapes via '..'"));
        }
        return Ok(PathBuf::from(home_trimmed).join(rest));
    }
    if trimmed.starts_with('~') {
        return Err(format!(
            "unsupported '~user' path '{raw}'; use '~/...' or an explicit path"
        ));
    }
    Ok(PathBuf::from(trimmed))
}

pub fn resolve_sqlite_target(
    workspace_dir: &Path,
    raw_url: &str,
) -> Result<ResolvedSqliteTarget, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("empty sqlite url".to_string());
    }
    let clean = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    if matches!(
        clean,
        ":memory:" | "sqlite::memory:" | "sqlite://:memory:" | "file::memory:"
    ) {
        return Ok(ResolvedSqliteTarget::Memory);
    }
    let rest = if let Some(after) = clean
        .strip_prefix("sqlite://")
        .or_else(|| clean.strip_prefix("sqlite:"))
        .or_else(|| clean.strip_prefix("file://"))
        .or_else(|| clean.strip_prefix("file:"))
    {
        if after.is_empty() {
            return Err("sqlite connection url is missing a database path".to_string());
        }
        if after == ":memory:" {
            return Ok(ResolvedSqliteTarget::Memory);
        }
        after
    } else {
        if clean.contains("://") {
            return Err(format!(
                "sqlite connection url uses unsupported scheme (got '{raw_url}')"
            ));
        }
        if let Some((prefix, _)) = clean.split_once(':') {
            let is_win_drive = prefix.len() == 1 && prefix.chars().all(|c| c.is_ascii_alphabetic());
            if !is_win_drive && !prefix.contains(['/', '\\', '.']) {
                return Err(format!(
                    "sqlite connection url uses unsupported scheme '{prefix}:' (got '{raw_url}')"
                ));
            }
        }
        clean
    };
    let path = Path::new(rest);
    if path.is_absolute() {
        return Ok(ResolvedSqliteTarget::File(path.to_path_buf()));
    }
    if has_parent_escape(rest) {
        return Err(format!("sqlite relative path '{rest}' escapes workspace root via '..'"));
    }
    Ok(ResolvedSqliteTarget::File(workspace_dir.join(path)))
}

fn push_diag(
    conn: &ConnectionConfig,
    severity: DiagnosticSeverity,
    code: &str,
    message: impl Into<String>,
    diags: &mut Vec<ConnectionConfigDiagnostic>,
) {
    diags.push(ConnectionConfigDiagnostic {
        connection_name: conn.name.clone(),
        severity,
        code: code.to_string(),
        message: message.into(),
        source_file: conn.source_file.clone(),
    });
}

pub fn validate_connections_diagnostics(
    file: &ConnectionsYamlFile,
    workspace_dir: &Path,
    mcp_server_names: &BTreeSet<String>,
) -> Vec<ConnectionConfigDiagnostic> {
    validate_connections_diagnostics_with_models(file, workspace_dir, mcp_server_names, None)
}

pub fn validate_connections_diagnostics_with_models(
    file: &ConnectionsYamlFile,
    workspace_dir: &Path,
    mcp_server_names: &BTreeSet<String>,
    models: Option<&BTreeMap<String, ModelConfig>>,
) -> Vec<ConnectionConfigDiagnostic> {
    let mut diags = Vec::new();
    let mut seen = BTreeSet::new();
    for conn in &file.connections {
        if !is_valid_connection_name(&conn.name) {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!(
                    "connection name '{}' must match ^[a-z][a-z0-9_]{{0,47}}$",
                    conn.name
                ),
                &mut diags,
            );
        }
        if !conn.name.is_empty() && !seen.insert(conn.name.clone()) {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "DUPLICATE_CONNECTION_NAME",
                format!("duplicate connection name '{}'", conn.name),
                &mut diags,
            );
        }
        if conn.name == "builtin" || mcp_server_names.contains(&conn.name) {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "NAMESPACE_COLLISION",
                format!(
                    "connection name '{}' collides with built-in namespace or MCP server",
                    conn.name
                ),
                &mut diags,
            );
        }
        if conn.access == ConnectionAccess::ReadWrite && conn.require_approval_writes == Some(false) {
            push_diag(
                conn,
                DiagnosticSeverity::Warning,
                "WRITE_CONNECTION_WITHOUT_APPROVAL",
                format!(
                    "connection '{}' sets access: read_write with require_approval_writes: false",
                    conn.name
                ),
                &mut diags,
            );
        }
        validate_kind_specific_fields(conn, workspace_dir, models, &mut diags);
    }
    diags
}

fn validate_kind_specific_fields(
    conn: &ConnectionConfig,
    workspace_dir: &Path,
    models: Option<&BTreeMap<String, ModelConfig>>,
    diags: &mut Vec<ConnectionConfigDiagnostic>,
) {
    if let Some(ms) = conn.timeout_ms
        && ms < MIN_TIMEOUT_MS
    {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            format!("timeout_ms must be >= {MIN_TIMEOUT_MS} (got {ms})"),
            diags,
        );
    }
    if conn.kind != ConnectionKind::Sql && conn.adhoc.as_ref().is_some_and(|a| a.enabled) {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "adhoc SQL queries can only be enabled on 'sql' connections",
            diags,
        );
    }
    if conn.kind != ConnectionKind::Files && conn.allow_unapproved_delete.is_some() {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "allow_unapproved_delete is only supported on 'files' connections",
            diags,
        );
    }
    match conn.kind {
        ConnectionKind::Http => validate_http_fields(conn, diags),
        ConnectionKind::Sql => validate_sql_fields(conn, workspace_dir, diags),
        ConnectionKind::Files => validate_files_fields(conn, diags),
        ConnectionKind::Knowledge => validate_knowledge_fields(conn, workspace_dir, models, diags),
    }
}

fn validate_http_fields(conn: &ConnectionConfig, diags: &mut Vec<ConnectionConfigDiagnostic>) {
    match conn.base_url.as_deref().map(str::trim) {
        None | Some("") => push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "http connection requires a non-empty base_url",
            diags,
        ),
        Some(raw) if !has_secret_reference(raw) => match Url::parse(raw) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {}
            Ok(u) => push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!(
                    "http base_url must use http:// or https:// with host (got '{}')",
                    u.scheme()
                ),
                diags,
            ),
            Err(e) => push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("invalid base_url '{raw}': {e}"),
                diags,
            ),
        },
        Some(_) => {}
    }
    if conn.max_response_bytes == Some(0) {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "max_response_bytes must be > 0",
            diags,
        );
    }
    for m in &conn.allowed_methods {
        let u = m.trim().to_ascii_uppercase();
        if !matches!(
            u.as_str(),
            "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
        ) {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("invalid HTTP method '{m}'"),
                diags,
            );
        } else if conn.access == ConnectionAccess::Read
            && !matches!(u.as_str(), "GET" | "HEAD" | "OPTIONS")
        {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("http connection with access: read cannot allow method '{u}'"),
                diags,
            );
        }
    }
}

fn validate_sql_fields(
    conn: &ConnectionConfig,
    workspace_dir: &Path,
    diags: &mut Vec<ConnectionConfigDiagnostic>,
) {
    let Some(driver) = conn.driver else {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "sql connection requires driver: sqlite | postgres | mysql",
            diags,
        );
        return;
    };
    match conn.url.as_deref().map(str::trim) {
        None | Some("") => push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "sql connection requires a non-empty url",
            diags,
        ),
        Some(raw) if driver == SqlDriver::Sqlite && !has_secret_reference(raw) => {
            if let Err(e) = resolve_sqlite_target(workspace_dir, raw) {
                push_diag(conn, DiagnosticSeverity::Error, "INVALID_CONNECTION", e, diags);
            }
        }
        Some(_) => {}
    }
    if let Some(m) = conn.max_rows
        && (m == 0 || m > MAX_SQL_MAX_ROWS)
    {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            format!("max_rows must be within 1..={MAX_SQL_MAX_ROWS} (got {m})"),
            diags,
        );
    }
    if let Some(st) = conn.statement_timeout_ms
        && st < MIN_TIMEOUT_MS
    {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            format!("statement_timeout_ms must be >= {MIN_TIMEOUT_MS} (got {st})"),
            diags,
        );
    }
    if let Some(adhoc) = &conn.adhoc {
        if adhoc.enabled && conn.access == ConnectionAccess::ReadWrite {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "ADHOC_ON_WRITE_CONNECTION",
                "adhoc SQL queries are only supported on 'access: read' connections",
                diags,
            );
        }
        if adhoc.enabled && adhoc.tables.is_empty() {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "ADHOC_TABLES_REQUIRED",
                "adhoc.enabled: true requires at least one table in adhoc.tables",
                diags,
            );
        }
        for (table_name, table_cfg) in &adhoc.tables {
            if table_name.trim().is_empty() {
                push_diag(
                    conn,
                    DiagnosticSeverity::Error,
                    "INVALID_CONNECTION",
                    "adhoc.tables contains an empty table name",
                    diags,
                );
            }
            match &table_cfg.columns {
                Some(AdhocColumnsConfig::All(s)) if s.trim() != "*" => push_diag(
                    conn,
                    DiagnosticSeverity::Error,
                    "INVALID_CONNECTION",
                    format!(
                        "adhoc.tables.{table_name}.columns must be '*' or a list of column names (got '{s}')"
                    ),
                    diags,
                ),
                Some(AdhocColumnsConfig::List(entries)) => {
                    for entry in entries {
                        if entry.name().trim().is_empty() {
                            push_diag(
                                conn,
                                DiagnosticSeverity::Error,
                                "INVALID_CONNECTION",
                                format!(
                                    "adhoc.tables.{table_name}.columns contains an empty column name"
                                ),
                                diags,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn validate_files_fields(conn: &ConnectionConfig, diags: &mut Vec<ConnectionConfigDiagnostic>) {
    match conn.root.as_deref().map(str::trim) {
        None | Some("") => push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "files connection requires a non-empty root",
            diags,
        ),
        Some(raw) if !has_secret_reference(raw) => match expand_tilde_path(raw) {
            Err(msg) => push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("files root '{raw}' is invalid: {msg}"),
                diags,
            ),
            Ok(p) if !p.is_absolute() && has_parent_escape(raw) => push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("files relative root '{raw}' escapes workspace via '..'"),
                diags,
            ),
            Ok(_) => {}
        },
        Some(_) => {}
    }
    for pat in &conn.include {
        if let Err(e) = globset::Glob::new(pat) {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "INVALID_CONNECTION",
                format!("invalid include glob '{pat}': {e}"),
                diags,
            );
        }
    }
    if conn.max_file_bytes == Some(0) {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_CONNECTION",
            "max_file_bytes must be > 0",
            diags,
        );
    }
    if conn.access == ConnectionAccess::ReadWrite && conn.allow_unapproved_delete == Some(true) {
        push_diag(
            conn,
            DiagnosticSeverity::Warning,
            "UNAPPROVED_DELETE_ENABLED",
            format!(
                "connection '{}' enables allow_unapproved_delete: true; file deletions will execute without human approval",
                conn.name
            ),
            diags,
        );
    }
}

fn validate_knowledge_fields(
    conn: &ConnectionConfig,
    workspace_dir: &Path,
    models: Option<&BTreeMap<String, ModelConfig>>,
    diags: &mut Vec<ConnectionConfigDiagnostic>,
) {
    let push_source_err = |reason: String, diags: &mut Vec<ConnectionConfigDiagnostic>| {
        push_diag(
            conn,
            DiagnosticSeverity::Error,
            "INVALID_KNOWLEDGE_SOURCE",
            format!(
                "Knowledge connection `{}` source configuration is invalid: {reason}",
                conn.name
            ),
            diags,
        );
    };

    if conn.sources.is_empty() {
        push_source_err("`sources` must contain at least one source".to_string(), diags);
    }
    for (idx, src) in conn.sources.iter().enumerate() {
        let raw_path = src.path.trim();
        if raw_path.is_empty() {
            push_source_err(format!("sources[{idx}].path must not be empty"), diags);
        } else if !has_secret_reference(raw_path) {
            match resolve_workspace_or_tilde_path(workspace_dir, raw_path) {
                Err(msg) => push_source_err(format!("sources[{idx}].path '{raw_path}': {msg}"), diags),
                Ok(resolved) if resolved.exists() && !resolved.is_dir() => push_source_err(
                    format!("sources[{idx}].path '{raw_path}' is not a directory"),
                    diags,
                ),
                Ok(_) => {}
            }
        }
        for pat in &src.include {
            if let Err(e) = globset::Glob::new(pat) {
                push_source_err(
                    format!("sources[{idx}].include invalid glob '{pat}': {e}"),
                    diags,
                );
            }
        }
    }

    if let Some(raw_ingest) = &conn.ingest_dir {
        let trimmed = raw_ingest.trim();
        if trimmed.is_empty() {
            push_source_err("`ingest_dir` must not be empty when specified".to_string(), diags);
        } else if !has_secret_reference(trimmed) {
            match resolve_workspace_or_tilde_path(workspace_dir, trimmed) {
                Err(msg) => push_source_err(format!("ingest_dir '{trimmed}': {msg}"), diags),
                Ok(resolved) if resolved.exists() && !resolved.is_dir() => push_source_err(
                    format!("ingest_dir '{trimmed}' is not a directory"),
                    diags,
                ),
                Ok(_) => {}
            }
        }
    }

    if let Some(c) = &conn.chunk {
        if !(MIN_KNOWLEDGE_CHUNK_CHARS..=MAX_KNOWLEDGE_CHUNK_CHARS).contains(&c.max_chars) {
            push_source_err(
                format!(
                    "chunk.max_chars must be within {MIN_KNOWLEDGE_CHUNK_CHARS}..={MAX_KNOWLEDGE_CHUNK_CHARS} (got {})",
                    c.max_chars
                ),
                diags,
            );
        } else if c.overlap_chars >= c.max_chars {
            push_source_err(
                format!(
                    "chunk.overlap_chars ({}) must be less than chunk.max_chars ({})",
                    c.overlap_chars, c.max_chars
                ),
                diags,
            );
        }
    }

    if let Some(raw_model) = &conn.embedding_model {
        let model_name = raw_model.trim();
        let valid = if model_name.is_empty() {
            false
        } else if let Some(model_map) = models {
            model_map
                .get(model_name)
                .is_some_and(|m| m.kind == ModelKind::Embedding)
        } else {
            true
        };
        if !valid {
            push_diag(
                conn,
                DiagnosticSeverity::Error,
                "UNKNOWN_EMBEDDING_MODEL",
                format!(
                    "Knowledge connection `{}` references unknown or non-embedding model `{}`",
                    conn.name, model_name
                ),
                diags,
            );
        }
    }
}
