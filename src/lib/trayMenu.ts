import type { MenuItem, TrayTitleRun } from "nsh/desktop";
import type {
  ApprovalRequestRecord,
  DaemonHealth,
  HumanInputRequestRecord,
  ManagedServiceStatus,
  SessionSummary,
  WorkflowSummary,
} from "../store/types";
import { L } from "./i18n";
import type { QuickRunPreset } from "./preferences";
import { runStatusLabel } from "./statusFormat";
import { formatDuration } from "./time";

export interface TrayMenuState {
  workspaceName?: string | null;
  daemonHealth?: DaemonHealth | null;
  bootError?: string | null;
  runningCount: number;
  maturedRunningTraceIds?: readonly string[];
  serviceStatuses: readonly ManagedServiceStatus[];
  pendingApprovals: readonly ApprovalRequestRecord[];
  pendingHumanInputs: readonly HumanInputRequestRecord[];
  pinnedPresets: readonly QuickRunPreset[];
  sessions: readonly SessionSummary[];
  workflows: readonly WorkflowSummary[];
}

export interface TrayMenuCallbacks {
  onShowWindow: () => void;
  onOpenOverview: () => void;
  onOpenRunsList: () => void;
  onOpenRunDetail: (traceId: string) => void;
  onOpenEngineSettings: () => void;
  onOpenBackgroundServices: () => void;
  onNewRun: () => void;
  onLaunchPreset: (preset: QuickRunPreset) => void;
  onQuit: () => void;
}

export interface TrayDescriptor {
  tooltip: string;
  title: TrayTitleRun[] | undefined;
  menu: MenuItem[];
}

const MAX_TRAY_PENDING_ITEMS = 6;
const MAX_TRAY_RECENT_RUNS = 5;

function isIsolatedOrigin(source?: string | null, originKind?: string | null): boolean {
  const kind = (originKind || source || "").trim().toLowerCase();
  return kind === "debug" || kind === "eval";
}

/** Build native menu bar Tray title, tooltip, and click-to-open MenuItem tree from reactive store state. */
export function buildTrayDescriptor(
  state: TrayMenuState,
  actions: TrayMenuCallbacks,
): TrayDescriptor {
  const wfTitleByName = new Map<string, string>();
  for (const wf of state.workflows) {
    const label = wf.title?.trim() || wf.name;
    wfTitleByName.set(wf.name, label);
  }
  const resolveWfTitle = (name: string) => wfTitleByName.get(name) ?? name;

  const engineHealthy = Boolean(
    state.daemonHealth &&
      (!state.daemonHealth.status || state.daemonHealth.status === "ok") &&
      !state.bootError,
  );
  const crashedServices = state.serviceStatuses.filter((s) => s.state === "crashed");
  const pendingCount =
    state.pendingApprovals.length + state.pendingHumanInputs.length;
  const runningCount = Math.max(0, state.runningCount);

  let title: TrayTitleRun[] | undefined;
  if (!engineHealthy || crashedServices.length > 0) {
    title = [{ text: L(" Abnormal", " 异常") }];
  } else if (pendingCount > 0) {
    title = [{ text: L(` ${pendingCount} pending`, ` ${pendingCount} 待处理`) }];
  } else if (runningCount > 0) {
    title = [{ text: L(` ${runningCount} running`, ` ${runningCount} 运行中`) }];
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

  if (pendingCount > 0) {
    menu.push({ type: "separator" });
    menu.push({
      label: L(`Needs Attention (${pendingCount})`, `待处理 (${pendingCount})`),
      disabled: true,
    });

    const combinedPending: Array<{ createdAt: string; item: MenuItem }> = [
      ...state.pendingApprovals.map((apr) => ({
        createdAt: apr.created_at,
        item: {
          label: L(
            `Approve: ${apr.tool_name} (${resolveWfTitle(apr.workflow_name)})`,
            `待审批：${apr.tool_name}（${resolveWfTitle(apr.workflow_name)}）`,
          ),
          onSelect: () => actions.onOpenRunDetail(apr.trace_id),
        } satisfies MenuItem,
      })),
      ...state.pendingHumanInputs.map((req) => ({
        createdAt: req.created_at,
        item: {
          label: L(
            `Input needed: ${resolveWfTitle(req.workflow_name)} · ${req.step_id}`,
            `待填写：${resolveWfTitle(req.workflow_name)} · ${req.step_id}`,
          ),
          onSelect: () => actions.onOpenRunDetail(req.trace_id),
        } satisfies MenuItem,
      })),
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
      return true;
    })
    .slice(0, MAX_TRAY_RECENT_RUNS);

  if (recentRuns.length > 0) {
    menu.push({
      label: L("Recent Runs", "最近运行"),
      submenu: [
        ...recentRuns.map((s) => {
          const statusText = runStatusLabel(s.status);
          const durText = s.latency_ms > 0 ? ` · ${formatDuration(s.latency_ms)}` : "";
          return {
            label: `${resolveWfTitle(s.workflow_name)} — ${statusText}${durText}`,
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

  menu.push({ type: "separator" });
  menu.push({
    label: L("Quit Marklet", "退出 Marklet"),
    onSelect: actions.onQuit,
  });

  return {
    tooltip: L("Marklet Workflow Engine", "Marklet 工作流引擎"),
    title,
    menu,
  };
}
