# ADR-0004: Unified Step Modifiers and Failure Semantics

## Status
Accepted (2026-12-02)

## Context
`StepDefinition` grew as a flat collection of fields where `foreach` and `checkpoint_key` worked only on `tool` and `workflow` steps, `set_state` and `append_context` were duplicated per step type inside `runner.rs`, and steps had no uniform `retry`, `timeout`, or error-routing primitives.

## Decision
1. **Action vs. Control Step Split**: Steps divide into **Action Steps** (`tool`, `llm`, `workflow`, `input`) and **Control Steps** (`branch`, `end`).
2. **Uniform Step Modifiers**: **Action Steps** share one **Step Modifier** set (`foreach` + `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `set_state`, `append_context`, `max_visits`/`on_limit`, and `parallel`), while **Control Steps** accept only `set_state` and `max_visits`/`on_limit`. **Human Input Steps** (`input`) accept only `timeout`, `on_error`, `set_state`, and `max_visits`/`on_limit` (no `foreach` or `retry`). YAML syntax remains flat and backward-compatible for existing modifier fields.
3. **Fixed Outer-to-Inner Pipeline**: Every step runs modifiers in one order:
   1. Check `max_visits` (if exceeded, jump to `on_limit` without running the action).
   2. Expand `foreach` (absent `foreach` executes as a single item).
   3. Per item: hit **Checkpoint** → mark `skipped`; otherwise evaluate `retry(timeout(action))`; on success, commit **Checkpoint**.
   4. Aggregate output (single-item step = the action's output; `foreach` step = `{items, processed, skipped, failed}`).
   5. On step-level failure → jump to `on_error`, or fail the run if unset.
   6. On success → apply `set_state` (**Workflow State**) and `append_context` (**Evidence Log**).
4. **Per-Attempt `timeout`**: `timeout` bounds each individual retry attempt rather than cumulative retries; overall wall-clock time is bounded by the **Workflow**-level `timeout`.
5. **Item Failure vs. Step Failure**: Inside **Fan-out**, a failed item records its error in `items` and increments `failed` without failing the step; callers branch on `steps.x.output.failed`. `on_error` catches step-level failures only (template rendering errors, non-list `foreach` sources, or `output_schema` violations).
6. **Human Decisions Are Final**: **Approval Gate** rejections and run cancellations are never retried, never routed to `on_error`, and immediately end the run.

## Alternatives Considered
- **Block-structured `foreach` with nested `do:` sub-steps**: Rejected because nested blocks hurt Markdown readability, and multi-step per-item logic is already expressed cleanly by **Fan-out** into a **Sub-workflow Call** per ADR-0001.
- **Point fixes (e.g., enabling `foreach` on `llm` only)**: Rejected because it leaves per-step-type modifier duplication intact in the runner.

## Consequences
- `runner.rs` collapses five per-step-type modifier paths into one shared execution pipeline, and future **Step Modifiers** are implemented once.
- Implementation spec: [docs/specs/phase-0-step-model.md](../specs/phase-0-step-model.md)
