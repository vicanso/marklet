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

**TypeScript Tool**:
A `type: ts` tool declared in `tools.yaml` exposing `export default async function (input, ctx)` with JSON Schema argument validation, optional Approval Gate, and structured JSON return values.
_Avoid_: Inline JS hook, Arbitrary script step

**Sandbox Runtime**:
The default pure-computation `runtime: sandbox` mode for a TypeScript Tool, executing stripped TypeScript inside embedded QuickJS with `ctx.hash` / `ctx.log`, hard memory and timeout limits, and zero filesystem, network, or subprocess access.
_Avoid_: Node worker, Unsafe eval

**Host Runtime**:
The `runtime: host` mode for a TypeScript Tool that spawns an external native TypeScript process (`bun` first, `node >= 22.6` fallback, overridable via `MARKLET_TS_RUNTIME`) with full local APIs and explicit `env:` secret injection and output redaction.
_Avoid_: Unrestricted shell environment, Browser bridge

**Schedule**:
A workspace-local cadence policy attached to a Workflow or Scheduled Job, evaluated top-to-bottom from ordered Schedule Rules in local machine time.
_Avoid_: Cron string, Timer, Trigger list

**Schedule Rule**:
A single entry inside a Schedule pairing optional weekday and half-open time-window constraints (`[start, end)`) with an interval or cron cadence and optional input overrides; the first matching rule governs execution.
_Avoid_: Time slot, Cron entry, Sub-schedule

**Scheduled Job**:
A standalone Bash, TypeScript, or Tool execution declared in `config/schedules.yaml` that runs on a Schedule without LLM orchestration.
_Avoid_: Cron script, Background task, Mini-workflow

**Managed Service**:
A long-running local background process declared in `config/schedules.yaml` (such as an MCP server) supervised by the daemon with a restart policy.
_Avoid_: Daemon plugin, Sidecar, Worker

**Token Budget**:
A workflow-scoped hard circuit breaker capping cumulative tokens over a rolling time window and/or a single run, distinct from a graceful Loop Budget.
_Avoid_: Quota, Rate limit, Loop limit
