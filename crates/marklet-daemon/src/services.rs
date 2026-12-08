mod process_util;
mod supervisor;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use futures::future::join_all;
use marklet_core::config::schedules::{ManagedServiceConfig, ServiceRestartPolicy};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::RunEvent;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use process_util::spec_changed;

pub(super) const MAX_RECENT_LOG_LINES: usize = 200;
pub(super) const MAX_RETURNED_LOG_LINES: usize = 120;
pub(super) const MAX_LOG_LINE_CHARS: usize = 2000;
pub(super) const LOG_EMIT_MIN_INTERVAL_MS: u64 = 250;

/// Lifecycle state reported for a workspace managed service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

/// Live runtime status and recent log snapshot for a managed service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedServiceStatus {
    pub workspace_id: String,
    pub workspace_name: String,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub enabled: bool,
    pub state: ServiceRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub restart_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub restart_policy: ServiceRestartPolicy,
    pub has_stop_command: bool,
    pub recent_logs: Vec<String>,
}

#[derive(Clone)]
pub(super) struct ServiceContext {
    pub(super) workspace_name: String,
    pub(super) workspace_dir: PathBuf,
    pub(super) config: ManagedServiceConfig,
    pub(super) resolver: Arc<SecretResolver>,
    pub(super) redactor: Arc<SecretRedactor>,
}

pub(super) struct ServiceRuntimeState {
    pub(super) state: ServiceRunState,
    pub(super) pid: Option<u32>,
    pub(super) started_at: Option<String>,
    pub(super) stopped_at: Option<String>,
    pub(super) exit_code: Option<i32>,
    pub(super) restart_count: u32,
    pub(super) last_error: Option<String>,
    pub(super) recent_logs: VecDeque<String>,
    pub(super) stop_token: Option<CancellationToken>,
    pub(super) grace_cap: Option<Duration>,
    pub(super) supervisor_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) started_for_shutdown: bool,
    pub(super) last_log_emit: Option<Instant>,
}

impl Default for ServiceRuntimeState {
    fn default() -> Self {
        Self {
            state: ServiceRunState::Stopped,
            pid: None,
            started_at: None,
            stopped_at: None,
            exit_code: None,
            restart_count: 0,
            last_error: None,
            recent_logs: VecDeque::with_capacity(MAX_RECENT_LOG_LINES),
            stop_token: None,
            grace_cap: None,
            supervisor_task: None,
            started_for_shutdown: false,
            last_log_emit: None,
        }
    }
}

pub(super) struct ServiceEntry {
    pub(super) workspace_id: String,
    pub(super) service_id: String,
    pub(super) ctx: RwLock<ServiceContext>,
    pub(super) runtime: Mutex<ServiceRuntimeState>,
}

/// Supervises long-running workspace background services configured in `config/schedules.yaml`.
pub struct ServiceManager {
    pub(super) events_tx: broadcast::Sender<RunEvent>,
    pub(super) entries: RwLock<HashMap<(String, String), Arc<ServiceEntry>>>,
    pub(super) live_pgids: Arc<StdMutex<HashSet<u32>>>,
}

impl ServiceManager {
    /// Creates a new service manager publishing status updates on `events_tx`.
    pub fn new(events_tx: broadcast::Sender<RunEvent>) -> Self {
        Self {
            events_tx,
            entries: RwLock::new(HashMap::new()),
            live_pgids: Arc::new(StdMutex::new(HashSet::new())),
        }
    }

    /// Reconciles configured services for a workspace, starting or restarting enabled specs as needed.
    #[allow(clippy::too_many_arguments)]
    pub async fn sync_workspace_services(
        self: &Arc<Self>,
        workspace_id: &str,
        workspace_name: &str,
        workspace_dir: &Path,
        configs: &[ManagedServiceConfig],
        resolver: &Arc<SecretResolver>,
        redactor: &Arc<SecretRedactor>,
        allow_autostart: bool,
    ) {
        let mut desired: HashMap<String, ManagedServiceConfig> = HashMap::new();
        for cfg in configs {
            desired.insert(cfg.id.clone(), cfg.clone());
        }

        // Collect removed entries first so we don't hold `entries` lock across awaits.
        let mut removed = Vec::new();
        {
            let mut guard = self.entries.write().await;
            let keys_to_remove: Vec<(String, String)> = guard
                .keys()
                .filter(|(ws, sid)| ws == workspace_id && !desired.contains_key(sid))
                .cloned()
                .collect();
            for key in keys_to_remove {
                if let Some(entry) = guard.remove(&key) {
                    removed.push(entry);
                }
            }
        }
        join_all(
            removed
                .into_iter()
                .map(|entry| self.stop_entry(entry, None)),
        )
        .await;

        for cfg in configs {
            let key = (workspace_id.to_string(), cfg.id.clone());
            let existing = {
                let guard = self.entries.read().await;
                guard.get(&key).cloned()
            };

            let next_ctx = ServiceContext {
                workspace_name: workspace_name.to_string(),
                workspace_dir: workspace_dir.to_path_buf(),
                config: cfg.clone(),
                resolver: resolver.clone(),
                redactor: redactor.clone(),
            };

            match existing {
                None => {
                    let entry = Arc::new(ServiceEntry {
                        workspace_id: workspace_id.to_string(),
                        service_id: cfg.id.clone(),
                        ctx: RwLock::new(next_ctx),
                        runtime: Mutex::new(ServiceRuntimeState::default()),
                    });
                    {
                        let mut guard = self.entries.write().await;
                        guard.insert(key, entry.clone());
                    }
                    if allow_autostart && cfg.enabled {
                        let _ = self.start_entry(entry).await;
                    }
                }
                Some(entry) => {
                    let prev_cfg = {
                        let mut ctx_guard = entry.ctx.write().await;
                        let prev = ctx_guard.config.clone();
                        *ctx_guard = next_ctx;
                        prev
                    };
                    if prev_cfg == *cfg {
                        continue;
                    }
                    let is_active_or_armed = {
                        let rt = entry.runtime.lock().await;
                        matches!(
                            rt.state,
                            ServiceRunState::Starting
                                | ServiceRunState::Running
                                | ServiceRunState::Stopping
                        ) || rt.started_for_shutdown
                    };
                    if !cfg.enabled {
                        if is_active_or_armed {
                            self.stop_entry(entry, None).await;
                        } else {
                            self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                        }
                    } else if spec_changed(&prev_cfg, cfg) {
                        if is_active_or_armed {
                            self.stop_entry(entry.clone(), None).await;
                        }
                        if allow_autostart {
                            let _ = self.start_entry(entry).await;
                        }
                    } else if allow_autostart && !prev_cfg.enabled && cfg.enabled && !is_active_or_armed {
                        let _ = self.start_entry(entry).await;
                    } else {
                        self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                    }
                }
            }
        }
    }

    /// Starts a registered workspace service and returns its updated status.
    pub async fn start_service(
        self: &Arc<Self>,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        self.start_entry(entry.clone()).await?;
        Ok(self.build_status(&entry).await)
    }

    /// Stops a running workspace service and returns its updated status.
    pub async fn stop_service(
        self: &Arc<Self>,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        self.stop_entry(entry.clone(), None).await;
        Ok(self.build_status(&entry).await)
    }

    /// Restarts a workspace service and returns its updated status.
    pub async fn restart_service(
        self: &Arc<Self>,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        self.stop_entry(entry.clone(), None).await;
        self.start_entry(entry.clone()).await?;
        Ok(self.build_status(&entry).await)
    }

    /// Lists live statuses for all supervised services, optionally filtered by workspace ID.
    pub async fn list_statuses(
        &self,
        workspace_id: Option<&str>,
    ) -> Vec<ManagedServiceStatus> {
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let entries: Vec<Arc<ServiceEntry>> = {
            let guard = self.entries.read().await;
            guard
                .values()
                .filter(|e| ws_filter.is_none_or(|ws| e.workspace_id == ws))
                .cloned()
                .collect()
        };
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            out.push(self.build_status(&entry).await);
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Returns the live status of a specific workspace service.
    pub async fn get_status(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        Ok(self.build_status(&entry).await)
    }

    /// Updates the cached workspace display name on all supervised services belonging to `workspace_id`.
    pub async fn update_workspace_name(&self, workspace_id: &str, workspace_name: &str) {
        let matching: Vec<Arc<ServiceEntry>> = {
            let guard = self.entries.read().await;
            guard
                .values()
                .filter(|e| e.workspace_id == workspace_id)
                .cloned()
                .collect()
        };
        for entry in matching {
            {
                let mut ctx = entry.ctx.write().await;
                ctx.workspace_name = workspace_name.to_string();
            }
            self.emit_status_changed(&entry.workspace_id, &entry.service_id);
        }
    }

    /// Stops and removes all supervised services belonging to `workspace_id`.
    pub async fn remove_workspace_services(self: &Arc<Self>, workspace_id: &str) {
        let removed: Vec<Arc<ServiceEntry>> = {
            let mut guard = self.entries.write().await;
            let keys: Vec<(String, String)> = guard
                .keys()
                .filter(|(ws, _)| ws == workspace_id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        if removed.is_empty() {
            return;
        }
        join_all(removed.into_iter().map(|entry| self.stop_entry(entry, None))).await;
    }

    /// Stops all supervised services with a bounded shutdown grace timeout.
    pub async fn shutdown_all(self: &Arc<Self>) {
        let all: Vec<Arc<ServiceEntry>> = {
            let guard = self.entries.read().await;
            guard.values().cloned().collect()
        };
        if all.is_empty() {
            return;
        }
        let grace_cap = Some(Duration::from_millis(2_000));
        join_all(all.into_iter().map(|entry| self.stop_entry(entry, grace_cap))).await;
    }
}
