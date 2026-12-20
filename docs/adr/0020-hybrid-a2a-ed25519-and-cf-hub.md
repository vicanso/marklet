# ADR-0020: Hybrid LAN-First A2A v1.0 Mesh with Ed25519 JWTs and Dual-Runtime Hub

## Status
Accepted (2026-12-20). Extends [ADR-0018](./0018-published-workflows-and-store-and-forward-relay.md).

## Context
- [ADR-0018](./0018-published-workflows-and-store-and-forward-relay.md) introduced an isolated external MCP + A2A gateway and a store-and-forward **Relay** authenticated via pre-shared static Bearer tokens, without direct LAN peer-to-peer routing, cryptographic peer identity, or outbound A2A calling from Marklet **Workflows**.
- Peer **Workflows** running across developer laptops and test nodes sit behind shifting NATs and private RFC1918 networks: routing same-LAN calls through a cloud relay adds latency and cost, while naive `192.168.x.x` direct POSTs risk private-IP collisions across separate networks (leaking plaintext prompts to unrelated local hosts and triggering permanent failures under non-retryable `4xx`/`5xx` rules).
- Furthermore, short-lived per-request JWTs (`exp = iat + 30s`) conflict with offline store-and-forward queues when replayed hours later, deleted-on-ack offline queues lose results if the target closes its laptop after completion, and off-the-shelf third-party A2A v1.0 / MCP clients cannot compute custom per-request `body_sha256` Ed25519 signatures.

## Decision
1. **Unified Hub Wire Protocol Across Cloudflare DO and Self-Hosted Rust `marklet relay`**: Define one WebSocket + HTTP Hub wire protocol implemented identically by a serverless Cloudflare Workers + single-namespace Durable Object (`cf-hub/`, using WebSocket Hibernation and built-in SQLite) and by Marklet's self-hosted Rust `marklet relay` (enabling air-gapped intranet hosting and offline `cargo test` end-to-end verification).
2. **Dual-Mode Standard `Authorization: Bearer` Authentication**:
   - **Peer-to-Peer EdDSA Request-Bound JWT**: Each node generates a local Ed25519 keypair (`<marklet_home>/identity/`) enrolled in the Hub PKI allowlist by an admin. Node-to-node calls send `Authorization: Bearer <JWT>` (`alg: "EdDSA"`, `iss`, `aud`, `iat`, `exp = iat + 30s`, `jti`, `body_sha256`), mapping `iss` to `Actor { kind: System, id: iss }` resolved against `config/actors.yaml`.
   - **Static Bearer Fallback for Off-the-Shelf Clients**: Non-JWT Bearer tokens continue matching explicit `config/gateway.yaml` static entries (and SHA-256 verifiers on the Hub) so unmodified third-party A2A v1.0 and MCP clients (Claude Code, Cursor) connect without a signing sidecar.
3. **Two-Stage Verification Window for Offline Queued Tasks**:
   - Live direct and live relayed calls enforce `now <= exp` (with small clock-skew tolerance) plus `jti` replay caching.
   - Offline Hub queueing verifies the caller's Ed25519 signature, `body_sha256`, `aud == target_id`, and `enqueued_at <= exp` against the Hub PKI table *before* persisting to `pending_tasks`. Upon reconnecting, the target node performs zero-trust verification of the caller's original Ed25519 signature, `body_sha256`, `aud == self`, non-revoked caller public key, `iat <= enqueued_at <= exp`, `now - iat <= offline_task_ttl` (default `24h`), and durable `(iss, jti)` deduplication in `<marklet_home>/state.db`.
4. **A2A v1.0 JSON-RPC Responses and Caller-Scoped `task_snapshots`**:
   - `/relay/{id}` always returns standard HTTP `200 OK` A2A JSON-RPC payloads (returning a `Task` with `status.state = "submitted"` when queued offline rather than a non-standard `202` body).
   - Hub SQLite maintains an expiring, caller-scoped `task_snapshots` mirror synced by the target node as runs progress and finish, allowing callers to retrieve completed `Task` artifacts via `tasks/get` (`GetTask`) even if the target node goes offline again after execution.
   - Relay messages enforce a `900 KiB` payload cap to stay within Cloudflare DO WebSocket Hibernation (`1 MiB`) and SQLite (`2 MiB`) limits while supporting `request_id`-multiplexed streaming chunks for `message/stream`; direct LAN HTTP retains a `16 MiB` limit.
5. **Egress-Filtered, Identity-Verified `200ms` LAN Direct Probing**:
   - The Hub compares caller and target public `egress_hash` values and omits/flags mismatched RFC1918 LAN probing unless overlay mesh CIDRs (such as `100.64.0.0/10`) apply.
   - Before sending any A2A payload to an uncached `lan_url` (60s route cache TTL), `HybridA2AClient` performs a `200ms` challenge-signed identity probe (`nonce` signed by the target's Ed25519 private key). Timeouts, transport errors, and peer-identity mismatches fall back to `/relay/{id}`; once cryptographic identity matches `target_id`, any `4xx`/`5xx` response returns directly without fallback.
   - Revoking a key at the Hub immediately closes the revoked node's WebSocket, purges unexecuted tasks, and pushes a real-time `pki_revoked` frame to online peers, while a locally persisted PKI snapshot keeps LAN-to-LAN direct calls working during external internet/Cloudflare outages.
6. **Lean Native Stack and `a2a_peers` Workspace Integration**:
   - Reuse Marklet's existing Axum `gateway/a2a.rs`, `networks.rs` interface/VPN detection, `rustls`, `sha2`, and `base64`, adding only `ed25519-dalek` and `tokio-tungstenite` (serving both `/.well-known/agent-card.json` and `/.well-known/agent.json` plus canonical A2A v1.0 method aliases).
   - Expose outbound calling in `config/tools.yaml` via `a2a_peers:` (parallel to `mcp_servers:`, with no new `StepType`), auto-importing `<peer>.<skill>` tools and using deterministic `(trace_id, call_position)` `task_id` derivation so **Run Recovery** ([ADR-0015](./0015-run-recovery-via-journal-replay.md)) resumes waiting up to step `timeout` (`24h` max) without duplicate dispatch.

## Alternatives Considered
- **Replaying raw 30-second JWTs against `now <= exp` on offline flush or trusting Hub without target re-verification**: Raw `now <= exp` rejects every offline task; skipping signature verification lets a compromised Hub forge arbitrary `iss` **Actors**.
- **Returning bare HTTP `202 Queued` and deleting task records on `ack` without `task_snapshots`**: Breaks third-party A2A v1.0 JSON-RPC parsers and loses outputs whenever two laptops are online at non-overlapping times.
- **Blind `200ms` `POST /a2a` to RFC1918 `lan_urls` without prior challenge handshake**: Leaks plaintext prompts to collided private IPs on untrusted Wi-Fi and triggers permanent failures on non-target `404`/`401` responses.
- **Requiring per-request `body_sha256` EdDSA JWTs from all clients**: Breaks off-the-shelf third-party A2A v1.0 and MCP clients that only support static Bearer credentials.
- **Sharding Cloudflare Hub into `DirectoryDO` + per-agent `InboxDO`s or pulling in `a2a-lf` / `if-addrs` / `jsonwebtoken`**: Multi-DO sharding adds cross-DO RPC latency and billing for team-scale hubs; redundant Rust crates bloat signed desktop/CLI binaries.

## Consequences
- Marklet nodes become symmetric A2A v1.0 servers and LAN-first hybrid clients with end-to-end Ed25519 request authenticity, offline resilience, and full third-party client compatibility.
- Full wire schemas, SQLite DDL, CLI flags, static diagnostics, and milestone acceptance tests are specified in [docs/specs/phase-12-hybrid-a2a-hub.md](../specs/phase-12-hybrid-a2a-hub.md).
