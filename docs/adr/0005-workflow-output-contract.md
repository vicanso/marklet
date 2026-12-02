# ADR-0005: Workflow Output Contract and Unwrapped Sub-workflow Results

## Status
Accepted (2026-12-02)

## Context
**Workflows** declared `input_schema` but no `output_schema`, and `workflow` steps wrapped child outputs in `{workflow, trace_id, status, output, parsed}` (forcing callers to write `steps.x.output.output`), mixing engine metadata into data paths and blocking cross-workflow static checks. Separate `branch` and `workflow_on`/`workflow_cases` syntaxes also split routing semantics.

## Decision
1. **Workflow `output_schema`**: **Workflows** may declare an optional `output_schema` symmetric with `input_schema`. Static validation checks compatibility of `terminal` and `end` step outputs against it, and runtime validates the final output; a violation fails the callee and surfaces to the caller as a step-level failure (routable via `on_error`).
2. **Unwrapped Outputs and `steps.x.meta`**: A `workflow` step's `steps.x.output` holds the callee's output directly (parsed as JSON when valid), while `workflow`, `trace_id`, and `status` move to `steps.x.meta.*`. **Fan-out** `items[].output` is unwrapped identically.
3. **Cross-Workflow Static Validation**: Caller `args` must satisfy the callee's `input_schema` required fields, and `steps.x.output.field` references are checked against the callee's `output_schema`. Under a **Case Map**, a referenced field must exist in every candidate **Workflow** that declares `output_schema`, otherwise static validation emits a warning.
4. **Unified Case Map**: `workflow_on` and `workflow_cases` are renamed to `on` and `cases`, sharing `branch` matching semantics (`default`, `__empty__`, `__non_empty__`). **Case Maps** are supported on `branch` (target = step id), `workflow` (target = **Workflow** name), and `tool` (target = tool name), and disallowed on `llm`.
5. **Workflows Callable by LLM Steps**: `llm` steps may list `workflows: [...]` (separate from `tools:` to avoid colliding with MCP `server.tool` namespaces). Only **Workflows** declaring `description`, `input_schema`, and `output_schema` qualify. Each call executes as a normal **Sub-workflow Call** (`max_depth`, child `RunRecord` with `parent_trace_id`, tokens charged to the parent **Token Budget**, inner **Approval Gates** preserved) and counts toward `max_tool_steps`.

## Alternatives Considered
- **Keep the wrapper on `steps.x.output`**: Rejected because metadata leaks into data expressions and prevents uniform output contracts across `tool`, `llm`, and `workflow` steps.
- **Keep a separate `workflow_on` routing syntax**: Rejected to eliminate two competing routing dialects.

## Consequences
- **Breaking change**: `steps.x.output.output`, `steps.x.output.parsed`, and `workflow_on`/`workflow_cases` are removed without a compatibility shim (the project is 0.1.0 and local-first); static diagnostics suggest the exact migration path.
- Implementation spec: [docs/specs/phase-0-step-model.md](../specs/phase-0-step-model.md) and [docs/specs/phase-2-composition.md](../specs/phase-2-composition.md)
