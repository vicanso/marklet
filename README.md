# Marklet

<p align="center">
  <img src="./assets/icon.png" width="72" alt="Marklet icon" />
</p>

<p align="center">
  <strong>Local-first desktop workbench and engine where composable Markdown Workflows orchestrate tools, models, and human input with deterministic-first control flow.</strong>
</p>

<p align="center">
  English | <a href="./README-zh.md">简体中文</a>
</p>

<p align="center">
  <a href="https://github.com/vicanso/marklet/releases"><img src="https://img.shields.io/badge/version-v0.1.0-blue.svg" alt="Version"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/rust-2024%20edition-orange.svg" alt="Rust 2024"></a>
  <a href="#quick-start"><img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="Platform"></a>
  <a href="./docs/specs/phase-5-connections-and-sandbox.md"><img src="https://img.shields.io/badge/MCP-stdio%20%26%20Streamable%20HTTP-blueviolet.svg" alt="MCP"></a>
</p>

---

**Marklet** combines a pure-Rust workflow engine, a local HTTP/SSE daemon, a native NSH desktop workbench, and a full-featured CLI. Instead of turning short-context operational workflows into open-ended agent chats, every Workflow lives in a single readable `.md` file: deterministic steps fetch data, structured LLM outputs classify intent, **Control Steps** (`branch`, `end`) route execution predictably, and side-effecting calls pause at **Approval Gates** or **Human Input Steps** for review.

## Highlights

- **Markdown as Workflow & Visual Flow Workbench** — Author Workflows in single `.md` files (YAML frontmatter + `## <step_id>` sections, or body-only single prompts) and edit them in a two-column **Visual | Source** and **Configure | Debug** workbench rendered as a Structured Indentation Flow Tree.
- **Deterministic-First Orchestration** — Combine `tool`, `llm`, `workflow` (Sub-workflow Calls), and `input` **Action Steps** with `branch` (**Case Map**) and `end` **Control Steps**, backed by composable **Step Modifiers** (`foreach` with bounded `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `set_state`, `append_context`, `max_visits` / `on_limit` **Loop Budget**, and **Parallel Groups**).
- **Brokered Connections & Grounded Citations** — Declare workspace **Connections** (`http`, `sql` for SQLite/Turso/PostgreSQL/MySQL, `files`, and **Knowledge Base** with CJK BM25 + vector hybrid retrieval). Opt into read-only **Ad-hoc Queries** guarded by `sqlparser` AST checks and column allowlists, and verify `[S<n>]` **Citations** against retrieved **Sources**.
- **Safe Tooling & Two-Tier Script KV Cache** — Run `bash`, `http`, `sql`, `ts` (default embedded QuickJS **Sandbox Runtime** or explicit **Host Runtime**), **Built-in Tools**, **Connection Tools**, and `stdio` / `streamable_http` MCP servers. Persist tool/panel state via `ctx.kv` using local storage or configurable Redis / Redis Cluster with fallback.
- **Human-in-the-Loop, Actors & Conversations** — Pause tool execution for editable argument review at **Approval Gates** or structured forms via **Human Input Steps**; enforce `allowed_actors` with `config/actors.yaml` groups; link multi-turn **Conversations** with FIFO `Queued` serialization.
- **Sealed Tests, Live Evals & Knowledge Gaps** — Replay deterministic **Test Cases** (`workflows/<name>.test.yaml`) with sealed Mocks (`marklet test`), benchmark real models safely with side-effect interception in **Eval Suites** (`workflows/<name>.eval.yaml`, `marklet eval`), and turn negative **Feedback** or empty retrieval into **Knowledge Gaps** and KB updates.
- **Automation, Tray & Workspace Panels** — Trigger Workflows automatically via ordered **Schedule Rules** (`config` or workflow frontmatter), webhooks, and `file_watch` triggers; supervise **Managed Services** (`Background Services`), monitor runs from the system tray, and dock sandboxed NSH-TSX **Workspace Panels** alongside the workbench.

## Workflow Example

```markdown
---
name: after_sale_qa
description: Order lookup, intent routing, and approval-gated refund handling
model: mock-smart
max_tool_steps: 4
input_schema:
  type: object
  properties:
    order_id: { type: string, default: ORD-2026001 }
    question: { type: string, default: "Request a refund for my keyboard" }
  required: ["order_id", "question"]
steps:
  - id: fetch_data
    type: tool
    tool: query_order_db
    args:
      order_id: "{{input.order_id}}"

  - id: analyze_intent
    type: llm
    output_schema:
      type: object
      properties:
        intent: { type: string, enum: ["refund", "logistics", "other"] }
      required: ["intent"]
      additionalProperties: false

  - id: route
    type: branch
    on: "{{steps.analyze_intent.output.intent}}"
    cases:
      refund: handle_refund
      default: handle_other

  - id: handle_refund
    type: llm
    terminal: true
    tools: ["crm.get_refund_policy", "crm.issue_refund"]

  - id: handle_other
    type: llm
    terminal: true
---

## analyze_intent
Classify the user's intent from the question and order payload.
- Question: {{input.question}}
- Order: {{steps.fetch_data.output}}

## handle_refund
Check `crm.get_refund_policy` first. If eligible, call `crm.issue_refund` (pauses for human approval) and reply clearly.

## handle_other
Answer directly from the order payload: {{steps.fetch_data.output}}
```

## Quick Start

### Install

- **Desktop App & Standalone CLI** — Download prebuilt binaries from [GitHub Releases](https://github.com/vicanso/marklet/releases):
  - **macOS**: signed & notarized universal `.dmg` and `.tar.gz` (`arm64` + `x86_64`), plus standalone universal `marklet` CLI.
  - **Linux / Windows**: desktop archives (`marklet-linux-*.tar.gz`, `marklet-windows-*.zip`) and standalone `marklet` CLI binaries (`sql-remote` enabled for SQLite/Turso, PostgreSQL, and MySQL).
- **First Launch** — Opening the desktop app initializes a **Starter Workspace** containing zero-key mock Workflows (`after_sale_qa`, `ops_diagnose`) so you can run the one-click starter demo immediately before configuring real model keys.

### CLI Usage

```bash
# Static check for config/*.yaml and workflows/*.md
marklet check --workspace ./examples/starter-workspace

# Run a Workflow directly (or through a running local daemon)
marklet run after_sale_qa --workspace ./examples/starter-workspace \
  --input '{"order_id":"ORD-2026001","question":"Request refund"}'

# Execute sealed Test Cases or live read-only Eval Suites
marklet test --workspace ./examples/starter-workspace
marklet eval --workspace ./examples/data-qa-workspace

# Inspect runs, step details, and pending approvals / human inputs
marklet runs
marklet trace <trace_id>
marklet approve <approval_id>
marklet input <request_id> --json '{"confirm":true}'

# Refresh Knowledge Base indexes, generate TS definitions, or run the HTTP/SSE daemon
marklet index --workspace ./examples/data-qa-workspace
marklet types --workspace ./examples/starter-workspace
marklet serve --port 41990
```

### Build & Develop from Source

Requires Rust (`2024` edition toolchain `1.100.0`+) and the [NSH](https://github.com/longbridge/nsh) desktop toolkit.

```bash
# Start hot-reload desktop workbench with isolated dev home
make dev

# Run workspace checks (Rust + NSH TypeScript + example workflows)
make check

# Run Rust tests and headless NSH UI end-to-end tests
make test

# Build release standalone CLI (with sql-remote) or full desktop + CLI bundle
make cli
make bundle
```

## Workspace & Repository Layout

A Marklet workspace stores plain-text definitions alongside local Turso SQLite history:

```text
<workspace>/
├── config/
│   ├── workspace.yaml      # Timezone & week_start
│   ├── models.yaml         # Chat & embedding model providers + default model
│   ├── connections.yaml    # HTTP, SQL, files, and Knowledge Base Connections
│   ├── tools.yaml          # Bash, HTTP, SQL, TS tools & MCP servers (or config/tools/*.yaml)
│   └── actors.yaml         # Actor groups for access control
├── workflows/
│   ├── *.md                # Executable Markdown Workflows
│   ├── *.test.yaml         # Sealed Test Cases with Mocks
│   └── *.eval.yaml         # Live read-only Eval Suites
├── prompts/                # Reusable Prompt Partials ({{> name}})
├── panels/                 # Sandboxed NSH-TSX Workspace Panels dockable beside the workbench
└── scripts/                # TypeScript tool modules & marklet-env.d.ts
```

Repository layout:

- [crates/marklet-core](./crates/marklet-core) — Config parsers, workflow runner, Step Modifiers, AST-checked SQL & hybrid Knowledge Base, QuickJS sandbox, Redis/local KV engine, and Panel runtime.
- [crates/marklet-daemon](./crates/marklet-daemon) — Persistent HTTP/SSE server, Schedules, Webhook/File-watch Triggers, and Managed Service supervisor.
- [crates/marklet-cli](./crates/marklet-cli) — Standalone `marklet` CLI entrypoints.
- [ext/marklet-native](./ext/marklet-native) — Native Rust module bridging the in-process/external daemon and NSH TSX desktop UI.
- [App.tsx](./App.tsx) & [src/](./src) — Desktop workbench UI, visual workflow builder, Run execution view, Eval/Test runners, and Workspace Panel host.
- [examples/starter-workspace](./examples/starter-workspace) & [examples/data-qa-workspace](./examples/data-qa-workspace) — Sample workspaces for onboarding, SQL Ad-hoc Queries, Knowledge Base retrieval, and Evals.

## Learn More

| Document | Contents |
| :--- | :--- |
| [CONTEXT.md](./CONTEXT.md) | Canonical domain glossary and rejected terminology |
| [DESIGN.md](./DESIGN.md) | Visual system, progressive disclosure rules, motion inventory, and bilingual UI vocabulary |
| [docs/specs/README.md](./docs/specs/README.md) | Implementation specs (Phases 0–10) and master architectural decision index |
| [docs/adr/](./docs/adr) | Architecture Decision Records (`0001`–`0013`) |
| [markdown_workflow_agent_design.md](./markdown_workflow_agent_design.md) | Initial engine design proposal (Chinese) |
