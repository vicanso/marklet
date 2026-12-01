use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio::process::Command;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::template::value_to_display_string;
use crate::config::tools::ToolConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolExecOutcome {
    Success(String),
    Error(String),
    ValidationError(String),
}

impl ToolExecOutcome {
    pub fn into_tool_content(self) -> String {
        match self {
            ToolExecOutcome::Success(s) => s,
            ToolExecOutcome::Error(e) => {
                if e.starts_with("ERROR") || e.starts_with("APPROVAL_DENIED") {
                    e
                } else {
                    format!("ERROR: {e}")
                }
            }
            ToolExecOutcome::ValidationError(e) => format!("ERROR (invalid arguments): {e}"),
        }
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, ToolExecOutcome::Success(_))
    }
}

pub fn validate_tool_args(schema: &Value, args: &Value) -> Result<(), String> {
    let validator = jsonschema::validator_for(schema)
        .map_err(|e| format!("invalid tool parameter schema: {e}"))?;
    let errors: Vec<String> = validator
        .iter_errors(args)
        .map(|err| format!("{} ({})", err, err.instance_path))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub fn render_tool_param_template(template: &str, args: &Value) -> Result<String, String> {
    let re = Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex");
    let mut missing: Option<String> = None;
    let out = re.replace_all(template, |caps: &regex::Captures| {
        let key = &caps[1];
        let trimmed = key.strip_prefix("input.").unwrap_or(key);
        match lookup_arg_path(args, trimmed) {
            Some(val) => value_to_display_string(&val),
            None => {
                if missing.is_none() {
                    missing = Some(key.to_string());
                }
                String::new()
            }
        }
    });
    if let Some(m) = missing {
        return Err(format!("missing argument `{m}`"));
    }
    Ok(out.into_owned())
}

fn lookup_arg_path(args: &Value, path: &str) -> Option<Value> {
    let mut cur = args;
    for seg in path.split('.') {
        match cur {
            Value::Object(map) => cur = map.get(seg)?,
            Value::Array(arr) => {
                let idx: usize = seg.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur.clone())
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut count = 0;
    for (byte_idx, _) in text.char_indices() {
        if count == max_chars {
            let total_chars = text.chars().count();
            return format!(
                "{}\n... [truncated, showing {max_chars} of {total_chars} chars]",
                &text[..byte_idx]
            );
        }
        count += 1;
    }
    text.to_string()
}

pub async fn execute_bash_tool(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    if let Err(err) = validate_tool_args(&config.parameters, args) {
        return ToolExecOutcome::ValidationError(err);
    }

    let raw_cmd = config.command.as_deref().unwrap_or("").trim();
    if raw_cmd.is_empty() {
        return ToolExecOutcome::Error(format!("bash tool `{}` has empty command", config.name));
    }

    let resolved_cmd = if raw_cmd.starts_with("./")
        || raw_cmd.starts_with("../")
        || (raw_cmd.contains('/') && !Path::new(raw_cmd).is_absolute())
    {
        workspace_dir.join(raw_cmd)
    } else {
        Path::new(raw_cmd).to_path_buf()
    };

    let mut rendered_args = Vec::with_capacity(config.args.len());
    for arg_tpl in &config.args {
        let with_params = match render_tool_param_template(arg_tpl, args) {
            Ok(s) => s,
            Err(e) => return ToolExecOutcome::ValidationError(e),
        };
        let with_secrets = match resolver.resolve_template(&with_params, redactor) {
            Ok(s) => s,
            Err(e) => return ToolExecOutcome::Error(e.to_string()),
        };
        rendered_args.push(with_secrets);
    }

    let cwd = match &config.cwd {
        Some(c) if !c.trim().is_empty() => {
            let p = Path::new(c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            }
        }
        _ => workspace_dir.to_path_buf(),
    };

    let mut cmd = Command::new(&resolved_cmd);
    cmd.args(&rendered_args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // Explicitly sanitize sensitive inherited env if needed; keep PATH and standard vars
    let extra_env: HashMap<String, String> = HashMap::new();
    let _ = extra_env;

    let timeout_dur = Duration::from_millis(config.timeout_ms.max(100));
    let output_res = tokio::time::timeout(timeout_dur, cmd.output()).await;

    match output_res {
        Err(_) => ToolExecOutcome::Error(format!(
            "command `{}` timed out after {}ms",
            config.name, config.timeout_ms
        )),
        Ok(Err(err)) => ToolExecOutcome::Error(format!(
            "failed to spawn `{}` ({}): {err}",
            config.name,
            resolved_cmd.display()
        )),
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            if output.status.success() {
                let text = if stdout.trim().is_empty() && !stderr.trim().is_empty() {
                    stderr
                } else {
                    stdout
                };
                let redacted = redactor.redact_str(text.trim());
                ToolExecOutcome::Success(truncate_chars(&redacted, config.max_output_chars))
            } else {
                let code = output.status.code().unwrap_or(-1);
                let detail = if !stderr.trim().is_empty() {
                    stderr
                } else {
                    stdout
                };
                let redacted = redactor.redact_str(detail.trim());
                ToolExecOutcome::Error(truncate_chars(
                    &format!("ERROR (exit code {code}): {redacted}"),
                    config.max_output_chars,
                ))
            }
        }
    }
}
