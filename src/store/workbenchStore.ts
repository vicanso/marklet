import { type Accessor, batch, computed, context, signal, untracked } from "nsh";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import {
  flushPreferencesSave,
  getDefaultHomeTab,
  getLastOverviewVisitAt,
  hydratePreferencesFromFile,
  initUserPreferences,
  savePersistedSessionFilters,
  savePersistedSidebarOpen,
  savePersistedWorkspaceId,
  setCustomizeTabActive,
  setLastOverviewVisitAt,
  setPreferencesFileSaver,
  setPreferencesResetListener,
  setPrefsStorageNamespace,
  type StatsRangePref,
  type StatsScopePref,
} from "../lib/preferences";
import { parseMarkletDeepLink } from "../lib/quickTriggerUrl";
import { isTerminalRunStatus } from "../lib/statusFormat";
import { dismissToast, pushToast, setToastSuppressed } from "../ui";
import { createMarkletNativeDaemonAdapter } from "./adapters/markletNativeDaemonAdapter";
import { createNshDesktopHostAdapter } from "./adapters/nshDesktopHostAdapter";
import { createNshUpdaterAdapter } from "./adapters/nshUpdaterAdapter";
import { type BackgroundDirtyFlags, InvalidationBus } from "./internal/invalidationBus";
import type { DaemonPort } from "./ports/daemonRoutes";
import type { DesktopHostEvent, DesktopHostPort } from "./ports/desktopHostPort";
import type { UpdaterPort } from "./ports/updaterPort";
import {
  type ConversationSession,
  ConversationSessionRegistry,
  type ConversationTarget,
} from "./projections/conversationSession";
import { createNeedsMeFacet, type NeedsMeFacet } from "./projections/needsMeProjection";
import {
  type RunObserver,
  RunObserverRegistry,
  type RunObserveOptions,
} from "./projections/runObserver";
import type {
  Actor,
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  RunDetail,
  RunEvent,
  RunOrigin,
  RunRecord,
  SessionSummary,
  WorkspaceRecord,
} from "./protocolTypes";
import { createCatalogAndConnectionsFacet } from "./slices/catalogAndConnectionsFacet";
import { createPanelsFacet } from "./slices/panelsFacet";
import { createTrayAndRunTracker } from "./slices/trayAndRunTracker";
import { createUpdaterFacet } from "./slices/updaterFacet";
import { createWidgetsFacet } from "./slices/widgetsFacet";
import { createWorkflowsQualityEvolutionFacet } from "./slices/workflowsQualityEvolutionFacet";
import type {
  AppSection,
  QuickRunLaunchIntent,
  SettingsTab,
} from "./uiTypes";

const MEMORY_RECLAIM_DELAY_MS = 15_000;
const APPROVAL_DECIDE_MAX_ATTEMPTS = 2;
const suppressedToastStores = new Set<symbol>();

/** Returns whether any live `WorkbenchStore` instance is currently suppressing toasts while hidden. */
export function isToastSuppressedByStore(): boolean {
  return suppressedToastStores.size > 0;
}

export interface WorkbenchStoreOptions {
  daemon?: DaemonPort;
  host?: DesktopHostPort;
  updater?: UpdaterPort;
  now?: () => number;
}

/**
 * Instantiable workbench state and daemon facade provided to the view tree via
 * `<WorkbenchContext.Provider>` and consumed through `useWorkbenchStore()`.
 * Every signal, timer, cache, and registry is scoped to a single `createWorkbenchStore` instance.
 */
export function createWorkbenchStore(opts: WorkbenchStoreOptions = {}) {
  const daemon = opts.daemon ?? createMarkletNativeDaemonAdapter();
  const host = opts.host ?? createNshDesktopHostAdapter();
  const updaterPort = opts.updater ?? createNshUpdaterAdapter();
  const now = opts.now ?? Date.now;

  // ── Core Shell & Connection Signals ──
  const booted = signal(false);
  const bootError = signal<string | null>(null);
  const daemonUrl = signal("");
  const markletHome = signal("");
  const daemonMode = signal<"in_process" | "external">("in_process");

  const workspaces = signal<WorkspaceRecord[]>([]);
  const activeWorkspaceId = signal("");
  const defaultWorkspacesDir = signal("");

  const activeSection = signal<AppSection>(getDefaultHomeTab());
  const settingsTab = signal<SettingsTab>("general");
  const sidebarOpen = signal(true);
  const isWindowVisible = signal(true);
  const newWorkspaceModalOpen = signal(false);
  const newRunModalOpen = signal(false);
  const commandPaletteOpen = signal(false);
  const aboutModalOpen = signal(false);
  const quickRunLaunchIntent = signal<QuickRunLaunchIntent | null>(null);
  const lastQuickRunWorkflow = signal<string | null>(null);

  // ── Runs, Sessions & Gates Signals ──
  const sessions = signal<SessionSummary[]>([]);
  const runs = signal<RunRecord[]>([]);
  const sessionsLoading = signal(false);
  const sessionsHasMore = signal(false);
  const approvals = signal<ApprovalRequestRecord[]>([]);
  const humanInputs = signal<HumanInputRequestRecord[]>([]);
  const detailsByTrace = signal<Record<string, RunDetail>>({});
  const selectedTraceId = signal<string | null>(null);
  const runDetailOpen = signal(false);
  const workflowLiveTraceId = signal<string | null>(null);
  const sessionWorkspaceFilter = signal("all");
  const sessionWorkflowFilter = signal("all");
  const sessionStatusFilter = signal("all");
  const sessionSourceFilter = signal("all");
  const runsOriginFilter = signal("all");
  const runsIncludeDebug = signal(false);
  const sessionHideEmpty = signal(false);
  const sessionSinceFilter = signal<string | null>(null);
  const sessionCatchUpFilter = signal(false);
  const sessionSearchQuery = signal("");
  const sessionsPageLimit = signal(100);

  let sectionSelectedBeforeBoot = false;
  let quickRunSeq = 0;
  let sessionsFetchSeq = 0;
  let detailFetchSeq = 0;
  let workflowLiveFetchSeq = 0;
  let bootPromise: Promise<void> | null = null;
  let unsubDaemon: (() => void) | null = null;
  let unsubHost: (() => void) | null = null;
  let memoryReclaimTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  const toastSuppressionToken = Symbol("workbenchStore");

  const getActiveWorkspaceId = () => activeWorkspaceId();

  // ── Facets ──
  const catalog = createCatalogAndConnectionsFacet({
    daemon,
    getActiveWorkspaceId,
    getLastOverviewVisitAt,
    onWorkspaceConfigSaved: (wsId) => {
      void catalog.refreshSchedules(wsId);
      void catalog.refreshOverviewProblems();
    },
    onWorkflowsNeedRefresh: async (wsId) => {
      await Promise.all([
        wqe.refreshWorkflows(wsId),
        wqe.refreshActiveWorkflowDiagnostics(wsId),
      ]);
    },
    onMarkletEnvDtsGenerated: (content) => panels.setMarkletEnvDts(content),
    onStorageCleanedUp: () => {
      void refreshSessions();
    },
  });

  // Late-bound closure references for mutual coordination inside this store instance.
  let invalidationBus!: InvalidationBus;

  const wqe = createWorkflowsQualityEvolutionFacet({
    daemon,
    getActiveWorkspaceId,
    invalidateCandidatePromoted: async (workspaceId) => {
      await invalidationBus.invalidateWorkspaceBundle({
        reason: "candidate_promoted",
        workspaceId,
      });
    },
    refreshSchedules: (wsId) => catalog.refreshSchedules(wsId),
    refreshOverviewProblems: (wsId) => catalog.refreshOverviewProblems(wsId),
    onOpenRunDetail: (traceId) => openRunDetail(traceId),
    onWorkflowDeleted: (name) => {
      if (untracked(lastQuickRunWorkflow) === name) {
        lastQuickRunWorkflow.set(null);
      }
    },
  });

  const trayTracker = createTrayAndRunTracker({
    host,
    getNow: now,
    isWindowVisible: () => isWindowVisible(),
    getWorkflows: wqe.workflows,
  });

  const markOverviewVisitedIfActive = () => {
    if (untracked(activeSection) === "overview") {
      setLastOverviewVisitAt(new Date(now()).toISOString());
    }
  };

  const selectSection = (next: AppSection) => {
    if (!untracked(booted)) {
      sectionSelectedBeforeBoot = true;
    }
    const prev = untracked(activeSection);
    if (prev === "overview" && next !== "overview") {
      setLastOverviewVisitAt(new Date(now()).toISOString());
    }
    activeSection.set(next);
    if (next !== "sessions") {
      runDetailOpen.set(false);
    }
    const wsId = untracked(activeWorkspaceId);
    if (wsId && panels.isPanelCapableSection(next)) {
      void panels.syncWorkbenchContext(wsId);
    }
    if (!untracked(booted) && untracked(catalog.health) === null) {
      return;
    }
    if (next === "settings") {
      void catalog.refreshHealth();
      void catalog.refreshNodeIdentity();
    } else if (next === "overview") {
      void catalog.refreshStats();
      void catalog.refreshSchedules();
      void catalog.refreshServices();
      void wqe.refreshKnowledgeGaps();
      void catalog.refreshOverviewProblems();
      void catalog.refreshOverviewSince();
    } else if (next === "workflows") {
      void wqe.refreshWorkflows();
      void catalog.refreshSchedules();
      void catalog.refreshNetworks();
    } else if (next === "tools") {
      void catalog.refreshTools();
      void catalog.refreshConnections().catch(() => {});
      void catalog.refreshServices();
    } else if (next === "sessions") {
      void refreshSessions();
    }
  };

  const openRunDetail = async (traceId: string) => {
    if (!traceId) return;
    if (!untracked(booted)) {
      sectionSelectedBeforeBoot = true;
    }
    markOverviewVisitedIfActive();
    batch(() => {
      activeSection.set("sessions");
      selectedTraceId.set(traceId);
      runDetailOpen.set(true);
    });
    await selectTrace(traceId);
  };

  const closeRunDetail = () => {
    batch(() => {
      runDetailOpen.set(false);
      selectedTraceId.set(null);
    });
  };

  const openWorkflowEditor = async (name: string, workspaceId?: string) => {
    if (!name) return;
    if (!untracked(booted)) {
      sectionSelectedBeforeBoot = true;
    }
    markOverviewVisitedIfActive();
    if (workspaceId && workspaceId !== untracked(activeWorkspaceId)) {
      await selectWorkspace(workspaceId);
    }
    activeSection.set("workflows");
    await wqe.openWorkflow(name, workspaceId || untracked(activeWorkspaceId));
  };

  const panels = createPanelsFacet({
    daemon,
    host,
    getActiveWorkspaceId,
    getActiveSection: activeSection,
    getSelectedWorkflowName: wqe.selectedWorkflowName,
    getSelectedTraceId: selectedTraceId,
    getWorkflowLiveTraceId: workflowLiveTraceId,
    isWindowVisible,
    onNavigateRun: (traceId) => {
      if (!untracked(isWindowVisible)) {
        revealMainWindow();
      } else {
        host.focusWindow("main");
      }
      void openRunDetail(traceId);
    },
    onNavigateWorkflow: (workflowName, workspaceId) => {
      if (!untracked(isWindowVisible)) {
        revealMainWindow();
      } else {
        host.focusWindow("main");
      }
      void openWorkflowEditor(workflowName, workspaceId);
    },
  });

  // ── Runs, Sessions, Approvals & Human Inputs Operations ──
  const refreshSessions = async (overrideLimit?: number) => {
    const seq = ++sessionsFetchSeq;
    sessionsLoading.set(true);
    try {
      const limit = overrideLimit ?? untracked(sessionsPageLimit);
      const res = await daemon.call("sessions.list", {
        workspaceId: untracked(sessionWorkspaceFilter),
        workflow: untracked(sessionWorkflowFilter),
        status: untracked(sessionStatusFilter),
        source: untracked(sessionSourceFilter),
        origin: untracked(runsOriginFilter),
        includeDebug: untracked(runsIncludeDebug),
        topLevel: true,
        hideEmpty: untracked(sessionHideEmpty),
        since: untracked(sessionSinceFilter),
        catchUp: untracked(sessionCatchUpFilter),
        q: untracked(sessionSearchQuery).trim() || undefined,
        limit,
      });
      if (seq !== sessionsFetchSeq) return;
      batch(() => {
        sessions.set(res.sessions ?? []);
        runs.set(res.runs ?? []);
        sessionsHasMore.set(Boolean(res.has_more));
      });
    } finally {
      if (seq === sessionsFetchSeq) {
        sessionsLoading.set(false);
      }
    }
  };

  const loadMoreSessions = async (step = 100) => {
    const nextLimit = untracked(sessionsPageLimit) + step;
    sessionsPageLimit.set(nextLimit);
    await refreshSessions(nextLimit);
  };

  const setSessionFilters = async (opts: {
    workspaceId?: string;
    workflow?: string;
    status?: string;
    source?: string;
    origin?: string;
    includeDebug?: boolean;
    hideEmpty?: boolean;
    since?: string | null;
    catchUp?: boolean;
    q?: string;
    transient?: boolean;
  }) => {
    batch(() => {
      if (opts.workspaceId !== undefined) sessionWorkspaceFilter.set(opts.workspaceId);
      if (opts.workflow !== undefined) {
        sessionWorkflowFilter.set(opts.workflow.trim() || "all");
      }
      if (opts.status !== undefined) sessionStatusFilter.set(opts.status);
      if (opts.source !== undefined) sessionSourceFilter.set(opts.source);
      if (opts.origin !== undefined) {
        runsOriginFilter.set(opts.origin.trim() || "all");
      }
      if (opts.includeDebug !== undefined) runsIncludeDebug.set(opts.includeDebug);
      if (opts.hideEmpty !== undefined) sessionHideEmpty.set(opts.hideEmpty);
      if (opts.since !== undefined) {
        sessionSinceFilter.set(opts.since?.trim() || null);
      }
      if (opts.catchUp !== undefined) sessionCatchUpFilter.set(opts.catchUp);
      if (opts.q !== undefined) sessionSearchQuery.set(opts.q);
      sessionsPageLimit.set(100);
    });
    if (
      !opts.transient &&
      (opts.workspaceId !== undefined ||
        opts.status !== undefined ||
        opts.source !== undefined ||
        opts.hideEmpty !== undefined)
    ) {
      savePersistedSessionFilters({
        workspaceId: opts.workspaceId,
        status: opts.status,
        source: opts.source,
        hideEmpty: opts.hideEmpty,
      });
    }
    await refreshSessions(100);
  };

  const setRunsOriginFilter = async (origin: string) => {
    await setSessionFilters({
      origin,
      includeDebug: origin === "debug",
    });
  };

  const fetchDetail = async (traceId: string): Promise<RunDetail> => {
    const res = await daemon.call("runs.get", { traceId });
    const detail = res.detail;
    detailsByTrace.update((prev) => ({ ...prev, [traceId]: detail }));
    runObserverRegistry.notifyDetailUpdated(detail);
    return detail;
  };

  const selectTrace = async (traceId: string | null) => {
    const seq = ++detailFetchSeq;
    selectedTraceId.set(traceId);
    if (!traceId) return;
    runDetailOpen.set(true);
    try {
      const detail = await fetchDetail(traceId);
      if (seq !== detailFetchSeq) return;
      if (detail.run.status !== "queued" && detail.run.status !== "running") {
        // Detail already cached & synced via fetchDetail
      }
    } catch {
      // Leave cached detail if any; observer surfaces error state cleanly
    }
  };

  const refreshWorkflowLiveDetail = async (traceId: string | null) => {
    const seq = ++workflowLiveFetchSeq;
    workflowLiveTraceId.set(traceId);
    if (!traceId) return;
    try {
      await fetchDetail(traceId);
      if (seq !== workflowLiveFetchSeq) return;
    } catch {
      // Best-effort refresh for editor live debug pane
    }
  };

  const startRun = async (params: {
    workspaceId?: string;
    workflowName: string;
    input: Record<string, unknown>;
    sessionId?: string;
    source?: string;
    origin?: string | RunOrigin;
    actor?: Actor;
    conversation?: { key: string };
    switchToSessions?: boolean;
  }): Promise<RunRecord> => {
    const wsId = params.workspaceId?.trim() || untracked(activeWorkspaceId);
    const normalizedOrigin: RunOrigin | undefined =
      typeof params.origin === "string" ? { kind: params.origin } : params.origin;
    const res = await daemon.call("runs.start", {
      workspaceId: wsId,
      workflowName: params.workflowName,
      input: params.input,
      sessionId: params.sessionId,
      source: params.source ?? "studio",
      origin: normalizedOrigin,
      actor: params.actor,
      conversation: params.conversation,
    });
    const run = res.run;
    trayTracker.upsertLiveRun(run);
    if (params.conversation) {
      wqe.bumpConversationRevision();
    }
    if (params.switchToSessions) {
      markOverviewVisitedIfActive();
      batch(() => {
        activeSection.set("sessions");
        selectedTraceId.set(run.trace_id);
        runDetailOpen.set(true);
      });
      void fetchDetail(run.trace_id).catch(() => {});
    } else if (normalizedOrigin?.kind === "debug") {
      workflowLiveTraceId.set(run.trace_id);
      void fetchDetail(run.trace_id).catch(() => {});
    }
    void refreshSessions();
    return run;
  };

  const cancelRun = async (traceId: string) => {
    const res = await daemon.call("runs.cancel", { traceId });
    trayTracker.upsertLiveRun(res.run);
    await Promise.allSettled([
      refreshSessions(),
      refreshApprovals(),
      catalog.refreshHealth(),
      catalog.refreshStats(),
    ]);
    if (untracked(selectedTraceId) === traceId || untracked(workflowLiveTraceId) === traceId) {
      await fetchDetail(traceId).catch(() => {});
    }
    wqe.bumpConversationRevision();
    pushToast({
      title: L("Run cancelled", "已中止运行"),
      tone: "info",
      timeoutMs: 2500,
    });
  };

  const refreshApprovals = async () => {
    const res = await daemon.call("approvals.list");
    approvals.set(res.approvals ?? []);
    syncDockBadge();
    return res.approvals ?? [];
  };

  const refreshHumanInputs = async () => {
    const res = await daemon.call("humanInputs.list");
    humanInputs.set(res.human_inputs ?? []);
    syncDockBadge();
    return res.human_inputs ?? [];
  };

  const decideApproval = async (
    approvalId: string,
    approved: boolean,
    reason?: string,
    editedArgs?: Record<string, unknown>,
    toolNameHint?: string,
  ) => {
    const pendingMatch = untracked(approvals).find((a) => a.approval_id === approvalId);
    let lastErr: unknown;
    for (let attempt = 1; attempt <= APPROVAL_DECIDE_MAX_ATTEMPTS; attempt += 1) {
      try {
        const res = await daemon.call("approvals.decide", {
          approvalId,
          approved,
          reason,
          editedArgs,
        });
        const matchedTool =
          toolNameHint?.trim() ||
          pendingMatch?.tool_name ||
          res.approval?.tool_name ||
          "";
        const selTid = untracked(selectedTraceId);
        const targetWorkspaceId =
          pendingMatch?.workspace_id ||
          res.approval?.workspace_id ||
          (selTid ? untracked(detailsByTrace)[selTid]?.run.workspace_id : undefined) ||
          untracked(activeWorkspaceId);

        approvals.update((prev) => prev.filter((a) => a.approval_id !== approvalId));
        if (pendingMatch) {
          const stillHasWait =
            untracked(approvals).some((a) => a.trace_id === pendingMatch.trace_id) ||
            untracked(humanInputs).some((h) => h.trace_id === pendingMatch.trace_id);
          if (!stillHasWait) trayTracker.closeGateNotification(pendingMatch.trace_id);
        }
        syncDockBadge();
        await refreshApprovals().catch(() => []);
        if (approved && matchedTool === "candidate.promote") {
          await invalidationBus.invalidateWorkspaceBundle({
            reason: "candidate_promoted",
            workspaceId: targetWorkspaceId,
          });
        }
        const traceIds = new Set<string>();
        if (pendingMatch?.trace_id) traceIds.add(pendingMatch.trace_id);
        if (selTid) traceIds.add(selTid);
        const liveTid = untracked(workflowLiveTraceId);
        if (liveTid) traceIds.add(liveTid);
        if (traceIds.size > 0) {
          await Promise.allSettled([...traceIds].map((tid) => fetchDetail(tid)));
        }
        dismissToast(`apr_${approvalId}`);
        pushToast({
          title: approved
            ? matchedTool
              ? L(`Approved ${matchedTool}`, `已批准 ${matchedTool}`)
              : L("Tool execution approved", "已批准执行工具")
            : matchedTool
              ? L(`Rejected ${matchedTool}`, `已拒绝 ${matchedTool}`)
              : L("Tool execution rejected", "已拒绝执行工具"),
          tone: approved ? "success" : "warning",
          timeoutMs: 2500,
        });
        void refreshSessions();
        void catalog.refreshStats();
        return res;
      } catch (err) {
        lastErr = err;
      }
    }
    throw lastErr;
  };

  const submitHumanInput = async (
    requestId: string,
    values: Record<string, unknown>,
    stepIdHint?: string,
  ) => {
    const target = untracked(humanInputs).find((h) => h.request_id === requestId);
    const matchedStep = stepIdHint?.trim() || target?.step_id || "";
    await daemon.call("humanInputs.submit", { requestId, values });
    humanInputs.update((prev) => prev.filter((h) => h.request_id !== requestId));
    if (target) {
      const stillHasWait =
        untracked(approvals).some((a) => a.trace_id === target.trace_id) ||
        untracked(humanInputs).some((h) => h.trace_id === target.trace_id);
      if (!stillHasWait) trayTracker.closeGateNotification(target.trace_id);
    }
    syncDockBadge();
    await refreshHumanInputs().catch(() => []);
    const traceIds = new Set<string>();
    if (target?.trace_id) traceIds.add(target.trace_id);
    const selTid = untracked(selectedTraceId);
    if (selTid) traceIds.add(selTid);
    const liveTid = untracked(workflowLiveTraceId);
    if (liveTid) traceIds.add(liveTid);
    if (traceIds.size > 0) {
      await Promise.allSettled([...traceIds].map((tid) => fetchDetail(tid)));
    }
    dismissToast(`inp_${requestId}`);
    pushToast({
      title: matchedStep
        ? L(`Submitted ${matchedStep}`, `已提交 ${matchedStep}`)
        : L("Human input submitted", "已提交人工输入"),
      tone: "success",
      timeoutMs: 2500,
    });
    void refreshSessions();
  };

  // ── Deep Projections & Needs-Me Facet ──
  const runObserverRegistry = new RunObserverRegistry({
    daemon,
    getActiveWorkspaceId,
    getCachedDetail: (traceId) => detailsByTrace()[traceId] ?? null,
    onDetailLoaded: (detail) => {
      detailsByTrace.update((prev) => ({ ...prev, [detail.run.trace_id]: detail }));
    },
    getStreamingText: (traceId) => trayTracker.getStreamingText(traceId),
    getLiveRun: (traceId) => trayTracker.liveRunRecords()[traceId],
    getPendingApprovals: approvals,
    getPendingHumanInputs: humanInputs,
    getActiveWorkflowDetail: wqe.selectedWorkflow,
    getWorkflows: wqe.workflows,
    getConversationRevision: wqe.conversationRevision,
    getFeedbackForRun: wqe.getFeedbackForRun,
    refreshRunFeedback: (wsId, tid) => wqe.refreshRunFeedback(wsId, tid),
    submitRunFeedback: (runId, opts) => wqe.submitRunFeedback(runId, opts),
    cancelRun,
    startRun,
  });

  const conversationRegistry = new ConversationSessionRegistry({
    daemon,
    getActiveWorkspaceId,
    getActorGroups: catalog.actorGroups,
    getConversationRevision: wqe.conversationRevision,
    bumpConversationRevision: wqe.bumpConversationRevision,
    getRuns: runs,
    getLiveRunRecords: trayTracker.liveRunRecords,
    getWorkflowLiveDetail: () => {
      const tid = workflowLiveTraceId();
      return tid ? detailsByTrace()[tid] ?? null : null;
    },
    getStreamingText: (traceId) => trayTracker.getStreamingText(traceId),
    startRun,
    saveRunAsTestCase: (tid, wsId) => wqe.saveRunAsTestCase(tid, wsId),
    saveRunAsEvalCase: (wfName, runId, caseId, wsId) =>
      wqe.saveRunAsEvalCase(wfName, runId, caseId, wsId),
    refreshWorkspaceTests: (wsId) => wqe.refreshWorkspaceTests(wsId).then(() => {}),
  });

  const unresolvedDownCount = computed(
    () => wqe.knowledgeGaps()?.total_unresolved_down ?? 0,
  );

  const needsMe: NeedsMeFacet = createNeedsMeFacet({
    booted,
    approvals,
    humanInputs,
    workspaces,
    workflows: wqe.workflows,
    activeWorkspaceId,
    statsScope: catalog.statsScope,
    statsOverview: catalog.statsOverview,
    unresolvedDownCount,
    liveRunRecords: trayTracker.liveRunRecords,
    runs,
  });

  invalidationBus = new InvalidationBus({
    isConnected: () => untracked(booted) && !disposed,
    isWindowVisible,
    isOverviewActive: () => activeSection() === "overview",
    getActiveWorkspaceId,
    hasDetachedPanelsInWorkspace: (wsId) => panels.hasDetachedInWorkspace(wsId),
    refreshSessions: () => refreshSessions(),
    refreshHealth: () => catalog.refreshHealth(),
    refreshStats: () => catalog.refreshStats(),
    refreshSchedules: (wsId) => catalog.refreshSchedules(wsId),
    refreshOverviewProblems: (wsId) => catalog.refreshOverviewProblems(wsId),
    refreshOverviewSince: () => catalog.refreshOverviewSince(),
    refreshWorkflows: (wsId) => wqe.refreshWorkflows(wsId),
    refreshTools: (wsId) => catalog.refreshTools(wsId),
    refreshConnections: (wsId) => catalog.refreshConnections(wsId),
    refreshActors: (wsId) => catalog.refreshActors(wsId),
    refreshWorkspaceConfig: (wsId) => catalog.refreshWorkspaceConfig(wsId),
    refreshModels: (wsId) => catalog.refreshModels(wsId),
    refreshSecrets: (wsId) => catalog.refreshSecrets(wsId),
    refreshWorkspaceTests: (wsId) => wqe.refreshWorkspaceTests(wsId).then(() => {}),
    refreshWorkspaceEvals: (wsId) => wqe.refreshWorkspaceEvals(wsId),
    refreshKnowledgeGaps: (wsId) => wqe.refreshKnowledgeGaps(wsId),
    refreshServices: (wsId) => catalog.refreshServices(wsId),
    refreshPanels: (wsId, o) => panels.refresh(wsId, o),
    refreshActiveWorkflowDiagnostics: async (wsId) => {
      await wqe.refreshActiveWorkflowDiagnostics(wsId);
    },
    refreshRevisions: (wsId) => wqe.refreshRevisions({ workspaceId: wsId }),
    syncAfterPromotionOpenEditor: async (wsId) => {
      const openName = untracked(wqe.selectedWorkflowName);
      const det = untracked(wqe.selectedWorkflow);
      const isDirty = det !== null && untracked(wqe.workflowDraft) !== det.raw_markdown;
      if (openName && !isDirty && wsId === untracked(activeWorkspaceId)) {
        await wqe.openWorkflow(openName, wsId).catch(() => {});
      }
    },
  });

  function inferDefaultWorkspacesDir(home?: string, wsList?: WorkspaceRecord[]): string {
    const cleanHome = home?.trim().replace(/[\\/]+$/, "");
    if (cleanHome) {
      return `${cleanHome}/workspaces`;
    }
    const starterPath = wsList?.find((w) => w.id === "starter")?.path?.trim();
    if (starterPath && (starterPath.endsWith("/starter") || starterPath.endsWith("\\starter"))) {
      return starterPath.slice(0, -8);
    }
    return "";
  }

  // ── Workspaces Operations ──
  const refreshWorkspacesList = async () => {
    const res = await daemon.call("workspaces.list");
    batch(() => {
      workspaces.set(res.workspaces ?? []);
      const nextDefault =
        res.default_workspaces_dir?.trim() ||
        inferDefaultWorkspacesDir(untracked(markletHome), res.workspaces);
      if (nextDefault) {
        defaultWorkspacesDir.set(nextDefault);
      }
    });
    return res.workspaces ?? [];
  };

  const selectWorkspace = async (workspaceId: string) => {
    if (!workspaceId) return;
    const prev = untracked(activeWorkspaceId);
    if (prev !== workspaceId) {
      wqe.resetWorkspaceScoped();
      catalog.resetWorkspaceScoped();
      panels.resetForWorkspaceSwitch();
      activeWorkspaceId.set(workspaceId);
      savePersistedWorkspaceId(workspaceId);
      if (untracked(catalog.statsScope) === "workspace") {
        void catalog.refreshStats(untracked(catalog.statsRange), "workspace", workspaceId);
        void catalog.refreshOverviewProblems(workspaceId);
        void catalog.refreshOverviewSince(undefined, workspaceId);
      }
    }
    await invalidationBus.invalidateWorkspaceBundle({
      reason: "select_workspace",
      workspaceId,
    });
  };

  const createWorkspace = async (input: {
    name?: string;
    path?: string;
    seed_if_empty?: boolean;
    create_if_missing?: boolean;
  }) => {
    const res = await daemon.call("workspaces.create", input);
    await refreshWorkspacesList();
    await selectWorkspace(res.workspace.id);
    const addedExisting = input.seed_if_empty === false && input.create_if_missing === false;
    pushToast({
      title: addedExisting
        ? L(`Added workspace ${res.workspace.name}`, `已添加工作区 ${res.workspace.name}`)
        : L(`Created workspace "${res.workspace.name}"`, `已创建工作区「${res.workspace.name}」`),
      tone: "success",
    });
    return res.workspace;
  };

  const renameWorkspace = async (workspaceId: string, name: string) => {
    const res = await daemon.call("workspaces.rename", { workspaceId, name });
    workspaces.update((prev) =>
      prev.map((w) => (w.id === workspaceId ? res.workspace : w)),
    );
    pushToast({
      title: L(
        `Renamed workspace to "${res.workspace.name}"`,
        `已将工作区重命名为「${res.workspace.name}」`,
      ),
      tone: "success",
    });
    return res.workspace;
  };

  const removeWorkspace = async (workspaceId: string) => {
    await daemon.call("workspaces.remove", { workspaceId });
    const list = await refreshWorkspacesList();
    if (untracked(activeWorkspaceId) === workspaceId) {
      const next = list[0]?.id ?? "";
      if (next) {
        await selectWorkspace(next);
      } else {
        activeWorkspaceId.set("");
        wqe.resetWorkspaceScoped();
        catalog.resetWorkspaceScoped();
      }
    }
    pushToast({ title: L("Removed workspace", "已移除工作区"), tone: "info" });
  };

  const registerWorkspacePath = async (path: string, name?: string) => {
    await createWorkspace({ path, name, seed_if_empty: false, create_if_missing: false });
  };

  const pickAndAddWorkspace = async () => {
    const chosen = await host.pickWorkspaceDirectory();
    if (chosen) {
      await registerWorkspacePath(chosen);
    }
  };

  // ── Navigation & Shell Actions ──
  const openQuickRunModal = async (intent?: QuickRunLaunchIntent) => {
    quickRunSeq += 1;
    if (intent?.workspace && intent.workspace !== untracked(activeWorkspaceId)) {
      await selectWorkspace(intent.workspace);
    }
    quickRunLaunchIntent.set(intent ? { ...intent, seq: quickRunSeq } : { seq: quickRunSeq });
    newRunModalOpen.set(true);
  };

  const openWorkflowRunHistory = async (workflowName: string, workspaceId?: string) => {
    const trimmed = workflowName.trim();
    if (!trimmed) return;
    markOverviewVisitedIfActive();
    if (workspaceId && workspaceId !== untracked(activeWorkspaceId)) {
      await selectWorkspace(workspaceId);
    }
    batch(() => {
      activeSection.set("sessions");
      runDetailOpen.set(false);
      selectedTraceId.set(null);
    });
    await setSessionFilters({
      ...(workspaceId !== undefined ? { workspaceId } : {}),
      workflow: trimmed,
      status: "all",
      source: "all",
      origin: "all",
      includeDebug: false,
      since: null,
      catchUp: false,
      q: "",
      transient: true,
    });
  };

  const openRunsSinceLastVisit = async (opts: {
    since?: string | null;
    status?: string;
    catchUp?: boolean;
    workspaceId?: string;
  }) => {
    markOverviewVisitedIfActive();
    batch(() => {
      activeSection.set("sessions");
      runDetailOpen.set(false);
      selectedTraceId.set(null);
    });
    await setSessionFilters({
      workspaceId:
        opts.workspaceId ??
        (untracked(catalog.statsScope) === "workspace" ? untracked(activeWorkspaceId) : "all"),
      workflow: "all",
      status: opts.status ?? "all",
      source: "all",
      origin: "all",
      includeDebug: false,
      hideEmpty: false,
      since: opts.since ?? getLastOverviewVisitAt(),
      catchUp: Boolean(opts.catchUp),
      q: "",
      transient: true,
    });
  };

  const openOverviewProblems = () => {
    catalog.setOverviewFocusTarget("problems");
    selectSection("overview");
  };

  const syncDockBadge = () => {
    host.syncChrome({
      windowVisible: untracked(isWindowVisible),
      dockBadgeCount: untracked(needsMe.waitsCount),
    });
  };
  const cancelPendingMemoryReclaim = () => {
    if (memoryReclaimTimer) {
      clearTimeout(memoryReclaimTimer);
      memoryReclaimTimer = null;
    }
  };

  const hideMainWindowToTray = () => {
    markOverviewVisitedIfActive();
    suppressedToastStores.add(toastSuppressionToken);
    setToastSuppressed(true);
    isWindowVisible.set(false);
    daemon.setUiVisible(false);
    syncDockBadge();
    void panels.disposeNonDetached();
    cancelPendingMemoryReclaim();
    memoryReclaimTimer = setTimeout(() => {
      memoryReclaimTimer = null;
      if (!untracked(isWindowVisible) && !disposed) {
        daemon.reclaimMemory();
      }
    }, MEMORY_RECLAIM_DELAY_MS);
  };

  const syncAfterWindowReopen = async () => {
    const dirty = invalidationBus.consumeBackgroundDirtyFlags();
    const wsId = untracked(activeWorkspaceId);
    const tasks: Promise<unknown>[] = [];

    if (dirty.workspaceAll && wsId) {
      tasks.push(
        invalidationBus.invalidateWorkspaceBundle({ reason: "workspace_changed", workspaceId: wsId }),
        catalog.refreshModels(wsId),
        catalog.refreshSecrets(wsId),
      );
    } else {
      if (wsId) {
        if (dirty.workflows) tasks.push(wqe.refreshWorkflows(wsId));
        if (dirty.tools) tasks.push(catalog.refreshTools(wsId));
        if (dirty.knowledgeGaps) tasks.push(wqe.refreshKnowledgeGaps(wsId));
        if (dirty.services) tasks.push(catalog.refreshServices(wsId));
        if (dirty.workflows || dirty.tools) {
          tasks.push(wqe.refreshActiveWorkflowDiagnostics(wsId));
        }
        if (untracked(panels.isRightPanelVisible)) {
          const activePanel = untracked(panels.activePanelName);
          if (activePanel && !untracked(() => panels.panelSnapshot(activePanel, wsId))) {
            tasks.push(panels.mount(activePanel, wsId));
          }
        }
      }
      if (dirty.stats) tasks.push(catalog.refreshStats());
      if (dirty.schedules) tasks.push(catalog.refreshSchedules(wsId));
      if (dirty.overviewProblems) tasks.push(catalog.refreshOverviewProblems());
    }
    if (dirty.approvals) tasks.push(refreshApprovals());
    if (dirty.humanInputs) tasks.push(refreshHumanInputs());
    if (dirty.sessions) tasks.push(refreshSessions());
    if (dirty.health) tasks.push(catalog.refreshHealth());
    if (dirty.overviewSince) tasks.push(catalog.refreshOverviewSince());

    if (dirty.watchedTrace) {
      const selTid = untracked(selectedTraceId);
      const liveTid = untracked(workflowLiveTraceId);
      if (selTid) tasks.push(fetchDetail(selTid));
      if (liveTid && liveTid !== selTid) tasks.push(fetchDetail(liveTid));
    }

    if (tasks.length > 0) {
      await Promise.allSettled(tasks);
    }
  };

  const revealMainWindow = () => {
    cancelPendingMemoryReclaim();
    suppressedToastStores.delete(toastSuppressionToken);
    setToastSuppressed(suppressedToastStores.size > 0);
    const wasHidden = !untracked(isWindowVisible);
    isWindowVisible.set(true);
    daemon.setUiVisible(true);
    syncDockBadge();
    host.focusWindow("main");
    if (wasHidden) {
      void syncAfterWindowReopen();
    }
  };

  // ── Incoming Event Handling (Foreground vs Background Deferral) ──
  const scheduleWatchedRefreshIfAny = (traceId: string, delayMs: number, immediateIfFinished = false) => {
    if (!traceId) return;
    if (!untracked(isWindowVisible)) {
      invalidationBus.backgroundDirty.watchedTrace = true;
      return;
    }
    const isSel = untracked(selectedTraceId) === traceId;
    const isLive = untracked(workflowLiveTraceId) === traceId;
    const isObserved = runObserverRegistry.hasActiveObserver(traceId);
    if (!isSel && !isLive && !isObserved) return;

    const runRefresh = () => {
      runObserverRegistry.notifyTraceNeedsRefresh(traceId);
      if (untracked(selectedTraceId) === traceId) void fetchDetail(traceId).catch(() => {});
      if (untracked(workflowLiveTraceId) === traceId) void refreshWorkflowLiveDetail(traceId);
    };

    if (immediateIfFinished || delayMs <= 0) {
      trayTracker.clearWatchedTraceRefresh(traceId);
      runRefresh();
    } else {
      trayTracker.scheduleWatchedTraceRefresh(traceId, delayMs, runRefresh);
    }
  };

  const handleIncomingEvent = (evt: RunEvent): void => {
    if (disposed) return;
    const visible = untracked(isWindowVisible);
    const activeWs = untracked(activeWorkspaceId);

    switch (evt.event) {
      case "run_started": {
        const run = evt.data.run;
        trayTracker.upsertLiveRun(run);
        if (visible) {
          invalidationBus.scheduleVisibleRefresh({ sessions: true, stats: true });
          scheduleWatchedRefreshIfAny(run.trace_id, 150);
        } else {
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.stats = true;
        }
        return;
      }

      case "step_started": {
        if (visible) {
          scheduleWatchedRefreshIfAny(evt.data.trace_id, 180);
        } else {
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "step_stream_delta": {
        if (visible) {
          trayTracker.appendStreamDelta(evt.data.trace_id, evt.data.delta);
        }
        return;
      }

      case "step_finished": {
        if (visible) {
          scheduleWatchedRefreshIfAny(evt.data.trace_id, 120);
        } else {
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "approval_requested": {
        const apr = evt.data.approval;
        approvals.update((prev) => [
          apr,
          ...prev.filter((item) => item.approval_id !== apr.approval_id),
        ]);
        trayTracker.notifyPendingApproval(apr);
        syncDockBadge();
        if (visible) {
          scheduleWatchedRefreshIfAny(apr.trace_id, 80);
          invalidationBus.scheduleVisibleRefresh({
            sessions: true,
            stats: true,
            overviewProblems: true,
          });
        } else {
          invalidationBus.backgroundDirty.approvals = true;
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.stats = true;
          invalidationBus.backgroundDirty.overviewProblems = true;
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "approval_resolved": {
        const apr = evt.data.approval;
        approvals.update((prev) => prev.filter((item) => item.approval_id !== apr.approval_id));
        const hasOtherWaits =
          untracked(approvals).some((a) => a.trace_id === apr.trace_id) ||
          untracked(humanInputs).some((h) => h.trace_id === apr.trace_id);
        if (!hasOtherWaits) {
          trayTracker.closeGateNotification(apr.trace_id);
        }
        syncDockBadge();
        if (apr.status === "expired" && apr.decided_by === "system:timeout") {
          trayTracker.notifyApprovalExpired(apr);
        }
        if (apr.status === "approved" && apr.tool_name === "candidate.promote") {
          void invalidationBus.invalidateWorkspaceBundle({
            reason: "candidate_promoted",
            workspaceId: apr.workspace_id,
          });
        }
        if (visible) {
          scheduleWatchedRefreshIfAny(apr.trace_id, 80);
          invalidationBus.scheduleVisibleRefresh({
            sessions: true,
            stats: true,
            overviewProblems: true,
            overviewSince: true,
          });
        } else {
          invalidationBus.backgroundDirty.approvals = true;
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.overviewProblems = true;
          invalidationBus.backgroundDirty.overviewSince = true;
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "human_input_requested": {
        const req = evt.data;
        humanInputs.update((prev) => [
          req,
          ...prev.filter((item) => item.request_id !== req.request_id),
        ]);
        trayTracker.notifyPendingHumanInput(req);
        syncDockBadge();
        if (visible) {
          scheduleWatchedRefreshIfAny(req.trace_id, 80);
          invalidationBus.scheduleVisibleRefresh({
            sessions: true,
            stats: true,
            overviewProblems: true,
          });
        } else {
          invalidationBus.backgroundDirty.humanInputs = true;
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.stats = true;
          invalidationBus.backgroundDirty.overviewProblems = true;
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "human_input_resolved": {
        const { request_id, trace_id } = evt.data;
        humanInputs.update((prev) => prev.filter((item) => item.request_id !== request_id));
        const hasOtherWaits =
          untracked(approvals).some((a) => a.trace_id === trace_id) ||
          untracked(humanInputs).some((h) => h.trace_id === trace_id);
        if (!hasOtherWaits) {
          trayTracker.closeGateNotification(trace_id);
        }
        syncDockBadge();
        if (visible) {
          scheduleWatchedRefreshIfAny(trace_id, 80);
          invalidationBus.scheduleVisibleRefresh({ sessions: true, stats: true });
        } else {
          invalidationBus.backgroundDirty.humanInputs = true;
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.watchedTrace = true;
        }
        return;
      }

      case "run_recovered": {
        if (visible) {
          scheduleWatchedRefreshIfAny(evt.data.trace_id, 80);
          invalidationBus.scheduleVisibleRefresh({ overviewSince: true, sessions: true });
        } else {
          invalidationBus.backgroundDirty.watchedTrace = true;
          invalidationBus.backgroundDirty.overviewSince = true;
          invalidationBus.backgroundDirty.sessions = true;
        }
        return;
      }

      case "run_finished": {
        const { run, autorun_streak } = evt.data;
        trayTracker.upsertLiveRun(run, { autorunStreak: autorun_streak });
        if (run.conversation_key) {
          wqe.bumpConversationRevision();
        }
        if (visible) {
          scheduleWatchedRefreshIfAny(run.trace_id, 0, true);
          invalidationBus.scheduleVisibleRefresh({
            sessions: true,
            stats: true,
            schedules: true,
            overviewProblems: true,
            overviewSince: true,
            workflowsWs: run.workspace_id === activeWs ? activeWs : undefined,
            knowledgeGapsWs: run.workspace_id === activeWs ? activeWs : undefined,
          });
        } else {
          invalidationBus.backgroundDirty.sessions = true;
          invalidationBus.backgroundDirty.stats = true;
          invalidationBus.backgroundDirty.schedules = true;
          invalidationBus.backgroundDirty.overviewProblems = true;
          invalidationBus.backgroundDirty.overviewSince = true;
          invalidationBus.backgroundDirty.watchedTrace = true;
          if (run.workspace_id === activeWs) {
            invalidationBus.backgroundDirty.workflows = true;
            invalidationBus.backgroundDirty.knowledgeGaps = true;
          }
        }
        return;
      }

      case "autorun_state_changed": {
        const { workspace_id, workflow_name, state } = evt.data;
        wqe.applyAutorunStateEvent(workspace_id, workflow_name, state);
        if (visible) {
          invalidationBus.scheduleVisibleRefresh({
            schedules: true,
            overviewProblems: true,
            overviewSince: true,
          });
        } else {
          invalidationBus.backgroundDirty.schedules = true;
          invalidationBus.backgroundDirty.overviewProblems = true;
          invalidationBus.backgroundDirty.overviewSince = true;
        }
        return;
      }

      case "mcp_status_changed": {
        if (evt.data.workspace_id === activeWs) {
          catalog.setMcpServers(evt.data.servers ?? []);
        }
        invalidationBus.scheduleMcpOrPeerRefresh(evt.data.workspace_id);
        return;
      }

      case "a2a_peer_status_changed": {
        if (evt.data.workspace_id === activeWs) {
          catalog.setA2aPeers(evt.data.peers ?? []);
        }
        invalidationBus.scheduleMcpOrPeerRefresh(evt.data.workspace_id);
        return;
      }

      case "workspace_changed": {
        invalidationBus.scheduleWorkspaceChanged(evt.data.workspace_id);
        void widgets.refresh();
        return;
      }

      case "panel_updated": {
        panels.handlePanelUpdated(
          evt.data.workspace_id,
          evt.data.panel_name,
          evt.data.revision,
        );
        return;
      }

      case "panel_disposed": {
        panels.handlePanelDisposed(evt.data.workspace_id, evt.data.panel_name);
        return;
      }

      case "widget_updated": {
        void widgets.refresh();
        return;
      }

      case "service_status_changed": {
        if (evt.data.workspace_id === activeWs) {
          if (visible) {
            void catalog.refreshServices(activeWs);
          } else {
            invalidationBus.backgroundDirty.services = true;
          }
        }
        return;
      }
    }
  };

  // ── Preferences Wiring & Host Subscription ──
  const disposePrefsReset = setPreferencesResetListener(() => {
    const activeWs = untracked(activeWorkspaceId);
    batch(() => {
      sidebarOpen.set(true);
      panels.resetToDefaultPreferences();
      sessionWorkspaceFilter.set("all");
      sessionWorkflowFilter.set("all");
      sessionStatusFilter.set("all");
      sessionSourceFilter.set("all");
      runsOriginFilter.set("all");
      runsIncludeDebug.set(false);
      sessionHideEmpty.set(false);
      sessionSinceFilter.set(null);
      sessionCatchUpFilter.set(false);
      sessionsPageLimit.set(100);
      sessionsHasMore.set(false);
      wqe.setDirectoryFilter("all");
      catalog.setToolsTab("tools");
      catalog.setStatsRangeSignalDirect("7d");
      catalog.setStatsScopeSignalDirect("all");
    });
    void refreshSessions();
    void catalog.refreshStats();
    void catalog.refreshSchedules();
    void catalog.refreshOverviewProblems();
    void catalog.refreshOverviewSince();
    if (activeWs) {
      void panels.syncWorkbenchContext(activeWs);
    }
  });

  const disposePrefsSaver = setPreferencesFileSaver(async (payload) => {
    if (disposed) return;
    await daemon.call("system.preferencesSave", payload);
  });

  const handleHostEvent = (ev: DesktopHostEvent) => {
    if (disposed) return;
    if (ev.kind === "reopen") {
      revealMainWindow();
      return;
    }
    if (ev.kind === "quit_request") {
      void shutdownAndQuit();
      return;
    }
    if (ev.kind === "quit") {
      cancelPendingMemoryReclaim();
      void daemon.shutdown();
      return;
    }
    if (ev.kind === "url_open") {
      const parsed = parseMarkletDeepLink(ev.url);
      if (!parsed) return;
      revealMainWindow();
      void handleParsedDeepLink(parsed);
      return;
    }
    if (ev.kind === "notification_press") {
      revealMainWindow();
      if (ev.id.startsWith("trace:")) {
        const tid = ev.id.slice(6);
        if (tid) void openRunDetail(tid);
      } else if (ev.id.startsWith("suspend:")) {
        const rest = ev.id.slice(8);
        const sep = rest.indexOf(":");
        if (sep > 0) {
          void openWorkflowEditor(rest.slice(sep + 1), rest.slice(0, sep));
        }
      } else if (ev.id.startsWith("apr-expired:")) {
        selectSection("overview");
      }
    }
  };

  const flushAndStopDaemon = async () => {
    markOverviewVisitedIfActive();
    cancelPendingMemoryReclaim();
    try {
      await flushPreferencesSave();
    } catch {
      // Best-effort preferences flush before shutdown/restart
    }
    try {
      await daemon.shutdown();
    } catch {
      // Best-effort engine shutdown
    }
  };

  const shutdownAndQuit = async () => {
    if (disposed) return;
    await flushAndStopDaemon();
    host.quitApp();
  };

  const updater = createUpdaterFacet({
    updater: updaterPort,
    host,
    now,
    prepareForRestart: flushAndStopDaemon,
    isDisposed: () => disposed,
  });

  const widgets = createWidgetsFacet({ daemon });

  const handleParsedDeepLink = async (parsed: NonNullable<ReturnType<typeof parseMarkletDeepLink>>) => {
    const switchWsIfRegistered = async (wsId: string | null) => {
      if (!wsId) return;
      if (untracked(workspaces).some((w) => w.id === wsId) && wsId !== untracked(activeWorkspaceId)) {
        await selectWorkspace(wsId);
      }
    };

    switch (parsed.kind) {
      case "quick_run": {
        await openQuickRunModal({
          workflow: parsed.params.workflow,
          workspace: parsed.params.workspace,
          input: parsed.params.input,
          autoFillClipboard: parsed.params.clipboard,
        });
        return;
      }
      case "overview": {
        await switchWsIfRegistered(parsed.workspace);
        if (parsed.focus) {
          catalog.setOverviewFocusTarget(parsed.focus);
        }
        selectSection("overview");
        return;
      }
      case "runs": {
        await switchWsIfRegistered(parsed.workspace);
        if (parsed.traceId) {
          await openRunDetail(parsed.traceId);
        } else {
          selectSection("sessions");
        }
        return;
      }
      case "workflows": {
        if (parsed.workflow) {
          await openWorkflowEditor(parsed.workflow, parsed.workspace ?? undefined);
        } else {
          await switchWsIfRegistered(parsed.workspace);
          selectSection("workflows");
        }
        return;
      }
      case "panel": {
        await switchWsIfRegistered(parsed.workspace);
        if (!panels.isPanelCapableSection(untracked(activeSection))) {
          selectSection("overview");
        }
        await panels.openOrFocusPanel(parsed.panelName, parsed.workspace ?? untracked(activeWorkspaceId));
        return;
      }
      case "settings": {
        if (parsed.tab === "customize") {
          setCustomizeTabActive(true);
        } else {
          setCustomizeTabActive(false);
          settingsTab.set(parsed.tab);
        }
        selectSection("settings");
        return;
      }
    }
  };

  // ── Bootstrap ──
  const boot = async () => {
    if (bootPromise) return bootPromise;
    bootPromise = (async () => {
      bootError.set(null);
      try {
        const ns = daemon.storageNamespace();
        setI18nStorageNamespace(ns);
        setPrefsStorageNamespace(ns);
        await Promise.all([initPreferences(), initUserPreferences()]);
      } catch {
        // Continue with defaults if storage init fails
      }

      if (!unsubDaemon) {
        unsubDaemon = daemon.subscribe((evt) => handleIncomingEvent(evt));
      }
      if (!unsubHost) {
        unsubHost = host.subscribe(handleHostEvent);
      }

      try {
        const payload = await daemon.bootstrap();
        const fallbackPrefsPath = payload.markletHome
          ? `${payload.markletHome}/config/preferences.yaml`
          : "";
        const hydrated = hydratePreferencesFromFile(
          payload.preferences ?? undefined,
          Boolean(payload.preferencesExists),
          payload.preferencesPath || fallbackPrefsPath,
        );

        const wsList = payload.workspaces ?? [];
        const preferredWs = hydrated?.active_workspace_id?.trim() || "";
        const initialWs =
          wsList.find((w) => w.id === preferredWs)?.id || wsList[0]?.id || "";
        const inferredWsRoot = inferDefaultWorkspacesDir(payload.markletHome, wsList);
        const resolvedWsFilter =
          hydrated.sessions_workspace_filter === "all" ||
          wsList.some((w) => w.id === hydrated.sessions_workspace_filter)
            ? hydrated.sessions_workspace_filter
            : "all";

        batch(() => {
          daemonUrl.set(payload.daemonUrl || "");
          markletHome.set(payload.markletHome || "");
          if (inferredWsRoot) {
            defaultWorkspacesDir.set(inferredWsRoot);
          }
          daemonMode.set(payload.mode || "in_process");
          if (payload.health) {
            catalog.setHealthDirect(payload.health);
          }
          workspaces.set(wsList);
          activeWorkspaceId.set(initialWs);
          approvals.set(payload.pendingApprovals ?? []);
          humanInputs.set(payload.pendingHumanInputs ?? []);

          if (typeof hydrated.sidebar_open === "boolean") {
            sidebarOpen.set(hydrated.sidebar_open);
          }
          panels.hydrateFromPreferences({
            panelColumnOpen: hydrated.panel_column_open,
            panelColumnWidth: hydrated.panel_column_width,
            detachedPanels: hydrated.detached_panels?.map((d) => ({
              workspaceId: d.workspace_id,
              panelName: d.panel_name,
              alwaysOnTop: Boolean(d.always_on_top),
            })),
          });
          if (hydrated.stats_range) {
            catalog.setStatsRangeSignalDirect(hydrated.stats_range as StatsRangePref);
          }
          if (hydrated.stats_scope) {
            catalog.setStatsScopeSignalDirect(hydrated.stats_scope as StatsScopePref);
          }
          sessionWorkspaceFilter.set(resolvedWsFilter);
          if (hydrated.sessions_status_filter) {
            sessionStatusFilter.set(hydrated.sessions_status_filter);
          }
          if (hydrated.sessions_source_filter) {
            sessionSourceFilter.set(hydrated.sessions_source_filter);
          }
          if (typeof hydrated.sessions_hide_empty === "boolean") {
            sessionHideEmpty.set(hydrated.sessions_hide_empty);
          }
          if (!sectionSelectedBeforeBoot && hydrated.default_home_tab) {
            activeSection.set(hydrated.default_home_tab);
          }
          booted.set(true);
        });

        await catalog.refreshHealth();
        if (initialWs) {
          await invalidationBus.invalidateWorkspaceBundle({
            reason: "select_workspace",
            workspaceId: initialWs,
          });
        }
        await panels.restorePersistedDetached(new Set(wsList.map((w) => w.id)));
        await Promise.allSettled([
          refreshSessions(),
          catalog.refreshStats(),
          catalog.refreshOverviewProblems(),
          catalog.refreshOverviewSince(),
          catalog.refreshNetworks(),
          catalog.refreshNodeIdentity(),
          catalog.refreshStorageStats(),
          panels.fetchMarkletEnvDts(),
          widgets.refresh(),
        ]);
        const activeStats = untracked(catalog.statsOverview);
        if (activeStats?.active_runs) {
          trayTracker.syncTraySnapshotFromStats(activeStats.active_runs);
        }
        syncDockBadge();
        updater.scheduleStartupCheck();
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        bootError.set(msg);
        pushToast({
          title: "Bootstrap failed",
          description: msg,
          tone: "danger",
        });
      }
    })();
    return bootPromise;
  };

  const dispose = () => {
    if (disposed) return;
    disposed = true;
    if (suppressedToastStores.delete(toastSuppressionToken)) {
      setToastSuppressed(suppressedToastStores.size > 0);
    }
    cancelPendingMemoryReclaim();
    unsubDaemon?.();
    unsubDaemon = null;
    unsubHost?.();
    unsubHost = null;
    disposePrefsReset();
    disposePrefsSaver();
    invalidationBus.dispose();
    updater.dispose();
    trayTracker.dispose();
    panels.dispose();
    catalog.dispose();
    runObserverRegistry.dispose();
    conversationRegistry.dispose();
  };

  return {
    daemon,
    host,
    now,

    booted: booted as Accessor<boolean>,
    bootError: bootError as Accessor<string | null>,
    daemonUrl: daemonUrl as Accessor<string>,
    markletHome: markletHome as Accessor<string>,
    daemonMode: daemonMode as Accessor<"in_process" | "external">,

    boot,
    handleIncomingEvent,
    consumeBackgroundDirtyFlags: (): BackgroundDirtyFlags =>
      invalidationBus.consumeBackgroundDirtyFlags(),
    dispose,

    workspaces: {
      items: workspaces as Accessor<WorkspaceRecord[]>,
      activeWorkspaceId: activeWorkspaceId as Accessor<string>,
      activeWorkspace: computed(
        () => workspaces().find((w) => w.id === activeWorkspaceId()) ?? null,
      ),
      defaultWorkspacesDir: defaultWorkspacesDir as Accessor<string>,
      refreshList: refreshWorkspacesList,
      select: selectWorkspace,
      create: createWorkspace,
      rename: renameWorkspace,
      remove: removeWorkspace,
      registerPath: registerWorkspacePath,
      pickAndAdd: pickAndAddWorkspace,
    },

    shell: {
      activeSection: activeSection as Accessor<AppSection>,
      settingsTab: settingsTab as Accessor<SettingsTab>,
      sidebarOpen: sidebarOpen as Accessor<boolean>,
      isWindowVisible: isWindowVisible as Accessor<boolean>,
      isNewWorkspaceModalOpen: newWorkspaceModalOpen as Accessor<boolean>,
      isNewRunModalOpen: newRunModalOpen as Accessor<boolean>,
      isCommandPaletteOpen: commandPaletteOpen as Accessor<boolean>,
      isAboutModalOpen: aboutModalOpen as Accessor<boolean>,
      quickRunLaunchIntent: quickRunLaunchIntent as Accessor<QuickRunLaunchIntent | null>,
      lastQuickRunWorkflow: lastQuickRunWorkflow as Accessor<string | null>,
      isRunDetailOpen: runDetailOpen as Accessor<boolean>,

      selectSection,
      setSettingsTab: (tab: SettingsTab) => settingsTab.set(tab),
      setSidebarOpen: (open: boolean) => {
        sidebarOpen.set(open);
        savePersistedSidebarOpen(open);
      },
      setNewWorkspaceModalOpen: (open: boolean) => newWorkspaceModalOpen.set(open),
      setNewRunModalOpen: (open: boolean) => newRunModalOpen.set(open),
      setCommandPaletteOpen: (open: boolean) => commandPaletteOpen.set(open),
      setAboutModalOpen: (open: boolean) => aboutModalOpen.set(open),
      setLastQuickRunWorkflow: (wfName: string | null) => lastQuickRunWorkflow.set(wfName),
      openQuickRunModal,
      openRunDetail,
      closeRunDetail,
      openWorkflowEditor,
      openWorkflowRunHistory,
      openRunsSinceLastVisit,
      openOverviewProblems,
      hideMainWindowToTray,
      revealMainWindow,
      syncAfterWindowReopen,
      cancelPendingMemoryReclaim,
      markOverviewVisitedIfActive,
      shutdownAndQuit,
      consumeBackgroundDirtyFlags: (): BackgroundDirtyFlags =>
        invalidationBus.consumeBackgroundDirtyFlags(),
    },

    runs: {
      sessions: sessions as Accessor<SessionSummary[]>,
      runs: runs as Accessor<RunRecord[]>,
      sessionsLoading: sessionsLoading as Accessor<boolean>,
      sessionsHasMore: sessionsHasMore as Accessor<boolean>,
      approvals: approvals as Accessor<ApprovalRequestRecord[]>,
      humanInputs: humanInputs as Accessor<HumanInputRequestRecord[]>,
      selectedTraceId: selectedTraceId as Accessor<string | null>,
      selectedDetail: computed(() => {
        const tid = selectedTraceId();
        return tid ? detailsByTrace()[tid] ?? null : null;
      }),
      workflowLiveTraceId: workflowLiveTraceId as Accessor<string | null>,
      workflowLiveDetail: computed(() => {
        const tid = workflowLiveTraceId();
        return tid ? detailsByTrace()[tid] ?? null : null;
      }),
      liveRunRecords: trayTracker.liveRunRecords,
      trayMaturedTraceIds: trayTracker.trayMaturedTraceIds,
      sessionWorkspaceFilter: sessionWorkspaceFilter as Accessor<string>,
      sessionWorkflowFilter: sessionWorkflowFilter as Accessor<string>,
      sessionStatusFilter: sessionStatusFilter as Accessor<string>,
      sessionSourceFilter: sessionSourceFilter as Accessor<string>,
      runsOriginFilter: runsOriginFilter as Accessor<string>,
      runsIncludeDebug: runsIncludeDebug as Accessor<boolean>,
      sessionHideEmpty: sessionHideEmpty as Accessor<boolean>,
      sessionSinceFilter: sessionSinceFilter as Accessor<string | null>,
      sessionCatchUpFilter: sessionCatchUpFilter as Accessor<boolean>,
      sessionSearchQuery: sessionSearchQuery as Accessor<string>,
      getStreamingText: trayTracker.getStreamingText,

      observe: (
        traceIdAccessor: Accessor<string | null>,
        observeOpts?: RunObserveOptions,
      ): RunObserver => runObserverRegistry.observe(traceIdAccessor, observeOpts),
      refreshSessions,
      loadMoreSessions,
      setSessionFilters,
      setSearchQuery: (q: string) => {
        sessionSearchQuery.set(q);
        sessionsPageLimit.set(100);
      },
      setRunsOriginFilter,
      selectTrace,
      fetchDetail,
      refreshWorkflowLiveDetail,
      startRun,
      cancelRun,
      refreshApprovals,
      decideApproval,
      refreshHumanInputs,
      submitHumanInput,
    },

    needsMe,

    conversations: {
      open: (targetAccessor: Accessor<ConversationTarget | null>): ConversationSession =>
        conversationRegistry.open(targetAccessor),
      fetch: async (
        workflowName: string,
        key: string,
        wsId: string = untracked(activeWorkspaceId),
      ) => daemon.call("conversations.get", { workspaceId: wsId, workflowName, key }),
      remove: async (
        workflowName: string,
        key: string,
        wsId: string = untracked(activeWorkspaceId),
      ) => daemon.call("conversations.delete", { workspaceId: wsId, workflowName, key }),
    },

    workflows: {
      items: wqe.workflows,
      selectedWorkflowName: wqe.selectedWorkflowName,
      isEditorOpen: wqe.isEditorOpen,
      selectedWorkflow: wqe.selectedWorkflow,
      diagnostics: wqe.workflowDiagnostics,
      draft: wqe.workflowDraft,
      setDraft: wqe.setWorkflowDraft,
      editorLocal: wqe.editorLocal,
      directoryFilter: wqe.directoryFilter,
      setDirectoryFilter: wqe.setDirectoryFilter,
      paneTab: wqe.paneTab,
      setPaneTab: wqe.setPaneTab,
      chooserOpen: wqe.chooserOpen,
      setChooserOpen: wqe.setChooserOpen,
      conversationRevision: wqe.conversationRevision,
      bumpConversationRevision: wqe.bumpConversationRevision,
      autorunSkips: wqe.autorunSkips,

      refresh: wqe.refreshWorkflows,
      open: wqe.openWorkflow,
      closeEditor: wqe.closeWorkflowEditor,
      validateDraft: wqe.validateWorkflowDraft,
      create: wqe.createWorkflow,
      save: wqe.saveWorkflow,
      remove: wqe.deleteWorkflow,
      toggleSchedule: wqe.toggleWorkflowSchedule,
      resumeAutorun: wqe.resumeWorkflowAutorun,
      fetchAutorunSkips: wqe.fetchAutorunSkips,
      triggersFor: wqe.triggersFor,
    },

    catalog,

    quality: {
      testSuites: wqe.testSuites,
      testDiagnostics: wqe.testDiagnostics,
      testResultsByKey: wqe.testResultsByKey,
      lastTestRunSummary: wqe.lastTestRunSummary,
      isTestsRunning: wqe.isTestsRunning,
      refreshWorkspaceTests: wqe.refreshWorkspaceTests,
      runWorkflowTests: wqe.runWorkflowTests,
      saveRunAsTestCase: wqe.saveRunAsTestCase,

      evalSuites: wqe.evalSuites,
      evalDiagnostics: wqe.evalDiagnostics,
      evalRunsByWorkflow: wqe.evalRunsByWorkflow,
      getEvalRunsForWorkflow: wqe.getEvalRunsForWorkflow,
      isEvalsRunning: wqe.isEvalsRunning,
      refreshWorkspaceEvals: wqe.refreshWorkspaceEvals,
      refreshEvalResults: wqe.refreshEvalResults,
      runWorkflowEvals: wqe.runWorkflowEvals,
      saveRunAsEvalCase: wqe.saveRunAsEvalCase,

      feedbackByRunId: wqe.feedbackByRunId,
      getFeedbackForRun: wqe.getFeedbackForRun,
      refreshRunFeedback: wqe.refreshRunFeedback,
      submitRunFeedback: wqe.submitRunFeedback,

      knowledgeGaps: wqe.knowledgeGaps,
      isKnowledgeGapsLoading: wqe.isKnowledgeGapsLoading,
      refreshKnowledgeGaps: wqe.refreshKnowledgeGaps,
      dismissKnowledgeGap: wqe.dismissKnowledgeGap,
    },

    evolution: {
      evolveDialogOpen: wqe.evolveDialogOpen,
      evolveLaunchIntent: wqe.evolveLaunchIntent,
      revisionsDialogOpen: wqe.revisionsDialogOpen,
      revisionsLaunchIntent: wqe.revisionsLaunchIntent,
      revisions: wqe.revisions,
      isRevisionsLoading: wqe.isRevisionsLoading,
      selectedRevisionDetail: wqe.selectedRevisionDetail,
      stagedRevertCandidate: wqe.stagedRevertCandidate,

      openEvolveDialog: wqe.openEvolveDialog,
      closeEvolveDialog: wqe.closeEvolveDialog,
      evolveWorkflow: wqe.evolveWorkflow,
      fetchCandidate: wqe.fetchCandidate,
      discardCandidate: wqe.discardCandidate,
      promoteCandidate: wqe.promoteCandidate,
      fetchRemoteEvolutionContext: wqe.fetchRemoteEvolutionContext,
      openRevisionsDialog: wqe.openRevisionsDialog,
      closeRevisionsDialog: wqe.closeRevisionsDialog,
      refreshRevisions: wqe.refreshRevisions,
      fetchRevisionDetail: wqe.fetchRevisionDetail,
      createRevisionSnapshot: wqe.createRevisionSnapshot,
      stageRevisionRevert: wqe.stageRevisionRevert,
    },

    panels,
    updater,
    widgets,
  };
}

export type WorkbenchStore = ReturnType<typeof createWorkbenchStore>;

export const WorkbenchContext = context<WorkbenchStore | null>(null);

export function useWorkbenchStore(): WorkbenchStore {
  const store = WorkbenchContext();
  if (!store) {
    throw new Error("useWorkbenchStore() must be used inside <WorkbenchContext.Provider>");
  }
  return store;
}
