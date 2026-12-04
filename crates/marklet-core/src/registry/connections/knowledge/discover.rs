use std::collections::HashSet;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::config::connections::{
    ensure_workspace_knowledge_dirs, is_workspace_relative_source_path,
    resolve_workspace_or_tilde_path, ConnectionConfig,
};

use super::index::IndexFailure;

pub(super) struct DiscoveredFile {
    pub rel_path: String,
    pub abs_path: PathBuf,
}

/// Discovers supported knowledge files across all configured `sources` and `effective_ingest_dir`.
pub(super) fn discover_knowledge_files(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
) -> (Vec<DiscoveredFile>, Vec<IndexFailure>) {
    ensure_workspace_knowledge_dirs(workspace_dir, conn);
    let mut files = Vec::new();
    let mut failures = Vec::new();
    let mut seen_canon: HashSet<PathBuf> = HashSet::new();

    for src in &conn.sources {
        let base_dir = match resolve_workspace_or_tilde_path(workspace_dir, &src.path) {
            Ok(p) => p,
            Err(e) => {
                failures.push(IndexFailure {
                    path: src.path.clone(),
                    error: e,
                });
                continue;
            }
        };
        if !base_dir.exists() {
            if !is_workspace_relative_source_path(&src.path) {
                failures.push(IndexFailure {
                    path: src.path.clone(),
                    error: format!("source directory `{}` does not exist", base_dir.display()),
                });
            }
            continue;
        }
        if !base_dir.is_dir() {
            failures.push(IndexFailure {
                path: src.path.clone(),
                error: format!("source path `{}` is not a directory", base_dir.display()),
            });
            continue;
        }
        let globset = match build_globset(&src.include) {
            Ok(gs) => gs,
            Err(e) => {
                failures.push(IndexFailure {
                    path: src.path.clone(),
                    error: e,
                });
                continue;
            }
        };
        walk_dir_collect(
            workspace_dir,
            &base_dir,
            &base_dir,
            globset.as_ref(),
            false,
            &mut seen_canon,
            &mut files,
        );
    }

    if let Some(raw_ingest) = conn.effective_ingest_dir()
        && let Ok(ingest_dir) = resolve_workspace_or_tilde_path(workspace_dir, &raw_ingest)
        && ingest_dir.is_dir()
    {
        walk_dir_collect(
            workspace_dir,
            &ingest_dir,
            &ingest_dir,
            None,
            true,
            &mut seen_canon,
            &mut files,
        );
    }

    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    (files, failures)
}

fn build_globset(patterns: &[String]) -> Result<Option<GlobSet>, String> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let trimmed = pat.trim();
        if trimmed.is_empty() {
            continue;
        }
        let glob = Glob::new(trimmed).map_err(|e| format!("invalid glob `{trimmed}`: {e}"))?;
        builder.add(glob);
    }
    builder
        .build()
        .map(Some)
        .map_err(|e| format!("failed to compile globs: {e}"))
}

fn walk_dir_collect(
    workspace_dir: &Path,
    source_root: &Path,
    cur: &Path,
    globset: Option<&GlobSet>,
    markdown_only: bool,
    seen_canon: &mut HashSet<PathBuf>,
    out: &mut Vec<DiscoveredFile>,
) {
    let Ok(entries) = std::fs::read_dir(cur) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.starts_with('.')
            {
                continue;
            }
            walk_dir_collect(
                workspace_dir,
                source_root,
                &path,
                globset,
                markdown_only,
                seen_canon,
                out,
            );
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let supported = if markdown_only {
            matches!(ext.as_str(), "md" | "markdown")
        } else {
            matches!(ext.as_str(), "md" | "markdown" | "txt" | "pdf")
        };
        if !supported {
            continue;
        }
        let source_rel = path
            .strip_prefix(source_root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(gs) = globset
            && !gs.is_match(&source_rel)
        {
            continue;
        }
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_canon.insert(canon) {
            continue;
        }
        let rel_path = path
            .strip_prefix(workspace_dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or(source_rel);
        out.push(DiscoveredFile {
            rel_path,
            abs_path: path,
        });
    }
}
