use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::ToolConfig;

use super::bash::truncate_chars;
use super::bash::ToolExecOutcome;
use super::ts::{
    detect_ts_host_runtime, format_output_value, load_ts_source, resolve_tool_env,
    resolve_ts_host_runtime, TsExecResult,
};

const RESULT_MARKER: &str = "__MARKLET_TS_RESULT__:";
const SAFE_HOST_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TEMP",
    "TMP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "SYSTEMROOT",
    "CODES_ROOT",
];

struct TempRunDir {
    path: PathBuf,
}

impl TempRunDir {
    fn create() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("marklet_ts_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create ts temp dir `{}`: {e}", dir.display()))?;
        Ok(Self { path: dir })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempRunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn send_sigterm(pid: u32) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

async fn read_pipe_all<R: tokio::io::AsyncRead + Unpin>(mut reader: R) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = reader.read_to_end(&mut buf).await;
    buf
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_ts_host_detailed(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    host_runtime_override: Option<&str>,
    run_ctx_val: Value,
    cancel_token: Option<CancellationToken>,
) -> TsExecResult {
    let t0 = std::time::Instant::now();
    let finish = |outcome: ToolExecOutcome, logs: Vec<String>| TsExecResult {
        outcome,
        logs,
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
    };

    let runtime = if host_runtime_override.is_some() {
        resolve_ts_host_runtime(host_runtime_override)
    } else {
        detect_ts_host_runtime()
    };
    let runtime = match runtime {
        Ok(rt) => rt,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    let tmp_dir = match TempRunDir::create() {
        Ok(d) => d,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
    };

    let entry_path = if let Some(code) = config.code.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = tmp_dir.path().join("entry.ts");
        if let Err(e) = std::fs::write(&p, code) {
            return finish(
                ToolExecOutcome::Error(format!("failed to write inline ts entry: {e}")),
                Vec::new(),
            );
        }
        p
    } else {
        let (_, path) = match load_ts_source(config, workspace_dir) {
            Ok(v) => v,
            Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
        };
        path
    };

    let boot_path = tmp_dir.path().join("boot.mjs");
    if let Err(e) = std::fs::write(&boot_path, HOST_BOOTSTRAP_MJS) {
        return finish(
            ToolExecOutcome::Error(format!("failed to write ts bootstrapper: {e}")),
            Vec::new(),
        );
    }

    let resolved_env = match resolve_tool_env(&config.env, resolver, redactor) {
        Ok(env) => env,
        Err(e) => return finish(ToolExecOutcome::Error(e), Vec::new()),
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

    let mut cmd = Command::new(&runtime.bin);
    cmd.arg(&boot_path)
        .arg(&entry_path)
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear();

    for key in SAFE_HOST_ENV_KEYS {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("PATH", crate::shell_env::effective_path());
    for (k, v) in &resolved_env {
        cmd.env(k, crate::shell_env::expand_path_if_key(k, v));
    }

    let payload = json!({
        "input": args,
        "ctx": {
            "toolName": config.name,
            "runtime": "host",
            "hostKind": runtime.kind,
            "workspaceDir": workspace_dir.display().to_string(),
            "env": resolved_env,
            "run": run_ctx_val,
        }
    });
    let payload_bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return finish(
                ToolExecOutcome::Error(format!(
                    "failed to spawn `{}` ({}): {e}",
                    runtime.kind,
                    runtime.bin.display()
                )),
                Vec::new(),
            );
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(&payload_bytes).await {
            return finish(
                ToolExecOutcome::Error(format!("failed to write input to ts host: {e}")),
                Vec::new(),
            );
        }
        drop(stdin);
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        match stdout_pipe {
            Some(p) => read_pipe_all(p).await,
            None => Vec::new(),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_pipe {
            Some(p) => read_pipe_all(p).await,
            None => Vec::new(),
        }
    });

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

    enum WaitReason {
        Exited(Result<std::process::ExitStatus, std::io::Error>),
        TimedOut,
        Cancelled,
    }

    let wait_reason = tokio::select! {
        res = child.wait() => WaitReason::Exited(res),
        _ = &mut timeout_sleep => WaitReason::TimedOut,
        _ = &mut cancel_fut => WaitReason::Cancelled,
    };

    let mut timed_out_hard = false;
    let status_res = match wait_reason {
        WaitReason::Exited(res) => Some(res),
        WaitReason::TimedOut | WaitReason::Cancelled => {
            if let Some(pid) = child.id() {
                send_sigterm(pid);
            }
            match tokio::time::timeout(Duration::from_millis(200), child.wait()).await {
                Ok(res) => Some(res),
                Err(_) => {
                    timed_out_hard = true;
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    None
                }
            }
        }
    };

    let stdout_bytes = stdout_task.await.unwrap_or_default();
    let stderr_bytes = stderr_task.await.unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
    let logs: Vec<String> = stderr
        .lines()
        .map(|l| redactor.redact_str(l))
        .filter(|l| !l.is_empty())
        .collect();

    if timed_out_hard {
        return finish(
            ToolExecOutcome::Error(format!(
                "ts host tool `{}` timed out after {}ms",
                config.name, config.timeout_ms
            )),
            logs,
        );
    }

    if let Some(Err(e)) = status_res {
        return finish(
            ToolExecOutcome::Error(format!("ts host tool `{}` failed: {e}", config.name)),
            logs,
        );
    }

    if let Some(marker_line) = stdout
        .lines()
        .rev()
        .find(|line| line.starts_with(RESULT_MARKER))
    {
        let json_part = &marker_line[RESULT_MARKER.len()..];
        if let Ok(envelope) = serde_json::from_str::<Value>(json_part) {
            if envelope.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                let rendered = format_output_value(envelope.get("value").unwrap_or(&Value::Null));
                let redacted = redactor.redact_str(&rendered);
                return finish(
                    ToolExecOutcome::Success(truncate_chars(&redacted, config.max_output_chars)),
                    logs,
                );
            }
            let err_msg = envelope
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown ts host error");
            return finish(ToolExecOutcome::Error(redactor.redact_str(err_msg)), logs);
        }
    }

    let detail = if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else if !stdout.trim().is_empty() {
        stdout.trim().to_string()
    } else if let Some(Ok(status)) = status_res {
        format!("exited with status {status}")
    } else {
        "ts host tool exited without output".to_string()
    };
    finish(ToolExecOutcome::Error(redactor.redact_str(&detail)), logs)
}

const HOST_BOOTSTRAP_MJS: &str = r#"import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";

const RESULT_MARKER = "__MARKLET_TS_RESULT__:";

const toStderr = (...args) => {
  const line = args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" ");
  process.stderr.write(line + "\n");
};
console.log = toStderr;
console.info = toStderr;

const chunks = [];
for await (const chunk of process.stdin) {
  chunks.push(chunk);
}
const raw = Buffer.concat(chunks).toString("utf8").trim();
const payload = raw ? JSON.parse(raw) : { input: {}, ctx: {} };

const ac = new AbortController();
process.on("SIGTERM", () => {
  const err = new Error("The operation was aborted");
  err.name = "AbortError";
  ac.abort(err);
});

const entryPath = process.argv[2];
try {
  const mod = await import(pathToFileURL(entryPath).href);
  if (typeof mod?.default !== "function") {
    throw new Error("TypeScript tool must export a default function: export default async function (input, ctx)");
  }
  const rawRun = payload.ctx?.run ?? {};
  if (rawRun.conversation && typeof rawRun.conversation === "object") {
    if (Array.isArray(rawRun.conversation.turns)) {
      for (const t of rawRun.conversation.turns) {
        if (t && typeof t === "object") Object.freeze(t);
      }
      Object.freeze(rawRun.conversation.turns);
    }
    if (rawRun.conversation.last && typeof rawRun.conversation.last === "object") {
      Object.freeze(rawRun.conversation.last);
    }
    Object.freeze(rawRun.conversation);
  }
  const runInfo = Object.freeze({ ...rawRun });
  const ctx = Object.freeze({
    toolName: payload.ctx?.toolName ?? "",
    runtime: "host",
    hostKind: payload.ctx?.hostKind ?? "node",
    workspaceDir: payload.ctx?.workspaceDir ?? process.cwd(),
    env: Object.freeze({ ...(payload.ctx?.env ?? {}) }),
    run: runInfo,
    signal: ac.signal,
    fetch: (...args) => globalThis.fetch(...args),
    hash(algo, text) {
      const kind = String(algo || "").toLowerCase();
      if (kind !== "sha1" && kind !== "sha256") {
        throw new Error(`ctx.hash supports 'sha1' or 'sha256', got: ${kind}`);
      }
      return createHash(kind).update(String(text ?? "")).digest("hex");
    },
    log: toStderr,
  });
  const value = await mod.default(payload.input ?? {}, ctx);
  process.stdout.write(`\n${RESULT_MARKER}${JSON.stringify({ ok: true, value: value === undefined ? null : value })}\n`);
} catch (err) {
  const message = err && typeof err === "object" && "message" in err ? String(err.message) : String(err);
  process.stdout.write(`\n${RESULT_MARKER}${JSON.stringify({ ok: false, error: message })}\n`);
  process.exitCode = 1;
}
"#;
