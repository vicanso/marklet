---
name: batch_qa_dispatch
description: Fan out polled customer support messages in parallel, preserving per-user actor identity and per-thread conversation keys across refund_qa turns.
model: mock-smart
max_workflow_steps: 20
allowed_actors:
  - "group:support_team"
  - "group:data_team"
  - "group:ops_webhooks"
input_schema:
  type: object
  properties:
    messages:
      type: array
      title: Polled messages
      description: "Batch of inbound messages from polling or webhook fan-out"
      default:
        - chat_id: "room-support-01"
          sender: "user:alice"
          question: "List pending refund requests for ORD-2026001."
          order_id: "ORD-2026001"
        - chat_id: "room-support-02"
          sender: "user:bob"
          question: "Check refund status for ORD-2026002."
          order_id: "ORD-2026002"
  required: ["messages"]
steps:
  - id: dispatch_replies
    type: workflow
    workflow: refund_qa
    foreach: "{{input.messages}}"
    item_var: item
    concurrency: 3
    actor:
      id: "{{item.sender}}"
    conversation:
      key: "{{item.chat_id}}:{{item.sender}}"
    args:
      question: "{{item.question}}"
      order_id: "{{item.order_id?}}"

  - id: summary
    type: llm
    terminal: true
---

## summary
Summarize the dispatched fan-out results concisely without fabricating numbers.
Caller actor: `{{run.actor.id}}`
Dispatched results:
{{steps.dispatch_replies.output}}
