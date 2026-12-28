use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::{Method, Url};
use serde_json::{json, Value};

use crate::config::connections::{ConnectionConfig, ConnectionKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::ToolConfig;
use crate::registry::bash::{truncate_chars, validate_tool_args, ToolExecOutcome};
use crate::registry::http::{
    execute_http_paginated_or_polled, render_http_string_template, render_json_template,
};

use super::{redact_json_strings, resolve_connection_secret_str, SourceRecord, ToolCallCollector};

pub fn join_connection_url(base_url: &str, raw_path: &str) -> Result<Url, String> {
    let base = Url::parse(base_url.trim())
        .map_err(|e| format!("invalid_connection: invalid base_url '{base_url}': {e}"))?;
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Ok(base);
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let target = Url::parse(trimmed)
            .map_err(|e| format!("invalid_url: invalid url '{trimmed}': {e}"))?;
        if target.host_str() != base.host_str()
            || target.port_or_known_default() != base.port_or_known_default()
        {
            return Err(format!(
                "connection_host_mismatch: url '{}' host does not match connection base_url '{}'",
                trimmed, base_url
            ));
        }
        return Ok(target);
    }

    let mut joined = base.clone();
    if let Some(rel_query) = trimmed.strip_prefix('?') {
        joined.set_query(Some(rel_query));
        return Ok(joined);
    }

    let (path_part, query_part) = match trimmed.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (trimmed, None),
    };
    let mut base_path = base.path().to_string();
    let rel_clean = path_part.trim_start_matches('/');
    if !rel_clean.is_empty() {
        if !base_path.ends_with('/') {
            base_path.push('/');
        }
        base_path.push_str(rel_clean);
    }
    joined.set_path(&base_path);
    if let Some(q) = query_part {
        joined.set_query(Some(q));
    }
    Ok(joined)
}

async fn read_response_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), String> {
    let status = resp.status().as_u16();
    let mut headers_out = BTreeMap::new();
    for (k, v) in resp.headers() {
        if let Ok(vs) = v.to_str() {
            headers_out.insert(k.as_str().to_ascii_lowercase(), vs.to_string());
        }
    }
    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return Err(format!(
            "connection_response_too_large: response exceeded max_response_bytes ({max_bytes})"
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("HTTP response read failed: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "connection_response_too_large: response exceeded max_response_bytes ({max_bytes})"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((status, headers_out, buf))
}

fn validate_allowed_method(conn: &ConnectionConfig, method: &str) -> Result<Method, String> {
    let upper = method.trim().to_ascii_uppercase();
    let allowed = conn.effective_allowed_methods();
    if !allowed.iter().any(|m| m == &upper) {
        return Err(format!(
            "connection_read_only: HTTP method '{upper}' is not allowed on connection '{}'",
            conn.name
        ));
    }
    Method::from_bytes(upper.as_bytes()).map_err(|e| format!("invalid HTTP method '{upper}': {e}"))
}

fn merge_headers(
    conn: &ConnectionConfig,
    tool_or_arg_headers: &[(String, String)],
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Vec<(String, String)>, String> {
    let mut map: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (k, v) in tool_or_arg_headers {
        map.insert(k.to_ascii_lowercase(), (k.clone(), v.clone()));
    }
    for (k, v) in &conn.headers {
        let resolved = resolve_connection_secret_str(v, resolver, redactor)?;
        // Connection auth headers take precedence over caller headers.
        map.insert(k.to_ascii_lowercase(), (k.clone(), resolved));
    }
    Ok(map.into_values().collect())
}

pub async fn execute_connection_http_tool(
    client: &reqwest::Client,
    config: &ToolConfig,
    conn_opt: Option<&ConnectionConfig>,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    collector: &ToolCallCollector,
) -> ToolExecOutcome {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    let Some(conn) = conn_opt else {
        let cname = config.connection.as_deref().unwrap_or("<missing>");
        return ToolExecOutcome::Error(format!(
            "unknown_connection: HTTP tool `{}` references unknown connection '{cname}'",
            config.name
        ));
    };
    if conn.kind != ConnectionKind::Http {
        return ToolExecOutcome::Error(format!(
            "connection_kind_mismatch: HTTP tool `{}` requires http connection, got '{}'",
            config.name,
            conn.kind.as_str()
        ));
    }
    if !config.allowed_hosts.is_empty() {
        return ToolExecOutcome::Error(format!(
            "invalid_tool_config: HTTP tool `{}` cannot specify both `connection` and `allowed_hosts`",
            config.name
        ));
    }
    let raw_base = conn.base_url.as_deref().unwrap_or("");
    let base_url = match resolve_connection_secret_str(raw_base, resolver, redactor) {
        Ok(u) => u,
        Err(e) => return ToolExecOutcome::Error(format!("connection_secret_error: {e}")),
    };
    let raw_url = config.url.as_deref().unwrap_or("").trim();
    let rendered_rel = match render_http_string_template(raw_url, args, resolver, redactor) {
        Ok(u) => u,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let target_url = match join_connection_url(&base_url, &rendered_rel) {
        Ok(u) => u,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let method_str = config.method.as_deref().unwrap_or("GET");
    let method = match validate_allowed_method(conn, method_str) {
        Ok(m) => m,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    let mut caller_headers = Vec::with_capacity(config.headers.len());
    for (k, v) in &config.headers {
        let rendered = match render_http_string_template(v, args, resolver, redactor) {
            Ok(val) => val,
            Err(e) => return ToolExecOutcome::Error(e),
        };
        caller_headers.push((k.clone(), rendered));
    }
    let headers = match merge_headers(conn, &caller_headers, resolver, redactor) {
        Ok(h) => h,
        Err(e) => return ToolExecOutcome::Error(e),
    };
    let body = if let Some(b) = &config.body {
        match render_json_template(b, args, resolver, redactor) {
            Ok(v) => Some(v),
            Err(e) => return ToolExecOutcome::Error(e),
        }
    } else {
        None
    };

    let timeout = Duration::from_millis(config.timeout_ms.min(conn.effective_timeout_ms()).max(100));
    let headers_ref = &headers;
    let body_ref = &body;
    let method_ref = &method;
    let max_resp_bytes = conn.effective_max_response_bytes();
    let max_output_chars = config.max_output_chars;
    let base_url_ref = &base_url;

    let res = execute_http_paginated_or_polled(config, target_url, |page_url| async move {
        let verified_url = join_connection_url(base_url_ref, page_url.as_str())?;
        let mut req = client
            .request(method_ref.clone(), verified_url.clone())
            .timeout(timeout);
        for (k, v) in headers_ref {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(b) = body_ref {
            req = req.json(b);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("HTTP request failed: {e}"))?;
        let (status, resp_headers, bytes) = read_response_bounded(resp, max_resp_bytes).await?;
        let text = String::from_utf8_lossy(&bytes).trim().to_string();
        let redacted = redactor.redact_str(&text);
        if !(200..300).contains(&status) {
            return Err(truncate_chars(
                &format!("ERROR (HTTP {status}): {redacted}"),
                max_output_chars,
            ));
        }

        let redacted_url = redactor.redact_str(verified_url.as_str());
        collector.emit_source(SourceRecord {
            kind: "http".to_string(),
            connection: Some(conn.name.clone()),
            method: Some(method_ref.as_str().to_string()),
            url: Some(redacted_url),
            status: Some(status),
            ..Default::default()
        });
        Ok((resp_headers, redacted))
    })
    .await;

    match res {
        Ok(out) => ToolExecOutcome::Success(truncate_chars(&out, config.max_output_chars)),
        Err(err) => ToolExecOutcome::Error(err),
    }
}

pub(crate) struct HttpRawResponse {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) redacted_text: String,
    pub(crate) parsed_json: Option<Value>,
    pub(crate) method: String,
    pub(crate) redacted_url: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_http_raw(
    client: &reqwest::Client,
    conn: &ConnectionConfig,
    method_str: &str,
    path: &str,
    query: Option<&serde_json::Map<String, Value>>,
    headers_opt: Option<&serde_json::Map<String, Value>>,
    body_opt: Option<&Value>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<HttpRawResponse, String> {
    let raw_base = conn.base_url.as_deref().unwrap_or("");
    let base_url = resolve_connection_secret_str(raw_base, resolver, redactor)
        .map_err(|e| format!("connection_secret_error: {e}"))?;
    let method = validate_allowed_method(conn, method_str)?;
    let mut target_url = join_connection_url(&base_url, path)?;
    if let Some(qobj) = query {
        let mut pairs = target_url.query_pairs_mut();
        for (k, v) in qobj {
            let s = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            pairs.append_pair(k, &s);
        }
    }

    let mut caller_headers = Vec::new();
    if let Some(hobj) = headers_opt {
        for (k, v) in hobj {
            if let Some(vs) = v.as_str() {
                caller_headers.push((k.clone(), vs.to_string()));
            }
        }
    }
    let headers = merge_headers(conn, &caller_headers, resolver, redactor)?;

    let timeout = Duration::from_millis(conn.effective_timeout_ms().max(100));
    let mut req = client.request(method.clone(), target_url.clone()).timeout(timeout);
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(body) = body_opt
        && !body.is_null()
    {
        match body {
            Value::String(s) => req = req.body(s.clone()),
            other => req = req.json(other),
        }
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    let (status, resp_headers, bytes) =
        read_response_bounded(resp, conn.effective_max_response_bytes()).await?;
    let raw_text = String::from_utf8_lossy(&bytes);
    let redacted_text = redactor.redact_str(&raw_text);
    let parsed_json = serde_json::from_str::<Value>(&raw_text)
        .ok()
        .map(|v| redact_json_strings(v, redactor));

    Ok(HttpRawResponse {
        status,
        headers: resp_headers,
        redacted_text,
        parsed_json,
        method: method.as_str().to_string(),
        redacted_url: redactor.redact_str(target_url.as_str()),
    })
}

pub async fn execute_derived_http_request(
    client: &reqwest::Client,
    conn: &ConnectionConfig,
    parameters_schema: &Value,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    collector: &ToolCallCollector,
) -> ToolExecOutcome {
    if let Err(err) = validate_tool_args(parameters_schema, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    let method_str = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let query = args.get("query").and_then(|v| v.as_object());
    let headers = args.get("headers").and_then(|v| v.as_object());
    let body = args.get("body");

    let raw = match execute_http_raw(
        client, conn, method_str, path, query, headers, body, resolver, redactor,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    if !(200..300).contains(&raw.status) {
        return ToolExecOutcome::Error(format!(
            "ERROR (HTTP {}): {}",
            raw.status,
            raw.redacted_text.trim()
        ));
    }

    let source_id = collector.emit_source(SourceRecord {
        kind: "http".to_string(),
        connection: Some(conn.name.clone()),
        method: Some(raw.method),
        url: Some(raw.redacted_url),
        status: Some(raw.status),
        ..Default::default()
    });
    let parsed_body = raw
        .parsed_json
        .unwrap_or(Value::String(raw.redacted_text));

    let payload = json!({
        "status": raw.status,
        "headers": raw.headers,
        "body": parsed_body,
        "source_id": source_id,
    });
    match serde_json::to_string(&payload) {
        Ok(s) => ToolExecOutcome::Success(s),
        Err(e) => ToolExecOutcome::Error(format!("failed to serialize http response: {e}")),
    }
}

pub async fn test_http_connection(
    client: &reqwest::Client,
    conn: &ConnectionConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let raw_base = conn
        .base_url
        .as_deref()
        .ok_or_else(|| "http connection missing base_url".to_string())?;
    let base_url = resolve_connection_secret_str(raw_base, resolver, redactor)?;
    let url = Url::parse(&base_url).map_err(|e| format!("invalid base_url: {e}"))?;
    let headers = merge_headers(conn, &[], resolver, redactor)?;
    let method = if conn
        .effective_allowed_methods()
        .iter()
        .any(|m| m == "HEAD")
    {
        Method::HEAD
    } else {
        Method::GET
    };
    let mut req = client
        .request(method, url)
        .timeout(Duration::from_millis(conn.effective_timeout_ms().max(100)));
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("http connection test failed: {e}"))?;
    Ok(json!({
        "ok": resp.status().as_u16() < 500,
        "kind": "http",
        "status": resp.status().as_u16(),
        "message": format!("HTTP {}", resp.status().as_u16())
    }))
}
