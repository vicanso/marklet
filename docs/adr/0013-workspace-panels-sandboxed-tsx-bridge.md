# ADR-0013: Workspace Panels as Sandboxed TSX Bridged to Host NSH Components

## Status
Accepted (2026-12-05)

## Context
Workspaces need customizable right-hand companion views (**Workspace Panels** in [CONTEXT.md](../../CONTEXT.md)) authored in NSH's TypeScript/TSX component style (`<View>`, `<Text>`, `signal()`, `<If>`, `<Each>`, Tailwind classes, and styled `marklet:ui` controls).

Two platform constraints shape how dynamic workspace UI can run safely:
1. NSH release builds harden the main UI QuickJS VM by removing `eval` and `new Function` (`nsh runs no code from strings`), and NSH compiles JSX ahead-of-time into `nsh:rt` primitives rather than executing runtime JSX trees.
2. Requiring end users of `Marklet.app` to install an external `nsh` CLI toolchain to compile each workspace panel as a separate `.nshpkg` subpackage would break zero-dependency portability and cut panels off from Marklet's shared `src/ui` theme and components.

Meanwhile, allowing workspace panel scripts to call side-effecting MCP/Bash tools or raw LLMs directly would bypass **Run** traceability ([ADR-0012](./0012-run-as-unit-and-run-origin.md)), **Approval Gates**, and **Token Budgets** ([ADR-0009](./0009-connections-brokered-capability-layer.md)).

## Decision
1. **Self-Contained `panels/*.tsx` Convention**: Workspace Panels live in `<workspace>/panels/*.tsx` (`_` prefix reserved for helper modules), declare static metadata (`export const panel = { title, icon, order, defaultWidth, connections, allowedHosts }`), default-export `function Panel(ctx: PanelCtx)`, hot-reload via the daemon file watcher, and validate statically in `marklet check`.
2. **In-Process Sandboxed TSX-to-NSH Bridge**: `marklet-core` transforms JSX into reactive thunked descriptors and strips TypeScript types via `ts_strip`, executing each mounted panel in an isolated per-panel QuickJS VM (`64 MB` heap limit, `2s` per-call CPU budget) that supplies `"nsh"` reactivity/layout primitives and `"marklet:ui"` components using semantic `$token:*` colors. Serialized keyed UI trees (`PanelUiNode`) and callback handles bridge to native NSH & `src/ui` components inside the workbench's right `SplitPane`.
3. **Read-Only Data + Workflow-Delegated Side Effects**: `ctx.conn(name)` enforces strict read-only execution across `http` (`GET`/`HEAD`/`OPTIONS`), `sql` (`access: read` AST & transaction guard), `files` (no `write`), and `knowledge` (no `upsert`/`delete`). `ctx.kv` supports `workspace` and panel-scoped caching, and `ctx.runs` / `ctx.workbench` / `ctx.onRunEvent` observe workbench state, while all side effects and LLM calls go through `ctx.workflows.run(...)` (`RunOrigin { kind: "manual", trigger_id: "panel:<name>" }`).
4. **Right-Column Containment & Lifecycle**: Panels are confined to the resizable, `⌘\`-collapsible right column (`WebView`, full-window `Dialog`/`Sheet`/`Overlay`, and `nsh/desktop` APIs are disallowed), instantiated lazily per active tab, paused when collapsed, and disposed on close-to-tray or workspace switch.

## Alternatives Considered
- **Dynamic `eval` / `Function` in the main UI QuickJS VM**: Impossible in hardened release and test builds of NSH.
- **Pure TS builder API (`ui.view(...)`) without JSX**: Avoids JSX transpilation at the cost of breaking NSH TSX ergonomics.
- **External `nsh` CLI compilation into `.nshpkg` subpackages**: Forces an external toolchain dependency on end users and prevents direct reuse of the host's `src/ui` component set.
- **Direct `ctx.tools.call` / read-write Connections inside panels**: Rejected to keep side effects and model spend auditable inside **Runs** with **Approval Gates** and **Token Budgets**.

## Consequences
- Users author idiomatic NSH `.tsx` panels with hot reload, Light/Dark theme reactivity, and `.d.ts` IntelliSense without installing external Node or `nsh` build tools.
- Faults, slow loops, or unsupported APIs in a single workspace panel cannot crash or freeze the main workbench window.
- Custom panels inherit Marklet's existing read-only **Connection** guarantees and **Workflow Run** governance with zero duplicate security plumbing.
