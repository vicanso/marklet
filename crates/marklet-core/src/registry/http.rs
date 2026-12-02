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

    let mut req = client
        .request(method, &url)
        .timeout(Duration::from_millis(config.timeout_ms.max(100)));

    for (k, v) in &config.headers {
        let rendered = match render_http_string_template(v, args, resolver, redactor) {
            Ok(val) => val,
            Err(e) => return ToolExecOutcome::Error(e),
        };
        req = req.header(k.as_str(), rendered);
    }

    if let Some(body_tpl) = &config.body {
        let rendered_body = match render_json_template(body_tpl, args, resolver, redactor) {
            Ok(b) => b,
            Err(e) => return ToolExecOutcome::Error(e),
        };
        req = req.json(&rendered_body);
    }

    match req.send().await {
        Err(err) => ToolExecOutcome::Error(format!("HTTP request failed: {err}")),
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let redacted = redactor.redact_str(text.trim());
            if status.is_success() {
                ToolExecOutcome::Success(truncate_chars(&redacted, config.max_output_chars))
            } else {
                ToolExecOutcome::Error(truncate_chars(
                    &format!("ERROR (HTTP {}): {redacted}", status.as_u16()),
                    config.max_output_chars,
                ))
            }
        }
    }
}

/// Resolve static `${SECRET}` placeholders authored in tool config before runtime `{{param}}` substitution,
/// so user/LLM payloads containing `${var}` (e.g. code snippets) pass through verbatim without triggering MissingSecret.
fn render_http_string_template(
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

fn render_json_template(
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
}
