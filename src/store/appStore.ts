import { batch, Notifications, untracked } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { pickWorkspaceDirectory } from "../lib/desktopFiles";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import {
  getLastOverviewVisitAt,
  getPersistedPanelColumnOpen,
  getPersistedPanelColumnWidth,
  hydratePreferencesFromFile,
  initUserPreferences,
  type PreferencesFilePayload,
  savePersistedDetachedPanels,
  savePersistedWorkspaceId,
  type SessionStatusFilter,
  setLastOverviewVisitAt,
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
  detachPanel,
  detachedPanelWindowId,
  dispatchPanelUiEvent,
  disposeAllPanels,
  disposeNonDetachedPanels,
  dockAllDetachedPanels,
  dockPanel,
  fetchPanelSnapshot,
  focusDetachedPanel,
  getDetachedPanelSpawnPoint,
  getDockedPanels,
  getPanelEntry,
  getPanelSnapshot,
  isPanelCapableSection,
  isPanelDetached,
  isPanelKeyLoading,
  isRightPanelVisible,
  mountPanel,
  openPanelSourceEditor,
  panelKey,
  refreshPanels,
  reloadPanel,
  reportPanelViewport,
  restorePersistedDetachedPanels,
  savePanelSource,
  selectPanelTab,
  setPanelColumnWidth,
  setPanelHostHandler,
  setPanelNavHandler,
  setPanelSourceDraft,
  setVisibleDockedPanelNames,
  syncPanelWorkbenchContext,
  toggleDetachedPanelAlwaysOnTop,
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
  refreshNodeIdentity,
  refreshOverviewProblems,
  refreshOverviewSince,
  refreshSchedules,
  refreshSecrets,
  refreshServices,
  refreshStats,
  refreshStorageStats,
} from "./schedulesAndSystemSlice";
import {
  apiJson,
  cancelPendingMemoryReclaim,
  getActiveWorkspaceId,
  getPendingAttentionCount,
  scheduleMemoryReclaim,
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
  cancelPendingMemoryReclaim,
  closeRunDetail,
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getActorDiagnostics,
  getActorGroups,
  getActorsYamlDraft,
  getActivePanelName,
  getBootError,
  getDetachedPanels,
  getPanelColumnWidth,
  getPanelLoadingKeys,
  getPanels,
  getPanelsByWorkspace,
  getPanelSnapshots,
  getPanelSourceDiagnostics,
  getPanelSourceDraft,
  isPanelAutoCollapsed,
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
  getDefaultWorkspacesDir,
  getEvalRunsForWorkflow,
  getFeedbackForRun,
  getHiddenRunningCount,
  getKnowledgeGaps,
  getKnowledgeIndexStatuses,
  getKnowledgeIndexStatusFor,
  getLastQuickRunWorkflow,
  getLastTestRunSummary,
  getLiveRunRecords,
  getManagedServices,
  getMarkletEnvDts,
  getA2aPeerConfigs,
  getA2aPeers,
  getA2aUsedBy,
  getMcpServerConfigs,
  getMcpServers,
  getMcpUsedBy,
  getModels,
  getModelsYamlDraft,
  getNetworksOverview,
  getNetworksYamlDraft,
  getNodeIdentity,
  getOverviewFocusTarget,
  getOverviewHealthyAutoruns,
  getOverviewProblems,
  getOverviewSince,
  getOverviewVisitBaseline,
  getPendingApprovalCount,
  getPendingApprovals,
  getPendingAttentionCount,
  getPendingHumanInputs,
  getPendingRunWaitsCount,
  getQuickRunLaunchIntent,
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
  getSessionCatchUpFilter,
  getSessionHideEmpty,
  getSessions,
  getSessionSearchQuery,
  getSessionsHasMore,
  getSessionSinceFilter,
  getSessionsPageLimit,
  getSessionSourceFilter,
  getSessionStatusFilter,
  getSessionWorkflowFilter,
  getSessionWorkspaceFilter,
  getSettingsTab,
  getSidebarProblemWorkflowCount,
  getSidebarProblemWorkflows,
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
  isNewWorkspaceModalOpen,
  isRunDetailOpen,
  isSessionsLoading,
  isSidebarOpen,
  isStatsLoading,
  isTestsRunning,
  isWindowVisible,
  isWorkflowChooserOpen,
  isWorkflowEditorOpen,
  isEvolveDialogOpen,
  getEvolveLaunchIntent,
  isRevisionsDialogOpen,
  getRevisionsLaunchIntent,
  getRevisions,
  isRevisionsLoading,
  getSelectedRevisionDetail,
  getStagedRevertCandidate,
  getActiveCandidateById,
  setActorsYamlDraft,
  setCommandPaletteOpen,
  setConnectionsYamlDraft,
  setGroupBySession,
  setLastQuickRunWorkflow,
  setModelsYamlDraft,
  setNetworksYamlDraft,
  setNewRunModalOpen,
  setNewWorkspaceModalOpen,
  setOverviewFocusTarget,
  setQuickRunLaunchIntent,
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
  closeEvolveDialog,
  closeRevisionsDialog,
  createRevisionSnapshot,
  discardCandidate,
  evolveWorkflow,
  fetchCandidate,
  fetchRevisionDetail,
  openEvolveDialog,
  openRevisionsDialog,
  promoteCandidate,
  refreshAfterCandidatePromotion,
  refreshRevisions,
  stageRevisionRevert,
} from "./evolutionSlice";
export {
  type BackgroundDirtyFlags,
  TRAY_RUNNING_DELAY_MS,
  cancelRun,
  consumeBackgroundDirtyFlags,
  decideApproval,
  handleIncomingEvent,
  loadMoreSessions,
  reconcileTrayRunsWithHealth,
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
  fetchWorkspaceAutorunSkips,
  openWorkflow,
  refreshActiveWorkflowDiagnostics,
  refreshWorkflows,
  refreshWorkspaceTests,
  resumeWorkflowAutorun,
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
  deleteA2aPeer,
  deleteMcpServer,
  deleteModel,
  deleteTool,
  loadToolsRawFile,
  reconnectMcpServer,
  refreshA2aPeer,
  refreshModels,
  refreshTools,
  saveModelsYaml,
  saveSandboxAllowedHosts,
  saveToolsYaml,
  setDefaultModel,
  testModelConnectivity,
  testToolExecution,
  upsertA2aPeer,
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
  refreshNodeIdentity,
  refreshOverviewProblems,
  refreshOverviewSince,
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
  detachPanel,
  detachedPanelWindowId,
  dispatchPanelUiEvent,
  disposeAllPanels,
  disposeNonDetachedPanels,
  dockAllDetachedPanels,
  dockPanel,
  fetchPanelSnapshot,
  focusDetachedPanel,
  getDetachedPanelSpawnPoint,
  getDockedPanels,
  getPanelEntry,
  getPanelSnapshot,
  isPanelCapableSection,
  isPanelDetached,
  isPanelKeyLoading,
  isRightPanelVisible,
  mountPanel,
  openPanelSourceEditor,
  panelKey,
  refreshPanels,
  reloadPanel,
  reportPanelViewport,
  restorePersistedDetachedPanels,
  savePanelSource,
  selectPanelTab,
  setPanelColumnWidth,
  setPanelSourceDraft,
  setVisibleDockedPanelNames,
  syncPanelWorkbenchContext,
  toggleDetachedPanelAlwaysOnTop,
  togglePanelColumn,
} from "./panelsSlice";

setPanelNavHandler({
  openRun: async (traceId) => {
    revealMainWindow();
    await openRunDetail(traceId);
  },
  openWorkflow: async (workflowName, workspaceId) => {
    revealMainWindow();
    if (workspaceId && workspaceId !== getActiveWorkspaceId()) {
      await selectWorkspace(workspaceId);
    }
    await openWorkflowEditor(workflowName);
  },
});

setPanelHostHandler({
  revealMainWindow,
  selectWorkspace,
  ensurePanelCapableSection: () => {
    if (!isPanelCapableSection(storeSignals.section())) {
      storeSignals.section.set("overview");
    }
  },
});

let stopEventListener: (() => void) | null = null;
let stopNotificationPressListener: (() => void) | null = null;
let bootstrapInFlight: Promise<void> | null = null;
let bootstrapSeq = 0;
let sectionSelectedBeforeBoot = false;

/** Persist `last_overview_visit_at` only when leaving Overview, hiding to tray, or quitting. */
export function markOverviewVisitedIfActive(): void {
  if (untracked(storeSignals.section) === "overview") {
    setLastOverviewVisitAt(new Date().toISOString());
  }
}

function captureOverviewVisitBaseline(): string | null {
  const baseline = getLastOverviewVisitAt();
  storeSignals.overviewVisitBaseline.set(baseline);
  return baseline;
}

export function hideMainWindowToTray() {
  markOverviewVisitedIfActive();
  setToastSuppressed(true);
  const hasDetached = storeSignals.detachedPanels().length > 0;
  try {
    MarkletNative.setUiVisible?.(hasDetached);
  } catch {
    // ignore on older/mocked native module
  }
  storeSignals.commandPaletteOpen.set(false);
  storeSignals.newRunModalOpen.set(false);
  if (hasDetached) {
    void disposeNonDetachedPanels();
    scheduleMemoryReclaim(800);
  } else {
    cancelPendingMemoryReclaim();
    void disposeAllPanels();
  }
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
    tasks.push(
      loadWorkspaceResources(wsId),
      refreshSessions({ silent: true }),
      refreshHealth(),
      refreshStats(),
      refreshOverviewProblems(),
    );
  } else {
    if (dirty.sessions) tasks.push(refreshSessions({ silent: true }));
    if (dirty.health) tasks.push(refreshHealth());
    if (dirty.stats) tasks.push(refreshStats());
    if (dirty.schedules) tasks.push(refreshSchedules(wsId));
    if (dirty.overviewProblems) tasks.push(refreshOverviewProblems());
    if (dirty.workflows) tasks.push(refreshWorkflows(wsId));
    if (dirty.tools) tasks.push(refreshTools(wsId));
    if (dirty.knowledgeGaps) tasks.push(refreshKnowledgeGaps(wsId));
    if (dirty.services) tasks.push(refreshServices(wsId));
    if (dirty.approvals) tasks.push(refreshApprovals());
    if (dirty.humanInputs) tasks.push(refreshHumanInputs());
  }
  if (untracked(storeSignals.section) === "overview") {
    const baseline = captureOverviewVisitBaseline();
    tasks.push(refreshOverviewSince(baseline));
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
    if (activePanel && !getPanelSnapshot(activePanel, wsId)) {
      tasks.push(mountPanel(activePanel, wsId));
    }
  }
  if (tasks.length > 0) {
    await Promise.allSettled(tasks);
  }
}

let quickRunIntentSeq = 0;

/**
 * Opens `NewRunDialog` with optional workflow/workspace/input pre-fill and clipboard auto-fill intent.
 * Switches workspace first when `intent.workspace` matches a known workspace.
 */
export async function openQuickRunModal(intent?: import("./types").QuickRunLaunchIntent) {
  if (!storeSignals.booted()) {
    await bootstrapApp();
  }
  const targetWs = intent?.workspace?.trim();
  if (targetWs && targetWs !== storeSignals.activeWorkspaceId()) {
    const known = storeSignals.workspaces().some((w) => w.id === targetWs);
    if (known) {
      await selectWorkspace(targetWs);
    }
  }
  quickRunIntentSeq += 1;
  storeSignals.quickRunLaunchIntent.set(
    intent ? { ...intent, seq: quickRunIntentSeq } : { seq: quickRunIntentSeq },
  );
  storeSignals.newRunModalOpen.set(true);
}

export function revealMainWindow() {
  cancelPendingMemoryReclaim();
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
    void refreshNodeIdentity();
    void refreshStorageStats();
  } else if (tab === "networks") {
    void refreshNetworks();
  }
}

export async function openRunDetail(traceId: string) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  markOverviewVisitedIfActive();
  storeSignals.section.set("sessions");
  storeSignals.runDetailOpen.set(true);
  await selectTrace(traceId);
}

/** Jumps to Runs filtered to `workflowName` and refreshes immediately. */
export async function openWorkflowRunHistory(workflowName: string) {
  const trimmed = workflowName.trim();
  if (!trimmed) return;
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  batch(() => {
    storeSignals.runDetailOpen.set(false);
    storeSignals.selectedTraceId.set(null);
    storeSignals.selectedDetail.set(null);
    storeSignals.sessionWorkflowFilter.set(trimmed);
    storeSignals.sessionStatusFilter.set("all");
    storeSignals.sessionSourceFilter.set("all");
    storeSignals.runsOriginFilter.set("all");
    storeSignals.runsIncludeDebug.set(false);
    storeSignals.sessionSinceFilter.set(null);
    storeSignals.sessionCatchUpFilter.set(false);
    storeSignals.sessionSearchQuery.set("");
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsLoading.set(true);
    selectSection("sessions");
  });
  await refreshSessions();
}

/** Jumps from Overview "Since last visit" count buttons into filtered Runs list. */
export async function openRunsSinceLastVisit(opts: {
  since: string;
  status?: SessionStatusFilter;
  catchUp?: boolean;
  workspaceId?: string;
}) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  batch(() => {
    storeSignals.runDetailOpen.set(false);
    storeSignals.selectedTraceId.set(null);
    storeSignals.selectedDetail.set(null);
    if (opts.workspaceId !== undefined) {
      storeSignals.sessionWorkspaceFilter.set(opts.workspaceId);
    }
    storeSignals.sessionWorkflowFilter.set("all");
    storeSignals.sessionStatusFilter.set(opts.status ?? "all");
    storeSignals.sessionSourceFilter.set("all");
    storeSignals.runsOriginFilter.set("all");
    storeSignals.runsIncludeDebug.set(false);
    storeSignals.sessionSinceFilter.set(opts.since);
    storeSignals.sessionCatchUpFilter.set(Boolean(opts.catchUp));
    storeSignals.sessionSearchQuery.set("");
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsLoading.set(true);
    selectSection("sessions");
  });
  await refreshSessions();
}

/** Opens Overview and requests scroll/focus onto Problem workflows (e.g. from Tray menu). */
export function openOverviewProblems() {
  storeSignals.overviewFocusTarget.set("problems");
  selectSection("overview");
}

export async function openWorkflowEditor(name: string, workspaceId?: string) {
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  markOverviewVisitedIfActive();
  if (workspaceId && workspaceId !== untracked(getActiveWorkspaceId)) {
    await selectWorkspace(workspaceId);
  }
  storeSignals.section.set("workflows");
  storeSignals.workflowChooserOpen.set(false);
  storeSignals.workflowEditorOpen.set(true);
  await openWorkflow(name);
}

export function selectSection(next: AppSection) {
  const prev = untracked(storeSignals.section);
  if (!storeSignals.booted()) {
    sectionSelectedBeforeBoot = true;
  }
  if (prev === "overview" && next !== "overview") {
    setLastOverviewVisitAt(new Date().toISOString());
  }
  if (next === "overview" && prev !== "overview") {
    captureOverviewVisitBaseline();
  }
  storeSignals.section.set(next);
  if (storeSignals.booted() && next !== prev) {
    scheduleMemoryReclaim(2500);
  }
  if (!storeSignals.booted() && storeSignals.daemonHealth() === null) {
    return;
  }
  if (next === "settings") {
    void refreshHealth();
    void refreshNodeIdentity();
  } else if (next === "overview") {
    void refreshStats();
    void refreshSchedules();
    void refreshServices();
    void refreshKnowledgeGaps();
    void refreshOverviewProblems();
    void refreshOverviewSince();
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
  const detachedKeys = new Set(
    storeSignals.detachedPanels().map((d) => panelKey(d.workspaceId, d.panelName)),
  );
  batch(() => {
    storeSignals.activeWorkspaceId.set(workspaceId);
    savePersistedWorkspaceId(workspaceId);
    storeSignals.selectedWorkflowName.set(null);
    storeSignals.workflowDetail.set(null);
    storeSignals.sessionWorkflowFilter.set("all");
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsHasMore.set(false);
    storeSignals.liveRunRecords.set({});
    storeSignals.panelSnapshots.update((prev) => {
      if (detachedKeys.size === 0) return {};
      const kept: typeof prev = {};
      for (const [k, snap] of Object.entries(prev)) {
        if (detachedKeys.has(k)) kept[k] = snap;
      }
      return kept;
    });
    storeSignals.panelSourceDrawerOpen.set(false);
    storeSignals.panelEmptyDrawerOpen.set(false);
    storeSignals.panelAutoCollapsed.set(false);
    storeSignals.activePanelName.set(null);
    storeSignals.revisions.set([]);
    storeSignals.selectedRevisionDetail.set(null);
    storeSignals.stagedRevertCandidate.set(null);
    storeSignals.activeCandidateById.set({});
  });
  await loadWorkspaceResources(workspaceId);
  batch(() => {
    const panelsInWs = storeSignals.panels();
    const dockedInWs = getDockedPanels(workspaceId);
    if (panelsInWs.length > 0 && dockedInWs.length === 0) {
      storeSignals.panelAutoCollapsed.set(true);
      storeSignals.panelColumnOpen.set(false);
    } else {
      storeSignals.panelAutoCollapsed.set(false);
      storeSignals.panelColumnOpen.set(getPersistedPanelColumnOpen());
    }
  });
  await Promise.all([
    refreshStats(),
    refreshOverviewProblems(),
    ...(untracked(storeSignals.section) === "overview" ? [refreshOverviewSince()] : []),
  ]);
  void syncPanelWorkbenchContext(workspaceId);
}

setPreferencesResetListener(() => {
  const activeWs = untracked(getActiveWorkspaceId);
  batch(() => {
    storeSignals.sidebarOpen.set(true);
    storeSignals.panelColumnOpen.set(true);
    storeSignals.panelColumnWidth.set(340);
    storeSignals.detachedPanels.set([]);
    storeSignals.panelAutoCollapsed.set(false);
    if (!untracked(storeSignals.activePanelName)) {
      const firstDocked = getDockedPanels(activeWs)[0]?.name ?? null;
      if (firstDocked) {
        storeSignals.activePanelName.set(firstDocked);
      }
    }
    storeSignals.sessionWorkspaceFilter.set("all");
    storeSignals.sessionWorkflowFilter.set("all");
    storeSignals.sessionStatusFilter.set("all");
    storeSignals.sessionSourceFilter.set("all");
    storeSignals.runsOriginFilter.set("all");
    storeSignals.runsIncludeDebug.set(false);
    storeSignals.sessionHideEmpty.set(false);
    storeSignals.sessionSinceFilter.set(null);
    storeSignals.sessionCatchUpFilter.set(false);
    storeSignals.sessionsPageLimit.set(100);
    storeSignals.sessionsHasMore.set(false);
    storeSignals.workflowDirectoryFilter.set("all");
    storeSignals.toolsTab.set("tools");
    storeSignals.statsRange.set("7d");
    storeSignals.statsScope.set("all");
  });
  void refreshSessions();
  void refreshStats();
  void refreshSchedules();
  void refreshOverviewProblems();
  void refreshOverviewSince();
  void syncPanelWorkbenchContext(activeWs);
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
      const fallbackPrefsPath = info.markletHome ? `${info.markletHome}/config/preferences.yaml` : "";
      const inferredWsRoot = inferDefaultWorkspacesDir(info.markletHome, info.workspaces);
      let resolvedWs = info.workspaces[0]?.id ?? "starter";
      batch(() => {
        storeSignals.daemonUrl.set(info.daemonUrl);
        storeSignals.daemonMode.set(info.mode);
        storeSignals.daemonHealth.set(info.health);
        storeSignals.workspaces.set(info.workspaces);
        if (inferredWsRoot) {
          storeSignals.defaultWorkspacesDir.set(inferredWsRoot);
        }
        storeSignals.pendingApprovals.set(info.pendingApprovals ?? []);
        updateDockBadge(getPendingAttentionCount());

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

        resolvedWs = info.workspaces.some((w) => w.id === hydrated.active_workspace_id)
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
      });
      void refreshHumanInputs().catch(() => {});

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
      if (overviewFirst) {
        captureOverviewVisitBaseline();
      }
      const criticalFetches: Promise<unknown>[] = [
        refreshSessions(),
        refreshWorkflows(resolvedWs),
        refreshTools(resolvedWs),
        refreshModels(resolvedWs),
        refreshPanels(resolvedWs),
        refreshOverviewProblems(),
      ];
      if (overviewFirst) {
        criticalFetches.push(
          refreshStats(),
          refreshSchedules(resolvedWs),
          refreshOverviewSince(),
        );
      } else if (workflowsFirst) {
        criticalFetches.push(refreshSchedules(resolvedWs), refreshNetworks());
      } else if (toolsFirst) {
        criticalFetches.push(
          refreshConnections(resolvedWs).catch(() => {}),
          refreshServices(resolvedWs),
        );
      }
      await Promise.all(criticalFetches);
      const validWorkspaceIds = new Set(info.workspaces.map((w) => w.id));
      await restorePersistedDetachedPanels(validWorkspaceIds);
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
        refreshNodeIdentity(),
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

function inferDefaultWorkspacesDir(markletHome?: string, workspaces?: WorkspaceRecord[]): string {
  const cleanHome = markletHome?.trim().replace(/[\\/]+$/, "");
  if (cleanHome) {
    return `${cleanHome}/workspaces`;
  }
  const starterPath = workspaces?.find((w) => w.id === "starter")?.path?.trim();
  if (starterPath && (starterPath.endsWith("/starter") || starterPath.endsWith("\\starter"))) {
    return starterPath.slice(0, -8);
  }
  return "";
}

export async function refreshWorkspacesList(): Promise<void> {
  const wsRes = await apiJson<{ workspaces: WorkspaceRecord[]; default_workspaces_dir?: string }>(
    "GET",
    "/api/v1/workspaces",
  );
  batch(() => {
    storeSignals.workspaces.set(wsRes.workspaces);
    const nextDefault =
      wsRes.default_workspaces_dir?.trim() || inferDefaultWorkspacesDir(undefined, wsRes.workspaces);
    if (nextDefault) {
      storeSignals.defaultWorkspacesDir.set(nextDefault);
    }
  });
}

export async function createWorkspace(opts: {
  name: string;
  path?: string;
  template: "blank" | "starter";
}): Promise<WorkspaceRecord> {
  const trimmedName = opts.name.trim();
  if (!trimmedName) {
    throw new Error(L("Workspace name cannot be empty.", "工作区名称不能为空。"));
  }
  const trimmedPath = opts.path?.trim();
  const res = await apiJson<{ workspace: WorkspaceRecord }>("POST", "/api/v1/workspaces", {
    name: trimmedName,
    path: trimmedPath || undefined,
    seed_if_empty: opts.template === "starter",
    create_if_missing: true,
  });
  await refreshWorkspacesList();
  await selectWorkspace(res.workspace.id);
  pushToast({
    title: L(
      `Created workspace "${res.workspace.name}"`,
      `已创建工作区「${res.workspace.name}」`,
    ),
    tone: "success",
  });
  return res.workspace;
}

export async function registerWorkspacePath(path: string, name?: string): Promise<void> {
  const res = await apiJson<{ workspace: WorkspaceRecord }>("POST", "/api/v1/workspaces", {
    path,
    name: name || undefined,
    seed_if_empty: true,
    create_if_missing: true,
  });
  await refreshWorkspacesList();
  await selectWorkspace(res.workspace.id);
  pushToast({
    title: L(`Added workspace ${res.workspace.name}`, `已添加工作区 ${res.workspace.name}`),
    tone: "success",
  });
}

export async function pickAndAddWorkspace(): Promise<void> {
  const chosen = await pickWorkspaceDirectory();
  if (chosen) {
    await registerWorkspacePath(chosen);
  }
}

export async function removeWorkspace(id: string): Promise<void> {
  await apiJson("DELETE", `/api/v1/workspaces/${encodeURIComponent(id)}`);
  const prevDetached = storeSignals.detachedPanels();
  const nextDetached = prevDetached.filter((d) => d.workspaceId !== id);
  if (nextDetached.length !== prevDetached.length) {
    storeSignals.detachedPanels.set(nextDetached);
    savePersistedDetachedPanels(nextDetached);
  }
  await refreshWorkspacesList();
  const wsList = storeSignals.workspaces();
  if (getActiveWorkspaceId() === id) {
    const fallback = wsList[0]?.id ?? "starter";
    await selectWorkspace(fallback);
  }
  pushToast({ title: L("Removed workspace", "已移除工作区"), tone: "info" });
}

export async function renameWorkspace(id: string, name: string): Promise<WorkspaceRecord> {
  const trimmed = name.trim();
  if (!trimmed) {
    throw new Error(L("Workspace name cannot be empty.", "工作区名称不能为空。"));
  }
  const res = await apiJson<{ workspace: WorkspaceRecord }>(
    "PATCH",
    `/api/v1/workspaces/${encodeURIComponent(id)}`,
    { name: trimmed },
  );
  await refreshWorkspacesList();
  pushToast({
    title: L(
      `Renamed workspace to "${res.workspace.name}"`,
      `已将工作区重命名为「${res.workspace.name}」`,
    ),
    tone: "success",
  });
  return res.workspace;
}
