---
name: refund_qa
description: Query order and refund data safely via ad-hoc SQL and route empty results to a clear fallback response.
model: mock-smart
max_tool_steps: 4
conversation:
  max_turns: 10
  ttl: "24h"
  max_chars: 8000
allowed_actors:
  - "group:support_team"
  - "group:data_team"
  - "group:ops_webhooks"
  - "system:schedule"
input_schema:
  type: object
  properties:
    question:
      type: string
      title: Question
      default: "List pending refund requests with customer tier and order totals."
      description: "Data QA question to answer using safe read-only SQL queries"
    order_id:
      type: string
      title: Order ID (optional)
      default: ""
      description: "Optional specific order ID filter (e.g. ORD-2026001 or ORD-MISSING)"
  required: ["question"]
triggers:
  - id: zendesk_hook
    type: webhook
    secret: "env:DATA_QA_WEBHOOK_SECRET"
    actor:
      id: "webhook:zendesk"
      display_name: "Zendesk Support"
    conversation:
      key: "zendesk:{{body.ticket_id}}"
steps:
  - id: investigate
    type: llm
    model: mock-smart
    tools:
      - orders.describe
      - orders.query

  - id: check_empty
    type: branch
    on: "{{steps.investigate.meta.empty}}"
    cases:
      "true": empty_fallback
      "false": summarize
      default: summarize

  - id: summarize
    type: llm
    terminal: true

  - id: empty_fallback
    type: llm
    terminal: true
---

## investigate
You are a cautious data QA analyst with read-only access to the `orders` SQLite database.
Actor running this request: `{{run.actor.id}}`.
1. First inspect schema with `orders.describe` if unsure about exact columns.
2. Run a minimal read-only `SELECT` query with explicit column names (no `SELECT *`) via `orders.query`.
3. Only report rows actually observed from SQL results.

User question: {{input.question}}
Optional order_id filter: {{input.order_id}}
Prior conversation turns:
{{conversation}}

## summarize
Present a concise answer grounded in the SQL findings below, mentioning matching order/refund IDs, amounts, and customer tiers.

Findings:
{{steps.investigate.output}}

## empty_fallback
No matching order or refund records were found for the query (`meta.empty = true`).
Clearly tell the user that no rows matched `{{input.question}}` (order_id=`{{input.order_id}}`), and do not invent order or refund numbers.
