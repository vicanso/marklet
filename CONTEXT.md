# Marklet

A local-first workflow workbench where composable Markdown workflows orchestrate tools, models, and human approvals.

## Language

**Workflow**:
A self-contained, executable Markdown specification that can run on its own or be composed inside another workflow.
_Avoid_: Pipeline, Playbook, Router, Handler

**Sub-workflow Call**:
An invocation of one Workflow from a step inside another Workflow, bounded by depth and step limits, returning its result to the caller.
_Avoid_: Nested flow, Child job, Sub-agent

**Run Context**:
The isolated working memory owned by a single Workflow execution, passed explicitly into Sub-workflow Calls and updated explicitly from their results.
_Avoid_: Global context, Shared blackboard

**Evidence Log**:
An append-only chronological record of findings accumulated across loop iterations inside a Run Context for reasoning and synthesis.
_Avoid_: Chat history, Scratchpad, Raw log

**Workflow State**:
Structured key-value facts persisted across loop iterations inside a Run Context for deterministic routing, flags, and deduplication.
_Avoid_: Session vars, Global variables

**Fan-out**:
Iterating over a list produced by an upstream step to run an isolated Sub-workflow Call or tool per item, collecting the results back to the caller.
_Avoid_: Map step, Bulk job, Parallel loop

**Loop Budget**:
A per-loop iteration cap paired with a fallback target step so an inconclusive loop degrades gracefully into a best-effort conclusion rather than failing the run.
_Avoid_: Step limit, Hard fuse, Timeout

**Checkpoint**:
A durable workflow-scoped record of already-processed item keys committed only after handling succeeds, preventing duplicate work across scheduled runs.
_Avoid_: Cursor file, Dedup cache, Offset

**Approval Gate**:
A human review pause required before a Workflow executes a side-effecting action such as sending messages or modifying external systems.
_Avoid_: Confirmation popup, Manual pause, Review step
