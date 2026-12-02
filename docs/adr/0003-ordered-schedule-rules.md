# ADR-0003: Ordered First-Match Schedule Rules

## Status
Accepted (2026-12-02)
Partially superseded by ADR-0007 (Scheduled Jobs removed; Schedules attach to Workflows only)

## Context
Users run automated **Workflows** and **Scheduled Jobs** whose ideal polling cadence varies by time of day and day of week—for example, polling a team chat every `10s` during work hours (`08:00–18:00`), slowing down to every `5m` overnight or on weekends, or pausing completely outside business hours. A single static interval or 5-field cron expression cannot cleanly express multi-tier cadences, cross-midnight windows, or per-window input adjustments across both Markdown workflow frontmatter and `config/schedules.yaml`.

## Decision
1. **Ordered First-Match `Schedule Rules`**: A **Schedule** holds an ordered list of **Schedule Rules** evaluated top-to-bottom in **local machine time**. The first rule whose optional weekday (`days`) and half-open time-window (`[start, end)`) constraints match the current local clock governs execution; if no rule matches, the Schedule stays idle until the next matching window.
2. **Half-Open Time Windows with Cross-Midnight Support**: Each time window uses `[start, end)` semantics (`start <= now < end`) so adjacent windows (such as `08:00–18:00` and `18:00–08:00`) never overlap or leave a gap. When `start > end` (e.g., `22:00–06:00`), the window wraps cleanly across midnight.
3. **Optional Per-Rule Input Overrides**: A Schedule Rule may specify shallow `input` overrides merged over the Schedule's base `input` (and Workflow `input_schema` defaults), letting peak and off-peak windows tune parameters without duplicating the Workflow or Scheduled Job.
4. **Shared `last_fire` Clock Across Rule Transitions**: The daemon tracks a single `last_fire` timestamp per Workflow or Scheduled Job across rule boundaries rather than per-rule timers, preventing spurious burst fires when crossing from one window into another while honoring the active rule's cadence immediately.
5. **100% Backward Compatibility**: Existing single-expression shorthand (`schedule: "every 5m"` or `schedule: "0 9 * * 1-5"`) and detailed `{ every | cron, enabled, input }` declarations remain fully supported and normalize internally into an equivalent single-rule Schedule.

## Alternatives Considered
- **Additive union triggers (crontab-style independent timers)**: Rejected because overlapping rules fire concurrently or double-trigger during active windows, and expressing an off-peak fallback requires error-prone manual complement math (e.g., splitting `18:00–24:00` and `00:00–08:00` plus weekend exceptions) every time work hours change.

## Consequences
- Users can author readable, top-to-bottom cadence policies (specific work-hour rules first, optional catch-all fallback last) identically for both Workflows and Scheduled Jobs.
- Next-run calculation and live UI summaries can identify the currently active Schedule Rule, its cadence, and when the next window transition occurs.
- Local machine time keeps daily schedules intuitive for desktop users without requiring manual UTC offset conversion, while DST transitions rely on standard local wall-clock matching.
