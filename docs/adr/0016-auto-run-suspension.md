# ADR-0016: Auto-run Suspension After Repeated Failures

## Status
Accepted (2026-12-09) — not yet implemented.

## Context
- Desktop notifications are planned by the UI process (`src/lib/systemNotifications.ts`). `shouldNotifyFailedRun` notifies for every top-level, non-`debug` / non-`eval` Run whose status is `failed` — one notification per Run, with no per-Workflow collapsing.
- A broken Workflow on a frequent **Schedule** (e.g. every 5 minutes) therefore keeps firing unattended overnight: one notification per failure, plus repeated token spend and repeated calls to external systems.
- "Re-run with same input" already exists on the Run detail page (`src/pages/SessionsPage.tsx`).
- `schedule.enabled` lives in the Git-tracked Workflow file.

## Decision
1. **Scope**: top-level Runs of a Workflow whose **Run Origin** is `schedule`, `webhook`, or `file_watch`.
2. **What counts as a failure**: only `Failed` Runs, including **Run Recovery** failures (`replay_diverged`, `interrupted_side_effect_unknown`, see [ADR-0015](./0015-run-recovery-via-journal-replay.md)). `Rejected` (including **Approval Gate** expiry) and `Cancelled` do not count: they reflect a person's decision or an expired wait, not a broken Workflow.
3. **Suspension**: after 3 consecutive failed automatic Runs, the Workflow's **Auto-run** (its **Schedule** and **Triggers**) is placed under **Auto-run Suspension**.
4. **Notifications**: the first failure of a streak notifies; later failures in the same streak do not; the suspension itself notifies once.
5. **Lifting**: only a person lifts a suspension — by resuming it in the UI, or by a successful manual Run of the Workflow. Either one resets the failure count.
6. **Storage**: suspension state is machine-local runtime state in `<marklet_home>/state.db`. It is never written back to `schedule.enabled` or any other workspace file.

## Alternatives Considered
- **Collapse notifications only, keep firing**: Rejected; a broken Workflow would keep spending tokens and hitting external systems while nobody is watching.
- **Keep the status quo**: Rejected for the same reason, plus notification flooding.
- **Writing `schedule.enabled: false` into the Workflow file**: Rejected; machine-local runtime conditions must not modify Git-tracked files (same reasoning as `<marklet_home>/config/networks.yaml` in [ADR-0014](./0014-network-gated-schedules.md)).
- **Counting `Rejected` / `Cancelled` toward the streak**: Rejected; they are not evidence that the Workflow is broken.

## Consequences
- Failure notifications become streak-aware per Workflow instead of strictly one per failed Run.
- Overview **Auto-run health** and the Workflows **Auto-run** column need to surface suspensions and offer a resume action.
- How inbound `webhook` requests and `file_watch` events are handled while suspended, whether the threshold of 3 becomes configurable, and exact UI placement are left to a future implementation spec.
