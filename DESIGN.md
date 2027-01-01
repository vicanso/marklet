# Marklet Design Standards

> [!NOTE]
> Marklet's design system is anchored in Apple's *Designing Fluid Interfaces* (WWDC 2018), *The Details of UI Typography* (WWDC 2020), and *Principles of Great Design* (WWDC 2026), mapped onto **NSH 0.10.0** native capabilities (`spring(stiffness, damping)` transitions, `glassEffect`, `backdropFilter`, `transformOrigin`, `letterSpacing`, `borderCurve: "continuous"`, and `reduceMotion`).
>
> Sections **§§6–8** document the **Phase 10–11 shipped UI** ([Phase 10 Spec](./docs/specs/phase-10-ux-overhaul.md), [Phase 11 Spec](./docs/specs/phase-11-unattended-operations.md), [ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md), [ADR-0016](./docs/adr/0016-auto-run-suspension.md), [ADR-0017](./docs/adr/0017-wall-clock-schedule-catch-up.md)). Sections **§§1–5** define the **normative Apple-aligned visual, material, typographic, and spring-physics specification** whose token and primitive rollout is tracked in **§9**.

---

## 1. Design Philosophy & Eight Principles

**Core Thesis & Target Emotion**: Marklet is a calm, deterministic, high-agency unattended-operations workbench. The interface should stop feeling like a machine of boxes and timers and instead feel like a responsive physical extension of the operator—predictable under load, honest about risk and state, and effortless to redirect mid-motion.

Every design decision serves four human needs: **safety / predictability**, **understanding**, **achievement**, and **joy**.

### Apple's Eight Principles in Marklet

1. **Purpose** — Build with intention; decide what *not* to build. Unattended automation competes for operator attention, so every badge, alert banner, and notification earns its presence (for example, streak-aware Auto-run Suspension notifications instead of per-failure alarm fatigue).
2. **Agency** — Keep the operator in control with non-blocking inspection, reversible edits, and interruptible transitions. Reserve modal confirmations (`AlertDialog`) strictly for genuinely irreversible or side-effect-ambiguous actions (such as re-running after `interrupted_side_effect_unknown`); never overuse confirmation dialogs until users click through blindly.
3. **Responsibility** — Surface operational risk at the moment of decision, transparently and proportionally: safety toggles (`require_approval`, `require_approval_writes`) stay in Basic tier, pending approvals display live deadlines and stale-workflow warnings (`definition_changed`), and replay divergence prevents silent duplication.
4. **Familiarity** — Honor macOS desktop conventions and spatial physics: left sidebar + top draggable chrome aligned with system traffic lights, `⌘K` command palette, `⌘N` new run, `Escape` overlay dismissal, and symmetric panel paths so behavior is predictable without explanation.
5. **Flexibility** — Adapt cleanly between compact desktop pointer workflows (`32pt` controls, keyboard traversal across Overview accordions, `880pt` reading column) and touch targets (`44pt` hit areas), reactive Light / Dark appearance, bilingual `en` / `zh` locales, and workspace-scoped customization.
6. **Simplicity — Not Minimalism** — Strip noise without burying essential operational context. Adding clarity simplifies: a `1-line` last error or remaining minute deadline on an Overview card eliminates a drill-down click; Basic tiers remain self-sufficient while Advanced parameters live one local disclosure deeper.
7. **Craft** — Precision builds operational trust. Continuous-curve radii, size-calibrated optical tracking, `tabular-nums` alignment on counts/latencies/IDs, crisp icons via `nsh-icon`, zero overlapping window chrome, and smooth interruptible springs replace ad-hoc spacing and jarring layout jumps.
8. **Delight** — Emerges naturally from getting the first seven principles right: material depth that separates without clutter, switches and sheets that inherit momentum cleanly, and calm resolution when a triage queue clears—never decorative confetti.

### Tactical Rules

- **Four Feedback Kinds**: Distinguish **status** (running dot, live log stream, streak counts), **completion** (toast naming the approved action or completed task), **warning** (network unconfigured, approaching deadline, `Auto-run Suspension`), and **error** (inline field-level diagnostics next to the offending control rather than only on save/submit).
- **Wayfinding**: Every screen clearly answers *Where am I?* (`PageBar` title + sidebar active pill), *Where can I go?* (`Sidebar` + `⌘K` + contextual `Open editor`), *What's there?* (counts and concise state phrases), and *How do I get out?* (`back` link, `Escape`, scrim click). Never trap focus or navigation.
- **Grouping & Mapping**: Proximity implies causality. Put decision actions inside the item they govern, place `Schedule` switches beside `Auto-run` state chips, and wire `+` / drag affordances directly on the flow tree they mutate.
- **Specific Labels**: Navigation and status labels name concrete contents (`Overview`, `Runs`, `Workflows`, `Tools & Connections`, `Needs me`, `Problem workflows`)—never vague umbrellas (`Home`, `Dashboard`, `Misc`).
- **Interactive Prototyping & Frame Review**: Motion, materials, and optical typography live together inside [`src/pages/UiGalleryPage.tsx`](./src/pages/UiGalleryPage.tsx) (`UI Gallery`) and must be evaluated interactively (including slow-motion inspection) rather than treated as static mockups or post-hoc CSS polish.

---

## 2. Materials, Depth & Surface Hierarchy

Marklet uses **tiered translucent materials** grounded in NSH 0.10.0 (`glassEffect` for native Apple Liquid Glass on macOS 26+ / iOS 26+, paired with `backdropFilter` blur + saturate fallbacks on earlier macOS/desktop platforms, and opaque surface fallbacks where backdrop filtering is unavailable).

| Surface Tier | Role & Components | Material Treatment (NSH 0.10.0) | Separation & Scrim |
| --- | --- | --- | --- |
| **Canvas (Opaque)** | Root workspace page (`background`), cards (`surface`), recessed wells (`inset`), inputs (`field`) | Paper `#fafafa` (light) / Graphite `#171719` (dark); active floating page adopts `16pt` top-left/bottom-left continuous corners + `pageShadow` when sidebar is open | Card hairlines (`line`), soft recessed shadows, no blur |
| **Heavy Translucent Chrome (Structural)** | `Sidebar` (`264pt`, [`src/components/Sidebar.tsx`](./src/components/Sidebar.tsx)) and `PageBar` (`52pt` via `WindowTitleBar` in [`src/ui/layout.tsx`](./src/ui/layout.tsx)) | Thick translucent `sidebar` / `background` tint + `backdropFilter: "blur(24px) saturate(180%)"` (and native `glassEffect: "regular"` on macOS 26+ / iOS 26+) with content scrolling underneath | Soft scroll-edge transition instead of hard structural dividers where floating chrome covers scrolling content |
| **Light Floating Glass (Overlays)** | `DropdownMenu`, `Popover`, `HoverCard`, `CommandPalette`, `Sheet`, `AppToastStack` ([`src/ui/menu.tsx`](./src/ui/menu.tsx), [`src/ui/popover.tsx`](./src/ui/popover.tsx), [`src/ui/overlays.tsx`](./src/ui/overlays.tsx)) | `menuGlass`: native `glassEffect: "regular"` on macOS 26+ / iOS 26+; earlier systems use semi-opaque `popover` tint + `backdropFilter: "blur(20px) saturate(180%)"` + subtle specular top edge; Linux and Android &lt; 12 render opaque `popover` | Specular hairline edge + elevation shadow scaled to surface size |

### Material Discipline Rules

1. **Material Weight Encodes Hierarchy**: Darker/thicker structural chrome separates persistent navigation (`Sidebar`, `PageBar`), while lighter glass highlights transient interactive surfaces (`DropdownMenu`, `Popover`, `CommandPalette`, `Toast`).
2. **Never Stack Light on Light**: Never place a light translucent floating surface directly on top of another light translucent layer; contrast and legibility collapse. Nested menus or stacked overlays step opacity/elevation clearly.
3. **Bigger Surfaces Read Thicker**: Large floating containers (`CommandPalette`, `Sheet`, `ModalDialog`) carry stronger blur/elevation (`0 12px 32px` shadow range) than compact chips, badges, or tooltips, and deepen separation over dense text/flow canvases.
4. **Dim to Focus, Separate to Keep Flow**:
   - **Blocking modal tasks** (`ModalDialog`, `CommandPalette`, blocking `Sheet`) pair the elevated surface with `token("scrim")` dimming so the background steps back.
   - **Parallel non-blocking work** ([`WorkspacePanelColumn`](./src/components/panels/WorkspacePanelColumn.tsx), `WorkflowConfigurePanel` right inspector) uses surface separation and offset **without** a scrim so the operator can move freely between canvas and panel.
   - **Stacked sheets** progressively dim and recess parent layers beneath the active sheet.
5. **Vibrancy & Legibility Over Blur**: On translucent chrome, avoid washed-out flat gray labels: keep primary text at full foreground contrast, secondary labels legible (`muted` / elevated weight `500`–`600` for small controls + slight positive tracking), and place saturated status colors on solid/tinted pills (`Badge`, `Indicator`) rather than thin translucent strokes.
6. **Scroll-Edge Separation Over Hard Hairlines**: Prefer a subtle scroll-edge fade/blur seam over static `0.5px`/`1px` structural borders wherever content scrolls beneath floating chrome (`PageBar` / `Sidebar`).
7. **Materialize, Don't Just Fade**: Glass overlays animate `blur()` (`transitionProperty: "filter"`) and subtle `scale` alongside `opacity` on enter/exit so overlays feel like physical material resolving into view rather than flat ghost fades.
8. **Window Titlebar Inset Invariant (`WindowTitleBar`)**: `BaseTitleBar` in [`src/ui/layout.tsx`](./src/ui/layout.tsx) owns host-level `paddingLeft`/`paddingRight` for dynamic macOS traffic-light insets. Any translucent `PageBar` or sidebar titlebar wrapper **must** split caller padding and horizontal row layout onto an inner child `<View>` and never pass `paddingLeft`/`paddingRight` directly to `BaseTitleBar`.

---

## 3. Palette Roles, Radius Ladder & Control States

### Restrained Neutral Ink Accent

Marklet preserves a **quiet monochrome neutral ink** accent (`brand` / `brand-fill` / `primary`: `#111111` light, `#f5f5f5` dark) in [`theme.json`](./theme.json) so user workflow data, semantic operational statuses, and glass depth lead the hierarchy rather than decorative brand chrome.

- **Cleanup Mandate (`src/ui/finishes.json`, `src/ui/theme.ts`)**: Legacy citrus values (`#c3ea6c`, `#cdf47c`, `#8db536`, `#9cc43a`) in [`src/ui/finishes.json`](./src/ui/finishes.json) (`fill`) and stale "one citrus accent" JSDoc comments in [`src/ui/theme.ts`](./src/ui/theme.ts) must be replaced with unified neutral ink / semantic `info` fills so `finishes.json`, `theme.json`, and `theme.ts` speak one palette language.

### Semantic Color Tokens (`src/ui/theme.ts`, `theme.json`)

Every color in TSX comes strictly from `colors` / `tints` / `token()` getters read inside reactive scopes (never pre-evaluating `colors.*` outside reactive JSX expressions so live Light/Dark switching stays intact):

- **Surfaces & Hairlines**: `background`, `surface` (`card`), `inset`, `raised`, `field`, `fieldBorder` (`input`), `border`, `line`, `sidebar`, `popover`
- **Text & Ink**: `text` (`foreground`), `muted` (`muted-foreground`), `faint`, `code`, `popoverText`
- **Interactive & Ink Accent**: `accent` (`brand` `#111111` / `#f5f5f5`), `accentFill` (`brand-fill`), `onAccent` (`on-brand`), `light` (`primary`), `onLight` (`primary-foreground`), `track`, `knob`
- **Semantic Statuses**: `info` (running blue), `pending` / `warn` (waiting yellow/amber), `up` / `switchOn` (done/online green), `down` / `danger` (`destructive` red), plus translucent `tints.*`

### Radius Ladder (`src/ui/tokens.ts`)

- `corner.sheet` / `corner.composer` (`24pt`) > `corner.dialog` (`16pt`) > `corner.field` (`10pt`) > `corner.control` / `corner.item` (`8pt`) > `corner.icon` (`6pt`) > `corner.badge` (`5pt`) > `corner.key` (`4pt`)
- Every rounded surface uses `borderCurve: "continuous"` (except circular pills / avatar dots). Nested elements compute concentric corners (`innerRadius = Math.max(4, outerRadius - padding)` — e.g., `menuRowCorner`). Small buttons never become pills.

### Interactive Fill & Edge Steps

- **Fill opacity steps (`fill`)**: `rest` (`0.07`), `hover` (`0.12`), `press` (`0.16`), `ghostHover` (`0.10`), `ghostPress` (`0.15`), `selected` (`0.12`), `menuOpen` (`0.06`)
- **Edge opacity steps (`edge`)**: `rest` (`0.11`), `hover` (`0.18`), keyboard `focusRing()` (`3pt` halo on `token("ring")`)
- **Disabled state**: Drops to `0.45` opacity with zero hover or press scale response.

### Component Boundary (`src/ui/`)

- Feature modules (`App.tsx`, `src/components/`, `src/pages/`) compose primitives exclusively from `src/ui/` and layout primitives (`View`, `Text`, `ScrollView`, `Each`, `If`, etc.) from `nsh` — **never** importing `nsh/base` directly.
- Icons render exclusively through [`src/ui/icons.tsx`](./src/ui/icons.tsx) (`nsh-icon` + `nsh-icon-lucide`); zero Unicode symbol substitutes.

---

## 4. Typography — Optical Sizing, Tracking & Leading

Marklet uses the platform's system typeface by default (SF Pro on macOS, carrying native optical-size shapes and balanced Latin/CJK metrics). Custom display fonts are not used without explicit need.

### Type Rules

1. **Tracking Is Size-Specific**: Never reuse a single fixed `letterSpacing` across headings and captions. Large headlines use **negative tracking** (letters read looser as point size grows); body text stays at **`0`**; compact captions, badges, and uppercase section eyebrows use **slightly positive tracking** for legibility at small sizes.
2. **Leading Scales Inversely With Size & Density**: Headlines stay tight; multi-paragraph Markdown prose and CJK body copy breathe (`1.45–1.50×`); dense tables, YAML editors, and badges tighten vertical rhythm (`1.30–1.35×`).
3. **Hierarchy From Set (Weight + Size + Leading)**: Establish emphasis through coordinated weight (`500`/`600`), contrast (`text` vs `muted` vs `faint`), size, and leading rather than inflating font sizes alone.
4. **Monospace & Tabular Figures**: Code, identifiers, YAML/JSON, step `id`s, and CLI parameters use `mono`; numeric counts, durations, token totals, latencies, and timestamps use system numerals with `fontVariant: ["tabular-nums"]`.
5. **Scale Layout With Text**: Spacing (`space`), row heights (`minHeight`), and padding scale cleanly alongside font sizing (`touch` vs desktop metrics in [`src/ui/tokens.ts`](./src/ui/tokens.ts)) so larger text never clips inside fixed boxes.

### Optical Scale Table (`letterSpacing` & `lineHeight` Paired by Role)

| Role | Desktop Size | Touch Size | Weight | Leading (`lineHeight`) | Tracking (`letterSpacing`) | Usage |
| --- | --- | --- | --- | --- | --- | --- |
| **Run Headline / Display** | `20pt` | `22pt` | `600` | `26pt` (`1.30×`) | `-0.4pt` (`-0.02em`) | Run detail titles, primary empty/hero titles |
| **Page Bar / Sidebar / Dialog Title** | `16pt` | `17pt` | `600` | `22pt` (`1.38×`) | `-0.24pt` (`-0.015em`) | `PageBar` title, Sidebar title, `ModalDialog` header |
| **Section / Card Title** | `15pt` | `16pt` | `600` | `21pt` (`1.40×`) | `-0.15pt` (`-0.01em`) | Workflow card titles, Sheet subheaders, Empty titles |
| **Primary Body / Row** | `14pt` (`14–14.5pt`) | `16–17pt` | `400`–`500` | `21pt` prose / `20pt` row | `0pt` | Workflow rows, prose output, button labels (`14pt`/`500`), inputs |
| **Secondary Meta / Description** | `13pt` | `14pt` | `400`–`500` | `19pt` (`1.46×`) | `+0.05pt` (`+0.004em`) | Row subtitles, dialog/sheet descriptions, timestamps |
| **Caption / Badge / Key / Label** | `12pt` | `12–13pt` | `500`–`600` | `16pt` (`1.33×`) | `+0.12pt` (`+0.01em`); uppercase `+0.4pt` | `Badge`, `Kbd`, `SectionLabel`, small chips & eyebrows |
| **Count Pill** | `10.5–11pt` | `11pt` | `600` | `14pt` | `+0.15pt`, `tabular-nums` | Sidebar `Count` pills, unread/problem counters |

---

## 5. Fluid Motion, Physics & Direct Manipulation

> Motion and visuals are designed together: every interactive animation must start from its live presentation value, inherit pointer velocity where applicable, never lock out input, and respect `reduceMotion()`.

### 1. Immediate Response (Kill Latency)

- **Respond on pointer-down, never wait for release**: Interactive controls (`Button`, `IconButton`, `ActionSurface`, `ToggleChip`, selectable rows) compress immediately on press (`press.control = 0.97` with crisp `100ms` ease-out or `spring.press`; rows `press.row = 0.985`).
- **Continuous feedback during gestures**: Drag-to-reorder workflow steps, resize handles (`SplitPaneGroup`), and swipe-to-dismiss toasts update 1:1 throughout the gesture rather than animating only on release.
- **Zero artificial delays**: Avoid unnecessary debounces, transition holdoffs, or double-tap delays on paths without double-tap semantics.

### 2. Interruptibility

- Never block or disable user input while an overlay, accordion, sheet, or switch is mid-transition.
- Start any re-targeted animation from the **live presentation value** (`spring(stiffness, damping)` natively re-targets without resetting to start), blending velocity smoothly instead of hard-cutting ("brick wall" reversal).
- Decompose 2D canvas/drag motion into independent `X` and `Y` springs whenever dual-axis velocity differs.

### 3. Spring-First System `(dampingRatio ζ, response T)`

Think in two Apple parameters — **Damping Ratio (`ζ`)** (`1.0` critically damped, zero bounce; `~0.8` slight momentum bounce) and **Response (`T`, seconds)** — mapped to NSH unit-mass `spring(stiffness, damping)`:

```text
ω₀ = 2π / T
stiffness = ω₀²
damping   = 2 · ζ · ω₀
```

- **Default to `ζ = 1.0` (no overshoot)** for menus, popovers, dialogs, switches settling from clicks, accordions, checkboxes, and chevrons.
- **Reserve `ζ < 1.0` (`~0.8`) exclusively for momentum-driven interactions** (gesture flicks, swipe-dismiss snaps, dragged canvas drops, rapid thumb transfers).

| Spring Token | Target `(ζ, T)` | NSH `spring(stiffness, damping)` | Use Cases |
| --- | --- | --- | --- |
| `spring.press` | `(1.0, 0.16s)` | `{ stiffness: 1542, damping: 78 }` | Instant press settle (`0.97 ↔ 1.0`), chip/icon glyph swap |
| `spring.control` | `(1.0, 0.25s)` | `{ stiffness: 632, damping: 50 }` | Default interactive UI: anchored popups, `ModalDialog`, `Checkbox`, chevrons, `AccordionPanel` |
| `spring.surface` | `(1.0, 0.35s)` | `{ stiffness: 322, damping: 36 }` | Structural layout shifts, triage row collapse, panel/card reposition (Apple `1.0 / 0.3–0.4s`) |
| `spring.momentum` | `(0.82, 0.32s)` | `{ stiffness: 386, damping: 32 }` | Gesture/flick interactions only: swipe-to-dismiss `Toast`, flicked `Sheet`, `Switch` / `Segmented` thumb travel |

### 4. Direct Manipulation, Velocity Handoff, Momentum Projection & Rubber-Banding

- **1:1 Drag & Grab Offset**: Record the initial offset between pointer and element origin at `pointerdown`, capture pointer events across container bounds, require `~10px` directional hysteresis before locking a drag/swipe axis, detect plausible gestures in parallel, and support drag-away press cancellation.
- **Velocity Handoff**: On gesture release, hand the trailing pointer velocity into the spring (`relativeVelocity = gestureVelocity / (targetValue - currentValue)` for normalized spring APIs) so drag-to-spring feels seamless.
- **Momentum Projection**: Determine commit/dismiss vs snap-back targets from projected momentum rather than raw release position:
  ```text
  project(v, d = 0.998) = (v / 1000) * d / (1 - d)
  projectedEndpoint     = currentPosition + project(releaseVelocity)
  ```
- **Rubber-Banding Boundaries**: Apply progressive damping when pulling past scroll, drawer, or split-pane limits instead of hard stops:
  ```text
  rubberband(overshoot, dimension, constant = 0.55) =
    (overshoot * dimension * constant) / (dimension + constant * |overshoot|)
  ```

### 5. Spatial Consistency & Trajectory Hinting

- **Symmetric Enter / Exit Paths**: Whatever edge introduces a surface is the edge it returns to — a right-docked `Sheet` slides in from the right and dismisses to the right; anchored `Popover` / `HoverCard` / `DropdownMenu` origins lock `transformOrigin` to the trigger-facing edge (`top` / `bottom` / `left` / `right`) so scale and translation emerge from the triggering control.
- **Hint in Trajectory**: Intermediate frames align rotation/scale/translation toward the destination (e.g., chevrons rotating cleanly on disclosure; glass blur clearing as scale approaches `1.0`).

### 6. Frame-Level Smoothness & Multimodal Feedback

- **Compositor-Only Animation**: Animate `transform`, `opacity`, and lone `filter: blur(...)` radii—avoid animating layout widths/margins per frame except where native `AccordionPanel` / `ResizablePanel` handle layout geometry smoothly. `MarkdownView` streaming updates incrementally without per-token bounce.
- **Multimodal Rules (Causality, Harmony, Utility)**: System sounds/haptics/toast feedback fire synchronously with the causal state commit (toggle flip, run approval, terminal alert) and are reserved for meaningful state transitions—never noisy micro-confirmations.

### 7. Accessibility — Reduced Motion, Reduced Transparency & High Contrast

1. **`reduceMotion()` (NSH Native Signal)**: Does not mean *zero visual feedback* — replace spatial slides, scales, springs, and overshoot with **short opacity cross-fades (`150–180ms` ease)** or instant state settles while preserving color/selection transitions that communicate state. Never loop slow `~0.2Hz` (5s) ambient pulses or swap Dark ↔ Light instantaneously without transition care; fade large surface repositions cleanly.
2. **Reduced Transparency Contract**: When reduced-transparency mode is active or platform backdrop blur is unavailable, switch `chromeGlass()` and `menuGlass()` to opaque surface tokens (`colors.sidebar`, `colors.background`, `colors.popover`) and drop `backdropFilter` / `glassEffect`.
3. **High Contrast Contract**: Replace faint hairline alphas with crisp `1px` high-contrast `border` strokes and near-solid backing fills so focus rings, boundaries, and statuses stay unmistakable.

### 8. Motion Inventory

| Element / Transition | Mechanism & Tokens | Reduced Motion Behavior (`reduceMotion()`) |
| --- | --- | --- |
| Buttons & IconButtons press | Immediate pointer-down `activeStyle` scale `press.control` (`0.97`, `100ms` ease-out); release settles via `spring.press` | Instant fill change or crisp `120ms` opacity/fill fade, zero scale |
| Sidebar & List rows press/hover | `fill.ghostHover` (`120ms`–`180ms`), `activeStyle` scale `press.row` (`0.985`), `spring.press` settle | Highlight fill transition only, no scale |
| Anchor popups, menus, dialogs | `spring.control` (`ζ = 1.0`, `T = 0.25s`) + `transformOrigin` pinned to trigger edge, `opacity [0, 1]`, `scale [0.96, 1]`, glass `blur` materialize | `150ms`–`180ms` opacity cross-fade (`transform: none`) |
| `Sheet` & `CommandPalette` | `Sheet` uses symmetric edge slide (`spring.surface` / `spring.momentum` on swipe-dismiss with momentum projection); `CommandPalette` scales/materializes (`spring.control`) over `token("scrim")` | `180ms` opacity cross-fade, no slide |
| `ApprovalCard` entrance | Critically damped settle (`spring.surface`, fade + subtle `12pt` rise) | `150ms` opacity cross-fade at rest |
| `StepTimeline` chevron | `spring.control` (`0deg` → `90deg`, critically damped) | Instant rotation (no overshoot) |
| `Accordion` chevron & panel | `spring.control` chevron (`0deg` → `90deg`) + `revealSpring: spring.control` | `150ms` opacity fade / instant height switch |
| `Checkbox` indicator | `follow(spring.control)` check/minus mark scale/opacity + `120ms` border/fill | Immediate check mark + color change |
| `Popover` & `HoverCard` (`[S<n>]` citation chips) | Trigger-anchored `transformOrigin`, `spring.control` enter & symmetric exit (`scale [0.96, 1]`, glass materialize) | `150ms` opacity cross-fade |
| `Switch` & `Segmented` thumb | `follow(spring.momentum)` (`ζ = 0.82`, `T = 0.32s`) / native `Tabs` physical spring | Immediate thumb position + color fade |
| `AppToastStack` entrance & swipe | Native `ToastStack` springs + 1:1 `swipeDirection="right"` with momentum projection | `150ms` opacity cross-fade; dismisses immediately |
| `MarkdownView` live streaming | Incremental block reuse (`options={{ streaming: true }}`), zero per-token animation | No motion |
| `ToggleChip` (`allowed_actors` & Actor groups) | `120ms` border/fill transition + `press.control` (`0.97`) `spring.press` | Fill/border swap, no scale |
| `SqlExecutionCard` & `DataTable` preview | `Collapsible` `revealSpring: spring.control` + `DataTable` hover wash (`fill.ghostHover / 2`) | Instant expand & hover highlight |
| Test Runner Chat `List` & Prior Turns `Accordion` | Virtualized `List` (`initialScrollAtEnd`, recycled cells with parent-keyed state) + `AccordionPanel` (`spring.control`, `reveal={!reduceMotion()}`) + enabled `"Add to Eval Suite"` feedback | Instant collapse/reveal & feedback |
| Evals Case `Accordion` & Assertion Breakdowns | `AccordionPanel` (`revealSpring: spring.control`, `reveal={!reduceMotion()}`) + chevron `spring.control` + status `Badge` | Instant expand/collapse, no rotation |
| Run Feedback 👍/👎 & Knowledge Gap Write `ModalDialog` | `120ms` border/fill toggle + `ModalDialog` (`spring.control` scale/materialize) for KB correction review | Fill toggle + `150ms` modal opacity fade |
| `NetworkEditorDialog` & `ScheduleEditor` network `ToggleChip` | `ModalDialog` (`spring.control`) + `120ms` border/fill transition and `press.control` (`0.97`) on `Any network` / profile chips | `150ms` modal cross-fade & chip fill toggle |
| Overview Needs me `Accordion` expand / collapse | `AccordionPanel` (`revealSpring: spring.control`) + chevron `spring.control` | Instant expand / collapse |
| Overview Needs me item leaves after a decision | `spring.surface` height + opacity collapse + toast naming the result (e.g. `Approved crm.issue_refund`) | `150ms` opacity fade out; toast still shown |
| Overview Problem workflows row leaves when state clears | `spring.surface` height + opacity collapse; no toast | `150ms` opacity fade out |
| Overview triage rows on first load or refresh | No entrance motion | — |
| Pending approval / input deadline countdown | Text updates once per minute, no motion | — |
| Tray and sidebar problem/attention counts | No motion | — |
| Side-effect unknown re-run confirmation | Platform `AlertDialog` (`confirmDestructiveAction`); system owns motion | System-handled |
| `TitlebarUpdateChip` (`PageBar` update indicator & `Popover`) | Press response `press.control` (`0.97`, `spring.press`) on version/retry/restart chips and dismiss/cancel icon buttons; `Checking` / `Downloading` `Spinner` continuous rotation + `tabular-nums` percentage/meter updates without layout bounce; trigger-anchored `Popover` (`spring.control`, `scale [0.96, 1]`, glass `blur` materialize) | `160ms` opacity cross-fade and static state swaps with zero scale |
| `AboutDialog` (`ModalDialog`) | `spring.control` modal materialization over `token("scrim")`, `press.control` on external link and update buttons | `160ms` opacity cross-fade |
| `Settings -> Customize -> macOS Widgets` (`CustomizeSettingsTab`) | Press response `press.control` (`0.97`, `spring.press`) on Refresh Widgets / card Sync / Delete controls; `Spinner` active loading state in-place without row height bounce; destructive card removal confirmation via system `AlertDialog` | `150ms` opacity/fill transitions with zero scale |

---

## 6. Reading Column & Screen Hierarchy

> [!NOTE]
> The screen hierarchy and editor layout below reflect the **Phase 10–11 shipped UI** ([Phase 10 Spec](./docs/specs/phase-10-ux-overhaul.md), [Phase 11 Spec](./docs/specs/phase-11-unattended-operations.md)), covering the unattended operations triage workflow ([ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md), [ADR-0016](./docs/adr/0016-auto-run-suspension.md), [ADR-0017](./docs/adr/0017-wall-clock-schedule-catch-up.md)).

- **Sidebar (`src/components/Sidebar.tsx`, `264pt`)**: Draggable `WindowTitleBar` header preserving macOS traffic-light insets cleanly on an inner container; workspace switcher dropdown, `New run (⌘N)`, `⌘K` search entry; 4 primary navigation items (`Overview` with problem **Workflows** count badge in danger tone, `Runs` with live running count badge, `Workflows`, `Tools & Connections`); **Needs attention** (pending approvals and pending human inputs) placed directly under primary navigation; **Quick Runs** collapsed by default and shown only when presets exist; single-row footer with engine status indicator dot (turns red when abnormal; click for details) + `Settings`. Unresolved negative **Feedback** count lives in the Overview **Quality** section header rather than the sidebar. Language and Light/Dark switches live in Settings, the native menu bar, and `⌘K` rather than the sidebar footer; the top engine-status line, **Running** list, and **Recent** list are removed.
- **Overview ([`src/pages/OverviewPage.tsx`](./src/pages/OverviewPage.tsx), `src/pages/overview/`)**: Unattended-operations triage queue ordered top to bottom as: conditional abnormal **Managed Service** alert banner → conditional onboarding banner (new workspaces only) →
  1. **Needs me** (`待我处理`): pending **Approval Gates** and **Human Input Steps** sorted soonest-deadline first as NSH `Accordion` items collapsed by default (header shows Workflow `title`, tool or step name, and remaining time; expanded panel embeds `ApprovalCard` / `HumanInputCard` + secondary `Open run` button; decision buttons are visible only when expanded; `Tab` traverses headers, `Enter`/`Space` expands, `Tab` enters the embedded card, focus advances to the next header or the section heading on resolution; no global approve/reject shortcut).
  2. **Problem workflows** (`异常工作流`): state-derived (`GET /api/v1/overview/problems`, covering both scheduled and trigger-only `webhook`/`file_watch` Workflows), strictly one row per affected Workflow with no dismiss action and auto-removal when state clears. Covers **Auto-run Suspension** (`Resume auto-run` / `恢复自动运行`), **Token Budget** tripped (`View budget` / `查看预算`), unconfigured network (`Configure network…` / `配置网络…`), and failing streak below threshold (`View latest run` / `查看最近一次运行`), each with Workflow `title`, state phrase, 1-line latest error, time, primary `Button`, and `⋯` `DropdownMenu` (`Open editor`, `Re-run with same input`, `View all runs`). Waiting-for-network, silent-window, and rule-window skips stay under **Healthy auto-runs**.
  3. **Since last visit** (`自上次查看以来`): summary line with `Button` counts (`N runs`, `N completed`, `N failed`, `N catch-ups` when `> 0`) jumping to filtered **Runs** (`since` + matching status/catch-up), plus notable event rows below (approval expired, recovered after restart, `replay_diverged`, `interrupted_side_effect_unknown`; omitted when empty). Baseline (`last_overview_visit_at` in local preferences) captures on enter and updates only when leaving Overview, hiding the window to tray, or quitting.
  4. **Quality**: 30-day **Feedback & knowledge gaps** cards with unresolved negative **Feedback** count badge in its header, `"Add to Eval Suite"`, `"Write correction to knowledge base"` `ModalDialog`, and `"Dismiss"`.
  5. **Healthy auto-runs** (`运行正常的自动运行`): collapsed by default showing only its count, expanding to list healthy scheduled and trigger-only Workflows (including waiting-for-network and silent-window items).
  6. **Usage & cost**: single collapsible section at the bottom (metric cards, daily trend chart, model breakdown, top workflows). All Overview metrics exclude `debug` and `eval` runs.
- **Runs ([`src/pages/SessionsPage.tsx`](./src/pages/SessionsPage.tsx), [`src/components/RunExecutionView.tsx`](./src/components/RunExecutionView.tsx), [`src/components/RunFeedbackSection.tsx`](./src/components/RunFeedbackSection.tsx))**: Grouped-by-day top-level **Runs** list with Workflow, status (`All | Waiting | Running | Completed | Failed`), **Run Origin** (`debug` and `eval` excluded by default; `debug` inspectable via explicit filter), and clearable `Since last visit` / `Catch-ups` filters. Transitions to a result-first centered `880pt` reading column Run detail: `PageHeader` with status, **Run Origin**, **Actor**, and **Conversation** badges, `"Open in editor"`, `"Re-run with same input"`, `"Save as test"`, and `"Add to Eval Suite"` actions, plus a one-line collapsible **Input** summary beneath the title → pending/resolved `ApprovalCard`s & `HumanInputCard`s (minute-granularity remaining + absolute deadline turning danger in the final hour, inline `definition_changed` notice when the workflow changed after pausing, localized `Expired` / `已过期` badge + explanation, no restart-aborts warning) → structured failure explanations for `replay_diverged` (with `Re-run with same input`) and `interrupted_side_effect_unknown` (with `Re-run with same input…` opening a platform `AlertDialog` titled `Run <tool> again?` / `可能重复执行 <tool>？`) → streaming `MarkdownView` **Output** with interactive `[S<n>]` `Popover` citation chips → **Feedback** (👍/👎 & correction composer) → read-only **Execution** flow tree rendering the Structured Indentation Flow Tree (including 1-line **Run Recovery** markers `Engine restarted · resumed here at HH:MM` from `run.recovery_events`, step `title`s, canonical step type labels, highlighted taken paths, collapsed untaken branch arms and untriggered `on_error` fallback sub-blocks, inline step I/O, tool calls, `DataTable` SQL cards, citations, and **Sub-workflow Call** child-run call trees).
- **Workflows ([`src/pages/WorkflowsPage.tsx`](./src/pages/WorkflowsPage.tsx), [`src/pages/workflows/WorkflowEvalsPanel.tsx`](./src/pages/workflows/WorkflowEvalsPanel.tsx))**: Workflow index with an **Auto-run** filter and column (**Schedule** `Switch` reflecting only `schedule.enabled` — shown as `Paused` / `已暂停` when off — plus independent danger `Suspended` / `已挂起` badge and `Resume` / `恢复` button under **Auto-run Suspension**, alongside **Trigger** chips), opening either a goal-based **New Workflow** chooser (asking only for a `title`, deriving an ASCII `name`, defaulting to the workspace model, and landing in `Debug` mode) or the workflow editor with top-level **Flow | Tests | Evals** (`编排 | 测试 | 评测`) tabs. Within **Flow**, a compact **Visual | Source** toggle frames a two-column workbench: left flow column framed by **Start** (`input_schema`, Auto-run, `allowed_actors`) and **Output** (`output_schema`) nodes, step rows showing `#N` + `title` + secondary mono `id`, rendered as a **Structured Indentation Flow Tree** (`18pt` indented vertical guide lines beneath `Branch` cards—displaying only the `on` expression on the parent card, merging same-target cases, nesting exclusive arm chains, and rendering 1-line jump/loop-back/end rows with inline `"+"` triggers for empty cases—plus `"On error"` fallback sub-blocks, **Loop** containers annotated with **Loop Budget**, **Parallel Group** containers, **Fan-out** stacked cards, context-wired `"+"` insertion points opening a searchable picker, and context-aware drag/reorder/delete); paired with a right **Configure | Debug** panel (`Configure` holds the per-section Basic/Advanced inspector; `Debug` offers `Single | Chat` modes tagging runs `origin: debug`, overlaying live status, latency, tokens, and taken paths while auto-collapsing untaken arms). PageBar `"N problems"` popover and inline field-level diagnostics replace the banner; `"View in source"` appears only for non-visualizable YAML/unknown-field errors.
- **Tools & Connections ([`src/pages/ToolsMcpPage.tsx`](./src/pages/ToolsMcpPage.tsx))**: Three-tab workbench (**Connections | Tools | Background Services** / `连接 | 工具 | 后台服务`): `Connections` (HTTP/SQL/Files/**Knowledge Base**, health checks, SQL `"Allow ad-hoc SQL"` + Schema Browser, Knowledge index inspector with `doc_count`, `chunk_count`, `failures`, `"Reindex"`, upsert/delete, and live Try-Search), `Tools` (unified registry filtered by source: Built-in, Custom, From Connection, From MCP, with `"Add MCP server"` inside `"Add tool source"` and `"Generate editor types"`), and `Background Services` (**Managed Services** start/stop, auto-start, logs, restart policy). Raw YAML toggles (`connections.yaml` / `tools.yaml` / `schedules.yaml`) sit in each tab's `"…"` overflow menu.
- **Settings & UI Gallery ([`src/pages/SettingsPage.tsx`](./src/pages/SettingsPage.tsx), [`src/pages/UiGalleryPage.tsx`](./src/pages/UiGalleryPage.tsx))**: `720pt` grouped settings (`General` with reactive Appearance `system/light/dark` and Language `system/en/zh` choices, `Workspaces` including workspace `timezone`, `week_start`, and `Actor Groups` for `config/actors.yaml`, `Models` with `chat` vs `embedding` kinds, `Networks` managing machine-local `<marklet_home>/config/networks.yaml` profiles shared across all workspaces, `Secrets`, `Engine` including **Sandbox** outbound network rules moved from Tools, `UI Gallery`).
- **System Tray & Notifications ([`App.tsx`](./App.tsx), [`src/lib/trayMenu.ts`](./src/lib/trayMenu.ts), [`src/lib/systemNotifications.ts`](./src/lib/systemNotifications.ts))**: Primary and secondary clicks both open the native menu bar tray menu (no separate `onClick` override); menu bar status title priority is `Abnormal` → `N pending` → `N problems` → `N running`. Menu rows provide window reveal (`Show Marklet Window`), clickable engine/service/running status jump, `N workflows have problems — View…` jumping to Overview Problem workflows, **Needs Attention** direct jumps to pending approvals and human inputs (no inline approve/reject in tray), **New Workflow Run…** (`⌘N`), **Quick Runs** submenu (1-click pinned preset launch), **Recent Runs** submenu (latest 5 non-isolated runs with title, status, and duration), and **Quit Marklet**. System notifications follow streak-aware planning ([ADR-0016](./docs/adr/0016-auto-run-suspension.md), notifying `Auto-run suspended: <Workflow title>` / `已挂起 <Workflow 标题> 的自动运行` on the 3rd consecutive failure) plus a dedicated **Approval Gate** expiry notification ([ADR-0015](./docs/adr/0015-run-recovery-via-journal-replay.md)).

---

## 7. Progressive Disclosure

Marklet follows an **easy to start, possible to grow** authoring model: the Basic tier of every editing surface must be fully self-sufficient for authoring and running a complete first Workflow without opening any Advanced section.

- **Two-Tier Per-Section Disclosure**: Each editing surface ([`WorkflowStepInspector`](./src/components/workflow-builder/WorkflowStepInspector.tsx), [`WorkflowSettingsCard`](./src/components/workflow-builder/WorkflowSettingsCard.tsx), [`ToolEditorDialog`](./src/components/ToolEditorDialog.tsx), [`ConnectionEditorDialog`](./src/components/ConnectionEditorDialog.tsx)) keeps its Basic fields always visible and places Advanced fields behind a local `"Advanced"` (`"高级"`) disclosure toggle. There is no global expert/beginner mode switch.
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
| **Tool Editor** | `type` (`bash`/`http`/`sql`/`ts`), `name`, `description`, `command` or inline `code` script (`bash`) / `connection` / URL / `query` / script, `connections` bindings, `require_approval` | `timeout_ms`, `max_output_chars`, `cwd`, `env`, full `parameters` schema (overrides inferred `{{placeholders}}` / `:param`), `output_schema` |
| **Connection Editor** | `kind` (`http`/`sql`/`files`/`knowledge`), `name`, `description`, `access`, `base_url` / `driver` + `url` / `root` / Knowledge `sources` + `ingest_dir` + `embedding_model`, `require_approval_writes`, `adhoc` (`"Allow ad-hoc SQL"` + Schema Browser), Knowledge inspector (`doc_count`, `chunk_count`, `failures`, `"Reindex"`, live Try-Search), `"Test connection"` | `timeout_ms`, `statement_timeout_ms`, `max_rows`, `max_response_bytes`, `max_file_bytes`, `headers`, `allowed_methods`, `include` globs, Knowledge `chunk` (`max_chars`, `overlap_chars`) |

---

## 8. UI Vocabulary (en / zh)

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

---

## 9. Rollout Checklist (`src/ui/` & `theme.json`)

Code changes implementing **§§2–5** proceed only after specification sign-off, in the following dependency order:

1. **[`src/ui/finishes.json`](./src/ui/finishes.json) & [`src/ui/theme.ts`](./src/ui/theme.ts)**: Remove legacy citrus `fill` gradients (`#c3ea6c`, `#cdf47c`, `#8db536`, `#9cc43a`) and stale citrus JSDoc comments; add `springSpec(dampingRatio, response)` and `spring.press` / `spring.control` / `spring.surface` / `spring.momentum` presets alongside legacy compatibility aliases.
2. **[`src/ui/tokens.ts`](./src/ui/tokens.ts)**: Add size-paired `tracking` tokens (`letterSpacing` per typographic role), refine `press.control` to `0.97` (`duration.press = 100`), add `chromeGlass()` (thick structural chrome for `Sidebar` / `PageBar`), refine `menuGlass()` (light floating glass + specular top edge), and centralize reduced-transparency / opaque platform fallbacks.
3. **[`src/ui/controls.tsx`](./src/ui/controls.tsx)**: Wire `100ms` pointer-down press feedback + `spring.press` release, optical `letterSpacing` on titles/labels/badges/counts, and `spring.control` / `spring.momentum` on interactive controls (`Switch`, `Checkbox`, `ToggleChip`, `Glyph`).
4. **[`src/ui/popup.tsx`](./src/ui/popup.tsx), [`src/ui/menu.tsx`](./src/ui/menu.tsx), [`src/ui/popover.tsx`](./src/ui/popover.tsx), [`src/ui/overlays.tsx`](./src/ui/overlays.tsx)**: Switch anchored menus, popovers, and centered dialogs to critically damped `spring.control` with trigger-edge `transformOrigin`, glass materialization (`blur` + `scale`), symmetric `Sheet` exit paths, and `150–180ms` opacity cross-fades under `reduceMotion()`.
5. **[`src/ui/layout.tsx`](./src/ui/layout.tsx) & [`src/components/Sidebar.tsx`](./src/components/Sidebar.tsx)**: Apply `chromeGlass()` to `Sidebar` and `PageBar` with soft scroll-edge separation where content scrolls beneath chrome, strictly preserving `WindowTitleBar`'s child-`<View>` padding split so host `BaseTitleBar` macOS traffic-light insets are never overwritten.
6. **[`src/pages/UiGalleryPage.tsx`](./src/pages/UiGalleryPage.tsx)**: Add interactive **Material Tiers**, **Optical Typography**, and **Interruptible Spring** specimens in `UI Gallery` for live frame-by-frame validation before updating visual snapshots or UI tests.

---

## 10. NSH 0.10.0 Motion & Component Inventory

New NSH 0.10.0 surfaces and interactions added across `src/ui/` and Marklet's workspace views:

| Surface / Interaction | Component & Mechanism | Motion & Tokens | Reduced Motion & Platform Behavior |
| --- | --- | --- | --- |
| **Combobox popups** (`ComboboxField` in `src/ui/fields.tsx`) | `nsh/base` `Combobox` (`filterable`, `autoFocus`, `presentation`) | `menuEnter("bottom")` (`popIn("bottom")` via `spring.control`, `scale: [0.96, 1]`, `translateY: [-4, 0]`) | `160ms` opacity cross-fade (`duration.fade`, `Easing.out(Easing.cubic)`) |
| **Workspace Panel Dock** (`WorkspaceDock` in `src/ui/layout.tsx`) | `nsh/base` `DockArea` + `onPanelDropOutside` | Native drag-reorder & split preview (`tints.info` / `colors.info` drop indicator) + `handleThumb` `150ms` ease-out scale | Desktop multi-split tab bar (`compact={false}`); tear-off opens `Window` at cursor `screenPoint` |
| **Workflow Step Drag & Drop** (`WorkflowFlowCanvas`, `WorkflowStepList`) | Native `dragValue` / `dragPreview` + `canDrop` / `onDrop` on step rows and `FlowInsertionSlot` | Floating `menuGlass` drag preview pill; `colors.info` `2pt` insertion bar & `tints.info` slot highlight | Instant highlight swap (`Escape` cancels drag cleanly) |
| **Horizontal Action & Filter Bars** (`PageBar`, `Segmented`) | `Scroll` `fadingEdgeLength` (`16pt` on `PageBar`, `14pt` on `Segmented`) | Native edge fade tracking scroll offset automatically | Same native edge fade; hides cleanly at scroll boundaries |
| **Toast Notifications & Diff Stats** (`AppToastStack`, `JsonDiffBlock`) | `Toast` `role="status"` vs `role="alert"`; `DiffView.stats()` pre-mount line counts | Existing `ToastStack` spring + `+N / -M` (`colors.up` / `colors.danger`) tabular badges | Screen readers only interrupt on `warning`/`danger` alerts |
