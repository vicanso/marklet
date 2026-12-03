# Phase 8: Scoped Multi-Turn Conversation & FIFO Serialization

## 1. Goal & Linked ADRs

Add bounded, expiring multi-turn **Conversations** owned by whichever layer declares the conversation key (webhook **Trigger**, `workflow` **Action Step**, API, or Studio Test Runner chat mode), enforce strict FIFO run serialization per key with `RunStatus::Queued`, expose compact transcript and structured turn history to prompts and TypeScript tools, and support seeded **Conversation** testing.

- Prerequisites: Phases 6 (**Actor**) and 7 (**Knowledge Base** / **Citations**)
- Linked ADRs / Docs: [ADR-0010](../adr/0010-conversation-scope-ownership.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md](../../DESIGN.md)

---

## 2. Current Behavior

- **Single-run isolation only**: `RunContext` (`crates/marklet-core/src/config/template.rs`) resets on every run. `WorkflowFrontmatter`, `TriggerConfig`, and `StepDefinition` (`crates/marklet-core/src/config/workflow/types.rs`) have no `conversation` configuration.
- **No `Queued` state or per-key serialization**: `RunStatus` (`crates/marklet-core/src/engine/events.rs`) defines `Running`, `WaitingApproval`, `WaitingInput`, `Completed`, `Failed`, `Rejected`, and `Cancelled`. Concurrent webhook or `foreach` calls execute immediately in parallel without turn ordering.
- **Polling fan-out lacks per-chat state**: `examples/composable-qa-workspace/workflows/wecom_qa_watcher.md` polls messages and fans out via `foreach` without per-chat **Conversation** keys or per-sender **Actor** scoping.
- **Single-turn Test Runner UI**: `WorkflowRunAndTestsPane.tsx` (`src/pages/workflows/WorkflowRunAndTestsPane.tsx`) only supports single-run Form/JSON input and structural Tests.

---

## 3. Target Syntax

Workflow opt-in policy (`workflows/refund_qa.md` frontmatter):
```yaml
---
name: refund_qa
description: "Multi-turn data & policy Q&A"
allowed_actors: ["group:data_team", "zhangsan", "system:*"]
conversation:
  max_turns: 10                    # 1..=50, default 10
  ttl: "24h"                       # 1m..=30d since last turn, default 24h
  max_chars: 8000                  # 500..=100000, default 8000
output_schema:
  type: object
  properties:
    answer: { type: string }
    time_range: { type: string }
    sql: { type: string }
  required: ["answer"]
---

## answer
Prior turns:
{{conversation}}

Last turn structured output:
{{conversation.last.output?}}

Current question:
{{input.question}}
```

Key suppliers:
```yaml
# 1) Webhook Trigger supplies the key (root workflow owns scope)
triggers:
  - type: webhook
    id: wecom_bot
    secret: "env:WECOM_HOOK_SECRET"
    actor:
      id: "{{body.sender.userid}}"
    conversation:
      key: "{{body.chat_id}}:{{body.sender.userid}}"

# 2) Polling fan-out Workflow Step supplies the key (callee owns scope)
steps:
  - id: dispatch
    type: workflow
    foreach: "{{steps.extract.output.questions}}"
    concurrency: 4
    workflow: refund_qa
    actor:
      id: "{{item.sender}}"
    conversation:
      key: "{{item.chat_id}}:{{item.sender}}"
    args:
      question: "{{item.text}}"
```

Test Case with seeded history (`workflows/refund_qa.test.yaml`):
```yaml
cases:
  - name: follow_up_uses_prior_range
    conversation:
      key: "chat1:zhangsan"        # optional
      turns:
        - input: { question: "上周退款多少？" }
          output: { answer: "共 37 单", time_range: "2026-11-23..2026-11-30" }
    input: { question: "那上上周呢？" }
    mocks:
      steps:
        answer:
          output: { answer: "上上周共 29 单", time_range: "2026-11-16..2026-11-23" }
    expect:
      status: completed
      conversation_appended: true
```

---

## 4. Semantics

### 4.1 Workflow `conversation:` Policy

1. `WorkflowFrontmatter` adds optional `conversation: ConversationPolicy`:
   - `max_turns`: `usize` (default `10`, allowed `1..=50`).
   - `ttl`: duration string parsed via shared duration parser (default `"24h"`, allowed `1m..=30d`), measured from the timestamp (`created_at`) of the last recorded turn.
   - `max_chars`: `usize` (default `8000`, allowed `500..=100_000`).
2. Bounds outside these ranges emit `INVALID_CONVERSATION` (Error).

### 4.2 Scope Ownership & Key Resolution

1. **Allowed key suppliers**:
   - `webhook` **Trigger**: `triggers[].conversation.key` (template over `{{body.*}}`, `{{headers.*}}`, `{{query.*}}`).
   - `workflow` **Action Step**: `steps[].conversation.key` (template over parent step scope, including `{{item.*}}`).
   - `POST /api/v1/runs`: optional `{ conversation: { key } }`.
   - CLI `marklet run --conversation-key <key>` and Studio Test Runner chat mode.
2. **Static diagnostics**:
   - Supplying `conversation.key` on a `webhook` trigger or `workflow` step targeting a **Workflow** that does **not** declare `conversation:` in frontmatter emits `CONVERSATION_NOT_DECLARED` (Error).
   - Declaring `conversation:` on a `file_watch` trigger or inside `schedule` rules emits `CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER` (Error).
3. **Ownership & Sub-workflow Inheritance**:
   - The scope key in persistence is `(workspace_id, owner_workflow, conversation_key)`.
   - Whichever layer supplied the key makes the targeted **Workflow** the **owner** of that **Conversation**.
   - When a `workflow` step sets `conversation.key`, the callee owns its own `(workspace_id, callee_workflow, key)` scope (separate from any parent conversation).
   - When a **Sub-workflow Call** does **not** supply `conversation.key` (via `type: workflow` or `llm.workflows:`), the child inherits the caller's active **Conversation** **read-only** and never appends turns to it.
4. **Runtime edge cases**:
   - If a `conversation.key` template renders to empty/whitespace at runtime, fail immediately with `conversation_key_empty` (for webhooks: HTTP `422` + failed `RunRecord`).
   - If an API/CLI caller supplies a `conversation.key` for a workflow lacking `conversation:` policy, reject with `conversation_not_declared` (HTTP `422`).
   - If a workflow declares `conversation:` policy and is started **without** any key, it runs normally with `conversation = null` and does not read or append turns.

### 4.3 Storage, TTL Reset & Append Rules

1. **Persistence (`conversation_turns` table in Turso)**:
   - Columns: `(id INTEGER PRIMARY KEY AUTOINCREMENT, workspace_id, workflow, conversation_key, turn_index, run_id, actor_id, input_json, output_json, created_at)`.
   - Indexed on `(workspace_id, workflow, conversation_key, turn_index)`.
2. **Lazy TTL Expiry**:
   - When loading turns for `(workspace_id, owner_workflow, key)`, inspect the latest turn's `created_at`. If `now - created_at > policy.ttl`, delete all stored rows for that key before starting the run so it begins a fresh conversation.
3. **Strict Append-on-Success Rule**:
   - Exactly when the **owner** run terminates as `RunStatus::Completed` (and passes `output_schema` validation when `output_schema` is declared), append one turn containing:
     - `input`: resolved `input_json` (after `SecretRedactor`).
     - `output`: validated `output_json` when `output_schema` is set, or `{ "text": final_output }` when `output_schema` is absent (after `SecretRedactor`).
   - Trim stored turns for that key to keep only the most recent `policy.max_turns`.
   - Runs ending in `Failed`, `Rejected`, or `Cancelled` **never** append to the **Conversation**.

### 4.4 FIFO Serialization & `RunStatus::Queued`

1. Concurrent runs targeting the same `(workspace_id, owner_workflow, conversation_key)` serialize strictly **FIFO** via an in-process per-key coordinator queue in `marklet-core` / `marklet-daemon` so turn `N+1` begins reading turns only after turn `N` finishes and commits (or fails). Runs with different keys proceed concurrently.
2. While waiting in line behind an active run on the same key, the incoming run is persisted and broadcast with `RunStatus::Queued` (`"queued"`), transitioning to `RunStatus::Running` upon acquiring the key lock.
3. **Queue Depth Cap**: Maximum `20` runs (active + waiting) per `(workspace_id, owner_workflow, key)`. Any request beyond `20` fails immediately with `conversation_queue_full: queue limit (20) reached for conversation key \`{key}\`` (HTTP `429` for API/webhooks, step error for `workflow` steps).
4. **Timeout accounting**: When a queued **Sub-workflow Call** waits on a conversation lock, the queue wait time counts toward the parent `workflow` step's `timeout`.

### 4.5 Template & TS Context Exposure

1. Template variables when a **Conversation** is active:
   - `{{conversation.key}}`: active conversation key string.
   - `{{conversation.turns}}`: chronological array of `{ run_id, actor, input, output, at }`.
   - `{{conversation.last}}`: latest turn object (or `null` when empty).
   - `{{conversation}}`: compact formatted Markdown transcript (`Turn i (actor): ...`), dropping oldest turns first so rendered length stays `<= policy.max_chars`.
2. TS `ctx.run.conversation`: populated with read-only `ConversationView | null` (`{ key: string; turns: ConversationTurnView[]; last: ConversationTurnView | null }`).

### 4.6 Sealed Test Support (`workflows/<name>.test.yaml`)

1. `WorkflowTestCase` adds optional `conversation: { key?: String, turns: Vec<TestConversationTurn> }` (`input`, `output`, optional `actor`).
2. `WorkflowTestExpectation` adds optional `conversation_appended: Option<bool>`.
3. Static validation emits `INVALID_TEST_CONVERSATION` (Error) if `conversation:` is provided in a test for a workflow without a `conversation:` policy, or if `turns` entries lack `input` or `output`.
4. Test runs execute against an isolated in-memory **Conversation** copy seeded from `turns` and never read or mutate the persistent `conversation_turns` table.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `INVALID_CONVERSATION` | Error | `conversation` policy has out-of-range `max_turns` (`!1..=50`), bad/out-of-range `ttl` (`!1m..=30d`), or `max_chars` (`!500..=100000`) | `Workflow \`{wf}\` has invalid \`conversation\` configuration: {reason}` |
| `CONVERSATION_NOT_DECLARED` | Error | `webhook` trigger or `workflow` step supplies `conversation.key` for a workflow without a `conversation:` policy | `Conversation key on \`{owner}\` targets workflow \`{wf}\`, which does not declare a \`conversation\` policy` |
| `CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER` | Error | `conversation:` declared on `file_watch` trigger or `schedule` | `\`conversation\` key mapping is only supported on \`webhook\` triggers and \`workflow\` steps` |
| `INVALID_TEST_CONVERSATION` | Error | Test case sets `conversation:` for a workflow without `conversation:` policy or defines invalid seed `turns` | `Test case \`{case}\` has invalid \`conversation\` fixture: {reason}` |

---

## 6. Runtime & Trace Changes

- **`RunStatus`** (`crates/marklet-core/src/engine/events.rs`): add `Queued` (`"queued"`), updating `as_str()`, `from_str()`, and run-status filters.
- **`RunRecord`** & **`runs` table**: add `conversation_key: Option<String>` and `conversation_owner: Option<String>` (`ensure_column`).
- **`TursoStore`**: add `conversation_turns` table.
- **Runtime error codes**: `conversation_not_declared`, `conversation_key_empty`, `conversation_queue_full`.

---

## 7. API / CLI Changes

- **Daemon HTTP API** (`crates/marklet-daemon/src/routes.rs`):
  - Extend `POST /api/v1/runs` request body with optional `conversation: { key: String }`.
  - Add `GET /api/v1/workspaces/{id}/workflows/{name}/conversations/{key}` (returns current non-expired turns for a conversation key) and `DELETE /api/v1/workspaces/{id}/workflows/{name}/conversations/{key}` (explicit reset for `"New conversation"`).
- **CLI** (`crates/marklet-cli/src/main.rs`):
  - Add `--conversation-key <KEY>` to `marklet run`.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `WorkflowSettingsCard.tsx` | `conversation` policy (`max_turns`, `ttl`, `max_chars`) | **Advanced** | Included inside `AdvancedSection` (counts toward `"N configured"`) |
| `WorkflowTriggersSection.tsx` & `ToolAndSubworkflowSection.tsx` | `conversation.key` template field | **Advanced** | Available on `webhook` triggers and `workflow` steps |
| `WorkflowRunAndTestsPane.tsx` | `"Chat"` (`"对话"`) mode in Test Runner drawer | **Basic** | Shown when active workflow declares `conversation:`; includes message input, simulated **Actor** selector, `"New conversation"` / continue toggle, clickable `[S<n>]` citation chips, per-turn `"Save as test case"` button, and `"Add to Eval Suite"` button (enabled once Phase 9 lands; disabled with `"Phase 9"` tooltip until then) |
| `RunExecutionView.tsx` | **Conversation** header badge & expandable turn history | **Basic** | Displays `conversation.key` with expandable list of prior turns linking directly to each prior run detail |
| `SessionsPage.tsx` & `statusFormat.ts` | `queued` status badge & indicator | **Basic** | Render `RunStatus::Queued` (`"Queued"` / `"排队中"`) cleanly in Runs list and Run detail |

---

## 9. Migration

- Purely additive; existing workflows without `conversation:` omit the policy and behave identically to Phases 0–7.
- Update `examples/composable-qa-workspace/workflows/wecom_qa_watcher.md` and `examples/data-qa-workspace/workflows/refund_qa.md` to showcase `conversation:` policy and polling fan-out scoping.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Follow-up sees structured prior output | `crates/marklet-core/tests/engine_tests.rs` | Run 1 answers `"上周"` with `{ time_range: "..." }` in `output_schema`; Run 2 with same key asks `"那上上周呢？"` | Run 2 `{{conversation.last.output.time_range}}` and `{{conversation}}` contain Run 1 structured output |
| Concurrent FIFO serialization & cross-key parallelism | `crates/marklet-core/tests/engine_tests.rs` | Spawn 2 concurrent runs on key `A` and 1 on key `B` | Key `A` runs execute strictly sequentially (`Queued` → `Running`, turn 2 sees turn 1); key `B` runs concurrently without waiting on `A` |
| Failed / rejected runs never append | `crates/marklet-core/tests/engine_tests.rs` | Run fails mid-step or rejects approval on active key | Prior turns remain untouched; failed turn absent from `conversation_turns` |
| TTL expiry reset & `max_turns` trim | `crates/marklet-core/tests/engine_tests.rs` | Seed turn older than `ttl` → new run; run `max_turns + 2` turns | Expired conversation resets cleanly; older turns beyond `max_turns` are pruned |
| Sub-workflow read-only vs owning `workflow` step | `crates/marklet-core/tests/engine_tests.rs` | Parent owns key `P` and calls child `C1` (no key) and child `C2` (`conversation.key: K2`) | `C1` reads `P` and cannot append; `C2` owns and appends to `K2` without touching `P` |
| Queue overflow (`conversation_queue_full`) | `crates/marklet-core/tests/engine_tests.rs` | Hold key lock and enqueue > 20 concurrent runs | Run 21 fails immediately with `conversation_queue_full` |
| Test seeding & `conversation_appended` | `crates/marklet-core/tests/engine_tests.rs` | Test Case with `conversation.turns` and `expect.conversation_appended: true` | Assertions pass while persistent `conversation_turns` table remains untouched |
| Chat mode & queued status in UI | `App.test.tsx` | Render Test Runner on workflow with `conversation:` and run list with `queued` run | `"Chat"` mode renders with Actor picker and `"New conversation"` action; `queued` badge displays cleanly |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/`: `workflow/types.rs`, `workflow/validate_core.rs`, `workflow/validate_steps.rs`, `template.rs`
- `crates/marklet-core/src/engine/`: `events.rs`, new `conversation.rs` (lock queue + turn lifecycle), `runner/budget_and_input.rs`, `runner/orchestrator.rs`, `runner/tool_and_subworkflow.rs`
- `crates/marklet-core/src/store/turso.rs`, `turso/runs_and_steps.rs`, new `turso/conversations.rs`
- `crates/marklet-core/src/testing/`: `types.rs`, `assertions.rs`, `runner.rs`
- `crates/marklet-daemon/src/`: `routes.rs`, `routes/runs_and_schedules.rs`, `triggers_and_scheduler.rs`, `types.rs`
- `crates/marklet-cli/src/`: `main.rs`, `run_cmd.rs`
- `src/store/types.ts`, `src/store/runsAndEventsSlice.ts`, `src/lib/statusFormat.ts`, `src/lib/workflowSerializer.ts`
- `src/components/RunExecutionView.tsx`, `src/components/workflow-builder/WorkflowSettingsCard.tsx`, `WorkflowTriggersSection.tsx`, `inspector/ToolAndSubworkflowSection.tsx`, `src/pages/workflows/WorkflowRunAndTestsPane.tsx`, `src/pages/SessionsPage.tsx`
- `examples/composable-qa-workspace/workflows/wecom_qa_watcher.md`, `examples/data-qa-workspace/workflows/refund_qa.md`
- `App.test.tsx`, `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`

---

## 12. Out of Scope

- Built-in IM platform polling/webhook adapters (WeCom, Slack, Lark); external connectors continue using `webhook` **Triggers** or polling **Workflows** with `workflow` step `conversation:` keys.
- Branching/forking existing **Conversation** timelines or manual message deletion inside a conversation.

---

## 13. Implementer's Choice

- Whether the per-key FIFO queue uses per-key `tokio::sync::Semaphore(1)` + atomic queue depth counter or an explicit `VecDeque` wait broker in `DaemonState` / `marklet-core`, provided queued runs persist `RunStatus::Queued` immediately and strictly preserve submission order.
- Visual styling of message bubbles inside `WorkflowRunAndTestsPane.tsx`'s `"Chat"` mode, following `DESIGN.md` tokens.
