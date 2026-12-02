# Phase 2: Composition, Parallelism, Evidence Selectors & Reuse

## 1. Goal & Linked ADRs

Enable `llm` steps to invoke qualified **Workflows** as tools (`workflows:`), cut latency with bounded **Fan-out** concurrency and **Parallel Groups**, add per-step **Evidence Log** selectors, and support fine-grained workspace reuse via **Prompt Partials** and split tool config files.

- Linked ADRs: [ADR-0005 §5](../adr/0005-workflow-output-contract.md), [ADR-0006](../adr/0006-parallel-groups-not-dag.md)

---

## 2. Current Behavior

- **No workflows-as-tools**: `StepDefinition.tools` (`crates/marklet-core/src/config/workflow.rs:49`) accepts registered tools (`bash`/`http`/`ts`/`mcp`) only. LLM wire tool names are mapped by `sanitize_wire_tool_name` (`crates/marklet-core/src/llm/genai_adapter.rs:385-408`).
- **Sequential fan-out & steps**: `StepType::Tool`, `StepType::Workflow`, and `StepType::Llm` execute `foreach` items one by one, and workflow steps execute strictly sequentially (`crates/marklet-core/src/engine/runner.rs:308-1703`). `concurrency` and `parallel` are rejected as `NOT_YET_SUPPORTED` in Phase 0.
- **Flat Evidence Log**: `RunContext.context_entries` (`crates/marklet-core/src/config/template.rs:22`) is `Vec<String>`, populated by `append_evidence_entry` (`runner.rs:2012-2036`) with `"[step_id #visit]\ntext"`. `lookup_path` (`template.rs:51`) recognizes only `context` (joining all entries with `"\n\n"`).
- **No prompt partials**: `parse_workflow_markdown` (`workflow.rs:407-432`) reads `## <step_id>` sections literally with no include syntax.
- **Single tools file**: `load_tools_file` (`crates/marklet-core/src/config/tools.rs:155-160`) reads `config/tools.yaml` only.

---

## 3. Target Syntax

Workflows as tools + Parallel Group + Evidence Selectors (`examples/composable-qa-workspace/workflows/issue_triage_loop.md`):
```yaml
---
name: issue_triage_loop
steps:
  - id: search_codebase
    type: tool
    parallel: gather
    max_visits: 2
    on_limit: synthesize_triage
    append_context: true
    tool: search_codebase
    args: { query: "{{state.next_query?}}", question: "{{input.question}}" }

  - id: query_logs
    type: tool
    parallel: gather
    append_context: true
    tool: query_service_logs
    args: { query: "{{state.next_query?}}", question: "{{input.question}}" }

  - id: maybe_lookup_jira
    type: workflow
    parallel: gather
    append_context: true
    workflow: jira_query_loop
    args: { question: "{{input.question}}" }

  - id: evaluate
    type: llm
    workflows: ["jira_query_loop", "diagram_generator"]
---

## evaluate
{{> ops/triage_guidelines}}

Latest log batch:
{{context.query_logs.last}}

All Jira findings:
{{context.maybe_lookup_jira}}
```

Fan-out concurrency:
```yaml
- id: dispatch_questions
  type: workflow
  foreach: "{{steps.filter_questions.output.questions}}"
  concurrency: 4
  checkpoint_key: "{{item.dedup_key}}"
  workflow: qa_intent_router
```

---

## 4. Semantics

### 4.1 Workflows Callable as LLM Tools (`workflows:`)

1. `StepDefinition` adds `workflows: Vec<String>` (valid only on `type: llm`; disallowed on other step types via `STEP_FIELD_NOT_ALLOWED`).
2. **Eligibility contract**: Every workflow listed in `workflows:` must exist and declare all three of: non-empty `description`, `input_schema`, and `output_schema`. Otherwise emit `NOT_CALLABLE_WORKFLOW` (Error) or `UNKNOWN_WORKFLOW` (Error).
3. **Wire exposure**: Each eligible workflow is exposed to the LLM as a tool definition with:
   - Wire name: `sanitize_wire_tool_name(&format!("wf.{wf_name}"))` (bidirectional map tracks `wf.<wf_name>` cleanly without colliding with MCP `<server>.<tool>` names).
   - Description: callee `ParsedWorkflow.description`.
   - Parameters: callee `ParsedWorkflow.input_schema`.
4. **Execution & accounting**:
   - Invoking a `wf.<name>` tool call executes a normal **Sub-workflow Call** (`depth + 1` bounded by `max_depth`, own `RunRecord` linked via `parent_trace_id`, tokens recorded to child and rolled into parent **Token Budget**, inner **Approval Gates** active).
   - Each call counts as one tool step against the `llm` step's `max_tool_steps`.
   - On child `Completed`, return the child's `final_output` string (JSON matching `output_schema`) as `role: "tool"` content.
   - On child `Failed`, return `"ERROR: <child_error>"` as `role: "tool"` content so the LLM can adapt.
   - On child `Rejected` or `Cancelled`, abort the `llm` step and end the parent run with `Rejected`/`Cancelled`.
5. **Trace**: `ToolCallTrace` adds `#[serde(default, skip_serializing_if = "Option::is_none")] pub child_trace_id: Option<String>` populated whenever the tool call invoked a workflow.

### 4.2 Fan-out `concurrency: N`

1. `StepDefinition` enables `concurrency: Option<usize>` (valid on Action Steps with `foreach`; default `1`).
2. Static rules:
   - Setting `concurrency` without `foreach` → `CONCURRENCY_WITHOUT_FOREACH` (Error).
   - `concurrency` outside `1..=16` → `INVALID_CONCURRENCY` (Error).
3. Runtime rules:
   - Items execute concurrently up to `N` in-flight (e.g., semaphore-bounded), each with its own `item` / `item_index` context clone and per-item `retry` / `timeout`.
   - Results aggregate into `items` in **original item index order** regardless of completion order.
   - **Checkpoints** commit immediately as each individual item succeeds.
   - `set_state` and `append_context` execute once after all items finish (if the step itself succeeds).
   - Multiple **Approval Gates** from concurrent items may be pending simultaneously.
   - Any item ending in `Rejected` or `Cancelled` triggers cancellation of all remaining in-flight items via a child `CancellationToken` and aborts the step/run as `Rejected` or `Cancelled`.

### 4.3 Parallel Groups (`parallel: <name>`)

Consecutive **Action Steps** sharing a non-empty `parallel: <name>` form one **Parallel Group**, governed by nine invariants:

1. **Contiguous**: A `parallel` group name cannot appear in non-contiguous steps (`PARALLEL_GROUP_NOT_CONTIGUOUS` Error). Single-member groups emit warning `PARALLEL_GROUP_SINGLE_MEMBER`.
2. **Action Steps only**: `branch` and `end` cannot declare `parallel` (`PARALLEL_GROUP_CONTROL_STEP` Error).
3. **Entry & exit**: Any jump target (`branch.cases`, `next`, `on_limit`, `on_error`) targeting a group member other than the **first** member fails validation with `PARALLEL_GROUP_JUMP_INTO_MIDDLE` (Error). When a group finishes, sequential execution continues at `last_member_index + 1` (unless routed via `on_error`).
4. **No per-member flow overrides**: Group members cannot set `next` or `terminal: true` (`PARALLEL_MEMBER_FLOW_FIELD` Error).
5. **No sibling output reads**: Group members cannot reference `steps.<sibling>.*` in `args`, `on`, `set_state`, or prompts (`PARALLEL_SIBLING_REFERENCE` Error). All members run against a pre-group snapshot of `RunContext` (so `steps.prev` inside any member refers to the step executed immediately before the group).
6. **Ordered state & evidence commit**: After all members complete, apply `set_state` and `append_context` in declaration order for completed members; record all members' outputs/errors/meta into `ctx.steps`, and set `last_output` / `last_output_step_id` from the last completed member in declaration order that produced output. Two members declaring the same key in `set_state` fails statically with `PARALLEL_STATE_KEY_CONFLICT` (Error).
7. **Failure routing**: If a member fails with a step-level failure (and no cancellation/rejection occurred), **allow all sibling members to finish** and commit outputs/state for completed siblings; then pick the **first failed member in declaration order** and follow its `on_error` (or fail the run if unset).
8. **Immediate abort on reject/cancel**: If any member hits **Approval Gate** rejection or cancellation, immediately cancel sibling members' child `CancellationToken` and abort the run as `Rejected` / `Cancelled`.
9. **Group-level Loop Budget**: `max_visits` and `on_limit` are allowed only on the **first** member (`PARALLEL_VISITS_ON_NON_FIRST` Error on later members). Entering the group checks `max_visits` on the first member (jumping to `on_limit` before starting any member if exceeded) and increments `ctx.step_visits` for **all** members.

Trace: `StepExecutionRecord` adds `#[serde(default, skip_serializing_if = "Option::is_none")] pub parallel_group: Option<String>`. Each member persists its own `StepExecutionRecord` and emits `StepStarted` / `StepFinished` events.

### 4.4 Evidence Log Selectors (`{{context.<step_id>[.last]}}`)

1. Change `RunContext.context_entries` (`template.rs:22`) to structured entries `{ step_id: String, visit: usize, text: String }` (or deserializable struct keeping trace compatibility).
2. `{{context}}`: formats every surviving entry as `"[<step_id> #<visit>]\n<text>"` joined by `"\n\n"` — **byte-identical** to current behavior.
3. `{{context.<step_id>}}`: filters surviving entries where `entry.step_id == step_id`, formatted as `"[<step_id> #<visit>]\n<text>"` joined by `"\n\n"`.
4. `{{context.<step_id>.last}}`: returns `<text>` of the latest surviving entry for `<step_id>` **without** the `"[<step_id> #<visit>]\n"` header.
5. If `<step_id>` has zero surviving entries (never appended or evicted by `max_context_chars`), both selectors return `""` (empty string), never a `MissingVariable` error.
6. Static check: if `<step_id>` in `{{context.<step_id>}}` or `{{context.<step_id>.last}}` does not exist in workflow `steps`, emit `UNKNOWN_CONTEXT_STEP` (Error).
7. Eviction policy (`max_context_chars` FIFO dropping oldest entry) is unchanged.

### 4.5 Prompt Partials (`{{> name}}`)

1. Syntax: `{{> partial_name}}` (trimmed name; subdirectories permitted, e.g. `{{> ops/triage_guidelines}}`; `..` path traversal or absolute paths rejected).
2. Resolution path: `<workspace>/prompts/<partial_name>.md`. Partial files are plain Markdown with **no YAML frontmatter**.
3. **Expansion order**: Partials are expanded **textually before** variable rendering (`render_string`), recursively up to nesting depth `5` (cycle tracked per inclusion stack).
4. **Allowed locations**: Only in prompt bodies (`## <step_id>` sections, single-prompt workflow body, and Phase 3 `type: input` prompt section). Using `{{> ...}}` inside YAML `args`, `set_state`, `on`, `foreach`, `checkpoint_key`, or `tools.yaml` emits `PARTIAL_NOT_ALLOWED_HERE` (Error).

### 4.6 Split Tool Config Files (`config/tools/*.yaml`)

1. Tool loading reads `config/tools.yaml` (if present) **plus** all `*.yaml` files directly inside `config/tools/` sorted lexicographically by filename (`ToolsYamlFile` schema: `tools` + `mcp_servers`).
2. Duplicate tool names (`ToolConfig.name`) or duplicate MCP server names (`McpServerConfig.name`) across files produce static error `DUPLICATE_TOOL_NAME` / `DUPLICATE_MCP_SERVER` naming both conflicting files.
3. Each loaded `ToolConfig` and `McpServerConfig` records its `source_file` (workspace-relative path, e.g. `"config/tools.yaml"` or `"config/tools/jira.yaml"`).
4. **Write-back**: Editing an existing tool or MCP server via the daemon API writes back to its `source_file`; creating a new tool/server defaults to `"config/tools.yaml"` unless `source_file` is specified.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `NOT_CALLABLE_WORKFLOW` | Error | Workflow listed in `llm.workflows` lacks `description`, `input_schema`, or `output_schema` | `Workflow \`{wf}\` in \`workflows\` of step \`{id}\` must declare \`description\`, \`input_schema\`, and \`output_schema\`` |
| `UNKNOWN_WORKFLOW` | Error | Workflow listed in `llm.workflows` does not exist in workspace | `Step \`{id}\` references unregistered sub-workflow \`{wf}\`` |
| `CONCURRENCY_WITHOUT_FOREACH` | Error | `concurrency` set on a step without `foreach` | `Step \`{id}\` sets \`concurrency\` without \`foreach\`` |
| `INVALID_CONCURRENCY` | Error | `concurrency` is outside `1..=16` | `Step \`{id}\` \`concurrency\` must be between 1 and 16` |
| `PARALLEL_GROUP_NOT_CONTIGUOUS` | Error | Same `parallel` group name appears in non-adjacent steps | `Parallel group \`{group}\` must span contiguous steps (step \`{id}\` is separated)` |
| `PARALLEL_GROUP_CONTROL_STEP` | Error | `parallel` set on `branch` or `end` step | `Control step \`{id}\` cannot join parallel group \`{group}\`` |
| `PARALLEL_GROUP_JUMP_INTO_MIDDLE` | Error | `next`, `cases`, `on_limit`, or `on_error` targets a non-first member of a parallel group | `Target \`{target}\` jumps into the middle of parallel group \`{group}\`; target first member \`{first}\` instead` |
| `PARALLEL_MEMBER_FLOW_FIELD` | Error | Parallel group member declares `next` or `terminal: true` | `Parallel group member \`{id}\` cannot declare \`next\` or \`terminal\`` |
| `PARALLEL_SIBLING_REFERENCE` | Error | Parallel group member references `steps.<sibling>.*` | `Parallel group member \`{id}\` cannot reference sibling \`{sibling}\` output` |
| `PARALLEL_STATE_KEY_CONFLICT` | Error | Two members in the same parallel group write the same key in `set_state` | `Parallel group \`{group}\` has conflicting \`set_state\` writes to key \`{key}\`` |
| `PARALLEL_VISITS_ON_NON_FIRST` | Error | Non-first member in a parallel group declares `max_visits` or `on_limit` | `Only first member \`{first}\` of parallel group \`{group}\` may set \`max_visits\` or \`on_limit\`` |
| `PARALLEL_GROUP_SINGLE_MEMBER` | Warning | A `parallel` group contains only one step | `Parallel group \`{group}\` has only one step (\`{id}\`)` |
| `UNKNOWN_CONTEXT_STEP` | Error | `{{context.<step_id>}}` or `{{context.<step_id>.last}}` references unknown step id | `Context selector references unknown step \`{step_id}\`` |
| `UNKNOWN_PARTIAL` | Error | `{{> name}}` file missing or invalid relative path | `Prompt partial \`{name}\` not found in prompts/` |
| `PARTIAL_CYCLE` | Error | Partial includes itself directly or transitively | `Circular prompt partial include detected: {cycle}` |
| `PARTIAL_DEPTH_EXCEEDED` | Error | Partial include depth exceeds `5` | `Prompt partial include depth exceeded maximum (5) at \`{name}\`` |
| `PARTIAL_NOT_ALLOWED_HERE` | Error | `{{> ...}}` used outside prompt sections | `Prompt partial syntax \`{{> ...}}\` is only allowed in prompt sections` |
| `DUPLICATE_TOOL_NAME` | Error | Same tool name appears across `config/tools.yaml` / `config/tools/*.yaml` | `Duplicate tool \`{name}\` defined in \`{file_a}\` and \`{file_b}\`` |
| `DUPLICATE_MCP_SERVER` | Error | Same MCP server name appears across tool YAML files | `Duplicate MCP server \`{name}\` defined in \`{file_a}\` and \`{file_b}\`` |

*(Remove the Phase 0 `NOT_YET_SUPPORTED` check for `concurrency` and `parallel`.)*

---

## 6. Runtime & Trace Changes

- `ToolCallTrace` adds `child_trace_id: Option<String>`.
- `StepExecutionRecord` adds `parallel_group: Option<String>`.
- `StepExecutionRecord` for concurrent fan-out items preserves index order in `output_json.items`.
- `RunContext` stores structured `EvidenceEntry` items (`step_id`, `visit`, `text`).
- Prompt rendering resolves `prompts/<name>.md` partials before `render_string` executes.

---

## 7. API / CLI Changes

- `GET /api/v1/workspaces/{id}/tools` includes `source_file` on each `ToolConfig` / `McpServerConfig` plus list of available tool config files (`config/tools.yaml`, `config/tools/*.yaml`).
- `GET/PUT /api/v1/workspaces/{id}/tools/raw?file=<path>` allows reading and saving individual split tool YAML files.
- `marklet check` validates partials (`prompts/`), split tools files, `llm.workflows`, `concurrency`, `parallel`, and `{{context.<step_id>}}` selectors.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `WorkflowStepInspector.tsx` (`llm`) | `workflows` multi-select | **Advanced** | Lists only workspace workflows declaring `description` + `input_schema` + `output_schema` |
| `WorkflowStepInspector.tsx` (Action Steps) | `concurrency` numeric input (`1..=16`) | **Advanced** | Shown alongside `foreach` inside `AdvancedSection` |
| `WorkflowStepInspector.tsx` (Action Steps) | `parallel` group name input | **Advanced** | Inside `AdvancedSection`; visual list/graph shows grouped badge |
| `ToolsMcpPage.tsx` (YAML tab) | Config file selector dropdown | **Basic** (within YAML tab) | Switches between `config/tools.yaml` and `config/tools/*.yaml` |

---

## 9. Migration

- Update `examples/composable-qa-workspace/workflows/issue_triage_loop.md` to use `parallel: gather` across `search_codebase`, `query_logs`, and `maybe_lookup_jira`.
- Remove Phase 0's `NOT_YET_SUPPORTED` guard for `concurrency` and `parallel`.
- Existing single `config/tools.yaml` setups remain 100% compatible.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Workflow-as-tool execution & trace | `crates/marklet-core/tests/engine_tests.rs` | `llm` step with `workflows: [helper]`; mock LLM emits `wf__helper` call | Child runs with `parent_trace_id`; `ToolCallTrace.child_trace_id` set; tokens count in parent budget |
| Workflow-as-tool graceful child failure | `engine_tests.rs` | `helper` fails with error; `llm` handles `ERROR: ...` tool message | `llm` receives `ERROR:` response and completes recovery reply |
| `NOT_CALLABLE_WORKFLOW` diagnostic | `engine_tests.rs` | Workflow missing `output_schema` listed in `llm.workflows` | Validation emits `NOT_CALLABLE_WORKFLOW` (Error) |
| Fan-out `concurrency` ordering & abort | `engine_tests.rs` | 4 items with varying delays + `concurrency: 3`; also case where item 1 rejects approval | Completed items aggregate in `[0,1,2,3]` order; rejection cancels in-flight items and ends run `rejected` |
| All `PARALLEL_*` validation codes | `engine_tests.rs` | Fixtures violating each of the 8 `PARALLEL_*` rules | Each diagnostic emits with exact code & severity |
| Parallel group failure routing & state order | `engine_tests.rs` | 3 members in `parallel: g`; member 2 fails with `on_error: recover`; member 1 & 3 succeed writing `set_state` | Member 1 & 3 finish and commit `set_state` in order; member 2 skips `set_state` and routes to `recover` |
| Evidence selectors & eviction | `engine_tests.rs` | Step `a` appends twice, `b` appends once; evict oldest entry via `max_context_chars` | `{{context.a}}` keeps surviving entries with headers; `{{context.a.last}}` returns bare latest text; evicted step returns `""` |
| Prompt partials include, cycle, depth & missing | `engine_tests.rs` | Workspace `prompts/style.md`, `prompts/a.md -> b.md -> a.md`, 6-deep chain, missing partial | Valid include expands before variables; cycle/depth/missing emit `PARTIAL_CYCLE`/`PARTIAL_DEPTH_EXCEEDED`/`UNKNOWN_PARTIAL` |
| Split tool config duplicate & write-back | `engine_tests.rs` + `daemon_tests.rs` | `config/tools/a.yaml` and `config/tools/b.yaml` share tool `foo`; also non-overlapping edit via API | Duplicate emits `DUPLICATE_TOOL_NAME`; editing tool from `b.yaml` writes back to `b.yaml` |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/workflow.rs`
- `crates/marklet-core/src/config/template.rs`
- `crates/marklet-core/src/config/tools.rs`
- `crates/marklet-core/src/llm/genai_adapter.rs`
- `crates/marklet-core/src/engine/events.rs`
- `crates/marklet-core/src/engine/runner.rs`
- `crates/marklet-core/src/store/turso.rs`
- `crates/marklet-core/tests/engine_tests.rs`
- `crates/marklet-daemon/src/routes.rs`, `crates/marklet-daemon/src/lib.rs`
- `crates/marklet-daemon/tests/daemon_tests.rs`
- `crates/marklet-cli/src/main.rs`
- `examples/composable-qa-workspace/workflows/issue_triage_loop.md`
- `src/store/types.ts`, `src/lib/workflowSerializer.ts`
- `src/components/workflow-builder/helpers.ts`, `WorkflowStepInspector.tsx`
- `src/pages/ToolsMcpPage.tsx`

---

## 12. Out of Scope

- Cross-workspace Scenario Packs (explicitly deferred).
- Trigger listeners and `type: input` steps (Phase 3).
- `workflows/<name>.test.yaml` suite (Phase 4).

---

## 13. Implementer's Choice

- Parallel execution synchronization mechanism in `runner.rs` (e.g., `tokio::task::JoinSet` vs `futures::stream::FuturesUnordered` + `Semaphore`), provided ordering and cancellation invariants in Section 4 hold.
- Internal representation of `ToolRegistry` source-file tracking map.
