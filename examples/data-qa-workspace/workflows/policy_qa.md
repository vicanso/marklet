---
name: policy_qa
description: Answer customer refund, shipping, and warranty policy questions using docs.search with mandatory [S<n>] citations and empty-hit fallback.
model: mock-smart
max_tool_steps: 4
allowed_actors:
  - "group:support_team"
  - "group:data_team"
  - "group:ops_webhooks"
  - "user:local"
  - "system:schedule"
input_schema:
  type: object
  properties:
    question:
      type: string
      title: Question
      default: "退款几天到账？"
      description: "Policy or SLA question to answer from Chinese FAQ documents"
  required: ["question"]
steps:
  - id: search_docs
    type: tool
    tool: docs.search
    args:
      query: "{{input.question}}"
      top_k: 4

  - id: check_empty
    type: branch
    on: "{{steps.search_docs.meta.empty}}"
    cases:
      "true": empty_fallback
      "false": answer
      default: answer

  - id: answer
    type: llm
    citations: required
    retry:
      max_attempts: 2
      backoff: "0s"
    on_error: empty_fallback
    terminal: true

  - id: empty_fallback
    type: llm
    terminal: true
---

## answer
你是一名严谨的售后政策答疑专员。请严格根据下方知识库检索片段回答用户问题，并在每条结论末尾附上来源标记（例如 `[S1]`、`[S2]`）。
当前调用者：`{{run.actor.id}}`。

用户问题：{{input.question}}

知识库检索结果：
{{steps.search_docs.output}}

## empty_fallback
知识库 `docs` 中未检索到与 `{{input.question}}` 相关的条款记录（`meta.empty = true`）。
请如实告知用户暂无匹配政策依据，建议其确认关键词（如“退款时效”“运费标准”“质保周期”）或转人工客服进一步核实，切勿编造任何政策数字。
