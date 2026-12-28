import { type Accessor, type Signal, computed, effect, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import {
  buildChatPayload,
  type ChatTurnRow,
  collectChatActorPresets,
  mergeChatTurnRows,
  type OptimisticChatTurn,
  parseActorRef,
} from "../../pages/workflows/workflowChatHelpers";
import { pushToast } from "../../ui";
import { RefCountedScopeRegistry, trackScopedKey } from "../internal/refCountedRegistry";
import type { DaemonPort } from "../ports/daemonRoutes";
import type {
  Actor,
  ConversationTurnView,
  RunDetail,
  RunOrigin,
  RunRecord,
  SaveEvalCaseResult,
  SaveTestCaseResult,
  WorkflowDetail,
} from "../protocolTypes";

export interface ConversationTarget {
  workspaceId?: string;
  workflowName: string | null;
  detail: WorkflowDetail | null;
}

export interface ConversationSession {
  readonly workspaceId: Accessor<string>;
  readonly workflowName: Accessor<string>;
  readonly conversationKey: Accessor<string>;
  readonly turns: Accessor<ChatTurnRow[]>;
  readonly summary: Accessor<string | null>;
  readonly loading: Accessor<boolean>;
  readonly error: Accessor<string | null>;
  readonly sending: Accessor<boolean>;
  readonly actorPresets: Accessor<string[]>;
  readonly runDetailsById: Accessor<Readonly<Record<string, RunDetail>>>;
  setConversationKey(nextKey: string): void;
  startNewConversation(): void;
  send(message: string, actorId: string): Promise<boolean>;
  clear(): Promise<void>;
  saveTurnAsTestCase(runId: string): Promise<SaveTestCaseResult | null>;
  saveTurnAsEvalCase(runId: string): Promise<SaveEvalCaseResult | null>;
  isSavingTest(runId: string): boolean;
  isSavedTest(runId: string): boolean;
  isSavingEval(runId: string): boolean;
  isSavedEval(runId: string): boolean;
  dispose(): void;
}

interface InternalConvEntry {
  readonly sessionKey: string;
  readonly workspaceId: string;
  readonly workflowName: string;
  readonly key: string;
  readonly fetchedTurns: Signal<ConversationTurnView[]>;
  readonly fetchedSummary: Signal<string | null>;
  readonly loading: Signal<boolean>;
  readonly error: Signal<string | null>;
  readonly sending: Signal<boolean>;
  readonly optimisticTurns: Signal<OptimisticChatTurn[]>;
  readonly runDetailsById: Signal<Record<string, RunDetail>>;
  readonly savingTestByRunId: Signal<Record<string, boolean>>;
  readonly savedTestByRunId: Signal<Record<string, boolean>>;
  readonly savingEvalByRunId: Signal<Record<string, boolean>>;
  readonly savedEvalByRunId: Signal<Record<string, boolean>>;
  lastLoadSignature: string;
  inflightDetailIds: Set<string>;
  fetchSeq: number;
  loadTurns(): void;
  hydrateTurnDetails(turns: ConversationTurnView[]): void;
}

export interface ConversationSessionRegistryDeps {
  daemon: DaemonPort;
  getActiveWorkspaceId: () => string;
  getActorGroups: () => Record<string, string[]>;
  getConversationRevision: () => number;
  bumpConversationRevision: () => void;
  getRuns: () => readonly RunRecord[];
  getLiveRunRecords: () => Readonly<Record<string, RunRecord>>;
  getWorkflowLiveDetail: () => RunDetail | null;
  getStreamingText: (traceId: string) => string;
  startRun: (opts: {
    workspaceId?: string;
    workflowName: string;
    input: Record<string, unknown>;
    origin?: string | RunOrigin;
    actor?: Actor;
    conversation?: { key: string };
    switchToSessions?: boolean;
  }) => Promise<RunRecord>;
  saveRunAsTestCase: (traceId: string, workspaceId?: string) => Promise<SaveTestCaseResult>;
  saveRunAsEvalCase: (
    workflowName: string,
    runId: string,
    caseId?: string,
    workspaceId?: string,
  ) => Promise<SaveEvalCaseResult>;
  refreshWorkspaceTests: (workspaceId?: string) => Promise<void>;
}

/**
 * Instance-scoped Conversation session manager owning persisted turns, summary,
 * optimistic turn handoff (`run_started` -> streaming -> `run_finished`), and lazy citation `RunDetail` hydration.
 */
export class ConversationSessionRegistry {
  private registry = new RefCountedScopeRegistry<InternalConvEntry>(5000);
  private keyByWorkspaceWorkflow = signal<Record<string, string>>({});
  private keyCounter = signal(1);

  constructor(private readonly deps: ConversationSessionRegistryDeps) {}

  private defaultKeyFor(workflowName: string): string {
    return workflowName ? `studio:${workflowName}` : "studio:chat";
  }

  private getOrDefaultKey(workspaceId: string, workflowName: string): string {
    const map = this.keyByWorkspaceWorkflow();
    const k = `${workspaceId}::${workflowName}`;
    return workflowName && k in map ? map[k] : this.defaultKeyFor(workflowName);
  }

  private setKeyFor(workspaceId: string, workflowName: string, nextKey: string): void {
    if (!workflowName) return;
    this.keyByWorkspaceWorkflow.update((prev) => ({
      ...prev,
      [`${workspaceId}::${workflowName}`]: nextKey,
    }));
  }

  private createEntry(workspaceId: string, workflowName: string, key: string): InternalConvEntry {
    const fetchedTurns = signal<ConversationTurnView[]>([]);
    const fetchedSummary = signal<string | null>(null);
    const loading = signal<boolean>(false);
    const error = signal<string | null>(null);
    const sending = signal<boolean>(false);
    const optimisticTurns = signal<OptimisticChatTurn[]>([]);
    const runDetailsById = signal<Record<string, RunDetail>>({});
    const savingTestByRunId = signal<Record<string, boolean>>({});
    const savedTestByRunId = signal<Record<string, boolean>>({});
    const savingEvalByRunId = signal<Record<string, boolean>>({});
    const savedEvalByRunId = signal<Record<string, boolean>>({});
    const inflightDetailIds = new Set<string>();

    const entry: InternalConvEntry = {
      sessionKey: `${workspaceId}::${workflowName}::${key}`,
      workspaceId,
      workflowName,
      key,
      fetchedTurns,
      fetchedSummary,
      loading,
      error,
      sending,
      optimisticTurns,
      runDetailsById,
      savingTestByRunId,
      savedTestByRunId,
      savingEvalByRunId,
      savedEvalByRunId,
      lastLoadSignature: "",
      inflightDetailIds,
      fetchSeq: 0,
      loadTurns: () => {
        const seq = ++entry.fetchSeq;
        loading.set(true);
        error.set(null);
        void this.deps.daemon
          .call("conversations.get", { workspaceId, workflowName, key })
          .then((res) => {
            if (seq !== entry.fetchSeq) return;
            const list = Array.isArray(res.turns) ? res.turns : [];
            fetchedTurns.set(list);
            fetchedSummary.set(
              typeof res.summary === "string" && res.summary.trim() ? res.summary.trim() : null,
            );
            loading.set(false);
            entry.hydrateTurnDetails(list);
          })
          .catch((err) => {
            if (seq !== entry.fetchSeq) return;
            fetchedSummary.set(null);
            error.set(err instanceof Error ? err.message : String(err));
            loading.set(false);
          });
      },
      hydrateTurnDetails: (turns: ConversationTurnView[]) => {
        const cached = untracked(runDetailsById);
        const live = untracked(this.deps.getWorkflowLiveDetail);
        if (live?.run?.trace_id && !cached[live.run.trace_id]) {
          runDetailsById.update((prev) => ({ ...prev, [live.run.trace_id]: live }));
        }
        for (const t of turns) {
          if (!t.run_id || cached[t.run_id] || inflightDetailIds.has(t.run_id)) continue;
          inflightDetailIds.add(t.run_id);
          void this.deps.daemon
            .call("runs.get", { traceId: t.run_id })
            .then((res) => {
              if (res.detail?.run?.trace_id) {
                runDetailsById.update((prev) => ({ ...prev, [t.run_id]: res.detail }));
              }
            })
            .catch(() => {})
            .finally(() => {
              inflightDetailIds.delete(t.run_id);
            });
        }
      },
    };

    return entry;
  }

  open(targetAccessor: Accessor<ConversationTarget | null>): ConversationSession {
    const resolvedMeta = computed(() => {
      const target = targetAccessor();
      if (!target) return null;
      const wsId = target.workspaceId?.trim() || this.deps.getActiveWorkspaceId();
      const wfName = target.detail?.parsed?.name || target.workflowName || "";
      const key = this.getOrDefaultKey(wsId, wfName).trim();
      const enabled = Boolean(wsId && wfName && key && target.detail?.parsed?.conversation);
      return { wsId, wfName, key, enabled, detail: target.detail };
    });

    const scopeKey = computed<string | null>(() => {
      const m = resolvedMeta();
      if (!m || !m.wfName) return null;
      return `${m.wsId}::${m.wfName}::${m.key || this.defaultKeyFor(m.wfName)}`;
    });

    const activeEntry = signal<InternalConvEntry | null>(null);
    const disposeScope = trackScopedKey(
      scopeKey,
      (k) => {
        const meta = untracked(resolvedMeta)!;
        return this.registry.acquire(k, () => {
          const created = this.createEntry(meta.wsId, meta.wfName, meta.key);
          return { value: created, dispose: () => {} };
        });
      },
      (val) => {
        activeEntry.set(val);
      },
    );

    effect(() => {
      const meta = resolvedMeta();
      const entry = activeEntry();
      const rev = this.deps.getConversationRevision();
      const live = this.deps.getWorkflowLiveDetail();
      if (!meta || !entry) return;
      if (!meta.enabled) {
        entry.lastLoadSignature = "";
        entry.fetchedTurns.set([]);
        entry.fetchedSummary.set(null);
        entry.loading.set(false);
        entry.error.set(null);
        return;
      }
      if (live?.run?.trace_id && !untracked(entry.runDetailsById)[live.run.trace_id]) {
        entry.runDetailsById.update((prev) => ({ ...prev, [live.run.trace_id]: live }));
      }
      const sig = `${meta.wsId}::${meta.wfName}::${meta.key}::rev=${rev}`;
      if (entry.lastLoadSignature !== sig) {
        entry.lastLoadSignature = sig;
        entry.loadTurns();
      }
    });

    const turns = computed<ChatTurnRow[]>(() => {
      const entry = activeEntry();
      const meta = resolvedMeta();
      if (!entry || !meta || !meta.enabled) return [];
      return mergeChatTurnRows({
        workflowName: meta.wfName,
        conversationKey: meta.key,
        persisted: entry.fetchedTurns(),
        optimistic: entry.optimisticTurns(),
        runs: [...this.deps.getRuns(), ...Object.values(this.deps.getLiveRunRecords())],
        liveDetail: this.deps.getWorkflowLiveDetail(),
        detailsById: entry.runDetailsById(),
        getStream: this.deps.getStreamingText,
      });
    });

    const actorPresets = computed(() =>
      collectChatActorPresets(
        this.deps.getActorGroups(),
        resolvedMeta()?.detail?.parsed?.allowed_actors,
      ),
    );

    return {
      workspaceId: computed(() => resolvedMeta()?.wsId ?? this.deps.getActiveWorkspaceId()),
      workflowName: computed(() => resolvedMeta()?.wfName ?? ""),
      conversationKey: computed(() => resolvedMeta()?.key ?? ""),
      turns,
      summary: computed(() => activeEntry()?.fetchedSummary() ?? null),
      loading: computed(() => activeEntry()?.loading() ?? false),
      error: computed(() => activeEntry()?.error() ?? null),
      sending: computed(() => activeEntry()?.sending() ?? false),
      actorPresets,
      runDetailsById: computed(() => activeEntry()?.runDetailsById() ?? {}),
      setConversationKey: (nextKey: string) => {
        const meta = untracked(resolvedMeta);
        if (!meta?.wfName) return;
        this.setKeyFor(meta.wsId, meta.wfName, nextKey);
      },
      startNewConversation: () => {
        const meta = untracked(resolvedMeta);
        if (!meta?.wfName) return;
        const entry = untracked(activeEntry);
        const nextSeq = untracked(this.keyCounter) + 1;
        this.keyCounter.set(nextSeq);
        if (entry) {
          entry.optimisticTurns.update((prev) =>
            prev.filter((t) => t.conversationKey !== meta.key),
          );
          entry.fetchedTurns.set([]);
          entry.error.set(null);
        }
        this.setKeyFor(meta.wsId, meta.wfName, `${this.defaultKeyFor(meta.wfName)}:${nextSeq}`);
        pushToast({
          title: L("Started new conversation", "已开启新对话"),
          tone: "info",
        });
      },
      send: async (message: string, actorId: string) => {
        const meta = untracked(resolvedMeta);
        const entry = untracked(activeEntry);
        const trimmed = message.trim();
        if (!meta?.wfName || !meta.key || !trimmed || !entry || untracked(entry.sending)) {
          return false;
        }
        const actor = actorId.trim() || "user:local";
        const payload = buildChatPayload(meta.detail?.inputs ?? [], trimmed);
        entry.sending.set(true);
        try {
          const run = await this.deps.startRun({
            workspaceId: meta.wsId,
            workflowName: meta.wfName,
            input: payload,
            actor: parseActorRef(actor),
            conversation: { key: meta.key },
            origin: "debug",
            switchToSessions: false,
          });
          entry.optimisticTurns.update((prev) => [
            ...prev,
            {
              run,
              userText: trimmed,
              actorId: actor,
              conversationKey: meta.key,
              at: run.started_at || new Date().toISOString(),
            },
          ]);
          if (run.status === "completed" || run.status === "failed") {
            entry.loadTurns();
          }
          return true;
        } catch (err) {
          pushToast({
            title: L("Failed to send chat turn", "发送对话失败"),
            description: err instanceof Error ? err.message : String(err),
            tone: "danger",
          });
          return false;
        } finally {
          entry.sending.set(false);
        }
      },
      clear: async () => {
        const meta = untracked(resolvedMeta);
        if (!meta?.wfName || !meta.key) return;
        await this.deps.daemon.call("conversations.delete", {
          workspaceId: meta.wsId,
          workflowName: meta.wfName,
          key: meta.key,
        });
        const entry = untracked(activeEntry);
        if (entry) {
          entry.optimisticTurns.set([]);
          entry.fetchedTurns.set([]);
          entry.fetchedSummary.set(null);
        }
        this.deps.bumpConversationRevision();
      },
      saveTurnAsTestCase: async (runId: string) => {
        const meta = untracked(resolvedMeta);
        const entry = untracked(activeEntry);
        if (!meta || !entry || !runId || untracked(entry.savingTestByRunId)[runId]) return null;
        entry.savingTestByRunId.update((prev) => ({ ...prev, [runId]: true }));
        try {
          const saved = await this.deps.saveRunAsTestCase(runId, meta.wsId);
          entry.savedTestByRunId.update((prev) => ({ ...prev, [runId]: true }));
          void this.deps.refreshWorkspaceTests(meta.wsId);
          pushToast({
            title: L("Saved as test case", "已保存为测试用例"),
            description: saved.case_name,
            tone: "success",
          });
          return saved;
        } catch (err) {
          pushToast({
            title: L("Failed to save test case", "保存测试用例失败"),
            description: err instanceof Error ? err.message : String(err),
            tone: "danger",
          });
          return null;
        } finally {
          entry.savingTestByRunId.update((prev) => ({ ...prev, [runId]: false }));
        }
      },
      saveTurnAsEvalCase: async (runId: string) => {
        const meta = untracked(resolvedMeta);
        const entry = untracked(activeEntry);
        if (!meta?.wfName || !entry || !runId || untracked(entry.savingEvalByRunId)[runId]) return null;
        entry.savingEvalByRunId.update((prev) => ({ ...prev, [runId]: true }));
        try {
          const saved = await this.deps.saveRunAsEvalCase(meta.wfName, runId, undefined, meta.wsId);
          entry.savedEvalByRunId.update((prev) => ({ ...prev, [runId]: true }));
          return saved;
        } catch (err) {
          pushToast({
            title: L("Failed to add to eval suite", "加入评测集失败"),
            description: err instanceof Error ? err.message : String(err),
            tone: "danger",
          });
          return null;
        } finally {
          entry.savingEvalByRunId.update((prev) => ({ ...prev, [runId]: false }));
        }
      },
      isSavingTest: (runId: string) => Boolean(activeEntry()?.savingTestByRunId()[runId]),
      isSavedTest: (runId: string) => Boolean(activeEntry()?.savedTestByRunId()[runId]),
      isSavingEval: (runId: string) => Boolean(activeEntry()?.savingEvalByRunId()[runId]),
      isSavedEval: (runId: string) => Boolean(activeEntry()?.savedEvalByRunId()[runId]),
      dispose: disposeScope,
    };
  }

  dispose(): void {
    this.registry.dispose();
  }
}
