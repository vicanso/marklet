use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrefsFileStamp {
    exists: bool,
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[derive(Debug, Clone)]
struct CachedPrefsEntry {
    stamp: PrefsFileStamp,
    prefs: UserPreferencesFile,
    exists: bool,
}

fn prefs_cache() -> &'static Mutex<HashMap<PathBuf, CachedPrefsEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedPrefsEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stat_prefs_file(path: &Path) -> Option<PrefsFileStamp> {
    match fs::metadata(path) {
        Ok(m) => Some(PrefsFileStamp {
            exists: true,
            modified: m.modified().ok(),
            len: m.len(),
            #[cfg(unix)]
            dev: std::os::unix::fs::MetadataExt::dev(&m),
            #[cfg(unix)]
            ino: std::os::unix::fs::MetadataExt::ino(&m),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(PrefsFileStamp {
            exists: false,
            modified: None,
            len: 0,
            #[cfg(unix)]
            dev: 0,
            #[cfg(unix)]
            ino: 0,
        }),
        Err(_) => None,
    }
}

use serde::{Deserialize, Serialize};

use super::kv_cache::GlobalKvCacheConfig;
use super::web_search::GlobalWebSearchConfig;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn default_true() -> bool {
    true
}

fn default_run_retention_days() -> u32 {
    30
}

fn default_empty_patrol_retention_hours() -> u32 {
    2
}

fn default_trace_log_retention_days() -> u32 {
    7
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

/// Tiered retention configuration for SQLite run history and JSONL trace logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetentionPolicyConfig {
    #[serde(default = "default_run_retention_days")]
    pub run_retention_days: u32,
    #[serde(default = "default_empty_patrol_retention_hours")]
    pub empty_patrol_retention_hours: u32,
    #[serde(default = "default_trace_log_retention_days")]
    pub trace_log_retention_days: u32,
    #[serde(default = "default_true")]
    pub skip_empty_patrol_trace_logs: bool,
}

impl Default for RetentionPolicyConfig {
    fn default() -> Self {
        Self {
            run_retention_days: default_run_retention_days(),
            empty_patrol_retention_hours: default_empty_patrol_retention_hours(),
            trace_log_retention_days: default_trace_log_retention_days(),
            skip_empty_patrol_trace_logs: true,
        }
    }
}

impl RetentionPolicyConfig {
    /// Clamps retention counts and TTL bounds while keeping `0` as "unlimited/keep forever".
    pub fn sanitize(&mut self) {
        if self.run_retention_days > 0 {
            self.run_retention_days = self.run_retention_days.clamp(1, 3650);
        }
        if self.empty_patrol_retention_hours > 0 {
            self.empty_patrol_retention_hours = self.empty_patrol_retention_hours.clamp(1, 8760);
        }
        if self.trace_log_retention_days > 0 {
            self.trace_log_retention_days = self.trace_log_retention_days.clamp(1, 365);
        }
    }
}

/// System notification delivery preferences stored in `config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationPrefsConfig {
    /// Delivery mode: `"enabled"` (banner + sound + Dock bounce), `"silent"` (banner only,
    /// no sound or Dock bounce), or `"muted"` (suppress all OS notifications and Dock bounce).
    pub mode: String,
    /// Notify on failed top-level non-debug/non-eval workflow runs.
    #[serde(default = "default_true")]
    pub on_failure: bool,
    /// Notify when a run pauses for tool approval or human input.
    #[serde(default = "default_true")]
    pub on_approval: bool,
}

impl Default for NotificationPrefsConfig {
    fn default() -> Self {
        Self {
            mode: "enabled".to_string(),
            on_failure: true,
            on_approval: true,
        }
    }
}

impl NotificationPrefsConfig {
    pub fn sanitize(&mut self) {
        normalize_enum(&mut self.mode, &["enabled", "silent", "muted"], "enabled");
    }
}

/// Auto-update check preferences stored in `config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatePrefsConfig {
    /// Whether to silently check for updates on launch at most once per 48 hours.
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// Unix timestamp (seconds) of the last update check (`0` if never checked).
    #[serde(default)]
    pub last_check_at: i64,
    /// Exact release version the user asked to skip from automatic update prompts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skipped_version: String,
}

impl Default for UpdatePrefsConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_check_at: 0,
            skipped_version: String::new(),
        }
    }
}

impl UpdatePrefsConfig {
    pub fn sanitize(&mut self) {
        if self.last_check_at < 0 {
            self.last_check_at = 0;
        }
        self.skipped_version = self.skipped_version.trim().chars().take(64).collect();
    }
}

fn normalize_enum(slot: &mut String, allowed: &[&str], fallback: &str) {
    let trimmed = slot.trim();
    if let Some(matched) = allowed.iter().find(|&&v| v == trimmed) {
        *slot = (*matched).to_string();
    } else {
        *slot = fallback.to_string();
    }
}

/// Visibility settings for collapsible left-sidebar sections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarSectionsConfig {
    #[serde(default = "default_true")]
    pub quick_runs: bool,
    #[serde(default = "default_true")]
    pub approvals: bool,
    #[serde(default = "default_true")]
    pub running: bool,
    #[serde(default = "default_true")]
    pub recent: bool,
}

impl Default for SidebarSectionsConfig {
    fn default() -> Self {
        Self {
            quick_runs: true,
            approvals: true,
            running: true,
            recent: true,
        }
    }
}

/// Saved quick-run preset entry persisted in `config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuickRunPresetConfig {
    pub id: String,
    pub title: String,
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default = "default_empty_object")]
    pub input: serde_json::Value,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub use_clipboard: bool,
    #[serde(default)]
    pub created_at: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Saved reusable workflow template entry persisted in `config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTemplateConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub markdown: String,
    #[serde(default)]
    pub created_at: String,
}

/// Persisted standalone (detached) Workspace Panel window entry in `config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachedPanelPrefConfig {
    pub workspace_id: String,
    pub panel_name: String,
    #[serde(default)]
    pub always_on_top: bool,
}

/// User UI, filter, workspace, and studio preferences stored in `<marklet_home>/config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPreferencesFile {
    pub language: String,
    pub theme: String,
    pub density: String,
    pub default_home_tab: String,
    pub default_editor_mode: String,
    pub editor_font_size: u16,
    pub show_test_runner_by_default: bool,
    pub show_dev_gallery: bool,
    pub onboarding_dismissed: bool,
    pub active_workspace_id: String,
    pub sidebar_open: bool,
    pub sidebar_recent_open: bool,
    pub panel_column_open: bool,
    pub panel_column_width: u16,
    pub recent_runs_limit: usize,
    pub sidebar_sections: SidebarSectionsConfig,
    pub sessions_hide_empty: bool,
    pub sessions_source_filter: String,
    pub sessions_status_filter: String,
    pub sessions_workspace_filter: String,
    pub stats_range: String,
    pub stats_scope: String,
    pub schedules_filter: String,
    pub tools_source_filter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_overview_visit_at: Option<String>,
    #[serde(default)]
    pub retention: RetentionPolicyConfig,
    #[serde(default)]
    pub kv_cache: GlobalKvCacheConfig,
    #[serde(default)]
    pub web_search: GlobalWebSearchConfig,
    #[serde(default)]
    pub notifications: NotificationPrefsConfig,
    #[serde(default)]
    pub updates: UpdatePrefsConfig,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quick_run_shortcut: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_run_presets: Vec<QuickRunPresetConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_templates: Vec<CustomTemplateConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detached_panels: Vec<DetachedPanelPrefConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for UserPreferencesFile {
    fn default() -> Self {
        Self {
            language: "system".to_string(),
            theme: "system".to_string(),
            density: "comfortable".to_string(),
            default_home_tab: "overview".to_string(),
            default_editor_mode: "visual".to_string(),
            editor_font_size: 13,
            show_test_runner_by_default: true,
            show_dev_gallery: false,
            onboarding_dismissed: false,
            active_workspace_id: "starter".to_string(),
            sidebar_open: true,
            sidebar_recent_open: true,
            panel_column_open: true,
            panel_column_width: 340,
            recent_runs_limit: 8,
            sidebar_sections: SidebarSectionsConfig::default(),
            sessions_hide_empty: false,
            sessions_source_filter: "all".to_string(),
            sessions_status_filter: "all".to_string(),
            sessions_workspace_filter: "all".to_string(),
            stats_range: "7d".to_string(),
            stats_scope: "all".to_string(),
            schedules_filter: "all".to_string(),
            tools_source_filter: "used".to_string(),
            last_overview_visit_at: None,
            retention: RetentionPolicyConfig::default(),
            kv_cache: GlobalKvCacheConfig::default(),
            web_search: GlobalWebSearchConfig::default(),
            notifications: NotificationPrefsConfig::default(),
            updates: UpdatePrefsConfig::default(),
            quick_run_shortcut: String::new(),
            quick_run_presets: Vec::new(),
            custom_templates: Vec::new(),
            detached_panels: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl UserPreferencesFile {
    /// Normalizes out-of-range or unknown enum values back to safe defaults.
    pub fn sanitize(&mut self) {
        normalize_enum(&mut self.language, &["system", "en", "zh"], "system");
        normalize_enum(&mut self.theme, &["system", "light", "dark"], "system");
        normalize_enum(&mut self.density, &["comfortable", "compact"], "comfortable");
        normalize_enum(
            &mut self.default_home_tab,
            &["overview", "sessions"],
            "overview",
        );
        normalize_enum(
            &mut self.default_editor_mode,
            &["visual", "split", "editor"],
            "visual",
        );
        if !matches!(self.editor_font_size, 12 | 13 | 14 | 15) {
            self.editor_font_size = 13;
        }
        self.recent_runs_limit = self.recent_runs_limit.clamp(1, 50);
        self.panel_column_width = if self.panel_column_width == 0 {
            340
        } else {
            self.panel_column_width.clamp(260, 560)
        };

        let active_ws = self.active_workspace_id.trim();
        self.active_workspace_id = if active_ws.is_empty() {
            "starter".to_string()
        } else {
            active_ws.to_string()
        };

        normalize_enum(
            &mut self.sessions_source_filter,
            &["all", "manual", "schedule"],
            "all",
        );
        normalize_enum(
            &mut self.sessions_status_filter,
            &["all", "waiting_approval", "running", "completed", "failed"],
            "all",
        );
        let ws_filter = self.sessions_workspace_filter.trim();
        self.sessions_workspace_filter = if ws_filter.is_empty() {
            "all".to_string()
        } else {
            ws_filter.to_string()
        };

        normalize_enum(
            &mut self.stats_range,
            &["today", "7d", "30d", "all"],
            "7d",
        );
        normalize_enum(&mut self.stats_scope, &["workspace", "all"], "all");
        normalize_enum(
            &mut self.schedules_filter,
            &["all", "services", "workflows"],
            "all",
        );
        normalize_enum(
            &mut self.tools_source_filter,
            &["used", "all", "local", "mcp"],
            "used",
        );
        self.last_overview_visit_at = self
            .last_overview_visit_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && chrono::DateTime::parse_from_rfc3339(s).is_ok())
            .map(str::to_string);
        self.retention.sanitize();
        self.kv_cache.sanitize();
        self.web_search.sanitize();
        self.notifications.sanitize();
        self.updates.sanitize();
        self.quick_run_shortcut = self
            .quick_run_shortcut
            .trim()
            .chars()
            .take(64)
            .collect();

        for preset in &mut self.quick_run_presets {
            preset.workspace = preset
                .workspace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if !preset.input.is_object() {
                preset.input = default_empty_object();
            }
        }

        let mut seen_detached = std::collections::HashSet::new();
        let mut clean_detached = Vec::with_capacity(self.detached_panels.len());
        for entry in self.detached_panels.drain(..) {
            let ws = entry.workspace_id.trim().to_string();
            let panel = entry.panel_name.trim().to_string();
            if ws.is_empty() || panel.is_empty() {
                continue;
            }
            if seen_detached.insert((ws.clone(), panel.clone())) {
                clean_detached.push(DetachedPanelPrefConfig {
                    workspace_id: ws,
                    panel_name: panel,
                    always_on_top: entry.always_on_top,
                });
                if clean_detached.len() >= 20 {
                    break;
                }
            }
        }
        self.detached_panels = clean_detached;
    }
}

/// Returns `<marklet_home>/config/preferences.yaml`.
pub fn preferences_file_path(marklet_home: &Path) -> PathBuf {
    marklet_home.join("config").join("preferences.yaml")
}

/// Loads user preferences from `<marklet_home>/config/preferences.yaml`, returning `(prefs, exists)`.
pub fn load_preferences_with_status(marklet_home: &Path) -> (UserPreferencesFile, bool) {
    let path = preferences_file_path(marklet_home);
    let stamp = stat_prefs_file(&path);
    if let Some(ref st) = stamp
        && let Ok(cache) = prefs_cache().lock()
        && let Some(entry) = cache.get(&path)
        && entry.stamp == *st
    {
        return (entry.prefs.clone(), entry.exists);
    }

    let (prefs, exists) = if !path.exists() {
        (UserPreferencesFile::default(), false)
    } else if let Ok(raw) = fs::read_to_string(&path) {
        if raw.trim().is_empty() {
            (UserPreferencesFile::default(), false)
        } else {
            match crate::config::yaml_util::from_yaml_str::<UserPreferencesFile>(&raw) {
                Ok(mut parsed) => {
                    parsed.sanitize();
                    (parsed, true)
                }
                Err(_) => (UserPreferencesFile::default(), false),
            }
        }
    } else {
        (UserPreferencesFile::default(), false)
    };

    if let Some(latest_stamp) = stat_prefs_file(&path)
        && let Ok(mut cache) = prefs_cache().lock()
    {
        if cache.len() >= 64 && !cache.contains_key(&path) {
            cache.clear();
        }
        cache.insert(
            path,
            CachedPrefsEntry {
                stamp: latest_stamp,
                prefs: prefs.clone(),
                exists,
            },
        );
    }
    (prefs, exists)
}

/// Atomically persists sanitized user preferences to `<marklet_home>/config/preferences.yaml`.
pub fn save_preferences(
    marklet_home: &Path,
    prefs: &UserPreferencesFile,
) -> Result<(UserPreferencesFile, PathBuf), String> {
    let mut clean = prefs.clone();
    clean.sanitize();

    let path = preferences_file_path(marklet_home);
    let config_dir = path
        .parent()
        .ok_or_else(|| "invalid preferences file path".to_string())?;
    fs::create_dir_all(config_dir)
        .map_err(|e| format!("failed to create config dir {}: {e}", config_dir.display()))?;

    let yaml = crate::config::yaml_util::to_yaml_string(&clean)
        .map_err(|e| format!("failed to serialize preferences YAML: {e}"))?;

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = config_dir.join(format!(
        ".preferences.yaml.tmp.{}.{}",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::write(&tmp_path, &yaml) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temp preferences {}: {e}",
            tmp_path.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to replace preferences file {}: {e}",
            path.display()
        ));
    }
    if let Some(latest_stamp) = stat_prefs_file(&path)
        && let Ok(mut cache) = prefs_cache().lock()
    {
        if cache.len() >= 64 && !cache.contains_key(&path) {
            cache.clear();
        }
        cache.insert(
            path.clone(),
            CachedPrefsEntry {
                stamp: latest_stamp,
                prefs: clean.clone(),
                exists: true,
            },
        );
    }
    Ok((clean, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn missing_preferences_file_returns_defaults() {
        let dir = tempdir().unwrap();
        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(!exists);
        assert_eq!(prefs, UserPreferencesFile::default());
        assert!(!preferences_file_path(dir.path()).exists());
    }

    #[test]
    fn roundtrips_and_fills_partial_yaml_with_defaults() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "language: zh\ntheme: dark\nsessions_hide_empty: true\nsessions_source_filter: schedule\n",
        )
        .unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(prefs.language, "zh");
        assert_eq!(prefs.theme, "dark");
        assert!(prefs.sessions_hide_empty);
        assert_eq!(prefs.sessions_source_filter, "schedule");
        assert_eq!(prefs.density, "comfortable");
        assert_eq!(prefs.stats_range, "7d");
        assert_eq!(prefs.stats_scope, "all");
        assert!(prefs.sidebar_open);

        let mut modified = prefs.clone();
        modified.stats_range = "30d".to_string();
        modified.quick_run_presets.push(QuickRunPresetConfig {
            id: "preset_1".to_string(),
            title: "Check QA".to_string(),
            workflow: "after_sale_qa".to_string(),
            workspace: None,
            input: serde_json::json!({"question": "hi"}),
            pinned: true,
            use_clipboard: false,
            created_at: "2026-12-03T00:00:00Z".to_string(),
        });
        let (saved, path) = save_preferences(dir.path(), &modified).unwrap();
        assert!(path.exists());
        assert_eq!(saved.stats_range, "30d");

        let (reloaded, reloaded_exists) = load_preferences_with_status(dir.path());
        assert!(reloaded_exists);
        assert_eq!(reloaded.stats_range, "30d");
        assert_eq!(reloaded.quick_run_presets.len(), 1);
        assert_eq!(reloaded.quick_run_presets[0].title, "Check QA");
    }

    #[test]
    fn sanitizes_invalid_values_and_preserves_extra_fields() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "language: fr\ntheme: neon\neditor_font_size: 99\nrecent_runs_limit: 500\nsessions_source_filter: bogus\nstats_range: 1y\nstats_scope: bogus\ncustom_unknown_key: keep_me\n",
        )
        .unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(prefs.language, "system");
        assert_eq!(prefs.theme, "system");
        assert_eq!(prefs.editor_font_size, 13);
        assert_eq!(prefs.recent_runs_limit, 50);
        assert_eq!(prefs.sessions_source_filter, "all");
        assert_eq!(prefs.stats_range, "7d");
        assert_eq!(prefs.stats_scope, "all");
        assert_eq!(
            prefs.extra.get("custom_unknown_key"),
            Some(&serde_json::json!("keep_me"))
        );

        save_preferences(dir.path(), &prefs).unwrap();
        let (after, _) = load_preferences_with_status(dir.path());
        assert_eq!(
            after.extra.get("custom_unknown_key"),
            Some(&serde_json::json!("keep_me"))
        );
    }

    #[test]
    fn malformed_yaml_falls_back_cleanly_to_defaults() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(cfg_dir.join("preferences.yaml"), "::: [not valid yaml").unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(!exists);
        assert_eq!(prefs, UserPreferencesFile::default());
    }

    #[test]
    fn retention_policy_roundtrips_and_sanitizes() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "retention:\n  run_retention_days: 99999\n  empty_patrol_retention_hours: 99999\n  trace_log_retention_days: 900\n  skip_empty_patrol_trace_logs: false\n",
        )
        .unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(prefs.retention.run_retention_days, 3650);
        assert_eq!(prefs.retention.empty_patrol_retention_hours, 8760);
        assert_eq!(prefs.retention.trace_log_retention_days, 365);
        assert!(!prefs.retention.skip_empty_patrol_trace_logs);

        assert_eq!(
            UserPreferencesFile::default()
                .retention
                .empty_patrol_retention_hours,
            2
        );

        let mut custom = UserPreferencesFile::default();
        custom.retention.run_retention_days = 0;
        custom.retention.empty_patrol_retention_hours = 6;
        custom.retention.trace_log_retention_days = 14;
        save_preferences(dir.path(), &custom).unwrap();
        let (reloaded, _) = load_preferences_with_status(dir.path());
        assert_eq!(reloaded.retention.run_retention_days, 0);
        assert_eq!(reloaded.retention.empty_patrol_retention_hours, 6);
        assert_eq!(reloaded.retention.trace_log_retention_days, 14);
        assert!(reloaded.retention.skip_empty_patrol_trace_logs);
    }

    #[test]
    fn kv_cache_preferences_roundtrip_and_sanitization() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut custom = UserPreferencesFile::default();
        custom.kv_cache.backend = "CLUSTER".to_string();
        custom.kv_cache.redis_url = "  ${REDIS_CLUSTER_NODES}  ".to_string();
        custom.kv_cache.key_prefix = " prod:app ".to_string();
        custom.kv_cache.timeout_ms = 99_999;
        custom.kv_cache.fallback = "LOCAL".to_string();

        save_preferences(dir.path(), &custom).unwrap();
        let (loaded, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(loaded.kv_cache.backend, "redis_cluster");
        assert_eq!(loaded.kv_cache.redis_url, "${REDIS_CLUSTER_NODES}");
        assert_eq!(loaded.kv_cache.key_prefix, "prod:app");
        assert_eq!(loaded.kv_cache.timeout_ms, 30_000);
        assert_eq!(loaded.kv_cache.fallback, "local");
    }

    #[test]
    fn notification_preferences_roundtrip_and_sanitization() {
        let defaults = UserPreferencesFile::default().notifications;
        assert_eq!(defaults.mode, "enabled");
        assert!(defaults.on_failure);
        assert!(defaults.on_approval);

        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "notifications:\n  mode: loud\n  on_failure: false\n  on_approval: true\n",
        )
        .unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(prefs.notifications.mode, "enabled");
        assert!(!prefs.notifications.on_failure);
        assert!(prefs.notifications.on_approval);

        let mut custom = prefs.clone();
        custom.notifications.mode = "silent".to_string();
        custom.notifications.on_approval = false;
        save_preferences(dir.path(), &custom).unwrap();
        let (reloaded, _) = load_preferences_with_status(dir.path());
        assert_eq!(reloaded.notifications.mode, "silent");
        assert!(!reloaded.notifications.on_failure);
        assert!(!reloaded.notifications.on_approval);

        custom.notifications.mode = "muted".to_string();
        save_preferences(dir.path(), &custom).unwrap();
        let (muted_reloaded, _) = load_preferences_with_status(dir.path());
        assert_eq!(muted_reloaded.notifications.mode, "muted");
    }

    #[test]
    fn detached_panels_preferences_roundtrip_and_sanitization() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "detached_panels:\n  - workspace_id: '  starter  '\n    panel_name: ' companion '\n    always_on_top: true\n  - workspace_id: 'starter'\n    panel_name: 'companion'\n    always_on_top: false\n  - workspace_id: ''\n    panel_name: 'ignored'\n  - workspace_id: 'ws_2'\n    panel_name: 'metrics'\n",
        )
        .unwrap();

        let (prefs, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(
            prefs.detached_panels,
            vec![
                DetachedPanelPrefConfig {
                    workspace_id: "starter".to_string(),
                    panel_name: "companion".to_string(),
                    always_on_top: true,
                },
                DetachedPanelPrefConfig {
                    workspace_id: "ws_2".to_string(),
                    panel_name: "metrics".to_string(),
                    always_on_top: false,
                },
            ]
        );

        save_preferences(dir.path(), &prefs).unwrap();
        let (reloaded, _) = load_preferences_with_status(dir.path());
        assert_eq!(reloaded.detached_panels, prefs.detached_panels);
    }

    #[test]
    fn overview_visit_and_completed_status_roundtrip_and_sanitize() {
        let dir = tempdir().unwrap();
        let mut custom = UserPreferencesFile::default();
        custom.sessions_status_filter = "completed".to_string();
        custom.last_overview_visit_at = Some("2026-12-09T18:40:00Z".to_string());
        let (saved, _) = save_preferences(dir.path(), &custom).unwrap();
        assert_eq!(saved.sessions_status_filter, "completed");
        assert_eq!(
            saved.last_overview_visit_at.as_deref(),
            Some("2026-12-09T18:40:00Z")
        );

        let (reloaded, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(reloaded.sessions_status_filter, "completed");
        assert_eq!(
            reloaded.last_overview_visit_at.as_deref(),
            Some("2026-12-09T18:40:00Z")
        );

        let mut bad = reloaded;
        bad.last_overview_visit_at = Some("not-a-timestamp".to_string());
        bad.sanitize();
        assert_eq!(bad.last_overview_visit_at, None);
    }

    #[test]
    fn quick_run_shortcut_roundtrips_and_trims() {
        let dir = tempdir().unwrap();
        let mut prefs = UserPreferencesFile::default();
        prefs.quick_run_shortcut = "  mod+shift+m  ".to_string();
        let (saved, _) = save_preferences(dir.path(), &prefs).unwrap();
        assert_eq!(saved.quick_run_shortcut, "mod+shift+m");

        let (reloaded, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert_eq!(reloaded.quick_run_shortcut, "mod+shift+m");
    }

    #[test]
    fn update_preferences_roundtrip_legacy_compat_and_sanitize() {
        let defaults = UserPreferencesFile::default().updates;
        assert!(defaults.auto_check);
        assert_eq!(defaults.last_check_at, 0);
        assert!(defaults.skipped_version.is_empty());

        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        // Legacy file without `updates` key should hydrate defaults cleanly.
        fs::write(cfg_dir.join("preferences.yaml"), "language: en\n").unwrap();
        let (legacy, legacy_exists) = load_preferences_with_status(dir.path());
        assert!(legacy_exists);
        assert_eq!(legacy.updates, UpdatePrefsConfig::default());

        // Negative timestamp & padded skipped_version are sanitized.
        fs::write(
            cfg_dir.join("preferences.yaml"),
            "updates:\n  auto_check: false\n  last_check_at: -42\n  skipped_version: '  0.3.0  '\n",
        )
        .unwrap();
        let (loaded, exists) = load_preferences_with_status(dir.path());
        assert!(exists);
        assert!(!loaded.updates.auto_check);
        assert_eq!(loaded.updates.last_check_at, 0);
        assert_eq!(loaded.updates.skipped_version, "0.3.0");

        let mut custom = loaded.clone();
        custom.updates.last_check_at = 1_700_000_000;
        save_preferences(dir.path(), &custom).unwrap();
        let (reloaded, _) = load_preferences_with_status(dir.path());
        assert!(!reloaded.updates.auto_check);
        assert_eq!(reloaded.updates.last_check_at, 1_700_000_000);
        assert_eq!(reloaded.updates.skipped_version, "0.3.0");
    }
}
