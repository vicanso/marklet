# ADR-0018: Published Workflows over an Isolated Dual-Protocol Gateway and Store-and-Forward Relay

## Status
Accepted (2026-12-20).

## Context
- Each operator runs Marklet locally on their own machine (`127.0.0.1` daemon in `crates/marklet-daemon/src/lib.rs`, with unauthenticated local management routes `/api/v1/*` in `crates/marklet-daemon/src/routes.rs`).
- `check_actor_allowed` (`crates/marklet-core/src/config/actors.rs`) permits all **Actors** when `allowed_actors` is empty so private local **Workflows** work out of the box, while inbound `webhook` **Triggers** return `202 Accepted` fire-and-forget without capability discovery or result delivery.
- In team settings where each person runs their own agents and personal **Workflows**, external callers need two distinct interaction shapes: synchronous tool-style queries from existing MCP clients, and long-running asynchronous delegations that may pause for the local operator's judgment or arrive while the operator's laptop is offline.

## Decision
1. **Isolated External Gateway vs. Local Management Plane**: Keep `/api/v1/*` bound exclusively to `127.0.0.1` for the local workbench and CLI. Serve external collaboration through a separate protocol-agnostic gateway boundary — supporting both an inbound listener (for LAN / mesh networks) and an outbound tunnel to a **Relay** — where every external request authenticates to a non-`local` named **Actor**.
2. **Default-Deny `Published Workflow` Contract**: **Workflows** remain private to the local workbench by default, regardless of `allowed_actors`. A **Workflow** becomes externally visible and callable only when explicitly declared as a **Published Workflow** ([CONTEXT.md](../../CONTEXT.md)) with `description`, `input_schema`, `output_schema` ([ADR-0005](./0005-workflow-output-contract.md)), and non-empty `allowed_actors`.
3. **Dual-Protocol Split by Pause Capability (MCP Server + A2A)**: One shared gateway core (`Authentication -> Actor Resolution -> Published Contract -> Run Dispatch`) backs two protocol adapters:
   - **MCP Server**: exposes only **Published Workflows** statically proven not to pause for the local operator (no `require_approval` tools and no **Human Input Steps**), fitting MCP's short-timeout synchronous tool-call model.
   - **A2A (Agent2Agent)**: exposes **Published Workflows** — including long-running or operator-gated ones — as asynchronous tasks mapped onto Marklet's existing `RunStatus` lifecycle, `RunEvent` stream, **Conversation** keys, and **Run Recovery** ([ADR-0015](./0015-run-recovery-via-journal-replay.md)).
4. **Local-Operator-Only Pauses and `Conversation`-Based Caller Clarification**: **Approval Gates** and **Human Input Steps** belong exclusively to the local operator ([CONTEXT.md](../../CONTEXT.md)); external callers cannot approve or submit them and observe the task as `working` while waiting on the operator. When a **Published Workflow** needs supplemental input from the caller, it completes the current **Run** with a structured clarification output and continues on the next turn via **Conversation** ([ADR-0010](./0010-conversation-scope-ownership.md)) rather than holding an unfinished **Run** open for an external party.
5. **Store-and-Forward `Relay` Without Cloud Execution**: A team **Relay** ([CONTEXT.md](../../CONTEXT.md)) acts solely as an authenticated reverse tunnel and expiring asynchronous request inbox. Workflow execution, secrets, and **Connections** stay 100% on the operator's machine ([ADR-0014](./0014-network-gated-schedules.md)). While the operator's workbench is offline, synchronous MCP calls fail fast as offline, whereas asynchronous A2A requests queue in the **Relay** inbox until the local daemon reconnects and pulls them for local execution.

## Alternatives Considered
- **Reusing the existing daemon HTTP port and inferring external visibility from `allowed_actors`**: Rejected; risks exposing `/api/v1/*` management routes on external interfaces and accidentally publishing private local **Workflows**.
- **Bus-only collaboration (IM / issue comments only) or A2A-only exposure**: Bus-only loses structured input/output contracts; A2A-only prevents existing MCP-capable desktop and coding agents from calling read-only **Published Workflows** without custom adapters.
- **Adding `recipient: caller` to `Human Input Step` to pause mid-run for remote callers**: Rejected; blurs local operator authority over pauses and allows unresponsive remote agents to accumulate unfinished **Run Journals** in `<marklet_home>/state.db`.
- **Exposing operator-gated `Published Workflows` as synchronous MCP tools**: Rejected; human wait windows (24h default, 7d max per [ADR-0015](./0015-run-recovery-via-journal-replay.md)) exceed MCP client tool-call timeouts.
- **Cloud-hosted `Relay` executing replicas of pure Workflows while offline**: Rejected; requires syncing personal secrets, models, and intranet **Connections** off-device, turning a local-first workbench into a multi-tenant cloud runner.

## Consequences
- An initial delivery can ship the shared external gateway core with the MCP Server adapter first and add the A2A adapter later without changing `marklet-core` execution or **Run Recovery** semantics.
- Operator triage views (`Overview`, sidebar, and tray attention queues) should default to cross-workspace aggregation with workspace and **Actor** attribution so external delegations are visible regardless of which workspace is currently active in the editor.
- Exact frontmatter syntax for publishing a **Workflow**, **Actor** credential management, **Relay** wire protocol, and A2A task/artifact schema mapping are left to a future implementation spec.
