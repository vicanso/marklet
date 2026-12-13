//! Dual-layer TypeScript tool runtime (`runtime: sandbox | host`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rquickjs::{CatchResultExt, Context, Module, Runtime};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::config::connections::ConnectionConfig;
use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{ToolConfig, TsRuntime};
use crate::config::workspace::{capture_run_time_metadata, load_workspace_config, WorkspaceConfig};
use crate::evals::EvalSandbox;
use crate::store::turso::TursoStore;
use crate::testing::TestSandbox;

use super::bash::{validate_tool_args, ToolExecOutcome};
use super::connections::{ConnectionCallRecord, RunTaskState, SourceRecord, StepExecMeta};
use super::ts_host::execute_ts_host_detailed;
use super::ts_modules::{SandboxBundle, SandboxModuleLoader, SandboxModuleResolver};
use super::ts_sandbox::execute_ts_sandbox;
use super::ts_strip::strip_typescript_module;

#[derive(Debug, Clone)]
pub struct TsHostRuntime {
    pub kind: String,
    pub bin: PathBuf,
    pub version: String,
}

#[derive(Clone, Default)]
pub struct TsExecContext {
    pub workspace_id: String,
    pub marklet_home: Option<PathBuf>,
    pub models: BTreeMap<String, ModelConfig>,
    pub workspace_config: WorkspaceConfig,
    pub connections: BTreeMap<String, ConnectionConfig>,
    pub store: Option<Arc<TursoStore>>,
    pub test_sandbox: Option<Arc<TestSandbox>>,
    pub eval_sandbox: Option<Arc<EvalSandbox>>,
    pub run_state: Option<RunTaskState>,
    pub step_meta: Option<StepExecMeta>,
    pub call_sources: Option<Arc<Mutex<Vec<SourceRecord>>>>,
    pub connection_calls: Option<Arc<Mutex<Vec<ConnectionCallRecord>>>>,
    pub cancel_token: Option<CancellationToken>,
}

#[derive(Debug, Clone)]
pub struct TsExecResult {
    pub outcome: ToolExecOutcome,
    pub logs: Vec<String>,
    pub connection_calls: Vec<ConnectionCallRecord>,
    pub duration_ms: u64,
}

/// Resolve source code from inline `code` or workspace-relative `script`.
pub fn load_ts_source(config: &ToolConfig, workspace_dir: &Path) -> Result<(String, PathBuf), String> {
    if let Some(code) = config.code.as_deref() {
        let trimmed = code.trim();
        if !trimmed.is_empty() {
            return Ok((
                code.to_string(),
                workspace_dir.join(format!("{}.ts", config.name)),
            ));
        }
    }
    let script_rel = config
        .script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("ts tool `{}` requires either `script` or `code`", config.name))?;
    let p = Path::new(script_rel);
    let resolved = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace_dir.join(p)
    };
    let content = std::fs::read_to_string(&resolved).map_err(|e| {
        format!(
            "failed to read ts script `{}` for tool `{}`: {e}",
            resolved.display(),
            config.name
        )
    })?;
    Ok((content, resolved))
}

/// Verify sandbox TypeScript compiles cleanly in QuickJS without executing user logic.
pub fn check_sandbox_ts_syntax(source: &str, filename: &str) -> Result<(), String> {
    let stripped = strip_typescript_module(source)?;
    let bundle = SandboxBundle {
        entry_id: filename.to_string(),
        modules: std::collections::HashMap::from([(filename.to_string(), stripped.js)]),
        edges: std::collections::HashMap::new(),
        used_std: std::collections::HashSet::new(),
    };
    check_sandbox_bundle_syntax(&bundle)
}

/// Verify all resolved modules in a sandbox bundle parse cleanly in QuickJS.
pub fn check_sandbox_bundle_syntax(bundle: &SandboxBundle) -> Result<(), String> {
    let rt = Runtime::new().map_err(|e| format!("failed to initialize QuickJS check VM: {e}"))?;
    rt.set_loader(
        SandboxModuleResolver::from_bundle(bundle),
        SandboxModuleLoader::from_bundle(bundle),
    );
    let ctx = Context::full(&rt).map_err(|e| format!("failed to initialize QuickJS context: {e}"))?;
    let entry_js = bundle
        .modules
        .get(&bundle.entry_id)
        .ok_or_else(|| format!("missing entry module `{}` in bundle", bundle.entry_id))?;
    ctx.with(|qctx| {
        Module::declare(qctx.clone(), bundle.entry_id.as_str(), entry_js.as_str())
            .catch(&qctx)
            .map(|_| ())
            .map_err(|e| format!("TypeScript/QuickJS syntax error in `{}`: {e}", bundle.entry_id))
    })
}

/// Detect available external TypeScript runtime (`bun` preferred, then `node >= 22.6`).
pub fn detect_ts_host_runtime() -> Result<TsHostRuntime, String> {
    let env_override = std::env::var("MARKLET_TS_RUNTIME").ok();
    resolve_ts_host_runtime(env_override.as_deref())
}

/// Resolve an external TypeScript runtime using an optional explicit override (`"bun"`, `"node"`, or binary path).
pub fn resolve_ts_host_runtime(override_spec: Option<&str>) -> Result<TsHostRuntime, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<HashMap<Option<String>, TsHostRuntime>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    let key = override_spec
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
        && cached.bin.is_file()
    {
        return Ok(cached.clone());
    }

    let resolved = if let Some(trimmed) = key.as_deref() {
        resolve_explicit_runtime(trimmed)
    } else if let Some(bun_bin) = find_in_path("bun")
        && let Some(rt) = probe_bun(&bun_bin)
    {
        Ok(rt)
    } else if let Some(node_bin) = find_in_path("node")
        && let Ok(rt) = probe_node(&node_bin)
    {
        Ok(rt)
    } else {
        Err(
            "No host TypeScript runtime found: install `bun` or Node.js >= 22.6 (or set MARKLET_TS_RUNTIME)."
                .to_string(),
        )
    };

    if let Ok(ref rt) = resolved
        && let Ok(mut guard) = cache.lock()
    {
        if guard.len() >= 16 && !guard.contains_key(&key) {
            guard.clear();
        }
        guard.insert(key, rt.clone());
    }
    resolved
}

fn resolve_explicit_runtime(spec: &str) -> Result<TsHostRuntime, String> {
    let lower = spec.to_ascii_lowercase();
    if lower == "bun" {
        let bin = find_in_path("bun").ok_or_else(|| {
            "MARKLET_TS_RUNTIME='bun' requested, but `bun` was not found in PATH.".to_string()
        })?;
        return probe_bun(&bin).ok_or_else(|| format!("`{}` failed to report bun version", bin.display()));
    }
    if lower == "node" {
        let bin = find_in_path("node").ok_or_else(|| {
            "MARKLET_TS_RUNTIME='node' requested, but `node` was not found in PATH.".to_string()
        })?;
        return probe_node(&bin);
    }
    let path = PathBuf::from(spec);
    if !path.exists() {
        return Err(format!("Configured TypeScript runtime `{spec}` does not exist."));
    }
    if path.file_name().is_some_and(|n| n.to_string_lossy().contains("bun")) {
        return probe_bun(&path).ok_or_else(|| format!("`{}` failed `--version` check", path.display()));
    }
    probe_node(&path)
}

pub(crate) fn find_in_effective_path(exe: &str) -> Option<PathBuf> {
    let trimmed = exe.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_var = crate::shell_env::effective_path();
    #[cfg(windows)]
    {
        for dir in std::env::split_paths(&path_var) {
            let direct = dir.join(trimmed);
            if direct.is_file() {
                return Some(direct);
            }
            if Path::new(trimmed).extension().is_none() {
                let with_exe = dir.join(format!("{trimmed}.exe"));
                if with_exe.is_file() {
                    return Some(with_exe);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::split_paths(&path_var)
            .map(|dir| dir.join(trimmed))
            .find(|p| p.is_file())
    }
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    find_in_effective_path(exe)
}

fn probe_bun(bin: &Path) -> Option<TsHostRuntime> {
    let out = std::process::Command::new(bin).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!ver.is_empty()).then(|| TsHostRuntime {
        kind: "bun".to_string(),
        bin: bin.to_path_buf(),
        version: ver,
    })
}

fn probe_node(bin: &Path) -> Result<TsHostRuntime, String> {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to execute `{}` --version: {e}", bin.display()))?;
    if !out.status.success() {
        return Err(format!("`{}` --version exited with error", bin.display()));
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let ver_str = raw.strip_prefix('v').unwrap_or(&raw);
    let mut parts = ver_str.split('.').filter_map(|p| p.parse::<u64>().ok());
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    if (major, minor) < (22, 6) {
        return Err(format!(
            "Node.js {raw} does not support native TypeScript execution (requires >= v22.6.0)"
        ));
    }
    Ok(TsHostRuntime {
        kind: "node".to_string(),
        bin: bin.to_path_buf(),
        version: raw,
    })
}

/// Execute a `type: ts` tool under either `sandbox` or `host` runtime.
pub async fn execute_ts_tool(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    execute_ts_tool_with_policy(config, args, workspace_dir, resolver, redactor, &[], None).await
}

/// Execute a `type: ts` tool while optionally pinning the `host` runtime (`"bun"` or `"node"`).
pub async fn execute_ts_tool_with_runtime_override(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    host_runtime_override: Option<&str>,
) -> ToolExecOutcome {
    execute_ts_tool_with_policy(
        config,
        args,
        workspace_dir,
        resolver,
        redactor,
        &[],
        host_runtime_override,
    )
    .await
}

/// Execute a `type: ts` tool with workspace sandbox HTTP allowlist policy and optional host override.
pub async fn execute_ts_tool_with_policy(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    workspace_allowed_hosts: &[String],
    host_runtime_override: Option<&str>,
) -> ToolExecOutcome {
    let ws_config = load_workspace_config(workspace_dir).unwrap_or_default();
    let exec_ctx = TsExecContext {
        workspace_config: ws_config,
        ..TsExecContext::default()
    };
    execute_ts_tool_with_context(
        config,
        args,
        workspace_dir,
        resolver,
        redactor,
        workspace_allowed_hosts,
        host_runtime_override,
        exec_ctx,
    )
    .await
    .outcome
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_ts_tool_with_context(
    config: &ToolConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    workspace_allowed_hosts: &[String],
    host_runtime_override: Option<&str>,
    exec_ctx: TsExecContext,
) -> TsExecResult {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return TsExecResult {
            outcome: ToolExecOutcome::ValidationError(err),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: 0,
        };
    }

    let step_id = exec_ctx
        .step_meta
        .as_ref()
        .map(|m| m.step_id.as_str())
        .unwrap_or("");
    let attempt = exec_ctx
        .step_meta
        .as_ref()
        .map(|m| m.attempt)
        .filter(|a| *a > 0)
        .unwrap_or(1);
    let run_ctx_val = build_run_ctx_value(
        step_id,
        attempt,
        &exec_ctx.workspace_config,
        exec_ctx.run_state.as_ref(),
        exec_ctx.test_sandbox.is_some(),
    );

    match config.runtime.unwrap_or_default() {
        TsRuntime::Sandbox => {
            execute_ts_sandbox(
                config,
                args,
                workspace_dir,
                resolver,
                redactor,
                workspace_allowed_hosts,
                exec_ctx,
                run_ctx_val,
            )
            .await
        }
        TsRuntime::Host => {
            execute_ts_host_detailed(
                config,
                args,
                workspace_dir,
                resolver,
                redactor,
                host_runtime_override,
                exec_ctx,
                run_ctx_val,
            )
            .await
        }
    }
}

pub(super) fn build_run_ctx_value(
    step_id: &str,
    attempt: u32,
    ws_cfg: &WorkspaceConfig,
    run_state: Option<&RunTaskState>,
    has_test_sandbox: bool,
) -> Value {
    let timezone = run_state
        .map(|s| s.run_timezone.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(ws_cfg.timezone.as_str())
        .to_string();
    let now = run_state
        .map(|s| s.run_now.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| capture_run_time_metadata(Some(&timezone)).1);
    let origin = match run_state.and_then(|s| s.origin.as_ref()) {
        Some(o) => {
            let mut m = serde_json::Map::new();
            m.insert("kind".to_string(), Value::String(o.kind.clone()));
            if let Some(tid) = &o.trigger_id {
                m.insert("triggerId".to_string(), Value::String(tid.clone()));
            }
            Value::Object(m)
        }
        None => json!({ "kind": "direct" }),
    };
    let actor_val = run_state
        .and_then(|s| s.actor.as_ref())
        .map(|a| {
            let mut m = serde_json::Map::new();
            m.insert("kind".to_string(), Value::String(a.kind.as_str().to_string()));
            m.insert("id".to_string(), Value::String(a.id.clone()));
            if let Some(dn) = &a.display_name {
                m.insert("displayName".to_string(), Value::String(dn.clone()));
            }
            m.insert(
                "groups".to_string(),
                Value::Array(a.groups.iter().cloned().map(Value::String).collect()),
            );
            Value::Object(m)
        })
        .unwrap_or(Value::Null);
    json!({
        "runId": run_state.map(|s| s.run_id.as_str()).filter(|s| !s.is_empty()).unwrap_or("direct"),
        "workflow": run_state.map(|s| s.workflow_name.as_str()).unwrap_or(""),
        "stepId": step_id,
        "attempt": attempt,
        "origin": origin,
        "timezone": timezone,
        "now": now,
        "testMode": run_state.map(|s| s.test_mode).unwrap_or(false) || has_test_sandbox,
        "actor": actor_val,
        "conversation": run_state
            .and_then(|s| s.conversation.as_ref())
            .map(|c| c.to_ts_value())
            .unwrap_or(Value::Null),
    })
}

pub(super) fn resolve_tool_env(
    env_cfg: &BTreeMap<String, String>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<BTreeMap<String, String>, String> {
    let mut resolved = BTreeMap::new();
    for (k, v) in env_cfg {
        let val = resolver
            .resolve_template(v, redactor)
            .map_err(|e| e.to_string())?;
        resolved.insert(k.clone(), val);
    }
    Ok(resolved)
}

pub(super) fn format_output_value(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(val).unwrap_or_else(|_| val.to_string()),
    }
}
