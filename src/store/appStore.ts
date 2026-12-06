import { Notifications } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import {
  getPersistedPanelColumnOpen,
  getPersistedPanelColumnWidth,
  hydratePreferencesFromFile,
  initUserPreferences,
  type PreferencesFilePayload,
  savePersistedWorkspaceId,
  setPreferencesResetListener,
  setPrefsStorageNamespace,
} from "../lib/preferences";
import { pushToast, setToastSuppressed } from "../ui";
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
import {
  closePanelSourceEditor,
  createStarterPanel,
  currentWorkbenchState,
  deleteWorkspacePanel,
  dispatchPanelUiEvent,
  disposeAllPanels,
  fetchPanelSnapshot,
  isPanelCapableSection,
  isRightPanelVisible,
  mountPanel,
  openPanelSourceEditor,
  refreshPanels,
  reloadPanel,
  savePanelSource,
  selectPanelTab,
  setPanelColumnWidth,
  setPanelNavHandler,
  setPanelSourceDraft,
  syncPanelWorkbenchContext,
  togglePanelColumn,
} from "./panelsSlice";
import { refreshModels, refreshTools } from "./registrySlice";
import {
  consumeBackgroundDirtyFlags,
  handleIncomingEvent,
  pruneStreamingOutputs,
  refreshApprovals,
  refreshHumanInputs,
  refreshSessions,
  refreshWorkflowLiveDetail,
  resetHiddenRunTracking,
  selectTrace,
} from "./runsAndEventsSlice";
import {
  cleanupStorage,
  refreshHealth,
  refreshNetworks,
  refreshSchedules,
  refreshSecrets,
  refreshServices,
  refreshStats,
  refreshStorageStats,
} from "./schedulesAndSystemSlice";
import {
  apiJson,
  getActiveWorkspaceId,
  getPendingAttentionCount,
  type SettingsTab,
  storeSignals,
  updateDockBadge,
  wasSidebarToggledBeforeBoot,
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
  type WorkflowEditorSelectionTarget,
  activeSection,
  closeRunDetail,
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getActorDiagnostics,
  getActorGroups,
  getActorsYamlDraft,
  getActivePanelName,
  getBootError,
  getPanelColumnWidth,
  getPanels,
  getPanelSnapshots,
  getPanelSourceDiagnostics,
  getPanelSourceDraft,
  isPanelColumnOpen,
  isPanelEmptyDrawerOpen,
  isPanelLoading,
  isPanelSourceDrawerOpen,
  isPanelSourceSaving,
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
  getHiddenRunningCount,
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
  getNetworksOverview,
  getNetworksYamlDraft,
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
  getStorageStats,
  getStreamingText,
  getTestResultsByKey,
  getToolConfigFiles,
  getToolConfigs,
  getTrayMaturedTraceIds,
  getTrayRunningCount,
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
  setNetworksYamlDraft,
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
  testKvCacheConnection,
  testWorkspaceConnection,
  upsertConnection,
  upsertKnowledgeDocument,
} from "./connectionsSlice";
export {
  type BackgroundDirtyFlags,
  TRAY_RUNNING_DELAY_MS,
  cancelRun,
  consumeBackgroundDirtyFlags,
  decideApproval,
  handleIncomingEvent,
  refreshApprovals,
  refreshHumanInputs,
  refreshSessions,
  resetTrayRunTracking,
  selectTrace,
  setRunsOriginFilter,
  setSessionFilters,
  startWorkflowRun,
  submitHumanInput,
  trackTrayRunFinished,
  trackTrayRunStarted,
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
  cleanupStorage,
  deleteManagedService,
  deleteNetworkProfile,
  previewSchedule,
  refreshHealth,
  refreshNetworks,
  refreshSchedules,
  refreshSecrets,
  refreshServices,
  refreshStats,
  refreshStorageStats,
  removeSecret,
  restartManagedService,
  saveNetworksYaml,
  saveSchedulesYaml,
  saveSecret,
  setStatsRange,
  setStatsScope,
  startManagedService,
  stopManagedService,
  testNetworkProfile,
  toggleManagedService,
  toggleWorkflowSchedule,
  upsertManagedService,
  upsertNetworkProfile,
} from "./schedulesAndSystemSlice";
export {
  closePanelSourceEditor,
  createStarterPanel,
  currentWorkbenchState,
  deleteWorkspacePanel,
  dispatchPanelUiEvent,
  disposeAllPanels,
  fetchPanelSnapshot,
  isPanelCapableSection,
  isRightPanelVisible,
  mountPanel,
  openPanelSourceEditor,
  refreshPanels,
  reloadPanel,
  savePanelSource,
  selectPanelTab,
  setPanelColumnWidth,
  setPanelSourceDraft,
  syncPanelWorkbenchContext,
  togglePanelColumn,
} from "./panelsSlice";

setPanelNavHandler({
  openRun: openRunDetail,
  openWorkflow: openWorkflowEditor,
});

let stopEventListener: (() => void) | null = null;
let stopNotificationPressListener: (() => void) | null = null;
let bootstrapInFlight: Promise<void> | null = null;
let bootstrapSeq = 0;
let sectionSelectedBeforeBoot = false;

export function hideMainWindowToTray() {
  setToastSuppressed(true);
  try {
    MarkletNative.setUiVisible?.(false);
  } catch {
    // ignore on older/mocked native module
  }
  storeSignals.commandPaletteOpen.set(false);
  storeSignals.newRunModalOpen.set(false);
  void disposeAllPanels();
  pruneStreamingOutputs();
  if (storeSignals.windowVisible()) {
    storeSignals.windowVisible.set(false);
  }
}

export async function syncAfterWindowReopen(): Promise<void> {
  const dirty = consumeBackgroundDirtyFlags();
  if (!storeSignals.booted()) return;
  const wsId = getActiveWorkspaceId();
  const tasks: Promise<unknown>[] = [];
  if (dirty.workspaceAll) {
    tasks.push(loadWorkspaceResources(wsId), refreshSessions(), refreshHealth(), refreshStats());
  } else {
    if (dirty.sessions) tasks.push(refreshSessions());
    if (dirty.health) tasks.push(refreshHealth());
    if (dirty.stats) tasks.push(refreshStats());
    if (dirty.schedules) tasks.push(refreshSchedules(wsId));
    if (dirty.workflows) tasks.push(refreshWorkflows(wsId));
    if (dirty.tools) tasks.push(refreshTools(wsId));
    if (dirty.knowledgeGaps) tasks.push(refreshKnowledgeGaps(wsId));
    if (dirty.services) tasks.push(refreshServices(wsId));
    if (dirty.approvals) tasks.push(refreshApprovals());
    if (dirty.humanInputs) tasks.push(refreshHumanInputs());
  }
  const tid = storeSignals.selectedTraceId();
  if (tid && (dirty.watchedTrace || (storeSignals.runDetailOpen() && dirty.sessions))) {
    tasks.push(selectTrace(tid));
  }
  const liveTid = storeSignals.workflowLiveTraceId();
  if (liveTid && liveTid !== tid && dirty.watchedTrace) {
    tasks.push(refreshWorkflowLiveDetail(liveTid));
  }
  if (storeSignals.workflowEditorOpen() && (dirty.workflows || dirty.tools || dirty.workspaceAll)) {
    tasks.push(refreshActiveWorkflowDiagnostics(wsId));
  }
  if (isRightPanelVisible()) {
    const activePanel = storeSignals.activePanelName();
    if (activePanel && !storeSignals.panelSnapshots()[activePanel]) {
      tasks.push(mountPanel(activePanel, wsId));
    }
  }
  if (tasks.length > 0) {
    await Promise.allSettled(tasks);
  }
}

export function revealMainWindow() {
  const wasHidden = !storeSignals.windowVisible();
  setToastSuppressed(false);
  try {
    MarkletNative.setUiVisible?.(true);
  } catch {
    // ignore on older/mocked native module
  }
  resetHiddenRunTracking();
  if (wasHidden) {
    storeSignals.windowVisible.set(true);
  }
  if (desktopAvailable) {
    Window.get("main")?.focus();
    queueMicrotask(() => {
      Window.get("main")?.focus();
    });
  }
  if (wasHidden && storeSignals.booted()) {
    void syncAfterWindowReopen();
  }
}

export function setSettingsTab(tab: SettingsTab) {
  storeSignals.settingsTab.set(tab);
  const ready = storeSignals.booted() || storeSignals.daemonHealth() !== null;
  if (!ready) return;
  if (tab === "engine") {
    void refreshHealth();
    void refreshStorageStats();
  } else if (tab === "networks") {
    void refreshNetworks();
  }
}

export async function openRunDetail(traceId: string) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  storeSignals.section.set("sessions");
  storeSignals.runDetailOpen.set(true);
  await selectTrace(traceId);
}

export async function openWorkflowEditor(name: string) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  storeSignals.section.set("workflows");
  storeSignals.workflowChooserOpen.set(false);
  storeSignals.workflowEditorOpen.set(true);
  await openWorkflow(name);
}

export function selectSection(next: AppSection) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  storeSignals.section.set(next);
  if (!storeSignals.booted() && storeSignals.daemonHealth() === null) {
    return;
  }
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
    void refreshNetworks();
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
    refreshPanels(workspaceId),
  ]);
}

export async function selectWorkspace(workspaceId: string) {
  storeSignals.activeWorkspaceId.set(workspaceId);
  savePersistedWorkspaceId(workspaceId);
  storeSignals.selectedWorkflowName.set(null);
  storeSignals.workflowDetail.set(null);
  storeSignals.liveRunRecords.set({});
  storeSignals.panelSnapshots.set({});
  storeSignals.panelSourceDrawerOpen.set(false);
  storeSignals.panelEmptyDrawerOpen.set(false);
  storeSignals.activePanelName.set(null);
  await loadWorkspaceResources(workspaceId);
  await refreshStats();
  void syncPanelWorkbenchContext(workspaceId);
}

setPreferencesResetListener(() => {
  storeSignals.sidebarOpen.set(true);
  storeSignals.panelColumnOpen.set(true);
  storeSignals.panelColumnWidth.set(340);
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

export async function bootstrapApp(opts?: { force?: boolean }): Promise<void> {
  if (!opts?.force) {
    if (storeSignals.booted()) return;
    if (bootstrapInFlight) return bootstrapInFlight;
  }

  bootstrapSeq += 1;
  const seq = bootstrapSeq;
  const run = (async () => {
    try {
      storeSignals.bootError.set(null);
      const visible = storeSignals.windowVisible();
      setToastSuppressed(!visible);
      try {
        MarkletNative.setUiVisible?.(visible);
      } catch {
        // ignore on older/mocked native module
      }
      const storageNs = MarkletNative.storageNamespace();
      setI18nStorageNamespace(storageNs);
      setPrefsStorageNamespace(storageNs);
      const [, , raw] = await Promise.all([
        initPreferences(),
        initUserPreferences(),
        MarkletNative.bootstrap(),
      ]);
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
      if (!sectionSelectedBeforeBoot) {
        storeSignals.section.set(hydrated.default_home_tab);
      }
      if (!wasSidebarToggledBeforeBoot()) {
        storeSignals.sidebarOpen.set(hydrated.sidebar_open);
      }
      storeSignals.panelColumnOpen.set(getPersistedPanelColumnOpen());
      storeSignals.panelColumnWidth.set(getPersistedPanelColumnWidth());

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
        if (stopNotificationPressListener) {
          stopNotificationPressListener();
          stopNotificationPressListener = null;
        }
        stopNotificationPressListener = Notifications.on("press", ({ id }) => {
          revealMainWindow();
          if (id.startsWith("trace:")) {
            void openRunDetail(id.slice("trace:".length));
          } else {
            storeSignals.section.set("sessions");
          }
        });
      }

      const initialSection = storeSignals.section();
      const overviewFirst = initialSection === "overview";
      const workflowsFirst = initialSection === "workflows";
      const toolsFirst = initialSection === "tools";
      const criticalFetches: Promise<unknown>[] = [
        refreshSessions(),
        refreshWorkflows(resolvedWs),
        refreshTools(resolvedWs),
        refreshModels(resolvedWs),
        refreshPanels(resolvedWs),
      ];
      if (overviewFirst) {
        criticalFetches.push(refreshStats(), refreshSchedules(resolvedWs));
      } else if (workflowsFirst) {
        criticalFetches.push(refreshSchedules(resolvedWs), refreshNetworks());
      } else if (toolsFirst) {
        criticalFetches.push(
          refreshConnections(resolvedWs).catch(() => {}),
          refreshServices(resolvedWs),
        );
      }
      await Promise.all(criticalFetches);
      storeSignals.booted.set(true);
      const deferredFetches: Promise<unknown>[] = [
        ...(toolsFirst ? [] : [refreshConnections(resolvedWs)]),
        refreshActors(resolvedWs),
        refreshWorkspaceConfig(resolvedWs),
        fetchMarkletEnvDts(),
        refreshWorkspaceTests(resolvedWs),
        refreshWorkspaceEvals(resolvedWs),
        refreshKnowledgeGaps(resolvedWs),
        refreshSecrets(resolvedWs),
        ...(workflowsFirst ? [] : [refreshNetworks()]),
        ...(toolsFirst ? [] : [refreshServices(resolvedWs)]),
      ];
      if (!overviewFirst) {
        deferredFetches.push(refreshStats());
        if (!workflowsFirst) {
          deferredFetches.push(refreshSchedules(resolvedWs));
        }
      }
      void Promise.allSettled(deferredFetches);
    } catch (err) {
      storeSignals.bootError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (bootstrapSeq === seq) {
        bootstrapInFlight = null;
      }
    }
  })();

  bootstrapInFlight = run;
  return run;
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
