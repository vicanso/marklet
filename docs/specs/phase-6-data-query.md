# Phase 6: Ad-hoc SQL Queries, Actor Access Control & Empty Retrieval Signal

## 1. Goal & Linked ADRs

Enable guarded **Ad-hoc Queries** (`<c>.describe` and `<c>.query`) on opt-in read-only `sql` **Connections**, introduce **Actor** identity and `allowed_actors` access control across triggers, runs, and **Sub-workflow Calls**, expose the structured `steps.<id>.meta.empty` retrieval signal for deterministic `branch` routing, and deliver the `examples/data-qa-workspace` SQL starter workspace.

- Prerequisites: Phases 5 and 3
- Linked ADRs / Docs: [ADR-0009](../adr/0009-connections-brokered-capability-layer.md), [ADR-0010](../adr/0010-conversation-scope-ownership.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md](../../DESIGN.md)

---

## 2. Current Behavior

- **Declarative SQL only**: Phase 5 supports `type: sql` tools and `SqlConn.query` for workspace-authored queries, while `sql` **Connections** register no LLM-callable **Connection Tools** (`<c>.describe`, `<c>.query`).
- **No Actor identity**: `RunRecord` (`crates/marklet-core/src/engine/events.rs`), `ExecuteRunParams` (`crates/marklet-core/src/engine/runner/budget_and_input.rs`), `TriggerConfig`, and `StepDefinition` (`crates/marklet-core/src/config/workflow/types.rs`) have no `actor`, `allowed_actors`, or `config/actors.yaml` group definitions. `ctx.run.actor` is always `null`.
- **No empty-retrieval signal**: `RunContext.step_meta` (`crates/marklet-core/src/config/template.rs`) records `sources` from Phase 5, but `branch` steps have no uniform `steps.<id>.meta.empty` boolean for routing zero-row queries to fallback responses.

---

## 3. Target Syntax

Opt-in `adhoc:` configuration on a `sql` **Connection** (`config/connections.yaml`):
```yaml
connections:
  - name: orders
    kind: sql
    driver: sqlite
    url: "./data/orders.db"
    access: read
    max_rows: 200
    statement_timeout_ms: 10000
    adhoc:
      enabled: true
      tables:
        refunds:
          description: "One row per customer refund"
          columns:
            - id
            - channel
            - name: amount
              description: "Refund amount in CNY"
            - refunded_at
            - status
        channels:
          description: "Channel lookup dictionary"
          columns: "*"             # explicit wildcard permission
```

Actor groups (`config/actors.yaml`):
```yaml
groups:
  data_team: [zhangsan, lisi]
  support_leads: [wangwu]
```

Workflow with `allowed_actors`, `Ad-hoc Query` tools, and `meta.empty` routing (`examples/data-qa-workspace/workflows/refund_qa.md`):
```yaml
---
name: refund_qa
description: "Answer ad-hoc refund data questions over allowlisted SQL tables"
allowed_actors: ["zhangsan", "group:data_team", "system:schedule", "system:*"]
triggers:
  - type: webhook
    id: wecom_bot
    secret: "env:WECOM_HOOK_SECRET"
    actor:
      id: "{{body.sender.userid}}"
      display_name: "{{body.sender.name}}"
steps:
  - id: query_answer
    type: llm
    tools: [builtin.now, builtin.render_table, orders.describe, orders.query]
  - id: check_empty
    type: branch
    on: "{{steps.query_answer.meta.empty}}"
    cases:
      "true": empty_fallback
      default: __end__
  - id: empty_fallback
    type: llm
    terminal: true
---
```

Actor narrowing override on a `workflow` step (polling fan-out):
```yaml
- id: dispatch
  type: workflow
  foreach: "{{steps.fetch_msgs.output.items}}"
  workflow: refund_qa
  actor:
    id: "{{item.sender}}"
    display_name: "{{item.sender_name}}"
  args:
    question: "{{item.text}}"
```

---

## 4. Semantics

### 4.1 Ad-hoc SQL Allowlist (`adhoc:`)

1. `adhoc` block on `sql` **Connection**:
   - `enabled: bool` (default `false`).
   - `tables: BTreeMap<String, AdhocTableConfig>`, where each table defines optional `description` and `columns` (`"*"` or `Vec<String | { name, description? }>`).
2. Static rules:
   - `adhoc.enabled: true` with empty `tables` emits `ADHOC_TABLES_REQUIRED` (Error).
   - `adhoc.enabled: true` on an `access: read_write` **Connection** emits `ADHOC_ON_WRITE_CONNECTION` (Error).
   - Referencing `<c>.query` or `<c>.describe` in any Workflow step (`tool:` or `llm.tools:`) when `adhoc.enabled` is false/absent emits `ADHOC_NOT_ENABLED` (Error).
3. **Strict Column Invisibility**: Columns not listed under `adhoc.tables.<table_name>.columns` are completely invisible in both `<c>.describe` and `<c>.query` (never returned masked or redacted).

### 4.2 Connection Tools (`<c>.describe` and `<c>.query`)

1. Registered only when `adhoc.enabled: true`. Both are read-only in Phase 4 tests.
2. **`<c>.describe { tables?: string[] }`**:
   - Introspects live database schema metadata (SQLite `PRAGMA table_info`, Postgres/MySQL `information_schema.columns` executed internally by Rust — never exposed to user SQL).
   - Filters strictly to allowlisted tables and allowlisted columns, attaching configured descriptions and introspected column types.
   - **Never returns sample rows.**
   - Any allowlisted column absent in the live database is returned with `missing: true`.
3. **`<c>.query { sql: string }`**:
   - Runs the AST validation pipeline (§4.3), applies outer `LIMIT` capping, executes inside a read-only transaction with `statement_timeout_ms`, records a SQL **Source** (`limit_applied`, `statement = executed_sql`), and returns `{ columns, rows, row_count, truncated, limit_applied, executed_sql, source_id }`.

### 4.3 SQL AST Validation Pipeline (`sqlparser`)

Parsed using `sqlparser` under the target **Connection**'s driver dialect (`SQLiteDialect`, `PostgreSqlDialect`, `MySqlDialect`). Every rejection fails at runtime with `sql_rejected: <rule>: <detail naming the offending identifier and listing allowed tables/columns>`:

1. `multiple_statements`: More than one SQL statement in `sql`.
2. `not_select`: Statement is not `SELECT`, `WITH ... SELECT`, or a set operation (`UNION`/`INTERSECT`/`EXCEPT`) over selects, or contains `SELECT INTO`.
3. `locking_clause`: Contains `FOR UPDATE`, `FOR SHARE`, or similar row-locking clauses.
4. `table_not_allowed`: Any referenced table across `FROM`, `JOIN`, subqueries, and CTE definitions is not in `adhoc.tables`. CTE names defined in `WITH` are recognized as local virtual tables and do not exempt tables referenced inside the CTE body.
5. `column_not_allowed`: Any projected, filtered (`WHERE`/`HAVING`), grouped, ordered, or joined column reference is not in the referenced table's allowlisted columns (resolving table aliases and CTE output columns).
6. `wildcard_not_allowed`: `SELECT *` or `SELECT t.*` is used where the target table's `columns` is not `"*"`. (`COUNT(*)` aggregate over an allowlisted table remains permitted.)
7. `ambiguous_column`: Unqualified column name matches multiple tables in scope such that allowlist membership or resolution is ambiguous.
8. `system_catalog`: References system schemas or catalog tables (`information_schema`, `pg_catalog`, `mysql.*`, `performance_schema`, `sys.*`, `sqlite_master`, `sqlite_schema`, `sqlite_temp_master`).
9. `function_not_allowed`: Calls a function on the per-dialect deny list, including at minimum `pg_sleep`, `sleep`, `benchmark`, `load_file`, `pg_read_file`, `pg_read_binary_file`, `pg_ls_dir`, `pg_stat_file`, `dblink`, `dblink_exec`, `dblink_connect`, `lo_import`, `lo_export`, `readfile`, `writefile`, and `load_extension`.

**LIMIT Rewriting & Execution**:
- If the outermost query omits `LIMIT` or sets a numeric `LIMIT > connection.max_rows`, rewrite the outermost `LIMIT` to `connection.max_rows` and set `limit_applied: true` on both the **Source** and tool output.
- Execute inside the driver read-only transaction with `statement_timeout_ms`. Record the exact `executed_sql` (post-rewrite) in `ToolCallTrace` and `Source.statement`.

### 4.4 Actor Identity & `allowed_actors`

1. **Actor Model**: `Actor { kind: "user" | "system", id: String, display_name: Option<String>, groups: Vec<String> }`.
2. **Resolution & Defaults**:
   - Studio UI / CLI (`marklet run`): `{ kind: "user", id: "local" }`.
   - **Schedule**: `{ kind: "system", id: "schedule" }`.
   - `file_watch` **Trigger**: `{ kind: "system", id: "file_watch:<trigger_id>" }`.
   - `webhook` **Trigger** without `actor:` mapping: `{ kind: "system", id: "webhook:<trigger_id>" }`.
   - `webhook` **Trigger** with `actor: { id, display_name? }`: renders template fields from `{{body.*}}`, `{{headers.*}}`, `{{query.*}}` and sets `kind: "user"`. Mapping missing `id` fails statically with `INVALID_ACTOR_MAPPING` (Error); rendering an empty `id` at runtime rejects the webhook with HTTP `422` and records a failed `RunRecord` (`invalid_trigger_input: ...`).
   - `POST /api/v1/runs`: accepts optional `actor`.
   - `workflow` **Action Step**: gains optional `actor: { id, display_name? }` rendered against the parent step scope (including `{{item.*}}`), setting `kind: "user"`.
3. **Actor Groups (`config/actors.yaml`)**:
   - Optional workspace file declaring `groups: BTreeMap<String, Vec<String>>`.
   - On run/call entry, `Actor.groups` is populated with all group names containing `actor.id` (for `kind == "user"`).
4. **Access Gate (`allowed_actors`)**:
   - Workflow frontmatter optional `allowed_actors: Vec<String>`. Accepted patterns:
     - `"<user_id>"` (matches `kind == "user"` and `id == user_id`)
     - `"group:<group_name>"` (must exist in `config/actors.yaml`, else `UNKNOWN_ACTOR_GROUP` Error; matches `kind == "user"` with `group_name` in `actor.groups`)
     - `"system:<id>"` (matches `kind == "system"` and `id == <id>`)
     - `"system:*"` (matches any `kind == "system"`)
   - Empty string or invalid prefix syntax (e.g. `"group:"`, `"system:"`) emits `INVALID_ALLOWED_ACTORS` (Error).
   - **Runtime enforcement**: Checked at root run entry and at every **Sub-workflow Call** entry before any step executes. Rejection fails the run or step with `actor_not_allowed: actor \`{id}\` is not allowed to run workflow \`{wf}\`` (routable via `on_error` in the caller).
   - **Local operator exemption**: `{ kind: "user", id: "local" }` always passes `allowed_actors` checks because the local operator already controls the workspace files on disk.
   - **Narrowing invariant**: Overriding `actor:` on a `workflow` step always re-evaluates the callee's `allowed_actors` against the new `Actor`, so overrides can only narrow access.
5. **Static Coupling Rule**: Any **Workflow** referencing an ad-hoc `<c>.query` tool (in `llm.tools:` or a `type: tool` step) without a non-empty `allowed_actors` list fails validation with `ADHOC_SQL_REQUIRES_ALLOWED_ACTORS` (Error).
6. **Context Exposure**: `{{run.actor.id}}`, `{{run.actor.display_name}}`, `{{run.actor.groups}}` in templates, and `ctx.run.actor` in TypeScript tools.

### 4.5 Empty Retrieval Signal (`steps.<id>.meta.empty`)

1. **`type: tool` step**: `meta.empty` is `true` when the executed tool is a retrieval operation (`type: sql`, `<c>.query`, `<c>.list`, `<c>.read`, `builtin.web_fetch` returning empty markdown, and Phase 7 `<c>.search`) and returned zero rows / zero items / empty content; `false` when non-empty; omitted (`null`) for non-retrieval tools.
2. **`type: llm` step**: `meta.empty` is `true` if and only if the step executed `>= 1` retrieval tool call and **every** retrieval call returned empty; `false` if at least one retrieval call returned non-empty data; omitted (`null`) if the `llm` step executed zero retrieval tool calls.
3. Other step types (`workflow`, `branch`, `input`, `end`): `meta.empty` is omitted.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `ADHOC_TABLES_REQUIRED` | Error | `sql` connection sets `adhoc.enabled: true` with no entries in `adhoc.tables` | `SQL connection \`{conn}\` enables \`adhoc\` but declares no allowlisted \`tables\`` |
| `ADHOC_ON_WRITE_CONNECTION` | Error | `sql` connection sets `adhoc.enabled: true` while `access: read_write` | `SQL connection \`{conn}\` cannot enable \`adhoc\` on a \`read_write\` connection` |
| `ADHOC_NOT_ENABLED` | Error | Workflow references `<conn>.query` or `<conn>.describe` when `adhoc.enabled` is false | `Workflow step \`{step}\` references ad-hoc tool \`{tool}\`, but connection \`{conn}\` does not enable \`adhoc\`` |
| `INVALID_ACTOR_MAPPING` | Error | `webhook` trigger or `workflow` step defines `actor:` with empty/missing `id` | `Actor mapping on \`{owner}\` must declare a non-empty \`id\`` |
| `UNKNOWN_ACTOR_GROUP` | Error | Workflow `allowed_actors` references `group:<name>` not defined in `config/actors.yaml` | `Workflow \`{wf}\` references unknown actor group \`{group}\`` |
| `INVALID_ALLOWED_ACTORS` | Error | Workflow `allowed_actors` contains an empty or malformed entry | `Invalid \`allowed_actors\` entry \`{entry}\` in workflow \`{wf}\`` |
| `ADHOC_SQL_REQUIRES_ALLOWED_ACTORS` | Error | Workflow references an ad-hoc `<conn>.query` tool without declaring `allowed_actors` | `Workflow \`{wf}\` uses ad-hoc SQL tool \`{tool}\` and must declare \`allowed_actors\`` |

---

## 6. Runtime & Trace Changes

- **`RunRecord`** (`crates/marklet-core/src/engine/events.rs`) & **`runs` table** (`crates/marklet-core/src/store/turso.rs`): add `actor: Actor` (`actor_json` column via `ensure_column`).
- **`ToolCallTrace`**: add optional SQL execution metadata (`executed_sql?: String`, `limit_applied?: bool`, `row_count?: usize`, `result_preview?: Value` capped at `20` rows) or expose via `SourceRecord` + step details so UI renders SQL cards directly from traces.
- **`RunContext.step_meta`**: populate `empty: bool` when applicable so `{{steps.<id>.meta.empty}}` resolves deterministically.
- **Runtime error codes**: `sql_rejected: <rule>: <detail>`, `actor_not_allowed: <detail>`.

---

## 7. API / CLI Changes

- **Daemon HTTP API** (`crates/marklet-daemon/src/routes.rs`):
  - `POST /api/v1/workspaces/{id}/connections/{name}/introspect`: introspect live DB tables/columns for the UI SQL schema browser (no row data returned).
  - `GET /api/v1/workspaces/{id}/actors`, `PUT /api/v1/workspaces/{id}/actors`: read/save `config/actors.yaml`.
  - Extend `POST /api/v1/runs` request payload with optional `actor`.
- **CLI** (`crates/marklet-cli/src/main.rs`):
  - `marklet check` validates `config/actors.yaml`, `allowed_actors`, `adhoc` rules, and `ADHOC_SQL_REQUIRES_ALLOWED_ACTORS` **without opening live SQL database connections** (`examples/data-qa-workspace` passes `marklet check` even before `make example-db` creates `data/orders.db`).
- **Makefile** (`Makefile`):
  - Add `example-db` target generating gitignored `examples/data-qa-workspace/data/orders.db` from `examples/data-qa-workspace/data/seed.sql`, and include `examples/data-qa-workspace` in `make check`.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `ConnectionEditorDialog.tsx` (SQL) | `"Allow ad-hoc SQL"` (`"允许临时 SQL"`) toggle + Schema Browser | **Basic** | Safety toggle stays in Basic tier with inline hint that `allowed_actors` is required on calling workflows; Schema Browser fetches `/introspect` and builds `adhoc.tables` via table/column checkboxes (shows `"Not listed = invisible"`) |
| `WorkflowSettingsCard.tsx` | `allowed_actors` editor | **Basic** | Safety access control stays in Basic tier with quick-picks from `config/actors.yaml` groups and `system:*` |
| `WorkflowTriggersSection.tsx` & `ToolAndSubworkflowSection.tsx` | `actor` mapping fields | **Advanced** | Configure webhook `actor.id` / `actor.display_name` and `workflow` step `actor:` narrowing override |
| `RunExecutionView.tsx` | Actor badge + SQL execution card + highlighted `sql_rejected` | **Basic** | Display run `Actor` in header; render SQL card (`connection`, `executed_sql`, `row_count`, `duration`, `limit_applied` badge, preview table); highlight `sql_rejected` `<rule>` and offending table/column |
| `SettingsPage.tsx` | Actor Groups card | **Basic** | Edit `config/actors.yaml` group memberships |

---

## 9. Migration

- Purely additive; existing **Workflows** run as `{ kind: "user", id: "local" }` (Studio/CLI) or default system actors without `allowed_actors` restrictions unless configured.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| All 9 `sql_rejected` AST rules | `crates/marklet-core/tests/engine_tests.rs` | One failing SQL query per rule (`multiple_statements`, `not_select`, `locking_clause`, `table_not_allowed` including CTE hiding a forbidden table & subquery, `column_not_allowed`, `wildcard_not_allowed`, `ambiguous_column`, `system_catalog`, `function_not_allowed`) | Every query fails before DB execution with `sql_rejected: <rule>: ...` naming the offending identifier |
| `LIMIT` rewrite & read-only tx fallback | `crates/marklet-core/tests/engine_tests.rs` | Query with no `LIMIT` and `LIMIT 9999` on `max_rows: 10`; read-only SQLite tx rejecting mutating function | Outermost `LIMIT` rewritten to `10`, `limit_applied: true` in `Source`; mutating function blocked by tx |
| `actor_not_allowed` before tool execution | `crates/marklet-core/tests/engine_tests.rs` | Run workflow with `allowed_actors: ["group:data_team"]` as `{ user, "guest" }` | Fails immediately with `actor_not_allowed`; zero steps/tools execute |
| `local` bypass & narrowing override | `crates/marklet-core/tests/engine_tests.rs` | Run as `local` vs parent overriding `actor` to unauthorized user on child `workflow` step | `local` passes; child call fails `actor_not_allowed` |
| Static `ADHOC_SQL_REQUIRES_ALLOWED_ACTORS` | `crates/marklet-core/tests/engine_tests.rs` | Workflow referencing `orders.query` with no `allowed_actors` | `marklet check` / validator emits `ADHOC_SQL_REQUIRES_ALLOWED_ACTORS` |
| Webhook `actor` mapping | `crates/marklet-daemon/tests/daemon_tests.rs` | POST webhook with `actor.id: "{{body.user}}"` vs empty string | Valid user populates `RunRecord.actor`; empty user returns `422` and records failed run |
| `meta.empty` signal & `branch` routing | `crates/marklet-core/tests/engine_tests.rs` | Ad-hoc SQL query returning 0 rows followed by `branch` on `{{steps.s.meta.empty}}` | `meta.empty == true`, routes cleanly to fallback step |
| `marklet check` without SQL DB file | `crates/marklet-cli/tests/cli_tests.rs` | Run `marklet check` on `examples/data-qa-workspace` before creating `orders.db` | Exits `0` without attempting DB connection |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/`: new `actors.rs`, extend `connections.rs`, `workflow/types.rs`, `workflow/validate_core.rs`, `workflow/validate_steps.rs`, `template.rs`
- `crates/marklet-core/src/registry/connections/`: new `sql_adhoc.rs` (AST validator, LIMIT rewriter, schema introspection)
- `crates/marklet-core/src/engine/`: `events.rs`, `runner/budget_and_input.rs`, `runner/orchestrator.rs`, `runner/llm_tools.rs`, `runner/tool_and_subworkflow.rs`
- `crates/marklet-core/src/store/turso.rs`, `turso/runs_and_steps.rs`
- `crates/marklet-daemon/src/routes.rs`, `routes/registry_and_secrets.rs`, `routes/runs_and_schedules.rs`, `triggers_and_scheduler.rs`, `types.rs`
- `crates/marklet-cli/src/commands.rs`, `run_cmd.rs`
- `src/store/types.ts`, `src/lib/workflowSerializer.ts`, `src/lib/serializer/`
- `src/components/ConnectionEditorDialog.tsx`, `src/components/workflow-builder/WorkflowSettingsCard.tsx`, `WorkflowTriggersSection.tsx`, `inspector/ToolAndSubworkflowSection.tsx`, `src/components/RunExecutionView.tsx`, `src/pages/SettingsPage.tsx`
- New `examples/data-qa-workspace/` (`config/`, `data/seed.sql`, `workflows/refund_qa.md`) + `Makefile` (`example-db`, `check`) + `.gitignore` (`examples/data-qa-workspace/data/*.db`)

---

## 12. Out of Scope

- Row-level security / automatic tenant `WHERE` clause injection into **Ad-hoc Queries**.
- Sensitive-column value masking inside SQL results (omitted columns remain invisible instead).
- Sample data preview inside `<c>.describe` or the UI schema browser.

---

## 13. Implementer's Choice

- Exact SQLite/Postgres/MySQL catalog introspection queries backing `<c>.describe` and `/introspect`, provided non-allowlisted schemas/tables/columns are never exposed to LLMs or API callers when `adhoc` already restricts them.
- Exact UI table pagination/component reuse inside `RunExecutionView.tsx`'s SQL result preview card.
