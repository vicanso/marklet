pub const SANDBOX_FETCH_JS_PRELUDE: &str = r#"
(function(global) {
  function normalizeHeaderName(name) {
    const s = String(name == null ? "" : name).trim().toLowerCase();
    if (!s) throw new TypeError("Header name cannot be empty");
    return s;
  }

  class Headers {
    constructor(init) {
      this._entries = [];
      if (!init) return;
      if (init instanceof Headers) {
        for (const [k, v] of init.entries()) this.append(k, v);
      } else if (Array.isArray(init)) {
        for (const pair of init) {
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError("Headers array initializer must contain [name, value] pairs");
          }
          this.append(pair[0], pair[1]);
        }
      } else if (typeof init === "object") {
        if (typeof init[Symbol.iterator] === "function") {
          for (const pair of init) {
            if (!Array.isArray(pair) || pair.length !== 2) {
              throw new TypeError("Headers iterable initializer must yield [name, value] pairs");
            }
            this.append(pair[0], pair[1]);
          }
        } else {
          for (const key of Object.keys(init)) {
            this.append(key, init[key]);
          }
        }
      } else {
        throw new TypeError("Invalid Headers initializer");
      }
    }

    append(name, value) {
      const k = normalizeHeaderName(name);
      const v = String(value == null ? "" : value).trim();
      const idx = this._entries.findIndex(([existing]) => existing === k);
      if (idx >= 0) {
        this._entries[idx][1] = this._entries[idx][1] + ", " + v;
      } else {
        this._entries.push([k, v]);
      }
    }

    delete(name) {
      const k = normalizeHeaderName(name);
      this._entries = this._entries.filter(([existing]) => existing !== k);
    }

    get(name) {
      const k = normalizeHeaderName(name);
      const found = this._entries.find(([existing]) => existing === k);
      return found ? found[1] : null;
    }

    has(name) {
      const k = normalizeHeaderName(name);
      return this._entries.some(([existing]) => existing === k);
    }

    set(name, value) {
      const k = normalizeHeaderName(name);
      const v = String(value == null ? "" : value).trim();
      const idx = this._entries.findIndex(([existing]) => existing === k);
      if (idx >= 0) {
        this._entries[idx][1] = v;
      } else {
        this._entries.push([k, v]);
      }
    }

    *entries() {
      for (const [k, v] of this._entries) yield [k, v];
    }

    *keys() {
      for (const [k] of this._entries) yield k;
    }

    *values() {
      for (const [, v] of this._entries) yield v;
    }

    forEach(cb, thisArg) {
      for (const [k, v] of this._entries) {
        cb.call(thisArg, v, k, this);
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }
  }

  class URLSearchParams {
    constructor(init) {
      this._entries = [];
      if (init == null) return;
      if (init instanceof URLSearchParams) {
        for (const [k, v] of init.entries()) this._entries.push([k, v]);
      } else if (typeof init === "string") {
        const raw = init.startsWith("?") ? init.slice(1) : init;
        if (raw) {
          for (const part of raw.split("&")) {
            if (!part) continue;
            const eq = part.indexOf("=");
            const rawKey = eq >= 0 ? part.slice(0, eq) : part;
            const rawVal = eq >= 0 ? part.slice(eq + 1) : "";
            this._entries.push([
              decodeURIComponent(rawKey.replace(/\+/g, " ")),
              decodeURIComponent(rawVal.replace(/\+/g, " ")),
            ]);
          }
        }
      } else if (Array.isArray(init)) {
        for (const pair of init) {
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError("URLSearchParams pair must have 2 elements");
          }
          this._entries.push([String(pair[0]), String(pair[1])]);
        }
      } else if (typeof init === "object") {
        for (const key of Object.keys(init)) {
          this._entries.push([String(key), String(init[key])]);
        }
      }
    }

    append(name, value) {
      this._entries.push([String(name), String(value)]);
    }

    delete(name) {
      const target = String(name);
      this._entries = this._entries.filter(([k]) => k !== target);
    }

    get(name) {
      const target = String(name);
      const found = this._entries.find(([k]) => k === target);
      return found ? found[1] : null;
    }

    getAll(name) {
      const target = String(name);
      return this._entries.filter(([k]) => k === target).map(([, v]) => v);
    }

    has(name) {
      const target = String(name);
      return this._entries.some(([k]) => k === target);
    }

    set(name, value) {
      const target = String(name);
      const val = String(value);
      let replaced = false;
      this._entries = this._entries.filter(([k]) => {
        if (k !== target) return true;
        if (!replaced) {
          replaced = true;
          return true;
        }
        return false;
      });
      if (replaced) {
        const idx = this._entries.findIndex(([k]) => k === target);
        this._entries[idx][1] = val;
      } else {
        this._entries.push([target, val]);
      }
    }

    sort() {
      this._entries.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    }

    toString() {
      return this._entries
        .map(([k, v]) => encodeURIComponent(k) + "=" + encodeURIComponent(v))
        .join("&");
    }

    *entries() {
      for (const pair of this._entries) yield [pair[0], pair[1]];
    }

    *keys() {
      for (const [k] of this._entries) yield k;
    }

    *values() {
      for (const [, v] of this._entries) yield v;
    }

    forEach(cb, thisArg) {
      for (const [k, v] of this._entries) {
        cb.call(thisArg, v, k, this);
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }
  }

  const B64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

  function bytesToBase64(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i += 3) {
      const b0 = bytes[i];
      const has1 = i + 1 < bytes.length;
      const has2 = i + 2 < bytes.length;
      const b1 = has1 ? bytes[i + 1] : 0;
      const b2 = has2 ? bytes[i + 2] : 0;
      const triple = (b0 << 16) | (b1 << 8) | b2;
      out += B64_CHARS[(triple >> 18) & 63];
      out += B64_CHARS[(triple >> 12) & 63];
      out += has1 ? B64_CHARS[(triple >> 6) & 63] : "=";
      out += has2 ? B64_CHARS[triple & 63] : "=";
    }
    return out;
  }

  function base64ToArrayBuffer(b64) {
    if (!b64) return new ArrayBuffer(0);
    const cleaned = String(b64).replace(/\s+/g, "");
    const padding = cleaned.endsWith("==") ? 2 : cleaned.endsWith("=") ? 1 : 0;
    const byteLength = (cleaned.length * 3) / 4 - padding;
    const out = new Uint8Array(byteLength);
    let offset = 0;
    for (let i = 0; i < cleaned.length; i += 4) {
      const c0 = B64_CHARS.indexOf(cleaned[i]);
      const c1 = B64_CHARS.indexOf(cleaned[i + 1]);
      const c2 = cleaned[i + 2] === "=" ? 0 : B64_CHARS.indexOf(cleaned[i + 2]);
      const c3 = cleaned[i + 3] === "=" ? 0 : B64_CHARS.indexOf(cleaned[i + 3]);
      const triple = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
      if (offset < byteLength) out[offset++] = (triple >> 16) & 0xff;
      if (offset < byteLength) out[offset++] = (triple >> 8) & 0xff;
      if (offset < byteLength) out[offset++] = triple & 0xff;
    }
    return out.buffer;
  }

  class Response {
    constructor(raw) {
      const data = raw && typeof raw === "object" ? raw : {};
      this.status = typeof data.status === "number" ? data.status : 200;
      this.statusText = typeof data.statusText === "string" ? data.statusText : "";
      this.ok = this.status >= 200 && this.status < 300;
      this.url = typeof data.url === "string" ? data.url : "";
      this.redirected = Boolean(data.redirected);
      this.headers = data.headers instanceof Headers ? data.headers : new Headers(data.headers || []);
      this.bodyUsed = false;
      this._bodyText = typeof data.bodyText === "string" ? data.bodyText : "";
      this._bodyBase64 = typeof data.bodyBase64 === "string" ? data.bodyBase64 : null;
      this._bodyBuffer =
        data.bodyBuffer instanceof ArrayBuffer ? data.bodyBuffer : null;
    }

    _getBufferCopy() {
      if (this._bodyBuffer instanceof ArrayBuffer) {
        return this._bodyBuffer.slice(0);
      }
      if (typeof this._bodyBase64 === "string") {
        this._bodyBuffer = base64ToArrayBuffer(this._bodyBase64);
        return this._bodyBuffer.slice(0);
      }
      return new ArrayBuffer(0);
    }

    _consume() {
      if (this.bodyUsed) {
        throw new TypeError("Body has already been consumed");
      }
      this.bodyUsed = true;
    }

    async text() {
      this._consume();
      return this._bodyText;
    }

    async json() {
      this._consume();
      return JSON.parse(this._bodyText);
    }

    async arrayBuffer() {
      this._consume();
      return this._getBufferCopy();
    }

    async bytes() {
      return new Uint8Array(await this.arrayBuffer());
    }

    clone() {
      if (this.bodyUsed) {
        throw new TypeError("Cannot clone a Response whose body is already used");
      }
      return new Response({
        status: this.status,
        statusText: this.statusText,
        url: this.url,
        redirected: this.redirected,
        headers: this.headers,
        bodyText: this._bodyText,
        bodyBase64: this._bodyBase64,
        bodyBuffer: this._bodyBuffer ? this._bodyBuffer.slice(0) : null,
      });
    }

    static json(payload, init) {
      const opts = init && typeof init === "object" ? init : {};
      const headers = new Headers(opts.headers || {});
      if (!headers.has("content-type")) {
        headers.set("content-type", "application/json");
      }
      const text = JSON.stringify(payload);
      const encoded = [];
      for (let i = 0; i < text.length; i++) {
        encoded.push(text.charCodeAt(i) & 0xff);
      }
      return new Response({
        status: typeof opts.status === "number" ? opts.status : 200,
        statusText: typeof opts.statusText === "string" ? opts.statusText : "",
        headers,
        bodyText: text,
        bodyBuffer: new Uint8Array(encoded).buffer,
      });
    }
  }

  function encodeRequestBody(body, headers) {
    if (body == null) return { bodyText: null, bodyBase64: null };
    if (typeof body === "string") return { bodyText: body, bodyBase64: null };
    if (body instanceof URLSearchParams) {
      if (!headers.has("content-type")) {
        headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
      }
      return { bodyText: body.toString(), bodyBase64: null };
    }
    if (body instanceof ArrayBuffer) {
      return { bodyText: null, bodyBase64: bytesToBase64(new Uint8Array(body)) };
    }
    if (ArrayBuffer.isView(body)) {
      return {
        bodyText: null,
        bodyBase64: bytesToBase64(new Uint8Array(body.buffer, body.byteOffset, body.byteLength)),
      };
    }
    return { bodyText: String(body), bodyBase64: null };
  }

  async function fetch(input, init) {
    if (typeof global.__marklet_http_request !== "function") {
      throw new Error("sandbox HTTP bridge is not initialized");
    }
    const opts = init && typeof init === "object" ? init : {};
    if (opts.signal && opts.signal.aborted) {
      throw opts.signal.reason !== undefined ? opts.signal.reason : Object.assign(new Error("The operation was aborted"), { name: "AbortError" });
    }
    const url =
      input && typeof input === "object" && typeof input.url === "string"
        ? input.url
        : input && typeof input === "object" && typeof input.href === "string"
          ? input.href
          : String(input == null ? "" : input);
    const method = opts.method ? String(opts.method).toUpperCase() : "GET";
    const headers = new Headers(opts.headers || {});
    const encoded = encodeRequestBody(opts.body, headers);

    const rawJson = global.__marklet_http_request(
      JSON.stringify({
        url,
        method,
        headers: Array.from(headers.entries()),
        bodyText: encoded.bodyText,
        bodyBase64: encoded.bodyBase64,
      })
    );
    const parsed = JSON.parse(rawJson);
    if (!parsed || !parsed.ok) {
      const msg = parsed && parsed.error ? String(parsed.error) : "sandbox HTTP request failed";
      const err = new Error(msg);
      if (parsed && parsed.accessDenied) {
        err.code = "ERR_ACCESS_DENIED";
      }
      throw err;
    }
    return new Response(parsed);
  }

  global.Headers = Headers;
  global.URLSearchParams = URLSearchParams;
  global.Response = Response;
  global.fetch = fetch;
})(globalThis);
"#;

