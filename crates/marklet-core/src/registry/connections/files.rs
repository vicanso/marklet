use std::fs;
use std::path::{Component, Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use serde_json::{json, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, DEFAULT_SQL_MAX_ROWS, MAX_SQL_MAX_ROWS};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};

use super::files_formats::{read_delimited_table, read_json_file, read_spreadsheet, read_text_file};
use super::{emit_source, resolve_connection_secret_str, SourceRecord};

const DEFAULT_TEXT_READ_MAX_CHARS: usize = 50_000;

fn resolve_canonical_root(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<PathBuf, String> {
    let raw_root = conn
        .root
        .as_deref()
        .ok_or_else(|| format!("invalid_connection: files connection '{}' has no root", conn.name))?;
    let resolved_root = resolve_connection_secret_str(raw_root, resolver, redactor)?;
    let root_path = crate::config::connections::expand_tilde_path(&resolved_root)
        .map_err(|e| format!("files_root_error: invalid root for connection '{}': {e}", conn.name))?;
    let abs = if root_path.is_absolute() {
        root_path
    } else {
        workspace_dir.join(root_path)
    };
    fs::canonicalize(&abs).map_err(|e| {
        format!(
            "files_root_error: cannot access root '{}' for connection '{}': {e}",
            abs.display(),
            conn.name
        )
    })
}

fn validate_rel_path_components(rel: &str) -> Result<PathBuf, String> {
    if rel.contains('\0') {
        return Err(format!("path_outside_root: path contains NUL byte"));
    }
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return Err(format!("path_outside_root: absolute path '{rel}' is not allowed"));
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => clean.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "path_outside_root: relative path '{rel}' escapes connection root"
                ));
            }
        }
    }
    Ok(clean)
}

fn verify_containment_for_existing(canon_root: &Path, rel: &Path, raw: &str) -> Result<PathBuf, String> {
    let joined = canon_root.join(rel);
    let canon = fs::canonicalize(&joined).map_err(|e| format!("file_not_found: '{raw}': {e}"))?;
    if !canon.starts_with(canon_root) {
        return Err(format!(
            "path_outside_root: '{raw}' resolves outside connection root"
        ));
    }
    Ok(canon)
}

fn verify_containment_for_write(canon_root: &Path, rel: &Path, raw: &str) -> Result<PathBuf, String> {
    let mut cur = canon_root.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    for (idx, comp) in comps.iter().enumerate() {
        let Component::Normal(seg) = comp else {
            return Err(format!("path_outside_root: '{raw}' escapes connection root"));
        };
        cur.push(seg);
        if cur.exists() || fs::symlink_metadata(&cur).is_ok() {
            if idx + 1 == comps.len() {
                let meta = fs::symlink_metadata(&cur)
                    .map_err(|e| format!("file_write_error: {e}"))?;
                if meta.file_type().is_symlink() {
                    let canon = fs::canonicalize(&cur)
                        .map_err(|e| format!("path_outside_root: '{raw}': {e}"))?;
                    if !canon.starts_with(canon_root) {
                        return Err(format!(
                            "path_outside_root: '{raw}' symlink escapes connection root"
                        ));
                    }
                }
            } else {
                let canon_dir = fs::canonicalize(&cur)
                    .map_err(|e| format!("path_outside_root: '{raw}': {e}"))?;
                if !canon_dir.starts_with(canon_root) {
                    return Err(format!(
                        "path_outside_root: '{raw}' traverses symlink outside connection root"
                    ));
                }
            }
        }
    }
    Ok(canon_root.join(rel))
}

fn build_include_globset(patterns: &[String]) -> Result<GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let glob = Glob::new(pat).map_err(|e| format!("invalid glob '{pat}': {e}"))?;
        builder.add(glob);
    }
    builder.build().map_err(|e| format!("invalid globset: {e}"))
}

fn norm_rel_str(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn execute_files_tool(
    tool_op: super::ConnectionToolOp,
    conn: &ConnectionConfig,
    parameters_schema: &Value,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    if let Err(err) = validate_tool_args(parameters_schema, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    let canon_root = match resolve_canonical_root(workspace_dir, conn, resolver, redactor) {
        Ok(r) => r,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let include_set = match build_include_globset(&conn.effective_include_globs()) {
        Ok(s) => s,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    match tool_op {
        super::ConnectionToolOp::FilesList => exec_list(&canon_root, &include_set, conn, args),
        super::ConnectionToolOp::FilesRead => {
            exec_read(&canon_root, &include_set, conn, args, redactor)
        }
        super::ConnectionToolOp::FilesWrite => {
            exec_write(&canon_root, &include_set, conn, args)
        }
        super::ConnectionToolOp::HttpRequest
        | super::ConnectionToolOp::SqlDescribe
        | super::ConnectionToolOp::SqlQuery
        | super::ConnectionToolOp::KnowledgeSearch
        | super::ConnectionToolOp::KnowledgeUpsert
        | super::ConnectionToolOp::KnowledgeDelete => {
            ToolExecOutcome::Error("internal error: non-file op dispatched to files".to_string())
        }
    }
}

fn exec_list(
    canon_root: &Path,
    include_set: &GlobSet,
    conn: &ConnectionConfig,
    args: &Value,
) -> ToolExecOutcome {
    let raw_sub = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
    let rel_sub = match validate_rel_path_components(raw_sub) {
        Ok(r) => r,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let start_dir = if rel_sub.as_os_str().is_empty() {
        canon_root.to_path_buf()
    } else {
        match verify_containment_for_existing(canon_root, &rel_sub, raw_sub) {
            Ok(p) => p,
            Err(e) => return ToolExecOutcome::Error(e),
        }
    };
    let extra_glob = match args.get("glob").and_then(|v| v.as_str()) {
        Some(pat) => match Glob::new(pat) {
            Ok(g) => Some(g.compile_matcher()),
            Err(e) => return ToolExecOutcome::ValidationError(format!("invalid glob '{pat}': {e}")),
        },
        None => None,
    };

    let mut entries = Vec::new();
    collect_files_recursive(
        canon_root,
        &start_dir,
        include_set,
        extra_glob.as_ref(),
        &mut entries,
    );
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let items: Vec<Value> = entries
        .into_iter()
        .map(|(rel, size, _)| json!({ "path": rel, "size_bytes": size }))
        .collect();
    let payload = json!({
        "connection": conn.name,
        "count": items.len(),
        "entries": items,
    });
    ToolExecOutcome::Success(payload.to_string())
}

fn collect_files_recursive(
    canon_root: &Path,
    dir: &Path,
    include_set: &GlobSet,
    extra_glob: Option<&globset::GlobMatcher>,
    out: &mut Vec<(String, u64, String)>,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(canon) = fs::canonicalize(&p) else {
            continue;
        };
        if !canon.starts_with(canon_root) {
            continue;
        }
        if canon.is_dir() {
            collect_files_recursive(canon_root, &canon, include_set, extra_glob, out);
        } else if canon.is_file() {
            let Ok(rel) = canon.strip_prefix(canon_root) else {
                continue;
            };
            let rel_str = norm_rel_str(rel);
            if !include_set.is_match(&rel_str) {
                continue;
            }
            if let Some(m) = extra_glob
                && !m.is_match(&rel_str)
            {
                continue;
            }
            let meta = fs::metadata(&canon).ok();
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified_at = meta
                .and_then(|m| m.modified().ok())
                .map(|t| {
                    chrono::DateTime::<chrono::Utc>::from(t)
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                })
                .unwrap_or_default();
            out.push((rel_str, size, modified_at));
        }
    }
}

pub(crate) fn files_list_raw(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    glob_opt: Option<&str>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Vec<(String, u64, String)>, String> {
    let canon_root = resolve_canonical_root(workspace_dir, conn, resolver, redactor)?;
    let include_set = build_include_globset(&conn.effective_include_globs())?;
    let extra_glob = match glob_opt {
        Some(pat) if !pat.trim().is_empty() => Some(
            Glob::new(pat)
                .map_err(|e| format!("invalid_glob: invalid glob '{pat}': {e}"))?
                .compile_matcher(),
        ),
        _ => None,
    };
    let mut entries = Vec::new();
    collect_files_recursive(
        &canon_root,
        &canon_root,
        &include_set,
        extra_glob.as_ref(),
        &mut entries,
    );
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

fn read_with_root(
    canon_root: &Path,
    include_set: &GlobSet,
    conn: &ConnectionConfig,
    raw_path: &str,
    sheet_arg: Option<&str>,
    max_rows_opt: Option<usize>,
    max_chars_opt: Option<usize>,
    redactor: &SecretRedactor,
) -> Result<(Value, String, Option<String>), String> {
    let rel = validate_rel_path_components(raw_path)?;
    if rel.as_os_str().is_empty() {
        return Err("validation_error: path is required".to_string());
    }
    let canon_target = verify_containment_for_existing(canon_root, &rel, raw_path)?;
    let rel_str = norm_rel_str(canon_target.strip_prefix(canon_root).unwrap_or(&rel));
    if !include_set.is_match(&rel_str) {
        return Err(format!(
            "file_not_included: '{rel_str}' does not match connection include globs"
        ));
    }
    let meta = fs::metadata(&canon_target).map_err(|e| format!("file_read_error: {e}"))?;
    let max_bytes = conn.effective_max_file_bytes();
    if meta.len() as usize > max_bytes {
        return Err(format!(
            "file_too_large: '{rel_str}' ({} bytes) exceeds max_file_bytes ({max_bytes})",
            meta.len()
        ));
    }
    let max_rows = max_rows_opt
        .map(|n| n.clamp(1, MAX_SQL_MAX_ROWS))
        .unwrap_or(DEFAULT_SQL_MAX_ROWS);
    let max_chars = max_chars_opt
        .map(|n| n.max(1))
        .unwrap_or(DEFAULT_TEXT_READ_MAX_CHARS);
    let ext = canon_target
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let payload = match ext.as_str() {
        "csv" | "tsv" => read_delimited_table(&canon_target, ext == "tsv", max_rows, redactor)?,
        "xlsx" | "xls" | "ods" | "xlsb" => {
            read_spreadsheet(&canon_target, sheet_arg, max_rows, redactor)?
        }
        "json" => read_json_file(&canon_target, redactor)?,
        _ => read_text_file(&canon_target, max_chars, redactor)?,
    };
    let sheet = payload
        .get("sheet")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Ok((payload, rel_str, sheet))
}

pub(crate) fn files_read_raw(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    raw_path: &str,
    sheet_arg: Option<&str>,
    max_rows_opt: Option<usize>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<(Value, String, Option<String>), String> {
    let canon_root = resolve_canonical_root(workspace_dir, conn, resolver, redactor)?;
    let include_set = build_include_globset(&conn.effective_include_globs())?;
    read_with_root(
        &canon_root,
        &include_set,
        conn,
        raw_path,
        sheet_arg,
        max_rows_opt,
        None,
        redactor,
    )
}

fn write_with_root(
    canon_root: &Path,
    include_set: &GlobSet,
    conn: &ConnectionConfig,
    raw_path: &str,
    content_val: &Value,
) -> Result<(String, usize), String> {
    if conn.access != ConnectionAccess::ReadWrite {
        return Err(format!(
            "connection_read_only: connection '{}' does not permit writes",
            conn.name
        ));
    }
    let rel = validate_rel_path_components(raw_path)?;
    if rel.as_os_str().is_empty() {
        return Err("validation_error: path is required".to_string());
    }
    let rel_str = norm_rel_str(&rel);
    if !include_set.is_match(&rel_str) {
        return Err(format!(
            "file_not_included: '{rel_str}' does not match connection include globs"
        ));
    }
    let dest = verify_containment_for_write(canon_root, &rel, raw_path)?;
    let content_str = match content_val {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other)
            .map_err(|e| format!("file_serialize_error: {e}"))?,
    };
    let max_bytes = conn.effective_max_file_bytes();
    if content_str.len() > max_bytes {
        return Err(format!(
            "file_too_large: write content ({} bytes) exceeds max_file_bytes ({max_bytes})",
            content_str.len()
        ));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("file_write_error: {e}"))?;
    }
    fs::write(&dest, content_str.as_bytes()).map_err(|e| format!("file_write_error: {e}"))?;
    Ok((rel_str, content_str.len()))
}

pub(crate) fn files_write_raw(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    raw_path: &str,
    content_val: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<(String, usize), String> {
    let canon_root = resolve_canonical_root(workspace_dir, conn, resolver, redactor)?;
    let include_set = build_include_globset(&conn.effective_include_globs())?;
    write_with_root(&canon_root, &include_set, conn, raw_path, content_val)
}

fn outcome_from_raw_err(err: String) -> ToolExecOutcome {
    if let Some(msg) = err.strip_prefix("validation_error: ") {
        ToolExecOutcome::ValidationError(msg.to_string())
    } else {
        ToolExecOutcome::Error(err)
    }
}

fn exec_read(
    canon_root: &Path,
    include_set: &GlobSet,
    conn: &ConnectionConfig,
    args: &Value,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let raw_path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let sheet_arg = args.get("sheet").and_then(|v| v.as_str());
    let max_rows = args
        .get("max_rows")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let (mut payload, rel_str, sheet) = match read_with_root(
        canon_root,
        include_set,
        conn,
        raw_path,
        sheet_arg,
        max_rows,
        max_chars,
        redactor,
    ) {
        Ok(v) => v,
        Err(e) => return outcome_from_raw_err(e),
    };
    let source_id = emit_source(SourceRecord {
        kind: "file".to_string(),
        connection: Some(conn.name.clone()),
        path: Some(rel_str),
        sheet,
        ..Default::default()
    });
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("source_id".to_string(), Value::String(source_id));
    }
    ToolExecOutcome::Success(payload.to_string())
}

fn exec_write(
    canon_root: &Path,
    include_set: &GlobSet,
    conn: &ConnectionConfig,
    args: &Value,
) -> ToolExecOutcome {
    let raw_path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let Some(content_val) = args.get("content") else {
        return ToolExecOutcome::ValidationError("content is required".to_string());
    };
    match write_with_root(canon_root, include_set, conn, raw_path, content_val) {
        Ok((rel_str, bytes_written)) => ToolExecOutcome::Success(
            json!({
                "path": rel_str,
                "bytes_written": bytes_written,
            })
            .to_string(),
        ),
        Err(e) => outcome_from_raw_err(e),
    }
}

pub fn test_files_connection(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let canon = resolve_canonical_root(workspace_dir, conn, resolver, redactor)?;
    if !canon.is_dir() {
        return Err(format!(
            "files_root_error: '{}' is not a directory",
            canon.display()
        ));
    }
    Ok(json!({
        "ok": true,
        "kind": "files",
        "root": canon.display().to_string(),
        "message": "directory accessible"
    }))
}
