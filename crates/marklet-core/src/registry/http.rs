use std::time::Duration;

use reqwest::Method;
use serde_json::Value;

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::ToolConfig;

use super::bash::{
    render_tool_param_template, truncate_chars, validate_tool_args, ToolExecOutcome,
};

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
        let mut req = client
            .request(method.clone(), target_url)
            .timeout(Duration::from_millis(config.timeout_ms.max(100)));

        for (k, v) in &rendered_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(body) = &rendered_body {
            req = req.json(body);
        }

        match req.send().await {
            Err(err) => return ToolExecOutcome::Error(format!("HTTP request failed: {err}")),
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                let redacted = redactor.redact_str(text.trim());
                if !status.is_success() {
                    return ToolExecOutcome::Error(truncate_chars(
                        &format!("ERROR (HTTP {}): {redacted}", status.as_u16()),
                        config.max_output_chars,
                    ));
                }
                responses.push(redacted);
            }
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
            connection: None,
            connections: Vec::new(),
            query: None,
            timeout_ms: 5000,
            max_output_chars: 4000,
            require_approval: false,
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
}
