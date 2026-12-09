# Phase 11: Unattended Operations

## 1. Goal & Linked ADRs

Make Marklet dependable for overnight and unattended operation on the operator's own machine — where laptops sleep, the daemon restarts, network profiles change, broken automatic **Workflows** would otherwise burn tokens, and paused **Approval Gates** / **Human Input Steps** must survive hours or days until the operator returns and triages them from **Overview**.

- Prerequisites: Phase 10, [ADR-0014](../adr/0014-network-gated-schedules.md) (already implemented)
- Linked ADRs / Docs:
  - [ADR-0014](../adr/0014-network-gated-schedules.md) (Network-Gated Scheduled Workflows & Global Network Profiles — Decision 4 amended by ADR-0017)
  - [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) (Run Recovery via Run Journal Replay)
  - [ADR-0016](../adr/0016-auto-run-suspension.md) (Auto-run Suspension After Repeated Failures)
  - [ADR-0017](../adr/0017-wall-clock-schedule-catch-up.md) (Wall-Clock Schedule Catch-Up)
  - [CONTEXT.md](../../CONTEXT.md) (Canonical glossary)
  - [DESIGN.md §8](../../DESIGN.md#8-planned-unattended-operations-ux) (Planned: Unattended Operations UX)

### Feature Milestones (M1–M4)

Phase 11 is structured as **four sequential, independently committable milestones**. Each milestone must pass `make check` and `make test` (both `make test-rust` and `make test-ui`) before committing.

| Milestone | Scope | Linked ADR / Doc | Dependencies |
| --- | --- | --- | --- |
| **M1: Wall-Clock Schedule Catch-Up** | Persisted wall-clock last-fire per **Schedule Rule** (`schedule_rule_state`), clean first-run seeding, overdue `every` catch-up, opt-in `schedule.catch_up: true` for cron, window & network gate composition, catch-up run tagging (`origin.catch_up` / `runs.is_catch_up`), full-stack schema parity (`ScheduleEditor`, serializer, TS/Rust types) | [ADR-0017](../adr/0017-wall-clock-schedule-catch-up.md), [ADR-0014](../adr/0014-network-gated-schedules.md) | Phase 10 |
| **M2: Auto-Run Suspension & Streak Notifications** | Machine-local failure streak & **Auto-run Suspension** (`workflow_autorun_state`, fixed threshold `3`), skipped trigger log (`trigger_skip_events`), suspended handling for `schedule` / `webhook` (`409 Conflict`) / `file_watch`, resume endpoint + manual-run lifting, streak-aware desktop notification planning | [ADR-0016](../adr/0016-auto-run-suspension.md) | M1 (shares `schedule_rule_state` reset on resume) |
| **M3: Run Recovery, Waiting Windows & Executor Lease** | 24h default / 7d max wait windows, per-tool `approval_timeout` (full-stack parity), `type: input` timeout up to 7d, approval expiry notification path, active-execution-time accounting, `run_journal` + `human_inputs` tables & deterministic call-position keys, executor lease replacing `recover_orphaned_runs`, `cli-direct` non-resumable + Ctrl-C `Cancelled`, replay/divergence/`interrupted_side_effect_unknown`, `queued` FIFO re-enqueue, permanent `recovery_events` on **Run** | [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) | M2 (recovery failures feed auto-run failure streak) |
| **M4: Unattended Operations UX** | Overview triage queue (`Needs me` `Accordion`, `Problem workflows`, `Since last visit` + `last_overview_visit_at`, `Quality`, collapsed `Healthy auto-runs`, collapsed `Usage & cost`), Runs `Since last visit` / `Catch-ups` filters, Tray & Sidebar attention hierarchy, Run detail (deadline countdown, localized `Expired`, restart notice removed, definition-changed inline notice, recovery marker, new failure explanations & `AlertDialog`), Workflows list `Suspended` badge + `Resume`, motion & keyboard paths, merge `DESIGN.md §8` into `§§4, 5, 7` | [DESIGN.md §8](../../DESIGN.md#8-planned-unattended-operations-ux) | M1, M2, M3 |

---

## 2. Current Behavior

1. **In-Memory Monotonic Scheduler Clocks (`crates/marklet-daemon/src/triggers_and_scheduler.rs`)**:
   - `start_scheduler` stores `last_interval_fire: HashMap<(String, String), Instant>` and `last_cron_minute: HashMap<(String, String), i64>` solely in memory, keyed per workflow (`(ws_id, "wf:<name>")`) rather than per **Schedule Rule**.
   - On daemon restart, `peek_multi_rule_schedule_due` seeds `last_interval_fire` with `Instant::now()` and waits a full interval; macOS `Instant` pauses during system sleep, stretching intervals across overnight lid closure.
   - `cron` schedules have no opt-in catch-up (`WorkflowScheduleSpec` in `crates/marklet-core/src/config/schedule.rs` has no `catch_up` field), and scheduled **Runs** carry no catch-up flag.
2. **Unbounded Auto-Run Failures & Per-Run Failure Spam (`crates/marklet-daemon/src/triggers_and_scheduler.rs`, `src/lib/systemNotifications.ts`)**:
   - Failing automatic **Workflows** (`schedule`, `webhook`, `file_watch`) keep firing indefinitely until a **Token Budget** trips or an operator manually edits `schedule.enabled: false` in the Git-tracked Markdown file.
   - `shouldNotifyFailedRun` in `src/lib/systemNotifications.ts` fires an OS notification for every top-level non-`debug`/non-`eval` `failed` **Run** with no per-**Workflow** streak collapsing.
3. **5-Minute Waits, Wall-Clock Timeouts & Orphan Wipe on Restart**:
   - `approval_timeout_ms: 300_000` (5 minutes) is hard-coded in 4 locations: `crates/marklet-daemon/src/types.rs` (`DaemonConfig::default`), `crates/marklet-cli/src/commands.rs`, `crates/marklet-cli/src/run_cmd.rs`, and `ext/marklet-native/src/lib.rs`. `ToolConfig` (`crates/marklet-core/src/config/tools.rs`) has no `approval_timeout` override.
   - `type: input` steps fall back to `params.approval_timeout_ms` when `timeout` is omitted, and `parse_step_timeout` (`crates/marklet-core/src/config/workflow/types.rs`) caps all steps at `24h` without `<N>d` day suffix support.
   - Workflow-level `timeout` (`crates/marklet-core/src/engine/runner/orchestrator.rs`) and non-input step `timeout` (`input_and_retry.rs`) spawn raw wall-clock `tokio::time::sleep` watchdogs that continue counting during human waits.
   - `HumanInputBroker` (`crates/marklet-core/src/engine/approval.rs`) keeps pending input requests only in memory. On daemon startup, `DaemonState::initialize` (`crates/marklet-daemon/src/workspace_runtime.rs`) calls `store.recover_orphaned_runs()`, which fails every `queued`, `running`, `waiting_approval`, and `waiting_input` **Run** (including live `cli-direct` runs sharing `<marklet_home>/state.db`) and expires pending approvals with `decided_by = 'system:restart'`.
   - `ApprovalCard.tsx` and `HumanInputCard.tsx` display `"Restarting the engine aborts runs waiting for input/approval"`, and `ApprovalCard.statusBadgeLabel()` falls through to the raw English string `"expired"`.
   - Approval expiry sets `run.status = Rejected`, so `shouldNotifyFailedRun` sends no expiry notification.
4. **Overview, Tray, Sidebar & Workflows Triage Surfaces (`src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewLiveSections.tsx`, `src/components/Sidebar.tsx`, `src/lib/trayMenu.ts`, `src/pages/workflows/WorkflowDirectoryView.tsx`)**:
   - **Overview** renders `Needs me` (flat `"Review"`/`"Respond"` rows that jump to Run detail), `Quality`, `Auto-run health` (mixing failures, schedules, and trigger runs), and collapsed `Usage & cost`; it has no `Problem workflows`, `Since last visit`, or collapsed `Healthy auto-runs` sections, and no `last_overview_visit_at` preference.
   - **Sidebar** `Overview` badge displays `getUnresolvedFeedbackCount()` instead of the problem **Workflows** count; **Tray** title priority lacks `N problems`.

---

## 3. Target Syntax

### 3.1 Workflow Frontmatter: `schedule.catch_up` (Milestone 1)

Optional boolean on detailed `schedule:` objects (default `false`):

```yaml
---
name: morning_digest
title: Morning Digest
schedule:
  cron: "0 9 * * 1-5"
  catch_up: true
  network: office
---
```

Multi-rule form:

```yaml
schedule:
  enabled: true
  catch_up: true
  network: ["office", "lab"]
  rules:
    - days: ["mon-fri"]
      window: "08:00-18:00"
      cron: "0 9 * * *"
    - every: "every 2h"
```

Shorthand string form (`schedule: "0 9 * * *"`) implies `catch_up: false`.

### 3.2 Tool Config: `approval_timeout` (Milestone 3)

Optional duration string on `ToolConfig` entries in `config/tools.yaml` or `config/tools/*.yaml` (supports `<N>ms`, `<N>s`, `<N>m`, `<N>h`, `<N>d`; range `1s..=7d`; default `24h`):

```yaml
tools:
  - name: crm.issue_refund
    type: http
    connection: crm
    method: POST
    url: /refunds
    require_approval: true
    approval_timeout: 48h
```

### 3.3 Human Input Step `timeout` (Milestone 3)

`type: input` steps accept `<N>d` up to `7d` (range `100ms..=7d`; default `24h` when omitted). All other step types remain capped at `24h`:

```yaml
steps:
  - id: confirm_refund_note
    title: Confirm refund note
    type: input
    timeout: 3d
    on_error: fallback_timeout
    form_schema:
      type: object
      properties:
        note: { type: string }
      required: [note]
```

### 3.4 Extended `RunOrigin` JSON Payload (Milestone 1)

```json
{
  "kind": "schedule",
  "trigger_id": null,
  "catch_up": true
}
```

When `catch_up` is `false`, the field is omitted from JSON (`#[serde(default, skip_serializing_if = "is_false")]`).

---

## 4. Semantics

### 4.1 Milestone 1 — Wall-Clock Schedule Catch-Up (ADR-0017)

1. **Persisted Last-Fire per Schedule Rule**:
   - Every **Schedule Rule**'s last fire timestamp is persisted in `<marklet_home>/state.db` in table `schedule_rule_state`, keyed by `(workspace_id, workflow_name, rule_key)` where:
     - `rule_key = format!("r{rule_index}:every:{secs}s")` for `ScheduleKind::IntervalSecs(secs)`
     - `rule_key = format!("r{rule_index}:cron:{expr}")` for `ScheduleKind::Cron(expr)` (trimmed single-space normalized expression)
   - Timestamps are stored as absolute UTC RFC 3339 strings (`last_fire_at`), converted to local machine time (`DateTime<Local>`) for cron and rule-window evaluation.
   - Stale `rule_key` rows for a workflow (left over after editing or removing rules) are deleted when the workflow is saved or deleted, and ignored on tick.
2. **First-Run Seeding (No Persisted Last-Fire Yet)**:
   - When the scheduler observes an enabled **Schedule Rule** with no row in `schedule_rule_state`:
     - **Interval (`every`) rule**: insert `last_fire_at = now_utc` and do **not** fire on this tick. A brand-new rule therefore waits one full interval before its first fire and never produces a spurious catch-up.
     - **Cron (`cron`) rule**: if `cron_matches(expr, &now_local)` is `true` for the exact current minute, fire normally (`catch_up = false`) and persist `last_fire_at = now_utc`; otherwise seed `last_fire_at = now_utc` without firing.
   - **Toggling or Re-Enabling a Paused Schedule**: when `schedule.enabled` transitions `false` → `true` (via `POST /api/v1/workspaces/{id}/workflows/{name}/schedule/toggle` or saving Markdown with `enabled: true` after previously being disabled), delete existing `schedule_rule_state` rows for `(workspace_id, workflow_name)` so the next tick seeds cleanly from `now` instead of firing stale catch-ups from the paused period.
   - **Clock Rollback Guard**: if `now_utc < last_fire_utc` (NTP/manual clock jump backward), update `last_fire_at = now_utc` and do not fire.
3. **Evaluation & Catch-Up Semantics**:
   - On each 5s scheduler tick at `now_local = Local::now()` (`now_utc = now_local.with_timezone(&Utc)`):
     1. Skip if `!sched.enabled` or workflow fails static validation (`DiagnosticSeverity::Error`).
     2. Skip if **Auto-run Suspension** is active (Milestone 2).
     3. Evaluate `evaluate_schedule_at(sched, &now_local)` (first matching **Schedule Rule** wins — respects `days` and half-open `[start, end)` `window`). If no rule matches (`in_silent_window == true`), do **not** fire and do **not** modify `schedule_rule_state` (ADR-0017 Decision 4).
     4. Load `last_fire_at` for `(workspace_id, workflow_name, rule_key)` (seeding per rule 2 if missing).
     5. Determine `(is_due, is_catch_up)`:
        - **`ScheduleKind::IntervalSecs(secs)`**:
          - `elapsed_secs = (now_utc - last_fire_utc).num_seconds()`.
          - Due if `elapsed_secs >= secs as i64`.
          - Catch-up tag: `is_catch_up = elapsed_secs >= (secs as i64).saturating_add((secs as i64).min(15))` (immune to normal 5s scheduler tick jitter, while tagging sleep/restart/network-wait overdue fires accurately; e.g., ≥10s for `every 5s`, ≥75s for `every 1m`, ≥3615s for `every 1h`).
          - Fires **once** regardless of how many intervals elapsed; persists `last_fire_at = now_utc` so the next cadence anchors from this fire.
        - **`ScheduleKind::Cron(expr)`**:
          - `now_min = now_local.timestamp().div_euclid(60)`, `last_min = last_fire_local.timestamp().div_euclid(60)`.
          - If `now_min <= last_min`: not due.
          - If `cron_matches(expr, &now_local)`: due with `is_catch_up = false` (on-time match).
          - Else if `sched.catch_up == true`: scan strictly missed minutes `m` in `max(last_min + 1, now_min - 20_160)..now_min` (bounded to 14 days / 20,160 minutes) in local time. If at least one minute `m` satisfies `cron_matches(expr, &dt_m)` AND `evaluate_schedule_at(sched, &dt_m).rule_index == Some(active_rule_idx)`, then due with `is_catch_up = true`. Fires **once** regardless of how many slots were missed; persists `last_fire_at = now_utc`.
          - Else (`sched.catch_up == false`): not due (preserves ADR-0014 default cron skip).
4. **Network Gate Composition (ADR-0017 Decision 5)**:
   - Evaluated after rule-window match and before committing `last_fire_at`.
   - When `!sched.network.is_empty()` and `net_status != Some(ScheduleNetworkStatus::Matched)`:
     - For `IntervalSecs` rules OR `Cron` rules with `sched.catch_up == true`: leave `schedule_rule_state.last_fire_at` **unchanged**, so joining the required network while still inside a matching rule window immediately triggers a single catch-up **Run**.
     - For `Cron` rules with `sched.catch_up == false`: if the current minute matched (`is_due && !is_catch_up`), persist `last_fire_at = now_utc` so that minute is skipped cleanly without firing later.
5. **Inflight & Token Budget Gates**:
   - Checked after network gate match. If `has_inflight_run` is true or **Token Budget** is exceeded, persist `last_fire_at = now_utc` (preventing tight 5s re-check loops on budget skip; `scheduler_last_skip` continues recording the budget skip reason as today).
6. **Catch-Up Run Tagging**:
   - Scheduled runs spawned from a catch-up fire set `RunOrigin { kind: "schedule".into(), trigger_id: None, catch_up: true }` and persist `runs.is_catch_up = 1`.
   - `list_schedules` reads `schedule_rule_state` as the authoritative `last_fire_at` source (falling back to latest run timestamp if unseeded) so `upcoming_runs` and `last_run_at` survive daemon restarts.

---

### 4.2 Milestone 2 — Auto-Run Suspension & Streak-Aware Notifications (ADR-0016)

1. **Scope & Fixed Threshold**:
   - Constant `pub const AUTO_RUN_SUSPENSION_THRESHOLD: u32 = 3;` in `marklet-core` — fixed and non-configurable in v1.
   - Applies exclusively to top-level **Runs** (`parent_trace_id IS NULL`) whose `origin.kind` is one of `"schedule"`, `"webhook"`, or `"file_watch"`.
   - `debug`, `eval`, `workflow_call`, `api`, and `manual` **Runs** never increment the failure streak.
2. **Failure Streak State Transitions**:
   - Persisted in machine-local `<marklet_home>/state.db` table `workflow_autorun_state` (never written to `schedule.enabled` or any Git-tracked workspace file).
   - Evaluated atomically whenever a non-sandbox (`!in_sandbox`, excluding Test Case and `eval` sandboxes) top-level **Run** reaches a terminal status — centrally inside `execute_workflow_run_with_ticket` (`crates/marklet-core/src/engine/runner/orchestrator.rs`), inside `record_trigger_failure` (`crates/marklet-daemon/src/triggers_and_scheduler.rs`), and inside Milestone 3 **Run Recovery** failure paths (`replay_diverged` / `interrupted_side_effect_unknown`); `cancel_run` (`state_runs_and_services.rs`) passes `autorun_streak: None` since `Cancelled` never mutates streak:
     - **Automatic Run → `Failed`**:
       - Increment `consecutive_failures += 1`; record `last_failure_trace_id`, `last_failure_error`, `last_failure_at`.
       - If `consecutive_failures >= 3` and `!suspended`: set `suspended = true`, `suspended_at = now_utc`, `newly_suspended = true`.
       - Return `AutorunStreakTransition { consecutive_failures, suspended, newly_suspended }` and attach it to `RunEvent::RunFinished`. Emit `RunEvent::AutorunStateChanged`.
     - **Automatic Run → `Completed`**:
       - Reset `consecutive_failures = 0` and clear `last_failure_*` (if state was non-zero, emit `RunEvent::AutorunStateChanged`).
     - **Automatic Run → `Rejected` (including Approval Gate expiry) or `Cancelled`**:
       - **No change** to `consecutive_failures` or `suspended` (ADR-0016 Decision 2).
     - **Manual Run (`origin.kind == "manual"`) → `Completed`**:
       - Reset `consecutive_failures = 0`, set `suspended = false`, `suspended_at = NULL`, clear `last_failure_*`.
       - Clear `schedule_rule_state` for `(workspace_id, workflow_name)` so the next tick seeds cleanly without firing stale catch-ups.
       - Emit `RunEvent::AutorunStateChanged`.
     - **`debug` and `eval` Runs**: never lift **Auto-run Suspension** and never modify `workflow_autorun_state`.
3. **Behavior While Under Auto-Run Suspension**:
   - **`schedule`**: `run_scheduler_tick` skips the workflow immediately (no **Run** created, no `trigger_skip_events` row written on every 5s tick, `schedule_rule_state` untouched).
   - **`webhook`**: In `dispatch_webhook_trigger`, **after** resolving the workflow/trigger and authenticating the webhook secret (preserving `404` for unknown triggers and `401 Unauthorized` for bad secrets so unauthenticated callers cannot probe suspension state):
     - Check `store.is_autorun_suspended(workspace_id, &workflow.name)`.
     - If suspended: insert a row in `trigger_skip_events` (`origin_kind = "webhook"`, `trigger_id`, `reason = "autorun_suspended"`, `detail = Some("Auto-run suspended after repeated failures")`) and return **HTTP `409 Conflict`** with JSON:
       ```json
       {
         "error": "autorun_suspended: Auto-run is suspended for workflow `<name>` after 3 consecutive failures. Resume it in Marklet before retrying.",
         "code": "autorun_suspended"
       }
       ```
     - Do not create a failed **Run** and do not increment the streak.
   - **`file_watch`**: In `dispatch_file_watch_trigger`, after locating the enabled trigger and before input rendering / `start_run`:
     - Check `store.is_autorun_suspended(&evt.workspace_id, &workflow.name)`.
     - If suspended: insert a row in `trigger_skip_events` (`origin_kind = "file_watch"`, `trigger_id`, `reason = "autorun_suspended"`, `detail = Some(evt.effective_path)`) and return without starting a **Run**.
4. **Lifting Auto-Run Suspension**:
   - Lifted **only** by:
     1. Calling `POST /api/v1/workspaces/{id}/workflows/{name}/autorun/resume` (from Overview `Resume auto-run` or Workflows list `Resume`), OR
     2. Completing a manual **Run** (`origin.kind == "manual"`, status `Completed`) of that **Workflow**.
   - Both paths reset `consecutive_failures = 0`, clear `suspended` / `suspended_at` / `last_failure_*`, reset `schedule_rule_state` for that workflow (clean re-seed), and emit `RunEvent::AutorunStateChanged`.
   - Toggling `schedule.enabled` in the Workflow file does **not** lift **Auto-run Suspension**; resuming does **not** edit the Workflow file.
5. **Streak-Aware System Notification Planning (`src/lib/systemNotifications.ts`)**:
   - `planFailureNotification(run, prefs, workflows, streakTransition?)`:
     - Non-automatic **Runs** (`streakTransition == null`): unchanged — notifies once per top-level non-`debug`/non-`eval` `failed` **Run**.
     - Automatic **Runs** with `streakTransition`:
       - `newly_suspended === true` (3rd consecutive failure): **notify once** with Suspended copy:
         - `id`: `suspend:${run.workspace_id}:${run.workflow_name}`
         - `title`: `L(\`Auto-run suspended: \${wfLabel}\`, \`已挂起 \${wfLabel} 的自动运行\`)`
         - `body`: error preview prefixed with `L("3 consecutive failures", "连续失败 3 次")`
       - `consecutive_failures === 1 && !suspended`: **notify once** with standard failure copy (`Marklet Run Failed` / `Marklet 任务运行失败`).
       - `consecutive_failures === 2` (or already suspended with `!newly_suspended`): **silent** — returns `null`.

---

### 4.3 Milestone 3 — Run Recovery via Run Journal Replay, Waiting Windows & Executor Lease (ADR-0015)

#### 4.3.1 Waiting Windows & Approval Expiry Notification

1. **Default & Maximum Windows**:
   - `DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 86_400_000` (24 hours) replaces `300_000` in `DaemonConfig::default()`, `marklet serve`, `marklet run` (`cli-direct`), and `ext/marklet-native`.
   - `MAX_WAIT_TIMEOUT_MS: u64 = 604_800_000` (7 days).
2. **Per-Tool `approval_timeout`**:
   - Parsed by `parse_approval_timeout(raw)` supporting `ms`, `s`, `m`, `h`, `d` in `[1_000ms, 604_800_000ms]` (`1s..=7d`).
   - Resolved onto `UnifiedToolInfo.approval_timeout_ms: Option<u64>`.
   - Effective approval deadline duration at runtime (`tool_and_subworkflow.rs` and `llm_tools.rs`): `tool_info.and_then(|t| t.approval_timeout_ms).unwrap_or(params.approval_timeout_ms)`.
   - Expiry semantics unchanged: approval becomes `ApprovalStatus::Expired` (`decided_by: "system:timeout"`), **Run** ends as `RunStatus::Rejected`, never caught by `retry` or `on_error`.
3. **Human Input Step `timeout`**:
   - Parsed by `parse_input_step_timeout(raw)` supporting `ms`, `s`, `m`, `h`, `d` in `[100ms, 604_800_000ms]` (`100ms..=7d`).
   - When omitted, defaults to `params.approval_timeout_ms` (`24h`).
   - Non-input steps (`tool`, `llm`, `workflow`) continue using `parse_step_timeout` (`100ms..=24h`).
   - Timeout semantics unchanged: step fails with `human_input_timeout: ...`, routable via `on_error`.
4. **Separate Approval Expiry Notification Path (`src/lib/systemNotifications.ts`)**:
   - New planner `planApprovalExpiredNotification(approval, prefs, workflows)`:
     - Fires when `RunEvent::ApprovalResolved` arrives with `approval.status === "expired"` and `approval.decided_by === "system:timeout"` (never for `"system:cancelled"`).
     - Gated on `prefs.mode !== "muted" && prefs.onApproval`.
     - Dismisses any open `trace:${approval.trace_id}` pending-approval notification and posts:
       - `id`: `apr-expired:${approval.approval_id}`
       - `title`: `L("Marklet Approval Expired", "Marklet 审批已过期")`
       - `body`: `L(\`\${wfLabel} · \${approval.tool_name} expired before a decision was made\`, \`\${wfLabel} · \${approval.tool_name} 等待超时，运行已结束\`)`

#### 4.3.2 Active-Execution-Time Accounting

1. **Absolute Wall-Clock Pause Deadlines**:
   - `approvals.expires_at` and `human_inputs.expires_at` are absolute UTC RFC 3339 timestamps computed when the pause is first created. They continue elapsing while the daemon is stopped.
   - During **Run Recovery**, when replay reaches a pending approval or human input whose `expires_at <= Utc::now()`, it resolves immediately (approval `expired` → **Run** `Rejected`; input `expired` → step `human_input_timeout` / `on_error`) without re-arming.
2. **Active-Execution-Time Only for Workflow & Non-Input Step Timeouts**:
   - Introduce `PausableActiveTimer` in `crates/marklet-core/src/engine/runner/`: tracks `accumulated_ms: AtomicU64`, `active_since: Mutex<Option<Instant>>`, and a `tokio::sync::Notify` wake handle.
   - Watchdog tasks sleep only while unpaused for `limit_ms.saturating_sub(timer.elapsed_ms())`.
   - Entering `WaitingApproval` or `WaitingInput` pauses both the active step attempt timer (e.g. an **LLM Step** paused mid-tool-loop) and the workflow-level timer; exiting the pause resumes them.
   - `runs.active_exec_ms` is updated in SQLite whenever a journal entry completes, a step finishes, or a pause begins. On **Run Recovery**, the workflow timer initializes with `accumulated_ms = run.active_exec_ms` and stays paused while replaying journaled calls, resuming only when live execution starts at the frontier.
   - Each `run_journal` row records `active_ms` for that call; on recovering an interrupted step attempt (e.g. mid-LLM-tool-loop), the attempt's `step_timer` initializes with the sum of `active_ms` across journaled entries in that attempt.

#### 4.3.3 Run Journal & Deterministic Call-Position Keys

1. **What Is Journaled**:
   - Every non-deterministic call inside an unfinished **Run** (all **Run Origins** except Test Case sandbox runs and `eval` runs) is persisted in `run_journal` with its **full raw (unredacted)** result:
     - `run_meta` (`__run_meta__`): initial `run_timezone`, `run_now`, and initial `conversation` turns snapshot so `{{run.now}}`, `{{run.timezone}}`, and `{{conversation}}` replay deterministically.
     - `llm_turn`: full model response (`content`, `reasoning_text`, `tool_calls`, `token_usage`).
     - `tool_call`: full `ToolDetailedResult` (`outcome`, `sources`, `sql_trace`, `duration_ms`) — covers `bash`, `http`, `sql`, `ts` (Sandbox & Host), MCP tools, **Connection Tools**, KV, **Knowledge Base**, and **Built-in Tools** (including `builtin.now`).
     - `subworkflow`: `child_trace_id` (written at `'started'`), plus final child `RunRecord` summary (`status`, `final_output`, `error`, `total_tokens`, `workflow_name`) at `'completed'`.
     - `approval`: resolved `ApprovalDecision` (`approved`, `reason`, `decided_by`, `edited_args`, `approval_id`).
     - `human_input`: resolved `HumanInputOutcome` (`Submitted(Value)` / `TimedOut`, `request_id`).
   - **Never readable by Workflows and never exposed in the UI or public APIs.**
2. **Deterministic `position_key` Grammar**:
   - Addressed strictly by structural call position, never by wall-clock sequence, ensuring deterministic replay for **Fan-out** (`concurrency > 1`), **Parallel Groups**, loops, retries, LLM tool loops, and nested **Sub-workflow Calls**:
     - Run metadata: `__run_meta__`
     - Step prefix: `[pg:<group_name>/]s:<step_id>#v<visit_num>[/i:<item_idx>]/a:<attempt>`
       - `pg:<group_name>/` present iff `step.parallel` is non-empty
       - `visit_num`: 1-based visit counter from `ctx.step_visits[step_id]`
       - `/i:<item_idx>`: 0-based original **Fan-out** list index (present iff `step.foreach.is_some()`)
       - `/a:<attempt>`: 1-based retry attempt (`1..=max_attempts`; `a:1` for `type: input`)
     - Leaf suffixes appended with `/`:
       - Tool step approval gate: `approval`
       - Tool step execution: `tool`
       - Human Input Step: `input`
       - Workflow Step (**Sub-workflow Call**): `subworkflow`
       - LLM Step turn `r` (0-based round): `llm:r<r>`
       - LLM Step tool call `k` within turn `r` (0-based index in the model's `tool_calls` array):
         - Approval gate: `llm:r<r>/tc:<k>/approval`
         - Tool execution: `llm:r<r>/tc:<k>/tool`
         - LLM `workflows:` Sub-workflow Call: `llm:r<r>/tc:<k>/subworkflow`
   - Child **Runs** have their own `trace_id`, so their journal rows are scoped by `(child_trace_id, position_key)` using the identical grammar.
3. **Two-Phase Write for Crash Safety**:
   - Immediately **before** executing a live call (LLM turn, tool call, or sub-workflow spawn), insert `run_journal` row with `status = 'started'`, `tool_name`, `side_effect = 1` iff `registry.is_side_effect_tool_call(tool_name, &effective_args)` is true, and `child_trace_id` (for sub-workflow spawn).
   - Immediately **after** the call completes, update the row to `status = 'completed'`, writing full unredacted `payload_json` and `active_ms`.
4. **Journal Cleanup**:
   - When a **root Run** (`parent_trace_id IS NULL`) transitions to any terminal status (`Completed`, `Failed`, `Rejected`, `Cancelled`), delete all `run_journal` rows for the root `trace_id` and all descendant child `trace_id`s in a single transaction.
   - `prune_history` in `crates/marklet-core/src/store/turso/retention.rs` also deletes any orphaned `run_journal` / `human_inputs` rows for pruned runs.

#### 4.3.4 Executor Lease & Replacing `recover_orphaned_runs`

1. **Executor Identity & Lease Columns (`runs`)**:
   - Every daemon process generates a unique `executor_id = format!("daemon:{}", uuid::Uuid::new_v4().simple())` at initialization.
   - `cli-direct` (`crates/marklet-cli/src/run_cmd.rs`) generates `executor_id = format!("cli-direct:{}:{}", std::process::id(), &uuid::Uuid::new_v4().simple().to_string()[..8])`.
   - Timing constants (overridable via `DaemonConfig` / test env `MARKLET_LEASE_TTL_MS` for fast tests):
     - Renew interval: **10 seconds** (`LEASE_RENEW_INTERVAL_MS = 10_000`)
     - Lease expiry TTL: **30 seconds** (`LEASE_TTL_MS = 30_000`)
   - **Daemon Lease Renewer**: one background task runs every 10s executing a single SQL `UPDATE runs SET lease_expires_at = ?1 WHERE executor_id = ?2 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')`.
   - **Graceful Shutdown Release**: `DaemonState::shutdown` sets `lease_expires_at = now_utc` for all unfinished runs owned by its own `executor_id`, so a cleanly restarted daemon adopts them immediately on startup without waiting 30s.
   - **`cli-direct` Lease & Ctrl-C Handling**: `run_offline_direct` spawns a 10s lease-renew task for its run and installs a `tokio::signal::ctrl_c()` cancellation listener wired to `cancel_token`, ensuring Ctrl-C cleanly marks the **Run** `Cancelled` (`"Cancelled by user"`), expires pending waits with `system:cancelled`, and deletes the journal.
2. **Lease-Based Adoption Replacing `recover_orphaned_runs`**:
   - Remove the call to `store.recover_orphaned_runs()` in `DaemonState::initialize`.
   - After workspace runtimes initialize, run `state.adopt_expired_runs().await` immediately AND periodically every 5s in a background lease-adoption sweep (runs even when `MARKLET_DISABLE_SCHEDULER=1`).
   - Adoption order (top-level runs only; child runs are adopted alongside their root):
     1. **Expired `cli-direct` Runs** (`executor_id LIKE 'cli-direct:%'` OR `source = 'cli-direct'`): never recovered; atomically claim and mark `Failed` with `cli_direct_interrupted: Offline CLI run stopped before completing and cannot be recovered by the daemon`, mark unfinished steps `Failed`, resolve pending approvals/human_inputs as `expired` (`decided_by: "system:interrupted"`), delete any journal rows, and emit `RunEvent::RunFinished`.
     2. **Expired `eval` Runs**: mark `Failed` (`eval_interrupted: Eval run interrupted before completing`) and clean up without replay.
     3. **Expired Daemon `running`, `waiting_approval`, `waiting_input` Runs**: atomically claim root + unfinished descendants (`UPDATE runs SET executor_id = ?new, lease_expires_at = ?exp WHERE trace_id = ?id AND (lease_expires_at IS NULL OR lease_expires_at <= ?now) AND status IN (...)`; require `rows_affected == 1`) and spawn **Run Recovery** replay.
     4. **Expired Daemon `queued` Runs**: ordered by `started_at ASC, rowid ASC` (preserving original FIFO order), atomically claim and re-enqueue onto `ConversationCoordinator` after step 3's active conversation holders have claimed their slots.

#### 4.3.5 Replay Mechanics, Definition Hash, Divergence & Recovery Events

1. **Definition Content Hash**:
   - At run start, compute `definition_hash` = lowercase SHA-256 hex over sorted `(rel_path, raw_bytes)` of:
     - Root workflow `.md` file
     - All reachable sub-workflow `.md` files in `workflows/`
     - All `prompts/*.md` files
     - `config/tools.yaml` and `config/tools/*.yaml`
     - `config/connections.yaml` and `config/connections/*.yaml`
   - Store in `runs.definition_hash`.
   - When serving `GET /api/v1/runs/{trace_id}` (for active/paused runs) or `GET /api/v1/approvals` / `GET /api/v1/human-inputs`, recompute the current hash (cached per workspace fingerprint) and expose `definition_changed: bool` on `RunDetail`, `ApprovalRequestRecord`, and `HumanInputRequestRecord`.
2. **Pre-Replay & Mid-Replay Safety Checks**:
   - **In-flight side-effect check**: Before issuing any replay step, inspect `run_journal` for the root `trace_id` and all descendant `trace_id`s. If any row has `status == 'started'` and `side_effect == 1`:
     - Do **not** replay or execute any tool.
     - Fail the **Run** immediately with `interrupted_side_effect_unknown: <tool_name> was running when the engine stopped (at <position_key>)`.
     - Delete journal, resolve unfinished steps as `Failed`, feed Milestone 2 failure streak, and emit `RunEvent::RunFinished`.
   - **Journal Lookup & Divergence Detection**:
     - Replay re-executes the **Workflow** from step 0 against current workspace files, rebuilding **Workflow State**, **Evidence Log**, **Checkpoints**, and **Token Budget** counters organically (without duplicating already-completed `run_steps` rows: replay matches completed steps by `(trace_id, step_index, step_id)` and skips re-inserting them, while replacing an interrupted `running`/`waiting_*` step row in place).
     - At every call position `pos`:
       - **Hit (`status == 'completed'`)**: verify `entry.kind == expected_kind` (and `entry.tool_name == expected_tool_name` for tools). On mismatch → abort immediately (zero live calls!) with `replay_diverged: Workflow diverged at <step_id> (<pos>): expected <expected_kind>, found <entry.kind>`. On match → return the recorded unredacted result without calling external providers/tools or emitting duplicate `StepStreamDelta`.
       - **In-flight non-side-effect (`status == 'started'`, `side_effect == 0`)**:
         - For `kind == 'subworkflow'` with `child_trace_id = Some(cid)`: recursively recover `cid` (attaching to the existing child **Run** rather than creating a duplicate child **Run**!).
         - For `llm_turn` or read-only `tool_call`: treat as at the frontier and re-issue live!
       - **Miss (no entry at `pos`)**:
         - Check whether `pos` is strictly **before the journaled frontier** for its scope:
           1. Outside concurrent siblings (**Parallel Group** / **Fan-out**), a strictly later `step_index` already has completed journal entries; OR
           2. Within the same `(step_id, visit_num, item_idx, attempt)`, a later round or tool-call index already has a completed entry; OR
           3. An unconsumed `pending` row in `approvals` / `human_inputs` for this `trace_id` — **excluding** rows already matched/re-armed during this recovery AND **excluding** concurrent siblings of `pos` (different `step_id` in the same `pg:<group>/`, or different `/i:<item_idx>` in the same `s:<step_id>#v<visit_num>`) — belongs to an earlier sequential step than `pos` (or remains unconsumed when replay reaches step/run completion).
         - If before the frontier → abort immediately with `replay_diverged: Workflow diverged at <step_id> (<pos>): missing journal entry before recorded frontier`.
         - If at/past the frontier → transition to live execution, resume active-execution timers, and record the **Recovery Event** (below).
     - **Approval Gate Re-Arming (`.../approval`)**:
       - If a `pending` row exists in `approvals` for `(trace_id, pos)`:
         - Verify `existing.tool_name == tool_name` and `existing.arguments == orig_redacted` (JSON structural equality). On mismatch → abort with `replay_diverged: Workflow diverged at <step_id> (<pos>): approval tool or arguments changed`, and expire the stale approval row (`decided_by: "system:diverged"`).
         - If `Utc::now() >= existing.expires_at`: resolve approval as `Expired` (`decided_by: "system:timeout"`), emit `RunEvent::ApprovalResolved` (triggering the approval expiry notification path!), and end **Run** as `Rejected`.
         - Otherwise: re-arm the exact same `approval_id` and `expires_at` in `ApprovalBroker` without inserting a duplicate DB row or firing a duplicate `ApprovalRequested` OS notification (attach `rearmed: true` flag on internal broker call).
     - **Human Input Step Re-Arming (`.../input`)**:
       - If a `pending` row exists in `human_inputs` for `(trace_id, pos)`:
         - If `Utc::now() >= existing.expires_at`: resolve row as `expired` and return `HumanInputOutcome::TimedOut` (`human_input_timeout`, routable via `on_error`).
         - Otherwise: re-arm the exact same `request_id` and `expires_at` in `HumanInputBroker` without inserting a duplicate DB row or firing a duplicate `HumanInputRequested` OS notification.
   - `replay_diverged` and `interrupted_side_effect_unknown` are fatal, non-retryable **Run** failures: they bypass `retry` and `on_error` (same abort precedence as approval rejection) and count toward Milestone 2's **Auto-run Suspension** failure streak.
3. **Permanent Recovery Events on the Run (ADR-0015 Decision 9)**:
   - When **Run Recovery** reaches the recovery point (either re-arming a pause or continuing live execution at `step_id` / `step_index`), append a `RunRecoveryEvent` to `runs.recovery_events_json`:
     ```json
     {
       "recovered_at": "2026-12-09T12:03:00Z",
       "step_id": "after_sale_qa",
       "step_index": 1,
       "previous_status": "waiting_approval",
       "reason": "daemon_restart"
     }
     ```
   - Emit `RunEvent::RunRecovered { trace_id, workspace_id, workflow_name, event }`.
   - `recovery_events` stays permanently with the **Run** record in `runs.recovery_events_json` after `run_journal` is deleted.

---

### 4.4 Milestone 4 — Unattended Operations UX (DESIGN.md §8)

1. **`last_overview_visit_at` Baseline Semantics**:
   - Stored in `<marklet_home>/config/preferences.yaml` (`UserPreferencesFile.last_overview_visit_at: Option<String>`).
   - When Overview opens, capture `visitBaseline = getLastOverviewVisitAt()` into component state (if `null` on first-ever visit, default query window to 24h ago while showing `"Last 24 hours"` / `"近 24 小时"`).
   - Persist `setLastOverviewVisitAt(new Date().toISOString())` **only** when:
     - Navigating away from `"overview"` (`selectSection(next)` when previous section was `"overview"`), OR
     - Hiding the main window to the system tray (`hideMainWindowToTray()` while `activeSection() === "overview"`), OR
     - Quitting the app while on `"overview"`.
   - Never updated when entering or refreshing Overview, keeping `"Since last visit"` stable for the entire visit.
2. **Overview Triage Queue (`src/pages/OverviewPage.tsx`)**:
   - Conditional `OverviewServiceAlertBanner` (unchanged) → Conditional `OnboardingBanner` (unchanged) →
     1. **Needs me** (`待我处理`): pending approvals + human inputs sorted by `expires_at` ascending (soonest first). Each item is an NSH `Accordion` item (`src/ui/accordion.tsx`), collapsed by default. Header shows **Workflow** `title` (fallback `name`), tool name (approval) or step title/name (input), and remaining time (minute-granularity text, danger color in final hour). Expanded panel embeds `ApprovalCard` / `HumanInputCard` (with `embedded` styling) plus secondary `Open run` `Button`. Decision buttons are visible only when expanded. Resolving an item collapses it (`duration.settle` `180ms`), shows a toast naming the result (e.g. `Approved crm.issue_refund`), and moves keyboard focus to the next item's header (or the section heading when empty).
     2. **Problem workflows** (`出问题的工作流`): backed by `GET /api/v1/overview/problems?workspace_id=<id|all>` so it covers **all** workflows in scope — including trigger-only workflows (`webhook` / `file_watch` without `schedule:`) and multi-workspace scope (`statsScope === "all"`). Strictly state-derived, one row per affected **Workflow**, auto-removed on state clear (180ms collapse, no toast), no dismiss button. Priority when multiple states apply:
        - **Auto-run Suspension** (`autorun_state.suspended`) → primary `Button`: `Resume auto-run` / `恢复自动运行`
        - **Token Budget** tripped (`token_budget_status.exceeded`) → primary `Button`: `View budget` / `查看预算`
        - **Unconfigured network** (`network_status === "unconfigured"`) → primary `Button`: `Configure network…` / `配置网络…`
        - **Failing streak** (`consecutive_failures > 0 && !suspended`) → primary `Button`: `View latest run` / `查看最近一次运行`
        - Row shows: **Workflow** `title`, state phrase (`Auto-run suspended · 3 consecutive failures` / `已挂起自动运行 · 连续失败 3 次`, etc.), 1-line latest error, relative time, 1 primary `Button`, and `⋯` `DropdownMenu` (`Open editor`, `Re-run with same input`, `View all runs`).
        - Excluded from problems (remain in **Healthy auto-runs**): `Waiting for network`, `Silent window`, skipped by rule windows.
     3. **Since last visit** (`自上次查看以来`): backed by `GET /api/v1/overview/since?since=<iso>&workspace_id=<id|all>`. Summary line renders each count (`N runs`, `N completed`, `N failed`, and `N catch-ups` when `> 0`) as a `Button` (`variant="ghost"`, `size="sm"`, **not** link-styled) that opens **Runs** filtered to `since = visitBaseline` plus the matching status/catch-up filter. Below the summary, one row per notable event (`approval_expired`, `recovered`, `replay_diverged`, `interrupted_side_effect_unknown`) opening its **Run**. With no events, only the summary line renders.
     4. **Quality** (`质量`): existing `OverviewKnowledgeGapsSection` (keeps unresolved negative **Feedback** count badge in its section header).
     5. **Healthy auto-runs** (`运行正常的自动运行`): backed by `healthy_autoruns` from `GET /api/v1/overview/problems?workspace_id=<id|all>`, collapsed by default (`Collapsible` + `DisclosureButton`), header showing only the count; expands to list healthy scheduled and trigger-only **Workflows** (including waiting-for-network and silent-window items).
     6. **Usage & cost** (`用量与费用`): collapsed by default (unchanged).
3. **Attention Hierarchy (Tray & Sidebar)**:
   - Both **Tray** (`N problems`) and **Sidebar** (`Overview` danger badge) consume the server-computed `problems` list from `GET /api/v1/overview/problems` (active workspace for Sidebar; active workspace or all workspaces matching current tray scope, covering trigger-only workflows as well as scheduled workflows).
   - **Tray title** (`src/lib/trayMenu.ts`) priority: `Abnormal` → `N pending` → `N problems` → `N running`.
   - **Tray menu**: when `problemWorkflowCount > 0`, adds row `N workflows have problems — View…` / `N 个工作流存在问题 — 查看…` opening Overview focused on Problem workflows. Tray **Needs Attention** rows keep jumping to the **Run** only (no inline approve/reject in tray).
   - **Sidebar (`src/components/Sidebar.tsx`)**: `Overview` nav badge switches from unresolved negative **Feedback** count to problem **Workflows** count in **danger** tone (`testID="nav-overview-problems-badge"`).
4. **Run Detail (`ApprovalCard.tsx`, `HumanInputCard.tsx`, `RunExecutionView.tsx`, `WorkflowFlowCanvas.tsx`)**:
   - **Deadline**: pending cards display remaining + absolute time (`5 hours left · expires Dec 10, 09:00` / `还剩 5 小时 · 12月10日 09:00 过期`), refreshed once per minute without motion, colored `colors.danger` in the final hour.
   - **Expired**: localized `Expired` / `已过期` badge + line `"No one responded before the deadline and the run ended."` / `"超时未响应，本次运行已结束。"` (fixes raw `"expired"` bug).
   - **Restart notice removed**: remove `approval-restart-notice` and `hitl-restart-notice`.
   - **Definition changed**: pending card shows inline notice (not a banner) when `definition_changed === true`: `"This workflow changed after it paused; later steps will run the current version."` / `"暂停后工作流已被修改，后续步骤将按当前版本执行。"`.
   - **Recovery marker**: read-only `WorkflowFlowCanvas` renders a 1-line marker where execution resumed (`Engine restarted · resumed here at HH:MM` / `引擎重启 · HH:MM 已从此处继续`) from `run.recovery_events`.
   - **New failure explanations**:
     - `replay_diverged`: `"The workflow changed while paused and can't continue from where it stopped (at <step_id>)."` / `"暂停期间工作流被修改，无法从中断处继续（位置：<step_id>）。"` + primary `Re-run with same input` button.
     - `interrupted_side_effect_unknown`: `"<tool> was running when the engine stopped; it may or may not have taken effect. Check the target system first."` / `"引擎中断时 <tool> 正在执行，无法确定是否已经生效。请先到目标系统核实。"` + primary `Re-run with same input…` button opening platform `AlertDialog` (`confirmDestructiveAction` from `src/ui/overlays.tsx`) titled `Run <tool> again?` / `可能重复执行 <tool>？` with `Cancel` / `取消` and `Re-run` / `重新运行`.
5. **Workflows List (`src/pages/workflows/WorkflowDirectoryView.tsx`)**:
   - Auto-run column `Switch` continues reflecting strictly `schedule.enabled` (`Paused` / `已暂停` when off).
   - When `autorun_state?.suspended === true`, row additionally renders danger `Badge` (`Suspended` / `已挂起`) and `Resume` / `恢复` `Button` beside it; the two controls remain independent.
6. **Runs List (`src/pages/SessionsPage.tsx`)**:
   - Add clearable `Since last visit` / `自上次查看以来` filter (and `Catch-ups` / `补跑` chip when navigated from Overview, plus `completed` status filter support) alongside existing Workflow, status, and origin filters.
   - Add `"completed"` to allowed values in `UserPreferencesFile::sanitize()` (`crates/marklet-core/src/config/preferences.rs`) and `SessionStatusFilter` / `isValidSessionStatus` (`src/lib/preferences.ts`) so navigating from Overview's `"N completed"` button is never silently reset to `"all"` during preference hydration/save; keep `since` and `catch_up` as transient in-memory store signals (`src/store/state.ts`), not persisted to `preferences.yaml`.
7. **Post-Completion Doc Merge**:
   - At the end of Milestone 4, merge `DESIGN.md §8` into `DESIGN.md §§4, 5, 7` and delete §8.

---

## 5. Static Validation

All static validation diagnostic codes are `UPPER_SNAKE_CASE` (Global Convention 2):

| Code | Severity | Surface | Trigger Condition |
| --- | --- | --- | --- |
| `INVALID_STEP_TIMEOUT` | `Error` | Workflow (`validate_steps.rs`) | Existing code updated: `type: input` accepts `100ms..=7d` (including `<N>d`); all other Action Steps remain `100ms..=24h`. |
| `INVALID_APPROVAL_TIMEOUT` | `Error` | Tool config (`validate_tools_diagnostics_with_connections` in `config/tools.rs`) | `ToolConfig.approval_timeout` is empty, malformed duration, `< 1s`, or `> 7d`. Emitted as a structured `ToolConfigDiagnostic` (like `INVALID_TOOL_OUTPUT_SCHEMA`), not rejected during `parse_tools_yaml` / `validate_tools_file`. |
| `APPROVAL_TIMEOUT_WITHOUT_APPROVAL` | `Warning` | Tool config (`validate_tools_diagnostics_with_connections` in `config/tools.rs`) | `ToolConfig.approval_timeout` is set while `require_approval: false`. |

Notes:
- `schedule.catch_up` is a boolean field (default `false`); invalid non-boolean YAML values fail frontmatter parsing with existing `INVALID_SCHEDULE`. Setting `catch_up: true` on an `every`-only schedule is accepted without error so switching cadence modes in `ScheduleEditor` stays frictionless.
- No compatibility shims are added (Global Convention 3).

---

## 6. Runtime, Store & Trace Changes

### 6.1 Runtime Error Codes (`lower_snake_case`)

| Code | Run Status | Retry / `on_error` | Failure Streak (M2) | Message Prefix |
| --- | --- | --- | --- | --- |
| `autorun_suspended` | *(no Run created)* | N/A | Does not increment | `autorun_suspended: Auto-run is suspended for workflow ...` (HTTP `409 Conflict` on webhook) |
| `replay_diverged` | `Failed` | Never retried or routed | Counts as failure | `replay_diverged: Workflow diverged at <step_id> (<position_key>): ...` |
| `interrupted_side_effect_unknown` | `Failed` | Never retried or routed | Counts as failure | `interrupted_side_effect_unknown: <tool_name> was running when the engine stopped (at <position_key>)` |
| `cli_direct_interrupted` | `Failed` | N/A | Does not count (origin `api`) | `cli_direct_interrupted: Offline CLI run stopped before completing and cannot be recovered by the daemon` |
| `eval_interrupted` | `Failed` | N/A | Does not count (origin `eval`) | `eval_interrupted: Eval run interrupted before completing` |

Existing `human_input_timeout` (step `Failed`, routable via `on_error`) and approval expiry (`RunStatus::Rejected`, `ApprovalStatus::Expired`, `decided_by: "system:timeout"`, never routed, never increments failure streak) keep their exact semantics.

### 6.2 Turso SQLite Schema (`crates/marklet-core/src/store/turso.rs`)

#### New Tables

```sql
-- Milestone 1: Persisted wall-clock last-fire per Schedule Rule
CREATE TABLE IF NOT EXISTS schedule_rule_state (
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    rule_key TEXT NOT NULL,
    last_fire_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow_name, rule_key)
);
CREATE INDEX IF NOT EXISTS idx_schedule_rule_state_ws_wf
    ON schedule_rule_state(workspace_id, workflow_name);

-- Milestone 2: Machine-local failure streak & Auto-run Suspension
CREATE TABLE IF NOT EXISTS workflow_autorun_state (
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    suspended INTEGER NOT NULL DEFAULT 0,
    suspended_at TEXT,
    last_failure_trace_id TEXT,
    last_failure_error TEXT,
    last_failure_at TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow_name)
);
CREATE INDEX IF NOT EXISTS idx_autorun_state_suspended
    ON workflow_autorun_state(workspace_id, suspended);

-- Milestone 2: Skipped inbound webhook & file_watch triggers while suspended
CREATE TABLE IF NOT EXISTS trigger_skip_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    origin_kind TEXT NOT NULL,
    trigger_id TEXT,
    reason TEXT NOT NULL,
    detail TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_trigger_skip_ws_created
    ON trigger_skip_events(workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_trigger_skip_ws_wf
    ON trigger_skip_events(workspace_id, workflow_name, created_at DESC);

-- Milestone 3: Persisted Human Input Step wait records
CREATE TABLE IF NOT EXISTS human_inputs (
    request_id TEXT PRIMARY KEY,
    trace_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    step_id TEXT NOT NULL,
    call_position TEXT NOT NULL,
    form_schema_json TEXT NOT NULL,
    prompt TEXT,
    status TEXT NOT NULL,
    response_json TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT,
    expires_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_human_inputs_status
    ON human_inputs(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_human_inputs_trace
    ON human_inputs(trace_id, created_at ASC);

-- Milestone 3: Ephemeral Run Journal (deleted when root Run ends)
CREATE TABLE IF NOT EXISTS run_journal (
    trace_id TEXT NOT NULL,
    position_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    tool_name TEXT,
    side_effect INTEGER NOT NULL DEFAULT 0,
    child_trace_id TEXT,
    payload_json TEXT,
    active_ms INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (trace_id, position_key)
);
CREATE INDEX IF NOT EXISTS idx_run_journal_trace
    ON run_journal(trace_id);
```

#### Idempotent Column Additions (`ensure_column` in `TursoStore::init_from_db`)

| Table | Column | Definition | Milestone |
| --- | --- | --- | --- |
| `runs` | `is_catch_up` | `INTEGER NOT NULL DEFAULT 0` | M1 |
| `runs` | `executor_id` | `TEXT` | M3 |
| `runs` | `lease_expires_at` | `TEXT` | M3 |
| `runs` | `definition_hash` | `TEXT` | M3 |
| `runs` | `active_exec_ms` | `INTEGER NOT NULL DEFAULT 0` | M3 |
| `runs` | `recovery_events_json` | `TEXT` | M3 |
| `approvals` | `call_position` | `TEXT` | M3 |

Additional index for lease sweeps:
`CREATE INDEX IF NOT EXISTS idx_runs_active_lease ON runs(lease_expires_at) WHERE status IN ('queued', 'running', 'waiting_approval', 'waiting_input');`

### 6.3 `RunEvent` Additions (`crates/marklet-core/src/engine/events.rs`)

- **M2**:
  - `RunEvent::RunFinished { run: RunRecord, #[serde(default, skip_serializing_if = "Option::is_none")] autorun_streak: Option<AutorunStreakTransition> }`
  - `RunEvent::AutorunStateChanged { workspace_id: String, workflow_name: String, state: WorkflowAutorunState }`
- **M3**:
  - `RunEvent::RunRecovered { trace_id: String, workspace_id: String, workflow_name: String, event: RunRecoveryEvent }`
  - `RunEvent::ApprovalRequested { approval: ApprovalRequestRecord, #[serde(default, skip_serializing_if = "is_false")] rearmed: bool }`
  - `RunEvent::HumanInputRequested { ..., #[serde(default, skip_serializing_if = "is_false")] rearmed: bool }`
  - UI notification handlers skip OS notifications/toasts when `rearmed == true`.

---

## 7. API / CLI Changes

### 7.1 HTTP API (`crates/marklet-daemon/src/routes.rs`, `routes/runs_and_schedules.rs`, `routes/workspaces_and_workflows.rs`)

| Method & Path | Milestone | Contract |
| --- | --- | --- |
| `GET /api/v1/schedules` | M1, M2 | `ScheduleStatusItem` adds `catch_up: bool` (M1) and `autorun_state: Option<WorkflowAutorunState>` (M2); `last_run_at` & `upcoming_runs` hydrated from `schedule_rule_state`. |
| `POST /api/v1/schedules/preview` | M1 | Accepts `catch_up` inside `WorkflowScheduleInput`. |
| `GET /api/v1/workspaces/{id}/workflows` & `GET /api/v1/workspaces/{id}/workflows/{name}` | M1, M2 | `ScheduleSummary` adds `catch_up: bool` (M1); `WorkflowSummary` and `WorkflowDetail` add `autorun_state: Option<WorkflowAutorunState>` (M2). |
| `POST /api/v1/workspaces/{id}/workflows/{name}/autorun/resume` | M2 | Lifts **Auto-run Suspension**, resets `consecutive_failures = 0`, clears `schedule_rule_state`, emits `AutorunStateChanged`. Returns `200 OK` `{ "ok": true, "autorun_state": WorkflowAutorunState }`. |
| `GET /api/v1/workspaces/{id}/autorun/skips` | M2 | Query params `since?: RFC3339`, `workflow?: string`, `limit?: usize` (default 50). Returns `{ "skips": TriggerSkipEvent[] }`. |
| `POST /hooks/{workspace_id}/{workflow}/{trigger_id}` | M2 | After auth, returns `409 Conflict` `{ "error": "autorun_suspended: ...", "code": "autorun_suspended" }` and records a `trigger_skip_events` row when suspended. |
| `GET /api/v1/runs/{trace_id}` | M3 | `RunRecord` includes `recovery_events: RunRecoveryEvent[]`; `RunDetail` adds `definition_changed: bool` and `pending_human_inputs: HumanInputRequestRecord[]`. |
| `GET /api/v1/approvals` & `GET /api/v1/human-inputs` | M3 | Backed by persisted `approvals` and `human_inputs` tables; records include `definition_changed: bool`. |
| `GET /api/v1/runs` & `GET /api/v1/sessions` | M4 | `SessionsQuery` / `RunListFilter` add `since?: RFC3339` (`started_at >= since`) and `catch_up?: bool` (`is_catch_up = 1`). |
| `GET /api/v1/overview/since` | M4 | Query params `since: RFC3339`, `workspace_id?: string`. Returns `{ "since", "total_runs", "completed_runs", "failed_runs", "catch_up_runs", "notable_events": NotableRunEvent[] }` (excludes `debug`, `eval`, and child runs). |
| `GET /api/v1/overview/problems` | M4 | Query param `workspace_id?: string` (`"all"` or specific workspace ID). Scans all workflows in scope (scheduled **and** trigger-only `webhook`/`file_watch` workflows without `schedule:`) and returns `{ "problems": ProblemWorkflowItem[], "healthy_autoruns": HealthyAutorunItem[] }` for Overview (`Problem workflows` & `Healthy auto-runs`), Sidebar danger badge, and Tray (`N problems`). |
| `GET /api/v1/preferences` & `PUT /api/v1/preferences` | M4 | Persists optional `last_overview_visit_at?: RFC3339` and accepts `"completed"` in `sessions_status_filter`. |

### 7.2 CLI (`crates/marklet-cli/src/run_cmd.rs`, `commands.rs`)

- **M3**: `marklet serve` and `marklet run` (`cli-direct`) default `approval_timeout_ms` to `DEFAULT_APPROVAL_TIMEOUT_MS` (`24h`).
- **M3**: `marklet run` offline direct mode acquires a `cli-direct:<pid>:<id>` lease renewed every 10s and catches Ctrl-C (`SIGINT`) to mark the **Run** `Cancelled` cleanly.
- **M3**: `marklet check` validates `approval_timeout` (`INVALID_APPROVAL_TIMEOUT`, `APPROVAL_TIMEOUT_WITHOUT_APPROVAL`) and `type: input` step `timeout` up to `7d`.

---

## 8. UI Changes

All feature modules (`App.tsx`, `src/components/`, `src/pages/`) must strictly respect the `src/ui/` boundary — importing styled primitives only from `src/ui/` and layout primitives from `nsh`, never importing `nsh/base` directly.

### 8.1 Component & File Matrix

| Milestone | File | Change | Tier | NSH / `src/ui/` Primitives |
| --- | --- | --- | --- | --- |
| **M1** | `src/store/types.ts`, `src/lib/serializer/scheduleModel.ts`, `src/lib/workflowSerializer.ts` | Add `catch_up?: boolean` to schedule types, `RunOrigin`, and YAML round-trip serializer | **Basic** | — |
| **M1** | `src/components/ScheduleEditor.tsx` | Add `"Catch up missed runs"` (`补跑错过的定时`) `Switch` (`sched-catch-up-switch`) when schedule contains any `cron` rule; passive note for pure `every` schedules | **Advanced** (inside Schedule section) | `Switch`, `Field` |
| **M2** | `src/store/types.ts`, `src/lib/systemNotifications.ts`, `src/store/runsAndEventsSlice.ts` | Add `WorkflowAutorunState`, `AutorunStreakTransition`, `autorun_state_changed` SSE handling, streak-aware `planFailureNotification` (1st notify, 2nd silent, 3rd Suspended copy) | **Basic** | `Notifications` |
| **M3** | `src/store/types.ts`, `src/components/tool-editor/ToolApprovalAndLimits.tsx`, `ToolEditorDialog.tsx`, `toolPayloadHelpers.ts`, `StepModifiersSection.tsx` | Full-stack parity for `ToolConfig.approval_timeout` (shown in `ToolApprovalSwitchRow` when `require_approval` is on; placeholder `24h`, max `7d`) and `type: input` timeout hint (`24h`, max `7d`) | **Basic** (`approval_timeout` alongside `require_approval`) / **Advanced** (`input.timeout`) | `Input`, `Field` |
| **M3** | `src/lib/systemNotifications.ts`, `src/store/runsAndEventsSlice.ts` | Add `planApprovalExpiredNotification` on `approval_resolved` (`status === "expired"`, `decided_by === "system:timeout"`); suppress notifications when `rearmed === true` | **Basic** | `Notifications` |
| **M4** | `src/lib/preferences.ts`, `src/store/appStore.ts`, `App.tsx` | Add `last_overview_visit_at` preference (update only on leaving Overview, hiding to tray, or quitting) and add `"completed"` to `SessionStatusFilter` / `isValidSessionStatus` (keep `since` / `catch_up` transient in `src/store/state.ts`) | **Basic** | — |
| **M4** | `src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewLiveSections.tsx`, new `OverviewProblemWorkflowsSection.tsx`, `OverviewSinceLastVisitSection.tsx`, `OverviewHealthyAutorunsSection.tsx` | Reorder Overview into triage queue: Service alert → Onboarding → 1. Needs me (`Accordion` embedding `ApprovalCard`/`HumanInputCard` + `Open run`) → 2. Problem workflows (`Button` + `⋯` `DropdownMenu`) → 3. Since last visit (`Button` counts + notable events) → 4. Quality → 5. Healthy auto-runs (collapsed `Collapsible`) → 6. Usage & cost (collapsed) | **Basic** | `Accordion`, `AccordionItem`, `AccordionTrigger`, `AccordionPanel`, `DropdownMenu`, `MenuRow`, `Button`, `Collapsible`, `DisclosureButton`, `Badge`, `pushToast` |
| **M4** | `src/lib/trayMenu.ts`, `App.tsx`, `src/components/Sidebar.tsx` | Tray title priority `Abnormal` → `N pending` → `N problems` → `N running` + `N workflows have problems — View…` row; Sidebar Overview danger badge (`nav-overview-problems-badge`) replacing feedback count | **Basic** | `Tray`, `Menu`, `Badge` |
| **M4** | `src/components/ApprovalCard.tsx`, `src/components/HumanInputCard.tsx` | Support `embedded` mode for Overview `Accordion`; add 1-min deadline countdown (danger in final hour); localize `Expired` / `已过期` + explanation; remove restart notice; add inline `definition_changed` notice | **Basic** | `Badge`, `Button`, `Icon` |
| **M4** | `src/components/RunExecutionView.tsx`, `src/components/workflow-flow/WorkflowFlowCanvas.tsx`, `src/pages/SessionsPage.tsx` | Render recovery marker (`Engine restarted · resumed here at HH:MM`) in read-only Execution flow; render `replay_diverged` and `interrupted_side_effect_unknown` explanations (`Re-run with same input…` opens `confirmDestructiveAction` `AlertDialog` titled `Run <tool> again?`); add `Since last visit` & `Catch-ups` & `Completed` filters in Runs list | **Basic** | `confirmDestructiveAction` (`AlertDialog`), `Button`, `Badge`, `Segmented` |
| **M4** | `src/pages/workflows/WorkflowDirectoryView.tsx` | Render danger `Suspended` / `已挂起` `Badge` + `Resume` / `恢复` `Button` independently of `schedule.enabled` `Switch` | **Basic** | `Badge`, `Button`, `Switch` |

### 8.2 Motion Inventory (Milestone 4 — DESIGN.md §8.7)

| Element / Transition | Mechanism & Tokens | Reduced Motion Behavior |
| --- | --- | --- |
| Needs me `Accordion` expand / collapse | Existing `AccordionPanel` (`revealSpring: motion.control`) + `180ms` chevron rotation (`duration.settle`) | Instant expand / collapse |
| Needs me item leaves after a decision | Height + opacity collapse (`duration.settle`, `180ms`) + toast naming the result (e.g. `Approved crm.issue_refund`) | Removed instantly; toast still shown |
| Problem workflows row leaves when state clears | Same `180ms` height + opacity collapse; no toast | Removed instantly |
| Rows on first load or refresh | No entrance motion (omit `<Appear>` on embedded/list rows) | — |
| Deadline countdown | Text updates once per minute, no motion | — |
| Tray and sidebar counts | No motion | — |
| Side-effect re-run confirmation | Platform `AlertDialog` (`confirmDestructiveAction`); system owns motion | System-handled |

### 8.3 Keyboard Paths (Milestone 4 — DESIGN.md §8.8)

- `Tab` moves through Needs me `Accordion` headers; `Enter` / `Space` expands; `Tab` then enters the embedded card (arguments, note, `Reject`, `Approve`, `Open run`).
- After an item is resolved and collapses, focus moves programmatically to the next item's `AccordionTrigger` header, or to the `Needs me` section heading when the list becomes empty.
- `⋯` row action menus use `DropdownMenu` (`nsh/base` `Menu`) with built-in arrow/Escape/Enter keyboard behavior.
- **No global shortcut** may approve or reject an **Approval Gate**.

---

## 9. Migration

- **SQLite (`state.db`)**: All new tables (`schedule_rule_state`, `workflow_autorun_state`, `trigger_skip_events`, `human_inputs`, `run_journal`) are created via `CREATE TABLE IF NOT EXISTS`, and all new columns (`runs.is_catch_up`, `runs.executor_id`, `runs.lease_expires_at`, `runs.definition_hash`, `runs.active_exec_ms`, `runs.recovery_events_json`, `approvals.call_position`) are added idempotently via `ensure_column` on store open.
- **Legacy Interrupted Runs on Upgrade**: Any unfinished rows created prior to Milestone 3 have `lease_expires_at IS NULL` and no `run_journal` rows. On first startup after upgrading to Milestone 3:
  - Rows with `source = 'cli-direct'` are marked `Failed` (`cli_direct_interrupted`).
  - Legacy rows with `executor_id IS NULL` (pre-M3 daemon runs without a journal) are marked `Failed` (`Interrupted before run recovery was enabled`) rather than falsely attempting journal replay on an empty journal! Only runs with a non-null `executor_id` starting with `"daemon:"` are replayed.
- **Workflow & Tool YAML**: `schedule.catch_up`, `tool.approval_timeout`, and `input` step `timeout > 24h` are purely additive; existing workspaces remain 100% valid with zero file migration.
- **Preferences (`config/preferences.yaml`)**: `last_overview_visit_at` is optional and defaults to `None`.

---

## 10. Acceptance Tests

Every test below must be implemented and passing in its milestone's commit (alongside `make check` and full `make test`):

### Milestone 1 Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| First-run rule seeding (no spurious catch-up) | `crates/marklet-daemon/tests/daemon_tests.rs` | New workflow with `every: 1h`; run scheduler tick twice 5s apart | First tick seeds `schedule_rule_state` without firing; second tick does not fire |
| `every` wall-clock catch-up across restart/sleep | `crates/marklet-daemon/tests/daemon_tests.rs` | Seed `schedule_rule_state.last_fire_at` to 3h ago for `every: 1h`; run tick | Fires **once** immediately with `origin.catch_up == true` and `is_catch_up == 1`; updates `last_fire_at = now`; subsequent tick does not fire again |
| Cron default skip vs opt-in `catch_up: true` | `crates/marklet-daemon/tests/daemon_tests.rs` | Two workflows with `cron: "0 9 * * *"`, one default, one `catch_up: true`; backdate `last_fire_at` before 09:00 and evaluate at 09:30 | Default cron skips (0 runs); `catch_up: true` fires **once** with `origin.catch_up == true` regardless of multiple missed days |
| Rule window & network gate composition | `crates/marklet-daemon/tests/daemon_tests.rs` | Overdue `every` and `catch_up: true` cron rules with `window: "09:00-18:00"` and `network: "office"` | Does not catch up at 20:00 (outside window); inside window while off-network leaves `last_fire_at` unchanged; fires once as soon as network profile matches |
| `schedule.catch_up` full-stack schema parity | `crates/marklet-core/src/config/schedule.rs`, `App.test.tsx` | Parse/serialize `catch_up: true` in Rust & `workflowSerializer.ts`; toggle `sched-catch-up-switch` in `ScheduleEditor` | Round-trips cleanly without collapsing to string shorthand; `ScheduleEditor` shows toggle for cron and hides it for pure `every` |

### Milestone 2 Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| 3-failure streak triggers Auto-run Suspension | `crates/marklet-daemon/tests/daemon_tests.rs` | Failing scheduled workflow runs 3 consecutive times; interleave a `Rejected` and `Cancelled` run between failure 1 and 2 | `Rejected`/`Cancelled` do not increment or reset streak; 3rd `Failed` sets `suspended = true`; 4th scheduler tick does not fire; workflow `.md` `schedule.enabled` remains `true` |
| Suspended webhook (`409`) & `file_watch` skip | `crates/marklet-daemon/tests/daemon_tests.rs` | Suspend workflow with webhook & `file_watch` triggers; send valid webhook (and invalid-secret webhook) + touch watched file | Invalid secret still gets `401`; valid webhook gets `409 Conflict` (`code: "autorun_suspended"`) + records `trigger_skip_events`; `file_watch` skips + records `trigger_skip_events`; no Run started |
| Lifting suspension via API & manual Run | `crates/marklet-daemon/tests/daemon_tests.rs` | Suspend workflow; run `debug` (succeeds), then call `/autorun/resume`; re-suspend, then run `manual` (succeeds) | `debug` does not lift suspension; `/autorun/resume` and `manual` `Completed` both clear `suspended` + reset `consecutive_failures = 0` + reset `schedule_rule_state` |
| Streak-aware notification planning | `App.test.tsx` | Feed automatic failures #1, #2, #3 (`newly_suspended: true`) and manual failure to `planFailureNotification` | Failure #1 notifies; failure #2 returns `null`; failure #3 returns Suspended notification (`Auto-run suspended: <title>`); manual failure always notifies |

### Milestone 3 Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Waiting windows & `approval_timeout` parity | `crates/marklet-core/tests/engine_tests.rs`, `App.test.tsx` | Verify 24h default, tool `approval_timeout: 3d` vs invalid `8d`, `type: input` `timeout: 5d` vs `llm` `timeout: 5d` | Tool `approval_timeout` parses/validates (`INVALID_APPROVAL_TIMEOUT`, `APPROVAL_TIMEOUT_WITHOUT_APPROVAL`) and edits in `ToolEditorDialog`; `input` allows up to `7d`; non-input caps at `24h` |
| Approval expiry notification | `App.test.tsx` | Emit `ApprovalResolved` with `status: "expired", decided_by: "system:timeout"` vs `"system:cancelled"` | Timeout expiry plans notification (`Marklet Approval Expired`); cancel expiry does not |
| Active-execution-time timeout exclusion | `crates/marklet-core/tests/engine_tests.rs` | Workflow `timeout: 10s` (or step `timeout: 2s`) pauses at Approval Gate / Human Input for 3s, then resumes | Does not time out from wait duration; workflow/step timeouts fire only after active execution time reaches limit |
| Mid-LLM-tool-loop & Human Input recovery across daemon restart | `crates/marklet-daemon/tests/daemon_tests.rs` | Start run pausing at Approval Gate inside LLM tool loop (and another at `type: input`, plus inside `foreach` concurrency & `parallel` group & sub-workflow); restart daemon; approve / submit with same ID | Original LLM turns and prior tools are NOT re-executed; same `approval_id`/`request_id` is re-armed; run completes; `recovery_events` persists on Run; `run_journal` is deleted for root + child runs |
| Expired pause resolved immediately on recovery | `crates/marklet-daemon/tests/daemon_tests.rs` | Pause approval & input with short deadline; stop daemon until past `expires_at`; restart daemon | Approval resolves immediately as `Expired` (`RunStatus::Rejected`); input resolves immediately as `human_input_timeout` (routing `on_error` if set); neither is re-armed |
| Divergence (`replay_diverged`) & `definition_changed` | `crates/marklet-daemon/tests/daemon_tests.rs` | (a) Edit step after pause → recover; (b) Edit step before pause or change approval args → recover | (a) Recovers with `definition_changed == true` and runs new downstream step; (b) Fails with `replay_diverged` naming `<step_id>` without issuing any live call |
| In-flight side effect (`interrupted_side_effect_unknown`) & retry-safe re-issue | `crates/marklet-daemon/tests/daemon_tests.rs` | Seed `run_journal` with `status = 'started'` for (a) side-effect tool (`side_effect = 1`) and (b) read-only tool (`side_effect = 0`); recover | (a) Fails immediately with `interrupted_side_effect_unknown` naming the tool; (b) Re-issues read-only call and completes |
| Executor lease, `cli-direct` isolation & `queued` FIFO | `crates/marklet-daemon/tests/daemon_tests.rs`, `crates/marklet-cli/tests/cli_tests.rs` | (a) Live `cli-direct` run with valid lease while daemon starts; (b) Expired `cli-direct` lease; (c) 2 queued conversation runs across daemon restart; (d) Ctrl-C on `cli-direct` | (a) Daemon does NOT kill live `cli-direct` run; (b) Expired `cli-direct` marked `Failed` (`cli_direct_interrupted`); (c) Queued runs execute in original FIFO order; (d) Ctrl-C marks `Cancelled` |

### Milestone 4 Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Overview triage queue order & `Needs me` `Accordion` | `App.test.tsx` | Render Overview with crashed service, 2 approvals + 1 input (different deadlines), suspended workflow, budget-tripped workflow, recent runs since baseline, knowledge gaps, healthy schedule | Sections render in exact §8.2 order; `Needs me` sorted soonest-first, collapsed by default, shows Workflow title + remaining time; expanding reveals embedded `ApprovalCard`/`HumanInputCard` + `Open run`; approving collapses item, shows toast, advances focus |
| `Problem workflows` & `Healthy auto-runs` split | `App.test.tsx` | Seed suspended, 1-failure streak, budget-tripped, unconfigured-network, waiting-for-network, and silent-window workflows | Only first 4 appear in `Problem workflows` with exact primary buttons & `⋯` `DropdownMenu`; last 2 sit inside collapsed `Healthy auto-runs`; resuming removes row with no toast |
| `Since last visit` baseline & Runs filter | `App.test.tsx` | Set `last_overview_visit_at`, render Overview, inspect summary & notable events, click `failed` / `catch-ups` buttons, then navigate away | Baseline stays fixed while on Overview and updates only on leave/hide; count buttons (not links) open Runs filtered to `since` + matching status/catch-up; Runs exposes clearable `Since last visit` filter |
| Tray & Sidebar attention hierarchy | `App.test.tsx` | Evaluate `buildTrayDescriptor` across Abnormal, pending, problem workflows, running states; inspect `Sidebar` | Tray title follows `Abnormal` → `N pending` → `N problems` → `N running` and includes `N workflows have problems — View…`; Sidebar Overview badge shows danger problem count while Quality header shows unresolved feedback count |
| Run detail updates & `AlertDialog` | `App.test.tsx` | Render pending approval (<1h left, `definition_changed: true`), expired approval, recovered run, `replay_diverged` run, and `interrupted_side_effect_unknown` run | Deadline turns danger in final hour; restart notice absent; inline definition-changed notice shown; `Expired` badge localized; recovery marker shown in Execution tree; side-effect unknown `Re-run with same input…` invokes `AlertDialog` (`Run <tool> again?`) |
| Workflows list `Suspended` independence | `App.test.tsx` | Render workflow with `schedule.enabled: true` and `autorun_state.suspended: true` | `Switch` reflects `schedule.enabled` only; danger `Suspended` badge + `Resume` button appear beside it; clicking `Resume` calls `/autorun/resume` without editing Markdown |

---

## 11. Files to Touch

- **Milestone 1 (Wall-Clock Schedule Catch-Up)**:
  - `crates/marklet-core/src/config/schedule.rs`, `crates/marklet-core/src/engine/events.rs`
  - `crates/marklet-core/src/store/turso.rs`, `turso/rows.rs`, `turso/runs_and_steps.rs` (plus new `turso/schedules.rs`)
  - `crates/marklet-daemon/src/triggers_and_scheduler.rs`, `state_runs_and_services.rs`, `state_workflows.rs`, `types.rs`
  - `src/store/types.ts`, `src/lib/serializer/scheduleModel.ts`, `src/lib/workflowSerializer.ts`, `src/components/ScheduleEditor.tsx`
  - Tests: `crates/marklet-core/src/config/schedule.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`, `App.test.tsx`
- **Milestone 2 (Auto-Run Suspension & Streak Notifications)**:
  - `crates/marklet-core/src/engine/events.rs`, `crates/marklet-core/src/engine/runner/orchestrator.rs`, `crates/marklet-core/src/panels/runtime.rs`, `crates/marklet-core/src/store/turso.rs` (plus new `turso/autorun.rs`), `turso/retention.rs`
  - `crates/marklet-daemon/src/triggers_and_scheduler.rs`, `state_runs_and_services.rs`, `state_workflows.rs`, `state_panels.rs`, `routes.rs`, `routes/workspaces_and_workflows.rs`, `routes/runs_and_schedules.rs`, `types.rs`
  - `crates/marklet-cli/src/run_cmd.rs` (exhaustive `RunEvent::RunFinished` match)
  - `src/store/types.ts`, `src/store/runsAndEventsSlice.ts`, `src/store/workflowsAndTestsSlice.ts`, `src/lib/systemNotifications.ts`
  - Tests: `crates/marklet-core/tests/panels_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`, `App.test.tsx`
- **Milestone 3 (Run Recovery, Waiting Windows & Executor Lease)**:
  - `crates/marklet-core/src/config/workflow/types.rs`, `workflow/validate_steps.rs`, `config/tools.rs`
  - `crates/marklet-core/src/registry/mod.rs`, `registry/catalog.rs`
  - `crates/marklet-core/src/engine/events.rs`, `engine/approval.rs`, `engine/runner/budget_and_input.rs`, `runner/orchestrator.rs`, `runner/input_and_retry.rs`, `runner/action_dispatch.rs`, `runner/llm_exec.rs`, `runner/llm_tools.rs`, `runner/tool_and_subworkflow.rs`, `runner/parallel_group.rs` (plus new `engine/journal.rs` & `engine/recovery.rs`)
  - `crates/marklet-core/src/store/turso.rs`, `turso/rows.rs`, `turso/runs_and_steps.rs`, `turso/approvals_and_stats.rs`, `turso/retention.rs` (plus new `turso/journal.rs` & `turso/human_inputs.rs`)
  - `crates/marklet-daemon/src/lib.rs`, `types.rs`, `workspace_runtime.rs`, `state_runs_and_services.rs`, `routes/runs_and_schedules.rs`
  - `crates/marklet-cli/src/commands.rs`, `run_cmd.rs`
  - `ext/marklet-native/src/lib.rs`
  - `src/store/types.ts`, `src/lib/systemNotifications.ts`, `src/store/runsAndEventsSlice.ts`, `src/components/tool-editor/ToolApprovalAndLimits.tsx`, `toolPayloadHelpers.ts`, `src/components/ToolEditorDialog.tsx`, `src/components/workflow-builder/inspector/StepModifiersSection.tsx`, `src/components/workflow-builder/helpers/stepOptionsHelpers.ts`
  - Tests: `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`, `crates/marklet-cli/tests/cli_tests.rs`, `App.test.tsx`
- **Milestone 4 (Unattended Operations UX)**:
  - `crates/marklet-core/src/config/preferences.rs`, `crates/marklet-core/src/store/turso/runs_and_steps.rs`, `turso/approvals_and_stats.rs`
  - `crates/marklet-daemon/src/routes.rs`, `routes/runs_and_schedules.rs`, `state_runs_and_services.rs`
  - `src/lib/preferences.ts`, `src/lib/time.ts`, `src/lib/trayMenu.ts`, `src/store/types.ts`, `src/store/state.ts`, `src/store/appStore.ts`, `src/store/runsAndEventsSlice.ts`, `src/store/schedulesAndSystemSlice.ts`
  - `App.tsx`, `src/components/Sidebar.tsx`, `src/components/ApprovalCard.tsx`, `src/components/HumanInputCard.tsx`, `src/components/RunExecutionView.tsx`, `src/components/workflow-flow/WorkflowFlowCanvas.tsx`
  - `src/pages/OverviewPage.tsx`, `src/pages/overview/OverviewLiveSections.tsx` (plus new `OverviewProblemWorkflowsSection.tsx`, `OverviewSinceLastVisitSection.tsx`, `OverviewHealthyAutorunsSection.tsx`), `src/pages/SessionsPage.tsx`, `src/pages/workflows/WorkflowDirectoryView.tsx`
  - `DESIGN.md` (merge §8 into §§4, 5, 7 and remove §8 after M4 passes)
  - Tests: `App.test.tsx`, `crates/marklet-daemon/tests/daemon_tests.rs`

---

## 12. Out of Scope

- Configurable **Auto-run Suspension** threshold (fixed at `3` in v1 per ADR-0016).
- Retaining **Run Journals** after a root **Run** completes (for "rerun from step" or replay debugging — deferred per ADR-0015).
- Snapshot-based coroutine serialization or pinning definitions at run start (explicitly rejected by ADR-0015).
- Multi-daemon HA / distributed consensus beyond single-owner lease adoption (out of scope per ADR-0015 Decision 8).
- Recovering `cli-direct`, `eval`, or Test Case runs (explicitly excluded by ADR-0015 Decisions 3 & 8).
- Approving or rejecting **Approval Gates** directly from the system tray menu (rejected by DESIGN.md §8.2).
- Global keyboard shortcuts for approve/reject (prohibited by DESIGN.md §8.8).
- Handling calls interrupted by macOS sleep while the process stays alive (already covered by existing `retry` / `timeout` / `on_error` modifiers per ADR-0015 Decision 7).

---

## 13. Implementer's Choice

- Internal module decomposition inside `crates/marklet-core/src/store/turso/` and `crates/marklet-core/src/engine/` (e.g. splitting journal/recovery helpers into dedicated submodules).
- Exact Turso SQL batching/caching for `definition_hash` (e.g. keying by workspace workflow-dir + config-dir file fingerprints) so `GET /api/v1/approvals` and `GET /api/v1/runs/{trace_id}` avoid redundant disk hashing.
- Exact UI layout density and collapsible animation mechanism for item exit in `OverviewNeedsMeSection` / `OverviewProblemWorkflowsSection` (provided it uses `duration.settle` `180ms`, respects `reduceMotion()`, and uses only `src/ui/` + `nsh` primitives).
- Final wording polish on Overview section headings marked *working label* in `DESIGN.md §8.2` (`Problem workflows`, `Since last visit`, `Healthy auto-runs`) after visual inspection in light and dark modes.
