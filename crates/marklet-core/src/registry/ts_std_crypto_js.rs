pub const STD_TEXT_JS: &str = r#"
function isCjkCodePoint(cp) {
  return (
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0x20000 && cp <= 0x2a6df) ||
    (cp >= 0x3000 && cp <= 0x30ff) ||
    (cp >= 0xac00 && cp <= 0xd7af) ||
    (cp >= 0xff00 && cp <= 0xffef)
  );
}

export function estimateTokens(text) {
  const str = String(text ?? "");
  let tokens = 0;
  let nonCjkRun = 0;
  for (const ch of str) {
    const cp = ch.codePointAt(0);
    if (isCjkCodePoint(cp)) {
      if (nonCjkRun > 0) {
        tokens += Math.ceil(nonCjkRun / 4);
        nonCjkRun = 0;
      }
      tokens += 1;
    } else {
      nonCjkRun += 1;
    }
  }
  if (nonCjkRun > 0) {
    tokens += Math.ceil(nonCjkRun / 4);
  }
  return tokens;
}

export function truncateTokens(text, maxTokens, suffix = "…") {
  const str = String(text ?? "");
  const limit = Math.max(0, Math.floor(Number(maxTokens) || 0));
  if (estimateTokens(str) <= limit) return str;
  const suf = String(suffix ?? "");
  const sufTokens = estimateTokens(suf);
  const budget = Math.max(0, limit - sufTokens);

  const chars = Array.from(str);
  let lo = 0;
  let hi = chars.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    const slice = chars.slice(0, mid).join("");
    if (estimateTokens(slice) <= budget) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return chars.slice(0, lo).join("") + (limit >= sufTokens ? suf : "");
}

export function chunk(text, opts) {
  const maxChars = Math.floor(Number(opts?.maxChars));
  if (!Number.isFinite(maxChars) || maxChars <= 0) {
    throw new RangeError("chunk maxChars must be a positive integer");
  }
  const overlap = opts?.overlap !== undefined ? Math.floor(Number(opts.overlap)) : 0;
  if (!Number.isFinite(overlap) || overlap < 0 || overlap >= maxChars) {
    throw new RangeError("chunk overlap must be >= 0 and < maxChars");
  }
  const chars = Array.from(String(text ?? ""));
  if (chars.length === 0) return [];
  const step = maxChars - overlap;
  const out = [];
  for (let i = 0; i < chars.length; i += step) {
    const piece = chars.slice(i, i + maxChars).join("");
    out.push(piece);
    if (i + maxChars >= chars.length) break;
  }
  return out;
}

export function escapeMarkdown(text) {
  return String(text ?? "").replace(/([\\`*_{}\[\]()#+\-.!|>~])/g, "\\$1");
}

export function render(template, data) {
  const res = JSON.parse(
    globalThis.__marklet_std_text_render(
      String(template ?? ""),
      JSON.stringify(data === undefined ? {} : data)
    )
  );
  if (!res || !res.ok) {
    throw new Error((res && res.error) || "template render error");
  }
  return res.data;
}
"#;

pub const STD_CRYPTO_JS: &str = r#"
function toBytes(data) {
  if (typeof data === "string") {
    return new TextEncoder().encode(data);
  }
  if (data instanceof Uint8Array) return data;
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  throw new TypeError("crypto data must be string, ArrayBuffer, or TypedArray");
}

function unwrapCryptoStr(res) {
  if (typeof res === "string" && res.startsWith("OK:")) return res.slice(3);
  const msg = typeof res === "string" && res.startsWith("ERR:") ? res.slice(4) : String(res);
  throw new Error(msg);
}

export function hmac(algo, key, data, encoding = "hex") {
  return unwrapCryptoStr(
    globalThis.__marklet_std_crypto_hmac(String(algo), toBytes(key), toBytes(data), String(encoding))
  );
}

export function md5(data, encoding = "hex") {
  return unwrapCryptoStr(
    globalThis.__marklet_std_crypto_hash("md5", toBytes(data), String(encoding))
  );
}

export function sha1(data, encoding = "hex") {
  return unwrapCryptoStr(
    globalThis.__marklet_std_crypto_hash("sha1", toBytes(data), String(encoding))
  );
}

export function sha256(data, encoding = "hex") {
  return unwrapCryptoStr(
    globalThis.__marklet_std_crypto_hash("sha256", toBytes(data), String(encoding))
  );
}

export function sha512(data, encoding = "hex") {
  return unwrapCryptoStr(
    globalThis.__marklet_std_crypto_hash("sha512", toBytes(data), String(encoding))
  );
}

export function base64Encode(data) {
  return globalThis.__marklet_std_crypto_b64_encode(toBytes(data));
}

export function base64Decode(b64, output = "utf8") {
  const bytes = globalThis.__marklet_std_crypto_b64_decode(String(b64));
  if (output === "bytes") return bytes;
  return new TextDecoder().decode(bytes);
}

export function randomUUID() {
  return globalThis.crypto.randomUUID();
}
"#;

pub const STD_SCHEMA_JS: &str = r#"
export function validate(schema, value) {
  const res = JSON.parse(
    globalThis.__marklet_std_schema_validate(
      JSON.stringify(schema ?? {}),
      JSON.stringify(value === undefined ? null : value)
    )
  );
  if (!res || !res.ok) {
    throw new Error((res && res.error) || "schema validation failed");
  }
  return res.data;
}
"#;
