# Phase 5: Connections, TS Sandbox Upgrade, Built-in Tools & Source Attribution

## 1. Goal & Linked ADRs

Introduce workspace **Connections** (`http`, `sql`, `files`, reserving `knowledge`) as the single Rust-brokered data-access layer, add declarative `type: sql` and connection-bound `type: http` tools alongside auto-derived **Connection Tools** and **Built-in Tools**, upgrade the TypeScript **Sandbox Runtime** (`ctx.conn`, `ctx.kv`, `ctx.run`, `ctx.signal`, relative workspace imports, Web globals, `marklet:std/*` with `jiff`-backed time), add workspace timezone settings, and record **Sources** (`meta.sources`) across all retrieval calls.

- Prerequisites: Phases 0–4
- Linked ADRs / Docs: [ADR-0002](../adr/0002-typescript-tool-runtime.md), [ADR-0009](../adr/0009-connections-brokered-capability-layer.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md](../../DESIGN.md)

---

## 2. Current Behavior

- **No workspace time configuration**: Workspaces have no `config/workspace.yaml`. `RunContext` (`crates/marklet-core/src/config/template.rs`) and `ExecuteRunParams` (`crates/marklet-core/src/engine/runner/budget_and_input.rs`) carry no `run.now` or `run.timezone`.
- **No Connections or SQL/File tools**: `ToolType` (`crates/marklet-core/src/config/tools.rs`) only defines `Bash`, `Http`, and `Ts`. `ToolRegistry` (`crates/marklet-core/src/registry/mod.rs`) registers only user-authored tools from `config/tools.yaml` / `config/tools/*.yaml` plus MCP server tools.
- **Minimal TS Sandbox `ctx` and zero imports**: `build_sandbox_wrapper` (`crates/marklet-core/src/registry/ts.rs`) exposes only `toolName`, `runtime`, `env`, `fetch`, `hash` (`sha1`/`sha256`), and `log`. `ts_http_js.rs` polyfills only `Headers`, `URLSearchParams`, `Response`, and `fetch`. `strip_typescript_for_sandbox` (`crates/marklet-core/src/registry/ts_strip.rs`) rejects all non-type `import` statements, preventing relative workspace imports and built-in standard modules.
- **No persistent tool scratchpad or source attribution**: `crates/marklet-core/src/store/turso.rs` has no key-value store for tools, and `ToolCallTrace` (`crates/marklet-core/src/engine/events.rs`) has no **Source** records (`sources` / `steps.<id>.meta.sources`).
- **UI labels**: `Sidebar.tsx` and `ToolsMcpPage.tsx` present `"Tools & MCP"`, with `SandboxNetworkCard.tsx` embedded inside `ToolsRegistryView.tsx`.

---

## 3. Target Syntax

Workspace settings (`config/workspace.yaml`):
```yaml
timezone: "Asia/Shanghai"          # IANA zone; defaults to local machine timezone
week_start: monday                 # monday | sunday; default monday
```

Connections (`config/connections.yaml` and `config/connections/*.yaml`):
```yaml
connections:
  - name: orders
    kind: sql
    description: "Production read-only replica for order and refund analytics"
    driver: postgres               # sqlite | postgres | mysql
    url: "env:ORDERS_PG_URL"
    access: read                   # read (default) | read_write
    max_rows: 200                  # default 200, max 10000
    statement_timeout_ms: 10000    # default 10000
    timeout_ms: 15000              # default 15000

  - name: jira_api
    kind: http
    description: "Internal Jira REST API"
    base_url: "https://jira.internal.example.com/rest/api/3"
    headers:
      Authorization: "Bearer ${JIRA_API_TOKEN}"
    allowed_methods: [GET, HEAD]
    max_response_bytes: 2097152    # default 2 MiB

  - name: exports
    kind: files
    description: "Daily CSV/XLSX financial exports"
    root: "./exports"
    include: ["**/*.csv", "**/*.xlsx", "**/*.json"]
    max_file_bytes: 20971520       # default 20 MiB
    access: read
    require_approval_writes: true  # default true
```

Declarative `type: sql` and connection-bound `type: http` / `type: ts` tools (`config/tools.yaml` or `config/tools/*.yaml`):
```yaml
tools:
  - name: refund_stats
    type: sql
    connection: orders
    description: "Refund count and total amount grouped by channel"
    query: |
      SELECT channel, COUNT(*) AS n, SUM(amount) AS total
      FROM refunds
      WHERE refunded_at >= :start AND refunded_at < :end
      GROUP BY channel

  - name: jira_issue
    type: http
    connection: jira_api
    method: GET
    url: "/issue/{{issue_key}}"
    description: "Fetch Jira issue details"

  - name: summarize_refunds
    type: ts
    runtime: sandbox
    connections: [orders]
    script: ./scripts/summarize_refunds.ts
    description: "Aggregate last week's refunds using marklet:std/time and orders DB"
```

TypeScript tool authoring (`scripts/summarize_refunds.ts`):
```ts
import { range } from "marklet:std/time";
import { toMarkdown } from "marklet:std/table";
import { formatMoney } from "./lib/format.ts";

export default async function (input: { channel?: string }, ctx: MarkletCtx) {
  const win = range("last_week");
  const sql = ctx.conn("orders");
  const res = await sql.query(
    "SELECT channel, COUNT(*) AS n, SUM(amount) AS total FROM refunds WHERE refunded_at >= :s AND refunded_at < :e GROUP BY channel",
    { s: win.start.toISO(), e: win.end.toISO() },
  );
  const formatted = res.rows.map((r) => ({ ...r, total_fmt: formatMoney(Number(r.total)) }));
  await ctx.kv.set("last_window", win.label, { ttl: "24h" });
  return { markdown: toMarkdown(formatted), source_id: res.sourceId };
}
```

Workflow referencing **Built-in Tools** and **Connection Tools**:
```yaml
steps:
  - id: answer
    type: llm
    tools:
      - builtin.now
      - builtin.render_table
      - jira_api.request
      - exports.*
```

---

## 4. Semantics

### 4.1 Workspace Settings (`config/workspace.yaml`)

1. `config/workspace.yaml` is optional; missing file defaults to `timezone = <local machine IANA timezone>` (resolved via `jiff::tz::TimeZone::system()`) and `week_start = monday`.
2. `timezone` must be a valid IANA time zone identifier accepted by `jiff::tz::TimeZone::get` (otherwise `INVALID_TIMEZONE` Error). `week_start` accepts `monday` or `sunday` only (otherwise `INVALID_WEEK_START` Error).
3. Template variables exposed in `RunContext`:
   - `{{run.timezone}}`: effective workspace IANA timezone string (e.g., `"Asia/Shanghai"`).
   - `{{run.now}}`: RFC 9557 zoned timestamp captured once at run start in the workspace timezone (e.g., `"2026-12-03T19:50:00+08:00[Asia/Shanghai]"`).
4. **Schedules** keep evaluating in machine local time via existing `chrono::Local` logic; migrating schedule rules from `chrono` to `jiff` is out of scope.

### 4.2 Connections (`config/connections.yaml` & `config/connections/*.yaml`)

1. **Discovery & Merging**: Load `config/connections.yaml` (if present) and sorted `config/connections/*.yaml`, mirroring `load_workspace_tools_with_diagnostics`. Top-level key is `connections: Vec<ConnectionConfig>`. Duplicate names emit `DUPLICATE_CONNECTION_NAME` (Error).
2. **Namespace Sharing**: **Connection** names, **MCP server** names, and the reserved `"builtin"` identifier share one prefix namespace. Collisions fail validation with `NAMESPACE_COLLISION` (Error).
3. **Common Fields**:
   - `name`: must match `^[a-z][a-z0-9_]{0,47}$` (`INVALID_CONNECTION` Error).
   - `kind`: `http | sql | files | knowledge` (`knowledge` schema is reserved in Phase 5 and implemented in Phase 7).
   - `description`: optional human/LLM description.
   - `access`: `read | read_write` (default `read`).
   - `timeout_ms`: request/operation timeout in ms (default `15_000`, minimum `100`).
   - `require_approval_writes`: boolean (default `true`). Setting `false` on a `read_write` **Connection** emits Warning `WRITE_CONNECTION_WITHOUT_APPROVAL`.
4. **Secrets & Redaction**: String fields (`url`, `headers`) support `env:KEY` references and `${VAR}` templates resolved via `SecretResolver`, with every resolved secret value registered in `SecretRedactor` so run traces, error messages, and **Source** metadata never leak raw credentials.
5. **Kind `http`**:
   - `base_url`: mandatory `http://` or `https://` URL (`INVALID_CONNECTION` Error). Its host is implicitly permitted for requests routed through this **Connection** without requiring an entry in `sandbox_network.allowed_hosts`.
   - `headers`: `BTreeMap<String, String>` merged onto outgoing requests.
   - `allowed_methods`: defaults to `["GET", "HEAD"]` when `access: read`, or `["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]` when `access: read_write`. Declaring mutating methods (`POST`/`PUT`/`PATCH`/`DELETE`) on an `access: read` **Connection** emits `INVALID_CONNECTION` (Error); runtime calls with disallowed methods fail with `connection_read_only: ...`.
   - `max_response_bytes`: default `2_097_152` (2 MiB). Oversized responses fail with `connection_response_too_large: response exceeded max_response_bytes ({limit})`.
6. **Kind `sql`**:
   - `driver`: `sqlite | postgres | mysql`.
   - `url`: required secret ref/template (for `sqlite`, a path relative to workspace root or `file:`/`sqlite:` URI normalized relative to workspace; empty/`..`-escaping SQLite paths rejected with `INVALID_CONNECTION`).
   - `max_rows`: default `200`, bounds `1..=10_000` (`INVALID_CONNECTION` Error).
   - `statement_timeout_ms`: default `10_000`, minimum `100`.
   - Optional `adhoc:` configuration block is parsed into the config struct in Phase 5 (semantics and static rules enforced in Phase 6).
   - **Read enforcement (`access: read`)**: Every query executes inside a driver-enforced read-only transaction (`SET TRANSACTION READ ONLY` on Postgres, `START TRANSACTION READ ONLY` on MySQL, `PRAGMA query_only = ON` on SQLite) alongside statement timeout (`SET LOCAL statement_timeout` / `SET SESSION max_execution_time` / SQLite progress handler).
7. **Kind `files`**:
   - `root`: required directory path (workspace-relative, absolute, or `~`-expanded).
   - `include`: optional glob list (default `["**/*"]`; malformed glob → `INVALID_CONNECTION`).
   - `max_file_bytes`: default `20_971_520` (20 MiB).
   - **Path containment**: Lexical normalization plus `std::fs::canonicalize` must remain inside canonicalized `root` (for `write` where target file may not exist yet, canonicalize longest existing ancestor). Any `..` escape or symlink pointing outside `root` fails with `path_outside_root: ...`.
   - **Structured parsing**: On `read`, `.csv` parses via RFC 4180, `.xlsx`/`.xls` parses via Rust spreadsheet reader (returning `{ kind: "table", sheet, sheets, columns, rows, row_count, truncated }`), `.json` parses as JSON (`{ kind: "json", value }`), and other text files return `{ kind: "text", content, truncated }`.

### 4.3 Declarative Tools (`type: sql` and Connection-Bound `type: http`)

1. **`ToolType::Sql` (`type: sql`)**:
   - Requires `connection` (must exist → `UNKNOWN_CONNECTION`, must have `kind: sql` → `CONNECTION_KIND_MISMATCH`) and non-empty `query`.
   - **Named parameters only**: Parameters use `:param_name` syntax (`:[a-zA-Z_][a-zA-Z0-9_]*`, ignoring string literals and Postgres `::` type casts) and bind exclusively via native driver prepared-statement placeholders. Any `{{` inside `query` fails static validation with `SQL_TEMPLATE_INTERPOLATION` (Error).
   - **Parameter inference**: `ToolConfig::effective_parameters()` extends Phase 1 inference to scan `:param_name` tokens in `type: sql` `query` when explicit `parameters:` is omitted, inferring required `type: "string"` properties.
   - **Static read check**: When the target **Connection** has `access: read`, parse `query` (substituting positional placeholder literals for `:name`) using `sqlparser` with the connection's driver dialect (`SQLiteDialect`, `PostgreSqlDialect`, `MySqlDialect`). Syntax failure emits `SQL_PARSE_ERROR` (Error); multiple statements or non-`SELECT`/`WITH`/`VALUES`/`SHOW`/`EXPLAIN` write/DDL statements emit `SQL_WRITE_ON_READ_CONNECTION` (Error).
   - **Execution output shape**: Fetch `max_rows + 1` rows; if `> max_rows`, truncate to `max_rows` and set `truncated: true`. Return JSON `{ columns: [{ name, type }], rows: [{ ... }], row_count, truncated, source_id }`.
2. **Connection-bound `ToolType::Http` (`type: http`)**:
   - Optional `connection:` field (must exist → `UNKNOWN_CONNECTION`, must have `kind: http` → `CONNECTION_KIND_MISMATCH`).
   - When `connection:` is set, `url` is a relative path/query joined onto `connection.base_url` (rejecting scheme-qualified URLs pointing elsewhere with `INVALID_TOOL_CONFIG` Error), `headers` merge with **Connection** headers taking precedence on key collision, `method` (default `GET`) is checked against `connection.allowed_methods` (`CONNECTION_READ_ONLY` / `INVALID_TOOL_CONFIG`), and `timeout_ms` defaults to the smaller/configured cap.

### 4.4 Connection Tools & Built-in Tools

1. **Auto-Derived Connection Tools (`<connection>.<op>`)**:
   - Registered into `ToolRegistry` whenever a workspace's **Connections** load; exposed to LLMs using existing `WireToolNameCodec` (`sanitize_wire_tool_name`) and matched in step `tools:` whitelists via `tool_pattern_matches` (supporting both `<connection>.<op>` and `<connection>.*`).
   - `http`: `<c>.request { method?, path, query?, headers?, body? }` (read-only when method is `GET`/`HEAD`; side-effecting when mutating on `read_write` with `require_approval = conn.require_approval_writes`).
   - `files`: `<c>.list { glob? }`, `<c>.read { path, sheet?, max_rows? }`; and when `access: read_write`, `<c>.write { path, content }` (side-effecting, `require_approval = conn.require_approval_writes`).
   - `sql`: `<c>.describe` and `<c>.query` are only registered when `adhoc.enabled: true` (Phase 6).
   - `knowledge`: `<c>.search`, `<c>.upsert`, `<c>.delete` (Phase 7).
2. **Built-in Tools (`builtin.<name>`)**:
   - Always available in every workspace without YAML configuration, **never auto-exposed** to `llm` steps unless explicitly listed in `tools:` (supports `builtin.*` or `builtin.<name>`). All four are read-only in Phase 4 tests.
   - `builtin.now { range?, timezone? }` → `{ now, timezone, week_start, date, weekday, range?: { start, end, label } }` (computed via `jiff`).
   - `builtin.calc { expression, data? }` → `{ value }` (evaluated in a fresh QuickJS isolate with zero `fetch` and zero `ctx`, 1 s hard timeout, 16 MiB memory cap).
   - `builtin.web_fetch { url, max_chars? }` (`max_chars` default `20_000`, max `100_000`): `GET` only; host checked against `sandbox_network.allowed_hosts` (rejection emits runtime error `web_fetch_host_not_allowed: ...`); HTML extracted and converted to Markdown → `{ url, title, markdown, status, truncated, source_id }`.
   - `builtin.render_table { rows, columns?, max_rows? }` (`max_rows` default `50`) → `{ markdown, truncated }`.

### 4.5 Sources (`ToolCallTrace.sources` & `steps.<id>.meta.sources`)

1. Every execution of a **Connection Tool**, `type: sql` tool, connection-bound `type: http` tool, or `builtin.web_fetch` produces a **Source** record attached to `ToolCallTrace.sources` (and surfaced via `source_id` in the tool's JSON output).
2. **Source Schema**:
   - Common fields: `{ id: "S<n>", kind: "sql" | "http" | "file" | "knowledge" | "web", connection?: string, retrieved_at: string }`.
   - `sql` adds: `{ statement: string, params: Value, row_count: usize, truncated: bool, limit_applied?: bool }`.
   - `http` adds: `{ method: string, url: string /* SecretRedactor applied */, status: u16 }`.
   - `file` adds: `{ path: string, sheet?: string }`.
   - `web` adds: `{ url: string, title: string }`.
3. **Deterministic Root-Run Allocation**:
   - The root run owns one shared `SourceCounter` starting at `1` (`S1`, `S2`, ...), passed through `Sub-workflow Calls`.
   - Inside concurrent `foreach` (`concurrency > 1`) or **Parallel Groups**, workers buffer pending **Sources** locally with tentative placeholders and obtain final sequential `"S<n>"` IDs at commit time in item-index / declaration order so source IDs remain deterministic.
4. **Template Access**: `{{steps.<id>.meta.sources}}` evaluates to the ordered array of **Sources** recorded during that step (including `llm` tool-call rounds inside that step).

### 4.6 TS Sandbox `ctx` Contract & `ctx.kv`

1. Exact `ctx` TypeScript contract exposed to both runtime and `.d.ts` generator:
   ```ts
   export interface MarkletCtx {
     readonly toolName: string;
     readonly runtime: "sandbox" | "host";
     readonly hostKind?: string;
     readonly workspaceDir?: string;
     readonly env: Readonly<Record<string, string>>;
     fetch: typeof fetch;
     hash(algo: "sha1" | "sha256", text: string): string;
     log(...args: unknown[]): void;
     readonly run: Readonly<{
       runId: string;
       workflow: string;
       stepId: string;
       attempt: number;
       origin: { kind: string; triggerId?: string };
       timezone: string;
       now: string;
       testMode: boolean;
       actor: ActorView | null;             // populated in Phase 6
       conversation: ConversationView | null; // populated in Phase 8
     }>;
     readonly signal: AbortSignal;
     conn(name: "http" | string): HttpConn | SqlConn | FilesConn | KnowledgeConn;
     readonly kv: {
       get<T = unknown>(key: string): Promise<T | null>;
       set(key: string, value: unknown, opts: { ttl: string }): Promise<void>;
       delete(key: string): Promise<void>;
     };
   }

   export interface HttpConn {
     request(req: {
       method?: string;
       path: string;
       query?: Record<string, string | number | boolean>;
       headers?: Record<string, string>;
       body?: unknown;
     }): Promise<{ status: number; headers: Record<string, string>; body: string; json?: unknown; sourceId: string }>;
   }

   export interface SqlConn {
     query(
       sql: string,
       params?: Record<string, unknown>,
     ): Promise<{
       columns: Array<{ name: string; type: string }>;
       rows: Array<Record<string, unknown>>;
       rowCount: number;
       truncated: boolean;
       sourceId: string;
     }>;
   }

   export interface FilesConn {
     list(glob?: string): Promise<Array<{ path: string; size: number; modifiedAt: string }>>;
     read(
       path: string,
       opts?: { sheet?: string; maxRows?: number },
     ): Promise<
       | { kind: "text"; content: string; truncated: boolean; sourceId: string }
       | { kind: "json"; value: unknown; sourceId: string }
       | { kind: "table"; sheet?: string; sheets?: string[]; columns: string[]; rows: Array<Record<string, unknown>>; rowCount: number; truncated: boolean; sourceId: string }
     >;
     write(path: string, content: string): Promise<{ bytesWritten: number }>;
   }
   ```
2. **Connection Access Control**:
   - A `type: ts` tool must explicitly declare `connections: [...]` in `tools.yaml`. Calling `ctx.conn("x")` when `"x"` is not declared rejects with runtime error `connection_not_declared: connection \`x\` is not declared on tool \`{tool}\``.
   - `connections:` on a `runtime: host` tool fails validation with `CONNECTIONS_ON_HOST_RUNTIME` (Error).
   - Declaring any `access: read_write` connection in a TS tool's `connections:` without `require_approval: true` emits Warning `WRITE_CONNECTION_WITHOUT_APPROVAL`. At runtime, the single tool-level **Approval Gate** covers inner `conn` write calls without prompting mid-script.
   - `SqlConn.query` on a `read` connection enforces read-only transactions and single-statement read AST parsing, without enforcing Phase 6 **Ad-hoc Query** table/column allowlists (table allowlists govern LLM **Ad-hoc Queries**, while TS scripts are workspace-authored code).
3. **Cancellation Signal**: `ctx.signal` transitions to `aborted = true` and fires `"abort"` listeners on tool timeout or parent run cancellation; the QuickJS interrupt handler forcefully terminates execution after a `200 ms` grace period if the script has not settled.
4. **Host Runtime Scope**: `runtime: host` tools receive `ctx.run` and `ctx.signal` (triggered on `SIGTERM` prior to `SIGKILL`), and do **not** receive `ctx.conn` or `ctx.kv`.
5. **Key-Value Store (`ctx.kv`)**:
   - Scoped to `(workspace_id, tool_name)`.
   - Constraints: key non-empty `<= 256` chars (`kv_invalid_key`); JSON-serialized value `<= 64 KiB` (`kv_value_too_large`); `opts.ttl` mandatory (`kv_ttl_required`), parsed via shared duration parser (`min 1s`, `max 30d`, invalid → `kv_invalid_ttl`); at most `1000` unexpired keys per `(workspace_id, tool_name)` (`kv_quota_exceeded`).
   - Persisted in Turso table `tool_kv`; expired entries are ignored on read and purged lazily.
   - **Test Case isolation**: Under `TestSandbox`, `ctx.kv` never reads or mutates persistent `tool_kv`; it starts empty (or seeded from `TestCase.fixtures.kv`) in memory and discards writes after the test case finishes.

### 4.7 Sandbox Modules, Web Globals & `marklet:std/*`

1. **Module Import Rules (`ts_strip.rs` + module resolver)**:
   - `import type ...` is erased across all specifiers.
   - Relative specifiers (`./...`, `../...`): resolved relative to the importing `.ts` file as `<target>.ts` then `<target>/index.ts`; must canonicalize within `workspace_dir` (`SANDBOX_IMPORT_OUTSIDE_WORKSPACE` Error) and exist (`SANDBOX_IMPORT_NOT_FOUND` Error). Disallowed on inline `code:` tools (`INLINE_CODE_RELATIVE_IMPORT` Error).
   - Standard modules `marklet:std/<module>`: resolved to embedded native/JS standard modules (`time`, `table`, `csv`, `text`, `crypto`, `schema`); unknown `marklet:std/*` emits `SANDBOX_IMPORT_NOT_ALLOWED`.
   - Any other specifier (`node:fs`, `https://...`, bare npm names like `lodash`) fails with `SANDBOX_IMPORT_NOT_ALLOWED` including the actionable message to switch `runtime` to `host`.
   - Supports ES named imports/exports, default exports, namespace imports, and re-exports; circular imports either resolve per ES live-binding semantics or fail explicitly with `SANDBOX_IMPORT_CYCLE` (never infinite loop).
2. **Web Standard Globals**: Sandbox prelude adds `URL`, `TextEncoder` / `TextDecoder` (UTF-8), `atob` / `btoa`, `crypto.randomUUID()` / `crypto.getRandomValues()`, `structuredClone()`, `AbortController` / `AbortSignal`, `setTimeout` / `clearTimeout` (bounded by tool deadline, max `1000` concurrent pending timers), and `queueMicrotask`.
3. **`marklet:std/*` Standard Library**:
   - **`marklet:std/time`** (Rust `jiff`-backed Temporal-style subset; default zone = workspace `timezone`, default week start = workspace `week_start`):
     - Functions: `now(tz?): Zoned`, `parse(text, tz?): Zoned` (accepts RFC 9557, RFC 3339, `YYYY-MM-DD`, `YYYY-MM-DD HH:mm`), `range(keyword, opts?: { tz?: string; weekStart?: "monday" | "sunday"; now?: Zoned }): { start: Zoned; end: Zoned; label: string }` (half-open `[start, end)`).
     - Range keywords: `today`, `yesterday`, `this_week`, `last_week`, `this_month`, `last_month`, `this_quarter`, `last_quarter`, `this_year`, `last_year`, `last_<N>_days` (`N` in `1..=366`), `last_<N>_hours` (`N` in `1..=720`).
     - `Zoned` methods/getters: `toString()` (RFC 9557), `toISO()`, `epochMs`, `year`, `month`, `day`, `hour`, `minute`, `second`, `weekday` (`1 = Monday .. 7 = Sunday`), `timezone`, `add(spanOrIso)`, `subtract(spanOrIso)`, `startOf("day" | "week" | "month" | "quarter" | "year")`, `format(strftime)`, `withTimezone(tz)`, `until(other, largest?)`, `compare(other)`.
   - **`marklet:std/table`** (pure JS): `groupBy(rows, keyOrFn)`, `aggregate(rows, { by, metrics: { [name]: { op: "count" | "sum" | "avg" | "min" | "max" | "count_distinct", field? } } })`, `pivot(rows, { rowKey, colKey, valueField, agg? })`, `topN(rows, { by, n, order?: "desc" | "asc" })`, `sortBy(rows, specs)`, `toMarkdown(rows, { columns?, maxRows? })`.
   - **`marklet:std/csv`** (pure JS, RFC 4180): `parse(text, { header?: boolean; delimiter?: string })`, `stringify(rows, { columns?, header?: boolean; delimiter?: string })`.
   - **`marklet:std/text`** (pure JS): `estimateTokens(text)` (approximate heuristic: each CJK scalar = 1 token, non-CJK runs = `ceil(chars / 4)` tokens), `truncateTokens(text, maxTokens, suffix?)`, `chunk(text, { maxChars, overlap? })`, `escapeMarkdown(text)`, `render(template, data)` (uses Marklet's `{{path}}` / `{{path?}}` substitution rules with no partials).
   - **`marklet:std/crypto`** (Rust-backed): `hmac(algo: "sha1" | "sha256" | "sha512", key, data, encoding?: "hex" | "base64")`, `md5(data, encoding?)`, `sha1(data, encoding?)`, `sha256(data, encoding?)`, `sha512(data, encoding?)`, `base64Encode(data)`, `base64Decode(b64)`, `randomUUID()`.
   - **`marklet:std/schema`** (Rust `jsonschema`-backed): `validate(schema, value): { valid: boolean; errors: Array<{ path: string; message: string }> }`.

### 4.8 Editor TypeScript Declarations

1. A deterministic generator in `marklet-core` produces `marklet-env.d.ts` containing ambient declarations for `MarkletCtx`, `HttpConn`, `SqlConn`, `FilesConn`, `KnowledgeConn`, and `declare module "marklet:std/*"` modules.
2. `marklet types [--workspace <path>]` and the Studio Tools page button write `<workspace>/scripts/marklet-env.d.ts`; the Studio `CodeEditor` loads the exact same `.d.ts` content as extra libs for inline/script TS editing.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `INVALID_TIMEZONE` | Error | `config/workspace.yaml` `timezone` is not a valid IANA time zone | `Workspace timezone \`{tz}\` is not a valid IANA time zone` |
| `INVALID_WEEK_START` | Error | `config/workspace.yaml` `week_start` is not `monday` or `sunday` | `Workspace week_start must be \`monday\` or \`sunday\`, got \`{val}\`` |
| `INVALID_CONNECTION` | Error | Connection has invalid name, missing required fields, bad URL/globs/methods, or out-of-range caps | `Connection \`{name}\` is invalid: {reason}` |
| `DUPLICATE_CONNECTION_NAME` | Error | Two connections across `config/connections.yaml` / `config/connections/*.yaml` share a name | `Duplicate connection name \`{name}\`` |
| `NAMESPACE_COLLISION` | Error | A Connection, MCP server, or `builtin` shares the same identifier | `Identifier \`{name}\` collides with an existing {other_kind} namespace` |
| `WRITE_CONNECTION_WITHOUT_APPROVAL` | Warning | `read_write` Connection sets `require_approval_writes: false`, or TS tool uses `read_write` connection with `require_approval: false` | `{subject} allows writes on connection \`{conn}\` without approval gating` |
| `UNKNOWN_CONNECTION` | Error | `type: sql`, `type: http`, or `type: ts` `connections:` references an undeclared connection | `Tool \`{tool}\` references unknown connection \`{conn}\`` |
| `CONNECTION_KIND_MISMATCH` | Error | Tool type does not match referenced connection kind (`sql` vs `http`) | `Tool \`{tool}\` requires a \`{expected}\` connection, but \`{conn}\` is \`{actual}\`` |
| `SQL_TEMPLATE_INTERPOLATION` | Error | `type: sql` `query` contains `{{` template syntax | `SQL tool \`{tool}\` must use named bind parameters (\`:name\`) instead of \`{{\` interpolation` |
| `SQL_PARSE_ERROR` | Error | `type: sql` `query` fails `sqlparser` parsing for the target driver dialect | `SQL tool \`{tool}\` query failed to parse for \`{dialect}\`: {err}` |
| `SQL_WRITE_ON_READ_CONNECTION` | Error | `type: sql` on an `access: read` connection contains multiple statements or a write/DDL statement | `SQL tool \`{tool}\` cannot execute non-read or multi-statement SQL on read-only connection \`{conn}\`` |
| `INVALID_TOOL_CONFIG` | Error | Connection-bound `type: http` specifies a full external URL or disallowed method | `Tool \`{tool}\` configuration is invalid: {reason}` |
| `CONNECTIONS_ON_HOST_RUNTIME` | Error | `type: ts` tool with `runtime: host` declares `connections:` | `TS tool \`{tool}\` cannot declare \`connections\` on \`runtime: host\`` |
| `SANDBOX_IMPORT_OUTSIDE_WORKSPACE` | Error | Sandbox relative TS import resolves outside `workspace_dir` | `Sandbox import \`{spec}\` in \`{tool}\` resolves outside workspace root` |
| `SANDBOX_IMPORT_NOT_FOUND` | Error | Sandbox relative TS import target `.ts` / `/index.ts` does not exist | `Sandbox import \`{spec}\` in \`{tool}\` was not found` |
| `SANDBOX_IMPORT_NOT_ALLOWED` | Error | Sandbox TS tool imports a non-type external/bare/unknown `marklet:std/*` specifier | `Sandbox TypeScript tool \`{tool}\` cannot import \`{spec}\`; remove non-type imports or switch tool \`runtime\` to \`host\`` |
| `INLINE_CODE_RELATIVE_IMPORT` | Error | Sandbox TS tool using inline `code:` uses a relative `./` or `../` import | `Inline \`code\` TS tool \`{tool}\` may only import \`marklet:std/*\`, not relative path \`{spec}\`` |
| `SANDBOX_IMPORT_CYCLE` | Error | Unresolvable circular TS module graph in sandbox tool | `Circular TypeScript import detected in \`{tool}\`: {cycle}` |

---

## 6. Runtime & Trace Changes

- **`ToolCallTrace`** (`crates/marklet-core/src/engine/events.rs`): adds `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub sources: Vec<SourceRecord>`.
- **`RunContext`** (`crates/marklet-core/src/config/template.rs`): adds `timezone`, `now`, and per-step `sources` population inside `step_meta[<id>].sources`.
- **`TursoStore`** (`crates/marklet-core/src/store/turso.rs`): adds `tool_kv` table (`workspace_id`, `tool_name`, `key`, `value_json`, `expires_at`, `updated_at`, primary key `(workspace_id, tool_name, key)`).
- **`WorkflowTestCase`** (`crates/marklet-core/src/testing/types.rs`): adds optional `fixtures: { kv: BTreeMap<String, Value> }` for seeding `ctx.kv` in sealed tests.
- **Runtime error codes**: `connection_not_declared`, `connection_read_only`, `connection_response_too_large`, `path_outside_root`, `web_fetch_host_not_allowed`, `kv_ttl_required`, `kv_invalid_ttl`, `kv_invalid_key`, `kv_value_too_large`, `kv_quota_exceeded`.

---

## 7. API / CLI Changes

- **Daemon HTTP API** (`crates/marklet-daemon/src/routes.rs`):
  - `GET /api/v1/workspaces/{id}/connections`, `PUT /api/v1/workspaces/{id}/connections`
  - `POST /api/v1/workspaces/{id}/connections/item`, `DELETE /api/v1/workspaces/{id}/connections/item/{name}`
  - `POST /api/v1/workspaces/{id}/connections/{name}/test` (connectivity & read-only check)
  - `GET /api/v1/workspaces/{id}/workspace-config`, `PUT /api/v1/workspaces/{id}/workspace-config` (`timezone`, `week_start`)
  - `POST /api/v1/workspaces/{id}/types/generate` (writes `scripts/marklet-env.d.ts`)
  - Extend `POST /api/v1/workspaces/{id}/tools/{tool_name}/test` response with `logs: string[]`, `duration_ms`, and `connection_calls: [...]`.
- **CLI** (`crates/marklet-cli/src/main.rs`):
  - Add `marklet types [--workspace <path>]` to generate `<workspace>/scripts/marklet-env.d.ts`.
  - `marklet check` validates `config/workspace.yaml`, `config/connections*.yaml`, `type: sql` queries, and sandbox TS imports.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `Sidebar.tsx` | Primary nav label | **Basic** | Rename `"Tools & MCP"` → `"Tools & Connections"` / `"工具与连接"`; keep single nav item |
| `ToolsMcpPage.tsx` | 4-tab layout | **Basic** | Tabs: `Connections` (`连接`) / `Tools` (`工具`) / `MCP` / `Network` (`网络`); move `SandboxNetworkCard` into `Network`; add `"Generate editor types"` (`"生成编辑器类型声明"`) action; list Built-in Tools as a read-only group on `Tools` |
| Connection Editor Dialog (new) | Basic & Advanced fields + `"Test connection"` | **Basic / Advanced** | **Basic**: `kind`, `name`, `description`, `access`, `url`/`base_url`/`root`, `require_approval_writes` (safety stays visible). **Advanced**: `timeout_ms`, `statement_timeout_ms`, `max_rows`, `max_response_bytes`, `max_file_bytes`, `headers`, `allowed_methods`, `include` globs |
| `ToolEditorDialog.tsx` | `sql` & `connection:` fields + TS `connections` | **Basic / Advanced** | Support `type: sql` (`connection`, `query`), optional `connection` on `http`, `connections` checklist on sandbox `ts`; inject `marklet-env.d.ts` into `CodeEditor` |
| `ToolsRegistryView.tsx` | TS test result panel | **Basic** | Display live `ctx.log` stream, execution duration, and **Connection** call records |
| `LlmStepSection.tsx` | Grouped `tools:` picker | **Basic** | Group selectable tools under `Built-in` / `Connections` / `Custom` / `MCP` / `Workflows` |
| `SettingsPage.tsx` | Workspace time settings | **Basic** | Expose workspace `timezone` and `week_start` controls for `config/workspace.yaml` |

---

## 9. Migration

- Purely additive. Workspaces without `config/workspace.yaml` or `config/connections.yaml` behave identically to Phases 0–4 using local machine timezone and Monday week start.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| SQL `:param` binding & `{{` rejection | `crates/marklet-core/tests/engine_tests.rs` | `type: sql` tool with `:start`, `:end`, and invalid tool with `{{x}}` | Static check rejects `{{` with `SQL_TEMPLATE_INTERPOLATION`; execution binds params safely without injection; detects `truncated` |
| Read-only SQL enforcement | `crates/marklet-core/tests/engine_tests.rs` | `DELETE`/`INSERT` in `type: sql` and in TS `SqlConn.query` against `read` connection | Static check emits `SQL_WRITE_ON_READ_CONNECTION`; TS runtime fails inside read-only transaction |
| Files path traversal & symlink escape | `crates/marklet-core/tests/engine_tests.rs` | `files` connection reading `../secret` and a symlink pointing outside `root` | Both fail with `path_outside_root` |
| Undeclared `ctx.conn` & host `connections:` | `crates/marklet-core/tests/engine_tests.rs` | Sandbox TS calls `ctx.conn("unlisted")`; host TS declares `connections:` | Runtime throws `connection_not_declared`; static check emits `CONNECTIONS_ON_HOST_RUNTIME` |
| `ctx.kv` TTL, persistence & test isolation | `crates/marklet-core/tests/engine_tests.rs` | Missing `ttl`, persisted set/get across two runs, and test run with `fixtures.kv` | Missing `ttl` throws `kv_ttl_required`; production persists in `tool_kv`; test reads fixture and discards writes |
| Sandbox relative import & bare import rejection | `crates/marklet-core/tests/engine_tests.rs` | Sandbox TS imports `./lib/fmt.ts` vs `node:fs` vs `lodash` | `./lib/fmt.ts` executes cleanly; `node:fs` and `lodash` emit `SANDBOX_IMPORT_NOT_ALLOWED` with `runtime: host` hint |
| `marklet:std/time` `jiff` zones & DST | `crates/marklet-core/tests/engine_tests.rs` | `range("last_week")` with `monday` vs `sunday` in `Asia/Shanghai`, plus DST transition in `America/New_York` | Correct half-open `[start, end)` bounds and DST 23h/25h day lengths |
| `builtin.web_fetch` allowlist guard | `crates/marklet-core/tests/engine_tests.rs` | Call `builtin.web_fetch` on unlisted host vs allowlisted mock server | Unlisted fails `web_fetch_host_not_allowed`; allowlisted returns Markdown + `Source` |
| Deterministic `Source` IDs under `foreach` | `crates/marklet-core/tests/engine_tests.rs` | `foreach` with `concurrency: 4` calling `type: sql` / `files.read` | `S1..Sn` assigned in original item index order regardless of task completion order |
| Tools & Connections UI tabs | `App.test.tsx` | Render renamed `"Tools & Connections"` page and Connection editor | 4 tabs (`Connections`, `Tools`, `MCP`, `Network`), Built-in read-only group, and `"Test connection"` action render cleanly |

---

## 11. Files to Touch

- `Cargo.toml` & `crates/marklet-core/Cargo.toml` (add `jiff`, `sqlparser`, `sqlx` or `rusqlite`+`sqlx` drivers, `calamine`, `csv`, `html2text`/`scraper`, `hmac`, `md-5`, `sha1`/`sha2`, `base64`)
- New modules under `crates/marklet-core/src/config/`: `workspace.rs`, `connections.rs`
- `crates/marklet-core/src/config/tools.rs`, `crates/marklet-core/src/config/template.rs`, `crates/marklet-core/src/config/mod.rs`
- `crates/marklet-core/src/config/workflow/validate_core.rs`, `validate_steps.rs`
- New modules under `crates/marklet-core/src/registry/`: `connections/`, `builtins.rs`, `ts_std.rs`, `ts_types.rs`
- `crates/marklet-core/src/registry/mod.rs`, `http.rs`, `ts.rs`, `ts_http_js.rs`, `ts_strip.rs`
- `crates/marklet-core/src/engine/events.rs`, `crates/marklet-core/src/engine/runner/`
- `crates/marklet-core/src/store/turso.rs`, `crates/marklet-core/src/testing/types.rs`, `runner.rs`
- `crates/marklet-daemon/src/routes.rs`, `routes/registry_and_secrets.rs`, `state_registry.rs`, `workspace_runtime.rs`
- `crates/marklet-cli/src/main.rs`, `commands.rs`
- `DESIGN.md` (§4 screen list rename, §6 add `"Connection Editor"` row)
- `src/store/types.ts`, `src/store/registrySlice.ts`, `src/store/appStore.ts`
- `src/components/Sidebar.tsx`, `src/components/ToolEditorDialog.tsx`, new `src/components/ConnectionEditorDialog.tsx`, `src/components/workflow-builder/inspector/LlmStepSection.tsx`
- `src/pages/ToolsMcpPage.tsx`, `src/pages/tools/ToolsRegistryView.tsx`, `src/pages/tools/SandboxNetworkCard.tsx`, `src/pages/SettingsPage.tsx`
- `App.test.tsx`, `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`

---

## 12. Out of Scope

- ClickHouse SQL driver (use HTTP **Connection** / `type: http` for now).
- Migrating **Schedule** evaluation from `chrono` to `jiff`.
- `npm` package installation or `node_modules` resolution inside **Sandbox Runtime**.
- `ctx.conn` and `ctx.kv` inside **Host Runtime** tools.
- `ctx.callTool()`, `ctx.llm()`, and direct **Workflow State** writes from TypeScript tools.
- `builtin.web_search` and `builtin.render_chart`.

---

## 13. Implementer's Choice

- Choice of Rust SQL driver crate (`sqlx` vs `rusqlite` + `postgres` + `mysql_async`), XLSX parser (`calamine`), and HTML-to-Markdown converter.
- Internal module layout for `marklet:std/*` native bindings and ES module dependency bundling inside `ts_strip.rs` / `ts.rs`.
- Exact visual layout of the Connection Editor schema/tabs inside `src/components/ConnectionEditorDialog.tsx`, provided **DESIGN.md §6** Basic/Advanced placement and safety-visibility rules are honored.
