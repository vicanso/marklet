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
> The screen hierarchy and editor layout below reflect the **Phase 10–11 shipped UI** ([docs/specs/phase-10-ux-overhaul.md](./docs/specs/phase-10-ux-overhaul.md), [docs/specs/phase-11-unattended-operations.md](./docs/specs/phase-11-unattended-operations.md)), covering the unattended operations triage workflow ([ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md), [ADR-0016](./docs/adr/0016-auto-run-suspension.md), [ADR-0017](./docs/adr/0017-wall-clock-schedule-catch-up.md)).

- **Sidebar (`src/components/Sidebar.tsx`)**: Workspace switcher dropdown, `New run (⌘N)`, `⌘K` search entry; 4 primary navigation items (`Overview` with problem **Workflows** count badge in danger tone, `Runs` with live running count badge, `Workflows`, `Tools & Connections`); **Needs attention** (pending approvals and pending human inputs) placed directly under primary navigation; **Quick Runs** collapsed by default and shown only when presets exist; single-row footer with engine status indicator dot (turns red when abnormal; click for details) + `Settings`. Unresolved negative **Feedback** count lives in the Overview **Quality** section header rather than the sidebar. Language and Light/Dark switches live in Settings, the native menu bar, and `⌘K` rather than the sidebar footer; the top engine-status line, **Running** list, and **Recent** list are removed.
- **Overview (`src/pages/OverviewPage.tsx`, `src/pages/overview/`)**: Unattended-operations triage queue ordered top to bottom as: conditional abnormal **Managed Service** alert banner → conditional onboarding banner (new workspaces only) →
  1. **Needs me** (`待我处理`): pending **Approval Gates** and **Human Input Steps** sorted soonest-deadline first as NSH `Accordion` items collapsed by default (header shows Workflow `title`, tool or step name, and remaining time; expanded panel embeds `ApprovalCard` / `HumanInputCard` + secondary `Open run` button; decision buttons are visible only when expanded; `Tab` traverses headers, `Enter`/`Space` expands, `Tab` enters the embedded card, focus advances to the next header or the section heading on resolution; no global approve/reject shortcut).
  2. **Problem workflows** (`异常工作流`): state-derived (`GET /api/v1/overview/problems`, covering both scheduled and trigger-only `webhook`/`file_watch` Workflows), strictly one row per affected Workflow with no dismiss action and auto-removal when state clears. Covers **Auto-run Suspension** (`Resume auto-run` / `恢复自动运行`), **Token Budget** tripped (`View budget` / `查看预算`), unconfigured network (`Configure network…` / `配置网络…`), and failing streak below threshold (`View latest run` / `查看最近一次运行`), each with Workflow `title`, state phrase, 1-line latest error, time, primary `Button`, and `⋯` `DropdownMenu` (`Open editor`, `Re-run with same input`, `View all runs`). Waiting-for-network, silent-window, and rule-window skips stay under **Healthy auto-runs**.
  3. **Since last visit** (`自上次查看以来`): summary line with `Button` counts (`N runs`, `N completed`, `N failed`, `N catch-ups` when `> 0`) jumping to filtered **Runs** (`since` + matching status/catch-up), plus notable event rows below (approval expired, recovered after restart, `replay_diverged`, `interrupted_side_effect_unknown`; omitted when empty). Baseline (`last_overview_visit_at` in local preferences) captures on enter and updates only when leaving Overview, hiding the window to tray, or quitting.
  4. **Quality**: 30-day **Feedback & knowledge gaps** cards with unresolved negative **Feedback** count badge in its header, `"Add to Eval Suite"`, `"Write correction to knowledge base"` `ModalDialog`, and `"Dismiss"`.
  5. **Healthy auto-runs** (`运行正常的自动运行`): collapsed by default showing only its count, expanding to list healthy scheduled and trigger-only Workflows (including waiting-for-network and silent-window items).
  6. **Usage & cost**: single collapsible section at the bottom (metric cards, daily trend chart, model breakdown, top workflows). All Overview metrics exclude `debug` and `eval` runs.
- **Runs (`src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx`, `src/components/RunFeedbackSection.tsx`)**: Grouped-by-day top-level **Runs** list with Workflow, status (`All | Waiting | Running | Completed | Failed`), **Run Origin** (`debug` and `eval` excluded by default; `debug` inspectable via explicit filter), and clearable `Since last visit` / `Catch-ups` filters. Transitions to a result-first centered `880pt` reading column Run detail: `PageHeader` with status, **Run Origin**, **Actor**, and **Conversation** badges, `"Open in editor"`, `"Re-run with same input"`, `"Save as test"`, and `"Add to Eval Suite"` actions, plus a one-line collapsible **Input** summary beneath the title → pending/resolved `ApprovalCard`s & `HumanInputCard`s (minute-granularity remaining + absolute deadline turning danger in the final hour, inline `definition_changed` notice when the workflow changed after pausing, localized `Expired` / `已过期` badge + explanation, no restart-aborts warning) → structured failure explanations for `replay_diverged` (with `Re-run with same input`) and `interrupted_side_effect_unknown` (with `Re-run with same input…` opening a platform `AlertDialog` titled `Run <tool> again?` / `可能重复执行 <tool>？`) → streaming `MarkdownView` **Output** with interactive `[S<n>]` `Popover` citation chips → **Feedback** (👍/👎 & correction composer) → read-only **Execution** flow tree rendering the Structured Indentation Flow Tree (including 1-line **Run Recovery** markers `Engine restarted · resumed here at HH:MM` from `run.recovery_events`, step `title`s, canonical step type labels, highlighted taken paths, collapsed untaken branch arms and untriggered `on_error` fallback sub-blocks, inline step I/O, tool calls, `DataTable` SQL cards, citations, and **Sub-workflow Call** child-run call trees).
- **Workflows (`src/pages/WorkflowsPage.tsx`, `src/pages/workflows/WorkflowEvalsPanel.tsx`)**: Workflow index with an **Auto-run** filter and column (**Schedule** `Switch` reflecting only `schedule.enabled` — shown as `Paused` / `已暂停` when off — plus independent danger `Suspended` / `已挂起` badge and `Resume` / `恢复` button under **Auto-run Suspension**, alongside **Trigger** chips), opening either a goal-based **New Workflow** chooser (asking only for a `title`, deriving an ASCII `name`, defaulting to the workspace model, and landing in `Debug` mode) or the workflow editor with top-level **Flow | Tests | Evals** (`编排 | 测试 | 评测`) tabs. Within **Flow**, a compact **Visual | Source** toggle frames a two-column workbench: left flow column framed by **Start** (`input_schema`, Auto-run, `allowed_actors`) and **Output** (`output_schema`) nodes, step rows showing `#N` + `title` + secondary mono `id`, rendered as a **Structured Indentation Flow Tree** (`18pt` indented vertical guide lines beneath `Branch` cards—displaying only the `on` expression on the parent card, merging same-target cases, nesting exclusive arm chains, and rendering 1-line jump/loop-back/end rows with inline `"+"` triggers for empty cases—plus `"On error"` fallback sub-blocks, **Loop** containers annotated with **Loop Budget**, **Parallel Group** containers, **Fan-out** stacked cards, context-wired `"+"` insertion points opening a searchable picker, and context-aware drag/reorder/delete); paired with a right **Configure | Debug** panel (`Configure` holds the per-section Basic/Advanced inspector; `Debug` offers `Single | Chat` modes tagging runs `origin: debug`, overlaying live status, latency, tokens, and taken paths while auto-collapsing untaken arms). PageBar `"N problems"` popover and inline field-level diagnostics replace the banner; `"View in source"` appears only for non-visualizable YAML/unknown-field errors.
- **Tools & Connections (`src/pages/ToolsMcpPage.tsx`)**: Three-tab workbench (**Connections | Tools | Background Services** / `连接 | 工具 | 后台服务`): `Connections` (HTTP/SQL/Files/**Knowledge Base**, health checks, SQL `"Allow ad-hoc SQL"` + Schema Browser, Knowledge index inspector with `doc_count`, `chunk_count`, `failures`, `"Reindex"`, upsert/delete, and live Try-Search), `Tools` (unified registry filtered by source: Built-in, Custom, From Connection, From MCP, with `"Add MCP server"` inside `"Add tool source"` and `"Generate editor types"`), and `Background Services` (**Managed Services** start/stop, auto-start, logs, restart policy). Raw YAML toggles (`connections.yaml` / `tools.yaml` / `schedules.yaml`) sit in each tab's `"…"` overflow menu.
- **Settings & UI Gallery (`src/pages/SettingsPage.tsx`, `src/pages/UiGalleryPage.tsx`)**: `720pt` grouped settings (`General` with reactive Appearance `system/light/dark` and Language `system/en/zh` choices, `Workspaces` including workspace `timezone`, `week_start`, and `Actor Groups` for `config/actors.yaml`, `Models` with `chat` vs `embedding` kinds, `Networks` managing machine-local `<marklet_home>/config/networks.yaml` profiles shared across all workspaces, `Secrets`, `Engine` including **Sandbox** outbound network rules moved from Tools, `UI Gallery`).
- **System Tray & Notifications (`App.tsx`, `src/lib/trayMenu.ts`, `src/lib/systemNotifications.ts`)**: Primary and secondary clicks both open the native menu bar tray menu (no separate `onClick` override); menu bar status title priority is `Abnormal` → `N pending` → `N problems` → `N running`. Menu rows provide window reveal (`Show Marklet Window`), clickable engine/service/running status jump, `N workflows have problems — View…` jumping to Overview Problem workflows, **Needs Attention** direct jumps to pending approvals and human inputs (no inline approve/reject in tray), **New Workflow Run…** (`⌘N`), **Quick Runs** submenu (1-click pinned preset launch), **Recent Runs** submenu (latest 5 non-isolated runs with title, status, and duration), and **Quit Marklet**. System notifications follow streak-aware planning ([ADR-0016](./docs/adr/0016-auto-run-suspension.md), notifying `Auto-run suspended: <Workflow title>` / `已挂起 <Workflow 标题> 的自动运行` on the 3rd consecutive failure) plus a dedicated **Approval Gate** expiry notification ([ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md)).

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
| Overview Needs me `Accordion` expand / collapse | `AccordionPanel` (`revealSpring: motion.control`) + `180ms` chevron rotation (`duration.settle`) | Instant expand / collapse |
| Overview Needs me item leaves after a decision | Height + opacity collapse (`duration.settle`, `180ms`) + toast naming the result (e.g. `Approved crm.issue_refund`) | Removed instantly; toast still shown |
| Overview Problem workflows row leaves when state clears | Height + opacity collapse (`duration.settle`, `180ms`); no toast | Removed instantly |
| Overview triage rows on first load or refresh | No entrance motion | — |
| Pending approval / input deadline countdown | Text updates once per minute, no motion | — |
| Tray and sidebar problem/attention counts | No motion | — |
| Side-effect unknown re-run confirmation | Platform `AlertDialog` (`confirmDestructiveAction`); system owns motion | System-handled |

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
| **Auto-run Suspension** | Suspended | 已挂起 | Paused, 暂停, 熔断, Circuit breaker |
| Flow endpoints | Start / Output | 开始 / 输出 | — |
| Right panel modes | Configure / Debug | 配置 / 调试 | — |
| Editor top tabs | Flow / Tests / Evals | 编排 / 测试 / 评测 | — |
