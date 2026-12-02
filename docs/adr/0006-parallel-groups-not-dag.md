# ADR-0006: Bounded Concurrency via Fan-out and Parallel Groups, Not a DAG

## Status
Accepted (2026-12-02)

## Context
Both **Fan-out** iterations and independent heterogeneous gather steps (such as codebase search, service log queries, and Jira lookup in `issue_triage_loop`) ran sequentially, multiplying latency without a deterministic rule for concurrent **Run Context** updates.

## Decision
1. **Bounded Fan-out Concurrency**: `foreach` gains `concurrency: N` (default `1`). Items execute concurrently while results aggregate in original order; **Checkpoints** commit per item immediately upon success; `set_state` and `append_context` execute once after aggregation; multiple **Approval Gates** may pend simultaneously; any rejection or cancellation cancels in-flight items and ends the run.
2. **Parallel Group (`parallel: <name>`)**: Consecutive **Action Steps** sharing a `parallel` group name form a **Parallel Group** under nine invariants:
   1. Only consecutive steps may share a `parallel` name (non-consecutive reuse is a static error).
   2. Only **Action Steps** may belong to a group.
   3. Jumps may target only the first member; after the group completes, control continues after the last member.
   4. Group members cannot declare `next` or `terminal`.
   5. Group members cannot reference sibling members' `steps.*` outputs (static error).
   6. `set_state` and `append_context` commit in declaration order once all members finish; two members writing the same **Workflow State** key is a static error.
   7. If a member fails, sibling members finish and record their outputs, then the first failed member in declaration order routes via its `on_error` (or fails the run if unset).
   8. **Approval Gate** rejection or run cancellation immediately cancels sibling members and ends the run.
   9. `max_visits` and `on_limit` are valid only on the first member and govern the entire group (e.g., `search_codebase`, `query_logs`, and `maybe_lookup_jira` in `parallel: gather`, with `evaluate` looping back to `search_codebase`).

## Alternatives Considered
- **Full DAG with `needs:` dependencies**: Rejected because it replaces Marklet's linear step + `branch`/`next` jump + **Loop Budget** control-flow model.
- **Fan-out concurrency only**: Rejected because independent heterogeneous gather steps are common across diagnostic and research **Workflows**.

## Consequences
- Preserves linear Markdown readability and **Run Context** determinism while cutting latency in fan-out and multi-source gather stages.
- Implementation spec: [docs/specs/phase-2-composition.md](../specs/phase-2-composition.md)
