# Phase 3: Event Triggers, Human Input Steps & Scheduled Job Merge

## 1. Goal & Linked ADRs

Add inbound event **Triggers** (`webhook` and `file_watch`), support editing tool arguments in **Approval Gates**, introduce **Human Input Steps** (`type: input`), and merge standalone **Scheduled Jobs** into single-`tool` **Workflows** (preserving **Managed Services**).

- Linked ADRs / Docs: [ADR-0007](../adr/0007-merge-scheduled-jobs-into-workflows.md), [CONTEXT.md](../../CONTEXT.md)

---

## 2. Current Behavior

- **Only manual, API, and time-based starts**: `crates/marklet-daemon/src/routes.rs` exposes `/api/v1/runs` (`L107`) and scheduler loop runs in `crates/marklet-daemon/src/lib.rs` (`L480-585`, preventing overlapping workflow runs at `L492`). There are no webhook endpoints or file watchers.
- **Approve/reject only, in-memory**: `ApprovalBroker` (`crates/marklet-core/src/engine/approval.rs`) and `POST /api/v1/approvals/{approval_id}/decide` (`routes.rs:162`) accept approve/reject + reason with no argument editing; `ApprovalCard.tsx` displays read-only args. All pending approvals reside in daemon memory.
- **No Human Input Step**: `StepType` (`crates/marklet-core/src/config/workflow.rs:17-23`) lacks an `input` variant.
- **Parallel Scheduled Job entity**: `ScheduledJobConfig` (`crates/marklet-core/src/config/schedules.rs:19-51`) duplicates tool/script execution under `config/schedules.yaml` `jobs:`, backed by `/api/v1/workspaces/{id}/scheduled-jobs*` routes (`routes.rs:114-133`), `start_scheduled_job_run` (`daemon/src/lib.rs:2076`), and dedicated `SchedulesPage.tsx` / `ScheduleEditorDialog.tsx` job UI.

---

## 3. Target Syntax

Event Triggers (`workflows/<name>.md` frontmatter):
```yaml
triggers:
  - type: webhook
    id: jira                           # optional; defaults to "default"; unique per workflow
    secret: "env:JIRA_HOOK_SECRET"     # required; resolved via SecretResolver
    enabled: true
    input:                             # optional template map over {{body.*}}, {{headers.*}}, {{query.*}}
      question: "{{body.issue.summary}}"
  - type: file_watch
    id: exports
    paths: ["exports/*.csv"]           # globs relative to workspace root; ~ expanded
    events: [create, modify]           # subset of create|modify|delete; default [create, modify]
    debounce: "2s"                     # default "1s", minimum "100ms", per path
    input:                             # optional map over {{event.path}}, {{event.kind}}
      file: "{{event.path}}"
```

Human Input Step:
```yaml
steps:
  - id: confirm_env
    type: input
    form_schema:
      type: object
      properties:
        env:
          type: string
          enum: ["prod", "staging"]
      required: ["env"]
    timeout: "2h"
    on_error: ask_fallback
```

---

## 4. Semantics

### 4.1 Event Triggers (`triggers:`)

1. `WorkflowFrontmatter` adds `triggers: Vec<TriggerConfig>`. Trigger ids default to `"default"` if omitted and must be unique within a workflow (`DUPLICATE_TRIGGER_ID`).
2. **Webhook Trigger (`type: webhook`)**:
   - `secret` is mandatory (`MISSING_WEBHOOK_SECRET` Error if empty) and resolved via `SecretResolver`.
   - Daemon mounts `POST /hooks/{workspace_id}/{workflow}/{trigger_id}` on the existing local-bound daemon HTTP server (`127.0.0.1` only; external tunneling is outside Marklet).
   - Authenticates request via `X-Marklet-Secret: <token>` or `Authorization: Bearer <token>` using constant-time byte comparison against the resolved secret.
   - Request size limit: `1 MiB` (`1_048_576` bytes); oversized bodies return `413 Payload Too Large`.
   - Input assembly: if `input` template map is defined, render values with `{{body.*}}`, `{{headers.*}}` (lowercased header names), and `{{query.*}}`; otherwise require the parsed JSON body to be a JSON object and pass it directly as workflow input.
   - Validation & responses:
     - Unknown workspace/workflow/trigger or `enabled: false` → `404 Not Found`.
     - Missing/mismatched secret → `401 Unauthorized`.
     - Non-object JSON (without `input` map) or rendered input failing `workflow.input_schema` → **`422 Unprocessable Entity`** AND insert a `RunRecord` (`status: Failed`, `error: "invalid_trigger_input: ..."`, `origin: { kind: "webhook", trigger_id }`) so failed webhook events remain visible in Runs!
     - Valid request → dispatch run asynchronously and return `202 Accepted` with `{ "trace_id": "..." }`.
3. **File Watch Trigger (`type: file_watch`)**:
   - Daemon watches workspace paths matching `paths` globs (relative to workspace root; leading `~` expanded via home dir; invalid glob syntax → `INVALID_TRIGGER_GLOB`).
   - Filters FS events to `events` (subset of `create | modify | delete`, default `[create, modify]`) with per-path `debounce` (`<N>ms|s|m|h`, minimum `100ms`, default `"1s"`).
   - Default input when `input` map is omitted: `{ "path": "<workspace_relative_or_abs_path>", "event": "<create|modify|delete>" }`.
   - Input failing `input_schema` records a failed `RunRecord` (`origin: { kind: "file_watch", trigger_id }`).
4. **Concurrency**: Trigger events always enqueue a run — the scheduler's `has_inflight_run` overlap guard does **not** suppress Triggers (idempotency relies on **Checkpoints**).
5. **Run Origin**: `RunRecord` adds `origin: RunOrigin` (`{ kind: "manual" | "schedule" | "webhook" | "file_watch" | "api", trigger_id?: String }`).

### 4.2 Approval Argument Editing

1. `POST /api/v1/approvals/{approval_id}/decide` accepts optional `edited_args: Option<Value>`.
2. When approving (`approved: true`) with `edited_args: Some(new_args)`:
   - Validate `new_args` is a JSON object matching the tool's effective `parameters` schema.
   - If validation fails, respond `422 Unprocessable Entity` with schema error details and keep the approval request `Pending` (reviewer can fix and re-submit).
   - If valid, execute the tool with `new_args` instead of the original args.
3. Trace audit fields: `ToolCallTrace` adds `#[serde(default, skip_serializing_if = "Option::is_none")] pub original_args: Option<Value>` and `#[serde(default)] pub edited: bool`. When edited, `ToolCallTrace.arguments` holds the final executed arguments and `original_args` holds the pre-edit arguments. `ApprovalRequestRecord` also preserves original vs edited arguments.

### 4.3 Human Input Step (`type: input`)

1. Adds `StepType::Input` (`type: input`) to **Action Steps**.
2. Requires `form_schema` (`MISSING_FORM_SCHEMA` / `INVALID_FORM_SCHEMA` Error).
3. Optional `## <step_id>` Markdown section renders via partials + template variables and is sent as context `prompt` above the form.
4. **Allowed modifiers**: `id`, `type`, `form_schema`, `timeout`, `on_error`, `set_state`, `append_context`, `max_visits`, `on_limit`, `next`, `terminal`. `foreach`, `item_var`, `concurrency`, `checkpoint_key`, `retry`, and `parallel` are disallowed (`STEP_FIELD_NOT_ALLOWED` Error).
5. **Execution & Timeout**:
   - Step pauses run (updating status to `WaitingApproval` or `WaitingInput` — wait: reuse/extend `RunStatus::WaitingInput` so UI/API distinguishes approval vs input cleanly; add `"waiting_input"` to `RunStatus`) and emits `RunEvent::HumanInputRequested`.
   - Default `timeout` when omitted = daemon `approval_timeout_ms` (`300_000` ms / `5m`).
   - On timeout expiry: step fails with `human_input_timeout: ...` (step-level failure, routable via `on_error`).
   - On submission: validate `values` against `form_schema`; invalid payloads return `422` from the API without resolving the step. Valid payloads resolve the step with `output_json = Some(values)` and `output_text = JSON string`.
   - On run cancellation: abort pending input wait and finish as `Cancelled`.
6. **In-memory constraint**: Pending **Approval Gates** and **Human Input Steps** remain in-memory only; daemon restart aborts in-flight waiting runs.

### 4.4 Scheduled Job Merge

1. Remove the **Scheduled Job** concept (`ScheduledJobConfig`, `/api/v1/workspaces/{id}/scheduled-jobs*`, `start_scheduled_job_run`). Keep **Managed Services** (`services:` in `config/schedules.yaml`) untouched.
2. **Automatic migration on workspace load** (and explicit CLI `marklet migrate-jobs --workspace <path>`):
   - Triggered whenever `config/schedules.yaml` exists and `jobs` is non-empty.
   - Back up original `config/schedules.yaml` to `config/schedules.yaml.bak` (without overwriting an existing `.bak` if idempotently re-checked after `jobs:` was already cleared).
   - For each `job` in `jobs`:
     - `target: tool`: create `workflows/job_<id>.md` invoking `tool: <job.tool_name>` with `args: <job.args>`.
     - `target: bash`: generate tool `job_<id>` (`type: bash`, `command: "/bin/sh"`, `args: ["-c", <job.command>]`, copying `cwd`, `env`, `timeout_ms`, `max_output_chars`) in `config/tools/migrated-jobs.yaml`, and `workflows/job_<id>.md` invoking `job_<id>`.
     - `target: ts`: generate tool `job_<id>` (`type: ts`, copying `script`/`code`, `runtime`, `env`, `timeout_ms`, `max_output_chars`) in `config/tools/migrated-jobs.yaml`, and `workflows/job_<id>.md` invoking `job_<id>`.
     - Workflow frontmatter gets `name: job_<id>`, `description` from job `name`/`description`, `schedule` copied verbatim (all rules + `enabled`), and `steps: [{ id: run, type: tool, tool: ..., args: ..., terminal: true }]`.
     - If `job.allow_overlap == true`, insert a YAML comment `# Note: allow_overlap was enabled on legacy job; workflow schedules skip overlapping runs.` above `schedule:`.
   - Rewrite `config/schedules.yaml` with `jobs:` removed (retaining `services:` cleanly).
   - Re-running load or `marklet migrate-jobs` once `jobs:` is empty is a no-op.
3. While any unmigrated `config/schedules.yaml` still contains non-empty `jobs:` (e.g., running `marklet check` offline before daemon migration), `marklet check` emits warning `DEPRECATED_SCHEDULED_JOBS`.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `MISSING_WEBHOOK_SECRET` | Error | `webhook` trigger has empty/missing `secret` | `Webhook trigger \`{id}\` must specify a \`secret\`` |
| `INVALID_TRIGGER` | Error | Trigger has unknown `type`, bad `debounce` (`<100ms`), or invalid `events` entry | `Trigger \`{id}\` is invalid: {reason}` |
| `DUPLICATE_TRIGGER_ID` | Error | Two triggers in one workflow share the same `id` (after defaulting omitted ids to `"default"`) | `Duplicate trigger id \`{id}\`` |
| `INVALID_TRIGGER_GLOB` | Error | `file_watch` trigger has empty `paths` or malformed glob pattern | `File watch trigger \`{id}\` has invalid path glob \`{glob}\`: {err}` |
| `MISSING_FORM_SCHEMA` | Error | `type: input` step omits `form_schema` | `Human input step \`{id}\` must declare \`form_schema\`` |
| `INVALID_FORM_SCHEMA` | Error | `type: input` step `form_schema` is invalid JSON Schema | `Human input step \`{id}\` has invalid \`form_schema\`: {err}` |
| `STEP_FIELD_NOT_ALLOWED` | Error | `type: input` uses `foreach`, `item_var`, `concurrency`, `checkpoint_key`, `retry`, or `parallel` | `Field \`{field}\` is not allowed on \`type: input\` steps` |
| `DEPRECATED_SCHEDULED_JOBS` | Warning | `config/schedules.yaml` still contains non-empty `jobs:` | `\`jobs\` in config/schedules.yaml is deprecated; load workspace or run \`marklet migrate-jobs\` to convert jobs into Workflows` |

---

## 6. Runtime & Trace Changes

- `RunStatus` adds `WaitingInput` (`"waiting_input"`).
- `RunEvent` adds `HumanInputRequested { request_id, trace_id, session_id, workspace_id, workflow_name, step_id, form_schema, prompt, expires_at }` and `HumanInputResolved { request_id, trace_id, status }`.
- `RunRecord` adds `origin: RunOrigin` (defaulting legacy DB rows to `{ kind: source }` on read).
- `ToolCallTrace` adds `original_args: Option<Value>` and `edited: bool`.
- Runtime errors: `invalid_trigger_input: ...`, `human_input_timeout: ...`.

---

## 7. API / CLI Changes

- **Daemon Webhooks**: `POST /hooks/{workspace_id}/{workflow}/{trigger_id}` (status `202` / `401` / `404` / `413` / `422`).
- **Approvals**: `POST /api/v1/approvals/{approval_id}/decide` adds optional `edited_args` (`422` on schema validation failure).
- **Human Inputs**:
  - `GET /api/v1/human-inputs` — list pending human input requests.
  - `POST /api/v1/human-inputs/{request_id}/submit` — body `{ "values": { ... } }` (`422` on `form_schema` failure).
- **Removed routes**: delete `/api/v1/workspaces/{id}/scheduled-jobs*` from `crates/marklet-daemon/src/routes.rs`.
- **CLI**:
  - `marklet approve <approval_id> [--reject] [--reason <text>] [--args '<json>']`
  - `marklet input <request_id> --json '<json>'`
  - `marklet migrate-jobs [--workspace <path>]`

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `WorkflowSettingsCard.tsx` | `"Triggers"` list editor + copyable webhook URL | **Advanced** | Inside `AdvancedSection`; shows `http://127.0.0.1:<port>/hooks/<ws>/<wf>/<id>` |
| `WorkflowStepInspector.tsx` (`input`) | `form_schema` editor & prompt editor | **Basic** | Always visible when `type: input` selected |
| `WorkflowStepInspector.tsx` (`input`) | `timeout`, `on_error` (+ shared modifiers `set_state`, `append_context`, `max_visits`, `next`, `terminal`) | **Advanced** | Inside `AdvancedSection` |
| `ApprovalCard.tsx` | `"Edit arguments"` toggle (`SchemaInputForm` for primitive objects, JSON editor fallback) + restart warning notice | **Basic** (card action) | Notice text: `"Restarting the engine aborts runs waiting for input/approval"` |
| `HumanInputCard.tsx` (new in `SessionsPage.tsx` / `RunExecutionView.tsx`) | Dynamic `SchemaInputForm` rendered from `form_schema` + prompt + restart warning | **Basic** | Submits to `/api/v1/human-inputs/{id}/submit` |
| `Sidebar.tsx` | Rename `"Needs approval"` (`L595`) to `"Needs attention"` (`"待处理"`) | **Basic** | Combines pending approvals and pending human input requests |
| `SessionsPage.tsx` | Origin badge (`manual` / `schedule` / `webhook` / `file_watch` / `api`) | **Basic** | Shown in run list row and header |
| `SchedulesPage.tsx` & `ScheduleEditorDialog.tsx` | Remove Scheduled Job cards/form; add `"New scheduled script"` quick-create | **Basic** | Creates tool in `config/tools/scheduled-scripts.yaml` + workflow in `workflows/` |

---

## 9. Migration

- Handled automatically on workspace load (and via `marklet migrate-jobs`) as specified in Section 4.4, preserving backup `config/schedules.yaml.bak` and keeping `services:` intact.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Webhook status codes & mapping | `crates/marklet-daemon/tests/daemon_tests.rs` | Workflow with `webhook` trigger (`secret: "s"`, `input_schema` requiring `q`) | `202` + `origin.kind == "webhook"` on valid hit; `401` bad secret; `404` disabled/missing; `413` >1 MiB; `422` + failed `RunRecord` on bad input |
| File watch debounce | `daemon_tests.rs` | `file_watch` trigger (`debounce: "200ms"`) on temp dir; write file twice inside 50ms | Single run triggered with `{path, event: "modify" \| "create"}` |
| Approval argument editing valid & invalid | `daemon_tests.rs` + `engine_tests.rs` | `require_approval` tool with numeric param; send invalid `edited_args`, then valid `edited_args` | Invalid returns `422` and stays pending; valid executes new args and sets `original_args` + `edited: true` in `ToolCallTrace` |
| Human input step submit, 422 & timeout | `daemon_tests.rs` + `engine_tests.rs` | `type: input` with `form_schema` and `timeout: 200ms`, `on_error: fallback` | Invalid submit returns `422`; valid submit sets output; expired wait routes to `fallback` via `human_input_timeout` |
| Scheduled job auto-migration & idempotency | `daemon_tests.rs` + `engine_tests.rs` | `config/schedules.yaml` with `bash`, `ts`, `tool` jobs + 1 `service` | `config/schedules.yaml.bak` created; `jobs:` cleared; `services:` intact; `workflows/job_*.md` & `config/tools/migrated-jobs.yaml` valid; 2nd load is no-op |
| `DEPRECATED_SCHEDULED_JOBS` warning | `engine_tests.rs` | Static check against workspace whose `config/schedules.yaml` has `jobs:` | `DEPRECATED_SCHEDULED_JOBS` warning emitted |
| UI Needs attention + edit approval + scheduled script | `App.test.tsx` | Mocked SSE pending approval & human input; scheduled script dialog | Sidebar shows `"Needs attention"`; restart notice rendered; `"New scheduled script"` creates workflow + tool |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/workflow.rs`
- `crates/marklet-core/src/config/schedules.rs`
- `crates/marklet-core/src/engine/events.rs`
- `crates/marklet-core/src/engine/approval.rs`
- `crates/marklet-core/src/engine/runner.rs`
- `crates/marklet-core/src/store/turso.rs`
- `crates/marklet-core/tests/engine_tests.rs`
- `crates/marklet-daemon/src/lib.rs`, `crates/marklet-daemon/src/routes.rs`
- `crates/marklet-daemon/tests/daemon_tests.rs`
- `crates/marklet-cli/src/main.rs`
- `src/store/types.ts`, `src/store/appStore.ts`
- `src/lib/workflowSerializer.ts`, `src/lib/i18n.ts`
- `src/components/ApprovalCard.tsx`, `src/components/Sidebar.tsx`, `src/components/ScheduleEditorDialog.tsx`
- `src/components/workflow-builder/WorkflowSettingsCard.tsx`, `WorkflowStepInspector.tsx`, `helpers.ts`
- `src/pages/SchedulesPage.tsx`, `src/pages/SessionsPage.tsx`
- `App.test.tsx`

---

## 12. Out of Scope

- Persisting pending **Approval Gates** or **Human Input Steps** across daemon restarts (explicitly deferred).
- Built-in reverse proxy / public tunneling for webhooks.

---

## 13. Implementer's Choice

- Generalizing `ApprovalBroker` vs introducing a sibling `HumanInputBroker` inside `crates/marklet-core/src/engine/approval.rs`.
- File-watcher crate choice (e.g., `notify` with debouncing) in `crates/marklet-daemon`.
