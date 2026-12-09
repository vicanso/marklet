# Marklet Design Standards & Motion Inventory

## 1. Visual System & Provenance

Marklet adopts the quiet desktop workbench grammar of `huacnlee/noop` (`app/ui`, derived from NSH Gallery UI / GPUI Component aesthetics):

- **Neutral Surface Canvas**: Paper (`#fafafa`) in light mode, Graphite (`#171719`) in dark mode, paired with a recessed `sidebar` plane (`#f1f1f3` / `#1d1d1f`).
- **Floating Page Container**: When the sidebar (`size.sidebar = 264pt`) is open, the active page floats inside the root container with `16pt` top-left/bottom-left continuous corners, no hard vertical chrome border, and `pageShadow`.
- **Titlebar & Draggable Spine**: Hidden native titlebar (`52pt`) aligned with macOS traffic lights via `titleBar().left` inside the sidebar header (`size.bar - 8`), and inside `PageBar` whenever the sidebar is collapsed.
- **Typography Scale**:
  - Page bar / sidebar title: `16pt` semibold (`600`)
  - Run headline: `20pt` semibold (`600`, `lineHeight: 28`)
  - Primary row / body text: `14–14.5pt`
  - Secondary meta, timestamps, section headers: `12.5–13pt` in `colors.muted` / `colors.faint`
  - Identifiers, JSON/YAML, counts & latencies: `fontFamily: mono`, `fontVariant: ["tabular-nums"]`

## 2. Palette Roles (`src/ui/theme.ts`, `theme.json`)

Every color in TSX comes strictly from `colors` / `tints` / `token()` (`theme.ts`), reading `theme.json` CSS variables reactively:

- **Surfaces & Hairlines**: `background`, `surface` (`card`), `inset`, `raised`, `field`, `fieldBorder` (`input`), `border`, `line`, `sidebar`, `popover`
- **Text & Ink**: `text` (`foreground`), `muted` (`muted-foreground`), `faint`, `code`, `popoverText`
- **Interactive & Brand**: `accent` (`brand`), `accentFill` (`brand-fill`), `onAccent` (`on-brand`), `light` (`primary`), `onLight` (`primary-foreground`), `track`, `knob`
- **Semantic Statuses**: `info` (running blue), `pending` / `warn` (waiting yellow/amber), `up` / `switchOn` (done/online green), `down` / `danger` (`destructive` red), plus translucent `tints.*`

## 3. Radius Ladder & Control States (`src/ui/tokens.ts`)

- **Radius Ladder**:
  - `corner.dialog` (`16pt`) > `corner.field` (`10pt`) > `corner.control` / `corner.item` (`8pt`) > `corner.icon` (`6pt`) > `corner.badge` (`5pt`) > `corner.key` (`4pt`)
  - All rounded corners use `borderCurve: "continuous"`.
- **Interactive Fill Steps (`fill` & `edge`)**:
  - `fill.rest` (`0.07`), `fill.hover` (`0.12`), `fill.press` (`0.16`)
  - `fill.ghostHover` (`0.10`), `fill.ghostPress` (`0.15`), `fill.selected` (`0.12`), `fill.menuOpen` (`0.06`)
  - Hairline edge opacity: `edge.rest` (`0.11`), `edge.hover` (`0.18`), `focusRing()` halo
  - Disabled controls drop to `0.45` opacity without hover/press responses.
- **Component Boundary (`src/ui/`)**:
  - Feature modules (`App.tsx`, `src/components/`, `src/pages/`) import UI primitives strictly from `src/ui/` and layout primitives from `nsh`—never importing `nsh/base` directly.
  - Icons render exclusively via `nsh-icon` + `nsh-icon-lucide` (`src/ui/icons.tsx`); zero Unicode symbol substitutes.

## 4. Reading Column & Screen Hierarchy

> [!NOTE]
> The screen hierarchy and editor layout below reflect the **Phase 10 target** ([docs/specs/phase-10-ux-overhaul.md](./docs/specs/phase-10-ux-overhaul.md)), delivered incrementally across P1–P4.

- **Sidebar (`src/components/Sidebar.tsx`)**: Workspace switcher dropdown, `New run (⌘N)`, `⌘K` search entry; 4 primary navigation items (`Overview` with unresolved negative **Feedback** count badge, `Runs` with live running count badge, `Workflows`, `Tools & Connections`); **Needs attention** (pending approvals and pending human inputs) placed directly under primary navigation; **Quick Runs** collapsed by default and shown only when presets exist; single-row footer with engine status indicator dot (turns red when abnormal; click for details) + `Settings`. Language and Light/Dark switches live in Settings, the native menu bar, and `⌘K` rather than the sidebar footer; the top engine-status line, **Running** list, and **Recent** list are removed. Planned changes: see §8.
- **Overview (`src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewKnowledgeGapsSection.tsx`)**: Author-centric workspace home ordered as: conditional abnormal **Managed Service** alert banner (top alert shown only when a service is unhealthy) → conditional onboarding banner (new workspaces only) → **Needs me** (pending approvals and human inputs) → **Quality** (30-day **Feedback & knowledge gaps** cards with `"Add to Eval Suite"`, `"Write correction to knowledge base"` `ModalDialog`, and `"Dismiss"`) → **Auto-run health** (`schedule`, `webhook`, and `file_watch` runs, recent failures, and skipped trigger events) → single collapsible **Usage & cost** section at the bottom (metric cards, daily trend chart, model breakdown, top workflows). All Overview metrics exclude `debug` and `eval` runs. Planned changes: see §8.
- **Runs (`src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx`, `src/components/RunFeedbackSection.tsx`)**: Grouped-by-day top-level **Runs** list with **Run Origin** filter (`debug` and `eval` excluded by default; `debug` inspectable via explicit filter). Transitions to a result-first centered `880pt` reading column Run detail: `PageHeader` with status, **Run Origin**, **Actor**, and **Conversation** badges, `"Open in editor"`, `"Re-run with same input"`, `"Save as test"`, and `"Add to Eval Suite"` actions, plus a one-line collapsible **Input** summary beneath the title → pending/resolved `ApprovalCard`s & `HumanInputCard`s → streaming `MarkdownView` **Output** with interactive `[S<n>]` `Popover` citation chips → **Feedback** (👍/👎 & correction composer) → read-only **Execution** flow component rendering the Structured Indentation Flow Tree (showing step `title`s and canonical step type labels, highlighting taken paths with status guide lines while collapsing untaken branch arms and untriggered `on_error` fallback sub-blocks into clickable 1-line summaries, expanding steps inline for I/O, tool calls, `DataTable` SQL cards, and citations, and expanding **Workflow Steps** into their **Sub-workflow Call** child-run call tree). Planned changes: see §8.
- **Workflows (`src/pages/WorkflowsPage.tsx`, `src/pages/workflows/WorkflowEvalsPanel.tsx`)**: Workflow index with an **Auto-run** filter and column (**Schedule** and **Trigger** chips), opening either a goal-based **New Workflow** chooser (asking only for a `title`, deriving an ASCII `name`, defaulting to the workspace model, and landing in `Debug` mode) or the workflow editor with top-level **Flow | Tests | Evals** (`编排 | 测试 | 评测`) tabs. Within **Flow**, a compact **Visual | Source** toggle frames a two-column workbench: left flow column framed by **Start** (`input_schema`, Auto-run, `allowed_actors`) and **Output** (`output_schema`) nodes, step rows showing `#N` + `title` + secondary mono `id`, rendered as a **Structured Indentation Flow Tree** (`18pt` indented vertical guide lines beneath `Branch` cards—displaying only the `on` expression on the parent card, merging same-target cases, nesting exclusive arm chains, and rendering 1-line jump/loop-back/end rows with inline `"+"` triggers for empty cases—plus `"On error"` fallback sub-blocks, **Loop** containers annotated with **Loop Budget**, **Parallel Group** containers, **Fan-out** stacked cards, context-wired `"+"` insertion points opening a searchable picker, and context-aware drag/reorder/delete); paired with a right **Configure | Debug** panel (`Configure` holds the per-section Basic/Advanced inspector; `Debug` offers `Single | Chat` modes tagging runs `origin: debug`, overlaying live status, latency, tokens, and taken paths while auto-collapsing untaken arms). PageBar `"N problems"` popover and inline field-level diagnostics replace the banner; `"View in source"` appears only for non-visualizable YAML/unknown-field errors. Planned changes: see §8.
- **Tools & Connections (`src/pages/ToolsMcpPage.tsx`)**: Three-tab workbench (**Connections | Tools | Background Services** / `连接 | 工具 | 后台服务`): `Connections` (HTTP/SQL/Files/**Knowledge Base**, health checks, SQL `"Allow ad-hoc SQL"` + Schema Browser, Knowledge index inspector with `doc_count`, `chunk_count`, `failures`, `"Reindex"`, upsert/delete, and live Try-Search), `Tools` (unified registry filtered by source: Built-in, Custom, From Connection, From MCP, with `"Add MCP server"` inside `"Add tool source"` and `"Generate editor types"`), and `Background Services` (**Managed Services** start/stop, auto-start, logs, restart policy). Raw YAML toggles (`connections.yaml` / `tools.yaml` / `schedules.yaml`) sit in each tab's `"…"` overflow menu.
- **Settings & UI Gallery (`src/pages/SettingsPage.tsx`, `src/pages/UiGalleryPage.tsx`)**: `720pt` grouped settings (`General` with reactive Appearance `system/light/dark` and Language `system/en/zh` choices, `Workspaces` including workspace `timezone`, `week_start`, and `Actor Groups` for `config/actors.yaml`, `Models` with `chat` vs `embedding` kinds, `Networks` managing machine-local `<marklet_home>/config/networks.yaml` profiles shared across all workspaces, `Secrets`, `Engine` including **Sandbox** outbound network rules moved from Tools, `UI Gallery`).
- **System Tray (`App.tsx`, `src/lib/trayMenu.ts`)**: Primary and secondary clicks both open the native menu bar tray menu (no separate `onClick` override); menu bar status title highlights abnormal engine/crashed service (`Abnormal`), pending approval + human-input count (`N pending`), or active running workflows (`N running`). Menu rows provide window reveal (`Show Marklet Window`), clickable engine/service/running status jump, **Needs Attention** direct jumps to pending approvals and human inputs, **New Workflow Run…** (`⌘N`), **Quick Runs** submenu (1-click pinned preset launch), **Recent Runs** submenu (latest 5 non-isolated runs with title, status, and duration), and **Quit Marklet**. Planned changes: see §8.

## 5. Motion Inventory

| Element / Transition | Mechanism & Tokens | Reduced Motion Behavior |
| --- | --- | --- |
| Buttons & IconButtons press | `activeStyle` scale `press.control` (`0.96`), `duration.settle` (`180ms`) ease-out | Instant fill change, no motion |
| Sidebar & List rows press/hover | `fill.ghostHover` (`120ms`–`180ms`), `activeStyle` scale `press.row` (`0.985`) | Instant highlight |
| Anchor popups, menus, dialogs | `popIn()` (`150ms`, `opacity [0, 1]`, `scale [0.96, 1]`, `4–8pt` slide from trigger edge, `cubic-bezier(0.16, 1, 0.3, 1)`) | Lands immediately (`createMotion`) |
| `ApprovalCard` entrance | `<Appear>` (`duration.enter` `420ms` fade + `14pt` rise) | Appears immediately at rest |
| `StepTimeline` chevron | `180ms` (`duration.settle`) `rotate` transition (`0deg` → `90deg`) | Instant toggle |
| `Accordion` chevron & panel | `180ms` (`duration.settle`) chevron `rotate` (`0deg` → `90deg`) + `revealSpring: motion.control` | Instant rotation & collapse |
| `Checkbox` indicator | `follow(motion.control)` check/minus mark scale/opacity + `duration.quick` (`120ms`) border/fill | Lands at target immediately (`reduceMotion()`) |
| `Popover` & `HoverCard` (`[S<n>]` citation chips) | `<PopIn>` `popIn()` (`150ms`) enter + `duration.quick` (`120ms`) fade/scale exit; `Escape` / Close dismisses | Appears and dismisses immediately |
| `Switch` & `Segmented` thumb | `follow()` spring (`motion.move`) and native `Tabs` thumb spring | Lands at target immediately (`reduceMotion()`) |
| `MarkdownView` live streaming | Incremental block reuse (`options={{ streaming: true }}`), zero per-token animation | No motion |
| `ToggleChip` (`allowed_actors` & Actor groups) | `duration.quick` (`120ms`) border/fill transition + `activeStyle` scale `press.control` (`0.96`) | Instant toggle, no scale |
| `SqlExecutionCard` & `DataTable` preview | `Collapsible` `revealSpring: motion.control` for long SQL details + `DataTable` hover wash (`fill.ghostHover / 2`) | Instant expand & hover |
| Test Runner Chat `List` & Prior Turns `Accordion` | Virtualized `List` (`initialScrollAtEnd`, recycled cells with parent-keyed state) + `AccordionPanel` (`motion.control`, `reveal={!reduceMotion()}`) + enabled `"Add to Eval Suite"` action feedback | Instant collapse/reveal & feedback |
| Evals Case `Accordion` & Assertion Breakdowns | `AccordionPanel` (`revealSpring: motion.control`, `reveal={!reduceMotion()}`) + `180ms` chevron rotation (`duration.settle`) + status `Badge` | Instant expand/collapse, no rotation |
| Run Feedback 👍/👎 & Knowledge Gap Write `ModalDialog` | `duration.quick` (`120ms`) border/fill tint on rating toggle + `ModalDialog` `popIn()` (`150ms`) enter/exit for KB correction review | Instant fill toggle & instant modal mount |
| `NetworkEditorDialog` & `ScheduleEditor` network `ToggleChip` | `ModalDialog` `popIn()` (`150ms`) enter/exit for profile form + `duration.quick` (`120ms`) border/fill transition and `press.control` (`0.96`) on `Any network` / profile chips | Instant modal mount & chip selection toggle |

Planned motion for the unattended-operations surfaces is listed in §8.7.

## 6. Progressive Disclosure

Marklet follows an **easy to start, possible to grow** authoring model: the Basic tier of every editing surface must be fully self-sufficient for authoring and running a complete first Workflow without opening any Advanced section.

- **Two-Tier Per-Section Disclosure**: Each editing surface (`WorkflowStepInspector`, `WorkflowSettingsCard`, `ToolEditorDialog`, `ConnectionEditorDialog`) keeps its Basic fields always visible and places Advanced fields behind a local `"Advanced"` (`"高级"`) disclosure toggle. There is no global expert/beginner mode switch.
- **Auto-Expand on Non-Default Configuration**: Whenever any field inside an Advanced section differs from its default value, that section opens automatically and displays `"N configured"` (`"已配置 N 项"`) in its disclosure header so hidden behavior cannot go unnoticed when opening an existing Workflow, tool, or connection.
- **Safety Options Stay Visible**: Safety-critical controls (such as `require_approval` on a tool and `require_approval_writes` on a connection) remain in the Basic tier and are never tucked under an Advanced disclosure.
- **No Hidden Required Fixes**: The Basic tier must never depend on editing hidden Advanced fields to satisfy validation. On a `branch` step, each case provides a Basic `"Then: end run / continue to X"` control (persisted back as `terminal: true` or `next` on the last step of that branch chain), and any static diagnostic pointing at an Advanced field provides a one-click quick fix.
- **Single-Prompt Workflows**: A `.md` Workflow declaring neither `steps` nor `##` prompt sections is treated as a single `llm` step whose prompt is the Markdown body; the editor provides a `"Convert to multi-step"` action when the author is ready to expand it.

| Surface | Basic Tier (Always Visible) | Advanced Tier (`Advanced / 高级` Disclosure) |
| --- | --- | --- |
| **Workflow Settings & Start / Output Nodes** | Workflow `title`, `description`; **Start** node (`allowed_actors`, `input_schema`, Auto-run `schedule` / `triggers` quick toggle); **Output** node (`output_schema`) | `name` identifier, `model`, `timeout`, `max_*` limits, `token_budget`, `conversation` (`max_turns`, `ttl`, `max_chars`), full `schedule` rules & `triggers` (incl. webhook `actor` & `conversation.key`) |
| **Tool Step (`tool`)** | Target `tool`, `args` | Case Map (`on` / `cases`), `foreach` / `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `parallel` |
| **LLM Step (`llm`)** | Prompt body, `output_schema` | `model` override, `temperature`, `tools` allow-list, `citations` (`off` / `optional` / `required`), `workflows`, `foreach`, `retry`, `timeout`, `on_error`, `parallel` |
| **Workflow Step (`workflow`)** | Target `workflow`, `args` | `actor` narrowing override, `conversation.key`, Case Map (`on` / `cases`), `foreach` / `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `parallel` |
| **Branch (`branch`)** | `on`, `cases`, per-case `"Then"` action | — |
| **Human Input Step (`input`)** | `form_schema`, prompt body | `timeout`, `on_error` |
| **End (`end`)** | Result prompt / template | — |
| **All Steps (Shared)** | Step `title`, `id` (auto-generated, editable in Basic or secondary metadata) | `next`, `terminal`, `set_state`, `append_context`, `max_visits` / `on_limit` |
| **Tool Editor** | `type` (`bash`/`http`/`sql`/`ts`), `name`, `description`, command / `connection` / URL / `query` / script, `connections` bindings, `require_approval` | `timeout_ms`, `max_output_chars`, `cwd`, `env`, full `parameters` schema (overrides inferred `{{placeholders}}` / `:param`), `output_schema` |
| **Connection Editor** | `kind` (`http`/`sql`/`files`/`knowledge`), `name`, `description`, `access`, `base_url` / `driver` + `url` / `root` / Knowledge `sources` + `ingest_dir` + `embedding_model`, `require_approval_writes`, `adhoc` (`"Allow ad-hoc SQL"` + Schema Browser), Knowledge inspector (`doc_count`, `chunk_count`, `failures`, `"Reindex"`, live Try-Search), `"Test connection"` | `timeout_ms`, `statement_timeout_ms`, `max_rows`, `max_response_bytes`, `max_file_bytes`, `headers`, `allowed_methods`, `include` globs, Knowledge `chunk` (`max_chars`, `overlap_chars`) |

## 7. UI Vocabulary (en / zh)

Canonical bilingual UI labels aligned with [CONTEXT.md](./CONTEXT.md). Rejected labels must not appear in user-facing UI or CLI strings.

| Concept / Role | English | 中文 | Rejected |
| --- | --- | --- | --- |
| Execution unit | Run | 运行 | Session, 会话, Trace, Job |
| Run provenance | Run Origin (`Manual` / `Debug` / `Schedule` / `Webhook` / `File watch` / `API/CLI` / `Workflow call` / `Eval`) | 运行来源（`手动` / `调试` / `定时` / `Webhook` / `文件监听` / `API/CLI` / `上游调用` / `评测`） | Run Source, Trigger source |
| `llm` step | LLM Step | AI 处理 | 模型推理, AI node |
| `tool` step | Tool Step | 调用工具 | Function step |
| `workflow` step | Workflow Step | 调用工作流 | Subflow, 子流, Sub-workflow (as step type badge) |
| `input` step | Human Input Step | 人工输入 | Prompt user |
| `branch` step | Branch | 条件分支 | Switch, Gateway |
| `end` step | End | 结束运行 | Static end, 静态结束, End (0 tok) |
| Multi-turn state | Conversation | 对话 | Session, 会话 |
| Supervised daemon process | Background Service (Managed Service) | 后台服务 | 随启服务, 常驻脚本 |
| Automated run status | Auto-run | 自动运行 | — |
| Schedule turned off by its author (`schedule.enabled: false`) | Paused | 已暂停 | Suspended, 挂起 |
| **Auto-run Suspension** (planned, see §8) | Suspended | 已挂起 | Paused, 暂停, 熔断, Circuit breaker |
| Flow endpoints | Start / Output | 开始 / 输出 | — |
| Right panel modes | Configure / Debug | 配置 / 调试 | — |
| Editor top tabs | Flow / Tests / Evals | 编排 / 测试 / 评测 | — |

## 8. Planned: Unattended Operations UX

> [!IMPORTANT]
> Decided on 2026-12-09, **not yet implemented**. Sections 4, 5 and 7 describe the current UI; this section is the agreed target for triaging unattended runs. It depends on [ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md), [ADR-0016](./docs/adr/0016-auto-run-suspension.md) and [ADR-0017](./docs/adr/0017-wall-clock-schedule-catch-up.md). Design and implementation follow the NSH Design Guides ([nsh.dev/llms.txt](https://nsh.dev/llms.txt)). Once implemented, merge this section into Sections 4, 5 and 7 and delete it. Section labels below marked *working label* are not final copy; review them in the rendered surface.

### 8.1 Primary task
The operator opens Marklet in the morning, or after a tray alert or system notification, to learn what happened while away, what is waiting on them, and what is broken, and to act on it. The objects of work are the **Workflow** (for problems) and the pending **Approval Gate** / **Human Input Step** (for decisions).

### 8.2 Overview as a triage queue
Top to bottom (the conditional **Managed Service** alert banner and the onboarding banner were not revisited and keep their current place above the queue):

1. **Needs me** (`待我处理`)
2. **Problem workflows** (`出问题的工作流`, *working label*)
3. **Since last visit** (`自上次查看以来`, *working label*)
4. **Quality**: the existing 30-day **Feedback & knowledge gaps** cards
5. **Healthy auto-runs** (`运行正常的自动运行`, *working label*), collapsed by default and showing only a count
6. **Usage & cost**, collapsed (unchanged)

The current **Auto-run health** card is replaced by items 2 and 5.

#### Needs me
- Pending approvals and human inputs, sorted by deadline (soonest first).
- Each item is an NSH [`Accordion`](https://nsh.dev/elements/accordion.md) item, collapsed by default. Its header shows the Workflow title (not its identifier), the tool name (approval) or step name (input), and the remaining time.
- The expanded panel embeds the same `ApprovalCard` / `HumanInputCard` used in Run detail (argument view and editing, note, `Reject` / `Approve`, input form), plus a secondary `Open run` button for full context. Decision buttons are visible only when an item is expanded.
- The tray **Needs Attention** rows keep jumping to the Run only; the tray offers no approve or reject.

#### Problem workflows
State-derived: one row per Workflow, removed automatically when its state clears, with no dismiss action.

| State | Clears when | Primary action |
| --- | --- | --- |
| **Auto-run Suspension** | A person resumes it, or a manual Run succeeds | `Resume auto-run` / `恢复自动运行` |
| Failing streak: latest automatic Run `Failed`, below the suspension threshold | The next automatic Run succeeds | `View latest run` / `查看最近一次运行` |
| **Token Budget** tripped | The budget window recovers | `View budget` / `查看预算` |
| Unconfigured network ([ADR-0014](./docs/adr/0014-network-gated-schedules.md)) | The network profile is configured | `Configure network…` / `配置网络…` |

- Row content: Workflow title, a state phrase (for example `Auto-run suspended · 3 consecutive failures` / `已挂起自动运行 · 连续失败 3 次`), the latest error on one line, and the time.
- One visible primary action per the table; secondary actions in a `⋯` `Menu`: `Open editor`, `Re-run with same input`, `View all runs` (Runs list filtered to that Workflow).
- Not problems (they stay under Healthy auto-runs): waiting for network, silent window, skipped by rule windows.

#### Since last visit
- One summary line, for example `Since yesterday 18:40 · 32 runs · 30 completed · 2 failed · 3 catch-ups`. Each count is a `Button` (not link-styled) that opens the Runs list filtered to "since last visit" plus the matching status. Showing catch-ups requires catch-up Runs ([ADR-0017](./docs/adr/0017-wall-clock-schedule-catch-up.md)) to be distinguishable.
- Below the summary, one row per notable event, each opening its Run: approval expired, Runs recovered after a restart, replay diverged (`replay_diverged`), side effect unknown (`interrupted_side_effect_unknown`). With no events, only the summary line shows.
- Baseline: the time of the previous Overview visit, stored in local preferences. It updates when the operator leaves Overview or the window hides to the tray, not when Overview opens, so the summary stays stable for the whole visit.

### 8.3 Attention hierarchy
- **Tray title** priority: `Abnormal` → `N pending` → `N problems` → `N running`. The tray menu adds a row `N workflows have problems — View…` that opens the Overview Problem workflows section.
- **Sidebar Overview badge**: the number of problem Workflows, in the danger tone. The unresolved negative **Feedback** count leaves the sidebar and is shown in the Quality section header.
- **System notifications** follow [ADR-0016](./docs/adr/0016-auto-run-suspension.md); the suspension notification reads `Auto-run suspended: <Workflow title>` / `已挂起 <Workflow 标题> 的自动运行`.

### 8.4 Run detail
1. **Deadline**: pending `ApprovalCard` and `HumanInputCard` show remaining and absolute time, for example `5 hours left · expires Dec 10, 09:00` / `还剩 5 小时 · 12月10日 09:00 过期`; during the final hour this line uses the danger color.
2. **Expired**: a localized `Expired` / `已过期` badge with a line stating that no one responded before the deadline and the run ended. This also fixes the current bug where `expired` falls through to the raw status string in `ApprovalCard`.
3. **Restart notice removed**: the notice "Restarting the engine aborts runs waiting for input/approval" is removed from `ApprovalCard` and `HumanInputCard`, shipping together with ADR-0015.
4. **Definition changed**: a pending card shows the inline notice `This workflow changed after it paused; later steps will run the current version.` / `暂停后工作流已被修改，后续步骤将按当前版本执行` (inline, not a banner).
5. **Recovery marker**: the Execution flow tree shows a one-line marker where execution resumed, for example `Engine restarted · resumed here at 12:03` / `引擎重启 · 12:03 已从此处继续`, based on the recovery events recorded on the Run (ADR-0015 Decision 9).
6. **New failure explanations**:
   - `replay_diverged`: `The workflow changed while paused and can't continue from where it stopped (at <step_id>).` / `暂停期间工作流被修改，无法从中断处继续（位置：<step_id>）`. Primary action: `Re-run with same input`.
   - `interrupted_side_effect_unknown`: `<tool> was running when the engine stopped; it may or may not have taken effect. Check the target system first.` / `引擎中断时 <tool> 正在执行，无法确定是否已经生效。请先到目标系统核实。` Primary action: `Re-run with same input…`, which opens an [`AlertDialog`](https://nsh.dev/elements/alert-dialog.md) titled `Run <tool> again?` / `可能重复执行 <tool>？` with `Cancel` / `取消` and `Re-run` / `重新运行`.

### 8.5 Workflows list
- The Auto-run column `Switch` keeps reflecting only the author's `schedule.enabled` (shown as `Paused` / `已暂停` when off, as today).
- Under **Auto-run Suspension**, the row also shows a danger `Suspended` / `已挂起` badge and a `Resume` / `恢复` button. The two are independent: the switch does not lift a suspension, and resuming does not edit the Workflow file.

### 8.6 Runs list
- A new `Since last visit` / `自上次查看以来` filter alongside the existing Workflow, status and origin filters, clearable like the others.

### 8.7 Motion inventory
Motion only explains a real state change.

| Element / Transition | Mechanism & Tokens | Reduced Motion Behavior |
| --- | --- | --- |
| Needs me `Accordion` expand / collapse | Existing `AccordionPanel` (`revealSpring: motion.control`) + `180ms` chevron rotation (`duration.settle`) | Instant expand / collapse |
| Needs me item leaves after a decision | Height + opacity collapse (`duration.settle`, `180ms`) + toast naming the result (e.g. `Approved crm.issue_refund`), since the object leaves view | Removed instantly; toast still shown |
| Problem workflows row leaves when its state clears | Same collapse; no toast | Removed instantly |
| Rows on first load or refresh | No entrance motion | — |
| Deadline countdown | Text updates once per minute, no motion | — |
| Tray and sidebar counts | No motion | — |
| Side-effect re-run confirmation | Platform `AlertDialog`; the system owns its motion | System-handled |

### 8.8 Keyboard paths
- Tab moves through the Needs me `Accordion` headers; Enter / Space expands; Tab then enters the embedded card (arguments, note, Reject, Approve, Open run).
- After an item is resolved, focus moves to the next item's header, or to the section heading when the list is empty.
- `⋯` menus use NSH `Menu` and its built-in keyboard behavior.
- No global shortcut approves or rejects: approvals guard side effects and must not hang on an easily mistyped key.
