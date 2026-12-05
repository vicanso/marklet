use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::kv_cache::GlobalKvCacheConfig;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn default_true() -> bool {
    true
}

fn default_run_retention_days() -> u32 {
    30
}

fn default_empty_patrol_retention_hours() -> u32 {
    24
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
    #[serde(default = "default_empty_object")]
    pub input: serde_json::Value,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub created_at: String,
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
    #[serde(default)]
    pub retention: RetentionPolicyConfig,
    #[serde(default)]
    pub kv_cache: GlobalKvCacheConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_run_presets: Vec<QuickRunPresetConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_templates: Vec<CustomTemplateConfig>,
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
            stats_scope: "workspace".to_string(),
            schedules_filter: "all".to_string(),
            tools_source_filter: "used".to_string(),
            retention: RetentionPolicyConfig::default(),
            kv_cache: GlobalKvCacheConfig::default(),
            quick_run_presets: Vec::new(),
            custom_templates: Vec::new(),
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
            &["all", "waiting_approval", "running", "failed"],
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
        normalize_enum(&mut self.stats_scope, &["workspace", "all"], "workspace");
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
        self.retention.sanitize();
        self.kv_cache.sanitize();

        for preset in &mut self.quick_run_presets {
            if !preset.input.is_object() {
                preset.input = default_empty_object();
            }
        }
    }
}

/// Returns `<marklet_home>/config/preferences.yaml`.
pub fn preferences_file_path(marklet_home: &Path) -> PathBuf {
    marklet_home.join("config").join("preferences.yaml")
}

/// Loads user preferences from `<marklet_home>/config/preferences.yaml`, returning `(prefs, exists)`.
pub fn load_preferences_with_status(marklet_home: &Path) -> (UserPreferencesFile, bool) {
    let path = preferences_file_path(marklet_home);
    if !path.exists() {
        return (UserPreferencesFile::default(), false);
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return (UserPreferencesFile::default(), false);
    };
    if raw.trim().is_empty() {
        return (UserPreferencesFile::default(), false);
    }
    match serde_yaml::from_str::<UserPreferencesFile>(&raw) {
        Ok(mut prefs) => {
            prefs.sanitize();
            (prefs, true)
        }
        Err(_) => (UserPreferencesFile::default(), false),
    }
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

    let yaml = serde_yaml::to_string(&clean)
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
        assert!(prefs.sidebar_open);

        let mut modified = prefs.clone();
        modified.stats_range = "30d".to_string();
        modified.quick_run_presets.push(QuickRunPresetConfig {
            id: "preset_1".to_string(),
            title: "Check QA".to_string(),
            workflow: "after_sale_qa".to_string(),
            input: serde_json::json!({"question": "hi"}),
            pinned: true,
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
            "language: fr\ntheme: neon\neditor_font_size: 99\nrecent_runs_limit: 500\nsessions_source_filter: bogus\nstats_range: 1y\ncustom_unknown_key: keep_me\n",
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
            24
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
}
