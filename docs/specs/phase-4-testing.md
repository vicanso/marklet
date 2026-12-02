# Phase 4: Sealed-by-Default Workflow Testing & Regression Loop

## 1. Goal & Linked ADRs

Introduce declarative, sealed-by-default **Test Cases** (`workflows/<name>.test.yaml`), trace-to-test generation (`"Save as test case"`), CLI CI execution (`marklet test`), and automatic transitive caller test execution when a shared **Workflow** is saved.

- Linked ADRs: [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md)

---

## 2. Current Behavior

- **Heuristic LLM mock only**: `MockSmartProvider` (`crates/marklet-core/src/llm/mock.rs`) synthesizes generic structured JSON from schemas without deterministic per-step fixtures or error injection.
- **No test runner CLI**: `crates/marklet-cli/src/main.rs:38-91` exposes `serve`, `run`, `check`, `sessions`, `trace`, `approve`, and `mcp-demo` with no `test` subcommand.
- **No trace-to-test export or caller re-run**: `SessionsPage.tsx` inspects `RunDetail` with no export button, and `WorkflowsPage.tsx` (`handleSave`, `L214`) only saves Markdown and runs static validation.

---

## 3. Target Syntax

`workflows/<name>.test.yaml`:
```yaml
workflow: qa_intent_router        # optional; defaults to filename stem
cases:
  - name: routes jira questions
    input: { group: "g", question: "迭代进度？" }
    allow_real: []                # read-only tool names allowed to run unmocked
    allow_real_llm: false
    checkpoints: []               # optional pre-populated checkpoint keys
    mocks:
      tools:                      # apply at every call depth
        reply_wecom_group: { output: { ok: true } }
        query_jira:
          sequence:
            - error: "timeout"
            - output: { items: [] }
      steps:                      # llm/input steps; bare id = root, "<wf>/<step_id>" = nested
        classify_intent:
          output: { intent: jira_query, need_diagram: false, confidence: 0.9, reason: "x" }
        jira_query_loop/evaluate:
          sequence:
            - output: { satisfied: false }
            - output: { satisfied: true }
      workflows:                  # replace an entire sub-workflow at every depth
        diagram_generator: { output: { mermaid: "graph TD" } }
    expect:
      status: completed           # completed | failed | rejected | cancelled
      path: [classify_intent, run_scenario, deliver_reply]
      branches: { run_scenario: jira_query }
      approvals: [reply_wecom_group]
      output_schema_valid: true
      assertions:
        - { path: steps.classify_intent.output.intent, equals: jira_query }
        - { path: output, contains: "进度" }
        - { path: state.next_query, matches: "^.+$" }
```

---

## 4. Semantics

### 4.1 Test File Discovery

1. Test files reside alongside workflows at `workflows/<name>.test.yaml`.
2. If top-level `workflow:` is omitted, it defaults to `<name>` (the stem before `.test.yaml`).

### 4.2 Mock Resolution & Sequences

1. A **Mock** entry is one of:
   - `{ output: <Value> }` — succeeds returning `<Value>` (serialized to JSON string when text output is needed; kept as parsed JSON for structured steps/outputs).
   - `{ error: "<message>" }` — fails the call with `<message>` (subject to the step's `retry` and `on_error` rules).
   - `{ sequence: [entry1, entry2, ...] }` — returns entries in order of invocation; once exhausted, **repeats the last entry** on subsequent calls.
2. **Scope by mock map**:
   - `mocks.tools.<tool_name>`: applies at **all** call depths (root workflow and nested sub-workflows), covering both `type: tool` steps and `llm` tool-calling invocations.
   - `mocks.steps.<key>`: applies to `llm` and `input` steps (note: `input` step mocks require Phase 3). Bare `<step_id>` matches root workflow steps; `<workflow_name>/<step_id>` matches steps inside nested sub-workflows.
   - `mocks.workflows.<wf_name>`: short-circuits an entire **Sub-workflow Call** at **all** call depths (whether invoked via `type: workflow`, **Case Map**, or Phase 2 `llm.workflows:`).
3. Note on `llm` steps with `output_schema`: mocked `output` is validated against the step's `output_schema` (so malformed mock outputs still surface schema errors honestly).

### 4.3 Sealed-by-Default Isolation

| Target Type | Unmocked Behavior | Opt-out Mechanism |
| --- | --- | --- |
| Side-effecting tool (`require_approval: true`) | Refused immediately with runtime code `unmocked_side_effect_tool` (non-retryable) | **None** (`allow_real` containing it fails static check `ALLOW_REAL_SIDE_EFFECT`) |
| Read-only tool (`require_approval: false`) | Refused immediately with runtime code `unmocked_tool`: `"tool {X} is not mocked in case {Y} (add mocks.tools.{X} or allow_real: [{X}])"` (non-retryable) | List tool name in `allow_real: [...]` |
| `llm` step | Refused immediately with runtime code `unmocked_llm_step` (non-retryable) | Set `allow_real_llm: true` |
| `input` step (Phase 3) | Refused immediately with runtime code `unmocked_input_step` (non-retryable) | **None** (must appear in `mocks.steps`) |
| Sub-workflow (`type: workflow` or `llm.workflows:`) | Executes **for real**, inheriting parent `mocks`, `allow_real`, and `allow_real_llm` | Mock by name in `mocks.workflows` |
| **Approval Gate** | Never blocks or prompts; mocked call to a `require_approval: true` tool records approval request in test trace for `expect.approvals` | — |

*(Refusal runtime errors `unmocked_tool`, `unmocked_side_effect_tool`, `unmocked_llm_step`, and `unmocked_input_step` are non-retryable isolation failures that immediately fail the step/test case.)*

### 4.4 Store Isolation & Token Budget

1. Each test case executes against an **ephemeral in-memory / temporary `TursoStore`** seeded only with `case.checkpoints` (empty by default).
2. Test runs **never** write to the workspace's persistent sessions, runs, or checkpoints, and never appear in the UI Runs list (`SessionsPage`).
3. When `allow_real_llm: true` consumes real tokens, the runner updates the workspace's persistent **Token Budget** usage counter (and enforces budget limits) so real-LLM tests respect cost circuit breakers.

### 4.5 Expectations & Assertions

1. `expect.status`: must equal root `RunRecord.status` (`completed | failed | rejected | cancelled`).
2. `expect.path`: must equal the exact ordered list of root `StepExecutionRecord.step_id` values executed.
3. `expect.branches`: each `(step_id, expected_case)` must match `branch_decision.matched_case` recorded on that root step.
4. `expect.approvals`: list of tool names expected to trigger an **Approval Gate** across the root run and any real nested sub-workflows (compared as ordered sequence or exact set — verify exact ordered list of unique or chronological tool invocations: check equality of chronological list of approval-gated tool names invoked).
5. `expect.output_schema_valid`: when `true`, asserts root workflow declares `output_schema` and `final_output` validates against it (when `false`, asserts validation failed).
6. `expect.assertions`: evaluates `path` against root run context (`input.*`, `steps.*`, `state.*`, and `output` = root final output parsed as JSON if valid JSON else raw string) with operators:
   - `equals`: JSON structural equality (or string equality).
   - `contains`: substring match on stringified value (or array contains element).
   - `matches`: Rust `regex::Regex` match on display string.

### 4.6 `"Save as test case"` Generation

1. Invoked from any finished `RunDetail` in `SessionsPage.tsx`.
2. Appends a new case to `workflows/<root_workflow_file_stem>.test.yaml` (creating the file with `workflow: <root_workflow_name>` if missing).
3. **Generated fields**:
   - `name`: `"from run <first 8 chars of trace_id> <YYYY-MM-DD>"` (date from `run.started_at`, deduplicating with suffix ` (2)` etc. if already present).
   - `input`: `run.input_json`.
   - `mocks`: walk root run and all nested child runs (`parent_trace_id`) chronologically:
     - Every tool invocation (`type: tool` steps and `llm` `tool_calls`, skipping `wf.*` workflow-tool calls which expand via child runs) → `mocks.tools.<tool_name>` (single entry if called once; `sequence` in chronological order if called multiple times).
     - Every `llm` step output → `mocks.steps.<step_id>` (root) or `mocks.steps.<wf_name>/<step_id>` (nested), using `sequence` if visited multiple times.
     - Every `input` step submission (Phase 3) → `mocks.steps` identically.
     - Sub-workflows are **not** added to `mocks.workflows` so replay exercises real workflow composition.
   - `expect`: populates `status`, `path`, `branches`, `approvals`, and `output_schema_valid: true` if the workflow declares `output_schema`. **Generates zero text `assertions` by default.**

### 4.7 Dependent Tests on Save

1. Construct the workspace reverse call graph across `workflows/*.md` edges from:
   - `type: workflow` direct `workflow:` target
   - `type: workflow` **Case Map** `cases` values
   - `type: llm` `workflows:` list (Phase 2)
2. Whenever a workflow is saved in the workbench editor, debounce `1000ms` (`1s`), then automatically execute `.test.yaml` for the saved workflow **plus** all direct and transitive callers that have `.test.yaml` files (bounded to at most `4` workflow test files running concurrently).
3. `marklet check` and `/api/v1/workspaces/{id}/workflows/validate` remain strictly static and never run tests.

---

## 5. Static Validation

Integrated into `marklet check` and `/api/v1/workspaces/{id}/workflows/validate` when scanning `workflows/*.test.yaml`:

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `TEST_UNKNOWN_WORKFLOW` | Error | `workflow:` (or `mocks.workflows` key) names an unregistered workflow | `Test file \`{file}\` references unknown workflow \`{wf}\`` |
| `TEST_UNKNOWN_TOOL` | Error | `mocks.tools` or `allow_real` names an unregistered tool | `Test case \`{case}\` references unknown tool \`{tool}\`` |
| `TEST_UNKNOWN_STEP` | Error | `mocks.steps` or `expect.path`/`expect.branches` names a step id missing from target workflow | `Test case \`{case}\` references unknown step \`{step}\` in \`{wf}\`` |
| `TEST_INVALID_ASSERTION` | Error | Assertion has invalid `path`, missing operator (`equals`/`contains`/`matches`), or invalid regex in `matches` | `Test case \`{case}\` has invalid assertion: {reason}` |
| `ALLOW_REAL_SIDE_EFFECT` | Error | `allow_real` lists a tool configured with `require_approval: true` | `Test case \`{case}\` cannot list side-effecting tool \`{tool}\` in \`allow_real\`; mock it instead` |

---

## 6. Runtime & Trace Changes

- Engine accepts an optional `TestSandbox` (`MockOverlay` + isolated store + `approvals_triggered: Arc<Mutex<Vec<String>>>`).
- Side-effecting tools do not invoke `ApprovalBroker` inside a test; instead they record `tool_name` into `approvals_triggered` after checking `mocks.tools`.
- No persistent `RunRecord` / `StepExecutionRecord` rows are written during tests.

---

## 7. API / CLI Changes

- **CLI**: `marklet test [workflow] [--workspace <path>] [--case <name>] [--json]`
  - Exit code `0` if every matching case passes; `1` if any case fails or static validation fails.
  - Human output: `✓ <workflow> :: <case> (<N>ms)` or `✗ <workflow> :: <case> — <first failing expectation>`.
  - `--json` output: JSON array of `{ "workflow": string, "case": string, "passed": bool, "failures": string[], "duration_ms": number }`.
- **Daemon API**:
  - `GET /api/v1/workspaces/{id}/tests` — list test suites and cases in the workspace.
  - `POST /api/v1/workspaces/{id}/tests/run` — body `{ workflow?: string, case?: string, include_callers?: bool }`, returns `TestResult[]` (plus caller graph targets executed).
  - `POST /api/v1/workspaces/{id}/runs/{trace_id}/save-test` — generates and appends a Test Case to `workflows/<stem>.test.yaml`, returning `{ file, case_name }`.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `SessionsPage.tsx` (Run detail header) | `"Save as test case"` button | **Basic** | Enabled when run status is terminal (`completed`/`failed`/`rejected`/`cancelled`); shows toast/link to open workflow tests |
| `WorkflowsPage.tsx` (Workbench) | `"Tests"` panel / tab | **Basic** | Lists cases in `workflows/<name>.test.yaml` plus transitive caller results after save; pass/fail badges; click failed case to view failure details; manual `"Run tests"` button |

---

## 9. Migration

- Purely additive (`workflows/*.test.yaml`); existing workspaces with no test files pass `marklet test` cleanly (0 cases) or report no tests found with exit code `0` when invoked without target? Clarify explicitly: `marklet test` with 0 test cases exits `0` printing `"No test cases found"`; specifying `[workflow]` that has no `.test.yaml` exits `0` printing `"No test cases for <workflow>"`, unless `<workflow>` itself does not exist in the workspace (exit `1`).

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Sealed defaults for all categories | `crates/marklet-core/tests/engine_tests.rs` | Unmocked `require_approval` tool; unmocked read-only tool; unmocked `llm` step; `allow_real` containing side-effect tool | First three fail with `unmocked_side_effect_tool`, `unmocked_tool`, `unmocked_llm_step`; static check rejects `ALLOW_REAL_SIDE_EFFECT`; test runs absent from persistent store |
| `sequence` repeats last item | `engine_tests.rs` | 3-iteration loop calling tool with 2-item `sequence: [a, b]` | Calls receive `a`, `b`, `b` |
| Qualified nested step mocks (`<wf>/<step_id>`) | `engine_tests.rs` | Parent calls child `jira_query_loop`; mock `jira_query_loop/evaluate` | Nested `evaluate` step receives sequence outputs while parent uses its own mocks |
| Trace-to-test round-trip replay | `engine_tests.rs` + `daemon_tests.rs` | Execute real/mocked multi-step composed run → invoke save-test generator → run generated `.test.yaml` | Generated case passes (`status`, `path`, `branches`, `approvals`, `output_schema_valid`) with no text assertions |
| Caller regression caught on callee change | `engine_tests.rs` | Generate test on caller; edit callee Case Map so route diverges | Caller test fails on `expect.path` / `expect.branches` |
| CLI `marklet test` exit codes & `--json` | `crates/marklet-cli` integration test | Workspace with 1 passing + 1 failing case | Exit `1` overall; `--case <passing>` exits `0`; `--json` outputs structured array |
| Transitive caller dependency graph | `engine_tests.rs` / `daemon_tests.rs` | `A -> B` (Case Map) and `C -> B` (`llm.workflows:`) | Saving `B` triggers tests for `B`, `A`, and `C` |
| UI Save as test & Tests panel | `App.test.tsx` | Finished run detail + workflow editor save | `"Save as test case"` invokes API; workflow save refreshes `"Tests"` panel after 1s debounce |

---

## 11. Files to Touch

- New module `crates/marklet-core/src/testing/` (test YAML schema, static validator, mock overlay, trace-to-test generator, reverse call graph, runner)
- `crates/marklet-core/src/lib.rs`
- `crates/marklet-core/src/config/workflow.rs` (expose call-target extraction helper)
- `crates/marklet-core/src/engine/runner.rs`
- `crates/marklet-core/src/registry/mod.rs`
- `crates/marklet-core/tests/engine_tests.rs`
- `crates/marklet-daemon/src/routes.rs`, `crates/marklet-daemon/src/lib.rs`
- `crates/marklet-daemon/tests/daemon_tests.rs`
- `crates/marklet-cli/src/main.rs`
- `src/store/types.ts`, `src/store/appStore.ts`
- `src/pages/SessionsPage.tsx`, `src/pages/WorkflowsPage.tsx`
- `App.test.tsx`

---

## 12. Out of Scope

- Visual drag-and-drop mock builder inside `WorkflowVisualBuilder` (YAML/panel editing + trace export suffice).
- Mocking `type: input` steps until Phase 3 adds `StepType::Input` (wire `mocks.steps` support for `input` alongside Phase 3 or immediately if Phase 3 already landed).

---

## 13. Implementer's Choice

- Internal module layout of `crates/marklet-core/src/testing/` and whether `TestSandbox` hooks into `ToolRegistry`/`LlmProvider` via trait wrappers or optional fields on `ExecuteRunParams`.
- How `SessionsPage.tsx` surfaces confirmation feedback after `"Save as test case"` (toast vs inline banner with deep link to `WorkflowsPage`).
