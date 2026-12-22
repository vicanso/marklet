#![recursion_limit = "256"]

pub mod gateway;
pub mod relay;
pub mod routes;
pub mod services;

mod file_watch_matcher;
mod json;
mod knowledge_ops;
mod state_connections;
mod state_evals;
mod state_evolution;
mod state_networks;
mod state_panels;
mod state_recovery;
mod state_registry;
mod state_runs_and_services;
mod state_workflows;
mod triggers_and_scheduler;
mod types;
mod workspace_runtime;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::Utc;
use marklet_core::config::gateway::{load_gateway_runtime, GatewayConfigFile};
use marklet_core::config::identity::{
    identity_key_path, identity_meta_path, init_or_rotate_identity, load_or_init_identity,
    pki_directory_path, revoke_pki_entry as disk_revoke_pki_entry,
    replace_pki_directory as disk_replace_pki_directory, sign_request_eddsa_jwt,
    upsert_pki_entry as disk_upsert_pki_entry, load_pki_directory, validate_agent_id,
    NodeIdentity, PkiAgentEntry, PkiDirectorySnapshot, PkiKeyStatus, ReplayJtiCache,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::workflow::ParsedWorkflow;
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::RunEvent;
use marklet_core::store::turso::TursoStore;
use tokio::sync::{broadcast, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use crate::services::ServiceManager;
pub use gateway::{router as gateway_router, start_gateway_server};
pub use json::Json;
pub use relay::{
    build_sanitized_catalog, relay_router, start_relay_connector, start_relay_server,
    RelayCallerToken, RelayConfig, RelayConnectorConfig, RelayState, MAX_RELAY_BODY_BYTES,
};

pub use state_panels::{DaemonPanelEntry, PanelSourceResponse};
pub use triggers_and_scheduler::{evaluate_schedule_rule_due, ScheduleRuleTickDecision};
pub use types::{
    default_daemon_port, DaemonConfig, DaemonDiscovery, EvolveWorkflowRequest,
    EvolveWorkflowResponse, ManagedServicesOverview, ModelUsageStats, ModelsOverview,
    NetworkProfileOverviewItem, NetworksOverview, RunConversationInput, ScheduleItemKind,
    ScheduleNetworkStatus, ScheduleStatusItem, ScheduleSummary, StartRunHttpRequest,
    StartRunRequest, StatsOverview, StorageCleanupResult, StorageStatsOverview, ToolsOverview,
    WorkflowDetail, WorkflowSummary, DEFAULT_DAEMON_PORT, DEFAULT_DEV_DAEMON_PORT,
};
pub use workspace_runtime::WorkspaceRuntime;

pub(crate) struct CachedWorkflowDir {
    pub fingerprint: Vec<(String, u64, Option<SystemTime>)>,
    pub workflows: Vec<Arc<ParsedWorkflow>>,
    pub resolved_names: Vec<String>,
    pub avail_names: HashSet<String>,
    pub contracts: HashMap<String, ParsedWorkflow>,
}

#[derive(Default)]
pub struct CachedPkiDirectory {
    pub snapshot: PkiDirectorySnapshot,
    pub file_meta: Option<(Option<SystemTime>, u64)>,
}

#[derive(Default)]
pub struct CachedNodeIdentity {
    pub identity: Option<NodeIdentity>,
    pub key_meta: Option<(Option<SystemTime>, u64)>,
    pub meta_file: Option<(Option<SystemTime>, u64)>,
}

/// Shared daemon state managing workspaces, active runs, approvals, schedules, triggers, and services.
pub struct DaemonState {
    pub marklet_home: PathBuf,
    pub executor_id: String,
    pub lease_ttl_ms: u64,
    pub store: Arc<TursoStore>,
    pub events_tx: broadcast::Sender<RunEvent>,
    pub approval_broker: Arc<ApprovalBroker>,
    pub services: Arc<ServiceManager>,
    pub runtimes: Arc<RwLock<HashMap<String, Arc<WorkspaceRuntime>>>>,
    pub active_runs: AtomicUsize,
    pub running_cancels: RwLock<HashMap<String, CancellationToken>>,
    pub scheduler_last_fire: RwLock<HashMap<(String, String), String>>,
    pub scheduler_last_skip: RwLock<HashMap<(String, String), String>>,
    pub started_at: Instant,
    pub approval_timeout_ms: u64,
    pub listen_url: RwLock<Option<String>>,
    pub gateway_listen_url: RwLock<Option<String>>,
    pub mcp_reconnect_interval: Arc<RwLock<Duration>>,
    pub mcp_refresh_interval: Arc<RwLock<Option<Duration>>>,
    pub(crate) in_process_router: std::sync::Mutex<Option<axum::Router>>,
    pub(crate) gateway_in_process_router: std::sync::Mutex<Option<axum::Router>>,
    pub(crate) workflow_dir_cache: RwLock<HashMap<PathBuf, Arc<CachedWorkflowDir>>>,
    pub(crate) self_config_write_until: RwLock<HashMap<String, Instant>>,
    pub(crate) self_panel_write_until: RwLock<HashMap<(String, String), Instant>>,
    pub(crate) prefs_lock: tokio::sync::Mutex<()>,
    pub(crate) networks_lock: tokio::sync::Mutex<()>,
    pub(crate) network_eval_cache: RwLock<state_networks::NetworkEvalCache>,
    pub(crate) storage_cleanup_lock: tokio::sync::Mutex<()>,
    pub(crate) shutdown_done: Arc<AtomicBool>,
    pub(crate) self_weak: std::sync::OnceLock<std::sync::Weak<Self>>,
    pub(crate) _watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) watcher_reg_tx:
        RwLock<Option<tokio::sync::mpsc::UnboundedSender<(PathBuf, tokio::sync::oneshot::Sender<()>)>>>,
    pub(crate) _trigger_watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) trigger_watcher_tx:
        tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
    pub(crate) trigger_watcher_rx:
        std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<()>>>>,
    pub(crate) trigger_watcher_started: AtomicBool,
    pub(crate) _knowledge_watcher_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) knowledge_watcher_tx:
        tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
    pub(crate) knowledge_watcher_rx:
        std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<()>>>>,
    pub(crate) knowledge_watcher_started: AtomicBool,
    pub(crate) _scheduler_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) _lease_renew_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(crate) _lease_adopt_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
    pub relay_stop: RwLock<Option<CancellationToken>>,
    pub cli_agent_id_override: RwLock<Option<String>>,
    pub self_egress_hash: RwLock<Option<String>>,
    pub jti_replay_cache: Arc<ReplayJtiCache>,
    pub pki_cache: RwLock<CachedPkiDirectory>,
    pub(crate) pki_miss_cooldown: RwLock<HashMap<String, Instant>>,
    pub identity_cache: RwLock<CachedNodeIdentity>,
    pub hub_connected: AtomicBool,
    pub(crate) panel_sessions:
        RwLock<HashMap<(String, String), marklet_core::panels::PanelSessionHandle>>,
    pub(crate) active_panel_workspace: RwLock<Option<String>>,
    pub(crate) active_panel_workbench:
        RwLock<HashMap<String, marklet_core::panels::PanelWorkbenchState>>,
    pub(crate) _panel_events_stop: RwLock<Option<tokio::sync::oneshot::Sender<()>>>,
}

/// Binds and spawns the daemon HTTP/SSE server, writing `daemon.json` discovery metadata.
pub async fn start_http_server(
    state: Arc<DaemonState>,
    host: &str,
    port: u16,
    allow_ephemeral_fallback: bool,
) -> Result<(SocketAddr, JoinHandle<()>), String> {
    let primary_addr = format!("{host}:{port}");
    let listener = match tokio::net::TcpListener::bind(&primary_addr).await {
        Ok(l) => l,
        Err(err) if allow_ephemeral_fallback && port != 0 => {
            let _ = err;
            tokio::net::TcpListener::bind(format!("{host}:0"))
                .await
                .map_err(|e| format!("failed to bind daemon HTTP listener: {e}"))?
        }
        Err(err) => {
            return Err(format!("failed to bind `{primary_addr}`: {err}"));
        }
    };

    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let url = format!("http://{}", bound_addr);
    {
        let mut guard = state.listen_url.write().await;
        *guard = Some(url.clone());
    }

    let discovery = DaemonDiscovery {
        pid: std::process::id(),
        url,
        port: bound_addr.port(),
        started_at: Utc::now().to_rfc3339(),
    };
    let discovery_path = state.marklet_home.join("daemon.json");
    if let Ok(json_str) = serde_json::to_string_pretty(&discovery) {
        let _ = std::fs::write(&discovery_path, json_str);
    }

    let router = routes::router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok((bound_addr, handle))
}

/// Probes `<marklet_home>/daemon.json` and verifies `/api/v1/health` responds successfully.
pub async fn discover_healthy_daemon(marklet_home: &Path) -> Option<DaemonDiscovery> {
    marklet_core::ensure_tls_provider();
    let path = marklet_home.join("daemon.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let info: DaemonDiscovery = serde_json::from_str(&raw).ok()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(150))
        .timeout(Duration::from_millis(300))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{}/api/v1/health", info.url))
        .send()
        .await
        .ok()?;
    if resp.status().is_success() {
        Some(info)
    } else {
        None
    }
}

fn file_meta_pair(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

impl DaemonState {
    /// Loads the node's Ed25519 identity from disk (auto-initializing on first access).
    pub async fn effective_identity(&self) -> Result<NodeIdentity, String> {
        let key_path = identity_key_path(&self.marklet_home);
        let meta_path = identity_meta_path(&self.marklet_home);
        let cur_key = file_meta_pair(&key_path);
        let cur_meta = file_meta_pair(&meta_path);

        if cur_key.is_some() && cur_meta.is_some() {
            let guard = self.identity_cache.read().await;
            if let Some(ref cached) = guard.identity {
                if guard.key_meta == cur_key && guard.meta_file == cur_meta {
                    return Ok(cached.clone());
                }
            }
        }

        let resolver = SecretResolver::new(self.marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let (cfg, _) = load_gateway_runtime(&self.marklet_home, &resolver, &redactor);
        let cli_override = self.cli_agent_id_override.read().await.clone();
        let preferred_id = cli_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                cfg.agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .filter(|s| validate_agent_id(s).is_ok());

        let loaded = load_or_init_identity(&self.marklet_home, preferred_id)?;
        let next_key = file_meta_pair(&key_path);
        let next_meta = file_meta_pair(&meta_path);
        let mut guard = self.identity_cache.write().await;
        guard.identity = Some(loaded.clone());
        guard.key_meta = next_key;
        guard.meta_file = next_meta;
        Ok(loaded)
    }

    /// Sets an explicit runtime `agent_id` override (e.g. `marklet serve --agent-id`).
    pub async fn set_cli_agent_id_override(&self, agent_id: Option<String>) -> Result<(), String> {
        let cleaned = match agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => Some(validate_agent_id(id)?),
            None => None,
        };
        *self.cli_agent_id_override.write().await = cleaned.clone();
        let runtimes: Vec<_> = self.runtimes.read().await.values().cloned().collect();
        for rt in runtimes {
            rt.registry
                .a2a_pool()
                .client()
                .set_agent_id_override(cleaned.clone())
                .await;
        }
        Ok(())
    }

    /// Stores the caller's latest Hub-observed egress hash across active workspace registries.
    pub async fn set_self_egress_hash(&self, egress_hash: Option<String>) {
        let cleaned = egress_hash.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        *self.self_egress_hash.write().await = cleaned.clone();
        let runtimes: Vec<_> = self.runtimes.read().await.values().cloned().collect();
        for rt in runtimes {
            rt.registry
                .a2a_pool()
                .client()
                .set_self_egress_hash(cleaned.clone())
                .await;
        }
    }

    /// Initializes or rotates the node's Ed25519 identity and refreshes the in-memory cache.
    pub async fn rotate_identity(
        &self,
        agent_id: Option<&str>,
        force: bool,
    ) -> Result<NodeIdentity, String> {
        let identity = init_or_rotate_identity(&self.marklet_home, agent_id, force)?;
        let next_key = file_meta_pair(&identity_key_path(&self.marklet_home));
        let next_meta = file_meta_pair(&identity_meta_path(&self.marklet_home));
        let mut guard = self.identity_cache.write().await;
        guard.identity = Some(identity.clone());
        guard.key_meta = next_key;
        guard.meta_file = next_meta;
        drop(guard);
        let runtimes: Vec<_> = self.runtimes.read().await.values().cloned().collect();
        for rt in runtimes {
            rt.registry.a2a_pool().client().clear_caches().await;
        }
        Ok(identity)
    }

    /// Resolves and validates the local node's `agent_id`
    /// (`--agent-id` override -> `gateway.yaml` `agent_id` -> `identity.json`).
    pub async fn effective_agent_id(&self, cfg: &GatewayConfigFile) -> Result<String, String> {
        if let Some(cli_id) = self.cli_agent_id_override.read().await.as_deref() {
            return validate_agent_id(cli_id);
        }
        let identity = self.effective_identity().await?;
        let candidate = cfg.effective_agent_id(&identity);
        validate_agent_id(candidate)
    }

    /// Returns the local PKI directory snapshot, reloading if `<marklet_home>/cache/pki_directory.json` changed on disk.
    pub async fn get_pki_directory(&self) -> PkiDirectorySnapshot {
        let path = pki_directory_path(&self.marklet_home);
        let cur_meta = file_meta_pair(&path);
        {
            let guard = self.pki_cache.read().await;
            if guard.file_meta == cur_meta {
                return guard.snapshot.clone();
            }
        }
        let snapshot = load_pki_directory(&self.marklet_home).unwrap_or_default();
        let next_meta = file_meta_pair(&path);
        let mut guard = self.pki_cache.write().await;
        guard.snapshot = snapshot.clone();
        guard.file_meta = next_meta;
        snapshot
    }

    /// Upserts one agent entry into `<marklet_home>/cache/pki_directory.json` and updates cache.
    pub async fn upsert_pki_entry(
        &self,
        entry: PkiAgentEntry,
    ) -> Result<PkiDirectorySnapshot, String> {
        let snapshot = disk_upsert_pki_entry(&self.marklet_home, entry)?;
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        let mut guard = self.pki_cache.write().await;
        guard.snapshot = snapshot.clone();
        guard.file_meta = next_meta;
        Ok(snapshot)
    }

    /// Marks an agent revoked in `<marklet_home>/cache/pki_directory.json` and updates cache.
    pub async fn revoke_pki_entry(
        &self,
        agent_id: &str,
        revoked_at_ms: Option<i64>,
    ) -> Result<PkiDirectorySnapshot, String> {
        let snapshot = disk_revoke_pki_entry(&self.marklet_home, agent_id, revoked_at_ms)?;
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        let mut guard = self.pki_cache.write().await;
        guard.snapshot = snapshot.clone();
        guard.file_meta = next_meta;
        drop(guard);

        let runtimes: Vec<(String, Arc<WorkspaceRuntime>)> = self
            .runtimes
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (ws_id, rt) in runtimes {
            rt.registry.a2a_pool().handle_pki_revoked(agent_id).await;
            let peers = rt.registry.a2a_statuses().await;
            let _ = self.events_tx.send(RunEvent::A2aPeerStatusChanged {
                workspace_id: ws_id,
                peers,
            });
        }
        Ok(snapshot)
    }

    /// Replaces `<marklet_home>/cache/pki_directory.json` and updates cache.
    pub async fn replace_pki_directory(
        &self,
        entries: Vec<PkiAgentEntry>,
        fetched_at: Option<String>,
    ) -> Result<PkiDirectorySnapshot, String> {
        let snapshot = disk_replace_pki_directory(&self.marklet_home, entries, fetched_at)?;
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        let mut guard = self.pki_cache.write().await;
        guard.snapshot = snapshot.clone();
        guard.file_meta = next_meta;
        Ok(snapshot)
    }

    /// Fetches the full PKI directory from Hub `GET /agents` and persists it locally.
    pub async fn sync_pki_directory_from_hub(
        &self,
        hub_url: &str,
        agent_id_override: Option<&str>,
        fallback_bearer: Option<&str>,
    ) -> Result<PkiDirectorySnapshot, String> {
        let base = hub_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("empty hub_url".to_string());
        }
        let identity = self.effective_identity().await?;
        let resolver = SecretResolver::new(self.marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let (cfg, _) = load_gateway_runtime(&self.marklet_home, &resolver, &redactor);
        let self_id = match agent_id_override.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => validate_agent_id(id)?,
            None => self.effective_agent_id(&cfg).await?,
        };
        let jwt = sign_request_eddsa_jwt(&identity, Some(&self_id), "hub", b"")?;

        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(800))
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?;

        let url = format!("{base}/agents");
        let mut resp = client
            .get(&url)
            .bearer_auth(&jwt)
            .send()
            .await
            .map_err(|e| format!("failed to fetch `{url}`: {e}"))?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            if let Some(tok) = fallback_bearer.map(str::trim).filter(|s| !s.is_empty()) {
                resp = client
                    .get(&url)
                    .bearer_auth(tok)
                    .send()
                    .await
                    .map_err(|e| format!("failed to fetch `{url}`: {e}"))?;
            }
        }
        if !resp.status().is_success() {
            return Err(format!("GET /agents failed with HTTP {}", resp.status()));
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let mut entries = parse_pki_entries_from_hub_agents(&body);
        if let Some(revoked_arr) = body.get("revoked_agents").and_then(|v| v.as_array()) {
            for item in revoked_arr {
                if let Some(aid) = item.get("agent_id").and_then(|v| v.as_str()) {
                    if !entries.iter().any(|e| e.agent_id == aid) {
                        entries.push(PkiAgentEntry {
                            agent_id: aid.to_string(),
                            public_key: String::new(),
                            status: PkiKeyStatus::Revoked,
                            display_name: None,
                            lan_urls: Vec::new(),
                            egress_hash: None,
                            updated_at: item.get("updated_at").and_then(|v| v.as_i64()),
                            revoked_at: item.get("updated_at").and_then(|v| v.as_i64()),
                        });
                    }
                }
            }
        }
        self.replace_pki_directory(entries, None).await
    }

    /// Refreshes a single missing `iss` entry from Hub `GET /agents/{iss}` on cache miss,
    /// falling back gracefully to the existing local PKI snapshot when Hub is unreachable.
    pub async fn refresh_pki_from_hub_on_miss(
        &self,
        cfg: &GatewayConfigFile,
        token: &str,
    ) -> PkiDirectorySnapshot {
        let pki = self.get_pki_directory().await;
        let Some(iss) = extract_unverified_jwt_iss(token) else {
            return pki;
        };
        if pki.agents.contains_key(&iss) {
            return pki;
        }
        let Some(hub_cfg) = cfg.effective_hub() else {
            return pki;
        };
        if !hub_cfg.enabled.unwrap_or(true) {
            return pki;
        }
        let Some(hub_url) = hub_cfg
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return pki;
        };
        {
            let mut cd = self.pki_miss_cooldown.write().await;
            if let Some(last) = cd.get(&iss) {
                if last.elapsed() < Duration::from_secs(2) {
                    return pki;
                }
            }
            if cd.len() >= 512 {
                cd.retain(|_, t| t.elapsed() < Duration::from_secs(10));
            }
            cd.insert(iss.clone(), Instant::now());
        }

        let Ok(identity) = self.effective_identity().await else {
            return pki;
        };
        let Ok(self_id) = self.effective_agent_id(cfg).await else {
            return pki;
        };
        let Ok(jwt) = sign_request_eddsa_jwt(&identity, Some(&self_id), "hub", b"") else {
            return pki;
        };
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_millis(1_000))
            .build()
        else {
            return pki;
        };
        let url = format!("{}/agents/{iss}", hub_url.trim_end_matches('/'));
        let Ok(resp) = client.get(&url).bearer_auth(&jwt).send().await else {
            return pki;
        };
        if !resp.status().is_success() {
            return pki;
        }
        let Ok(val) = resp.json::<serde_json::Value>().await else {
            return pki;
        };
        let Some(entry) = parse_single_pki_entry(&val) else {
            return pki;
        };
        self.upsert_pki_entry(entry).await.unwrap_or(pki)
    }
}

fn extract_unverified_jwt_iss(token: &str) -> Option<String> {
    let mut parts = token.trim().split('.');
    let (_, Some(payload_b64), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let raw_iss = val.get("iss")?.as_str()?;
    validate_agent_id(raw_iss).ok()
}

fn parse_single_pki_entry(val: &serde_json::Value) -> Option<PkiAgentEntry> {
    let agent_id = val
        .get("agent_id")
        .or_else(|| val.get("id"))
        .and_then(|v| v.as_str())?
        .to_string();
    let status = match val.get("status").and_then(|v| v.as_str()) {
        Some("revoked") => PkiKeyStatus::Revoked,
        _ => PkiKeyStatus::Active,
    };
    let public_key = val
        .get("public_key")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let lan_urls = val
        .get("lan_urls")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(PkiAgentEntry {
        agent_id,
        public_key,
        status,
        display_name: val
            .get("display_name")
            .and_then(|v| v.as_str())
            .map(ToString::to_string),
        lan_urls,
        egress_hash: val
            .get("egress_hash")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        updated_at: val.get("updated_at").and_then(|v| v.as_i64()),
        revoked_at: val.get("revoked_at").and_then(|v| v.as_i64()),
    })
}

fn parse_pki_entries_from_hub_agents(val: &serde_json::Value) -> Vec<PkiAgentEntry> {
    let Some(arr) = val.get("agents").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter().filter_map(parse_single_pki_entry).collect()
}
