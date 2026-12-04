import { Notifications } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import {
  getDefaultHomeTab,
  hydratePreferencesFromFile,
  initUserPreferences,
  type PreferencesFilePayload,
  savePersistedWorkspaceId,
  setPreferencesResetListener,
  setPrefsStorageNamespace,
} from "../lib/preferences";
import { pushToast } from "../ui";
import {
  fetchMarkletEnvDts,
  refreshActors,
  refreshConnections,
  refreshWorkspaceConfig,
} from "./connectionsSlice";
import {
  dismissKnowledgeGap,
  refreshEvalResults,
  refreshKnowledgeGaps,
  refreshRunFeedback,
  refreshWorkspaceEvals,
  runWorkflowEvals,
  saveRunAsEvalCase,
  submitRunFeedback,
} from "./evalsAndFeedbackSlice";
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
  getMcpServers,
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
  refreshActiveWorkflowDiagnostics,
  refreshWorkflows,
  refreshWorkspaceTests,
} from "./workflowsAndTestsSlice";

export {
  type SettingsTab,
  type ToolsTab,
  type WorkflowDirectoryFilter,
  activeSection,
  closeRunDetail,
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getActorDiagnostics,
  getActorGroups,
  getActorsYamlDraft,
  getBootError,
  getConnectionDiagnostics,
  getConnectionFiles,
  getConnections,
  getConnectionsYamlDraft,
  getDaemonHealth,
  getDaemonMode,
  getDaemonUrl,
  getDefaultModel,
  getEvalRunsForWorkflow,
  getFeedbackForRun,
  getKnowledgeGaps,
  getKnowledgeIndexStatuses,
  getKnowledgeIndexStatusFor,
  getLastTestRunSummary,
  getLiveRunRecords,
  getManagedServices,
  getMarkletEnvDts,
  getMcpServerConfigs,
  getMcpServers,
  getMcpUsedBy,
  getModels,
  getModelsYamlDraft,
  getPendingApprovalCount,
  getPendingApprovals,
  getPendingAttentionCount,
  getPendingHumanInputs,
  getPendingRunWaitsCount,
  getRuns,
  getRunsIncludeDebug,
  getRunsOriginFilter,
  getSandboxAllowedHosts,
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
  getToolsTab,
  getToolUsedBy,
  getToolsYamlDraft,
  getUnresolvedFeedbackCount,
  getWorkflowDetail,
  getWorkflowDirectoryFilter,
  getWorkflowDraft,
  getWorkflowLiveDetail,
  getWorkflowLiveTraceId,
  getWorkflowPaneTab,
  getConversationRevision,
  getWorkflows,
  getWorkspaceConfig,
  getWorkspaceEvalDiagnostics,
  getWorkspaceEvalSuites,
  getWorkspaces,
  getWorkspaceTestDiagnostics,
  getWorkspaceTestSuites,
  isBooted,
  isCommandPaletteOpen,
  isEvalsRunning,
  isGroupBySession,
  isKnowledgeGapsLoading,
  isNewRunModalOpen,
  isRunDetailOpen,
  isSidebarOpen,
  isStatsLoading,
  isTestsRunning,
  isWindowVisible,
  isWorkflowChooserOpen,
  isWorkflowEditorOpen,
  setActorsYamlDraft,
  setCommandPaletteOpen,
  setConnectionsYamlDraft,
  setGroupBySession,
  setModelsYamlDraft,
  setNewRunModalOpen,
  setSchedulesYamlDraft,
  setSidebarOpen,
  setToolsTab,
  setToolsYamlDraft,
  setWindowVisible,
  setWorkflowChooserOpen,
  setWorkflowDirectoryFilter,
  setWorkflowDraft,
  setWorkflowPaneTab,
} from "./state";
export {
  deleteConnection,
  deleteKnowledgeDocument,
  fetchKnowledgeIndexStatus,
  fetchMarkletEnvDts,
  generateWorkspaceTypes,
  introspectWorkspaceConnection,
  refreshActors,
  refreshConnections,
  refreshWorkspaceConfig,
  reindexKnowledgeConnection,
  saveActorsGroups,
  saveActorsYaml,
  saveConnectionsYaml,
  saveWorkspaceConfig,
  searchKnowledgePreview,
  testWorkspaceConnection,
  upsertConnection,
  upsertKnowledgeDocument,
} from "./connectionsSlice";
export {
  cancelRun,
  decideApproval,
  refreshApprovals,
  refreshHumanInputs,
  refreshSessions,
  selectTrace,
  setRunsOriginFilter,
  setSessionFilters,
  startWorkflowRun,
  submitHumanInput,
} from "./runsAndEventsSlice";
export {
  createWorkflow,
  deleteWorkflow,
  deleteWorkflowConversation,
  fetchRunDetail,
  fetchWorkflowConversation,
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
  dismissKnowledgeGap,
  refreshEvalResults,
  refreshKnowledgeGaps,
  refreshRunFeedback,
  refreshWorkspaceEvals,
  runWorkflowEvals,
  saveRunAsEvalCase,
  submitRunFeedback,
} from "./evalsAndFeedbackSlice";
export {
  deleteMcpServer,
  deleteModel,
  deleteTool,
  loadToolsRawFile,
  reconnectMcpServer,
  refreshModels,
  refreshTools,
  saveModelsYaml,
  saveSandboxAllowedHosts,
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
  storeSignals.workflowChooserOpen.set(false);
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
    void refreshKnowledgeGaps();
  } else if (next === "workflows") {
    void refreshWorkflows();
    void refreshSchedules();
  } else if (next === "tools") {
    void refreshTools();
    void refreshConnections().catch(() => {});
    void refreshServices();
  }
}

async function loadWorkspaceResources(workspaceId: string) {
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshWorkspaceTests(workspaceId),
    refreshWorkspaceEvals(workspaceId),
    refreshKnowledgeGaps(workspaceId),
    refreshTools(workspaceId),
    refreshConnections(workspaceId).catch(() => {}),
    refreshActors(workspaceId).catch(() => {}),
    refreshWorkspaceConfig(workspaceId).catch(() => {}),
    refreshModels(workspaceId),
    refreshSecrets(workspaceId),
    refreshSchedules(workspaceId),
    refreshServices(workspaceId),
  ]);
}

async function pollWhileMcpConnecting(workspaceId: string) {
  for (let i = 0; i < 40; i += 1) {
    if (getActiveWorkspaceId() !== workspaceId) return;
    if (!getMcpServers().some((s) => s.state === "connecting")) return;
    await new Promise((resolve) => setTimeout(resolve, 200));
    if (getActiveWorkspaceId() !== workspaceId) return;
    await Promise.allSettled([
      refreshTools(workspaceId),
      refreshWorkflows(workspaceId),
      refreshActiveWorkflowDiagnostics(workspaceId),
    ]);
  }
}

export async function selectWorkspace(workspaceId: string) {
  storeSignals.activeWorkspaceId.set(workspaceId);
  savePersistedWorkspaceId(workspaceId);
  storeSignals.selectedWorkflowName.set(null);
  storeSignals.workflowDetail.set(null);
  storeSignals.liveRunRecords.set({});
  await loadWorkspaceResources(workspaceId);
  await refreshStats();
}

setPreferencesResetListener(() => {
  storeSignals.sidebarOpen.set(true);
  storeSignals.sessionWorkspaceFilter.set("all");
  storeSignals.sessionStatusFilter.set("all");
  storeSignals.sessionSourceFilter.set("all");
  storeSignals.runsOriginFilter.set("all");
  storeSignals.runsIncludeDebug.set(false);
  storeSignals.sessionHideEmpty.set(false);
  storeSignals.workflowDirectoryFilter.set("all");
  storeSignals.toolsTab.set("connections");
  storeSignals.statsRange.set("7d");
  storeSignals.statsScope.set("workspace");
  void refreshSessions();
  void refreshStats();
  void refreshSchedules();
});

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
      markletHome?: string;
      mode: "in_process" | "external";
      health: DaemonHealth;
      workspaces: WorkspaceRecord[];
      pendingApprovals: ApprovalRequestRecord[];
      preferences?: Partial<PreferencesFilePayload>;
      preferencesExists?: boolean;
      preferencesPath?: string;
    };
    storeSignals.daemonUrl.set(info.daemonUrl);
    storeSignals.daemonMode.set(info.mode);
    storeSignals.daemonHealth.set(info.health);
    storeSignals.workspaces.set(info.workspaces);
    storeSignals.pendingApprovals.set(info.pendingApprovals ?? []);
    updateDockBadge(getPendingAttentionCount());
    void refreshHumanInputs().catch(() => {});

    const fallbackPrefsPath = info.markletHome ? `${info.markletHome}/config/preferences.yaml` : "";
    const hydrated = hydratePreferencesFromFile(
      info.preferences,
      Boolean(info.preferencesExists),
      info.preferencesPath || fallbackPrefsPath,
    );
    storeSignals.section.set(hydrated.default_home_tab);
    storeSignals.sidebarOpen.set(hydrated.sidebar_open);

    const resolvedWs = info.workspaces.some((w) => w.id === hydrated.active_workspace_id)
      ? hydrated.active_workspace_id
      : (info.workspaces[0]?.id ?? "starter");
    storeSignals.activeWorkspaceId.set(resolvedWs);

    const resolvedWsFilter =
      hydrated.sessions_workspace_filter === "all" ||
      info.workspaces.some((w) => w.id === hydrated.sessions_workspace_filter)
        ? hydrated.sessions_workspace_filter
        : "all";
    storeSignals.sessionWorkspaceFilter.set(resolvedWsFilter);
    storeSignals.sessionStatusFilter.set(hydrated.sessions_status_filter);
    storeSignals.sessionSourceFilter.set(hydrated.sessions_source_filter);
    storeSignals.sessionHideEmpty.set(hydrated.sessions_hide_empty);
    storeSignals.statsRange.set(hydrated.stats_range);
    storeSignals.statsScope.set(hydrated.stats_scope);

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

    await Promise.all([
      refreshSessions(),
      refreshWorkflows(resolvedWs),
      refreshTools(resolvedWs),
      refreshModels(resolvedWs),
    ]);
    storeSignals.booted.set(true);
    void Promise.allSettled([
      refreshConnections(resolvedWs),
      refreshActors(resolvedWs),
      refreshWorkspaceConfig(resolvedWs),
      fetchMarkletEnvDts(),
      refreshWorkspaceTests(resolvedWs),
      refreshWorkspaceEvals(resolvedWs),
      refreshKnowledgeGaps(resolvedWs),
      refreshSecrets(resolvedWs),
      refreshSchedules(resolvedWs),
      refreshServices(resolvedWs),
      refreshStats(),
    ]);
    void pollWhileMcpConnecting(resolvedWs);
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
