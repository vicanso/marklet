use std::collections::HashSet;
use std::path::{Path, PathBuf};

use marklet_core::config::workflow::{compile_trigger_glob, expand_tilde_path, TriggerGlobRegex};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub(crate) struct CompiledWatchMatcher {
    pub(crate) base_canon: PathBuf,
    pub(crate) regex: TriggerGlobRegex,
    pub(crate) allows_hidden_internal: bool,
}

pub(crate) struct CompiledFileWatch {
    pub(crate) workspace_id: String,
    pub(crate) ws_canon: PathBuf,
    pub(crate) workflow_name: String,
    pub(crate) trigger_id: String,
    pub(crate) events: HashSet<String>,
    pub(crate) debounce_ms: u64,
    pub(crate) matchers: Vec<CompiledWatchMatcher>,
}

pub(crate) struct PendingFileWatchEvent {
    pub(crate) deadline: tokio::time::Instant,
    pub(crate) workspace_id: String,
    pub(crate) workflow_name: String,
    pub(crate) trigger_id: String,
    pub(crate) event_kind: String,
    pub(crate) path: String,
    pub(crate) effective_path: String,
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ba = *a.get(i).unwrap_or(&0);
        let bb = *b.get(i).unwrap_or(&0);
        diff |= ba ^ bb;
    }
    std::hint::black_box(diff) == 0
}

pub(crate) fn canonicalize_event_path(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return c;
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(cp) = parent.canonicalize() {
            return cp.join(name);
        }
    }
    p.to_path_buf()
}

pub(crate) fn map_notify_event_kind(kind: &EventKind) -> Option<&'static str> {
    match kind {
        EventKind::Create(_) => Some("create"),
        EventKind::Modify(notify::event::ModifyKind::Name(
            notify::event::RenameMode::From,
        )) => Some("delete"),
        EventKind::Modify(_) => Some("modify"),
        EventKind::Remove(_) => Some("delete"),
        _ => None,
    }
}

pub(crate) fn compile_watch_pattern(
    ws_dir: &Path,
    ws_canon: &Path,
    raw_pattern: &str,
) -> Option<(PathBuf, CompiledWatchMatcher)> {
    let trimmed = raw_pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slash_norm = trimmed.replace('\\', "/");
    let allows_hidden_internal = slash_norm.starts_with(".marklet")
        || slash_norm.starts_with("./.marklet")
        || slash_norm.starts_with(".git")
        || slash_norm.starts_with("./.git");
    let is_tilde = slash_norm == "~" || slash_norm.starts_with("~/");
    let is_abs = Path::new(trimmed).is_absolute() || slash_norm.starts_with('/');

    if !is_tilde && !is_abs {
        let regex = compile_trigger_glob(trimmed).ok()?;
        let watch_dir = if ws_canon.exists() {
            ws_canon.to_path_buf()
        } else {
            ws_dir.to_path_buf()
        };
        return Some((
            watch_dir,
            CompiledWatchMatcher {
                base_canon: ws_canon.to_path_buf(),
                regex,
                allows_hidden_internal,
            },
        ));
    }

    let expanded = expand_tilde_path(trimmed);
    let mut prefix = PathBuf::new();
    let mut glob_parts: Vec<String> = Vec::new();
    let mut hit_wildcard = false;

    for comp in expanded.components() {
        match comp {
            std::path::Component::Prefix(p) => prefix.push(p.as_os_str()),
            std::path::Component::RootDir => prefix.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if hit_wildcard {
                    glob_parts.push("..".to_string());
                } else {
                    prefix.push("..");
                }
            }
            std::path::Component::Normal(s) => {
                let s_str = s.to_string_lossy();
                if hit_wildcard || s_str.contains('*') || s_str.contains('?') || s_str.contains('[') {
                    hit_wildcard = true;
                    glob_parts.push(s_str.to_string());
                } else {
                    prefix.push(s);
                }
            }
        }
    }

    if !hit_wildcard {
        if let Some(name) = prefix.file_name().map(|n| n.to_string_lossy().to_string()) {
            glob_parts.push(name);
            prefix.pop();
        }
    }

    while !prefix.exists() {
        let Some(name) = prefix.file_name().map(|n| n.to_string_lossy().to_string()) else {
            break;
        };
        glob_parts.insert(0, name);
        if !prefix.pop() {
            break;
        }
    }

    if !prefix.exists() || glob_parts.is_empty() {
        return None;
    }

    let watch_canon = canonicalize_event_path(&prefix);
    let rel_glob = glob_parts.join("/");
    let regex = compile_trigger_glob(&rel_glob).ok()?;
    Some((
        watch_canon.clone(),
        CompiledWatchMatcher {
            base_canon: watch_canon,
            regex,
            allows_hidden_internal: true,
        },
    ))
}

pub(crate) fn build_trigger_notify_watcher(
    dirs: &[PathBuf],
    fs_tx: &tokio::sync::mpsc::UnboundedSender<notify::Result<notify::Event>>,
) -> Option<RecommendedWatcher> {
    if dirs.is_empty() {
        return None;
    }
    let tx = fs_tx.clone();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .ok()?;
    for dir in dirs {
        if dir.exists() {
            let _ = watcher.watch(dir, RecursiveMode::Recursive);
        }
    }
    Some(watcher)
}
