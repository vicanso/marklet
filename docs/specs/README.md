# Marklet Implementation Specifications

This directory is the **implementation source of truth** for transforming Marklet into a general-purpose, composable, and easy-to-adopt deterministic workflow workbench.

Document precedence when interpreting requirements:

1. **[CONTEXT.md](../../CONTEXT.md)** — Canonical domain glossary (what each concept is named and what terms to avoid).
2. **[docs/adr/](../adr/)** — Architectural Decision Records (why choices were made and what alternatives were rejected).
3. **docs/specs/** (this directory) — Exact syntax, validation rules, error codes, runtime semantics, API/CLI contracts, UI tier placement, and acceptance tests.

---

## Phase Dependency Graph

```mermaid
flowchart LR
    P0["Phase 0: Step Model Refactor (Breaking)"] --> P1["Phase 1: Ease of Use & Progressive Disclosure"]
    P0 --> P2["Phase 2: Composition & Parallelism"]
    P2 --> P3["Phase 3: Triggers & Human Input"]
    P0 --> P4["Phase 4: Sealed Workflow Testing"]
    P3 --> P5["Phase 5: Connections & TS Sandbox"]
    P4 --> P5
    P5 --> P6["Phase 6: Ad-hoc SQL & Actors"]
    P5 --> P7["Phase 7: Knowledge Base & Citations"]
    P6 --> P8["Phase 8: Scoped Conversation"]
    P7 --> P8
    P6 --> P9["Phase 9: Eval Suites & Feedback"]
    P7 --> P9
    P8 --> P9
    P9 --> P10["Phase 10: UX Overhaul"]
    P10 --> P11["Phase 11: Unattended Operations"]
    P11 --> P12["Phase 12: Hybrid A2A v1.0 & Ed25519 Hub"]
```

> **Cross-phase note**: Phase 4 (`workflows/<name>.test.yaml`) depends only on Phase 0 for core execution, except mocking **Human Input Steps** (`type: input`), which requires Phase 3. Implementers running Phase 4 before Phase 3 must implement tool/llm/workflow mocks immediately and add `input`-step mock support once `StepType::Input` lands in Phase 3.

---

## Phase Specs

| Phase | Spec | Linked ADRs / Docs | Key Deliverables |
| --- | --- | --- | --- |
| **Phase 0** | [phase-0-step-model.md](./phase-0-step-model.md) | [ADR-0004](../adr/0004-unified-step-modifiers.md), [ADR-0005](../adr/0005-workflow-output-contract.md) | Action/Control split, unified Step Modifier pipeline (`retry`, `timeout`, `on_error`, `foreach` on `llm`), `output_schema`, unwrapped sub-workflow outputs + `steps.x.meta`, unified Case Map, cross-workflow validation, breaking migrations |
| **Phase 1** | [phase-1-ease-of-use.md](./phase-1-ease-of-use.md) | [ADR-0007 §4](../adr/0007-merge-scheduled-jobs-into-workflows.md), [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure) | Workspace `default` model, single-prompt Workflows, `AdvancedSection` progressive disclosure, branch-case `"Then"` control + quick fixes, inferred tool `parameters`, tool `output_schema` + MCP `outputSchema` import |
| **Phase 2** | [phase-2-composition.md](./phase-2-composition.md) | [ADR-0005 §5](../adr/0005-workflow-output-contract.md), [ADR-0006](../adr/0006-parallel-groups-not-dag.md) | Workflows callable as tools (`workflows:`), `foreach` `concurrency`, Parallel Groups (9 invariants), `{{context.<step_id>[.last]}}`, Prompt Partials (`prompts/*.md`), split `config/tools/*.yaml` |
| **Phase 3** | [phase-3-triggers-and-human-input.md](./phase-3-triggers-and-human-input.md) | [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md), [CONTEXT.md](../../CONTEXT.md) | Event Triggers (`webhook`, `file_watch`), Approval argument editing, Human Input Step (`type: input`), Scheduled Job merge + `jobs:` auto-migration |
| **Phase 4** | [phase-4-testing.md](./phase-4-testing.md) | [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md) | `workflows/<name>.test.yaml`, sealed-by-default Mocks, `marklet test`, `"Save as test case"` from traces, dependent tests on save |
| **Phase 5** | [phase-5-connections-and-sandbox.md](./phase-5-connections-and-sandbox.md) | [ADR-0002](../adr/0002-typescript-tool-runtime.md), [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | `config/workspace.yaml` (`timezone`/`week_start`), `config/connections*.yaml` (`http`/`sql`/`files`), `type: sql`, **Built-in Tools**, **Connection Tools**, `Sources` (`meta.sources`), TS `ctx.conn`/`ctx.kv`/`ctx.run`/`ctx.signal`, relative `.ts` imports, Web globals, `marklet:std/*` (`jiff` time), `marklet types`, `"Tools & Connections"` UI |
| **Phase 6** | [phase-6-data-query.md](./phase-6-data-query.md) | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md), [ADR-0010](../adr/0010-conversation-scope-ownership.md) | Opt-in **Ad-hoc Query** (`<c>.describe`, `<c>.query`, 9 AST rules, `LIMIT` rewrite, invisible omitted columns), **Actor** (`config/actors.yaml`, `allowed_actors`, narrowing overrides), `steps.<id>.meta.empty`, SQL schema browser UI, `examples/data-qa-workspace` |
| **Phase 7** | [phase-7-knowledge-and-citations.md](./phase-7-knowledge-and-citations.md) | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | `kind: embedding` models, `knowledge` **Connections** (CJK BM25 + vector RRF, incremental sha256 index, file-backed `upsert`/`delete`), `citations: required \| optional` (`meta.citations`), `"Data Q&A assistant"` wizard, Chinese KB docs in `examples/data-qa-workspace` |
| **Phase 8** | [phase-8-conversation.md](./phase-8-conversation.md) | [ADR-0010](../adr/0010-conversation-scope-ownership.md) | Workflow `conversation:` policy, scope ownership by key-declaring layer (webhook/`workflow` step/API/Chat), `RunStatus::Queued` FIFO queue, `conversation_turns`, `{{conversation}}`, seeded test `conversation:`, Test Runner `"Chat"` mode |
| **Phase 9** | [phase-9-evals-and-feedback.md](./phase-9-evals-and-feedback.md) | [ADR-0011](../adr/0011-eval-suites-separate-from-tests.md) | `workflows/<name>.eval.yaml`, live read + intercepted side effects, LLM judge, 20-run regression diff, `marklet eval`, **Feedback** (`builtin.feedback` + Run UI), 30-day **Knowledge Gaps** with human-approved KB writeback |
| **Phase 10** | [phase-10-ux-overhaul.md](./phase-10-ux-overhaul.md) | [ADR-0012](../adr/0012-run-as-unit-and-run-origin.md), [DESIGN.md](../../DESIGN.md) | 4-item nav (`schedules` retired into Workflows Auto-run & Tools Background Services), slim Sidebar, **Run** + **Run Origin** (`debug`, `workflow_call`, retiring Session), workflow/step `title` + canonical step names, left-flow (Start/Output + flow rail + `"+"` picker) & right Configure \| Debug editor, Flow \| Tests \| Evals top tabs, goal-based New Workflow chooser, author-centric Overview, result-first Run detail |
| **Phase 11** | [phase-11-unattended-operations.md](./phase-11-unattended-operations.md) | [ADR-0014](../adr/0014-network-gated-schedules.md), [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md), [ADR-0016](../adr/0016-auto-run-suspension.md), [ADR-0017](../adr/0017-wall-clock-schedule-catch-up.md), [DESIGN.md](../../DESIGN.md) | Persisted wall-clock **Schedule** catch-up (`every` + opt-in cron `catch_up: true`), **Auto-run Suspension** (threshold 3, webhook `409`, streak-aware notifications), **Run Recovery** via **Run Journal** replay + 24h/7d waits + per-tool `approval_timeout` + executor lease, Overview triage queue (`Needs me` `Accordion`, `Problem workflows`, `Since last visit`), Tray/Sidebar/Run detail/Workflows UX |
| **Phase 12** | [phase-12-hybrid-a2a-hub.md](./phase-12-hybrid-a2a-hub.md) | [ADR-0018](../adr/0018-published-workflows-and-store-and-forward-relay.md), [ADR-0020](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md) | Local Ed25519 identity + dual-mode `EdDSA` JWT (`body_sha256`, two-stage offline replay) / static Bearer auth, A2A v1.0 discovery & challenge probe, unified WS+PKI Hub protocol (`marklet relay` + `cf-hub/` DO SQLite & Hibernation), `task_snapshots`, `900 KiB` relay cap, egress-filtered `200ms` LAN `HybridA2AClient`, `a2a_peers` workspace tools |

---

## Global Conventions

1. **Duration Strings**: All YAML duration strings across Marklet (`workflow.timeout`, `step.timeout`, `retry.backoff`, `triggers[].debounce`, `tool.approval_timeout`) share one parser supporting `<N>ms`, `<N>s`, `<N>m`, `<N>h`, and (where allowed) `<N>d` (`parse_duration_ms` / `parse_duration_ms_inner` in `crates/marklet-core/src/config/workflow/types.rs`).
   - Workflow-level `timeout` minimum remains `10s` (maximum `24h` / `86400s`).
   - Step-level `timeout` minimum is `100ms` (maximum `24h` for `tool`/`llm`/`workflow`; maximum `7d` with `<N>d` support for `type: input` from Phase 11).
   - Tool-level `approval_timeout` (Phase 11) minimum is `1s` (maximum `7d`, default `24h`).
   - `retry.backoff` minimum is `0ms` (`0s` allowed for immediate retry in tests; default `1s`).
   - `triggers[].debounce` minimum is `100ms` (default `1s`).
2. **Diagnostic & Runtime Error Codes**:
   - Static validation diagnostic codes (`WorkflowDiagnostic.code`) are `UPPER_SNAKE_CASE`.
   - Runtime error codes are `lower_snake_case` and stored in `StepExecutionRecord.error` (and `RunRecord.error` when propagating) with the prefix `"<code>: <message>"`.
3. **No Compatibility Shims**: Unless a spec explicitly prescribes a one-time migration (such as `config/schedules.yaml` `jobs:` in Phase 3), removed or renamed syntax is rejected with an `Error` diagnostic containing an exact migration hint.
4. **Full-Stack Schema Parity**: Every new YAML or config field must be wired through:
   - Rust config structs & parser (`crates/marklet-core/src/config/*.rs`)
   - TypeScript API mirror types (`src/store/types.ts`)
   - Markdown round-trip serializer (`src/lib/workflowSerializer.ts`)
   - Visual builder & dialogs (`src/components/workflow-builder/*`, `src/components/*`)
   - Starter templates (`crates/marklet-core/src/store/starter.rs`, `src/lib/workflowTemplates.ts`, `examples/`) where applicable
5. **Definition of Done (Every Phase)**:
   - `make check` (`cargo check --workspace --tests`, `nsh check -v`, and `marklet check` on `examples/starter-workspace`, `examples/composable-qa-workspace`, and—from Phase 6 onward—`examples/data-qa-workspace`) passes with zero errors.
   - `make test-rust` (`cargo test`) passes.
   - `make test-ui` (`nsh test` / `App.test.tsx`) passes.
   - Every acceptance test listed in the phase's Section 10 is implemented and passing.

---

## Master Decision Table (39 Decisions)

| # | Area | Decision Summary | Linked ADR / Doc | Phase |
| --- | --- | --- | --- | --- |
| 1 | Positioning | Target general scenarios while keeping deterministic-first orchestration and scoped LLM calls | [CONTEXT.md](../../CONTEXT.md) | Global |
| 2 | Step Model | Split into **Action Steps** and **Control Steps** sharing one orthogonal **Step Modifier** layer | [ADR-0004](../adr/0004-unified-step-modifiers.md) | Phase 0 |
| 3 | Modifier Order & Failure | Fixed outer-to-inner pipeline; per-attempt `timeout`; `foreach` item failures do not fail step; approval reject/cancel always aborts | [ADR-0004](../adr/0004-unified-step-modifiers.md) | Phase 0 |
| 4 | Output Contract & Unwrap | Optional workflow `output_schema`; unwrap `steps.x.output` (move metadata to `steps.x.meta.*`); cross-workflow static checks | [ADR-0005](../adr/0005-workflow-output-contract.md) | Phase 0 |
| 5 | Case Map Unification | Rename `workflow_on`/`workflow_cases` to `on`/`cases`; share **Case Map** across `branch`, `workflow`, and `tool`; disallow on `llm` | [ADR-0005](../adr/0005-workflow-output-contract.md) | Phase 0 |
| 6 | Workflows as Tools | Allow `llm` steps to invoke eligible workflows (`description` + `input_schema` + `output_schema`) via `workflows:` under `max_tool_steps` and `max_depth` | [ADR-0005](../adr/0005-workflow-output-contract.md) | Phase 2 |
| 7 | Fan-out Concurrency | Add `concurrency: N` (1..=16, default 1) on `foreach`, aggregating in original order and committing **Checkpoints** per successful item | [ADR-0006](../adr/0006-parallel-groups-not-dag.md) | Phase 2 |
| 8 | Parallel Groups | Contiguous `parallel: <name>` **Action Steps** execute concurrently under 9 static and runtime invariants | [ADR-0006](../adr/0006-parallel-groups-not-dag.md) | Phase 2 |
| 9 | Progressive Disclosure | Two-tier Basic/Advanced disclosure per editing surface; auto-expand with configured count when non-default; no global expert toggle | [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure) | Phase 1 |
| 10 | Safety Options Visible | Safety-critical fields (e.g., `require_approval`) always remain in the Basic tier | [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure) | Phase 1 |
| 11 | Minimal Authoring Path | Workspace `default` model in `models.yaml`; `branch` `"Then"` control in Basic; body-only `.md` is a single-prompt Workflow | [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md), [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure) | Phase 1 |
| 12 | Lightweight Tools | Infer `parameters` from `{{placeholders}}`; support tool `output_schema`; auto-import MCP `outputSchema` | [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure) | Phase 1 |
| 13 | Fine-Grained Reuse | Add workspace `prompts/*.md` **Prompt Partials** (`{{> name}}`) and split `config/tools/*.yaml` files (duplicate-name static error) | [CONTEXT.md](../../CONTEXT.md) | Phase 2 |
| 14 | Evidence Selectors | Keep one **Evidence Log** and add per-step reads `{{context.<step_id>}}` and `{{context.<step_id>.last}}` | [CONTEXT.md](../../CONTEXT.md) | Phase 2 |
| 15 | Event Triggers | Add workflow `triggers:` (`webhook` and `file_watch`) alongside **Schedule**, feeding one validated run entry point | [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md) | Phase 3 |
| 16 | Editable Approval Args | Reviewers can edit tool arguments during an **Approval Gate**, re-validating against `parameters` and recording original vs. edited args in traces | [CONTEXT.md](../../CONTEXT.md) | Phase 3 |
| 17 | Human Input Step | Add `type: input` Action Step with `form_schema`; originally in-memory in Phase 3, upgraded to durable **Run Recovery** in Phase 11 ([ADR-0015](../adr/0015-run-recovery-via-journal-replay.md)) | [ADR-0004](../adr/0004-unified-step-modifiers.md) | Phase 3 / 11 |
| 18 | Scheduled Job Merge | Remove **Scheduled Jobs**; represent scheduled scripts as single-`tool` Workflows with **Schedules** (`jobs:` auto-migrates); keep **Managed Services** | [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md) | Phase 3 |
| 19 | Sealed Test Cases | Declare `workflows/<name>.test.yaml` or generate from traces via `"Save as test case"`; side-effect tools never run real, read-only/LLM need opt-in | [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md) | Phase 4 |
| 20 | Regression & Triggers | Generated cases assert structure (`path`, `branches`, `approvals`, `output_schema`); `marklet test` runs suite; workflow save runs caller tests; `marklet check` stays static | [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md) | Phase 4 |
| 21 | Q&A / Data-Query Positioning | Keep deterministic-first orchestration while empowering constrained `llm` tool use (option C) for Q&A and data queries | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | Global |
| 22 | Connection Layer | Three-layer Rust-brokered capability model: workspace **Connections** (`http`/`sql`/`files`/`knowledge`) → declarative/**Connection Tools** → sandbox `ctx.conn(name)` | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | Phase 5 |
| 23 | Sandbox `ctx` Boundary | Expose brokered IO (`conn`, TTL-required `kv`, `fetch`) and read-only `run`/`signal`; prohibit `ctx.callTool()`, `ctx.llm()`, and direct **Workflow State** mutation | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | Phase 5 |
| 24 | Ad-hoc SQL Opt-In | Allow **Ad-hoc Queries** only on opt-in `read` SQL connections under 9 `sqlparser` AST rules, table/column allowlists, outer `LIMIT`, read-only tx, and `allowed_actors` | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | Phase 6 |
| 25 | Column Invisibility | Columns omitted from `adhoc.tables.*.columns` are completely invisible rather than masked | [ADR-0009](../adr/0009-connections-brokered-capability-layer.md) | Phase 6 |
| 26 | Sandbox Modules & Globals | Allow workspace-relative `.ts` imports and `marklet:std/*` plus Web standard globals (`URL`, `TextEncoder`, `crypto`, `structuredClone`, bounded timers); disallow npm | [CONTEXT.md](../../CONTEXT.md) | Phase 5 |
| 27 | `jiff` Time & Workspace Zone | Back `marklet:std/time` (Temporal-style subset) and `builtin.now` with Rust `jiff`; configure workspace `timezone` and `week_start` in `config/workspace.yaml` | [CONTEXT.md](../../CONTEXT.md) | Phase 5 |
| 28 | Built-in & Connection Tools | Provide `builtin.*` and `<connection>.<op>` tools; keep both unexposed to `llm` steps unless explicitly listed in `tools:` | [CONTEXT.md](../../CONTEXT.md) | Phase 5 |
| 29 | Hybrid Knowledge Base | Always run CJK-capable BM25, add cosine vector recall when `embedding_model` is set (RRF `k=60`), and back writes (`upsert`/`delete`) with Markdown files in `ingest_dir` | [CONTEXT.md](../../CONTEXT.md) | Phase 7 |
| 30 | Sources & Citations | Record root-run sequential **Sources** (`S<n>`, `meta.sources`) starting in Phase 5; enforce `[S<n>]` **Citations** (`citations: required \| optional`) in Phase 7 | [CONTEXT.md](../../CONTEXT.md) | Phase 5 / 7 |
| 31 | Actor & Access Control | Resolve **Actor** across triggers/calls/CLI, add `config/actors.yaml` groups and workflow `allowed_actors` (`local` exempted), with narrowing-only `workflow` step overrides | [ADR-0010](../adr/0010-conversation-scope-ownership.md) | Phase 6 |
| 32 | Conversation Ownership | Scope **Conversation** to whichever layer declares the key (`webhook`, `workflow` step, API, Chat); append `input + declared output` on `Completed` only; serialize FIFO (`Queued`) | [ADR-0010](../adr/0010-conversation-scope-ownership.md) | Phase 8 |
| 33 | Eval Suites | Separate live read-only **Eval Suites** (`workflows/<name>.eval.yaml`) from sealed **Test Cases**, intercepting side-effect calls without executing them | [ADR-0011](../adr/0011-eval-suites-separate-from-tests.md) | Phase 9 |
| 34 | Feedback & Knowledge Gaps | Capture **Feedback** (`up`/`down` + `builtin.feedback`) and aggregate 30-day **Knowledge Gaps** deterministically with human-approved KB writeback and Eval capture | [CONTEXT.md](../../CONTEXT.md) | Phase 9 |
| 35 | Tools & Connections UI | Rename `"Tools & MCP"` to `"Tools & Connections"` (4 tabs, no extra sidebar item) and surface Chat mode, SQL browser, Citation chips, Evals tab, and Overview Gaps | [DESIGN.md](../../DESIGN.md) | Phase 5–9 |
| 36 | Wall-Clock Schedule Catch-Up | Persist per-**Schedule Rule** wall-clock `last_fire_at` in `state.db`; overdue `every` catches up once, cron skips by default with opt-in `schedule.catch_up: true`, bounded by rule windows and `schedule.network` | [ADR-0017](../adr/0017-wall-clock-schedule-catch-up.md), [ADR-0014](../adr/0014-network-gated-schedules.md) | Phase 11 |
| 37 | Auto-Run Suspension | Machine-local **Auto-run Suspension** after 3 consecutive failed automatic **Runs** (`schedule` skip, `webhook` `409`, `file_watch` skip + recorded event); lifted only by resume or successful manual **Run**; streak-aware notifications (1st notify, 2nd silent, 3rd Suspended) | [ADR-0016](../adr/0016-auto-run-suspension.md) | Phase 11 |
| 38 | Run Recovery & Executor Lease | 24h default / 7d max waits + per-tool `approval_timeout`; active-execution-time timeouts; ephemeral **Run Journal** keyed by deterministic call position (deleted when root **Run** ends); 10s/30s executor lease replacing `recover_orphaned_runs`; `replay_diverged` & `interrupted_side_effect_unknown`; permanent recovery events on **Run** | [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) | Phase 11 |
| 39 | Unattended Operations Triage UX | Reorder Overview as triage queue (`Needs me` `Accordion`, state-derived `Problem workflows`, `Since last visit` + `last_overview_visit_at`, `Quality`, collapsed `Healthy auto-runs`, `Usage & cost`); Tray & Sidebar problem hierarchy; Run detail deadlines, recovery marker, and side-effect re-run `AlertDialog` | [DESIGN.md](../../DESIGN.md) | Phase 11 |

---

## Breaking Changes Summary

1. **Unwrapped sub-workflow outputs (Phase 0)**: `steps.x.output.output` and `steps.x.output.parsed` are removed with no compatibility shim. `steps.x.output` is the child output directly, and `workflow`/`trace_id`/`status` move to `steps.x.meta.*`.
2. **Case Map rename (Phase 0)**: `workflow_on` and `workflow_cases` are removed in favor of `on` and `cases`.
3. **Parallel Group member restrictions (Phase 2)**: Members of a `parallel` group cannot declare `next`, `terminal`, cross-reference sibling `steps.*` outputs, or write conflicting **Workflow State** keys.
4. **Scheduled Job removal (Phase 3)**: `jobs:` in `config/schedules.yaml` and `/api/v1/workspaces/{id}/scheduled-jobs*` routes are removed after automatic migration on workspace load.

---

## Explicitly Deferred

- **Scenario Packs**: Cross-workspace packaging of workflows, tools, and scripts (deferred to a dedicated future ADR covering versioning, namespacing, secrets, and approval ownership).
- **Resumable runs across daemon restart**: No longer deferred — implemented in Phase 11 per [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) (**Run Recovery** via **Run Journal** replay); pending **Approval Gates** and **Human Input Steps** survive daemon restarts with 24h default / 7d max wait windows and active-execution-time timeouts.
- **Automatic LLM context compaction**: Explicitly out of scope per the original design doc; authors persist durable facts via `set_state`.
- **Full DAG scheduling (`needs:`)**: Rejected in favor of linear Markdown steps + jumps + **Parallel Groups** ([ADR-0006](../adr/0006-parallel-groups-not-dag.md)).
- **Built-in IM Trigger adapters / IM Connection kind**: Enterprise chat platforms (WeCom, Lark, Slack) stay outside the core engine via `webhook` **Triggers** and polling fan-out **Workflows** ([ADR-0010](../adr/0010-conversation-scope-ownership.md)).
- **Row-level SQL security**: Automatic tenant/user `WHERE` rewriting for **Ad-hoc Queries** is deferred in favor of `allowed_actors` plus strict table/column allowlists ([ADR-0009](../adr/0009-connections-brokered-capability-layer.md)).
- **Sensitive-column masking in SQL results**: Omitted columns remain completely invisible rather than masked.
- **`ctx.callTool()` and `ctx.llm()` inside TS tools**: Kept out of sandbox scripts so orchestration, **Approval Gates**, and **Token Budgets** remain explicit in Markdown **Workflows**.
- **`npm` inside Sandbox Runtime**: Package dependencies stay in **Host Runtime** tools.
- **`Host Runtime` `ctx.conn` and `ctx.kv`**: Deferred beyond Phase 5 (`Host Runtime` receives `ctx.run` and `ctx.signal` only).
- **ClickHouse SQL driver**: Deferred; use HTTP **Connections** / `type: http` tools against ClickHouse HTTP interfaces.
- **Migrating Schedule rules from `chrono` to `jiff`**: **Schedules** remain evaluated in local machine time via `chrono`.
- **Chart rendering (`builtin.render_chart`) & `builtin.web_search`**: Deferred beyond `builtin.render_table` and `builtin.web_fetch`.
- **LLM clustering of Knowledge Gaps**: **Knowledge Gaps** aggregate strictly via normalized question strings.
- **Automatic learning from Feedback**: **Knowledge Base** writes and **Eval Suite** additions always require explicit human confirmation.
