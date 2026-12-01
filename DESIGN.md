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

- **Sidebar (`src/components/Sidebar.tsx`)**: Workspace switcher dropdown menu, `New run (⌘N)`, primary navigation (`Runs`, `Workflows`, `Tools & MCP`), live `Needs approval` list, live `Running` list, collapsible `Recent` list, pinned `Local engine` footer + Language menu + Light/Dark switch + `Settings`.
- **Runs (`src/pages/SessionsPage.tsx`)**: Grouped-by-day list view transitioning to a single centered `880pt` reading column run detail (`PageHeader` + pending/resolved `ApprovalCard`s + key/value `Input` + `StepTimeline` + streaming `MarkdownView` `Output` + sibling runs).
- **Workflows (`src/pages/WorkflowsPage.tsx`)**: Clean workflow index opening into Editor / Split / Graph workbench (`CodeEditor` + `WorkflowGraphList` + `380pt` Test Runner drawer with live `ApprovalCard` & `StepTimeline`).
- **Tools & MCP (`src/pages/ToolsMcpPage.tsx`)**: Flat `SettingsGroup` lists for persistent MCP servers and unified tools with inline schema & JSON test execution, plus `tools.yaml` editor tab.
- **Settings & UI Gallery (`src/pages/SettingsPage.tsx`, `src/pages/UiGalleryPage.tsx`)**: `720pt` grouped settings (`General` with reactive Appearance `system/light/dark` and Language `system/en/zh` choices, `Workspaces`, `Models`, `Secrets`, `Engine`, `UI Gallery`).

## 5. Motion Inventory

| Element / Transition | Mechanism & Tokens | Reduced Motion Behavior |
| --- | --- | --- |
| Buttons & IconButtons press | `activeStyle` scale `press.control` (`0.96`), `duration.settle` (`180ms`) ease-out | Instant fill change, no motion |
| Sidebar & List rows press/hover | `fill.ghostHover` (`120ms`–`180ms`), `activeStyle` scale `press.row` (`0.985`) | Instant highlight |
| Anchor popups, menus, dialogs | `popIn()` (`150ms`, `opacity [0, 1]`, `scale [0.96, 1]`, `4–8pt` slide from trigger edge, `cubic-bezier(0.16, 1, 0.3, 1)`) | Lands immediately (`createMotion`) |
| `ApprovalCard` entrance | `<Appear>` (`duration.enter` `420ms` fade + `14pt` rise) | Appears immediately at rest |
| `StepTimeline` chevron | `180ms` (`duration.settle`) `rotate` transition (`0deg` → `90deg`) | Instant toggle |
| `Switch` & `Segmented` thumb | `follow()` spring (`motion.move`) and native `Tabs` thumb spring | Lands at target immediately (`reduceMotion()`) |
| `MarkdownView` live streaming | Incremental block reuse (`options={{ streaming: true }}`), zero per-token animation | No motion |
