use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use futures::future::join_all;
use marklet_core::config::schedules::{ManagedServiceConfig, ServiceRestartPolicy};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::RunEvent;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, Mutex, RwLock};
use tokio_util::sync::CancellationToken;

const MAX_RECENT_LOG_LINES: usize = 200;
const MAX_RETURNED_LOG_LINES: usize = 120;
const MAX_LOG_LINE_CHARS: usize = 2000;
const LOG_EMIT_MIN_INTERVAL_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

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
struct ServiceContext {
    workspace_name: String,
    workspace_dir: PathBuf,
    config: ManagedServiceConfig,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
}

struct ServiceRuntimeState {
    state: ServiceRunState,
    pid: Option<u32>,
    started_at: Option<String>,
    stopped_at: Option<String>,
    exit_code: Option<i32>,
    restart_count: u32,
    last_error: Option<String>,
    recent_logs: VecDeque<String>,
    stop_token: Option<CancellationToken>,
    grace_cap: Option<Duration>,
    supervisor_task: Option<tokio::task::JoinHandle<()>>,
    started_for_shutdown: bool,
    last_log_emit: Option<Instant>,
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

struct ServiceEntry {
    workspace_id: String,
    service_id: String,
    ctx: RwLock<ServiceContext>,
    runtime: Mutex<ServiceRuntimeState>,
}

pub struct ServiceManager {
    events_tx: broadcast::Sender<RunEvent>,
    entries: RwLock<HashMap<(String, String), Arc<ServiceEntry>>>,
    live_pgids: Arc<StdMutex<HashSet<u32>>>,
}

impl ServiceManager {
    pub fn new(events_tx: broadcast::Sender<RunEvent>) -> Self {
        Self {
            events_tx,
            entries: RwLock::new(HashMap::new()),
            live_pgids: Arc::new(StdMutex::new(HashSet::new())),
        }
    }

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

    pub async fn start_service(
        self: &Arc<Self>,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        self.start_entry(entry.clone()).await?;
        Ok(self.build_status(&entry).await)
    }

    pub async fn stop_service(
        self: &Arc<Self>,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        self.stop_entry(entry.clone(), None).await;
        Ok(self.build_status(&entry).await)
    }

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

    pub async fn get_status(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<ManagedServiceStatus, String> {
        let entry = self.find_entry(workspace_id, service_id).await?;
        Ok(self.build_status(&entry).await)
    }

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

    async fn find_entry(
        &self,
        workspace_id: &str,
        service_id: &str,
    ) -> Result<Arc<ServiceEntry>, String> {
        let guard = self.entries.read().await;
        guard
            .get(&(workspace_id.to_string(), service_id.to_string()))
            .cloned()
            .ok_or_else(|| format!("managed service `{service_id}` not found"))
    }

    async fn start_entry(self: &Arc<Self>, entry: Arc<ServiceEntry>) -> Result<(), String> {
        let mut rt = entry.runtime.lock().await;
        if let Some(handle) = &rt.supervisor_task {
            if !handle.is_finished() {
                return Ok(());
            }
        }
        let token = CancellationToken::new();
        rt.stop_token = Some(token.clone());
        rt.grace_cap = None;
        rt.state = ServiceRunState::Starting;
        rt.last_error = None;
        rt.exit_code = None;
        rt.started_for_shutdown = true;

        let manager = Arc::clone(self);
        let entry_c = entry.clone();
        let handle = tokio::spawn(async move {
            manager.run_supervisor(entry_c, token).await;
        });
        rt.supervisor_task = Some(handle);
        drop(rt);

        self.emit_status_changed(&entry.workspace_id, &entry.service_id);
        Ok(())
    }

    async fn stop_entry(
        &self,
        entry: Arc<ServiceEntry>,
        grace_cap: Option<Duration>,
    ) {
        let (handle_opt, was_armed) = {
            let mut rt = entry.runtime.lock().await;
            rt.grace_cap = grace_cap;
            let has_task = rt
                .supervisor_task
                .as_ref()
                .is_some_and(|h| !h.is_finished());
            if has_task {
                rt.state = ServiceRunState::Stopping;
                if let Some(tok) = &rt.stop_token {
                    tok.cancel();
                }
            }
            (rt.supervisor_task.take(), rt.started_for_shutdown)
        };

        if let Some(handle) = handle_opt {
            self.emit_status_changed(&entry.workspace_id, &entry.service_id);
            let _ = handle.await;
            return;
        }

        if was_armed {
            let ctx = entry.ctx.read().await.clone();
            if let Some(stop_cmd) = ctx.config.stop_command.as_deref() {
                let mut timeout_dur = Duration::from_millis(ctx.config.stop_timeout_ms.max(100));
                if let Some(cap) = grace_cap {
                    timeout_dur = timeout_dur.min(cap);
                }
                self.run_stop_command(&entry, &ctx, stop_cmd, timeout_dur).await;
            }
            let mut rt = entry.runtime.lock().await;
            rt.started_for_shutdown = false;
            rt.state = ServiceRunState::Stopped;
            rt.pid = None;
            rt.stopped_at = Some(Utc::now().to_rfc3339());
            drop(rt);
            self.emit_status_changed(&entry.workspace_id, &entry.service_id);
        }
    }

    async fn run_supervisor(
        self: Arc<Self>,
        entry: Arc<ServiceEntry>,
        stop_token: CancellationToken,
    ) {
        let mut backoff_secs = 1u64;

        loop {
            let ctx = entry.ctx.read().await.clone();
            let resolved_env = match resolve_env_map(&ctx.config.env, &ctx.resolver, &ctx.redactor) {
                Ok(env) => env,
                Err(err) => {
                    self.append_log(&entry, true, &err).await;
                    let mut rt = entry.runtime.lock().await;
                    rt.state = ServiceRunState::Crashed;
                    rt.pid = None;
                    rt.stopped_at = Some(Utc::now().to_rfc3339());
                    rt.last_error = Some(err);
                    rt.started_for_shutdown = false;
                    drop(rt);
                    self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                    break;
                }
            };

            let cwd = resolve_cwd(ctx.config.cwd.as_deref(), &ctx.workspace_dir);
            let mut cmd =
                match build_service_command(&ctx.config, &ctx.workspace_dir, &cwd, &resolved_env) {
                Ok(c) => c,
                Err(err) => {
                    self.append_log(&entry, true, &err).await;
                    let mut rt = entry.runtime.lock().await;
                    rt.state = ServiceRunState::Crashed;
                    rt.pid = None;
                    rt.stopped_at = Some(Utc::now().to_rfc3339());
                    rt.last_error = Some(err);
                    rt.started_for_shutdown = false;
                    drop(rt);
                    self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                    break;
                }
            };

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(err) => {
                    let msg = format!("failed to spawn service `{}`: {err}", ctx.config.id);
                    self.append_log(&entry, true, &msg).await;
                    let mut rt = entry.runtime.lock().await;
                    rt.state = ServiceRunState::Crashed;
                    rt.pid = None;
                    rt.stopped_at = Some(Utc::now().to_rfc3339());
                    rt.last_error = Some(msg);
                    drop(rt);
                    self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                    if !self
                        .wait_before_restart(&entry, &ctx, None, &stop_token, &mut backoff_secs)
                        .await
                    {
                        let mut rt = entry.runtime.lock().await;
                        rt.started_for_shutdown = false;
                        break;
                    }
                    continue;
                }
            };

            let pid = child.id();
            if let Some(p) = pid {
                if let Ok(mut guard) = self.live_pgids.lock() {
                    guard.insert(p);
                }
            }

            {
                let mut rt = entry.runtime.lock().await;
                rt.state = ServiceRunState::Running;
                rt.pid = pid;
                rt.started_at = Some(Utc::now().to_rfc3339());
                rt.stopped_at = None;
                rt.last_error = None;
                rt.started_for_shutdown = true;
            }
            self.append_log(
                &entry,
                false,
                &format!(
                    "started (pid {})",
                    pid.map(|p| p.to_string()).unwrap_or_else(|| "-".to_string())
                ),
            )
            .await;
            self.emit_status_changed(&entry.workspace_id, &entry.service_id);

            let out_task = child.stdout.take().map(|stdout| {
                let mgr = Arc::clone(&self);
                let ent = entry.clone();
                let red = ctx.redactor.clone();
                tokio::spawn(async move {
                    let mut lines = BufReader::new(stdout).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let cleaned = red.redact_str(&line);
                        mgr.append_log(&ent, false, &cleaned).await;
                    }
                })
            });

            let err_task = child.stderr.take().map(|stderr| {
                let mgr = Arc::clone(&self);
                let ent = entry.clone();
                let red = ctx.redactor.clone();
                tokio::spawn(async move {
                    let mut lines = BufReader::new(stderr).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let cleaned = red.redact_str(&line);
                        mgr.append_log(&ent, true, &cleaned).await;
                    }
                })
            });

            let wait_outcome = tokio::select! {
                res = child.wait() => WaitOutcome::Exited(res),
                _ = stop_token.cancelled() => WaitOutcome::Cancelled,
            };

            match wait_outcome {
                WaitOutcome::Cancelled => {
                    let grace_cap = {
                        let rt = entry.runtime.lock().await;
                        rt.grace_cap
                    };
                    let mut timeout_dur = Duration::from_millis(ctx.config.stop_timeout_ms.max(100));
                    if let Some(cap) = grace_cap {
                        timeout_dur = timeout_dur.min(cap);
                    }

                    if let Some(stop_cmd) = ctx.config.stop_command.as_deref() {
                        self.run_stop_command(&entry, &ctx, stop_cmd, timeout_dur)
                            .await;
                    }

                    if let Some(p) = pid {
                        signal_process_group(p, SignalKind::Term);
                    }
                    let terminated = tokio::time::timeout(timeout_dur, child.wait()).await;
                    let final_code = match terminated {
                        Ok(Ok(status)) => status.code(),
                        Ok(Err(_)) => None,
                        Err(_) => {
                            if let Some(p) = pid {
                                signal_process_group(p, SignalKind::Kill);
                            }
                            let _ = child.kill().await;
                            tokio::time::timeout(Duration::from_millis(400), child.wait())
                                .await
                                .ok()
                                .and_then(|r| r.ok())
                                .and_then(|s| s.code())
                        }
                    };

                    if let Some(t) = out_task {
                        let _ = tokio::time::timeout(Duration::from_millis(250), t).await;
                    }
                    if let Some(t) = err_task {
                        let _ = tokio::time::timeout(Duration::from_millis(250), t).await;
                    }
                    if let Some(p) = pid {
                        if let Ok(mut guard) = self.live_pgids.lock() {
                            guard.remove(&p);
                        }
                    }

                    {
                        let mut rt = entry.runtime.lock().await;
                        rt.state = ServiceRunState::Stopped;
                        rt.pid = None;
                        rt.exit_code = final_code;
                        rt.stopped_at = Some(Utc::now().to_rfc3339());
                        rt.started_for_shutdown = false;
                    }
                    self.append_log(&entry, false, "stopped cleanly").await;
                    self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                    break;
                }
                WaitOutcome::Exited(wait_res) => {
                    if let Some(t) = out_task {
                        let _ = tokio::time::timeout(Duration::from_millis(250), t).await;
                    }
                    if let Some(t) = err_task {
                        let _ = tokio::time::timeout(Duration::from_millis(250), t).await;
                    }
                    if let Some(p) = pid {
                        if let Ok(mut guard) = self.live_pgids.lock() {
                            guard.remove(&p);
                        }
                    }

                    let (exit_code, success, err_note) = match wait_res {
                        Ok(st) => {
                            let code = st.code();
                            if st.success() {
                                (code, true, None)
                            } else {
                                (
                                    code,
                                    false,
                                    Some(format!(
                                        "exited with status {}",
                                        code.map(|c| c.to_string()).unwrap_or_else(|| "signal".to_string())
                                    )),
                                )
                            }
                        }
                        Err(err) => (None, false, Some(format!("wait failed: {err}"))),
                    };

                    if let Some(msg) = &err_note {
                        self.append_log(&entry, true, msg).await;
                    } else {
                        self.append_log(&entry, false, "exited with code 0").await;
                    }

                    let will_restart =
                        self.should_restart(&ctx.config.restart_policy, success);
                    if !will_restart {
                        let keep_armed = ctx.config.stop_command.is_some();
                        let mut rt = entry.runtime.lock().await;
                        rt.state = if success {
                            ServiceRunState::Stopped
                        } else {
                            ServiceRunState::Crashed
                        };
                        rt.pid = None;
                        rt.exit_code = exit_code;
                        rt.stopped_at = Some(Utc::now().to_rfc3339());
                        rt.last_error = err_note;
                        rt.started_for_shutdown = keep_armed;
                        drop(rt);
                        self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                        break;
                    }

                    {
                        let mut rt = entry.runtime.lock().await;
                        rt.state = if success {
                            ServiceRunState::Stopped
                        } else {
                            ServiceRunState::Crashed
                        };
                        rt.pid = None;
                        rt.exit_code = exit_code;
                        rt.stopped_at = Some(Utc::now().to_rfc3339());
                        rt.last_error = err_note;
                    }
                    self.emit_status_changed(&entry.workspace_id, &entry.service_id);

                    if !self
                        .wait_before_restart(&entry, &ctx, exit_code, &stop_token, &mut backoff_secs)
                        .await
                    {
                        break;
                    }
                }
            }
        }
    }

    fn should_restart(&self, policy: &ServiceRestartPolicy, exited_ok: bool) -> bool {
        match policy {
            ServiceRestartPolicy::Never => false,
            ServiceRestartPolicy::OnFailure => !exited_ok,
            ServiceRestartPolicy::Always => true,
        }
    }

    async fn wait_before_restart(
        &self,
        entry: &Arc<ServiceEntry>,
        ctx: &ServiceContext,
        exit_code: Option<i32>,
        stop_token: &CancellationToken,
        backoff_secs: &mut u64,
    ) -> bool {
        let delay_secs = (*backoff_secs).min(10);
        *backoff_secs = (*backoff_secs * 2).min(10);
        let code_str = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".to_string());
        self.append_log(
            entry,
            false,
            &format!(
                "restarting `{}` in {}s (policy={:?}, last exit={})",
                ctx.config.id, delay_secs, ctx.config.restart_policy, code_str
            ),
        )
        .await;

        tokio::select! {
            _ = stop_token.cancelled() => {
                if let Some(stop_cmd) = ctx.config.stop_command.as_deref() {
                    self.run_stop_command(
                        entry,
                        ctx,
                        stop_cmd,
                        Duration::from_millis(ctx.config.stop_timeout_ms.max(100)),
                    )
                    .await;
                }
                let mut rt = entry.runtime.lock().await;
                rt.state = ServiceRunState::Stopped;
                rt.pid = None;
                rt.started_for_shutdown = false;
                drop(rt);
                self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                false
            }
            _ = tokio::time::sleep(Duration::from_secs(delay_secs)) => {
                let mut rt = entry.runtime.lock().await;
                rt.restart_count = rt.restart_count.saturating_add(1);
                rt.state = ServiceRunState::Starting;
                drop(rt);
                self.emit_status_changed(&entry.workspace_id, &entry.service_id);
                true
            }
        }
    }

    async fn run_stop_command(
        &self,
        entry: &Arc<ServiceEntry>,
        ctx: &ServiceContext,
        stop_cmd_raw: &str,
        timeout_dur: Duration,
    ) {
        let trimmed = stop_cmd_raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let resolved_env = match resolve_env_map(&ctx.config.env, &ctx.resolver, &ctx.redactor) {
            Ok(env) => env,
            Err(err) => {
                self.append_log(entry, true, &format!("stop_command env error: {err}"))
                    .await;
                return;
            }
        };
        let cwd = resolve_cwd(ctx.config.cwd.as_deref(), &ctx.workspace_dir);
        let mut cmd = shell_inline_command(trimmed);
        cmd.current_dir(&cwd)
            .envs(&resolved_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.as_std_mut().process_group(0);
        }

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                self.append_log(entry, true, &format!("failed to spawn stop_command: {err}"))
                    .await;
                return;
            }
        };
        let stop_pid = child.id();
        match tokio::time::timeout(timeout_dur, child.wait_with_output()).await {
            Ok(Ok(output)) => {
                let stdout = ctx
                    .redactor
                    .redact_str(&String::from_utf8_lossy(&output.stdout));
                let stderr = ctx
                    .redactor
                    .redact_str(&String::from_utf8_lossy(&output.stderr));
                for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
                    self.append_log(entry, false, &format!("[stop] {line}"))
                        .await;
                }
                for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
                    self.append_log(entry, true, &format!("[stop] {line}"))
                        .await;
                }
                if !output.status.success() {
                    self.append_log(
                        entry,
                        true,
                        &format!(
                            "stop_command exited with status {}",
                            output.status.code().unwrap_or(-1)
                        ),
                    )
                    .await;
                }
            }
            Ok(Err(err)) => {
                self.append_log(entry, true, &format!("stop_command error: {err}"))
                    .await;
            }
            Err(_) => {
                if let Some(p) = stop_pid {
                    signal_process_group(p, SignalKind::Kill);
                }
                self.append_log(
                    entry,
                    true,
                    &format!("stop_command timed out after {}ms", timeout_dur.as_millis()),
                )
                .await;
            }
        }
    }

    async fn append_log(&self, entry: &Arc<ServiceEntry>, is_stderr: bool, raw_line: &str) {
        let now_str = Local::now().format("%H:%M:%S");
        let clipped = truncate_single_line(raw_line, MAX_LOG_LINE_CHARS);
        let formatted = if is_stderr {
            format!("[{now_str} stderr] {clipped}")
        } else {
            format!("[{now_str}] {clipped}")
        };

        let should_emit = {
            let mut rt = entry.runtime.lock().await;
            if rt.recent_logs.len() >= MAX_RECENT_LOG_LINES {
                rt.recent_logs.pop_front();
            }
            rt.recent_logs.push_back(formatted);

            let now = Instant::now();
            match rt.last_log_emit {
                Some(prev)
                    if now.duration_since(prev)
                        < Duration::from_millis(LOG_EMIT_MIN_INTERVAL_MS) =>
                {
                    false
                }
                _ => {
                    rt.last_log_emit = Some(now);
                    true
                }
            }
        };
        if should_emit {
            self.emit_status_changed(&entry.workspace_id, &entry.service_id);
        }
    }

    async fn build_status(&self, entry: &Arc<ServiceEntry>) -> ManagedServiceStatus {
        let ctx = entry.ctx.read().await.clone();
        let rt = entry.runtime.lock().await;
        let len = rt.recent_logs.len();
        let skip = len.saturating_sub(MAX_RETURNED_LOG_LINES);
        let recent_logs: Vec<String> = rt.recent_logs.iter().skip(skip).cloned().collect();

        ManagedServiceStatus {
            workspace_id: entry.workspace_id.clone(),
            workspace_name: ctx.workspace_name,
            id: ctx.config.id.clone(),
            name: ctx
                .config
                .name
                .clone()
                .unwrap_or_else(|| ctx.config.id.clone()),
            description: ctx.config.description.clone(),
            enabled: ctx.config.enabled,
            state: rt.state,
            pid: rt.pid,
            started_at: rt.started_at.clone(),
            stopped_at: rt.stopped_at.clone(),
            exit_code: rt.exit_code,
            restart_count: rt.restart_count,
            last_error: rt.last_error.clone(),
            restart_policy: ctx.config.restart_policy,
            has_stop_command: ctx
                .config
                .stop_command
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            recent_logs,
        }
    }

    fn emit_status_changed(&self, workspace_id: &str, service_id: &str) {
        let _ = self.events_tx.send(RunEvent::ServiceStatusChanged {
            workspace_id: workspace_id.to_string(),
            service_id: service_id.to_string(),
        });
    }
}

impl Drop for ServiceManager {
    fn drop(&mut self) {
        let pgids: Vec<u32> = match self.live_pgids.lock() {
            Ok(guard) => guard.iter().copied().collect(),
            Err(_) => Vec::new(),
        };
        if pgids.is_empty() {
            return;
        }
        for &p in &pgids {
            signal_process_group(p, SignalKind::Term);
        }
        std::thread::sleep(Duration::from_millis(120));
        for &p in &pgids {
            signal_process_group(p, SignalKind::Kill);
        }
    }
}

enum WaitOutcome {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
}

enum SignalKind {
    Term,
    Kill,
}

fn signal_process_group(pgid: u32, sig: SignalKind) {
    #[cfg(unix)]
    {
        let flag = match sig {
            SignalKind::Term => "-TERM",
            SignalKind::Kill => "-KILL",
        };
        let target = format!("-{pgid}");
        let _ = std::process::Command::new("/bin/kill")
            .args([flag, "--", &target])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    {
        let _ = (pgid, sig);
    }
}

fn spec_changed(prev: &ManagedServiceConfig, next: &ManagedServiceConfig) -> bool {
    prev.command != next.command
        || prev.script != next.script
        || prev.stop_command != next.stop_command
        || prev.cwd != next.cwd
        || prev.env != next.env
        || prev.restart_policy != next.restart_policy
        || prev.stop_timeout_ms != next.stop_timeout_ms
}

fn resolve_env_map(
    raw_env: &BTreeMap<String, String>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (k, v) in raw_env {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let val = resolver
            .resolve_template(v, redactor)
            .map_err(|e| e.to_string())?;
        redactor.register(&val);
        out.insert(key.to_string(), val);
    }
    Ok(out)
}

fn resolve_cwd(cwd: Option<&str>, workspace_dir: &Path) -> PathBuf {
    match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => {
            let p = Path::new(c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            }
        }
        None => workspace_dir.to_path_buf(),
    }
}

fn shell_inline_command(raw_cmd: &str) -> Command {
    #[cfg(unix)]
    {
        let shell = if Path::new("/bin/bash").exists() {
            "/bin/bash"
        } else {
            "/bin/sh"
        };
        let mut c = Command::new(shell);
        c.arg("-c").arg(raw_cmd);
        c
    }
    #[cfg(not(unix))]
    {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(raw_cmd);
        c
    }
}

#[cfg(unix)]
fn is_executable_shebang_script(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut prefix = [0u8; 2];
    file.read_exact(&mut prefix).is_ok() && &prefix == b"#!"
}

#[cfg(not(unix))]
fn is_executable_shebang_script(_path: &Path) -> bool {
    false
}

fn build_service_command(
    cfg: &ManagedServiceConfig,
    workspace_dir: &Path,
    cwd: &Path,
    resolved_env: &BTreeMap<String, String>,
) -> Result<Command, String> {
    let inline_cmd = cfg.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let script_path = cfg.script.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = match (inline_cmd, script_path) {
        (Some(raw_cmd), None) => shell_inline_command(raw_cmd),
        (None, Some(rel_script)) => {
            let p = Path::new(rel_script);
            let resolved_script = if p.is_absolute() {
                p.to_path_buf()
            } else {
                let ws_cand = workspace_dir.join(p);
                if ws_cand.exists() {
                    ws_cand
                } else {
                    cwd.join(p)
                }
            };
            if !resolved_script.is_file() {
                return Err(format!(
                    "service `{}` script not found: `{}`",
                    cfg.id,
                    resolved_script.display()
                ));
            }
            #[cfg(unix)]
            {
                if is_executable_shebang_script(&resolved_script) {
                    Command::new(&resolved_script)
                } else {
                    let shell = if Path::new("/bin/bash").exists() {
                        "/bin/bash"
                    } else {
                        "/bin/sh"
                    };
                    let mut c = Command::new(shell);
                    c.arg(&resolved_script);
                    c
                }
            }
            #[cfg(not(unix))]
            {
                let mut c = Command::new("cmd");
                c.arg("/C").arg(&resolved_script);
                c
            }
        }
        _ => {
            return Err(format!(
                "service `{}` must specify either `command` or `script`",
                cfg.id
            ));
        }
    };

    cmd.current_dir(cwd)
        .envs(resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.as_std_mut().process_group(0);
    }

    Ok(cmd)
}

fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let cleaned = s.trim_end_matches(['\r', '\n']);
    let mut count = 0;
    for (byte_idx, _) in cleaned.char_indices() {
        if count == max_chars {
            return format!("{}...", &cleaned[..byte_idx]);
        }
        count += 1;
    }
    cleaned.to_string()
}
