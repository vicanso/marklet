# Phase 0: Step Model Refactor, Output Contracts & Unified Case Maps

## 1. Goal & Linked ADRs

Establish an orthogonal **Action Step** vs. **Control Step** model with one fixed outer-to-inner **Step Modifier** pipeline (`retry`, `timeout`, `on_error`, `foreach` on `llm`), add **Workflow** `output_schema` validation, unwrap **Sub-workflow Call** results (`steps.x.output` + `steps.x.meta.*`), unify **Case Map** (`on` + `cases`) syntax across `branch`, `workflow`, and `tool`, and perform the breaking migration across built-in templates and examples.

- Linked ADRs: [ADR-0004](../adr/0004-unified-step-modifiers.md), [ADR-0005](../adr/0005-workflow-output-contract.md)

---

## 2. Current Behavior

- **Flat `StepDefinition` with per-type modifier duplication**: `StepDefinition` (`crates/marklet-core/src/config/workflow.rs:26-70`) mixes all step fields without Action/Control validation. In `crates/marklet-core/src/engine/runner.rs`, `foreach` and `checkpoint_key` are implemented separately inside `StepType::Tool` (`L460-L646`) and `StepType::Workflow` (`L1265-L1445`), absent from `StepType::Llm` (`L764-L1163`), and `apply_set_state` / `append_evidence_entry` are repeated in each match arm (`L458-L1640`). There is no `retry`, `timeout`, or `on_error`.
- **Duration parsing**: `parse_workflow_timeout` (`workflow.rs:205-245`) accepts `<N>s|m|h` only (no `ms`) with a `10s` floor and `24h` (`86400s`) ceiling.
- **Template path lookup**: `lookup_path` (`crates/marklet-core/src/config/template.rs:49-135`) handles `steps.<id>.output[.path]` and `steps.prev.id`, returning `None` for any field other than `output`.
- **Sub-workflow output wrapping**: `StepType::Workflow` wraps child results at `runner.rs:1512-1522` as `{workflow, trace_id, status, output, parsed}` and fan-out workflow items at `runner.rs:1374-1391` embed `workflow` and `trace_id` alongside `output`.
- **No workflow output contract**: `WorkflowFrontmatter` (`workflow.rs:73-96`) has `input_schema` only; final output is `last_output` (`runner.rs:1716`).
- **Two routing dialects**: `StepType::Branch` (`runner.rs:1176-1192`) matches exact value → if empty (`__empty__`, else `default`) → else (`__non_empty__`, else `default`). `StepType::Workflow` (`runner.rs:1901-1921`) uses `workflow_on`/`workflow_cases` (exact or `default` only, no `__empty__`/`__non_empty__`), and `StepType::Tool` has no dynamic dispatch.
- **Step trace fields**: `StepExecutionRecord` (`crates/marklet-core/src/engine/events.rs:108-128`) has no `attempts` counter and error messages have no standardized prefix.

---

## 3. Target Syntax

```yaml
---
name: resilient_router
model: mock-smart
output_schema:
  type: object
  properties:
    answer: { type: string }
    source: { type: string }
  required: ["answer", "source"]
  additionalProperties: false
steps:
  - id: fetch_or_fallback
    type: tool
    on: "{{input.channel}}"
    cases:
      wecom: fetch_wecom
      default: fetch_http
    args:
      id: "{{input.ticket_id}}"
    timeout: "500ms"
    retry:
      max_attempts: 3
      backoff: "2s"
    on_error: handle_fetch_failure

  - id: summarize_items
    type: llm
    foreach: "{{steps.fetch_or_fallback.output.items}}"
    item_var: item
    retry: 2
    timeout: "15s"
    set_state:
      count: "{{steps.summarize_items.output.processed}}"

  - id: run_sub
    type: workflow
    on: "{{input.mode}}"
    cases:
      fast: fast_child
      default: deep_child
    args:
      query: "{{input.question}}"
    on_error: handle_child_failure
    terminal: true

  - id: handle_fetch_failure
    type: end
---

## handle_fetch_failure
{"answer": "Unavailable: {{steps.fetch_or_fallback.error}}", "source": "fallback"}
```

Unwrapped sub-workflow access in templates:
- `{{steps.run_sub.output}}` — direct child output (parsed JSON value if valid JSON, otherwise raw string).
- `{{steps.run_sub.output.answer}}` — direct nested field access when child output is JSON.
- `{{steps.run_sub.meta.trace_id}}`, `{{steps.run_sub.meta.workflow}}`, `{{steps.run_sub.meta.status}}`, `{{steps.run_sub.meta.attempts}}`, `{{steps.run_sub.meta.duration_ms}}`.
- `{{steps.fetch_or_fallback.error}}` — step error string (`""` if the step succeeded).

---

## 4. Semantics

### 4.1 Step Categories & Allowed Fields Matrix

Steps partition into **Action Steps** (`tool`, `llm`, `workflow`; `input` added in Phase 3) and **Control Steps** (`branch`, `end`).

| Field | `tool` | `llm` | `workflow` | `branch` | `end` | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `id`, `type`, `set_state`, `max_visits`, `on_limit` | ✅ | ✅ | ✅ | ✅ | ✅ | Allowed on all steps |
| `foreach`, `item_var`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `append_context`, `next`, `terminal` | ✅ | ✅ | ✅ | ❌ | ❌ | Action-step modifiers |
| `concurrency`, `parallel` | ❌ (P0) | ❌ (P0) | ❌ (P0) | ❌ | ❌ | Reserved for Phase 2 (`NOT_YET_SUPPORTED` in P0) |
| `tool` | ✅ | ❌ | ❌ | ❌ | ❌ | Mutually exclusive with `on`/`cases` |
| `workflow` | ❌ | ❌ | ✅ | ❌ | ❌ | Mutually exclusive with `on`/`cases` |
| `args` | ✅ | ❌ | ✅ | ❌ | ❌ | Allowed on `tool` and `workflow` only |
| `on`, `cases` | ✅ | ❌ | ✅ | ✅ | ❌ | Unified **Case Map** |
| `model`, `temperature`, `tools`, `output_schema` | ❌ | ✅ | ❌ | ❌ | ❌ | `llm`-specific fields |
| `## <step_id>` prompt section | ❌ | ✅ | ❌ | ❌ | ✅ | Body section binding |

Any field used outside its allowed columns fails static validation with `STEP_FIELD_NOT_ALLOWED`.

### 4.2 Duration Parsing Extension

1. Extend duration parsing in `crates/marklet-core/src/config/workflow.rs` to a shared helper accepting `<N>ms`, `<N>s`, `<N>m`, and `<N>h` (case-insensitive, positive integer `N` unless noted).
2. Workflow-level `timeout` bounds stay `[10s, 24h]`.
3. Step-level `timeout` bounds are `[100ms, 24h]`.
4. `retry.backoff` accepts `[0ms, 1h]` (allowing `0ms`/`0s` in tests; default `"1s"`).

### 4.3 `retry` Semantics

1. Accepts either shorthand positive integer (`retry: 3`) or object (`retry: { max_attempts: 3, backoff: "2s" }`).
2. `max_attempts` includes the initial execution (total attempts, valid range `1..=10`; `max_attempts: 1` means no retries). Default `backoff` is `"1s"`, applied as a fixed delay between attempts.
3. **Retryable failures**:
   - `tool` execution error (non-zero exit code, tool timeout, HTTP non-2xx response, MCP error response, or `tool_output_schema_violation` in Phase 1).
   - `llm` provider error or structured-output JSON parse / step `output_schema` violation.
   - `step_timeout` on any attempt.
   - Child sub-workflow ending with status `failed` (including child `output_schema_violation`).
4. **Never retried** (even when `retry` is configured):
   - **Approval Gate** rejection (`rejected`) or child run `rejected`.
   - Run cancellation (`cancelled`) or child run `cancelled`.
   - Template variable rendering errors (`TemplateError`).
   - Tool argument schema validation failures before execution.
5. If a `tool` step (static `tool` or `cases` containing any tool) references a tool with `require_approval: true` and sets `retry` (`max_attempts > 1`), emit static warning `RETRY_REQUESTS_APPROVAL_AGAIN` because each retry attempt re-requests approval.

### 4.4 `timeout` Semantics

1. `timeout` bounds **one individual attempt** (inside `retry`), not cumulative retries; total workflow wall-clock time remains bounded by the workflow-level `timeout`.
2. Per action type:
   - `tool`: effective timeout per invocation = `min(step_timeout_ms, tool.timeout_ms)`.
   - `llm`: covers the entire LLM + tool-calling loop of that single attempt.
   - `workflow`: covers wall-clock execution of the child run for that attempt; on expiry, the child run's cancellation token is triggered so the child terminates as `cancelled`, while the parent records attempt failure `step_timeout` (retryable).

### 4.5 `on_error` Semantics

1. `on_error: <step_id>` (or `__end__`) handles **step-level failure** after any configured retries are exhausted.
2. When taken: the failing step's `StepExecutionRecord` is persisted with `status: RunStatus::Failed` and `error` populated, `set_state` and `append_context` on that step are **not** executed, `ctx.steps` records the step's error/meta (without overwriting `output` from prior runs unless absent), and execution jumps to `on_error` (`__end__` ends the run cleanly as `Completed`).
3. If `on_error` is unset, step-level failure aborts the run as `RunStatus::Failed`.
4. **Approval Gate** rejection and run cancellation always bypass `on_error` and terminate the run as `Rejected` or `Cancelled`.

### 4.6 Fixed Outer-to-Inner Modifier Pipeline

All steps run through one unified pipeline in `crates/marklet-core/src/engine/runner.rs`:

1. **Loop Budget (`max_visits`)**: If `visit_count > max_visits`, jump to `on_limit` (setting `loop_budget_exhausted: true`) or fail without executing the action.
2. **Control Steps short-circuit**: `branch` and `end` execute their control logic directly, run `set_state` on success, and skip steps 3–6 below.
3. **Fan-out Expansion (`foreach`)**: If `foreach` is present, render and parse as a JSON array (`null` or empty string continues to normalize to `[]` per `runner.rs:1954-1959`; any other non-array value triggers step-level failure `foreach_not_list`). If `foreach` is absent, wrap as a single virtual execution without fan-out aggregation.
4. **Per-Item Execution**:
   - Evaluate optional `checkpoint_key`; if already committed in the workspace store, record `skipped` and continue.
   - Run `retry(timeout(action))`.
   - On item success, commit `checkpoint_key` immediately.
5. **Output Aggregation & Failure Handling**:
   - **Non-`foreach` step**: output is the action result itself; if the action fails with a non-aborting failure after retries, treat as a **step-level failure**.
   - **`foreach` step**: aggregate into `{ items, processed, skipped, failed }` (where `foreach` on `llm` renders the `## <step_id>` prompt per item with `item` and `item_index` in scope). **An individual item failure records `{ index, checkpoint_key, status: "failed", error }` in `items` and increments `failed` without failing the step.** Callers route on `steps.x.output.failed` via `branch`. Only template render errors during expansion, `foreach_not_list`, or an aborting `Rejected`/`Cancelled` state fail/abort the step.
   - On step-level failure: jump to `on_error` (if set) or fail the run.
6. **Post-Success Context Writes**: Execute `set_state` (**Workflow State**) and `append_context` (**Evidence Log**) only after the step succeeds (never on step-level failure or `on_error` jump).

### 4.7 Template Variables (`steps.<id>.error` & `steps.<id>.meta`)

Extend `RunContext` and `lookup_path` in `crates/marklet-core/src/config/template.rs`:

1. `steps.<id>.error`: returns `Value::String("")` if step `<id>` has executed without error, `Value::String(err)` if it failed, or `None` if `<id>` has not executed yet (so `{{steps.x.error?}}` is empty before execution).
2. `steps.<id>.meta`: returns an object for any executed step:
   - Common fields: `{ "status": "completed"|"failed"|"rejected"|"cancelled", "attempts": <u32>, "duration_ms": <u64> }`.
   - Additional fields when `<id>` is a `workflow` step: `"workflow": "<callee_name>"`, `"trace_id": "<child_trace_id>"`.
   - Supports nested field lookup (`{{steps.run_sub.meta.trace_id}}`, `{{steps.x.meta.attempts}}`).
3. Fan-out `items[i]` entries for `workflow` targets replace top-level `workflow`/`trace_id` with `items[i].meta: { workflow, trace_id, status, attempts, duration_ms }`.

### 4.8 Workflow `output_schema` & Unwrapped Sub-workflow Results

1. Optional `output_schema` in `WorkflowFrontmatter` declares a JSON Schema for the workflow's final output.
2. **Final Output Determination**: The workflow's `final_output` is the output of whichever step ended the run (`terminal: true`, `type: end` rendered template, `next: __end__`, or the last step executed). Note: if `type: end` has no `## <step_id>` prompt section, it passes through `last_output` per existing `runner.rs:1581-1597`.
3. **Runtime Validation**: Whenever `output_schema` is declared and the run reaches `Completed`, parse `final_output` as JSON and validate via `jsonschema::validator_for`. If parsing or validation fails, fail the run (`RunStatus::Failed`, `error: "output_schema_violation: ..."`). When a parent `workflow` step calls this workflow, that child failure surfaces as a retryable step-level failure.
4. **Unwrapping**: For a `workflow` step (and each `items[i].output` in a fan-out `workflow` step), `steps.<id>.output` is the callee's final output directly (parsed as JSON if valid JSON, else raw string), with zero wrapper fields (`workflow`, `trace_id`, `status`, `output`, `parsed`).

### 4.9 Unified Case Map (`on` + `cases`)

1. Replace `workflow_on` / `workflow_cases` with `on` / `cases` across `StepDefinition`, using the exact `branch` matching precedence (`runner.rs:1176-1192`):
   1. Exact string match on trimmed rendered `on` value (`cases.get(&trimmed)`).
   2. If `trimmed.is_empty()`: check `cases["__empty__"]`, then `cases["default"]`.
   3. Else (non-empty): check `cases["__non_empty__"]`, then `cases["default"]`.
   4. Otherwise fail with runtime error `case_not_matched`.
2. Target interpretation by step type:
   - `branch`: step id (or `__end__`).
   - `workflow`: workflow name (invokes `args` with the selected workflow).
   - `tool`: tool name (invokes `args` with the selected tool).
   - `llm`: **disallowed** (`STEP_FIELD_NOT_ALLOWED`).
3. `tool` and `workflow` Case Maps record `BranchDecision { on_value, matched_case, target_step_id: <resolved_tool_or_workflow_name> }` in `StepExecutionRecord.branch_decision`.

### 4.10 Cross-Workflow Static Validation

When `available_workflows` and parsed callee `ParsedWorkflow` contracts are passed to validation:
1. If callee declares `input_schema` with a `required` array, every required property key must exist in the caller step's `args` (or fail with `MISSING_SUBWORKFLOW_ARG`).
2. If callee declares `input_schema` with `additionalProperties: false` and `properties`, any key in caller `args` not in `properties` emits warning `UNKNOWN_SUBWORKFLOW_ARG`.
3. Scan template expressions in the workflow (`steps.<wf_step_id>.output.<field>[...]`). If the callee declares `output_schema.properties` and `<field>` is not present, emit warning `UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD`. For a `workflow` **Case Map**, check every candidate workflow that declares `output_schema.properties`; if any candidate lacks `<field>`, emit `UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD`.
4. For workflow `output_schema`, statically inspect every terminal-producing step (`terminal: true`, `next: __end__`, `type: end`, or final array step without `next`):
   - If the producing step is `llm` with `output_schema` or `workflow` whose callee has `output_schema`, verify every property in workflow `output_schema.required` exists in the producing step's schema `properties` (`OUTPUT_SCHEMA_MISSING_REQUIRED` Error if missing).
   - If the producing step has no declared schema (`tool`, `llm` without `output_schema`, `workflow` without `output_schema`, or `end`), emit warning `OUTPUT_SCHEMA_UNVERIFIED`.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `STEP_FIELD_NOT_ALLOWED` | Error | Step defines a field disallowed by the Section 4.1 matrix | `Field \`{field}\` is not allowed on \`type: {step_type}\` steps` |
| `NOT_YET_SUPPORTED` | Error | Step uses `concurrency` or `parallel` while in Phase 0 | `Field \`{field}\` on step \`{id}\` is reserved for Phase 2 and not yet supported` |
| `INVALID_RETRY` | Error | `retry.max_attempts` not in `1..=10` or invalid `retry.backoff` | `Step \`{id}\` has invalid \`retry\`: {reason}` |
| `RETRY_REQUESTS_APPROVAL_AGAIN` | Warning | `tool` step has `retry` (>1 attempt) and targets a `require_approval: true` tool | `Step \`{id}\` uses \`retry\` with approval-gated tool \`{tool}\`; each retry attempt will request approval again` |
| `INVALID_STEP_TIMEOUT` | Error | Step `timeout` fails duration parse or is outside `[100ms, 24h]` | `Step \`{id}\` has invalid \`timeout\`: {reason}` |
| `UNKNOWN_ON_ERROR_TARGET` | Error | `on_error` target is neither `__end__` nor a defined step id | `Step \`{id}\` \`on_error\` targets missing step \`{target}\`` |
| `INVALID_OUTPUT_SCHEMA` | Error | Workflow-level (or step-level) `output_schema` is invalid JSON Schema | `Invalid workflow \`output_schema\`: {err}` |
| `OUTPUT_SCHEMA_MISSING_REQUIRED` | Error | Terminal/end step has a schema lacking a field in workflow `output_schema.required` | `Terminal step \`{step_id}\` output schema misses required workflow output field \`{field}\`` |
| `OUTPUT_SCHEMA_UNVERIFIED` | Warning | Workflow declares `output_schema` but terminal/end step has no output schema | `Terminal step \`{step_id}\` has no declared output schema to verify workflow \`output_schema\`` |
| `LEGACY_SUBWORKFLOW_OUTPUT_PATH` | Error | Template references `steps.<wf_step>.output.{output\|parsed\|trace_id\|status\|workflow}` | `Legacy sub-workflow path \`steps.{id}.output.{key}\` is removed; use \`steps.{id}.output\` (or \`steps.{id}.output.<field>\`) for data and \`steps.{id}.meta.{key}\` for metadata` |
| `LEGACY_WORKFLOW_CASE_MAP` | Error | Step uses `workflow_on` or `workflow_cases` | `Rename \`workflow_on\`→\`on\`, \`workflow_cases\`→\`cases\` on step \`{id}\`` |
| `AMBIGUOUS_TOOL_TARGET` | Error | `tool` step sets both `tool` and `on`/`cases` | `Tool step \`{id}\` cannot combine static \`tool\` with \`on\`/\`cases\`` |
| `MISSING_TOOL_TARGET` | Error | `tool` step sets neither `tool` nor `on`/`cases` | `Tool step \`{id}\` must specify \`tool\` or \`on\` + \`cases\`` |
| `MISSING_CASE_ON` | Error | `tool` or `workflow` step sets `cases` without `on` | `Step \`{id}\` must specify \`on\` expression alongside \`cases\`` |
| `EMPTY_CASES` | Error | `tool` or `workflow` step sets `on` with empty `cases` | `Step \`{id}\` must define non-empty \`cases\`` |
| `MISSING_CASE_DEFAULT` | Warning | `tool`, `workflow`, or `branch` Case Map lacks `default` (and lacks exhaustive empty/non-empty split) | `Step \`{id}\` has no \`default\` case; unmatched values will fail at runtime` |
| `UNKNOWN_TOOL` | Error | `tool` step (or `tool` Case Map value) names an unregistered tool | `Step \`{id}\` references unregistered tool \`{tool}\`` |
| `UNKNOWN_WORKFLOW` | Error | `workflow` step (or `workflow` Case Map value) names an unregistered workflow | `Step \`{id}\` references unregistered sub-workflow \`{wf}\`` |
| `UNKNOWN_BRANCH_TARGET` | Error | `branch` Case Map value targets an undefined step id (neither `__end__` nor in `steps`) | `Branch \`{id}\` case \`{case_key}\` targets missing step \`{target}\`` |
| `FOREACH_NOT_LIST` | Error | `foreach` is a literal string with no `{{...}}` template and not a valid JSON array | `Step \`{id}\` \`foreach\` expression \`{expr}\` is not a list` |
| `MISSING_SUBWORKFLOW_ARG` | Error | Caller `args` omits a field required by callee `input_schema.required` | `Step \`{id}\` omits required argument \`{arg}\` for sub-workflow \`{wf}\`` |
| `UNKNOWN_SUBWORKFLOW_ARG` | Warning | Callee `input_schema` has `additionalProperties: false` and caller `args` passes unlisted key | `Step \`{id}\` passes unknown argument \`{arg}\` to sub-workflow \`{wf}\`` |
| `UNKNOWN_SUBWORKFLOW_OUTPUT_FIELD` | Warning | `steps.<wf_step>.output.<field>` is absent from callee `output_schema.properties` | `Referenced field \`{field}\` is not declared in \`{wf}\` output_schema` |

---

## 6. Runtime & Trace Changes

- `StepExecutionRecord` (`crates/marklet-core/src/engine/events.rs:108-128`) and SQLite schema (`crates/marklet-core/src/store/turso.rs`) add `attempts: u32` (default `1`).
- Runtime errors in `StepExecutionRecord.error` and `RunRecord.error` use lower-snake prefixes: `step_timeout: ...`, `foreach_not_list: ...`, `output_schema_violation: ...`, `case_not_matched: ...`.
- `StepType::Tool` and `StepType::Workflow` record `BranchDecision` when executing a **Case Map**.
- `RunContext` records per-step metadata and error string so `lookup_path` resolves `steps.<id>.error` and `steps.<id>.meta.*`.
- Sub-workflow final output (`RunRecord.final_output`) is validated against `ParsedWorkflow.output_schema` before finalizing `RunStatus::Completed`.

---

## 7. API / CLI Changes

- Workflow validation endpoint (`/api/v1/workspaces/{id}/workflows/validate`) and CLI (`marklet check`) pass parsed workspace workflow contracts (`&HashMap<String, ParsedWorkflow>`) into validation to run cross-workflow checks and emit all Phase 0 diagnostics.
- `/api/v1/workspaces/{id}/workflows` and `/api/v1/runs/{trace_id}` JSON payloads include `output_schema`, `retry`, `timeout`, `on_error`, `on`/`cases` (on `tool`/`workflow`), and `StepExecutionRecord.attempts`.

---

## 8. UI Changes

| Surface | Field / Control | Tier (per `DESIGN.md §6`) | Notes |
| --- | --- | --- | --- |
| `WorkflowSettingsCard.tsx` | `output_schema` editor | **Advanced** | JSON Schema editor mirroring `input_schema` |
| `WorkflowStepInspector.tsx` (`tool`, `workflow`) | Dispatch mode (`static` vs `Case Map` `on`/`cases`) | **Advanced** | `on` + `cases` table; replaces `workflow_on`/`workflow_cases` |
| `WorkflowStepInspector.tsx` (Action Steps) | `retry` (`max_attempts`, `backoff`) | **Advanced** | Shorthand number or object serialized cleanly |
| `WorkflowStepInspector.tsx` (Action Steps) | `timeout` | **Advanced** | Duration string input (`<N>ms\|s\|m\|h`) |
| `WorkflowStepInspector.tsx` (Action Steps) | `on_error` | **Advanced** | Target step dropdown (`__end__` or step id) |

*(Note: the `AdvancedSection` progressive-disclosure container itself is built in Phase 1; in Phase 0 these controls are added to the existing inspector/settings cards tagged for Advanced placement.)*

---

## 9. Migration

1. Update all existing Markdown workflows in `examples/starter-workspace/workflows/*.md` and `examples/composable-qa-workspace/workflows/*.md`:
   - `qa_intent_router.md`: rewrite `workflow_on` → `on`, `workflow_cases` → `cases`, and `{{steps.run_scenario.output.output}}` → `{{steps.run_scenario.output}}`; add `output_schema` where appropriate for cross-workflow verification.
2. Update `crates/marklet-core/src/store/starter.rs`, `src/lib/workflowTemplates.ts`, `src/lib/workflowSerializer.ts`, `src/store/types.ts`, and `src/components/workflow-builder/helpers.ts` to emit and round-trip `on`/`cases`, `retry`, `timeout`, `on_error`, and `output_schema`, removing `workflow_on`/`workflow_cases`.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Retry succeeds on 2nd attempt | `crates/marklet-core/tests/engine_tests.rs` | Tool fails attempt 1, succeeds attempt 2; `retry: {max_attempts: 3, backoff: "10ms"}` | Run `completed`; `StepExecutionRecord.attempts == 2`; `steps.x.meta.attempts == 2` |
| Retry exhausted triggers `on_error` | `engine_tests.rs` | Tool always errors, `retry: 2`, `on_error: recover` | Failed step has `status == failed`; `recover` executes; run `completed` |
| Per-attempt `timeout` with retry | `engine_tests.rs` | Tool sleeps 300ms on attempt 1, 10ms on attempt 2; `timeout: 100ms`, `retry: 2` | Attempt 1 fails `step_timeout`; attempt 2 succeeds |
| Rejected approval never retried or routed | `engine_tests.rs` | `require_approval: true` tool, `retry: 3`, `on_error: recover`; decision = reject | Run `rejected`; attempts == 1; `recover` never runs |
| Cancelled run never retried or routed | `engine_tests.rs` | Cancel token triggered during step with `retry: 3`, `on_error: recover` | Run `cancelled`; `recover` never runs |
| `foreach` on `llm` step | `engine_tests.rs` | `llm` step with `foreach: "{{input.items}}"`, `item_var: item` | Prompt renders per item; output aggregates `{items, processed, skipped, failed}` |
| Fan-out item failure does not fail step | `engine_tests.rs` | 2 items; item 2 fails; no `on_error` | Step `completed` with `processed: 1, failed: 1`; downstream `branch` sees `failed == 1` |
| `foreach` non-list source triggers `on_error` | `engine_tests.rs` | `foreach: "{{input.scalar}}"` where scalar is string `"abc"`; `on_error: recover` | Step fails with `foreach_not_list:`; `recover` runs |
| `set_state` skipped on failure | `engine_tests.rs` | Failing step with `set_state: {ran: true}` and `on_error: recover` | `state.ran` is unset when `recover` executes |
| Child `output_schema` violation routes parent `on_error` | `engine_tests.rs` | Child declares `output_schema`, outputs invalid JSON; parent `on_error: fallback` | Child fails `output_schema_violation:`; parent enters `fallback` |
| Unwrapped sub-workflow `output` & `meta` | `engine_tests.rs` | Child returns `{"answer": "ok"}` | Parent resolves `steps.child.output.answer == "ok"` and `steps.child.meta.trace_id` |
| `tool` Case Map dispatch | `engine_tests.rs` | `tool` step with `on: "{{input.ch}}"`, `cases: {a: tool_a, default: tool_b}` | Correct tool runs; `StepExecutionRecord.branch_decision` populated |
| Legacy path & syntax diagnostics | `engine_tests.rs` | Workflows using `steps.w.output.output` and `workflow_on`/`workflow_cases` | `LEGACY_SUBWORKFLOW_OUTPUT_PATH` and `LEGACY_WORKFLOW_CASE_MAP` emitted with hints |
| All new static codes | `engine_tests.rs` | One invalid fixture per code in Section 5 | Every code in Section 5 fires with exact severity |
| Serializer round-trip for new fields | `App.test.tsx` (or TS unit test) | Parse & serialize workflow with `output_schema`, `retry`, `timeout`, `on_error`, tool/workflow `on`/`cases` | Serialized Markdown re-parses without loss or drift |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/workflow.rs`
- `crates/marklet-core/src/config/template.rs`
- `crates/marklet-core/src/engine/events.rs`
- `crates/marklet-core/src/engine/runner.rs`
- `crates/marklet-core/src/store/turso.rs`
- `crates/marklet-core/src/store/starter.rs`
- `crates/marklet-core/tests/engine_tests.rs`
- `crates/marklet-daemon/src/routes.rs` (pass workspace workflow map to validation)
- `crates/marklet-cli/src/main.rs` (`cmd_check` passes workspace workflow map)
- `examples/starter-workspace/workflows/*.md`
- `examples/composable-qa-workspace/workflows/*.md`
- `src/store/types.ts`
- `src/lib/workflowSerializer.ts`
- `src/lib/workflowTemplates.ts`
- `src/components/workflow-builder/helpers.ts`
- `src/components/workflow-builder/WorkflowStepInspector.tsx`
- `src/components/workflow-builder/WorkflowSettingsCard.tsx`
- `App.test.tsx`

---

## 12. Out of Scope

- `concurrency` on `foreach` and `parallel` groups (Phase 2).
- `type: input` Human Input Step (Phase 3).
- `AdvancedSection` progressive-disclosure UI shell (Phase 1).
- Workspace default model (Phase 1).

---

## 13. Implementer's Choice

- Internal Rust struct decomposition for the unified modifier runner (e.g., helper trait/enum `StepOutcome` or `RetryPolicy` representation in `workflow.rs`/`runner.rs`), provided YAML deserialization supports both `retry: <int>` and `retry: { max_attempts, backoff }` and `StepExecutionRecord` keeps wire compatibility with `attempts` defaulting to `1`.
- SQLite migration column mechanics in `turso.rs` (`ALTER TABLE steps ADD COLUMN attempts ...`).
