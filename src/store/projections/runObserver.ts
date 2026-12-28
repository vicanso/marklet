import { type Accessor, type Signal, computed, effect, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import type { EditableWorkflowDoc } from "../../lib/serializer/schemaAndVars";
import { isTerminalRunStatus } from "../../lib/statusFormat";
import { parsedToEditableDoc } from "../../lib/workflowSerializer";
import { normalizeStepType } from "../../components/StepTimeline";
import type { DaemonPort } from "../ports/daemonRoutes";
import { RefCountedScopeRegistry, trackScopedKey } from "../internal/refCountedRegistry";
import type {
  Actor,
  ApprovalRequestRecord,
  ConversationTurnView,
  FeedbackRating,
  FeedbackRecord,
  HumanInputRequestRecord,
  ParsedWorkflow,
  RunDetail,
  RunOrigin,
  RunRecord,
  StepDefinition,
  WorkflowDetail,
  WorkflowSummary,
} from "../protocolTypes";
import type { EffectiveRunMetrics, RunRecoveryFailureInfo } from "../uiTypes";

export type { EffectiveRunMetrics, RunRecoveryFailureInfo };

/** Aggregate latency and detailed token breakdown from completed steps and child runs. */
export function computeEffectiveRunMetrics(detail: RunDetail): EffectiveRunMetrics {
  let latencyMs = detail.run.latency_ms;
  if (latencyMs <= 0) {
    const stepSum = detail.steps.reduce((acc, s) => acc + (s.latency_ms ?? 0), 0);
    if (stepSum > 0) {
      latencyMs = stepSum;
    } else if (
      detail.run.status === "queued" ||
      detail.run.status === "running" ||
      detail.run.status === "waiting_approval" ||
      detail.run.status === "waiting_input"
    ) {
      const started = Date.parse(detail.run.started_at);
      if (Number.isFinite(started)) {
        latencyMs = Math.max(0, Date.now() - started);
      }
    }
  }

  const runTok = detail.run.total_tokens;
  let totalTokens = 0;
  let promptTokens = 0;
  let completionTokens = 0;
  let cachedPromptTokens = 0;
  let reasoningTokens = 0;
  let estimated = Boolean(runTok.estimated);

  if (runTok.total_tokens > 0 || runTok.prompt_tokens > 0 || runTok.completion_tokens > 0) {
    totalTokens = runTok.total_tokens;
    promptTokens = runTok.prompt_tokens;
    completionTokens = runTok.completion_tokens;
    cachedPromptTokens = runTok.cached_prompt_tokens ?? 0;
    reasoningTokens = runTok.reasoning_tokens ?? 0;
  } else {
    for (const step of detail.steps) {
      const u = step.token_usage;
      if (!u) continue;
      totalTokens += u.total_tokens ?? 0;
      promptTokens += u.prompt_tokens ?? 0;
      completionTokens += u.completion_tokens ?? 0;
      cachedPromptTokens += u.cached_prompt_tokens ?? 0;
      reasoningTokens += u.reasoning_tokens ?? 0;
      if (u.estimated) estimated = true;
    }
  }

  for (const child of detail.child_runs ?? []) {
    // `workflow_tool:` children are already summed into their parent run at runtime.
    if (String(child.source ?? "").trim().toLowerCase().startsWith("workflow_tool:")) {
      continue;
    }
    const cu = child.total_tokens;
    if (!cu) continue;
    totalTokens += cu.total_tokens ?? 0;
    promptTokens += cu.prompt_tokens ?? 0;
    completionTokens += cu.completion_tokens ?? 0;
    cachedPromptTokens += cu.cached_prompt_tokens ?? 0;
    reasoningTokens += cu.reasoning_tokens ?? 0;
    if (cu.estimated) estimated = true;
  }

  return {
    latencyMs,
    totalTokens,
    promptTokens,
    completionTokens,
    cachedPromptTokens,
    reasoningTokens,
    estimated,
  };
}

/** Parse ADR-0015 Run Recovery failure prefixes into structured UI explanations. */
export function parseRunRecoveryFailure(error?: string | null): RunRecoveryFailureInfo | null {
  const trimmed = error?.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("replay_diverged:")) {
    const rest = trimmed.slice("replay_diverged:".length).trim();
    const match = /^Workflow diverged at\s+([^\s(:]+)/.exec(rest);
    return { kind: "replay_diverged", stepId: match?.[1] || "unknown" };
  }
  if (trimmed.startsWith("interrupted_side_effect_unknown:")) {
    const rest = trimmed.slice("interrupted_side_effect_unknown:".length).trim();
    const idx = rest.indexOf(" was running");
    let rawTool = idx > 0 ? rest.slice(0, idx).trim() : rest.split(/\s+/)[0] || "tool";
    if (rawTool.startsWith("tool=")) {
      rawTool = rawTool.slice("tool=".length);
    }
    const toolName = rawTool.replace(/^`+|`+$/g, "").trim() || "tool";
    return { kind: "interrupted_side_effect_unknown", toolName };
  }
  return null;
}

function inferStepDefinitionFromTrace(
  rec: RunDetail["steps"][number],
  detail: RunDetail,
  nextStepId: string | null,
): StepDefinition {
  const type = normalizeStepType(rec.step_type);
  let workflow: string | null = null;
  if (type === "workflow") {
    const fromBranch = rec.branch_decision?.target_step_id?.trim();
    const fromSummary = /workflow\s+`([^`]+)`/.exec(rec.input_summary)?.[1]?.trim();
    const fromChild = (detail.child_runs ?? []).find((c) =>
      rec.tool_calls.some((tc) => tc.child_trace_id === c.trace_id),
    )?.workflow_name;
    workflow = fromBranch || fromSummary || fromChild || null;
  }

  let cases: Record<string, string> | undefined;
  let on: string | null = null;
  if (type === "branch" && rec.branch_decision) {
    on = rec.branch_decision.on_value || null;
    if (rec.branch_decision.matched_case && rec.branch_decision.target_step_id) {
      cases = { [rec.branch_decision.matched_case]: rec.branch_decision.target_step_id };
    }
  }

  return {
    id: rec.step_id,
    type,
    workflow,
    on,
    cases,
    next: type === "branch" || type === "end" ? null : nextStepId,
    terminal: type === "end" || (!nextStepId && detail.run.status === "completed"),
  };
}

/** Synthesize a read-only `EditableWorkflowDoc` from recorded steps when the workflow definition isn't loaded. */
export function buildFallbackWorkflowDoc(
  detail: RunDetail,
  workflows: readonly WorkflowSummary[] = [],
): EditableWorkflowDoc {
  const sorted = [...detail.steps].sort((a, b) => a.step_index - b.step_index);
  const uniqueOrder: RunDetail["steps"][number][] = [];
  const seen = new Set<string>();
  for (const s of sorted) {
    if (!seen.has(s.step_id)) {
      seen.add(s.step_id);
      uniqueOrder.push(s);
    } else {
      const idx = uniqueOrder.findIndex((item) => item.step_id === s.step_id);
      if (idx >= 0) uniqueOrder[idx] = s;
    }
  }

  const singlePromptOnly =
    uniqueOrder.length === 1 &&
    uniqueOrder[0].step_id === "main" &&
    normalizeStepType(uniqueOrder[0].step_type) === "llm";

  const steps: StepDefinition[] = uniqueOrder.map((rec, i) =>
    inferStepDefinitionFromTrace(
      rec,
      detail,
      i + 1 < uniqueOrder.length ? uniqueOrder[i + 1].step_id : null,
    ),
  );

  return {
    name: detail.run.workflow_name,
    description: "",
    model: workflows.find((w) => w.name === detail.run.workflow_name)?.model ?? "",
    is_single_prompt: singlePromptOnly,
    max_tool_steps: 8,
    max_workflow_steps: 24,
    schedule: null,
    token_budget: null,
    input_schema: null,
    output_schema: null,
    steps,
    prompts: singlePromptOnly ? { main: "" } : {},
  };
}

function mergeRunStepsIntoWorkflowDoc(
  baseDoc: EditableWorkflowDoc,
  detail: RunDetail,
): EditableWorkflowDoc {
  const sorted = [...detail.steps].sort((a, b) => a.step_index - b.step_index);
  if (sorted.length === 0) return baseDoc;

  if (baseDoc.is_single_prompt && sorted.every((s) => s.step_id === "main")) {
    return baseDoc;
  }

  const existingIds = new Set(baseDoc.steps.map((s) => s.id));
  const missing: StepDefinition[] = [];
  const seenMissing = new Set<string>();

  for (let i = 0; i < sorted.length; i += 1) {
    const rec = sorted[i];
    if (existingIds.has(rec.step_id) || seenMissing.has(rec.step_id)) continue;
    seenMissing.add(rec.step_id);
    const nextRec = sorted[i + 1];
    missing.push(inferStepDefinitionFromTrace(rec, detail, nextRec?.step_id ?? null));
  }

  if (missing.length === 0 && !baseDoc.is_single_prompt) {
    return baseDoc;
  }

  return {
    ...baseDoc,
    is_single_prompt: false,
    steps: [...baseDoc.steps, ...missing],
  };
}

export interface RunObserveOptions {
  hydrateFlowDoc?: boolean | Accessor<boolean>;
}

export interface RunObserver {
  readonly traceId: Accessor<string | null>;
  readonly detail: Accessor<RunDetail | null>;
  readonly loading: Accessor<boolean>;
  readonly streamingText: Accessor<string>;
  readonly isActive: Accessor<boolean>;
  readonly effectiveOutput: Accessor<string>;
  readonly showOutputAboveSteps: Accessor<boolean>;
  readonly pendingApprovals: Accessor<ApprovalRequestRecord[]>;
  readonly resolvedApprovals: Accessor<ApprovalRequestRecord[]>;
  readonly pendingHumanInputs: Accessor<HumanInputRequestRecord[]>;
  readonly recoveryFailure: Accessor<RunRecoveryFailureInfo | null>;
  readonly effectiveMetrics: Accessor<EffectiveRunMetrics | null>;
  readonly flowDoc: Accessor<EditableWorkflowDoc | null>;
  readonly priorTurns: Accessor<ConversationTurnView[]>;
  readonly feedback: Accessor<FeedbackRecord[]>;
  cancel(): Promise<void>;
  rerun(): Promise<RunRecord>;
  submitFeedback(rating: FeedbackRating, correction?: string): Promise<FeedbackRecord>;
  loadChildDetail(childTraceId: string): Promise<RunDetail>;
  refresh(): Promise<void>;
  dispose(): void;
}

interface InternalRunWatchEntry {
  readonly traceId: string;
  readonly detail: Signal<RunDetail | null>;
  readonly loading: Signal<boolean>;
  readonly priorTurns: Signal<ConversationTurnView[]>;
  hydrateFlowDoc: boolean;
  lastTurnsKey: string;
  lastFeedbackFetchedKey: string;
  refresh(): Promise<void>;
  ensureFlowDoc(): void;
}

export interface RunObserverRegistryDeps {
  daemon: DaemonPort;
  getCachedDetail: (traceId: string) => RunDetail | null;
  onDetailLoaded: (detail: RunDetail) => void;
  getStreamingText: (traceId: string) => string;
  getLiveRun: (traceId: string) => RunRecord | undefined;
  getPendingApprovals: () => readonly ApprovalRequestRecord[];
  getPendingHumanInputs: () => readonly HumanInputRequestRecord[];
  getActiveWorkflowDetail: () => WorkflowDetail | null;
  getWorkflows: () => readonly WorkflowSummary[];
  getConversationRevision: () => number;
  getFeedbackForRun: (traceId: string) => FeedbackRecord[];
  refreshRunFeedback: (workspaceId: string, traceId: string) => Promise<FeedbackRecord[]>;
  submitRunFeedback: (
    runId: string,
    opts: {
      rating: FeedbackRating;
      correction?: string;
      actor?: Actor;
      source?: string;
      workspaceId?: string;
    },
  ) => Promise<FeedbackRecord>;
  cancelRun: (traceId: string) => Promise<void>;
  startRun: (opts: {
    workspaceId?: string;
    workflowName: string;
    input: Record<string, unknown>;
    origin?: RunOrigin;
    switchToSessions?: boolean;
  }) => Promise<RunRecord>;
}

/**
 * Instance-scoped registry for `RunObserver` handles. Shares one backend fetch/watch state
 * across simultaneous observers of the same `traceId` and reclaims inactive entries after grace TTL.
 */
export class RunObserverRegistry {
  private registry = new RefCountedScopeRegistry<InternalRunWatchEntry>(2000);
  private workflowCache = signal<Record<string, WorkflowDetail | "missing">>({});
  private workflowInFlight = new Set<string>();
  private childDetails = new Map<string, RunDetail>();
  private parsedConvertCache = new WeakMap<
    ParsedWorkflow,
    { raw?: string; doc: EditableWorkflowDoc }
  >();

  constructor(private readonly deps: RunObserverRegistryDeps) {}

  private convertParsedCached(parsed: ParsedWorkflow, rawMarkdown?: string): EditableWorkflowDoc {
    const cached = this.parsedConvertCache.get(parsed);
    if (cached && cached.raw === rawMarkdown) return cached.doc;
    const doc = parsedToEditableDoc(parsed, rawMarkdown);
    this.parsedConvertCache.set(parsed, { raw: rawMarkdown, doc });
    return doc;
  }

  private scheduleWorkflowDocLoad(wsId: string, wfName: string): void {
    if (!wsId || !wfName || wfName.startsWith("job:")) return;
    const key = `${wsId}:${wfName}`;
    if (untracked(this.workflowCache)[key] !== undefined || this.workflowInFlight.has(key)) {
      return;
    }
    this.workflowInFlight.add(key);
    void this.deps.daemon
      .call("workflows.get", { workspaceId: wsId, name: wfName })
      .then((res) => {
        this.workflowCache.update((prev) => ({ ...prev, [key]: res.workflow }));
      })
      .catch(() => {
        this.workflowCache.update((prev) => ({ ...prev, [key]: "missing" }));
      })
      .finally(() => {
        this.workflowInFlight.delete(key);
      });
  }

  private createEntry(traceId: string, hydrateFlowDoc: boolean): InternalRunWatchEntry {
    const seed = untracked(() => this.deps.getCachedDetail(traceId));
    const detailSig = signal<RunDetail | null>(seed);
    const loadingSig = signal<boolean>(!seed);
    const priorTurnsSig = signal<ConversationTurnView[]>([]);
    let active = true;
    let convSeq = 0;

    const entry: InternalRunWatchEntry = {
      traceId,
      detail: detailSig,
      loading: loadingSig,
      priorTurns: priorTurnsSig,
      hydrateFlowDoc,
      lastTurnsKey: "",
      lastFeedbackFetchedKey: "",
      async refresh() {
        if (!untracked(detailSig)) loadingSig.set(true);
        try {
          const res = await depsRef.daemon.call("runs.get", { traceId });
          if (!active) return;
          detailSig.set(res.detail);
          depsRef.onDetailLoaded(res.detail);
        } catch {
          if (!active) return;
          if (!untracked(detailSig)) detailSig.set(null);
        } finally {
          if (active) loadingSig.set(false);
        }
      },
      ensureFlowDoc: () => {
        const det = untracked(detailSig);
        if (!det || !entry.hydrateFlowDoc) return;
        const activeDetail = untracked(this.deps.getActiveWorkflowDetail);
        if (activeDetail?.name === det.run.workflow_name && activeDetail.parsed) return;
        this.scheduleWorkflowDocLoad(det.run.workspace_id, det.run.workflow_name);
      },
    };
    const depsRef = this.deps;

    if (!seed) {
      void entry.refresh();
    } else if (hydrateFlowDoc) {
      entry.ensureFlowDoc();
    }

    // Reactive conversation turns & terminal feedback loader bound to this entry lifetime.
    // Note: entry lives inside registry until ref count drops to 0 + grace TTL.
    const loadConversationAndFeedback = (det: RunDetail | null, _convRev: number) => {
      if (!det || !active) return;
      const run = det.run;
      if (run.conversation_key) {
        const convWf = run.conversation_owner || run.workflow_name;
        const nextKey = `${run.workspace_id}:${convWf}:${run.conversation_key}:${_convRev}`;
        if (entry.lastTurnsKey !== nextKey) {
          entry.lastTurnsKey = nextKey;
          const seq = ++convSeq;
          void depsRef.daemon
            .call("conversations.get", {
              workspaceId: run.workspace_id,
              workflowName: convWf,
              key: run.conversation_key,
            })
            .then((res) => {
              if (!active || seq !== convSeq) return;
              const turns = Array.isArray(res.turns) ? res.turns : [];
              const filtered = turns.filter((t) => t.run_id !== run.trace_id);
              priorTurnsSig.set(filtered);
            })
            .catch(() => {
              if (!active || seq !== convSeq) return;
              priorTurnsSig.set([]);
            });
        }
      } else {
        priorTurnsSig.set([]);
      }

      if (isTerminalRunStatus(run.status) && run.origin?.kind !== "eval") {
        const fbKey = `${run.workspace_id}:${run.trace_id}:${run.status}`;
        if (entry.lastFeedbackFetchedKey !== fbKey) {
          entry.lastFeedbackFetchedKey = fbKey;
          void depsRef.refreshRunFeedback(run.workspace_id, run.trace_id);
        }
      }
    };

    return entry;
  }

  /** Called by `runStore` when `runs.get` resolves or SSE updates a watched trace. */
  notifyDetailUpdated(detail: RunDetail): void {
    this.childDetails.set(detail.run.trace_id, detail);
    const entry = this.registry.peek(detail.run.trace_id);
    if (entry) {
      entry.detail.set(detail);
      entry.loading.set(false);
    }
  }

  notifyTraceNeedsRefresh(traceId: string): void {
    const entry = this.registry.peek(traceId);
    if (entry) {
      void entry.refresh();
    }
  }

  hasActiveObserver(traceId: string): boolean {
    return this.registry.activeRefCount(traceId) > 0;
  }

  observe(
    traceIdAccessor: Accessor<string | null>,
    opts?: RunObserveOptions,
  ): RunObserver {
    const activeEntry = signal<InternalRunWatchEntry | null>(null);
    const activeTraceId = computed(() => {
      const raw = traceIdAccessor();
      return raw && raw.trim() ? raw.trim() : null;
    });

    const shouldHydrateFlowDoc = (): boolean => {
      if (typeof opts?.hydrateFlowDoc === "function") return opts.hydrateFlowDoc();
      return opts?.hydrateFlowDoc ?? true;
    };

    const disposeScope = trackScopedKey(
      activeTraceId,
      (tid) => {
        const hydrate = shouldHydrateFlowDoc();
        const acquired = this.registry.acquire(tid, () => {
          const created = this.createEntry(tid, hydrate);
          return { value: created, dispose: () => {} };
        });
        if (hydrate && !acquired.value.hydrateFlowDoc) {
          acquired.value.hydrateFlowDoc = true;
          acquired.value.ensureFlowDoc();
        }
        return acquired;
      },
      (val) => {
        activeEntry.set(val);
      },
    );

    // Trigger conversation & feedback & flowDoc sync reactively under this observer owner.
    effect(() => {
      const entry = activeEntry();
      const det = entry?.detail() ?? null;
      const convRev = this.deps.getConversationRevision();
      const hydrate = shouldHydrateFlowDoc();
      if (!entry || !det) return;

      if (hydrate) {
        entry.hydrateFlowDoc = true;
        entry.ensureFlowDoc();
      }

      const run = det.run;
      if (run.conversation_key) {
        const convWf = run.conversation_owner || run.workflow_name;
        const nextKey = `${run.workspace_id}:${convWf}:${run.conversation_key}:${convRev}`;
        if (entry.lastTurnsKey !== nextKey) {
          entry.lastTurnsKey = nextKey;
          void this.deps.daemon
            .call("conversations.get", {
              workspaceId: run.workspace_id,
              workflowName: convWf,
              key: run.conversation_key,
            })
            .then((res) => {
              if (activeEntry() !== entry) return;
              const turns = Array.isArray(res.turns) ? res.turns : [];
              entry.priorTurns.set(turns.filter((t) => t.run_id !== run.trace_id));
            })
            .catch(() => {
              if (activeEntry() === entry) entry.priorTurns.set([]);
            });
        }
      } else if (untracked(entry.priorTurns).length > 0) {
        entry.priorTurns.set([]);
      }

      if (isTerminalRunStatus(run.status) && run.origin?.kind !== "eval") {
        const fbKey = `${run.workspace_id}:${run.trace_id}:${run.status}`;
        if (entry.lastFeedbackFetchedKey !== fbKey) {
          entry.lastFeedbackFetchedKey = fbKey;
          void this.deps.refreshRunFeedback(run.workspace_id, run.trace_id);
        }
      }
    });

    const rawDetail = computed<RunDetail | null>(() => {
      const entry = activeEntry();
      if (!entry) return null;
      const d = entry.detail();
      if (!d) return null;
      const live = this.deps.getLiveRun(d.run.trace_id);
      if (live && live !== d.run) {
        return { ...d, run: { ...d.run, ...live } };
      }
      return d;
    });

    const pendingApprovals = computed<ApprovalRequestRecord[]>(() => {
      const d = rawDetail();
      if (!d) return [];
      const byId = new Map<string, ApprovalRequestRecord>();
      for (const a of d.approvals) {
        if (a.status === "pending") {
          byId.set(
            a.approval_id,
            a.definition_changed !== undefined
              ? a
              : { ...a, definition_changed: Boolean(d.definition_changed) },
          );
        }
      }
      for (const a of this.deps.getPendingApprovals()) {
        if (a.trace_id === d.run.trace_id && !byId.has(a.approval_id)) {
          byId.set(
            a.approval_id,
            a.definition_changed !== undefined
              ? a
              : { ...a, definition_changed: Boolean(d.definition_changed) },
          );
        }
      }
      return Array.from(byId.values());
    });

    const resolvedApprovals = computed<ApprovalRequestRecord[]>(() => {
      const d = rawDetail();
      return d ? d.approvals.filter((a) => a.status !== "pending") : [];
    });

    const pendingHumanInputs = computed<HumanInputRequestRecord[]>(() => {
      const d = rawDetail();
      if (!d) return [];
      const byId = new Map<string, HumanInputRequestRecord>();
      for (const h of d.pending_human_inputs ?? []) {
        byId.set(
          h.request_id,
          h.definition_changed !== undefined
            ? h
            : { ...h, definition_changed: Boolean(d.definition_changed) },
        );
      }
      for (const h of this.deps.getPendingHumanInputs()) {
        if (h.trace_id === d.run.trace_id && !byId.has(h.request_id)) {
          byId.set(
            h.request_id,
            h.definition_changed !== undefined
              ? h
              : { ...h, definition_changed: Boolean(d.definition_changed) },
          );
        }
      }
      return Array.from(byId.values());
    });

    const streamingText = computed(() => {
      const tid = activeTraceId();
      return tid ? this.deps.getStreamingText(tid) : "";
    });

    const isActive = computed(() => {
      const st = rawDetail()?.run.status;
      return (
        st === "queued" ||
        st === "running" ||
        st === "waiting_approval" ||
        st === "waiting_input"
      );
    });

    const effectiveOutput = computed(() => {
      const d = rawDetail();
      if (!d) return "";
      const stream = streamingText();
      if (d.run.status === "running" && stream) return stream;
      if (d.run.final_output) return d.run.final_output;
      if (d.run.status !== "waiting_approval" && d.run.status !== "waiting_input" && stream) {
        return stream;
      }
      if (d.run.error) return `> **${L("Error", "错误")}:** ${d.run.error}`;
      if (d.run.status === "cancelled") return L("_Run was cancelled._", "_运行已中止。_");
      if (d.run.status === "waiting_input") {
        return L("_Paused for human input above._", "_已暂停，请先完成上方的人工输入。_");
      }
      if (d.run.status === "queued") {
        return L(
          "_Queued behind an active run on this conversation key…_",
          "_正在同对话键队列中排队，等待上一轮运行完成…_",
        );
      }
      return d.run.status === "waiting_approval"
        ? L("_Paused for tool approval above._", "_已暂停，请先处理上方的工具审批。_")
        : L("_Running workflow steps…_", "_正在执行工作流步骤…_");
    });

    const showOutputAboveSteps = computed(() => {
      const d = rawDetail();
      if (!d) return false;
      if (d.run.status === "waiting_approval" || d.run.status === "waiting_input") return false;
      return (
        !isActive() ||
        Boolean(d.run.final_output) ||
        Boolean(d.run.error) ||
        Boolean(streamingText())
      );
    });

    const recoveryFailure = computed(() => parseRunRecoveryFailure(rawDetail()?.run.error));
    const effectiveMetrics = computed(() => {
      const d = rawDetail();
      return d ? computeEffectiveRunMetrics(d) : null;
    });

    const flowDoc = computed<EditableWorkflowDoc | null>(() => {
      const d = rawDetail();
      if (!d) return null;
      const run = d.run;
      const activeDetail = this.deps.getActiveWorkflowDetail();
      let base: EditableWorkflowDoc | null = null;
      if (activeDetail?.name === run.workflow_name && activeDetail.parsed) {
        base = this.convertParsedCached(activeDetail.parsed, activeDetail.raw_markdown);
      } else {
        const key = `${run.workspace_id}:${run.workflow_name}`;
        const cached = this.workflowCache()[key];
        if (cached && cached !== "missing" && cached.parsed) {
          base = this.convertParsedCached(cached.parsed, cached.raw_markdown);
        }
      }
      if (base) {
        return mergeRunStepsIntoWorkflowDoc(base, d);
      }
      return buildFallbackWorkflowDoc(d, this.deps.getWorkflows());
    });

    const feedback = computed<FeedbackRecord[]>(() => {
      const tid = activeTraceId();
      return tid ? this.deps.getFeedbackForRun(tid) : [];
    });

    return {
      traceId: activeTraceId,
      detail: rawDetail,
      loading: computed(() => activeEntry()?.loading() ?? false),
      streamingText,
      isActive,
      effectiveOutput,
      showOutputAboveSteps,
      pendingApprovals,
      resolvedApprovals,
      pendingHumanInputs,
      recoveryFailure,
      effectiveMetrics,
      flowDoc,
      priorTurns: computed(() => activeEntry()?.priorTurns() ?? []),
      feedback,
      cancel: async () => {
        const tid = untracked(activeTraceId);
        if (tid) await this.deps.cancelRun(tid);
      },
      rerun: async () => {
        const d = untracked(rawDetail);
        if (!d) throw new Error("Run detail is not loaded");
        return await this.deps.startRun({
          workspaceId: d.run.workspace_id,
          workflowName: d.run.workflow_name,
          input: (d.run.input_json as Record<string, unknown>) ?? {},
          origin: { kind: "manual" },
          switchToSessions: true,
        });
      },
      submitFeedback: async (rating, correction) => {
        const d = untracked(rawDetail);
        const tid = untracked(activeTraceId);
        if (!d || !tid) throw new Error("Run detail is not loaded");
        return await this.deps.submitRunFeedback(tid, {
          rating,
          correction,
          actor: d.run.actor ?? undefined,
          source: "studio",
          workspaceId: d.run.workspace_id,
        });
      },
      loadChildDetail: async (childTraceId: string) => {
        const mem = this.childDetails.get(childTraceId) ?? untracked(() => this.deps.getCachedDetail(childTraceId));
        if (mem && isTerminalRunStatus(mem.run.status)) return mem;
        const res = await this.deps.daemon.call("runs.get", { traceId: childTraceId });
        this.childDetails.set(childTraceId, res.detail);
        return res.detail;
      },
      refresh: async () => {
        const entry = untracked(activeEntry);
        if (entry) await entry.refresh();
      },
      dispose: disposeScope,
    };
  }

  dispose(): void {
    this.registry.dispose();
    this.childDetails.clear();
  }
}
