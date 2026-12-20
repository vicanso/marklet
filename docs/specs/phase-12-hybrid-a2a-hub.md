# Phase 12: Hybrid LAN-First A2A v1.0 Mesh, Ed25519 PKI & Dual-Runtime Hub

## 1. Goal, Linked ADRs & Milestones

Transform Marklet's external gateway and **Relay** into a symmetric, **A2A v1.0**-compatible hybrid communication mesh combining:
1. Cryptographic node identity (`Ed25519`) and request-bound `EdDSA` JWT authentication alongside static Bearer compatibility for third-party MCP/A2A clients;
2. Same-LAN priority routing (`200ms` challenge-verified direct HTTP probe with egress pre-filtering) and seamless fallback to a unified Hub WebSocket/SQLite wire protocol;
3. Dual Hub runtimes — serverless Cloudflare Workers + single-namespace Durable Objects (`cf-hub/`) and upgraded self-hosted Rust `marklet relay` — with offline ingress verification, caller-scoped `task_snapshots`, real-time key revocation broadcast, and `900 KiB` relay framing;
4. First-class outbound A2A calling from **Workflows** via `a2a_peers` in `config/tools.yaml` and `HybridA2AClient` with **Run Recovery**-safe deterministic `task_id` derivation.

- Prerequisites: Phase 11, [ADR-0018](../adr/0018-published-workflows-and-store-and-forward-relay.md)
- Linked ADRs / Docs:
  - [ADR-0020](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md) (Hybrid LAN-First A2A v1.0 Mesh with Ed25519 JWTs and Dual-Runtime Hub)
  - [ADR-0018](../adr/0018-published-workflows-and-store-and-forward-relay.md) (Published Workflows over an Isolated Dual-Protocol Gateway and Store-and-Forward Relay)
  - [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) (Run Recovery via Run Journal Replay)
  - [CONTEXT.md](../../CONTEXT.md) (Canonical glossary)

### Feature Milestones (`M1`–`M4`)

Phase 12 is structured as **four sequential, independently committable milestones**. Each milestone must pass `make check` and `make test` (`make test-rust` + `make test-ui`) before committing.

| Milestone | Scope | Linked ADR / Doc | Dependencies |
| --- | --- | --- | --- |
| **M1: Node Ed25519 Identity, Dual-Mode Auth & A2A v1.0 Wire Surface** | `<marklet_home>/identity/` keypair (`ed25519-dalek`), two-stage `EdDSA` JWT + `body_sha256` + `a2a_processed_jtis` replay protection alongside static Bearer fallback, `/.well-known/agent-card.json` + `/.well-known/agent.json` with `securitySchemes.agentJwt` & signed `?challenge=<nonce>`, A2A v1.0 method aliases (`SendMessage`/`SendStreamingMessage`/`GetTask`/`CancelTask`), `marklet identity` CLI | [ADR-0020 §2, §3, §6](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md) | Phase 11 |
| **M2: Unified WS+PKI Hub Protocol in Rust `marklet relay` & Daemon Connector** | Upgrade `crates/marklet-daemon/src/relay/` to unified WS Hibernation-compatible + HTTP Hub wire protocol (`egress_hash`, PKI allowlist/revocation broadcast, ingress-verified `pending_tasks`, caller-scoped `task_snapshots`, `900 KiB` cap, `request_id`-multiplexed SSE stream, local PKI cache), upgrade Daemon outbound WS connector (`tokio-tungstenite`), `marklet hub` CLI | [ADR-0020 §1, §3, §4, §5](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md) | M1 |
| **M3: Cloudflare Workers + Single-Namespace DO Hub (`cf-hub/`)** | Standalone TypeScript Cloudflare Worker + single-namespace Durable Object (`A2AHub`) using DO WebSocket Hibernation API, built-in SQLite (`agents`, `pending_tasks`, `task_snapshots`, `caller_verifiers`), Web Crypto Ed25519 verification, `wrangler.toml`, and Rust/TS wire conformance suite | [ADR-0020 §1, §4](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md) | M2 |
| **M4: `HybridA2AClient`, `a2a_peers` Workspace Integration & UI** | `HybridA2AClient` (`networks.rs`-filtered LAN discovery, `60s` route cache, `200ms` challenge probe, seamless Hub fallback, no-fallback on verified-peer `4xx`/`5xx`), `a2a_peers:` config & `<peer>.<skill>` / task tools, deterministic `task_id` across **Run Recovery**, `Tools & Connections` + `Settings` UI | [ADR-0020 §5, §6](../adr/0020-hybrid-a2a-ed25519-and-cf-hub.md), [ADR-0015](../adr/0015-run-recovery-via-journal-replay.md) | M2 (compatible with M3) |

---

## 2. Current Behavior

1. **Static Bearer Gateway Only (`crates/marklet-daemon/src/gateway/`)**:
   - `auth.rs` authenticates external requests solely against static tokens in `<marklet_home>/config/gateway.yaml` using `constant_time_eq`. There is no cryptographic node identity, no `EdDSA` JWT verification, and no `body_sha256` integrity binding.
   - `a2a.rs` serves `GET /.well-known/agent.json` only (lacking `/.well-known/agent-card.json`, `securitySchemes`, and `?challenge=<nonce>` identity proof) and handles `message/send`, `tasks/send`, `message/stream`, `tasks/sendSubscribe`, `tasks/get`, and `tasks/cancel` without A2A v1.0 PascalCase aliases (`SendMessage`, `SendStreamingMessage`, `GetTask`, `CancelTask`).
2. **Custom HTTP/SSE Rust Relay Without PKI or Cloudflare Support (`crates/marklet-daemon/src/relay/`)**:
   - `relay/connector.rs` registers via `POST` and reads an SSE tunnel event stream, while `relay/server.rs` keeps in-memory state (`HashMap`) without SQLite persistence, Ed25519 PKI allowlisting/revocation, `egress_hash` LAN filtering, caller-scoped `task_snapshots` after completion, or a `cf-hub/` Cloudflare Workers + Durable Objects counterpart.
   - `relay/server.rs` leaves offline tasks only in memory and removes queued entries on completion without maintaining an expiring result mirror when the target goes offline again.
3. **No Outbound A2A Peer Client (`crates/marklet-core/src/config/tools.rs`, `crates/marklet-core/src/registry/`)**:
   - `ToolsYamlFile` supports `tools`, `mcp_servers`, and `sandbox_network`, with no `a2a_peers` section and no `HybridA2AClient` to discover LAN URLs, execute `200ms` probes, fall back to a Hub, or wait deterministically on async A2A tasks across **Run Recovery**.

---

## 3. Target Syntax & Configuration

### 3.1 Node Identity (`<marklet_home>/identity/`)

Auto-generated on first identity init or gateway/hub startup (0600 permissions on Unix for the private key):

- `<marklet_home>/identity/ed25519.key`: 32-byte raw Ed25519 seed (hex or PKCS#8 PEM; `0600`).
- `<marklet_home>/identity/identity.json`:
```json
{
  "agent_id": "agent-macbook-alice",
  "public_key": "Base64RawEd25519PublicKey32Bytes==",
  "created_at": "2026-12-20T18:45:00Z"
}
```

### 3.2 Gateway & Hub Config (`<marklet_home>/config/gateway.yaml`)

Extends `GatewayConfigFile` while preserving `tokens:` for third-party static Bearer clients and keeping legacy `relay:` as a decoded fallback alias for `hub:` when `hub:` is absent:

```yaml
enabled: true
host: "0.0.0.0"
port: 17892
agent_id: "agent-macbook-alice"          # defaults to identity.json agent_id
agent_name: "Alice Workstation"
public_url: "https://a2a-hub.example.com"

hub:
  enabled: true
  url: "https://a2a-hub.example.com"     # or local "http://127.0.0.1:17893"
  admin_token: "env:HUB_ADMIN_TOKEN"     # optional; used by `marklet hub` admin CLI
  lan_advertise: true                    # advertise filtered local LAN URLs on WS register
  lan_port: 17892                        # defaults to gateway port
  exclude_vpn_lan: true                  # filter utun*/wg*/ppp* except overlay 100.64.0.0/10 when configured
  offline_task_ttl: "24h"                # max age (iat -> now) accepted on offline replay; 1m..=30d, default 24h
  pki_cache_ttl: "5m"                    # refresh interval for local PKI snapshot; default 5m

# Static Bearer tokens remain supported for unmodified third-party MCP / A2A clients (Claude Code, Cursor, etc.)
tokens:
  - actor: "user:cursor_local"
    token: "env:CURSOR_GATEWAY_TOKEN"
```

### 3.3 Workspace Outbound Peers (`config/tools.yaml` / `config/tools/*.yaml`)

Adds `a2a_peers:` alongside `mcp_servers:`:

```yaml
a2a_peers:
  - name: bob_qa                         # peer identifier; registers <name>.<skill> and control tools
    agent_id: "agent-bob-mac"            # target agent_id routed via Hub + LAN probing
    hub_url: "https://a2a-hub.example.com" # optional; defaults to <marklet_home>/config/gateway.yaml hub.url
    url: "http://192.168.1.25:17892/a2a" # optional direct URL override (for non-Hub static peers)
    auth_token: "env:BOB_STATIC_TOKEN"   # optional static Bearer override when calling non-Ed25519 external A2A servers
    require_approval_skills: ["deploy_fix"] # mark specific imported skills as requiring an Approval Gate
    side_effect_skills: ["apply_patch"]  # mark unattended skills as side-effecting (ADR-0019)
    timeout_ms: 15000                    # default connect/sync HTTP RPC timeout; 1000..=300000 (task wait uses step timeout)
    max_output_chars: 32000              # default 32000
    refresh_interval_secs: 300           # AgentCard skill refresh interval; default 300 (0 disables)
```

> Either `agent_id` (Hub-routed hybrid Ed25519 mode) or `url` (direct external A2A URL mode) must be provided (`INVALID_A2A_PEER`).

### 3.4 A2A v1.0 Agent Card (`/.well-known/agent-card.json` & `/.well-known/agent.json`)

```json
{
  "name": "Alice Workstation",
  "description": "Marklet Published Workflows A2A Gateway",
  "url": "https://a2a-hub.example.com/relay/agent-macbook-alice",
  "version": "0.1.0",
  "defaultInputModes": ["text", "data"],
  "defaultOutputModes": ["text", "data"],
  "capabilities": {
    "streaming": true,
    "pushNotifications": false,
    "stateTransitionHistory": false
  },
  "securitySchemes": {
    "agentJwt": {
      "type": "http",
      "scheme": "bearer",
      "bearerFormat": "JWT"
    },
    "staticBearer": {
      "type": "http",
      "scheme": "bearer"
    }
  },
  "security": [
    { "agentJwt": [] },
    { "staticBearer": [] }
  ],
  "skills": [
    {
      "id": "impact_review",
      "name": "Impact Review",
      "description": "Assess module change impact and approve risk rating",
      "inputModes": ["text", "data"],
      "outputModes": ["text", "data"]
    }
  ]
}
```

---

## 4. Protocol & Runtime Semantics

### 4.1 Dual-Mode Bearer Auth & Two-Stage Offline JWT Verification

1. **Detection**: Every request to the external gateway (`POST /a2a`, `POST /mcp`, `GET /.well-known/*`, `/workspaces/{id}/...`) inspects `Authorization: Bearer <token>`:
   - **EdDSA JWT path**: If `<token>` has 3 dot-separated base64url segments whose decoded JSON header declares `{"alg": "EdDSA"}` (with optional `"typ": "JWT"`), validate via the Ed25519 PKI pipeline below.
   - **Static Bearer fallback**: Otherwise, match `<token>` via `constant_time_eq` against enabled entries in `<marklet_home>/config/gateway.yaml` `tokens:` (strictly rejecting `local` / `user:local`).
2. **JWT Claims**:
   - `iss` (String): caller `agent_id` (non-empty, cannot be `"local"` or `"user:local"`).
   - `aud` (String): expected target (`self.agent_id` for peer requests; `"hub"` for `GET /ws?id={agent_id}`; `"probe"` disallowed on `/a2a`).
   - `iat` (Integer seconds): issuance Unix timestamp.
   - `exp` (Integer seconds): expiration Unix timestamp; callers sign with `exp = iat + 30`.
   - `jti` (String): unique UUIDv4 per request (required on EdDSA JWTs; max 128 chars).
   - `body_sha256` (String): lowercase 64-char hex SHA-256 of the **exact raw HTTP request body bytes** (empty body `""` hashes to `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` for `GET` requests).
3. **Live Request Verification** (direct LAN HTTP & live WS-forwarded Hub calls):
   - Lookup `iss` in the local PKI cache (`<marklet_home>/cache/pki_directory.json` + in-memory map, refreshed on cache miss if Hub reachable or via WS push). Reject unknown or `revoked` keys (`401`).
   - Verify Ed25519 signature over `<b64_header>.<b64_payload>`.
   - Verify `aud == self.agent_id`, `now <= exp + 10` (10s clock-skew tolerance), `iat <= now + 10`, and `exp - iat <= 60` (live calls strictly require short-lived tokens).
   - Verify `body_sha256 == sha256_hex(raw_body)`.
   - Check in-memory `(iss, jti)` TTL cache (`90s` window); duplicate `jti` fails with `401` (`replay_detected`).
   - Resolve `Actor { kind: ActorKind::System, id: iss.clone(), display_name: None, groups: Vec::new() }` and enrich groups via workspace `config/actors.yaml`.
4. **Two-Stage Offline Queue Verification** (when target is offline at `/relay/{target_id}`):
   - **Stage 1 (Hub Ingress)**: Hub verifies caller JWT signature against `agents.public_key` (`status == 'active'`), `aud == target_id`, `enqueued_at <= exp + 10`, `exp - iat <= 60`, `body_sha256 == sha256_hex(raw_body)`, and stores `(task_id, target_id, caller_id = iss, auth_header, payload, enqueued_at)` in `pending_tasks`. Expired or forged tokens are rejected immediately with `401` and never queued.
   - **Stage 2 (Target Zero-Trust Re-Verification on WS Flush)**: When the target node pulls/receives an `offline_task` envelope, it extracts the caller's original `Authorization: Bearer <JWT>` and `enqueued_at` metadata and independently verifies:
     1. Caller `iss` is `active` (not revoked) in the target's freshly synced PKI table;
     2. Original Ed25519 signature over `<header>.<payload>` is valid;
     3. `aud == self.agent_id` and `body_sha256 == sha256_hex(raw_payload_bytes)`;
     4. `iat <= enqueued_at + 10` and `enqueued_at <= exp + 10` and `exp - iat <= 60`;
     5. `now - iat <= gateway.hub.offline_task_ttl` (default `24h`);
     6. `(iss, jti)` is inserted atomically into durable `a2a_processed_jtis` in `<marklet_home>/state.db` (`INSERT OR IGNORE`); duplicates are acked as already-processed without re-executing!
   - If Stage 2 fails (e.g., caller key was revoked while target was offline, or task exceeded `offline_task_ttl`), target sends `offline_ack` with `status: "rejected"` / `error` so the Hub updates `task_snapshots` to `rejected` / `failed` and removes the entry from `pending_tasks`.

### 4.2 LAN IP Filtering, Egress Pre-Filter & Identity-Verified `200ms` Probe

1. **LAN URL Discovery & Filtering**:
   - Reuse `crates/marklet-core/src/config/networks.rs` (`LocalNetInterface` enumeration + VPN interface classification).
   - Keep IPv4 non-loopback, non-link-local (`!169.254.0.0/16`) addresses.
   - Filter out container/virtual bridge subnets by default (`172.17.0.0/16`, `172.18.0.0/16`, `192.168.64.0/18`, Docker/WSL/VM bridges), and honor `exclude_vpn_lan` while allowing CGNAT overlay mesh CIDRs (`100.64.0.0/10` such as Tailscale) when present.
   - Advertise formatted URLs (`http://<ip>:<lan_port>/a2a`) ordered by preference (private RFC1918 LAN first, overlay `100.64.0.0/10` second).
2. **Hub Egress Pre-Filter**:
   - On `GET /ws` and `GET /agents/{id}`, the Hub computes `egress_hash = sha256_hex("{client_ip}:{hub_egress_salt}")` from the connecting socket / `CF-Connecting-IP` (never exposing raw public IPs in agent metadata unless needed; only sharing the salted hash).
   - `GET /agents/{id}` returns `{ agent_id, public_key, status, egress_hash, lan_urls, card, updated_at }`.
   - `HybridA2AClient` filters `lan_urls`: if `target.egress_hash != self.egress_hash`, skip RFC1918 addresses (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and probe only overlay (`100.64.0.0/10`) URLs (if any), avoiding doomed cross-LAN probes.
3. **Identity-Verified `200ms` Probe & 60s Route Cache**:
   - When a candidate `lan_url` passes pre-filtering and no fresh route cache entry exists (`60s` TTL keyed by `(target_agent_id, url)`):
     - Generate a random 16-byte hex `nonce` and issue `GET <origin>/.well-known/agent-card.json?challenge=<nonce>` with `connect_timeout = 200ms` and total probe timeout `250ms`.
     - The target gateway signs the canonical UTF-8 challenge string `"marklet-a2a-probe:v1:{self.agent_id}:{nonce}"` with its local Ed25519 private key and returns header `X-Marklet-Probe-Signature: <base64_sig>` alongside the `AgentCard` JSON (`name`, `securitySchemes`, `skills`).
     - `HybridA2AClient` verifies `X-Marklet-Probe-Signature` against `target.public_key` from the PKI directory.
     - Only upon **cryptographic signature match** is `lan_url` cached for `60s` and used to send the actual `POST /a2a` request (`connect_timeout = 200ms`, streaming/read timeout governed by step/call timeout, not a short global read timeout).
4. **Strict Fallback Matrix**:
   - **Fallback to Hub `/relay/{id}` allowed**: TCP connect timeout (`200ms`), connection refused, DNS failure, TLS error, invalid/non-JSON probe response, missing or invalid `X-Marklet-Probe-Signature` (private IP collision!), or transport disconnect *before* response headers after peer identity was not yet confirmed on this request. (Invalidate cached route on connect failure.)
   - **Fallback to Hub FORBIDDEN**: Once a request hits a **cryptographically verified peer** (`Ed25519` probe verified on this call or active cache hit where server returns signed A2A response / verified peer `400`, `401`, `403`, `404`, `422`, `429`, `5xx`, or JSON-RPC error), return the error directly to the caller and **never** silently fall back to Hub.

### 4.3 Unified Hub WebSocket Hibernation, Payload Cap & `task_snapshots`

Both `cf-hub/` (Cloudflare Durable Object) and Rust `marklet relay` implement the identical HTTP + WebSocket protocol:

1. **WebSocket Tunnel (`GET /ws?id={agent_id}`)**:
   - Authenticated with a short-lived self-signed EdDSA JWT (`iss = agent_id`, `aud = "hub"`, `exp = iat + 30`, `body_sha256 = sha256("")`).
   - Hub enforces `agents.status == 'active'` and replaces any prior open WS for `agent_id`.
   - Frames (JSON text frames):
     - Agent → Hub: `register` (`lan_urls`, `card`, `mcp_tools`), `forward_res` (`request_id`, `status`, `headers`, `body_b64`), `stream_start` / `stream_chunk` / `stream_end` (`request_id`), `offline_ack` (`task_id`, `status`, `task_json`, `terminal`, `error?`), `task_sync` (`task_id`, `state`, `task_json`, `terminal`), `ping`.
     - Hub → Agent: `registered` (`egress_hash`, `inbox_pending`, `pki_version`), `forward_req` (`request_id`, `method`, `path`, `headers`, `body_b64`), `offline_task` (`task_id`, `caller_id`, `auth_header`, `payload`, `enqueued_at`), `pki_revoked` (`agent_id`, `revoked_at`), `pong`.
2. **Relay Payload Limit (`900 KiB`)**:
   - Because Cloudflare Durable Object WebSocket Hibernation limits a single message frame to `1 MiB` (`1_048_576` bytes) and SQLite row size to `2 MiB`, Hub and `HybridA2AClient` enforce a hard raw JSON-RPC payload cap of **`921_600` bytes (`900 KiB`)** on `/relay/{id}` and WS forward/task frames (returning HTTP `413 Payload Too Large` / JSON-RPC `-32600` `"relay_payload_too_large: exceeds 900 KiB limit"`). Direct LAN HTTP retains `16 MiB`.
3. **Live & Streaming Relay (`POST /relay/{id}` & `POST /relay/{id}/mcp`)**:
   - **Online Target**:
     - Non-streaming JSON-RPC (`SendMessage` / `message/send`, `GetTask` / `tasks/get`, `CancelTask` / `tasks/cancel`, `/mcp`): Hub forwards `forward_req` over WS and returns the target's exact HTTP status + JSON-RPC response. For `SendMessage`, target registers a caller-scoped snapshot via `task_sync` as the Run progresses and finishes.
     - Streaming (`SendStreamingMessage` / `message/stream` / `tasks/sendSubscribe`): Hub opens an SSE response stream keyed by `request_id` (`stream_start` → `stream_chunk` → `stream_end`). In `cf-hub/`, the DO stays active only during the active stream and returns cleanly to hibernation once `stream_end` closes.
   - **Offline Target**:
     - Synchronous MCP calls (`POST /relay/{id}/mcp`) and `SendStreamingMessage` (`message/stream`) fail fast immediately with HTTP `503 Service Unavailable` and JSON-RPC error `{"code": -32010, "message": "peer_offline: agent `{id}` is offline"}`.
     - Asynchronous `SendMessage` (`message/send` / `tasks/send`): Hub validates JWT Stage 1, extracts/determines `task_id` (`params.id` or `params.message.taskId` or generated `tsk_<uuid>`), inserts into `pending_tasks` with `INSERT OR IGNORE` idempotency (`conflict_check` ensures same `(task_id, caller_id)`), inserts initial `task_snapshots` row (`state: "submitted"`), and returns **standard HTTP `200 OK` A2A JSON-RPC**:
       ```json
       {
         "jsonrpc": "2.0",
         "id": "<rpc_id>",
         "result": {
           "id": "<task_id>",
           "contextId": "<context_id>",
           "kind": "task",
           "status": { "state": "submitted", "timestamp": "..." },
           "artifacts": [],
           "metadata": { "queuedOffline": true, "targetAgentId": "<id>" }
         }
       }
       ```
     - **Offline/Post-Completion `GetTask` (`tasks/get`) & `CancelTask` (`tasks/cancel`)**:
       - If target is online, Hub forwards `GetTask` / `CancelTask` to the target node (and falls back to `task_snapshots` if the target lacks the run or just went offline).
       - If target is offline, Hub answers `GetTask` directly from `task_snapshots` **scoped strictly to `caller_id == authenticated caller`** (returning `-32001 TaskNotFound` for other callers!). `CancelTask` on an un-flushed `pending_tasks` row owned by `caller_id` deletes the queued task atomically and marks `task_snapshots.state = "canceled"`.

### 4.4 PKI Enrollment, Real-Time Revocation & Hub-Outage Resilience

1. **Enrollment & Revocation (`Admin Token`)**:
   - Hub admin endpoints require `Authorization: Bearer <HUB_ADMIN_TOKEN>` (configured in `cf-hub` Worker secrets / `RelayYamlFile.admin_tokens`).
   - `PUT /admin/agents/{id}`: registers or updates `{ public_key, status: "active", display_name? }`.
   - `DELETE /admin/agents/{id}` (or `POST /admin/agents/{id}/revoke`): sets `agents.status = "revoked"`, clears `lan_urls`, **immediately closes the revoked agent's active WebSocket**, purges its un-started `pending_tasks` (marking their `task_snapshots` as `failed` with `"peer_revoked"`), and broadcasts `pki_revoked` frames to all online WebSockets.
2. **Offline / Hub-Outage LAN Resilience**:
   - Every node persists fetched `GET /agents` PKI records into `<marklet_home>/cache/pki_directory.json` (signed or integrity-checked against local state, with `fetched_at` and per-entry `status`).
   - When the Hub is unreachable (WAN outage), nodes still accept inbound LAN HTTP calls signed by `active` peers in `pki_directory.json` and call known `lan_urls` directly. Once reconnected to the Hub, WS syncs missed revocations immediately.

### 4.5 `a2a_peers` Outbound Tool Execution & `Run Recovery` Idempotency

1. **Imported Tools per Peer**:
   - For each configured peer `<p>` in `a2a_peers:`, `ToolRegistry` discovers skills from the peer's `AgentCard` (via Hub `GET /agents/{id}` + challenge probe or direct `url/.well-known/agent-card.json`) and registers:
     - `<p>.<skill_id>`: calls `SendMessage` (or `SendStreamingMessage` if `stream: true`) with structured/text input and returns `{ task_id, state, context_id, output, artifacts, status_message }` (or unwrapped JSON output when `wait: true` and artifact carries `data`).
     - `<p>.send_task`: generic message/skill invocation supporting `skill?`, `input` / `message`, `context_id?`, `wait?` (default `true`).
     - `<p>.get_task`: query status/artifacts by `task_id`.
     - `<p>.cancel_task`: cancel a task by `task_id`.
   - Because peers can be offline for hours or pause for the remote local operator (`WaitingApproval` / `WaitingInput` → A2A `working`), `a2a_peers` skills with `require_approval_skills` require an **Approval Gate**, and `side_effect_skills` (plus `<p>.send_task` / `<p>.<skill>` unless declared read-only) are marked `side_effect: true` per [ADR-0019](../adr/0019-external-coding-agents-via-generic-tools.md).
2. **Deterministic `task_id` & Idempotent Waiting Across `Run Recovery`**:
   - For any step/tool call inside a **Run**, derive `task_id` deterministically from `(trace_id, call_position)` (e.g., `format!("tsk_{}", &sha256_hex(&format!("{trace_id}:{call_position}"))[..32])`).
   - Send that `task_id` inside `SendMessage` (`params.message.taskId` / `params.id`) so retries or replays never enqueue duplicate remote tasks (`INSERT OR IGNORE` on Hub + `a2a_processed_jtis` on peer).
   - When `wait: true` (default): if `SendMessage` returns `submitted` or `working`, `HybridA2AClient` subscribes via `SendStreamingMessage` if online, or polls `GetTask(task_id)` with exponential backoff (`500ms → 1s → 2s → 5s`, capped at `5s`) until terminal (`completed` / `failed` / `rejected` / `canceled`) or step `timeout` (up to `24h` per Global Convention 1).
   - During **Run Recovery** ([ADR-0015](../adr/0015-run-recovery-via-journal-replay.md)): before journal entry exists for an in-flight `a2a_peer` call that already persisted its deterministic `task_id` marker (`journal.write_started(..., Some(task_id))`), recovery calls `GetTask(task_id)` first; only if `TaskNotFound` and the tool is not side-effecting does it re-issue `SendMessage`.

---

## 5. Hub SQLite Schema & Endpoints (Shared by `cf-hub` & Rust `marklet relay`)

### 5.1 SQLite DDL (`agents`, `pending_tasks`, `task_snapshots`, `caller_verifiers`)

```sql
-- Registered nodes & PKI directory
CREATE TABLE IF NOT EXISTS agents (
  id TEXT PRIMARY KEY,
  public_key TEXT NOT NULL,            -- Base64-encoded 32-byte Ed25519 public key
  status TEXT NOT NULL DEFAULT 'active', -- 'active' | 'revoked'
  lan_urls TEXT NOT NULL DEFAULT '[]', -- JSON array of sanitized LAN URLs
  egress_hash TEXT NOT NULL DEFAULT '',
  card TEXT NOT NULL DEFAULT '{}',     -- Latest A2A v1.0 AgentCard JSON
  mcp_tools TEXT NOT NULL DEFAULT '[]',-- Sanitized MCP tool descriptors (ADR-0018)
  updated_at INTEGER NOT NULL          -- Unix ms
);

-- Ingress-verified offline A2A queue
CREATE TABLE IF NOT EXISTS pending_tasks (
  task_id TEXT PRIMARY KEY,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,
  auth_header TEXT NOT NULL,           -- Caller's original Authorization: Bearer <JWT>
  payload TEXT NOT NULL,               -- Exact raw JSON-RPC request body bytes (UTF-8 JSON <= 900 KiB)
  enqueued_at INTEGER NOT NULL,        -- Unix seconds (verified <= JWT exp + skew at ingress)
  expires_at INTEGER NOT NULL          -- Unix seconds (enqueued_at + task_ttl)
);
CREATE INDEX IF NOT EXISTS idx_pending_target_time
  ON pending_tasks(target_id, enqueued_at ASC);

-- Caller-scoped task state & artifact mirror (survives target going back offline)
CREATE TABLE IF NOT EXISTS task_snapshots (
  task_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,             -- Owner allowed to read/cancel via GetTask/CancelTask
  state TEXT NOT NULL,                 -- submitted | working | completed | failed | rejected | canceled
  task_json TEXT NOT NULL,             -- Standard A2A Task JSON object
  updated_at INTEGER NOT NULL,         -- Unix ms
  expires_at INTEGER NOT NULL,         -- Unix seconds
  PRIMARY KEY (target_id, task_id)
);
CREATE INDEX IF NOT EXISTS idx_snapshots_expires
  ON task_snapshots(expires_at ASC);

-- Optional SHA-256 digests of static Bearer tokens for third-party non-Ed25519 clients
CREATE TABLE IF NOT EXISTS caller_verifiers (
  token_sha256 TEXT PRIMARY KEY,
  actor_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
```

### 5.2 Hub HTTP & WS Endpoints

| Method & Path | Auth | Behavior |
| --- | --- | --- |
| `GET /ws?id={agent_id}` | EdDSA JWT (`aud: "hub"`) | Establish hibernatable WS tunnel; rejects `revoked`/unknown keys; triggers `offline_task` flush |
| `GET /agents` | EdDSA JWT or static Bearer | List `active` agents & PKI public keys (sanitized; never returns tokens/secrets) |
| `GET /agents/{id}` | EdDSA JWT or static Bearer | Fetch `{ agent_id, public_key, status, egress_hash, lan_urls, card, online, updated_at }` |
| `GET /relay/{id}/.well-known/agent-card.json` (+ `agent.json`) | Caller Bearer / public if configured | Serve cached/live `AgentCard` with Hub relay URL rewritten |
| `POST /relay/{id}` | EdDSA JWT or static Bearer | Live WS proxy (JSON or SSE stream) or offline `SendMessage` queue + `task_snapshots` `GetTask`/`CancelTask` |
| `POST /relay/{id}/mcp` | EdDSA JWT or static Bearer | Live WS proxy to `/mcp`; `503 peer_offline` when offline |
| `PUT /admin/agents/{id}` | `HUB_ADMIN_TOKEN` | Enroll or rotate `{ public_key, status: "active" }` |
| `DELETE /admin/agents/{id}` | `HUB_ADMIN_TOKEN` | Revoke `{ id }`, drop active WS, purge `pending_tasks`, broadcast `pki_revoked` |

---

## 6. Static Validation Diagnostics

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `INVALID_A2A_PEER` | Error | `a2a_peers[]` entry missing name, missing both `agent_id` and `url`, malformed `url`, or out-of-range `timeout_ms` | `A2A peer \`{name}\` is invalid: {reason}` |
| `DUPLICATE_A2A_PEER` | Error | Duplicate `a2a_peers[].name` across `config/tools*.yaml` | `Duplicate A2A peer name \`{name}\`` |
| `CONFLICTING_A2A_PEER_NAME` | Error | `a2a_peers[].name` collides with an `mcp_servers[].name` or `connections[].name` | `A2A peer \`{name}\` conflicts with an existing MCP server or Connection` |
| `UNKNOWN_A2A_PEER_TOOL` | Warning/Error | Workflow references `<peer>.<skill>` when peer has no cached/known skill (when reachable) | Existing `UNKNOWN_TOOL` semantics |

---

## 7. CLI & Daemon API Changes

- **CLI (`crates/marklet-cli`)**:
  - `marklet identity init [--agent-id <id>] [--force]` — generates `<marklet_home>/identity/ed25519.key` & `identity.json` and prints public key.
  - `marklet identity show` — prints `agent_id`, Base64 `public_key`, and fingerprint.
  - `marklet hub allow <agent_id> --public-key <b64> [--hub-url <url>] [--admin-token <tok>]` — calls `PUT /admin/agents/{id}`.
  - `marklet hub revoke <agent_id> [--hub-url <url>] [--admin-token <tok>]` — calls `DELETE /admin/agents/{id}`.
  - `marklet hub agents [--hub-url <url>]` — lists PKI directory and online status.
  - `marklet relay` — retains `--host`, `--port`, adds `--db <sqlite_path>` (persisting SQLite schema matching `cf-hub`) and `--admin-token <tok>`.
  - `marklet serve` — adds `--hub-url <url>` (and retains `--relay-url` as alias) and `--agent-id <id>`.
- **Daemon HTTP API (`crates/marklet-daemon/src/routes.rs`, `127.0.0.1` only)**:
  - `GET /api/v1/identity` — returns node `agent_id`, `public_key`, and Hub connection / PKI sync status.
  - `POST /api/v1/identity/init` — initializes/rotates identity if requested.
  - `POST /api/v1/workspaces/{id}/a2a-peers` / `DELETE /api/v1/workspaces/{id}/a2a-peers/{peer}` / `POST /api/v1/workspaces/{id}/a2a-peers/{peer}/refresh` — manage `a2a_peers` in `config/tools.yaml` and refresh `AgentCard` skills.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `src/pages/tools/ToolsRegistryView.tsx` & `ToolsPageHeader.tsx` | `"A2A Peers"` section + `A2aPeerEditorDialog` | **Basic** (`name`, `agent_id`/`url`) / **Advanced** (`require_approval_skills`, `side_effect_skills`, `timeout_ms`) | Mirrors `McpServersCard.tsx` (`Connected`/`Offline`/`Error`, discovered skills, reconnect/refresh) |
| `src/pages/settings/ModelsAndEngineTabs.tsx` (`EngineSettingsTab`) | `"Node Identity & Hub"` card | **Basic** (`agent_id`, copyable `public_key`, Hub online/offline indicator) / **Advanced** (Hub URL, `lan_advertise`, `offline_task_ttl`) | Follows `DESIGN.md` & `nsh-design-guides` `SettingsGroup` conventions |
| `App.tsx` / `toolsPageActions.ts` | Tool source badge `"A2A"` for `<peer>.<skill>` | **Basic** | Displays peer name and skill approval/side-effect badges in Tools Registry |

---

## 9. Migration & Backward Compatibility

1. **`gateway.yaml` `relay:` → `hub:`**: Existing `GatewayConfigFile.relay` deserializes as fallback when `hub` is omitted; `marklet serve --relay-url` aliases `--hub-url`.
2. **Existing Static `tokens:` Preserved**: Existing `config/gateway.yaml` static tokens continue working unchanged alongside `EdDSA` JWT peer auth.
3. **Existing `/.well-known/agent.json`**: Preserved as alias alongside `/.well-known/agent-card.json` and CamelCase/PascalCase A2A v1.0 JSON-RPC method names.
4. **Turso Schema (`crates/marklet-core/src/store/turso.rs`)**: Additive `CREATE TABLE IF NOT EXISTS a2a_processed_jtis (iss TEXT NOT NULL, jti TEXT NOT NULL, expires_at INTEGER NOT NULL, PRIMARY KEY (iss, jti))`.

---

## 10. Acceptance Tests

| Milestone | Test | Location | Setup & Expected |
| --- | --- | --- | --- |
| M1 | Ed25519 JWT signing, verification, `body_sha256` & static Bearer fallback | `crates/marklet-daemon/tests/gateway_tests.rs` | Valid `EdDSA` JWT succeeds and maps `iss` → `system:<iss>` actor; tampered body (`401`), wrong `aud` (`401`), expired `exp` (`401`), duplicate `jti` (`401`), and valid static Bearer (`200`) all behave as specified |
| M1 | Signed `?challenge=<nonce>` probe & A2A v1.0 paths/methods | `gateway_tests.rs` | Both `/.well-known/agent-card.json` & `/.well-known/agent.json` expose `securitySchemes.agentJwt` and valid `X-Marklet-Probe-Signature`; `SendMessage`, `GetTask`, `CancelTask`, and `SendStreamingMessage` pass |
| M2 | Two-stage offline JWT replay (30s JWT flushed 2h later) & revocation | `crates/marklet-daemon/tests/relay_tests.rs` | Caller sends with `exp = iat + 30s` while target is offline; Hub verifies & queues; simulated clock advances 2h; target reconnects, passes Stage 2 verification, executes once, rejects duplicate `jti`, and respects `pki_revoked` immediately |
| M2 | Caller-scoped `task_snapshots` after target goes offline again | `relay_tests.rs` | Target completes queued task, syncs snapshot, disconnects; original caller `GetTask` returns `completed` + artifacts; different caller gets `TaskNotFound` |
| M2 | `900 KiB` relay payload limit & WS-multiplexed SSE stream | `relay_tests.rs` | `> 921_600` bytes on `/relay/{id}` returns `413`; streaming task delivers incremental SSE chunks over hibernatable WS protocol |
| M3 | `cf-hub/` conformance & DO SQLite / Hibernation tests | `cf-hub/test/` (`vitest` / Miniflare) | Identical Hub HTTP/WS/PKI/SQLite/task_snapshots/SSE/revocation behavior passes against Cloudflare DO Worker runtime |
| M4 | Same-LAN `200ms` identity probe vs. private-IP collision fallback vs. verified `4xx` no-fallback | `crates/marklet-daemon/tests/hybrid_a2a_tests.rs` | Collided `127.0.0.1:<wrong_port>` fails probe signature and falls back to Hub; unreachable `lan_url` hits `200ms` timeout and falls back; verified peer returning `403`/`422` returns directly without Hub fallback; mismatched `egress_hash` skips RFC1918 probe |
| M4 | `a2a_peers` workflow execution & **Run Recovery** deterministic `task_id` | `crates/marklet-core/tests/engine_tests.rs`, `daemon_tests.rs` | `<peer>.<skill>` executes remote Published Workflow; simulated daemon restart mid-wait resumes polling the exact same `task_id` via `GetTask` without re-sending `SendMessage` |
| M4 | UI A2A Peers & Identity settings rendering/crud | `App.test.tsx` | Tools page renders A2A Peers card & editor; Settings Engine tab renders `agent_id` & public key |

---

## 11. Files to Touch

- **Workspace dependencies (`Cargo.toml`)**: add `ed25519-dalek` and `tokio-tungstenite` (reusing existing `rustls`, `sha2`, `base64`, `axum`, `reqwest`, `turso_core`).
- **`crates/marklet-core/src/`**:
  - `config/`: new `identity.rs` (Ed25519 keygen, JWT sign/verify, challenge signing), update `gateway.rs` (`HubConfig` + PKI directory cache), `tools.rs` & `tools_validate.rs` (`a2a_peers`), `networks.rs` (reusable LAN URL advertiser helper), `schema.rs`
  - `store/turso.rs` + `store/turso/a2a_jti.rs` (`a2a_processed_jtis` replay table)
  - `registry/`: `mod.rs`, `catalog.rs`, new `a2a.rs` (`HybridA2AClient` + `<peer>.<skill>` execution)
  - `engine/runner/tool_and_subworkflow.rs` & `llm_tools.rs` (deterministic `task_id` / recovery `GetTask` resume)
- **`crates/marklet-daemon/src/`**:
  - `gateway/`: `mod.rs`, `auth.rs` (dual-mode `EdDSA` JWT + static Bearer), `a2a.rs` (`agent-card.json`, `?challenge=`, v1.0 aliases)
  - `relay/`: `protocol.rs`, `server.rs` (SQLite persistence, PKI allowlist/revocation, `task_snapshots`, WS multiplexing, `900 KiB` cap), `connector.rs` (`tokio-tungstenite` WS tunnel, Stage 2 zero-trust flush, `task_sync`)
  - `routes/` & `lib.rs` (identity & `a2a-peers` API routes, `--hub-url` / `--agent-id`)
- **`crates/marklet-cli/src/`**: `main.rs`, `commands.rs` (`identity`, `hub`, `relay`, `serve` flags)
- **`cf-hub/`** (new standalone Cloudflare Workers + Durable Objects TypeScript package: `package.json`, `wrangler.toml`, `tsconfig.json`, `src/index.ts`, `src/hub_do.ts`, `src/crypto.ts`, `test/`)
- **`src/`**: `store/types.ts`, `store/registrySlice.ts`, `pages/tools/` (`A2aPeersCard.tsx`, `A2aPeerEditorDialog.tsx`, `ToolsRegistryView.tsx`), `pages/settings/ModelsAndEngineTabs.tsx`, `App.test.tsx`
