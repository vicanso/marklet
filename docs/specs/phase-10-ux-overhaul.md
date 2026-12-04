# Phase 10: Author-Centric UX & Workflow Configuration Overhaul

## 1. Goal & Linked ADRs

Realign Marklet around its primary persona — a **semi-technical business author** (QA, ops, or support lead) using a **visual-first** workbench with Markdown source as a fallback — by simplifying navigation, separating `Run` from `Conversation`, formalizing **Run Origin**, replacing the vertical card stack with a left-flow / right-inspector editor, introducing human-readable `title`s, and reordering **Overview** and **Run** detail around author workflows.

- Prerequisites: Phase 9
- Linked ADRs / Docs: [ADR-0012](../adr/0012-run-as-unit-and-run-origin.md), [ADR-0006](../adr/0006-parallel-groups-not-dag.md), [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md), [ADR-0011](../adr/0011-eval-suites-separate-from-tests.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure)

### Phasing (P0–P4)

| Sub-phase | Scope | Decisions Covered | Dependencies |
| --- | --- | --- | --- |
| **P0 (Docs)** | Glossary (`CONTEXT.md`), ADR-0012, Phase 10 spec, `docs/specs/README.md`, `DESIGN.md` | Q1–Q18 | — |
| **P1 (IA & Copy)** | 4-item nav (`schedules` removed), Workflows Auto-run column, Sidebar slimming, Tools 3 tabs + Network move, Overview author ordering, canonical UI copy | Q2, Q7 (copy), Q12, Q13 (copy), Q15, Q16 | P0 |
| **P2 (Data Layer)** | `RunOrigin` (`debug`, `workflow_call`), top-level-only Runs query + stats isolation, `marklet runs` CLI, optional `title` on Workflow & Step schemas + id-rename refactor | Q3, Q4, Q6, Q13 (data/CLI), Q14 (schema) | P0 (must land before P3 so Debug overlay & step titles work) |
| **P3 (Editor)** | Left flow + right inspector, Start/Output nodes, flow rail, unified `"+"` insertion picker & patterns, drag reordering, Configure \| Debug modes, Flow \| Tests \| Evals top tabs, Source fallback & inline diagnostics | Q5, Q8, Q9, Q10, Q11 | P1, P2 |
| **P4 (Creation & Inspection)** | Goal-based New Workflow chooser asking only for a title; result-first Run detail reusing the read-only flow component and call tree | Q14 (UI), Q17 | P2, P3 |

---

## 2. Current Behavior

- **Crowded Sidebar (`src/components/Sidebar.tsx`)**: Packs workspace switcher, `New run`, live engine session status line (`"Idle · No active runs"`), 5 nav links (including `Tasks & Services`), `Quick Runs`, `Needs attention`, `Running`, collapsible `Recent`, plus footer engine badge, Language selector, Light/Dark switch, and `Settings`.
- **Fragmented Automation Surface (`src/pages/SchedulesPage.tsx`, `App.tsx`)**: Even after [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md) merged **Scheduled Jobs** into **Workflows**, `SchedulesPage.tsx` still hosts **Managed Services** (`"App Lifecycle Services"` / `"随启随停"`), **Scheduled Workflows**, and `"New scheduled script"`; `App.tsx` binds `mod+4` to `"schedules"` and exposes `"Tasks & Services"` in menus and the command palette. Meanwhile, **Triggers** live inside Workflow Advanced settings and **WorkflowDirectoryView.tsx** shows no auto-run indicators.
- **Developer-Centric Editor Chrome (`src/pages/workflows/WorkflowEditorView.tsx`)**: Exposes `Visual | Split | Markdown` in `Segmented`, an `"Insert"` dropdown mixing `"Enable schedule (every 5m)"`, Markdown snippets, and raw tool names (writing directly to raw Markdown rather than the visual model), a top diagnostics banner showing `L<n> [code] message` with `"Fix in Markdown"`, and a `380pt` `WorkflowRunAndTestsPane` containing `Run | Chat | Tests | Evals`.
- **Inline-Expanded Vertical Builder (`src/components/WorkflowVisualBuilder.tsx`, `src/components/workflow-builder/WorkflowStepList.tsx`)**: Renders `TokenBudgetAlertBanner` → `WorkflowSettingsCard` → `WorkflowInputSchemaCard` → `WorkflowStepList` (with `WorkflowStepInspector` expanding inline inside the list). `WorkflowStepList` puts 6 `+ <type>` buttons (`+ LLM`, `+ Tool`, `+ Subflow`, `+ Branch`, `+ Input`, `+ End`) in the header, inserting after an implicit selected row (`handleAddStep`), and shows monospace `id`s, raw YAML type badges (`llm`, `workflow`, `end`), developer badges (`+ctx`, `terminal`), and plain `→ next` text with no visual branch/loop geometry.
- **No Human-Readable Titles (`crates/marklet-core/src/config/workflow/types.rs`)**: `WorkflowFrontmatter` declares only `name: String` and `StepDefinition` declares only `id: String`; renaming identifiers risks breaking `{{steps.<id>.*}}` references, and business authors see snake_case identifiers everywhere.
- **Session vs. Conversation Collision (`src/pages/workflows/WorkflowRunAndTestsPane.tsx`, `src/components/NewRunDialog.tsx`, `src/pages/workflows/WorkflowChatPanel.tsx`, `crates/marklet-cli/src/main.rs`)**: `"Session ID (optional)"` and `"Session Group ID (optional)"` expose `session_id` alongside **Conversation** (even translating `"New conversation"` as `"新会话"` in `WorkflowChatPanel.tsx`), while CLI exposes `marklet sessions`.
- **Four-Tab Tools Page (`src/pages/tools/ToolsPageHeader.tsx`)**: Splits `Tools & Connections` into `Tools | MCP | Connections | Network`, treating MCP servers as a separate top-level tab from tools and surfacing **Sandbox** outbound network policy alongside daily tool authoring.
- **Identifier-First New Workflow Dialog (`src/pages/workflows/WorkflowDialogs.tsx`, `src/lib/workflowTemplates.ts`)**: Prompts for a snake_case `Workflow Identifier`, `Default Model`, and 5 developer-named templates (`Single Step`, `Tool Pipeline`, `Decision Loop`, `Composable Loop`, `Data Q&A assistant`).
- **Ops/Cost-First Overview (`src/pages/OverviewPage.tsx`)**: Places KPI cards (`Workflow Runs`, `Total Tokens`, `Estimated Cost`, `Avg Latency`), live activity, **Managed Services**, daily trend, model breakdown, and workflow/schedule tables ahead of `OverviewKnowledgeGapsSection` at the bottom.
- **Timeline-Based Run Detail (`src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx`, `src/components/StepTimeline.tsx`)**: Displays `Input` (`middleSlot`) above `StepTimeline` (showing raw step `id`s and types), places `RunFeedbackSection` at the bottom, lists `"Session · N runs"` sibling runs separately below `RunExecutionView`, and omits an `"Add to Eval Suite"` action in the Run detail `PageBar`.

---

## 3. Target Syntax

Workflow frontmatter and step definitions gain an optional human-readable `title` field:

```yaml
---
name: refund_qa
title: 售后退款答疑
description: Answer refund policy and order status questions
steps:
  - id: lookup_order
    title: 查询订单状态
    type: tool
    tool: orders.query
  - id: check_policy
    title: 判断是否符合退款条件
    type: branch
    on: "{{steps.lookup_order.output.eligible}}"
    cases:
      "true": draft_reply
      default: escalate
---
```

**Run Origin** (`RunOrigin` JSON payload on `RunRecord`, `SessionSummary` / run list items, and `RunEvent`):

```json
{
  "kind": "manual | debug | schedule | webhook | file_watch | api | workflow_call | eval",
  "trigger_id": "optional_trigger_identifier"
}
```

---

## 4. Semantics

### 4.1 Run Origin, Top-Level Isolation & Retiring Session (Q3, Q4, Q13)

1. **Canonical Run Origin Values**:
   - `manual` (`"手动"`): **Runs** started from the New Run dialog or a Quick Run preset (Quick Runs are pre-filled manual runs, not a separate origin).
   - `debug` (`"调试"`): **Runs** and Chat turns started from the editor's Debug panel.
   - `schedule` (`"定时"`): **Runs** started by a **Schedule**.
   - `webhook` (`"Webhook"`): **Runs** started by an inbound webhook **Trigger**.
   - `file_watch` (`"文件监听"`): **Runs** started by a file-watch **Trigger**.
   - `api` (`"API/CLI"`): **Runs** started via HTTP API or CLI (`marklet run`).
   - `workflow_call` (`"上游调用"`): child **Runs** spawned by a **Workflow Step** (**Sub-workflow Call**) or LLM `workflows:` tool call, linked to their caller via `parent_trace_id`.
   - `eval` (`"评测"`): **Runs** executed by an **Eval Suite** ([ADR-0011](../adr/0011-eval-suites-separate-from-tests.md)).
2. **List & Filter Semantics**:
   - The Runs list displays top-level **Runs** (`parent_trace_id IS NULL`) only by default; child **Runs** are inspected inline inside the parent **Run**'s call tree.
   - Filtering the Runs list by a **Run Origin** returns the root **Runs** of matching call trees (e.g., filtering by `schedule` shows the scheduled parent runs without flooding the list with their `workflow_call` children).
   - `debug` and `eval` **Runs** are excluded from the default Runs list and from all **Overview** metrics, charts, and **Knowledge Gap** aggregation. `debug` **Runs** remain inspectable in the Runs list when explicitly selected via the origin filter.
   - When `hide_empty` (`"过滤空巡检"`) is enabled, the global latest eligible top-level **Run** in scope (`latest_scoped_trace_id`) is retained in the timeline even if it is a 0-token completed tick, and is automatically hidden once a newer eligible top-level **Run** starts or completes.
3. **Retiring `Session` from User-Facing Surfaces**:
   - Remove `"Session ID (optional)"` from the workflow Test Runner / Debug panel and `"Session Group ID (optional)"` from `NewRunDialog`.
   - Multi-turn continuity uses **Conversation** (`"对话"`) exclusively — either Debug's `Chat` sub-mode or Advanced `conversation.key`.
   - Replace every user-visible `"session"` / `"会话"` reference in UI and CLI copy with **Run** (`"运行"`) or **Conversation** (`"对话"`), including fixing `WorkflowChatPanel.tsx` (`"新会话"` → `"新对话"`, `"会话键"` → `"对话键"`).
   - `session_id` stays as an internal identifier in Turso/events for compatibility.

### 4.2 Workflow & Step `title` and Identifier Rename Refactor (Q6, Q14)

1. **Optional `title` Field**:
   - Both `WorkflowFrontmatter` and `StepDefinition` accept optional `title?: string`.
   - Every visual list, flow rail label, Run detail step node, and workflow directory row renders `title` as the primary label when present (falling back to `name` / `id`), with `name` / `id` shown as secondary small monospace metadata.
2. **Auto-Generated Identifiers & Safe Renames**:
   - Adding a step auto-generates a unique type-prefixed `id` (`llm_1`, `tool_1`, `workflow_1`, `branch_1`, `input_1`, `end_1`) so authors only need to fill `title`.
   - Editing `title` never mutates `id`, preserving `steps.<id>` references.
   - Renaming a step `id` in the inspector atomically updates all `{{steps.<old_id>...}}` expressions, `{{context.<old_id>...}}` selectors, `## <old_id>` prompt section headings, and `next` / `cases` / `on_error` / `on_limit` step targets across the workflow.

### 4.3 Canonical Step Type Vocabulary (Q7)

All visual builder surfaces, pickers, badges, and Run execution views use canonical localized labels (displaying raw YAML `type` values only in Markdown source view):

| YAML `type` | English | 中文 | Category | Rejected Terms |
| --- | --- | --- | --- | --- |
| `llm` | LLM Step | AI 处理 | Action Step | 模型推理, AI node |
| `tool` | Tool Step | 调用工具 | Action Step | 工具调用 (as type badge), Function step |
| `workflow` | Workflow Step | 调用工作流 | Action Step | Subflow, 子流, Sub-workflow (as step type badge) |
| `input` | Human Input Step | 人工输入 | Action Step | Prompt user |
| `branch` | Branch | 条件分支 | Control Step | Switch, Gateway |
| `end` | End | 结束运行 | Control Step | Static end, 静态结束, End (0 tok) |

### 4.4 Structured Indentation Flow Tree (Q5)

1. **No Graph Canvas**: Consistent with [ADR-0006](../adr/0006-parallel-groups-not-dag.md), retain the deterministic linear step sequence and remove all `"Graph"` view references from `DESIGN.md`.
2. **Structured Indentation Tree (Zero Multi-Lane Side Rail)**: Replace overlapping side-rail connector lanes with a hierarchical indented flow tree driven by forward-DAG immediate dominators:
   - **Branch** (`条件分支`): Parent cards display only their `on` expression without duplicating `case -> target` chips. Directly beneath a branch card, each case expands as an `18pt`-indented sub-block with a continuous `2px` vertical guide line (`When <case>` / `当 <case> 时`), merging cases on the same branch targeting the identical destination (`When alert / escalate` / `当 alert / escalate 时`), rendering exclusive step chains nested inside (supporting multi-level nesting), rendering empty/skip-ahead/loop-back cases as lightweight 1-line outcomes with an inline `"+"` button, and returning shared reconvergence steps cleanly to the lowest common ancestor spine so every step renders once.
   - **Error Fallback (`on_error`)**: Exclusive error-fallback chains indent inside an `"On error"` (`"异常时"`) sub-block directly beneath their parent step; shared or terminal `on_error` routes display as a compact 1-line sub-note.
   - **Loop & Parallel Containers**: Contiguous loop spans wrap inside a **Loop** (`"循环块"`) container whose header displays the **Loop Budget** (e.g., `"max 3 rounds → summarize"` / `"最多 3 轮，超出后转到 summarize"`), while back-edge cases show a clickable loop-back pill (`Loop back to …` / `回到 … 继续下一轮`) and loop exits return outside the container. Consecutive `parallel: <name>` steps wrap inside a **Parallel Group** container (`"Parallel · <name>"` / `"并行执行 · <name>"`).
   - **Fan-out** (`foreach`) steps style as stacked cards (`"Run per item"` / `"对每一项执行"`); `terminal: true` and `end` steps show explicit end markers; redundant `next` badges are hidden when matching the natural visual successor.

### 4.5 Unified Add-Step Insertion & Reordering (Q8)

1. **Context-Aware Insertion Entry Points**:
   - Remove the 6 header `+ <type>` buttons from `WorkflowStepList`.
   - Between spine items, inside branch and `on_error` sub-blocks, on empty/skip-ahead branch rows, inside `parallel` groups, and at the end of the pipeline, surface `"+"` insertion triggers that splice at that exact logical position and automatically wire `cases`, `on_error`, `next`, `terminal`, and `parallel` so static validation stays clean.
   - Retain the PageBar `"Insert"` snippet dropdown **only** when in Markdown `Source` view; move `"Enable schedule"` out of `"Insert"` into the **Start** node's Auto-run settings.
2. **Searchable Insertion Picker**:
   - Clicking `"+"` opens a searchable popover picker with three groups:
     - **Actions**: LLM Step, Tool Step (expands/lists workspace & connection tools directly by search so picking a tool inserts a pre-bound Tool Step in one click), Workflow Step, Human Input Step.
     - **Controls**: Branch, End.
     - **Common Patterns**: curated multi-step templates such as `"Loop evaluate"` (inserts evaluate + branch + loop back-edge with `max_visits` and `on_limit` preconfigured).
3. **Context-Aware Reordering & Deletion**: Move Up/Down and drag handles swap siblings within the active container (main spine, branch arm, `on_error` block, loop body, or parallel group) while updating entry/exit pointers; deleting a step rewires upstream `cases`, `on_error`, `on_limit`, and `next` pointers onto its effective successor.

### 4.6 Left Flow + Right Inspector Layout & Start/Output Nodes (Q9)

1. **Two-Column Split**: Replace the vertical card stack and inline-expanding step inspector with a two-column layout inside the **Flow** (`"编排"`) tab:
   - **Left column (Flow)**: Full-height structured flow tree always visible without inline accordion bloat:
     - **Start** (`"开始"`) node at top: summarizes `input_schema` fields, Auto-run (**Schedule** + **Triggers**), and `allowed_actors`.
     - **Structured Indentation Flow Tree** in the middle (all branch and `on_error` sub-blocks expanded by default in Configure mode).
     - **Output** (`"输出"`) node at bottom: summarizes declared `output_schema`.
   - **Right column (Panel)**: Displays configuration in the inspector (`Configure` mode) or live execution (`Debug` mode) without collapsing or shifting the left flow.
2. **Selection Mapping in Configure Mode**:
   - Clicking **Start** inspects inputs, Auto-run (**Schedule** / **Triggers**), and `allowed_actors`.
   - Clicking **Output** inspects `output_schema`.
   - Clicking a step inspects that step's Basic/Advanced configuration (`DESIGN.md §6`).
   - Clicking the workflow header or having nothing selected inspects workflow-level settings (`title`, `name`, `description`, `model`, `token_budget`, `conversation`, execution caps).

### 4.7 Configure | Debug Modes & Top-Level Flow | Tests | Evals Tabs (Q10)

1. **Top-Level Editor Tabs**: Elevate workflow quality tabs to the editor header alongside orchestration: **Flow | Tests | Evals** (`"编排 | 测试 | 评测"`), giving **Test Cases** and **Eval Suites** full-width workspaces.
2. **Right Panel Modes (`Configure | Debug` / `"配置 | 调试"`)**:
   - `Configure`: The inspector described in §4.6.
   - `Debug`: Replaces the old `380pt` drawer's `Run` and `Chat` tabs with sub-modes **Single | Chat** (`"单次 | 对话"`), input form/JSON, Run button, and final output.
3. **Live Flow Overlay in Debug Mode**:
   - Running in `Debug` mode overlays live step status, latency, and token usage directly onto the left flow tree, highlights taken guide lines, and auto-collapses untaken multi-step **Branch** arms and untriggered multi-step `on_error` sub-blocks into clickable 1-line summaries.
   - Clicking any step on the left while in `Debug` mode inspects that step's live/completed input, output, tool calls, and **Citations**, with a `"Back to Configure"` (`"返回配置"`) action.
   - Runs started from `Debug` (both `Single` and `Chat`) execute with `origin.kind = "debug"`.
   - `"Save as Test"` and `"Add to Eval Suite"` from Debug/Chat navigate to the top-level **Tests** or **Evals** tab and highlight the newly created case.

### 4.8 Source Fallback & Inline Diagnostics (Q11)

1. **Remove Split View**: Inside the **Flow** tab, replace `Visual | Split | Markdown` with a compact **Visual | Source** (`"可视化 | 源码"`) toggle.
2. **Inline Diagnostics & PageBar Trigger**:
   - Remove the top diagnostics banner in Visual mode and avoid redirecting users to Markdown for visualizable issues.
   - Display a compact `"N problems"` (`"N 个问题"`) badge in the PageBar; clicking it opens a popover list of diagnostics where clicking an item selects and scrolls to the target step and field.
   - Step rows display a red error indicator + count; the inspector highlights the offending field with inline error text and places quick-fix buttons (e.g. `"Set terminal"`, `"Remove disallowed fields"`, `"Open model settings"`, `"Reconnect MCP"`) directly beside the field.
   - Offer `"View in source"` (`"在源码中查看"`) **only** when Visual mode cannot parse or represent the issue (YAML syntax errors, unknown/unrecognized fields). Raw `L<n> [code]` diagnostic formatting is confined to Source view.
   - Disable the Run button in Debug mode whenever errors exist, showing the blocking reason on hover.

### 4.9 Sidebar Slimming (Q12)

1. **Header**: Workspace switcher dropdown, `New run (⌘N)` button, and `⌘K` search trigger.
2. **Navigation (4 items with counters)**:
   - **Overview** (`"概览"`): badge showing unresolved negative **Feedback** count when `> 0`.
   - **Runs** (`"运行记录"`): blue badge showing live running count when `> 0`.
   - **Workflows** (`"工作流"`).
   - **Tools & Connections** (`"工具与连接"`).
3. **Task & Shortcut Sections**:
   - **Needs attention** (`"待处理"`): placed directly beneath primary navigation; lists pending **Approval Gates** and **Human Input Steps**.
   - **Quick Runs** (`"快捷运行"`): rendered only when presets exist and **collapsed by default**.
4. **Removals**: Remove the top engine-status line, the **Running** list, and the **Recent** list from the sidebar.
5. **Footer**: One single row containing an engine status indicator dot (green when healthy, red when abnormal; clicking opens engine status details) and **Settings** (`"设置"`). Language and Light/Dark switches remain in Settings, the native menu bar, and the `⌘K` command palette.

### 4.10 Navigation Consolidation, Shortcuts & Command Palette (Q2)

1. **Remove `"schedules"` Section**: Delete `Tasks & Services` (`src/pages/SchedulesPage.tsx`) from top-level navigation.
2. **Updated Shortcuts (`App.tsx`)**:
   - `mod+1`: Overview
   - `mod+2`: Runs
   - `mod+3`: Workflows
   - `mod+4`: Tools & Connections
   - `mod+5` (and `mod+,`): Settings
3. **Workflows List Auto-Run Column & Filter**:
   - Add an **Auto-run** (`"自动运行"`) filter pill/option and column on `WorkflowDirectoryView` displaying active **Schedule** and **Trigger** chips (`定时 · ...`, `Webhook`, `文件监听`) with quick toggle/enable access.
   - Move `"New scheduled script"` into the New Workflow chooser (§4.12).
4. **Command Palette Routing**:
   - Remap keywords previously attached to `nav:schedules`: `schedule` / `cron` / `timer` / `定时` open Workflows with the **Auto-run** filter enabled; `service` / `daemon` / `background` / `常驻` / `服务` open **Tools & Connections › Background Services**.

### 4.11 Tools & Connections Reorganization & Network Relocation (Q15)

1. **Three Tabs**: **Connections | Tools | Background Services** (`"连接 | 工具 | 后台服务"`).
   - **Connections** (first tab): Unchanged core capability — **Connections** and **Knowledge Bases**, health tests, SQL **Ad-hoc Query** schema browser, Knowledge index inspector.
   - **Tools**: Unified tool registry filtered by source (**All | Built-in | Custom | From Connection | From MCP**). `"Add MCP server"` becomes an option inside `"Add tool source"` alongside creating custom tools. MCP server connection state, tools, and reconnect controls live inside this source view.
   - **Background Services**: Houses **Managed Services** (start, stop, restart, auto-start toggle, logs, restart policy) previously on `SchedulesPage.tsx`. Localized consistently as `"后台服务"` (`"Background Services"`).
2. **Relocations**:
   - Move `SandboxNetworkCard` (sandbox outbound host allowlist rules) into **Settings › Engine** (`EngineSettingsTab`).
   - Move raw `connections.yaml` / `tools.yaml` / `schedules.yaml` source toggles into each tab's `"…"` overflow menu.

### 4.12 Goal-Based New Workflow Chooser (Q14)

1. **Chooser Page**: Clicking `"New workflow"` opens a goal-based chooser page rather than a snake_case form modal:
   - **Answer a question** (`"回答问题"`) → Single Step template.
   - **Query data then answer** (`"查数据再回答"`) → **Data Q&A assistant** wizard or Tool Pipeline.
   - **Investigate in rounds until conclusive** (`"多轮排查直到有结论"`) → merges Decision Loop and Composable Loop into one plain-language pattern (no jargon like `Evidence Log` or `Loop Budget` in the card summary).
   - **Run a script on a schedule** (`"定时执行脚本"`) → former `"New scheduled script"` flow (single Tool Step + Schedule).
   - **React to external events** (`"响应外部事件"`) → preset with `webhook` or `file_watch` **Trigger**.
   - **Start blank** (`"从空白开始"`).
   - **My templates** (`"我的模板"`).
2. **Minimal Inputs**:
   - After choosing a goal (or finishing the Data Q&A source picker), ask only for a **Title** (`title`, Chinese allowed).
   - Automatically derive an ASCII snake_case `name` slug (falling back to `workflow_<n>` when the title contains no ASCII characters), editable later in the workflow's Advanced settings.
   - Do not ask for a model — inherit the workspace `default` model (`models.yaml`); show an inline prompt to pick/configure a default model **only** when the workspace has none configured.
3. **Landing State**: Creating the workflow opens it in the editor with the right panel active in **Debug** mode so the author can test-run immediately.

### 4.13 Author-Centric Overview Page (Q16)

Reorder `OverviewPage.tsx` around daily author triage (excluding `debug` and `eval` runs from all stats):
1. **Abnormal Managed Service Alert Banner** (conditional): Shown at top **only** when one or more **Managed Services** are crashed/unhealthy; hidden when healthy.
2. **Onboarding Banner** (conditional): Shown on starter/unconfigured workspaces only.
3. **Needs Me** (`"待我处理"`): Compact list of pending **Approval Gates** and **Human Input Steps**.
4. **Quality** (`"质量"`): 30-day **Feedback & Knowledge Gaps** cards with `"Add to Eval Suite"`, `"Write correction to knowledge base"`, and `"Dismiss"` actions.
5. **Auto-Run Health** (`"自动运行健康度"`): Summarizes runs with `origin.kind` in `schedule`, `webhook`, `file_watch` — surfacing recent failures and skipped trigger events (replacing the schedule-only health table).
6. **Usage & Cost** (`"用量与费用"`): Single collapsible section at the bottom grouping the 4 metric cards, daily trend chart, model breakdown, and top workflows table.

### 4.14 Result-First Run Detail Reusing Flow Component (Q17)

Restructure Run detail (`SessionsPage.tsx` + `RunExecutionView.tsx`) to match the editor's visual language:
1. **Header & Collapsed Input**:
   - PageBar actions: `"Open in editor"`, `"Re-run with same input"`, `"Save as test"`, `"Add to Eval Suite"` (plus cancel while running / copy trace id).
   - Header displays status, **Run Origin** badge, **Actor** badge, **Conversation** badge (when present), workflow `title` (with `name` secondary), and a one-line collapsible **Input** summary directly beneath the title.
2. **Result First**:
   - Pending **Human Input Steps** / **Approval Gates** (when paused).
   - **Output** (with interactive `[S<n>]` **Citation** popovers) and **Conversation** prior-turn accordion (when applicable).
   - **Feedback** (👍/👎 and correction composer) immediately below Output.
3. **Execution Flow Below**:
   - **Execution** (`"执行过程"`) section renders the exact same Structured Indentation Flow Tree component used by the workflow editor in read-only mode:
     - Shows step `title`s and canonical step type labels, highlighting the taken path's guide lines and each step's status, latency, and tokens while collapsing untaken multi-step branch cases and untriggered `on_error` sub-blocks by default into clickable 1-line summaries.
     - Clicking a step expands inline to reveal step input, output, tool calls, `DataTable` SQL cards, reasoning, and **Citations**.
     - **Workflow Steps** (**Sub-workflow Calls**) expand inline to display their child **Run** call tree (`origin: workflow_call`), replacing the flat `"Session · N runs"` bottom section.

---

## 5. Static Validation

- **`title` validation**: `WorkflowFrontmatter.title` and `StepDefinition.title` accept any string (including non-ASCII/Chinese); omitting `title` emits no warning or error.
- **Identifier integrity**: Existing `UPPER_SNAKE_CASE` diagnostics (`INVALID_WORKFLOW_NAME`, `DUPLICATE_STEP_ID`, `UNKNOWN_STEP_TARGET`, etc.) remain unchanged.
- **Atomic `id` rename**: When the UI renames a step `id`, it validates the new `id` syntax/uniqueness upfront and rewrites all template, prompt section, and routing references atomically so static validation observes zero broken references after the edit.

---

## 6. Runtime & Trace Changes

- **`RunOrigin` additions (`crates/marklet-core/src/engine/events.rs`)**:
  - Support `kind: "debug"` when invoked from the editor's Debug panel (`Single` or `Chat`) and `kind: "workflow_call"` for child **Runs** created inside `tool_and_subworkflow.rs` / `llm_tools.rs` (replacing the current inheritance of `parent_run.origin.clone()` on child runs).
  - Add helper predicate `RunOrigin::is_isolated(&self) -> bool` (`matches!(self.kind.as_str(), "debug" | "eval")`).
- **Store & Stats Isolation (`crates/marklet-core/src/store/turso/`)**:
  - Default runs list query filters `parent_trace_id IS NULL AND origin_kind NOT IN ('debug', 'eval')`.
  - Origin-filtered runs list query matches root runs (`parent_trace_id IS NULL`) where the root run's `origin_kind` matches the filter (allowing `debug` when requested).
  - Child runs (`parent_trace_id = <parent>`) remain fetchable in `RunDetail` to build the inline call tree under **Workflow Steps**.
  - `get_stats` / workspace analytics and 30-day **Knowledge Gap** aggregation exclude `origin_kind IN ('debug', 'eval')`.
  - Auto-run health aggregation covers `origin_kind IN ('schedule', 'webhook', 'file_watch')` alongside scheduled/trigger statuses.

---

## 7. API / CLI Changes

- **Daemon HTTP API (`crates/marklet-daemon/src/routes.rs`, `routes/runs_and_schedules.rs`)**:
  - `POST /api/v1/runs`: accepts `origin` (allowing `"debug"` from the editor Debug panel); `session_id` becomes purely optional/internal and is no longer required by callers.
  - Runs list endpoint (`/api/v1/sessions` and/or an aliased `/api/v1/runs` list route — exact route/param names are an implementer's choice): supports filtering by `origin` (comma-separated or multi-value `RunOrigin.kind`), `include_debug` / `origin=debug`, and `top_level` (default `true` for the UI Runs list), and returns child run summaries or tree links in `RunDetail`.
  - `GET /api/v1/stats`: excludes `debug` and `eval` runs from counts, tokens, cost, and latency.
- **CLI (`crates/marklet-cli/src/main.rs`, `commands.rs`)**:
  - Rename `marklet sessions` subcommand to `marklet runs` (adding `--origin` and `--include-debug` flags).
  - Keep `marklet sessions` as a deprecated alias printing a deprecation notice to stderr.

---

## 8. UI Changes

| Sub-phase | File | Change | Tier | Notes |
| --- | --- | --- | --- | --- |
| **P1** | `App.tsx`, `src/store/appStore.ts` | Remove `"schedules"` nav section; update `mod+1..5` shortcuts & command palette routing | **Basic** | `mod+4` → Tools & Connections; `mod+5` → Settings; schedule/service keywords jump to Workflows (Auto-run) or Tools (Background Services) |
| **P1** | `src/components/Sidebar.tsx` | 4 nav items with counters, **Needs attention** first, collapsed **Quick Runs**, 1-row footer | **Basic** | Removes Running list, Recent list, top engine line, and footer language/theme controls |
| **P1** | `src/pages/workflows/WorkflowDirectoryView.tsx` | Add **Auto-run** filter and column (`Schedule` + `Trigger` chips) | **Basic** | Surfaces `"New scheduled script"` inside `"New workflow"` |
| **P1** | `src/pages/ToolsMcpPage.tsx`, `ToolsPageHeader.tsx`, `ToolsRegistryView.tsx`, `McpServersCard.tsx`, `src/pages/settings/ModelsAndEngineTabs.tsx` | Reorganize into **Connections \| Tools \| Background Services**; absorb `SchedulesPage` services; move `SandboxNetworkCard` to Settings › Engine | **Basic** | Source YAML toggles move into tab `"…"` menus; MCP merges into Tools source filter |
| **P1** | `src/pages/OverviewPage.tsx`, `OverviewLiveSections.tsx`, `OverviewChartsAndTables.tsx`, `OverviewKnowledgeGapsSection.tsx` | Reorder to abnormal service alert → Onboarding → Needs me → Quality → Auto-run health → collapsible Usage & cost | **Basic** | Replaces schedule-only table with Auto-run health |
| **P1** | `src/lib/workflowI18n.ts`, `src/lib/statusFormat.ts`, `WorkflowChatPanel.tsx`, `WorkflowRunAndTestsPane.tsx`, `NewRunDialog.tsx` | Canonical step type names; localize **Run** / **Conversation** (`"对话"`) / **Background Services** (`"后台服务"`); drop Session labels | **Basic** | Removes `"Session ID"` / `"Session Group ID"` inputs |
| **P2** | `src/store/types.ts`, `src/lib/workflowSerializer.ts`, `src/components/workflow-builder/` | Add `title` to `EditableWorkflowDoc` & `StepDefinition` + round-trip YAML serialization & id-rename helper | **Basic** | Full-stack parity with Rust structs |
| **P3** | `src/pages/workflows/WorkflowEditorView.tsx`, `WorkflowVisualBuilder.tsx`, `WorkflowFlowCanvas.tsx`, `flowTree.ts`, `WorkflowStepInspector.tsx`, `WorkflowRunAndTestsPane.tsx` | Left structured indentation flow tree (Start/Output nodes + `18pt` indented branch/`on_error`/loop/parallel blocks + context `"+"` picker + drag/reorder/delete) \| right **Configure \| Debug** panel; top tabs **Flow \| Tests \| Evals**; Visual \| Source toggle; PageBar `"N problems"` + inline field diagnostics | **Basic / Advanced** | Preserves Basic/Advanced disclosure per section (`DESIGN.md §6`); removes Split view, multi-lane side rail, and top diagnostics banner |
| **P4** | `src/pages/workflows/WorkflowDialogs.tsx`, `src/lib/workflowTemplates.ts` | Goal-based **New Workflow** chooser page asking only for `title` (workspace default model auto-used), landing in Debug mode | **Basic** | Merges `decision_loop` + `composable_loop_router`; incorporates scheduled script & event triggers |
| **P4** | `src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx` | Result-first Run detail (`Output` + `Feedback` above) and read-only **Execution** flow component with inline step detail & child call tree | **Basic** | Collapses `Input` under title; adds `"Add to Eval Suite"` to PageBar; removes `"Session · N runs"` flat list |

---

## 9. Migration

- Purely additive YAML frontmatter and step field (`title`): existing workflow `.md` files remain valid with zero migration; workflows and steps without `title` render `name` / `id`.
- Legacy run records in SQLite without a populated `origin` map via `RunOrigin::from_source(&source)` (defaulting unknown values to `manual`).
- `SchedulesPage.tsx` and the `"schedules"` section id are removed once **Managed Services** and **Auto-run** filtering land in P1.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| 4-item navigation & no Schedules section | `App.test.tsx` | Render shell & inspect `Sidebar` + `keymap` | Only Overview, Runs, Workflows, Tools & Connections exist; `schedules` nav item removed; `Needs attention` renders above collapsed `Quick Runs` |
| Workflows Auto-run column & Tools 3 tabs | `App.test.tsx` | Workflows with schedules/triggers; open `Tools & Connections` and `Settings › Engine` | Workflows table shows Auto-run chips and filter; Tools page has Connections, Tools (with MCP source filter), Background Services; Network rules appear in Settings › Engine |
| Overview author-centric ordering | `App.test.tsx` | Render `OverviewPage` with approvals, Knowledge Gaps, auto-run failures, and crashed service | Top alert shows only when service crashes; sections appear in order: Needs me → Quality → Auto-run health → collapsed Usage & cost |
| `debug` & `workflow_call` Run Origins and isolation | `crates/marklet-core/tests/engine_tests.rs` | Run parent workflow calling sub-workflow; execute run with `origin: debug` | Child run records `origin.kind == "workflow_call"` with `parent_trace_id`; default stats/list queries exclude `debug` and child runs |
| Top-level Runs & origin filter API | `crates/marklet-daemon/tests/daemon_tests.rs` | Seed `manual`, `schedule` (with `workflow_call` child), `debug`, and `eval` runs | Default runs query returns only top-level `manual` + `schedule`; `origin=schedule` returns parent root; `origin=debug` surfaces debug runs; stats exclude `debug`/`eval` |
| CLI `marklet runs` & deprecated `sessions` alias | `crates/marklet-cli/tests/cli_tests.rs` | Invoke `marklet runs` and `marklet sessions` | Both list runs identically; `marklet sessions` prints deprecation warning |
| `title` schema & atomic id rename | `crates/marklet-core/tests/engine_tests.rs`, `App.test.tsx` | Parse/serialize workflow & step `title`; rename step `id` referenced in `{{steps.x}}`, `{{context.x}}`, `## x`, and `cases` | `title` round-trips cleanly; UI displays `title` with secondary `id`; renaming `id` rewrites all references with zero validation errors |
| Editor layout, indented flow tree, `"+"` picker & Debug overlay | `App.test.tsx` | Open workflow editor in Flow tab | Start/Output nodes frame indented branch/`on_error`/loop/parallel blocks; context `"+"` opens searchable picker with Actions/Controls/Patterns; Debug/Run detail highlights taken path and collapses untaken arms; Flow \| Tests \| Evals tabs switch full-width views |
| Inline diagnostics & `"N problems"` popover | `App.test.tsx` | Load workflow with step validation error vs YAML syntax error | Step error highlights step row + inspector field + quick fix without `"Fix in Markdown"`; `"N problems"` PageBar badge locates step; YAML syntax error offers `"View in source"` |
| Goal chooser & result-first Run detail | `App.test.tsx` | Complete New Workflow chooser with Chinese title; open completed parent Run detail | Chooser derives ASCII slug without asking model, opens editor in Debug mode; Run detail shows Output + Feedback above read-only flow component with expandable child call tree |

---

## 11. Files to Touch

- **P1 (IA & Copy)**:
  - `App.tsx`, `src/store/appStore.ts`, `src/store/types.ts`
  - `src/components/Sidebar.tsx`, `src/components/NewRunDialog.tsx`
  - `src/pages/SchedulesPage.tsx` (retire/remove after moving services), `src/pages/workflows/WorkflowDirectoryView.tsx`
  - `src/pages/ToolsMcpPage.tsx`, `src/pages/tools/ToolsPageHeader.tsx`, `src/pages/tools/ToolsRegistryView.tsx`, `src/pages/tools/McpServersCard.tsx`, `src/pages/tools/SandboxNetworkCard.tsx`
  - `src/pages/settings/ModelsAndEngineTabs.tsx`
  - `src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewLiveSections.tsx`, `src/pages/overview/OverviewChartsAndTables.tsx`, `src/pages/overview/OverviewKnowledgeGapsSection.tsx`
  - `src/lib/workflowI18n.ts`, `src/lib/statusFormat.ts`, `src/pages/workflows/WorkflowChatPanel.tsx`, `src/pages/workflows/WorkflowRunAndTestsPane.tsx`
- **P2 (Data Layer)**:
  - `crates/marklet-core/src/config/workflow/types.rs`, `crates/marklet-core/src/config/workflow.rs`
  - `crates/marklet-core/src/engine/events.rs`, `crates/marklet-core/src/engine/runner/orchestrator.rs`, `crates/marklet-core/src/engine/runner/tool_and_subworkflow.rs`, `crates/marklet-core/src/engine/runner/llm_tools.rs`
  - `crates/marklet-core/src/store/turso/runs_and_steps.rs`, `crates/marklet-core/src/store/turso/approvals_and_stats.rs`, `crates/marklet-core/src/store/turso/knowledge_gaps.rs`
  - `crates/marklet-daemon/src/routes.rs`, `crates/marklet-daemon/src/routes/runs_and_schedules.rs`, `crates/marklet-daemon/src/state_runs_and_services.rs`
  - `crates/marklet-cli/src/main.rs`, `crates/marklet-cli/src/commands.rs`
  - `src/store/types.ts`, `src/lib/workflowSerializer.ts`, `src/components/workflow-builder/helpers.ts`
- **P3 (Editor)**:
  - `src/pages/workflows/WorkflowEditorView.tsx`, `src/pages/workflows/WorkflowRunAndTestsPane.tsx`, `src/pages/workflows/WorkflowChatPanel.tsx`, `src/pages/workflows/WorkflowEvalsPanel.tsx`
  - `src/components/WorkflowVisualBuilder.tsx`, `src/components/workflow-builder/WorkflowStepList.tsx`, `src/components/workflow-builder/WorkflowStepInspector.tsx`, `src/components/workflow-builder/WorkflowSettingsCard.tsx`, `src/components/workflow-builder/WorkflowInputSchemaCard.tsx`, `src/components/workflow-builder/WorkflowBudgetAndContractSection.tsx`, `src/components/workflow-builder/WorkflowTriggersSection.tsx`
- **P4 (Creation & Run Detail)**:
  - `src/pages/workflows/WorkflowDialogs.tsx`, `src/lib/workflowTemplates.ts`, `src/pages/WorkflowsPage.tsx`
  - `src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx`, `src/components/StepTimeline.tsx` (retired or adapted into shared flow component)
- **Tests**:
  - `App.test.tsx`, `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`, `crates/marklet-cli/tests/cli_tests.rs`

---

## 12. Out of Scope

- Freeform 2D graph / DAG canvas editor (explicitly rejected by [ADR-0006](../adr/0006-parallel-groups-not-dag.md)).
- Removing internal `session_id` columns or fields from Turso/engine events (deferred behind the UI/CLI boundary established by [ADR-0012](../adr/0012-run-as-unit-and-run-origin.md)).
- Global beginner/expert toggle (violates per-section progressive disclosure in [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure)).
- Automatic LLM clustering of **Knowledge Gaps** or automatic prompt/KB updates from **Feedback** (Phase 9).

---

## 13. Implementer's Choice

- Rendering implementation for the linear flow rail (e.g., positioned SVG overlay vs. layered flex/CSS rail tracks) and exact elbow/loop-arc geometry.
- Component composition and fuzzy-search ranking inside the `"+"` step insertion picker.
- Exact query parameter names on the daemon runs-list endpoint (`origin`, `top_level`, `include_debug`) and whether `/api/v1/runs` adds a `GET` alias alongside `/api/v1/sessions`.
- Drag-and-drop interaction library/primitives used for step row drag handles alongside Move Up / Move Down buttons.
