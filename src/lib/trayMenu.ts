import type { MenuItem, TrayTitleRun } from "nsh/desktop";
import type {
  ApprovalRequestRecord,
  DaemonHealth,
  HumanInputRequestRecord,
  ManagedServiceStatus,
  RunRecord,
  SessionSummary,
  WorkflowSummary,
  WorkspaceRecord,
} from "../store/types";
import { L } from "./i18n";
import type { NotificationModePref, QuickRunPreset } from "./preferences";
import { resolveWorkspaceName, runStatusLabel } from "./statusFormat";
import { formatDuration } from "./time";

export interface TrayMenuDetachedPanel {
  workspaceId: string;
  panelName: string;
  title?: string;
  workspaceName?: string;
}

export interface TrayMenuState {
  activeWorkspaceId?: string | null;
  workspaceName?: string | null;
  workspaces?: readonly Pick<WorkspaceRecord, "id" | "name">[];
  daemonHealth?: DaemonHealth | null;
  bootError?: string | null;
  runningCount: number;
  maturedRunningTraceIds?: readonly string[];
  liveRunRecords?: Readonly<
    Record<string, Pick<RunRecord, "trace_id" | "workflow_name" | "started_at" | "status">>
  >;
  serviceStatuses: readonly ManagedServiceStatus[];
  pendingApprovals: readonly ApprovalRequestRecord[];
  pendingHumanInputs: readonly HumanInputRequestRecord[];
  problemWorkflowCount?: number;
  pinnedPresets: readonly QuickRunPreset[];
  sessions: readonly SessionSummary[];
  workflows: readonly WorkflowSummary[];
  nowMs?: number;
  crashedServiceTtlMs?: number;
  recentRunMaxAgeMs?: number;
  notificationMode?: NotificationModePref;
  detachedPanels?: readonly TrayMenuDetachedPanel[];
  availableUpdateVersion?: string | null;
}

export interface TrayMenuCallbacks {
  onShowWindow: () => void;
  onOpenOverview: () => void;
  onOpenOverviewProblems?: () => void;
  onOpenRunsList: () => void;
  onOpenRunDetail: (traceId: string) => void;
  onOpenEngineSettings: () => void;
  onOpenBackgroundServices: () => void;
  onNewRun: () => void;
  onLaunchPreset: (preset: QuickRunPreset) => void;
  onSetNotificationMode?: (mode: NotificationModePref) => void;
  onFocusDetachedPanel?: (workspaceId: string, panelName: string) => void;
  onDockAllDetachedPanels?: () => void;
  onOpenUpdate?: () => void;
  onQuit: () => void;
}

export interface TrayDescriptor {
  tooltip: string;
  title: TrayTitleRun[] | undefined;
  menu: MenuItem[];
  nextExpiryAtMs: number | null;
}

export const TRAY_CRASHED_SERVICE_TTL_MS = 10 * 60 * 1000;
export const TRAY_RECENT_RUN_MAX_AGE_MS = 3 * 24 * 60 * 60 * 1000;
const MAX_TRAY_PENDING_ITEMS = 6;
const MAX_TRAY_RECENT_RUNS = 5;

function parseIsoMs(value?: string | null): number | null {
  const trimmed = value?.trim();
  if (!trimmed) return null;
  const ms = Date.parse(trimmed);
  return Number.isNaN(ms) ? null : ms;
}

function sessionTimestampMs(s: SessionSummary): number | null {
  return parseIsoMs(s.updated_at) ?? parseIsoMs(s.started_at);
}

function formatTrayRelativeTime(tsMs: number | null, nowMs: number): string {
  if (tsMs === null) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - tsMs) / 1000));
  if (diffSec < 60) return L("just now", "刚刚");
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return L(`${mins}m ago`, `${mins} 分钟前`);
  const hours = Math.floor(mins / 60);
  if (hours < 24) return L(`${hours}h ago`, `${hours} 小时前`);
  const days = Math.floor(hours / 24);
  return L(`${days}d ago`, `${days} 天前`);
}

function nextRecentRunRefreshAtMs(
  tsMs: number | null,
  nowMs: number,
  maxAgeMs: number,
): number | null {
  if (tsMs === null || maxAgeMs <= 0) return null;
  const expiresAt = tsMs + maxAgeMs;
  if (expiresAt <= nowMs) return null;
  const elapsedMs = Math.max(0, nowMs - tsMs);
  const stepMs = elapsedMs < 3_600_000 ? 60_000 : elapsedMs < 86_400_000 ? 3_600_000 : 86_400_000;
  const nextTick = tsMs + (Math.floor(elapsedMs / stepMs) + 1) * stepMs;
  return Math.min(nextTick, expiresAt);
}

function serviceCrashTimestampMs(svc: ManagedServiceStatus): number | null {
  return parseIsoMs(svc.stopped_at) ?? parseIsoMs(svc.started_at);
}

function isFreshCrashedService(
  svc: ManagedServiceStatus,
  nowMs: number,
  ttlMs: number,
): boolean {
  if (svc.state !== "crashed") return false;
  const ts = serviceCrashTimestampMs(svc);
  if (ts === null) return true;
  return nowMs - ts < ttlMs;
}

function isActivePendingApproval(apr: ApprovalRequestRecord, nowMs: number): boolean {
  if (apr.status && apr.status !== "pending") return false;
  const exp = parseIsoMs(apr.expires_at);
  if (exp !== null && exp <= nowMs) return false;
  return true;
}

function isActivePendingHumanInput(req: HumanInputRequestRecord, nowMs: number): boolean {
  const exp = parseIsoMs(req.expires_at);
  if (exp !== null && exp <= nowMs) return false;
  return true;
}

function isIsolatedOrigin(source?: string | null, originKind?: string | null): boolean {
  const kind = (originKind || source || "").trim().toLowerCase();
  return kind === "debug" || kind === "eval";
}

/** Build native menu bar Tray title, tooltip, and click-to-open MenuItem tree from reactive store state. */
function buildMenuDescriptor(
  state: TrayMenuState,
  actions: TrayMenuCallbacks,
  opts: { includeMute: boolean; includeQuit: boolean },
): TrayDescriptor {
  const wfTitleByName = new Map<string, string>();
  for (const wf of state.workflows) {
    const label = wf.title?.trim() || wf.name;
    wfTitleByName.set(wf.name, label);
  }
  const resolveWfTitle = (name: string) => wfTitleByName.get(name) ?? name;

  const nowMs = state.nowMs ?? Date.now();
  const crashedTtlMs = Math.max(0, state.crashedServiceTtlMs ?? TRAY_CRASHED_SERVICE_TTL_MS);
  const recentMaxAgeMs = Math.max(0, state.recentRunMaxAgeMs ?? TRAY_RECENT_RUN_MAX_AGE_MS);

  const engineHealthy = Boolean(
    state.daemonHealth &&
      (!state.daemonHealth.status || state.daemonHealth.status === "ok") &&
      !state.bootError,
  );
  const crashedServices = state.serviceStatuses.filter((s) =>
    isFreshCrashedService(s, nowMs, crashedTtlMs),
  );
  const activePendingApprovals = state.pendingApprovals.filter((apr) =>
    isActivePendingApproval(apr, nowMs),
  );
  const activePendingHumanInputs = state.pendingHumanInputs.filter((req) =>
    isActivePendingHumanInput(req, nowMs),
  );
  const pendingCount = activePendingApprovals.length + activePendingHumanInputs.length;
  const problemCount = Math.max(0, state.problemWorkflowCount ?? 0);
  const runningCount = Math.max(0, state.runningCount);

  let nextExpiryAtMs: number | null = null;
  const considerExpiry = (ts: number | null) => {
    if (ts !== null && ts > nowMs && (nextExpiryAtMs === null || ts < nextExpiryAtMs)) {
      nextExpiryAtMs = ts;
    }
  };
  for (const svc of crashedServices) {
    const ts = serviceCrashTimestampMs(svc);
    if (ts !== null) considerExpiry(ts + crashedTtlMs);
  }
  for (const apr of activePendingApprovals) {
    considerExpiry(parseIsoMs(apr.expires_at));
  }
  for (const req of activePendingHumanInputs) {
    considerExpiry(parseIsoMs(req.expires_at));
  }

  let title: TrayTitleRun[] | undefined;
  if (!engineHealthy || crashedServices.length > 0) {
    title = [{ text: L(" Abnormal", " 异常") }];
  } else if (pendingCount > 0) {
    title = [{ text: L(` ${pendingCount} pending`, ` ${pendingCount} 待处理`) }];
  } else if (problemCount > 0) {
    title = [
      {
        text:
          problemCount === 1
            ? L(" 1 problem", " 1 个问题")
            : L(` ${problemCount} problems`, ` ${problemCount} 个问题`),
      },
    ];
  } else if (runningCount > 0) {
    title = [{ text: L(` ${runningCount} running`, ` ${runningCount} 运行中`) }];
  }

  const activeRunningItems: Array<{
    traceId: string;
    workflowTitle: string;
    startedAtMs: number | null;
  }> = [];
  if (runningCount > 0) {
    const sessionByTraceId = new Map<string, SessionSummary>();
    for (const s of state.sessions) {
      sessionByTraceId.set(s.latest_trace_id, s);
    }
    const seenTraceIds = new Set<string>();
    for (const traceId of state.maturedRunningTraceIds ?? []) {
      if (!traceId || seenTraceIds.has(traceId)) continue;
      const liveRec = state.liveRunRecords?.[traceId];
      const sess = sessionByTraceId.get(traceId);
      const wfName = liveRec?.workflow_name ?? sess?.workflow_name;
      if (!wfName) continue;
      seenTraceIds.add(traceId);
      activeRunningItems.push({
        traceId,
        workflowTitle: resolveWfTitle(wfName),
        startedAtMs: parseIsoMs(liveRec?.started_at ?? sess?.started_at),
      });
    }
    if (activeRunningItems.length === 0 && !state.maturedRunningTraceIds) {
      for (const s of state.sessions) {
        if (isIsolatedOrigin(s.source, s.origin?.kind)) continue;
        const isLive =
          s.status === "running" ||
          s.status === "queued" ||
          s.status === "waiting_approval" ||
          s.status === "waiting_input";
        if (!isLive || seenTraceIds.has(s.latest_trace_id)) continue;
        seenTraceIds.add(s.latest_trace_id);
        activeRunningItems.push({
          traceId: s.latest_trace_id,
          workflowTitle: resolveWfTitle(s.workflow_name),
          startedAtMs: parseIsoMs(s.started_at),
        });
      }
    }
  }

  let statusItem: MenuItem;
  if (!engineHealthy) {
    statusItem = {
      label: L("Engine Status: Abnormal — View Details…", "引擎状态：异常 — 查看详情…"),
      onSelect: actions.onOpenEngineSettings,
    };
  } else if (crashedServices.length > 0) {
    statusItem = {
      label:
        crashedServices.length === 1
          ? L("Background Services: 1 crashed — Manage…", "后台服务：1 个异常退出 — 管理…")
          : L(
              `Background Services: ${crashedServices.length} crashed — Manage…`,
              `后台服务：${crashedServices.length} 个异常退出 — 管理…`,
            ),
      onSelect: actions.onOpenBackgroundServices,
    };
  } else if (runningCount > 0) {
    if (runningCount === 1 && activeRunningItems.length === 1) {
      const only = activeRunningItems[0];
      statusItem = {
        label: L(
          `Running: ${only.workflowTitle} — View…`,
          `正在运行：${only.workflowTitle} — 查看…`,
        ),
        onSelect: () => actions.onOpenRunDetail(only.traceId),
      };
    } else if (activeRunningItems.length > 0) {
      const visibleActive = activeRunningItems.slice(0, MAX_TRAY_RECENT_RUNS);
      for (const item of visibleActive) {
        considerExpiry(nextRecentRunRefreshAtMs(item.startedAtMs, nowMs, recentMaxAgeMs));
      }
      statusItem = {
        label: L(
          `Running (${runningCount}): ${visibleActive[0].workflowTitle} +${runningCount - 1}`,
          `正在运行 (${runningCount})：${visibleActive[0].workflowTitle} 等`,
        ),
        submenu: [
          ...visibleActive.map((item) => {
            const rel = formatTrayRelativeTime(item.startedAtMs, nowMs);
            const timeText = rel ? ` · ${rel}` : "";
            return {
              label: `${item.workflowTitle}${timeText}`,
              onSelect: () => actions.onOpenRunDetail(item.traceId),
            } satisfies MenuItem;
          }),
          { type: "separator" },
          {
            label: L("View All Runs…", "查看全部运行记录…"),
            onSelect: actions.onOpenRunsList,
          },
        ],
      };
    } else {
      statusItem = {
        label:
          runningCount === 1
            ? L("Engine Healthy · 1 running — View Runs…", "引擎正常 · 1 条正在运行 — 查看…")
            : L(
                `Engine Healthy · ${runningCount} running — View Runs…`,
                `引擎正常 · ${runningCount} 条正在运行 — 查看…`,
              ),
        onSelect: actions.onOpenRunsList,
      };
    }
  } else {
    const wsLabel = state.workspaceName?.trim();
    statusItem = {
      label: wsLabel
        ? L(`Engine Healthy · ${wsLabel}`, `引擎正常 · ${wsLabel}`)
        : L("Engine Healthy", "引擎正常"),
      disabled: true,
    };
  }

  const menu: MenuItem[] = [
    {
      label: L("Show Marklet Window", "显示 Marklet 主窗口"),
      onSelect: actions.onShowWindow,
    },
    statusItem,
  ];

  const cleanUpdateVer = state.availableUpdateVersion?.trim().replace(/^v/i, "");
  if (cleanUpdateVer && actions.onOpenUpdate) {
    menu.push({
      label: L(
        `Update Available: v${cleanUpdateVer} — View…`,
        `发现新版本 v${cleanUpdateVer} — 查看…`,
      ),
      onSelect: actions.onOpenUpdate,
    });
  }

  if (problemCount > 0) {
    menu.push({
      label:
        problemCount === 1
          ? L("1 workflow has problems — View…", "1 个工作流存在问题 — 查看…")
          : L(
              `${problemCount} workflows have problems — View…`,
              `${problemCount} 个工作流存在问题 — 查看…`,
            ),
      onSelect: actions.onOpenOverviewProblems ?? actions.onOpenOverview,
    });
  }

  if (pendingCount > 0) {
    menu.push({ type: "separator" });
    menu.push({
      label: L(`Needs Attention (${pendingCount})`, `待处理 (${pendingCount})`),
      disabled: true,
    });

    const knownWorkspaces: Array<Pick<WorkspaceRecord, "id" | "name">> = [
      ...(state.workspaces ?? []),
    ];
    const seenKnownWs = new Set(knownWorkspaces.map((w) => w.id));
    const registerKnownWs = (id?: string | null, name?: string | null) => {
      const cleanId = id?.trim();
      const cleanName = name?.trim();
      if (cleanId && cleanName && !seenKnownWs.has(cleanId)) {
        seenKnownWs.add(cleanId);
        knownWorkspaces.push({ id: cleanId, name: cleanName });
      }
    };
    registerKnownWs(state.activeWorkspaceId, state.workspaceName);
    for (const s of state.sessions) registerKnownWs(s.workspace_id, s.workspace_name);
    for (const svc of state.serviceStatuses) registerKnownWs(svc.workspace_id, svc.workspace_name);
    for (const apr of activePendingApprovals) registerKnownWs(apr.workspace_id, apr.workspace_name);
    for (const req of activePendingHumanInputs) registerKnownWs(req.workspace_id, req.workspace_name);

    const distinctWsIds = new Set<string>();
    if (state.activeWorkspaceId?.trim()) distinctWsIds.add(state.activeWorkspaceId.trim());
    for (const apr of activePendingApprovals) {
      if (apr.workspace_id?.trim()) distinctWsIds.add(apr.workspace_id.trim());
    }
    for (const req of activePendingHumanInputs) {
      if (req.workspace_id?.trim()) distinctWsIds.add(req.workspace_id.trim());
    }
    const hasMultipleWorkspaces =
      (state.workspaces?.length ?? 0) > 1 ||
      (state.daemonHealth?.workspaces_count ?? 0) > 1 ||
      distinctWsIds.size > 1;

    const needsWsAttribution = (workspaceId: string) =>
      hasMultipleWorkspaces ||
      Boolean(
        state.activeWorkspaceId &&
          workspaceId &&
          workspaceId !== state.activeWorkspaceId,
      );

    const combinedPending: Array<{ createdAt: string; item: MenuItem }> = [
      ...activePendingApprovals.map((apr) => {
        const wfTitle = apr.workflow_title?.trim() || resolveWfTitle(apr.workflow_name);
        const wsLabel = needsWsAttribution(apr.workspace_id)
          ? resolveWorkspaceName(apr.workspace_id, apr.workspace_name, knownWorkspaces)
          : "";
        return {
          createdAt: apr.created_at,
          item: {
            label: wsLabel
              ? L(
                  `Approve: ${apr.tool_name} (${wfTitle} · ${wsLabel})`,
                  `待审批：${apr.tool_name}（${wfTitle} · ${wsLabel}）`,
                )
              : L(
                  `Approve: ${apr.tool_name} (${wfTitle})`,
                  `待审批：${apr.tool_name}（${wfTitle}）`,
                ),
            onSelect: () => actions.onOpenRunDetail(apr.trace_id),
          } satisfies MenuItem,
        };
      }),
      ...activePendingHumanInputs.map((req) => {
        const wfTitle = req.workflow_title?.trim() || resolveWfTitle(req.workflow_name);
        const wsLabel = needsWsAttribution(req.workspace_id)
          ? resolveWorkspaceName(req.workspace_id, req.workspace_name, knownWorkspaces)
          : "";
        return {
          createdAt: req.created_at,
          item: {
            label: wsLabel
              ? L(
                  `Input needed: ${wfTitle} · ${req.step_id} (${wsLabel})`,
                  `待填写：${wfTitle} · ${req.step_id}（${wsLabel}）`,
                )
              : L(
                  `Input needed: ${wfTitle} · ${req.step_id}`,
                  `待填写：${wfTitle} · ${req.step_id}`,
                ),
            onSelect: () => actions.onOpenRunDetail(req.trace_id),
          } satisfies MenuItem,
        };
      }),
    ].sort((a, b) => b.createdAt.localeCompare(a.createdAt));

    for (const entry of combinedPending.slice(0, MAX_TRAY_PENDING_ITEMS)) {
      menu.push(entry.item);
    }

    if (pendingCount > MAX_TRAY_PENDING_ITEMS) {
      menu.push({
        label: L(
          `View all ${pendingCount} pending items…`,
          `查看全部 ${pendingCount} 项待处理…`,
        ),
        onSelect: actions.onOpenOverview,
      });
    }
  }

  menu.push({ type: "separator" });
  menu.push({
    label: L("New Workflow Run…", "新建工作流运行…"),
    shortcut: "mod+n",
    onSelect: actions.onNewRun,
  });

  if (state.pinnedPresets.length > 0) {
    menu.push({
      label: L(
        `Quick Runs (${state.pinnedPresets.length})`,
        `快捷运行 (${state.pinnedPresets.length})`,
      ),
      submenu: state.pinnedPresets.map((preset) => ({
        label: `${preset.title} (${resolveWfTitle(preset.workflow)})`,
        onSelect: () => actions.onLaunchPreset(preset),
      })),
    });
  } else {
    menu.push({
      label: L("Quick Runs (No pinned presets)", "快捷运行（暂无固定预设）"),
      disabled: true,
    });
  }

  const maturedRunningSet = state.maturedRunningTraceIds
    ? new Set(state.maturedRunningTraceIds)
    : null;
  const recentRuns = state.sessions
    .filter((s) => {
      if (isIsolatedOrigin(s.source, s.origin?.kind)) return false;
      if (
        maturedRunningSet &&
        (s.status === "running" || s.status === "queued") &&
        !maturedRunningSet.has(s.latest_trace_id)
      ) {
        return false;
      }
      const ts = sessionTimestampMs(s);
      if (ts !== null && nowMs - ts >= recentMaxAgeMs) return false;
      return true;
    })
    .slice(0, MAX_TRAY_RECENT_RUNS);

  for (const s of recentRuns) {
    considerExpiry(nextRecentRunRefreshAtMs(sessionTimestampMs(s), nowMs, recentMaxAgeMs));
  }

  if (recentRuns.length > 0) {
    menu.push({
      label: L("Recent Runs", "最近运行"),
      submenu: [
        ...recentRuns.map((s) => {
          const statusText = runStatusLabel(s.status);
          const durText = s.latency_ms > 0 ? ` · ${formatDuration(s.latency_ms)}` : "";
          const relText = formatTrayRelativeTime(sessionTimestampMs(s), nowMs);
          const timeText = relText ? ` · ${relText}` : "";
          return {
            label: `${resolveWfTitle(s.workflow_name)} — ${statusText}${durText}${timeText}`,
            onSelect: () => actions.onOpenRunDetail(s.latest_trace_id),
          } satisfies MenuItem;
        }),
        { type: "separator" },
        {
          label: L("View All Runs…", "查看全部运行记录…"),
          onSelect: actions.onOpenRunsList,
        },
      ],
    });
  } else {
    menu.push({
      label: L("Recent Runs (None yet)", "最近运行（暂无记录）"),
      disabled: true,
    });
  }

  const detachedPanels = state.detachedPanels ?? [];
  if (
    detachedPanels.length > 0 &&
    (actions.onFocusDetachedPanel || actions.onDockAllDetachedPanels)
  ) {
    const subItems: MenuItem[] = detachedPanels.map((p) => {
      const displayTitle = p.title?.trim() || p.panelName;
      const wsLabel = p.workspaceName?.trim();
      return {
        label: wsLabel ? `${displayTitle} (${wsLabel})` : displayTitle,
        onSelect: () => actions.onFocusDetachedPanel?.(p.workspaceId, p.panelName),
      };
    });
    if (actions.onDockAllDetachedPanels) {
      subItems.push({ type: "separator" });
      subItems.push({
        label: L("Dock All to Main Window", "全部收回主窗口"),
        onSelect: actions.onDockAllDetachedPanels,
      });
    }
    menu.push({ type: "separator" });
    menu.push({
      label: L(
        `Detached Panels (${detachedPanels.length})`,
        `独立面板窗口 (${detachedPanels.length})`,
      ),
      submenu: subItems,
    });
  }

  if (opts.includeMute && actions.onSetNotificationMode) {
    menu.push({ type: "separator" });
    const muted = state.notificationMode === "muted";
    menu.push({
      label: L("Mute System Notifications", "静默系统通知（免打扰）"),
      checked: muted,
      onSelect: () => actions.onSetNotificationMode!(muted ? "enabled" : "muted"),
    });
  }

  if (opts.includeQuit) {
    menu.push({ type: "separator" });
    menu.push({
      label: L("Quit Marklet", "退出 Marklet"),
      onSelect: actions.onQuit,
    });
  }

  return {
    tooltip: L("Marklet Workflow Engine", "Marklet 工作流引擎"),
    title,
    menu,
    nextExpiryAtMs,
  };
}

/** Build native menu bar Tray title, tooltip, and click-to-open MenuItem tree from reactive store state. */
export function buildTrayDescriptor(
  state: TrayMenuState,
  actions: TrayMenuCallbacks,
): TrayDescriptor {
  return buildMenuDescriptor(state, actions, { includeMute: true, includeQuit: true });
}

/** Build macOS Dock icon menu items from reactive store state (omitting Quit/Mute owned by OS & Tray). */
export function buildDockMenuItems(
  state: TrayMenuState,
  actions: TrayMenuCallbacks,
): MenuItem[] {
  return buildMenuDescriptor(state, actions, { includeMute: false, includeQuit: false }).menu;
}
