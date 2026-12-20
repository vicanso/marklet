import { Database } from "bun:sqlite";
import { describe, expect, test } from "bun:test";
import worker, {
  A2AHub,
  base64Decode,
  base64Encode,
  base64UrlEncode,
  CfDurableObjectNamespace,
  CfDurableObjectState,
  CfSqlCursor,
  CfSqlStorage,
  CfWebSocket,
  HubClientFrame,
  HubEnv,
  HubServerFrame,
  MAX_RELAY_BODY_BYTES,
  sha256Hex,
} from "../src/index";

const textEncoder = new TextEncoder();
const PKCS8_ED25519_PREFIX = new Uint8Array([
  0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
]);

// ============================================================================
// Faithful `bun:sqlite` + DO WebSocket Hibernation mock harness
// ============================================================================

class MockDurableWebSocket implements CfWebSocket {
  public readyState = 1;
  private attachment: unknown = null;
  public peer!: MockDurableWebSocket;
  public readonly sent: string[] = [];
  public closeCalls: Array<{ code?: number; reason?: string }> = [];
  public onClientMessage?: (data: string) => void;
  public onClientClose?: (code?: number, reason?: string) => void;

  send(message: string | ArrayBuffer | ArrayBufferView): void {
    if (this.readyState !== 1) {
      throw new Error("WebSocket is not open");
    }
    const text =
      typeof message === "string"
        ? message
        : new TextDecoder().decode(
            message instanceof ArrayBuffer
              ? new Uint8Array(message)
              : new Uint8Array(message.buffer, message.byteOffset, message.byteLength),
          );
    this.sent.push(text);
    if (this.peer?.onClientMessage) {
      queueMicrotask(() => this.peer.onClientMessage?.(text));
    }
  }

  close(code?: number, reason?: string): void {
    if (this.readyState === 3) {
      return;
    }
    this.readyState = 3;
    this.closeCalls.push({ code, reason });
    if (this.peer && this.peer.readyState !== 3) {
      this.peer.readyState = 3;
      this.peer.onClientClose?.(code, reason);
    }
  }

  serializeAttachment(attachment: unknown): void {
    this.attachment = structuredClone(attachment);
  }

  deserializeAttachment(): unknown {
    return this.attachment ? structuredClone(this.attachment) : null;
  }
}

class MockWebSocketPair {
  0: MockDurableWebSocket;
  1: MockDurableWebSocket;
  constructor() {
    const a = new MockDurableWebSocket();
    const b = new MockDurableWebSocket();
    a.peer = b;
    b.peer = a;
    this[0] = a;
    this[1] = b;
  }
}

(globalThis as Record<string, unknown>).WebSocketPair = MockWebSocketPair;

class BunSqlStorageAdapter implements CfSqlStorage {
  constructor(private readonly db: Database) {}

  exec<T extends Record<string, string | number | Uint8Array | null>>(
    query: string,
    ...bindings: unknown[]
  ): CfSqlCursor<T> {
    if (bindings.length === 0) {
      const trimmed = query.trim();
      const upper = trimmed.toUpperCase();
      if (upper.startsWith("SELECT") || upper.startsWith("PRAGMA")) {
        const rows = this.db.query(trimmed).all() as T[];
        return this.makeCursor(rows, rows.length, 0);
      }
      this.db.exec(query);
      return this.makeCursor([], 0, 0);
    }

    const stmt = this.db.query(query);
    const upper = query.trimStart().toUpperCase();
    if (upper.startsWith("SELECT") || upper.startsWith("PRAGMA") || upper.includes("RETURNING")) {
      const rows = stmt.all(...(bindings as never[])) as T[];
      return this.makeCursor(rows, rows.length, 0);
    }
    const info = stmt.run(...(bindings as never[]));
    return this.makeCursor([], 0, info.changes);
  }

  private makeCursor<T extends Record<string, string | number | Uint8Array | null>>(
    rows: T[],
    rowsRead: number,
    rowsWritten: number,
  ): CfSqlCursor<T> {
    return {
      rowsRead,
      rowsWritten,
      toArray: () => rows,
      one: () => {
        if (rows.length !== 1) {
          throw new Error(`expected 1 row, got ${rows.length}`);
        }
        return rows[0];
      },
      [Symbol.iterator]: () => rows[Symbol.iterator](),
    };
  }
}

class MockDurableObjectState implements CfDurableObjectState {
  public readonly storage: { readonly sql: CfSqlStorage };
  private readonly sockets = new Map<CfWebSocket, string[]>();

  constructor(db: Database) {
    this.storage = { sql: new BunSqlStorageAdapter(db) };
  }

  acceptWebSocket(ws: CfWebSocket, tags: string[] = []): void {
    this.sockets.set(ws, [...tags]);
  }

  getWebSockets(tag?: string): CfWebSocket[] {
    const out: CfWebSocket[] = [];
    for (const [ws, tags] of this.sockets.entries()) {
      if (ws.readyState !== 1) {
        continue;
      }
      if (!tag || tags.includes(tag)) {
        out.push(ws);
      }
    }
    return out;
  }

  async dispatchMessage(serverWs: CfWebSocket, hub: A2AHub, msg: string | ArrayBuffer): Promise<void> {
    await hub.webSocketMessage(serverWs, msg);
  }
}

interface HarnessNode {
  agentId: string;
  publicKeyB64: string;
  signJwt: (aud: string, body: Uint8Array | string, opts?: { iat?: number; exp?: number; jti?: string }) => Promise<string>;
}

async function createSeededNode(agentId: string, seedByte: number): Promise<HarnessNode> {
  const seed = new Uint8Array(32).fill(seedByte);
  return createNodeFromSeed(agentId, seed);
}

async function createNodeFromSeed(agentId: string, seed: Uint8Array): Promise<HarnessNode> {
  const der = new Uint8Array(48);
  der.set(PKCS8_ED25519_PREFIX, 0);
  der.set(seed, 16);
  const sk = await crypto.subtle.importKey("pkcs8", der, "Ed25519", true, ["sign"]);
  const jwk = (await crypto.subtle.exportKey("jwk", sk)) as { x: string };
  const xStd = jwk.x.replace(/-/g, "+").replace(/_/g, "/");
  const pubRaw = base64Decode(xStd);
  const publicKeyB64 = base64Encode(pubRaw);

  return {
    agentId,
    publicKeyB64,
    async signJwt(aud, body, opts) {
      const iat = opts?.iat ?? Math.floor(Date.now() / 1000);
      const exp = opts?.exp ?? iat + 30;
      const jti = opts?.jti ?? crypto.randomUUID();
      const bodySha = await sha256Hex(body);
      const hdr = base64UrlEncode(textEncoder.encode(JSON.stringify({ alg: "EdDSA", typ: "JWT" })));
      const pay = base64UrlEncode(
        textEncoder.encode(
          JSON.stringify({ iss: agentId, aud, iat, exp, jti, body_sha256: bodySha }),
        ),
      );
      const sig = new Uint8Array(
        await crypto.subtle.sign("Ed25519", sk, textEncoder.encode(`${hdr}.${pay}`)),
      );
      return `${hdr}.${pay}.${base64UrlEncode(sig)}`;
    },
  };
}

function createHubHarness(overrides?: Partial<HubEnv>) {
  const db = new Database(":memory:");
  const doState = new MockDurableObjectState(db);
  const env: HubEnv = {
    A2A_HUB: null as unknown as CfDurableObjectNamespace,
    HUB_ADMIN_TOKEN: "cf-hub-admin-secret",
    HUB_EGRESS_SALT: "cf-hub-test-salt",
    HUB_TASK_TTL_SECS: "86400",
    ...overrides,
  };
  let currentHub = new A2AHub(doState, env);

  env.A2A_HUB = {
    idFromName: () => ({ toString: () => "global" }),
    get: () => ({
      fetch: (req: Request) => currentHub.fetch(req),
    }),
  };

  async function call(req: Request): Promise<Response> {
    return worker.fetch(req, env);
  }

  async function connectWs(
    node: HarnessNode,
    ip = "198.51.100.10",
    onFrame?: (frame: HubServerFrame, sendClient: (c: HubClientFrame) => Promise<void>) => void | Promise<void>,
  ): Promise<{
    clientWs: MockDurableWebSocket;
    serverWs: MockDurableWebSocket;
    received: HubServerFrame[];
    send: (frame: HubClientFrame) => Promise<void>;
    close: () => Promise<void>;
  }> {
    const jwt = await node.signJwt("hub", "");
    const resp = await call(
      new Request(`https://hub.example.com/ws?id=${encodeURIComponent(node.agentId)}`, {
        headers: {
          authorization: `Bearer ${jwt}`,
          "cf-connecting-ip": ip,
        },
      }),
    );
    expect(resp.status).toBe(101);
    const clientWs = (resp as unknown as { webSocket: MockDurableWebSocket }).webSocket;
    const serverWs = clientWs.peer;
    const received: HubServerFrame[] = [];

    const sendClient = async (frame: HubClientFrame) => {
      await doState.dispatchMessage(serverWs, currentHub, JSON.stringify(frame));
    };

    const handleIncoming = (raw: string) => {
      const parsed = JSON.parse(raw) as HubServerFrame;
      received.push(parsed);
      if (onFrame) {
        void onFrame(parsed, sendClient);
      }
    };

    for (const already of serverWs.sent) {
      handleIncoming(already);
    }
    clientWs.onClientMessage = handleIncoming;

    return {
      clientWs,
      serverWs,
      received,
      send: sendClient,
      close: async () => {
        clientWs.close(1000, "client_disconnect");
        await currentHub.webSocketClose(serverWs);
      },
    };
  }

  return {
    db,
    doState,
    env,
    get hub() {
      return currentHub;
    },
    simulateHibernationWakeup() {
      // Instantiate a fresh A2AHub sharing the persisted DO SQLite & accepted WebSockets
      currentHub = new A2AHub(doState, env);
      return currentHub;
    },
    call,
    connectWs,
  };
}

// ============================================================================
// Conformance Tests
// ============================================================================

describe("cf-hub Cloudflare Worker + DO Hub conformance", () => {
  test("shared fixed Ed25519 vector matching Rust identity.rs passes Stage 1 & rejects tampering", async () => {
    const h = createHubHarness();
    const seed = Uint8Array.from({ length: 32 }, (_, i) => i + 1);
    const aliceVec = await createNodeFromSeed("agent-vector-alice", seed);
    expect(aliceVec.publicKeyB64).toBe("ebVWLo/mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ=");

    const bobVec = await createSeededNode("agent-vector-bob", 9);

    // Enroll via Admin API
    const enroll = await h.call(
      new Request("https://hub.example.com/admin/agents/agent-vector-alice", {
        method: "PUT",
        headers: {
          authorization: "Bearer cf-hub-admin-secret",
          "content-type": "application/json",
        },
        body: JSON.stringify({ public_key: aliceVec.publicKeyB64 }),
      }),
    );
    expect(enroll.status).toBe(200);
    await h.call(
      new Request("https://hub.example.com/admin/agents/agent-vector-bob", {
        method: "PUT",
        headers: {
          authorization: "Bearer cf-hub-admin-secret",
          "content-type": "application/json",
        },
        body: JSON.stringify({ public_key: bobVec.publicKeyB64 }),
      }),
    );

    // Exact fixed JWT produced by Rust `sign_eddsa_jwt` with seed [1..=32] at iat=1700000000
    const fixedBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "SendMessage",
      params: { skillId: "eng_echo" },
    });
    const fixedJwt =
      "eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJhZ2VudC12ZWN0b3ItYWxpY2UiLCJhdWQiOiJhZ2VudC12ZWN0b3ItYm9iIiwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMDAwMzAsImp0aSI6InZlY3Rvci1qdGktMDAxIiwiYm9keV9zaGEyNTYiOiIxZTkwZDE4M2Q0OTM5ZGYwNWVjMWFjZWNkMmY3MDVlYWExZDRjOWJmMWZjNWZkZWQ0ZjUwOWMxMmM4NWRiOWE1In0.TIZTxTItjZRrTYdtVpZcPd6unaU3PvUhzpDLbjKEaXcTm55GUDjKDVVD8W2LKm-89phjzgYB3sLdm3TLH4l9DQ";

    // Set Hub clock to 1700000010 (inside 30s validity window of the fixed Rust vector)
    const offset = 1700000010 - Math.floor(Date.now() / 1000);
    h.hub.setTestClockOffsetSecs(offset);

    const okResp = await h.call(
      new Request("https://hub.example.com/relay/agent-vector-bob", {
        method: "POST",
        headers: {
          authorization: `Bearer ${fixedJwt}`,
          "content-type": "application/json",
        },
        body: fixedBody,
      }),
    );
    expect(okResp.status).toBe(200);
    const okJson = (await okResp.json()) as { result: { status: { state: string } } };
    expect(okJson.result.status.state).toBe("submitted");

    // Replaying exact same JWT/JTI -> 401 replay_detected
    const replayResp = await h.call(
      new Request("https://hub.example.com/relay/agent-vector-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${fixedJwt}`, "content-type": "application/json" },
        body: fixedBody,
      }),
    );
    expect(replayResp.status).toBe(401);

    // Tampered body -> 401
    const freshJwt = await aliceVec.signJwt("agent-vector-bob", fixedBody, { iat: 1700000010 });
    const tamperedResp = await h.call(
      new Request("https://hub.example.com/relay/agent-vector-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${freshJwt}`, "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "SendMessage", params: {} }),
      }),
    );
    expect(tamperedResp.status).toBe(401);

    // Expired JWT -> 401
    const expiredJwt = await aliceVec.signJwt("agent-vector-bob", fixedBody, {
      iat: 1700000010 - 100,
      exp: 1700000010 - 70,
    });
    const expResp = await h.call(
      new Request("https://hub.example.com/relay/agent-vector-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${expiredJwt}` },
        body: fixedBody,
      }),
    );
    expect(expResp.status).toBe(401);
  });

  test("offline SendMessage, hibernation wakeup, WS flush, task_sync, post-offline GetTask, and cross-caller TaskNotFound", async () => {
    const h = createHubHarness();
    const alice = await createSeededNode("agent-alice", 11);
    const bob = await createSeededNode("agent-bob", 22);
    const charlie = await createSeededNode("agent-charlie", 33);

    for (const node of [alice, bob, charlie]) {
      const r = await h.call(
        new Request(`https://hub.example.com/admin/agents/${node.agentId}`, {
          method: "PUT",
          headers: {
            authorization: "Bearer cf-hub-admin-secret",
            "content-type": "application/json",
          },
          body: JSON.stringify({ public_key: node.publicKeyB64 }),
        }),
      );
      expect(r.status).toBe(200);
    }

    // Offline /mcp fails fast with 503 -32010 peer_offline
    const mcpBody = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" });
    const mcpOff = await h.call(
      new Request("https://hub.example.com/relay/agent-bob/mcp", {
        method: "POST",
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", mcpBody)}` },
        body: mcpBody,
      }),
    );
    expect(mcpOff.status).toBe(503);
    const mcpOffJson = (await mcpOff.json()) as { error: { code: number; data: { code: string } } };
    expect(mcpOffJson.error.code).toBe(-32010);
    expect(mcpOffJson.error.data.code).toBe("peer_offline");

    // > 900 KiB payload rejected with 413 -32600
    const big = new Uint8Array(MAX_RELAY_BODY_BYTES + 1).fill(0x61);
    const bigResp = await h.call(
      new Request("https://hub.example.com/relay/agent-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", big)}` },
        body: big,
      }),
    );
    expect(bigResp.status).toBe(413);
    const bigJson = (await bigResp.json()) as { error: { code: number; message: string } };
    expect(bigJson.error.code).toBe(-32600);
    expect(bigJson.error.message).toContain("relay_payload_too_large");

    // Offline SendMessage queues task and returns standard 200 Task(submitted)
    const sendBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 2,
      method: "SendMessage",
      params: {
        id: "tsk_cf_offline_1",
        skillId: "eng_echo",
        message: { role: "user", contextId: "ctx-cf-1", parts: [{ kind: "data", data: { query: "hi-cf" } }] },
      },
    });
    const sendResp = await h.call(
      new Request("https://hub.example.com/relay/agent-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", sendBody)}` },
        body: sendBody,
      }),
    );
    expect(sendResp.status).toBe(200);
    const sendJson = (await sendResp.json()) as {
      result: { id: string; status: { state: string }; metadata: { queuedOffline: boolean } };
    };
    expect(sendJson.result.id).toBe("tsk_cf_offline_1");
    expect(sendJson.result.status.state).toBe("submitted");
    expect(sendJson.result.metadata.queuedOffline).toBe(true);

    // Offline CancelTask on a second queued task works atomically
    const sendCancelBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 3,
      method: "SendMessage",
      params: { id: "tsk_cf_cancel_1", skillId: "eng_echo" },
    });
    await h.call(
      new Request("https://hub.example.com/relay/agent-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", sendCancelBody)}` },
        body: sendCancelBody,
      }),
    );
    const cancelBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 4,
      method: "CancelTask",
      params: { id: "tsk_cf_cancel_1" },
    });
    const cancelResp = await h.call(
      new Request("https://hub.example.com/relay/agent-bob", {
        method: "POST",
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", cancelBody)}` },
        body: cancelBody,
      }),
    );
    expect(cancelResp.status).toBe(200);
    expect(((await cancelResp.json()) as { result: { status: { state: string } } }).result.status.state).toBe(
      "canceled",
    );

    // Bob connects via WS -> receives `offline_task` for tsk_cf_offline_1 (and NOT canceled task)
    const flushedTasks: string[] = [];
    const bobConn = await h.connectWs(bob, "198.51.100.20", async (frame, sendClient) => {
      if (frame.type === "offline_task") {
        flushedTasks.push(frame.task_id);
        // Simulate hibernation wakeup mid-flight before Bob acks!
        h.simulateHibernationWakeup();
        await sendClient({
          type: "offline_ack",
          task_id: frame.task_id,
          status: "completed",
          terminal: true,
          task_json: {
            id: frame.task_id,
            contextId: "ctx-cf-1",
            kind: "task",
            status: { state: "completed", timestamp: new Date().toISOString() },
            artifacts: [{ artifactId: "art_1", parts: [{ kind: "data", data: { echo: "hi-cf" } }] }],
          },
        });
      }
    });
    await bobConn.send({
      type: "register",
      lan_urls: ["http://192.168.1.50:17892/a2a"],
      card: { name: "Bob CF" },
      mcp_tools: [],
    });
    await new Promise((r) => setTimeout(r, 20));
    expect(flushedTasks).toEqual(["tsk_cf_offline_1"]);

    // Also test live `task_sync` and then target disconnect -> caller GetTask reads task_snapshots!
    await bobConn.send({
      type: "task_sync",
      task_id: "tsk_cf_live_1",
      caller_id: "agent-alice",
      state: "completed",
      terminal: true,
      task_json: {
        id: "tsk_cf_live_1",
        contextId: "ctx-live",
        kind: "task",
        status: { state: "completed", timestamp: new Date().toISOString() },
        artifacts: [{ artifactId: "art_live", parts: [{ kind: "text", text: "live-ok" }] }],
      },
    });
    await bobConn.close();

    for (const tid of ["tsk_cf_offline_1", "tsk_cf_live_1"]) {
      const getBody = JSON.stringify({ jsonrpc: "2.0", id: 10, method: "GetTask", params: { id: tid } });
      const aliceGet = await h.call(
        new Request("https://hub.example.com/relay/agent-bob", {
          method: "POST",
          headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", getBody)}` },
          body: getBody,
        }),
      );
      expect(aliceGet.status).toBe(200);
      const aliceJson = (await aliceGet.json()) as { result: { status: { state: string } } };
      expect(aliceJson.result.status.state).toBe("completed");

      // Cross-caller GetTask returns -32001 TaskNotFound
      const charlieGet = await h.call(
        new Request("https://hub.example.com/relay/agent-bob", {
          method: "POST",
          headers: { authorization: `Bearer ${await charlie.signJwt("agent-bob", getBody)}` },
          body: getBody,
        }),
      );
      expect(charlieGet.status).toBe(200);
      const charlieJson = (await charlieGet.json()) as { error: { code: number } };
      expect(charlieJson.error.code).toBe(-32001);
    }
  });

  test("online WS forwarding, concurrent SSE stream_chunk multiplexing, egress_hash, and admin PKI revocation push", async () => {
    const h = createHubHarness();
    const alice = await createSeededNode("agent-alice", 41);
    const bob = await createSeededNode("agent-bob", 42);
    const charlie = await createSeededNode("agent-charlie", 43);

    for (const node of [alice, bob, charlie]) {
      await h.call(
        new Request(`https://hub.example.com/admin/agents/${node.agentId}`, {
          method: "PUT",
          headers: {
            authorization: "Bearer cf-hub-admin-secret",
            "content-type": "application/json",
          },
          body: JSON.stringify({ public_key: node.publicKeyB64 }),
        }),
      );
    }

    const aliceReceived: HubServerFrame[] = [];
    const aliceConn = await h.connectWs(alice, "203.0.113.5", (frame) => {
      aliceReceived.push(frame);
    });
    const bobConn = await h.connectWs(bob, "203.0.113.5", async (frame, sendClient) => {
      if (frame.type !== "forward_req") {
        return;
      }
      if (frame.path.startsWith("/.well-known/")) {
        const card = {
          name: "Bob Live Card",
          url: "http://127.0.0.1:17892/a2a",
          skills: [{ id: "eng_echo", name: "Echo" }],
        };
        await sendClient({
          type: "forward_res",
          request_id: frame.request_id,
          status: 200,
          headers: [["content-type", "application/json"]],
          body_b64: base64Encode(textEncoder.encode(JSON.stringify(card))),
        });
        return;
      }
      const reqJson = JSON.parse(new TextDecoder().decode(base64Decode(frame.body_b64))) as {
        id: number;
        method: string;
        params: { message?: { parts?: Array<{ data?: { query?: string } }> } };
      };
      if (reqJson.method === "SendStreamingMessage") {
        const query = reqJson.params?.message?.parts?.[0]?.data?.query ?? "";
        await sendClient({
          type: "stream_start",
          request_id: frame.request_id,
          status: 200,
          headers: [["content-type", "text/event-stream"]],
        });
        await new Promise((r) => setTimeout(r, query === "s1" ? 30 : 5));
        await sendClient({
          type: "stream_chunk",
          request_id: frame.request_id,
          data: `data: ${JSON.stringify({ jsonrpc: "2.0", id: reqJson.id, result: { kind: "artifact-update", query } })}\n\n`,
        });
        await sendClient({
          type: "stream_chunk",
          request_id: frame.request_id,
          data: `data: ${JSON.stringify({ jsonrpc: "2.0", id: reqJson.id, result: { kind: "status-update", final: true, status: { state: "completed" } } })}\n\n`,
        });
        await sendClient({
          type: "stream_end",
          request_id: frame.request_id,
        });
        return;
      }
      await sendClient({
        type: "forward_res",
        request_id: frame.request_id,
        status: 200,
        headers: [["content-type", "application/json"]],
        body_b64: base64Encode(
          textEncoder.encode(JSON.stringify({ jsonrpc: "2.0", id: reqJson.id, result: { ok: true } })),
        ),
      });
    });
    const charlieConn = await h.connectWs(charlie, "203.0.113.99");

    // Verify egress_hash matching vs mismatching CF-Connecting-IP
    const agentSameIp = await h.call(
      new Request("https://hub.example.com/agents/agent-bob", {
        headers: {
          authorization: `Bearer ${await alice.signJwt("hub", "")}`,
          "cf-connecting-ip": "203.0.113.5",
        },
      }),
    );
    const sameJson = (await agentSameIp.json()) as {
      egress_hash: string;
      caller_egress_hash: string;
      online: boolean;
    };
    expect(sameJson.online).toBe(true);
    expect(sameJson.egress_hash).toBe(sameJson.caller_egress_hash);

    const agentDiffIp = await h.call(
      new Request("https://hub.example.com/agents/agent-bob", {
        headers: {
          authorization: `Bearer ${await alice.signJwt("hub", "")}`,
          "cf-connecting-ip": "198.51.100.77",
        },
      }),
    );
    const diffJson = (await agentDiffIp.json()) as { egress_hash: string; caller_egress_hash: string };
    expect(diffJson.egress_hash).not.toBe(diffJson.caller_egress_hash);

    // Relay AgentCard rewrites url to /relay/{id}
    const cardResp = await h.call(
      new Request("https://hub.example.com/relay/agent-bob/.well-known/agent-card.json", {
        headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", "")}` },
      }),
    );
    expect(cardResp.status).toBe(200);
    expect(((await cardResp.json()) as { url: string }).url).toBe(
      "https://hub.example.com/relay/agent-bob",
    );

    // Concurrent multiplexed SSE streams over Bob's single WS
    const s1Body = JSON.stringify({
      jsonrpc: "2.0",
      id: 101,
      method: "SendStreamingMessage",
      params: { message: { parts: [{ kind: "data", data: { query: "s1" } }] } },
    });
    const s2Body = JSON.stringify({
      jsonrpc: "2.0",
      id: 102,
      method: "SendStreamingMessage",
      params: { message: { parts: [{ kind: "data", data: { query: "s2" } }] } },
    });
    const [sse1, sse2] = await Promise.all([
      h
        .call(
          new Request("https://hub.example.com/relay/agent-bob", {
            method: "POST",
            headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", s1Body)}` },
            body: s1Body,
          }),
        )
        .then((r) => r.text()),
      h
        .call(
          new Request("https://hub.example.com/relay/agent-bob", {
            method: "POST",
            headers: { authorization: `Bearer ${await alice.signJwt("agent-bob", s2Body)}` },
            body: s2Body,
          }),
        )
        .then((r) => r.text()),
    ]);
    expect(sse1).toContain('"query":"s1"');
    expect(sse1).toContain('"final":true');
    expect(sse2).toContain('"query":"s2"');
    expect(sse2).toContain('"final":true');

    // Admin revoke `agent-charlie` -> drops Charlie's WS immediately & broadcasts `pki_revoked` to Alice & Bob
    const rev = await h.call(
      new Request("https://hub.example.com/admin/agents/agent-charlie", {
        method: "DELETE",
        headers: { authorization: "Bearer cf-hub-admin-secret" },
      }),
    );
    expect(rev.status).toBe(200);
    await new Promise((r) => setTimeout(r, 20));
    expect(charlieConn.clientWs.readyState).toBe(3);
    expect(
      aliceReceived.some((f) => f.type === "pki_revoked" && f.agent_id === "agent-charlie"),
    ).toBe(true);

    // Revoked Charlie is rejected from WS reconnect
    const charlieReconnect = await h.call(
      new Request("https://hub.example.com/ws?id=agent-charlie", {
        headers: { authorization: `Bearer ${await charlie.signJwt("hub", "")}` },
      }),
    );
    expect(charlieReconnect.status).toBe(401);

    await aliceConn.close();
    await bobConn.close();
  });
});
