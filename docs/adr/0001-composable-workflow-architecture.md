# 0001 Composable Workflow Architecture

Status: accepted

Marklet standardizes on uniform composable **Workflows** (`Sub-workflow Call` with static or dynamic dispatch), scoped **Run Contexts** (`Evidence Log` + `Workflow State`), **Fan-out** collection iteration, per-loop **Loop Budgets** with graceful fallback, and Turso-backed **Checkpoints** committed only after downstream handling succeeds, paired with an **Approval Gate** before external side effects.

## Considered Options

- **Fixed two-layer Router → Playbook model**: simpler upfront, but prevents scenarios from composing each other (e.g., issue triage invoking Jira lookup mid-loop, or requirement analysis invoking diagram generation) without duplicating steps or hiding orchestration inside custom scripts.
- **Global shared blackboard across nested calls**: reduces explicit parameter passing, but retries, errors, and intermediate chatter from child sub-workflows pollute sibling steps and break standalone testability.
- **Tool-only external cursors without engine Checkpoints**: keeps the engine stateless, but snapshot polling flags (such as `--all --limit N`) cause duplicate runs, failed mid-run items lose cursor position, and every new polling source must re-implement deduplication.

## Consequences

- Every `.md` workflow remains self-contained and independently runnable while freely calling other workflows inside bounded recursion (`max_depth`) and per-loop iteration caps (`max_visits` / `on_limit`).
- Child `Sub-workflow Call` runs record their own `RunRecord` linked via `parent_trace_id`, so tokens and step traces stay accurate without double-counting on the parent step.
- Polling workflows can safely pair deterministic zero-Token trigger filters with `Fan-out` + `Checkpoint` keys committed only on completion.
