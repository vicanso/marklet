import { Notifications } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import { getDefaultHomeTab, initUserPreferences, setPrefsStorageNamespace } from "../lib/preferences";
import { pushToast } from "../ui";
import { refreshModels, refreshTools } from "./registrySlice";
import {
  handleIncomingEvent,
  refreshHumanInputs,
  refreshSessions,
  selectTrace,
} from "./runsAndEventsSlice";
import {
  refreshHealth,
  refreshSchedules,
  refreshSecrets,
  refreshServices,
  refreshStats,
} from "./schedulesAndSystemSlice";
import {
  apiJson,
  getActiveWorkspaceId,
  getPendingAttentionCount,
  type SettingsTab,
  storeSignals,
  updateDockBadge,
} from "./state";
import type {
  ApprovalRequestRecord,
  AppSection,
  DaemonHealth,
  RunEvent,
  WorkspaceRecord,
} from "./types";
import {
  openWorkflow,
  refreshWorkflows,
  refreshWorkspaceTests,
} from "./workflowsAndTestsSlice";

export {
  type SettingsTab,
  activeSection,
  closeRunDetail,
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getBootError,
  getDaemonHealth,
  getDaemonMode,
  getDaemonUrl,
  getDefaultModel,
  getLastTestRunSummary,
  getManagedServices,
  getMcpServerConfigs,
  getMcpServers,
  getModels,
  getModelsYamlDraft,
  getPendingApprovalCount,
  getPendingApprovals,
  getPendingAttentionCount,
  getPendingHumanInputs,
  getRuns,
  getSchedulesYamlDraft,
  getScheduleStatuses,
  getSecrets,
  getSelectedDetail,
  getSelectedToolsFile,
  getSelectedTraceId,
  getSelectedWorkflowName,
  getServiceStatuses,
  getSessionHideEmpty,
  getSessions,
  getSessionSearchQuery,
  getSessionSourceFilter,
  getSessionStatusFilter,
  getSessionWorkspaceFilter,
  getSettingsTab,
  getStatsOverview,
  getStatsRange,
  getStatsScope,
  getStreamingText,
  getTestResultsByKey,
  getToolConfigFiles,
  getToolConfigs,
  getTools,
  getToolsYamlDraft,
  getWorkflowDetail,
  getWorkflowDraft,
  getWorkflowLiveDetail,
  getWorkflowLiveTraceId,
  getWorkflowPaneTab,
  getWorkflows,
  getWorkspaces,
  getWorkspaceTestDiagnostics,
  getWorkspaceTestSuites,
  isBooted,
  isCommandPaletteOpen,
  isGroupBySession,
  isNewRunModalOpen,
  isRunDetailOpen,
  isSidebarOpen,
  isStatsLoading,
  isTestsRunning,
  isWindowVisible,
  isWorkflowEditorOpen,
  setCommandPaletteOpen,
  setGroupBySession,
  setModelsYamlDraft,
  setNewRunModalOpen,
  setSchedulesYamlDraft,
  setSidebarOpen,
  setToolsYamlDraft,
  setWindowVisible,
  setWorkflowDraft,
  setWorkflowPaneTab,
} from "./state";
export {
  cancelRun,
  decideApproval,
  refreshApprovals,
  refreshHumanInputs,
  refreshSessions,
  selectTrace,
  setSessionFilters,
  startWorkflowRun,
  submitHumanInput,
} from "./runsAndEventsSlice";
export {
  createWorkflow,
  deleteWorkflow,
  openWorkflow,
  refreshActiveWorkflowDiagnostics,
  refreshWorkflows,
  refreshWorkspaceTests,
  runWorkflowTests,
  saveRunAsTestCase,
  saveWorkflow,
  validateWorkflowDraft,
} from "./workflowsAndTestsSlice";
export {
  deleteMcpServer,
  deleteModel,
  deleteTool,
  loadToolsRawFile,
  reconnectMcpServer,
  refreshModels,
  refreshTools,
  saveModelsYaml,
  saveToolsYaml,
  setDefaultModel,
  testModelConnectivity,
  testToolExecution,
  upsertMcpServer,
  upsertModel,
  upsertTool,
} from "./registrySlice";
export {
  deleteManagedService,
  previewSchedule,
  refreshHealth,
  refreshSchedules,
  refreshSecrets,
  refreshServices,
  refreshStats,
  removeSecret,
  restartManagedService,
  saveSchedulesYaml,
  saveSecret,
  setStatsRange,
  setStatsScope,
  startManagedService,
  stopManagedService,
  toggleManagedService,
  toggleWorkflowSchedule,
  upsertManagedService,
} from "./schedulesAndSystemSlice";

let stopEventListener: (() => void) | null = null;

export function setSettingsTab(tab: SettingsTab) {
  storeSignals.settingsTab.set(tab);
  if (tab === "engine") {
    void refreshHealth();
  }
}

export async function openRunDetail(traceId: string) {
  storeSignals.section.set("sessions");
  storeSignals.runDetailOpen.set(true);
  await selectTrace(traceId);
}

export async function openWorkflowEditor(name: string) {
  storeSignals.section.set("workflows");
  storeSignals.workflowEditorOpen.set(true);
  await openWorkflow(name);
}

export function selectSection(next: AppSection) {
  storeSignals.section.set(next);
  if (next === "settings") {
    void refreshHealth();
  } else if (next === "overview") {
    void refreshStats();
    void refreshSchedules();
    void refreshServices();
  } else if (next === "schedules") {
    void refreshSchedules();
    void refreshServices();
  }
}

async function loadWorkspaceResources(workspaceId: string) {
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshWorkspaceTests(workspaceId),
    refreshTools(workspaceId),
    refreshModels(workspaceId),
    refreshSecrets(workspaceId),
    refreshSchedules(workspaceId),
    refreshServices(workspaceId),
  ]);
}

export async function selectWorkspace(workspaceId: string) {
  storeSignals.activeWorkspaceId.set(workspaceId);
  storeSignals.selectedWorkflowName.set(null);
  storeSignals.workflowDetail.set(null);
  await loadWorkspaceResources(workspaceId);
  await refreshStats();
}

export async function bootstrapApp() {
  try {
    storeSignals.bootError.set(null);
    const storageNs = MarkletNative.storageNamespace();
    setI18nStorageNamespace(storageNs);
    setPrefsStorageNamespace(storageNs);
    await initPreferences();
    await initUserPreferences();
    storeSignals.section.set(getDefaultHomeTab());
    const raw = await MarkletNative.bootstrap();
    const info = JSON.parse(raw) as {
      daemonUrl: string;
      mode: "in_process" | "external";
      health: DaemonHealth;
      workspaces: WorkspaceRecord[];
      pendingApprovals: ApprovalRequestRecord[];
    };
    storeSignals.daemonUrl.set(info.daemonUrl);
    storeSignals.daemonMode.set(info.mode);
    storeSignals.daemonHealth.set(info.health);
    storeSignals.workspaces.set(info.workspaces);
    storeSignals.pendingApprovals.set(info.pendingApprovals ?? []);
    updateDockBadge(getPendingAttentionCount());
    void refreshHumanInputs().catch(() => {});

    const firstWs = info.workspaces[0]?.id ?? "starter";
    storeSignals.activeWorkspaceId.set(firstWs);

    if (stopEventListener) {
      stopEventListener();
      stopEventListener = null;
    }
    stopEventListener = MarkletNative.on("event", (jsonStr) => {
      try {
        const evt = JSON.parse(jsonStr) as RunEvent;
        handleIncomingEvent(evt);
      } catch {
        // ignore malformed event payload
      }
    });

    if (desktopAvailable) {
      Notifications.on("press", ({ id }) => {
        storeSignals.windowVisible.set(true);
        Window.get("main")?.focus();
        if (id.startsWith("trace:")) {
          void openRunDetail(id.slice("trace:".length));
        } else {
          storeSignals.section.set("sessions");
        }
      });
    }

    await Promise.all([refreshSessions(), loadWorkspaceResources(firstWs), refreshStats()]);
    storeSignals.booted.set(true);
  } catch (err) {
    storeSignals.bootError.set(err instanceof Error ? err.message : String(err));
  }
}

export async function registerWorkspacePath(path: string, name?: string): Promise<void> {
  const res = await apiJson<{ workspace: WorkspaceRecord }>("POST", "/api/v1/workspaces", {
    path,
    name: name || undefined,
    seed_if_empty: true,
  });
  const wsRes = await apiJson<{ workspaces: WorkspaceRecord[] }>("GET", "/api/v1/workspaces");
  storeSignals.workspaces.set(wsRes.workspaces);
  await selectWorkspace(res.workspace.id);
  pushToast({
    title: L(`Added workspace ${res.workspace.name}`, `已添加工作区 ${res.workspace.name}`),
    tone: "success",
  });
}

export async function pickAndAddWorkspace(): Promise<void> {
  const chosen = await MarkletNative.pickDirectory();
  if (chosen) {
    await registerWorkspacePath(chosen);
  }
}

export async function removeWorkspace(id: string): Promise<void> {
  await apiJson("DELETE", `/api/v1/workspaces/${encodeURIComponent(id)}`);
  const wsRes = await apiJson<{ workspaces: WorkspaceRecord[] }>("GET", "/api/v1/workspaces");
  storeSignals.workspaces.set(wsRes.workspaces);
  if (getActiveWorkspaceId() === id) {
    const fallback = wsRes.workspaces[0]?.id ?? "starter";
    await selectWorkspace(fallback);
  }
  pushToast({ title: L("Removed workspace", "已移除工作区"), tone: "info" });
}
