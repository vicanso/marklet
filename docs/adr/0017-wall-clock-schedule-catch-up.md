# ADR-0017: Wall-Clock Schedule Catch-Up

## Status
Accepted (2026-12-09) — not yet implemented. Amends Decision 4 of [ADR-0014](./0014-network-gated-schedules.md).

## Context
- The scheduler keeps last-fire state only in memory (`last_interval_fire: HashMap<_, Instant>` and `last_cron_minute` in `crates/marklet-daemon/src/triggers_and_scheduler.rs`).
- After a daemon restart, an `every` rule seeds its clock with "now" on first observation and waits a full interval before firing (e.g. `every: 6h` first fires 6 hours after launch).
- `Instant` is monotonic and, on macOS, does not advance while the system sleeps, so a lid-closed night stretches an interval by the sleep duration instead of making it overdue. ADR-0014's overdue-`every` catch-up therefore only holds while the machine is awake but off the required network.
- Cron rules skip missed minutes (ADR-0014 Decision 4), so a `0 9 * * *` report is lost for the day when the laptop is opened at 9:30.

## Decision
1. **Persisted wall-clock last fire**: each **Schedule Rule**'s last fire time is persisted as absolute wall-clock time in `<marklet_home>/state.db`, surviving daemon restarts and system sleep.
2. **`every` catch-up**: when the wall-clock time since the last fire reaches the interval, the rule fires once immediately — no matter how many intervals were missed — and continues its cadence from that fire.
3. **Optional cron catch-up**: a new optional **Schedule** field `catch_up: true` (default off, preserving ADR-0014's skip semantics). When on and at least one cron slot was missed since the last fire, the Workflow fires once on start / wake, no matter how many slots were missed.
4. **Rule windows still govern**: a catch-up fire happens only if the current time still falls inside a matching **Schedule Rule** (first matching rule wins). For example, a "weekdays 9–18, every 30m" rule does not catch up when the machine wakes at 20:00.
5. **Network gate composition**: when `schedule.network` is set, a pending catch-up fires once the network profile matches, still subject to the rule window.

## Alternatives Considered
- **Fix only `every`, keep cron skip**: Rejected; daily morning cron jobs are the most common loss on laptops.
- **Default-on cron catch-up**: Rejected; it would silently change ADR-0014 semantics for existing Workflows.
- **Firing once per missed slot**: Rejected; it bursts after long sleeps.
- **Keep the status quo**: Rejected; the `every` behavior after restart and sleep is effectively a bug.

## Consequences
- ADR-0014 Decision 4 is amended: cron still skips missed minutes by default, with opt-in `catch_up`.
- `catch_up` needs full-stack schema parity (Rust config, TypeScript types, Markdown serializer, visual Schedule Editor) per `docs/specs/README.md` Global Convention 4.
- Behavior when a rule has no persisted last fire yet is left to a future implementation spec.
