---
name: after_sale_qa
description: 售后问题短上下文查询、意图路由与受控退款审批演示工作流
model: mock-smart
max_tool_steps: 4
input_schema:
  type: object
  properties:
    order_id:
      type: string
      title: 订单号
      default: ORD-2026001
      description: 用户订单编号（如 ORD-2026001 / ORD-2026002）
    question:
      type: string
      title: 用户提问
      default: 我收到的键盘有按键异响，想申请全额退款
      description: 用户当前的咨询或诉求描述
  required: ["order_id", "question"]
steps:
  - id: fetch_data
    type: tool
    tool: query_order_db
    args:
      order_id: "{{input.order_id}}"

  - id: analyze_intent
    type: llm
    model: mock-smart
    output_schema:
      type: object
      properties:
        intent:
          type: string
          enum: ["refund", "logistics", "other"]
        confidence:
          type: number
        reason:
          type: string
      required: ["intent", "confidence", "reason"]
      additionalProperties: false

  - id: route
    type: branch
    on: "{{steps.analyze_intent.output.intent}}"
    cases:
      refund: handle_refund
      logistics: handle_logistics
      default: handle_other

  - id: handle_refund
    type: llm
    terminal: true
    tools: ["crm.get_refund_policy", "crm.issue_refund"]

  - id: handle_logistics
    type: llm
    terminal: true
    tools: ["crm.track_shipment"]

  - id: handle_other
    type: llm
    terminal: true
---

## analyze_intent
你是售后意图分类器。请结合用户的提问与订单原始数据判断意图，严格按照 JSON Schema 返回结果。
- 用户提问：{{input.question}}
- 订单数据：{{steps.fetch_data.output}}

## handle_refund
你是售后客服专员。请先调用 `crm.get_refund_policy` 查询该订单适用的退款规则；如果用户明确要求退款且订单符合规则，可调用 `crm.issue_refund` 发起退款（该工具会挂起等待人工审批），然后结合结果用简洁清晰的 Markdown 回复用户。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}

## handle_logistics
你是物流查询助手。请调用 `crm.track_shipment` 获取最新物流轨迹，并用简洁的 Markdown 告知用户当前状态和预计送达情况。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}

## handle_other
请根据以下订单数据直接解答用户问题；若现有数据不足以回答，请明确告知用户需要补充哪些信息。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}
