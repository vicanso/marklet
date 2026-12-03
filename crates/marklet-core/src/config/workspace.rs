use std::fmt;
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use super::workflow::DiagnosticSeverity;

pub const WORKSPACE_CONFIG_REL_PATH: &str = "config/workspace.yaml";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
}

impl WeekStart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Monday => "monday",
            Self::Sunday => "sunday",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "monday" => Some(Self::Monday),
            "sunday" => Some(Self::Sunday),
            _ => None,
        }
    }
}

impl fmt::Display for WeekStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceConfigFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week_start: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceConfig {
    pub timezone: String,
    pub week_start: WeekStart,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            timezone: system_iana_timezone(),
            week_start: WeekStart::Monday,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceConfigDiagnostic {
    pub code: String,
    pub severity: DiagnosticSeverity,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

pub fn workspace_config_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join(WORKSPACE_CONFIG_REL_PATH)
}

pub fn system_iana_timezone() -> String {
    TimeZone::system()
        .iana_name()
        .map(str::to_string)
        .unwrap_or_else(|| "UTC".to_string())
}

pub fn parse_iana_timezone(raw: &str) -> Option<TimeZone> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tz = TimeZone::get(trimmed).ok()?;
    tz.iana_name()?;
    Some(tz)
}

pub fn is_valid_iana_timezone(raw: &str) -> bool {
    parse_iana_timezone(raw).is_some()
}

pub fn validate_workspace_config(file: &WorkspaceConfigFile) -> Vec<WorkspaceConfigDiagnostic> {
    let mut diags = Vec::new();
    if let Some(tz) = &file.timezone {
        if !is_valid_iana_timezone(tz) {
            diags.push(WorkspaceConfigDiagnostic {
                code: "INVALID_TIMEZONE".to_string(),
                severity: DiagnosticSeverity::Error,
                message: format!("invalid IANA timezone '{tz}'"),
                field: Some("timezone".to_string()),
            });
        }
    }
    if let Some(ws) = &file.week_start {
        if WeekStart::parse_str(ws).is_none() {
            diags.push(WorkspaceConfigDiagnostic {
                code: "INVALID_WEEK_START".to_string(),
                severity: DiagnosticSeverity::Error,
                message: format!(
                    "invalid week_start '{ws}'; expected 'monday' or 'sunday'"
                ),
                field: Some("week_start".to_string()),
            });
        }
    }
    diags
}

pub fn resolve_workspace_config(
    file: &WorkspaceConfigFile,
) -> Result<WorkspaceConfig, Vec<WorkspaceConfigDiagnostic>> {
    let diags = validate_workspace_config(file);
    if diags
        .iter()
        .any(|d| matches!(d.severity, DiagnosticSeverity::Error))
    {
        return Err(diags);
    }
    let timezone = match &file.timezone {
        Some(raw) => {
            let trimmed = raw.trim();
            parse_iana_timezone(trimmed)
                .and_then(|tz| tz.iana_name().map(str::to_string))
                .unwrap_or_else(|| trimmed.to_string())
        }
        None => system_iana_timezone(),
    };
    let week_start = file
        .week_start
        .as_deref()
        .and_then(WeekStart::parse_str)
        .unwrap_or(WeekStart::Monday);
    Ok(WorkspaceConfig {
        timezone,
        week_start,
    })
}

pub fn load_workspace_config_file(workspace_dir: &Path) -> Result<WorkspaceConfigFile, String> {
    let path = workspace_config_path(workspace_dir);
    if !path.exists() {
        return Ok(WorkspaceConfigFile::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(WorkspaceConfigFile::default());
    }
    serde_yaml::from_str::<WorkspaceConfigFile>(&raw)
        .map_err(|e| format!("invalid {}: {e}", path.display()))
}

pub fn load_workspace_config(workspace_dir: &Path) -> Result<WorkspaceConfig, String> {
    let file = load_workspace_config_file(workspace_dir)?;
    resolve_workspace_config(&file).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

pub fn save_workspace_config_file(
    workspace_dir: &Path,
    file: &WorkspaceConfigFile,
) -> Result<WorkspaceConfig, String> {
    let resolved = resolve_workspace_config(file).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let path = workspace_config_path(workspace_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let yaml = serde_yaml::to_string(file)
        .map_err(|e| format!("failed to serialize workspace config: {e}"))?;
    std::fs::write(&path, yaml).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(resolved)
}

pub fn resolve_zoned_now(tz_name: Option<&str>) -> Result<jiff::ZonedDateTime, String> {
    let tz = match tz_name {
        Some(raw) => parse_iana_timezone(raw)
            .ok_or_else(|| format!("invalid_timezone: unknown IANA timezone '{raw}'"))?,
        None => TimeZone::system(),
    };
    Ok(jiff::Timestamp::now().to_zoned_datetime(tz))
}

pub fn capture_run_time_metadata(tz_name: Option<&str>) -> (String, String) {
    let tz = tz_name
        .and_then(parse_iana_timezone)
        .unwrap_or_else(TimeZone::system);
    let tz_label = tz
        .iana_name()
        .map(str::to_string)
        .unwrap_or_else(|| "UTC".to_string());
    let zoned = jiff::Timestamp::now().to_zoned_datetime(tz);
    (tz_label, zoned.to_string())
}
