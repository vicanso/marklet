use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Built-in stdio MCP Demo Server exposing CRM & Ops tools (`marklet mcp-demo`).
pub async fn run_demo_mcp_stdio_server() -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_demo_mcp_io(stdin, stdout).await
}

/// Serves the built-in CRM & Ops demo MCP JSON-RPC protocol over arbitrary async streams.
pub async fn serve_demo_mcp_io<R, W>(reader: R, writer: W) -> Result<(), String>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    serve_demo_mcp_io_boxed(Box::new(reader), Box::new(writer)).await
}

#[inline(never)]
fn serve_demo_mcp_io_boxed<'a>(
    reader: Box<dyn AsyncRead + Unpin + Send + 'a>,
    writer: Box<dyn AsyncWrite + Unpin + Send + 'a>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(serve_demo_mcp_io_inner(reader, writer))
}

async fn serve_demo_mcp_io_inner<'a>(
    reader: Box<dyn AsyncRead + Unpin + Send + 'a>,
    mut writer: Box<dyn AsyncWrite + Unpin + Send + 'a>,
) -> Result<(), String> {
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        let response = match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "marklet-crm-demo", "version": env!("CARGO_PKG_VERSION") }
                }
            })),
            "notifications/initialized" => None,
            "ping" => Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "get_refund_policy",
                            "description": "Fetch applicable after-sale refund & warranty policy for an order",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" }
                                },
                                "required": ["order_id"]
                            },
                            "outputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string" },
                                    "eligible": { "type": "boolean" },
                                    "window_days": { "type": "integer" },
                                    "quality_issue_free_return": { "type": "boolean" },
                                    "policy_summary": { "type": "string" }
                                },
                                "required": ["order_id", "eligible", "policy_summary"]
                            }
                        },
                        {
                            "name": "track_shipment",
                            "description": "Retrieve latest carrier tracking checkpoints for an order",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" }
                                },
                                "required": ["order_id"]
                            }
                        },
                        {
                            "name": "issue_refund",
                            "description": "Execute a full or partial refund for an eligible order (requires human approval)",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "order_id": { "type": "string", "description": "Order ID" },
                                    "amount_cents": { "type": "integer", "description": "Refund amount in cents" },
                                    "reason": { "type": "string", "description": "Refund justification" }
                                },
                                "required": ["order_id", "amount_cents", "reason"]
                            }
                        },
                        {
                            "name": "restart_service",
                            "description": "Trigger a rolling restart of a degraded microservice (requires human approval)",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "service": { "type": "string", "description": "Service name" },
                                    "reason": { "type": "string", "description": "Incident reason" }
                                },
                                "required": ["service", "reason"]
                            }
                        }
                    ]
                }
            })),
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let result_text = execute_demo_tool(tool_name, &args);
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": result_text }]
                    }
                }))
            }
            _ => id.map(|req_id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": format!("Method not found: {method}") }
                })
            }),
        };

        if let Some(resp) = response {
            let mut out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
            out.push('\n');
            writer
                .write_all(out.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            writer.flush().await.map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn execute_demo_tool(tool_name: &str, args: &Value) -> String {
    match tool_name {
        "get_refund_policy" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            json!({
                "order_id": order_id,
                "eligible": true,
                "window_days": 7,
                "quality_issue_free_return": true,
                "policy_summary": "收货后 7 天内支持无理由退货；存在硬件质量问题（如按键异响）支持全额退款免运费。"
            })
            .to_string()
        }
        "track_shipment" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            json!({
                "order_id": order_id,
                "carrier": "YTO",
                "tracking_no": "YT992011834",
                "latest_event": "【上海市浦东新区转运中心】已发出，预计明日 18:00 前送达",
                "checkpoints": [
                    "2026-11-30 21:15 已揽收（苏州仓）",
                    "2026-12-01 06:40 到达上海浦东转运中心"
                ]
            })
            .to_string()
        }
        "issue_refund" => {
            let order_id = args.get("order_id").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
            let amount_cents = args.get("amount_cents").and_then(|v| v.as_i64()).unwrap_or(29900);
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("customer request");
            json!({
                "refund_id": format!("RF-{}", order_id),
                "order_id": order_id,
                "amount_cents": amount_cents,
                "reason": reason,
                "status": "refunded",
                "eta": "1-3 个工作日原路退回"
            })
            .to_string()
        }
        "restart_service" => {
            let service = args.get("service").and_then(|v| v.as_str()).unwrap_or("unknown");
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("high latency");
            json!({
                "action_id": "OPS-RESTART-804",
                "service": service,
                "reason": reason,
                "status": "restarted",
                "healthy_pods": "3/3"
            })
            .to_string()
        }
        other => format!("unknown demo tool `{other}`"),
    }
}
