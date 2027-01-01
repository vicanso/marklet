use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use marklet_core::config::connections::{load_connections_yaml, ConnectionConfig};
use marklet_core::config::workflow::DiagnosticSeverity;
use marklet_core::engine::events::{RunEvent, RunOrigin};
use marklet_core::panels::{
    discover_workspace_panels, load_single_panel_bundle, next_panel_epoch, starter_panel_template,
    validate_panel_name, PanelDiagnostic, PanelHostCallbacks, PanelRuntimeDeps,
    PanelSessionHandle, PanelStateSnapshot, PanelViewportState, PanelWorkbenchState,
    PanelWorkflowSummary,
};
use marklet_core::registry::ts_types::write_marklet_env_dts;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::types::{RunConversationInput, StartRunRequest};
use crate::DaemonState;

/// Panel entry returned by `GET /api/v1/workspaces/:id/panels`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonPanelEntry {
    pub name: String,
    pub file_name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub icon: String,
    pub order: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_width: Option<u32>,
    #[serde(default)]
    pub connections: Vec<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub diagnostics: Vec<PanelDiagnostic>,
    pub has_errors: bool,
    pub mounted: bool,
}

/// Source code and static validation response for a single panel file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelSourceResponse {
    pub name: String,
    pub file_name: String,
    pub content: String,
    #[serde(default)]
    pub diagnostics: Vec<PanelDiagnostic>,
}

/// Workspace + panel identifier used to keep detached/standalone panel sessions alive across
/// main-window workspace switches, tray hides, and partial disposes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PanelSessionKey {
    pub workspace_id: String,
    pub panel_name: String,
}

pub(crate) fn keep_panels_set(keys: &[PanelSessionKey]) -> HashSet<(String, String)> {
    keys.iter()
        .filter_map(|k| {
            let ws = k.workspace_id.trim();
            let panel = k.panel_name.trim();
            if ws.is_empty() || panel.is_empty() {
                None
            } else {
                Some((ws.to_string(), panel.to_string()))
            }
        })
        .collect()
}

struct DaemonPanelHost(Weak<DaemonState>);

impl PanelHostCallbacks for DaemonPanelHost {
    fn list_workflows(
        &self,
        workspace_id: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PanelWorkflowSummary>, String>> + Send + '_>> {
        let weak = self.0.clone();
        Box::pin(async move {
            let state = weak
                .upgrade()
                .ok_or_else(|| "daemon state shut down".to_string())?;
            let list = state.list_workflows(&workspace_id).await?;
            Ok(list
                .into_iter()
                .map(|w| PanelWorkflowSummary {
                    name: w.name,
                    title: w.title,
                    description: w.description,
                })
                .collect())
        })
    }

    fn start_workflow_run(
        &self,
        workspace_id: String,
        panel_name: String,
        workflow_name: String,
        input: Value,
        conversation_key: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        let weak = self.0.clone();
        Box::pin(async move {
            let state = weak
                .upgrade()
                .ok_or_else(|| "daemon state shut down".to_string())?;
            let conversation = conversation_key
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .map(|key| RunConversationInput { key });
            let rec = state
                .start_run(StartRunRequest {
                    workspace_id,
                    workflow_name,
                    input,
                    session_id: None,
                    source: "panel".to_string(),
                    origin: Some(RunOrigin {
                        kind: "manual".to_string(),
                        trigger_id: Some(format!("panel:{panel_name}")),
                        catch_up: false,
                    }),
                    actor: None,
                    conversation,
                })
                .await?;
            Ok(json!({
                "traceId": rec.trace_id,
                "sessionId": rec.session_id,
                "status": rec.status.as_str(),
            }))
        })
    }

    fn on_snapshot_updated(&self, workspace_id: String, panel_name: String, revision: u64) {
        if let Some(state) = self.0.upgrade() {
            let _ = state.events_tx.send(RunEvent::PanelUpdated {
                workspace_id,
                panel_name,
                revision,
            });
        }
    }

    fn on_widget_updated(&self, workspace_id: String, widget_id: Option<String>) {
        if let Some(state) = self.0.upgrade() {
            let _ = state.events_tx.send(RunEvent::WidgetUpdated {
                workspace_id,
                widget_id,
            });
        }
    }
}

fn join_error_diagnostics(diags: &[PanelDiagnostic]) -> Option<String> {
    let msgs: Vec<String> = diags
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    if msgs.is_empty() {
        None
    } else {
        Some(msgs.join("\n"))
    }
}

fn error_snapshot(panel_name: &str, paused: bool, message: String) -> PanelStateSnapshot {
    PanelStateSnapshot {
        panel_name: panel_name.to_string(),
        epoch: next_panel_epoch(),
        revision: 1,
        mounted: false,
        paused,
        root: None,
        error: Some(message),
        logs: Vec::new(),
        nav_commands: Vec::new(),
    }
}

const PANEL_IDLE_DISPOSE_AFTER: Duration = Duration::from_secs(180);
const PANEL_IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

impl DaemonState {
    /// Subscribes to daemon `RunEvent`s, forwards matching updates to unpaused panels, and
    /// periodically sweeps paused idle panels.
    pub(crate) async fn start_panel_event_forwarder(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._panel_events_stop.write().await;
            if let Some(prev) = guard.take() {
                let _ = prev.send(());
            }
            *guard = Some(stop_tx);
        }

        let mut rx = self.events_tx.subscribe();
        let state_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut idle_sweep = tokio::time::interval(PANEL_IDLE_SWEEP_INTERVAL);
            idle_sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            idle_sweep.tick().await;
            let mut sweep_ticks: u64 = 0;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = idle_sweep.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        sweep_ticks = sweep_ticks.wrapping_add(1);
                        let disposed = state.dispose_idle_paused_panels(PANEL_IDLE_DISPOSE_AFTER).await;
                        let evicted = marklet_core::registry::evict_idle_sandbox_runtimes();
                        if disposed > 0
                            || evicted > 0
                            || (sweep_ticks % 3 == 0
                                && state.supervisor.active_run_count() == 0)
                        {
                            marklet_core::memory::reclaim_process_memory();
                        }
                    }
                    res = rx.recv() => {
                        match res {
                            Ok(evt) => {
                                let ws_id = match &evt {
                                    RunEvent::RunStarted { run }
                                    | RunEvent::RunFinished { run, .. } => {
                                        Some(run.workspace_id.as_str())
                                    }
                                    RunEvent::ApprovalRequested { approval, .. }
                                    | RunEvent::ApprovalResolved { approval } => {
                                        Some(approval.workspace_id.as_str())
                                    }
                                    RunEvent::RunRecovered { workspace_id, .. } => {
                                        Some(workspace_id.as_str())
                                    }
                                    _ => None,
                                };
                                let Some(ws_id) = ws_id else {
                                    continue;
                                };
                                let Some(state) = state_weak.upgrade() else {
                                    break;
                                };
                                let targets: Vec<PanelSessionHandle> = {
                                    let guard = state.panel_sessions.read().await;
                                    guard
                                        .iter()
                                        .filter(|((w, _), sess)| {
                                            w == ws_id
                                                && !sess.is_paused()
                                                && sess.accepts_run_event(&evt)
                                        })
                                        .map(|(_, sess)| sess.clone())
                                        .collect()
                                };
                                if targets.is_empty() {
                                    continue;
                                }
                                let Ok(evt_json) = serde_json::to_string(&evt) else {
                                    continue;
                                };
                                for sess in targets {
                                    sess.notify_run_event(evt_json.clone());
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    /// Lists discovered `panels/*.tsx` metadata and static validation diagnostics for `workspace_id`.
    pub async fn list_workspace_panels(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<DaemonPanelEntry>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = PathBuf::from(&rt.workspace.path);
        let conn_file =
            load_connections_yaml(&ws_dir).unwrap_or_else(|_| rt.connections_file.clone());
        let (bundles, all_diags) = discover_workspace_panels(&ws_dir, &conn_file);
        let mut diags_by_panel: HashMap<String, Vec<PanelDiagnostic>> = HashMap::new();
        for d in all_diags {
            diags_by_panel
                .entry(d.panel_name.clone())
                .or_default()
                .push(d);
        }

        let mounted_names: std::collections::HashSet<String> = {
            let guard = self.panel_sessions.read().await;
            guard
                .keys()
                .filter(|(w, _)| w == workspace_id)
                .map(|(_, n)| n.clone())
                .collect()
        };

        Ok(bundles
            .into_iter()
            .map(|b| {
                let m = b.meta;
                let diagnostics = diags_by_panel.remove(&m.name).unwrap_or_default();
                let has_errors = diagnostics
                    .iter()
                    .any(|d| d.severity == DiagnosticSeverity::Error);
                let mounted = mounted_names.contains(&m.name);
                DaemonPanelEntry {
                    name: m.name,
                    file_name: m.file_name,
                    title: m.title,
                    description: m.description,
                    icon: m.icon,
                    order: m.order,
                    default_width: m.default_width,
                    connections: m.connections,
                    allowed_hosts: m.allowed_hosts,
                    diagnostics,
                    has_errors,
                    mounted,
                }
            })
            .collect())
    }

    /// Disposes all live sessions belonging to workspaces other than `keep_workspace_id`,
    /// preserving any explicitly protected detached/active sessions in `keep_panels`.
    async fn dispose_other_workspace_panels(
        &self,
        keep_workspace_id: &str,
        keep_panels: &HashSet<(String, String)>,
    ) {
        let stale: Vec<PanelSessionHandle> = {
            let mut guard = self.panel_sessions.write().await;
            let keys: Vec<(String, String)> = guard
                .keys()
                .filter(|k| k.0 != keep_workspace_id && !keep_panels.contains(*k))
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        for sess in stale {
            sess.dispose();
        }
    }

    /// Lazily compiles and mounts a Workspace Panel sandbox, or updates & returns the live session snapshot.
    pub async fn mount_workspace_panel(
        self: &Arc<Self>,
        workspace_id: &str,
        name: &str,
        workbench: Option<PanelWorkbenchState>,
        viewport: Option<PanelViewportState>,
        paused: bool,
        keep_panels: &[PanelSessionKey],
    ) -> Result<PanelStateSnapshot, String> {
        validate_panel_name(name)?;
        let rt = self.ensure_runtime(workspace_id).await?;
        let key = (workspace_id.to_string(), name.to_string());
        let mut keep_set = keep_panels_set(keep_panels);
        keep_set.insert(key.clone());

        self.dispose_other_workspace_panels(workspace_id, &keep_set)
            .await;
        {
            let mut active_ws = self.active_panel_workspace.write().await;
            *active_ws = Some(workspace_id.to_string());
        }
        if let Some(ref wb) = workbench {
            let mut wb_map = self.active_panel_workbench.write().await;
            wb_map.insert(workspace_id.to_string(), wb.clone());
        }

        if let Some(existing) = self.panel_sessions.read().await.get(&key).cloned() {
            existing.set_paused(paused);
            match (workbench, viewport) {
                (Some(wb), Some(vp)) => {
                    let _ = existing.update_workbench(wb).await;
                    return existing.update_viewport(vp).await;
                }
                (Some(wb), None) => {
                    return existing.update_workbench(wb).await;
                }
                (None, Some(vp)) => {
                    return existing.update_viewport(vp).await;
                }
                (None, None) => {
                    return existing.get_snapshot().await;
                }
            }
        }

        let ws_dir = PathBuf::from(&rt.workspace.path);
        let conn_file =
            load_connections_yaml(&ws_dir).unwrap_or_else(|_| rt.connections_file.clone());
        let (bundle, diags) = match load_single_panel_bundle(&ws_dir, name, &conn_file) {
            Ok(pair) => pair,
            Err(diag) => {
                if diag.code == "PANEL_NOT_FOUND" || diag.code == "INVALID_PANEL_NAME" {
                    return Err(diag.message);
                }
                return Ok(error_snapshot(
                    name,
                    paused,
                    format!("[{}] {}", diag.code, diag.message),
                ));
            }
        };
        if let Some(err_msg) = join_error_diagnostics(&diags) {
            return Ok(error_snapshot(name, paused, err_msg));
        }

        let allowed_connections: BTreeMap<String, ConnectionConfig> = conn_file
            .connections
            .iter()
            .filter(|c| bundle.meta.connections.iter().any(|n| n == &c.name))
            .map(|c| (c.name.clone(), c.clone()))
            .collect();

        let initial_wb = match workbench {
            Some(wb) => wb,
            None => self
                .active_panel_workbench
                .read()
                .await
                .get(workspace_id)
                .cloned()
                .unwrap_or_default(),
        };

        let deps = PanelRuntimeDeps {
            workspace_id: workspace_id.to_string(),
            workspace_dir: ws_dir,
            marklet_home: self.marklet_home.clone(),
            workspace_config: rt.workspace_config.clone(),
            connections: allowed_connections,
            resolver: (*rt.resolver).clone(),
            redactor: (*rt.redactor).clone(),
            store: self.store.clone(),
            rt_handle: tokio::runtime::Handle::current(),
            callbacks: Arc::new(DaemonPanelHost(Arc::downgrade(self))),
        };

        let initial_vp = viewport.unwrap_or_default();
        let handle = PanelSessionHandle::spawn_with_viewport(bundle, deps, initial_wb, initial_vp);
        handle.set_paused(paused);
        let snap = handle.latest_snapshot();
        {
            let mut guard = self.panel_sessions.write().await;
            if let Some(prev) = guard.insert(key, handle) {
                prev.dispose();
            }
        }
        Ok(snap)
    }

    /// Disposes any existing VM session for `(workspace_id, name)` and remounts from disk.
    pub async fn reload_workspace_panel(
        self: &Arc<Self>,
        workspace_id: &str,
        name: &str,
        workbench: Option<PanelWorkbenchState>,
        viewport: Option<PanelViewportState>,
        paused: bool,
        keep_panels: &[PanelSessionKey],
    ) -> Result<PanelStateSnapshot, String> {
        let key = (workspace_id.to_string(), name.to_string());
        if let Some(prev) = self.panel_sessions.write().await.remove(&key) {
            prev.dispose();
        }
        let snap = self
            .mount_workspace_panel(workspace_id, name, workbench, viewport, paused, keep_panels)
            .await?;
        let _ = self.events_tx.send(RunEvent::PanelUpdated {
            workspace_id: workspace_id.to_string(),
            panel_name: name.to_string(),
            revision: snap.revision,
        });
        Ok(snap)
    }

    /// Updates live viewport width/height and detached window status for an already-mounted panel session.
    pub async fn update_panel_viewport(
        &self,
        workspace_id: &str,
        name: &str,
        viewport: PanelViewportState,
    ) -> Result<PanelStateSnapshot, String> {
        validate_panel_name(name)?;
        let key = (workspace_id.to_string(), name.to_string());
        let sess = self
            .panel_sessions
            .read()
            .await
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("panel `{name}` is not mounted"))?;
        sess.update_viewport(viewport).await
    }

    /// Fetches the latest UI snapshot from an already-mounted Workspace Panel session.
    pub async fn get_panel_snapshot(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<PanelStateSnapshot, String> {
        validate_panel_name(name)?;
        let key = (workspace_id.to_string(), name.to_string());
        let sess = self
            .panel_sessions
            .read()
            .await
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("panel `{name}` is not mounted"))?;
        sess.get_snapshot().await
    }

    /// Invokes a serialized callback handle inside the mounted panel VM and returns the updated UI tree.
    pub async fn dispatch_panel_ui_event(
        &self,
        workspace_id: &str,
        name: &str,
        handler_id: String,
        value: Option<Value>,
    ) -> Result<PanelStateSnapshot, String> {
        validate_panel_name(name)?;
        let key = (workspace_id.to_string(), name.to_string());
        let sess = self
            .panel_sessions
            .read()
            .await
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("panel `{name}` is not mounted"))?;
        let value_json = value
            .as_ref()
            .filter(|v| !v.is_null())
            .and_then(|v| serde_json::to_string(v).ok());
        sess.invoke_event(handler_id, value_json).await
    }

    /// Broadcasts host workbench state (`active_section`, `selected_workflow`, `selected_run`, `paused`) to active workspace panels.
    pub async fn update_panel_workbench_context(
        &self,
        workspace_id: &str,
        workbench: PanelWorkbenchState,
        paused: Option<bool>,
        keep_panels: &[PanelSessionKey],
    ) -> Result<(), String> {
        let _ = self.ensure_runtime(workspace_id).await?;
        let keep_set = keep_panels_set(keep_panels);
        self.dispose_other_workspace_panels(workspace_id, &keep_set)
            .await;
        {
            let mut active_ws = self.active_panel_workspace.write().await;
            *active_ws = Some(workspace_id.to_string());
        }
        {
            let mut wb_map = self.active_panel_workbench.write().await;
            wb_map.insert(workspace_id.to_string(), workbench.clone());
        }
        let sessions: Vec<(String, String, PanelSessionHandle)> = {
            let guard = self.panel_sessions.read().await;
            guard
                .iter()
                .filter(|((w, _), _)| w == workspace_id)
                .map(|((w, n), s)| (w.clone(), n.clone(), s.clone()))
                .collect()
        };
        for (ws_key, panel_key, sess) in sessions {
            let should_pause = if keep_set.contains(&(ws_key, panel_key)) {
                false
            } else if !keep_set.is_empty() {
                true
            } else if let Some(p) = paused {
                p
            } else {
                sess.is_paused()
            };
            sess.set_paused(should_pause);
            if !should_pause {
                let _ = sess.update_workbench(workbench.clone()).await;
            }
        }
        Ok(())
    }

    /// Disposes panel QuickJS VMs that have been continuously paused for at least `idle_threshold`,
    /// freeing their OS threads and heaps and notifying the frontend to drop cached snapshots.
    pub async fn dispose_idle_paused_panels(&self, idle_threshold: Duration) -> usize {
        let removed: Vec<(String, String, PanelSessionHandle)> = {
            let mut guard = self.panel_sessions.write().await;
            let stale_keys: Vec<(String, String)> = guard
                .iter()
                .filter(|(_, sess)| {
                    sess.is_paused()
                        && sess
                            .paused_duration()
                            .is_some_and(|d| d >= idle_threshold)
                })
                .map(|(k, _)| k.clone())
                .collect();
            stale_keys
                .into_iter()
                .filter_map(|k| guard.remove(&k).map(|sess| (k.0, k.1, sess)))
                .collect()
        };
        let count = removed.len();
        for (workspace_id, panel_name, sess) in removed {
            sess.dispose();
            let _ = self.events_tx.send(RunEvent::PanelDisposed {
                workspace_id,
                panel_name,
            });
        }
        count
    }

    /// Disposes mounted panel QuickJS VMs for one workspace, a single panel, or all workspaces,
    /// skipping any keys protected in `keep_panels`.
    pub async fn dispose_panels_scoped(
        &self,
        workspace_id: Option<&str>,
        panel_name: Option<&str>,
        keep_panels: &HashSet<(String, String)>,
    ) -> usize {
        let removed: Vec<PanelSessionHandle> = {
            let mut guard = self.panel_sessions.write().await;
            match (workspace_id, panel_name) {
                (Some(ws), Some(name)) => {
                    let key = (ws.to_string(), name.to_string());
                    if keep_panels.contains(&key) {
                        Vec::new()
                    } else {
                        guard.remove(&key).into_iter().collect()
                    }
                }
                (Some(ws), None) => {
                    let keys: Vec<(String, String)> = guard
                        .keys()
                        .filter(|k| k.0 == ws && !keep_panels.contains(*k))
                        .cloned()
                        .collect();
                    keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
                }
                (None, _) => {
                    let keys: Vec<(String, String)> = guard
                        .keys()
                        .filter(|k| !keep_panels.contains(*k))
                        .cloned()
                        .collect();
                    keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
                }
            }
        };
        let count = removed.len();
        for sess in removed {
            sess.dispose();
        }
        count
    }

    /// Disposes mounted panel QuickJS VMs for one workspace or all workspaces.
    pub async fn dispose_panels(&self, workspace_id: Option<&str>) -> usize {
        self.dispose_panels_scoped(workspace_id, None, &HashSet::new())
            .await
    }

    /// Disposes all panels inside `workspace_id` or a specific named panel in that workspace.
    pub(crate) async fn dispose_panel_by_path(&self, workspace_id: &str, changed_path: &Path) {
        let Some(stem) = changed_path.file_stem().and_then(|s| s.to_str()) else {
            return;
        };
        if stem.starts_with('_') {
            self.dispose_panels(Some(workspace_id)).await;
        } else {
            let key = (workspace_id.to_string(), stem.to_string());
            if let Some(prev) = self.panel_sessions.write().await.remove(&key) {
                prev.dispose();
            }
        }
    }

    /// Reads raw TSX source and static diagnostics for `<workspace>/panels/<name>.tsx`.
    pub async fn get_panel_source(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<PanelSourceResponse, String> {
        validate_panel_name(name)?;
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = PathBuf::from(&rt.workspace.path);
        let file_name = format!("panels/{name}.tsx");
        let full_path = ws_dir.join(&file_name);
        if !full_path.exists() {
            return Err(format!("Panel `{file_name}` not found"));
        }
        let content = std::fs::read_to_string(&full_path).map_err(|e| e.to_string())?;
        let conn_file =
            load_connections_yaml(&ws_dir).unwrap_or_else(|_| rt.connections_file.clone());
        let diagnostics = match load_single_panel_bundle(&ws_dir, name, &conn_file) {
            Ok((_, diags)) => diags,
            Err(d) => vec![d],
        };
        Ok(PanelSourceResponse {
            name: name.to_string(),
            file_name,
            content,
            diagnostics,
        })
    }

    /// Creates or saves `<workspace>/panels/<name>.tsx`, updates `.d.ts` ambient files, and clears stale VM state.
    pub async fn save_panel_source(
        self: &Arc<Self>,
        workspace_id: &str,
        name: &str,
        content: Option<String>,
        title: Option<String>,
    ) -> Result<PanelSourceResponse, String> {
        validate_panel_name(name)?;
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = PathBuf::from(&rt.workspace.path);
        let panels_dir = ws_dir.join("panels");
        let file_name = format!("panels/{name}.tsx");
        let full_path = ws_dir.join(&file_name);

        let effective_content = match content {
            Some(c) => c,
            None => {
                if full_path.exists() {
                    return Err(format!("Panel `{file_name}` already exists"));
                }
                let display_title = title
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| name.to_string());
                starter_panel_template(&display_title)
            }
        };

        self.mark_self_panel_write(workspace_id, name).await;
        std::fs::create_dir_all(&panels_dir).map_err(|e| e.to_string())?;
        std::fs::write(&full_path, &effective_content).map_err(|e| e.to_string())?;
        let _ = write_marklet_env_dts(&ws_dir);

        let key = (workspace_id.to_string(), name.to_string());
        if let Some(prev) = self.panel_sessions.write().await.remove(&key) {
            prev.dispose();
        }
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        self.get_panel_source(workspace_id, name).await
    }

    /// Deletes `<workspace>/panels/<name>.tsx` and disposes any running panel session.
    pub async fn delete_panel(&self, workspace_id: &str, name: &str) -> Result<(), String> {
        validate_panel_name(name)?;
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = PathBuf::from(&rt.workspace.path);
        let full_path = ws_dir.join("panels").join(format!("{name}.tsx"));
        if !full_path.exists() {
            return Err(format!("Panel `panels/{name}.tsx` not found"));
        }
        self.mark_self_panel_write(workspace_id, name).await;
        std::fs::remove_file(&full_path).map_err(|e| e.to_string())?;

        let key = (workspace_id.to_string(), name.to_string());
        if let Some(prev) = self.panel_sessions.write().await.remove(&key) {
            prev.dispose();
        }
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(())
    }
}
