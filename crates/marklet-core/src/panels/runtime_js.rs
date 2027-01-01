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

pub(super) const PANEL_BOOTSTRAP_JS: &str = r###"(function(global) {
  // --- Reactive Runtime ---
  let __currentObserver = null;
  let __currentCleanups = null;
  let __batchDepth = 0;
  const __pendingObservers = new Set();
  let __renderNotifyRequested = false;

  function __markTreeDirty() {
    __renderNotifyRequested = true;
  }

  function __runObserver(obs) {
    if (obs.disposed) return;
    for (const dep of obs.deps) {
      dep.delete(obs);
    }
    obs.deps.clear();
    const cleanups = obs.cleanups;
    obs.cleanups = [];
    for (let i = cleanups.length - 1; i >= 0; i -= 1) {
      try { cleanups[i](); } catch (_) {}
    }
    const prevObs = __currentObserver;
    const prevCleanups = __currentCleanups;
    __currentObserver = obs;
    __currentCleanups = obs.cleanups;
    try {
      obs.fn();
    } finally {
      __currentObserver = prevObs;
      __currentCleanups = prevCleanups;
    }
  }

  function __flushObservers() {
    if (__batchDepth > 0) return;
    let guard = 0;
    while (__pendingObservers.size > 0 && guard < 200) {
      guard += 1;
      const list = Array.from(__pendingObservers);
      __pendingObservers.clear();
      for (const obs of list) {
        __runObserver(obs);
      }
    }
  }

  function __notifySubscribers(subs) {
    if (subs.size === 0) return;
    for (const obs of Array.from(subs)) {
      if (obs.disposed) {
        subs.delete(obs);
        continue;
      }
      if (obs.isRenderObserver) {
        __markTreeDirty();
      } else {
        __pendingObservers.add(obs);
      }
    }
    if (__batchDepth === 0) {
      __flushObservers();
    }
  }

  function signal(initial, options) {
    let value = initial;
    const subs = new Set();
    const customEq = options && typeof options === "object" ? options.equals : undefined;
    const read = () => {
      if (__currentObserver) {
        subs.add(__currentObserver);
        __currentObserver.deps.add(subs);
      }
      return value;
    };
    read.set = (next) => {
      const same = customEq === false
        ? false
        : typeof customEq === "function"
          ? customEq(value, next)
          : Object.is(value, next);
      if (same) return;
      value = next;
      __notifySubscribers(subs);
    };
    read.update = (fn) => {
      read.set(fn(value));
    };
    return read;
  }

  function computed(fn, options) {
    const sig = signal(undefined, options);
    const prevRef = { val: undefined };
    effect(() => {
      const next = fn(prevRef.val);
      prevRef.val = next;
      sig.set(next);
    });
    return () => sig();
  }

  function effect(fn) {
    const obs = {
      fn,
      deps: new Set(),
      cleanups: [],
      disposed: false,
      isRenderObserver: false,
    };
    const parentCleanups = __currentCleanups;
    const dispose = () => {
      if (obs.disposed) return;
      obs.disposed = true;
      __pendingObservers.delete(obs);
      for (const dep of obs.deps) dep.delete(obs);
      obs.deps.clear();
      for (let i = obs.cleanups.length - 1; i >= 0; i -= 1) {
        try { obs.cleanups[i](); } catch (_) {}
      }
      obs.cleanups = [];
      if (parentCleanups) {
        const idx = parentCleanups.indexOf(dispose);
        if (idx >= 0) parentCleanups.splice(idx, 1);
      }
    };
    if (parentCleanups) parentCleanups.push(dispose);
    __runObserver(obs);
    return dispose;
  }

  function batch(fn) {
    __batchDepth += 1;
    try {
      return fn();
    } finally {
      __batchDepth -= 1;
      if (__batchDepth === 0) {
        __flushObservers();
      }
    }
  }

  function untracked(fn) {
    const prev = __currentObserver;
    __currentObserver = null;
    try {
      return fn();
    } finally {
      __currentObserver = prev;
    }
  }

  function cleanup(fn) {
    if (__currentCleanups && typeof fn === "function") {
      __currentCleanups.push(fn);
    }
  }

  function resource(srcOrFetcher, maybeFetcher, options) {
    let sourceFn = null;
    let fetcher = srcOrFetcher;
    let opts = maybeFetcher;
    if (typeof maybeFetcher === "function") {
      sourceFn = typeof srcOrFetcher === "function" ? srcOrFetcher : () => srcOrFetcher;
      fetcher = maybeFetcher;
      opts = options;
    }
    const hasInitial = opts && typeof opts === "object" && "initialValue" in opts;
    const valSig = signal(hasInitial ? opts.initialValue : undefined);
    const loadingSig = signal(false);
    const errorSig = signal(undefined);
    const stateSig = signal("unresolved");
    const refetchTick = signal(0);
    let activeSeq = 0;
    let activeAbort = null;

    const abortActiveLoad = () => {
      if (!activeAbort) return;
      const prev = activeAbort;
      activeAbort = null;
      if (prev.onPanelAbort && typeof __panelAbortCtrl.signal.removeEventListener === "function") {
        __panelAbortCtrl.signal.removeEventListener("abort", prev.onPanelAbort);
      }
      try { prev.ctrl.abort(); } catch (_) {}
    };

    const triggerLoad = (srcVal, refetching) => {
      const seq = ++activeSeq;
      abortActiveLoad();
      const ctrl = new AbortController();
      const onPanelAbort = () => {
        try { ctrl.abort(__panelAbortCtrl.signal.reason); } catch (_) {}
      };
      if (__panelAbortCtrl.signal.aborted) {
        onPanelAbort();
      } else if (typeof __panelAbortCtrl.signal.addEventListener === "function") {
        __panelAbortCtrl.signal.addEventListener("abort", onPanelAbort, { once: true });
      }
      const rec = { ctrl, onPanelAbort };
      activeAbort = rec;
      const settleAbort = () => {
        if (activeAbort === rec) activeAbort = null;
        if (typeof __panelAbortCtrl.signal.removeEventListener === "function") {
          __panelAbortCtrl.signal.removeEventListener("abort", onPanelAbort);
        }
      };

      loadingSig.set(true);
      errorSig.set(undefined);
      stateSig.set(refetching ? "refreshing" : "pending");
      Promise.resolve()
        .then(() =>
          sourceFn
            ? fetcher(srcVal, { signal: ctrl.signal, refetching })
            : fetcher({ signal: ctrl.signal, refetching })
        )
        .then(
          (res) => {
            settleAbort();
            if (seq !== activeSeq) return;
            batch(() => {
              valSig.set(res);
              loadingSig.set(false);
              errorSig.set(undefined);
              stateSig.set("ready");
            });
          },
          (err) => {
            settleAbort();
            if (seq !== activeSeq) return;
            batch(() => {
              loadingSig.set(false);
              errorSig.set(err);
              stateSig.set("errored");
            });
          }
        );
    };

    effect(() => {
      cleanup(() => {
        activeSeq += 1;
        abortActiveLoad();
      });
      refetchTick();
      if (sourceFn) {
        const src = sourceFn();
        if (src === false || src === null || src === undefined) {
          activeSeq += 1;
          abortActiveLoad();
          loadingSig.set(false);
          return;
        }
        untracked(() => triggerLoad(src, stateSig() === "ready"));
      } else {
        untracked(() => triggerLoad(undefined, stateSig() === "ready"));
      }
    });

    const accessor = () => valSig();
    accessor.loading = () => loadingSig();
    accessor.error = () => errorSig();
    accessor.state = () => stateSig();
    accessor.refetch = () => refetchTick.update((n) => n + 1);
    accessor.mutate = (v) => {
      batch(() => {
        valSig.set(v);
        errorSig.set(undefined);
        stateSig.set("ready");
      });
      return v;
    };
    return accessor;
  }

  // --- JSX + Component Engine ---
  const __FRAG = Object.freeze({ __specialTag: "Fragment" });
  const __IF = Object.freeze({ __specialTag: "If" });
  const __EACH = Object.freeze({ __specialTag: "Each" });

  function hostTag(name) {
    return Object.freeze({ __hostTag: name });
  }

  global.__marklet_frag = __FRAG;
  global.If = __IF;
  global.Each = __EACH;

  global.__marklet_merge_props = function(parts) {
    const out = {};
    for (const part of parts) {
      if (!part || typeof part !== "object") continue;
      Object.defineProperties(out, Object.getOwnPropertyDescriptors(part));
    }
    return out;
  };

  global.__marklet_jsx = function(tag, props, childrenGetter) {
    const base = props && typeof props === "object" ? props : {};
    if (typeof childrenGetter === "function" && !Object.prototype.hasOwnProperty.call(base, "children")) {
      Object.defineProperty(base, "children", {
        enumerable: true,
        configurable: true,
        get: childrenGetter,
      });
    }
    return { __jsx: true, tag, props: base };
  };

  const __colors = Object.freeze({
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
  });

  global.__marklet_nsh_mod = Object.freeze({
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
  });

  global.__marklet_ui_mod = Object.freeze({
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
  });

  // --- Panel Intervals & Timers (Owner-scoped + Pause-aware) ---
  const __rawSetTimeout = global.setTimeout;
  const __rawClearTimeout = global.clearTimeout;
  const __intervals = new Set();

  if (typeof __rawSetTimeout === "function") {
    global.setTimeout = function(fn, delay, ...args) {
      if (typeof fn !== "function") {
        return __rawSetTimeout(fn, delay, ...args);
      }
      const owner = __currentCleanups;
      let id = 0;
      let done = false;
      let disposeHook = null;
      id = __rawSetTimeout(() => {
        done = true;
        if (owner && disposeHook) {
          const idx = owner.indexOf(disposeHook);
          if (idx >= 0) owner.splice(idx, 1);
          disposeHook = null;
        }
        fn(...args);
      }, delay);
      if (owner) {
        disposeHook = () => {
          if (done) return;
          done = true;
          __rawClearTimeout(id);
        };
        owner.push(disposeHook);
      }
      return id;
    };
    global.clearTimeout = function(id) {
      __rawClearTimeout(id);
    };
  }

  if (typeof global.setInterval !== "function") {
    global.setInterval = function(fn, delay, ...args) {
      if (typeof fn !== "function") {
        throw new TypeError("setInterval requires a function callback");
      }
      const ms = Math.max(10, Number(delay) || 10);
      const token = { active: true, timerId: 0, owner: __currentCleanups, disposeHook: null };
      __intervals.add(token);
      if (token.owner) {
        token.disposeHook = () => global.clearInterval(token);
        token.owner.push(token.disposeHook);
      }
      const step = () => {
        if (!token.active) return;
        token.timerId = __rawSetTimeout(() => {
          if (!token.active) return;
          try { fn(...args); } finally { step(); }
        }, ms);
      };
      step();
      return token;
    };
    global.clearInterval = function(token) {
      if (token && typeof token === "object") {
        token.active = false;
        __rawClearTimeout(token.timerId);
        __intervals.delete(token);
        if (token.owner && token.disposeHook) {
          const idx = token.owner.indexOf(token.disposeHook);
          if (idx >= 0) token.owner.splice(idx, 1);
          token.disposeHook = null;
        }
      }
    };
  }

  // --- Panel Context Bridges ---
  let __panelName = "panel";
  const __panelAbortCtrl = new AbortController();
  const __wbSection = signal("overview");
  const __wbWorkflow = signal(null);
  const __wbRun = signal(null);
  const __vpDetached = signal(false);
  const __vpWidth = signal(0);
  const __vpHeight = signal(0);
  const __navQueue = [];
  const __runListeners = new Set();

  function __normalizeRunEventFilter(raw) {
    if (!raw || typeof raw !== "object") return null;
    const events = Array.isArray(raw.events)
      ? raw.events.map((s) => String(s || "").trim()).filter(Boolean)
      : [];
    const workflows = Array.isArray(raw.workflows)
      ? raw.workflows.map((s) => String(s || "").trim()).filter(Boolean)
      : [];
    const ignoreEmpty = Boolean(raw.ignoreEmptyPatrol ?? raw.ignore_empty_patrol);
    if (events.length === 0 && workflows.length === 0 && !ignoreEmpty) {
      return null;
    }
    return { events, workflows, ignore_empty_patrol: ignoreEmpty };
  }

  function __syncRunEventFilters() {
    if (typeof global.__marklet_panel_set_run_event_filters !== "function") return;
    const rules = Array.from(__runListeners).map(
      (entry) => entry.filter || { events: [], workflows: [], ignore_empty_patrol: false },
    );
    try {
      global.__marklet_panel_set_run_event_filters(JSON.stringify(rules));
    } catch (_) {}
  }

  function __matchesRunEventFilter(filter, evt) {
    if (!filter) return true;
    const kind = evt && typeof evt.event === "string" ? evt.event : "";
    if (!kind) return false;
    if (filter.events.length > 0 && !filter.events.includes(kind)) {
      return false;
    }
    const data = evt && evt.data && typeof evt.data === "object" ? evt.data : null;
    const run = data && data.run && typeof data.run === "object" ? data.run : null;
    const approval = data && data.approval && typeof data.approval === "object" ? data.approval : null;
    const workflowName = (run && run.workflow_name) || (approval && approval.workflow_name) || "";
    if (filter.workflows.length > 0 && !filter.workflows.includes(workflowName)) {
      return false;
    }
    if (filter.ignore_empty_patrol && kind === "run_finished" && run) {
      const originKind = run.origin && run.origin.kind;
      const totalTokens = run.total_tokens && Number(run.total_tokens.total_tokens);
      if (
        originKind === "schedule" &&
        !run.parent_trace_id &&
        run.status === "completed" &&
        totalTokens === 0
      ) {
        return false;
      }
    }
    return true;
  }

  function unwrapBridge(rawJson) {
    const res = JSON.parse(rawJson);
    if (!res || !res.ok) {
      throw new Error((res && res.error) || "panel bridge call failed");
    }
    return res.data;
  }

  function makeReadOnlyConn(name) {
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
          return unwrapBridge(global.__marklet_conn_call(name, "read", JSON.stringify({ path: String(path ?? ""), sheet: o.sheet ?? null, maxRows: o.maxRows ?? null })));
        },
      });
    }
    if (info.kind === "knowledge") {
      return Object.freeze({
        async search(query, opts) {
          const o = opts && typeof opts === "object" ? opts : {};
          return unwrapBridge(global.__marklet_conn_call(name, "search", JSON.stringify({ query: String(query ?? ""), topK: o.topK ?? null, pathPrefix: o.pathPrefix ?? null })));
        },
      });
    }
    throw new Error("Unsupported connection kind: " + info.kind);
  }

  function normScope(opts) {
    const raw = opts && typeof opts === "object" && opts.scope !== undefined ? String(opts.scope) : "";
    return raw === "panel" ? "tool" : raw;
  }

  const __kv = Object.freeze({
    async get(key, opts) {
      return unwrapBridge(global.__marklet_kv_get(String(key ?? ""), normScope(opts)));
    },
    async set(key, value, opts) {
      if (!opts || typeof opts !== "object" || typeof opts.ttl !== "string" || !opts.ttl.trim()) {
        throw new Error("kv_ttl_required: ctx.kv.set requires { ttl } duration string");
      }
      const serialized = JSON.stringify(value) ?? "null";
      const scope = normScope(opts) || "tool";
      const optsJson = JSON.stringify({
        ttl: opts.ttl,
        scope,
        nx: Boolean(opts.nx),
        memoryOnly: Boolean(opts.memoryOnly),
      });
      return Boolean(unwrapBridge(global.__marklet_kv_set(String(key ?? ""), serialized, optsJson)));
    },
    async delete(key, opts) {
      unwrapBridge(global.__marklet_kv_delete(String(key ?? ""), normScope(opts)));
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

  const __panelCtx = Object.freeze({
    get panelName() {
      return __panelName;
    },
    conn(name) {
      return makeReadOnlyConn(String(name ?? ""));
    },
    kv: __kv,
    widgets: __widgets,
    fetch(input, init) {
      const method = init && typeof init === "object" && init.method
        ? String(init.method).trim().toUpperCase()
        : "GET";
      if (method !== "GET" && method !== "HEAD" && method !== "OPTIONS") {
        return Promise.reject(new Error("panel_read_only_fetch: Workspace Panel fetch only supports GET, HEAD, or OPTIONS"));
      }
      return global.fetch(input, init);
    },
    runs: Object.freeze({
      async list(opts) {
        const o = opts && typeof opts === "object" ? opts : {};
        return unwrapBridge(global.__marklet_panel_list_runs(JSON.stringify(o)));
      },
      async get(traceId) {
        return unwrapBridge(global.__marklet_panel_get_run(String(traceId ?? "")));
      },
    }),
    workflows: Object.freeze({
      async list() {
        return unwrapBridge(global.__marklet_panel_list_workflows());
      },
      async run(workflowName, input, opts) {
        const req = {
          workflowName: String(workflowName ?? ""),
          input: input === undefined ? {} : input,
          conversation: opts && typeof opts === "object" ? opts.conversation : undefined,
        };
        return unwrapBridge(global.__marklet_panel_start_workflow(JSON.stringify(req)));
      },
    }),
    workbench: Object.freeze({
      activeSection: () => __wbSection(),
      selectedWorkflow: () => __wbWorkflow(),
      selectedRun: () => __wbRun(),
      openRun(traceId) {
        const t = String(traceId ?? "").trim();
        if (t) {
          __navQueue.push({ kind: "open_run", trace_id: t });
          __markTreeDirty();
        }
      },
      openWorkflow(workflowName) {
        const w = String(workflowName ?? "").trim();
        if (w) {
          __navQueue.push({ kind: "open_workflow", workflow_name: w });
          __markTreeDirty();
        }
      },
      openUrl(url) {
        const u = String(url ?? "").trim();
        if (/^https?:\/\//i.test(u)) {
          __navQueue.push({ kind: "open_url", url: u });
          __markTreeDirty();
        }
      },
    }),
    viewport: Object.freeze({
      detached: () => __vpDetached(),
      width: () => __vpWidth(),
      height: () => __vpHeight(),
    }),
    onRunEvent(fn, filter) {
      if (typeof fn !== "function") return () => {};
      const entry = { fn, filter: __normalizeRunEventFilter(filter) };
      __runListeners.add(entry);
      __syncRunEventFilters();
      const owner = __currentCleanups;
      const unsub = () => {
        if (__runListeners.delete(entry)) {
          __syncRunEventFilters();
        }
        if (owner) {
          const idx = owner.indexOf(unsub);
          if (idx >= 0) owner.splice(idx, 1);
        }
      };
      if (owner) owner.push(unsub);
      return unsub;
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
    log: (...args) => __panelCtx.log(...args),
    info: (...args) => __panelCtx.log(...args),
    warn: (...args) => __panelCtx.log(...args),
    error: (...args) => __panelCtx.log(...args),
  });

  function applyViewportJson(vpJson) {
    if (!vpJson) return;
    try {
      const vp = JSON.parse(vpJson || "{}");
      if (!vp || typeof vp !== "object") return;
      batch(() => {
        __vpDetached.set(Boolean(vp.detached));
        const w = Number(vp.width ?? 0);
        const h = Number(vp.height ?? 0);
        __vpWidth.set(Number.isFinite(w) && w > 0 ? Math.round(w) : 0);
        __vpHeight.set(Number.isFinite(h) && h > 0 ? Math.round(h) : 0);
      });
    } catch (_) {}
  }

  global.__marklet_init_panel = function(panelName, workbenchJson, viewportJson) {
    __panelName = String(panelName || "panel");
    try {
      const wb = JSON.parse(workbenchJson || "{}");
      batch(() => {
        __wbSection.set(String((wb && wb.active_section) || "overview"));
        __wbWorkflow.set((wb && wb.selected_workflow) || null);
        __wbRun.set((wb && wb.selected_run) || null);
      });
    } catch (_) {}
    applyViewportJson(viewportJson);
  };

  // --- Scope Ownership & Serialization ---
  const MAX_UI_NODES = 4000;
  let __nodeBudget = 0;
  let __nextCbId = 1;
  let __handlers = new Map();
  const __componentInstances = new Map(); // path -> { fn, cleanups, tree }
  const __ifBranches = new Map(); // path -> { activeBranch, cleanups, tree }
  const __eachRows = new Map(); // path -> Map<rowKey, { itemSig, idxSig, cleanups, tree }>
  let __activeVisited = null;
  let __rootCleanups = [];
  let __rootElement = null;

  function __disposeCleanups(list) {
    if (!list) return;
    for (let i = list.length - 1; i >= 0; i -= 1) {
      try { list[i](); } catch (_) {}
    }
    list.length = 0;
  }

  function __keyMatchesPrefix(key, prefix) {
    if (key === prefix) return true;
    if (!key.startsWith(prefix)) return false;
    const ch = key.charCodeAt(prefix.length);
    return ch === 58 || ch === 91 || ch === 46; // ':', '[', '.'
  }

  function __disposeSubtree(prefix) {
    if (!prefix) return;
    for (const [k, inst] of Array.from(__componentInstances.entries())) {
      if (__keyMatchesPrefix(k, prefix)) {
        __componentInstances.delete(k);
        __disposeCleanups(inst.cleanups);
      }
    }
    for (const [k, br] of Array.from(__ifBranches.entries())) {
      if (__keyMatchesPrefix(k, prefix)) {
        __ifBranches.delete(k);
        __disposeCleanups(br.cleanups);
      }
    }
    for (const [k, rowMap] of Array.from(__eachRows.entries())) {
      if (__keyMatchesPrefix(k, prefix)) {
        __eachRows.delete(k);
        for (const row of rowMap.values()) {
          __disposeCleanups(row.cleanups);
        }
      }
    }
  }

  function __pruneUnvisited(visited) {
    if (!visited) return;
    for (const [k, inst] of Array.from(__componentInstances.entries())) {
      if (!visited.comp.has(k)) {
        __componentInstances.delete(k);
        __disposeCleanups(inst.cleanups);
      }
    }
    for (const [k, br] of Array.from(__ifBranches.entries())) {
      if (!visited.br.has(k)) {
        __ifBranches.delete(k);
        __disposeCleanups(br.cleanups);
      }
    }
    for (const [k, rowMap] of Array.from(__eachRows.entries())) {
      if (!visited.each.has(k)) {
        __eachRows.delete(k);
        for (const row of rowMap.values()) {
          __disposeCleanups(row.cleanups);
        }
      }
    }
  }

  function __runInOwner(cleanups, fn) {
    const prevObs = __currentObserver;
    const prevCleanups = __currentCleanups;
    __currentObserver = null;
    __currentCleanups = cleanups;
    try {
      return fn();
    } finally {
      __currentObserver = prevObs;
      __currentCleanups = prevCleanups;
    }
  }

  function __allocCbId(cbPrefix) {
    if (!cbPrefix) return "cb_" + (__nextCbId++);
    if (!__handlers.has(cbPrefix)) return cbPrefix;
    let n = 2;
    while (__handlers.has(cbPrefix + "~" + n)) n += 1;
    return cbPrefix + "~" + n;
  }

  function __sanitizeJsonValue(val, depth, cbPrefix) {
    if (depth > 8) return null;
    if (val === null || val === undefined) return null;
    const t = typeof val;
    if (t === "string" || t === "boolean") return val;
    if (t === "number") return Number.isFinite(val) ? val : null;
    if (t === "function") {
      const cbId = __allocCbId(cbPrefix);
      __handlers.set(cbId, val);
      return { __cb: cbId };
    }
    if (Array.isArray(val)) {
      const out = [];
      for (let i = 0; i < val.length; i += 1) {
        out.push(__sanitizeJsonValue(val[i], depth + 1, cbPrefix ? `${cbPrefix}[${i}]` : ""));
      }
      return out;
    }
    if (t === "object") {
      const obj = {};
      for (const k of Object.keys(val)) {
        const v = val[k];
        if (v !== undefined) {
          obj[k] = __sanitizeJsonValue(v, depth + 1, cbPrefix ? `${cbPrefix}.${k}` : "");
        }
      }
      return obj;
    }
    return String(val);
  }

  function __serializeProps(rawProps, cbBase) {
    const out = {};
    if (!rawProps || typeof rawProps !== "object") return out;
    for (const k of Object.keys(rawProps)) {
      if (k === "children" || k === "key") continue;
      const v = rawProps[k];
      if (v !== undefined) {
        out[k] = __sanitizeJsonValue(v, 0, cbBase ? `${cbBase}:${k}` : "");
      }
    }
    return out;
  }

  function __materialize(val, path, out) {
    if (__nodeBudget >= MAX_UI_NODES) return;
    if (val === null || val === undefined || typeof val === "boolean") return;
    if (Array.isArray(val)) {
      for (let i = 0; i < val.length; i += 1) {
        __materialize(val[i], `${path}.${i}`, out);
      }
      return;
    }
    if (typeof val === "string" || typeof val === "number") {
      __nodeBudget += 1;
      out.push({
        key: `${path}#txt`,
        kind: "#text",
        props: {},
        children: [],
        text: String(val),
      });
      return;
    }
    if (typeof val === "function") {
      __materialize(val(), path, out);
      return;
    }
    if (typeof val !== "object" || !val.__jsx) return;

    const tag = val.tag;
    const props = val.props || {};

    if (tag === __FRAG) {
      __materialize(props.children, `${path}:frag`, out);
      return;
    }

    if (tag === __IF) {
      if (__activeVisited) __activeVisited.br.add(path);
      const cond = props.when;
      const branch = cond ? "t" : "f";
      let rec = __ifBranches.get(path);
      if (!rec || rec.activeBranch !== branch) {
        if (rec) {
          __disposeCleanups(rec.cleanups);
          __disposeSubtree(`${path}:${rec.activeBranch}`);
        }
        rec = { activeBranch: branch, cleanups: [], tree: undefined };
        __ifBranches.set(path, rec);
        rec.tree = __runInOwner(rec.cleanups, () => {
          if (cond) {
            const childVal = props.children;
            return typeof childVal === "function" ? childVal(() => props.when) : childVal;
          }
          return "else" in props ? props.else : null;
        });
      }
      __materialize(rec.tree, `${path}:${branch}`, out);
      return;
    }

    if (tag === __EACH) {
      if (__activeVisited) __activeVisited.each.add(path);
      const list = Array.isArray(props.of) ? props.of : [];
      const keyFn = typeof props.key === "function" ? props.key : ((_, i) => i);
      const renderFn = typeof props.children === "function" ? props.children : null;
      if (!renderFn) {
        const prevCache = __eachRows.get(path);
        if (prevCache) {
          __eachRows.delete(path);
          for (const [k, row] of prevCache.entries()) {
            __disposeCleanups(row.cleanups);
            __disposeSubtree(`${path}[${k}]`);
          }
        }
        return;
      }
      let cache = __eachRows.get(path);
      if (!cache) {
        cache = new Map();
        __eachRows.set(path, cache);
      }
      const nextKeys = new Set();
      for (let i = 0; i < list.length; i += 1) {
        const item = list[i];
        const rk = String(keyFn(item, i));
        nextKeys.add(rk);
        let row = cache.get(rk);
        if (!row) {
          const itemSig = signal(item);
          const idxSig = signal(i);
          const cleanups = [];
          const tree = __runInOwner(cleanups, () => renderFn(itemSig, idxSig));
          row = { itemSig, idxSig, cleanups, tree };
          cache.set(rk, row);
        } else {
          batch(() => {
            row.itemSig.set(item);
            row.idxSig.set(i);
          });
        }
        __materialize(row.tree, `${path}[${rk}]`, out);
      }
      for (const [k, row] of Array.from(cache.entries())) {
        if (!nextKeys.has(k)) {
          cache.delete(k);
          __disposeCleanups(row.cleanups);
          __disposeSubtree(`${path}[${k}]`);
        }
      }
      return;
    }

    if (typeof tag === "function") {
      const compPath = `${path}:${tag.name || "C"}`;
      if (__activeVisited) __activeVisited.comp.add(compPath);
      let inst = __componentInstances.get(compPath);
      if (!inst || inst.fn !== tag) {
        if (inst) {
          __disposeCleanups(inst.cleanups);
          __disposeSubtree(compPath);
        }
        const cleanups = [];
        const tree = __runInOwner(cleanups, () => tag(props));
        inst = { fn: tag, cleanups, tree };
        __componentInstances.set(compPath, inst);
      }
      __materialize(inst.tree, compPath, out);
      return;
    }

    if (tag && typeof tag === "object" && tag.__hostTag) {
      __nodeBudget += 1;
      const explicitKey = Object.prototype.hasOwnProperty.call(props, "key") && props.key !== undefined
        ? String(props.key)
        : path;
      const serProps = __serializeProps(props, `cb:${explicitKey}:${tag.__hostTag}`);
      const children = [];
      if (Object.prototype.hasOwnProperty.call(props, "children")) {
        __materialize(props.children, path, children);
      }
      out.push({
        key: explicitKey,
        kind: tag.__hostTag,
        props: serProps,
        children,
        text: null,
      });
    }
  }

  const __renderObserver = {
    fn: () => {},
    deps: new Set(),
    cleanups: [],
    disposed: false,
    isRenderObserver: true,
  };

  function __serializeRootTree() {
    for (const dep of __renderObserver.deps) dep.delete(__renderObserver);
    __renderObserver.deps.clear();
    __nodeBudget = 0;
    __nextCbId = 1;
    __handlers = new Map();
    const visited = { comp: new Set(), br: new Set(), each: new Set() };
    const prevObs = __currentObserver;
    const prevVisited = __activeVisited;
    __currentObserver = __renderObserver;
    __activeVisited = visited;
    const nodes = [];
    try {
      __materialize(__rootElement, "r", nodes);
    } finally {
      __currentObserver = prevObs;
      __activeVisited = prevVisited;
    }
    if (__nodeBudget < MAX_UI_NODES) {
      __pruneUnvisited(visited);
    }
    if (nodes.length === 1) return nodes[0];
    return {
      key: "root-stack",
      kind: "View",
      props: { style: { gap: 10 } },
      children: nodes,
      text: null,
    };
  }

  global.__marklet_panel_mount = async function(modPromise, modNs) {
    await modPromise;
    const fn = modNs && modNs.default;
    if (typeof fn !== "function") {
      throw new Error("Workspace Panel must export a default function component: `export default function Panel(ctx)`");
    }
    __rootCleanups = [];
    __rootElement = __runInOwner(__rootCleanups, () => fn(__panelCtx));
    __renderNotifyRequested = true;
  };

  global.__marklet_panel_consume_snapshot = function(force) {
    if (!force && !__renderNotifyRequested && __navQueue.length === 0) {
      return null;
    }
    let root;
    for (let pass = 0; pass < 4; pass += 1) {
      __renderNotifyRequested = false;
      root = __serializeRootTree();
      if (!__renderNotifyRequested) break;
    }
    const nav_commands = __navQueue.splice(0, __navQueue.length);
    return JSON.stringify({ root, nav_commands });
  };

  global.__marklet_panel_invoke = function(handlerId, valueJson) {
    const cb = __handlers.get(String(handlerId));
    if (typeof cb !== "function") {
      return JSON.stringify({ found: false });
    }
    let arg;
    try {
      arg = valueJson !== undefined && valueJson !== "" ? JSON.parse(valueJson) : undefined;
    } catch (_) {
      arg = valueJson;
    }
    const res = cb(arg);
    if (res && typeof res.then === "function") {
      res.catch((err) => __panelCtx.log("Panel handler async error:", err && err.message ? err.message : String(err)));
    }
    return JSON.stringify({ found: true });
  };

  global.__marklet_panel_update_workbench = function(wbJson) {
    try {
      const wb = JSON.parse(wbJson || "{}");
      batch(() => {
        __wbSection.set(String((wb && wb.active_section) || "overview"));
        __wbWorkflow.set((wb && wb.selected_workflow) || null);
        __wbRun.set((wb && wb.selected_run) || null);
      });
    } catch (_) {}
  };

  global.__marklet_panel_update_viewport = function(vpJson) {
    applyViewportJson(vpJson);
  };

  global.__marklet_panel_notify_run_event = function(evtJson) {
    let startedAsync = false;
    try {
      const evt = JSON.parse(evtJson || "{}");
      for (const entry of Array.from(__runListeners)) {
        if (!__matchesRunEventFilter(entry.filter, evt)) continue;
        try {
          const r = entry.fn(evt);
          if (r && typeof r.then === "function") {
            startedAsync = true;
            r.catch((e) => __panelCtx.log("Panel onRunEvent async error:", e && e.message ? e.message : String(e)));
          }
        } catch (e) {
          __panelCtx.log("Panel onRunEvent error:", e && e.message ? e.message : String(e));
        }
      }
    } catch (_) {}
    return Boolean(startedAsync || __renderNotifyRequested || __navQueue.length > 0);
  };

  global.__marklet_panel_dispose = function() {
    for (const tok of Array.from(__intervals)) {
      try { global.clearInterval(tok); } catch (_) {}
    }
    __intervals.clear();
    try { __panelAbortCtrl.abort(); } catch (_) {}
    __runListeners.clear();
    __syncRunEventFilters();
    __disposeCleanups(__rootCleanups);
    for (const inst of __componentInstances.values()) __disposeCleanups(inst.cleanups);
    __componentInstances.clear();
    for (const br of __ifBranches.values()) __disposeCleanups(br.cleanups);
    __ifBranches.clear();
    for (const m of __eachRows.values()) {
      for (const row of m.values()) __disposeCleanups(row.cleanups);
    }
    __eachRows.clear();
  };
})(globalThis);"###;
