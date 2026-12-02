use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::schedule::{parse_schedule, WorkflowScheduleInput};
use crate::config::tools::TsRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledJobTarget {
    Bash,
    Ts,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJobConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub schedule: WorkflowScheduleInput,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub target: ScheduledJobTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<TsRuntime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default = "default_empty_obj", skip_serializing_if = "is_empty_object")]
    pub args: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
    #[serde(default)]
    pub allow_overlap: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRestartPolicy {
    #[default]
    Never,
    OnFailure,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedServiceConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub restart_policy: ServiceRestartPolicy,
    #[serde(default = "default_stop_timeout_ms")]
    pub stop_timeout_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SchedulesYamlFile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<ScheduledJobConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ManagedServiceConfig>,
}

#[derive(Debug, thiserror::Error)]
pub enum SchedulesConfigError {
    #[error("failed to read schedules config `{0}`: {1}")]
    Io(String, String),
    #[error("invalid YAML in schedules config `{0}`: {1}")]
    Yaml(String, String),
    #[error("invalid schedules config: {0}")]
    Validation(String),
}

fn default_enabled() -> bool {
    true
}

fn default_empty_obj() -> Value {
    Value::Object(Map::new())
}

fn is_empty_object(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn default_timeout_ms() -> u64 {
    60_000
}

fn default_stop_timeout_ms() -> u64 {
    3_000
}

fn default_max_output_chars() -> usize {
    16_000
}

pub fn is_valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.' || c == '-')
}

pub fn parse_schedules_yaml(
    raw: &str,
    source_name: &str,
) -> Result<SchedulesYamlFile, SchedulesConfigError> {
    if raw.trim().is_empty() {
        return Ok(SchedulesYamlFile::default());
    }
    let parsed: SchedulesYamlFile = serde_yaml::from_str(raw)
        .map_err(|e| SchedulesConfigError::Yaml(source_name.to_string(), e.to_string()))?;
    validate_schedules_file(&parsed)?;
    Ok(parsed)
}

pub fn serialize_schedules_yaml(file: &SchedulesYamlFile) -> Result<String, SchedulesConfigError> {
    validate_schedules_file(file)?;
    serde_yaml::to_string(file)
        .map_err(|e| SchedulesConfigError::Yaml("config/schedules.yaml".to_string(), e.to_string()))
}

pub fn load_schedules_file(workspace_dir: &Path) -> Result<SchedulesYamlFile, SchedulesConfigError> {
    let path = workspace_dir.join("config").join("schedules.yaml");
    if !path.exists() {
        return Ok(SchedulesYamlFile::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| SchedulesConfigError::Io(path.display().to_string(), e.to_string()))?;
    parse_schedules_yaml(&raw, &path.display().to_string())
}

pub fn validate_schedules_file(file: &SchedulesYamlFile) -> Result<(), SchedulesConfigError> {
    let mut seen_ids = HashSet::new();
    for job in &file.jobs {
        let trimmed_id = job.id.trim();
        if !is_valid_job_id(trimmed_id) {
            return Err(SchedulesConfigError::Validation(format!(
                "scheduled job id `{}` must be 1-64 chars matching [a-z0-9_.-]+",
                job.id
            )));
        }
        if !seen_ids.insert(trimmed_id.to_string()) {
            return Err(SchedulesConfigError::Validation(format!(
                "duplicate scheduled job id `{}`",
                trimmed_id
            )));
        }
        parse_schedule(&job.schedule).map_err(|e| {
            SchedulesConfigError::Validation(format!(
                "scheduled job `{}` has invalid schedule: {e}",
                trimmed_id
            ))
        })?;
        if job.timeout_ms < 100 || job.timeout_ms > 3_600_000 {
            return Err(SchedulesConfigError::Validation(format!(
                "scheduled job `{}` timeout_ms `{}` must be between 100 and 3600000",
                trimmed_id, job.timeout_ms
            )));
        }
        if !matches!(job.args, Value::Null | Value::Object(_)) {
            return Err(SchedulesConfigError::Validation(format!(
                "scheduled job `{}` `args` must be a JSON object",
                trimmed_id
            )));
        }
        for k in job.env.keys() {
            if k.trim().is_empty() {
                return Err(SchedulesConfigError::Validation(format!(
                    "scheduled job `{}` contains an empty `env` key",
                    trimmed_id
                )));
            }
        }
        match job.target {
            ScheduledJobTarget::Bash => {
                let has_cmd = !job.command.as_deref().unwrap_or("").trim().is_empty();
                let has_script = !job.script.as_deref().unwrap_or("").trim().is_empty();
                if has_cmd == has_script {
                    return Err(SchedulesConfigError::Validation(format!(
                        "bash scheduled job `{}` must specify either `command` or `script` (mutually exclusive)",
                        trimmed_id
                    )));
                }
            }
            ScheduledJobTarget::Ts => {
                let has_code = !job.code.as_deref().unwrap_or("").trim().is_empty();
                let has_script = !job.script.as_deref().unwrap_or("").trim().is_empty();
                if has_code == has_script {
                    return Err(SchedulesConfigError::Validation(format!(
                        "ts scheduled job `{}` must specify either `code` or `script` (mutually exclusive)",
                        trimmed_id
                    )));
                }
                let effective_rt = job.runtime.unwrap_or_default();
                if effective_rt == TsRuntime::Sandbox && !job.env.is_empty() {
                    return Err(SchedulesConfigError::Validation(format!(
                        "ts scheduled job `{}` uses `runtime: sandbox` which does not accept `env` secrets; switch to `runtime: host`",
                        trimmed_id
                    )));
                }
            }
            ScheduledJobTarget::Tool => {
                if job.tool_name.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(SchedulesConfigError::Validation(format!(
                        "tool scheduled job `{}` requires `tool_name`",
                        trimmed_id
                    )));
                }
            }
        }
    }

    let mut seen_services = HashSet::new();
    for svc in &file.services {
        let trimmed_id = svc.id.trim();
        if !is_valid_job_id(trimmed_id) {
            return Err(SchedulesConfigError::Validation(format!(
                "managed service id `{}` must be 1-64 chars matching [a-z0-9_.-]+",
                svc.id
            )));
        }
        if !seen_services.insert(trimmed_id.to_string()) {
            return Err(SchedulesConfigError::Validation(format!(
                "duplicate managed service id `{}`",
                trimmed_id
            )));
        }
        if svc.stop_timeout_ms < 100 || svc.stop_timeout_ms > 30_000 {
            return Err(SchedulesConfigError::Validation(format!(
                "managed service `{}` stop_timeout_ms `{}` must be between 100 and 30000",
                trimmed_id, svc.stop_timeout_ms
            )));
        }
        for k in svc.env.keys() {
            if k.trim().is_empty() {
                return Err(SchedulesConfigError::Validation(format!(
                    "managed service `{}` contains an empty `env` key",
                    trimmed_id
                )));
            }
        }
        let has_cmd = !svc.command.as_deref().unwrap_or("").trim().is_empty();
        let has_script = !svc.script.as_deref().unwrap_or("").trim().is_empty();
        if has_cmd == has_script {
            return Err(SchedulesConfigError::Validation(format!(
                "managed service `{}` must specify either `command` or `script` (mutually exclusive)",
                trimmed_id
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrips_valid_schedules_yaml() {
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".to_string(), "${API_TOKEN}".to_string());

        let file = SchedulesYamlFile {
            jobs: vec![
                ScheduledJobConfig {
                    id: "nightly_cleanup".to_string(),
                    name: Some("Nightly Cleanup".to_string()),
                    description: Some("Clean temp logs".to_string()),
                    schedule: WorkflowScheduleInput::Shorthand("0 2 * * *".to_string()),
                    enabled: true,
                    target: ScheduledJobTarget::Bash,
                    command: Some("echo cleanup".to_string()),
                    script: None,
                    code: None,
                    runtime: None,
                    tool_name: None,
                    args: json!({}),
                    cwd: Some(".".to_string()),
                    env: env.clone(),
                    timeout_ms: 30_000,
                    max_output_chars: 8_000,
                    allow_overlap: false,
                },
                ScheduledJobConfig {
                    id: "sandbox_calc".to_string(),
                    name: None,
                    description: None,
                    schedule: WorkflowScheduleInput::Shorthand("every 5m".to_string()),
                    enabled: true,
                    target: ScheduledJobTarget::Ts,
                    command: None,
                    script: None,
                    code: Some("export default () => ({ ok: true });".to_string()),
                    runtime: Some(TsRuntime::Sandbox),
                    tool_name: None,
                    args: json!({ "limit": 10 }),
                    cwd: None,
                    env: BTreeMap::new(),
                    timeout_ms: 5_000,
                    max_output_chars: 16_000,
                    allow_overlap: false,
                },
                ScheduledJobConfig {
                    id: "poll_order".to_string(),
                    name: Some("Poll Order".to_string()),
                    description: None,
                    schedule: WorkflowScheduleInput::Shorthand("*/5 * * * *".to_string()),
                    enabled: false,
                    target: ScheduledJobTarget::Tool,
                    command: None,
                    script: None,
                    code: None,
                    runtime: None,
                    tool_name: Some("query_order_db".to_string()),
                    args: json!({ "order_id": "ORD-2026001" }),
                    cwd: None,
                    env: BTreeMap::new(),
                    timeout_ms: 60_000,
                    max_output_chars: 16_000,
                    allow_overlap: true,
                },
            ],
            services: vec![ManagedServiceConfig {
                id: "dev_tunnel".to_string(),
                name: Some("Local Webhook Tunnel".to_string()),
                description: Some("Runs alongside Marklet".to_string()),
                enabled: true,
                command: Some("echo tunnel ready; sleep 60".to_string()),
                script: None,
                stop_command: Some("echo cleanup".to_string()),
                cwd: Some(".".to_string()),
                env,
                restart_policy: ServiceRestartPolicy::OnFailure,
                stop_timeout_ms: 2_500,
            }],
        };

        let yaml = serialize_schedules_yaml(&file).expect("serialize schedules");
        let reparsed = parse_schedules_yaml(&yaml, "config/schedules.yaml").expect("reparse schedules");
        assert_eq!(reparsed.jobs.len(), 3);
        assert_eq!(reparsed.jobs[0].id, "nightly_cleanup");
        assert_eq!(reparsed.jobs[1].target, ScheduledJobTarget::Ts);
        assert_eq!(reparsed.jobs[2].tool_name.as_deref(), Some("query_order_db"));
        assert!(!reparsed.jobs[2].enabled);
        assert_eq!(reparsed.services.len(), 1);
        assert_eq!(reparsed.services[0].id, "dev_tunnel");
        assert_eq!(reparsed.services[0].restart_policy, ServiceRestartPolicy::OnFailure);
        assert_eq!(reparsed.services[0].stop_command.as_deref(), Some("echo cleanup"));
    }

    #[test]
    fn rejects_invalid_schedule_configs() {
        let dup_yaml = r#"
jobs:
  - id: dup_job
    schedule: every 1m
    target: bash
    command: echo 1
  - id: dup_job
    schedule: every 2m
    target: bash
    command: echo 2
"#;
        assert!(parse_schedules_yaml(dup_yaml, "test").is_err());

        let bad_cron_yaml = r#"
jobs:
  - id: bad_cron
    schedule: "* * *"
    target: bash
    command: echo hi
"#;
        assert!(parse_schedules_yaml(bad_cron_yaml, "test").is_err());

        let both_bash_yaml = r#"
jobs:
  - id: both_bash
    schedule: every 5m
    target: bash
    command: echo hi
    script: ./run.sh
"#;
        assert!(parse_schedules_yaml(both_bash_yaml, "test").is_err());

        let sandbox_env_yaml = r#"
jobs:
  - id: bad_ts
    schedule: every 5m
    target: ts
    code: "export default () => 1;"
    env:
      SECRET: "x"
"#;
        assert!(parse_schedules_yaml(sandbox_env_yaml, "test").is_err());

        let missing_tool_yaml = r#"
jobs:
  - id: bad_tool
    schedule: every 5m
    target: tool
"#;
        assert!(parse_schedules_yaml(missing_tool_yaml, "test").is_err());

        let dup_svc_yaml = r#"
services:
  - id: s1
    command: sleep 10
  - id: s1
    command: sleep 20
"#;
        assert!(parse_schedules_yaml(dup_svc_yaml, "test").is_err());

        let both_svc_yaml = r#"
services:
  - id: bad_svc
    command: sleep 10
    script: ./svc.sh
"#;
        assert!(parse_schedules_yaml(both_svc_yaml, "test").is_err());

        let bad_timeout_svc_yaml = r#"
services:
  - id: bad_to
    command: sleep 10
    stop_timeout_ms: 50
"#;
        assert!(parse_schedules_yaml(bad_timeout_svc_yaml, "test").is_err());
    }
}
