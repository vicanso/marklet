# ADR-0008: Sealed-by-Default Workflow Test Cases

## Status
Accepted (2026-12-02)

## Context
Composable **Workflows** allow shared sub-workflows to serve multiple callers, increasing regression risk when a shared callee changes. Previously, testability relied on ad hoc script flags and schema-guessing LLM mocks without declarative workflow assertions.

## Decision
1. **Declarative Test Cases (`workflows/<name>.test.yaml`)**: A **Test Case** pairs an `input` with **Mocks** (keyed by tool name, `llm` step id, sub-workflow name, or **Human Input Step** id, returning a value or error) and assertions (`equals`, `contains`, `matches`, JSON path).
2. **Trace-to-Test Generation**: Run details expose `"Save as test case"`, generating a **Test Case** from a recorded trace with every observed tool call and LLM output written as a **Mock**. Generated assertions verify structural invariants — execution path (step order and matched `branch` cases), final `output_schema` conformance (when declared), and whether approvals occurred — omitting brittle exact-text checks by default.
3. **Sealed-by-Default Isolation**:
   - Side-effecting tools (`require_approval: true`): always refused when unmocked (cannot be overridden).
   - Read-only tools: refused unless listed in `allow_real`.
   - `llm` steps: refused unless `allow_real_llm: true` (real tokens charged to **Token Budget**).
   - **Sub-workflow Calls**: execute for real with parent **Mocks** propagated down, unless replaced by name in **Mocks**.
   - **Human Input Steps**: must be mocked.
   - **Approval Gates**: never block in tests, though assertions may verify that an approval would have been requested.
4. **Execution Triggers**: `marklet test [workflow]` executes tests in CLI/CI; saving a **Workflow** in the workbench automatically runs **Test Cases** of all direct and transitive callers; `marklet validate` remains purely static.

## Alternatives Considered
- **Allow read-only tools to run for real by default**: Rejected because tests become flaky when external data changes.
- **Snapshot-only record/replay**: Rejected because raw snapshots are hard to mutate into edge cases and error paths.
- **Hand-written YAML tests only**: Rejected because authoring mocks from scratch raises too high a barrier for a user's first test.

## Consequences
- **Test Cases** are deterministic and safe against accidental external side effects by default, giving immediate regression feedback across composed **Workflows**.
- Implementation spec: [docs/specs/phase-4-testing.md](../specs/phase-4-testing.md)
