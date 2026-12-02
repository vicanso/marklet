import { Notifications, signal } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { initPreferences, L, setI18nStorageNamespace } from "../lib/i18n";
import { getDefaultHomeTab, initUserPreferences, setPrefsStorageNamespace } from "../lib/preferences";
import { dismissToast, pushToast } from "../ui";
import type {
  AppSection,
  ApprovalRequestRecord,
  DaemonHealth,
  HumanInputRequestRecord,
  ManagedServiceConfig,
  ManagedServicesOverview,
  ManagedServiceStatus,
  McpServerConfig,
  McpServerStatus,
  ModelConfig,
  RunDetail,
  RunEvent,
  RunRecord,
  RunTestsSummary,
  SaveTestCaseResult,
  SchedulePreviewResult,
  ScheduleStatusItem,
  SecretInfo,
  SessionSummary,
  StatsOverview,
  StatsRange,
  StatsScope,
  TestCaseResult,
  TestFileDiagnostic,
  ToolConfig,
  UnifiedToolInfo,
  WorkflowDetail,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
  WorkspaceRecord,
} from "./types";

const section = signal<AppSection>("overview");
const booted = signal(false);
const bootError = signal<string | null>(null);
const daemonUrl = signal("in-process");
const daemonMode = signal<"in_process" | "external">("in_process");
const daemonHealth = signal<DaemonHealth | null>(null);

const workspaces = signal<WorkspaceRecord[]>([]);
const activeWorkspaceId = signal<string>("starter");
const sessionWorkspaceFilter = signal<string>("all");
const sessionStatusFilter = signal<string>("all");
const sessionSourceFilter = signal<string>("all");
const sessionHideEmpty = signal<boolean>(false);
const sessionSearchQuery = signal<string>("");
const groupBySession = signal<boolean>(true);

const sessions = signal<SessionSummary[]>([]);
const runs = signal<RunRecord[]>([]);
const selectedTraceId = signal<string | null>(null);
const selectedDetail = signal<RunDetail | null>(null);
const streamingOutputs = signal<Record<string, string>>({});
const pendingApprovals = signal<ApprovalRequestRecord[]>([]);
const pendingHumanInputs = signal<HumanInputRequestRecord[]>([]);

const workflows = signal<WorkflowSummary[]>([]);
const selectedWorkflowName = signal<string | null>(null);
const workflowDetail = signal<WorkflowDetail | null>(null);
const workflowDraft = signal<string>("");
let workflowDraftRevision = 0;
const workflowLiveTraceId = signal<string | null>(null);
const workflowLiveDetail = signal<RunDetail | null>(null);
const workflowPaneTab = signal<"run" | "tests">("run");
const workspaceTestSuites = signal<WorkflowTestSuiteSummary[]>([]);
const workspaceTestDiagnostics = signal<TestFileDiagnostic[]>([]);
const lastTestRunSummary = signal<RunTestsSummary | null>(null);
const testResultsByKey = signal<Record<string, TestCaseResult>>({});
const testsRunning = signal<boolean>(false);

const tools = signal<UnifiedToolInfo[]>([]);
const mcpServers = signal<McpServerStatus[]>([]);
const toolConfigs = signal<ToolConfig[]>([]);
const mcpServerConfigs = signal<McpServerConfig[]>([]);
const toolConfigFiles = signal<string[]>(["config/tools.yaml"]);
const selectedToolsFile = signal<string>("config/tools.yaml");
const toolsYamlDraft = signal<string>("");

const models = signal<ModelConfig[]>([]);
const defaultModel = signal<string | null>(null);
const modelsYamlDraft = signal<string>("");
const secrets = signal<SecretInfo[]>([]);

const statsOverview = signal<StatsOverview | null>(null);
const statsRange = signal<StatsRange>("7d");
const statsScope = signal<StatsScope>("workspace");
const scheduleStatuses = signal<ScheduleStatusItem[]>([]);
const managedServices = signal<ManagedServiceConfig[]>([]);
const serviceStatuses = signal<ManagedServiceStatus[]>([]);
const schedulesYamlDraft = signal<string>("");
const statsLoading = signal(false);

export type SettingsTab = "general" | "workspaces" | "models" | "secrets" | "engine" | "gallery";

const newRunModalOpen = signal(false);
const commandPaletteOpen = signal(false);
const windowVisible = signal(true);
const sidebarOpen = signal(true);
const runDetailOpen = signal(false);
const workflowEditorOpen = signal(false);
const settingsTab = signal<SettingsTab>("general");

let stopEventListener: (() => void) | null = null;
let notificationPermissionAsked = false;

export const activeSection = () => section();
export const isBooted = () => booted();
export const getBootError = () => bootError();
export const getDaemonUrl = () => daemonUrl();
export const getDaemonMode = () => daemonMode();
export const getDaemonHealth = () => daemonHealth();

export const getWorkspaces = () => workspaces();
export const getActiveWorkspaceId = () => activeWorkspaceId();
export const getSessionWorkspaceFilter = () => sessionWorkspaceFilter();
export const getSessionStatusFilter = () => sessionStatusFilter();
export const getSessionSourceFilter = () => sessionSourceFilter();
export const getSessionHideEmpty = () => sessionHideEmpty();
export const getSessionSearchQuery = () => sessionSearchQuery();
export const isGroupBySession = () => groupBySession();

export const getSessions = () => sessions();
export const getRuns = () => runs();
export const getSelectedTraceId = () => selectedTraceId();
export const getSelectedDetail = () => selectedDetail();
export const getStreamingText = (traceId: string) => streamingOutputs()[traceId] ?? "";
export const getPendingApprovals = () => pendingApprovals();
export const getPendingHumanInputs = () => pendingHumanInputs();
export const getPendingAttentionCount = () =>
  pendingApprovals().length + pendingHumanInputs().length;
export const getPendingApprovalCount = getPendingAttentionCount;

export const getWorkflows = () => workflows();
export const getSelectedWorkflowName = () => selectedWorkflowName();
export const getWorkflowDetail = () => workflowDetail();
export const getWorkflowDraft = () => workflowDraft();
export const getWorkflowLiveTraceId = () => workflowLiveTraceId();
export const getWorkflowLiveDetail = () => workflowLiveDetail();
export const getWorkflowPaneTab = () => workflowPaneTab();
export const setWorkflowPaneTab = (tab: "run" | "tests") => {
  workflowPaneTab.set(tab);
};
export const getWorkspaceTestSuites = () => workspaceTestSuites();
export const getWorkspaceTestDiagnostics = () => workspaceTestDiagnostics();
export const getLastTestRunSummary = () => lastTestRunSummary();
export const getTestResultsByKey = () => testResultsByKey();
export const isTestsRunning = () => testsRunning();

export const getTools = () => tools();
export const getMcpServers = () => mcpServers();
export const getToolConfigs = () => toolConfigs();
export const getMcpServerConfigs = () => mcpServerConfigs();
export const getToolConfigFiles = () => toolConfigFiles();
export const getSelectedToolsFile = () => selectedToolsFile();
export const getToolsYamlDraft = () => toolsYamlDraft();

export const getModels = () => models();
export const getDefaultModel = () => defaultModel();
export const getModelsYamlDraft = () => modelsYamlDraft();
export const getSecrets = () => secrets();

export const getStatsOverview = () => statsOverview();
export const getStatsRange = () => statsRange();
export const getStatsScope = () => statsScope();
export const getScheduleStatuses = () => scheduleStatuses();
export const getManagedServices = () => managedServices();
export const getServiceStatuses = () => serviceStatuses();
export const getSchedulesYamlDraft = () => schedulesYamlDraft();
export const isStatsLoading = () => statsLoading();

export const isNewRunModalOpen = () => newRunModalOpen();
export const isCommandPaletteOpen = () => commandPaletteOpen();
export const isWindowVisible = () => windowVisible();
export const isSidebarOpen = () => sidebarOpen();
export const isRunDetailOpen = () => runDetailOpen();
export const isWorkflowEditorOpen = () => workflowEditorOpen();
export const getSettingsTab = () => settingsTab();

export function setWindowVisible(next: boolean) {
  windowVisible.set(next);
}

export function setSidebarOpen(next: boolean) {
  sidebarOpen.set(next);
}

export function setSettingsTab(tab: SettingsTab) {
  settingsTab.set(tab);
  if (tab === "engine") {
    void refreshHealth();
  }
}

export async function openRunDetail(traceId: string) {
  section.set("sessions");
  runDetailOpen.set(true);
  await selectTrace(traceId);
}

export function closeRunDetail() {
  runDetailOpen.set(false);
}

export async function openWorkflowEditor(name: string) {
  section.set("workflows");
  workflowEditorOpen.set(true);
  await openWorkflow(name);
}

export function closeWorkflowEditor() {
  workflowEditorOpen.set(false);
}

export function setNewRunModalOpen(next: boolean) {
  newRunModalOpen.set(next);
}

export function setCommandPaletteOpen(next: boolean) {
  commandPaletteOpen.set(next);
}

export function selectSection(next: AppSection) {
  section.set(next);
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

export function setSchedulesYamlDraft(content: string) {
  schedulesYamlDraft.set(content);
}

export function setGroupBySession(next: boolean) {
  groupBySession.set(next);
}

export function setWorkflowDraft(content: string) {
  workflowDraftRevision += 1;
  workflowDraft.set(content);
}

export function setToolsYamlDraft(content: string) {
  toolsYamlDraft.set(content);
}

export function setModelsYamlDraft(content: string) {
  modelsYamlDraft.set(content);
}

async function apiJson<T>(method: string, path: string, body?: unknown): Promise<T> {
  const payload = body !== undefined ? JSON.stringify(body) : null;
  const raw = await MarkletNative.request(method, path, payload);
  return JSON.parse(raw) as T;
}

export async function bootstrapApp() {
  try {
    bootError.set(null);
    const storageNs = MarkletNative.storageNamespace();
    setI18nStorageNamespace(storageNs);
    setPrefsStorageNamespace(storageNs);
    await initPreferences();
    await initUserPreferences();
    section.set(getDefaultHomeTab());
    const raw = await MarkletNative.bootstrap();
    const info = JSON.parse(raw) as {
      daemonUrl: string;
      mode: "in_process" | "external";
      health: DaemonHealth;
      workspaces: WorkspaceRecord[];
      pendingApprovals: ApprovalRequestRecord[];
    };
    daemonUrl.set(info.daemonUrl);
    daemonMode.set(info.mode);
    daemonHealth.set(info.health);
    workspaces.set(info.workspaces);
    pendingApprovals.set(info.pendingApprovals ?? []);
    updateDockBadge(getPendingAttentionCount());
    void refreshHumanInputs().catch(() => {});

    const firstWs = info.workspaces[0]?.id ?? "starter";
    activeWorkspaceId.set(firstWs);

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
        windowVisible.set(true);
        Window.get("main")?.focus();
        if (id.startsWith("trace:")) {
          void openRunDetail(id.slice("trace:".length));
        } else {
          section.set("sessions");
        }
      });
    }

    await Promise.all([refreshSessions(), loadWorkspaceResources(firstWs), refreshStats()]);
    booted.set(true);
  } catch (err) {
    bootError.set(err instanceof Error ? err.message : String(err));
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
  activeWorkspaceId.set(workspaceId);
  selectedWorkflowName.set(null);
  workflowDetail.set(null);
  await loadWorkspaceResources(workspaceId);
  await refreshStats();
}

export async function setSessionFilters(opts: {
  workspaceId?: string;
  status?: string;
  source?: string;
  hideEmpty?: boolean;
  q?: string;
}) {
  if (opts.workspaceId !== undefined) sessionWorkspaceFilter.set(opts.workspaceId);
  if (opts.status !== undefined) sessionStatusFilter.set(opts.status);
  if (opts.source !== undefined) sessionSourceFilter.set(opts.source);
  if (opts.hideEmpty !== undefined) sessionHideEmpty.set(opts.hideEmpty);
  if (opts.q !== undefined) sessionSearchQuery.set(opts.q);
  await refreshSessions();
}

export async function refreshHealth() {
  try {
    const h = await apiJson<DaemonHealth>("GET", "/api/v1/health");
    daemonHealth.set(h);
  } catch {
    // ignore transient poll failure
  }
}

export async function refreshSessions() {
  const params: string[] = [];
  const ws = sessionWorkspaceFilter();
  const st = sessionStatusFilter();
  const src = sessionSourceFilter();
  const hideEmpty = sessionHideEmpty();
  const q = sessionSearchQuery().trim();
  if (ws && ws !== "all") params.push(`workspace_id=${encodeURIComponent(ws)}`);
  if (st && st !== "all") params.push(`status=${encodeURIComponent(st)}`);
  if (src && src !== "all") params.push(`source=${encodeURIComponent(src)}`);
  if (hideEmpty) params.push("hide_empty=true");
  if (q) params.push(`q=${encodeURIComponent(q)}`);
  const qs = params.length > 0 ? `?${params.join("&")}` : "";

  const res = await apiJson<{ sessions: SessionSummary[]; runs: RunRecord[] }>(
    "GET",
    `/api/v1/sessions${qs}`,
  );
  sessions.set(res.sessions);
  runs.set(res.runs);

  if (!selectedTraceId() && res.runs.length > 0) {
    await selectTrace(res.runs[0].trace_id);
  }
}

export async function selectTrace(traceId: string) {
  selectedTraceId.set(traceId);
  try {
    const res = await apiJson<{ detail: RunDetail }>(
      "GET",
      `/api/v1/runs/${encodeURIComponent(traceId)}`,
    );
    selectedDetail.set(res.detail);
  } catch {
    selectedDetail.set(null);
  }
}

export async function refreshStats() {
  statsLoading.set(true);
  try {
    const r = statsRange();
    const s = statsScope();
    const ws = s === "workspace" ? activeWorkspaceId() : "all";
    const res = await apiJson<{ stats: StatsOverview }>(
      "GET",
      `/api/v1/stats?range=${encodeURIComponent(r)}&workspace_id=${encodeURIComponent(ws)}`,
    );
    statsOverview.set(res.stats);
  } catch {
    // ignore transient poll error
  } finally {
    statsLoading.set(false);
  }
}

export async function refreshSchedules(workspaceId?: string) {
  try {
    const s = statsScope();
    const targetWs = workspaceId ?? (s === "workspace" ? activeWorkspaceId() : "all");
    const res = await apiJson<{ schedules: ScheduleStatusItem[] }>(
      "GET",
      `/api/v1/schedules?workspace_id=${encodeURIComponent(targetWs)}`,
    );
    scheduleStatuses.set(res.schedules ?? []);
  } catch {
    // ignore
  }
}

export async function previewSchedule(
  schedule: unknown,
  count = 5,
): Promise<SchedulePreviewResult | null> {
  try {
    return await apiJson<SchedulePreviewResult>("POST", "/api/v1/schedules/preview", {
      schedule,
      count,
    });
  } catch (err) {
    const raw = err instanceof Error ? err.message : String(err);
    let message = raw;
    const jsonStart = raw.indexOf("{");
    if (jsonStart !== -1) {
      try {
        const parsed = JSON.parse(raw.slice(jsonStart)) as { error?: unknown };
        if (typeof parsed.error === "string" && parsed.error.trim()) {
          message = parsed.error.trim();
        }
      } catch {
        // fall back to raw message
      }
    }
    return {
      ok: false,
      in_silent_window: false,
      upcoming_runs: [],
      error: message,
    };
  }
}

export async function setStatsRange(next: StatsRange) {
  statsRange.set(next);
  await refreshStats();
}

export async function setStatsScope(next: StatsScope) {
  statsScope.set(next);
  await Promise.all([refreshStats(), refreshSchedules()]);
}

function applyServicesOverview(res: ManagedServicesOverview) {
  managedServices.set(res.services ?? []);
  if (res.service_statuses) {
    serviceStatuses.set(res.service_statuses);
  }
  schedulesYamlDraft.set(res.raw_yaml ?? "");
}

function patchServiceStatus(status: ManagedServiceStatus) {
  serviceStatuses.update((prev) => {
    const idx = prev.findIndex((s) => s.id === status.id && s.workspace_id === status.workspace_id);
    if (idx === -1) return [...prev, status];
    return prev.map((s, i) => (i === idx ? status : s));
  });
}

export async function refreshServices(workspaceId: string = activeWorkspaceId()) {
  try {
    const res = await apiJson<{
      services: ManagedServiceStatus[];
      configs?: ManagedServiceConfig[];
      raw_yaml?: string;
    }>("GET", `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services`);
    serviceStatuses.set(res.services ?? []);
    if (Array.isArray(res.configs)) {
      managedServices.set(res.configs);
    }
    if (typeof res.raw_yaml === "string") {
      schedulesYamlDraft.set(res.raw_yaml);
    }
  } catch {
    // ignore transient poll failure
  }
}

export async function upsertManagedService(
  service: ManagedServiceConfig,
  originalId?: string | null,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item`,
    { original_id: originalId || undefined, service },
  );
  applyServicesOverview(res);
  await refreshSecrets(workspaceId);
  pushToast({
    title: originalId
      ? L(`Updated service ${service.id}`, `已更新随启服务 ${service.id}`)
      : L(`Created service ${service.id}`, `已创建随启服务 ${service.id}`),
    tone: "success",
  });
}

export async function deleteManagedService(
  serviceId: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}`,
  );
  applyServicesOverview(res);
  await refreshSecrets(workspaceId);
  pushToast({
    title: L(`Deleted service ${serviceId}`, `已删除随启服务 ${serviceId}`),
    tone: "info",
  });
}

export async function toggleManagedService(
  serviceId: string,
  enabled: boolean,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}/toggle`,
    { enabled },
  );
  applyServicesOverview(res);
  pushToast({
    title: enabled
      ? L(`Enabled auto-start for ${serviceId}`, `已开启 ${serviceId} 随应用启动`)
      : L(`Disabled auto-start for ${serviceId}`, `已关闭 ${serviceId} 随应用启动`),
    tone: enabled ? "success" : "info",
  });
}

export async function startManagedService(
  serviceId: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<ManagedServiceStatus> {
  const res = await apiJson<{ status: ManagedServiceStatus }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}/start`,
  );
  patchServiceStatus(res.status);
  return res.status;
}

export async function stopManagedService(
  serviceId: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<ManagedServiceStatus> {
  const res = await apiJson<{ status: ManagedServiceStatus }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}/stop`,
  );
  patchServiceStatus(res.status);
  return res.status;
}

export async function restartManagedService(
  serviceId: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<ManagedServiceStatus> {
  const res = await apiJson<{ status: ManagedServiceStatus }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}/restart`,
  );
  patchServiceStatus(res.status);
  return res.status;
}

export async function saveSchedulesYaml(
  rawYaml: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services`,
    { raw_yaml: rawYaml },
  );
  applyServicesOverview(res);
  await Promise.all([refreshSchedules(workspaceId), refreshSecrets(workspaceId), refreshServices(workspaceId)]);
  pushToast({ title: L("Saved config/schedules.yaml", "已保存服务配置 schedules.yaml"), tone: "success" });
}

export async function toggleWorkflowSchedule(
  workspaceId: string,
  workflowName: string,
  enabled: boolean,
): Promise<void> {
  const res = await apiJson<{ workflow: WorkflowDetail; schedules: ScheduleStatusItem[] }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}/schedule/toggle`,
    { enabled },
  );
  if (res.schedules) {
    scheduleStatuses.set(res.schedules);
  } else {
    await refreshSchedules(workspaceId);
  }
  if (selectedWorkflowName() === workflowName && activeWorkspaceId() === workspaceId) {
    workflowDetail.set(res.workflow);
    workflowDraft.set(res.workflow.raw_markdown);
  }
  await refreshWorkflows(workspaceId);
  pushToast({
    title: enabled
      ? L(`Enabled schedule for ${workflowName}`, `已启用定时工作流 ${workflowName}`)
      : L(`Paused schedule for ${workflowName}`, `已暂停定时工作流 ${workflowName}`),
    tone: enabled ? "success" : "info",
  });
}

export async function cancelRun(traceId: string): Promise<void> {
  await apiJson<{ run: RunRecord }>(
    "POST",
    `/api/v1/runs/${encodeURIComponent(traceId)}/cancel`,
  );
  await Promise.all([refreshSessions(), refreshApprovals(), refreshHealth(), refreshStats()]);
  if (selectedTraceId() === traceId) {
    await selectTrace(traceId);
  }
  if (workflowLiveTraceId() === traceId) {
    await refreshWorkflowLiveDetail(traceId);
  }
  pushToast({
    title: L("Run cancelled", "已中止运行"),
    tone: "info",
    timeoutMs: 2500,
  });
}

export async function refreshApprovals() {
  const res = await apiJson<{ approvals: ApprovalRequestRecord[] }>("GET", "/api/v1/approvals");
  pendingApprovals.set(res.approvals);
  updateDockBadge(getPendingAttentionCount());
}

export async function refreshHumanInputs() {
  try {
    const res = await apiJson<{ human_inputs: HumanInputRequestRecord[] }>(
      "GET",
      "/api/v1/human-inputs",
    );
    pendingHumanInputs.set(res.human_inputs ?? []);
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
  pendingHumanInputs.update((list) => list.filter((item) => item.request_id !== requestId));
  updateDockBadge(getPendingAttentionCount());
  await refreshHumanInputs();
  const tid = selectedTraceId();
  if (tid) await selectTrace(tid);
  const liveTid = workflowLiveTraceId();
  if (liveTid && liveTid !== tid) {
    await refreshWorkflowLiveDetail(liveTid);
  }
  pushToast({
    title: L("Human input submitted", "已提交人工输入"),
    tone: "success",
    timeoutMs: 2500,
  });
}

export async function refreshWorkflows(workspaceId: string = activeWorkspaceId()) {
  const res = await apiJson<{ workflows: WorkflowSummary[] }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows`,
  );
  workflows.set(res.workflows);
  const current = selectedWorkflowName();
  const stillExists = current && res.workflows.some((w) => w.name === current);
  const prevDetail = workflowDetail();
  const draftIsDirty = prevDetail !== null && workflowDraft() !== prevDetail.raw_markdown;
  if (!stillExists) {
    if (res.workflows.length > 0) {
      await openWorkflow(res.workflows[0].name, workspaceId);
    } else {
      selectedWorkflowName.set(null);
      workflowDetail.set(null);
      workflowDraft.set("");
    }
  } else if (current && !draftIsDirty) {
    await openWorkflow(current, workspaceId);
  } else if (current && draftIsDirty) {
    void validateWorkflowDraft(workflowDraft(), current, workspaceId);
  }
}

export async function openWorkflow(name: string, workspaceId: string = activeWorkspaceId()) {
  const switchingWorkflow =
    selectedWorkflowName() !== name || activeWorkspaceId() !== workspaceId;
  const draftRevAtStart = workflowDraftRevision;
  selectedWorkflowName.set(name);
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(name)}`,
  );
  if (selectedWorkflowName() !== name || activeWorkspaceId() !== workspaceId) {
    return;
  }
  if (!switchingWorkflow && workflowDraftRevision !== draftRevAtStart) {
    return;
  }
  workflowDetail.set(res.workflow);
  workflowDraft.set(res.workflow.raw_markdown);
}

export async function refreshActiveWorkflowDiagnostics(
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  if (workspaceId !== activeWorkspaceId()) return;
  const cur = workflowDetail();
  const curName = cur?.name ?? selectedWorkflowName();
  if (!cur || !curName) return;

  const draftAtStart = workflowDraft();
  const draftIsDirty = draftAtStart !== cur.raw_markdown;

  if (draftIsDirty) {
    await validateWorkflowDraft(draftAtStart, curName, workspaceId);
    return;
  }

  try {
    const res = await apiJson<{ workflow: WorkflowDetail }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(curName)}`,
    );
    if (activeWorkspaceId() !== workspaceId) return;
    const latest = workflowDetail();
    if (!latest || latest.file_name !== cur.file_name || selectedWorkflowName() !== curName) {
      return;
    }
    const editedDuringFetch = workflowDraft() !== latest.raw_markdown;
    if (editedDuringFetch) {
      workflowDetail.set({
        ...latest,
        diagnostics: res.workflow.diagnostics,
        token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
      });
      void validateWorkflowDraft(workflowDraft(), curName, workspaceId);
      return;
    }
    workflowDetail.set({
      ...latest,
      diagnostics: res.workflow.diagnostics,
      token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
      inputs: res.workflow.inputs,
      parsed: res.workflow.parsed,
    });
  } catch {
    // ignore transient refresh failure
  }
}

export async function validateWorkflowDraft(
  content: string,
  name?: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<WorkflowDetail | null> {
  const expectedName = name ?? selectedWorkflowName();
  try {
    const res = await apiJson<{ workflow: WorkflowDetail }>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/validate`,
      { content, name },
    );
    if (expectedName && selectedWorkflowName() === expectedName && workspaceId === activeWorkspaceId()) {
      const prev = workflowDetail();
      workflowDetail.set({
        ...res.workflow,
        raw_markdown: prev ? prev.raw_markdown : res.workflow.raw_markdown,
        file_name: prev ? prev.file_name : res.workflow.file_name,
        token_budget_status: res.workflow.token_budget_status ?? prev?.token_budget_status,
      });
    }
    return res.workflow;
  } catch {
    return null;
  }
}

export async function saveWorkflow(
  name: string,
  content: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<WorkflowDetail> {
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(name)}`,
    { content },
  );
  workflowDetail.set(res.workflow);
  workflowDraft.set(res.workflow.raw_markdown);
  await Promise.all([refreshWorkflows(workspaceId), refreshWorkspaceTests(workspaceId)]);
  pushToast({ title: L(`Saved ${name}.md`, `已保存 ${name}.md`), tone: "success" });
  return res.workflow;
}

export async function refreshWorkspaceTests(
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  try {
    const res = await apiJson<{
      suites: WorkflowTestSuiteSummary[];
      diagnostics: TestFileDiagnostic[];
    }>("GET", `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tests`);
    workspaceTestSuites.set(res.suites ?? []);
    workspaceTestDiagnostics.set(res.diagnostics ?? []);
  } catch {
    // ignore if workspace not yet ready
  }
}

export async function runWorkflowTests(opts?: {
  workspaceId?: string;
  workflow?: string;
  caseName?: string;
  includeCallers?: boolean;
}): Promise<RunTestsSummary> {
  const wsId = opts?.workspaceId ?? activeWorkspaceId();
  testsRunning.set(true);
  try {
    const summary = await apiJson<RunTestsSummary>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(wsId)}/tests/run`,
      {
        workflow: opts?.workflow,
        case: opts?.caseName,
        include_callers: Boolean(opts?.includeCallers),
      },
    );
    await refreshWorkspaceTests(wsId);
    testsRunning.set(false);
    lastTestRunSummary.set(summary);
    testResultsByKey.update((prev) => {
      const next = { ...prev };
      for (const r of summary.results) {
        next[`${r.workflow}::${r.case}`] = r;
      }
      return next;
    });
    return summary;
  } finally {
    testsRunning.set(false);
  }
}

export async function saveRunAsTestCase(
  traceId: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<SaveTestCaseResult> {
  const saved = await apiJson<SaveTestCaseResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/runs/${encodeURIComponent(traceId)}/save-test`,
  );
  await refreshWorkspaceTests(workspaceId);
  return saved;
}

export async function createWorkflow(
  name: string,
  content?: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows`,
    { name, content: content || undefined },
  );
  await refreshWorkflows(workspaceId);
  selectedWorkflowName.set(res.workflow.name);
  workflowDetail.set(res.workflow);
  workflowDraft.set(res.workflow.raw_markdown);
  pushToast({
    title: L(`Created ${res.workflow.file_name}`, `已创建 ${res.workflow.file_name}`),
    tone: "success",
  });
}

export async function deleteWorkflow(
  workflowName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  await apiJson<{ deleted: string }>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}`,
  );
  if (selectedWorkflowName() === workflowName) {
    selectedWorkflowName.set(null);
    workflowDetail.set(null);
    workflowDraft.set("");
    workflowEditorOpen.set(false);
  }
  await refreshWorkflows(workspaceId);
  pushToast({
    title: L(`Deleted workflow ${workflowName}`, `已删除工作流 ${workflowName}`),
    tone: "info",
  });
}

export async function startWorkflowRun(opts: {
  workspaceId?: string;
  workflowName: string;
  input: Record<string, unknown>;
  sessionId?: string;
  source?: string;
  switchToSessions?: boolean;
}): Promise<RunRecord> {
  const wsId = opts.workspaceId ?? activeWorkspaceId();
  const res = await apiJson<{ run: RunRecord }>("POST", "/api/v1/runs", {
    workspace_id: wsId,
    workflow_name: opts.workflowName,
    input: opts.input,
    session_id: opts.sessionId || undefined,
    source: opts.source ?? "studio",
  });
  workflowLiveTraceId.set(res.run.trace_id);
  selectedTraceId.set(res.run.trace_id);
  if (opts.switchToSessions) {
    section.set("sessions");
    runDetailOpen.set(true);
  }
  await refreshSessions();
  await selectTrace(res.run.trace_id);
  return res.run;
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
  const tid = selectedTraceId();
  if (tid) await selectTrace(tid);
  const liveTid = workflowLiveTraceId();
  if (liveTid && liveTid !== tid) {
    try {
      const res = await apiJson<{ detail: RunDetail }>(
        "GET",
        `/api/v1/runs/${encodeURIComponent(liveTid)}`,
      );
      workflowLiveDetail.set(res.detail);
    } catch {
      // ignore
    }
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

interface ToolsOverviewResponse {
  tools: UnifiedToolInfo[];
  mcp_servers: McpServerStatus[];
  tool_configs?: ToolConfig[];
  mcp_server_configs?: McpServerConfig[];
  raw_yaml: string;
  files?: string[];
}

function applyToolsOverview(res: ToolsOverviewResponse) {
  tools.set(res.tools);
  mcpServers.set(res.mcp_servers);
  if (res.tool_configs) toolConfigs.set(res.tool_configs);
  if (res.mcp_server_configs) mcpServerConfigs.set(res.mcp_server_configs);
  const nextFiles = res.files && res.files.length > 0 ? res.files : ["config/tools.yaml"];
  toolConfigFiles.set(nextFiles);
  if (!nextFiles.includes(selectedToolsFile())) {
    selectedToolsFile.set(nextFiles[0] ?? "config/tools.yaml");
  }
  if (selectedToolsFile() === "config/tools.yaml") {
    toolsYamlDraft.set(res.raw_yaml);
  }
}

export async function refreshTools(workspaceId: string = activeWorkspaceId()) {
  const res = await apiJson<ToolsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools`,
  );
  applyToolsOverview(res);
  if (selectedToolsFile() !== "config/tools.yaml") {
    await loadToolsRawFile(selectedToolsFile(), workspaceId);
  }
}

export async function loadToolsRawFile(
  file: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ file: string; raw_yaml: string }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/raw?file=${encodeURIComponent(file)}`,
  );
  selectedToolsFile.set(res.file);
  toolsYamlDraft.set(res.raw_yaml);
}

export async function saveToolsYaml(
  rawYaml: string,
  workspaceId: string = activeWorkspaceId(),
  file: string = selectedToolsFile(),
): Promise<void> {
  const targetFile = file || "config/tools.yaml";
  const url =
    targetFile === "config/tools.yaml"
      ? `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools`
      : `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/raw?file=${encodeURIComponent(targetFile)}`;
  const res = await apiJson<ToolsOverviewResponse>("PUT", url, { raw_yaml: rawYaml });
  selectedToolsFile.set(targetFile);
  applyToolsOverview(res);
  if (targetFile !== "config/tools.yaml") {
    toolsYamlDraft.set(rawYaml);
  }
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({ title: L("Reloaded tools & MCP pool", "已重载工具与 MCP 服务池"), tone: "success" });
}

export async function upsertTool(
  tool: ToolConfig,
  originalName?: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/item`,
    { original_name: originalName || undefined, tool },
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: originalName
      ? L(`Updated tool ${tool.name}`, `已更新工具 ${tool.name}`)
      : L(`Added tool ${tool.name}`, `已添加工具 ${tool.name}`),
    tone: "success",
  });
}

export async function deleteTool(
  toolName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/item/${encodeURIComponent(toolName)}`,
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: L(`Removed tool ${toolName}`, `已删除工具 ${toolName}`),
    tone: "info",
  });
}

export async function upsertMcpServer(
  server: McpServerConfig,
  originalName?: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/mcp`,
    { original_name: originalName || undefined, server },
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: originalName
      ? L(`Updated MCP server ${server.name}`, `已更新 MCP 服务 ${server.name}`)
      : L(`Added MCP server ${server.name}`, `已添加 MCP 服务 ${server.name}`),
    tone: "success",
  });
}

export async function deleteMcpServer(
  serverName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/mcp/${encodeURIComponent(serverName)}`,
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: L(`Removed MCP server ${serverName}`, `已删除 MCP 服务 ${serverName}`),
    tone: "info",
  });
}

export async function reconnectMcpServer(
  serverName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ mcp_servers: McpServerStatus[]; tools: UnifiedToolInfo[] }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/mcp/${encodeURIComponent(serverName)}/reconnect`,
  );
  mcpServers.set(res.mcp_servers);
  tools.set(res.tools);
  await Promise.all([
    refreshActiveWorkflowDiagnostics(workspaceId),
    refreshWorkflows(workspaceId),
    refreshHealth(),
  ]);
  pushToast({
    title: L(`Reconnected MCP server ${serverName}`, `已重连 MCP 服务 ${serverName}`),
    tone: "info",
  });
}

export async function testToolExecution(
  toolName: string,
  args: unknown,
  workspaceId: string = activeWorkspaceId(),
): Promise<{ ok: boolean; output: string; latency_ms: number }> {
  return apiJson(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/${encodeURIComponent(toolName)}/test`,
    { args },
  );
}

interface ModelsOverviewResponse {
  default?: string | null;
  models: ModelConfig[];
  raw_yaml: string;
}

function applyModelsOverview(res: ModelsOverviewResponse) {
  defaultModel.set(res.default ?? null);
  models.set(res.models);
  modelsYamlDraft.set(res.raw_yaml);
}

export async function refreshModels(workspaceId: string = activeWorkspaceId()) {
  const res = await apiJson<ModelsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models`,
  );
  applyModelsOverview(res);
}

export async function saveModelsYaml(
  rawYaml: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ModelsOverviewResponse>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models`,
    { raw_yaml: rawYaml },
  );
  applyModelsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshSecrets(workspaceId), refreshHealth()]);
  pushToast({ title: L("Saved models.yaml", "已保存 models.yaml"), tone: "success" });
}

export async function setDefaultModel(
  modelName: string | null,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = modelName
    ? await apiJson<ModelsOverviewResponse>(
        "POST",
        `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/${encodeURIComponent(modelName)}/default`,
      )
    : await apiJson<ModelsOverviewResponse>(
        "DELETE",
        `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/default`,
      );
  applyModelsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: modelName
      ? L(`Default model set to ${modelName}`, `已将 ${modelName} 设为默认模型`)
      : L("Cleared workspace default model", "已清除工作区默认模型"),
    tone: "success",
  });
}

export async function upsertModel(
  model: ModelConfig,
  originalName?: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ModelsOverviewResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/item`,
    { original_name: originalName || undefined, model },
  );
  applyModelsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshSecrets(workspaceId), refreshHealth()]);
  pushToast({
    title: originalName
      ? L(`Updated model ${model.name}`, `已更新模型 ${model.name}`)
      : L(`Added model ${model.name}`, `已添加模型 ${model.name}`),
    tone: "success",
  });
}

export async function deleteModel(
  modelName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ModelsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/item/${encodeURIComponent(modelName)}`,
  );
  applyModelsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshSecrets(workspaceId), refreshHealth()]);
  pushToast({
    title: L(`Removed model ${modelName}`, `已删除模型 ${modelName}`),
    tone: "info",
  });
}

export async function testModelConnectivity(
  modelName: string,
  workspaceId: string = activeWorkspaceId(),
): Promise<{ ok: boolean; message: string }> {
  return apiJson(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/${encodeURIComponent(modelName)}/test`,
  );
}

export async function refreshSecrets(workspaceId: string = activeWorkspaceId()) {
  const res = await apiJson<{ secrets: SecretInfo[] }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/secrets`,
  );
  secrets.set(res.secrets);
}

export async function saveSecret(key: string, value: string): Promise<void> {
  await apiJson("PUT", `/api/v1/secrets/${encodeURIComponent(key)}`, { value });
  await refreshSecrets(activeWorkspaceId());
  pushToast({
    title: L(`Stored ${key} in secure store`, `已将 ${key} 存入安全凭据库`),
    tone: "success",
  });
}

export async function removeSecret(key: string): Promise<void> {
  await apiJson("DELETE", `/api/v1/secrets/${encodeURIComponent(key)}`);
  await refreshSecrets(activeWorkspaceId());
  pushToast({ title: L(`Cleared ${key}`, `已清除 ${key}`), tone: "info" });
}

export async function registerWorkspacePath(path: string, name?: string): Promise<void> {
  const res = await apiJson<{ workspace: WorkspaceRecord }>("POST", "/api/v1/workspaces", {
    path,
    name: name || undefined,
    seed_if_empty: true,
  });
  const wsRes = await apiJson<{ workspaces: WorkspaceRecord[] }>("GET", "/api/v1/workspaces");
  workspaces.set(wsRes.workspaces);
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
  workspaces.set(wsRes.workspaces);
  if (activeWorkspaceId() === id) {
    const fallback = wsRes.workspaces[0]?.id ?? "starter";
    await selectWorkspace(fallback);
  }
  pushToast({ title: L("Removed workspace", "已移除工作区"), tone: "info" });
}

function handleIncomingEvent(evt: RunEvent) {
  switch (evt.event) {
    case "run_started": {
      const r = evt.data.run;
      streamingOutputs.update((prev) => ({ ...prev, [r.trace_id]: "" }));
      void refreshSessions();
      void refreshHealth();
      void refreshStats();
      if (selectedTraceId() === r.trace_id || !selectedTraceId()) {
        void selectTrace(r.trace_id);
      }
      if (r.source === "cli" || r.source === "http" || r.source === "schedule") {
        pushToast({
          title:
            r.source === "schedule"
              ? r.workflow_name.startsWith("job:")
                ? L("Scheduled task triggered", "定时任务已触发")
                : L("Scheduled workflow triggered", "定时工作流已触发")
              : L(
                  `External ${r.source.toUpperCase()} run started`,
                  `外部 ${r.source.toUpperCase()} 运行已启动`,
                ),
          description: `${r.workflow_name} (${r.session_id})`,
          tone: "info",
        });
      }
      break;
    }
    case "step_started": {
      if (evt.data.trace_id === selectedTraceId()) {
        void selectTrace(evt.data.trace_id);
      }
      if (evt.data.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(evt.data.trace_id);
      }
      break;
    }
    case "step_stream_delta": {
      const tid = evt.data.trace_id;
      streamingOutputs.update((prev) => ({
        ...prev,
        [tid]: (prev[tid] ?? "") + evt.data.delta,
      }));
      break;
    }
    case "step_finished": {
      const tid = evt.data.trace_id;
      void refreshStats();
      if (tid === selectedTraceId()) {
        void selectTrace(tid);
      }
      if (tid === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(tid);
      }
      break;
    }
    case "approval_requested": {
      const apr = evt.data.approval;
      void refreshApprovals();
      void refreshSessions();
      void refreshStats();
      if (apr.trace_id === selectedTraceId()) {
        void selectTrace(apr.trace_id);
      }
      if (apr.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(apr.trace_id);
      }
      void notifyPendingApproval(apr);
      break;
    }
    case "approval_resolved": {
      const apr = evt.data.approval;
      dismissToast(`apr_${apr.approval_id}`);
      void refreshApprovals();
      void refreshStats();
      if (apr.trace_id === selectedTraceId()) {
        void selectTrace(apr.trace_id);
      }
      if (apr.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(apr.trace_id);
      }
      break;
    }
    case "human_input_requested": {
      const req = evt.data;
      pendingHumanInputs.update((list) => {
        const filtered = list.filter((item) => item.request_id !== req.request_id);
        return [{ ...req, created_at: new Date().toISOString() }, ...filtered];
      });
      updateDockBadge(getPendingAttentionCount());
      void refreshHumanInputs();
      void refreshSessions();
      if (req.trace_id === selectedTraceId()) {
        void selectTrace(req.trace_id);
      }
      if (req.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(req.trace_id);
      }
      break;
    }
    case "human_input_resolved": {
      const ev = evt.data;
      pendingHumanInputs.update((list) =>
        list.filter((item) => item.request_id !== ev.request_id),
      );
      updateDockBadge(getPendingAttentionCount());
      void refreshHumanInputs();
      void refreshSessions();
      if (ev.trace_id === selectedTraceId()) {
        void selectTrace(ev.trace_id);
      }
      if (ev.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(ev.trace_id);
      }
      break;
    }
    case "run_finished": {
      const r = evt.data.run;
      void refreshSessions();
      void refreshHealth();
      void refreshStats();
      if (
        r.source === "schedule" ||
        scheduleStatuses().some((s) => s.workflow_name === r.workflow_name) ||
        (r.total_tokens?.total_tokens ?? 0) > 0
      ) {
        void refreshSchedules();
      }
      if ((r.total_tokens?.total_tokens ?? 0) > 0 && r.workspace_id === activeWorkspaceId()) {
        void refreshWorkflows(r.workspace_id);
      }
      if (r.trace_id === selectedTraceId()) {
        void selectTrace(r.trace_id);
      }
      if (r.trace_id === workflowLiveTraceId()) {
        void refreshWorkflowLiveDetail(r.trace_id);
      }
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
      if (evt.data.workspace_id === activeWorkspaceId()) {
        mcpServers.set(evt.data.servers);
        void refreshTools(evt.data.workspace_id);
        void refreshWorkflows(evt.data.workspace_id);
        void refreshActiveWorkflowDiagnostics(evt.data.workspace_id);
      }
      void refreshHealth();
      break;
    }
    case "workspace_changed": {
      if (evt.data.workspace_id === activeWorkspaceId()) {
        void refreshWorkflows(evt.data.workspace_id);
        void refreshWorkspaceTests(evt.data.workspace_id);
        void refreshActiveWorkflowDiagnostics(evt.data.workspace_id);
        void refreshSchedules(evt.data.workspace_id);
        void refreshServices(evt.data.workspace_id);
      }
      void refreshStats();
      break;
    }
    case "service_status_changed": {
      if (evt.data.workspace_id === activeWorkspaceId()) {
        void refreshServices(evt.data.workspace_id);
      }
      break;
    }
  }
}

async function refreshWorkflowLiveDetail(traceId: string) {
  try {
    const res = await apiJson<{ detail: RunDetail }>(
      "GET",
      `/api/v1/runs/${encodeURIComponent(traceId)}`,
    );
    workflowLiveDetail.set(res.detail);
  } catch {
    // ignore
  }
}

function updateDockBadge(count: number) {
  if (!desktopAvailable) return;
  try {
    Notifications.setBadge(count > 0 ? count : 0);
  } catch {
    // ignore if unavailable
  }
}

async function notifyPendingApproval(apr: ApprovalRequestRecord) {
  pushToast({
    id: `apr_${apr.approval_id}`,
    title: L(`Approval needed: ${apr.tool_name}`, `等待审批：${apr.tool_name}`),
    description: `${apr.workflow_name} (${apr.session_id})`,
    tone: "warning",
    timeoutMs: 8000,
  });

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
