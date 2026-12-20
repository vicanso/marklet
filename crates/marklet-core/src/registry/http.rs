use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::time::Duration;

use reqwest::Method;
use serde_json::Value;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{HttpPaginationStrategy, ToolConfig};

use super::bash::{
    render_tool_param_template, truncate_chars, validate_tool_args, ToolExecOutcome,
};

fn get_json_dot_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in trimmed.split('.') {
        match cur {
            Value::Object(map) => cur = map.get(seg)?,
            Value::Array(arr) => {
                let idx: usize = seg.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn set_json_dot_path(root: &mut Value, path: &str, new_val: Value) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        *root = new_val;
        return;
    }
    let segs: Vec<&str> = trimmed.split('.').collect();
    let mut cur = root;
    for (i, seg) in segs.iter().enumerate() {
        if i + 1 == segs.len() {
            if let Value::Object(map) = cur {
                map.insert((*seg).to_string(), new_val);
            }
            return;
        }
        match cur {
            Value::Object(map) => {
                if !map.contains_key(*seg) {
                    map.insert((*seg).to_string(), Value::Object(serde_json::Map::new()));
                }
                cur = map.get_mut(*seg).expect("inserted");
            }
            _ => return,
        }
    }
}

fn set_url_query_param(url: &mut reqwest::Url, key: &str, value: &str) {
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != key)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut pairs = url.query_pairs_mut();
    pairs.clear();
    for (k, v) in existing {
        pairs.append_pair(&k, &v);
    }
    pairs.append_pair(key, value);
}

pub(crate) fn parse_next_link_header(headers: &BTreeMap<String, String>) -> Option<String> {
    let link_val = headers.get("link")?.trim();
    let mut rest = link_val;
    while let Some(lt) = rest.find('<') {
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            break;
        };
        let href = after_lt[..gt].trim();
        let after_gt = &after_lt[gt + 1..];
        // Scan params until next top-level `,` outside quotes
        let mut in_quotes = false;
        let mut end_idx = after_gt.len();
        for (idx, ch) in after_gt.char_indices() {
            if ch == '"' {
                in_quotes = !in_quotes;
            } else if ch == ',' && !in_quotes {
                end_idx = idx;
                break;
            }
        }
        let params_str = &after_gt[..end_idx];
        for param in params_str.split(';') {
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("rel")
            {
                let unquoted = v.trim().trim_matches('"');
                if unquoted
                    .split_whitespace()
                    .any(|tok| tok.eq_ignore_ascii_case("next"))
                {
                    if !href.is_empty() {
                        return Some(href.to_string());
                    }
                }
            }
        }
        if end_idx >= after_gt.len() {
            break;
        }
        rest = &after_gt[end_idx + 1..];
    }
    None
}

pub(crate) async fn execute_http_paginated_or_polled<F, Fut>(
    config: &ToolConfig,
    initial_url: reqwest::Url,
    mut send_fn: F,
) -> Result<String, String>
where
    F: FnMut(reqwest::Url) -> Fut,
    Fut: Future<Output = Result<(BTreeMap<String, String>, String), String>>,
{
    if let Some(poll) = &config.poll {
        for attempt in 1..=poll.max_attempts {
            let (_hdrs, body_text) = send_fn(initial_url.clone()).await?;
            let parsed = serde_json::from_str::<Value>(&body_text).ok();
            let val_opt = parsed
                .as_ref()
                .and_then(|v| get_json_dot_path(v, &poll.until_path));
            if let Some(val) = val_opt {
                if poll.fail_in_values.iter().any(|f| f == val) {
                    return Err(format!(
                        "http_poll_failed: `{}` reached terminal failure value {}",
                        poll.until_path, val
                    ));
                }
                let matched = poll.equals.as_ref().is_some_and(|eq| eq == val)
                    || poll.in_values.iter().any(|iv| iv == val);
                if matched {
                    return Ok(body_text);
                }
            }
            if attempt < poll.max_attempts {
                tokio::time::sleep(Duration::from_millis(poll.interval_ms)).await;
            }
        }
        return Err(format!(
            "http_poll_timeout: `{}` did not match target condition after {} attempts",
            poll.until_path, poll.max_attempts
        ));
    }

    let Some(pag) = &config.pagination else {
        let (_hdrs, body_text) = send_fn(initial_url).await?;
        return Ok(body_text);
    };

    let page_param = pag
        .page_param
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("page");
    let offset_param = pag
        .offset_param
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("offset");
    let limit_param = pag
        .limit_param
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("limit");
    let cursor_param = pag
        .cursor_param
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cursor");
    let items_path = pag
        .items_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut page_num = pag.start_page.unwrap_or(1);
    let limit_val = pag.limit.unwrap_or(100);
    let mut offset_val = 0usize;
    let mut last_cursor: Option<String> = None;

    let mut current_url = initial_url;
    match pag.strategy {
        HttpPaginationStrategy::Page => {
            set_url_query_param(&mut current_url, page_param, &page_num.to_string());
            if let Some(pp) = pag.per_page {
                let pp_param = pag
                    .per_page_param
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("per_page");
                set_url_query_param(&mut current_url, pp_param, &pp.to_string());
            }
        }
        HttpPaginationStrategy::Offset => {
            set_url_query_param(&mut current_url, offset_param, "0");
            set_url_query_param(&mut current_url, limit_param, &limit_val.to_string());
        }
        HttpPaginationStrategy::Cursor => {
            if let Some(pp) = pag.per_page {
                let pp_param = pag
                    .per_page_param
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("per_page");
                set_url_query_param(&mut current_url, pp_param, &pp.to_string());
            }
        }
        HttpPaginationStrategy::NextUrl => {}
    }

    let mut first_root: Option<Value> = None;
    let mut all_items: Vec<Value> = Vec::new();
    let mut seen_urls = HashSet::new();

    for page_idx in 0..pag.max_pages {
        if !seen_urls.insert(current_url.as_str().to_string()) {
            break;
        }
        let (headers, body_text) = send_fn(current_url.clone()).await?;
        let page_json: Value = serde_json::from_str(&body_text).map_err(|e| {
            format!(
                "http_pagination_error: expected JSON response from `{}`: {e}",
                config.name
            )
        })?;
        let page_items = match items_path {
            Some(path) => match get_json_dot_path(&page_json, path) {
                Some(Value::Array(arr)) => arr.clone(),
                Some(Value::Null) | None if page_idx > 0 => Vec::new(),
                _ => {
                    return Err(format!(
                        "http_pagination_error: `items_path` `{path}` is not a JSON array in response from `{}`",
                        config.name
                    ));
                }
            },
            None => match page_json.as_array() {
                Some(arr) => arr.clone(),
                None => {
                    return Err(format!(
                        "http_pagination_error: expected top-level JSON array from `{}` (or set pagination.items_path)",
                        config.name
                    ));
                }
            },
        };
        if first_root.is_none() {
            first_root = Some(page_json.clone());
        }
        let page_len = page_items.len();
        all_items.extend(page_items);
        if page_len == 0 {
            break;
        }
        if pag.strategy == HttpPaginationStrategy::Page
            && pag.per_page.is_some_and(|pp| page_len < pp)
        {
            break;
        }
        if pag.strategy == HttpPaginationStrategy::Offset && page_len < limit_val {
            break;
        }
        if page_idx + 1 >= pag.max_pages {
            break;
        }

        match pag.strategy {
            HttpPaginationStrategy::Page => {
                page_num += 1;
                set_url_query_param(&mut current_url, page_param, &page_num.to_string());
            }
            HttpPaginationStrategy::Offset => {
                offset_val += limit_val;
                set_url_query_param(&mut current_url, offset_param, &offset_val.to_string());
            }
            HttpPaginationStrategy::Cursor => {
                let next_c_path = pag
                    .next_cursor_path
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("");
                let next_cursor_opt = get_json_dot_path(&page_json, next_c_path).and_then(|v| match v {
                    Value::Null => None,
                    Value::String(s) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_string())
                    }
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
                let Some(next_cursor) = next_cursor_opt else {
                    break;
                };
                if last_cursor.as_deref() == Some(next_cursor.as_str()) {
                    break;
                }
                last_cursor = Some(next_cursor.clone());
                set_url_query_param(&mut current_url, cursor_param, &next_cursor);
            }
            HttpPaginationStrategy::NextUrl => {
                let next_href = if let Some(path) = pag
                    .next_url_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    get_json_dot_path(&page_json, path)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                } else {
                    parse_next_link_header(&headers)
                };
                let Some(href) = next_href else {
                    break;
                };
                current_url = current_url.join(&href).map_err(|e| {
                    format!("http_pagination_error: invalid next_url `{href}`: {e}")
                })?;
            }
        }
    }

    let Some(mut root) = first_root else {
        return Ok("[]".to_string());
    };
    if let Some(path) = items_path {
        set_json_dot_path(&mut root, path, Value::Array(all_items));
        Ok(serde_json::to_string(&root).unwrap_or_else(|_| root.to_string()))
    } else {
        let merged = Value::Array(all_items);
        Ok(serde_json::to_string(&merged).unwrap_or_else(|_| merged.to_string()))
    }
}

pub async fn execute_http_tool(
    client: &reqwest::Client,
    config: &ToolConfig,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    crate::ensure_tls_provider();
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return ToolExecOutcome::ValidationError(err);
    }

    let raw_url = config.url.as_deref().unwrap_or("").trim();
    if raw_url.is_empty() {
        return ToolExecOutcome::Error(format!("http tool `{}` has empty url", config.name));
    }

    let url = match render_http_string_template(raw_url, args, resolver, redactor) {
        Ok(u) => u,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    let method_str = config.method.as_deref().unwrap_or("GET").to_uppercase();
    let method = match Method::from_bytes(method_str.as_bytes()) {
        Ok(m) => m,
        Err(e) => return ToolExecOutcome::Error(format!("invalid HTTP method `{method_str}`: {e}")),
    };

    let mut rendered_headers = Vec::with_capacity(config.headers.len());
    for (k, v) in &config.headers {
        let rendered = match render_http_string_template(v, args, resolver, redactor) {
            Ok(val) => val,
            Err(e) => return ToolExecOutcome::Error(e),
        };
        rendered_headers.push((k.clone(), rendered));
    }

    let rendered_body = if let Some(body_tpl) = &config.body {
        match render_json_template(body_tpl, args, resolver, redactor) {
            Ok(b) => Some(b),
            Err(e) => return ToolExecOutcome::Error(e),
        }
    } else {
        None
    };

    let target_urls = split_http_target_urls(&url);
    let mut responses = Vec::with_capacity(target_urls.len());
    for target_url in target_urls {
        let parsed_url = match reqwest::Url::parse(target_url) {
            Ok(u) => u,
            Err(e) => return ToolExecOutcome::Error(format!("invalid URL `{target_url}`: {e}")),
        };
        let rendered_headers_ref = &rendered_headers;
        let rendered_body_ref = &rendered_body;
        let method_ref = &method;
        let timeout_ms = config.timeout_ms.max(100);
        let max_output_chars = config.max_output_chars;
        let page_res = execute_http_paginated_or_polled(config, parsed_url, |page_url| async move {
            let mut req = client
                .request(method_ref.clone(), page_url)
                .timeout(Duration::from_millis(timeout_ms));
            for (k, v) in rendered_headers_ref {
                req = req.header(k.as_str(), v.as_str());
            }
            if let Some(body) = rendered_body_ref {
                req = req.json(body);
            }
            let resp = req
                .send()
                .await
                .map_err(|err| format!("HTTP request failed: {err}"))?;
            let status = resp.status();
            let mut resp_headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                if let Ok(vs) = v.to_str() {
                    resp_headers.insert(k.as_str().to_ascii_lowercase(), vs.to_string());
                }
            }
            let text = resp.text().await.unwrap_or_default();
            let redacted = redactor.redact_str(text.trim());
            if !status.is_success() {
                return Err(truncate_chars(
                    &format!("ERROR (HTTP {}): {redacted}", status.as_u16()),
                    max_output_chars,
                ));
            }
            Ok((resp_headers, redacted))
        })
        .await;
        match page_res {
            Ok(body) => responses.push(body),
            Err(err) => return ToolExecOutcome::Error(err),
        }
    }

    ToolExecOutcome::Success(truncate_chars(&responses.join("\n"), config.max_output_chars))
}

/// Split comma-separated HTTP/HTTPS URLs when every non-empty segment is itself an `http(s)://` URL,
/// preserving commas inside single URL query parameters.
fn split_http_target_urls(rendered_url: &str) -> Vec<&str> {
    let trimmed = rendered_url.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() > 1
        && parts
            .iter()
            .all(|u| u.starts_with("http://") || u.starts_with("https://"))
    {
        let mut deduped = Vec::with_capacity(parts.len());
        for part in parts {
            if !deduped.contains(&part) {
                deduped.push(part);
            }
        }
        deduped
    } else {
        vec![trimmed]
    }
}

/// Resolve static `${SECRET}` placeholders authored in tool config before runtime `{{param}}` substitution,
/// so user/LLM payloads containing `${var}` (e.g. code snippets) pass through verbatim without triggering MissingSecret.
pub(crate) fn render_http_string_template(
    template: &str,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<String, String> {
    let with_secrets = resolver
        .resolve_template(template, redactor)
        .map_err(|e| e.to_string())?;
    render_tool_param_template(&with_secrets, args)
}

pub(crate) fn render_json_template(
    val: &Value,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    match val {
        Value::String(s) => Ok(Value::String(render_http_string_template(
            s, args, resolver, redactor,
        )?)),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(render_json_template(item, args, resolver, redactor)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_json_template(v, args, resolver, redactor)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(val.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn renders_wecom_markdown_v2_payload_and_preserves_code_dollar_vars() {
        let dir = TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();

        let body_tpl = json!({
            "msgtype": "markdown_v2",
            "markdown_v2": {
                "content": "{{content}}"
            }
        });
        let md = "# 一、标题\n> 引用\n```ts\nconst url = `${endpoint}/send`;\n```\n| 姓名 | 状态 |\n| :--- | :--- |\n| 张三 | OK |";
        let args = json!({
            "webhook_url": "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=demo",
            "content": md
        });

        let rendered = render_json_template(&body_tpl, &args, &resolver, &redactor).unwrap();
        assert_eq!(
            rendered,
            json!({
                "msgtype": "markdown_v2",
                "markdown_v2": {
                    "content": md
                }
            })
        );
    }

    #[test]
    fn splits_comma_separated_urls_without_breaking_query_commas() {
        assert_eq!(
            split_http_target_urls(
                "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=a, https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=b , https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=a"
            ),
            vec![
                "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=a",
                "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=b",
            ]
        );
        assert_eq!(
            split_http_target_urls("https://example.com/api?fields=a,b,c"),
            vec!["https://example.com/api?fields=a,b,c"]
        );
    }

    #[tokio::test]
    async fn executes_multiple_comma_separated_webhook_urls_sequentially() {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_srv = captured.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let captured_conn = captured_srv.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(2048);
                    let mut tmp = [0u8; 512];
                    let header_end;
                    loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                    }
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let content_len: usize = head
                        .lines()
                        .skip(1)
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body_val: Value = serde_json::from_slice(
                        &buf[header_end..header_end + content_len],
                    )
                    .unwrap_or(Value::Null);
                    captured_conn.lock().unwrap().push((path.clone(), body_val));
                    let resp_body = format!(r#"{{"errcode":0,"path":"{path}"}}"#);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = TempDir::new().unwrap();
        let cfg = ToolConfig {
            name: "wecom_notify".to_string(),
            display_name: None,
            tool_type: crate::config::tools::ToolType::Http,
            description: "multi notify".to_string(),
            command: None,
            args: Vec::new(),
            requires_bins: Vec::new(),
            cwd: None,
            runtime: None,
            script: None,
            code: None,
            env: BTreeMap::new(),
            allowed_hosts: Vec::new(),
            url: Some("{{webhook_url}}".to_string()),
            method: Some("POST".to_string()),
            headers: BTreeMap::from([("Content-Type".to_string(), "application/json".to_string())]),
            body: Some(json!({
                "msgtype": "markdown_v2",
                "markdown_v2": { "content": "{{content}}" }
            })),
            pagination: None,
            poll: None,
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms: 5000,
            max_output_chars: 4000,
            require_approval: false,
            side_effect: false,
            approval_timeout: None,
            parameters: None,
            output_schema: None,
            source_file: None,
        };
        let args = json!({
            "webhook_url": format!("http://127.0.0.1:{port}/hook1, http://127.0.0.1:{port}/hook2"),
            "content": "hello teams"
        });
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        crate::ensure_tls_provider();
        let client = reqwest::Client::new();
        let outcome = execute_http_tool(&client, &cfg, &args, &resolver, &redactor).await;
        srv.abort();

        assert!(outcome.is_ok(), "{outcome:?}");
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert_eq!(reqs[0].0, "/hook1");
        assert_eq!(reqs[1].0, "/hook2");
        assert_eq!(reqs[0].1["markdown_v2"]["content"], "hello teams");
        assert_eq!(reqs[1].1["markdown_v2"]["content"], "hello teams");
    }

    #[tokio::test]
    async fn http_tool_supports_cursor_next_url_pagination_and_polling() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let poll_hits = Arc::new(AtomicUsize::new(0));
        let poll_hits_srv = poll_hits.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let poll_c = poll_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let target = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (extra_hdr, body) = if target.starts_with("/cursor") {
                        if target.contains("cursor=c2") {
                            ("", r#"{"data":{"items":[{"id":3},{"id":4}],"next":null}}"#.to_string())
                        } else {
                            ("", r#"{"data":{"items":[{"id":1},{"id":2}],"next":"c2"}}"#.to_string())
                        }
                    } else if target.starts_with("/issues") {
                        if target.contains("page=2") {
                            ("", r#"[{"id":"i3"}]"#.to_string())
                        } else {
                            (
                                "__LINK_NEXT__",
                                r#"[{"id":"i1"},{"id":"i2"}]"#.to_string(),
                            )
                        }
                    } else if target.starts_with("/job/ok") {
                        let c = poll_c.fetch_add(1, Ordering::SeqCst) + 1;
                        if c < 3 {
                            ("", r#"{"status":"pending"}"#.to_string())
                        } else {
                            ("", r#"{"status":"completed","result":"ready"}"#.to_string())
                        }
                    } else if target.starts_with("/job/fail") {
                        ("", r#"{"status":"failed"}"#.to_string())
                    } else {
                        ("", r#"{}"#.to_string())
                    };

                    let link_line = if extra_hdr == "__LINK_NEXT__" {
                        format!(
                            "Link: <http://127.0.0.1:{port}/issues?page=2>; rel=\"next\", <http://127.0.0.1:{port}/issues?page=2>; rel=\"last\"\r\n"
                        )
                    } else {
                        String::new()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{link_line}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        crate::ensure_tls_provider();
        let client = reqwest::Client::new();

        // 1. Cursor pagination
        let cursor_tools = crate::config::tools::parse_tools_yaml(
            &format!(
                r#"tools:
  - name: list_cursor
    type: http
    description: cursor paginated
    url: "http://127.0.0.1:{port}/cursor"
    pagination:
      strategy: cursor
      items_path: data.items
      cursor_param: cursor
      next_cursor_path: data.next
      max_pages: 5
"#
            ),
            "config/tools.yaml",
        )
        .unwrap();
        let c_out = execute_http_tool(&client, &cursor_tools.tools[0], &json!({}), &resolver, &redactor).await;
        assert!(c_out.is_ok(), "{c_out:?}");
        let c_val: Value = serde_json::from_str(&c_out.into_tool_content()).unwrap();
        assert_eq!(c_val["data"]["items"].as_array().unwrap().len(), 4);

        // 2. GitHub-style Link rel="next" array pagination
        let link_tools = crate::config::tools::parse_tools_yaml(
            &format!(
                r#"tools:
  - name: list_issues
    type: http
    description: link paginated
    url: "http://127.0.0.1:{port}/issues"
    pagination:
      strategy: next_url
      max_pages: 5
"#
            ),
            "config/tools.yaml",
        )
        .unwrap();
        let l_out = execute_http_tool(&client, &link_tools.tools[0], &json!({}), &resolver, &redactor).await;
        assert!(l_out.is_ok(), "{l_out:?}");
        let l_val: Value = serde_json::from_str(&l_out.into_tool_content()).unwrap();
        assert_eq!(l_val, json!([{"id": "i1"}, {"id": "i2"}, {"id": "i3"}]));

        // 3. Poll until completed
        let poll_tools = crate::config::tools::parse_tools_yaml(
            &format!(
                r#"tools:
  - name: wait_job
    type: http
    description: poll async job
    url: "http://127.0.0.1:{port}/job/{{{{kind}}}}"
    poll:
      until_path: status
      equals: completed
      fail_in_values: ["failed"]
      interval_ms: 50
      max_attempts: 5
"#
            ),
            "config/tools.yaml",
        )
        .unwrap();
        let p_ok = execute_http_tool(&client, &poll_tools.tools[0], &json!({"kind":"ok"}), &resolver, &redactor).await;
        assert!(p_ok.is_ok(), "{p_ok:?}");
        let p_val: Value = serde_json::from_str(&p_ok.into_tool_content()).unwrap();
        assert_eq!(p_val["result"], "ready");
        assert_eq!(poll_hits.load(Ordering::SeqCst), 3);

        // 4. Poll fast failure
        let p_fail = execute_http_tool(&client, &poll_tools.tools[0], &json!({"kind":"fail"}), &resolver, &redactor).await;
        assert!(!p_fail.is_ok(), "{p_fail:?}");
        assert!(p_fail.into_tool_content().contains("http_poll_failed"));

        srv.abort();
    }
}
