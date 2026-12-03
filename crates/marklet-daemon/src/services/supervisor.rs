use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use marklet_core::config::schedules::ServiceRestartPolicy;
use marklet_core::engine::events::RunEvent;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use super::process_util::{
    build_service_command, resolve_cwd, resolve_env_map, shell_inline_command,
    signal_process_group, truncate_single_line, SignalKind, WaitOutcome,
};
use super::{
    ManagedServiceStatus, ServiceContext, ServiceEntry, ServiceManager, ServiceRunState,
    LOG_EMIT_MIN_INTERVAL_MS, MAX_LOG_LINE_CHARS, MAX_RECENT_LOG_LINES, MAX_RETURNED_LOG_LINES,
};

impl ServiceManager {
    pub(super) async fn find_entry(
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

    pub(super) async fn start_entry(
        self: &Arc<Self>,
        entry: Arc<ServiceEntry>,
    ) -> Result<(), String> {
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

    pub(super) async fn stop_entry(&self, entry: Arc<ServiceEntry>, grace_cap: Option<Duration>) {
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

    async fn mark_crashed_before_spawn(&self, entry: &Arc<ServiceEntry>, err: String) {
        self.append_log(entry, true, &err).await;
        let mut rt = entry.runtime.lock().await;
        rt.state = ServiceRunState::Crashed;
        rt.pid = None;
        rt.stopped_at = Some(Utc::now().to_rfc3339());
        rt.last_error = Some(err);
        rt.started_for_shutdown = false;
        drop(rt);
        self.emit_status_changed(&entry.workspace_id, &entry.service_id);
    }

    async fn run_supervisor(
        self: Arc<Self>,
        entry: Arc<ServiceEntry>,
        stop_token: CancellationToken,
    ) {
        let mut backoff_secs = 1u64;

        loop {
            let ctx = entry.ctx.read().await.clone();
            let resolved_env = match resolve_env_map(&ctx.config.env, &ctx.resolver, &ctx.redactor)
            {
                Ok(env) => env,
                Err(err) => {
                    self.mark_crashed_before_spawn(&entry, err).await;
                    break;
                }
            };

            let cwd = resolve_cwd(ctx.config.cwd.as_deref(), &ctx.workspace_dir);
            let mut cmd =
                match build_service_command(&ctx.config, &ctx.workspace_dir, &cwd, &resolved_env) {
                    Ok(c) => c,
                    Err(err) => {
                        self.mark_crashed_before_spawn(&entry, err).await;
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
                                        code.map(|c| c.to_string())
                                            .unwrap_or_else(|| "signal".to_string())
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
            .env("PATH", marklet_core::shell_env::effective_path())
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

    pub(super) async fn build_status(&self, entry: &Arc<ServiceEntry>) -> ManagedServiceStatus {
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

    pub(super) fn emit_status_changed(&self, workspace_id: &str, service_id: &str) {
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
