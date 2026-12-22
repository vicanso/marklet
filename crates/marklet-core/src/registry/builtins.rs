use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use rquickjs::{Context, Runtime};
use serde_json::{json, Value};

use crate::config::actors::Actor;
use crate::config::kv_cache::resolve_effective_kv_cache;
use crate::config::preferences::load_preferences_with_status;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::parse_kv_ttl_ms;
use crate::config::workspace::{resolve_zoned_now, WorkspaceConfig};
use crate::engine::runner::{current_eval_sandbox, current_test_sandbox};
use crate::notify::{NativeSystemNotifier, NotifyDispatchOutcome, SystemNotification, SystemNotifier};
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};
use crate::registry::builtins_search::exec_builtin_web_search;
use crate::registry::builtins_table::exec_builtin_render_table;
use crate::registry::builtins_time::compute_time_range;
use crate::registry::connections::{
    current_run_state, current_run_store, current_run_time, emit_source,
    is_run_search_url_allowed, SourceRecord,
};
use crate::registry::ts_http::{
    execute_sandbox_http_request_with_url_bypass, SandboxHttpError, SandboxHttpRequest,
};
use crate::store::kv_engine::{kv_engine_delete, kv_engine_get, kv_engine_set};
use crate::store::starter::default_marklet_home;
use crate::store::turso::tool_kv::{
    serialize_kv_value, validate_kv_key, KvScope, KvSetOptions,
};
use crate::store::turso::TursoStore;

pub use crate::registry::builtins_search::BUILTIN_WEB_SEARCH;

pub const BUILTIN_NOW: &str = "builtin.now";
pub const BUILTIN_CALC: &str = "builtin.calc";
pub const BUILTIN_WEB_FETCH: &str = "builtin.web_fetch";
pub const BUILTIN_RENDER_TABLE: &str = "builtin.render_table";
pub const BUILTIN_FEEDBACK: &str = "builtin.feedback";
pub const BUILTIN_KV: &str = "builtin.kv";
pub const BUILTIN_NOTIFY: &str = "builtin.notify";
pub const BUILTIN_EVOLVE: &str = "builtin.evolve";
pub const BUILTIN_APPROVAL: &str = "builtin.approval";

const CALC_TIMEOUT_MS: u64 = 1_000;
const CALC_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
const WEB_FETCH_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_WEB_FETCH_MAX_CHARS: usize = 20_000;
const MAX_WEB_FETCH_MAX_CHARS: usize = 100_000;

#[derive(Debug, Clone)]
pub struct BuiltinToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
    pub side_effect: bool,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
}

pub fn builtin_tool_defs() -> Vec<BuiltinToolDef> {
    vec![
        BuiltinToolDef {
            name: BUILTIN_NOW,
            description: "Return current timestamp, date, weekday, timezone, week_start, and optional named time range",
            parameters: json!({
                "type": "object",
                "properties": {
                    "range": {
                        "type": "string",
                        "description": "Optional half-open date/time range keyword (e.g. today, yesterday, this_week, last_week, this_month, last_month, this_quarter, last_quarter, this_year, last_year, last_<N>_days, last_<N>_hours)"
                    },
                    "timezone": { "type": "string", "description": "Optional IANA timezone name" }
                },
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 2_000,
            max_output_chars: 4_096,
        },
        BuiltinToolDef {
            name: BUILTIN_CALC,
            description: "Evaluate a deterministic JavaScript math/JSON expression in an isolated QuickJS VM",
            parameters: json!({
                "type": "object",
                "properties": {
                    "expression": { "type": "string", "description": "JavaScript expression to evaluate" },
                    "data": { "description": "Optional input data bound as `data` (and top-level object keys as consts)" }
                },
                "required": ["expression"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: CALC_TIMEOUT_MS,
            max_output_chars: 32_768,
        },
        BuiltinToolDef {
            name: BUILTIN_WEB_FETCH,
            description: "Fetch a public http/https URL permitted by sandbox_network.allowed_hosts and return Markdown text",
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Target http:// or https:// URL" },
                    "max_chars": { "type": "integer", "minimum": 1, "maximum": 100000 }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: WEB_FETCH_TIMEOUT_MS,
            max_output_chars: 131_072,
        },
        BuiltinToolDef {
            name: BUILTIN_WEB_SEARCH,
            description: "Search the web using the configured provider (Tavily, Brave, Serper, or SearXNG), emitting [S<n>] citations and allowing returned URLs in builtin.web_fetch for the same run",
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Search query string"
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 10,
                        "description": "Maximum number of results to return (1-10)"
                    },
                    "recency_days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 365,
                        "description": "Optional recency filter in days"
                    },
                    "domains": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional domain allowlist filter"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 20_000,
            max_output_chars: 65_536,
        },
        BuiltinToolDef {
            name: BUILTIN_RENDER_TABLE,
            description: "Format rows as a Markdown GFM table with optional column ordering and row cap",
            parameters: json!({
                "type": "object",
                "properties": {
                    "rows": {
                        "type": "array",
                        "description": "Array of row objects or row arrays"
                    },
                    "columns": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional ordered list of column names"
                    },
                    "max_rows": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum rows to render before truncating (default 50)"
                    }
                },
                "required": ["rows"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 5_000,
            max_output_chars: 131_072,
        },
        BuiltinToolDef {
            name: BUILTIN_FEEDBACK,
            description: "Record structured thumbs-up or thumbs-down user feedback for a run (defaults to the previous turn in an active conversation)",
            parameters: json!({
                "type": "object",
                "properties": {
                    "run_id": {
                        "type": "string",
                        "description": "Optional target run ID. When omitted, resolves to conversation.last.run_id."
                    },
                    "rating": {
                        "type": "string",
                        "enum": ["up", "down"],
                        "description": "Feedback rating (`up` or `down`)."
                    },
                    "correction": {
                        "type": "string",
                        "description": "Optional correction or explanation text."
                    }
                },
                "required": ["rating"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 5_000,
            max_output_chars: 16_384,
        },
        BuiltinToolDef {
            name: BUILTIN_KV,
            description: "Read, write, delete, or atomically deduplicate entries in the workspace or tool KV cache without writing TypeScript",
            parameters: json!({
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": ["get", "set", "delete", "dedup"],
                        "description": "KV operation (`get`, `set`, `delete`, or atomic `dedup` using NX + TTL)"
                    },
                    "key": {
                        "type": "string",
                        "description": "Cache key (1-256 characters)"
                    },
                    "value": {
                        "description": "JSON value to store for `set` (optional for `dedup`, defaults to true)"
                    },
                    "ttl": {
                        "type": "string",
                        "description": "Duration string such as `1h` or `7d` (required for `set` and `dedup`)"
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["workspace", "tool"],
                        "description": "KV isolation scope (defaults to `workspace`)"
                    },
                    "nx": {
                        "type": "boolean",
                        "description": "Optional NX flag for `set` (only store when key does not exist)"
                    }
                },
                "required": ["op", "key"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 5_000,
            max_output_chars: 65_536,
        },
        BuiltinToolDef {
            name: BUILTIN_NOTIFY,
            description: "Send a native desktop system notification banner (automatically dry-run in tests and evals)",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Optional episode/topic identifier used to replace earlier banners on supporting platforms"
                    },
                    "title": {
                        "type": "string",
                        "description": "Notification title (defaults to `Marklet`)"
                    },
                    "subtitle": {
                        "type": "string",
                        "description": "Optional notification subtitle"
                    },
                    "message": {
                        "type": "string",
                        "description": "Notification body message"
                    },
                    "silent": {
                        "type": "boolean",
                        "description": "Suppress notification sound when true"
                    },
                    "sound": {
                        "type": "string",
                        "description": "Optional macOS fallback sound name (empty string disables sound)"
                    }
                },
                "required": ["message"],
                "additionalProperties": false
            }),
            side_effect: false,
            timeout_ms: 5_000,
            max_output_chars: 16_384,
        },
        BuiltinToolDef {
            name: BUILTIN_EVOLVE,
            description: "Handle `/su` command modes (help guide, revision history/pending status, read-only workspace search & logic Q&A, validated chat-gated revert, or asynchronous `builtin.evolve_workflow` evolution), enforcing optional sender allowlists and attaching the latest seed run",
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Raw `/su ...` command message (e.g. `/su fix timeout` or `/su @subworkflow fix timeout`)"
                    },
                    "requirement": {
                        "type": "string",
                        "description": "Explicit optimization requirement (used if `command` is omitted or already stripped of `/su`)"
                    },
                    "default_workflow": {
                        "type": "string",
                        "description": "Default target workflow when no `@<workflow>` is specified in `command` (falls back to calling workflow)"
                    },
                    "target_workflow": {
                        "type": "string",
                        "description": "Explicit target workflow override"
                    },
                    "sender": {
                        "type": "string",
                        "description": "External chat sender name or ID"
                    },
                    "allowed_senders": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Allowlisted sender names/IDs (entries may be comma-separated or `*`)"
                    },
                    "seed_run_id": {
                        "type": "string",
                        "description": "Optional Run `trace_id` to attach; when omitted, automatically queries latest non-eval, non-debug top-level Run"
                    },
                    "notify": {
                        "type": "boolean",
                        "default": true,
                        "description": "Emit a local desktop notification banner when true (default true)"
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional chat model override from `models.yaml`"
                    },
                    "notify_tool": {
                        "type": "string",
                        "description": "Optional non-approval tool name used to push approval requests and terminal outcomes back to chat"
                    },
                    "notify_args": {
                        "type": "object",
                        "description": "Optional base arguments object passed when invoking `notify_tool`"
                    }
                },
                "additionalProperties": false
            }),
            side_effect: true,
            timeout_ms: 15_000,
            max_output_chars: 32_768,
        },
        BuiltinToolDef {
            name: BUILTIN_APPROVAL,
            description: "List or decide pending workspace approvals and `builtin.evolve_workflow` human inputs directly from chat watcher messages (`/授权`, `/拒绝`, or `/回复` / `/补充` / `/澄清` / `/reply`) or explicit commands",
            parameters: json!({
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": ["list", "decide", "decide_from_messages"],
                        "description": "Approval operation (`list`, `decide`, or `decide_from_messages`)"
                    },
                    "chats": {
                        "description": "Chat messages payload (`wecom-messages` output, `[{ group, messages }]`, or JSON string)"
                    },
                    "messages_json": {
                        "description": "Alias for `chats`"
                    },
                    "groups": {
                        "type": "string",
                        "description": "Optional comma-separated group names to match (normalizes trailing `(N)` unread suffix)"
                    },
                    "self_name": {
                        "type": "string",
                        "description": "Current user's display name for matching when `is_self` is absent/null"
                    },
                    "allowed_senders": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Allowlisted sender names/IDs when `is_self` is absent/null (entries may be comma-separated or `*`)"
                    },
                    "workflow_names": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of workflow names to filter pending approvals"
                    },
                    "tool_names": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of tool names to filter pending approvals"
                    },
                    "max_age_minutes": {
                        "type": "number",
                        "minimum": 0,
                        "default": 30,
                        "description": "Maximum age in minutes for pending approvals and chat commands (default 30)"
                    },
                    "command": {
                        "type": "string",
                        "description": "Approval or input command text for `op: decide` (e.g. `/授权`, `/拒绝 原因`, `/授权 cand_xxx`, `/回复 cand_xxx 补充说明`)"
                    },
                    "approved": {
                        "type": "boolean",
                        "description": "Explicit approval decision for `op: decide`"
                    },
                    "target_id": {
                        "type": "string",
                        "description": "Optional explicit target ID (`apr_...`, `inp_...`, `cand_...`, or `trc_...`) for `op: decide`"
                    },
                    "reason": {
                        "type": "string",
                        "description": "Optional decision reason"
                    },
                    "sender": {
                        "type": "string",
                        "description": "Optional sender name/ID for `op: decide`"
                    },
                    "is_self": {
                        "type": "boolean",
                        "description": "Optional `is_self` ownership flag for `op: decide`"
                    }
                },
                "additionalProperties": false
            }),
            side_effect: true,
            timeout_ms: 15_000,
            max_output_chars: 32_768,
        },
    ]
}

/// Execution dependencies passed to built-in tools from `ToolRegistry` or tests.
pub struct BuiltinExecContext<'a> {
    pub ws_config: &'a WorkspaceConfig,
    pub workspace_allowed_hosts: &'a [String],
    pub marklet_home: &'a Path,
    pub resolver: &'a SecretResolver,
    pub redactor: &'a SecretRedactor,
    pub store: Option<Arc<TursoStore>>,
    pub fallback_workspace_id: &'a str,
}

pub async fn execute_builtin_tool(
    name: &str,
    parameters_schema: &Value,
    args: &Value,
    ws_config: &WorkspaceConfig,
    workspace_allowed_hosts: &[String],
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    execute_builtin_tool_with_store(
        name,
        parameters_schema,
        args,
        ws_config,
        workspace_allowed_hosts,
        redactor,
        None,
        "",
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_builtin_tool_with_store(
    name: &str,
    parameters_schema: &Value,
    args: &Value,
    ws_config: &WorkspaceConfig,
    workspace_allowed_hosts: &[String],
    redactor: &SecretRedactor,
    store: Option<Arc<TursoStore>>,
    fallback_workspace_id: &str,
) -> ToolExecOutcome {
    let home = default_marklet_home();
    let resolver = SecretResolver::new(home.clone(), None);
    let ctx = BuiltinExecContext {
        ws_config,
        workspace_allowed_hosts,
        marklet_home: &home,
        resolver: &resolver,
        redactor,
        store,
        fallback_workspace_id,
    };
    execute_builtin_tool_with_context(name, parameters_schema, args, &ctx).await
}

pub async fn execute_builtin_tool_with_context(
    name: &str,
    parameters_schema: &Value,
    args: &Value,
    ctx: &BuiltinExecContext<'_>,
) -> ToolExecOutcome {
    if let Err(err) = validate_tool_args(parameters_schema, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    match name {
        BUILTIN_NOW => exec_builtin_now(args, ctx.ws_config),
        BUILTIN_CALC => exec_builtin_calc(args).await,
        BUILTIN_WEB_FETCH => {
            exec_builtin_web_fetch(args, ctx.workspace_allowed_hosts, ctx.redactor).await
        }
        BUILTIN_WEB_SEARCH => exec_builtin_web_search(args, ctx).await,
        BUILTIN_RENDER_TABLE => exec_builtin_render_table(args),
        BUILTIN_FEEDBACK => {
            Box::pin(exec_builtin_feedback(
                args,
                ctx.store.clone(),
                ctx.fallback_workspace_id,
                ctx.redactor,
            ))
            .await
        }
        BUILTIN_KV => {
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = ToolExecOutcome> + Send + '_>> =
                Box::pin(exec_builtin_kv(args, ctx));
            fut.await
        }
        BUILTIN_NOTIFY => {
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = ToolExecOutcome> + Send + '_>> =
                Box::pin(exec_builtin_notify(args, ctx));
            fut.await
        }
        BUILTIN_EVOLVE => ToolExecOutcome::Error(
            "evolve_requires_workflow_run: `builtin.evolve` must be executed inside a workflow run"
                .to_string(),
        ),
        BUILTIN_APPROVAL => ToolExecOutcome::Error(
            "approval_requires_workflow_run: `builtin.approval` must be executed inside a workflow run"
                .to_string(),
        ),
        _ => ToolExecOutcome::Error(format!("unknown builtin tool `{name}`")),
    }
}

fn weekday_lower(w: jiff::civil::Weekday) -> &'static str {
    match w {
        jiff::civil::Weekday::Monday => "monday",
        jiff::civil::Weekday::Tuesday => "tuesday",
        jiff::civil::Weekday::Wednesday => "wednesday",
        jiff::civil::Weekday::Thursday => "thursday",
        jiff::civil::Weekday::Friday => "friday",
        jiff::civil::Weekday::Saturday => "saturday",
        jiff::civil::Weekday::Sunday => "sunday",
    }
}

fn exec_builtin_now(args: &Value, ws_config: &WorkspaceConfig) -> ToolExecOutcome {
    let run_tz = current_run_time().map(|(tz, _)| tz);
    let requested_tz = args
        .get("timezone")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effective_tz = requested_tz
        .or(run_tz.as_deref())
        .or(Some(ws_config.timezone.as_str()));

    let zdt = match resolve_zoned_now(effective_tz) {
        Ok(z) => z,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let tz_name = zdt
        .time_zone()
        .iana_name()
        .unwrap_or(&ws_config.timezone)
        .to_string();
    let range_val = if let Some(raw_range) = args.get("range").and_then(|v| v.as_str()) {
        match compute_time_range(raw_range, &zdt, ws_config.week_start) {
            Ok(r) => Some(r),
            Err(e) => return ToolExecOutcome::ValidationError(e),
        }
    } else {
        None
    };

    let mut payload = json!({
        "now": zdt.to_string(),
        "timezone": tz_name,
        "week_start": ws_config.week_start.as_str(),
        "date": zdt.date().to_string(),
        "weekday": weekday_lower(zdt.weekday()),
    });
    if let (Some(r), Some(obj)) = (range_val, payload.as_object_mut()) {
        obj.insert("range".to_string(), r);
    }
    ToolExecOutcome::Success(payload.to_string())
}

fn is_safe_js_ident(key: &str) -> bool {
    const RESERVED: &[&str] = &[
        "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete",
        "do", "else", "enum", "export", "extends", "false", "finally", "for", "function", "if",
        "import", "in", "instanceof", "new", "null", "return", "super", "switch", "this",
        "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield", "let",
        "static", "implements", "interface", "package", "private", "protected", "public",
        "await", "arguments", "eval", "data",
    ];
    let bytes = key.as_bytes();
    if bytes.is_empty() || RESERVED.contains(&key) {
        return false;
    }
    let first_ok = bytes[0].is_ascii_alphabetic() || bytes[0] == b'_' || bytes[0] == b'$';
    first_ok
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
}

async fn exec_builtin_calc(args: &Value) -> ToolExecOutcome {
    let expression = args
        .get("expression")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if expression.trim().is_empty() {
        return ToolExecOutcome::ValidationError("expression cannot be empty".to_string());
    }
    let data = args
        .get("data")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let res = tokio::task::spawn_blocking(move || eval_calc_quickjs(&expression, &data)).await;
    match res {
        Ok(Ok(val)) => ToolExecOutcome::Success(json!({ "value": val }).to_string()),
        Ok(Err(e)) => ToolExecOutcome::Error(e),
        Err(e) => ToolExecOutcome::Error(format!("calc_error: worker failed: {e}")),
    }
}

fn eval_calc_quickjs(expression: &str, data: &Value) -> Result<Value, String> {
    let rt = Runtime::new().map_err(|e| format!("calc_error: init QuickJS failed: {e}"))?;
    rt.set_memory_limit(CALC_MEMORY_LIMIT_BYTES);
    let deadline = Instant::now() + Duration::from_millis(CALC_TIMEOUT_MS);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));

    let ctx = Context::full(&rt).map_err(|e| format!("calc_error: QuickJS context failed: {e}"))?;
    let data_json = serde_json::to_string(data)
        .map_err(|e| format!("calc_error: invalid data JSON: {e}"))?;

    let mut bindings = String::new();
    if let Some(obj) = data.as_object() {
        for key in obj.keys() {
            if is_safe_js_ident(key) {
                bindings.push_str(&format!("const {key} = data[{:?}];\n", key));
            }
        }
    }

    let script = format!(
        r#"(function() {{
"use strict";
const data = {data_json};
{bindings}const __val = ({expression});
if (__val === undefined) {{
  throw new Error("expression evaluated to undefined");
}}
if (typeof __val === "number" && !Number.isFinite(__val)) {{
  throw new Error("expression evaluated to non-finite number");
}}
return JSON.stringify(__val);
}})()"#
    );

    ctx.with(|qctx| {
        let mut opts = rquickjs::context::EvalOptions::default();
        opts.filename = Some("builtin:calc.js".to_string());
        opts.strict = true;
        let out_str: String = qctx
            .eval_with_options(script.as_str(), opts)
            .map_err(|e| {
                if Instant::now() >= deadline {
                    format!("calc_timeout: evaluation exceeded {CALC_TIMEOUT_MS}ms")
                } else {
                    format!("calc_error: {e}")
                }
            })?;
        serde_json::from_str::<Value>(&out_str)
            .map_err(|e| format!("calc_error: result is not valid JSON: {e}"))
    })
}

fn extract_html_title(html: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("valid html title regex"));
    let cap = re.captures(html)?;
    let raw = cap.get(1)?.as_str().trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = super::html_to_md::decode_html_entities(raw);
    let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

async fn exec_builtin_web_fetch(
    args: &Value,
    workspace_allowed_hosts: &[String],
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return ToolExecOutcome::ValidationError("url is required".to_string());
    }
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_WEB_FETCH_MAX_CHARS))
        .unwrap_or(DEFAULT_WEB_FETCH_MAX_CHARS);

    let deadline = Instant::now() + Duration::from_millis(WEB_FETCH_TIMEOUT_MS);
    let req = SandboxHttpRequest {
        url: url.clone(),
        method: "GET".to_string(),
        headers: vec![(
            "User-Agent".to_string(),
            "marklet-web-fetch/1.0".to_string(),
        )],
        body: None,
    };
    let resp = match execute_sandbox_http_request_with_url_bypass(
        req,
        workspace_allowed_hosts,
        &[],
        |u| is_run_search_url_allowed(u.as_str()),
        deadline,
    )
    .await
    {
        Ok(r) => r,
        Err(SandboxHttpError::AccessDenied(msg)) => {
            return ToolExecOutcome::Error(format!("web_fetch_host_not_allowed: {msg}"));
        }
        Err(SandboxHttpError::InvalidRequest(msg)) => {
            return ToolExecOutcome::ValidationError(msg);
        }
        Err(SandboxHttpError::Network(msg)) => {
            return ToolExecOutcome::Error(format!("web_fetch_error: {msg}"));
        }
    };

    let content_type = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    let raw_body = String::from_utf8_lossy(&resp.body).into_owned();
    let trimmed_body = raw_body.trim_start();
    let is_html = content_type.contains("html")
        || trimmed_body.starts_with("<!DOCTYPE")
        || trimmed_body.starts_with("<!doctype")
        || trimmed_body.starts_with("<html");

    if !(200..300).contains(&resp.status) {
        let preview: String = redactor.redact_str(raw_body.trim()).chars().take(500).collect();
        return ToolExecOutcome::Error(format!("ERROR (HTTP {}): {preview}", resp.status));
    }

    let title = if is_html {
        extract_html_title(&raw_body).map(|t| redactor.redact_str(&t))
    } else {
        None
    };

    let text = if is_html {
        super::html_to_md::html_to_markdown(&raw_body)
    } else {
        raw_body
    };
    let clean = redactor.redact_str(text.trim());
    let mut truncated = false;
    let content = if clean.chars().count() > max_chars {
        truncated = true;
        clean.chars().take(max_chars).collect()
    } else {
        clean
    };

    let final_url = redactor.redact_str(&resp.url);
    let source_id = emit_source(SourceRecord {
        kind: "web".to_string(),
        url: Some(final_url.clone()),
        title: Some(title.clone().unwrap_or_default()),
        ..Default::default()
    });

    let payload = json!({
        "url": final_url,
        "title": title,
        "markdown": content,
        "status": resp.status,
        "truncated": truncated,
        "source_id": source_id,
    });
    ToolExecOutcome::Success(payload.to_string())
}

async fn exec_builtin_feedback(
    args: &Value,
    store_opt: Option<Arc<TursoStore>>,
    fallback_workspace_id: &str,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let rating = args
        .get("rating")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if rating != "up" && rating != "down" {
        return ToolExecOutcome::ValidationError(format!(
            "rating must be `up` or `down`, got `{rating}`"
        ));
    }
    let correction = args
        .get("correction")
        .and_then(|v| v.as_str())
        .map(|s| redactor.redact_str(s.trim()))
        .filter(|s| !s.is_empty());

    let run_state = current_run_state();
    let target_run_id = match args
        .get("run_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(explicit) => explicit.to_string(),
        None => match run_state
            .as_ref()
            .and_then(|s| s.conversation.as_ref())
            .and_then(|c| c.last_turn())
            .map(|t| t.run_id.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            Some(rid) => rid,
            None => {
                return ToolExecOutcome::Error(
                    "feedback_run_unknown: run_id omitted without an active conversation turn"
                        .to_string(),
                );
            }
        },
    };

    let Some(store) = current_run_store().or(store_opt) else {
        return ToolExecOutcome::Error(
            "feedback_store_unavailable: active store is unavailable for builtin.feedback"
                .to_string(),
        );
    };

    let run_record_ws = match store.get_run_detail(&target_run_id).await {
        Ok(Some(detail)) => Some(detail.run.workspace_id),
        Ok(None) => None,
        Err(e) => return ToolExecOutcome::Error(format!("feedback_lookup_failed: {e}")),
    };

    let workspace_id = run_record_ws
        .or_else(|| {
            run_state
                .as_ref()
                .map(|s| s.workspace_id.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| fallback_workspace_id.to_string());
    if workspace_id.trim().is_empty() {
        return ToolExecOutcome::Error(
            "feedback_run_unknown: unable to determine workspace for target run".to_string(),
        );
    }

    let actor = run_state
        .as_ref()
        .and_then(|s| s.actor.clone())
        .unwrap_or_else(Actor::local);

    match store
        .insert_feedback(
            &workspace_id,
            &target_run_id,
            rating,
            correction.as_deref(),
            &actor,
            "tool",
        )
        .await
    {
        Ok(rec) => ToolExecOutcome::Success(
            json!({
                "feedback_id": rec.id,
                "run_id": rec.run_id,
                "rating": rec.rating,
                "created_at": rec.created_at,
            })
            .to_string(),
        ),
        Err(e) => ToolExecOutcome::Error(format!("feedback_save_failed: {e}")),
    }
}

async fn exec_builtin_kv(args: &Value, ctx: &BuiltinExecContext<'_>) -> ToolExecOutcome {
    let op = args
        .get("op")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let key = args
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if let Err(e) = validate_kv_key(key) {
        return ToolExecOutcome::ValidationError(e);
    }

    let scope_raw = args
        .get("scope")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("workspace");
    let scope = match KvScope::parse_str(scope_raw) {
        Ok(s) => s,
        Err(e) => return ToolExecOutcome::ValidationError(e),
    };
    let scope_str = match scope {
        KvScope::Workspace => "workspace",
        KvScope::Tool => "tool",
    };

    let (prefs, _) = load_preferences_with_status(ctx.marklet_home);
    let effective_cfg =
        resolve_effective_kv_cache(&prefs.kv_cache, ctx.ws_config.kv_cache.as_ref());
    let store = current_run_store().or_else(|| ctx.store.clone());
    let workspace_id = current_run_state()
        .map(|s| s.workspace_id)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let fb = ctx.fallback_workspace_id.trim();
            (!fb.is_empty()).then(|| fb.to_string())
        })
        .unwrap_or_else(|| "default".to_string());

    match op {
        "get" => {
            let res = if let Some(sb) = current_test_sandbox() {
                sb.kv_get_scoped(BUILTIN_KV, scope, key)
            } else if let Some(eb) = current_eval_sandbox() {
                eb.kv_get_scoped(BUILTIN_KV, scope, key)
            } else {
                kv_engine_get(
                    &effective_cfg,
                    store.as_ref(),
                    &workspace_id,
                    BUILTIN_KV,
                    scope,
                    key,
                    ctx.resolver,
                    ctx.redactor,
                )
                .await
            };
            match res {
                Ok(val) => ToolExecOutcome::Success(
                    json!({
                        "found": val.is_some(),
                        "key": key,
                        "scope": scope_str,
                        "value": val,
                    })
                    .to_string(),
                ),
                Err(e) => ToolExecOutcome::Error(ctx.redactor.redact_str(&e)),
            }
        }
        "set" | "dedup" => {
            let value = if op == "set" {
                match args.get("value") {
                    Some(v) => v.clone(),
                    None => {
                        return ToolExecOutcome::ValidationError(
                            "kv_value_required: `builtin.kv` `set` requires `value`".to_string(),
                        );
                    }
                }
            } else {
                args.get("value").cloned().unwrap_or(Value::Bool(true))
            };
            let ttl_raw = args
                .get("ttl")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(ttl_raw) = ttl_raw else {
                return ToolExecOutcome::ValidationError(format!(
                    "kv_ttl_required: `builtin.kv` `{op}` requires `ttl` duration string"
                ));
            };
            let ttl_ms = match parse_kv_ttl_ms(ttl_raw) {
                Ok(ms) => ms,
                Err(e) => return ToolExecOutcome::ValidationError(e),
            };
            if let Err(e) = serialize_kv_value(&value) {
                return ToolExecOutcome::ValidationError(e);
            }
            let nx = if op == "dedup" {
                true
            } else {
                args.get("nx").and_then(|v| v.as_bool()).unwrap_or(false)
            };
            let opts = KvSetOptions {
                ttl_ms,
                scope,
                nx,
                memory_only: false,
            };
            let res = if let Some(sb) = current_test_sandbox() {
                sb.kv_set_scoped(BUILTIN_KV, key, &value, opts)
            } else if let Some(eb) = current_eval_sandbox() {
                eb.kv_set_scoped(BUILTIN_KV, key, &value, opts)
            } else {
                kv_engine_set(
                    &effective_cfg,
                    store.as_ref(),
                    &workspace_id,
                    BUILTIN_KV,
                    key,
                    &value,
                    opts,
                    ctx.resolver,
                    ctx.redactor,
                )
                .await
            };
            match res {
                Ok(stored) => {
                    let payload = if op == "dedup" {
                        json!({
                            "is_new": stored,
                            "duplicate": !stored,
                            "key": key,
                            "scope": scope_str,
                        })
                    } else {
                        json!({
                            "stored": stored,
                            "key": key,
                            "scope": scope_str,
                        })
                    };
                    ToolExecOutcome::Success(payload.to_string())
                }
                Err(e) => ToolExecOutcome::Error(ctx.redactor.redact_str(&e)),
            }
        }
        "delete" => {
            let res = if let Some(sb) = current_test_sandbox() {
                sb.kv_delete_scoped(BUILTIN_KV, scope, key)
            } else if let Some(eb) = current_eval_sandbox() {
                eb.kv_delete_scoped(BUILTIN_KV, scope, key)
            } else {
                kv_engine_delete(
                    &effective_cfg,
                    store.as_ref(),
                    &workspace_id,
                    BUILTIN_KV,
                    scope,
                    key,
                    ctx.resolver,
                    ctx.redactor,
                )
                .await
            };
            match res {
                Ok(()) => ToolExecOutcome::Success(
                    json!({
                        "deleted": true,
                        "key": key,
                        "scope": scope_str,
                    })
                    .to_string(),
                ),
                Err(e) => ToolExecOutcome::Error(ctx.redactor.redact_str(&e)),
            }
        }
        other => ToolExecOutcome::ValidationError(format!("unknown builtin.kv op `{other}`")),
    }
}

async fn exec_builtin_notify(args: &Value, ctx: &BuiltinExecContext<'_>) -> ToolExecOutcome {
    let raw_message = args
        .get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if raw_message.is_empty() {
        return ToolExecOutcome::ValidationError("notify message cannot be empty".to_string());
    }

    let raw_title = args
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Marklet");

    let raw_subtitle = args
        .get("subtitle")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");

    let run_state = current_run_state();
    let default_id = run_state
        .as_ref()
        .map(|s| format!("notify:{}", s.workflow_name))
        .unwrap_or_else(|| "marklet:notify".to_string());
    let raw_id = args
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_id);

    let sound = args.get("sound").and_then(|v| v.as_str()).map(str::trim);
    let is_silent = args.get("silent").and_then(|v| v.as_bool()).unwrap_or(false)
        || sound.is_some_and(str::is_empty);

    dispatch_desktop_notification(
        raw_id,
        raw_title,
        raw_subtitle,
        raw_message,
        is_silent,
        sound,
        ctx.redactor,
    )
    .await
}

/// Dispatches a local desktop notification banner, automatically dry-running in
/// `TestSandbox`, `EvalSandbox`, or when `MARKLET_NOTIFY_DRY_RUN=1`.
pub(crate) async fn dispatch_desktop_notification(
    raw_id: &str,
    raw_title: &str,
    raw_subtitle: &str,
    raw_message: &str,
    is_silent: bool,
    sound: Option<&str>,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let message = redactor.redact_str(raw_message.trim());
    if message.trim().is_empty() {
        return ToolExecOutcome::ValidationError("notify message cannot be empty".to_string());
    }
    let title = redactor.redact_str(raw_title.trim());
    let subtitle = redactor.redact_str(raw_subtitle.trim());
    let id = redactor.redact_str(raw_id.trim());

    if current_test_sandbox().is_some()
        || current_eval_sandbox().is_some()
        || std::env::var("MARKLET_NOTIFY_DRY_RUN").ok().as_deref() == Some("1")
    {
        return ToolExecOutcome::Success(
            json!({
                "sent": true,
                "dry_run": true,
                "transport": "dry_run",
                "id": id,
                "title": title,
                "subtitle": subtitle,
                "message": message,
            })
            .to_string(),
        );
    }

    let notification = SystemNotification::new(&id, &title, &message)
        .with_subtitle(&subtitle)
        .with_silent(is_silent);
    match NativeSystemNotifier::default().notify(notification) {
        NotifyDispatchOutcome::Dispatched => ToolExecOutcome::Success(
            json!({
                "sent": true,
                "dry_run": false,
                "transport": "native",
                "id": id,
                "title": title,
                "subtitle": subtitle,
                "message": message,
            })
            .to_string(),
        ),
        NotifyDispatchOutcome::Suppressed => ToolExecOutcome::Success(
            json!({
                "sent": false,
                "dry_run": false,
                "transport": "suppressed",
                "id": id,
                "title": title,
                "subtitle": subtitle,
                "message": message,
            })
            .to_string(),
        ),
        NotifyDispatchOutcome::DroppedQueueFull => ToolExecOutcome::Error(
            "notify_queue_full: notification delivery queue is full".to_string(),
        ),
        NotifyDispatchOutcome::Unavailable => {
            dispatch_fallback_os_notification(&id, &title, &subtitle, &message, is_silent, sound)
                .await
        }
    }
}

async fn dispatch_fallback_os_notification(
    id: &str,
    title: &str,
    subtitle: &str,
    message: &str,
    is_silent: bool,
    sound: Option<&str>,
) -> ToolExecOutcome {
    #[cfg(target_os = "macos")]
    {
        const APPLESCRIPT: &str = "on run argv\n  set nTitle to item 1 of argv\n  set nSubtitle to item 2 of argv\n  set nMessage to item 3 of argv\n  set nSound to item 4 of argv\n  if nSound is not \"\" then\n    display notification nMessage with title nTitle subtitle nSubtitle sound name nSound\n  else\n    display notification nMessage with title nTitle subtitle nSubtitle\n  end if\nend run";
        let sound_arg = if is_silent {
            ""
        } else {
            sound.filter(|s| !s.is_empty()).unwrap_or("Glass")
        };
        let mut cmd = tokio::process::Command::new("/usr/bin/osascript");
        cmd.args(["-e", APPLESCRIPT, "--", title, subtitle, message, sound_arg]);
        return run_notify_cmd(cmd, "osascript", id, title, subtitle, message).await;
    }

    #[cfg(target_os = "linux")]
    {
        let _ = (is_silent, sound);
        let body = if subtitle.is_empty() {
            message.to_string()
        } else {
            format!("{subtitle}\n{message}")
        };
        let mut cmd = tokio::process::Command::new("notify-send");
        cmd.args([title, &body]);
        return run_notify_cmd(cmd, "notify-send", id, title, subtitle, message).await;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = (is_silent, sound);
        let ps_script = "$t=$env:MARKLET_NOTIFY_TITLE; $s=$env:MARKLET_NOTIFY_SUBTITLE; $m=$env:MARKLET_NOTIFY_MESSAGE; if($s){$m=\"$s`n$m\"}; [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; $xml=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); $nodes=$xml.GetElementsByTagName('text'); $nodes[0].AppendChild($xml.CreateTextNode($t)) | Out-Null; $nodes[1].AppendChild($xml.CreateTextNode($m)) | Out-Null; $toast=[Windows.UI.Notifications.ToastNotification]::new($xml); [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Marklet').Show($toast)";
        let mut cmd = tokio::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
            .env("MARKLET_NOTIFY_TITLE", title)
            .env("MARKLET_NOTIFY_SUBTITLE", subtitle)
            .env("MARKLET_NOTIFY_MESSAGE", message);
        return run_notify_cmd(cmd, "powershell", id, title, subtitle, message).await;
    }

    #[allow(unreachable_code)]
    {
        let _ = (id, title, subtitle, message, is_silent, sound);
        ToolExecOutcome::Error(
            "notify_unavailable: native system notifications are unavailable".to_string(),
        )
    }
}

async fn run_notify_cmd(
    mut cmd: tokio::process::Command,
    transport: &str,
    id: &str,
    title: &str,
    subtitle: &str,
    message: &str,
) -> ToolExecOutcome {
    let output = match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return ToolExecOutcome::Error(format!("notify_exec_failed ({transport}): {e}"));
        }
        Err(_) => {
            return ToolExecOutcome::Error(format!("notify_timeout: {transport} timed out"));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return ToolExecOutcome::Error(format!(
            "notify_failed ({transport}): {}",
            stderr.trim()
        ));
    }
    ToolExecOutcome::Success(
        json!({
            "sent": true,
            "dry_run": false,
            "transport": transport,
            "id": id,
            "title": title,
            "subtitle": subtitle,
            "message": message,
        })
        .to_string(),
    )
}
