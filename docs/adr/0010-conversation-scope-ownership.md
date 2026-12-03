# ADR-0010: Conversation Scope Owned by the Key-Declaring Layer

## Status
Accepted (2026-12-03)

## Context
Interactive Q&A and data-query **Workflows** routinely involve multi-turn follow-ups ("what about the week before?", "break that down by channel") across both inbound webhook **Triggers** and polling fan-out **Workflows** (such as a scheduled watcher that fetches a batch of IM messages and dispatches each message via `foreach` + **Sub-workflow Call**). Meanwhile, [CONTEXT.md](../../CONTEXT.md) defines **Run Context** as isolated working memory for a single **Workflow** execution.

If only top-level **Triggers** could own a **Conversation**, polling fan-out patterns could neither isolate per-chat histories nor distinguish per-sender **Actors**. Conversely, mutating **Workflow State** across runs would violate **Run Context** isolation.

## Decision
1. **Dedicated `Conversation` Concept**: Separate **Conversation** from **Run Context**, **Workflow State**, and **Checkpoints** as a bounded, expiring sequence of completed turns stored per `(workspace, owner_workflow, conversation_key)`.
2. **Scope Owned by the Key-Declaring Layer**: A **Workflow** opts in by declaring a `conversation:` policy (`max_turns`, `ttl`, `max_chars`) in frontmatter. Callers supply the runtime key: a `webhook` **Trigger**, a `workflow` **Action Step** (for polling fan-out), `POST /api/v1/runs`, or the Studio Test Runner chat mode. Whichever layer declares the key owns the **Conversation** scope; nested **Sub-workflow Calls** without their own key inherit the caller's **Conversation** **read-only**.
3. **Structured Turn Append on Success Only**: The engine appends a turn (`input` + declared `output`, or `{text}` when `output_schema` is absent) exclusively when the owner run finishes as `Completed` and passes `output_schema` validation. Authors carry structured parameters forward (such as `time_range` or executed `sql`) by declaring them in `output_schema`. Failed, `Rejected`, and `Cancelled` runs never append.
4. **FIFO Serialization per Key**: Concurrent runs sharing the same `(workspace, workflow, key)` queue (`RunStatus::Queued`) and execute strictly FIFO so turn `N+1` always sees turn `N`; distinct keys execute concurrently.
5. **Narrowing-Only Actor Overrides**: A `workflow` step may also supply an `actor:` override (e.g., `{{item.sender}}`), but the callee's own `allowed_actors` check runs before execution, ensuring an override can only narrow access.

## Alternatives Considered
- **Caller-assembled raw message log passed in `input`**: Rejected because raw message logs drop structured query parameters (`time_range`, `sql`) and force every caller/polling script to re-implement TTL, truncation, and concurrency locking.
- **Cross-run persistent `Workflow State`**: Rejected because it conflates single-run routing facts with multi-turn conversational history and breaks **Run Context** isolation.
- **Built-in IM Trigger adapters (WeCom/Lark/Slack inside the engine)**: Rejected to avoid embedding enterprise-specific IM protocols and polling quirks in `marklet-core`; deferred outside the core engine.

## Consequences
- Both push-based webhook **Workflows** and polling `foreach` watcher **Workflows** share identical multi-turn **Conversation** and **Actor** semantics without IM-specific code in the engine.
- Follow-up accuracy depends on putting carryover query parameters into the **Workflow**'s `output_schema`.
- Implementation specs: [docs/specs/phase-6-data-query.md](../specs/phase-6-data-query.md) (**Actor**) and [docs/specs/phase-8-conversation.md](../specs/phase-8-conversation.md) (**Conversation**)
