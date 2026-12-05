use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use rquickjs::{Context, Runtime};
use serde_json::{json, Value};

use crate::config::actors::Actor;
use crate::config::secrets::SecretRedactor;
use crate::config::workspace::{resolve_zoned_now, WorkspaceConfig};
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};
use crate::registry::builtins_table::exec_builtin_render_table;
use crate::registry::builtins_time::compute_time_range;
use crate::registry::connections::{
    current_run_state, current_run_store, current_run_time, emit_source, SourceRecord,
};
use crate::registry::ts_http::{
    execute_sandbox_http_request, SandboxHttpError, SandboxHttpRequest,
};
use crate::store::turso::TursoStore;

pub const BUILTIN_NOW: &str = "builtin.now";
pub const BUILTIN_CALC: &str = "builtin.calc";
pub const BUILTIN_WEB_FETCH: &str = "builtin.web_fetch";
pub const BUILTIN_RENDER_TABLE: &str = "builtin.render_table";
pub const BUILTIN_FEEDBACK: &str = "builtin.feedback";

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
            timeout_ms: WEB_FETCH_TIMEOUT_MS,
            max_output_chars: 131_072,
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
            timeout_ms: 5_000,
            max_output_chars: 16_384,
        },
    ]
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
    if let Err(err) = validate_tool_args(parameters_schema, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    match name {
        BUILTIN_NOW => exec_builtin_now(args, ws_config),
        BUILTIN_CALC => exec_builtin_calc(args).await,
        BUILTIN_WEB_FETCH => {
            exec_builtin_web_fetch(args, workspace_allowed_hosts, redactor).await
        }
        BUILTIN_RENDER_TABLE => exec_builtin_render_table(args),
        BUILTIN_FEEDBACK => {
            Box::pin(exec_builtin_feedback(
                args,
                store,
                fallback_workspace_id,
                redactor,
            ))
            .await
        }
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
    let decoded = raw
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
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
    let resp = match execute_sandbox_http_request(req, workspace_allowed_hosts, &[], deadline).await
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
        let converter = htmd::HtmlToMarkdown::builder()
            .skip_tags(vec!["script", "style", "noscript", "svg", "template"])
            .build();
        converter.convert(&raw_body).unwrap_or(raw_body)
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
