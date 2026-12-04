# ADR-0012: Run as Sole User-Visible Execution Unit and Run Origin

## Status
Accepted (2026-12-04)

## Context
Three separate mechanisms for relating executions coexist in the engine and UI: `session_id` (grouping a parent run with its child runs, plus manual `"Session ID"` / `"Session Group ID"` inputs), `parent_trace_id` (the call tree created by **Sub-workflow Calls**), and `conversation_key` (**Conversation** turns). Exposing `Session` in the UI overlaps with call trees and **Conversations**, while its Chinese translation (`"会话"`) collides directly with **Conversation** (`"对话"`).

At the same time, iterative test executions launched from the workflow editor's Test Runner currently mix with production runs, polluting the Runs list and **Overview** metrics (including **Feedback** and **Knowledge Gaps**). Finally, introducing a provenance concept under the name `"Run Source"` would collide with **Source** (`CONTEXT.md`), which already names retrieved data records cited by **Citations**.

## Decision
1. **Run as the Sole User-Visible Unit**: Retire `Session` (`"会话"`) from all UI and CLI user-facing copy. **Run** is the only execution unit presented to users. Remove the `"Session ID"` field from the Test Runner and `"Session Group ID"` from the New Run dialog; multi-turn continuity uses **Conversation** (`"对话"`) exclusively (via Chat mode or Advanced `conversation.key`). Rename CLI `marklet sessions` to `marklet runs`, keeping `sessions` as a deprecated alias. Internal `session_id` remains an implementation detail in storage and events for now.
2. **Introduce Run Origin**: Formalize **Run Origin** (`RunOrigin { kind, trigger_id }`) with eight canonical `kind` values:
   - `manual` (手动; includes Quick Run presets and the New Run dialog)
   - `debug` (调试; runs and Chat turns launched from the editor Test Runner)
   - `schedule` (定时)
   - `webhook`
   - `file_watch` (文件监听)
   - `api` (API/CLI)
   - `workflow_call` (上游调用; child **Runs** created by a **Sub-workflow Call**, linked via `parent_trace_id`)
   - `eval` (评测; **Eval Suite** runs per [ADR-0011](./0011-eval-suites-separate-from-tests.md))
3. **Top-Level List & Isolation Rules**:
   - The Runs list displays top-level **Runs** only by default; child **Runs** appear in the parent run's execution call tree, and filtering by any **Run Origin** returns the root **Runs** of matching call trees.
   - `debug` and `eval` **Runs** are excluded from the default Runs list and **Overview** statistics; `debug` **Runs** remain inspectable when explicitly filtered.

## Alternatives Considered
- **Keep manual grouping as `"Run Group"`**: Rejected because no concrete user scenario requires a third user-visible grouping concept alongside **Sub-workflow Call** trees and **Conversations**.
- **Name the provenance concept `"Run Source"`**: Rejected because **Source** is already a canonical glossary term for retrieved citable data.
- **Record editor Test Runner runs as `manual`**: Rejected because repeated authoring runs contaminate production run history, **Knowledge Gaps**, and **Overview** analytics.

## Consequences
- Existing `origin` kinds (`manual`, `schedule`, `webhook`, `file_watch`, `api`, `eval`) remain valid alongside the newly formalized `debug` and `workflow_call` kinds; legacy records lacking `origin` default to `manual`.
- Refines [ADR-0011](./0011-eval-suites-separate-from-tests.md) §3 by treating `origin: eval` as one canonical value within **Run Origin**.
- Retiring `Session` at the UI/CLI boundary avoids an immediate breaking SQLite/engine `session_id` schema removal while giving authors a single, consistent mental model.
- Implementation spec: [docs/specs/phase-10-ux-overhaul.md](../specs/phase-10-ux-overhaul.md)
