import { type Accessor, type Signal, signal, untracked } from "nsh";
import { getNotificationPrefs } from "../../lib/preferences";
import { isTerminalRunStatus } from "../../lib/statusFormat";
import {
  planApprovalExpiredNotification,
  planApprovalNotification,
  planFailureNotification,
  planHumanInputNotification,
} from "../../lib/systemNotifications";
import type { DesktopHostPort } from "../ports/desktopHostPort";
import type {
  ActiveRunSummary,
  ApprovalRequestRecord,
  AutorunStreakTransition,
  HumanInputRequestRecord,
  RunRecord,
  WorkflowSummary,
} from "../protocolTypes";

const TRAY_TRANSIENT_DELAY_MS = 1000;
const MAX_TERMINAL_TRAY_IDS = 256;
const MAX_LIVE_TERMINAL_RUNS = 24;
const MAX_STREAM_TRACES = 64;

interface TrayTrackedRun {
  timer: ReturnType<typeof setTimeout> | null;
  matured: boolean;
}

export interface TrayAndRunTrackerDeps {
  host: DesktopHostPort;
  getNow: () => number;
  isWindowVisible: () => boolean;
  getWorkflows: () => readonly WorkflowSummary[];
}

export interface TrayAndRunTracker {
  readonly liveRunRecords: Accessor<Record<string, RunRecord>>;
  readonly trayMaturedTraceIds: Accessor<string[]>;
  getStreamingText(traceId: string): string;
  appendStreamDelta(traceId: string, delta: string): void;
  clearStream(traceId: string): void;
  upsertLiveRun(run: RunRecord, opts?: { autorunStreak?: AutorunStreakTransition | null }): void;
  syncTraySnapshotFromStats(activeRuns: readonly ActiveRunSummary[]): void;
  scheduleWatchedTraceRefresh(traceId: string, delayMs: number, fn: () => void): void;
  clearWatchedTraceRefresh(traceId: string): void;
  notifyPendingApproval(apr: ApprovalRequestRecord): void;
  notifyPendingHumanInput(req: HumanInputRequestRecord): void;
  notifyFailedRun(run: RunRecord, streak?: AutorunStreakTransition | null): void;
  notifyApprovalExpired(apr: ApprovalRequestRecord): void;
  closeGateNotification(traceId: string): void;
  dispose(): void;
}

function isTrayTrackableOrigin(kindOrSource?: string | null): boolean {
  const kind = (kindOrSource ?? "").trim().toLowerCase();
  return kind !== "eval" && kind !== "debug";
}

function isActiveStatus(status: RunRecord["status"]): boolean {
  return (
    status === "queued" ||
    status === "running" ||
    status === "waiting_approval" ||
    status === "waiting_input"
  );
}

/**
 * Instance-scoped tracker for live Run progress, streaming text deltas, Tray
 * 1s maturity delay, watched-trace debounce timers, and OS Notifications.
 */
export function createTrayAndRunTracker(deps: TrayAndRunTrackerDeps): TrayAndRunTracker {
  const liveRunRecordsSignal = signal<Record<string, RunRecord>>({});
  const trayMaturedTraceIdsSignal = signal<string[]>([]);

  const streamingByTrace = new Map<string, Signal<string>>();
  const streamLruOrder: string[] = [];
  const liveTerminalOrder: string[] = [];
  const activeTrayRuns = new Map<string, TrayTrackedRun>();
  const terminalTrayRunSet = new Set<string>();
  const terminalTrayRunOrder: string[] = [];
  const watchedTraceTimers = new Map<string, ReturnType<typeof setTimeout>>();

  const recomputeTrayMaturedIds = () => {
    const matured: string[] = [];
    for (const [traceId, entry] of activeTrayRuns.entries()) {
      if (entry.matured) matured.push(traceId);
    }
    trayMaturedTraceIdsSignal.set(matured);
  };

  const rememberTerminalTrayId = (traceId: string) => {
    if (!traceId || terminalTrayRunSet.has(traceId)) return;
    terminalTrayRunSet.add(traceId);
    terminalTrayRunOrder.push(traceId);
    while (terminalTrayRunOrder.length > MAX_TERMINAL_TRAY_IDS) {
      const oldest = terminalTrayRunOrder.shift();
      if (oldest) terminalTrayRunSet.delete(oldest);
    }
  };

  const untrackTrayRun = (traceId: string, markTerminal: boolean) => {
    const existing = activeTrayRuns.get(traceId);
    if (existing?.timer) {
      clearTimeout(existing.timer);
    }
    const deleted = activeTrayRuns.delete(traceId);
    if (markTerminal) {
      rememberTerminalTrayId(traceId);
    }
    if (deleted) {
      recomputeTrayMaturedIds();
    }
  };

  const trackActiveTrayRun = (traceId: string, startedAtIso?: string | null) => {
    if (!traceId || terminalTrayRunSet.has(traceId) || activeTrayRuns.has(traceId)) {
      return;
    }
    const startedMs = startedAtIso ? Date.parse(startedAtIso) : NaN;
    const elapsedMs = Number.isFinite(startedMs) ? Math.max(0, deps.getNow() - startedMs) : 0;
    const remaining = Math.max(0, TRAY_TRANSIENT_DELAY_MS - elapsedMs);
    if (remaining === 0) {
      activeTrayRuns.set(traceId, { timer: null, matured: true });
      recomputeTrayMaturedIds();
      return;
    }
    const entry: TrayTrackedRun = {
      matured: false,
      timer: setTimeout(() => {
        const cur = activeTrayRuns.get(traceId);
        if (!cur) return;
        cur.timer = null;
        if (!cur.matured) {
          cur.matured = true;
          recomputeTrayMaturedIds();
        }
      }, remaining),
    };
    activeTrayRuns.set(traceId, entry);
  };

  const ensureStreamSignal = (traceId: string): Signal<string> => {
    let s = streamingByTrace.get(traceId);
    if (!s) {
      s = signal("");
      streamingByTrace.set(traceId, s);
      streamLruOrder.push(traceId);
      while (streamLruOrder.length > MAX_STREAM_TRACES) {
        const oldest = streamLruOrder.shift();
        if (oldest && oldest !== traceId) {
          streamingByTrace.delete(oldest);
        }
      }
    }
    return s;
  };

  const notifyPlan = (plan: ReturnType<typeof planFailureNotification>) => {
    if (!plan) return;
    void deps.host.notify(plan).catch(() => {});
  };

  return {
    liveRunRecords: liveRunRecordsSignal,
    trayMaturedTraceIds: trayMaturedTraceIdsSignal,

    getStreamingText(traceId: string): string {
      if (!traceId) return "";
      return ensureStreamSignal(traceId)();
    },

    appendStreamDelta(traceId: string, delta: string): void {
      if (!traceId || !delta) return;
      ensureStreamSignal(traceId).update((prev) => prev + delta);
    },

    clearStream(traceId: string): void {
      if (!traceId) return;
      const existing = streamingByTrace.get(traceId);
      if (existing) {
        existing.set("");
      }
    },

    upsertLiveRun(run: RunRecord, opts?: { autorunStreak?: AutorunStreakTransition | null }): void {
      if (!run?.trace_id) return;
      const tid = run.trace_id;
      const next = { ...untracked(liveRunRecordsSignal), [tid]: run };

      if (isTerminalRunStatus(run.status)) {
        const idx = liveTerminalOrder.indexOf(tid);
        if (idx >= 0) liveTerminalOrder.splice(idx, 1);
        liveTerminalOrder.push(tid);
        while (liveTerminalOrder.length > MAX_LIVE_TERMINAL_RUNS) {
          const evict = liveTerminalOrder.shift();
          if (evict && evict !== tid && isTerminalRunStatus(next[evict]?.status ?? "")) {
            delete next[evict];
          }
        }
        untrackTrayRun(tid, true);
        if (run.final_output || run.status === "cancelled") {
          streamingByTrace.get(tid)?.set("");
        }
        if (run.status === "failed") {
          notifyPlan(
            planFailureNotification(
              run,
              getNotificationPrefs(),
              untracked(deps.getWorkflows),
              opts?.autorunStreak,
            ),
          );
        }
      } else {
        const idx = liveTerminalOrder.indexOf(tid);
        if (idx >= 0) liveTerminalOrder.splice(idx, 1);
        if (
          isActiveStatus(run.status) &&
          !run.parent_trace_id &&
          isTrayTrackableOrigin(run.origin?.kind || run.source)
        ) {
          trackActiveTrayRun(tid, run.started_at);
        }
      }

      liveRunRecordsSignal.set(next);
    },

    syncTraySnapshotFromStats(activeRuns: readonly ActiveRunSummary[]): void {
      const stillActive = new Set<string>();
      for (const item of activeRuns) {
        if (!item.trace_id || !isTrayTrackableOrigin(item.source)) continue;
        stillActive.add(item.trace_id);
        trackActiveTrayRun(item.trace_id, item.started_at);
      }
      let changed = false;
      for (const [tid, entry] of Array.from(activeTrayRuns.entries())) {
        if (!stillActive.has(tid)) {
          if (entry.timer) clearTimeout(entry.timer);
          activeTrayRuns.delete(tid);
          changed = true;
        }
      }
      if (changed) recomputeTrayMaturedIds();
    },

    scheduleWatchedTraceRefresh(traceId: string, delayMs: number, fn: () => void): void {
      const prev = watchedTraceTimers.get(traceId);
      if (prev) clearTimeout(prev);
      const timer = setTimeout(() => {
        watchedTraceTimers.delete(traceId);
        fn();
      }, delayMs);
      watchedTraceTimers.set(traceId, timer);
    },

    clearWatchedTraceRefresh(traceId: string): void {
      const prev = watchedTraceTimers.get(traceId);
      if (prev) {
        clearTimeout(prev);
        watchedTraceTimers.delete(traceId);
      }
    },

    notifyPendingApproval(apr: ApprovalRequestRecord): void {
      notifyPlan(
        planApprovalNotification(apr, getNotificationPrefs(), untracked(deps.getWorkflows)),
      );
    },

    notifyPendingHumanInput(req: HumanInputRequestRecord): void {
      notifyPlan(
        planHumanInputNotification(req, getNotificationPrefs(), untracked(deps.getWorkflows)),
      );
    },

    notifyFailedRun(run: RunRecord, streak?: AutorunStreakTransition | null): void {
      notifyPlan(
        planFailureNotification(run, getNotificationPrefs(), untracked(deps.getWorkflows), streak),
      );
    },

    notifyApprovalExpired(apr: ApprovalRequestRecord): void {
      notifyPlan(
        planApprovalExpiredNotification(apr, getNotificationPrefs(), untracked(deps.getWorkflows)),
      );
    },

    closeGateNotification(traceId: string): void {
      if (!traceId) return;
      deps.host.closeNotification(`trace:${traceId}`);
    },

    dispose(): void {
      for (const entry of activeTrayRuns.values()) {
        if (entry.timer) clearTimeout(entry.timer);
      }
      activeTrayRuns.clear();
      for (const timer of watchedTraceTimers.values()) {
        clearTimeout(timer);
      }
      watchedTraceTimers.clear();
      streamingByTrace.clear();
      streamLruOrder.length = 0;
      liveTerminalOrder.length = 0;
      terminalTrayRunSet.clear();
      terminalTrayRunOrder.length = 0;
      trayMaturedTraceIdsSignal.set([]);
    },
  };
}
