//! Native Rust bridge between Marklet's Tokio workflow daemon and the NSH TSX workbench.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use marklet_core::engine::events::RunEvent;
use marklet_core::store::starter::{
    default_marklet_home, default_storage_namespace, marklet_env_name,
};
use marklet_daemon::{
    default_daemon_port, discover_healthy_daemon, start_http_server, DaemonConfig, DaemonState,
};
use nsh_core::prelude::*;
use serde_json::{json, Value};

static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static ENGINE_HANDLE: OnceLock<tokio::sync::Mutex<Option<NativeEngineHandle>>> = OnceLock::new();
static UI_VISIBLE: AtomicBool = AtomicBool::new(true);

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

unsafe extern "C" {
    fn mi_collect(force: bool);
}

fn ensure_allocator_reclaim_hook() {
    marklet_core::memory::register_allocator_reclaim_hook(|| unsafe {
        mi_collect(true);
    });
}

fn tokio_rt() -> &'static tokio::runtime::Runtime {
    ensure_allocator_reclaim_hook();
    marklet_core::ensure_tls_provider();
    TOKIO_RT.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 4))
            .unwrap_or(4);
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .max_blocking_threads(16)
            .enable_all()
            .thread_name("marklet-tokio")
            .build()
            .expect("failed to initialize marklet tokio runtime")
    })
}

fn engine_slot() -> &'static tokio::sync::Mutex<Option<NativeEngineHandle>> {
    ENGINE_HANDLE.get_or_init(|| tokio::sync::Mutex::new(None))
}

#[derive(Clone)]
enum NativeEngineHandle {
    InProcess {
        state: Arc<DaemonState>,
        daemon_url: Option<String>,
    },
    External {
        daemon_url: String,
        client: reqwest::Client,
    },
}

/// What the nshm exports to TSX, imported from `marklet-native`.
#[native_module("marklet-native")]
fn native(registry: &mut Registry) {
    ensure_allocator_reclaim_hook();
    registry.module::<MarkletNative>();
}

/// Bridge to the local Marklet workflow engine daemon, Turso session store, and OS helpers.
#[module]
pub struct MarkletNative;

#[module]
impl MarkletNative {
    /// Returns the environment-scoped frontend Storage key prefix (`""` in prod, `"dev:"` / `"test:"` in dev/test).
    pub fn storage_namespace() -> String {
        default_storage_namespace()
    }

    /// Connects to a healthy local `marklet serve` daemon or starts an in-process daemon,
    /// ensuring the starter workspace exists, and returns bootstrap JSON state.
    pub async fn bootstrap() -> Result<String, String> {
        UI_VISIBLE.store(true, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = bootstrap_inner().await;
            let _ = tx.send(res);
        });
        rx.await.map_err(|e| format!("bootstrap task cancelled: {e}"))?
    }

    /// Notifies the native event bridge whether the main workbench window is currently open,
    /// allowing intermediate step/stream events to be dropped while minimized to the system tray.
    pub fn set_ui_visible(visible: bool) {
        UI_VISIBLE.store(visible, Ordering::Relaxed);
        if !visible {
            if let Some(rt) = TOKIO_RT.get() {
                rt.spawn(async move {
                    let handle = {
                        let slot = engine_slot().lock().await;
                        slot.clone()
                    };
                    if let Some(handle) = handle {
                        let _ = request_with_handle(
                            &handle,
                            "POST",
                            "/api/v1/panels/dispose",
                            Some("{}".to_string()),
                        )
                        .await;
                    }
                    let _ = marklet_core::registry::evict_idle_sandbox_runtimes();
                    marklet_core::memory::reclaim_process_memory();
                });
            }
        }
    }

    /// Triggers an asynchronous allocator and idle QuickJS sandbox memory reclamation pass
    /// (`mi_collect` + platform `malloc_zone_pressure_relief` / `malloc_trim`).
    pub fn reclaim_memory() {
        ensure_allocator_reclaim_hook();
        if let Some(rt) = TOKIO_RT.get() {
            rt.spawn_blocking(|| {
                let _ = marklet_core::registry::evict_idle_sandbox_runtimes();
                marklet_core::memory::reclaim_process_memory();
            });
        } else {
            let _ = marklet_core::registry::evict_idle_sandbox_runtimes();
            marklet_core::memory::reclaim_process_memory();
        }
    }

    /// Dispatches a REST API request (`GET`, `POST`, `PUT`, `DELETE`) against the local
    /// daemon (in-process when owned, or HTTP when attached to an external daemon).
    pub async fn request(
        method: String,
        path: String,
        body: Option<String>,
    ) -> Result<String, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = request_inner(method, path, body).await;
            let _ = tx.send(res);
        });
        rx.await.map_err(|e| format!("request task cancelled: {e}"))?
    }

    /// Subscribes to live workflow, approval, and MCP events (`event` must be `"event"`),
    /// invoking `listener` with serialized `RunEvent` JSON strings until stopped.
    pub fn on(
        event: String,
        listener: Callback<String>,
        cx: CallCx<'_>,
    ) -> Result<Stop, String> {
        if event != "event" {
            return Err(format!("unknown MarkletNative event `{event}`"));
        }

        let (msg_tx, mut msg_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        tokio_rt().spawn(async move {
            run_event_forwarder(msg_tx, stop_rx).await;
        });

        let cb_holder = Rc::new(RefCell::new(Some(listener)));
        let cb_task = cb_holder.clone();
        cx.start(async move {
            while let Some(payload) = msg_rx.recv().await {
                let Some(cb) = cb_task.borrow().clone() else {
                    break;
                };
                cb.post(payload);
            }
        });

        Ok(Stop::new(move || {
            let _ = stop_tx.send(true);
            drop(cb_holder.borrow_mut().take());
        }))
    }

    /// Opens the native cross-platform folder picker dialog and returns the selected
    /// directory path, or `null` if cancelled or unavailable.
    pub async fn pick_directory() -> Result<Option<String>, String> {
        let picked = nsh_core::prelude::pick_paths(
            nsh_core::file_dialog::OpenDialog::folders().title("Select Marklet Workspace Directory"),
        )
        .await?;
        Ok(picked
            .and_then(|mut paths| paths.drain(..).next())
            .map(|p| p.to_string_lossy().into_owned()))
    }

    /// Reveals an existing local file or directory in the OS file manager (Finder / Explorer / etc.).
    pub async fn reveal_path(path: String) -> Result<(), String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("revealPath requires a non-empty path".to_string());
        }
        nsh_core::prelude::reveal_path(std::path::PathBuf::from(trimmed)).await
    }

    /// Opens a local file or directory using the system default application.
    pub async fn open_path(path: String) -> Result<(), String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("openPath requires a non-empty path".to_string());
        }
        nsh_core::prelude::open_path(std::path::PathBuf::from(trimmed)).await
    }

    /// Moves a local file or directory to the system Trash / Recycle Bin, returning the
    /// resulting trash path where provided by the platform.
    pub async fn move_to_trash(path: String) -> Result<Option<String>, String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("moveToTrash requires a non-empty path".to_string());
        }
        let moved = nsh_core::prelude::move_to_trash(std::path::PathBuf::from(trimmed)).await?;
        Ok(moved.map(|p| p.to_string_lossy().into_owned()))
    }

    /// Writes exported UTF-8 text content to a user-selected absolute destination file path.
    pub async fn write_export_file(path: String, content: String) -> Result<(), String> {
        let trimmed = path.trim().to_string();
        if trimmed.is_empty() || !std::path::Path::new(&trimmed).is_absolute() {
            return Err("writeExportFile requires an absolute destination path".to_string());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = tokio::fs::write(&trimmed, content.as_bytes())
                .await
                .map_err(|e| format!("failed to write export file '{trimmed}': {e}"));
            let _ = tx.send(res);
        });
        rx.await
            .map_err(|e| format!("writeExportFile cancelled: {e}"))?
    }

    /// Gracefully shuts down the in-process daemon (stopping managed services and background tasks).
    pub async fn shutdown() -> Result<(), String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio_rt().spawn(async move {
            shutdown_inner().await;
            let _ = tx.send(());
        });
        let _ = rx.await;
        Ok(())
    }
}

async fn shutdown_inner() {
    if std::env::var("MARKLET_KEEP_ENGINE_ALIVE").as_deref() == Ok("1") {
        let state = {
            let slot = engine_slot().lock().await;
            match slot.as_ref() {
                Some(NativeEngineHandle::InProcess { state, .. }) if !state.is_shutting_down() => {
                    Some(state.clone())
                }
                _ => None,
            }
        };
        if let Some(state) = state {
            let _ = state.dispose_panels(None).await;
        }
        return;
    }

    let handle = {
        let mut slot = engine_slot().lock().await;
        slot.take()
    };
    if let Some(NativeEngineHandle::InProcess { state, .. }) = handle {
        state.shutdown().await;
    }
}

async fn bootstrap_inner() -> Result<String, String> {
    let marklet_home = default_marklet_home();
    let force_inprocess = std::env::var("MARKLET_FORCE_INPROCESS").as_deref() == Ok("1");
    let disable_bind = std::env::var("MARKLET_DISABLE_HTTP_BIND").as_deref() == Ok("1");

    {
        let mut slot = engine_slot().lock().await;
        if let Some(NativeEngineHandle::InProcess { state, .. }) = slot.as_ref()
            && state.is_shutting_down()
        {
            *slot = None;
        }
        if slot.is_none() {
            if !force_inprocess {
                if let Some(found) = discover_healthy_daemon(&marklet_home).await {
                    let client = reqwest::Client::builder()
                        .no_proxy()
                        .timeout(Duration::from_secs(30))
                        .build()
                        .map_err(|e| e.to_string())?;
                    *slot = Some(NativeEngineHandle::External {
                        daemon_url: found.url,
                        client,
                    });
                }
            }
            if slot.is_none() {
                let port = default_daemon_port();
                let state = DaemonState::initialize(DaemonConfig {
                    marklet_home: marklet_home.clone(),
                    host: "127.0.0.1".to_string(),
                    port,
                    approval_timeout_ms: marklet_core::config::workflow::DEFAULT_APPROVAL_TIMEOUT_MS,
                })
                .await?;
                let daemon_url = if disable_bind {
                    None
                } else {
                    match start_http_server(state.clone(), "127.0.0.1", port, true).await {
                        Ok((addr, _)) => Some(format!("http://{addr}")),
                        Err(_) => None,
                    }
                };
                *slot = Some(NativeEngineHandle::InProcess { state, daemon_url });
            }
        }
    }

    let handle = {
        let slot = engine_slot().lock().await;
        slot.clone()
            .ok_or_else(|| "engine handle unavailable after bootstrap".to_string())?
    };

    let (mode, daemon_url) = match &handle {
        NativeEngineHandle::InProcess { daemon_url, .. } => (
            "in_process",
            daemon_url.clone().unwrap_or_else(|| "in-process".to_string()),
        ),
        NativeEngineHandle::External { daemon_url, .. } => ("external", daemon_url.clone()),
    };

    let (health_res, ws_res, apr_res, prefs_res) = tokio::join!(
        request_with_handle(&handle, "GET", "/api/v1/health", None),
        request_with_handle(&handle, "GET", "/api/v1/workspaces", None),
        request_with_handle(&handle, "GET", "/api/v1/approvals", None),
        request_with_handle(&handle, "GET", "/api/v1/preferences", None),
    );
    let health_raw = health_res?;
    let ws_raw = ws_res?;
    let apr_raw = apr_res?;
    let prefs_raw = prefs_res.ok();

    let health: Value = serde_json::from_str(&health_raw).unwrap_or(Value::Null);
    let ws_val: Value = serde_json::from_str(&ws_raw).unwrap_or(json!({ "workspaces": [] }));
    let apr_val: Value = serde_json::from_str(&apr_raw).unwrap_or(json!({ "approvals": [] }));
    let prefs_val: Value = prefs_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null);

    Ok(json!({
        "daemonUrl": daemon_url,
        "markletHome": marklet_home.to_string_lossy(),
        "env": marklet_env_name(),
        "storageNamespace": default_storage_namespace(),
        "mode": mode,
        "health": health,
        "workspaces": ws_val["workspaces"],
        "pendingApprovals": apr_val["approvals"],
        "preferences": prefs_val["preferences"],
        "preferencesExists": prefs_val["exists"].as_bool().unwrap_or(false),
        "preferencesPath": prefs_val["path"],
    })
    .to_string())
}

async fn request_inner(
    method: String,
    path: String,
    body: Option<String>,
) -> Result<String, String> {
    let handle = {
        let mut slot = engine_slot().lock().await;
        if let Some(NativeEngineHandle::InProcess { state, .. }) = slot.as_ref()
            && state.is_shutting_down()
        {
            *slot = None;
        }
        slot.clone()
    };
    let Some(handle) = handle else {
        // Auto-bootstrap if called early
        let _ = bootstrap_inner().await?;
        let slot = engine_slot().lock().await;
        let h = slot
            .clone()
            .ok_or_else(|| "engine not initialized".to_string())?;
        return request_with_handle(&h, &method, &path, body).await;
    };
    request_with_handle(&handle, &method, &path, body).await
}

async fn request_with_handle(
    handle: &NativeEngineHandle,
    method: &str,
    path: &str,
    body: Option<String>,
) -> Result<String, String> {
    match handle {
        NativeEngineHandle::InProcess { state, .. } => {
            let (status, text) = state.in_process_request(method, path, body).await?;
            if status >= 400 {
                return Err(extract_error_message(&text, status));
            }
            Ok(text)
        }
        NativeEngineHandle::External { daemon_url, client } => {
            let url = format!("{daemon_url}{path}");
            let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
            let mut req = client.request(m, url);
            if let Some(b) = body {
                req = req
                    .header("content-type", "application/json")
                    .body(b);
            }
            let resp = req.send().await.map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            let text = resp.text().await.map_err(|e| e.to_string())?;
            if status >= 400 {
                return Err(extract_error_message(&text, status));
            }
            Ok(text)
        }
    }
}

fn extract_error_message(text: &str, status: u16) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(text) {
        if let Some(msg) = val.get("error").and_then(|v| v.as_str()) {
            return msg.to_string();
        }
    }
    if text.trim().is_empty() {
        format!("HTTP {status}")
    } else {
        text.to_string()
    }
}

fn should_forward_event(evt: &RunEvent) -> bool {
    if UI_VISIBLE.load(Ordering::Relaxed) {
        return true;
    }
    !matches!(
        evt,
        RunEvent::StepStarted { .. }
            | RunEvent::StepStreamDelta { .. }
            | RunEvent::StepFinished { .. }
            | RunEvent::PanelUpdated { .. }
    )
}

fn should_forward_sse_json(trimmed: &str) -> bool {
    if UI_VISIBLE.load(Ordering::Relaxed) {
        return true;
    }
    if trimmed.contains("\"step_started\"")
        || trimmed.contains("\"step_stream_delta\"")
        || trimmed.contains("\"step_finished\"")
        || trimmed.contains("\"panel_updated\"")
    {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if matches!(
                val.get("event").and_then(Value::as_str),
                Some("step_started" | "step_stream_delta" | "step_finished" | "panel_updated")
            ) {
                return false;
            }
        }
    }
    true
}

const DELTA_COALESCE_MS: u64 = 20;

#[derive(Debug, Clone)]
struct PendingDelta {
    trace_id: String,
    session_id: String,
    step_id: String,
    delta: String,
}

#[derive(Default)]
struct DeltaCoalescer {
    order: Vec<(String, String)>,
    entries: HashMap<(String, String), PendingDelta>,
}

impl DeltaCoalescer {
    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    fn push(&mut self, trace_id: String, session_id: String, step_id: String, delta: String) {
        let key = (trace_id.clone(), step_id.clone());
        if let Some(existing) = self.entries.get_mut(&key) {
            if !session_id.is_empty() {
                existing.session_id = session_id;
            }
            existing.delta.push_str(&delta);
        } else {
            self.order.push(key.clone());
            self.entries.insert(
                key,
                PendingDelta {
                    trace_id,
                    session_id,
                    step_id,
                    delta,
                },
            );
        }
    }

    fn drain_events(&mut self) -> Vec<RunEvent> {
        let mut out = Vec::with_capacity(self.order.len());
        for key in self.order.drain(..) {
            if let Some(entry) = self.entries.remove(&key) {
                out.push(RunEvent::StepStreamDelta {
                    trace_id: entry.trace_id,
                    session_id: entry.session_id,
                    step_id: entry.step_id,
                    delta: entry.delta,
                });
            }
        }
        out
    }

    fn flush(&mut self, msg_tx: &tokio::sync::mpsc::UnboundedSender<String>) -> bool {
        for evt in self.drain_events() {
            if let Ok(json_str) = serde_json::to_string(&evt) {
                if msg_tx.send(json_str).is_err() {
                    return false;
                }
            }
        }
        true
    }
}

async fn run_event_forwarder(
    msg_tx: tokio::sync::mpsc::UnboundedSender<String>,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if *stop_rx.borrow() {
            return;
        }
        let handle = {
            let slot = engine_slot().lock().await;
            slot.clone()
        };
        let Some(handle) = handle else {
            tokio::select! {
                _ = stop_rx.changed() => return,
                _ = tokio::time::sleep(Duration::from_millis(100)) => continue,
            }
        };

        let mut coalescer = DeltaCoalescer::default();
        let flush_sleep = tokio::time::sleep(Duration::from_millis(DELTA_COALESCE_MS));
        tokio::pin!(flush_sleep);
        let mut flush_armed = false;

        match handle {
            NativeEngineHandle::InProcess { state, .. } => {
                let mut rx = state.events_tx.subscribe();
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => {
                            if *stop_rx.borrow() {
                                let _ = coalescer.flush(&msg_tx);
                                return;
                            }
                        }
                        _ = &mut flush_sleep, if flush_armed => {
                            flush_armed = false;
                            if !coalescer.flush(&msg_tx) {
                                return;
                            }
                        }
                        evt_res = rx.recv() => {
                            match evt_res {
                                Ok(evt) => {
                                    if !should_forward_event(&evt) {
                                        continue;
                                    }
                                    if let RunEvent::StepStreamDelta { trace_id, session_id, step_id, delta } = evt {
                                        coalescer.push(trace_id, session_id, step_id, delta);
                                        if !flush_armed {
                                            flush_sleep.as_mut().reset(
                                                tokio::time::Instant::now() + Duration::from_millis(DELTA_COALESCE_MS),
                                            );
                                            flush_armed = true;
                                        }
                                        continue;
                                    }
                                    if !coalescer.is_empty() {
                                        flush_armed = false;
                                        if !coalescer.flush(&msg_tx) {
                                            return;
                                        }
                                    }
                                    if let Ok(json_str) = serde_json::to_string(&evt) {
                                        if msg_tx.send(json_str).is_err() {
                                            return;
                                        }
                                    }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    if !coalescer.is_empty() {
                                        flush_armed = false;
                                        if !coalescer.flush(&msg_tx) {
                                            return;
                                        }
                                    }
                                    continue;
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                    let _ = coalescer.flush(&msg_tx);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            NativeEngineHandle::External { daemon_url, client } => {
                let sse_url = format!("{daemon_url}/api/v1/events");
                let resp = match client.get(&sse_url).timeout(Duration::from_secs(3600)).send().await {
                    Ok(r) if r.status().is_success() => r,
                    _ => {
                        tokio::select! {
                            _ = stop_rx.changed() => return,
                            _ = tokio::time::sleep(Duration::from_secs(1)) => continue,
                        }
                    }
                };
                let mut stream = resp.bytes_stream();
                let mut buf = String::new();
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => {
                            if *stop_rx.borrow() {
                                let _ = coalescer.flush(&msg_tx);
                                return;
                            }
                        }
                        _ = &mut flush_sleep, if flush_armed => {
                            flush_armed = false;
                            if !coalescer.flush(&msg_tx) {
                                return;
                            }
                        }
                        chunk_opt = stream.next() => {
                            let Some(Ok(bytes)) = chunk_opt else {
                                if !coalescer.is_empty() {
                                    let _ = coalescer.flush(&msg_tx);
                                }
                                break;
                            };
                            buf.push_str(&String::from_utf8_lossy(&bytes));
                            while let Some(nl_idx) = buf.find('\n') {
                                let line = buf[..nl_idx].trim_end_matches('\r').to_string();
                                buf.drain(..=nl_idx);
                                if let Some(data) = line.strip_prefix("data:") {
                                    let trimmed = data.trim();
                                    if trimmed.is_empty() || !should_forward_sse_json(trimmed) {
                                        continue;
                                    }
                                    if trimmed.contains("\"step_stream_delta\"") {
                                        if let Ok(RunEvent::StepStreamDelta {
                                            trace_id,
                                            session_id,
                                            step_id,
                                            delta,
                                        }) = serde_json::from_str::<RunEvent>(trimmed)
                                        {
                                            coalescer.push(trace_id, session_id, step_id, delta);
                                            if !flush_armed {
                                                flush_sleep.as_mut().reset(
                                                    tokio::time::Instant::now() + Duration::from_millis(DELTA_COALESCE_MS),
                                                );
                                                flush_armed = true;
                                            }
                                            continue;
                                        }
                                    }
                                    if !coalescer.is_empty() {
                                        flush_armed = false;
                                        if !coalescer.flush(&msg_tx) {
                                            return;
                                        }
                                    }
                                    if msg_tx.send(trimmed.to_string()).is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_coalescer_merges_per_trace_and_step_in_order() {
        let mut coalescer = DeltaCoalescer::default();
        coalescer.push("t1".into(), "s1".into(), "step_a".into(), "Hello".into());
        coalescer.push("t2".into(), "s2".into(), "step_a".into(), "Other".into());
        coalescer.push("t1".into(), "s1".into(), "step_a".into(), ", world!".into());
        coalescer.push("t1".into(), "s1".into(), "step_b".into(), "Part2".into());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        assert!(coalescer.flush(&tx));
        assert!(coalescer.is_empty());

        let mut received = Vec::new();
        while let Ok(raw) = rx.try_recv() {
            let evt: RunEvent = serde_json::from_str(&raw).expect("valid RunEvent JSON");
            received.push(evt);
        }
        assert_eq!(received.len(), 3);
        match &received[0] {
            RunEvent::StepStreamDelta {
                trace_id,
                session_id,
                step_id,
                delta,
            } => {
                assert_eq!(trace_id, "t1");
                assert_eq!(session_id, "s1");
                assert_eq!(step_id, "step_a");
                assert_eq!(delta, "Hello, world!");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match &received[1] {
            RunEvent::StepStreamDelta {
                trace_id,
                session_id,
                step_id,
                delta,
            } => {
                assert_eq!(trace_id, "t2");
                assert_eq!(session_id, "s2");
                assert_eq!(step_id, "step_a");
                assert_eq!(delta, "Other");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match &received[2] {
            RunEvent::StepStreamDelta {
                trace_id,
                session_id,
                step_id,
                delta,
            } => {
                assert_eq!(trace_id, "t1");
                assert_eq!(session_id, "s1");
                assert_eq!(step_id, "step_b");
                assert_eq!(delta, "Part2");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
