use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::config::models::ModelConfig;

use super::{
    FunctionCallSpec, LlmCompletionRequest, LlmCompletionResponse, LlmError, LlmProvider,
    TokenUsage, ToolCallRequest,
};

pub struct MockSmartProvider {
    model: ModelConfig,
}

impl MockSmartProvider {
    pub fn new(model: ModelConfig) -> Self {
        Self { model }
    }
}

#[async_trait]
impl LlmProvider for MockSmartProvider {
    async fn test_connection(&self) -> Result<String, LlmError> {
        Ok("Built-in deterministic mock provider ready (zero API key required)".to_string())
    }

    async fn complete(
        &self,
        req: LlmCompletionRequest,
    ) -> Result<LlmCompletionResponse, LlmError> {
        let user_prompt = req
            .messages
            .iter()
            .filter(|m| m.role == "user" || m.role == "system")
            .filter_map(|m| m.content.as_deref())
            .collect::<Vec<_>>()
            .join("\n");

        let prompt_tokens = ((user_prompt.len() / 4) + 24) as u64;

        // 1. Structured output mode (intent analysis / diagnostics)
        if let Some(schema) = &req.output_schema {
            let reply_json = synthesize_structured_json(&user_prompt, schema);
            let completion_tokens = ((reply_json.len() / 4) + 8) as u64;
            stream_chunks(&reply_json, req.stream_tx.as_ref()).await;
            return Ok(LlmCompletionResponse {
                content: reply_json,
                tool_calls: Vec::new(),
                usage: TokenUsage {
                    prompt_tokens,
                    completion_tokens,
                    total_tokens: prompt_tokens + completion_tokens,
                    ..Default::default()
                },
                model_id: self.model.model_id.clone(),
                reasoning_content: None,
            });
        }

        // 2. Tool calling logic based on tool history
        let tool_messages: Vec<&str> = req
            .messages
            .iter()
            .filter(|m| m.role == "tool")
            .filter_map(|m| m.content.as_deref())
            .collect();

        let has_tool = |name: &str| req.tools.iter().any(|t| t.name == name);
        let extract_order_id = || -> String {
            for token in user_prompt.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
                if token.starts_with("ORD-") {
                    return token.to_string();
                }
            }
            "ORD-2026001".to_string()
        };
        let extract_service = || -> String {
            if user_prompt.contains("checkout-api") {
                "checkout-api".to_string()
            } else {
                "api-gateway".to_string()
            }
        };

        if !req.tools.is_empty() {
            if tool_messages.is_empty() {
                if has_tool("crm.get_refund_policy") {
                    let order_id = extract_order_id();
                    return Ok(tool_call_resp(
                        &self.model.model_id,
                        prompt_tokens,
                        "call_policy_1",
                        "crm.get_refund_policy",
                        json!({ "order_id": order_id }),
                    ));
                }
                if has_tool("crm.track_shipment") {
                    let order_id = extract_order_id();
                    return Ok(tool_call_resp(
                        &self.model.model_id,
                        prompt_tokens,
                        "call_track_1",
                        "crm.track_shipment",
                        json!({ "order_id": order_id }),
                    ));
                }
                if has_tool("crm.restart_service") {
                    let service = extract_service();
                    return Ok(tool_call_resp(
                        &self.model.model_id,
                        prompt_tokens,
                        "call_restart_1",
                        "crm.restart_service",
                        json!({ "service": service, "reason": "CPU/P99 latency threshold exceeded" }),
                    ));
                }
                let first_tool = &req.tools[0];
                return Ok(tool_call_resp(
                    &self.model.model_id,
                    prompt_tokens,
                    "call_generic_1",
                    &first_tool.name,
                    json!({}),
                ));
            } else if tool_messages.len() == 1
                && has_tool("crm.issue_refund")
                && (user_prompt.contains("退款")
                    || user_prompt.contains("退货")
                    || user_prompt.to_lowercase().contains("refund"))
            {
                let order_id = extract_order_id();
                return Ok(tool_call_resp(
                    &self.model.model_id,
                    prompt_tokens,
                    "call_refund_2",
                    "crm.issue_refund",
                    json!({
                        "order_id": order_id,
                        "amount_cents": 29900,
                        "reason": "商品存在质量/按键异响问题，符合 7 天质保退货规则"
                    }),
                ));
            }
        }

        // 3. Final Markdown response synthesizing tool outputs
        let final_text = synthesize_final_reply(&user_prompt, &tool_messages);
        stream_chunks(&final_text, req.stream_tx.as_ref()).await;
        let completion_tokens = ((final_text.len() / 4) + 16) as u64;

        Ok(LlmCompletionResponse {
            content: final_text,
            tool_calls: Vec::new(),
            usage: TokenUsage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens + completion_tokens,
                ..Default::default()
            },
            model_id: self.model.model_id.clone(),
            reasoning_content: None,
        })
    }
}

fn tool_call_resp(
    model_id: &str,
    prompt_tokens: u64,
    id: &str,
    name: &str,
    args: Value,
) -> LlmCompletionResponse {
    let args_str = args.to_string();
    let completion_tokens = ((args_str.len() / 4) + 12) as u64;
    LlmCompletionResponse {
        content: String::new(),
        tool_calls: vec![ToolCallRequest {
            id: id.to_string(),
            call_type: "function".to_string(),
            function: FunctionCallSpec {
                name: name.to_string(),
                arguments: args_str,
            },
        }],
        usage: TokenUsage {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            ..Default::default()
        },
        model_id: model_id.to_string(),
        reasoning_content: None,
    }
}

async fn stream_chunks(text: &str, stream_tx: Option<&tokio::sync::mpsc::UnboundedSender<String>>) {
    let Some(tx) = stream_tx else {
        return;
    };
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(16) {
        let piece: String = chunk.iter().collect();
        if tx.send(piece).is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}

fn synthesize_structured_json(prompt: &str, schema: &Value) -> String {
    let lower = prompt.to_ascii_lowercase();
    if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
        if props.contains_key("intent") {
            let intent = if prompt.contains("退款")
                || prompt.contains("退货")
                || prompt.contains("异响")
                || lower.contains("refund")
            {
                "refund"
            } else if prompt.contains("物流")
                || prompt.contains("快递")
                || prompt.contains("发货")
                || prompt.contains("到哪")
                || lower.contains("logistics")
                || lower.contains("track")
            {
                "logistics"
            } else {
                "other"
            };
            return json!({
                "intent": intent,
                "confidence": 0.96,
                "reason": format!("Classified from user query and fetched order payload as `{intent}`")
            })
            .to_string();
        }
        if props.contains_key("severity") {
            let severity = if lower.contains("degraded")
                || prompt.contains("飙升")
                || lower.contains("94.2")
                || lower.contains("critical")
            {
                "critical"
            } else {
                "healthy"
            };
            return json!({
                "severity": severity,
                "summary": format!("Service telemetry evaluated as `{severity}`")
            })
            .to_string();
        }

        // Generic JSON schema synthesizer
        let mut obj = serde_json::Map::new();
        for (k, prop) in props {
            if let Some(first_enum) = prop
                .get("enum")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
            {
                obj.insert(k.clone(), first_enum.clone());
                continue;
            }
            match prop.get("type").and_then(|v| v.as_str()).unwrap_or("string") {
                "number" | "integer" => {
                    obj.insert(k.clone(), json!(1));
                }
                "boolean" => {
                    obj.insert(k.clone(), json!(true));
                }
                "array" => {
                    obj.insert(k.clone(), json!([]));
                }
                "object" => {
                    obj.insert(k.clone(), json!({}));
                }
                _ => {
                    obj.insert(k.clone(), json!("ok"));
                }
            }
        }
        return Value::Object(obj).to_string();
    }
    "{}".to_string()
}

fn synthesize_final_reply(prompt: &str, tool_messages: &[&str]) -> String {
    let denied = tool_messages
        .iter()
        .find(|m| m.contains("APPROVAL_DENIED"));
    if let Some(denial) = denied {
        return format!(
            "### 操作未获批准\n\n本次高危工具调用已被人工审核拦截：\n> {denial}\n\n当前未产生任何资金或服务变更，如需继续处理请调整参数或联系值班人员复核。"
        );
    }

    if tool_messages.iter().any(|m| m.contains("\"status\":\"refunded\"")) {
        return format!(
            "### 售后退款已受理\n\n已核验订单退款政策并通过人工审批完成退款提交：\n\n{}\n\n款项预计 **1-3 个工作日** 原路退回，请注意查收。",
            tool_messages
                .iter()
                .map(|m| format!("- `{m}`"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    if tool_messages.iter().any(|m| m.contains("checkpoints") || m.contains("tracking_no")) {
        return format!(
            "### 物流轨迹更新\n\n已为您查询到最新配送进度：\n\n{}\n\n如有改派或异常需要人工跟进，请随时告知。",
            tool_messages
                .iter()
                .map(|m| format!("- `{m}`"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    if tool_messages.iter().any(|m| m.contains("\"status\":\"restarted\"")) {
        return format!(
            "### 运维自愈已完成\n\n服务滚动重启已通过人工确认并执行成功：\n\n{}\n\n建议继续观察未来 5 分钟的 P99 延迟与错误率变化。",
            tool_messages
                .iter()
                .map(|m| format!("- `{m}`"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    if !tool_messages.is_empty() {
        return format!(
            "### 执行结果摘要\n\n已结合前置数据与工具调用完成处理：\n\n{}",
            tool_messages
                .iter()
                .map(|m| format!("- `{m}`"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    if prompt.contains("正常范围内") || prompt.contains("healthy") {
        return "### 服务健康检查确认\n\n当前核心指标（CPU、内存、P99 延迟与错误率）均处于正常基线范围内，无需执行重启或扩缩容操作。".to_string();
    }

    "### 处理完成\n\n已根据当前上下文信息为您完成核验与答复。如需执行进一步操作，请补充具体订单号或参数信息。".to_string()
}
