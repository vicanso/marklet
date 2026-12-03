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

- **Sidebar (`src/components/Sidebar.tsx`)**: Workspace switcher dropdown menu, `New run (⌘N)`, primary navigation (`Overview`, `Runs`, `Workflows`, `Tools & Connections`), live `Needs attention` list (pending approvals, pending human inputs, and unresolved negative feedback indicator linking to Overview), live `Running` list, collapsible `Recent` list, pinned `Local engine` footer + Language menu + Light/Dark switch + `Settings`.
- **Overview (`src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewKnowledgeGapsSection.tsx`)**: Workspace dashboard metrics (`OverviewChartsAndTables`), live engine/workflow/schedule status (`OverviewLiveSections`), and 30-day **Feedback & knowledge gaps** cards grouping empty/missing-citation/negative-feedback runs with `"Add to Eval Suite"`, `"Write correction to knowledge base"` (`ModalDialog` selecting a `read_write` KB connection + editing `doc_id`, `title`, Markdown `content`), and `"Dismiss"`.
- **Runs (`src/pages/SessionsPage.tsx`, `src/components/RunExecutionView.tsx`, `src/components/RunFeedbackSection.tsx`)**: Grouped-by-day list view transitioning to a single centered `880pt` reading column run detail (`PageHeader` + run `Actor` badge + pending/resolved `ApprovalCard`s + key/value `Input` + `StepTimeline` with `DataTable`-backed SQL execution cards, highlighted `sql_rejected` errors, and interactive `[S<n>]` `Popover` citation chips + streaming `MarkdownView` `Output` with citation chips + sibling runs + Run Feedback 👍/👎 & correction composer with submitted feedback list).
- **Workflows (`src/pages/WorkflowsPage.tsx`, `src/pages/workflows/WorkflowEvalsPanel.tsx`)**: Clean workflow index with guided `"Data Q&A assistant"` (`"数据答疑助手"`) creation wizard opening into Editor / Split / Graph workbench (`CodeEditor` + `WorkflowGraphList` + `WorkflowSettingsCard` with Basic `allowed_actors` quick-picks and Advanced `triggers[].actor` + `workflow` step `actor:` narrowing override + `380pt` Test Runner drawer with `Run`, interactive `Chat` including `"Save as Test"` & `"Add to Eval Suite"`, `Tests`, and `Evals` workbench tab showing pass rate, diff-badged case `Accordion` rows, and assertion/judge/side-effect breakdowns).
- **Tools & Connections (`src/pages/ToolsMcpPage.tsx`)**: Four-tab workbench (`Connections` / `Tools` / `MCP` / `Network`) with declared Connection cards + health checks + SQL `"Allow ad-hoc SQL"` & Schema Browser (`Checkbox` table/column allowlist from `/introspect`), Knowledge Base index inspector (`doc_count`, `chunk_count`, `last_indexed_at`, `failures`, `"Reindex"`, document upsert/delete, and live Try-Search preview), read-only Built-in Tools alongside Custom SQL/HTTP/Bash/TS Tools & Connection Tools, `tools.yaml` / `connections.yaml` editing, `"Generate editor types"` action, MCP servers, and sandbox outbound host rules.
- **Settings & UI Gallery (`src/pages/SettingsPage.tsx`, `src/pages/UiGalleryPage.tsx`)**: `720pt` grouped settings (`General` with reactive Appearance `system/light/dark` and Language `system/en/zh` choices, `Workspaces` including workspace `timezone`, `week_start`, and `Actor Groups` for `config/actors.yaml`, `Models` with `chat` vs `embedding` kinds, `Secrets`, `Engine`, `UI Gallery`).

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

## 6. Progressive Disclosure

Marklet follows an **easy to start, possible to grow** authoring model: the Basic tier of every editing surface must be fully self-sufficient for authoring and running a complete first Workflow without opening any Advanced section.

- **Two-Tier Per-Section Disclosure**: Each editing surface (`WorkflowStepInspector`, `WorkflowSettingsCard`, `ToolEditorDialog`, `ConnectionEditorDialog`) keeps its Basic fields always visible and places Advanced fields behind a local `"Advanced"` (`"高级"`) disclosure toggle. There is no global expert/beginner mode switch.
- **Auto-Expand on Non-Default Configuration**: Whenever any field inside an Advanced section differs from its default value, that section opens automatically and displays `"N configured"` (`"已配置 N 项"`) in its disclosure header so hidden behavior cannot go unnoticed when opening an existing Workflow, tool, or connection.
- **Safety Options Stay Visible**: Safety-critical controls (such as `require_approval` on a tool and `require_approval_writes` on a connection) remain in the Basic tier and are never tucked under an Advanced disclosure.
- **No Hidden Required Fixes**: The Basic tier must never depend on editing hidden Advanced fields to satisfy validation. On a `branch` step, each case provides a Basic `"Then: end run / continue to X"` control (persisted back as `terminal: true` or `next` on the last step of that branch chain), and any static diagnostic pointing at an Advanced field provides a one-click quick fix.
- **Single-Prompt Workflows**: A `.md` Workflow declaring neither `steps` nor `##` prompt sections is treated as a single `llm` step whose prompt is the Markdown body; the editor provides a `"Convert to multi-step"` action when the author is ready to expand it.

| Surface | Basic Tier (Always Visible) | Advanced Tier (`Advanced / 高级` Disclosure) |
| --- | --- | --- |
| **Workflow Settings** | `name`, `description`, `allowed_actors`, `input_schema` | `model`, `output_schema`, `timeout`, `max_*` limits, `token_budget`, `conversation` (`max_turns`, `ttl`, `max_chars`), `schedule`, `triggers` (incl. webhook `actor` & `conversation.key`) |
| **`tool` Step** | Target `tool`, `args` | Case Map (`on` / `cases`), `foreach` / `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `parallel` |
| **`llm` Step** | Prompt body, `output_schema` | `model` override, `temperature`, `tools` allow-list, `citations` (`off` / `optional` / `required`), `workflows`, `foreach`, `retry`, `timeout`, `on_error`, `parallel` |
| **`workflow` Step** | Target `workflow`, `args` | `actor` narrowing override, `conversation.key`, Case Map (`on` / `cases`), `foreach` / `concurrency`, `checkpoint_key`, `retry`, `timeout`, `on_error`, `parallel` |
| **`branch` Step** | `on`, `cases`, per-case `"Then"` action | — |
| **`input` Step** | `form_schema`, prompt body | `timeout`, `on_error` |
| **All Steps (Shared)** | Step `id` | `next`, `terminal`, `set_state`, `append_context`, `max_visits` / `on_limit` |
| **Tool Editor** | `type` (`bash`/`http`/`sql`/`ts`), `name`, `description`, command / `connection` / URL / `query` / script, `connections` bindings, `require_approval` | `timeout_ms`, `max_output_chars`, `cwd`, `env`, full `parameters` schema (overrides inferred `{{placeholders}}` / `:param`), `output_schema` |
| **Connection Editor** | `kind` (`http`/`sql`/`files`/`knowledge`), `name`, `description`, `access`, `base_url` / `driver` + `url` / `root` / Knowledge `sources` + `ingest_dir` + `embedding_model`, `require_approval_writes`, `adhoc` (`"Allow ad-hoc SQL"` + Schema Browser), Knowledge inspector (`doc_count`, `chunk_count`, `failures`, `"Reindex"`, live Try-Search), `"Test connection"` | `timeout_ms`, `statement_timeout_ms`, `max_rows`, `max_response_bytes`, `max_file_bytes`, `headers`, `allowed_methods`, `include` globs, Knowledge `chunk` (`max_chars`, `overlap_chars`) |

