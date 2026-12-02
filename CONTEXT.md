# Marklet

A local-first workflow workbench where composable Markdown workflows orchestrate tools, models, and human input with deterministic-first control flow.

## Language

### Workflows and steps

**Workflow**:
A self-contained, executable Markdown specification with optional input and output contracts that can run on its own, be composed inside another Workflow, or be offered to an LLM step as a callable tool. A Workflow that declares no steps is a single prompt.
_Avoid_: Pipeline, Playbook, Router, Handler, Scheduled Job

**Action Step**:
A step that performs work and produces an output by calling a tool, an LLM, another Workflow, or a person.
_Avoid_: Node, Task, Activity

**Control Step**:
A step that only decides where execution goes next (`branch`) or ends the run (`end`), producing no work of its own.
_Avoid_: Gateway, Router step

**Step Modifier**:
A cross-cutting behavior attached to a step — fan-out, checkpoint, retry, timeout, error route, state write, evidence append, loop budget, or parallel group — applied by the engine in one fixed order regardless of the step's type.
_Avoid_: Option, Flag, Decorator

**Case Map**:
The shared `on` + `cases` matching rule that resolves an expression to a target: a step inside a Control Step, or a Workflow or tool inside an Action Step.
_Avoid_: Switch, Dispatch table, Routing rules

**Sub-workflow Call**:
An invocation of one Workflow from a step inside another Workflow — directly, through a Case Map, or as a tool chosen by an LLM step — bounded by depth and step limits, returning the callee's declared output to the caller.
_Avoid_: Nested flow, Child job, Sub-agent

**Fan-out**:
Iterating over a list produced by an upstream step to run an isolated Action Step per item, optionally with bounded concurrency, collecting the per-item results back in original order.
_Avoid_: Map step, Bulk job, Parallel loop

**Parallel Group**:
A run of consecutive Action Steps sharing a group name that execute concurrently, are entered only at their first member, cannot read each other's outputs, and commit their state writes in declaration order once every member has finished.
_Avoid_: DAG, Concurrent block, Parallel branch

**Prompt Partial**:
A reusable workspace-level Markdown fragment included by name into step prompts.
_Avoid_: Snippet, Include file, System prompt

### Run memory

**Run Context**:
The isolated working memory owned by a single Workflow execution, passed explicitly into Sub-workflow Calls and updated explicitly from their results.
_Avoid_: Global context, Shared blackboard

**Evidence Log**:
An append-only chronological record of findings accumulated across loop iterations inside a Run Context for reasoning and synthesis, readable as a whole or per step.
_Avoid_: Chat history, Scratchpad, Raw log

**Workflow State**:
Structured key-value facts persisted across loop iterations inside a Run Context for deterministic routing, flags, deduplication, and keeping key conclusions safe from Evidence Log eviction.
_Avoid_: Session vars, Global variables

**Loop Budget**:
A per-loop iteration cap paired with a fallback target step so an inconclusive loop degrades gracefully into a best-effort conclusion rather than failing the run.
_Avoid_: Step limit, Hard fuse, Timeout

**Checkpoint**:
A durable workflow-scoped record of already-processed item keys committed only after handling succeeds, preventing duplicate work across repeated runs.
_Avoid_: Cursor file, Dedup cache, Offset

### Human involvement

**Approval Gate**:
A human review pause before a side-effecting tool call, in which the reviewer approves — optionally after editing the call's arguments — or rejects; rejection ends the run.
_Avoid_: Confirmation popup, Manual pause, Review step

**Human Input Step**:
An Action Step that pauses the run to collect structured data or a decision from a person through a form, whose submission becomes the step's output.
_Avoid_: Prompt user, Manual step, Approval

### Tools

**TypeScript Tool**:
A `type: ts` tool exposing `export default async function (input, ctx)` with JSON Schema argument validation, optional Approval Gate, and structured JSON return values.
_Avoid_: Inline JS hook, Arbitrary script step

**Sandbox Runtime**:
The default pure-computation `runtime: sandbox` mode for a TypeScript Tool, executing stripped TypeScript inside embedded QuickJS with `ctx.hash` / `ctx.log`, hard memory and timeout limits, and zero filesystem, network, or subprocess access.
_Avoid_: Node worker, Unsafe eval

**Host Runtime**:
The `runtime: host` mode for a TypeScript Tool that spawns an external native TypeScript process (`bun` first, `node >= 22.6` fallback, overridable via `MARKLET_TS_RUNTIME`) with full local APIs and explicit `env:` secret injection and output redaction.
_Avoid_: Unrestricted shell environment, Browser bridge

### Starting runs

**Schedule**:
A workspace-local, time-based cadence policy attached to a Workflow, evaluated top-to-bottom from ordered Schedule Rules in local machine time.
_Avoid_: Cron string, Timer, Trigger list

**Schedule Rule**:
A single entry inside a Schedule pairing optional weekday and half-open time-window constraints (`[start, end)`) with an interval or cron cadence and optional input overrides; the first matching rule governs execution.
_Avoid_: Time slot, Cron entry, Sub-schedule

**Trigger**:
An external event source — an inbound webhook or a local file change — that starts a Workflow run with the event mapped onto the Workflow's input contract. A Schedule is not a Trigger.
_Avoid_: Hook, Listener, Event subscription

**Managed Service**:
A long-running local background process (such as an MCP server) supervised by the daemon with a restart policy.
_Avoid_: Daemon plugin, Sidecar, Worker

### Guardrails

**Token Budget**:
A workflow-scoped hard circuit breaker capping cumulative tokens over a rolling time window and/or a single run, distinct from a graceful Loop Budget.
_Avoid_: Quota, Rate limit, Loop limit

### Testing

**Test Case**:
A declarative, replayable scenario for one Workflow pairing an input with Mocks and assertions on the execution path, declared outputs, and approvals; it can be generated from a recorded run.
_Avoid_: Fixture, Snapshot, Eval

**Mock**:
A stand-in result for a tool, LLM step, Sub-workflow Call, or Human Input Step inside a Test Case; anything not mocked is refused unless explicitly allowed, and side-effecting tools can never run for real in a test.
_Avoid_: Stub, Fake
