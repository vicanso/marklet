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

---

## Global Conventions

1. **Duration Strings**: All YAML duration strings across Marklet (`workflow.timeout`, `step.timeout`, `retry.backoff`, `triggers[].debounce`) share one parser supporting `<N>ms`, `<N>s`, `<N>m`, and `<N>h` (`parse_workflow_timeout` in `crates/marklet-core/src/config/workflow.rs` is extended to accept `ms` via a shared duration parser).
   - Workflow-level `timeout` minimum remains `10s` (maximum `24h` / `86400s`).
   - Step-level `timeout` minimum is `100ms` (maximum `24h`).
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
   - `make check` (`cargo check --workspace --tests`, `nsh check -v`, and `marklet check` on both `examples/starter-workspace` and `examples/composable-qa-workspace`) passes with zero errors.
   - `make test-rust` (`cargo test`) passes.
   - `make test-ui` (`nsh test` / `App.test.tsx`) passes.
   - Every acceptance test listed in the phase's Section 10 is implemented and passing.

---

## Master Decision Table (20 Decisions)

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
| 17 | Human Input Step | Add `type: input` Action Step with `form_schema`; pending runs remain in-memory with explicit UI restart warning | [ADR-0004](../adr/0004-unified-step-modifiers.md) | Phase 3 |
| 18 | Scheduled Job Merge | Remove **Scheduled Jobs**; represent scheduled scripts as single-`tool` Workflows with **Schedules** (`jobs:` auto-migrates); keep **Managed Services** | [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md) | Phase 3 |
| 19 | Sealed Test Cases | Declare `workflows/<name>.test.yaml` or generate from traces via `"Save as test case"`; side-effect tools never run real, read-only/LLM need opt-in | [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md) | Phase 4 |
| 20 | Regression & Triggers | Generated cases assert structure (`path`, `branches`, `approvals`, `output_schema`); `marklet test` runs suite; workflow save runs caller tests; `marklet check` stays static | [ADR-0008](../adr/0008-sealed-by-default-workflow-tests.md) | Phase 4 |

---

## Breaking Changes Summary

1. **Unwrapped sub-workflow outputs (Phase 0)**: `steps.x.output.output` and `steps.x.output.parsed` are removed with no compatibility shim. `steps.x.output` is the child output directly, and `workflow`/`trace_id`/`status` move to `steps.x.meta.*`.
2. **Case Map rename (Phase 0)**: `workflow_on` and `workflow_cases` are removed in favor of `on` and `cases`.
3. **Parallel Group member restrictions (Phase 2)**: Members of a `parallel` group cannot declare `next`, `terminal`, cross-reference sibling `steps.*` outputs, or write conflicting **Workflow State** keys.
4. **Scheduled Job removal (Phase 3)**: `jobs:` in `config/schedules.yaml` and `/api/v1/workspaces/{id}/scheduled-jobs*` routes are removed after automatic migration on workspace load.

---

## Explicitly Deferred

- **Scenario Packs**: Cross-workspace packaging of workflows, tools, and scripts (deferred to a dedicated future ADR covering versioning, namespacing, secrets, and approval ownership).
- **Resumable runs across daemon restart**: Durable checkpointing of mid-flight pending **Approval Gates** and **Human Input Steps** across process restarts is out of scope; UI displays an explicit restart warning.
- **Automatic LLM context compaction**: Explicitly out of scope per the original design doc; authors persist durable facts via `set_state`.
- **Full DAG scheduling (`needs:`)**: Rejected in favor of linear Markdown steps + jumps + **Parallel Groups** ([ADR-0006](../adr/0006-parallel-groups-not-dag.md)).
