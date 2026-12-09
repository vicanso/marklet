# ADR-0015: Run Recovery via Run Journal Replay

## Status
Accepted (2026-12-09) — not yet implemented.

## Context
Marklet's primary usage is unattended automation on the operator's own machine (**Schedules**, `webhook` / `file_watch` **Triggers**, system tray). Runs that pause for a person cannot survive that usage today:

- **Approval Gate** waits are hard-coded to 5 minutes (`approval_timeout_ms: 300_000` in the daemon, the CLI, and the native bridge). Expiry already marks the approval `expired` (`decided_by: system:timeout`) and ends the run as `Rejected`.
- **Human Input Steps** without a `timeout` fall back to the same 5 minutes, and step `timeout` is capped at 24h. A timeout fails the step with `human_input_timeout`, which `on_error` can route.
- Workflow-level `timeout` is a wall-clock watchdog started at run start, so time spent waiting on a person counts against it.
- Pending approvals and inputs exist only in memory. On daemon start, `recover_orphaned_runs` marks every `queued`, `running`, `waiting_approval`, and `waiting_input` run `Failed` ("Interrupted by daemon restart").
- Existing traces cannot rebuild a run: `ToolCallTrace` keeps only `output_summary`, `run_steps` rows are written when a step finishes, and LLM tool-loop turns are not persisted.
- Without a healthy daemon, `marklet run` executes in-process (`cli-direct`) against the same `<marklet_home>/state.db`, so a daemon that starts meanwhile treats a live CLI run as orphaned.

The most common pause — an **Approval Gate** inside an **LLM Step**'s tool loop (e.g. `after_sale_qa` → `crm.issue_refund`) — happens mid-step, not at a step boundary.

## Decision
1. **Waiting windows**
   - **Approval Gate** deadline defaults to 24h and can be overridden per tool with `approval_timeout` (maximum 7 days). Expiry keeps today's semantics — approval `expired`, run `Rejected`, never routed through `on_error` — and additionally posts a system notification.
   - A **Human Input Step** without `timeout` defaults to 24h; `type: input` steps accept `timeout` up to 7 days (all other steps stay capped at 24h). Timeout keeps today's semantics: the step fails with `human_input_timeout`, routable via `on_error`.
2. **Time accounting**
   - Pause deadlines (approval `expires_at`, input-step `timeout`) are absolute wall-clock and keep elapsing while the daemon is down. A pause found past its deadline during **Run Recovery** resolves as expired / timed out immediately and is not re-armed.
   - Workflow `timeout` and non-input step `timeout` measure active execution time only, excluding human waits and daemon downtime. **Run Recovery** continues from the accumulated execution time recorded in the **Run Journal**.
3. **Run Journal**
   - Every non-deterministic call is persisted when it completes, with its full raw (unredacted) result: LLM calls (each tool-loop turn included), tool calls (including **Connection Tools**, KV, **Knowledge Base**, and **Built-in Tools** such as `builtin.now`), **Sub-workflow Call** results, **Human Input Step** submissions, and **Approval Gate** decisions.
   - Entries are keyed by deterministic call position (step-id path / **Fan-out** item index / attempt / call sequence), not by time order, so **Fan-out** concurrency and **Parallel Groups** replay correctly.
   - The journal exists only while a Run is unfinished: it is deleted when the root Run reaches `Completed`, `Failed`, `Rejected`, or `Cancelled`, together with its child Runs' journals. It is not readable by **Workflows** and not shown in the UI.
   - Test Case runs (ephemeral in-memory store) and `eval` runs write no journal and are not recovered. All other **Run Origins** are journaled.
4. **Coverage**: every pause position is recoverable — **Approval Gates** on `tool` steps, **Approval Gates** inside LLM tool loops, **Human Input Steps**, and any of these inside **Fan-out** items, **Parallel Group** members, or **Sub-workflow Calls**.
5. **Replay mechanism**: **Run Recovery** re-executes the Run from the start against the current workspace files. Calls found in the **Run Journal** return their recorded results without executing. On reaching the pause, the same approval / input request ID is re-armed. **Workflow State**, the **Evidence Log**, **Checkpoints**, and **Token Budget** counters are rebuilt by the replay itself rather than serialized.
6. **Divergence**: definitions are not pinned. Replay stops — without issuing any real call — and fails the Run with `replay_diverged` (naming the position) when, before reaching the journaled frontier, it needs a call position that has no journal entry, finds a journal entry of a different kind, or re-arms an approval whose tool or arguments differ from the persisted approval record. A content hash of the definitions is captured at run start; if it differs at recovery, the approval / input UI shows that the workflow was modified since it paused. Steps after the pause run under the current definitions.
7. **Recovery by run status**
   - `waiting_approval`, `waiting_input`, and `running` Runs are recovered by replay.
   - Calls in flight at interruption (started, no journal entry) are re-issued when retry-safe (LLM calls and calls not classified as side effects by `is_side_effect_tool_call`; in-flight **Sub-workflow Calls** recover recursively through their child Run). If any in-flight call is side-effecting, the Run fails with `interrupted_side_effect_unknown`, naming that call.
   - `queued` Runs are re-enqueued in their original FIFO order.
   - System sleep does not kill the process; calls that time out after wake are handled by the existing `retry` / `timeout` / `on_error` modifiers and are out of scope.
8. **Executor lease**: every unfinished Run records an executor ID and a periodically renewed heartbeat (for example, renewed every 10s and considered expired after 30s; exact values belong to the implementation spec). The daemon adopts only Runs whose lease has expired. `cli-direct` Runs are never recovered: once their lease expires they are marked `Failed` as not resumable. Ctrl-C in the CLI cancels the Run (`Cancelled`). No multi-daemon design is added beyond what the lease already provides.
9. **Recovery events on the Run**: every **Run Recovery** is recorded on the Run itself (when it happened and how many times) and kept with the Run's history, unlike the **Run Journal**, which is deleted when the Run ends. The Run detail Execution view uses these records to show where execution resumed.

## Alternatives Considered
- **Snapshot at pause points**: Rejected; serializing the full execution frame requires rewriting the async, recursive, concurrent runner (`crates/marklet-core/src/engine/runner`, ~7.5k lines) into an explicit serializable state machine.
- **Pinning definitions at run start**: Rejected; the snapshot surface (workflows, sub-workflows, Prompt Partials, tools, connections, models, actors) is broad and would copy secret-adjacent configuration into the run store.
- **Refusing recovery on any definition change**: Rejected; a typo fix would void an overnight wait.
- **Unbounded waits**: Rejected; stale side-effect requests (e.g. a refund approved days later on stale data) would pile up.
- **Keeping the 5-minute default and only making it configurable**: Rejected; it contradicts unattended usage.
- **Unifying input-step timeouts with approval expiry (`Rejected`)**: Rejected; a Human Input Step does not guard a side effect, and routing its timeout through `on_error` to a fallback is useful.
- **Re-executing in-flight side-effecting calls**: Rejected; risks duplicate refunds or messages.
- **Daemon adopting `cli-direct` Runs**: Rejected; CLI `--workspace` may point at unregistered paths, and offline operators do not expect background continuation.
- **Retaining journals with run history** (for "rerun from step" or exact replay debugging): Deferred; the journal layout would not change, only its cleanup timing.

## Consequences
- Supersedes the Phase 3 position that pending runs stay in memory with an explicit restart warning (Master Decision #17 and the "Resumable runs across daemon restart" deferral in `docs/specs/README.md`). Until implemented, current behavior remains.
- `recover_orphaned_runs` is replaced by lease-based adoption, which also stops the daemon from failing a live `cli-direct` run.
- Every call exit gains a journal-lookup interception, analogous to the sealed-test **Mock** interception.
- New runtime error codes: `replay_diverged`, `interrupted_side_effect_unknown`.
- **Approval Gate** expiry ends the Run as `Rejected`, but the current failure notification path only covers `failed` Runs (`shouldNotifyFailedRun` in `src/lib/systemNotifications.ts`), so the expiry notification in Decision 1 needs its own notification path.
- Exact schema, the `approval_timeout` field wiring, API / UI changes, and acceptance tests are left to a future implementation spec.
