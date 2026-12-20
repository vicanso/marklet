import {
  EdDsaJwtClaims,
  LIVE_JTI_CACHE_TTL_SECS,
  MAX_JTI_LEN,
  MAX_JWT_CLOCK_SKEW_SECS,
  MAX_JWT_LIFETIME_SECS,
} from "./protocol";

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

export function base64Encode(bytes: Uint8Array): string {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    const slice = bytes.subarray(i, i + chunk);
    bin += String.fromCharCode(...slice);
  }
  return btoa(bin);
}

export function base64Decode(b64: string): Uint8Array {
  const trimmed = b64.trim();
  const normalized = trimmed.replace(/\s+/g, "");
  const padded = normalized + "=".repeat((4 - (normalized.length % 4)) % 4);
  const bin = atob(padded);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function base64UrlEncode(bytes: Uint8Array): string {
  return base64Encode(bytes)
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

export function base64UrlDecode(b64u: string): Uint8Array {
  const std = b64u.replace(/-/g, "+").replace(/_/g, "/");
  return base64Decode(std);
}

export async function sha256Hex(data: Uint8Array | string): Promise<string> {
  const bytes = typeof data === "string" ? textEncoder.encode(data) : data;
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await crypto.subtle.digest("SHA-256", copy);
  const arr = new Uint8Array(digest);
  let hex = "";
  for (let i = 0; i < arr.length; i++) {
    hex += arr[i].toString(16).padStart(2, "0");
  }
  return hex;
}

export function constantTimeEqual(a: string, b: string): boolean {
  const ab = textEncoder.encode(a);
  const bb = textEncoder.encode(b);
  const maxLen = Math.max(ab.length, bb.length);
  let diff = ab.length ^ bb.length;
  for (let i = 0; i < maxLen; i++) {
    const av = i < ab.length ? ab[i] : 0;
    const bv = i < bb.length ? bb[i] : 0;
    diff |= av ^ bv;
  }
  return diff === 0;
}

export function isForbiddenLocalSubject(raw: string): boolean {
  const lower = raw.trim().toLowerCase();
  return lower === "local" || lower === "user:local" || lower === "system:local";
}

export function validateAgentId(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("agent_id cannot be empty");
  }
  if (trimmed.length > 128) {
    throw new Error("agent_id cannot exceed 128 characters");
  }
  if (isForbiddenLocalSubject(trimmed) || trimmed === "*") {
    throw new Error(`agent_id \`${trimmed}\` is forbidden`);
  }
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(trimmed)) {
    throw new Error(`invalid agent_id \`${trimmed}\`: allowed chars [A-Za-z0-9._-]`);
  }
  return trimmed;
}

export async function parseEd25519PublicKey(
  publicKeyB64: string,
): Promise<{ canonicalB64: string; key: CryptoKey }> {
  const trimmed = publicKeyB64.trim();
  if (!trimmed) {
    throw new Error("public_key cannot be empty");
  }
  const raw = base64Decode(trimmed);
  if (raw.length !== 32) {
    throw new Error(`expected 32-byte Ed25519 public key, got ${raw.length} bytes`);
  }
  const copy = new Uint8Array(32);
  copy.set(raw);
  const key = await crypto.subtle.importKey("raw", copy, "Ed25519", true, ["verify"]);
  return { canonicalB64: base64Encode(copy), key };
}

interface JwtHeader {
  alg?: unknown;
  typ?: unknown;
  crit?: unknown;
}

export function isEddsaJwtToken(token: string): boolean {
  const parts = token.trim().split(".");
  if (parts.length !== 3 || !parts[0] || !parts[1] || !parts[2]) {
    return false;
  }
  try {
    const hdrBytes = base64UrlDecode(parts[0]);
    const hdr = JSON.parse(textDecoder.decode(hdrBytes)) as JwtHeader;
    if (hdr.alg !== "EdDSA") {
      return false;
    }
    if (typeof hdr.typ === "string" && hdr.typ.toUpperCase() !== "JWT") {
      return false;
    }
    return true;
  } catch {
    return false;
  }
}

export function extractUnverifiedJwtField(token: string, field: string): string | null {
  const parts = token.trim().split(".");
  if (parts.length !== 3 || !parts[1]) {
    return null;
  }
  try {
    const payload = JSON.parse(textDecoder.decode(base64UrlDecode(parts[1]))) as Record<
      string,
      unknown
    >;
    const val = payload[field];
    return typeof val === "string" ? val : null;
  } catch {
    return null;
  }
}

export class ReplayJtiCache {
  private readonly seen = new Map<string, number>();

  checkAndInsert(
    iss: string,
    jti: string,
    nowSecs: number,
    ttlSecs: number = LIVE_JTI_CACHE_TTL_SECS,
  ): void {
    const key = `${iss}\0${jti}`;
    const existingExp = this.seen.get(key);
    if (existingExp !== undefined && existingExp > nowSecs) {
      throw new Error("replay_detected: duplicate jti");
    }
    if (this.seen.size >= 1024) {
      for (const [k, exp] of this.seen.entries()) {
        if (exp <= nowSecs) {
          this.seen.delete(k);
        }
      }
    }
    this.seen.set(key, nowSecs + ttlSecs);
  }
}

export async function verifyEdDsaJwt(options: {
  token: string;
  expectedAud: string;
  rawBody: Uint8Array;
  getAgentPublicKey: (iss: string) => Promise<string | null>;
  replayCache: ReplayJtiCache;
  nowSecs: number;
}): Promise<EdDsaJwtClaims> {
  const parts = options.token.trim().split(".");
  if (parts.length !== 3 || !parts[0] || !parts[1] || !parts[2]) {
    throw new Error("invalid_jwt: expected 3 dot-separated segments");
  }
  const [hdrB64, payloadB64, sigB64] = parts;

  let hdr: JwtHeader;
  try {
    hdr = JSON.parse(textDecoder.decode(base64UrlDecode(hdrB64))) as JwtHeader;
  } catch {
    throw new Error("invalid_jwt: bad header JSON");
  }
  if (hdr.alg !== "EdDSA") {
    throw new Error(`invalid_jwt: unsupported alg \`${String(hdr.alg)}\``);
  }
  if (typeof hdr.typ === "string" && hdr.typ.toUpperCase() !== "JWT") {
    throw new Error(`invalid_jwt: unsupported typ \`${hdr.typ}\``);
  }
  if (Array.isArray(hdr.crit) && hdr.crit.length > 0) {
    throw new Error("invalid_jwt: unsupported critical header extensions");
  }

  let claimsRaw: Record<string, unknown>;
  try {
    claimsRaw = JSON.parse(textDecoder.decode(base64UrlDecode(payloadB64))) as Record<
      string,
      unknown
    >;
  } catch {
    throw new Error("invalid_jwt: bad claims JSON");
  }

  if (
    typeof claimsRaw.iss !== "string" ||
    typeof claimsRaw.aud !== "string" ||
    typeof claimsRaw.iat !== "number" ||
    !Number.isInteger(claimsRaw.iat) ||
    typeof claimsRaw.exp !== "number" ||
    !Number.isInteger(claimsRaw.exp) ||
    typeof claimsRaw.jti !== "string" ||
    typeof claimsRaw.body_sha256 !== "string"
  ) {
    throw new Error("invalid_jwt: missing or malformed required claims");
  }

  const iss = claimsRaw.iss;
  if (iss.trim() !== iss || isForbiddenLocalSubject(iss)) {
    throw new Error("unauthorized: forbidden or malformed jwt `iss`");
  }
  validateAgentId(iss);

  if (claimsRaw.aud === "probe") {
    throw new Error("unauthorized: jwt `aud` cannot be `probe`");
  }
  if (claimsRaw.aud !== options.expectedAud) {
    throw new Error(
      `unauthorized: jwt \`aud\` mismatch (expected \`${options.expectedAud}\`, got \`${claimsRaw.aud}\`)`,
    );
  }

  if (claimsRaw.jti.trim().length === 0 || claimsRaw.jti.length > MAX_JTI_LEN) {
    throw new Error("invalid_jwt: missing or oversized `jti`");
  }

  const lifetime = claimsRaw.exp - claimsRaw.iat;
  if (lifetime < 0 || lifetime > MAX_JWT_LIFETIME_SECS) {
    throw new Error(
      `invalid_jwt: lifetime exp - iat (${lifetime}s) exceeds ${MAX_JWT_LIFETIME_SECS}s limit`,
    );
  }

  if (options.nowSecs > claimsRaw.exp + MAX_JWT_CLOCK_SKEW_SECS) {
    throw new Error("unauthorized: jwt expired");
  }
  if (claimsRaw.iat > options.nowSecs + MAX_JWT_CLOCK_SKEW_SECS) {
    throw new Error("unauthorized: jwt issued in the future");
  }

  const expectedBodySha = await sha256Hex(options.rawBody);
  if (claimsRaw.body_sha256 !== expectedBodySha) {
    throw new Error("unauthorized: `body_sha256` mismatch");
  }

  const pubKeyB64 = await options.getAgentPublicKey(iss);
  if (!pubKeyB64) {
    throw new Error(`unauthorized: unknown or revoked agent \`${iss}\``);
  }
  const { key } = await parseEd25519PublicKey(pubKeyB64);

  const sigBytes = base64UrlDecode(sigB64);
  if (sigBytes.length !== 64) {
    throw new Error("invalid_jwt: expected 64-byte Ed25519 signature");
  }
  const sigCopy = new Uint8Array(64);
  sigCopy.set(sigBytes);
  const signingInput = textEncoder.encode(`${hdrB64}.${payloadB64}`);
  const ok = await crypto.subtle.verify("Ed25519", key, sigCopy, signingInput);
  if (!ok) {
    throw new Error("unauthorized: invalid Ed25519 JWT signature");
  }

  options.replayCache.checkAndInsert(iss, claimsRaw.jti, options.nowSecs);

  return {
    iss,
    aud: claimsRaw.aud,
    iat: claimsRaw.iat,
    exp: claimsRaw.exp,
    jti: claimsRaw.jti,
    body_sha256: claimsRaw.body_sha256,
  };
}

export async function computeEgressHash(clientIp: string, salt: string): Promise<string> {
  return sha256Hex(`${clientIp}:${salt}`);
}
