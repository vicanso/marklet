use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use marklet_core::config::connections::{
    ensure_workspace_knowledge_dirs, resolve_workspace_or_tilde_path, ConnectionConfig,
    ConnectionKind,
};
use marklet_core::engine::events::RunEvent;
use marklet_core::registry::connections::knowledge::{
    delete_knowledge_document, read_index_status, reindex_connection, search_knowledge,
    upsert_knowledge_document, IndexStatus, KnowledgeDeleteResult, KnowledgeSearchResult,
    KnowledgeUpsertInput, KnowledgeUpsertResult,
};
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::time::Instant;

use crate::workspace_runtime::WorkspaceRuntime;
use crate::DaemonState;

#[derive(Clone)]
struct KnowledgeWatchTarget {
    workspace_id: String,
    connection_name: String,
    canon_dir: PathBuf,
}

fn knowledge_watch_debounce() -> Duration {
    if let Ok(raw) = std::env::var("MARKLET_KNOWLEDGE_WATCH_DEBOUNCE_MS")
        && let Ok(ms) = raw.trim().parse::<u64>()
        && ms >= 50
    {
        return Duration::from_millis(ms);
    }
    Duration::from_secs(2)
}

fn map_knowledge_err(err: String) -> (StatusCode, String) {
    if err.starts_with("unknown_connection:") {
        (StatusCode::NOT_FOUND, err)
    } else if err.starts_with("connection_read_only:") {
        (StatusCode::FORBIDDEN, err)
    } else if err.starts_with("invalid_doc_id:")
        || err.starts_with("connection_kind_mismatch:")
        || err.starts_with("invalid_knowledge_config:")
        || err.starts_with("validation_error:")
    {
        (StatusCode::BAD_REQUEST, err)
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, err)
    }
}

impl DaemonState {
    async fn resolve_knowledge_connection(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<(Arc<WorkspaceRuntime>, ConnectionConfig), (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let conn = rt
            .connections_file
            .connections
            .iter()
            .find(|c| c.name == name)
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("unknown_connection: connection '{name}' not found"),
                )
            })?;
        if conn.kind != ConnectionKind::Knowledge {
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "connection_kind_mismatch: expected knowledge connection (got '{}')",
                    conn.kind.as_str()
                ),
            ));
        }
        Ok((rt, conn))
    }

    pub async fn get_knowledge_index_status(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<IndexStatus, (StatusCode, String)> {
        let (_rt, _conn) = self.resolve_knowledge_connection(workspace_id, name).await?;
        Ok(read_index_status(&self.marklet_home, workspace_id, name))
    }

    pub async fn reindex_knowledge_connection(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<IndexStatus, (StatusCode, String)> {
        let (rt, conn) = self.resolve_knowledge_connection(workspace_id, name).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let status = reindex_connection(
            &self.marklet_home,
            workspace_id,
            ws_dir,
            &conn,
            &rt.models,
            &rt.resolver,
            &rt.redactor,
        )
        .await
        .map_err(map_knowledge_err)?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(status)
    }

    pub async fn search_knowledge_preview(
        &self,
        workspace_id: &str,
        name: &str,
        query: &str,
        top_k: Option<usize>,
        path_prefix: Option<&str>,
    ) -> Result<KnowledgeSearchResult, (StatusCode, String)> {
        let (rt, conn) = self.resolve_knowledge_connection(workspace_id, name).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        search_knowledge(
            &self.marklet_home,
            workspace_id,
            ws_dir,
            &conn,
            &rt.models,
            &rt.resolver,
            &rt.redactor,
            query,
            top_k,
            path_prefix,
            false,
        )
        .await
        .map_err(map_knowledge_err)
    }

    pub async fn upsert_knowledge_doc(
        &self,
        workspace_id: &str,
        name: &str,
        input: KnowledgeUpsertInput,
    ) -> Result<KnowledgeUpsertResult, (StatusCode, String)> {
        let (rt, conn) = self.resolve_knowledge_connection(workspace_id, name).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let res = upsert_knowledge_document(
            &self.marklet_home,
            workspace_id,
            ws_dir,
            &conn,
            &rt.models,
            &rt.resolver,
            &rt.redactor,
            input,
        )
        .await
        .map_err(map_knowledge_err)?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(res)
    }

    pub async fn delete_knowledge_doc(
        &self,
        workspace_id: &str,
        name: &str,
        doc_id: &str,
    ) -> Result<KnowledgeDeleteResult, (StatusCode, String)> {
        let (rt, conn) = self.resolve_knowledge_connection(workspace_id, name).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let res = delete_knowledge_document(
            &self.marklet_home,
            workspace_id,
            ws_dir,
            &conn,
            &rt.models,
            &rt.resolver,
            &rt.redactor,
            doc_id,
        )
        .await
        .map_err(map_knowledge_err)?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(res)
    }

    /// Triggers asynchronous indexing for every `knowledge` connection in `rt`.
    pub(crate) fn spawn_workspace_knowledge_indexing(
        &self,
        workspace_id: String,
        rt: Arc<WorkspaceRuntime>,
    ) {
        let has_kb = rt
            .connections_file
            .connections
            .iter()
            .any(|c| c.kind == ConnectionKind::Knowledge);
        if !has_kb || self.shutdown_done.load(Ordering::SeqCst) {
            return;
        }
        let marklet_home = self.marklet_home.clone();
        let events_tx = self.events_tx.clone();
        let shutdown_done = self.shutdown_done.clone();
        tokio::spawn(async move {
            let ws_dir = PathBuf::from(&rt.workspace.path);
            for conn in &rt.connections_file.connections {
                if conn.kind != ConnectionKind::Knowledge || shutdown_done.load(Ordering::SeqCst) {
                    continue;
                }
                if reindex_connection(
                    &marklet_home,
                    &workspace_id,
                    &ws_dir,
                    conn,
                    &rt.models,
                    &rt.resolver,
                    &rt.redactor,
                )
                .await
                .is_ok()
                {
                    let _ = events_tx.send(RunEvent::WorkspaceChanged {
                        workspace_id: workspace_id.clone(),
                    });
                }
            }
        });
    }

    pub(crate) async fn refresh_knowledge_watchers(&self) {
        if !self.knowledge_watcher_started.load(Ordering::SeqCst) {
            return;
        }
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if self.knowledge_watcher_tx.send(ack_tx).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
        }
    }

    async fn collect_knowledge_watch_targets(&self) -> (Vec<PathBuf>, Vec<KnowledgeWatchTarget>) {
        let runtimes: Vec<Arc<WorkspaceRuntime>> = {
            let guard = self.runtimes.read().await;
            guard.values().cloned().collect()
        };
        let mut watch_dirs = HashSet::new();
        let mut targets = Vec::new();
        for rt in runtimes {
            let ws_dir = Path::new(&rt.workspace.path);
            for conn in &rt.connections_file.connections {
                if conn.kind != ConnectionKind::Knowledge {
                    continue;
                }
                ensure_workspace_knowledge_dirs(ws_dir, conn);
                let mut raw_dirs: Vec<String> = conn.sources.iter().map(|s| s.path.clone()).collect();
                if let Some(ingest) = conn.effective_ingest_dir() {
                    raw_dirs.push(ingest);
                }
                for raw in raw_dirs {
                    if let Ok(resolved) = resolve_workspace_or_tilde_path(ws_dir, &raw)
                        && resolved.is_dir()
                    {
                        let canon = std::fs::canonicalize(&resolved).unwrap_or(resolved);
                        watch_dirs.insert(canon.clone());
                        targets.push(KnowledgeWatchTarget {
                            workspace_id: rt.workspace.id.clone(),
                            connection_name: conn.name.clone(),
                            canon_dir: canon,
                        });
                    }
                }
            }
        }
        let mut dirs: Vec<PathBuf> = watch_dirs.into_iter().collect();
        dirs.sort();
        (dirs, targets)
    }

    /// Watches knowledge source directories and triggers debounced (2s) incremental reindexing.
    pub async fn start_knowledge_watcher(self: &Arc<Self>) {
        let Some(mut reload_rx) = self
            .knowledge_watcher_rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
        else {
            return;
        };
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._knowledge_watcher_stop.write().await;
            *guard = Some(stop_tx);
        }

        let (fs_tx, mut fs_rx) =
            tokio::sync::mpsc::unbounded_channel::<notify::Result<notify::Event>>();
        let (init_dirs, mut targets) = self.collect_knowledge_watch_targets().await;
        let mut active_watcher = build_knowledge_notify_watcher(&init_dirs, &fs_tx);
        self.knowledge_watcher_started.store(true, Ordering::SeqCst);

        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut pending: HashMap<(String, String), Instant> = HashMap::new();
            let debounce = knowledge_watch_debounce();

            loop {
                let next_deadline = pending.values().copied().min();
                let sleep_fut = async {
                    match next_deadline {
                        Some(dl) => tokio::time::sleep_until(dl).await,
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    _ = &mut stop_rx => break,
                    ack = reload_rx.recv() => {
                        let Some(ack_tx) = ack else { break; };
                        let Some(state) = state_weak.upgrade() else { break; };
                        let (new_dirs, new_targets) = state.collect_knowledge_watch_targets().await;
                        targets = new_targets;
                        drop(active_watcher.take());
                        active_watcher = build_knowledge_notify_watcher(&new_dirs, &fs_tx);
                        let _ = ack_tx.send(());
                    }
                    maybe_evt = fs_rx.recv() => {
                        let Some(Ok(evt)) = maybe_evt else {
                            if maybe_evt.is_none() {
                                break;
                            }
                            continue;
                        };
                        if !matches!(evt.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
                            continue;
                        }
                        let dl = Instant::now() + debounce;
                        for p in evt.paths {
                            let canon_p = std::fs::canonicalize(&p).unwrap_or(p);
                            for t in &targets {
                                if let Ok(rel) = canon_p.strip_prefix(&t.canon_dir)
                                    && !rel.components().any(|c| {
                                        c.as_os_str().to_str().is_some_and(|s| s.starts_with('.'))
                                    })
                                {
                                    pending.insert(
                                        (t.workspace_id.clone(), t.connection_name.clone()),
                                        dl,
                                    );
                                }
                            }
                        }
                    }
                    _ = sleep_fut, if next_deadline.is_some() => {
                        let now = Instant::now();
                        let due: Vec<(String, String)> = pending
                            .iter()
                            .filter(|(_, dl)| **dl <= now)
                            .map(|(k, _)| k.clone())
                            .collect();
                        for key in due {
                            pending.remove(&key);
                            let Some(state) = state_weak.upgrade() else {
                                return;
                            };
                            if state.shutdown_done.load(Ordering::SeqCst) {
                                return;
                            }
                            let _ = state.reindex_knowledge_connection(&key.0, &key.1).await;
                        }
                    }
                }
            }
            drop(active_watcher);
        });
    }
}

fn build_knowledge_notify_watcher(
    watch_dirs: &[PathBuf],
    fs_tx: &tokio::sync::mpsc::UnboundedSender<notify::Result<notify::Event>>,
) -> Option<notify::RecommendedWatcher> {
    if watch_dirs.is_empty() {
        return None;
    }
    let tx = fs_tx.clone();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .ok()?;
    for dir in watch_dirs {
        if dir.is_dir() {
            let _ = watcher.watch(dir, RecursiveMode::Recursive);
        }
    }
    Some(watcher)
}
