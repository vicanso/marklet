# Phase 9: Eval Suites, Actor Feedback & Knowledge Gaps

## 1. Goal & Linked ADRs

Close the quality-improvement loop for Q&A and data-query **Workflows** by introducing live read-only **Eval Suites** (`workflows/<name>.eval.yaml`) with side-effect interception and cross-run regression comparison, **Feedback** recording across Studio/API/`builtin.feedback`, and deterministic **Knowledge Gap** aggregation with human-approved **Knowledge Base** writes and Eval case capture.

- Prerequisites: Phases 7 and 8 (and Phase 6 for SQL assertions)
- Linked ADRs / Docs: [ADR-0011](../adr/0011-eval-suites-separate-from-tests.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md](../../DESIGN.md)

---

## 2. Current Behavior

- **Sealed structural tests only**: `crates/marklet-core/src/testing/` implements `workflows/<name>.test.yaml` for mocked path/branch/schema regression checks on save, with no live LLM/retrieval quality evaluation or LLM rubric judge.
- **No Feedback persistence**: `RunRecord` and `TursoStore` (`crates/marklet-core/src/store/turso.rs`) store no user ratings or corrections, and `crates/marklet-core/src/registry/builtins.rs` has no `builtin.feedback` tool.
- **No Knowledge Gap triage**: `OverviewPage.tsx` shows run/token metrics and services, with no aggregation of unanswered runs, citation errors, or negative **Feedback**, and no workflow to turn corrections into **Knowledge Base** documents or **Eval Suite** cases.

---

## 3. Target Syntax

Eval Suite (`examples/data-qa-workspace/workflows/refund_qa.eval.yaml`):
```yaml
workflow: refund_qa
description: "Quality benchmark for refund policy and SQL analytics"
judge_model: claude-sonnet          # optional; defaults to workspace default chat model
model: qwen-plus                    # optional override for all llm steps during eval
concurrency: 2                      # 1..=8, default 1
max_tokens: 200000                  # optional total suite token cap
defaults:
  actor:
    id: eval_tester
cases:
  - id: refund_eta
    input:
      question: "退款多久到账？"
    actor:
      id: zhangsan
    conversation:
      turns:
        - input: { question: "我想退货" }
          output: { answer: "请问您的支付方式是什么？" }
    inputs:                         # pre-filled Human Input Step payloads by step_id
      confirm_env: { ok: true }
    expect:
      status: completed
      citations_include:
        - connection: docs
          path: "refund.md"
      sql_result:
        connection: orders
        contains_row: { channel: "app", n: 37 }
      output_contains: ["3-5 个工作日"]
      output_matches:
        field: answer
        regex: "3[-–]5\\s*个工作日"
      output_equals:
        field: count
        value: 37
      side_effect_args:
        tool: reply_wecom_group
        contains: { group: "研发技术支持群" }
      judge:
        rubric: "Answer clearly states refund arrival SLA and cites the refund policy."
        pass_score: 0.7
```

Tool-driven Feedback (`builtin.feedback`):
```yaml
steps:
  - id: handle_reaction
    type: llm
    tools: [builtin.feedback]
```

---

## 4. Semantics

### 4.1 Eval Suite Discovery & Schema (`workflows/<name>.eval.yaml`)

1. Discovered under `workflows/*.eval.yaml`. Target workflow defaults to filename stem unless `workflow:` is specified (`EVAL_UNKNOWN_WORKFLOW` Error if unknown).
2. Validation rules:
   - `cases[].id` must be non-empty and unique per file (`EVAL_DUPLICATE_CASE_ID` Error).
   - `concurrency` must be in `1..=8` (`EVAL_INVALID_EXPECT` Error).
   - `judge_model`, if provided (or resolved default when any case uses `expect.judge`), must exist in `models.yaml` and have `kind: chat` (`EVAL_UNKNOWN_JUDGE_MODEL` Error).
   - Each case's `input` validates against target workflow `input_schema` (`EVAL_INPUT_SCHEMA_MISMATCH` Error).
   - Malformed `expect` criteria (empty regex, invalid `pass_score` outside `0.0..=1.0`, unknown `citations_include` / `sql_result` connection) emit `EVAL_INVALID_EXPECT` (Error).
3. **Never auto-runs on save**: Executed explicitly via `marklet eval`, CI, or Studio `"Run Evals"`.

### 4.2 Live Read Execution & Side-Effect Interception

1. **Real Reads & Real Models**: Executes real `llm` steps (applying `suite.model` override or CLI `--model` override when provided) and real read-only tools / `Connection` reads.
2. **Side-Effect Interception**:
   - Any tool with `require_approval: true`, any mutating `http` **Connection Tool**, and any `read_write` **Connection** write (`<c>.write`, `<c>.upsert`, `<c>.delete`) is **intercepted** in eval mode:
     - The **Approval Gate** is skipped.
     - The underlying tool / write does **not** execute.
     - The call (`tool`, redacted `arguments`) is recorded in `eval_intercepted_calls`.
     - The engine returns `{ "marklet_eval_blocked": true }` to the caller/LLM so the workflow finishes synthesizing its response cleanly.
3. **Human Input Steps**: When an eval reaches a `type: input` step, it consumes `case.inputs[step_id]`; if absent, the case fails immediately with `eval_input_required: human input step \`{step_id}\` has no value in case.inputs`.
4. **Budget & Trace Isolation**:
   - Eval runs execute with `origin: { kind: "eval" }`.
   - Traces are excluded from normal `Sessions` / `Runs` lists and workspace production stats, and are viewable per case inside the Evals UI.
   - Eval tokens **do not count** against the workflow's production `token_budget`, and instead count against optional `suite.max_tokens` (aborting remaining cases with `eval_token_cap_exceeded` when exceeded).

### 4.3 Assertions, Judge & Suite Comparison

1. **Expectation Checks** (all declared assertions in `expect:` must pass):
   - `status`: matches terminal `RunStatus` (defaults to `completed`).
   - `citations_include`: array of `{ connection, path?, doc_id? }`; checks that at least one resolved **Citation** on the run matches every specified filter.
   - `sql_result`: `{ connection, contains_row: Record<string, Value> }`; checks that at least one SQL **Source** / tool execution result on `connection` returned a row containing all specified key-value pairs.
   - `output_contains`: array of substrings expected in `final_output` (or stringified JSON).
   - `output_matches`: `{ field?, regex }`; regex match against `output_json[field]` (or `final_output` when `field` omitted).
   - `output_equals`: `{ field?, value }`; exact JSON equality against `output_json[field]` (or parsed `final_output`).
   - `side_effect_args`: `{ tool, contains: Value }`; checks that an intercepted side-effect call on `tool` contained all specified subset fields in its arguments.
   - `judge`: `{ rubric, pass_score }`; invokes `judge_model` with structured JSON output schema `{ score: number, reason: string }` over `{ input, sources, final_output, rubric }`; passes iff `0.0 <= score <= 1.0 && score >= pass_score`.
2. **Retention & Cross-Run Diff**:
   - Store up to the **latest `20`** suite execution summaries per `(workspace_id, workflow)` in Turso (`eval_runs`, `eval_case_results`), pruning older summaries automatically.
   - Comparing a suite run against the previous run classifies every case ID as: `regression` (`pass -> fail`), `fixed` (`fail -> pass`), `unchanged_pass`, `unchanged_fail`, or `new`.

### 4.4 Actor Feedback (`feedback` table & `builtin.feedback`)

1. **Feedback Record**: `{ id, workspace_id, run_id, rating: "up" | "down", correction?: string, actor: Actor, source: "studio" | "api" | "tool", created_at, resolved_at?: string }`, persisted in Turso table `feedback`. Multiple feedback entries per run are permitted.
2. **`builtin.feedback { run_id?, rating, correction? }`**:
   - Read-only / non-side-effecting **Built-in Tool** (explicitly listed in `llm` step `tools:`).
   - When `run_id` (`trace_id`) is omitted, resolves automatically to `conversation.last.run_id` from the active **Conversation**; if no active **Conversation** or last turn exists, fails with `feedback_run_unknown: run_id omitted without an active conversation turn`.
   - Records `source: "tool"` and the active **Actor**.

### 4.5 Knowledge Gaps

1. **Aggregation Window & Signals**: Computed over the last `30 days` across non-eval runs in the workspace that exhibit any of:
   - any step with `meta.empty == true`,
   - any step failing with a `citation_*` error, or
   - at least one unresolved `rating == "down"` **Feedback** record (`resolved_at IS NULL`).
2. **Deterministic Grouping**: Group matching runs by normalized `input_preview`: lowercase, strip Unicode punctuation, collapse whitespace to single spaces (**no LLM clustering**).
3. **Group Summary**: Returns `{ group_key, sample_question, count, signals: { empty, citation, down }, latest_correction?, latest_runs: [{ trace_id, workflow_name, started_at, actor, error?, feedback_id? }] }`.
4. **Remediation Actions**:
   - **Add to Eval Suite**: invokes `POST /api/v1/workspaces/{id}/evals/{workflow}/cases` (`{ run_id, case_id? }`) to append a prefilled case into `workflows/<name>.eval.yaml` (populating `input`, `actor`, `conversation` seed if applicable, `expect.status: completed`, and `citations_include` from the run's valid **Citations**).
   - **Write correction to knowledge base**: UI dialog lets the reviewer pick a `read_write` **Knowledge Base** **Connection**, edit `doc_id`, `title`, and Markdown `content` (pre-filled from `correction`), and confirm. Confirming acts as explicit human approval, calling `POST /api/v1/workspaces/{id}/connections/{name}/documents` (Phase 7) and marking the group's unresolved `down` feedback records `resolved_at = now`.
   - **Dismiss**: calls resolution endpoint setting `resolved_at = now` on the group's unresolved feedback / dismissing the gap marker without writing documents.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `EVAL_UNKNOWN_WORKFLOW` | Error | `workflows/<name>.eval.yaml` targets a workflow not present in workspace | `Eval suite \`{file}\` targets unknown workflow \`{wf}\`` |
| `EVAL_DUPLICATE_CASE_ID` | Error | Two cases in one `.eval.yaml` share the same `id` | `Duplicate eval case id \`{id}\` in \`{file}\`` |
| `EVAL_INVALID_EXPECT` | Error | Invalid `concurrency`, unknown connection in `citations_include`/`sql_result`, invalid regex, or `pass_score` outside `0..=1` | `Eval case \`{id}\` has invalid expectation: {reason}` |
| `EVAL_UNKNOWN_JUDGE_MODEL` | Error | `judge_model` (or fallback default model when `judge` is used) is missing or `kind != chat` | `Eval suite \`{file}\` references unknown or non-chat judge model \`{model}\`` |
| `EVAL_INPUT_SCHEMA_MISMATCH` | Error | Case `input` violates target workflow `input_schema` | `Eval case \`{id}\` input violates workflow \`{wf}\` input_schema: {reason}` |

---

## 6. Runtime & Trace Changes

- **`TursoStore`** (`crates/marklet-core/src/store/turso.rs`): add `eval_runs`, `eval_case_results`, and `feedback` tables (plus `gap_dismissals` or `resolved_at` flag on runs/feedback for 30-day Knowledge Gap triage).
- **`RunOrigin`**: recognize `"eval"` origin kind so run queries and token-budget aggregation cleanly isolate eval executions from production runs.
- **Runtime error codes**: `eval_token_cap_exceeded`, `eval_input_required`, `feedback_run_unknown`.

---

## 7. API / CLI Changes

- **Daemon HTTP API** (`crates/marklet-daemon/src/routes.rs`):
  - `GET /api/v1/workspaces/{id}/evals` (list discovered suites & diagnostics)
  - `POST /api/v1/workspaces/{id}/evals/{workflow}/run` (optional `{ case_id?, model? }`)
  - `GET /api/v1/workspaces/{id}/evals/{workflow}/results` (last 20 runs + diff summary)
  - `POST /api/v1/workspaces/{id}/evals/{workflow}/cases` (body `{ run_id, case_id? }`, prefilling case from trace)
  - `POST /api/v1/runs/{run_id}/feedback` (body `{ rating, correction? }`)
  - `GET /api/v1/workspaces/{id}/feedback`
  - `GET /api/v1/workspaces/{id}/knowledge-gaps`, `POST /api/v1/workspaces/{id}/knowledge-gaps/dismiss`
- **CLI** (`crates/marklet-cli/src/main.rs`):
  - Add `marklet eval [workflow] [--case <id>] [--model <name>] [--json] [--workspace <path>]` (exits `1` if any case fails or static eval diagnostics exist; `marklet check` validates `.eval.yaml` files statically without running them).

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `WorkflowsPage.tsx` / `WorkflowRunAndTestsPane.tsx` | `"Evals"` (`"评测"`) tab alongside `"Tests"` | **Basic** | Lists cases in `workflows/<name>.eval.yaml`, `"Run Evals"` button, overall pass rate, per-case `regression` / `fixed` diff badges against previous run, and expandable per-assertion details (`citations_include`, `sql_result`, `side_effect_args`, `judge` score & reason); enables `"Add to Eval Suite"` button in Phase 8 Chat mode |
| `RunExecutionView.tsx` | 👍 / 👎 + Correction form | **Basic** | Allows Studio operator to submit **Feedback** (`up`/`down` + optional correction text) and see existing feedback entries on the run |
| `OverviewPage.tsx` | `"Feedback & knowledge gaps"` (`"反馈与知识缺口"`) section | **Basic** | 30-day grouped **Knowledge Gaps** list with counts, signals (`empty`/`citation`/`down`), `"Add to Eval Suite"`, `"Write correction to knowledge base"` (connection picker + editable Markdown modal acting as explicit human approval), and `"Dismiss"` |
| `Sidebar.tsx` | `"Needs attention"` counter | **Basic** | Include unresolved `down` **Feedback** count alongside pending approvals and pending human inputs |

---

## 9. Migration

- Purely additive; add `examples/data-qa-workspace/workflows/refund_qa.eval.yaml` demonstrating `citations_include`, `sql_result`, `side_effect_args`, and `judge` assertions.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Side-effect interception & `side_effect_args` | `crates/marklet-core/tests/engine_tests.rs` | Eval case calling `require_approval` tool & `read_write` connection write | Approval gate skipped, zero real side effects occur, tool receives `{ "marklet_eval_blocked": true }`, `side_effect_args` passes |
| `citations_include` & `sql_result` assertions | `crates/marklet-core/tests/engine_tests.rs` | Eval case running SQL + Knowledge search against mocked LLM | Verifies cited doc path and SQL `contains_row` deterministically |
| LLM `judge` pass/fail | `crates/marklet-core/tests/engine_tests.rs` | Mocked `judge_model` returning `{ score: 0.8, reason }` vs `{ score: 0.4, reason }` (`pass_score: 0.7`) | First passes, second fails with judge reason |
| Cross-run regression comparison | `crates/marklet-core/tests/engine_tests.rs` | Persist Run 1 (case passes) then Run 2 (case fails) | Diff summary flags `regression` |
| CLI `marklet eval` exit codes & `--json` | `crates/marklet-cli/tests/cli_tests.rs` | Workspace with passing & failing eval cases | Exits `1` overall; `--case <passing>` exits `0`; `--json` returns structured report |
| Case capture from run (`POST .../cases`) | `crates/marklet-daemon/tests/daemon_tests.rs` | Completed run with `[S1]` citation → `POST .../evals/{wf}/cases` | Appends case with prefilled `input`, `actor`, and `citations_include` |
| `builtin.feedback` conversation fallback | `crates/marklet-core/tests/engine_tests.rs` | Call `builtin.feedback` omitting `run_id` inside active Conversation vs without Conversation | Resolves `conversation.last.run_id` when active; fails `feedback_run_unknown` when absent |
| Knowledge Gap grouping & KB write action | `crates/marklet-daemon/tests/daemon_tests.rs` | Runs with `meta.empty`, `citation_missing`, and normalized equivalent `down` questions; invoke KB write document endpoint | Groups equivalent questions accurately; KB write creates `<ingest_dir>/<doc_id>.md`, indexes it, and marks feedback resolved |
| Eval tab & Overview gaps UI | `App.test.tsx` | Render `"Evals"` tab, Run feedback controls, and Overview `"Feedback & knowledge gaps"` section | Controls, regression badges, and KB write dialog render and invoke expected store actions |

---

## 11. Files to Touch

- New module `crates/marklet-core/src/evals/` (schema, static validation, side-effect interceptor, assertions, LLM judge, diff comparison, runner)
- `crates/marklet-core/src/lib.rs`, `registry/builtins.rs` (`builtin.feedback`)
- `crates/marklet-core/src/engine/runner/` (eval interception hook, token/budget separation)
- `crates/marklet-core/src/store/turso.rs`, new `turso/evals_and_feedback.rs`
- `crates/marklet-daemon/src/routes.rs`, `routes/runs_and_schedules.rs`, `routes/workspaces_and_workflows.rs`, `state_runs_and_services.rs`
- `crates/marklet-cli/src/main.rs`, `commands.rs`
- `src/store/types.ts`, `src/store/workflowsAndTestsSlice.ts`, `src/store/runsAndEventsSlice.ts`, `src/store/appStore.ts`
- `src/components/Sidebar.tsx`, `src/components/RunExecutionView.tsx`, `src/pages/workflows/WorkflowRunAndTestsPane.tsx`, `src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewLiveSections.tsx`
- `examples/data-qa-workspace/workflows/refund_qa.eval.yaml`
- `App.test.tsx`, `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`, `crates/marklet-cli/tests/cli_tests.rs`

---

## 12. Out of Scope

- LLM-based semantic clustering of **Knowledge Gaps** (deterministic string normalization only).
- Automatic self-learning / automatic modification of **Knowledge Base** documents or prompts from **Feedback** without human confirmation.
- Automatic execution of **Eval Suites** on file save.

---

## 13. Implementer's Choice

- Internal layout of `crates/marklet-core/src/evals/` and whether side-effect interception hooks into `ExecuteRunParams` or an `EvalSandbox` task-local (mirroring `TestSandbox`).
- Exact Markdown formatting of the generated `"Write correction to knowledge base"` dialog preview prior to user confirmation.
