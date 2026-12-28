use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use crate::config::workflow::{parse_workflow_markdown, ParsedWorkflow, WorkflowDiagnostic};

#[derive(Clone)]
pub struct WorkflowFileEntry {
    pub file_name: String,
    pub stem: String,
    pub resolved_name: String,
    pub len: u64,
    pub modified: Option<SystemTime>,
    pub parsed: Result<Arc<ParsedWorkflow>, Arc<[WorkflowDiagnostic]>>,
}

#[derive(Clone, Default)]
pub struct WorkflowDirSnapshot {
    pub fingerprint: Vec<(String, u64, Option<SystemTime>)>,
    pub entries: Vec<WorkflowFileEntry>,
    pub workflows: Vec<Arc<ParsedWorkflow>>,
    pub resolved_names: Vec<String>,
    pub available_workflows: HashSet<String>,
    pub workflow_contracts: HashMap<String, ParsedWorkflow>,
}

impl WorkflowDirSnapshot {
    pub(crate) fn from_workflows_in_memory(
        items: impl IntoIterator<Item = ParsedWorkflow>,
    ) -> Self {
        let mut entries = Vec::new();
        let mut workflows = Vec::new();
        let mut resolved_names = Vec::new();
        let mut available_workflows = HashSet::new();
        let mut workflow_contracts = HashMap::new();

        for wf in items {
            let name = wf.name.trim().to_string();
            let file_name = if name.is_empty() {
                "untitled.md".to_string()
            } else {
                format!("{name}.md")
            };
            let stem = name.clone();
            if !name.is_empty() {
                available_workflows.insert(name.clone());
                workflow_contracts.insert(name.clone(), wf.clone());
            }
            let arc = Arc::new(wf);
            entries.push(WorkflowFileEntry {
                file_name,
                stem,
                resolved_name: name.clone(),
                len: 0,
                modified: None,
                parsed: Ok(Arc::clone(&arc)),
            });
            resolved_names.push(name);
            workflows.push(arc);
        }

        Self {
            fingerprint: Vec::new(),
            entries,
            workflows,
            resolved_names,
            available_workflows,
            workflow_contracts,
        }
    }
}

/// Thread-safe synchronous `(file_name, len, mtime)` incremental cache for `workflows/*.md`.
///
/// Retains both parsed `Workflow`s and Markdown/frontmatter syntax errors; reuses per-file
/// `Arc<ParsedWorkflow>` entries across edits to sibling files.
#[derive(Clone, Default)]
pub struct WorkflowDirCache {
    inner: Arc<RwLock<HashMap<PathBuf, Arc<WorkflowDirSnapshot>>>>,
}

impl WorkflowDirCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Process-wide cache used when callers call `WorkspaceSnapshot::from_disk`.
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<WorkflowDirCache> = OnceLock::new();
        GLOBAL.get_or_init(Self::new)
    }

    pub fn invalidate(&self, workflows_dir: &Path) {
        if let Ok(mut guard) = self.inner.write() {
            guard.remove(workflows_dir);
            if let Ok(canon) = workflows_dir.canonicalize() {
                guard.remove(&canon);
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.write() {
            guard.clear();
        }
    }

    pub fn load(&self, workflows_dir: &Path) -> Arc<WorkflowDirSnapshot> {
        let Ok(read_entries) = std::fs::read_dir(workflows_dir) else {
            return Arc::new(WorkflowDirSnapshot::default());
        };

        let mut files: Vec<(String, PathBuf, u64, Option<SystemTime>)> = Vec::new();
        for entry in read_entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            let Some(file_name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let meta = entry.metadata().ok();
            let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = meta.and_then(|m| m.modified().ok());
            files.push((file_name, path, len, modified));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let fingerprint: Vec<(String, u64, Option<SystemTime>)> = files
            .iter()
            .map(|(n, _, l, m)| (n.clone(), *l, *m))
            .collect();

        let previous = {
            let guard = self.inner.read().ok();
            if let Some(ref map) = guard
                && let Some(hit) = map.get(workflows_dir)
            {
                if hit.fingerprint == fingerprint {
                    return Arc::clone(hit);
                }
                Some(Arc::clone(hit))
            } else {
                None
            }
        };

        let mut prev_by_name: HashMap<&str, &WorkflowFileEntry> = HashMap::new();
        if let Some(ref prev_snap) = previous {
            for e in &prev_snap.entries {
                prev_by_name.insert(e.file_name.as_str(), e);
            }
        }

        let mut entries = Vec::with_capacity(files.len());
        let mut workflows = Vec::with_capacity(files.len());
        let mut resolved_names = Vec::with_capacity(files.len());
        let mut available_workflows = HashSet::new();
        let mut workflow_contracts = HashMap::new();

        for (file_name, path, len, modified) in files {
            let stem = file_name.trim_end_matches(".md").to_string();
            available_workflows.insert(stem.clone());

            let cached_entry = prev_by_name
                .get(file_name.as_str())
                .filter(|prev| prev.len == len && prev.modified == modified)
                .map(|prev| (*prev).clone());

            let file_entry = if let Some(hit) = cached_entry {
                hit
            } else {
                let raw = std::fs::read_to_string(&path).unwrap_or_default();
                match parse_workflow_markdown(&raw) {
                    Ok(parsed) => {
                        let resolved_name = if parsed.name.trim().is_empty() {
                            stem.clone()
                        } else {
                            parsed.name.clone()
                        };
                        WorkflowFileEntry {
                            file_name,
                            stem: stem.clone(),
                            resolved_name,
                            len,
                            modified,
                            parsed: Ok(Arc::new(parsed)),
                        }
                    }
                    Err(diags) => WorkflowFileEntry {
                        file_name,
                        stem: stem.clone(),
                        resolved_name: stem.clone(),
                        len,
                        modified,
                        parsed: Err(Arc::from(diags)),
                    },
                }
            };

            if let Ok(ref parsed_arc) = file_entry.parsed {
                let parsed = parsed_arc.as_ref();
                if !parsed.name.trim().is_empty() {
                    available_workflows.insert(parsed.name.clone());
                    workflow_contracts.insert(parsed.name.clone(), parsed.clone());
                }
                workflow_contracts
                    .entry(stem)
                    .or_insert_with(|| parsed.clone());
                resolved_names.push(file_entry.resolved_name.clone());
                workflows.push(Arc::clone(parsed_arc));
            }
            entries.push(file_entry);
        }

        let built = Arc::new(WorkflowDirSnapshot {
            fingerprint,
            entries,
            workflows,
            resolved_names,
            available_workflows,
            workflow_contracts,
        });

        if let Ok(mut guard) = self.inner.write() {
            if guard.len() >= 128 {
                guard.clear();
            }
            guard.insert(workflows_dir.to_path_buf(), Arc::clone(&built));
        }

        built
    }
}
