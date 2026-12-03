# ADR-0009: Connections as a Rust-Brokered Capability Layer

## Status
Accepted (2026-12-03)

## Context
Marklet's target expands to general-purpose Q&A and data-query **Workflows** under a deterministic-first positioning with constrained LLM tool use (option C): orchestration stays in explicit Markdown steps while `llm` steps call scoped tools and sub-workflows within **Loop Budgets**, **Token Budgets**, and **Approval Gates**. The prioritized external systems are HTTP/REST APIs, SQL databases, **Knowledge Bases**, IM channels, local files, and logs/code.

Currently, the **Sandbox Runtime** exposes only `ctx.env`, allowlisted `fetch`, `ctx.hash`, and `ctx.log`, with no SQL access, no file access, no knowledge retrieval, and no persistent scratch storage, forcing authors into `Host Runtime` shell wrappers with duplicated secret handling and zero structural guardrails.

## Decision
1. **Three-Layer Brokered Access**:
   - **Connection Layer (`config/connections.yaml`, `config/connections/*.yaml`)**: Workspace-declared, named, policy-bounded **Connections** of kind `http`, `sql`, `files`, and `knowledge`, defaulting to `access: read` and unifying secrets (`SecretResolver`), host allowlists, row/byte/time caps, and trace redaction (`SecretRedactor`).
   - **Declarative Tools & Connection Tools**: Declarative `type: sql` and connection-bound `type: http` tools plus auto-derived **Connection Tools** (`<connection>.<op>`) expose capabilities to steps and LLMs without custom code.
   - **Sandbox `ctx` Layer**: **TypeScript Tools** in `Sandbox Runtime` obtain typed handles (`ctx.conn(name)`) over the same workspace **Connections** (explicitly declared via `connections:` on the tool), rather than raw sockets or filesystem descriptors.
2. **Rust-Mediated IO Only**: The **Sandbox Runtime** never receives raw filesystem, network, or subprocess handles. Rust enforces every policy check, read-only transaction guard, path canonicalization, and secret redaction across CLI, daemon, and native runtimes.
3. **Strict `ctx` Boundary**: `ctx` exposes only brokered IO (`conn`, `kv`, allowlisted `fetch`), pure utilities (`hash`, `log`, `marklet:std/*`), and read-only execution metadata (`run`, `signal`). It deliberately omits **Workflow State** mutation, `ctx.callTool()`, and `ctx.llm()` so that state writes, **Token Budgets**, traces, and **Approval Gates** remain explicit in Markdown **Workflows**.
4. **Opt-In Guarded Ad-hoc Queries**: **Ad-hoc Queries** are disabled by default and enabled per `sql` **Connection** only on `access: read` with explicit table and column allowlists (omitted columns are completely invisible, never returned masked). Runtime execution enforces SQL AST validation (single read-only `SELECT` / `WITH` statement, no system catalogs or dangerous functions), forced `LIMIT`, read-only transactions, and statement timeouts, paired with a static requirement that any calling **Workflow** declare `allowed_actors`.

## Alternatives Considered
- **User-installed drivers inside `Host Runtime` only**: Rejected because it forfeits zero-dependency portability, bypasses **Connection** read-only/row-cap guarantees, and scatters secrets and connection strings across ad-hoc scripts.
- **MCP-only external access**: Rejected because running external MCP processes for basic SQL, HTTP APIs, CSV/Excel files, and local **Knowledge Bases** adds heavy operational overhead where local-first **Connections** suffice; MCP remains complementary for third-party integrations.
- **New tool types without a shared Connection layer**: Rejected because `type: sql`, `type: http`, and TS scripts would each duplicate credentials, timeouts, allowlists, and redaction.
- **Exposing `ctx.callTool()` and `ctx.llm()` inside TS tools**: Rejected because hidden nested tool/LLM calls inside scripts bypass **Approval Gate** visibility, step-level **Token Budgets**, and deterministic trace inspection.
- **Prompt-only SQL safety or row-level SQL rewriting**: Prompt-only safety cannot prevent destructive or unauthorized queries; dynamic row-level SQL predicate injection carries high complexity and dialect fragility for internal Q&A workloads and is deferred in favor of coarse-grained **Actor** allowlists (`allowed_actors`) plus column invisibility.

## Consequences
- One workspace policy point governs secrets, read-only guarantees, redaction, and **Source** attribution across declarative tools, **Connection Tools**, and sandboxed TS scripts.
- Sandbox scripts remain portable, deterministic, and dependency-free (`marklet:std/*` + relative workspace `.ts` imports, no npm).
- **Host Runtime** remains the escape hatch for arbitrary local CLIs and native packages, and in Phase 5 intentionally omits `ctx.conn` and `ctx.kv` (`run` and `signal` are provided).
- Implementation specs: [docs/specs/phase-5-connections-and-sandbox.md](../specs/phase-5-connections-and-sandbox.md), [docs/specs/phase-6-data-query.md](../specs/phase-6-data-query.md), and [docs/specs/phase-7-knowledge-and-citations.md](../specs/phase-7-knowledge-and-citations.md)
