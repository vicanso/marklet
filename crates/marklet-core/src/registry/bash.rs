use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::template::value_to_display_string;
use crate::config::tools::ToolConfig;
use crate::registry::ports::ToolStreamSink;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
                if e.starts_with("ERROR")
                    || e.starts_with("APPROVAL_DENIED")
                    || e.starts_with("sql_rejected:")
                    || e.starts_with("adhoc_not_enabled:")
                {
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
    let validator = crate::config::schema_cache::cached_validator(schema)
        .map_err(|e| format!("invalid tool parameter schema: {e}"))?;
    let errors: Vec<String> = validator
        .iter_errors(args)
        .map(|err| format!("{} ({})", err, err.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub fn render_tool_param_template(template: &str, args: &Value) -> Result<String, String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}").expect("valid regex"));
    let mut missing: Option<String> = None;
    let out = re.replace_all(template, |caps: &regex::Captures| {
        let key = &caps[1];
        let is_optional = caps.get(2).is_some();
        let trimmed = key.strip_prefix("input.").unwrap_or(key);
        match lookup_arg_path(args, trimmed) {
            Some(Value::Null) | None => {
                if !is_optional && missing.is_none() {
                    missing = Some(key.to_string());
                }
                String::new()
            }
            Some(val) => value_to_display_string(&val),
        }
    });
    if let Some(m) = missing {
        return Err(format!("missing argument `{m}`"));
    }
    Ok(out.into_owned())
}

fn standalone_optional_placeholder_missing(template: &str, args: &Value) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\s*\{\{\s*([a-zA-Z0-9_.-]+)\?\s*\}\}\s*$").expect("valid regex"));
    let Some(caps) = re.captures(template) else {
        return false;
    };
    let trimmed = caps[1].strip_prefix("input.").unwrap_or(&caps[1]);
    matches!(lookup_arg_path(args, trimmed), None | Some(Value::Null))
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

pub fn is_inline_shell_script_arg(
    command: Option<&str>,
    args: &[String],
    arg_idx: usize,
) -> bool {
    if arg_idx != 1 {
        return false;
    }
    let flag = args.first().map(String::as_str);
    if !matches!(flag, Some("-c" | "/C" | "/c")) {
        return false;
    }
    let Some(cmd_raw) = command.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let file_name = Path::new(cmd_raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(cmd_raw)
        .to_ascii_lowercase();
    matches!(
        file_name.as_str(),
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "cmd" | "cmd.exe"
    )
}

fn flush_secret_buffered(
    chunk: &str,
    force_eof: bool,
    redactor: Option<&SecretRedactor>,
    sink: &dyn ToolStreamSink,
    secret_pending: &mut String,
) {
    if !chunk.is_empty() {
        secret_pending.push_str(chunk);
    }
    if secret_pending.is_empty() {
        return;
    }
    let redacted = match redactor {
        Some(r) => r.redact_str(secret_pending),
        None => std::mem::take(secret_pending),
    };
    if force_eof {
        secret_pending.clear();
        sink.on_stream_delta(redacted);
        return;
    }
    let hold = redactor
        .map(|r| r.trailing_partial_secret_len(&redacted))
        .unwrap_or(0);
    let split_at = redacted.len().saturating_sub(hold);
    if split_at > 0 {
        sink.on_stream_delta(redacted[..split_at].to_string());
    }
    *secret_pending = redacted[split_at..].to_string();
}

#[allow(clippy::too_many_arguments)]
fn push_filtered_text(
    text: &str,
    force_eof: bool,
    suppress_marker: Option<&'static str>,
    marker_pending: &mut String,
    in_marker_line: &mut bool,
    redactor: Option<&SecretRedactor>,
    sink: &dyn ToolStreamSink,
    secret_pending: &mut String,
) {
    let Some(marker) = suppress_marker else {
        flush_secret_buffered(text, force_eof, redactor, sink, secret_pending);
        return;
    };
    if !text.is_empty() {
        marker_pending.push_str(text);
    }
    loop {
        if *in_marker_line {
            if let Some(nl) = marker_pending.find('\n') {
                marker_pending.drain(..=nl);
                *in_marker_line = false;
                continue;
            }
            marker_pending.clear();
            break;
        }
        if let Some(pos) = marker_pending.find(marker) {
            if pos > 0 {
                flush_secret_buffered(&marker_pending[..pos], false, redactor, sink, secret_pending);
            }
            marker_pending.drain(..pos + marker.len());
            *in_marker_line = true;
            continue;
        }
        if !force_eof {
            let hold = suffix_prefix_len(marker_pending, marker);
            let split_at = marker_pending.len().saturating_sub(hold);
            if split_at > 0 {
                flush_secret_buffered(
                    &marker_pending[..split_at],
                    false,
                    redactor,
                    sink,
                    secret_pending,
                );
                marker_pending.drain(..split_at);
            }
            break;
        }
        let rem = std::mem::take(marker_pending);
        flush_secret_buffered(&rem, false, redactor, sink, secret_pending);
        break;
    }
    if force_eof {
        flush_secret_buffered("", true, redactor, sink, secret_pending);
    }
}

fn suffix_prefix_len(text: &str, marker: &str) -> usize {
    let max_check = text.len().min(marker.len().saturating_sub(1));
    for len in (1..=max_check).rev() {
        let start = text.len() - len;
        if text.is_char_boundary(start) && marker.starts_with(&text[start..]) {
            return len;
        }
    }
    0
}

pub(crate) const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

pub(crate) struct PipeReaderTask {
    handle: Option<tokio::task::JoinHandle<()>>,
    buf: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl PipeReaderTask {
    pub(crate) fn spawn<R>(
        pipe: Option<R>,
        redactor: Option<SecretRedactor>,
        sink: Option<Arc<dyn ToolStreamSink>>,
        suppress_marker: Option<&'static str>,
    ) -> Self
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
    {
        let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
        let buf_c = buf.clone();
        let handle = pipe.map(|reader| {
            tokio::spawn(async move {
                read_pipe_streaming_into(reader, redactor, sink, suppress_marker, &buf_c).await;
            })
        });
        Self { handle, buf }
    }

    pub(crate) fn abort(&mut self) {
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }

    async fn drain_bounded(mut self, timeout: Duration) -> Vec<u8> {
        if let Some(ref mut h) = self.handle {
            match tokio::time::timeout(timeout, h).await {
                Ok(_) => {
                    self.handle.take();
                }
                Err(_) => {
                    self.abort();
                }
            }
        }
        self.buf
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

impl Drop for PipeReaderTask {
    fn drop(&mut self) {
        self.abort();
    }
}

pub(crate) async fn drain_pipe_readers(
    stdout_task: PipeReaderTask,
    stderr_task: PipeReaderTask,
    timeout: Duration,
) -> (Vec<u8>, Vec<u8>) {
    tokio::join!(
        stdout_task.drain_bounded(timeout),
        stderr_task.drain_bounded(timeout),
    )
}

async fn read_pipe_streaming_into<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    redactor: Option<SecretRedactor>,
    sink: Option<Arc<dyn ToolStreamSink>>,
    suppress_marker: Option<&'static str>,
    shared_buf: &std::sync::Mutex<Vec<u8>>,
) {
    use tokio::io::AsyncReadExt;

    let mut buf = [0u8; 4096];
    let Some(sink) = sink else {
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut g) = shared_buf.lock() {
                        g.extend_from_slice(&buf[..n]);
                    }
                }
            }
        }
        return;
    };

    let mut utf8_pending = Vec::new();
    let mut marker_pending = String::new();
    let mut in_marker_line = false;
    let mut secret_pending = String::new();

    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if let Ok(mut g) = shared_buf.lock() {
                    g.extend_from_slice(&buf[..n]);
                }
                utf8_pending.extend_from_slice(&buf[..n]);
                loop {
                    match std::str::from_utf8(&utf8_pending) {
                        Ok(valid) => {
                            if !valid.is_empty() {
                                push_filtered_text(
                                    valid,
                                    false,
                                    suppress_marker,
                                    &mut marker_pending,
                                    &mut in_marker_line,
                                    redactor.as_ref(),
                                    sink.as_ref(),
                                    &mut secret_pending,
                                );
                            }
                            utf8_pending.clear();
                            break;
                        }
                        Err(e) => {
                            let valid_up_to = e.valid_up_to();
                            if valid_up_to > 0 {
                                if let Ok(valid) = std::str::from_utf8(&utf8_pending[..valid_up_to]) {
                                    push_filtered_text(
                                        valid,
                                        false,
                                        suppress_marker,
                                        &mut marker_pending,
                                        &mut in_marker_line,
                                        redactor.as_ref(),
                                        sink.as_ref(),
                                        &mut secret_pending,
                                    );
                                }
                            }
                            match e.error_len() {
                                None => {
                                    utf8_pending.drain(..valid_up_to);
                                    break;
                                }
                                Some(bad_len) => {
                                    push_filtered_text(
                                        "\u{FFFD}",
                                        false,
                                        suppress_marker,
                                        &mut marker_pending,
                                        &mut in_marker_line,
                                        redactor.as_ref(),
                                        sink.as_ref(),
                                        &mut secret_pending,
                                    );
                                    utf8_pending.drain(..valid_up_to + bad_len);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if !utf8_pending.is_empty() {
        let lossy = String::from_utf8_lossy(&utf8_pending);
        push_filtered_text(
            &lossy,
            true,
            suppress_marker,
            &mut marker_pending,
            &mut in_marker_line,
            redactor.as_ref(),
            sink.as_ref(),
            &mut secret_pending,
        );
    } else {
        push_filtered_text(
            "",
            true,
            suppress_marker,
            &mut marker_pending,
            &mut in_marker_line,
            redactor.as_ref(),
            sink.as_ref(),
            &mut secret_pending,
        );
    }
}

#[cfg(test)]
pub(crate) async fn read_pipe_streaming<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    redactor: Option<SecretRedactor>,
    sink: Option<Arc<dyn ToolStreamSink>>,
    suppress_marker: Option<&'static str>,
) -> Vec<u8> {
    let shared_buf = std::sync::Mutex::new(Vec::new());
    read_pipe_streaming_into(reader, redactor, sink, suppress_marker, &shared_buf).await;
    shared_buf.into_inner().unwrap_or_default()
}

pub async fn execute_bash_tool(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    execute_bash_tool_with_stream(config, args, workspace_dir, resolver, redactor, None, None).await
}

pub(crate) async fn execute_bash_tool_with_stream(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    stream_sink: Option<Arc<dyn ToolStreamSink>>,
    cancel_token: Option<CancellationToken>,
) -> ToolExecOutcome {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    for bin in &config.requires_bins {
        let trimmed = bin.trim();
        if !trimmed.is_empty() && crate::registry::ts::find_in_effective_path(trimmed).is_none() {
            return ToolExecOutcome::Error(format!(
                "missing_required_binary: tool `{}` requires CLI binary `{trimmed}` in PATH",
                config.name
            ));
        }
    }

    let inline_code = config.code.as_deref().filter(|s| !s.trim().is_empty());

    let raw_cmd = match inline_code {
        Some(_) => {
            let explicit = config.command.as_deref().unwrap_or("").trim();
            if explicit.is_empty() {
                #[cfg(windows)]
                {
                    "cmd"
                }
                #[cfg(not(windows))]
                {
                    "/bin/sh"
                }
            } else {
                explicit
            }
        }
        None => {
            let explicit = config.command.as_deref().unwrap_or("").trim();
            if explicit.is_empty() {
                return ToolExecOutcome::Error(format!(
                    "bash tool `{}` has empty command",
                    config.name
                ));
            }
            explicit
        }
    };

    let resolved_cmd = if raw_cmd.starts_with("./")
        || raw_cmd.starts_with("../")
        || (raw_cmd.contains('/') && !Path::new(raw_cmd).is_absolute())
    {
        workspace_dir.join(raw_cmd)
    } else {
        Path::new(raw_cmd).to_path_buf()
    };

    let mut rendered_args = Vec::with_capacity(config.args.len());
    for (arg_idx, arg_tpl) in config.args.iter().enumerate() {
        if standalone_optional_placeholder_missing(arg_tpl, args) {
            continue;
        }
        let with_params = match render_tool_param_template(arg_tpl, args) {
            Ok(s) => s,
            Err(e) => return ToolExecOutcome::ValidationError(e),
        };
        let with_secrets =
            if is_inline_shell_script_arg(config.command.as_deref(), &config.args, arg_idx) {
                with_params
            } else {
                match resolver.resolve_template(&with_params, redactor) {
                    Ok(s) => s,
                    Err(e) => return ToolExecOutcome::Error(e.to_string()),
                }
            };
        rendered_args.push(with_secrets);
    }

    let final_args = if let Some(raw_code) = inline_code {
        let rendered_code = match render_tool_param_template(raw_code, args) {
            Ok(s) => s,
            Err(e) => return ToolExecOutcome::ValidationError(e),
        };
        let shell_name = Path::new(raw_cmd)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw_cmd)
            .to_ascii_lowercase();
        let mut out = Vec::with_capacity(rendered_args.len() + 3);
        if matches!(shell_name.as_str(), "cmd" | "cmd.exe") {
            out.push("/C".to_string());
            out.push(rendered_code);
        } else {
            out.push("-c".to_string());
            out.push(rendered_code);
            out.push(config.name.clone());
        }
        out.extend(rendered_args);
        out
    } else {
        rendered_args
    };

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

    let mut resolved_env = BTreeMap::new();
    for (k, v) in &config.env {
        let resolved_val = match resolver.resolve_template(v, redactor) {
            Ok(val) => val,
            Err(e) => return ToolExecOutcome::Error(e.to_string()),
        };
        resolved_env.insert(
            k.clone(),
            crate::shell_env::expand_path_if_key(k, &resolved_val),
        );
    }

    let effective_child_path = match resolved_env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
        Some((_, v)) => std::ffi::OsStr::new(v.as_str()),
        None => crate::shell_env::effective_path(),
    };
    let resolved_cmd = crate::shell_env::resolve_program_in_path(&resolved_cmd, effective_child_path);

    let mut cmd = Command::new(&resolved_cmd);
    cmd.args(&final_args)
        .current_dir(&cwd)
        .env("PATH", crate::shell_env::effective_path())
        .envs(&resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return ToolExecOutcome::Error(format!(
                "failed to spawn `{}` ({}): {err}",
                config.name,
                resolved_cmd.display()
            ));
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = PipeReaderTask::spawn(stdout_pipe, Some(redactor.clone()), stream_sink.clone(), None);
    let stderr_task = PipeReaderTask::spawn(stderr_pipe, Some(redactor.clone()), stream_sink, None);

    let timeout_dur = Duration::from_millis(config.timeout_ms.max(100));
    let timeout_sleep = tokio::time::sleep(timeout_dur);
    tokio::pin!(timeout_sleep);
    let cancel_fut = async {
        match &cancel_token {
            Some(tok) => tok.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(cancel_fut);

    enum BashWaitReason {
        Exited(Result<std::process::ExitStatus, std::io::Error>),
        TimedOut,
        Cancelled,
    }

    let wait_reason = tokio::select! {
        res = child.wait() => BashWaitReason::Exited(res),
        _ = &mut timeout_sleep => BashWaitReason::TimedOut,
        _ = &mut cancel_fut => BashWaitReason::Cancelled,
    };

    match wait_reason {
        BashWaitReason::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            ToolExecOutcome::Error(format!(
                "command `{}` timed out after {}ms",
                config.name, config.timeout_ms
            ))
        }
        BashWaitReason::Cancelled => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            ToolExecOutcome::Error(format!("command `{}` was cancelled", config.name))
        }
        BashWaitReason::Exited(Err(err)) => {
            drop(stdout_task);
            drop(stderr_task);
            ToolExecOutcome::Error(format!(
                "failed to wait on `{}` ({}): {err}",
                config.name,
                resolved_cmd.display()
            ))
        }
        BashWaitReason::Exited(Ok(status)) => {
            let (stdout_bytes, stderr_bytes) =
                drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
            let stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
            if status.success() {
                let text = if stdout.trim().is_empty() && !stderr.trim().is_empty() {
                    stderr
                } else {
                    stdout
                };
                let redacted = redactor.redact_str(text.trim());
                ToolExecOutcome::Success(truncate_chars(&redacted, config.max_output_chars))
            } else {
                let code = status.code().unwrap_or(-1);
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
#[allow(dead_code)]
fn is_executable_shebang_script(_path: &Path) -> bool {
    false
}

/// Execute a scheduled Bash/Shell script (inline `command` or `script` file path).
///
/// Only `env` values undergo `${SECRET}` resolution so bash `${VAR}` parameter expansions in
/// `command` pass through verbatim.
#[allow(clippy::too_many_arguments)]
pub async fn execute_scheduled_bash_script(
    job_id: &str,
    command: Option<&str>,
    script: Option<&str>,
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
    timeout_ms: u64,
    max_output_chars: usize,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    cancel_token: Option<&CancellationToken>,
) -> ToolExecOutcome {
    let mut resolved_env = BTreeMap::new();
    for (k, v) in env {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        match resolver.resolve_template(v, redactor) {
            Ok(raw_val) => {
                if !key.eq_ignore_ascii_case("PATH") {
                    redactor.register(&raw_val);
                }
                let val = crate::shell_env::expand_path_if_key(key, &raw_val);
                resolved_env.insert(key.to_string(), val);
            }
            Err(e) => return ToolExecOutcome::Error(e.to_string()),
        }
    }

    let resolved_cwd = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => {
            let p = Path::new(c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            }
        }
        None => workspace_dir.to_path_buf(),
    };

    let inline_cmd = command.map(str::trim).filter(|s| !s.is_empty());
    let script_path = script.map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = match (inline_cmd, script_path) {
        (Some(raw_cmd), None) => {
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
        (None, Some(rel_script)) => {
            let p = Path::new(rel_script);
            let resolved_script = if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            };
            if !resolved_script.is_file() {
                return ToolExecOutcome::Error(format!(
                    "scheduled job `{job_id}` script not found: `{}`",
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
            return ToolExecOutcome::Error(format!(
                "scheduled job `{job_id}` must specify either `command` or `script`"
            ));
        }
    };

    cmd.current_dir(&resolved_cwd)
        .env("PATH", crate::shell_env::effective_path())
        .envs(&resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return ToolExecOutcome::Error(format!(
                "failed to spawn scheduled job `{job_id}`: {err}"
            ));
        }
    };

    let stdout_task = PipeReaderTask::spawn(child.stdout.take(), None, None, None);
    let stderr_task = PipeReaderTask::spawn(child.stderr.take(), None, None, None);
    let timeout_dur = Duration::from_millis(timeout_ms.max(100));
    let timeout_sleep = tokio::time::sleep(timeout_dur);
    tokio::pin!(timeout_sleep);
    let cancel_fut = async {
        match cancel_token {
            Some(tok) => tok.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(cancel_fut);

    enum SchedWaitReason {
        Exited(Result<std::process::ExitStatus, std::io::Error>),
        TimedOut,
        Cancelled,
    }

    let wait_reason = tokio::select! {
        res = child.wait() => SchedWaitReason::Exited(res),
        _ = &mut timeout_sleep => SchedWaitReason::TimedOut,
        _ = &mut cancel_fut => SchedWaitReason::Cancelled,
    };

    match wait_reason {
        SchedWaitReason::Cancelled => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            ToolExecOutcome::Error(format!("scheduled job `{job_id}` was cancelled"))
        }
        SchedWaitReason::TimedOut => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            ToolExecOutcome::Error(format!(
                "scheduled job `{job_id}` timed out after {timeout_ms}ms"
            ))
        }
        SchedWaitReason::Exited(Err(err)) => {
            drop(stdout_task);
            drop(stderr_task);
            ToolExecOutcome::Error(format!(
                "failed waiting for scheduled job `{job_id}`: {err}"
            ))
        }
        SchedWaitReason::Exited(Ok(status)) => {
            let (stdout_bytes, stderr_bytes) =
                drain_pipe_readers(stdout_task, stderr_task, PIPE_DRAIN_TIMEOUT).await;
            let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
            let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
            if status.success() {
                let text = match (stdout.is_empty(), stderr.is_empty()) {
                    (false, false) => format!("{stdout}\n--- stderr ---\n{stderr}"),
                    (false, true) => stdout,
                    (true, false) => stderr,
                    (true, true) => "(no output, exit code 0)".to_string(),
                };
                let redacted = redactor.redact_str(&text);
                ToolExecOutcome::Success(truncate_chars(&redacted, max_output_chars))
            } else {
                let code = status.code().unwrap_or(-1);
                let detail = match (stdout.is_empty(), stderr.is_empty()) {
                    (false, false) => format!("{stderr}\n--- stdout ---\n{stdout}"),
                    (_, false) => stderr,
                    (false, true) => stdout,
                    (true, true) => "command exited with no output".to_string(),
                };
                let redacted = redactor.redact_str(&detail);
                ToolExecOutcome::Error(truncate_chars(
                    &format!("ERROR (exit code {code}): {redacted}"),
                    max_output_chars,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn scheduled_bash_preserves_bash_expansion_and_redacts_env_secrets() {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(".env"), "MY_SECRET=super_secret_token_999\n").unwrap();

        let resolver = SecretResolver::new(home, Some(&ws));
        let redactor = SecretRedactor::new();
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".to_string(), "${MY_SECRET}".to_string());

        let outcome = execute_scheduled_bash_script(
            "bash_inline",
            Some("fallback=\"ok\"; echo \"val=${MISSING:-$fallback} tok=$API_TOKEN\""),
            None,
            None,
            &env,
            5_000,
            4_000,
            &ws,
            &resolver,
            &redactor,
            None,
        )
        .await;

        match outcome {
            ToolExecOutcome::Success(out) => {
                assert!(out.contains("val=ok"), "got: {out}");
                assert!(out.contains("tok=[REDACTED]"), "got: {out}");
                assert!(!out.contains("super_secret_token_999"));
            }
            other => panic!("expected success, got: {other:?}"),
        }

        let script_file = ws.join("hello.sh");
        std::fs::write(&script_file, "echo \"from_file:${1:-done}\"\n").unwrap();
        let script_outcome = execute_scheduled_bash_script(
            "bash_file",
            None,
            Some("hello.sh"),
            None,
            &BTreeMap::new(),
            5_000,
            4_000,
            &ws,
            &resolver,
            &redactor,
            None,
        )
        .await;

        match script_outcome {
            ToolExecOutcome::Success(out) => assert!(out.contains("from_file:done"), "got: {out}"),
            other => panic!("expected script file success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn bash_tool_sh_minus_c_preserves_shell_vars_and_resolves_env_secrets() {
        use crate::config::tools::ToolType;
        use serde_json::json;

        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        std::fs::write(ws.join(".env"), "MY_SECRET=super_secret_token_999\n").unwrap();

        let resolver = SecretResolver::new(home, Some(&ws));
        let redactor = SecretRedactor::new();
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".to_string(), "${MY_SECRET}".to_string());

        let cfg = ToolConfig {
            name: "job_gitpull".to_string(),
            display_name: None,
            tool_type: ToolType::Bash,
            description: "inline sh test".to_string(),
            command: Some("/bin/sh".to_string()),
            args: vec![
                "-c".to_string(),
                "for dir in */; do [ -e \"${dir}.git\" ] || echo \"skip:${dir%/}\"; done; echo \"tok=$API_TOKEN\"".to_string(),
            ],
            requires_bins: Vec::new(),
            cwd: None,
            runtime: None,
            script: None,
            code: None,
            env,
            allowed_hosts: Vec::new(),
            url: None,
            method: None,
            headers: BTreeMap::new(),
            body: None,
            pagination: None,
            poll: None,
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms: 5_000,
            max_output_chars: 4_000,
            require_approval: false,
            side_effect: false,
            approval_timeout: None,
            parameters: None,
            output_schema: None,
            source_file: None,
        };

        let outcome = execute_bash_tool(&cfg, &json!({}), &ws, &resolver, &redactor).await;
        match outcome {
            ToolExecOutcome::Success(out) => {
                assert!(out.contains("skip:sub"), "got: {out}");
                assert!(out.contains("tok=[REDACTED]"), "got: {out}");
                assert!(!out.contains("super_secret_token_999"));
            }
            other => panic!("expected success, got: {other:?}"),
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn bash_tool_inline_code_supports_positional_args_templates_and_secrets() {
        use crate::config::tools::ToolType;
        use serde_json::json;

        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(".env"), "MY_SECRET=super_secret_token_999\n").unwrap();

        let resolver = SecretResolver::new(home, Some(&ws));
        let redactor = SecretRedactor::new();
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".to_string(), "${MY_SECRET}".to_string());

        let cfg = ToolConfig {
            name: "inline_pos".to_string(),
            display_name: None,
            tool_type: ToolType::Bash,
            description: "inline code positional args".to_string(),
            command: None,
            args: vec!["{{dir}}".to_string()],
            requires_bins: Vec::new(),
            cwd: None,
            runtime: None,
            script: None,
            code: Some(
                "fallback=\"ok\"; printf 'arg=%s env=%s tok=%s\\n' \"$1\" \"${UNSET:-$fallback}\" \"$API_TOKEN\""
                    .to_string(),
            ),
            env,
            allowed_hosts: Vec::new(),
            url: None,
            method: None,
            headers: BTreeMap::new(),
            body: None,
            pagination: None,
            poll: None,
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms: 5_000,
            max_output_chars: 4_000,
            require_approval: false,
            side_effect: false,
            approval_timeout: None,
            parameters: None,
            output_schema: None,
            source_file: None,
        };

        let outcome =
            execute_bash_tool(&cfg, &json!({ "dir": "/tmp/my codes" }), &ws, &resolver, &redactor)
                .await;
        match outcome {
            ToolExecOutcome::Success(out) => {
                assert!(out.contains("arg=/tmp/my codes"), "got: {out}");
                assert!(out.contains("env=ok"), "got: {out}");
                assert!(out.contains("tok=[REDACTED]"), "got: {out}");
                assert!(!out.contains("super_secret_token_999"));
            }
            other => panic!("expected success, got: {other:?}"),
        }

        let cfg_tpl = ToolConfig {
            name: "inline_tpl".to_string(),
            command: Some("/bin/sh".to_string()),
            args: Vec::new(),
            code: Some("printf 'msg={{msg}}\\n'".to_string()),
            env: BTreeMap::new(),
            ..cfg
        };
        let outcome_tpl =
            execute_bash_tool(&cfg_tpl, &json!({ "msg": "hi" }), &ws, &resolver, &redactor).await;
        match outcome_tpl {
            ToolExecOutcome::Success(out) => assert_eq!(out, "msg=hi"),
            other => panic!("expected template success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_pipe_streaming_handles_split_utf8_secrets_and_ts_marker() {
        use std::sync::Mutex;
        use tokio::io::AsyncWriteExt;

        struct CollectingSink(Arc<Mutex<String>>);
        impl ToolStreamSink for CollectingSink {
            fn on_stream_delta(&self, redacted_delta: String) {
                if let Ok(mut g) = self.0.lock() {
                    g.push_str(&redacted_delta);
                }
            }
        }

        let redactor = SecretRedactor::new();
        redactor.register("sk-split-secret-12345");
        let captured = Arc::new(Mutex::new(String::new()));
        let sink: Arc<dyn ToolStreamSink> = Arc::new(CollectingSink(captured.clone()));

        let (mut writer, reader) = tokio::io::duplex(64);
        let task = tokio::spawn(async move {
            read_pipe_streaming(reader, Some(redactor), Some(sink), Some("__MARKLET_TS_RESULT__:")).await
        });

        // Write UTF-8 "中文" split across two chunks + secret split across chunks + split RESULT_MARKER
        let cjk = "中文".as_bytes();
        writer.write_all(&cjk[..2]).await.unwrap();
        tokio::task::yield_now().await;
        writer.write_all(&cjk[2..]).await.unwrap();
        writer.write_all(b" tok=sk-split-").await.unwrap();
        tokio::task::yield_now().await;
        writer.write_all(b"secret-12345! ").await.unwrap();
        writer.write_all(b"__MARKLET_TS_").await.unwrap();
        tokio::task::yield_now().await;
        writer.write_all(b"RESULT__:{\"ok\":true,\"value\":7}\n").await.unwrap();
        drop(writer);

        let raw = task.await.unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("__MARKLET_TS_RESULT__:"));

        let combined = captured.lock().unwrap().clone();
        assert!(combined.contains("中文"), "expected intact CJK: {combined:?}");
        assert!(combined.contains("tok=[REDACTED]! "), "expected redacted secret: {combined:?}");
        assert!(!combined.contains("sk-split-secret-12345"), "secret leaked: {combined:?}");
        assert!(!combined.contains("__MARKLET_TS_RESULT__"), "marker leaked: {combined:?}");
    }
}
