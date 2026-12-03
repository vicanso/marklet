# ADR-0011: Eval Suites Separate from Sealed Test Cases

## Status
Accepted (2026-12-03)

## Context
[ADR-0008](./0008-sealed-by-default-workflow-tests.md) established **Test Cases** (`workflows/<name>.test.yaml`) as sealed-by-default, deterministic structural regression checks that run automatically on **Workflow** save and verify execution paths, branch choices, approvals, and schemas using mocked LLM and tool responses.

Q&A and data-query **Workflows**, however, also fail semantically when models, prompts, SQL instructions, or **Knowledge Base** documents change ("does the workflow still cite the right policy doc?", "does the generated SQL produce 37?"). Measuring answer quality requires live LLMs and live read retrieval, which is slower, costs tokens, and has non-deterministic phrasing.

## Decision
1. **Separate `Eval Suite` Artifact (`workflows/<name>.eval.yaml`)**: Keep **Test Cases** strictly for sealed structural verification and introduce **Eval Suites** for live answer-quality evaluation.
2. **Real Reads, Intercepted Side Effects**: An **Eval Suite** executes real `llm` steps and real read-only tools / **Connection** reads, while **intercepting** side-effecting calls (`require_approval: true` tools and `read_write` **Connection** operations): the engine skips their **Approval Gate** and execution, records the call and arguments for assertion (`side_effect_args`), and returns `{ "marklet_eval_blocked": true }` so downstream synthesis and reply formatting can still be evaluated safely.
3. **On-Demand Execution Only**: **Eval Suites** run manually via CLI (`marklet eval`) / CI or Studio UI and never trigger automatically on **Workflow** save. Their runs and token usage are recorded separately (`origin: eval`) so they do not pollute production `Runs` lists or **Workflow Token Budgets**.
4. **Deterministic Assertions First, Optional Judge**: Assertions prioritize deterministic checks on **Citations** (`citations_include`), SQL execution results (`sql_result`), intercepted arguments (`side_effect_args`), and output text/fields before optional LLM rubric scoring (`judge`).
5. **Persistent Run Comparison**: Retain recent **Eval Suite** summaries (up to 20 per **Workflow**) to surface per-case regressions (`pass -> fail`) and fixes (`fail -> pass`) across model or prompt revisions.

## Alternatives Considered
- **Extending `workflows/<name>.test.yaml` with `allow_real_llm: true` and quality assertions**: Rejected because **Test Cases** auto-run on save and pledge deterministic structural verification; mixing live non-deterministic scoring into the same file and runner would make save-time checks slow, costly, and flaky.

## Consequences
- **Test Cases** remain fast, zero-cost, and deterministic; **Eval Suites** evolve freely for model comparison, prompt iteration, and **Knowledge Gap** closure without risking side effects or breaking save-time workflow editing.
- Implementation spec: [docs/specs/phase-9-evals-and-feedback.md](../specs/phase-9-evals-and-feedback.md)
