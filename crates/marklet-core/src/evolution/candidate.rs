use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use sha2::{Digest, Sha256};

use crate::config::tools::{load_tools_file, parse_tools_yaml, ToolType, ToolsYamlFile, TsRuntime};
use crate::config::workflow::parse_workflow_markdown;
use crate::registry::ts_modules::{resolve_sandbox_bundle, TsEntry};
use crate::store::turso::{StoredCandidateRecord, TursoStore, WorkspaceRecord};

use super::types::{CandidateDetail, CandidateFileDiff, CandidateStatus, FileChangeKind};

const MAX_MUTABLE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DIFF_LINES_FOR_LCS: usize = 2_500;
const DIFF_CONTEXT_LINES: usize = 3;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn compute_file_hashes(files: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(k, v)| (k.clone(), sha256_hex(v.as_bytes())))
        .collect()
}

pub fn compute_files_fingerprint(files: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (rel, content) in files {
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(content.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn validate_id_segment(raw: &str, label: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(format!("invalid {label} `{raw}`"));
    }
    Ok(())
}

pub fn candidate_dir_path(
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
) -> Result<PathBuf, String> {
    validate_id_segment(workspace_id, "workspace_id")?;
    validate_id_segment(candidate_id, "candidate_id")?;
    Ok(marklet_home
        .join("candidates")
        .join(workspace_id)
        .join(candidate_id))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn ensure_candidate_outside_workspace(cand_dir: &Path, ws_dir: &Path) -> Result<(), String> {
    let cand_norm = lexical_normalize(cand_dir);
    let ws_norm = lexical_normalize(ws_dir);
    if cand_norm.starts_with(&ws_norm) {
        return Err(format!(
            "invalid marklet_home: candidate staging dir `{}` must not live inside workspace `{}`",
            cand_dir.display(),
            ws_dir.display()
        ));
    }
    if let (Ok(cand_canon), Ok(ws_canon)) = (fs::canonicalize(cand_dir), fs::canonicalize(ws_dir))
        && cand_canon.starts_with(&ws_canon)
    {
        return Err(format!(
            "invalid marklet_home: candidate staging dir `{}` resolves inside workspace `{}`",
            cand_dir.display(),
            ws_dir.display()
        ));
    }
    Ok(())
}

pub fn normalize_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    let norm = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    if norm.is_empty()
        || norm.starts_with('/')
        || norm.contains('\0')
        || norm.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && norm.as_bytes().get(1) == Some(&b':')
    {
        return Err(format!("unsafe_path: invalid relative path `{raw}`"));
    }
    let parts: Vec<&str> = norm.split('/').collect();
    if parts.iter().any(|p| {
        let lower = p.to_ascii_lowercase();
        p.is_empty()
            || *p == "."
            || *p == ".."
            || lower == ".git"
            || lower == "node_modules"
            || lower.starts_with(".env")
            || p.starts_with('.')
    }) {
        return Err(format!("unsafe_path: disallowed path segment in `{raw}`"));
    }
    Ok(norm.to_string())
}

fn is_excluded_script_filename(lower_file: &str) -> bool {
    if lower_file == "marklet-env.d.ts"
        || lower_file == "marklet-panel.d.ts"
        || lower_file.starts_with(".env")
        || lower_file.contains("secret")
    {
        return true;
    }
    if lower_file.ends_with(".db")
        || lower_file.ends_with(".db3")
        || lower_file.contains(".db-")
        || lower_file.ends_with(".sqlite")
        || lower_file.ends_with(".sqlite3")
        || lower_file.contains(".sqlite-")
    {
        return true;
    }
    let final_ext = lower_file.rsplit('.').next();
    let is_known_script_ext = matches!(final_ext, Some("ts" | "mts" | "js" | "mjs"));
    if !is_known_script_ext && (lower_file.contains(".db.") || lower_file.contains(".sqlite.")) {
        return true;
    }
    false
}

pub fn is_mutable_rel_path(norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('/').collect();
    if parts.len() < 2 {
        return false;
    }
    let lower_file = parts.last().copied().unwrap_or("").to_ascii_lowercase();
    if lower_file.is_empty() {
        return false;
    }
    match parts[0] {
        "workflows" => {
            parts.len() == 2
                && ((lower_file.ends_with(".md") && lower_file != ".md")
                    || (lower_file.ends_with(".test.yaml") && lower_file != ".test.yaml")
                    || (lower_file.ends_with(".eval.yaml") && lower_file != ".eval.yaml"))
        }
        "prompts" => lower_file.ends_with(".md") && lower_file != ".md",
        "scripts" => !is_excluded_script_filename(&lower_file),
        "config" => {
            norm == "config/tools.yaml"
                || (parts.len() >= 3
                    && parts[1] == "tools"
                    && lower_file.ends_with(".yaml")
                    && lower_file != ".yaml")
        }
        _ => false,
    }
}

fn is_readonly_context_rel_path(norm: &str) -> bool {
    let parts: Vec<&str> = norm.split('/').collect();
    if parts.len() < 2 {
        return false;
    }
    let lower_file = parts.last().copied().unwrap_or("").to_ascii_lowercase();
    if is_excluded_script_filename(&lower_file) && lower_file != "marklet-env.d.ts" && lower_file != "marklet-panel.d.ts" {
        return false;
    }
    match parts[0] {
        "config" => {
            matches!(
                norm,
                "config/connections.yaml"
                    | "config/actors.yaml"
                    | "config/models.yaml"
                    | "config/workspace.yaml"
            ) || (parts.len() >= 3
                && parts[1] == "connections"
                && lower_file.ends_with(".yaml")
                && lower_file != ".yaml")
        }
        "panels" => !lower_file.contains("secret") && !lower_file.starts_with(".env"),
        "scripts" => lower_file == "marklet-env.d.ts",
        _ => false,
    }
}

pub fn validate_mutable_rel_path(raw: &str) -> Result<String, String> {
    let norm = normalize_rel_path(raw)?;
    if is_mutable_rel_path(&norm) {
        return Ok(norm);
    }
    let lower = norm.to_ascii_lowercase();
    if lower == "config/connections.yaml"
        || lower.starts_with("config/connections/")
        || lower == "config/actors.yaml"
        || lower == "config/models.yaml"
        || lower == "config/workspace.yaml"
        || lower == "config/secrets.yaml"
        || lower.starts_with("panels/")
        || lower.starts_with("knowledge/")
        || lower.starts_with("data/")
    {
        return Err(format!(
            "read_only_path: `{norm}` is read-only workspace configuration and cannot be modified by a candidate"
        ));
    }
    Err(format!(
        "forbidden_candidate_path: `{norm}` is not an allowed mutable candidate path"
    ))
}

fn collect_dir_files(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory `{}`: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let dir_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if dir_name.is_empty()
                || dir_name.starts_with('.')
                || dir_name == "node_modules"
            {
                continue;
            }
            collect_dir_files(root, &path, out)?;
            continue;
        }
        if !meta.is_file() || meta.len() > MAX_MUTABLE_FILE_BYTES {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let Ok(norm) = normalize_rel_path(&rel_str) else {
            continue;
        };
        if !is_mutable_rel_path(&norm) {
            continue;
        }
        if let Ok(content) = fs::read_to_string(&path) {
            out.insert(norm, content);
        }
    }
    Ok(())
}

pub fn collect_workspace_mutable_files(
    workspace_dir: &Path,
) -> Result<BTreeMap<String, String>, String> {
    if !workspace_dir.is_dir() {
        return Err(format!(
            "workspace directory `{}` does not exist",
            workspace_dir.display()
        ));
    }
    let mut out = BTreeMap::new();
    collect_dir_files(workspace_dir, &workspace_dir.join("workflows"), &mut out)?;
    collect_dir_files(workspace_dir, &workspace_dir.join("prompts"), &mut out)?;
    collect_dir_files(workspace_dir, &workspace_dir.join("scripts"), &mut out)?;

    let main_tools = workspace_dir.join("config/tools.yaml");
    if let Ok(meta) = fs::symlink_metadata(&main_tools)
        && !meta.file_type().is_symlink()
        && meta.is_file()
        && meta.len() <= MAX_MUTABLE_FILE_BYTES
        && let Ok(raw) = fs::read_to_string(&main_tools)
    {
        out.insert("config/tools.yaml".to_string(), raw);
    }
    collect_dir_files(workspace_dir, &workspace_dir.join("config/tools"), &mut out)?;
    Ok(out)
}

fn copy_file_if_present(src: &Path, dst: &Path) -> Result<(), String> {
    let Ok(meta) = fs::symlink_metadata(src) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::copy(src, dst)
        .map(|_| ())
        .map_err(|e| format!("failed to copy `{}` to `{}`: {e}", src.display(), dst.display()))
}

fn copy_dir_filtered(src_dir: &Path, dst_dir: &Path, ext_filter: Option<&str>) -> Result<(), String> {
    if !src_dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(src_dir)
        .map_err(|e| format!("failed to read `{}`: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || lower.starts_with('.')
            || lower == "node_modules"
            || lower.contains("secret")
        {
            continue;
        }
        let dst = dst_dir.join(name);
        if meta.is_dir() {
            copy_dir_filtered(&src, &dst, ext_filter)?;
        } else if meta.is_file() {
            if let Some(ext) = ext_filter {
                if src
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_none_or(|e| !e.eq_ignore_ascii_case(ext))
                {
                    continue;
                }
            }
            copy_file_if_present(&src, &dst)?;
        }
    }
    Ok(())
}

fn copy_dir_recursive_all(src_dir: &Path, dst_dir: &Path) -> Result<(), String> {
    if !src_dir.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst_dir).map_err(|e| e.to_string())?;
    let entries = fs::read_dir(src_dir)
        .map_err(|e| format!("failed to read `{}`: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.is_empty() || name == ".git" || name == "node_modules" {
            continue;
        }
        let dst = dst_dir.join(name);
        if meta.is_dir() {
            copy_dir_recursive_all(&src, &dst)?;
        } else if meta.is_file() {
            copy_file_if_present(&src, &dst)?;
        }
    }
    Ok(())
}

fn remove_path_if_present(path: &Path) -> Result<(), String> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        fs::remove_file(path).map_err(|e| e.to_string())
    } else {
        fs::remove_dir_all(path).map_err(|e| e.to_string())
    }
}

fn sync_readonly_file(src: &Path, dst: &Path) -> Result<(), String> {
    match fs::symlink_metadata(src) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
            copy_file_if_present(src, dst)
        }
        _ => remove_path_if_present(dst),
    }
}

fn sync_readonly_dir_filtered(
    src_dir: &Path,
    dst_dir: &Path,
    ext_filter: Option<&str>,
) -> Result<(), String> {
    remove_path_if_present(dst_dir)?;
    copy_dir_filtered(src_dir, dst_dir, ext_filter)
}

fn link_or_copy_readonly_dir(src_dir: &Path, dst_dir: &Path) -> Result<(), String> {
    if !src_dir.is_dir() {
        return remove_path_if_present(dst_dir);
    }
    if let Ok(meta) = fs::symlink_metadata(dst_dir) {
        if meta.file_type().is_symlink() {
            let target = fs::canonicalize(src_dir).unwrap_or_else(|_| src_dir.to_path_buf());
            if fs::read_link(dst_dir).ok().as_ref() == Some(&target) {
                return Ok(());
            }
        }
        remove_path_if_present(dst_dir)?;
    }
    #[cfg(unix)]
    {
        let target = fs::canonicalize(src_dir).unwrap_or_else(|_| src_dir.to_path_buf());
        if std::os::unix::fs::symlink(&target, dst_dir).is_ok() {
            return Ok(());
        }
    }
    copy_dir_recursive_all(src_dir, dst_dir)
}

pub(crate) fn mirror_readonly_context(ws_dir: &Path, cand_dir: &Path) -> Result<(), String> {
    for rel in [
        "config/connections.yaml",
        "config/actors.yaml",
        "config/models.yaml",
        "config/workspace.yaml",
        "scripts/marklet-env.d.ts",
    ] {
        sync_readonly_file(&ws_dir.join(rel), &cand_dir.join(rel))?;
    }
    sync_readonly_dir_filtered(
        &ws_dir.join("config/connections"),
        &cand_dir.join("config/connections"),
        Some("yaml"),
    )?;
    sync_readonly_dir_filtered(&ws_dir.join("panels"), &cand_dir.join("panels"), None)?;
    link_or_copy_readonly_dir(&ws_dir.join("knowledge"), &cand_dir.join("knowledge"))?;
    link_or_copy_readonly_dir(&ws_dir.join("data"), &cand_dir.join("data"))?;
    Ok(())
}

pub(crate) fn remove_candidate_dir(cand_dir: &Path) -> Result<(), String> {
    if fs::symlink_metadata(cand_dir).is_err() {
        return Ok(());
    }
    for name in ["knowledge", "data"] {
        let p = cand_dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&p)
            && meta.file_type().is_symlink()
        {
            fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    fs::remove_dir_all(cand_dir).map_err(|e| e.to_string())
}

fn ensure_no_symlink_in_rel_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let mut cur = root.to_path_buf();
    for seg in rel.split('/') {
        cur.push(seg);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "unsafe_symlink: refusing to traverse or write symlink `{}`",
                cur.display()
            ));
        }
    }
    Ok(cur)
}

pub(crate) fn write_file_under_root(
    root: &Path,
    rel: &str,
    content: &str,
) -> Result<(), String> {
    let dest = ensure_no_symlink_in_rel_path(root, rel)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp_name = format!(
        ".marklet_tmp_{}_{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = dest
        .parent()
        .unwrap_or(root)
        .join(tmp_name);
    fs::write(&tmp_path, content).map_err(|e| e.to_string())?;
    if let Err(err) = fs::rename(&tmp_path, &dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok(())
}

pub(crate) fn remove_file_under_root(root: &Path, rel: &str) -> Result<(), String> {
    let dest = ensure_no_symlink_in_rel_path(root, rel)?;
    if dest.exists() {
        fs::remove_file(&dest).map_err(|e| e.to_string())?;
    }
    // Prune empty subdirectories up to top-level mutable dir (without deleting top-level dirs).
    let mut cur = dest.parent();
    while let Some(dir) = cur {
        if dir == root {
            break;
        }
        let Ok(rel_dir) = dir.strip_prefix(root) else {
            break;
        };
        if rel_dir.components().count() <= 1 {
            break;
        }
        let is_empty = fs::read_dir(dir)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = fs::remove_dir(dir);
            cur = dir.parent();
        } else {
            break;
        }
    }
    Ok(())
}

fn inspect_workflow_published_and_actors(raw: &str) -> Result<(bool, Vec<String>), String> {
    if let Ok(parsed) = parse_workflow_markdown(raw) {
        return Ok((parsed.published, parsed.allowed_actors));
    }
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        return Err("missing YAML frontmatter".to_string());
    }
    let Some(end_idx) = lines.iter().enumerate().skip(1).find_map(|(i, l)| {
        if l.trim() == "---" {
            Some(i)
        } else {
            None
        }
    }) else {
        return Err("unclosed YAML frontmatter".to_string());
    };
    let yaml_str = lines[1..end_idx].join("\n");
    let val: serde_yaml::Value =
        serde_yaml::from_str(&yaml_str).map_err(|e| format!("invalid YAML frontmatter: {e}"))?;
    let Some(map) = val.as_mapping() else {
        return Err("YAML frontmatter is not a mapping".to_string());
    };
    let published = map
        .get(serde_yaml::Value::String("published".to_string()))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let allowed_actors = match map.get(serde_yaml::Value::String("allowed_actors".to_string())) {
        Some(serde_yaml::Value::Sequence(seq)) => {
            let mut out = Vec::with_capacity(seq.len());
            for item in seq {
                let Some(s) = item.as_str() else {
                    return Err("allowed_actors must contain strings".to_string());
                };
                out.push(s.to_string());
            }
            out
        }
        Some(serde_yaml::Value::Null) | None => Vec::new(),
        Some(_) => return Err("allowed_actors must be a list".to_string()),
    };
    Ok((published, allowed_actors))
}

pub(crate) fn validate_published_workflow_edits(
    base_files: &BTreeMap<String, String>,
    files_to_write: &BTreeMap<String, String>,
    files_to_delete: &[String],
) -> Result<(), String> {
    for del_path in files_to_delete {
        if del_path.starts_with("workflows/") && del_path.ends_with(".md") {
            if let Some(base_raw) = base_files.get(del_path)
                && let Ok((true, _)) = inspect_workflow_published_and_actors(base_raw)
            {
                return Err(format!(
                    "forbidden_published_edit: cannot delete published workflow `{del_path}` via candidate"
                ));
            }
        }
    }

    for (path, new_raw) in files_to_write {
        if !path.starts_with("workflows/") || !path.ends_with(".md") {
            continue;
        }
        let base_state = base_files
            .get(path)
            .and_then(|raw| inspect_workflow_published_and_actors(raw).ok());
        match base_state {
            Some((true, base_actors)) => {
                let Ok((new_pub, new_actors)) = inspect_workflow_published_and_actors(new_raw)
                else {
                    return Err(format!(
                        "forbidden_published_edit: cannot break frontmatter on published workflow `{path}` via candidate"
                    ));
                };
                if !new_pub {
                    return Err(format!(
                        "forbidden_published_edit: cannot disable `published: true` on `{path}` via candidate"
                    ));
                }
                if new_actors != base_actors {
                    return Err(format!(
                        "forbidden_published_edit: cannot modify `allowed_actors` on published workflow `{path}` via candidate"
                    ));
                }
            }
            _ => {
                if let Ok((true, _)) = inspect_workflow_published_and_actors(new_raw) {
                    return Err(format!(
                        "forbidden_published_edit: cannot set `published: true` on `{path}` via candidate"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn split_lines_for_diff(raw: &str) -> Vec<&str> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split_inclusive('\n').collect()
}

pub fn compute_unified_diff(path: &str, before: Option<&str>, after: Option<&str>) -> String {
    match (before, after) {
        (None, Some(a)) => {
            let lines = split_lines_for_diff(a);
            let mut out = format!("--- /dev/null\n+++ b/{path}\n");
            if !lines.is_empty() {
                let _ = writeln!(out, "@@ -0,0 +1,{} @@", lines.len());
                for line in lines {
                    out.push('+');
                    out.push_str(line);
                    if !line.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            out
        }
        (Some(b), None) => {
            let lines = split_lines_for_diff(b);
            let mut out = format!("--- a/{path}\n+++ /dev/null\n");
            if !lines.is_empty() {
                let _ = writeln!(out, "@@ -1,{} +0,0 @@", lines.len());
                for line in lines {
                    out.push('-');
                    out.push_str(line);
                    if !line.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            out
        }
        (Some(b), Some(a)) if b == a => String::new(),
        (Some(b), Some(a)) => {
            let old_lines = split_lines_for_diff(b);
            let new_lines = split_lines_for_diff(a);
            let n = old_lines.len();
            let m = new_lines.len();
            let mut out = format!("--- a/{path}\n+++ b/{path}\n");

            if n > MAX_DIFF_LINES_FOR_LCS || m > MAX_DIFF_LINES_FOR_LCS {
                let _ = writeln!(out, "@@ -1,{n} +1,{m} @@");
                for l in &old_lines {
                    out.push('-');
                    out.push_str(l);
                    if !l.ends_with('\n') {
                        out.push('\n');
                    }
                }
                for l in &new_lines {
                    out.push('+');
                    out.push_str(l);
                    if !l.ends_with('\n') {
                        out.push('\n');
                    }
                }
                return out;
            }

            // Compute LCS table bottom-up.
            let cols = m + 1;
            let mut dp = vec![0u32; (n + 1) * cols];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    dp[i * cols + j] = if old_lines[i] == new_lines[j] {
                        dp[(i + 1) * cols + (j + 1)] + 1
                    } else {
                        dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                    };
                }
            }

            #[derive(Clone, Copy)]
            enum Op {
                Eq(usize),
                Del(usize),
                Add(usize),
            }

            let mut ops = Vec::with_capacity(n + m);
            let (mut i, mut j) = (0usize, 0usize);
            while i < n && j < m {
                if old_lines[i] == new_lines[j] {
                    ops.push(Op::Eq(i));
                    i += 1;
                    j += 1;
                } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                    ops.push(Op::Del(i));
                    i += 1;
                } else {
                    ops.push(Op::Add(j));
                    j += 1;
                }
            }
            while i < n {
                ops.push(Op::Del(i));
                i += 1;
            }
            while j < m {
                ops.push(Op::Add(j));
                j += 1;
            }

            // Group changed regions with context.
            let mut hunks: Vec<(usize, usize)> = Vec::new();
            for (idx, op) in ops.iter().enumerate() {
                if !matches!(op, Op::Eq(_)) {
                    let start = idx.saturating_sub(DIFF_CONTEXT_LINES);
                    let end = (idx + DIFF_CONTEXT_LINES + 1).min(ops.len());
                    if let Some(last) = hunks.last_mut()
                        && start <= last.1
                    {
                        last.1 = last.1.max(end);
                    } else {
                        hunks.push((start, end));
                    }
                }
            }

            for (h_start, h_end) in hunks {
                let mut old_pos = 1usize;
                let mut new_pos = 1usize;
                for op in &ops[..h_start] {
                    match op {
                        Op::Eq(_) => {
                            old_pos += 1;
                            new_pos += 1;
                        }
                        Op::Del(_) => old_pos += 1,
                        Op::Add(_) => new_pos += 1,
                    }
                }
                let mut old_cnt = 0usize;
                let mut new_cnt = 0usize;
                for op in &ops[h_start..h_end] {
                    match op {
                        Op::Eq(_) => {
                            old_cnt += 1;
                            new_cnt += 1;
                        }
                        Op::Del(_) => old_cnt += 1,
                        Op::Add(_) => new_cnt += 1,
                    }
                }
                let _ = writeln!(out, "@@ -{old_pos},{old_cnt} +{new_pos},{new_cnt} @@");
                for op in &ops[h_start..h_end] {
                    let (prefix, line) = match *op {
                        Op::Eq(oi) => (' ', old_lines[oi]),
                        Op::Del(oi) => ('-', old_lines[oi]),
                        Op::Add(ni) => ('+', new_lines[ni]),
                    };
                    out.push(prefix);
                    out.push_str(line);
                    if !line.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            out
        }
        (None, None) => String::new(),
    }
}

pub(crate) fn load_tools_from_file_map(files: &BTreeMap<String, String>) -> ToolsYamlFile {
    let mut merged = ToolsYamlFile::default();
    let mut tool_paths: Vec<&String> = files
        .keys()
        .filter(|p| {
            p.as_str() == "config/tools.yaml"
                || (p.starts_with("config/tools/") && p.ends_with(".yaml"))
        })
        .collect();
    tool_paths.sort();

    for path in tool_paths {
        let Some(raw) = files.get(path) else {
            continue;
        };
        if let Ok(part) = parse_tools_yaml(raw, path) {
            merged.tools.extend(part.tools);
            merged.mcp_servers.extend(part.mcp_servers);
            merged.a2a_peers.extend(part.a2a_peers);
            for host in part.sandbox_network.allowed_hosts {
                if !merged.sandbox_network.allowed_hosts.contains(&host) {
                    merged.sandbox_network.allowed_hosts.push(host);
                }
            }
        }
    }
    merged
}

pub(crate) fn collect_side_effect_script_paths(
    root_dir: Option<&Path>,
    tools_file: &ToolsYamlFile,
) -> HashSet<String> {
    let mut out = HashSet::new();
    let canon_root = root_dir.and_then(|d| fs::canonicalize(d).ok());

    for tool in &tools_file.tools {
        if !(tool.require_approval || tool.side_effect) {
            continue;
        }
        match tool.tool_type {
            ToolType::Ts => {
                if let Some(script_raw) = tool
                    .script
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Ok(norm) = normalize_rel_path(script_raw) {
                        out.insert(norm.clone());
                        if let (Some(ws), Some(croot)) = (root_dir, &canon_root)
                            && tool.runtime.unwrap_or_default() == TsRuntime::Sandbox
                            && let Ok(bundle) = resolve_sandbox_bundle(
                                &tool.name,
                                ws,
                                TsEntry::Script { rel_path: &norm },
                            )
                        {
                            for mod_id in bundle.modules.keys() {
                                if let Ok(rel) = Path::new(mod_id).strip_prefix(croot) {
                                    let rel_s = rel.to_string_lossy().replace('\\', "/");
                                    if let Ok(m_norm) = normalize_rel_path(&rel_s) {
                                        out.insert(m_norm);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ToolType::Bash => {
                for candidate_tok in tool.command.iter().chain(tool.args.iter()) {
                    let trimmed = candidate_tok.trim();
                    if let Ok(norm) = normalize_rel_path(trimmed)
                        && norm.starts_with("scripts/")
                    {
                        out.insert(norm);
                    }
                    // Also handle `bash -c "scripts/foo.sh ..."` style args.
                    for word in trimmed.split_whitespace() {
                        let clean = word.trim_matches(|c| c == '"' || c == '\'');
                        if let Ok(norm) = normalize_rel_path(clean)
                            && norm.starts_with("scripts/")
                        {
                            out.insert(norm);
                        }
                    }
                }
            }
            ToolType::Http | ToolType::Sql => {}
        }
    }
    out
}

pub(crate) fn compute_diffs(
    base_files: &BTreeMap<String, String>,
    next_files: &BTreeMap<String, String>,
    side_effect_scripts: &HashSet<String>,
) -> Vec<CandidateFileDiff> {
    let mut keys: Vec<&String> = base_files
        .keys()
        .chain(next_files.keys())
        .collect();
    keys.sort();
    keys.dedup();

    let mut diffs = Vec::new();
    for path in keys {
        let before = base_files.get(path);
        let after = next_files.get(path);
        match (before, after) {
            (None, Some(a)) => diffs.push(CandidateFileDiff {
                path: path.clone(),
                kind: FileChangeKind::Added,
                before: None,
                after: Some(a.clone()),
                unified_diff: compute_unified_diff(path, None, Some(a)),
                is_side_effect_script: side_effect_scripts.contains(path),
            }),
            (Some(b), None) => diffs.push(CandidateFileDiff {
                path: path.clone(),
                kind: FileChangeKind::Deleted,
                before: Some(b.clone()),
                after: None,
                unified_diff: compute_unified_diff(path, Some(b), None),
                is_side_effect_script: side_effect_scripts.contains(path),
            }),
            (Some(b), Some(a)) if b != a => diffs.push(CandidateFileDiff {
                path: path.clone(),
                kind: FileChangeKind::Modified,
                before: Some(b.clone()),
                after: Some(a.clone()),
                unified_diff: compute_unified_diff(path, Some(b), Some(a)),
                is_side_effect_script: side_effect_scripts.contains(path),
            }),
            _ => {}
        }
    }
    diffs
}

pub(crate) fn build_candidate_diffs(
    cand_dir: Option<&Path>,
    base_files: &BTreeMap<String, String>,
    next_files: &BTreeMap<String, String>,
) -> Vec<CandidateFileDiff> {
    let base_tools = load_tools_from_file_map(base_files);
    let next_tools = cand_dir
        .and_then(|d| load_tools_file(d).ok())
        .unwrap_or_else(|| load_tools_from_file_map(next_files));
    let mut se_scripts = collect_side_effect_script_paths(cand_dir, &next_tools);
    se_scripts.extend(collect_side_effect_script_paths(None, &base_tools));
    compute_diffs(base_files, next_files, &se_scripts)
}

pub(crate) fn candidate_detail_from_stored(
    stored: StoredCandidateRecord,
    diffs: Vec<CandidateFileDiff>,
) -> CandidateDetail {
    CandidateDetail {
        candidate_id: stored.candidate_id,
        workspace_id: stored.workspace_id,
        target_workflow: stored.target_workflow,
        status: stored.status,
        summary: stored.summary,
        source_trace_id: stored.source_trace_id,
        revert_of_revision_id: stored.revert_of_revision_id,
        base_revision_id: stored.base_revision_id,
        created_at: stored.created_at,
        updated_at: stored.updated_at,
        approved_escalation_fingerprint: stored.approved_escalation_fingerprint,
        diffs,
        verification: stored.verification,
    }
}

pub(crate) fn resolve_canonical_workflow_name(ws_dir: &Path, raw_target: &str) -> String {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let wf_dir = ws_dir.join("workflows");
    let entries = crate::testing::load_unique_workspace_workflows(&wf_dir);
    for entry in entries {
        if entry.canonical_name == trimmed || entry.stem == trimmed {
            return entry.canonical_name;
        }
    }
    trimmed.to_string()
}

pub async fn stage_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    target_workflow: &str,
    summary: &str,
    source_trace_id: Option<&str>,
) -> Result<CandidateDetail, String> {
    stage_candidate_internal(
        store,
        marklet_home,
        workspace,
        target_workflow,
        summary,
        source_trace_id,
        None,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn stage_candidate_internal(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    target_workflow: &str,
    summary: &str,
    source_trace_id: Option<&str>,
    revert_of_revision_id: Option<&str>,
    is_snapshot_revert: bool,
) -> Result<CandidateDetail, String> {
    let ws_dir = Path::new(&workspace.path);
    if !ws_dir.is_dir() {
        return Err(format!(
            "workspace directory `{}` does not exist",
            ws_dir.display()
        ));
    }

    let resolved_target = if target_workflow.trim().is_empty() {
        if is_snapshot_revert {
            String::new()
        } else {
            return Err("target_workflow cannot be empty".to_string());
        }
    } else {
        resolve_canonical_workflow_name(ws_dir, target_workflow)
    };

    let candidate_id = format!("cand_{}", uuid::Uuid::new_v4().simple());
    let cand_dir = candidate_dir_path(marklet_home, &workspace.id, &candidate_id)?;
    ensure_candidate_outside_workspace(&cand_dir, ws_dir)?;

    let base_files = collect_workspace_mutable_files(ws_dir)?;
    let base_hashes = compute_file_hashes(&base_files);

    let base_revision_id = store
        .get_latest_revision(&workspace.id)
        .await?
        .filter(|rev| rev.files == base_files)
        .map(|rev| rev.revision.revision_id);

    fs::create_dir_all(&cand_dir).map_err(|e| e.to_string())?;
    if let Err(err) = (|| -> Result<(), String> {
        for (rel, content) in &base_files {
            write_file_under_root(&cand_dir, rel, content)?;
        }
        mirror_readonly_context(ws_dir, &cand_dir)?;
        Ok(())
    })() {
        let _ = remove_candidate_dir(&cand_dir);
        return Err(err);
    }

    let now = Utc::now().to_rfc3339();
    let stored = StoredCandidateRecord {
        candidate_id: candidate_id.clone(),
        workspace_id: workspace.id.clone(),
        target_workflow: resolved_target,
        status: CandidateStatus::Staged,
        summary: summary.trim().to_string(),
        source_trace_id: source_trace_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        revert_of_revision_id: revert_of_revision_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        base_revision_id,
        base_files,
        base_hashes,
        approved_escalation_fingerprint: None,
        diffs: Vec::new(),
        verification: None,
        is_snapshot_revert,
        created_at: now.clone(),
        updated_at: now,
    };

    if let Err(err) = store.insert_candidate(&stored).await {
        let _ = remove_candidate_dir(&cand_dir);
        return Err(err);
    }

    Ok(candidate_detail_from_stored(stored, Vec::new()))
}

pub(crate) async fn load_stored_candidate_checked(
    store: &Arc<TursoStore>,
    workspace_id: &str,
    candidate_id: &str,
) -> Result<StoredCandidateRecord, String> {
    store
        .get_stored_candidate(workspace_id, candidate_id)
        .await?
        .ok_or_else(|| {
            format!("candidate `{candidate_id}` not found in workspace `{workspace_id}`")
        })
}

pub async fn get_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
) -> Result<CandidateDetail, String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    let diffs = if !matches!(
        stored.status,
        CandidateStatus::Promoted | CandidateStatus::Discarded
    ) && cand_dir.is_dir()
    {
        let current = collect_workspace_mutable_files(&cand_dir)?;
        build_candidate_diffs(Some(&cand_dir), &stored.base_files, &current)
    } else {
        stored.diffs.clone()
    };
    Ok(candidate_detail_from_stored(stored, diffs))
}

pub async fn discard_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
) -> Result<(), String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    if stored.status == CandidateStatus::Promoted {
        return Err(format!(
            "cannot discard already promoted candidate `{candidate_id}`"
        ));
    }
    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    remove_candidate_dir(&cand_dir)?;
    let now = Utc::now().to_rfc3339();
    store
        .update_candidate_state(
            workspace_id,
            candidate_id,
            CandidateStatus::Discarded,
            &stored.diffs,
            stored.verification.as_ref(),
            stored.approved_escalation_fingerprint.as_deref(),
            &now,
        )
        .await
}

pub async fn read_candidate_file(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
    rel_path: &str,
) -> Result<String, String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    if stored.status == CandidateStatus::Discarded {
        return Err(format!("candidate `{candidate_id}` has been discarded"));
    }
    let norm = normalize_rel_path(rel_path)?;
    if !is_mutable_rel_path(&norm) && !is_readonly_context_rel_path(&norm) {
        return Err(format!(
            "forbidden_candidate_path: `{norm}` cannot be read from candidate"
        ));
    }
    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    if cand_dir.is_dir() {
        let target = ensure_no_symlink_in_rel_path(&cand_dir, &norm)?;
        if !target.is_file() {
            return Err(format!(
                "file `{norm}` does not exist in candidate `{candidate_id}`"
            ));
        }
        return fs::read_to_string(&target).map_err(|e| e.to_string());
    }
    if stored.status == CandidateStatus::Promoted
        && let Some(rev_id) = stored.candidate_id.as_str().into()
        && let Some(content) = stored
            .diffs
            .iter()
            .find(|d| d.path == norm)
            .and_then(|d| d.after.clone())
    {
        let _ = rev_id;
        return Ok(content);
    }
    Err(format!(
        "candidate directory `{}` is missing",
        cand_dir.display()
    ))
}

pub async fn apply_candidate_changes(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
    files_to_write: &BTreeMap<String, String>,
    files_to_delete: &[String],
) -> Result<CandidateDetail, String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    if matches!(
        stored.status,
        CandidateStatus::Promoted | CandidateStatus::Discarded
    ) {
        return Err(format!(
            "cannot modify candidate `{candidate_id}` in status `{}`",
            stored.status.as_str()
        ));
    }
    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    if !cand_dir.is_dir() {
        return Err(format!(
            "candidate directory `{}` does not exist",
            cand_dir.display()
        ));
    }

    let mut normalized_writes = BTreeMap::new();
    for (raw_path, content) in files_to_write {
        let norm = validate_mutable_rel_path(raw_path)?;
        normalized_writes.insert(norm, content.clone());
    }

    let mut normalized_deletes = Vec::with_capacity(files_to_delete.len());
    for raw_path in files_to_delete {
        let norm = validate_mutable_rel_path(raw_path)?;
        if !normalized_writes.contains_key(&norm) {
            normalized_deletes.push(norm);
        }
    }

    validate_published_workflow_edits(
        &stored.base_files,
        &normalized_writes,
        &normalized_deletes,
    )?;

    for (rel, content) in &normalized_writes {
        write_file_under_root(&cand_dir, rel, content)?;
    }
    for rel in &normalized_deletes {
        remove_file_under_root(&cand_dir, rel)?;
    }

    let current = collect_workspace_mutable_files(&cand_dir)?;
    let diffs = build_candidate_diffs(Some(&cand_dir), &stored.base_files, &current);
    let now = Utc::now().to_rfc3339();
    store
        .update_candidate_state(
            workspace_id,
            candidate_id,
            CandidateStatus::Staged,
            &diffs,
            None,
            stored.approved_escalation_fingerprint.as_deref(),
            &now,
        )
        .await?;

    let mut updated = stored;
    updated.status = CandidateStatus::Staged;
    updated.diffs = diffs.clone();
    updated.verification = None;
    updated.updated_at = now;
    Ok(candidate_detail_from_stored(updated, diffs))
}

pub async fn write_candidate_files(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
    files_to_write: &BTreeMap<String, String>,
) -> Result<CandidateDetail, String> {
    apply_candidate_changes(
        store,
        marklet_home,
        workspace_id,
        candidate_id,
        files_to_write,
        &[],
    )
    .await
}

pub async fn delete_candidate_file(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
    rel_path: &str,
) -> Result<CandidateDetail, String> {
    apply_candidate_changes(
        store,
        marklet_home,
        workspace_id,
        candidate_id,
        &BTreeMap::new(),
        &[rel_path.to_string()],
    )
    .await
}
