pub(super) const SANDBOX_BOOTSTRAP_JS: &str = r#"(function(global) {
  global.__marklet_init_sandbox = function(toolName, inputJson, envJson, runJson) {
    const __input = JSON.parse(inputJson || "{}");
    const __env = Object.freeze(JSON.parse(envJson || "{}"));
    const __runRaw = JSON.parse(runJson || "{}");
    if (__runRaw && __runRaw.origin) Object.freeze(__runRaw.origin);
    if (__runRaw && __runRaw.actor) Object.freeze(__runRaw.actor);
    if (__runRaw && __runRaw.conversation) {
      if (Array.isArray(__runRaw.conversation.turns)) {
        __runRaw.conversation.turns.forEach((t) => t && Object.freeze(t));
        Object.freeze(__runRaw.conversation.turns);
      }
      if (__runRaw.conversation.last) Object.freeze(__runRaw.conversation.last);
      Object.freeze(__runRaw.conversation);
    }
    const __run = Object.freeze(__runRaw);
    const __toolSignal = global.__marklet_create_tool_signal();
    global.__marklet_trigger_tool_abort = () => __toolSignal._triggerAbort();

    function unwrapBridge(rawJson) {
      const res = JSON.parse(rawJson);
      if (!res || !res.ok) {
        throw new Error((res && res.error) || "bridge call failed");
      }
      return res.data;
    }

    function makeConn(name) {
      const info = unwrapBridge(global.__marklet_conn_resolve(String(name)));
      if (info.kind === "http") {
        return Object.freeze({
          async request(req) {
            return unwrapBridge(global.__marklet_conn_call(name, "request", JSON.stringify(req || {})));
          },
        });
      }
      if (info.kind === "sql") {
        return Object.freeze({
          async query(sql, params) {
            return unwrapBridge(global.__marklet_conn_call(name, "query", JSON.stringify({ sql: String(sql ?? ""), params: params ?? null })));
          },
        });
      }
      if (info.kind === "files") {
        return Object.freeze({
          async list(glob) {
            return unwrapBridge(global.__marklet_conn_call(name, "list", JSON.stringify({ glob: glob ?? null })));
          },
          async read(path, opts) {
            const o = opts && typeof opts === "object" ? opts : {};
            return unwrapBridge(global.__marklet_conn_call(name, "read", JSON.stringify({
              path: String(path ?? ""),
              sheet: o.sheet ?? null,
              maxRows: o.maxRows ?? null,
              maxChars: o.maxChars ?? null,
            })));
          },
          async write(path, content) {
            return unwrapBridge(global.__marklet_conn_call(name, "write", JSON.stringify({ path: String(path ?? ""), content })));
          },
          async append(path, content, opts) {
            const o = opts && typeof opts === "object" ? opts : {};
            return unwrapBridge(global.__marklet_conn_call(name, "append", JSON.stringify({
              path: String(path ?? ""),
              content,
              ensureNewline: o.ensureNewline ?? true,
            })));
          },
          async move(from, to, opts) {
            const o = opts && typeof opts === "object" ? opts : {};
            return unwrapBridge(global.__marklet_conn_call(name, "move", JSON.stringify({
              from: String(from ?? ""),
              to: String(to ?? ""),
              overwrite: o.overwrite ?? false,
            })));
          },
          async delete(path) {
            return unwrapBridge(global.__marklet_conn_call(name, "delete", JSON.stringify({ path: String(path ?? "") })));
          },
        });
      }
      if (info.kind === "knowledge") {
        return Object.freeze({
          async search(query, opts) {
            const o = opts && typeof opts === "object" ? opts : {};
            return unwrapBridge(global.__marklet_conn_call(name, "search", JSON.stringify({ query: String(query ?? ""), topK: o.topK ?? null, pathPrefix: o.pathPrefix ?? null })));
          },
          async upsert(doc) {
            return unwrapBridge(global.__marklet_conn_call(name, "upsert", JSON.stringify(doc ?? {})));
          },
          async delete(docId) {
            return unwrapBridge(global.__marklet_conn_call(name, "delete", JSON.stringify({ docId: String(docId ?? "") })));
          },
        });
      }
      throw new Error("Unsupported connection kind: " + info.kind);
    }

    const __kv = Object.freeze({
      async get(key, opts) {
        const scope = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
        return unwrapBridge(global.__marklet_kv_get(String(key ?? ""), scope));
      },
      async set(key, value, opts) {
        if (!opts || typeof opts !== "object" || typeof opts.ttl !== "string" || !opts.ttl.trim()) {
          throw new Error("kv_ttl_required: ctx.kv.set requires { ttl } duration string");
        }
        const serialized = JSON.stringify(value) ?? "null";
        const optsJson = JSON.stringify({
          ttl: opts.ttl,
          scope: opts.scope !== undefined ? String(opts.scope) : "tool",
          nx: Boolean(opts.nx),
          memoryOnly: Boolean(opts.memoryOnly),
        });
        return Boolean(unwrapBridge(global.__marklet_kv_set(String(key ?? ""), serialized, optsJson)));
      },
      async delete(key, opts) {
        const scope = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
        unwrapBridge(global.__marklet_kv_delete(String(key ?? ""), scope));
      },
    });

    const __widgets = Object.freeze({
      async upsert(id, spec) {
        if (!spec || typeof spec !== "object" || Array.isArray(spec)) {
          throw new Error("widget_invalid_spec: ctx.widgets.upsert(id, spec) requires a spec object");
        }
        return unwrapBridge(global.__marklet_widget_upsert(String(id ?? ""), JSON.stringify(spec)));
      },
      async get(id) {
        return unwrapBridge(global.__marklet_widget_get(String(id ?? "")));
      },
      async list() {
        return unwrapBridge(global.__marklet_widget_list());
      },
      async remove(id) {
        return Boolean(unwrapBridge(global.__marklet_widget_remove(String(id ?? ""))));
      },
    });

    const __ctx = Object.freeze({
      toolName: String(toolName || "ts_tool"),
      runtime: "sandbox",
      env: __env,
      run: __run,
      signal: __toolSignal,
      conn(name) {
        return makeConn(String(name ?? ""));
      },
      kv: __kv,
      widgets: __widgets,
      fetch(input, init) {
        return global.fetch(input, init);
      },
      hash(algo, text) {
        const kind = String(algo || "").toLowerCase();
        if (kind !== "sha1" && kind !== "sha256") {
          throw new Error("ctx.hash supports 'sha1' or 'sha256', got: " + kind);
        }
        return global.__marklet_hash(kind, String(text ?? ""));
      },
      log(...args) {
        global.__marklet_log(args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" "));
      },
    });

    global.console = Object.freeze({
      log: (...args) => __ctx.log(...args),
      info: (...args) => __ctx.log(...args),
      warn: (...args) => __ctx.log(...args),
      error: (...args) => __ctx.log(...args),
    });

    global.__marklet_done__ = false;
    global.__marklet_drive_module = async function(modPromise, modNs) {
      try {
        await modPromise;
        const fn = modNs && modNs.default;
        if (typeof fn !== "function") {
          throw new Error("TypeScript tool must export a default function: `export default async function (input, ctx)`");
        }
        const res = await fn(__input, __ctx);
        global.__marklet_out__ = res === undefined ? "null" : JSON.stringify(res);
        global.__marklet_ok__ = true;
        global.__marklet_done__ = true;
      } catch (err) {
        if (err && typeof err === "object") {
          const codePrefix = err.code ? `[${err.code}] ` : "";
          const name = err.name ? String(err.name) : "Error";
          const message = "message" in err ? String(err.message) : String(err);
          const stack = err.stack ? String(err.stack).trim() : "";
          global.__marklet_err__ = stack ? `${codePrefix}${name}: ${message}\n${stack}` : `${codePrefix}${name}: ${message}`;
        } else {
          global.__marklet_err__ = String(err);
        }
        global.__marklet_ok__ = false;
        global.__marklet_done__ = true;
      }
    };
  };
})(globalThis);"#;
