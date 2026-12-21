import { batch, Notifications, signal, untracked } from "nsh";
import { isAvailable as desktopAvailable } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { type DetachedPanelPref, savePersistedSidebarOpen } from "../lib/preferences";
import type {
  ActorsConfigDiagnostic,
  AppSection,
  ApprovalRequestRecord,
  CandidateDetail,
  ConnectionConfig,
  ConnectionConfigDiagnostic,
  DaemonHealth,
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
  EvolveDialogLaunchIntent,
  A2aPeerConfig,
  A2aPeerStatus,
  FeedbackRecord,
  HealthyAutorunItem,
  HumanInputRequestRecord,
  KnowledgeGapsResponse,
  KnowledgeIndexStatus,
  ManagedServiceConfig,
  ManagedServiceStatus,
  McpServerConfig,
  McpServerStatus,
  ModelConfig,
  NetworksOverview,
  NodeIdentityInfo,
  OverviewSinceResponse,
  PanelDiagnostic,
  PanelEntry,
  PanelStateSnapshot,
  ProblemWorkflowItem,
  QuickRunLaunchIntent,
  RevisionDetail,
  RevisionSummary,
  RevisionsDialogLaunchIntent,
  RunDetail,
  RunRecord,
  RunTestsSummary,
  ScheduleStatusItem,
  SecretInfo,
  SessionSummary,
  StatsOverview,
  StatsRange,
  StatsScope,
  StorageStatsOverview,
  TestCaseResult,
  TestFileDiagnostic,
  ToolConfig,
  UnifiedToolInfo,
  WorkflowDetail,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
  WorkspaceRecord,
  WorkspaceTimeConfig,
} from "./types";

export type SettingsTab =
  | "general"
  | "workspaces"
  | "models"
  | "networks"
  | "secrets"
  | "engine"
  | "gallery";
export type WorkflowDirectoryFilter = "all" | "autorun";
export type ToolsTab = "connections" | "tools" | "services";
export type WorkflowEditorSelectionTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; stepId: string };

export const storeSignals = {
  section: signal<AppSection>("overview"),
  booted: signal(false),
  bootError: signal<string | null>(null),
  daemonUrl: signal("in-process"),
  daemonMode: signal<"in_process" | "external">("in_process"),
  daemonHealth: signal<DaemonHealth | null>(null),
  nodeIdentity: signal<NodeIdentityInfo | null>(null),

  workspaces: signal<WorkspaceRecord[]>([]),
  defaultWorkspacesDir: signal<string>(""),
  activeWorkspaceId: signal<string>("starter"),
  sessionWorkspaceFilter: signal<string>("all"),
  sessionWorkflowFilter: signal<string>("all"),
  sessionStatusFilter: signal<string>("all"),
  sessionSourceFilter: signal<string>("all"),
  runsOriginFilter: signal<string>("all"),
  runsIncludeDebug: signal<boolean>(false),
  sessionHideEmpty: signal<boolean>(false),
  sessionSinceFilter: signal<string | null>(null),
  sessionCatchUpFilter: signal<boolean>(false),
  sessionSearchQuery: signal<string>(""),
  sessionsPageLimit: signal<number>(100),
  sessionsHasMore: signal<boolean>(false),
  sessionsLoading: signal<boolean>(false),
  groupBySession: signal<boolean>(true),
  workflowDirectoryFilter: signal<WorkflowDirectoryFilter>("all"),
  toolsTab: signal<ToolsTab>("tools"),

  sessions: signal<SessionSummary[]>([]),
  runs: signal<RunRecord[]>([]),
  liveRunRecords: signal<Record<string, RunRecord>>({}),
  selectedTraceId: signal<string | null>(null),
  selectedDetail: signal<RunDetail | null>(null),
  pendingApprovals: signal<ApprovalRequestRecord[]>([]),
  pendingHumanInputs: signal<HumanInputRequestRecord[]>([]),

  workflows: signal<WorkflowSummary[]>([]),
  selectedWorkflowName: signal<string | null>(null),
  workflowDetail: signal<WorkflowDetail | null>(null),
  workflowDraft: signal<string>(""),
  workflowLiveTraceId: signal<string | null>(null),
  workflowLiveDetail: signal<RunDetail | null>(null),
  workflowPaneTab: signal<"run" | "chat" | "tests" | "evals">("run"),
  conversationRevision: signal(0),
  workspaceTestSuites: signal<WorkflowTestSuiteSummary[]>([]),
  workspaceTestDiagnostics: signal<TestFileDiagnostic[]>([]),
  lastTestRunSummary: signal<RunTestsSummary | null>(null),
  testResultsByKey: signal<Record<string, TestCaseResult>>({}),
  testsRunning: signal<boolean>(false),
  workspaceEvalSuites: signal<EvalSuiteSummary[]>([]),
  workspaceEvalDiagnostics: signal<EvalFileDiagnostic[]>([]),
  evalRunsByWorkflow: signal<Record<string, EvalRunSummary[]>>({}),
  evalsRunning: signal<boolean>(false),
  feedbackByRunId: signal<Record<string, FeedbackRecord[]>>({}),
  knowledgeGaps: signal<KnowledgeGapsResponse | null>(null),
  knowledgeGapsLoading: signal<boolean>(false),

  tools: signal<UnifiedToolInfo[]>([]),
  mcpServers: signal<McpServerStatus[]>([]),
  a2aPeers: signal<A2aPeerStatus[]>([]),
  toolConfigs: signal<ToolConfig[]>([]),
  mcpServerConfigs: signal<McpServerConfig[]>([]),
  a2aPeerConfigs: signal<A2aPeerConfig[]>([]),
  sandboxAllowedHosts: signal<string[]>([]),
  toolUsedBy: signal<Record<string, string[]>>({}),
  mcpUsedBy: signal<Record<string, string[]>>({}),
  a2aUsedBy: signal<Record<string, string[]>>({}),
  toolConfigFiles: signal<string[]>(["config/tools.yaml"]),
  selectedToolsFile: signal<string>("config/tools.yaml"),
  toolsYamlDraft: signal<string>(""),

  connections: signal<ConnectionConfig[]>([]),
  connectionDiagnostics: signal<ConnectionConfigDiagnostic[]>([]),
  connectionFiles: signal<string[]>(["config/connections.yaml"]),
  connectionsYamlDraft: signal<string>(""),
  knowledgeIndexStatuses: signal<Record<string, KnowledgeIndexStatus>>({}),
  actorGroups: signal<Record<string, string[]>>({}),
  actorsYamlDraft: signal<string>(""),
  actorDiagnostics: signal<ActorsConfigDiagnostic[]>([]),
  workspaceConfig: signal<WorkspaceTimeConfig | null>(null),
  markletEnvDts: signal<string>(""),

  models: signal<ModelConfig[]>([]),
  defaultModel: signal<string | null>(null),
  modelsYamlDraft: signal<string>(""),
  networksOverview: signal<NetworksOverview | null>(null),
  networksYamlDraft: signal<string>(""),
  secrets: signal<SecretInfo[]>([]),

  statsOverview: signal<StatsOverview | null>(null),
  statsRange: signal<StatsRange>("7d"),
  statsScope: signal<StatsScope>("all"),
  overviewProblems: signal<ProblemWorkflowItem[]>([]),
  overviewHealthyAutoruns: signal<HealthyAutorunItem[]>([]),
  sidebarProblemWorkflows: signal<ProblemWorkflowItem[]>([]),
  overviewSince: signal<OverviewSinceResponse | null>(null),
  overviewVisitBaseline: signal<string | null>(null),
  overviewFocusTarget: signal<"problems" | null>(null),
  scheduleStatuses: signal<ScheduleStatusItem[]>([]),
  managedServices: signal<ManagedServiceConfig[]>([]),
  serviceStatuses: signal<ManagedServiceStatus[]>([]),
  schedulesYamlDraft: signal<string>(""),
  statsLoading: signal(false),
  storageStats: signal<StorageStatsOverview | null>(null),

  newRunModalOpen: signal(false),
  quickRunLaunchIntent: signal<QuickRunLaunchIntent | null>(null),
  lastQuickRunWorkflow: signal<string | null>(null),
  newWorkspaceModalOpen: signal(false),
  commandPaletteOpen: signal(false),
  windowVisible: signal(true),
  hiddenRunningCount: signal(0),
  trayMaturedTraceIds: signal<string[]>([]),
  sidebarOpen: signal(true),
  panels: signal<PanelEntry[]>([]),
  panelsByWorkspace: signal<Record<string, PanelEntry[]>>({}),
  activePanelName: signal<string | null>(null),
  panelSnapshots: signal<Record<string, PanelStateSnapshot>>({}),
  detachedPanels: signal<DetachedPanelPref[]>([]),
  panelColumnOpen: signal(true),
  panelColumnWidth: signal(340),
  panelAutoCollapsed: signal(false),
  panelEmptyDrawerOpen: signal(false),
  panelSourceDrawerOpen: signal(false),
  panelSourceDraft: signal(""),
  panelSourceDiagnostics: signal<PanelDiagnostic[]>([]),
  panelSourceSaving: signal(false),
  panelLoading: signal(false),
  panelLoadingKeys: signal<Record<string, boolean>>({}),
  runDetailOpen: signal(false),
  workflowEditorOpen: signal(false),
  workflowChooserOpen: signal(false),
  settingsTab: signal<SettingsTab>("general"),
  workflowEditorTopTab: signal<"flow" | "tests" | "evals">("flow"),
  workflowEditorViewMode: signal<"visual" | "editor" | null>(null),
  workflowEditorPanelMode: signal<"configure" | "debug">("configure"),
  workflowEditorDebugSubMode: signal<"single" | "chat">("single"),
  workflowEditorSelectedTarget: signal<WorkflowEditorSelectionTarget>({ kind: "workflow" }),
  workflowEditorCapturedKey: signal(""),
  workflowEditorSavedMarkdown: signal(""),
  workflowEditorHydratedInputKey: signal(""),
  workflowEditorInputMode: signal<"form" | "json">("form"),
  workflowEditorFormFields: signal<Record<string, string>>({}),
  workflowEditorRawJson: signal("{}"),

  evolveDialogOpen: signal(false),
  evolveLaunchIntent: signal<EvolveDialogLaunchIntent | null>(null),
  revisionsDialogOpen: signal(false),
  revisionsLaunchIntent: signal<RevisionsDialogLaunchIntent | null>(null),
  revisions: signal<RevisionSummary[]>([]),
  revisionsLoading: signal(false),
  selectedRevisionDetail: signal<RevisionDetail | null>(null),
  stagedRevertCandidate: signal<CandidateDetail | null>(null),
  activeCandidateById: signal<Record<string, CandidateDetail>>({}),
};

let workflowDraftRevision = 0;
let sidebarToggledBeforeBoot = false;

export function getWorkflowDraftRevision(): number {
  return workflowDraftRevision;
}

export function wasSidebarToggledBeforeBoot(): boolean {
  return sidebarToggledBeforeBoot;
}

export const activeSection = () => storeSignals.section();
export const isBooted = () => storeSignals.booted();
export const getBootError = () => storeSignals.bootError();
export const getDaemonUrl = () => storeSignals.daemonUrl();
export const getDaemonMode = () => storeSignals.daemonMode();
export const getDaemonHealth = () => storeSignals.daemonHealth();

export const getWorkspaces = () => storeSignals.workspaces();
export const getDefaultWorkspacesDir = () => storeSignals.defaultWorkspacesDir();
export const getActiveWorkspaceId = () => storeSignals.activeWorkspaceId();
export const getSessionWorkspaceFilter = () => storeSignals.sessionWorkspaceFilter();
export const getSessionWorkflowFilter = () => storeSignals.sessionWorkflowFilter();
export const getSessionStatusFilter = () => storeSignals.sessionStatusFilter();
export const getSessionSourceFilter = () => storeSignals.sessionSourceFilter();
export const getRunsOriginFilter = () => storeSignals.runsOriginFilter();
export const getRunsIncludeDebug = () => storeSignals.runsIncludeDebug();
export const getSessionHideEmpty = () => storeSignals.sessionHideEmpty();
export const getSessionSinceFilter = () => storeSignals.sessionSinceFilter();
export const getSessionCatchUpFilter = () => storeSignals.sessionCatchUpFilter();
export const getSessionSearchQuery = () => storeSignals.sessionSearchQuery();
export const getSessionsPageLimit = () => storeSignals.sessionsPageLimit();
export const getSessionsHasMore = () => storeSignals.sessionsHasMore();
export const isSessionsLoading = () => storeSignals.sessionsLoading();
export const isGroupBySession = () => storeSignals.groupBySession();
export const getWorkflowDirectoryFilter = () => storeSignals.workflowDirectoryFilter();
export const getToolsTab = () => storeSignals.toolsTab();

export const getSessions = () => storeSignals.sessions();
export const getRuns = () => storeSignals.runs();
export const getLiveRunRecords = () => storeSignals.liveRunRecords();
export const getSelectedTraceId = () => storeSignals.selectedTraceId();
export const getSelectedDetail = () => storeSignals.selectedDetail();

const createStreamSignal = () => signal<string>("");
type StreamSignal = ReturnType<typeof createStreamSignal>;
const streamingByTrace = new Map<string, StreamSignal>();

function getOrCreateStreamSignal(traceId: string): StreamSignal {
  let sig = streamingByTrace.get(traceId);
  if (!sig) {
    sig = createStreamSignal();
    streamingByTrace.set(traceId, sig);
  }
  return sig;
}

export const getStreamingText = (traceId: string): string =>
  getOrCreateStreamSignal(traceId)();

export function setStreamingText(traceId: string, text: string) {
  const sig = getOrCreateStreamSignal(traceId);
  if (untracked(sig) !== text) {
    sig.set(text);
  }
}

export function appendStreamingText(traceId: string, delta: string) {
  if (!delta) return;
  getOrCreateStreamSignal(traceId).update((prev) => prev + delta);
}

export function clearStreamingText(traceId: string) {
  const sig = streamingByTrace.get(traceId);
  if (!sig) return;
  if (untracked(sig) !== "") {
    sig.set("");
  }
  streamingByTrace.delete(traceId);
}

export function pruneStreamingText(keepTraceIds: (traceId: string) => boolean) {
  batch(() => {
    for (const [traceId, sig] of Array.from(streamingByTrace.entries())) {
      if (keepTraceIds(traceId)) continue;
      if (untracked(sig) !== "") {
        sig.set("");
      }
      streamingByTrace.delete(traceId);
    }
  });
}

export const getPendingApprovals = () => storeSignals.pendingApprovals();
export const getPendingHumanInputs = () => storeSignals.pendingHumanInputs();
export const getPendingRunWaitsCount = () =>
  storeSignals.pendingApprovals().length + storeSignals.pendingHumanInputs().length;
export const getUnresolvedFeedbackCount = () =>
  storeSignals.knowledgeGaps()?.total_unresolved_down ?? 0;
export const getPendingAttentionCount = () =>
  getPendingRunWaitsCount() + getUnresolvedFeedbackCount();
export const getPendingApprovalCount = getPendingRunWaitsCount;

export const getWorkflows = () => storeSignals.workflows();
export const getSelectedWorkflowName = () => storeSignals.selectedWorkflowName();
export const getWorkflowDetail = () => storeSignals.workflowDetail();
export const getWorkflowDraft = () => storeSignals.workflowDraft();
export const getWorkflowLiveTraceId = () => storeSignals.workflowLiveTraceId();
export const getWorkflowLiveDetail = () => storeSignals.workflowLiveDetail();
export const getWorkflowPaneTab = () => storeSignals.workflowPaneTab();
export const getConversationRevision = () => storeSignals.conversationRevision();
export const setWorkflowPaneTab = (tab: "run" | "chat" | "tests" | "evals") => {
  storeSignals.workflowPaneTab.set(tab);
};
export const getWorkspaceTestSuites = () => storeSignals.workspaceTestSuites();
export const getWorkspaceTestDiagnostics = () => storeSignals.workspaceTestDiagnostics();
export const getLastTestRunSummary = () => storeSignals.lastTestRunSummary();
export const getTestResultsByKey = () => storeSignals.testResultsByKey();
export const isTestsRunning = () => storeSignals.testsRunning();
export const getWorkspaceEvalSuites = () => storeSignals.workspaceEvalSuites();
export const getWorkspaceEvalDiagnostics = () => storeSignals.workspaceEvalDiagnostics();
export const getEvalRunsForWorkflow = (workflow: string) =>
  storeSignals.evalRunsByWorkflow()[workflow] ?? [];
export const isEvalsRunning = () => storeSignals.evalsRunning();
export const getFeedbackForRun = (runId: string) => storeSignals.feedbackByRunId()[runId] ?? [];
export const getKnowledgeGaps = () => storeSignals.knowledgeGaps();
export const isKnowledgeGapsLoading = () => storeSignals.knowledgeGapsLoading();

export const getTools = () => storeSignals.tools();
export const getMcpServers = () => storeSignals.mcpServers();
export const getA2aPeers = () => storeSignals.a2aPeers();
export const getToolUsedBy = () => storeSignals.toolUsedBy();
export const getMcpUsedBy = () => storeSignals.mcpUsedBy();
export const getA2aUsedBy = () => storeSignals.a2aUsedBy();
export const getToolConfigs = () => storeSignals.toolConfigs();
export const getMcpServerConfigs = () => storeSignals.mcpServerConfigs();
export const getA2aPeerConfigs = () => storeSignals.a2aPeerConfigs();
export const getNodeIdentity = () => storeSignals.nodeIdentity();
export const getSandboxAllowedHosts = () => storeSignals.sandboxAllowedHosts();
export const getToolConfigFiles = () => storeSignals.toolConfigFiles();
export const getSelectedToolsFile = () => storeSignals.selectedToolsFile();
export const getToolsYamlDraft = () => storeSignals.toolsYamlDraft();

export const getConnections = () => storeSignals.connections();
export const getConnectionDiagnostics = () => storeSignals.connectionDiagnostics();
export const getConnectionFiles = () => storeSignals.connectionFiles();
export const getConnectionsYamlDraft = () => storeSignals.connectionsYamlDraft();
export const getKnowledgeIndexStatuses = () => storeSignals.knowledgeIndexStatuses();
export const getKnowledgeIndexStatusFor = (
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
) => storeSignals.knowledgeIndexStatuses()[`${workspaceId}:${connectionName}`] ?? null;
export const getActorGroups = () => storeSignals.actorGroups();
export const getActorsYamlDraft = () => storeSignals.actorsYamlDraft();
export const getActorDiagnostics = () => storeSignals.actorDiagnostics();
export const getWorkspaceConfig = () => storeSignals.workspaceConfig();
export const getMarkletEnvDts = () => storeSignals.markletEnvDts();

export const getModels = () => storeSignals.models();
export const getDefaultModel = () => storeSignals.defaultModel();
export const getModelsYamlDraft = () => storeSignals.modelsYamlDraft();
export const getNetworksOverview = () => storeSignals.networksOverview();
export const getNetworksYamlDraft = () => storeSignals.networksYamlDraft();
export const getSecrets = () => storeSignals.secrets();

export const getStatsOverview = () => storeSignals.statsOverview();
export const getStatsRange = () => storeSignals.statsRange();
export const getStatsScope = () => storeSignals.statsScope();
export const getOverviewProblems = () => storeSignals.overviewProblems();
export const getOverviewHealthyAutoruns = () => storeSignals.overviewHealthyAutoruns();
export const getSidebarProblemWorkflows = () => storeSignals.sidebarProblemWorkflows();
export const getSidebarProblemWorkflowCount = () => storeSignals.sidebarProblemWorkflows().length;
export const getOverviewSince = () => storeSignals.overviewSince();
export const getOverviewVisitBaseline = () => storeSignals.overviewVisitBaseline();
export const getOverviewFocusTarget = () => storeSignals.overviewFocusTarget();
export const setOverviewFocusTarget = (target: "problems" | null) => {
  storeSignals.overviewFocusTarget.set(target);
};
export const getScheduleStatuses = () => storeSignals.scheduleStatuses();
export const getManagedServices = () => storeSignals.managedServices();
export const getServiceStatuses = () => storeSignals.serviceStatuses();
export const getSchedulesYamlDraft = () => storeSignals.schedulesYamlDraft();
export const isStatsLoading = () => storeSignals.statsLoading();
export const getStorageStats = () => storeSignals.storageStats();

export const isNewRunModalOpen = () => storeSignals.newRunModalOpen();
export const getQuickRunLaunchIntent = () => storeSignals.quickRunLaunchIntent();
export const getLastQuickRunWorkflow = () => storeSignals.lastQuickRunWorkflow();
export const isNewWorkspaceModalOpen = () => storeSignals.newWorkspaceModalOpen();
export const isCommandPaletteOpen = () => storeSignals.commandPaletteOpen();
export const isWindowVisible = () => storeSignals.windowVisible();
export const getHiddenRunningCount = () => storeSignals.hiddenRunningCount();
export const getTrayMaturedTraceIds = () => storeSignals.trayMaturedTraceIds();
export const getTrayRunningCount = () => storeSignals.trayMaturedTraceIds().length;
export const isSidebarOpen = () => storeSignals.sidebarOpen();
export const getPanels = () => storeSignals.panels();
export const getPanelsByWorkspace = () => storeSignals.panelsByWorkspace();
export const getActivePanelName = () => storeSignals.activePanelName();
export const getPanelSnapshots = () => storeSignals.panelSnapshots();
export const getDetachedPanels = () => storeSignals.detachedPanels();
export const isPanelColumnOpen = () => storeSignals.panelColumnOpen();
export const getPanelColumnWidth = () => storeSignals.panelColumnWidth();
export const isPanelAutoCollapsed = () => storeSignals.panelAutoCollapsed();
export const isPanelEmptyDrawerOpen = () => storeSignals.panelEmptyDrawerOpen();
export const isPanelSourceDrawerOpen = () => storeSignals.panelSourceDrawerOpen();
export const getPanelSourceDraft = () => storeSignals.panelSourceDraft();
export const getPanelSourceDiagnostics = () => storeSignals.panelSourceDiagnostics();
export const isPanelSourceSaving = () => storeSignals.panelSourceSaving();
export const isPanelLoading = () =>
  storeSignals.panelLoading() || Object.values(storeSignals.panelLoadingKeys()).some(Boolean);
export const getPanelLoadingKeys = () => storeSignals.panelLoadingKeys();
export const isRunDetailOpen = () => storeSignals.runDetailOpen();
export const isWorkflowEditorOpen = () => storeSignals.workflowEditorOpen();
export const isWorkflowChooserOpen = () => storeSignals.workflowChooserOpen();
export const getSettingsTab = () => storeSignals.settingsTab();

export const isEvolveDialogOpen = () => storeSignals.evolveDialogOpen();
export const getEvolveLaunchIntent = () => storeSignals.evolveLaunchIntent();
export const isRevisionsDialogOpen = () => storeSignals.revisionsDialogOpen();
export const getRevisionsLaunchIntent = () => storeSignals.revisionsLaunchIntent();
export const getRevisions = () => storeSignals.revisions();
export const isRevisionsLoading = () => storeSignals.revisionsLoading();
export const getSelectedRevisionDetail = () => storeSignals.selectedRevisionDetail();
export const getStagedRevertCandidate = () => storeSignals.stagedRevertCandidate();
export const getActiveCandidateById = () => storeSignals.activeCandidateById();

export function setWindowVisible(next: boolean) {
  storeSignals.windowVisible.set(next);
}

export function setSidebarOpen(next: boolean) {
  if (!storeSignals.booted()) {
    sidebarToggledBeforeBoot = true;
  }
  storeSignals.sidebarOpen.set(next);
  savePersistedSidebarOpen(next);
}

let memoryReclaimTimer: ReturnType<typeof setTimeout> | null = null;

export function cancelPendingMemoryReclaim(): void {
  if (memoryReclaimTimer !== null) {
    clearTimeout(memoryReclaimTimer);
    memoryReclaimTimer = null;
  }
}

export function scheduleMemoryReclaim(delayMs = 2500): void {
  cancelPendingMemoryReclaim();
  if (!storeSignals.booted()) return;
  memoryReclaimTimer = setTimeout(() => {
    memoryReclaimTimer = null;
    try {
      MarkletNative.reclaimMemory?.();
    } catch {
      // ignore on older/mocked native module
    }
  }, delayMs);
}

export function closeRunDetail() {
  const wasOpen = untracked(storeSignals.runDetailOpen);
  batch(() => {
    storeSignals.runDetailOpen.set(false);
    storeSignals.selectedTraceId.set(null);
    storeSignals.selectedDetail.set(null);
  });
  if (wasOpen) {
    scheduleMemoryReclaim(2500);
  }
}

export function closeWorkflowEditor() {
  const wasOpen = untracked(storeSignals.workflowEditorOpen);
  batch(() => {
    storeSignals.workflowEditorOpen.set(false);
    storeSignals.workflowChooserOpen.set(false);
    storeSignals.workflowEditorTopTab.set("flow");
    storeSignals.workflowEditorViewMode.set(null);
    storeSignals.workflowEditorPanelMode.set("configure");
    storeSignals.workflowEditorDebugSubMode.set("single");
    storeSignals.workflowEditorSelectedTarget.set({ kind: "workflow" });
    storeSignals.workflowPaneTab.set("run");
    storeSignals.workflowEditorCapturedKey.set("");
    storeSignals.workflowEditorHydratedInputKey.set("");
  });
  if (wasOpen) {
    scheduleMemoryReclaim(2500);
  }
}

export function setWorkflowChooserOpen(next: boolean) {
  storeSignals.workflowChooserOpen.set(next);
}

export function setNewRunModalOpen(next: boolean) {
  if (!next) {
    storeSignals.quickRunLaunchIntent.set(null);
  }
  storeSignals.newRunModalOpen.set(next);
}

export function setQuickRunLaunchIntent(intent: QuickRunLaunchIntent | null) {
  storeSignals.quickRunLaunchIntent.set(intent);
}

export function setLastQuickRunWorkflow(name: string | null) {
  storeSignals.lastQuickRunWorkflow.set(name);
}

export function setNewWorkspaceModalOpen(next: boolean) {
  storeSignals.newWorkspaceModalOpen.set(next);
}

export function setCommandPaletteOpen(next: boolean) {
  storeSignals.commandPaletteOpen.set(next);
}

export function setSchedulesYamlDraft(content: string) {
  storeSignals.schedulesYamlDraft.set(content);
}

export function setGroupBySession(next: boolean) {
  storeSignals.groupBySession.set(next);
}

export function setWorkflowDirectoryFilter(filter: WorkflowDirectoryFilter) {
  storeSignals.workflowDirectoryFilter.set(filter);
}

export function setToolsTab(tab: ToolsTab) {
  storeSignals.toolsTab.set(tab);
}

export function setWorkflowDraft(content: string) {
  workflowDraftRevision += 1;
  storeSignals.workflowDraft.set(content);
}

export function setToolsYamlDraft(content: string) {
  storeSignals.toolsYamlDraft.set(content);
}

export function setConnectionsYamlDraft(content: string) {
  storeSignals.connectionsYamlDraft.set(content);
}

export function setActorsYamlDraft(content: string) {
  storeSignals.actorsYamlDraft.set(content);
}

export function setModelsYamlDraft(content: string) {
  storeSignals.modelsYamlDraft.set(content);
}

export function setNetworksYamlDraft(content: string) {
  storeSignals.networksYamlDraft.set(content);
}

export async function apiJson<T>(method: string, path: string, body?: unknown): Promise<T> {
  const payload = body !== undefined ? JSON.stringify(body) : null;
  const raw = await MarkletNative.request(method, path, payload);
  return JSON.parse(raw) as T;
}

export function updateDockBadge(count: number) {
  if (!desktopAvailable) return;
  try {
    Notifications.setBadge(count > 0 ? count : 0);
  } catch {
    // ignore if unavailable
  }
}
