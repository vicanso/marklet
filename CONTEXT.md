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

**LLM Step**:
An Action Step where a model produces an output from a prompt.
_Avoid_: Prompt node, Model step, AI node

**Tool Step**:
An Action Step that invokes one tool.
_Avoid_: Function step, Action call

**Workflow Step**:
An Action Step that performs a Sub-workflow Call.
_Avoid_: Subflow, 子流, Child step

**Branch**:
A Control Step that routes execution via a Case Map.
_Avoid_: Switch, Gateway, Router step

**End**:
A Control Step that ends the Run with a declared result.
_Avoid_: Static end, 静态结束, Stop step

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

**Built-in Workflow**:
A read-only system Workflow shipped with Marklet and available in every workspace without living in its workflow files, executed as a normal Run with engine-only capabilities that ordinary Workflows cannot invoke.
_Avoid_: System agent, Meta-flow, Workspace template, Self-evolving workflow

### Runs

**Run**:
One execution of a Workflow, started from a Run Origin on behalf of an Actor, owning its Run Context, and possibly producing child Runs through Sub-workflow Calls.
_Avoid_: Session, 会话, Trace, Job, Execution

**Run Origin**:
What started a Run — manual, debug, schedule, webhook, file watch, API/CLI, workflow call, or eval; debug and eval Runs are kept out of normal run history and statistics.
_Avoid_: Run Source, Trigger source, Source (reserved for retrieved data)

**Run Journal**:
The durable record of every non-deterministic call result inside an unfinished Run, addressed by call position and used only for Run Recovery; it is deleted when the Run ends and is never read by Workflows or shown to people.
_Avoid_: Event log, Replay log, Trace, History, Evidence Log

**Run Recovery**:
The daemon taking over an interrupted Run whose executor is gone, by replaying its Run Journal to rebuild execution and continue from where it stopped, without repeating journaled calls and failing on divergence.
_Avoid_: Resume, Restore, Rehydrate

### Run memory

**Run Context**:
The isolated working memory owned by a single Workflow execution, passed explicitly into Sub-workflow Calls and updated explicitly from their results. Distinct from a Conversation, which outlives individual runs.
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
A review pause before a side-effecting tool call, in which the local operator approves — optionally after editing the call's arguments — or rejects before the gate's deadline; rejection and expiry both end the run.
_Avoid_: Confirmation popup, Manual pause, Review step

**Human Input Step**:
An Action Step that pauses the run to collect structured data or a decision from the local operator through a form, whose submission becomes the step's output.
_Avoid_: Prompt user, Manual step, Approval, Caller prompt

### Tools

**TypeScript Tool**:
A `type: ts` tool exposing `export default async function (input, ctx)` with JSON Schema argument validation, optional Approval Gate, and structured JSON return values.
_Avoid_: Inline JS hook, Arbitrary script step

**Sandbox Runtime**:
The default pure-computation `runtime: sandbox` mode for a TypeScript Tool, executing stripped TypeScript inside embedded QuickJS with `ctx.hash` / `ctx.log`, hard memory and timeout limits, and no direct filesystem, network, or subprocess access — all outside access goes through allowlisted fetch and declared Connections.
_Avoid_: Node worker, Unsafe eval

**Host Runtime**:
The `runtime: host` mode for a TypeScript Tool that spawns an external native TypeScript process (`bun` first, `node >= 22.6` fallback, overridable via `MARKLET_TS_RUNTIME`) with full local APIs and explicit `env:` secret injection and output redaction.
_Avoid_: Unrestricted shell environment, Browser bridge

**Built-in Tool**:
A tool shipped with Marklet and available in every workspace without configuration, usable by an LLM step only when listed explicitly.
_Avoid_: Default tool, System tool, Native tool

**Connection Tool**:
A tool derived automatically from a Connection's capabilities (describe, query, search, read, and so on), usable without writing code.
_Avoid_: Generated tool, Auto tool

### Data access

**Connection**:
A workspace-declared, named, policy-bounded access point to an external system — an HTTP API, a SQL database, a local directory, or a Knowledge Base. It is the only path by which tools, Workspace Panels, and sandboxed scripts reach data, and it is read-only unless declared otherwise.
_Avoid_: Data source, Datasource, Resource, Integration

**Knowledge Base**:
A Connection over a set of documents that answers searches with ranked passages and can optionally accept document writes.
_Avoid_: Vector store, RAG index, Corpus

**Ad-hoc Query**:
A SQL statement written by an LLM at run time against a Connection that explicitly allows it, restricted to a single read query over allowlisted tables and columns.
_Avoid_: Text-to-SQL, Raw SQL, Free query

**Source**:
A record of one piece of data a run retrieved through a Connection or Built-in Tool — a query result, a document passage, a file, or a web page — identified within the run so that answers can cite it.
_Avoid_: Reference, Evidence (reserved for Evidence Log), Provenance

**Citation**:
A reference from an LLM step's output to a Source retrieved in the same run, whose existence the engine verifies.
_Avoid_: Footnote, Reference link

### Identity and conversation

**Actor**:
The identity of the person or system on whose behalf a run executes, supplied by its Trigger, its caller, or the local operator, and used to restrict who may run a Workflow.
_Avoid_: User, Caller, Requester, Principal

**Conversation**:
A bounded, expiring record of completed turns — each turn is a run's input and declared output — that links successive runs sharing one conversation key. It is owned by the layer that declared the key and appended only by the engine.
_Avoid_: Session, 会话, Chat history, Thread, Memory

### External collaboration

**Published Workflow**:
A Workflow explicitly opened to external Actors with declared input and output contracts and an allowed-Actor policy; Workflows remain private to the local workbench unless published.
_Avoid_: Public workflow, Shared agent, Remote skill, Exposed endpoint

**Relay**:
An intermediary that forwards live external calls to an online workbench and holds asynchronous requests in an expiring inbox while the workbench is offline, without storing workspace secrets or executing Workflows itself.
_Avoid_: Cloud runner, Hosted engine, Proxy server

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

**Auto-run**:
A Workflow's Schedule and Triggers taken together — everything that starts its Runs without a person asking.
_Avoid_: Automation, Scheduled job, Cron

**Auto-run Suspension**:
A machine-local hold on a Workflow's Auto-run, placed automatically after repeated failed automatic Runs and lifted only by a person; distinct from an author disabling the Schedule in the Workflow file.
_Avoid_: Disable, Pause, Circuit breaker, Kill switch

**Managed Service**:
A long-running local background process (such as an MCP server) supervised by the daemon with a restart policy.
_Avoid_: Daemon plugin, Sidecar, Worker, 随启服务, 常驻脚本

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

### Quality

**Eval Suite**:
A set of real questions with expected outcomes for one Workflow, run against real models and read-only Connections to measure answer quality rather than verify execution structure.
_Avoid_: Test suite, Benchmark, Test Case

**Feedback**:
An Actor's rating of a run's answer, with an optional correction, used to find Knowledge Gaps and grow Eval Suites, and never changing Workflow behavior automatically.
_Avoid_: Rating, Review, Annotation

**Knowledge Gap**:
A recurring question that runs could not answer with grounded Sources, evidenced by empty retrieval, failed Citations, or negative Feedback.
_Avoid_: Miss, Unanswered list

### Evolution

**Candidate**:
An isolated staging copy of a workspace's mutable Workflows, tools, prompts, and tests where proposed changes are validated and trial-run without affecting live Runs or Auto-run, replacing live files only upon local operator approval.
_Avoid_: Temp version, 临时版本, Draft workflow, Staging branch, Self-evolution

**Revision**:
An immutable snapshot of a workspace's mutable Workflows, tools, prompts, and tests captured across approved Candidate switches — including automatic pre-change baselines when files have drifted — tagged with its target Workflow so prior behavior can be restored through a validated Candidate.
_Avoid_: Workflow version, Git commit, File backup

### Workbench

**Workspace Panel**:
A workspace-defined interactive companion surface docked beside the main workbench that persists across workbench sections and observes the selected Workflow or Run. It reads data directly through declared read-only Connections and workspace scratch cache, while delegating side-effecting actions and model reasoning to Workflow Runs.
_Avoid_: Custom view, Right column, Sidebar widget, Inspector, Mini-app
