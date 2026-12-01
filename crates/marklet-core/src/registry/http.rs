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
    if let Err(err) = validate_tool_args(&config.parameters, args) {
        return ToolExecOutcome::ValidationError(err);
    }

    let raw_url = config.url.as_deref().unwrap_or("").trim();
    if raw_url.is_empty() {
        return ToolExecOutcome::Error(format!("http tool `{}` has empty url", config.name));
    }

    let url = match render_tool_param_template(raw_url, args)
        .and_then(|s| resolver.resolve_template(&s, redactor).map_err(|e| e.to_string()))
    {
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
        let rendered = match render_tool_param_template(v, args)
            .and_then(|s| resolver.resolve_template(&s, redactor).map_err(|e| e.to_string()))
        {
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

fn render_json_template(
    val: &Value,
    args: &Value,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    match val {
        Value::String(s) => {
            let rendered = render_tool_param_template(s, args)?;
            let with_secrets = resolver
                .resolve_template(&rendered, redactor)
                .map_err(|e| e.to_string())?;
            Ok(Value::String(with_secrets))
        }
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
