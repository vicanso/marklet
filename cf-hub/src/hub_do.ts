import {
  base64Decode,
  base64Encode,
  computeEgressHash,
  constantTimeEqual,
  extractUnverifiedJwtField,
  isEddsaJwtToken,
  parseEd25519PublicKey,
  ReplayJtiCache,
  sha256Hex,
  validateAgentId,
  verifyEdDsaJwt,
} from "./crypto";
import {
  Actor,
  AdminAgentUpsertRequest,
  CfDurableObjectState,
  CfWebSocket,
  DEFAULT_TASK_TTL_SECS,
  HubAgentRecordView,
  HubClientFrame,
  HubEnv,
  HubServerFrame,
  MAX_RELAY_BODY_BYTES,
  SqlRow,
} from "./protocol";

declare const WebSocketPair: {
  new (): { 0: CfWebSocket; 1: CfWebSocket };
};

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

const HUB_DDL = `
CREATE TABLE IF NOT EXISTS agents (
  id TEXT PRIMARY KEY,
  public_key TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  lan_urls TEXT NOT NULL DEFAULT '[]',
  egress_hash TEXT NOT NULL DEFAULT '',
  card TEXT NOT NULL DEFAULT '{}',
  mcp_tools TEXT NOT NULL DEFAULT '[]',
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_tasks (
  task_id TEXT PRIMARY KEY,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,
  auth_header TEXT NOT NULL,
  payload TEXT NOT NULL,
  enqueued_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pending_target_time
  ON pending_tasks(target_id, enqueued_at ASC);

CREATE TABLE IF NOT EXISTS task_snapshots (
  task_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  caller_id TEXT NOT NULL,
  state TEXT NOT NULL,
  task_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (target_id, task_id)
);
CREATE INDEX IF NOT EXISTS idx_snapshots_expires
  ON task_snapshots(expires_at ASC);

CREATE TABLE IF NOT EXISTS caller_verifiers (
  token_sha256 TEXT PRIMARY KEY,
  actor_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
`;

interface WsAttachment {
  agentId: string;
  sessionId: string;
  egressHash: string;
}

interface PendingForward {
  sessionId: string;
  timer: ReturnType<typeof setTimeout>;
  resolve: (response: Response) => void;
  streamController?: ReadableStreamDefaultController<Uint8Array>;
}

interface AuthenticatedCaller {
  callerId: string;
  actor: Actor;
  authHeader: string;
  viaHubAdminOrStatic: boolean;
}

interface StoredAgentRow {
  id: string;
  public_key: string;
  status: string;
  lan_urls: string[];
  egress_hash: string;
  card: Record<string, unknown>;
  mcp_tools: unknown[];
  display_name?: string;
  updated_at: number;
}

function jsonResponse(body: unknown, status = 200, extraHeaders?: Record<string, string>): Response {
  const headers = new Headers({
    "content-type": "application/json",
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "GET, POST, PUT, DELETE, OPTIONS",
  });
  if (extraHeaders) {
    for (const [k, v] of Object.entries(extraHeaders)) {
      headers.set(k, v);
    }
  }
  return new Response(JSON.stringify(body), { status, headers });
}

function unauthorizedResponse(message: string): Response {
  return jsonResponse({ error: message }, 401, { "www-authenticate": "Bearer" });
}

function payloadTooLargeResponse(): Response {
  return jsonResponse(
    {
      jsonrpc: "2.0",
      id: null,
      error: {
        code: -32600,
        message: "relay_payload_too_large: exceeds 900 KiB limit",
        data: {
          code: "relay_payload_too_large",
          max_bytes: MAX_RELAY_BODY_BYTES,
          http_status: 413,
        },
      },
    },
    413,
  );
}

function peerOfflineResponse(id: unknown, reason: string): Response {
  return jsonResponse(
    {
      jsonrpc: "2.0",
      id: id ?? null,
      error: {
        code: -32010,
        message: `peer_offline: ${reason}`,
        data: {
          code: "peer_offline",
          http_status: 503,
        },
      },
    },
    503,
  );
}

function jsonrpcOk(id: unknown, result: unknown): Response {
  return jsonResponse({
    jsonrpc: "2.0",
    id: id ?? null,
    result,
  });
}

function jsonrpcErr(id: unknown, code: number, message: string, data?: unknown): Response {
  const error: Record<string, unknown> = { code, message };
  if (data !== undefined) {
    error.data = data;
  }
  return jsonResponse({
    jsonrpc: "2.0",
    id: id ?? null,
    error,
  });
}

function extractBearer(headers: Headers): string | null {
  const raw = headers.get("authorization")?.trim();
  if (!raw) {
    return null;
  }
  if (raw.length >= 7 && raw.slice(0, 7).toLowerCase() === "bearer ") {
    const tok = raw.slice(7).trim();
    return tok.length > 0 ? tok : null;
  }
  return null;
}

function extractClientIp(request: Request): string {
  const cfIp = request.headers.get("cf-connecting-ip")?.trim();
  if (cfIp) {
    return cfIp;
  }
  const xff = request.headers.get("x-forwarded-for")?.split(",")[0]?.trim();
  if (xff) {
    return xff;
  }
  return "127.0.0.1";
}

function makeWsUpgradeResponse(clientWs: CfWebSocket): Response {
  const init = { status: 101, webSocket: clientWs } as ResponseInit & { webSocket: CfWebSocket };
  const resp = new Response(null, init);
  if (!(resp as unknown as { webSocket?: CfWebSocket }).webSocket) {
    Object.defineProperty(resp, "webSocket", { value: clientWs, enumerable: true });
  }
  return resp;
}

function normalizeA2aState(raw: string): string {
  switch (raw.trim().toLowerCase()) {
    case "submitted":
      return "submitted";
    case "working":
      return "working";
    case "completed":
      return "completed";
    case "rejected":
      return "rejected";
    case "canceled":
    case "cancelled":
      return "canceled";
    case "expired":
      return "expired";
    default:
      return "failed";
  }
}

function isTerminalState(raw: string): boolean {
  const norm = normalizeA2aState(raw);
  return norm === "completed" || norm === "failed" || norm === "rejected" || norm === "canceled" || norm === "expired";
}

function extractTaskIdFromParams(params: Record<string, unknown> | null): string | null {
  if (!params) {
    return null;
  }
  const msg = (params.message && typeof params.message === "object"
    ? (params.message as Record<string, unknown>)
    : null);
  const candidates = [
    params.id,
    msg?.taskId,
    params.taskId,
    msg?.task_id,
    params.task_id,
  ];
  for (const c of candidates) {
    if (typeof c === "string" && c.trim().length > 0) {
      return c.trim();
    }
  }
  return null;
}

function extractSendTaskId(params: Record<string, unknown> | null): string | null {
  if (!params) {
    return null;
  }
  const msg = (params.message && typeof params.message === "object"
    ? (params.message as Record<string, unknown>)
    : null);
  const pId = typeof params.id === "string" && params.id.trim().length > 0 ? params.id.trim() : null;
  const mId =
    typeof msg?.taskId === "string" && msg.taskId.trim().length > 0 ? msg.taskId.trim() : null;
  if (pId && mId && pId !== mId) {
    throw new Error("conflicting params.id and params.message.taskId");
  }
  const chosen =
    pId ??
    mId ??
    (typeof params.taskId === "string" && params.taskId.trim().length > 0
      ? params.taskId.trim()
      : null) ??
    (typeof params.task_id === "string" && params.task_id.trim().length > 0
      ? params.task_id.trim()
      : null);
  if (!chosen) {
    return null;
  }
  if (chosen.length > 128 || !/^[A-Za-z0-9._:-]+$/.test(chosen)) {
    throw new Error("invalid task_id format");
  }
  return chosen;
}

function extractContextId(params: Record<string, unknown> | null): string {
  if (params) {
    const msg =
      params.message && typeof params.message === "object"
        ? (params.message as Record<string, unknown>)
        : null;
    const meta =
      params.metadata && typeof params.metadata === "object"
        ? (params.metadata as Record<string, unknown>)
        : null;
    const candidates = [
      msg?.contextId,
      params.contextId,
      params.sessionId,
      msg?.sessionId,
      meta?.contextId,
      meta?.sessionId,
      params.conversation_key,
    ];
    for (const c of candidates) {
      if (typeof c === "string" && c.trim().length > 0) {
        return c.trim();
      }
    }
  }
  return `sess_${crypto.randomUUID().replace(/-/g, "").slice(0, 12)}`;
}

async function readBodyWithCap(request: Request): Promise<Uint8Array | Response> {
  const clRaw = request.headers.get("content-length");
  if (clRaw) {
    const cl = Number(clRaw.trim());
    if (Number.isFinite(cl) && cl > MAX_RELAY_BODY_BYTES * 2) {
      return payloadTooLargeResponse();
    }
  }
  if (!request.body) {
    return new Uint8Array(0);
  }
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  let exceeded = false;
  const drainCap = MAX_RELAY_BODY_BYTES * 2;

  while (true) {
    const { done, value } = await reader.read();
    if (done) {
      break;
    }
    if (!value || value.byteLength === 0) {
      continue;
    }
    total += value.byteLength;
    if (total > MAX_RELAY_BODY_BYTES) {
      exceeded = true;
      if (total > drainCap) {
        try {
          await reader.cancel();
        } catch {
          // ignore
        }
        return payloadTooLargeResponse();
      }
    } else {
      chunks.push(value);
    }
  }

  if (exceeded) {
    return payloadTooLargeResponse();
  }

  const out = new Uint8Array(total);
  let offset = 0;
  for (const ch of chunks) {
    out.set(ch, offset);
    offset += ch.byteLength;
  }
  return out;
}

export class A2AHub {
  private readonly ctx: CfDurableObjectState;
  private readonly env: HubEnv;
  private schemaReady = false;
  private pkiVersion = 1;
  private clockOffsetSecs = 0;
  private readonly replayCache = new ReplayJtiCache();
  private readonly pendingForwards = new Map<string, PendingForward>();
  private readonly flushedInSession = new Map<string, Set<string>>();
  private fallbackSalt = "marklet-cf-hub-default-salt";

  constructor(ctx: CfDurableObjectState, env: HubEnv) {
    this.ctx = ctx;
    this.env = env;
    if (typeof this.ctx.setWebSocketAutoResponse === "function") {
      try {
        const pairCtor = (globalThis as Record<string, unknown>).WebSocketRequestResponsePair as
          | (new (req: string, res: string) => unknown)
          | undefined;
        if (pairCtor) {
          this.ctx.setWebSocketAutoResponse(
            new pairCtor('{"type":"ping"}', '{"type":"pong"}'),
          );
        }
      } catch {
        // ignore if unsupported in test mock
      }
    }
    this.ensureSchema();
  }

  public setTestClockOffsetSecs(offsetSecs: number): void {
    this.clockOffsetSecs = offsetSecs;
  }

  private nowMs(): number {
    return Date.now() + this.clockOffsetSecs * 1000;
  }

  private nowSecs(): number {
    return Math.floor(this.nowMs() / 1000);
  }

  private nowIso(): string {
    return new Date(this.nowMs()).toISOString();
  }

  private taskTtlSecs(): number {
    const raw = this.env.HUB_TASK_TTL_SECS ? Number(this.env.HUB_TASK_TTL_SECS) : NaN;
    if (Number.isFinite(raw) && raw > 0) {
      return Math.floor(raw);
    }
    return DEFAULT_TASK_TTL_SECS;
  }

  private egressSalt(): string {
    return this.env.HUB_EGRESS_SALT?.trim() || this.fallbackSalt;
  }

  private ensureSchema(): void {
    if (this.schemaReady) {
      return;
    }
    this.ctx.storage.sql.exec(HUB_DDL);
    const cols = this.ctx.storage.sql.exec("PRAGMA table_info(agents)").toArray();
    if (!cols.some((c) => c.name === "display_name")) {
      this.ctx.storage.sql.exec("ALTER TABLE agents ADD COLUMN display_name TEXT");
    }
    this.schemaReady = true;
  }

  private getAgent(agentId: string): StoredAgentRow | null {
    const rows = this.ctx.storage.sql
      .exec(
        "SELECT id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name FROM agents WHERE id = ?1",
        agentId,
      )
      .toArray();
    if (rows.length === 0) {
      return null;
    }
    return this.rowToAgent(rows[0]);
  }

  private listAgents(): StoredAgentRow[] {
    const rows = this.ctx.storage.sql
      .exec(
        "SELECT id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name FROM agents ORDER BY id ASC",
      )
      .toArray();
    return rows.map((r) => this.rowToAgent(r));
  }

  private rowToAgent(row: SqlRow): StoredAgentRow {
    let lanUrls: string[] = [];
    try {
      lanUrls = JSON.parse(String(row.lan_urls ?? "[]")) as string[];
    } catch {
      lanUrls = [];
    }
    let card: Record<string, unknown> = {};
    try {
      card = JSON.parse(String(row.card ?? "{}")) as Record<string, unknown>;
    } catch {
      card = {};
    }
    let mcpTools: unknown[] = [];
    try {
      mcpTools = JSON.parse(String(row.mcp_tools ?? "[]")) as unknown[];
    } catch {
      mcpTools = [];
    }
    return {
      id: String(row.id),
      public_key: String(row.public_key ?? ""),
      status: String(row.status ?? "active"),
      lan_urls: Array.isArray(lanUrls) ? lanUrls : [],
      egress_hash: String(row.egress_hash ?? ""),
      card: card && typeof card === "object" ? card : {},
      mcp_tools: Array.isArray(mcpTools) ? mcpTools : [],
      display_name: typeof row.display_name === "string" ? row.display_name : undefined,
      updated_at: Number(row.updated_at ?? 0),
    };
  }

  private isAgentOnline(agentId: string): boolean {
    const sockets = this.ctx.getWebSockets(agentId);
    return sockets.some((ws) => ws.readyState === 1);
  }

  private activeSocketFor(agentId: string): { ws: CfWebSocket; attachment: WsAttachment } | null {
    const sockets = this.ctx.getWebSockets(agentId);
    for (let i = sockets.length - 1; i >= 0; i--) {
      const ws = sockets[i];
      if (ws.readyState === 1) {
        const att = (ws.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
        if (att.agentId === agentId && att.sessionId) {
          return {
            ws,
            attachment: {
              agentId: att.agentId,
              sessionId: att.sessionId,
              egressHash: att.egressHash ?? "",
            },
          };
        }
      }
    }
    return null;
  }

  private toAgentView(row: StoredAgentRow): HubAgentRecordView {
    const online = row.status === "active" && this.isAgentOnline(row.id);
    const view: HubAgentRecordView = {
      agent_id: row.id,
      public_key: row.public_key,
      status: row.status,
      egress_hash: row.egress_hash,
      lan_urls: row.lan_urls,
      card: row.card,
      online,
      updated_at: row.updated_at,
    };
    if (row.display_name) {
      view.display_name = row.display_name;
    }
    return view;
  }

  private authenticateAdmin(headers: Headers): boolean {
    const adminToken = this.env.HUB_ADMIN_TOKEN?.trim();
    if (!adminToken) {
      return false;
    }
    const presented = extractBearer(headers);
    if (!presented) {
      return false;
    }
    return constantTimeEqual(presented, adminToken);
  }

  private async authenticateCaller(
    headers: Headers,
    rawBody: Uint8Array,
    targetAud: string | null,
    allowHubAud: boolean,
    allowAdminToken: boolean,
  ): Promise<AuthenticatedCaller> {
    const presented = extractBearer(headers);
    if (!presented) {
      throw new Error("unauthorized: missing bearer token");
    }

    if (isEddsaJwtToken(presented)) {
      let expectedAud = targetAud ?? "hub";
      if (allowHubAud) {
        const unverifiedAud = extractUnverifiedJwtField(presented, "aud");
        if (unverifiedAud === "hub") {
          expectedAud = "hub";
        } else if (targetAud && unverifiedAud === targetAud) {
          expectedAud = targetAud;
        }
      }
      const claims = await verifyEdDsaJwt({
        token: presented,
        expectedAud,
        rawBody,
        getAgentPublicKey: async (iss) => {
          const row = this.getAgent(iss);
          if (!row || row.status !== "active" || !row.public_key.trim()) {
            return null;
          }
          return row.public_key;
        },
        replayCache: this.replayCache,
        nowSecs: this.nowSecs(),
      });
      return {
        callerId: claims.iss,
        actor: { kind: "system", id: claims.iss },
        authHeader: `Bearer ${presented}`,
        viaHubAdminOrStatic: false,
      };
    }

    const sha = await sha256Hex(presented);
    const verifierRows = this.ctx.storage.sql
      .exec("SELECT actor_json FROM caller_verifiers WHERE token_sha256 = ?1", sha)
      .toArray();
    if (verifierRows.length > 0) {
      const actor = JSON.parse(String(verifierRows[0].actor_json)) as Actor;
      if (actor.id.toLowerCase() !== "local") {
        return {
          callerId: `${actor.kind}:${actor.id}`,
          actor,
          authHeader: `Bearer ${presented}`,
          viaHubAdminOrStatic: false,
        };
      }
    }

    if (allowAdminToken && this.authenticateAdmin(headers)) {
      return {
        callerId: "system:hub-admin",
        actor: { kind: "system", id: "hub-admin" },
        authHeader: `Bearer ${presented}`,
        viaHubAdminOrStatic: true,
      };
    }

    throw new Error("unauthorized: invalid bearer token");
  }

  private purgeExpired(): void {
    const nowSecs = this.nowSecs();
    const nowMs = this.nowMs();
    const nowIso = this.nowIso();

    const expiredRows = this.ctx.storage.sql
      .exec("SELECT target_id, task_id FROM pending_tasks WHERE expires_at <= ?1", nowSecs)
      .toArray();
    if (expiredRows.length > 0) {
      this.ctx.storage.sql.exec("DELETE FROM pending_tasks WHERE expires_at <= ?1", nowSecs);
      for (const row of expiredRows) {
        const targetId = String(row.target_id);
        const taskId = String(row.task_id);
        const snapRows = this.ctx.storage.sql
          .exec(
            "SELECT task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
            targetId,
            taskId,
          )
          .toArray();
        let taskVal: Record<string, unknown> = { id: taskId, kind: "task", artifacts: [] };
        if (snapRows.length > 0) {
          try {
            taskVal = JSON.parse(String(snapRows[0].task_json)) as Record<string, unknown>;
          } catch {
            // ignore
          }
        }
        taskVal.status = {
          state: "failed",
          message: {
            role: "agent",
            parts: [{ kind: "text", text: "inbox_expired: task expired in hub queue after TTL" }],
          },
          timestamp: nowIso,
        };
        this.ctx.storage.sql.exec(
          "UPDATE task_snapshots SET state = 'expired', task_json = ?1, updated_at = ?2 WHERE target_id = ?3 AND task_id = ?4 AND state = 'submitted'",
          JSON.stringify(taskVal),
          nowMs,
          targetId,
          taskId,
        );
      }
    }

    this.ctx.storage.sql.exec(
      "DELETE FROM task_snapshots WHERE expires_at <= ?1 AND state != 'submitted'",
      nowSecs - 60,
    );
  }

  private failPendingForSession(sessionId: string, reason: string): void {
    for (const [reqId, pf] of this.pendingForwards.entries()) {
      if (pf.sessionId !== sessionId) {
        continue;
      }
      clearTimeout(pf.timer);
      this.pendingForwards.delete(reqId);
      if (pf.streamController) {
        try {
          pf.streamController.close();
        } catch {
          // ignore
        }
      } else {
        pf.resolve(peerOfflineResponse(null, reason));
      }
    }
  }

  private flushPendingTasks(ws: CfWebSocket, agentId: string, sessionId: string): number {
    this.purgeExpired();
    const nowSecs = this.nowSecs();
    const rows = this.ctx.storage.sql
      .exec(
        "SELECT task_id, caller_id, auth_header, payload, enqueued_at FROM pending_tasks WHERE target_id = ?1 AND expires_at > ?2 ORDER BY enqueued_at ASC, rowid ASC",
        agentId,
        nowSecs,
      )
      .toArray();
    let flushedSet = this.flushedInSession.get(sessionId);
    if (!flushedSet) {
      flushedSet = new Set<string>();
      this.flushedInSession.set(sessionId, flushedSet);
    }
    for (const row of rows) {
      const taskId = String(row.task_id);
      if (flushedSet.has(taskId)) {
        continue;
      }
      flushedSet.add(taskId);
      const frame: HubServerFrame = {
        type: "offline_task",
        task_id: taskId,
        caller_id: String(row.caller_id),
        auth_header: String(row.auth_header),
        payload: String(row.payload),
        enqueued_at: Number(row.enqueued_at),
      };
      ws.send(JSON.stringify(frame));
    }
    return rows.length;
  }

  async fetch(request: Request): Promise<Response> {
    this.ensureSchema();
    if (request.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: {
          "access-control-allow-origin": "*",
          "access-control-allow-headers": "*",
          "access-control-allow-methods": "GET, POST, PUT, DELETE, OPTIONS",
        },
      });
    }

    const url = new URL(request.url);
    const path = url.pathname;

    if (request.method === "GET" && path === "/_relay/v1/health") {
      this.purgeExpired();
      const onlineCount = this.ctx.getWebSockets().filter((ws) => ws.readyState === 1).length;
      const queuedRows = this.ctx.storage.sql
        .exec("SELECT COUNT(*) AS cnt FROM pending_tasks WHERE expires_at > ?1", this.nowSecs())
        .toArray();
      return jsonResponse({
        status: "ok",
        peer_online: onlineCount > 0,
        online_agents: onlineCount,
        inbox_queued: Number(queuedRows[0]?.cnt ?? 0),
      });
    }

    if (request.method === "GET" && path === "/ws") {
      return this.handleWsUpgrade(request, url);
    }

    if (request.method === "GET" && path === "/agents") {
      return this.handleListAgents(request);
    }

    const agentMatch = /^\/agents\/([^/]+)$/.exec(path);
    if (request.method === "GET" && agentMatch) {
      return this.handleGetAgent(request, decodeURIComponent(agentMatch[1]));
    }

    const adminMatch = /^\/admin\/agents\/([^/]+)$/.exec(path);
    if (adminMatch) {
      const targetId = decodeURIComponent(adminMatch[1]);
      if (request.method === "PUT") {
        return this.handleAdminUpsert(request, targetId);
      }
      if (request.method === "DELETE") {
        return this.handleAdminRevoke(request, targetId);
      }
    }
    const adminRevokeMatch = /^\/admin\/agents\/([^/]+)\/revoke$/.exec(path);
    if (request.method === "POST" && adminRevokeMatch) {
      return this.handleAdminRevoke(request, decodeURIComponent(adminRevokeMatch[1]));
    }

    const cardMatch = /^\/relay\/([^/]+)\/\.well-known\/(agent-card\.json|agent\.json)$/.exec(path);
    if (request.method === "GET" && cardMatch) {
      return this.handleRelayAgentCard(request, url, decodeURIComponent(cardMatch[1]));
    }

    const mcpMatch = /^\/relay\/([^/]+)\/mcp$/.exec(path);
    if (mcpMatch) {
      if (request.method !== "POST") {
        return new Response(null, { status: 405 });
      }
      return this.handleRelayMcp(request, decodeURIComponent(mcpMatch[1]));
    }

    const relayMatch = /^\/relay\/([^/]+)$/.exec(path);
    if (request.method === "POST" && relayMatch) {
      return this.handleRelayA2a(request, decodeURIComponent(relayMatch[1]));
    }

    return jsonResponse({ error: "not_found" }, 404);
  }

  private async handleWsUpgrade(request: Request, url: URL): Promise<Response> {
    const rawId = (url.searchParams.get("id") ?? url.searchParams.get("peer_id") ?? "").trim();
    let agentId: string;
    try {
      agentId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }

    const bearer = extractBearer(request.headers);
    if (!bearer) {
      return unauthorizedResponse("unauthorized: missing bearer token");
    }

    const existing = this.getAgent(agentId);
    if (existing && existing.status === "revoked") {
      return unauthorizedResponse("unauthorized: agent key revoked");
    }

    const clientIp = extractClientIp(request);
    const egressHash = await computeEgressHash(clientIp, this.egressSalt());
    const nowMs = this.nowMs();

    if (isEddsaJwtToken(bearer)) {
      try {
        const claims = await verifyEdDsaJwt({
          token: bearer,
          expectedAud: "hub",
          rawBody: new Uint8Array(0),
          getAgentPublicKey: async (iss) => {
            const row = this.getAgent(iss);
            if (!row || row.status !== "active" || !row.public_key.trim()) {
              return null;
            }
            return row.public_key;
          },
          replayCache: this.replayCache,
          nowSecs: this.nowSecs(),
        });
        if (claims.iss !== agentId) {
          return unauthorizedResponse(
            `unauthorized: jwt iss \`${claims.iss}\` does not match ?id=${agentId}`,
          );
        }
        this.ctx.storage.sql.exec(
          "UPDATE agents SET egress_hash = ?1, updated_at = ?2 WHERE id = ?3",
          egressHash,
          nowMs,
          agentId,
        );
      } catch (e) {
        return unauthorizedResponse((e as Error).message);
      }
    } else if (
      this.env.HUB_DAEMON_TOKEN &&
      constantTimeEqual(bearer, this.env.HUB_DAEMON_TOKEN.trim())
    ) {
      this.ctx.storage.sql.exec(
        `INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at)
         VALUES (?1, '', 'active', '[]', ?2, '{}', '[]', ?3)
         ON CONFLICT(id) DO UPDATE SET
           egress_hash = excluded.egress_hash,
           updated_at = excluded.updated_at
         WHERE agents.status != 'revoked'`,
        agentId,
        egressHash,
        nowMs,
      );
    } else {
      return unauthorizedResponse("unauthorized: invalid hub auth credential");
    }

    // Close any prior active WS for this agentId
    for (const prev of this.ctx.getWebSockets(agentId)) {
      const att = (prev.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
      if (att.sessionId) {
        this.failPendingForSession(att.sessionId, "agent replaced ws session");
        this.flushedInSession.delete(att.sessionId);
      }
      try {
        prev.close(1000, "replaced");
      } catch {
        // ignore
      }
    }

    const pair = new WebSocketPair();
    const clientWs = pair[0];
    const serverWs = pair[1];
    const sessionId = `ws_${crypto.randomUUID().replace(/-/g, "")}`;
    const attachment: WsAttachment = { agentId, sessionId, egressHash };

    this.ctx.acceptWebSocket(serverWs, [agentId, sessionId]);
    serverWs.serializeAttachment(attachment);

    this.flushPendingTasks(serverWs, agentId, sessionId);

    return makeWsUpgradeResponse(clientWs);
  }

  async webSocketMessage(ws: CfWebSocket, message: string | ArrayBuffer): Promise<void> {
    this.ensureSchema();
    const att = (ws.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
    if (!att.agentId || !att.sessionId) {
      return;
    }
    const agentId = att.agentId;
    const sessionId = att.sessionId;
    const egressHash = att.egressHash ?? "";

    const rawText = typeof message === "string" ? message : textDecoder.decode(message);
    let frame: HubClientFrame;
    try {
      frame = JSON.parse(rawText) as HubClientFrame;
    } catch {
      return;
    }

    switch (frame.type) {
      case "ping": {
        ws.send(JSON.stringify({ type: "pong" } satisfies HubServerFrame));
        break;
      }
      case "register": {
        const nowMs = this.nowMs();
        const lanUrls = Array.isArray(frame.lan_urls) ? frame.lan_urls : [];
        const card = frame.card && typeof frame.card === "object" ? frame.card : {};
        const mcpTools = Array.isArray(frame.mcp_tools) ? frame.mcp_tools : [];
        this.ctx.storage.sql.exec(
          `UPDATE agents
           SET lan_urls = ?1, egress_hash = ?2, card = ?3, mcp_tools = ?4, updated_at = ?5
           WHERE id = ?6 AND status = 'active'`,
          JSON.stringify(lanUrls),
          egressHash,
          JSON.stringify(card),
          JSON.stringify(mcpTools),
          nowMs,
          agentId,
        );
        if (Array.isArray(frame.token_verifiers)) {
          for (const v of frame.token_verifiers) {
            if (!v?.actor?.id || v.actor.id.toLowerCase() === "local") {
              continue;
            }
            this.ctx.storage.sql.exec(
              `INSERT INTO caller_verifiers (token_sha256, actor_json, updated_at)
               VALUES (?1, ?2, ?3)
               ON CONFLICT(token_sha256) DO UPDATE SET
                 actor_json = excluded.actor_json,
                 updated_at = excluded.updated_at`,
              v.token_sha256,
              JSON.stringify(v.actor),
              nowMs,
            );
          }
        }
        const pendingCntRows = this.ctx.storage.sql
          .exec(
            "SELECT COUNT(*) AS cnt FROM pending_tasks WHERE target_id = ?1 AND expires_at > ?2",
            agentId,
            this.nowSecs(),
          )
          .toArray();
        const regFrame: HubServerFrame = {
          type: "registered",
          agent_id: agentId,
          egress_hash: egressHash,
          inbox_pending: Number(pendingCntRows[0]?.cnt ?? 0),
          pki_version: this.pkiVersion,
        };
        ws.send(JSON.stringify(regFrame));
        this.flushPendingTasks(ws, agentId, sessionId);
        break;
      }
      case "forward_res": {
        const pf = this.pendingForwards.get(frame.request_id);
        if (!pf) {
          break;
        }
        clearTimeout(pf.timer);
        this.pendingForwards.delete(frame.request_id);

        const decoded = base64Decode(frame.body_b64 || "");
        if (decoded.byteLength > MAX_RELAY_BODY_BYTES) {
          pf.resolve(payloadTooLargeResponse());
          break;
        }
        const headers = new Headers();
        if (Array.isArray(frame.headers)) {
          for (const [k, v] of frame.headers) {
            if (k.toLowerCase() !== "content-length" && k.toLowerCase() !== "transfer-encoding") {
              headers.set(k, v);
            }
          }
        }
        const bodyCopy = new Uint8Array(decoded.byteLength);
        bodyCopy.set(decoded);
        pf.resolve(new Response(bodyCopy, { status: frame.status, headers }));
        break;
      }
      case "stream_start": {
        const pf = this.pendingForwards.get(frame.request_id);
        if (!pf) {
          break;
        }
        clearTimeout(pf.timer);
        const headers = new Headers();
        if (Array.isArray(frame.headers)) {
          for (const [k, v] of frame.headers) {
            if (k.toLowerCase() !== "content-length" && k.toLowerCase() !== "transfer-encoding") {
              headers.set(k, v);
            }
          }
        }
        if (!headers.has("content-type")) {
          headers.set("content-type", "text/event-stream");
        }
        const stream = new ReadableStream<Uint8Array>({
          start: (controller) => {
            pf.streamController = controller;
          },
          cancel: () => {
            this.pendingForwards.delete(frame.request_id);
          },
        });
        pf.resolve(new Response(stream, { status: frame.status || 200, headers }));
        break;
      }
      case "stream_chunk": {
        const pf = this.pendingForwards.get(frame.request_id);
        if (!pf?.streamController) {
          break;
        }
        if (frame.data) {
          pf.streamController.enqueue(textEncoder.encode(frame.data));
        }
        break;
      }
      case "stream_end": {
        const pf = this.pendingForwards.get(frame.request_id);
        if (!pf) {
          break;
        }
        clearTimeout(pf.timer);
        this.pendingForwards.delete(frame.request_id);
        if (pf.streamController) {
          try {
            pf.streamController.close();
          } catch {
            // ignore
          }
        } else {
          pf.resolve(peerOfflineResponse(null, frame.error ?? "stream aborted"));
        }
        break;
      }
      case "offline_ack": {
        const normState = normalizeA2aState(frame.status);
        const taskJson = this.normalizeTaskJson(
          frame.task_json,
          frame.task_id,
          frame.local_trace_id,
          frame.error,
        );
        const nowMs = this.nowMs();
        const expSecs = this.nowSecs() + Math.max(this.taskTtlSecs(), 60);
        if (frame.terminal || normState === "working") {
          this.ctx.storage.sql.exec(
            "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
            agentId,
            frame.task_id,
          );
        }
        if (frame.terminal) {
          this.ctx.storage.sql.exec(
            `UPDATE task_snapshots
             SET state = ?1, task_json = ?2, updated_at = ?3, expires_at = MAX(expires_at, ?4)
             WHERE target_id = ?5 AND task_id = ?6 AND state != 'expired'`,
            normState,
            JSON.stringify(taskJson),
            nowMs,
            expSecs,
            agentId,
            frame.task_id,
          );
        } else {
          this.ctx.storage.sql.exec(
            `UPDATE task_snapshots
             SET state = ?1, task_json = ?2, updated_at = ?3
             WHERE target_id = ?4 AND task_id = ?5
               AND state NOT IN ('completed', 'failed', 'rejected', 'canceled', 'expired')`,
            normState,
            JSON.stringify(taskJson),
            nowMs,
            agentId,
            frame.task_id,
          );
        }
        break;
      }
      case "task_sync": {
        const normState = normalizeA2aState(frame.state);
        const taskJson = this.normalizeTaskJson(
          frame.task_json,
          frame.task_id,
          frame.local_trace_id,
          undefined,
        );
        const nowMs = this.nowMs();
        const expSecs = this.nowSecs() + Math.max(this.taskTtlSecs(), 60);
        const existingRows = this.ctx.storage.sql
          .exec(
            "SELECT caller_id, state FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
            agentId,
            frame.task_id,
          )
          .toArray();
        if (existingRows.length > 0) {
          const existingCaller = String(existingRows[0].caller_id);
          const existingState = String(existingRows[0].state);
          if (frame.caller_id && frame.caller_id !== existingCaller) {
            break;
          }
          if (existingState === "expired") {
            break;
          }
          if (isTerminalState(existingState) && !frame.terminal) {
            break;
          }
          this.ctx.storage.sql.exec(
            `UPDATE task_snapshots
             SET state = ?1, task_json = ?2, updated_at = ?3, expires_at = MAX(expires_at, ?4)
             WHERE target_id = ?5 AND task_id = ?6`,
            normState,
            JSON.stringify(taskJson),
            nowMs,
            expSecs,
            agentId,
            frame.task_id,
          );
        } else if (frame.caller_id) {
          this.ctx.storage.sql.exec(
            `INSERT INTO task_snapshots (task_id, target_id, caller_id, state, task_json, updated_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)`,
            frame.task_id,
            agentId,
            frame.caller_id,
            normState,
            JSON.stringify(taskJson),
            nowMs,
            expSecs,
          );
        }
        if (frame.terminal) {
          this.ctx.storage.sql.exec(
            "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
            agentId,
            frame.task_id,
          );
        }
        break;
      }
    }
  }

  async webSocketClose(ws: CfWebSocket): Promise<void> {
    const att = (ws.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
    if (att.sessionId) {
      this.failPendingForSession(att.sessionId, "agent ws closed");
      this.flushedInSession.delete(att.sessionId);
    }
  }

  async webSocketError(ws: CfWebSocket): Promise<void> {
    const att = (ws.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
    if (att.sessionId) {
      this.failPendingForSession(att.sessionId, "agent ws error");
      this.flushedInSession.delete(att.sessionId);
    }
    try {
      ws.close(1011, "ws_error");
    } catch {
      // ignore
    }
  }

  private normalizeTaskJson(
    raw: Record<string, unknown>,
    taskId: string,
    localTraceId?: string,
    error?: string,
  ): Record<string, unknown> {
    const obj: Record<string, unknown> =
      raw && typeof raw === "object"
        ? { ...raw }
        : {
            id: taskId,
            kind: "task",
            status: {
              state: "failed",
              message: { role: "agent", parts: [{ kind: "text", text: error ?? "error" }] },
              timestamp: this.nowIso(),
            },
            artifacts: [],
          };
    obj.id = taskId;
    if (localTraceId) {
      const meta =
        obj.metadata && typeof obj.metadata === "object"
          ? { ...(obj.metadata as Record<string, unknown>) }
          : {};
      meta.localTraceId = localTraceId;
      obj.metadata = meta;
    }
    if (error) {
      const st =
        obj.status && typeof obj.status === "object"
          ? { ...(obj.status as Record<string, unknown>) }
          : {};
      if (!st.message) {
        st.message = { role: "agent", parts: [{ kind: "text", text: error }] };
      }
      obj.status = st;
    }
    return obj;
  }

  private async handleAdminUpsert(request: Request, rawId: string): Promise<Response> {
    if (!this.authenticateAdmin(request.headers)) {
      return unauthorizedResponse("unauthorized: invalid hub admin token");
    }
    let agentId: string;
    try {
      agentId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }
    let body: AdminAgentUpsertRequest;
    try {
      body = (await request.json()) as AdminAgentUpsertRequest;
    } catch {
      return jsonResponse({ error: "invalid JSON body" }, 400);
    }

    let canonicalB64: string;
    try {
      const parsed = await parseEd25519PublicKey(body.public_key ?? "");
      canonicalB64 = parsed.canonicalB64;
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }

    const status = (body.status ?? "active").trim() || "active";
    if (status !== "active" && status !== "revoked") {
      return jsonResponse({ error: `invalid agent status \`${status}\`` }, 400);
    }
    if (status === "revoked") {
      return this.revokeAgentInner(agentId);
    }

    const nowMs = this.nowMs();
    const displayName = body.display_name?.trim() || null;
    this.ctx.storage.sql.exec(
      `INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at, display_name)
       VALUES (?1, ?2, ?3, '[]', '', '{}', '[]', ?4, ?5)
       ON CONFLICT(id) DO UPDATE SET
         public_key = excluded.public_key,
         status = excluded.status,
         updated_at = excluded.updated_at,
         display_name = COALESCE(excluded.display_name, agents.display_name)`,
      agentId,
      canonicalB64,
      status,
      nowMs,
      displayName,
    );
    this.pkiVersion += 1;
    const row = this.getAgent(agentId);
    return jsonResponse({
      agent_id: row?.id ?? agentId,
      public_key: row?.public_key ?? canonicalB64,
      status: row?.status ?? status,
      display_name: row?.display_name,
      updated_at: row?.updated_at ?? nowMs,
    });
  }

  private async handleAdminRevoke(request: Request, rawId: string): Promise<Response> {
    if (!this.authenticateAdmin(request.headers)) {
      return unauthorizedResponse("unauthorized: invalid hub admin token");
    }
    let agentId: string;
    try {
      agentId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }
    return this.revokeAgentInner(agentId);
  }

  private revokeAgentInner(agentId: string): Response {
    const nowMs = this.nowMs();
    const nowIso = this.nowIso();
    this.ctx.storage.sql.exec(
      `INSERT INTO agents (id, public_key, status, lan_urls, egress_hash, card, mcp_tools, updated_at)
       VALUES (?1, '', 'revoked', '[]', '', '{}', '[]', ?2)
       ON CONFLICT(id) DO UPDATE SET
         status = 'revoked',
         lan_urls = '[]',
         egress_hash = '',
         updated_at = excluded.updated_at`,
      agentId,
      nowMs,
    );

    const purgedRows = this.ctx.storage.sql
      .exec("SELECT task_id FROM pending_tasks WHERE target_id = ?1", agentId)
      .toArray();
    this.ctx.storage.sql.exec("DELETE FROM pending_tasks WHERE target_id = ?1", agentId);

    for (const row of purgedRows) {
      const taskId = String(row.task_id);
      const snapRows = this.ctx.storage.sql
        .exec(
          "SELECT task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
          agentId,
          taskId,
        )
        .toArray();
      let taskVal: Record<string, unknown> = { id: taskId, kind: "task", artifacts: [] };
      if (snapRows.length > 0) {
        try {
          taskVal = JSON.parse(String(snapRows[0].task_json)) as Record<string, unknown>;
        } catch {
          // ignore
        }
      }
      taskVal.status = {
        state: "failed",
        message: {
          role: "agent",
          parts: [{ kind: "text", text: "peer_revoked: target agent key was revoked" }],
        },
        timestamp: nowIso,
      };
      this.ctx.storage.sql.exec(
        "UPDATE task_snapshots SET state = 'failed', task_json = ?1, updated_at = ?2 WHERE target_id = ?3 AND task_id = ?4",
        JSON.stringify(taskVal),
        nowMs,
        agentId,
        taskId,
      );
    }

    this.pkiVersion += 1;

    // 1. Drop revoked agent's active WS sockets immediately
    const revokedSockets = new Set(this.ctx.getWebSockets(agentId));
    for (const ws of revokedSockets) {
      const att = (ws.deserializeAttachment() ?? {}) as Partial<WsAttachment>;
      if (att.sessionId) {
        this.failPendingForSession(att.sessionId, "peer_revoked");
        this.flushedInSession.delete(att.sessionId);
      }
      try {
        ws.close(4001, "peer_revoked");
      } catch {
        // ignore
      }
    }

    // 2. Broadcast `pki_revoked` frame to all remaining active WebSockets
    const broadcastPayload = JSON.stringify({
      type: "pki_revoked",
      agent_id: agentId,
      revoked_at: nowMs,
    } satisfies HubServerFrame);
    for (const ws of this.ctx.getWebSockets()) {
      if (revokedSockets.has(ws) || ws.readyState !== 1) {
        continue;
      }
      try {
        ws.send(broadcastPayload);
      } catch {
        // ignore closed sockets
      }
    }

    return jsonResponse({
      agent_id: agentId,
      status: "revoked",
      revoked_at: nowMs,
      purged_tasks: purgedRows.length,
    });
  }

  private async handleListAgents(request: Request): Promise<Response> {
    const clientIp = extractClientIp(request);
    const callerEgressHash = await computeEgressHash(clientIp, this.egressSalt());
    try {
      await this.authenticateCaller(request.headers, new Uint8Array(0), "hub", false, true);
    } catch (e) {
      return unauthorizedResponse((e as Error).message);
    }

    const rows = this.listAgents();
    const active: HubAgentRecordView[] = [];
    const revoked: Array<{ agent_id: string; status: string; updated_at: number }> = [];
    for (const row of rows) {
      if (row.status === "active") {
        active.push(this.toAgentView(row));
      } else {
        revoked.push({ agent_id: row.id, status: row.status, updated_at: row.updated_at });
      }
    }

    return jsonResponse({
      pki_version: this.pkiVersion,
      caller_egress_hash: callerEgressHash,
      agents: active,
      revoked_agents: revoked,
    });
  }

  private async handleGetAgent(request: Request, rawId: string): Promise<Response> {
    const clientIp = extractClientIp(request);
    const callerEgressHash = await computeEgressHash(clientIp, this.egressSalt());
    try {
      await this.authenticateCaller(request.headers, new Uint8Array(0), rawId, true, true);
    } catch (e) {
      return unauthorizedResponse((e as Error).message);
    }
    const row = this.getAgent(rawId);
    if (!row) {
      return jsonResponse({ error: `agent \`${rawId}\` not found` }, 404);
    }
    return jsonResponse({
      ...this.toAgentView(row),
      caller_egress_hash: callerEgressHash,
    });
  }

  private hubBaseUrl(request: Request, url: URL): string {
    if (this.env.HUB_PUBLIC_URL?.trim()) {
      return this.env.HUB_PUBLIC_URL.trim().replace(/\/+$/, "");
    }
    const host = request.headers.get("host");
    if (host) {
      return `${url.protocol}//${host}`;
    }
    return url.origin;
  }

  private async forwardToPeer(
    targetId: string,
    method: string,
    path: string,
    headers: Headers,
    bodyBytes: Uint8Array,
    callerId?: string,
  ): Promise<Response | null> {
    const active = this.activeSocketFor(targetId);
    if (!active) {
      return null;
    }

    const requestId = `fwd_${crypto.randomUUID().replace(/-/g, "")}`;
    const hdrPairs: [string, string][] = [];
    headers.forEach((v, k) => {
      hdrPairs.push([k, v]);
    });

    const reqFrame: HubServerFrame = {
      type: "forward_req",
      request_id: requestId,
      method,
      path,
      headers: hdrPairs,
      body_b64: base64Encode(bodyBytes),
      caller_id: callerId,
    };

    return new Promise<Response>((resolve) => {
      const timer = setTimeout(() => {
        this.pendingForwards.delete(requestId);
        resolve(peerOfflineResponse(null, "forwarded request timed out"));
      }, 130_000);

      this.pendingForwards.set(requestId, {
        sessionId: active.attachment.sessionId,
        timer,
        resolve,
      });

      try {
        active.ws.send(JSON.stringify(reqFrame));
      } catch {
        clearTimeout(timer);
        this.pendingForwards.delete(requestId);
        resolve(peerOfflineResponse(null, `agent \`${targetId}\` ws send failed`));
      }
    });
  }

  private async handleRelayAgentCard(request: Request, url: URL, rawId: string): Promise<Response> {
    let targetId: string;
    try {
      targetId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }
    try {
      await this.authenticateCaller(request.headers, new Uint8Array(0), targetId, true, false);
    } catch (e) {
      return unauthorizedResponse((e as Error).message);
    }

    const agent = this.getAgent(targetId);
    if (!agent) {
      return jsonResponse({ error: `agent \`${targetId}\` not found` }, 404);
    }
    if (agent.status === "revoked") {
      return jsonResponse({ error: `peer_revoked: agent \`${targetId}\` is revoked` }, 403);
    }

    const relayUrl = `${this.hubBaseUrl(request, url)}/relay/${targetId}`;
    const fwdPath = `/.well-known/agent-card.json${url.search}`;
    if (this.isAgentOnline(targetId)) {
      const resp = await this.forwardToPeer(
        targetId,
        "GET",
        fwdPath,
        request.headers,
        new Uint8Array(0),
      );
      if (resp && resp.status !== 503) {
        if (!url.search && resp.ok) {
          try {
            const card = (await resp.json()) as Record<string, unknown>;
            card.url = relayUrl;
            return jsonResponse(card, resp.status);
          } catch {
            return resp;
          }
        }
        return resp;
      }
    }

    const cachedCard =
      agent.card && Object.keys(agent.card).length > 0
        ? { ...agent.card, url: relayUrl }
        : {
            name: agent.display_name || targetId,
            description: "Marklet Published Workflows A2A Gateway",
            url: relayUrl,
            version: "0.1.0",
            capabilities: {
              streaming: true,
              pushNotifications: false,
              stateTransitionHistory: true,
            },
            defaultInputModes: ["application/json", "text/plain"],
            defaultOutputModes: ["application/json", "text/plain"],
            securitySchemes: {
              agentJwt: { type: "http", scheme: "bearer", bearerFormat: "JWT" },
              staticBearer: { type: "http", scheme: "bearer" },
            },
            security: [{ agentJwt: [] }, { staticBearer: [] }],
            skills: [],
          };
    return jsonResponse(cachedCard);
  }

  private async handleRelayMcp(request: Request, rawId: string): Promise<Response> {
    let targetId: string;
    try {
      targetId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }
    if (!extractBearer(request.headers)) {
      return unauthorizedResponse("unauthorized: missing bearer token");
    }

    const bodyOrErr = await readBodyWithCap(request);
    if (bodyOrErr instanceof Response) {
      return bodyOrErr;
    }

    let caller: AuthenticatedCaller;
    try {
      caller = await this.authenticateCaller(request.headers, bodyOrErr, targetId, false, false);
    } catch (e) {
      return unauthorizedResponse((e as Error).message);
    }

    const agent = this.getAgent(targetId);
    if (!agent) {
      return jsonResponse({ error: `agent \`${targetId}\` not found` }, 404);
    }
    if (agent.status === "revoked") {
      return jsonResponse({ error: `peer_revoked: agent \`${targetId}\` is revoked` }, 403);
    }

    let rpcId: unknown = null;
    try {
      const parsed = JSON.parse(textDecoder.decode(bodyOrErr)) as Record<string, unknown>;
      rpcId = parsed?.id ?? null;
    } catch {
      rpcId = null;
    }

    if (this.isAgentOnline(targetId)) {
      const resp = await this.forwardToPeer(
        targetId,
        "POST",
        "/mcp",
        request.headers,
        bodyOrErr,
        caller.callerId,
      );
      if (resp) {
        return resp;
      }
    }

    return peerOfflineResponse(
      rpcId,
      `agent \`${targetId}\` is offline; synchronous MCP calls fail fast`,
    );
  }

  private async handleRelayA2a(request: Request, rawId: string): Promise<Response> {
    let targetId: string;
    try {
      targetId = validateAgentId(rawId);
    } catch (e) {
      return jsonResponse({ error: (e as Error).message }, 400);
    }
    if (!extractBearer(request.headers)) {
      return unauthorizedResponse("unauthorized: missing bearer token");
    }

    const bodyOrErr = await readBodyWithCap(request);
    if (bodyOrErr instanceof Response) {
      return bodyOrErr;
    }

    let caller: AuthenticatedCaller;
    try {
      caller = await this.authenticateCaller(request.headers, bodyOrErr, targetId, false, false);
    } catch (e) {
      return unauthorizedResponse((e as Error).message);
    }

    const agent = this.getAgent(targetId);
    if (!agent) {
      return jsonResponse({ error: `agent \`${targetId}\` not found` }, 404);
    }
    if (agent.status === "revoked") {
      return jsonResponse({ error: `peer_revoked: agent \`${targetId}\` is revoked` }, 403);
    }

    this.purgeExpired();

    let reqObj: Record<string, unknown>;
    try {
      const parsed = JSON.parse(textDecoder.decode(bodyOrErr));
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        return jsonrpcErr(null, -32600, "Invalid Request");
      }
      reqObj = parsed as Record<string, unknown>;
    } catch (e) {
      return jsonrpcErr(null, -32700, `Parse error: ${(e as Error).message}`);
    }

    const rpcId = reqObj.id ?? null;
    const method = typeof reqObj.method === "string" ? reqObj.method : "";
    if (!method) {
      return jsonrpcErr(rpcId, -32600, "Invalid Request: missing `method`");
    }
    const params =
      reqObj.params && typeof reqObj.params === "object" && !Array.isArray(reqObj.params)
        ? (reqObj.params as Record<string, unknown>)
        : null;

    const isSend = method === "SendMessage" || method === "message/send" || method === "tasks/send";
    const isStream =
      method === "SendStreamingMessage" ||
      method === "message/stream" ||
      method === "tasks/sendSubscribe";
    const isGet = method === "GetTask" || method === "tasks/get";
    const isCancel = method === "CancelTask" || method === "tasks/cancel";

    if (!isSend && !isStream && !isGet && !isCancel) {
      return jsonrpcErr(rpcId, -32601, `Method not found: ${method}`);
    }

    if (this.isAgentOnline(targetId)) {
      const resp = await this.forwardToPeer(
        targetId,
        "POST",
        "/a2a",
        request.headers,
        bodyOrErr,
        caller.callerId,
      );
      if (resp && resp.status !== 503) {
        if (isGet || isCancel) {
          const text = await resp.text();
          try {
            const parsed = JSON.parse(text) as Record<string, unknown>;
            const errObj = parsed?.error as Record<string, unknown> | undefined;
            if (errObj?.code === -32001) {
              const tid = extractTaskIdFromParams(params);
              if (tid) {
                return isGet
                  ? this.handleOfflineGetTask(targetId, caller.callerId, rpcId, tid)
                  : this.handleOfflineCancelTask(targetId, caller.callerId, rpcId, tid);
              }
            }
          } catch {
            // fall through and return original response body
          }
          return new Response(text, { status: resp.status, headers: resp.headers });
        }
        return resp;
      }
    }

    // Target is OFFLINE
    if (isStream) {
      return peerOfflineResponse(rpcId, `agent \`${targetId}\` is offline`);
    }
    if (isGet) {
      const tid = extractTaskIdFromParams(params);
      if (!tid) {
        return jsonrpcErr(rpcId, -32602, "Invalid params: missing `id` / `taskId`");
      }
      return this.handleOfflineGetTask(targetId, caller.callerId, rpcId, tid);
    }
    if (isCancel) {
      const tid = extractTaskIdFromParams(params);
      if (!tid) {
        return jsonrpcErr(rpcId, -32602, "Invalid params: missing `id` / `taskId`");
      }
      return this.handleOfflineCancelTask(targetId, caller.callerId, rpcId, tid);
    }

    return this.handleOfflineSendMessage(targetId, caller, rpcId, params, bodyOrErr);
  }

  private handleOfflineSendMessage(
    targetId: string,
    caller: AuthenticatedCaller,
    rpcId: unknown,
    params: Record<string, unknown> | null,
    rawBody: Uint8Array,
  ): Response {
    let taskId: string | null;
    try {
      taskId = extractSendTaskId(params);
    } catch (e) {
      return jsonrpcErr(rpcId, -32602, `Invalid params: ${(e as Error).message}`);
    }
    if (!taskId) {
      taskId = `tsk_${crypto.randomUUID().replace(/-/g, "")}`;
    }

    const snapRows = this.ctx.storage.sql
      .exec(
        "SELECT caller_id, task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
        targetId,
        taskId,
      )
      .toArray();
    if (snapRows.length > 0) {
      if (String(snapRows[0].caller_id) !== caller.callerId) {
        return jsonrpcErr(
          rpcId,
          -32003,
          "forbidden: task_id already exists for a different caller",
          { http_status: 403 },
        );
      }
      try {
        return jsonrpcOk(rpcId, JSON.parse(String(snapRows[0].task_json)));
      } catch {
        // continue
      }
    }

    const pendRows = this.ctx.storage.sql
      .exec("SELECT target_id, caller_id FROM pending_tasks WHERE task_id = ?1", taskId)
      .toArray();
    if (pendRows.length > 0) {
      if (
        String(pendRows[0].target_id) !== targetId ||
        String(pendRows[0].caller_id) !== caller.callerId
      ) {
        return jsonrpcErr(
          rpcId,
          -32003,
          "forbidden: task_id already exists for a different caller or target",
          { http_status: 403 },
        );
      }
    }

    const contextId = extractContextId(params);
    const nowMs = this.nowMs();
    const nowSecs = this.nowSecs();
    const expiresAt = nowSecs + this.taskTtlSecs();
    const nowIso = this.nowIso();

    const taskJson = {
      id: taskId,
      contextId,
      sessionId: contextId,
      kind: "task",
      status: {
        state: "submitted",
        timestamp: nowIso,
      },
      artifacts: [],
      metadata: {
        queuedOffline: true,
        targetAgentId: targetId,
      },
    };

    const payloadText = textDecoder.decode(rawBody);
    this.ctx.storage.sql.exec(
      `INSERT OR IGNORE INTO pending_tasks (task_id, target_id, caller_id, auth_header, payload, enqueued_at, expires_at)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)`,
      taskId,
      targetId,
      caller.callerId,
      caller.authHeader,
      payloadText,
      nowSecs,
      expiresAt,
    );
    this.ctx.storage.sql.exec(
      `INSERT OR IGNORE INTO task_snapshots (task_id, target_id, caller_id, state, task_json, updated_at, expires_at)
       VALUES (?1, ?2, ?3, 'submitted', ?4, ?5, ?6)`,
      taskId,
      targetId,
      caller.callerId,
      JSON.stringify(taskJson),
      nowMs,
      expiresAt,
    );

    return jsonrpcOk(rpcId, taskJson);
  }

  private handleOfflineGetTask(
    targetId: string,
    callerId: string,
    rpcId: unknown,
    taskId: string,
  ): Response {
    const rows = this.ctx.storage.sql
      .exec(
        "SELECT caller_id, state, task_json, expires_at FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
        targetId,
        taskId,
      )
      .toArray();
    if (rows.length === 0) {
      return jsonrpcErr(rpcId, -32001, `TaskNotFound: task \`${taskId}\` not found`, {
        http_status: 404,
      });
    }
    const row = rows[0];
    if (String(row.caller_id) !== callerId) {
      return jsonrpcErr(rpcId, -32001, `TaskNotFound: task \`${taskId}\` not found`, {
        http_status: 404,
      });
    }
    const state = String(row.state);
    const expiresAt = Number(row.expires_at ?? 0);
    if (state === "expired" || (expiresAt > 0 && this.nowSecs() >= expiresAt && state === "submitted")) {
      return jsonrpcErr(
        rpcId,
        -32001,
        `TaskNotFound: task \`${taskId}\` expired in hub queue after TTL`,
        { code: "inbox_expired", expired: true, http_status: 404 },
      );
    }
    return jsonrpcOk(rpcId, JSON.parse(String(row.task_json)));
  }

  private handleOfflineCancelTask(
    targetId: string,
    callerId: string,
    rpcId: unknown,
    taskId: string,
  ): Response {
    const rows = this.ctx.storage.sql
      .exec(
        "SELECT caller_id, state, task_json FROM task_snapshots WHERE target_id = ?1 AND task_id = ?2",
        targetId,
        taskId,
      )
      .toArray();
    if (rows.length === 0 || String(rows[0].caller_id) !== callerId) {
      return jsonrpcErr(rpcId, -32001, `TaskNotFound: task \`${taskId}\` not found`, {
        http_status: 404,
      });
    }
    const state = String(rows[0].state);
    if (isTerminalState(state)) {
      return jsonrpcErr(
        rpcId,
        -32002,
        `task_not_cancelable: task \`${taskId}\` is already terminal`,
        { http_status: 409 },
      );
    }

    const pendingRows = this.ctx.storage.sql
      .exec(
        "SELECT caller_id FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
        targetId,
        taskId,
      )
      .toArray();
    if (pendingRows.length === 0 || String(pendingRows[0].caller_id) !== callerId) {
      return peerOfflineResponse(rpcId, `agent \`${targetId}\` is offline`);
    }

    this.ctx.storage.sql.exec(
      "DELETE FROM pending_tasks WHERE target_id = ?1 AND task_id = ?2",
      targetId,
      taskId,
    );
    const taskVal = JSON.parse(String(rows[0].task_json)) as Record<string, unknown>;
    taskVal.status = {
      state: "canceled",
      message: { role: "agent", parts: [{ kind: "text", text: "Canceled in Hub queue" }] },
      timestamp: this.nowIso(),
    };
    this.ctx.storage.sql.exec(
      "UPDATE task_snapshots SET state = 'canceled', task_json = ?1, updated_at = ?2 WHERE target_id = ?3 AND task_id = ?4",
      JSON.stringify(taskVal),
      this.nowMs(),
      targetId,
      taskId,
    );
    return jsonrpcOk(rpcId, taskVal);
  }
}
