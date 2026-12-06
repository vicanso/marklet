import { Notifications, untracked } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { L } from "../lib/i18n";
import { savePersistedSessionFilters } from "../lib/preferences";
import { isTerminalRunStatus } from "../lib/statusFormat";
import { dismissToast, pushToast } from "../ui";
import { refreshActors, refreshConnections, refreshWorkspaceConfig } from "./connectionsSlice";
import {
  refreshKnowledgeGaps,
  refreshRunFeedback,
  refreshWorkspaceEvals,
} from "./evalsAndFeedbackSlice";
import { fetchPanelSnapshot, refreshPanels, reloadPanel } from "./panelsSlice";
import { refreshTools } from "./registrySlice";
import {
  refreshHealth,
  refreshSchedules,
  refreshServices,
  refreshStats,
} from "./schedulesAndSystemSlice";
import {
  apiJson,
  getActiveWorkspaceId,
  getPendingAttentionCount,
  getRunsIncludeDebug,
  getRunsOriginFilter,
  getScheduleStatuses,
  getSelectedTraceId,
  getSessionHideEmpty,
  getSessionSearchQuery,
  getSessionSourceFilter,
  getSessionStatusFilter,
  getSessionWorkspaceFilter,
  getWorkflowLiveTraceId,
  isWindowVisible,
  storeSignals,
  updateDockBadge,
} from "./state";
import type {
  Actor,
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  RunDetail,
  RunEvent,
  RunOrigin,
  RunRecord,
  SessionSummary,
} from "./types";
import {
  refreshActiveWorkflowDiagnostics,
  refreshWorkflows,
  refreshWorkspaceTests,
} from "./workflowsAndTestsSlice";

export interface BackgroundDirtyFlags {
  sessions: boolean;
  health: boolean;
  stats: boolean;
  schedules: boolean;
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
const MAX_TERMINAL_LIVE_RUNS = 60;
let notificationPermissionAsked = false;
const activeTrayRuns = new Map<
  string,
  { timer: ReturnType<typeof setTimeout> | null; matured: boolean }
>();
let mcpStatusRefreshTimer: ReturnType<typeof setTimeout> | null = null;
const backgroundDirty: BackgroundDirtyFlags = {
  sessions: false,
  health: false,
  stats: false,
  schedules: false,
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

export function trackTrayRunStarted(
  run: Pick<RunRecord, "trace_id" | "parent_trace_id" | "source" | "origin">,
  delayMs: number = TRAY_RUNNING_DELAY_MS,
) {
  if (!run.trace_id || run.parent_trace_id) return;
  if (isTrayIgnoredOrigin(run.source, run.origin?.kind)) return;
  if (activeTrayRuns.has(run.trace_id)) return;

  const waitMs = Math.max(0, delayMs);
  if (waitMs === 0) {
    activeTrayRuns.set(run.trace_id, { timer: null, matured: true });
    publishTrayMaturedRuns();
    return;
  }

  const entry: { timer: ReturnType<typeof setTimeout> | null; matured: boolean } = {
    timer: null,
    matured: false,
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

export function resetTrayRunTracking() {
  for (const entry of activeTrayRuns.values()) {
    if (entry.timer) {
      clearTimeout(entry.timer);
    }
  }
  activeTrayRuns.clear();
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
  if (!(traceId in untracked(storeSignals.streamingOutputs))) return;
  storeSignals.streamingOutputs.update((prev) => {
    if (!(traceId in prev)) return prev;
    const next = { ...prev };
    delete next[traceId];
    return next;
  });
}

export function pruneStreamingOutputs() {
  const live = untracked(storeSignals.liveRunRecords);
  storeSignals.streamingOutputs.update((prev) => {
    let changed = false;
    const next: Record<string, string> = {};
    for (const [traceId, text] of Object.entries(prev)) {
      const rec = live[traceId];
      if (activeTrayRuns.has(traceId) || (rec && !isTerminalRunStatus(rec.status))) {
        next[traceId] = text;
      } else {
        changed = true;
      }
    }
    return changed ? next : prev;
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
  storeSignals.runsOriginFilter.set(normalized);
  if (opts?.includeDebug !== undefined) {
    storeSignals.runsIncludeDebug.set(opts.includeDebug);
  }
  await refreshSessions();
}

export async function setSessionFilters(opts: {
  workspaceId?: string;
  status?: string;
  source?: string;
  origin?: string;
  includeDebug?: boolean;
  hideEmpty?: boolean;
  q?: string;
}) {
  if (opts.workspaceId !== undefined) storeSignals.sessionWorkspaceFilter.set(opts.workspaceId);
  if (opts.status !== undefined) storeSignals.sessionStatusFilter.set(opts.status);
  if (opts.source !== undefined) storeSignals.sessionSourceFilter.set(opts.source);
  if (opts.origin !== undefined) storeSignals.runsOriginFilter.set(opts.origin.trim() || "all");
  if (opts.includeDebug !== undefined) storeSignals.runsIncludeDebug.set(opts.includeDebug);
  if (opts.hideEmpty !== undefined) storeSignals.sessionHideEmpty.set(opts.hideEmpty);
  if (opts.q !== undefined) storeSignals.sessionSearchQuery.set(opts.q);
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

export async function refreshSessions() {
  const params: string[] = [];
  const ws = getSessionWorkspaceFilter();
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
  const q = getSessionSearchQuery().trim();
  if (ws && ws !== "all") params.push(`workspace_id=${encodeURIComponent(ws)}`);
  if (st && st !== "all") params.push(`status=${encodeURIComponent(st)}`);
  if (origin && origin !== "all") {
    params.push(`origin=${encodeURIComponent(origin)}`);
  } else if (src && src !== "all") {
    params.push(`source=${encodeURIComponent(src)}`);
  }
  params.push(`include_debug=${includeDebug ? "true" : "false"}`);
  params.push("top_level=true");
  if (hideEmpty) params.push("hide_empty=true");
  if (q) params.push(`q=${encodeURIComponent(q)}`);
  const qs = params.length > 0 ? `?${params.join("&")}` : "";

  const res = await apiJson<{ sessions: SessionSummary[]; runs: RunRecord[] }>(
    "GET",
    `/api/v1/sessions${qs}`,
  );
  storeSignals.sessions.set(res.sessions);
  storeSignals.runs.set(res.runs);

  for (const run of res.runs) {
    if (isTerminalRunStatus(run.status)) {
      trackTrayRunFinished(run.trace_id);
    }
  }
  const unfilteredSessions =
    ws === "all" &&
    st === "all" &&
    src === "all" &&
    (!origin || origin === "all") &&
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
  }

  if (!getSelectedTraceId() && res.runs.length > 0) {
    const firstId = res.runs[0].trace_id;
    if (storeSignals.runDetailOpen()) {
      await selectTrace(firstId);
    } else {
      storeSignals.selectedTraceId.set(firstId);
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
  storeSignals.workflowLiveTraceId.set(res.run.trace_id);
  storeSignals.selectedTraceId.set(res.run.trace_id);
  recordLiveRun(res.run);
  if (opts.switchToSessions) {
    storeSignals.section.set("sessions");
    storeSignals.runDetailOpen.set(true);
  }
  await refreshSessions();
  await selectTrace(res.run.trace_id);
  return res.run;
}

export async function cancelRun(traceId: string): Promise<void> {
  const res = await apiJson<{ run: RunRecord }>(
    "POST",
    `/api/v1/runs/${encodeURIComponent(traceId)}/cancel`,
  );
  recordLiveRun(res.run);
  await Promise.all([refreshSessions(), refreshApprovals(), refreshHealth(), refreshStats()]);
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
): Promise<void> {
  await apiJson("POST", `/api/v1/approvals/${encodeURIComponent(approvalId)}/decide`, {
    approved,
    reason: reason || undefined,
    decided_by: "studio-user",
    ...(editedArgs !== undefined ? { edited_args: editedArgs } : {}),
  });
  await refreshApprovals();
  const tid = getSelectedTraceId();
  if (tid) await selectTrace(tid);
  const liveTid = getWorkflowLiveTraceId();
  if (liveTid && liveTid !== tid) {
    await refreshWorkflowLiveDetail(liveTid);
  }
  dismissToast(`apr_${approvalId}`);
  pushToast({
    title: approved
      ? L("Tool execution approved", "已批准执行工具")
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
): Promise<void> {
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
    title: L("Human input submitted", "已提交人工输入"),
    tone: "success",
    timeoutMs: 2500,
  });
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

  if (!desktopAvailable) return;
  try {
    const win = Window.get("main");
    if (win && !win.state()?.focused) {
      win.requestAttention({ critical: false });
    }
    if (!notificationPermissionAsked) {
      notificationPermissionAsked = true;
      await Notifications.requestPermission();
    }
    await Notifications.show({
      id: `trace:${apr.trace_id}`,
      title: L("Marklet Approval Required", "Marklet 需要审批"),
      body: L(
        `${apr.workflow_name} wants to run ${apr.tool_name}`,
        `${apr.workflow_name} 请求运行 ${apr.tool_name}`,
      ),
    });
  } catch {
    // Notifications return "unavailable" inside unbundled `nsh run` hosts
  }
}

function isDaemonConnected(): boolean {
  return untracked(storeSignals.booted) || untracked(storeSignals.daemonHealth) !== null;
}

function refreshIfWatchingTrace(traceId: string) {
  if (!isDaemonConnected()) return;
  if (traceId === getSelectedTraceId()) {
    void selectTrace(traceId);
  }
  if (traceId === getWorkflowLiveTraceId()) {
    void refreshWorkflowLiveDetail(traceId);
  }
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
      void notifyPendingApproval(apr);
      break;
    }
    case "approval_resolved": {
      const apr = evt.data.approval;
      dismissToast(`apr_${apr.approval_id}`);
      backgroundDirty.sessions = true;
      backgroundDirty.stats = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshApprovals();
      }
      break;
    }
    case "human_input_requested": {
      const req = evt.data;
      storeSignals.pendingHumanInputs.update((list) => {
        const filtered = list.filter((item) => item.request_id !== req.request_id);
        return [{ ...req, created_at: new Date().toISOString() }, ...filtered];
      });
      updateDockBadge(untracked(getPendingAttentionCount));
      backgroundDirty.sessions = true;
      backgroundDirty.watchedTrace = true;
      if (daemonReady) {
        void refreshHumanInputs();
      }
      break;
    }
    case "human_input_resolved": {
      const ev = evt.data;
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
    case "run_finished": {
      const r = evt.data.run;
      trackTrayRunFinished(r.trace_id);
      recordLiveRun(r);
      clearStreamingOutput(r.trace_id);
      backgroundDirty.sessions = true;
      backgroundDirty.health = true;
      backgroundDirty.stats = true;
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
    case "workspace_changed": {
      if (evt.data.workspace_id === untracked(getActiveWorkspaceId)) {
        backgroundDirty.workspaceAll = true;
      }
      backgroundDirty.stats = true;
      break;
    }
    case "panel_updated": {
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
      recordLiveRun(r);
      trackTrayRunStarted(r);
      storeSignals.streamingOutputs.update((prev) => ({ ...prev, [r.trace_id]: "" }));
      if (daemonReady) {
        void refreshSessions();
        void refreshHealth();
        void refreshStats();
      }
      if (
        getSelectedTraceId() === r.trace_id ||
        (!getSelectedTraceId() && r.origin?.kind !== "debug" && r.origin?.kind !== "eval")
      ) {
        if (storeSignals.runDetailOpen() && daemonReady) {
          void selectTrace(r.trace_id);
        } else {
          storeSignals.selectedTraceId.set(r.trace_id);
        }
      }
      refreshIfWatchingTrace(r.trace_id);
      storeSignals.conversationRevision.update((n) => n + 1);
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
      refreshIfWatchingTrace(evt.data.trace_id);
      break;
    }
    case "step_stream_delta": {
      const tid = evt.data.trace_id;
      storeSignals.streamingOutputs.update((prev) => ({
        ...prev,
        [tid]: (prev[tid] ?? "") + evt.data.delta,
      }));
      break;
    }
    case "step_finished": {
      refreshIfWatchingTrace(evt.data.trace_id);
      break;
    }
    case "approval_requested": {
      const apr = evt.data.approval;
      if (daemonReady) {
        void refreshApprovals();
        void refreshSessions();
        void refreshStats();
      }
      refreshIfWatchingTrace(apr.trace_id);
      void notifyPendingApproval(apr);
      break;
    }
    case "approval_resolved": {
      const apr = evt.data.approval;
      dismissToast(`apr_${apr.approval_id}`);
      if (daemonReady) {
        void refreshApprovals();
        void refreshStats();
      }
      refreshIfWatchingTrace(apr.trace_id);
      break;
    }
    case "human_input_requested": {
      const req = evt.data;
      storeSignals.pendingHumanInputs.update((list) => {
        const filtered = list.filter((item) => item.request_id !== req.request_id);
        return [{ ...req, created_at: new Date().toISOString() }, ...filtered];
      });
      updateDockBadge(getPendingAttentionCount());
      if (daemonReady) {
        void refreshHumanInputs();
        void refreshSessions();
      }
      refreshIfWatchingTrace(req.trace_id);
      break;
    }
    case "human_input_resolved": {
      const ev = evt.data;
      storeSignals.pendingHumanInputs.update((list) =>
        list.filter((item) => item.request_id !== ev.request_id),
      );
      updateDockBadge(getPendingAttentionCount());
      if (daemonReady) {
        void refreshHumanInputs();
        void refreshSessions();
      }
      refreshIfWatchingTrace(ev.trace_id);
      break;
    }
    case "run_finished": {
      const r = evt.data.run;
      trackTrayRunFinished(r.trace_id);
      recordLiveRun(r);
      clearStreamingOutput(r.trace_id);
      if (daemonReady) {
        void refreshSessions();
        void refreshHealth();
        void refreshStats();
        if (
          r.source === "schedule" ||
          getScheduleStatuses().some((s) => s.workflow_name === r.workflow_name) ||
          (r.total_tokens?.total_tokens ?? 0) > 0
        ) {
          void refreshSchedules();
        }
        if ((r.total_tokens?.total_tokens ?? 0) > 0 && r.workspace_id === getActiveWorkspaceId()) {
          void refreshWorkflows(r.workspace_id);
        }
        if (
          r.workspace_id === getActiveWorkspaceId() &&
          r.origin?.kind !== "eval" &&
          r.origin?.kind !== "debug"
        ) {
          void refreshKnowledgeGaps(r.workspace_id);
        }
      }
      refreshIfWatchingTrace(r.trace_id);
      storeSignals.conversationRevision.update((n) => n + 1);
      if (r.status === "failed") {
        pushToast({
          title: L(`Run failed: ${r.workflow_name}`, `运行失败：${r.workflow_name}`),
          description: r.error ?? L("Check step trace for details", "请查看步骤追踪详情"),
          tone: "danger",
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
        void refreshHealth();
      }
      break;
    }
    case "workspace_changed": {
      if (!daemonReady) break;
      if (evt.data.workspace_id === getActiveWorkspaceId()) {
        void refreshWorkflows(evt.data.workspace_id);
        void refreshTools(evt.data.workspace_id);
        void refreshConnections(evt.data.workspace_id).catch(() => {});
        void refreshActors(evt.data.workspace_id).catch(() => {});
        void refreshWorkspaceConfig(evt.data.workspace_id).catch(() => {});
        void refreshWorkspaceTests(evt.data.workspace_id);
        void refreshWorkspaceEvals(evt.data.workspace_id);
        void refreshKnowledgeGaps(evt.data.workspace_id);
        void refreshActiveWorkflowDiagnostics(evt.data.workspace_id);
        void refreshSchedules(evt.data.workspace_id);
        void refreshServices(evt.data.workspace_id);
        void refreshPanels(evt.data.workspace_id).then(() => {
          const activePanel = untracked(storeSignals.activePanelName);
          const snaps = untracked(storeSignals.panelSnapshots);
          if (activePanel && snaps[activePanel]) {
            void reloadPanel(activePanel, evt.data.workspace_id);
          }
        });
      }
      void refreshStats();
      break;
    }
    case "panel_updated": {
      if (!daemonReady) break;
      if (evt.data.workspace_id === getActiveWorkspaceId()) {
        void fetchPanelSnapshot(evt.data.panel_name, evt.data.workspace_id);
      }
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
