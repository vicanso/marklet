import { L } from "../lib/i18n";
import {
  getLastOverviewVisitAt,
  savePersistedStatsRange,
  savePersistedStatsScope,
} from "../lib/preferences";
import { formatBytes } from "../lib/statusFormat";
import { pushToast } from "../ui";
import { reconcileTrayRunsWithHealth, refreshSessions } from "./runsAndEventsSlice";
import {
  apiJson,
  getActiveWorkspaceId,
  getOverviewVisitBaseline,
  getSelectedWorkflowName,
  getStatsRange,
  getStatsScope,
  storeSignals,
} from "./state";
import type {
  DaemonHealth,
  ManagedServiceConfig,
  ManagedServicesOverview,
  ManagedServiceStatus,
  NetworkProfileEntry,
  NetworksOverview,
  NetworkProfileTestResult,
  NodeIdentityInfo,
  OverviewProblemsResponse,
  OverviewSinceResponse,
  SchedulePreviewResult,
  ScheduleStatusItem,
  SecretInfo,
  StatsOverview,
  StatsRange,
  StatsScope,
  StorageCleanupResult,
  StorageStatsOverview,
  WorkflowDetail,
} from "./types";
import { refreshWorkflows } from "./workflowsAndTestsSlice";

export async function refreshHealth() {
  try {
    const fetchStartedAtMs = Date.now();
    const h = await apiJson<DaemonHealth>("GET", "/api/v1/health");
    storeSignals.daemonHealth.set(h);
    reconcileTrayRunsWithHealth(h.active_runs ?? 0, fetchStartedAtMs);
  } catch {
    // ignore transient poll failure
  }
}

export async function refreshNodeIdentity(): Promise<NodeIdentityInfo | null> {
  try {
    const info = await apiJson<NodeIdentityInfo>("GET", "/api/v1/identity");
    storeSignals.nodeIdentity.set(info);
    return info;
  } catch {
    return null;
  }
}

export async function refreshStorageStats(): Promise<StorageStatsOverview | null> {
  try {
    const res = await apiJson<{ storage: StorageStatsOverview }>("GET", "/api/v1/storage");
    storeSignals.storageStats.set(res.storage);
    return res.storage;
  } catch {
    return null;
  }
}

export async function cleanupStorage(vacuum = true): Promise<StorageCleanupResult | null> {
  const res = await apiJson<{ result: StorageCleanupResult }>(
    "POST",
    "/api/v1/storage/cleanup",
    { vacuum },
  );
  storeSignals.storageStats.set(res.result.storage);
  await Promise.allSettled([refreshSessions({ silent: true }), refreshStats(), refreshSchedules()]);
  pushToast({
    title: L("Storage cleanup complete", "存储清理完成"),
    description: L(
      `Removed ${res.result.deleted_runs} runs, ${res.result.deleted_log_files} log files (${formatBytes(res.result.freed_bytes)} freed).`,
      `已清理 ${res.result.deleted_runs} 条运行记录、${res.result.deleted_log_files} 个日志文件，释放 ${formatBytes(res.result.freed_bytes)} 空间。`,
    ),
    tone: "success",
  });
  return res.result;
}

export async function refreshStats() {
  storeSignals.statsLoading.set(true);
  try {
    const r = getStatsRange();
    const s = getStatsScope();
    const ws = s === "workspace" ? getActiveWorkspaceId() : "all";
    const res = await apiJson<{ stats: StatsOverview }>(
      "GET",
      `/api/v1/stats?range=${encodeURIComponent(r)}&workspace_id=${encodeURIComponent(ws)}`,
    );
    storeSignals.statsOverview.set(res.stats);
  } catch {
    // ignore transient poll error
  } finally {
    storeSignals.statsLoading.set(false);
  }
}

export async function refreshSchedules(workspaceId?: string) {
  try {
    const s = getStatsScope();
    const targetWs = workspaceId ?? (s === "workspace" ? getActiveWorkspaceId() : "all");
    const res = await apiJson<{ schedules: ScheduleStatusItem[] }>(
      "GET",
      `/api/v1/schedules?workspace_id=${encodeURIComponent(targetWs)}`,
    );
    storeSignals.scheduleStatuses.set(res.schedules ?? []);
  } catch {
    // ignore
  }
}

export async function refreshOverviewProblems(workspaceId?: string) {
  try {
    const activeWs = getActiveWorkspaceId();
    const s = getStatsScope();
    const overviewTargetWs = workspaceId ?? (s === "workspace" ? activeWs : "all");
    const res = await apiJson<OverviewProblemsResponse>(
      "GET",
      `/api/v1/overview/problems?workspace_id=${encodeURIComponent(overviewTargetWs)}`,
    );
    storeSignals.overviewProblems.set(res.problems ?? []);
    storeSignals.overviewHealthyAutoruns.set(res.healthy_autoruns ?? []);
    if (overviewTargetWs === activeWs || overviewTargetWs === "all") {
      storeSignals.sidebarProblemWorkflows.set(res.problems ?? []);
    }
  } catch {
    // ignore transient poll failure
  }
}

export async function refreshOverviewSince(sinceOverride?: string | null) {
  try {
    const baseline =
      sinceOverride !== undefined
        ? sinceOverride
        : (getOverviewVisitBaseline() ?? getLastOverviewVisitAt());
    const sinceIso =
      baseline ?? new Date(Date.now() - 24 * 60 * 60 * 1000).toISOString();
    const s = getStatsScope();
    const ws = s === "workspace" ? getActiveWorkspaceId() : "all";
    const res = await apiJson<OverviewSinceResponse>(
      "GET",
      `/api/v1/overview/since?since=${encodeURIComponent(sinceIso)}&workspace_id=${encodeURIComponent(ws)}`,
    );
    storeSignals.overviewSince.set(res);
  } catch {
    // ignore transient poll failure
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
  storeSignals.statsRange.set(next);
  savePersistedStatsRange(next);
  await refreshStats();
}

export async function setStatsScope(next: StatsScope) {
  storeSignals.statsScope.set(next);
  savePersistedStatsScope(next);
  await Promise.all([
    refreshStats(),
    refreshSchedules(),
    refreshOverviewProblems(),
    refreshOverviewSince(),
  ]);
}

function applyServicesOverview(res: ManagedServicesOverview) {
  storeSignals.managedServices.set(res.services ?? []);
  if (res.service_statuses) {
    storeSignals.serviceStatuses.set(res.service_statuses);
  }
  storeSignals.schedulesYamlDraft.set(res.raw_yaml ?? "");
}

function patchServiceStatus(status: ManagedServiceStatus) {
  storeSignals.serviceStatuses.update((prev) => {
    const idx = prev.findIndex((s) => s.id === status.id && s.workspace_id === status.workspace_id);
    if (idx === -1) return [...prev, status];
    return prev.map((s, i) => (i === idx ? status : s));
  });
}

export async function refreshServices(workspaceId: string = getActiveWorkspaceId()) {
  try {
    const res = await apiJson<{
      services: ManagedServiceStatus[];
      configs?: ManagedServiceConfig[];
      raw_yaml?: string;
    }>("GET", `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services`);
    storeSignals.serviceStatuses.set(res.services ?? []);
    if (Array.isArray(res.configs)) {
      storeSignals.managedServices.set(res.configs);
    }
    if (typeof res.raw_yaml === "string") {
      storeSignals.schedulesYamlDraft.set(res.raw_yaml);
    }
  } catch {
    // ignore transient poll failure
  }
}

export async function refreshSecrets(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<{ secrets: SecretInfo[] }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/secrets`,
  );
  storeSignals.secrets.set(res.secrets);
}

export async function saveSecret(key: string, value?: string, remark?: string): Promise<void> {
  const payload: { value?: string; remark?: string } = {};
  if (value !== undefined && value.length > 0) {
    payload.value = value;
  }
  if (remark !== undefined) {
    payload.remark = remark;
  }
  await apiJson("PUT", `/api/v1/secrets/${encodeURIComponent(key)}`, payload);
  await refreshSecrets(getActiveWorkspaceId());
  pushToast({
    title:
      payload.value !== undefined
        ? L(`Stored ${key} in secure store`, `已将 ${key} 存入安全凭据库`)
        : L(`Updated remark for ${key}`, `已更新 ${key} 备注`),
    tone: "success",
  });
}

export async function removeSecret(key: string): Promise<void> {
  await apiJson("DELETE", `/api/v1/secrets/${encodeURIComponent(key)}`);
  await refreshSecrets(getActiveWorkspaceId());
  pushToast({ title: L(`Cleared ${key}`, `已清除 ${key}`), tone: "info" });
}

export async function upsertManagedService(
  service: ManagedServiceConfig,
  originalId?: string | null,
  workspaceId: string = getActiveWorkspaceId(),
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
      ? L(`Updated service ${service.id}`, `已更新后台服务 ${service.id}`)
      : L(`Created service ${service.id}`, `已创建后台服务 ${service.id}`),
    tone: "success",
  });
}

export async function deleteManagedService(
  serviceId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}`,
  );
  applyServicesOverview(res);
  await refreshSecrets(workspaceId);
  pushToast({
    title: L(`Deleted service ${serviceId}`, `已删除后台服务 ${serviceId}`),
    tone: "info",
  });
}

export async function toggleManagedService(
  serviceId: string,
  enabled: boolean,
  workspaceId: string = getActiveWorkspaceId(),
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

async function runServiceLifecycleAction(
  serviceId: string,
  action: "start" | "stop" | "restart",
  workspaceId: string,
): Promise<ManagedServiceStatus> {
  const res = await apiJson<{ status: ManagedServiceStatus }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services/item/${encodeURIComponent(serviceId)}/${action}`,
  );
  patchServiceStatus(res.status);
  return res.status;
}

export function startManagedService(
  serviceId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ManagedServiceStatus> {
  return runServiceLifecycleAction(serviceId, "start", workspaceId);
}

export function stopManagedService(
  serviceId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ManagedServiceStatus> {
  return runServiceLifecycleAction(serviceId, "stop", workspaceId);
}

export function restartManagedService(
  serviceId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ManagedServiceStatus> {
  return runServiceLifecycleAction(serviceId, "restart", workspaceId);
}

export async function saveSchedulesYaml(
  rawYaml: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ManagedServicesOverview>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/services`,
    { raw_yaml: rawYaml },
  );
  applyServicesOverview(res);
  await Promise.all([
    refreshSchedules(workspaceId),
    refreshSecrets(workspaceId),
    refreshServices(workspaceId),
  ]);
  pushToast({
    title: L("Saved config/schedules.yaml", "已保存服务配置 schedules.yaml"),
    tone: "success",
  });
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
    storeSignals.scheduleStatuses.set(res.schedules);
  } else {
    await refreshSchedules(workspaceId);
  }
  if (getSelectedWorkflowName() === workflowName && getActiveWorkspaceId() === workspaceId) {
    storeSignals.workflowDetail.set(res.workflow);
    storeSignals.workflowDraft.set(res.workflow.raw_markdown);
  }
  await Promise.all([refreshWorkflows(workspaceId), refreshOverviewProblems()]);
  pushToast({
    title: enabled
      ? L(`Enabled schedule for ${workflowName}`, `已启用定时工作流 ${workflowName}`)
      : L(`Paused schedule for ${workflowName}`, `已暂停定时工作流 ${workflowName}`),
    tone: enabled ? "success" : "info",
  });
}

function applyNetworksOverview(overview: NetworksOverview) {
  storeSignals.networksOverview.set(overview);
  storeSignals.networksYamlDraft.set(overview.raw_yaml ?? "");
}

export async function refreshNetworks(): Promise<NetworksOverview | null> {
  try {
    const overview = await apiJson<NetworksOverview>("GET", "/api/v1/networks");
    applyNetworksOverview(overview);
    return overview;
  } catch {
    return null;
  }
}

export async function saveNetworksYaml(rawYaml: string): Promise<NetworksOverview> {
  const overview = await apiJson<NetworksOverview>("PUT", "/api/v1/networks", {
    raw_yaml: rawYaml,
  });
  applyNetworksOverview(overview);
  void Promise.allSettled([refreshSchedules(), refreshWorkflows(), refreshOverviewProblems()]);
  pushToast({
    title: L("Saved config/networks.yaml", "已保存全局网络配置 networks.yaml"),
    tone: "success",
  });
  return overview;
}

export async function upsertNetworkProfile(opts: {
  previousName?: string | null;
  name: string;
  label?: string | null;
  cidrs: string[];
  probes: string[];
  exclude_vpn: boolean;
}): Promise<NetworksOverview> {
  const overview = await apiJson<NetworksOverview>("PUT", "/api/v1/networks/item", {
    previous_name: opts.previousName || undefined,
    name: opts.name,
    label: opts.label?.trim() || undefined,
    cidrs: opts.cidrs,
    probes: opts.probes,
    exclude_vpn: opts.exclude_vpn,
  });
  applyNetworksOverview(overview);
  void Promise.allSettled([refreshSchedules(), refreshWorkflows(), refreshOverviewProblems()]);
  pushToast({
    title: opts.previousName
      ? L(`Updated network "${opts.name}"`, `已更新网络档案“${opts.name}”`)
      : L(`Added network "${opts.name}"`, `已添加网络档案“${opts.name}”`),
    tone: "success",
  });
  return overview;
}

export async function deleteNetworkProfile(name: string): Promise<NetworksOverview> {
  const overview = await apiJson<NetworksOverview>(
    "DELETE",
    `/api/v1/networks/item/${encodeURIComponent(name)}`,
  );
  applyNetworksOverview(overview);
  void Promise.allSettled([refreshSchedules(), refreshWorkflows(), refreshOverviewProblems()]);
  pushToast({
    title: L(`Deleted network "${name}"`, `已删除网络档案“${name}”`),
    tone: "info",
  });
  return overview;
}

export async function testNetworkProfile(opts: {
  name?: string | null;
  profile?: NetworkProfileEntry | null;
}): Promise<NetworkProfileTestResult> {
  const result = await apiJson<NetworkProfileTestResult>("POST", "/api/v1/networks/test", {
    name: opts.name || undefined,
    profile: opts.profile || undefined,
  });
  if (opts.name && !opts.profile) {
    storeSignals.networksOverview.update((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        networks: prev.networks.map((item) =>
          item.name === opts.name ? { ...item, status: result } : item,
        ),
      };
    });
    void refreshSchedules();
  }
  return result;
}
