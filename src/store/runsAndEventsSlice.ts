import { batch, Notifications, untracked } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { L } from "../lib/i18n";
import { getNotificationPrefs, savePersistedSessionFilters } from "../lib/preferences";
import { isTerminalRunStatus } from "../lib/statusFormat";
import {
  planApprovalExpiredNotification,
  planApprovalNotification,
  planFailureNotification,
  planHumanInputNotification,
  type SystemNotificationPlan,
} from "../lib/systemNotifications";
import { dismissToast, pushToast } from "../ui";
import { refreshActors, refreshConnections, refreshWorkspaceConfig } from "./connectionsSlice";
import {
  refreshKnowledgeGaps,
  refreshRunFeedback,
  refreshWorkspaceEvals,
} from "./evalsAndFeedbackSlice";
import {
  clearDisposedPanelSnapshot,
  fetchPanelSnapshot,
  getPanelSnapshot,
  isPanelDetached,
  refreshPanels,
  reloadPanel,
} from "./panelsSlice";
import { refreshTools } from "./registrySlice";
import {
  refreshHealth,
  refreshOverviewProblems,
  refreshOverviewSince,
  refreshSchedules,
  refreshServices,
  refreshStats,
} from "./schedulesAndSystemSlice";
import {
  apiJson,
  appendStreamingText,
  clearStreamingText,
  getActiveWorkspaceId,
  getPendingApprovals,
  getPendingAttentionCount,
  getPendingHumanInputs,
  getRunsIncludeDebug,
  getRunsOriginFilter,
  getScheduleStatuses,
  getSelectedTraceId,
  getSessionCatchUpFilter,
  getSessionHideEmpty,
  getSessionSearchQuery,
  getSessionsHasMore,
  getSessionSinceFilter,
  getSessionsPageLimit,
  getSessionSourceFilter,
  getSessionStatusFilter,
  getSessionWorkflowFilter,
  getSessionWorkspaceFilter,
  getWorkflowLiveTraceId,
  getWorkflows,
  isWindowVisible,
  pruneStreamingText,
  setStreamingText,
  storeSignals,
  updateDockBadge,
} from "./state";
import type {
  Actor,
  ApprovalRequestRecord,
  AutorunStreakTransition,
  HumanInputRequestRecord,
  RunDetail,
  RunEvent,
  RunOrigin,
  RunRecord,
  SessionSummary,
  WorkflowAutorunState,
} from "./types";
import {
  openWorkflow,
  refreshActiveWorkflowDiagnostics,
  refreshWorkflows,
  refreshWorkspaceTests,
} from "./workflowsAndTestsSlice";

export interface BackgroundDirtyFlags {
  sessions: boolean;
  health: boolean;
  stats: boolean;
  schedules: boolean;
  overviewProblems: boolean;
  overviewSince: boolean;
  workflows: boolean;
  tools: boolean;
  knowledgeGaps: boolean;
  services: boolean;
  approvals: boolean;
  humanInputs: boolean;
  workspaceAll: boolean;
  watchedTrace: boolean;
}

export const TRAY_RUNNING_DELAY_MS = 1000;
const MAX_TERMINAL_LIVE_RUNS = 24;
const MAX_TERMINAL_TRAY_RUN_IDS = 256;
let notificationPermissionAsked = false;
const activeTrayRuns = new Map<
  string,
  { timer: ReturnType<typeof setTimeout> | null; matured: boolean; trackedAtMs: number }
>();
const terminalTrayRunIds = new Set<string>();
let sessionsFetchSeq = 0;
let mcpStatusRefreshTimer: ReturnType<typeof setTimeout> | null = null;
const watchedTraceTimers = new Map<string, ReturnType<typeof setTimeout>>();
const workspaceChangedTimers = new Map<string, ReturnType<typeof setTimeout>>();
let visibleEventRefreshTimer: ReturnType<typeof setTimeout> | null = null;
const visibleDirty = {
  sessions: false,
  health: false,
  stats: false,
  schedules: false,
  overviewProblems: false,
  overviewSince: false,
  workflowsWs: new Set<string>(),
  knowledgeGapsWs: new Set<string>(),
};
const backgroundDirty: BackgroundDirtyFlags = {
  sessions: false,
  health: false,
  stats: false,
  schedules: false,
  overviewProblems: false,
  overviewSince: false,
  workflows: false,
  tools: false,
  knowledgeGaps: false,
  services: false,
  approvals: false,
  humanInputs: false,
  workspaceAll: false,
  watchedTrace: false,
};

export function consumeBackgroundDirtyFlags(): BackgroundDirtyFlags {
  const snapshot: BackgroundDirtyFlags = { ...backgroundDirty };
  backgroundDirty.sessions = false;
  backgroundDirty.health = false;
  backgroundDirty.stats = false;
  backgroundDirty.schedules = false;
  backgroundDirty.overviewProblems = false;
  backgroundDirty.overviewSince = false;
  backgroundDirty.workflows = false;
  backgroundDirty.tools = false;
  backgroundDirty.knowledgeGaps = false;
  backgroundDirty.services = false;
  backgroundDirty.approvals = false;
  backgroundDirty.humanInputs = false;
  backgroundDirty.workspaceAll = false;
  backgroundDirty.watchedTrace = false;
  return snapshot;
}

function isTrayIgnoredOrigin(source?: string | null, originKind?: string | null): boolean {
  const kind = (originKind || source || "").trim().toLowerCase();
  return kind === "debug" || kind === "eval";
}

function publishTrayMaturedRuns() {
  const nextIds: string[] = [];
  for (const [traceId, entry] of activeTrayRuns) {
    if (entry.matured) nextIds.push(traceId);
  }
  const prev = untracked(storeSignals.trayMaturedTraceIds);
  const changed =
    prev.length !== nextIds.length || prev.some((id, idx) => id !== nextIds[idx]);
  if (changed) {
    storeSignals.trayMaturedTraceIds.set(nextIds);
  }
  if (untracked(storeSignals.hiddenRunningCount) !== nextIds.length) {
    storeSignals.hiddenRunningCount.set(nextIds.length);
  }
}

function rememberTerminalTrayRun(traceId: string) {
  if (!traceId) return;
  terminalTrayRunIds.delete(traceId);
  terminalTrayRunIds.add(traceId);
  while (terminalTrayRunIds.size > MAX_TERMINAL_TRAY_RUN_IDS) {
    const oldest = terminalTrayRunIds.values().next().value;
    if (oldest === undefined) break;
    terminalTrayRunIds.delete(oldest);
  }
}

export function trackTrayRunStarted(
  run: Pick<RunRecord, "trace_id" | "parent_trace_id" | "source" | "origin">,
  delayMs: number = TRAY_RUNNING_DELAY_MS,
) {
  if (!run.trace_id || run.parent_trace_id) return;
  if (isTrayIgnoredOrigin(run.source, run.origin?.kind)) return;
  if (terminalTrayRunIds.has(run.trace_id)) return;
  const existingLive = untracked(storeSignals.liveRunRecords)[run.trace_id];
  if (existingLive && isTerminalRunStatus(existingLive.status)) return;
  if (activeTrayRuns.has(run.trace_id)) return;

  const trackedAtMs = Date.now();
  const waitMs = Math.max(0, delayMs);
  if (waitMs === 0) {
    activeTrayRuns.set(run.trace_id, { timer: null, matured: true, trackedAtMs });
    publishTrayMaturedRuns();
    return;
  }

  const entry: {
    timer: ReturnType<typeof setTimeout> | null;
    matured: boolean;
    trackedAtMs: number;
  } = {
    timer: null,
    matured: false,
    trackedAtMs,
  };
  entry.timer = setTimeout(() => {
    entry.timer = null;
    if (activeTrayRuns.get(run.trace_id) !== entry) return;
    entry.matured = true;
    publishTrayMaturedRuns();
  }, waitMs);
  activeTrayRuns.set(run.trace_id, entry);
}

export function trackTrayRunFinished(traceId: string) {
  rememberTerminalTrayRun(traceId);
  const entry = activeTrayRuns.get(traceId);
  if (!entry) return;
  if (entry.timer) {
    clearTimeout(entry.timer);
    entry.timer = null;
  }
  activeTrayRuns.delete(traceId);
  if (entry.matured) {
    publishTrayMaturedRuns();
  }
}

export function reconcileTrayRunsWithHealth(
  activeRunsCount: number,
  fetchStartedAtMs: number,
) {
  if (activeRunsCount > 0 || activeTrayRuns.size === 0) return;
  for (const [traceId, entry] of [...activeTrayRuns.entries()]) {
    if (entry.trackedAtMs <= fetchStartedAtMs) {
      trackTrayRunFinished(traceId);
    }
  }
}

export function resetTrayRunTracking() {
  for (const entry of activeTrayRuns.values()) {
    if (entry.timer) {
      clearTimeout(entry.timer);
    }
  }
  activeTrayRuns.clear();
  terminalTrayRunIds.clear();
  if (untracked(storeSignals.trayMaturedTraceIds).length > 0) {
    storeSignals.trayMaturedTraceIds.set([]);
  }
  if (untracked(storeSignals.hiddenRunningCount) !== 0) {
    storeSignals.hiddenRunningCount.set(0);
  }
}

export function resetHiddenRunTracking() {
  if (mcpStatusRefreshTimer) {
    clearTimeout(mcpStatusRefreshTimer);
    mcpStatusRefreshTimer = null;
  }
  for (const timer of watchedTraceTimers.values()) {
    clearTimeout(timer);
  }
  watchedTraceTimers.clear();
  for (const timer of workspaceChangedTimers.values()) {
    clearTimeout(timer);
  }
  workspaceChangedTimers.clear();
  if (visibleEventRefreshTimer) {
    clearTimeout(visibleEventRefreshTimer);
    visibleEventRefreshTimer = null;
  }
  visibleDirty.sessions = false;
  visibleDirty.health = false;
  visibleDirty.stats = false;
  visibleDirty.schedules = false;
  visibleDirty.overviewProblems = false;
  visibleDirty.overviewSince = false;
  visibleDirty.workflowsWs.clear();
  visibleDirty.knowledgeGapsWs.clear();
}

function scheduleVisibleEventRefresh(opts: {
  sessions?: boolean;
  health?: boolean;
  stats?: boolean;
  schedules?: boolean;
  overviewProblems?: boolean;
  overviewSince?: boolean;
  workflowsWs?: string;
  knowledgeGapsWs?: string;
}) {
  if (opts.sessions) visibleDirty.sessions = true;
  if (opts.health) visibleDirty.health = true;
  if (opts.stats) visibleDirty.stats = true;
  if (opts.schedules) visibleDirty.schedules = true;
  if (opts.overviewProblems) visibleDirty.overviewProblems = true;
  if (opts.overviewSince) visibleDirty.overviewSince = true;
  if (opts.workflowsWs) visibleDirty.workflowsWs.add(opts.workflowsWs);
  if (opts.knowledgeGapsWs) visibleDirty.knowledgeGapsWs.add(opts.knowledgeGapsWs);

  if (visibleEventRefreshTimer) return;
  visibleEventRefreshTimer = setTimeout(() => {
    visibleEventRefreshTimer = null;
    if (!isDaemonConnected()) return;
    if (!untracked(isWindowVisible)) {
      if (visibleDirty.sessions) backgroundDirty.sessions = true;
      if (visibleDirty.health) backgroundDirty.health = true;
      if (visibleDirty.stats) backgroundDirty.stats = true;
      if (visibleDirty.schedules) backgroundDirty.schedules = true;
      if (visibleDirty.overviewProblems) backgroundDirty.overviewProblems = true;
      if (visibleDirty.overviewSince) backgroundDirty.overviewSince = true;
      if (visibleDirty.workflowsWs.has(getActiveWorkspaceId())) backgroundDirty.workflows = true;
      if (visibleDirty.knowledgeGapsWs.has(getActiveWorkspaceId())) {
        backgroundDirty.knowledgeGaps = true;
      }
      visibleDirty.sessions = false;
      visibleDirty.health = false;
      visibleDirty.stats = false;
      visibleDirty.schedules = false;
      visibleDirty.overviewProblems = false;
      visibleDirty.overviewSince = false;
      visibleDirty.workflowsWs.clear();
      visibleDirty.knowledgeGapsWs.clear();
      return;
    }

    const doSessions = visibleDirty.sessions;
    const doHealth = visibleDirty.health;
    const doStats = visibleDirty.stats;
    const doSchedules = visibleDirty.schedules;
    const doProblems = visibleDirty.overviewProblems;
    const doSince = visibleDirty.overviewSince;
    const wfWsList = [...visibleDirty.workflowsWs];
    const kgWsList = [...visibleDirty.knowledgeGapsWs];
    visibleDirty.sessions = false;
    visibleDirty.health = false;
    visibleDirty.stats = false;
    visibleDirty.schedules = false;
    visibleDirty.overviewProblems = false;
    visibleDirty.overviewSince = false;
    visibleDirty.workflowsWs.clear();
    visibleDirty.knowledgeGapsWs.clear();

    const activeWs = getActiveWorkspaceId();
    if (doSessions) void refreshSessions({ silent: true });
    if (doHealth) void refreshHealth();
    if (doStats) void refreshStats();
    if (doSchedules) void refreshSchedules();
    if (doProblems) void refreshOverviewProblems();
    if (doSince && untracked(storeSignals.section) === "overview") {
      void refreshOverviewSince();
    }
    for (const wsId of wfWsList) {
      if (wsId === activeWs) void refreshWorkflows(wsId);
    }
    for (const wsId of kgWsList) {
      if (wsId === activeWs) void refreshKnowledgeGaps(wsId);
    }
  }, 200);
}

function scheduleWorkspaceChangedRefresh(workspaceId: string) {
  const prev = workspaceChangedTimers.get(workspaceId);
  if (prev) clearTimeout(prev);
  const timer = setTimeout(() => {
    workspaceChangedTimers.delete(workspaceId);
    if (!isDaemonConnected()) return;
    if (!untracked(isWindowVisible)) {
      backgroundDirty.workflows = true;
      backgroundDirty.tools = true;
      backgroundDirty.schedules = true;
      backgroundDirty.stats = true;
      backgroundDirty.overviewProblems = true;
      backgroundDirty.knowledgeGaps = true;
      return;
    }
    if (workspaceId === getActiveWorkspaceId()) {
      void refreshWorkflows(workspaceId);
      void refreshTools(workspaceId);
      void refreshConnections(workspaceId).catch(() => {});
      void refreshActors(workspaceId).catch(() => {});
      void refreshWorkspaceConfig(workspaceId).catch(() => {});
      void refreshWorkspaceTests(workspaceId);
      void refreshWorkspaceEvals(workspaceId);
      void refreshKnowledgeGaps(workspaceId);
      void refreshActiveWorkflowDiagnostics(workspaceId);
      void refreshSchedules(workspaceId);
      void refreshServices(workspaceId);
      void refreshPanels(workspaceId).then((list) => {
        const activePanel = untracked(storeSignals.activePanelName);
        const entry = activePanel ? list.find((p) => p.name === activePanel) : null;
        if (activePanel && getPanelSnapshot(activePanel, workspaceId) && entry && !entry.mounted) {
          void reloadPanel(activePanel, workspaceId);
        }
        for (const p of list) {
          if (
            untracked(() => isPanelDetached(p.name, workspaceId)) &&
            getPanelSnapshot(p.name, workspaceId) &&
            !p.mounted
          ) {
            void reloadPanel(p.name, workspaceId);
          }
        }
      });
    } else if (untracked(storeSignals.detachedPanels).some((d) => d.workspaceId === workspaceId)) {
      void refreshPanels(workspaceId).then((list) => {
        for (const p of list) {
          if (
            untracked(() => isPanelDetached(p.name, workspaceId)) &&
            getPanelSnapshot(p.name, workspaceId) &&
            !p.mounted
          ) {
            void reloadPanel(p.name, workspaceId);
          }
        }
      });
    }
    void refreshStats();
    void refreshOverviewProblems();
  }, 300);
  workspaceChangedTimers.set(workspaceId, timer);
}

function scheduleMcpStatusRefresh(workspaceId: string) {
  if (mcpStatusRefreshTimer) {
    clearTimeout(mcpStatusRefreshTimer);
  }
  mcpStatusRefreshTimer = setTimeout(() => {
    mcpStatusRefreshTimer = null;
    if (!untracked(isWindowVisible)) {
      backgroundDirty.tools = true;
      backgroundDirty.workflows = true;
      backgroundDirty.health = true;
      return;
    }
    if (untracked(getActiveWorkspaceId) === workspaceId) {
      void refreshTools(workspaceId);
      void refreshWorkflows(workspaceId);
    }
    void refreshHealth();
  }, 120);
}

function recordLiveRun(run: RunRecord) {
  const selectedId = untracked(getSelectedTraceId);
  const liveId = untracked(getWorkflowLiveTraceId);
  storeSignals.liveRunRecords.update((prev) => {
    const next: Record<string, RunRecord> = {
      ...prev,
      [run.trace_id]: run,
    };
    const entries = Object.entries(next);
    if (entries.length <= MAX_TERMINAL_LIVE_RUNS) {
      return next;
    }
    const terminalEvictable: [string, RunRecord][] = [];
    for (const [id, rec] of entries) {
      if (isTerminalRunStatus(rec.status) && id !== selectedId && id !== liveId) {
        terminalEvictable.push([id, rec]);
      }
    }
    if (terminalEvictable.length <= MAX_TERMINAL_LIVE_RUNS) {
      return next;
    }
    terminalEvictable.sort((a, b) => b[1].started_at.localeCompare(a[1].started_at));
    for (const [id] of terminalEvictable.slice(MAX_TERMINAL_LIVE_RUNS)) {
      delete next[id];
    }
    return next;
  });
}

function clearStreamingOutput(traceId: string) {
  clearStreamingText(traceId);
}

export function pruneStreamingOutputs() {
  const live = untracked(storeSignals.liveRunRecords);
  pruneStreamingText((traceId) => {
    const rec = live[traceId];
    return activeTrayRuns.has(traceId) || Boolean(rec && !isTerminalRunStatus(rec.status));
  });
}

function upsertTraySessionFromFinishedRun(r: RunRecord) {
  if (r.parent_trace_id) return;
  const originKind = (r.origin?.kind || r.source || "").trim().toLowerCase();
  if (originKind === "debug" || originKind === "eval") return;
  if (
    (r.source === "schedule" || originKind === "schedule") &&
    r.status === "completed" &&
    (r.total_tokens?.total_tokens ?? 0) === 0
  ) {
    return;
  }

  storeSignals.sessions.update((prev) => {
    const existing = prev.find((s) => s.session_id === r.session_id);
    const merged: SessionSummary = {
      session_id: r.session_id,
      latest_trace_id: r.trace_id,
      workspace_id: r.workspace_id,
      workspace_name: r.workspace_name,
      workflow_name: r.workflow_name,
      source: r.source,
      origin: r.origin ?? null,
      status: r.status,
      run_count: (existing?.run_count ?? 0) + 1,
      pending_approvals: existing?.pending_approvals ?? 0,
      input_preview: existing?.input_preview ?? "",
      output_preview: (r.final_output ?? r.error ?? "").slice(0, 160),
      total_tokens: r.total_tokens,
      latency_ms: r.latency_ms,
      started_at: existing?.started_at ?? r.started_at,
      updated_at: r.finished_at ?? r.started_at,
    };
    return [merged, ...prev.filter((s) => s.session_id !== r.session_id)].slice(0, 50);
  });
}

export async function setRunsOriginFilter(
  origin: string,
  opts?: { includeDebug?: boolean },
) {
  const normalized = origin.trim() || "all";
  batch(() => {
    storeSignals.runsOriginFilter.set(normalized);
    if (opts?.includeDebug !== undefined) {
      storeSignals.runsIncludeDebug.set(opts.includeDebug);
    }
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsLoading.set(true);
  });
  await refreshSessions();
}

export async function setSessionFilters(opts: {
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
}) {
  batch(() => {
    if (opts.workspaceId !== undefined) storeSignals.sessionWorkspaceFilter.set(opts.workspaceId);
    if (opts.workflow !== undefined) {
      storeSignals.sessionWorkflowFilter.set(opts.workflow.trim() || "all");
    }
    if (opts.status !== undefined) storeSignals.sessionStatusFilter.set(opts.status);
    if (opts.source !== undefined) storeSignals.sessionSourceFilter.set(opts.source);
    if (opts.origin !== undefined) storeSignals.runsOriginFilter.set(opts.origin.trim() || "all");
    if (opts.includeDebug !== undefined) storeSignals.runsIncludeDebug.set(opts.includeDebug);
    if (opts.hideEmpty !== undefined) storeSignals.sessionHideEmpty.set(opts.hideEmpty);
    if (opts.since !== undefined) {
      const cleaned = opts.since?.trim() || null;
      storeSignals.sessionSinceFilter.set(cleaned);
    }
    if (opts.catchUp !== undefined) storeSignals.sessionCatchUpFilter.set(opts.catchUp);
    if (opts.q !== undefined) storeSignals.sessionSearchQuery.set(opts.q);
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsLoading.set(true);
  });
  if (
    opts.workspaceId !== undefined ||
    opts.status !== undefined ||
    opts.source !== undefined ||
    opts.hideEmpty !== undefined
  ) {
    savePersistedSessionFilters({
      workspaceId: opts.workspaceId,
      status: opts.status,
      source: opts.source,
      hideEmpty: opts.hideEmpty,
    });
  }
  await refreshSessions();
}

export async function loadMoreSessions(step = 200) {
  const nextLimit = Math.min(5000, getSessionsPageLimit() + Math.max(50, step));
  storeSignals.sessionsPageLimit.set(nextLimit);
  await refreshSessions({ silent: true });
}

export async function refreshSessions(opts?: { silent?: boolean }) {
  const fetchSeq = ++sessionsFetchSeq;
  const fetchStartedAtMs = Date.now();
  if (!opts?.silent) {
    storeSignals.sessionsLoading.set(true);
  }
  const params: string[] = [];
  const ws = getSessionWorkspaceFilter();
  const wf = getSessionWorkflowFilter().trim();
  const st = getSessionStatusFilter();
  const src = getSessionSourceFilter();
  const origin = getRunsOriginFilter().trim();
  const includeDebug =
    getRunsIncludeDebug() ||
    origin
      .split(",")
      .map((item) => item.trim().toLowerCase())
      .includes("debug");
  const hideEmpty = getSessionHideEmpty();
  const sinceIso = getSessionSinceFilter()?.trim() || "";
  const catchUp = getSessionCatchUpFilter();
  const q = getSessionSearchQuery().trim();
  const limit = getSessionsPageLimit();
  if (ws && ws !== "all") params.push(`workspace_id=${encodeURIComponent(ws)}`);
  if (wf && wf !== "all") params.push(`workflow=${encodeURIComponent(wf)}`);
  if (st && st !== "all") params.push(`status=${encodeURIComponent(st)}`);
  if (origin && origin !== "all") {
    params.push(`origin=${encodeURIComponent(origin)}`);
  } else if (src && src !== "all") {
    params.push(`source=${encodeURIComponent(src)}`);
  }
  params.push(`include_debug=${includeDebug ? "true" : "false"}`);
  params.push("top_level=true");
  if (hideEmpty) params.push("hide_empty=true");
  if (sinceIso) params.push(`since=${encodeURIComponent(sinceIso)}`);
  if (catchUp) params.push("catch_up=true");
  if (q) params.push(`q=${encodeURIComponent(q)}`);
  params.push(`limit=${limit}`);
  const qs = params.length > 0 ? `?${params.join("&")}` : "";

  try {
    const res = await apiJson<{
      sessions: SessionSummary[];
      runs: RunRecord[];
      has_more?: boolean;
    }>("GET", `/api/v1/sessions${qs}`);
    if (fetchSeq !== sessionsFetchSeq) return;
    batch(() => {
      storeSignals.sessions.set(res.sessions);
      storeSignals.runs.set(res.runs);
      storeSignals.sessionsHasMore.set(Boolean(res.has_more));
      storeSignals.sessionsLoading.set(false);
    });

    for (const run of res.runs) {
      if (isTerminalRunStatus(run.status)) {
        trackTrayRunFinished(run.trace_id);
      }
    }
    const unfilteredSessions =
      ws === "all" &&
      (!wf || wf === "all") &&
      st === "all" &&
      src === "all" &&
      (!origin || origin === "all") &&
      !sinceIso &&
      !catchUp &&
      !q;
    if (unfilteredSessions) {
      const activeIds = new Set<string>();
      for (const s of res.sessions) {
        const live =
          s.status === "running" ||
          s.status === "queued" ||
          s.status === "waiting_approval" ||
          s.status === "waiting_input";
        if (!live) {
          trackTrayRunFinished(s.latest_trace_id);
          continue;
        }
        if (isTrayIgnoredOrigin(s.source, s.origin?.kind)) continue;
        activeIds.add(s.latest_trace_id);
        if (!activeTrayRuns.has(s.latest_trace_id)) {
          const startedMs = Date.parse(s.started_at);
          const elapsedMs = Number.isFinite(startedMs) ? Math.max(0, Date.now() - startedMs) : 0;
          const remainingMs = Math.max(0, TRAY_RUNNING_DELAY_MS - elapsedMs);
          trackTrayRunStarted(
            {
              trace_id: s.latest_trace_id,
              parent_trace_id: null,
              source: s.source,
              origin: s.origin,
            },
            remainingMs,
          );
        }
      }
      for (const [traceId, entry] of [...activeTrayRuns.entries()]) {
        if (!activeIds.has(traceId) && entry.trackedAtMs <= fetchStartedAtMs) {
          trackTrayRunFinished(traceId);
        }
      }
    }

    if (!getSelectedTraceId() && res.runs.length > 0) {
      const firstId = res.runs[0].trace_id;
      if (storeSignals.runDetailOpen()) {
        await selectTrace(firstId);
      } else {
        storeSignals.selectedTraceId.set(firstId);
      }
    }
  } finally {
    if (fetchSeq === sessionsFetchSeq && untracked(storeSignals.sessionsLoading)) {
      storeSignals.sessionsLoading.set(false);
    }
  }
}

export async function selectTrace(traceId: string) {
  storeSignals.selectedTraceId.set(traceId);
  try {
    const res = await apiJson<{ detail: RunDetail }>(
      "GET",
      `/api/v1/runs/${encodeURIComponent(traceId)}`,
    );
    storeSignals.selectedDetail.set(res.detail);
    recordLiveRun(res.detail.run);
    void refreshRunFeedback(res.detail.run.workspace_id, res.detail.run.trace_id);
  } catch {
    storeSignals.selectedDetail.set(null);
  }
}

export async function refreshWorkflowLiveDetail(traceId: string) {
  try {
    const res = await apiJson<{ detail: RunDetail }>(
      "GET",
      `/api/v1/runs/${encodeURIComponent(traceId)}`,
    );
    storeSignals.workflowLiveDetail.set(res.detail);
    recordLiveRun(res.detail.run);
    void refreshRunFeedback(res.detail.run.workspace_id, res.detail.run.trace_id);
  } catch {
    // ignore
  }
}

export async function startWorkflowRun(opts: {
  workspaceId?: string;
  workflowName: string;
  input: Record<string, unknown>;
  /** @deprecated Internal compatibility field; user-supplied session IDs are retired. */
  sessionId?: string;
  source?: string;
  origin?: string | RunOrigin;
  actor?: Actor;
  conversation?: { key: string };
  switchToSessions?: boolean;
}): Promise<RunRecord> {
  const wsId = opts.workspaceId ?? getActiveWorkspaceId();
  const originPayload =
    typeof opts.origin === "string"
      ? opts.origin.trim()
        ? { kind: opts.origin.trim() }
        : undefined
      : opts.origin;
  const trimmedSessionId = opts.sessionId?.trim();
  const res = await apiJson<{ run: RunRecord }>("POST", "/api/v1/runs", {
    workspace_id: wsId,
    workflow_name: opts.workflowName,
    input: opts.input,
    ...(trimmedSessionId ? { session_id: trimmedSessionId } : {}),
    source: opts.source ?? "studio",
    ...(originPayload ? { origin: originPayload } : {}),
    ...(opts.actor ? { actor: opts.actor } : {}),
    ...(opts.conversation ? { conversation: opts.conversation } : {}),
  });
  batch(() => {
    storeSignals.workflowLiveTraceId.set(res.run.trace_id);
    storeSignals.selectedTraceId.set(res.run.trace_id);
    recordLiveRun(res.run);
    if (opts.switchToSessions) {
      storeSignals.section.set("sessions");
      storeSignals.runDetailOpen.set(true);
    }
  });
  await refreshSessions({ silent: true });
  await refreshWatchedTrace(res.run.trace_id, { skipFeedback: true });
  return res.run;
}

export async function cancelRun(traceId: string): Promise<void> {
  const res = await apiJson<{ run: RunRecord }>(
    "POST",
    `/api/v1/runs/${encodeURIComponent(traceId)}/cancel`,
  );
  recordLiveRun(res.run);
  await Promise.all([refreshSessions({ silent: true }), refreshApprovals(), refreshHealth(), refreshStats()]);
  if (getSelectedTraceId() === traceId) {
    await selectTrace(traceId);
  }
  if (getWorkflowLiveTraceId() === traceId) {
    await refreshWorkflowLiveDetail(traceId);
  }
  storeSignals.conversationRevision.update((n) => n + 1);
  pushToast({
    title: L("Run cancelled", "已中止运行"),
    tone: "info",
    timeoutMs: 2500,
  });
}

export async function refreshApprovals() {
  const res = await apiJson<{ approvals: ApprovalRequestRecord[] }>("GET", "/api/v1/approvals");
  storeSignals.pendingApprovals.set(res.approvals);
  updateDockBadge(getPendingAttentionCount());
}

export async function decideApproval(
  approvalId: string,
  approved: boolean,
  reason?: string,
  editedArgs?: Record<string, unknown>,
  toolNameHint?: string,
): Promise<void> {
  const pendingMatch = untracked(getPendingApprovals).find((a) => a.approval_id === approvalId);
  const matchedTool = toolNameHint?.trim() || pendingMatch?.tool_name || "";
  const targetWorkspaceId =
    pendingMatch?.workspace_id ||
    untracked(storeSignals.selectedDetail)?.run.workspace_id ||
    getActiveWorkspaceId();
  await apiJson("POST", `/api/v1/approvals/${encodeURIComponent(approvalId)}/decide`, {
    approved,
    reason: reason || undefined,
    decided_by: "studio-user",
    ...(editedArgs !== undefined ? { edited_args: editedArgs } : {}),
  });
  storeSignals.pendingApprovals.update((list) =>
    list.filter((item) => item.approval_id !== approvalId),
  );
  updateDockBadge(getPendingAttentionCount());
  await refreshApprovals();
  if (approved && matchedTool === "candidate.promote") {
    await Promise.all([
      refreshWorkflows(targetWorkspaceId),
      refreshTools(targetWorkspaceId),
      refreshConnections(targetWorkspaceId).catch(() => {}),
      refreshWorkspaceTests(targetWorkspaceId),
      refreshWorkspaceEvals(targetWorkspaceId),
      refreshSchedules(targetWorkspaceId),
      refreshOverviewProblems(),
    ]);
    const editorOpen = untracked(storeSignals.workflowEditorOpen);
    const selectedName = untracked(storeSignals.selectedWorkflowName);
    const wfDetail = untracked(storeSignals.workflowDetail);
    const isDirty =
      wfDetail !== null && untracked(storeSignals.workflowDraft) !== wfDetail.raw_markdown;
    if (
      editorOpen &&
      selectedName &&
      !isDirty &&
      targetWorkspaceId === untracked(getActiveWorkspaceId)
    ) {
      await openWorkflow(selectedName, targetWorkspaceId).catch(() => {});
    }
  }
  const tid = getSelectedTraceId();
  if (tid) await selectTrace(tid);
  const liveTid = getWorkflowLiveTraceId();
  if (liveTid && liveTid !== tid) {
    await refreshWorkflowLiveDetail(liveTid);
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
}

export async function refreshHumanInputs() {
  try {
    const res = await apiJson<{ human_inputs: HumanInputRequestRecord[] }>(
      "GET",
      "/api/v1/human-inputs",
    );
    storeSignals.pendingHumanInputs.set(res.human_inputs ?? []);
    updateDockBadge(getPendingAttentionCount());
  } catch {
    // older daemons/mocks may not serve /api/v1/human-inputs
  }
}

export async function submitHumanInput(
  requestId: string,
  values: Record<string, unknown>,
  stepLabelHint?: string,
): Promise<void> {
  const matchedStep =
    stepLabelHint?.trim() ||
    untracked(getPendingHumanInputs).find((h) => h.request_id === requestId)?.step_id ||
    "";
  await apiJson("POST", `/api/v1/human-inputs/${encodeURIComponent(requestId)}/submit`, {
    values,
  });
  storeSignals.pendingHumanInputs.update((list) =>
    list.filter((item) => item.request_id !== requestId),
  );
  updateDockBadge(getPendingAttentionCount());
  await refreshHumanInputs();
  const tid = getSelectedTraceId();
  if (tid) await selectTrace(tid);
  const liveTid = getWorkflowLiveTraceId();
  if (liveTid && liveTid !== tid) {
    await refreshWorkflowLiveDetail(liveTid);
  }
  pushToast({
    title: matchedStep
      ? L(`Submitted ${matchedStep}`, `已提交 ${matchedStep}`)
      : L("Human input submitted", "已提交人工输入"),
    tone: "success",
    timeoutMs: 2500,
  });
}

async function deliverSystemNotification(plan: SystemNotificationPlan | null) {
  if (!plan || !desktopAvailable) return;
  try {
    if (plan.requestAttention) {
      const win = Window.get("main");
      if (win && !win.state()?.focused) {
        win.requestAttention({ critical: false });
      }
    }
    if (!notificationPermissionAsked) {
      notificationPermissionAsked = true;
      await Notifications.requestPermission();
    }
    await Notifications.show({
      id: plan.id,
      title: plan.title,
      body: plan.body,
      silent: plan.silent,
    });
  } catch {
    // Notifications return "unavailable" inside unbundled `nsh run` hosts
  }
}

function closeTraceNotification(traceId: string) {
  if (!desktopAvailable || !traceId) return;
  void Notifications.close(`trace:${traceId}`).catch(() => {});
}

async function notifyPendingApproval(apr: ApprovalRequestRecord) {
  if (untracked(isWindowVisible)) {
    pushToast({
      id: `apr_${apr.approval_id}`,
      title: L(`Approval needed: ${apr.tool_name}`, `等待审批：${apr.tool_name}`),
      description: `${apr.workflow_name} · ${apr.step_id}`,
      tone: "warning",
      timeoutMs: 8000,
    });
  }

  const plan = planApprovalNotification(apr, getNotificationPrefs(), untracked(getWorkflows));
  await deliverSystemNotification(plan);
}

async function notifyApprovalExpired(apr: ApprovalRequestRecord) {
  const plan = planApprovalExpiredNotification(
    apr,
    getNotificationPrefs(),
    untracked(getWorkflows),
  );
  if (!plan) return;
  if (untracked(isWindowVisible)) {
    pushToast({
      id: `apr_expired_${apr.approval_id}`,
      title: plan.title,
      description: plan.body,
      tone: "warning",
      timeoutMs: 8000,
    });
  }
  await deliverSystemNotification(plan);
}

async function notifyPendingHumanInput(
  req: Pick<HumanInputRequestRecord, "request_id" | "trace_id" | "workflow_name" | "step_id" | "prompt">,
) {
  if (untracked(isWindowVisible)) {
    pushToast({
      id: `inp_${req.request_id}`,
      title: L(`Input needed: ${req.workflow_name}`, `等待人工输入：${req.workflow_name}`),
      description: req.step_id,
      tone: "warning",
      timeoutMs: 8000,
    });
  }

  const plan = planHumanInputNotification(req, getNotificationPrefs(), untracked(getWorkflows));
  await deliverSystemNotification(plan);
}

function closeSuspendNotification(workspaceId: string, workflowName: string) {
  if (!desktopAvailable || !workspaceId || !workflowName) return;
  void Notifications.close(`suspend:${workspaceId}:${workflowName}`).catch(() => {});
}

function applyAutorunStatePatch(
  workspaceId: string,
  workflowName: string,
  state: WorkflowAutorunState,
) {
  batch(() => {
    if (workspaceId === untracked(getActiveWorkspaceId)) {
      storeSignals.workflows.update((list) =>
        list.map((w) => (w.name === workflowName ? { ...w, autorun_state: state } : w)),
      );
      const detail = untracked(storeSignals.workflowDetail);
      if (detail && detail.name === workflowName) {
        storeSignals.workflowDetail.set({ ...detail, autorun_state: state });
      }
    }
    storeSignals.scheduleStatuses.update((list) =>
      list.map((s) =>
        s.workspace_id === workspaceId && s.workflow_name === workflowName
          ? { ...s, autorun_state: state }
          : s,
      ),
    );
  });
  if (!state.suspended) {
    closeSuspendNotification(workspaceId, workflowName);
  }
}

async function notifyFailedRun(
  run: RunRecord,
  streakTransition?: AutorunStreakTransition | null,
) {
  const plan = planFailureNotification(
    run,
    getNotificationPrefs(),
    untracked(getWorkflows),
    streakTransition,
  );
  await deliverSystemNotification(plan);
}

function isDaemonConnected(): boolean {
  return untracked(storeSignals.booted) || untracked(storeSignals.daemonHealth) !== null;
}

async function refreshWatchedTrace(traceId: string, opts?: { skipFeedback?: boolean }) {
  const watchSelected = untracked(getSelectedTraceId) === traceId;
  const watchLive = untracked(getWorkflowLiveTraceId) === traceId;
  if (!watchSelected && !watchLive) return;
  try {
    const res = await apiJson<{ detail: RunDetail }>(
      "GET",
      `/api/v1/runs/${encodeURIComponent(traceId)}`,
    );
    batch(() => {
      if (untracked(getSelectedTraceId) === traceId) {
        storeSignals.selectedDetail.set(res.detail);
      }
      if (untracked(getWorkflowLiveTraceId) === traceId) {
        storeSignals.workflowLiveDetail.set(res.detail);
      }
      recordLiveRun(res.detail.run);
    });
    if (!opts?.skipFeedback && isTerminalRunStatus(res.detail.run.status)) {
      void refreshRunFeedback(res.detail.run.workspace_id, res.detail.run.trace_id);
    }
  } catch {
    // ignore transient fetch errors while watching
  }
}

function refreshIfWatchingTrace(
  traceId: string,
  opts?: { immediate?: boolean; skipFeedback?: boolean },
) {
  if (!isDaemonConnected()) return;
  const watchSelected = untracked(getSelectedTraceId) === traceId;
  const watchLive = untracked(getWorkflowLiveTraceId) === traceId;
  if (!watchSelected && !watchLive) return;

  if (opts?.immediate) {
    const pending = watchedTraceTimers.get(traceId);
    if (pending) {
      clearTimeout(pending);
      watchedTraceTimers.delete(traceId);
    }
    void refreshWatchedTrace(traceId, { skipFeedback: opts.skipFeedback });
    return;
  }

  if (watchedTraceTimers.has(traceId)) return;
  const timer = setTimeout(() => {
    watchedTraceTimers.delete(traceId);
    if (!isDaemonConnected()) return;
    void refreshWatchedTrace(traceId, { skipFeedback: opts?.skipFeedback ?? true });
  }, 100);
  watchedTraceTimers.set(traceId, timer);
}

function isWatchingTrace(traceId: string): boolean {
  return (
    traceId === untracked(getSelectedTraceId) || traceId === untracked(getWorkflowLiveTraceId)
  );
}

function handleHiddenIncomingEvent(evt: RunEvent) {
  const daemonReady = isDaemonConnected();
  switch (evt.event) {
    case "run_started": {
      const r = evt.data.run;
      recordLiveRun(r);
      trackTrayRunStarted(r);
      backgroundDirty.sessions = true;
      backgroundDirty.health = true;
      backgroundDirty.stats = true;
      if (isWatchingTrace(r.trace_id)) {
        backgroundDirty.watchedTrace = true;
      }
      break;
    }
    case "step_started":
    case "step_stream_delta":
    case "step_finished": {
      if (isWatchingTrace(evt.data.trace_id)) {
        backgroundDirty.watchedTrace = true;
      }
      break;
    }
    case "approval_requested": {
      const apr = evt.data.approval;
      backgroundDirty.sessions = true;
      backgroundDirty.stats = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshApprovals();
      }
      if (!evt.data.rearmed) {
        void notifyPendingApproval(apr);
      }
      break;
    }
    case "approval_resolved": {
      const apr = evt.data.approval;
      dismissToast(`apr_${apr.approval_id}`);
      closeTraceNotification(apr.trace_id);
      backgroundDirty.sessions = true;
      backgroundDirty.stats = true;
      backgroundDirty.overviewSince = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshApprovals();
      }
      void notifyApprovalExpired(apr);
      break;
    }
    case "human_input_requested": {
      const { rearmed, ...req } = evt.data;
      storeSignals.pendingHumanInputs.update((list) => {
        const filtered = list.filter((item) => item.request_id !== req.request_id);
        return [{ ...req, created_at: req.created_at || new Date().toISOString() }, ...filtered];
      });
      updateDockBadge(untracked(getPendingAttentionCount));
      backgroundDirty.sessions = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshHumanInputs();
      }
      if (!rearmed) {
        void notifyPendingHumanInput(req);
      }
      break;
    }
    case "human_input_resolved": {
      const ev = evt.data;
      dismissToast(`inp_${ev.request_id}`);
      closeTraceNotification(ev.trace_id);
      storeSignals.pendingHumanInputs.update((list) =>
        list.filter((item) => item.request_id !== ev.request_id),
      );
      updateDockBadge(untracked(getPendingAttentionCount));
      backgroundDirty.sessions = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshHumanInputs();
      }
      break;
    }
    case "run_recovered": {
      backgroundDirty.sessions = true;
      backgroundDirty.health = true;
      backgroundDirty.stats = true;
      backgroundDirty.overviewSince = true;
      if (isWatchingTrace(evt.data.trace_id)) {
        backgroundDirty.watchedTrace = true;
      }
      break;
    }
    case "run_finished": {
      const r = evt.data.run;
      trackTrayRunFinished(r.trace_id);
      recordLiveRun(r);
      clearStreamingOutput(r.trace_id);
      backgroundDirty.sessions = true;
      backgroundDirty.health = true;
      backgroundDirty.stats = true;
      backgroundDirty.overviewProblems = true;
      backgroundDirty.overviewSince = true;
      if (daemonReady) {
        void refreshOverviewProblems();
      }
      if (
        r.source === "schedule" ||
        untracked(getScheduleStatuses).some((s) => s.workflow_name === r.workflow_name) ||
        (r.total_tokens?.total_tokens ?? 0) > 0
      ) {
        backgroundDirty.schedules = true;
      }
      const activeWsId = untracked(getActiveWorkspaceId);
      if ((r.total_tokens?.total_tokens ?? 0) > 0 && r.workspace_id === activeWsId) {
        backgroundDirty.workflows = true;
      }
      if (
        r.workspace_id === activeWsId &&
        r.origin?.kind !== "eval" &&
        r.origin?.kind !== "debug"
      ) {
        backgroundDirty.knowledgeGaps = true;
      }
      if (isWatchingTrace(r.trace_id)) {
        backgroundDirty.watchedTrace = true;
      }
      upsertTraySessionFromFinishedRun(r);
      if (r.status === "failed") {
        void notifyFailedRun(r, evt.data.autorun_streak);
      }
      break;
    }
    case "autorun_state_changed": {
      const { workspace_id, workflow_name, state } = evt.data;
      applyAutorunStatePatch(workspace_id, workflow_name, state);
      backgroundDirty.schedules = true;
      backgroundDirty.overviewProblems = true;
      if (daemonReady) {
        void refreshOverviewProblems();
      }
      if (workspace_id === untracked(getActiveWorkspaceId)) {
        backgroundDirty.workflows = true;
      }
      break;
    }
    case "mcp_status_changed": {
      if (evt.data.workspace_id === untracked(getActiveWorkspaceId)) {
        storeSignals.mcpServers.set(evt.data.servers);
        backgroundDirty.tools = true;
        backgroundDirty.workflows = true;
      }
      backgroundDirty.health = true;
      break;
    }
    case "a2a_peer_status_changed": {
      if (evt.data.workspace_id === untracked(getActiveWorkspaceId)) {
        storeSignals.a2aPeers.set(evt.data.peers);
        backgroundDirty.tools = true;
        backgroundDirty.workflows = true;
      }
      break;
    }
    case "workspace_changed": {
      if (evt.data.workspace_id === untracked(getActiveWorkspaceId)) {
        backgroundDirty.workspaceAll = true;
      }
      if (
        daemonReady &&
        untracked(storeSignals.detachedPanels).some((d) => d.workspaceId === evt.data.workspace_id)
      ) {
        const wsId = evt.data.workspace_id;
        void refreshPanels(wsId).then((list) => {
          for (const p of list) {
            if (
              untracked(() => isPanelDetached(p.name, wsId)) &&
              getPanelSnapshot(p.name, wsId) &&
              !p.mounted
            ) {
              void reloadPanel(p.name, wsId);
            }
          }
        });
      }
      backgroundDirty.stats = true;
      break;
    }
    case "panel_updated": {
      if (
        daemonReady &&
        untracked(() => isPanelDetached(evt.data.panel_name, evt.data.workspace_id))
      ) {
        void fetchPanelSnapshot(evt.data.panel_name, evt.data.workspace_id);
      }
      break;
    }
    case "panel_disposed": {
      clearDisposedPanelSnapshot(evt.data.workspace_id, evt.data.panel_name);
      break;
    }
    case "service_status_changed": {
      if (daemonReady && evt.data.workspace_id === untracked(getActiveWorkspaceId)) {
        void refreshServices(evt.data.workspace_id);
      }
      break;
    }
  }
}

export function handleIncomingEvent(evt: RunEvent) {
  if (!untracked(isWindowVisible)) {
    handleHiddenIncomingEvent(evt);
    return;
  }

  const daemonReady = isDaemonConnected();

  switch (evt.event) {
    case "run_started": {
      const r = evt.data.run;
      batch(() => {
        recordLiveRun(r);
        trackTrayRunStarted(r);
        setStreamingText(r.trace_id, "");
        if (
          getSelectedTraceId() === r.trace_id ||
          (!getSelectedTraceId() && r.origin?.kind !== "debug" && r.origin?.kind !== "eval")
        ) {
          if (!storeSignals.runDetailOpen() || !daemonReady) {
            storeSignals.selectedTraceId.set(r.trace_id);
          } else {
            storeSignals.selectedTraceId.set(r.trace_id);
          }
        }
        storeSignals.conversationRevision.update((n) => n + 1);
      });
      if (daemonReady) {
        scheduleVisibleEventRefresh({ sessions: true, health: true, stats: true });
      }
      refreshIfWatchingTrace(r.trace_id, { immediate: true, skipFeedback: true });
      if ((r.source === "cli" || r.source === "http") && r.origin?.kind !== "schedule") {
        pushToast({
          title: L(
            `External ${r.source.toUpperCase()} run started`,
            `外部 ${r.source.toUpperCase()} 运行已启动`,
          ),
          description: `${r.workflow_name} (${r.trace_id})`,
          tone: "info",
        });
      }
      break;
    }
    case "step_started": {
      refreshIfWatchingTrace(evt.data.trace_id, { skipFeedback: true });
      break;
    }
    case "step_stream_delta": {
      appendStreamingText(evt.data.trace_id, evt.data.delta);
      break;
    }
    case "step_finished": {
      refreshIfWatchingTrace(evt.data.trace_id, { skipFeedback: true });
      break;
    }
    case "approval_requested": {
      const rawApr = evt.data.approval;
      const liveRun = untracked(storeSignals.liveRunRecords)[rawApr.trace_id];
      const wsName =
        rawApr.workspace_name?.trim() ||
        liveRun?.workspace_name?.trim() ||
        untracked(storeSignals.workspaces).find((w) => w.id === rawApr.workspace_id)?.name;
      const apr: ApprovalRequestRecord = {
        ...rawApr,
        ...(wsName ? { workspace_name: wsName } : {}),
        ...(rawApr.actor ?? liveRun?.actor ? { actor: rawApr.actor ?? liveRun?.actor } : {}),
        ...(rawApr.origin ?? liveRun?.origin ? { origin: rawApr.origin ?? liveRun?.origin } : {}),
      };
      storeSignals.pendingApprovals.update((list) => {
        const filtered = list.filter((item) => item.approval_id !== apr.approval_id);
        return [apr, ...filtered];
      });
      updateDockBadge(untracked(getPendingAttentionCount));
      if (daemonReady) {
        void refreshApprovals();
        scheduleVisibleEventRefresh({ sessions: true, stats: true });
      }
      refreshIfWatchingTrace(apr.trace_id, { immediate: true, skipFeedback: true });
      if (!evt.data.rearmed) {
        void notifyPendingApproval(apr);
      }
      break;
    }
    case "approval_resolved": {
      const apr = evt.data.approval;
      dismissToast(`apr_${apr.approval_id}`);
      closeTraceNotification(apr.trace_id);
      storeSignals.pendingApprovals.update((list) =>
        list.filter((item) => item.approval_id !== apr.approval_id),
      );
      updateDockBadge(untracked(getPendingAttentionCount));
      if (daemonReady) {
        void refreshApprovals();
        scheduleVisibleEventRefresh({ stats: true, overviewSince: true });
      }
      refreshIfWatchingTrace(apr.trace_id, { immediate: true, skipFeedback: true });
      void notifyApprovalExpired(apr);
      break;
    }
    case "human_input_requested": {
      const { rearmed, ...req } = evt.data;
      const liveRun = untracked(storeSignals.liveRunRecords)[req.trace_id];
      const wsName =
        req.workspace_name?.trim() ||
        liveRun?.workspace_name?.trim() ||
        untracked(storeSignals.workspaces).find((w) => w.id === req.workspace_id)?.name;
      const enrichedReq: HumanInputRequestRecord = {
        ...req,
        created_at: req.created_at || new Date().toISOString(),
        ...(wsName ? { workspace_name: wsName } : {}),
        ...(req.actor ?? liveRun?.actor ? { actor: req.actor ?? liveRun?.actor } : {}),
        ...(req.origin ?? liveRun?.origin ? { origin: req.origin ?? liveRun?.origin } : {}),
      };
      storeSignals.pendingHumanInputs.update((list) => {
        const filtered = list.filter((item) => item.request_id !== enrichedReq.request_id);
        return [enrichedReq, ...filtered];
      });
      updateDockBadge(getPendingAttentionCount());
      if (daemonReady) {
        void refreshHumanInputs();
        scheduleVisibleEventRefresh({ sessions: true });
      }
      refreshIfWatchingTrace(req.trace_id, { immediate: true, skipFeedback: true });
      if (!rearmed) {
        void notifyPendingHumanInput(req);
      }
      break;
    }
    case "human_input_resolved": {
      const ev = evt.data;
      dismissToast(`inp_${ev.request_id}`);
      closeTraceNotification(ev.trace_id);
      storeSignals.pendingHumanInputs.update((list) =>
        list.filter((item) => item.request_id !== ev.request_id),
      );
      updateDockBadge(getPendingAttentionCount());
      if (daemonReady) {
        void refreshHumanInputs();
        scheduleVisibleEventRefresh({ sessions: true });
      }
      refreshIfWatchingTrace(ev.trace_id, { immediate: true, skipFeedback: true });
      break;
    }
    case "run_recovered": {
      if (daemonReady) {
        scheduleVisibleEventRefresh({
          sessions: true,
          health: true,
          stats: true,
          overviewSince: true,
        });
      }
      refreshIfWatchingTrace(evt.data.trace_id, { immediate: true, skipFeedback: true });
      break;
    }
    case "run_finished": {
      const r = evt.data.run;
      batch(() => {
        trackTrayRunFinished(r.trace_id);
        recordLiveRun(r);
        clearStreamingOutput(r.trace_id);
        storeSignals.conversationRevision.update((n) => n + 1);
      });
      if (daemonReady) {
        const needSchedules =
          r.source === "schedule" ||
          getScheduleStatuses().some((s) => s.workflow_name === r.workflow_name) ||
          (r.total_tokens?.total_tokens ?? 0) > 0;
        const needWorkflows =
          (r.total_tokens?.total_tokens ?? 0) > 0 && r.workspace_id === getActiveWorkspaceId();
        const needKnowledgeGaps =
          r.workspace_id === getActiveWorkspaceId() &&
          r.origin?.kind !== "eval" &&
          r.origin?.kind !== "debug";
        scheduleVisibleEventRefresh({
          sessions: true,
          health: true,
          stats: true,
          schedules: needSchedules,
          overviewProblems: true,
          overviewSince: true,
          workflowsWs: needWorkflows ? r.workspace_id : undefined,
          knowledgeGapsWs: needKnowledgeGaps ? r.workspace_id : undefined,
        });
      }
      refreshIfWatchingTrace(r.trace_id, { immediate: true });
      if (r.status === "failed") {
        pushToast({
          title: L(`Run failed: ${r.workflow_name}`, `运行失败：${r.workflow_name}`),
          description: r.error ?? L("Check step trace for details", "请查看步骤追踪详情"),
          tone: "danger",
        });
        void notifyFailedRun(r, evt.data.autorun_streak);
      }
      break;
    }
    case "autorun_state_changed": {
      const { workspace_id, workflow_name, state } = evt.data;
      applyAutorunStatePatch(workspace_id, workflow_name, state);
      if (daemonReady) {
        scheduleVisibleEventRefresh({
          schedules: true,
          overviewProblems: true,
          workflowsWs: workspace_id === getActiveWorkspaceId() ? workspace_id : undefined,
        });
      }
      break;
    }
    case "mcp_status_changed": {
      if (evt.data.workspace_id === getActiveWorkspaceId()) {
        storeSignals.mcpServers.set(evt.data.servers);
        if (daemonReady) {
          scheduleMcpStatusRefresh(evt.data.workspace_id);
        }
      } else if (daemonReady) {
        scheduleVisibleEventRefresh({ health: true });
      }
      break;
    }
    case "a2a_peer_status_changed": {
      if (evt.data.workspace_id === getActiveWorkspaceId()) {
        storeSignals.a2aPeers.set(evt.data.peers);
        if (daemonReady) {
          scheduleMcpStatusRefresh(evt.data.workspace_id);
        }
      }
      break;
    }
    case "workspace_changed": {
      if (!daemonReady) break;
      scheduleWorkspaceChangedRefresh(evt.data.workspace_id);
      break;
    }
    case "panel_updated": {
      if (!daemonReady) break;
      if (
        evt.data.workspace_id === getActiveWorkspaceId() ||
        untracked(() => isPanelDetached(evt.data.panel_name, evt.data.workspace_id))
      ) {
        void fetchPanelSnapshot(evt.data.panel_name, evt.data.workspace_id);
      }
      break;
    }
    case "panel_disposed": {
      clearDisposedPanelSnapshot(evt.data.workspace_id, evt.data.panel_name);
      break;
    }
    case "service_status_changed": {
      if (!daemonReady) break;
      if (evt.data.workspace_id === getActiveWorkspaceId()) {
        void refreshServices(evt.data.workspace_id);
      }
      break;
    }
  }
}
