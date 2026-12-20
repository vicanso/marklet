export const MAX_RELAY_BODY_BYTES = 921_600;
export const DEFAULT_TASK_TTL_SECS = 86_400;
export const MAX_JWT_CLOCK_SKEW_SECS = 10;
export const MAX_JWT_LIFETIME_SECS = 60;
export const LIVE_JTI_CACHE_TTL_SECS = 90;
export const MAX_JTI_LEN = 128;

export type ActorKind = "user" | "system";

export interface Actor {
  kind: ActorKind;
  id: string;
  display_name?: string;
  groups?: string[];
}

export interface RelayTokenVerifier {
  actor: Actor;
  token_sha256: string;
}

export interface EdDsaJwtClaims {
  iss: string;
  aud: string;
  iat: number;
  exp: number;
  jti: string;
  body_sha256: string;
}

export type HubClientFrame =
  | {
      type: "register";
      lan_urls?: string[];
      card?: Record<string, unknown>;
      mcp_tools?: unknown[];
      token_verifiers?: RelayTokenVerifier[];
      catalog?: Record<string, unknown>;
    }
  | {
      type: "forward_res";
      request_id: string;
      status: number;
      headers?: [string, string][];
      body_b64: string;
    }
  | {
      type: "stream_start";
      request_id: string;
      status: number;
      headers?: [string, string][];
    }
  | {
      type: "stream_chunk";
      request_id: string;
      data: string;
    }
  | {
      type: "stream_end";
      request_id: string;
      error?: string;
    }
  | {
      type: "offline_ack";
      task_id: string;
      status: string;
      task_json: Record<string, unknown>;
      terminal: boolean;
      local_trace_id?: string;
      error?: string;
    }
  | {
      type: "task_sync";
      task_id: string;
      caller_id?: string;
      state: string;
      task_json: Record<string, unknown>;
      terminal: boolean;
      local_trace_id?: string;
    }
  | {
      type: "ping";
    };

export type HubServerFrame =
  | {
      type: "registered";
      agent_id: string;
      egress_hash: string;
      inbox_pending: number;
      pki_version: number;
    }
  | {
      type: "forward_req";
      request_id: string;
      method: string;
      path: string;
      headers: [string, string][];
      body_b64: string;
      caller_id?: string;
      verified_actor?: Actor;
    }
  | {
      type: "offline_task";
      task_id: string;
      caller_id: string;
      auth_header: string;
      payload: string;
      enqueued_at: number;
      verified_actor?: Actor;
    }
  | {
      type: "pki_revoked";
      agent_id: string;
      revoked_at: number;
    }
  | {
      type: "inbox_cancel";
      task_id: string;
      local_trace_id?: string;
    }
  | {
      type: "pong";
    };

export interface AdminAgentUpsertRequest {
  public_key: string;
  status?: string;
  display_name?: string;
}

export interface HubAgentRecordView {
  agent_id: string;
  public_key: string;
  status: string;
  egress_hash: string;
  lan_urls: string[];
  card: Record<string, unknown>;
  display_name?: string;
  online: boolean;
  updated_at: number;
}

// ============================================================================
// Minimal ambient Cloudflare Workers & Durable Objects SQLite/Hibernation types
// (Zero external @cloudflare/workers-types package needed)
// ============================================================================

export type SqlRow = Record<string, string | number | Uint8Array | null>;

export interface CfSqlCursor<T extends SqlRow = SqlRow> extends Iterable<T> {
  toArray(): T[];
  one(): T;
  readonly rowsRead: number;
  readonly rowsWritten: number;
}

export interface CfSqlStorage {
  exec<T extends SqlRow = SqlRow>(query: string, ...bindings: unknown[]): CfSqlCursor<T>;
}

export interface CfWebSocket {
  send(message: string | ArrayBuffer | ArrayBufferView): void;
  close(code?: number, reason?: string): void;
  serializeAttachment(attachment: unknown): void;
  deserializeAttachment(): unknown;
  readonly readyState: number;
}

export interface CfDurableObjectStorage {
  readonly sql: CfSqlStorage;
}

export interface CfDurableObjectState {
  readonly storage: CfDurableObjectStorage;
  acceptWebSocket(ws: CfWebSocket, tags?: string[]): void;
  getWebSockets(tag?: string): CfWebSocket[];
  setWebSocketAutoResponse?(pair: unknown): void;
  blockConcurrencyWhile?<T>(callback: () => Promise<T>): Promise<T>;
}

export interface CfDurableObjectStub {
  fetch(request: Request): Promise<Response>;
}

export interface CfDurableObjectId {
  toString(): string;
}

export interface CfDurableObjectNamespace {
  idFromName(name: string): CfDurableObjectId;
  get(id: CfDurableObjectId): CfDurableObjectStub;
}

export interface HubEnv {
  A2A_HUB: CfDurableObjectNamespace;
  HUB_ADMIN_TOKEN?: string;
  HUB_EGRESS_SALT?: string;
  HUB_TASK_TTL_SECS?: string;
  HUB_PUBLIC_URL?: string;
  HUB_DAEMON_TOKEN?: string;
}
