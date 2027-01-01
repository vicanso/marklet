use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use marklet_core::config::preferences::{
    load_preferences_with_status, QuickRunPresetConfig, UserPreferencesFile,
};
use marklet_core::config::workflow::{infer_input_fields_with_workspace, InferredInputField};
use marklet_core::engine::events::{ApprovalStatus, RunEvent, RunStatus};
use marklet_core::store::turso::RunListFilter;
use marklet_core::widgets::WidgetCardRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::services::ServiceRunState;
use crate::types::ProblemWorkflowKind;
use crate::DaemonState;

pub const WIDGET_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const SNAPSHOT_DEBOUNCE_MS: u64 = 350;
static NEXT_SNAPSHOT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetWorkspaceSummary {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetNeedsMeItem {
    pub kind: String,
    pub id: String,
    pub trace_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    pub subject: String,
    pub expires_at: String,
    pub created_at: String,
    pub deep_link_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetRunItem {
    pub trace_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    pub status: String,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub deep_link_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetProblemItem {
    pub kind: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub deep_link_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPulseSection {
    pub needs_me: Vec<WidgetNeedsMeItem>,
    pub running_runs: Vec<WidgetRunItem>,
    pub problems: Vec<WidgetProblemItem>,
    pub recent_finished: Vec<WidgetRunItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetQuickRunItem {
    pub id: String,
    pub title: String,
    pub workflow: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub input: Value,
    pub pinned: bool,
    pub use_clipboard: bool,
    pub can_direct_run: bool,
    pub deep_link_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetDailyPoint {
    pub date: String,
    pub runs: usize,
    pub failed_runs: usize,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetUsageSlice {
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_rate_pct: Option<u32>,
    pub total_tokens: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated_cost_usd: f64,
    pub estimated_cost_cny: f64,
    pub daily: Vec<WidgetDailyPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSnapshotPayload {
    pub schema_version: u32,
    pub generated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_url: Option<String>,
    pub language: String,
    pub workspaces: Vec<WidgetWorkspaceSummary>,
    pub pulse: WidgetPulseSection,
    pub quick_runs: Vec<WidgetQuickRunItem>,
    pub usage: BTreeMap<String, WidgetUsageSlice>,
    pub custom_cards: Vec<WidgetCardRecord>,
}

#[derive(Clone)]
pub(crate) struct ResolvedQuickRunPreset {
    pub item: WidgetQuickRunItem,
}

pub(crate) fn encode_uri_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn detect_system_language() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    let lang = CACHED.get_or_init(|| {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let lower = val.trim().to_ascii_lowercase();
                if lower.starts_with("zh") {
                    return "zh".to_string();
                }
                if lower.starts_with("en") {
                    return "en".to_string();
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(out) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
                    if stdout.contains("\"zh") || stdout.contains("zh-hans") || stdout.contains("zh-hant") {
                        return "zh".to_string();
                    }
                }
            }
        }
        "en".to_string()
    });
    if lang == "zh" {
        "zh"
    } else {
        "en"
    }
}

fn resolve_widget_language(pref: &str) -> String {
    match pref.trim().to_ascii_lowercase().as_str() {
        "zh" => "zh".to_string(),
        "en" => "en".to_string(),
        _ => detect_system_language().to_string(),
    }
}

fn preset_input_has_value(input: &Value, field_name: &str) -> bool {
    let Some(obj) = input.as_object() else {
        return false;
    };
    let Some(val) = obj.get(field_name) else {
        return false;
    };
    match val {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    }
}

fn can_preset_direct_run(
    preset: &QuickRunPresetConfig,
    inputs: Option<&[InferredInputField]>,
) -> bool {
    if preset.use_clipboard {
        return false;
    }
    let Some(fields) = inputs else {
        return false;
    };
    fields.iter().all(|f| {
        !f.required
            || f.default_value.is_some()
            || preset_input_has_value(&preset.input, &f.name)
    })
}

fn build_quick_run_deep_link(preset: &QuickRunPresetConfig, ws_id: &str) -> String {
    let input_json = serde_json::to_string(&preset.input).unwrap_or_else(|_| "{}".to_string());
    let clip = if preset.use_clipboard { "1" } else { "0" };
    format!(
        "marklet://run/{}?workspace={}&input={}&clipboard={clip}",
        encode_uri_component(&preset.workflow),
        encode_uri_component(ws_id),
        encode_uri_component(&input_json)
    )
}

fn should_sync_on_event(evt: &RunEvent) -> bool {
    matches!(
        evt,
        RunEvent::RunStarted { .. }
            | RunEvent::RunFinished { .. }
            | RunEvent::RunRecovered { .. }
            | RunEvent::ApprovalRequested { .. }
            | RunEvent::ApprovalResolved { .. }
            | RunEvent::HumanInputRequested { .. }
            | RunEvent::HumanInputResolved { .. }
            | RunEvent::AutorunStateChanged { .. }
            | RunEvent::WorkspaceChanged { .. }
            | RunEvent::ServiceStatusChanged { .. }
            | RunEvent::WidgetUpdated { .. }
    )
}

impl DaemonState {
    /// Returns `<marklet_home>/widgets/snapshot.json`.
    pub fn widget_snapshot_path(&self) -> PathBuf {
        self.marklet_home.join("widgets").join("snapshot.json")
    }

    pub(crate) fn make_widget_change_hook(
        &self,
    ) -> Arc<dyn Fn(&str, Option<&str>) + Send + Sync> {
        let tx = self.events_tx.clone();
        Arc::new(move |ws_id, widget_id| {
            let _ = tx.send(RunEvent::WidgetUpdated {
                workspace_id: ws_id.to_string(),
                widget_id: widget_id.map(str::to_string),
            });
        })
    }

    /// Signals the debounced widget snapshot sync task that state or preferences changed.
    pub fn notify_widget_snapshot_dirty(&self) {
        self.widget_sync_notify.notify_one();
    }

    /// Spawns the background debounced `snapshot.json` writer subscribed to daemon events.
    pub(crate) async fn start_widget_snapshot_sync(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._widget_sync_stop.write().await;
            if let Some(prev) = guard.take() {
                let _ = prev.send(());
            }
            *guard = Some(stop_tx);
        }

        let _ = self.rebuild_and_write_widget_snapshot(true).await;

        let mut rx = self.events_tx.subscribe();
        let notify = self.widget_sync_notify.clone();
        let state_weak = Arc::downgrade(self);

        tokio::spawn(async move {
            let delay = tokio::time::sleep(Duration::from_millis(SNAPSHOT_DEBOUNCE_MS));
            tokio::pin!(delay);
            let mut armed = false;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = notify.notified() => {
                        if !armed {
                            delay.as_mut().reset(
                                tokio::time::Instant::now() + Duration::from_millis(SNAPSHOT_DEBOUNCE_MS),
                            );
                            armed = true;
                        }
                    }
                    evt = rx.recv() => {
                        match evt {
                            Ok(ref ev) if should_sync_on_event(ev) => {
                                if !armed {
                                    delay.as_mut().reset(
                                        tokio::time::Instant::now() + Duration::from_millis(SNAPSHOT_DEBOUNCE_MS),
                                    );
                                    armed = true;
                                }
                            }
                            Ok(_) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                if !armed {
                                    delay.as_mut().reset(
                                        tokio::time::Instant::now() + Duration::from_millis(SNAPSHOT_DEBOUNCE_MS),
                                    );
                                    armed = true;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = &mut delay, if armed => {
                        armed = false;
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        if state.is_shutting_down() {
                            break;
                        }
                        let _ = state.rebuild_and_write_widget_snapshot(true).await;
                    }
                }
            }
        });
    }

    async fn collect_widget_workflow_metadata(
        &self,
        workspaces: &[marklet_core::store::turso::WorkspaceRecord],
    ) -> (
        HashMap<(String, String), String>,
        HashMap<(String, String), Vec<InferredInputField>>,
    ) {
        let mut titles = HashMap::new();
        let mut inputs = HashMap::new();
        for ws in workspaces {
            let ws_path = Path::new(&ws.path);
            let wf_dir = ws_path.join("workflows");
            if !wf_dir.is_dir() {
                continue;
            }
            let cached = self.workflow_cache.load(&wf_dir);
            for parsed in &cached.workflows {
                let key = (ws.id.clone(), parsed.name.clone());
                if let Some(t) = parsed
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    titles.insert(key.clone(), t.to_string());
                }
                inputs.insert(
                    key,
                    infer_input_fields_with_workspace(parsed, Some(ws_path)),
                );
            }
        }
        (titles, inputs)
    }

    pub(crate) async fn evaluate_quick_run_presets_with_meta(
        &self,
        prefs: &UserPreferencesFile,
        workspaces: &[marklet_core::store::turso::WorkspaceRecord],
        wf_inputs: &HashMap<(String, String), Vec<InferredInputField>>,
    ) -> Vec<ResolvedQuickRunPreset> {
        let ws_name_by_id: HashMap<&str, &str> = workspaces
            .iter()
            .map(|w| (w.id.as_str(), w.name.as_str()))
            .collect();

        let fallback_ws_id = if ws_name_by_id.contains_key(prefs.active_workspace_id.as_str()) {
            prefs.active_workspace_id.clone()
        } else {
            workspaces
                .first()
                .map(|w| w.id.clone())
                .unwrap_or_else(|| "starter".to_string())
        };

        let mut out = Vec::new();
        for preset in prefs.quick_run_presets.iter().filter(|p| p.pinned) {
            let resolved_ws_id = if let Some(explicit_ws) = preset
                .workspace
                .as_deref()
                .filter(|w| ws_name_by_id.contains_key(*w))
            {
                explicit_ws.to_string()
            } else if wf_inputs.contains_key(&(fallback_ws_id.clone(), preset.workflow.clone())) {
                fallback_ws_id.clone()
            } else if let Some(found) = workspaces
                .iter()
                .find(|w| wf_inputs.contains_key(&(w.id.clone(), preset.workflow.clone())))
            {
                found.id.clone()
            } else {
                fallback_ws_id.clone()
            };

            let ws_name = ws_name_by_id
                .get(resolved_ws_id.as_str())
                .copied()
                .unwrap_or(resolved_ws_id.as_str())
                .to_string();

            let fields = wf_inputs
                .get(&(resolved_ws_id.clone(), preset.workflow.clone()))
                .map(Vec::as_slice);
            let can_direct_run = can_preset_direct_run(preset, fields);
            let deep_link_url = build_quick_run_deep_link(preset, &resolved_ws_id);

            out.push(ResolvedQuickRunPreset {
                item: WidgetQuickRunItem {
                    id: preset.id.clone(),
                    title: preset.title.clone(),
                    workflow: preset.workflow.clone(),
                    workspace_id: resolved_ws_id,
                    workspace_name: ws_name,
                    input: preset.input.clone(),
                    pinned: preset.pinned,
                    use_clipboard: preset.use_clipboard,
                    can_direct_run,
                    deep_link_url,
                },
            });
        }
        out
    }

    pub(crate) async fn evaluate_quick_run_presets(&self) -> Vec<ResolvedQuickRunPreset> {
        let home = self.marklet_home.clone();
        let (prefs, _) = tokio::task::spawn_blocking(move || load_preferences_with_status(&home))
            .await
            .unwrap_or_default();
        let workspaces = self.store.list_workspaces().await.unwrap_or_default();
        let (_, wf_inputs) = self.collect_widget_workflow_metadata(&workspaces).await;
        self.evaluate_quick_run_presets_with_meta(&prefs, &workspaces, &wf_inputs)
            .await
    }

    async fn build_usage_slice(&self, range: &str, workspace_id: Option<&str>) -> WidgetUsageSlice {
        let Ok(stats) = self.get_stats(range, workspace_id).await else {
            return WidgetUsageSlice {
                total_runs: 0,
                completed_runs: 0,
                failed_runs: 0,
                success_rate_pct: None,
                total_tokens: 0,
                prompt_tokens: 0,
                completion_tokens: 0,
                estimated_cost_usd: 0.0,
                estimated_cost_cny: 0.0,
                daily: Vec::new(),
            };
        };
        let finished = stats.completed_runs
            + stats.failed_runs
            + stats.rejected_runs
            + stats.cancelled_runs;
        let success_rate_pct = if finished > 0 {
            Some(((stats.completed_runs as f64 / finished as f64) * 100.0).round() as u32)
        } else {
            None
        };
        let daily_len = stats.daily.len();
        let start = daily_len.saturating_sub(14);
        let daily = stats.daily[start..]
            .iter()
            .map(|d| WidgetDailyPoint {
                date: d.date.clone(),
                runs: d.runs,
                failed_runs: d.failed,
                total_tokens: d.total_tokens,
            })
            .collect();

        WidgetUsageSlice {
            total_runs: stats.total_runs,
            completed_runs: stats.completed_runs,
            failed_runs: stats.failed_runs,
            success_rate_pct,
            total_tokens: stats.tokens.total_tokens,
            prompt_tokens: stats.tokens.prompt_tokens,
            completion_tokens: stats.tokens.completion_tokens,
            estimated_cost_usd: stats.estimated_cost_usd,
            estimated_cost_cny: stats.estimated_cost_cny,
            daily,
        }
    }

    /// Rebuilds the complete macOS WidgetKit snapshot payload without modifying disk.
    pub async fn build_widget_snapshot_payload(
        &self,
        online: bool,
    ) -> Result<WidgetSnapshotPayload, String> {
        let now = Utc::now();
        let home = self.marklet_home.clone();
        let (prefs, _) = tokio::task::spawn_blocking(move || load_preferences_with_status(&home))
            .await
            .unwrap_or_default();
        let workspaces = self.store.list_workspaces().await?;
        let ws_name_by_id: HashMap<String, String> = workspaces
            .iter()
            .map(|w| (w.id.clone(), w.name.clone()))
            .collect();
        let (wf_titles, wf_inputs) = self.collect_widget_workflow_metadata(&workspaces).await;

        let mut approvals = self.store.list_pending_approvals().await.unwrap_or_default();
        self.hydrate_approvals_definition_changed(&mut approvals)
            .await;
        let mut human_inputs = self
            .approval_broker
            .human_inputs
            .list_pending_from_store()
            .await
            .unwrap_or_else(|_| self.approval_broker.human_inputs.list_pending());
        self.hydrate_human_inputs_definition_changed(&mut human_inputs)
            .await;

        let mut needs_me = Vec::new();
        for apr in approvals {
            if apr.status != ApprovalStatus::Pending {
                continue;
            }
            if chrono::DateTime::parse_from_rfc3339(&apr.expires_at)
                .map(|dt| dt.with_timezone(&Utc) <= now)
                .unwrap_or(false)
            {
                continue;
            }
            let ws_name = apr
                .workspace_name
                .clone()
                .or_else(|| ws_name_by_id.get(&apr.workspace_id).cloned())
                .unwrap_or_else(|| apr.workspace_id.clone());
            let wf_title = apr
                .workflow_title
                .clone()
                .or_else(|| wf_titles.get(&(apr.workspace_id.clone(), apr.workflow_name.clone())).cloned());
            needs_me.push(WidgetNeedsMeItem {
                kind: "approval".to_string(),
                id: apr.approval_id,
                deep_link_url: format!("marklet://runs/{}", encode_uri_component(&apr.trace_id)),
                trace_id: apr.trace_id,
                workspace_id: apr.workspace_id,
                workspace_name: ws_name,
                workflow_name: apr.workflow_name,
                workflow_title: wf_title,
                subject: apr.tool_name,
                expires_at: apr.expires_at,
                created_at: apr.created_at,
            });
        }
        for req in human_inputs {
            if chrono::DateTime::parse_from_rfc3339(&req.expires_at)
                .map(|dt| dt.with_timezone(&Utc) <= now)
                .unwrap_or(false)
            {
                continue;
            }
            let ws_name = req
                .workspace_name
                .clone()
                .or_else(|| ws_name_by_id.get(&req.workspace_id).cloned())
                .unwrap_or_else(|| req.workspace_id.clone());
            let wf_title = req
                .workflow_title
                .clone()
                .or_else(|| wf_titles.get(&(req.workspace_id.clone(), req.workflow_name.clone())).cloned());
            let subject = req
                .prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or(req.step_id);
            needs_me.push(WidgetNeedsMeItem {
                kind: "input".to_string(),
                id: req.request_id,
                deep_link_url: format!("marklet://runs/{}", encode_uri_component(&req.trace_id)),
                trace_id: req.trace_id,
                workspace_id: req.workspace_id,
                workspace_name: ws_name,
                workflow_name: req.workflow_name,
                workflow_title: wf_title,
                subject,
                expires_at: req.expires_at,
                created_at: req.created_at,
            });
        }
        needs_me.sort_by(|a, b| a.expires_at.cmp(&b.expires_at));

        let active_runs = self.store.list_active_runs(None).await.unwrap_or_default();
        let running_runs: Vec<WidgetRunItem> = active_runs
            .into_iter()
            .filter(|r| matches!(r.status, RunStatus::Queued | RunStatus::Running))
            .map(|r| {
                let wf_title = wf_titles
                    .get(&(r.workspace_id.clone(), r.workflow_name.clone()))
                    .cloned();
                WidgetRunItem {
                    deep_link_url: format!("marklet://runs/{}", encode_uri_component(&r.trace_id)),
                    trace_id: r.trace_id,
                    workspace_id: r.workspace_id,
                    workspace_name: r.workspace_name,
                    workflow_name: r.workflow_name,
                    workflow_title: wf_title,
                    status: r.status.as_str().to_string(),
                    started_at: r.started_at,
                    finished_at: None,
                    latency_ms: r.elapsed_ms,
                    error: None,
                }
            })
            .collect();

        let recent_rows = self
            .store
            .list_runs_with_filter(&RunListFilter {
                include_debug: false,
                top_level: true,
                limit: 30,
                ..Default::default()
            })
            .await
            .unwrap_or_default();
        let recent_finished: Vec<WidgetRunItem> = recent_rows
            .into_iter()
            .filter(|r| {
                matches!(
                    r.status,
                    RunStatus::Completed | RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
                )
            })
            .take(8)
            .map(|r| {
                let wf_title = wf_titles
                    .get(&(r.workspace_id.clone(), r.workflow_name.clone()))
                    .cloned();
                WidgetRunItem {
                    deep_link_url: format!("marklet://runs/{}", encode_uri_component(&r.trace_id)),
                    trace_id: r.trace_id,
                    workspace_id: r.workspace_id,
                    workspace_name: r.workspace_name,
                    workflow_name: r.workflow_name,
                    workflow_title: wf_title,
                    status: r.status.as_str().to_string(),
                    started_at: r.started_at,
                    finished_at: r.finished_at,
                    latency_ms: r.latency_ms,
                    error: r.error,
                }
            })
            .collect();

        let mut problems = Vec::new();
        if let Ok(problem_items) = self.autorun.overview_problems_without_probing(None).await {
            for p in problem_items {
                let kind_str = match p.kind {
                    ProblemWorkflowKind::AutorunSuspended => "autorun_suspended",
                    ProblemWorkflowKind::TokenBudgetExceeded => "token_budget_exceeded",
                    ProblemWorkflowKind::UnconfiguredNetwork => "unconfigured_network",
                    ProblemWorkflowKind::FailingStreak => "failing_streak",
                };
                let deep_link_url = match (p.kind, p.latest_trace_id.as_deref()) {
                    (ProblemWorkflowKind::FailingStreak, Some(tid)) if !tid.is_empty() => {
                        format!("marklet://runs/{}", encode_uri_component(tid))
                    }
                    _ => format!(
                        "marklet://overview?workspace={}&focus=problems",
                        encode_uri_component(&p.workspace_id)
                    ),
                };
                problems.push(WidgetProblemItem {
                    kind: kind_str.to_string(),
                    workspace_id: p.workspace_id,
                    workspace_name: p.workspace_name,
                    title: p.workflow_title.unwrap_or(p.workflow_name),
                    subtitle: p.latest_error,
                    updated_at: p.suspended_at.or(p.latest_run_at),
                    deep_link_url,
                });
            }
        }
        for svc in self.services.list_statuses(None).await {
            if svc.state == ServiceRunState::Crashed {
                problems.push(WidgetProblemItem {
                    kind: "service_crashed".to_string(),
                    deep_link_url: format!(
                        "marklet://overview?workspace={}&focus=services",
                        encode_uri_component(&svc.workspace_id)
                    ),
                    workspace_id: svc.workspace_id,
                    workspace_name: svc.workspace_name,
                    title: if svc.name.is_empty() { svc.id } else { svc.name },
                    subtitle: svc.last_error,
                    updated_at: svc.stopped_at,
                });
            }
        }

        let quick_runs = self
            .evaluate_quick_run_presets_with_meta(&prefs, &workspaces, &wf_inputs)
            .await
            .into_iter()
            .map(|r| r.item)
            .collect();

        let mut usage = BTreeMap::new();
        for range in ["24h", "7d", "30d"] {
            usage.insert(
                format!("all:{range}"),
                self.build_usage_slice(range, None).await,
            );
            for ws in &workspaces {
                usage.insert(
                    format!("{}:{range}", ws.id),
                    self.build_usage_slice(range, Some(&ws.id)).await,
                );
            }
        }

        let custom_cards = self.store.list_widget_cards(None).await.unwrap_or_default();
        let daemon_url = if online {
            self.listen_url.read().await.clone()
        } else {
            None
        };
        let daemon_pid = if online { Some(std::process::id()) } else { None };

        Ok(WidgetSnapshotPayload {
            schema_version: WIDGET_SNAPSHOT_SCHEMA_VERSION,
            generated_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            daemon_pid,
            daemon_url,
            language: resolve_widget_language(&prefs.language),
            workspaces: workspaces
                .into_iter()
                .map(|w| WidgetWorkspaceSummary {
                    id: w.id,
                    name: w.name,
                })
                .collect(),
            pulse: WidgetPulseSection {
                needs_me,
                running_runs,
                problems,
                recent_finished,
            },
            quick_runs,
            usage,
            custom_cards,
        })
    }

    /// Rebuilds the widget snapshot payload and atomically persists `<marklet_home>/widgets/snapshot.json`.
    pub async fn rebuild_and_write_widget_snapshot(
        &self,
        online: bool,
    ) -> Result<WidgetSnapshotPayload, String> {
        let payload = self.build_widget_snapshot_payload(online).await?;
        let target_path = self.widget_snapshot_path();
        let encoded = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;

        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let Some(parent) = target_path.parent() else {
                return Err("widget snapshot path has no parent directory".to_string());
            };
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let seq = NEXT_SNAPSHOT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = parent.join(format!(".snapshot.json.tmp.{}.{seq}", std::process::id()));
            std::fs::write(&tmp_path, &encoded).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp_path, &target_path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                e.to_string()
            })?;
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())??;

        Ok(payload)
    }
}
