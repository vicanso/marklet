use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::workflow::{parse_workflow_markdown, StepType};
use crate::store::turso::TursoStore;

/// Default executor lease heartbeat renewal interval (10 seconds).
pub const LEASE_RENEW_INTERVAL_MS: u64 = 10_000;
/// Default executor lease expiry TTL (30 seconds).
pub const LEASE_TTL_MS: u64 = 30_000;

/// Returns the effective lease TTL in milliseconds (overridable via `MARKLET_LEASE_TTL_MS` for fast tests).
pub fn effective_lease_ttl_ms() -> u64 {
    std::env::var("MARKLET_LEASE_TTL_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|v| v.clamp(100, 3_600_000))
        .unwrap_or(LEASE_TTL_MS)
}

/// Returns the lease renewal interval derived from `ttl_ms` (10s for default 30s TTL).
pub fn effective_lease_renew_interval_ms(ttl_ms: u64) -> u64 {
    (ttl_ms / 3).clamp(50, LEASE_RENEW_INTERVAL_MS)
}

/// Returns true for fatal Run Recovery errors that must bypass `retry` and `on_error`.
pub fn is_recovery_fatal_error(err: &str) -> bool {
    err.starts_with("replay_diverged:") || err.starts_with("interrupted_side_effect_unknown:")
}

/// Checks root and all descendant journals for any in-flight side-effecting call (`status == 'started' && side_effect == true`).
pub async fn check_tree_in_flight_side_effects(
    store: &TursoStore,
    root_trace_id: &str,
) -> Result<Option<(String, String)>, String> {
    let entries = store.list_tree_journal_entries(root_trace_id).await?;
    for entry in entries {
        if entry.status == "started" && entry.side_effect {
            let tool = entry
                .tool_name
                .unwrap_or_else(|| entry.kind.clone());
            return Ok(Some((tool, entry.position_key)));
        }
    }
    Ok(None)
}

struct TimerInner {
    active_since: Option<Instant>,
    pause_depth: usize,
}

/// Active-execution-time stopwatch supporting nested pause/resume (e.g. concurrent approvals/inputs)
/// and async watchdog waiting that excludes paused time and daemon downtime.
pub struct PausableActiveTimer {
    accumulated_ms: AtomicU64,
    inner: StdMutex<TimerInner>,
    replay_paused: AtomicBool,
    notify: Notify,
}

impl PausableActiveTimer {
    pub fn new(initial_ms: u64, start_paused_for_replay: bool) -> Arc<Self> {
        Arc::new(Self {
            accumulated_ms: AtomicU64::new(initial_ms),
            inner: StdMutex::new(TimerInner {
                active_since: if start_paused_for_replay {
                    None
                } else {
                    Some(Instant::now())
                },
                pause_depth: if start_paused_for_replay { 1 } else { 0 },
            }),
            replay_paused: AtomicBool::new(start_paused_for_replay),
            notify: Notify::new(),
        })
    }

    /// Resumes the timer once if it was initially paused for journal replay.
    pub fn end_replay_pause(&self) {
        if self
            .replay_paused
            .compare_exchange(true, false, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.resume();
        }
    }

    /// Pauses active execution accounting (nestable).
    pub fn pause(&self) {
        let mut guard = self.inner.lock().expect("timer mutex");
        if guard.pause_depth == 0 {
            if let Some(since) = guard.active_since.take() {
                let delta = since.elapsed().as_millis() as u64;
                self.accumulated_ms.fetch_add(delta, Ordering::SeqCst);
            }
        }
        guard.pause_depth += 1;
        drop(guard);
        self.notify.notify_waiters();
    }

    /// Resumes active execution accounting when the outermost pause ends.
    pub fn resume(&self) {
        let mut guard = self.inner.lock().expect("timer mutex");
        if guard.pause_depth > 0 {
            guard.pause_depth -= 1;
            if guard.pause_depth == 0 {
                guard.active_since = Some(Instant::now());
            }
        }
        drop(guard);
        self.notify.notify_waiters();
    }

    /// Returns total active execution time elapsed so far in milliseconds.
    pub fn elapsed_ms(&self) -> u64 {
        let guard = self.inner.lock().expect("timer mutex");
        let base = self.accumulated_ms.load(Ordering::SeqCst);
        let live = guard
            .active_since
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0);
        base.saturating_add(live)
    }

    pub fn is_paused(&self) -> bool {
        let guard = self.inner.lock().expect("timer mutex");
        guard.pause_depth > 0
    }

    /// Spawns a watchdog task that sets `timed_out_flag` and cancels `cancel` only once active
    /// execution time reaches `limit_ms`.
    pub fn spawn_watchdog(
        self: &Arc<Self>,
        limit_ms: u64,
        cancel: CancellationToken,
        timed_out_flag: Arc<AtomicBool>,
    ) -> JoinHandle<()> {
        let timer = self.clone();
        tokio::spawn(async move {
            loop {
                if cancel.is_cancelled() {
                    return;
                }
                let (elapsed, paused) = {
                    let guard = timer.inner.lock().expect("timer mutex");
                    let base = timer.accumulated_ms.load(Ordering::SeqCst);
                    let live = guard
                        .active_since
                        .map(|t| t.elapsed().as_millis() as u64)
                        .unwrap_or(0);
                    (base.saturating_add(live), guard.pause_depth > 0)
                };
                if !paused && elapsed >= limit_ms {
                    timed_out_flag.store(true, Ordering::SeqCst);
                    cancel.cancel();
                    return;
                }
                if paused {
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = timer.notify.notified() => continue,
                    }
                } else {
                    let rem = limit_ms.saturating_sub(elapsed).max(1);
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = timer.notify.notified() => continue,
                        _ = tokio::time::sleep(Duration::from_millis(rem)) => continue,
                    }
                }
            }
        })
    }
}

/// RAII guard that pauses workflow-level, step-level, and any ancestor active timers while waiting on a person.
pub struct ActiveTimerPauseGuard {
    timers: Vec<Arc<PausableActiveTimer>>,
}

impl ActiveTimerPauseGuard {
    pub fn new(
        workflow_timer: Option<Arc<PausableActiveTimer>>,
        step_timer: Option<Arc<PausableActiveTimer>>,
        ancestors: Vec<Arc<PausableActiveTimer>>,
    ) -> Self {
        let mut timers = Vec::with_capacity(ancestors.len() + 2);
        timers.extend(ancestors);
        if let Some(t) = workflow_timer {
            timers.push(t);
        }
        if let Some(t) = step_timer {
            timers.push(t);
        }
        for t in &timers {
            t.pause();
        }
        Self { timers }
    }
}

impl Drop for ActiveTimerPauseGuard {
    fn drop(&mut self) {
        for t in self.timers.iter().rev() {
            t.resume();
        }
    }
}

fn find_workflow_file_in_dir(wf_dir: &Path, name: &str) -> Option<(String, PathBuf, String)> {
    let clean = name.trim().trim_end_matches(".md");
    if clean.is_empty() {
        return None;
    }
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.exists() {
        if let Ok(raw) = std::fs::read_to_string(&direct) {
            return Some((format!("workflows/{clean}.md"), direct, raw));
        }
    }
    let entries = std::fs::read_dir(wf_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = parse_workflow_markdown(&raw) {
            if parsed.name == name || parsed.name == clean {
                let fname = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| format!("{clean}.md"));
                return Some((format!("workflows/{fname}"), path, raw));
            }
        }
    }
    None
}

fn collect_md_files_recursive(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_md_files_recursive(base, &path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
            if let Ok(bytes) = std::fs::read(&path) {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, bytes));
            }
        }
    }
}

fn collect_yaml_config_files(ws_path: &Path, single_rel: &str, dir_rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
    let single = ws_path.join(single_rel);
    if single.is_file() {
        if let Ok(bytes) = std::fs::read(&single) {
            out.push((single_rel.to_string(), bytes));
        }
    }
    let dir = ws_path.join(dir_rel);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                if let Ok(bytes) = std::fs::read(&path) {
                    let rel = path
                        .strip_prefix(ws_path)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.push((rel, bytes));
                }
            }
        }
    }
}

/// Computes the deterministic lowercase SHA-256 content hash for a workflow and its reachable
/// sub-workflows, all `prompts/*.md` files, and tool/connection config YAMLs (ADR-0015 / spec §4.3.5).
pub fn compute_workflow_definition_hash(ws_path: &Path, workflow_name: &str) -> String {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let wf_dir = ws_path.join("workflows");
    let mut visited_wfs: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::from([workflow_name.trim().to_string()]);
    let mut added_paths: HashSet<String> = HashSet::new();

    while let Some(wf_ref) = queue.pop_front() {
        if wf_ref.is_empty() || !visited_wfs.insert(wf_ref.clone()) {
            continue;
        }
        let Some((rel_path, _abs_path, raw)) = find_workflow_file_in_dir(&wf_dir, &wf_ref) else {
            continue;
        };
        if added_paths.insert(rel_path.clone()) {
            files.push((rel_path, raw.as_bytes().to_vec()));
        }
        if let Ok(parsed) = parse_workflow_markdown(&raw) {
            for step in &parsed.steps {
                if step.step_type == StepType::Workflow {
                    if let Some(target) = step
                        .workflow
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.contains("{{"))
                    {
                        queue.push_back(target.to_string());
                    }
                    for target in step.cases.values() {
                        let t = target.trim();
                        if !t.is_empty() && !t.contains("{{") {
                            queue.push_back(t.to_string());
                        }
                    }
                } else if step.step_type == StepType::Llm {
                    for target in &step.workflows {
                        let t = target.trim();
                        if !t.is_empty() {
                            queue.push_back(t.to_string());
                        }
                    }
                }
            }
        }
    }

    let prompts_dir = ws_path.join("prompts");
    if prompts_dir.is_dir() {
        collect_md_files_recursive(ws_path, &prompts_dir, &mut files);
    }

    collect_yaml_config_files(ws_path, "config/tools.yaml", "config/tools", &mut files);
    collect_yaml_config_files(
        ws_path,
        "config/connections.yaml",
        "config/connections",
        &mut files,
    );

    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);

    let mut hasher = Sha256::new();
    for (rel, bytes) in files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update([b'\n']);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
