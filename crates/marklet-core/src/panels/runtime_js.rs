pub(super) const NSH_VIRTUAL_MODULE_JS: &str = r#"const m = globalThis.__marklet_nsh_mod;
export const signal = m.signal;
export const computed = m.computed;
export const effect = m.effect;
export const batch = m.batch;
export const untracked = m.untracked;
export const cleanup = m.cleanup;
export const resource = m.resource;
export const View = m.View;
export const Text = m.Text;
export const Scroll = m.Scroll;
export const Image = m.Image;
export const If = m.If;
export const Each = m.Each;
"#;

pub(super) const UI_VIRTUAL_MODULE_JS: &str = r#"const m = globalThis.__marklet_ui_mod;
export const Card = m.Card;
export const Stat = m.Stat;
export const Meter = m.Meter;
export const Button = m.Button;
export const IconButton = m.IconButton;
export const Badge = m.Badge;
export const Indicator = m.Indicator;
export const Field = m.Field;
export const Input = m.Input;
export const NumberField = m.NumberField;
export const SelectField = m.SelectField;
export const Segmented = m.Segmented;
export const Switch = m.Switch;
export const Checkbox = m.Checkbox;
export const Table = m.Table;
export const Tabs = m.Tabs;
export const Accordion = m.Accordion;
export const TextView = m.TextView;
export const MarkdownView = m.MarkdownView;
export const CodeBlock = m.CodeBlock;
export const Plot = m.Plot;
export const BarChart = m.BarChart;
export const LineChart = m.LineChart;
export const Empty = m.Empty;
export const Spinner = m.Spinner;
export const Separator = m.Separator;
export const Icon = m.Icon;
export const colors = m.colors;
export const mono = m.mono;
"#;

pub(super) fn build_panel_bootstrap(
    panel_name: &str,
    workbench_json: &str,
) -> String {
    let panel_literal = serde_json::to_string(panel_name).unwrap_or_else(|_| "\"panel\"".into());
    format!(
        r###"(function(global) {{
  // --- Reactive Runtime ---
  let __currentObserver = null;
  let __currentCleanups = null;
  let __batchDepth = 0;
  const __pendingObservers = new Set();
  let __renderNotifyRequested = false;

  function __markTreeDirty() {{
    __renderNotifyRequested = true;
  }}

  function __runObserver(obs) {{
    if (obs.disposed) return;
    for (const dep of obs.deps) {{
      dep.delete(obs);
    }}
    obs.deps.clear();
    const cleanups = obs.cleanups;
    obs.cleanups = [];
    for (let i = cleanups.length - 1; i >= 0; i -= 1) {{
      try {{ cleanups[i](); }} catch (_) {{}}
    }}
    const prevObs = __currentObserver;
    const prevCleanups = __currentCleanups;
    __currentObserver = obs;
    __currentCleanups = obs.cleanups;
    try {{
      obs.fn();
    }} finally {{
      __currentObserver = prevObs;
      __currentCleanups = prevCleanups;
    }}
  }}

  function __flushObservers() {{
    if (__batchDepth > 0) return;
    let guard = 0;
    while (__pendingObservers.size > 0 && guard < 200) {{
      guard += 1;
      const list = Array.from(__pendingObservers);
      __pendingObservers.clear();
      for (const obs of list) {{
        __runObserver(obs);
      }}
    }}
  }}

  function __notifySubscribers(subs) {{
    if (subs.size === 0) return;
    for (const obs of Array.from(subs)) {{
      if (obs.disposed) {{
        subs.delete(obs);
        continue;
      }}
      if (obs.isRenderObserver) {{
        __markTreeDirty();
      }} else {{
        __pendingObservers.add(obs);
      }}
    }}
    if (__batchDepth === 0) {{
      __flushObservers();
    }}
  }}

  function signal(initial, options) {{
    let value = initial;
    const subs = new Set();
    const customEq = options && typeof options === "object" ? options.equals : undefined;
    const read = () => {{
      if (__currentObserver) {{
        subs.add(__currentObserver);
        __currentObserver.deps.add(subs);
      }}
      return value;
    }};
    read.set = (next) => {{
      const same = customEq === false
        ? false
        : typeof customEq === "function"
          ? customEq(value, next)
          : Object.is(value, next);
      if (same) return;
      value = next;
      __notifySubscribers(subs);
    }};
    read.update = (fn) => {{
      read.set(fn(value));
    }};
    return read;
  }}

  function computed(fn, options) {{
    const sig = signal(undefined, options);
    const prevRef = {{ val: undefined }};
    effect(() => {{
      const next = fn(prevRef.val);
      prevRef.val = next;
      sig.set(next);
    }});
    return () => sig();
  }}

  function effect(fn) {{
    const obs = {{
      fn,
      deps: new Set(),
      cleanups: [],
      disposed: false,
      isRenderObserver: false,
    }};
    const parentCleanups = __currentCleanups;
    const dispose = () => {{
      if (obs.disposed) return;
      obs.disposed = true;
      for (const dep of obs.deps) dep.delete(obs);
      obs.deps.clear();
      for (let i = obs.cleanups.length - 1; i >= 0; i -= 1) {{
        try {{ obs.cleanups[i](); }} catch (_) {{}}
      }}
      obs.cleanups = [];
    }};
    if (parentCleanups) parentCleanups.push(dispose);
    __runObserver(obs);
    return dispose;
  }}

  function batch(fn) {{
    __batchDepth += 1;
    try {{
      return fn();
    }} finally {{
      __batchDepth -= 1;
      if (__batchDepth === 0) {{
        __flushObservers();
      }}
    }}
  }}

  function untracked(fn) {{
    const prev = __currentObserver;
    __currentObserver = null;
    try {{
      return fn();
    }} finally {{
      __currentObserver = prev;
    }}
  }}

  function cleanup(fn) {{
    if (__currentCleanups && typeof fn === "function") {{
      __currentCleanups.push(fn);
    }}
  }}

  function resource(srcOrFetcher, maybeFetcher, options) {{
    let sourceFn = null;
    let fetcher = srcOrFetcher;
    let opts = maybeFetcher;
    if (typeof maybeFetcher === "function") {{
      sourceFn = typeof srcOrFetcher === "function" ? srcOrFetcher : () => srcOrFetcher;
      fetcher = maybeFetcher;
      opts = options;
    }}
    const hasInitial = opts && typeof opts === "object" && "initialValue" in opts;
    const valSig = signal(hasInitial ? opts.initialValue : undefined);
    const loadingSig = signal(false);
    const errorSig = signal(undefined);
    const stateSig = signal("unresolved");
    const refetchTick = signal(0);
    let activeSeq = 0;

    const triggerLoad = (srcVal, refetching) => {{
      const seq = ++activeSeq;
      loadingSig.set(true);
      errorSig.set(undefined);
      stateSig.set(refetching ? "refreshing" : "pending");
      Promise.resolve()
        .then(() =>
          sourceFn
            ? fetcher(srcVal, {{ signal: __panelAbortCtrl.signal, refetching }})
            : fetcher({{ signal: __panelAbortCtrl.signal, refetching }})
        )
        .then(
          (res) => {{
            if (seq !== activeSeq) return;
            batch(() => {{
              valSig.set(res);
              loadingSig.set(false);
              errorSig.set(undefined);
              stateSig.set("ready");
            }});
          }},
          (err) => {{
            if (seq !== activeSeq) return;
            batch(() => {{
              loadingSig.set(false);
              errorSig.set(err);
              stateSig.set("errored");
            }});
          }}
        );
    }};

    effect(() => {{
      refetchTick();
      if (sourceFn) {{
        const src = sourceFn();
        if (src === false || src === null || src === undefined) {{
          activeSeq += 1;
          loadingSig.set(false);
          return;
        }}
        untracked(() => triggerLoad(src, stateSig() === "ready"));
      }} else {{
        untracked(() => triggerLoad(undefined, stateSig() === "ready"));
      }}
    }});

    const accessor = () => valSig();
    accessor.loading = () => loadingSig();
    accessor.error = () => errorSig();
    accessor.state = () => stateSig();
    accessor.refetch = () => refetchTick.update((n) => n + 1);
    accessor.mutate = (v) => {{
      batch(() => {{
        valSig.set(v);
        errorSig.set(undefined);
        stateSig.set("ready");
      }});
      return v;
    }};
    return accessor;
  }}

  // --- JSX + Component Engine ---
  const __FRAG = Object.freeze({{ __specialTag: "Fragment" }});
  const __IF = Object.freeze({{ __specialTag: "If" }});
  const __EACH = Object.freeze({{ __specialTag: "Each" }});

  function hostTag(name) {{
    return Object.freeze({{ __hostTag: name }});
  }}

  global.__marklet_frag = __FRAG;
  global.If = __IF;
  global.Each = __EACH;

  global.__marklet_merge_props = function(parts) {{
    const out = {{}};
    for (const part of parts) {{
      if (!part || typeof part !== "object") continue;
      Object.defineProperties(out, Object.getOwnPropertyDescriptors(part));
    }}
    return out;
  }};

  global.__marklet_jsx = function(tag, props, childrenGetter) {{
    const base = props && typeof props === "object" ? props : {{}};
    if (typeof childrenGetter === "function" && !Object.prototype.hasOwnProperty.call(base, "children")) {{
      Object.defineProperty(base, "children", {{
        enumerable: true,
        configurable: true,
        get: childrenGetter,
      }});
    }}
    return {{ __jsx: true, tag, props: base }};
  }};

  const __colors = Object.freeze({{
    background: "$token:background",
    surface: "$token:surface",
    inset: "$token:inset",
    raised: "$token:raised",
    field: "$token:field",
    fieldBorder: "$token:fieldBorder",
    border: "$token:border",
    line: "$token:line",
    text: "$token:text",
    muted: "$token:muted",
    faint: "$token:faint",
    accent: "$token:accent",
    accentFill: "$token:accentFill",
    onAccent: "$token:onAccent",
    light: "$token:light",
    onLight: "$token:onLight",
    sidebar: "$token:sidebar",
    popover: "$token:popover",
    popoverText: "$token:popoverText",
    track: "$token:track",
    knob: "$token:knob",
    code: "$token:code",
    info: "$token:info",
    warn: "$token:warn",
    pending: "$token:pending",
    danger: "$token:danger",
    up: "$token:up",
    switchOn: "$token:switchOn",
    down: "$token:down",
  }});

  global.__marklet_nsh_mod = Object.freeze({{
    signal,
    computed,
    effect,
    batch,
    untracked,
    cleanup,
    resource,
    View: hostTag("View"),
    Text: hostTag("Text"),
    Scroll: hostTag("Scroll"),
    Image: hostTag("Image"),
    If: __IF,
    Each: __EACH,
  }});

  global.__marklet_ui_mod = Object.freeze({{
    Card: hostTag("Card"),
    Stat: hostTag("Stat"),
    Meter: hostTag("Meter"),
    Button: hostTag("Button"),
    IconButton: hostTag("IconButton"),
    Badge: hostTag("Badge"),
    Indicator: hostTag("Indicator"),
    Field: hostTag("Field"),
    Input: hostTag("Input"),
    NumberField: hostTag("NumberField"),
    SelectField: hostTag("SelectField"),
    Segmented: hostTag("Segmented"),
    Switch: hostTag("Switch"),
    Checkbox: hostTag("Checkbox"),
    Table: hostTag("Table"),
    Tabs: hostTag("Tabs"),
    Accordion: hostTag("Accordion"),
    TextView: hostTag("TextView"),
    MarkdownView: hostTag("MarkdownView"),
    CodeBlock: hostTag("CodeBlock"),
    Plot: hostTag("Plot"),
    BarChart: hostTag("BarChart"),
    LineChart: hostTag("LineChart"),
    Empty: hostTag("Empty"),
    Spinner: hostTag("Spinner"),
    Separator: hostTag("Separator"),
    Icon: hostTag("Icon"),
    colors: __colors,
    mono: "$token:mono",
  }});

  // --- Panel Intervals (Pause-aware via QuickJS timer pump) ---
  const __intervals = new Set();
  if (typeof global.setInterval !== "function") {{
    global.setInterval = function(fn, delay, ...args) {{
      if (typeof fn !== "function") {{
        throw new TypeError("setInterval requires a function callback");
      }}
      const ms = Math.max(10, Number(delay) || 10);
      const token = {{ active: true, timerId: 0 }};
      __intervals.add(token);
      const step = () => {{
        if (!token.active) return;
        token.timerId = global.setTimeout(() => {{
          if (!token.active) return;
          try {{ fn(...args); }} finally {{ step(); }}
        }}, ms);
      }};
      step();
      return token;
    }};
    global.clearInterval = function(token) {{
      if (token && typeof token === "object") {{
        token.active = false;
        global.clearTimeout(token.timerId);
        __intervals.delete(token);
      }}
    }};
  }}

  // --- Panel Context Bridges ---
  const __panelAbortCtrl = new AbortController();
  const __wbInitial = {workbench_json};
  const __wbSection = signal(String((__wbInitial && __wbInitial.active_section) || "overview"));
  const __wbWorkflow = signal((__wbInitial && __wbInitial.selected_workflow) || null);
  const __wbRun = signal((__wbInitial && __wbInitial.selected_run) || null);
  const __navQueue = [];
  const __runListeners = new Set();

  function unwrapBridge(rawJson) {{
    const res = JSON.parse(rawJson);
    if (!res || !res.ok) {{
      throw new Error((res && res.error) || "panel bridge call failed");
    }}
    return res.data;
  }}

  function makeReadOnlyConn(name) {{
    const info = unwrapBridge(global.__marklet_conn_resolve(String(name)));
    if (info.kind === "http") {{
      return Object.freeze({{
        async request(req) {{
          return unwrapBridge(global.__marklet_conn_call(name, "request", JSON.stringify(req || {{}})));
        }},
      }});
    }}
    if (info.kind === "sql") {{
      return Object.freeze({{
        async query(sql, params) {{
          return unwrapBridge(global.__marklet_conn_call(name, "query", JSON.stringify({{ sql: String(sql ?? ""), params: params ?? null }})));
        }},
      }});
    }}
    if (info.kind === "files") {{
      return Object.freeze({{
        async list(glob) {{
          return unwrapBridge(global.__marklet_conn_call(name, "list", JSON.stringify({{ glob: glob ?? null }})));
        }},
        async read(path, opts) {{
          const o = opts && typeof opts === "object" ? opts : {{}};
          return unwrapBridge(global.__marklet_conn_call(name, "read", JSON.stringify({{ path: String(path ?? ""), sheet: o.sheet ?? null, maxRows: o.maxRows ?? null }})));
        }},
      }});
    }}
    if (info.kind === "knowledge") {{
      return Object.freeze({{
        async search(query, opts) {{
          const o = opts && typeof opts === "object" ? opts : {{}};
          return unwrapBridge(global.__marklet_conn_call(name, "search", JSON.stringify({{ query: String(query ?? ""), topK: o.topK ?? null, pathPrefix: o.pathPrefix ?? null }})));
        }},
      }});
    }}
    throw new Error("Unsupported connection kind: " + info.kind);
  }}

  function normScope(opts) {{
    const raw = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
    return raw === "panel" ? "tool" : raw;
  }}

  const __kv = Object.freeze({{
    async get(key, opts) {{
      return unwrapBridge(global.__marklet_kv_get(String(key ?? ""), normScope(opts)));
    }},
    async set(key, value, opts) {{
      if (!opts || typeof opts !== "object" || typeof opts.ttl !== "string" || !opts.ttl.trim()) {{
        throw new Error("kv_ttl_required: ctx.kv.set requires {{ ttl }} duration string");
      }}
      const serialized = JSON.stringify(value) ?? "null";
      const scope = normScope(opts) || "tool";
      const optsJson = JSON.stringify({{
        ttl: opts.ttl,
        scope,
        nx: Boolean(opts.nx),
        memoryOnly: Boolean(opts.memoryOnly),
      }});
      return Boolean(unwrapBridge(global.__marklet_kv_set(String(key ?? ""), serialized, optsJson)));
    }},
    async delete(key, opts) {{
      unwrapBridge(global.__marklet_kv_delete(String(key ?? ""), normScope(opts)));
    }},
  }});

  const __panelCtx = Object.freeze({{
    panelName: {panel_literal},
    conn(name) {{
      return makeReadOnlyConn(String(name ?? ""));
    }},
    kv: __kv,
    fetch(input, init) {{
      const method = init && typeof init === "object" && init.method
        ? String(init.method).trim().toUpperCase()
        : "GET";
      if (method !== "GET" && method !== "HEAD" && method !== "OPTIONS") {{
        return Promise.reject(new Error("panel_read_only_fetch: Workspace Panel fetch only supports GET, HEAD, or OPTIONS"));
      }}
      return global.fetch(input, init);
    }},
    runs: Object.freeze({{
      async list(opts) {{
        const o = opts && typeof opts === "object" ? opts : {{}};
        return unwrapBridge(global.__marklet_panel_list_runs(JSON.stringify(o)));
      }},
      async get(traceId) {{
        return unwrapBridge(global.__marklet_panel_get_run(String(traceId ?? "")));
      }},
    }}),
    workflows: Object.freeze({{
      async list() {{
        return unwrapBridge(global.__marklet_panel_list_workflows());
      }},
      async run(workflowName, input, opts) {{
        const req = {{
          workflowName: String(workflowName ?? ""),
          input: input === undefined ? {{}} : input,
          conversation: opts && typeof opts === "object" ? opts.conversation : undefined,
        }};
        return unwrapBridge(global.__marklet_panel_start_workflow(JSON.stringify(req)));
      }},
    }}),
    workbench: Object.freeze({{
      activeSection: () => __wbSection(),
      selectedWorkflow: () => __wbWorkflow(),
      selectedRun: () => __wbRun(),
      openRun(traceId) {{
        const t = String(traceId ?? "").trim();
        if (t) {{
          __navQueue.push({{ kind: "open_run", trace_id: t }});
          __markTreeDirty();
        }}
      }},
      openWorkflow(workflowName) {{
        const w = String(workflowName ?? "").trim();
        if (w) {{
          __navQueue.push({{ kind: "open_workflow", workflow_name: w }});
          __markTreeDirty();
        }}
      }},
    }}),
    onRunEvent(fn) {{
      if (typeof fn !== "function") return () => {{}};
      __runListeners.add(fn);
      return () => __runListeners.delete(fn);
    }},
    hash(algo, text) {{
      const kind = String(algo || "").toLowerCase();
      if (kind !== "sha1" && kind !== "sha256") {{
        throw new Error("ctx.hash supports 'sha1' or 'sha256', got: " + kind);
      }}
      return global.__marklet_hash(kind, String(text ?? ""));
    }},
    log(...args) {{
      global.__marklet_log(args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" "));
    }},
  }});

  global.console = Object.freeze({{
    log: (...args) => __panelCtx.log(...args),
    info: (...args) => __panelCtx.log(...args),
    warn: (...args) => __panelCtx.log(...args),
    error: (...args) => __panelCtx.log(...args),
  }});

  // --- Scope Ownership & Serialization ---
  const MAX_UI_NODES = 4000;
  let __nodeBudget = 0;
  let __nextCbId = 1;
  let __handlers = new Map();
  const __componentInstances = new Map(); // path -> {{ fn, cleanups, tree }}
  const __ifBranches = new Map(); // path -> {{ activeBranch, cleanups, tree }}
  const __eachRows = new Map(); // path -> Map<rowKey, {{ itemSig, idxSig, cleanups, tree }}>
  let __rootCleanups = [];
  let __rootElement = null;

  function __disposeCleanups(list) {{
    if (!list) return;
    for (let i = list.length - 1; i >= 0; i -= 1) {{
      try {{ list[i](); }} catch (_) {{}}
    }}
    list.length = 0;
  }}

  function __runInOwner(cleanups, fn) {{
    const prevObs = __currentObserver;
    const prevCleanups = __currentCleanups;
    __currentObserver = null;
    __currentCleanups = cleanups;
    try {{
      return fn();
    }} finally {{
      __currentObserver = prevObs;
      __currentCleanups = prevCleanups;
    }}
  }}

  function __allocCbId(cbPrefix) {{
    if (!cbPrefix) return "cb_" + (__nextCbId++);
    if (!__handlers.has(cbPrefix)) return cbPrefix;
    let n = 2;
    while (__handlers.has(cbPrefix + "~" + n)) n += 1;
    return cbPrefix + "~" + n;
  }}

  function __sanitizeJsonValue(val, depth, cbPrefix) {{
    if (depth > 8) return null;
    if (val === null || val === undefined) return null;
    const t = typeof val;
    if (t === "string" || t === "boolean") return val;
    if (t === "number") return Number.isFinite(val) ? val : null;
    if (t === "function") {{
      const cbId = __allocCbId(cbPrefix);
      __handlers.set(cbId, val);
      return {{ __cb: cbId }};
    }}
    if (Array.isArray(val)) {{
      const out = [];
      for (let i = 0; i < val.length; i += 1) {{
        out.push(__sanitizeJsonValue(val[i], depth + 1, cbPrefix ? `${{cbPrefix}}[${{i}}]` : ""));
      }}
      return out;
    }}
    if (t === "object") {{
      const obj = {{}};
      for (const k of Object.keys(val)) {{
        const v = val[k];
        if (v !== undefined) {{
          obj[k] = __sanitizeJsonValue(v, depth + 1, cbPrefix ? `${{cbPrefix}}.${{k}}` : "");
        }}
      }}
      return obj;
    }}
    return String(val);
  }}

  function __serializeProps(rawProps, cbBase) {{
    const out = {{}};
    if (!rawProps || typeof rawProps !== "object") return out;
    for (const k of Object.keys(rawProps)) {{
      if (k === "children" || k === "key") continue;
      const v = rawProps[k];
      if (v !== undefined) {{
        out[k] = __sanitizeJsonValue(v, 0, cbBase ? `${{cbBase}}:${{k}}` : "");
      }}
    }}
    return out;
  }}

  function __materialize(val, path, out) {{
    if (__nodeBudget >= MAX_UI_NODES) return;
    if (val === null || val === undefined || typeof val === "boolean") return;
    if (Array.isArray(val)) {{
      for (let i = 0; i < val.length; i += 1) {{
        __materialize(val[i], `${{path}}.${{i}}`, out);
      }}
      return;
    }}
    if (typeof val === "string" || typeof val === "number") {{
      __nodeBudget += 1;
      out.push({{
        key: `${{path}}#txt`,
        kind: "#text",
        props: {{}},
        children: [],
        text: String(val),
      }});
      return;
    }}
    if (typeof val === "function") {{
      __materialize(val(), path, out);
      return;
    }}
    if (typeof val !== "object" || !val.__jsx) return;

    const tag = val.tag;
    const props = val.props || {{}};

    if (tag === __FRAG) {{
      __materialize(props.children, `${{path}}:frag`, out);
      return;
    }}

    if (tag === __IF) {{
      const cond = props.when;
      const branch = cond ? "t" : "f";
      let rec = __ifBranches.get(path);
      if (!rec || rec.activeBranch !== branch) {{
        if (rec) __disposeCleanups(rec.cleanups);
        rec = {{ activeBranch: branch, cleanups: [], tree: undefined }};
        __ifBranches.set(path, rec);
        if (cond) {{
          const childVal = props.children;
          rec.tree = __runInOwner(rec.cleanups, () =>
            typeof childVal === "function" ? childVal(() => props.when) : childVal
          );
        }} else {{
          rec.tree = "else" in props ? props.else : null;
        }}
      }} else if (!cond && "else" in props && props.else && typeof props.else === "object" && props.else.__jsx) {{
        // Re-read else lazily if present and branch stays false without stateful subcomponent change
      }}
      __materialize(rec.tree, `${{path}}:${{branch}}`, out);
      return;
    }}

    if (tag === __EACH) {{
      const list = Array.isArray(props.of) ? props.of : [];
      const keyFn = typeof props.key === "function" ? props.key : ((_, i) => i);
      const renderFn = typeof props.children === "function" ? props.children : null;
      if (!renderFn) return;
      let cache = __eachRows.get(path);
      if (!cache) {{
        cache = new Map();
        __eachRows.set(path, cache);
      }}
      const nextKeys = new Set();
      for (let i = 0; i < list.length; i += 1) {{
        const item = list[i];
        const rk = String(keyFn(item, i));
        nextKeys.add(rk);
        let row = cache.get(rk);
        if (!row) {{
          const itemSig = signal(item);
          const idxSig = signal(i);
          const cleanups = [];
          const tree = __runInOwner(cleanups, () => renderFn(itemSig, idxSig));
          row = {{ itemSig, idxSig, cleanups, tree }};
          cache.set(rk, row);
        }} else {{
          row.itemSig.set(item);
          row.idxSig.set(i);
        }}
        __materialize(row.tree, `${{path}}[${{rk}}]`, out);
      }}
      for (const [k, row] of Array.from(cache.entries())) {{
        if (!nextKeys.has(k)) {{
          __disposeCleanups(row.cleanups);
          cache.delete(k);
        }}
      }}
      return;
    }}

    if (typeof tag === "function") {{
      const compPath = `${{path}}:${{tag.name || "C"}}`;
      let inst = __componentInstances.get(compPath);
      if (!inst || inst.fn !== tag) {{
        if (inst) __disposeCleanups(inst.cleanups);
        const cleanups = [];
        const tree = __runInOwner(cleanups, () => tag(props));
        inst = {{ fn: tag, cleanups, tree }};
        __componentInstances.set(compPath, inst);
      }}
      __materialize(inst.tree, compPath, out);
      return;
    }}

    if (tag && typeof tag === "object" && tag.__hostTag) {{
      __nodeBudget += 1;
      const explicitKey = Object.prototype.hasOwnProperty.call(props, "key") && props.key !== undefined
        ? String(props.key)
        : path;
      const serProps = __serializeProps(props, `cb:${{explicitKey}}:${{tag.__hostTag}}`);
      const children = [];
      if (Object.prototype.hasOwnProperty.call(props, "children")) {{
        __materialize(props.children, path, children);
      }}
      out.push({{
        key: explicitKey,
        kind: tag.__hostTag,
        props: serProps,
        children,
        text: null,
      }});
    }}
  }}

  const __renderObserver = {{
    fn: () => {{}},
    deps: new Set(),
    cleanups: [],
    disposed: false,
    isRenderObserver: true,
  }};

  function __serializeRootTree() {{
    for (const dep of __renderObserver.deps) dep.delete(__renderObserver);
    __renderObserver.deps.clear();
    __nodeBudget = 0;
    __nextCbId = 1;
    __handlers = new Map();
    const prevObs = __currentObserver;
    __currentObserver = __renderObserver;
    const nodes = [];
    try {{
      __materialize(__rootElement, "r", nodes);
    }} finally {{
      __currentObserver = prevObs;
    }}
    if (nodes.length === 1) return nodes[0];
    return {{
      key: "root-stack",
      kind: "View",
      props: {{ style: {{ gap: 10 }} }},
      children: nodes,
      text: null,
    }};
  }}

  global.__marklet_panel_mount = async function(modPromise, modNs) {{
    await modPromise;
    const fn = modNs && modNs.default;
    if (typeof fn !== "function") {{
      throw new Error("Workspace Panel must export a default function component: `export default function Panel(ctx)`");
    }}
    __rootCleanups = [];
    __rootElement = __runInOwner(__rootCleanups, () => fn(__panelCtx));
    __renderNotifyRequested = true;
  }};

  global.__marklet_panel_consume_snapshot = function(force) {{
    if (!force && !__renderNotifyRequested && __navQueue.length === 0) {{
      return null;
    }}
    __renderNotifyRequested = false;
    const root = __serializeRootTree();
    const nav_commands = __navQueue.splice(0, __navQueue.length);
    return JSON.stringify({{ root, nav_commands }});
  }};

  global.__marklet_panel_invoke = function(handlerId, valueJson) {{
    const cb = __handlers.get(String(handlerId));
    if (typeof cb !== "function") {{
      return JSON.stringify({{ found: false }});
    }}
    let arg;
    try {{
      arg = valueJson !== undefined && valueJson !== "" ? JSON.parse(valueJson) : undefined;
    }} catch (_) {{
      arg = valueJson;
    }}
    const res = cb(arg);
    if (res && typeof res.then === "function") {{
      res.catch((err) => __panelCtx.log("Panel handler async error:", err && err.message ? err.message : String(err)));
    }}
    return JSON.stringify({{ found: true }});
  }};

  global.__marklet_panel_update_workbench = function(wbJson) {{
    try {{
      const wb = JSON.parse(wbJson || "{{}}");
      batch(() => {{
        __wbSection.set(String((wb && wb.active_section) || "overview"));
        __wbWorkflow.set((wb && wb.selected_workflow) || null);
        __wbRun.set((wb && wb.selected_run) || null);
      }});
    }} catch (_) {{}}
  }};

  global.__marklet_panel_notify_run_event = function(evtJson) {{
    try {{
      const evt = JSON.parse(evtJson || "{{}}");
      for (const listener of Array.from(__runListeners)) {{
        try {{
          const r = listener(evt);
          if (r && typeof r.then === "function") {{
            r.catch((e) => __panelCtx.log("Panel onRunEvent async error:", e && e.message ? e.message : String(e)));
          }}
        }} catch (e) {{
          __panelCtx.log("Panel onRunEvent error:", e && e.message ? e.message : String(e));
        }}
      }}
    }} catch (_) {{}}
  }};

  global.__marklet_panel_dispose = function() {{
    for (const tok of Array.from(__intervals)) {{
      try {{ global.clearInterval(tok); }} catch (_) {{}}
    }}
    __intervals.clear();
    try {{ __panelAbortCtrl.abort(); }} catch (_) {{}}
    __runListeners.clear();
    __disposeCleanups(__rootCleanups);
    for (const inst of __componentInstances.values()) __disposeCleanups(inst.cleanups);
    __componentInstances.clear();
    for (const br of __ifBranches.values()) __disposeCleanups(br.cleanups);
    __ifBranches.clear();
    for (const m of __eachRows.values()) {{
      for (const row of m.values()) __disposeCleanups(row.cleanups);
    }}
    __eachRows.clear();
  }};
}})(globalThis);"###
    )
}
