pub const SANDBOX_WEB_GLOBALS_JS_PRELUDE: &str = r#"
(function(global) {
  function unwrapNativePrefix(res, DefaultErr) {
    if (typeof res !== "string") return "";
    if (res.startsWith("OK:")) return res.slice(3);
    const msg = res.startsWith("ERR:") ? res.slice(4) : res;
    const colon = msg.indexOf(":");
    const name = colon > 0 ? msg.slice(0, colon).trim() : "Error";
    const text = colon > 0 ? msg.slice(colon + 1).trim() : msg;
    const err = new (DefaultErr || Error)(text);
    err.name = name;
    throw err;
  }

  // --- btoa / atob ---
  function btoa(data) {
    if (arguments.length === 0) throw new TypeError("btoa requires 1 argument");
    return unwrapNativePrefix(global.__marklet_btoa(String(data)), Error);
  }

  function atob(encoded) {
    if (arguments.length === 0) throw new TypeError("atob requires 1 argument");
    return unwrapNativePrefix(global.__marklet_atob(String(encoded)), Error);
  }

  // --- TextEncoder / TextDecoder (UTF-8) ---
  class TextEncoder {
    get encoding() { return "utf-8"; }

    encode(input = "") {
      return global.__marklet_utf8_encode(input === undefined ? "" : String(input));
    }

    encodeInto(source, destination) {
      if (!(destination instanceof Uint8Array)) {
        throw new TypeError("TextEncoder.encodeInto requires a Uint8Array destination");
      }
      const str = String(source);
      let read = 0;
      let written = 0;
      for (const ch of str) {
        const bytes = global.__marklet_utf8_encode(ch);
        if (written + bytes.length > destination.length) break;
        destination.set(bytes, written);
        written += bytes.length;
        read += ch.length;
      }
      return { read, written };
    }
  }

  class TextDecoder {
    constructor(label = "utf-8", options = {}) {
      const normalized = String(label || "utf-8").trim().toLowerCase();
      if (normalized !== "utf-8" && normalized !== "utf8" && normalized !== "unicode-1-1-utf-8") {
        throw new RangeError("TextDecoder only supports utf-8 in sandbox, got: " + label);
      }
      this._fatal = Boolean(options && options.fatal);
      this._ignoreBOM = Boolean(options && options.ignoreBOM);
    }

    get encoding() { return "utf-8"; }
    get fatal() { return this._fatal; }
    get ignoreBOM() { return this._ignoreBOM; }

    decode(input) {
      if (input === undefined || input === null) return "";
      let u8;
      if (input instanceof Uint8Array) {
        u8 = input;
      } else if (input instanceof ArrayBuffer) {
        u8 = new Uint8Array(input);
      } else if (ArrayBuffer.isView(input)) {
        u8 = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      } else {
        throw new TypeError("TextDecoder.decode requires ArrayBuffer or ArrayBufferView");
      }
      let out = unwrapNativePrefix(global.__marklet_utf8_decode(u8, this._fatal), TypeError);
      if (!this._ignoreBOM && out.startsWith("\uFEFF")) {
        out = out.slice(1);
      }
      return out;
    }
  }

  // --- WHATWG URL backed by Rust url crate + URLSearchParams ---
  const BaseURLSearchParams = global.URLSearchParams;
  class LinkedURLSearchParams extends BaseURLSearchParams {
    constructor(init, onUpdate) {
      super(init);
      this._onUpdate = onUpdate || null;
    }
    _sync(raw) {
      const fresh = new BaseURLSearchParams(raw || "");
      this._entries = fresh._entries;
    }
    _touch() {
      if (typeof this._onUpdate === "function") this._onUpdate();
    }
    append(k, v) { super.append(k, v); this._touch(); }
    delete(k) { super.delete(k); this._touch(); }
    set(k, v) { super.set(k, v); this._touch(); }
    sort() { super.sort(); this._touch(); }
    get size() { return this._entries.length; }
  }

  function applyUrlSnapshot(target, snap) {
    target._data = snap;
    if (target._searchParams) {
      target._searchParams._sync(snap.search);
    }
  }

  function parseUrlOrThrow(raw, base) {
    const res = JSON.parse(global.__marklet_url_parse(String(raw), base === undefined ? null : String(base)));
    if (!res || !res.ok) {
      throw new TypeError((res && res.error) || "Invalid URL");
    }
    return res;
  }

  class URL {
    constructor(url, base) {
      const snap = parseUrlOrThrow(url, base);
      this._data = snap;
      this._searchParams = new LinkedURLSearchParams(snap.search, () => {
        const s = this._searchParams.toString();
        const next = JSON.parse(global.__marklet_url_update(this._data.href, "search", s));
        if (next && next.ok) this._data = next;
      });
    }

    _setField(field, val) {
      const next = JSON.parse(global.__marklet_url_update(this._data.href, field, String(val)));
      if (next && next.ok) applyUrlSnapshot(this, next);
    }

    get href() { return this._data.href; }
    set href(v) {
      const snap = parseUrlOrThrow(v, undefined);
      applyUrlSnapshot(this, snap);
    }
    get origin() { return this._data.origin; }
    get protocol() { return this._data.protocol; }
    set protocol(v) { this._setField("protocol", v); }
    get username() { return this._data.username; }
    set username(v) { this._setField("username", v); }
    get password() { return this._data.password; }
    set password(v) { this._setField("password", v); }
    get host() { return this._data.host; }
    set host(v) { this._setField("host", v); }
    get hostname() { return this._data.hostname; }
    set hostname(v) { this._setField("hostname", v); }
    get port() { return this._data.port; }
    set port(v) { this._setField("port", v); }
    get pathname() { return this._data.pathname; }
    set pathname(v) { this._setField("pathname", v); }
    get search() { return this._data.search; }
    set search(v) { this._setField("search", v); }
    get hash() { return this._data.hash; }
    set hash(v) { this._setField("hash", v); }
    get searchParams() { return this._searchParams; }
    toString() { return this._data.href; }
    toJSON() { return this._data.href; }
  }

  // --- crypto ---
  const cryptoObj = {
    randomUUID() {
      return global.__marklet_uuid_v4();
    },
    getRandomValues(typedArray) {
      if (!ArrayBuffer.isView(typedArray) || typedArray instanceof DataView || typedArray instanceof Float32Array || typedArray instanceof Float64Array) {
        throw new TypeError("crypto.getRandomValues requires an integer TypedArray");
      }
      if (typedArray.byteLength > 65536) {
        const err = new Error("Requested byteLength exceeds 65536");
        err.name = "QuotaExceededError";
        throw err;
      }
      if (typedArray.byteLength > 0) {
        const rand = global.__marklet_random_bytes(typedArray.byteLength);
        new Uint8Array(typedArray.buffer, typedArray.byteOffset, typedArray.byteLength).set(rand);
      }
      return typedArray;
    },
  };

  // --- structuredClone ---
  function structuredClone(value, _options) {
    const seen = new WeakMap();
    function cloneInner(v) {
      if (v === null || typeof v === "undefined" || typeof v === "boolean" || typeof v === "number" || typeof v === "string" || typeof v === "bigint") {
        return v;
      }
      if (typeof v === "function" || typeof v === "symbol") {
        const err = new Error("Value cannot be cloned");
        err.name = "DataCloneError";
        throw err;
      }
      if (seen.has(v)) return seen.get(v);
      if (v instanceof Date) {
        return new Date(v.getTime());
      }
      if (v instanceof RegExp) {
        return new RegExp(v.source, v.flags);
      }
      if (v instanceof ArrayBuffer) {
        const copy = v.slice(0);
        seen.set(v, copy);
        return copy;
      }
      if (ArrayBuffer.isView(v)) {
        const copy = new v.constructor(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength));
        seen.set(v, copy);
        return copy;
      }
      if (v instanceof Error) {
        const err = new Error(v.message);
        err.name = v.name;
        return err;
      }
      if (v instanceof Map) {
        const out = new Map();
        seen.set(v, out);
        for (const [mk, mv] of v.entries()) {
          out.set(cloneInner(mk), cloneInner(mv));
        }
        return out;
      }
      if (v instanceof Set) {
        const out = new Set();
        seen.set(v, out);
        for (const sv of v.values()) {
          out.add(cloneInner(sv));
        }
        return out;
      }
      if (Array.isArray(v)) {
        const out = new Array(v.length);
        seen.set(v, out);
        for (let i = 0; i < v.length; i++) {
          if (i in v) out[i] = cloneInner(v[i]);
        }
        return out;
      }
      const out = {};
      seen.set(v, out);
      for (const k of Object.keys(v)) {
        out[k] = cloneInner(v[k]);
      }
      return out;
    }
    return cloneInner(value);
  }

  // --- Timers & queueMicrotask ---
  let nextTimerId = 1;
  const pendingTimers = new Map();
  let timerError = null;

  function setTimeout(fn, delay = 0, ...args) {
    if (typeof fn !== "function") {
      throw new TypeError("setTimeout requires a function callback");
    }
    const id = nextTimerId++;
    const status = global.__marklet_timer_schedule(id, Number(delay) || 0);
    if (status !== "OK") {
      throw new RangeError(status.replace(/^RangeError:\s*/, ""));
    }
    pendingTimers.set(id, () => fn(...args));
    return id;
  }

  function clearTimeout(id) {
    if (id === undefined || id === null) return;
    const num = Number(id);
    if (pendingTimers.delete(num)) {
      global.__marklet_timer_cancel(num);
    }
  }

  global.__marklet_fire_timer = function(id) {
    const cb = pendingTimers.get(id);
    pendingTimers.delete(id);
    if (cb) {
      try {
        cb();
      } catch (e) {
        if (!timerError) timerError = e;
      }
    }
  };

  global.__marklet_take_timer_error = function() {
    const err = timerError;
    timerError = null;
    if (err) throw err;
  };

  function queueMicrotask(cb) {
    if (typeof cb !== "function") {
      throw new TypeError("queueMicrotask requires a function callback");
    }
    Promise.resolve().then(cb);
  }

  // --- AbortController / AbortSignal ---
  function makeAbortError(reason) {
    if (reason !== undefined) return reason;
    const err = new Error("This operation was aborted");
    err.name = "AbortError";
    return err;
  }

  class AbortSignal {
    constructor() {
      this._aborted = false;
      this._reason = undefined;
      this._listeners = [];
      this.onabort = null;
    }

    get aborted() {
      return this._aborted;
    }

    get reason() {
      return this._reason;
    }

    addEventListener(type, listener, options) {
      if (type !== "abort" || typeof listener !== "function") return;
      if (this._aborted) return;
      const once = Boolean(options && typeof options === "object" && options.once);
      if (!this._listeners.some((l) => l.listener === listener)) {
        this._listeners.push({ listener, once });
      }
    }

    removeEventListener(type, listener) {
      if (type !== "abort") return;
      this._listeners = this._listeners.filter((l) => l.listener !== listener);
    }

    dispatchEvent(event) {
      if (!event || event.type !== "abort") return true;
      const copy = this._listeners.slice();
      this._listeners = copy.filter((l) => !l.once);
      if (typeof this.onabort === "function") {
        try { this.onabort.call(this, event); } catch (_) {}
      }
      for (const entry of copy) {
        try { entry.listener.call(this, event); } catch (_) {}
      }
      return true;
    }

    throwIfAborted() {
      if (this.aborted) {
        throw this.reason !== undefined ? this.reason : makeAbortError();
      }
    }

    _triggerAbort(reason) {
      if (this._aborted) return;
      this._aborted = true;
      this._reason = makeAbortError(reason);
      this.dispatchEvent({ type: "abort", target: this, currentTarget: this });
    }

    static abort(reason) {
      const sig = new AbortSignal();
      sig._triggerAbort(reason);
      return sig;
    }

    static timeout(ms) {
      const sig = new AbortSignal();
      setTimeout(() => {
        const err = new Error("The operation timed out");
        err.name = "TimeoutError";
        sig._triggerAbort(err);
      }, Number(ms) || 0);
      return sig;
    }
  }

  class AbortController {
    constructor() {
      this.signal = new AbortSignal();
    }
    abort(reason) {
      this.signal._triggerAbort(reason);
    }
  }

  // Host tool-level signal checks Rust cancellation state dynamically when polled
  global.__marklet_create_tool_signal = function() {
    const sig = new AbortSignal();
    Object.defineProperty(sig, "aborted", {
      get() {
        if (!this._aborted && typeof global.__marklet_is_aborted === "function" && global.__marklet_is_aborted()) {
          this._triggerAbort();
        }
        return this._aborted;
      },
    });
    return sig;
  };

  global.btoa = btoa;
  global.atob = atob;
  global.TextEncoder = TextEncoder;
  global.TextDecoder = TextDecoder;
  global.URL = URL;
  global.URLSearchParams = LinkedURLSearchParams;
  global.crypto = cryptoObj;
  global.structuredClone = structuredClone;
  global.setTimeout = setTimeout;
  global.clearTimeout = clearTimeout;
  global.queueMicrotask = queueMicrotask;
  global.AbortSignal = AbortSignal;
  global.AbortController = AbortController;
})(globalThis);
"#;
