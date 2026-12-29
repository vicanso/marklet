import { type Accessor, batch, computed, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import { savePersistedStatsRange, savePersistedStatsScope } from "../../lib/preferences";
import { formatBytes } from "../../lib/statusFormat";
import { pushToast } from "../../ui";
import type { DaemonPort } from "../ports/daemonRoutes";
import type { ToolsTab } from "../uiTypes";
import type {
  A2aPeerConfig,
  A2aPeerStatus,
  ActorsConfigDiagnostic,
  ActorsOverviewResponse,
  ConnectionConfig,
  ConnectionConfigDiagnostic,
  ConnectionsOverviewResponse,
  ConnectionTestResult,
  DaemonHealth,
  GeneratedTypesResult,
  KnowledgeDeleteResult,
  KnowledgeIndexStatus,
  KnowledgeSearchResult,
  KnowledgeUpsertInput,
  KnowledgeUpsertResult,
  KvCacheBackend,
  KvConnectionTestResult,
  ManagedServiceConfig,
  ManagedServicesOverview,
  ManagedServiceStatus,
  McpServerConfig,
  McpServerStatus,
  ModelConfig,
  ModelsOverviewResponse,
  NetworkProfileEntry,
  NetworkProfileTestResult,
  NetworksOverview,
  NodeIdentityInfo,
  OverviewProblemsResponse,
  OverviewSinceResponse,
  ScheduleInputSpec,
  SchedulePreviewResult,
  ScheduleStatusItem,
  SecretInfo,
  SpooledAttachmentInfo,
  SqlIntrospectResponse,
  StatsOverview,
  StatsRange,
  StatsScope,
  StorageCleanupResult,
  StorageStatsOverview,
  ToolConfig,
  ToolsOverviewResponse,
  ToolTestResult,
  UnifiedToolInfo,
  WeekStart,
  WorkflowSummary,
  WorkflowTokenBudget,
  WorkspaceKvCacheConfigInput,
  WorkspaceTimeConfig,
} from "../protocolTypes";

export interface CatalogAndConnectionsDeps {
  daemon: DaemonPort;
  getActiveWorkspaceId: () => string;
  getLastOverviewVisitAt: () => string | null;
  onWorkspaceConfigSaved?: (workspaceId: string) => void;
  onWorkflowsNeedRefresh?: (workspaceId: string) => Promise<void>;
  onMarkletEnvDtsGenerated?: (content: string) => void;
  onStorageCleanedUp?: () => void;
}

/**
 * Instance-scoped state and daemon mutations for Tools/MCP/A2A, Models,
 * Connections/Knowledge Bases, Actors, Workspace Config, Secrets, Schedules,
 * Managed Services, Networks, System Health/Stats, and Attachment previews.
 */
export function createCatalogAndConnectionsFacet(deps: CatalogAndConnectionsDeps) {
  // ── System Health, Identity, Storage, Stats & Overview ──
  const health = signal<DaemonHealth | null>(null);
  const nodeIdentity = signal<NodeIdentityInfo | null>(null);
  const storageStats = signal<StorageStatsOverview | null>(null);
  const statsOverview = signal<StatsOverview | null>(null);
  const statsRange = signal<StatsRange>("7d");
  const statsScope = signal<StatsScope>("all");
  const statsLoading = signal(false);
  const overviewProblems = signal<OverviewProblemsResponse | null>(null);
  const overviewSince = signal<OverviewSinceResponse | null>(null);
  const overviewFocusTarget = signal<string | null>(null);

  // ── Schedules, Services, Networks, Secrets ──
  const schedules = signal<ScheduleStatusItem[]>([]);
  const schedulesYamlDraft = signal("");
  const servicesOverview = signal<ManagedServicesOverview>({ raw_yaml: "" });
  const serviceStatuses = signal<ManagedServiceStatus[]>([]);
  const networksOverview = signal<NetworksOverview | null>(null);
  const networksYamlDraft = signal("");
  const secrets = signal<SecretInfo[]>([]);

  // ── Tools, MCP, A2A & Models ──
  const tools = signal<UnifiedToolInfo[]>([]);
  const mcpServers = signal<McpServerStatus[]>([]);
  const a2aPeers = signal<A2aPeerStatus[]>([]);
  const toolConfigs = signal<ToolConfig[]>([]);
  const mcpServerConfigs = signal<McpServerConfig[]>([]);
  const a2aPeerConfigs = signal<A2aPeerConfig[]>([]);
  const sandboxAllowedHosts = signal<string[]>([]);
  const toolUsedBy = signal<Record<string, string[]>>({});
  const mcpUsedBy = signal<Record<string, string[]>>({});
  const a2aUsedBy = signal<Record<string, string[]>>({});
  const toolConfigFiles = signal<string[]>(["config/tools.yaml"]);
  const selectedToolsFile = signal<string>("config/tools.yaml");
  const toolsYamlDraft = signal("");
  const toolsTab = signal<ToolsTab>("tools");

  const models = signal<ModelConfig[]>([]);
  const defaultModel = signal<string | null>(null);
  const modelsYamlDraft = signal("");

  // ── Connections, Knowledge Bases, Actors, Workspace Config ──
  const connections = signal<ConnectionConfig[]>([]);
  const connectionDiagnostics = signal<ConnectionConfigDiagnostic[]>([]);
  const connectionsYamlDraft = signal("");
  const knowledgeIndexByKey = signal<Record<string, KnowledgeIndexStatus>>({});

  const actorGroups = signal<Record<string, string[]>>({});
  const actorsYamlDraft = signal("");
  const actorDiagnostics = signal<ActorsConfigDiagnostic[]>([]);
  const workspaceConfig = signal<WorkspaceTimeConfig | null>(null);

  // Instance-scoped attachment preview cache (no module-global Maps).
  const previewCache = new Map<string, string>();
  const previewInflight = new Map<string, Promise<string>>();

  const kbKey = (wsId: string, connName: string) => `${wsId}:${connName}`;

  const applyToolsOverview = (res: ToolsOverviewResponse) => {
    batch(() => {
      tools.set(res.tools ?? []);
      mcpServers.set(res.mcp_servers ?? []);
      a2aPeers.set(res.a2a_peers ?? []);
      toolConfigs.set(res.tool_configs ?? []);
      mcpServerConfigs.set(res.mcp_server_configs ?? []);
      a2aPeerConfigs.set(res.a2a_peer_configs ?? []);
      sandboxAllowedHosts.set(res.sandbox_allowed_hosts ?? []);
      toolUsedBy.set(res.tool_used_by ?? {});
      mcpUsedBy.set(res.mcp_used_by ?? {});
      a2aUsedBy.set(res.a2a_used_by ?? {});
      toolsYamlDraft.set(res.raw_yaml ?? "");
      if (Array.isArray(res.files)) {
        toolConfigFiles.set(res.files);
      }
    });
  };

  const applyModelsOverview = (res: ModelsOverviewResponse) => {
    batch(() => {
      models.set(res.models ?? []);
      defaultModel.set(res.default ?? null);
      modelsYamlDraft.set(res.raw_yaml ?? "");
    });
  };

  const applyConnectionsOverview = (res: ConnectionsOverviewResponse, wsId?: string) => {
    batch(() => {
      connections.set(res.connections ?? []);
      connectionDiagnostics.set(res.diagnostics ?? []);
      connectionsYamlDraft.set(res.raw_yaml ?? "");
    });
    if (wsId) {
      const kbConns = (res.connections ?? []).filter((c) => c.kind === "knowledge");
      if (kbConns.length > 0) {
        void Promise.allSettled(kbConns.map((c) => fetchKnowledgeIndexStatus(c.name, wsId)));
      }
    }
  };

  const applyActorsOverview = (res: ActorsOverviewResponse) => {
    batch(() => {
      actorGroups.set(res.groups ?? {});
      actorsYamlDraft.set(res.raw_yaml ?? "");
      actorDiagnostics.set(res.diagnostics ?? []);
    });
  };

  const applyServicesListResult = (res: {
    services: ManagedServiceStatus[];
    configs?: ManagedServiceConfig[];
    raw_yaml?: string;
  }) => {
    batch(() => {
      const statuses = res.services ?? [];
      const raw = res.raw_yaml ?? "";
      serviceStatuses.set(statuses);
      schedulesYamlDraft.set(raw);
      servicesOverview.set({
        services: res.configs ?? [],
        service_statuses: statuses,
        raw_yaml: raw,
      });
    });
  };

  const applyServicesMutationResult = (res: ManagedServicesOverview) => {
    batch(() => {
      const statuses = res.service_statuses ?? [];
      serviceStatuses.set(statuses);
      schedulesYamlDraft.set(res.raw_yaml ?? "");
      servicesOverview.set(res);
    });
  };

  const refreshHealth = async () => {
    try {
      const h = await deps.daemon.call("system.health");
      health.set(h);
    } catch {
      // Transient health poll failure is tolerated
    }
  };

  const refreshNodeIdentity = async () => {
    const info = await deps.daemon.call("system.nodeIdentity");
    nodeIdentity.set(info);
    return info;
  };

  const refreshStorageStats = async () => {
    const res = await deps.daemon.call("system.storageStats");
    storageStats.set(res.storage);
    return res.storage;
  };

  const cleanupStorage = async (vacuum = false): Promise<StorageCleanupResult> => {
    const res = await deps.daemon.call("system.storageCleanup", { vacuum });
    storageStats.set(res.result.storage);
    deps.onStorageCleanedUp?.();
    void refreshStats();
    void refreshSchedules();
    pushToast({
      title: L("Storage cleanup complete", "存储清理完成"),
      description: L(
        `Removed ${res.result.deleted_runs} runs, ${res.result.deleted_log_files} log files (${formatBytes(res.result.freed_bytes)} freed).`,
        `已清理 ${res.result.deleted_runs} 条运行记录、${res.result.deleted_log_files} 个日志文件，释放 ${formatBytes(res.result.freed_bytes)} 空间。`,
      ),
      tone: "success",
    });
    return res.result;
  };

  const refreshStats = async (
    range: StatsRange = untracked(statsRange),
    scope: StatsScope = untracked(statsScope),
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    statsLoading.set(true);
    try {
      const queryWs = scope === "workspace" ? wsId : "all";
      const res = await deps.daemon.call("system.stats", { range, workspaceId: queryWs });
      if (scope === "workspace" && wsId !== untracked(deps.getActiveWorkspaceId)) {
        return res.stats;
      }
      if (range !== untracked(statsRange) || scope !== untracked(statsScope)) {
        return res.stats;
      }
      statsOverview.set(res.stats);
      return res.stats;
    } finally {
      statsLoading.set(false);
    }
  };

  const setStatsRange = (range: StatsRange) => {
    statsRange.set(range);
    savePersistedStatsRange(range);
    void refreshStats(range, untracked(statsScope));
  };

  const setStatsScope = (scope: StatsScope) => {
    statsScope.set(scope);
    savePersistedStatsScope(scope);
    void refreshStats(untracked(statsRange), scope);
    void refreshSchedules();
    void refreshOverviewProblems();
    void refreshOverviewSince();
  };

  const refreshOverviewProblems = async (wsId?: string) => {
    const scope = untracked(statsScope);
    const targetWs = wsId ?? (scope === "workspace" ? untracked(deps.getActiveWorkspaceId) : "all");
    const res = await deps.daemon.call("system.overviewProblems", { workspaceId: targetWs || "all" });
    if (targetWs && targetWs !== "all" && targetWs !== untracked(deps.getActiveWorkspaceId)) {
      return res;
    }
    if (wsId === undefined && scope !== untracked(statsScope)) {
      return res;
    }
    overviewProblems.set(res);
    return res;
  };

  const refreshOverviewSince = async (since?: string | null, wsId?: string) => {
    const sinceIso = since ?? deps.getLastOverviewVisitAt();
    if (!sinceIso) {
      overviewSince.set(null);
      return null;
    }
    const scope = untracked(statsScope);
    const targetWs = wsId ?? (scope === "workspace" ? untracked(deps.getActiveWorkspaceId) : "all");
    const res = await deps.daemon.call("system.overviewSince", {
      since: sinceIso,
      workspaceId: targetWs || "all",
    });
    if (targetWs && targetWs !== "all" && targetWs !== untracked(deps.getActiveWorkspaceId)) {
      return res;
    }
    if (wsId === undefined && scope !== untracked(statsScope)) {
      return res;
    }
    overviewSince.set(res);
    return res;
  };

  const refreshSchedules = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    const res = await deps.daemon.call("system.schedulesList", {
      workspaceId: wsId || "all",
    });
    if (wsId && wsId !== "all" && wsId !== untracked(deps.getActiveWorkspaceId)) {
      return res.schedules ?? [];
    }
    schedules.set(res.schedules ?? []);
    return res.schedules ?? [];
  };

  const previewSchedule = async (
    schedule: ScheduleInputSpec | unknown,
    count?: number,
  ): Promise<SchedulePreviewResult> => {
    return await deps.daemon.call("system.schedulePreview", { schedule, count });
  };

  const refreshServices = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return [];
    const res = await deps.daemon.call("services.list", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res.services ?? [];
    applyServicesListResult(res);
    return res.services ?? [];
  };

  const saveServicesYaml = async (
    rawYaml: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("services.saveYaml", { workspaceId: wsId, rawYaml });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyServicesMutationResult(res);
    }
    pushToast({
      title: L("Saved config/schedules.yaml", "已保存服务配置 schedules.yaml"),
      tone: "success",
    });
    return res;
  };

  const saveSchedulesYaml = async (
    rawYaml: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    return await saveServicesYaml(rawYaml, wsId);
  };

  const upsertManagedService = async (
    service: ManagedServiceConfig,
    originalId?: string | null,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("services.upsert", {
      workspaceId: wsId,
      service,
      originalId,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyServicesMutationResult(res);
      void refreshSecrets(wsId);
    }
    pushToast({
      title: originalId
        ? L(`Updated service ${service.id}`, `已更新后台服务 ${service.id}`)
        : L(`Created service ${service.id}`, `已创建后台服务 ${service.id}`),
      tone: "success",
    });
    return res;
  };

  const deleteManagedService = async (
    serviceId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("services.remove", { workspaceId: wsId, serviceId });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyServicesMutationResult(res);
      void refreshSecrets(wsId);
    }
    pushToast({
      title: L(`Deleted service ${serviceId}`, `已删除后台服务 ${serviceId}`),
      tone: "info",
    });
    return res;
  };

  const toggleManagedService = async (
    serviceId: string,
    enabled: boolean,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("services.toggle", {
      workspaceId: wsId,
      serviceId,
      enabled,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyServicesMutationResult(res);
    }
    pushToast({
      title: enabled
        ? L(`Enabled auto-start for ${serviceId}`, `已开启 ${serviceId} 随应用启动`)
        : L(`Disabled auto-start for ${serviceId}`, `已关闭 ${serviceId} 随应用启动`),
      tone: "info",
    });
    return res;
  };

  const runServiceLifecycle = async (
    serviceId: string,
    action: "start" | "stop" | "restart",
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("services.lifecycle", {
      workspaceId: wsId,
      serviceId,
      action,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      serviceStatuses.update((prev) =>
        prev.map((s) => (s.id === serviceId && s.workspace_id === wsId ? res.status : s)),
      );
    }
    return res.status;
  };

  const refreshNetworks = async () => {
    const res = await deps.daemon.call("system.networksOverview");
    batch(() => {
      networksOverview.set(res);
      networksYamlDraft.set(res.raw_yaml ?? "");
    });
    return res;
  };

  const afterNetworksMutation = () => {
    void refreshSchedules();
    const wsId = untracked(deps.getActiveWorkspaceId);
    if (wsId && deps.onWorkflowsNeedRefresh) void deps.onWorkflowsNeedRefresh(wsId);
    void refreshOverviewProblems();
  };

  const saveNetworksYaml = async (rawYaml: string) => {
    const res = await deps.daemon.call("system.networksSaveYaml", { rawYaml });
    batch(() => {
      networksOverview.set(res);
      networksYamlDraft.set(res.raw_yaml ?? "");
    });
    afterNetworksMutation();
    pushToast({
      title: L("Saved config/networks.yaml", "已保存全局网络配置 networks.yaml"),
      tone: "success",
    });
    return res;
  };

  const upsertNetworkProfile = async (req: {
    previousName?: string | null;
    name: string;
    label?: string | null;
    cidrs: string[];
    probes: string[];
    exclude_vpn: boolean;
  }) => {
    const res = await deps.daemon.call("system.networksUpsert", req);
    batch(() => {
      networksOverview.set(res);
      networksYamlDraft.set(res.raw_yaml ?? "");
    });
    afterNetworksMutation();
    pushToast({
      title: req.previousName
        ? L(`Updated network "${req.name}"`, `已更新网络档案“${req.name}”`)
        : L(`Added network "${req.name}"`, `已添加网络档案“${req.name}”`),
      tone: "success",
    });
    return res;
  };

  const deleteNetworkProfile = async (name: string) => {
    const res = await deps.daemon.call("system.networksDelete", { name });
    batch(() => {
      networksOverview.set(res);
      networksYamlDraft.set(res.raw_yaml ?? "");
    });
    afterNetworksMutation();
    pushToast({
      title: L(`Deleted network "${name}"`, `已删除网络档案“${name}”`),
      tone: "info",
    });
    return res;
  };

  const testNetworkProfile = async (req: {
    name?: string | null;
    profile?: NetworkProfileEntry | null;
  }): Promise<NetworkProfileTestResult> => {
    return await deps.daemon.call("system.networksTest", req);
  };

  const refreshSecrets = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return [];
    const res = await deps.daemon.call("workspaces.secretsList", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res.secrets ?? [];
    secrets.set(res.secrets ?? []);
    return res.secrets ?? [];
  };

  const saveSecret = async (key: string, value?: string, remark?: string) => {
    await deps.daemon.call("system.secretsSave", { key, value, remark });
    await refreshSecrets(untracked(deps.getActiveWorkspaceId));
    pushToast({
      title:
        value !== undefined && value.length > 0
          ? L(`Stored ${key} in secure store`, `已将 ${key} 存入安全凭据库`)
          : L(`Updated remark for ${key}`, `已更新 ${key} 备注`),
      tone: "success",
    });
  };

  const removeSecret = async (key: string) => {
    await deps.daemon.call("system.secretsDelete", { key });
    await refreshSecrets(untracked(deps.getActiveWorkspaceId));
    pushToast({
      title: L(`Cleared ${key}`, `已清除 ${key}`),
      tone: "info",
    });
  };

  const refreshTools = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
    includeRaw = true,
  ) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("tools.overview", { workspaceId: wsId, includeRaw });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    applyToolsOverview(res);
    return res;
  };

  const loadToolsRawFile = async (
    file: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("tools.rawGet", { workspaceId: wsId, file });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    batch(() => {
      selectedToolsFile.set(res.file);
      toolsYamlDraft.set(res.raw_yaml);
    });
    return res;
  };

  const saveToolsYaml = async (
    rawYaml: string,
    file?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("tools.saveYaml", {
      workspaceId: wsId,
      rawYaml,
      file: file ?? untracked(selectedToolsFile),
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L("Reloaded tools & connections", "已重载工具与连接"),
      tone: "success",
    });
    return res;
  };

  const saveSandboxAllowedHosts = async (
    allowedHosts: string[],
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("tools.saveSandboxNetwork", {
      workspaceId: wsId,
      allowedHosts,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L("Updated sandbox HTTP allowlist", "已更新沙箱 HTTP 域名白名单"),
      tone: "success",
    });
    return res;
  };

  const upsertTool = async (
    tool: ToolConfig,
    originalName?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("tools.upsert", {
      workspaceId: wsId,
      tool,
      originalName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: originalName
        ? L(`Updated tool ${tool.name}`, `已更新工具 ${tool.name}`)
        : L(`Added tool ${tool.name}`, `已添加工具 ${tool.name}`),
      tone: "success",
    });
    return res;
  };

  const deleteTool = async (
    toolName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("tools.remove", { workspaceId: wsId, toolName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L(`Removed tool ${toolName}`, `已删除工具 ${toolName}`),
      tone: "info",
    });
    return res;
  };

  const testToolExecution = async (
    toolName: string,
    args: unknown,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<ToolTestResult> => {
    return await deps.daemon.call("tools.test", { workspaceId: wsId, toolName, args });
  };

  const upsertMcpServer = async (
    server: McpServerConfig,
    originalName?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("mcp.upsert", {
      workspaceId: wsId,
      server,
      originalName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: originalName
        ? L(`Updated MCP server ${server.name}`, `已更新 MCP 服务 ${server.name}`)
        : L(`Added MCP server ${server.name}`, `已添加 MCP 服务 ${server.name}`),
      tone: "success",
    });
    return res;
  };

  const deleteMcpServer = async (
    serverName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("mcp.remove", { workspaceId: wsId, serverName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L(`Removed MCP server ${serverName}`, `已删除 MCP 服务 ${serverName}`),
      tone: "info",
    });
    return res;
  };

  const reconnectMcpServer = async (
    serverName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("mcp.reconnect", { workspaceId: wsId, serverName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      batch(() => {
        mcpServers.set(res.mcp_servers ?? []);
        tools.set(res.tools ?? []);
      });
    }
    pushToast({
      title: L(`Reconnected MCP server ${serverName}`, `已重连 MCP 服务 ${serverName}`),
      tone: "info",
    });
    return res;
  };

  const upsertA2aPeer = async (
    peer: A2aPeerConfig,
    originalName?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("a2a.upsert", {
      workspaceId: wsId,
      peer,
      originalName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshSecrets(wsId);
    }
    pushToast({
      title: originalName
        ? L(`Updated A2A peer ${peer.name}`, `已更新 A2A 对等节点 ${peer.name}`)
        : L(`Added A2A peer ${peer.name}`, `已添加 A2A 对等节点 ${peer.name}`),
      tone: "success",
    });
    return res;
  };

  const deleteA2aPeer = async (
    peerName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("a2a.remove", { workspaceId: wsId, peerName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyToolsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshSecrets(wsId);
    }
    pushToast({
      title: L(`Removed A2A peer ${peerName}`, `已删除 A2A 对等节点 ${peerName}`),
      tone: "info",
    });
    return res;
  };

  const refreshA2aPeer = async (
    peerName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("a2a.refresh", { workspaceId: wsId, peerName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      batch(() => {
        a2aPeers.set(res.a2a_peers ?? []);
        tools.set(res.tools ?? []);
      });
    }
    const ok = res.peer?.state === "connected";
    pushToast({
      title: ok
        ? L(`Refreshed A2A peer ${peerName}`, `已刷新 A2A 节点 ${peerName}`)
        : L(
            `A2A peer ${peerName} is ${res.peer?.state ?? "offline"}`,
            `A2A 节点 ${peerName} 状态：${res.peer?.state ?? "offline"}`,
          ),
      description: res.peer?.error ?? undefined,
      tone: ok ? "info" : "warning",
    });
    return res;
  };

  const refreshModels = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("models.overview", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    applyModelsOverview(res);
    return res;
  };

  const saveModelsYaml = async (
    rawYaml: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("models.saveYaml", { workspaceId: wsId, rawYaml });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyModelsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshSecrets(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L("Saved models.yaml", "已保存 models.yaml"),
      tone: "success",
    });
    return res;
  };

  const setDefaultModel = async (
    modelName: string | null,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("models.setDefault", { workspaceId: wsId, modelName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyModelsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: modelName
        ? L(`Default model set to ${modelName}`, `已将 ${modelName} 设为默认模型`)
        : L("Cleared workspace default model", "已清除工作区默认模型"),
      tone: "success",
    });
    return res;
  };

  const upsertModel = async (
    model: ModelConfig,
    originalName?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("models.upsert", {
      workspaceId: wsId,
      model,
      originalName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyModelsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshSecrets(wsId);
      void refreshHealth();
    }
    pushToast({
      title: originalName
        ? L(`Updated model ${model.name}`, `已更新模型 ${model.name}`)
        : L(`Added model ${model.name}`, `已添加模型 ${model.name}`),
      tone: "success",
    });
    return res;
  };

  const deleteModel = async (
    modelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("models.remove", { workspaceId: wsId, modelName });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyModelsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: L(`Removed model ${modelName}`, `已删除模型 ${modelName}`),
      tone: "info",
    });
    return res;
  };

  const testModelConnectivity = async (
    modelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    return await deps.daemon.call("models.test", { workspaceId: wsId, modelName });
  };

  const afterConnectionMutation = async (wsId: string) => {
    await Promise.all([
      refreshTools(wsId),
      deps.onWorkflowsNeedRefresh ? deps.onWorkflowsNeedRefresh(wsId) : Promise.resolve(),
      refreshHealth(),
    ]);
  };

  const refreshConnections = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("connections.overview", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    applyConnectionsOverview(res, wsId);
    return res;
  };

  const saveConnectionsYaml = async (
    rawYaml: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("connections.saveYaml", { workspaceId: wsId, rawYaml });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyConnectionsOverview(res, wsId);
      await afterConnectionMutation(wsId);
    }
    pushToast({
      title: L("Saved connections.yaml", "已保存 connections.yaml"),
      tone: "success",
    });
    return res;
  };

  const upsertConnection = async (
    connection: ConnectionConfig,
    originalName?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("connections.upsert", {
      workspaceId: wsId,
      connection,
      originalName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyConnectionsOverview(res, wsId);
      await afterConnectionMutation(wsId);
    }
    pushToast({
      title: originalName
        ? L(`Updated connection ${connection.name}`, `已更新连接 ${connection.name}`)
        : L(`Added connection ${connection.name}`, `已添加连接 ${connection.name}`),
      tone: "success",
    });
    return res;
  };

  const deleteConnection = async (
    connectionName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("connections.remove", {
      workspaceId: wsId,
      connectionName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyConnectionsOverview(res, wsId);
      await afterConnectionMutation(wsId);
    }
    pushToast({
      title: L(`Removed connection ${connectionName}`, `已删除连接 ${connectionName}`),
      tone: "info",
    });
    return res;
  };

  const testWorkspaceConnection = async (
    connectionName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<ConnectionTestResult> => {
    return await deps.daemon.call("connections.test", { workspaceId: wsId, connectionName });
  };

  const introspectWorkspaceConnection = async (
    connectionName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<SqlIntrospectResponse> => {
    return await deps.daemon.call("connections.introspect", {
      workspaceId: wsId,
      connectionName,
    });
  };

  const fetchKnowledgeIndexStatus = async (
    connectionName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<KnowledgeIndexStatus> => {
    const status = await deps.daemon.call("connections.indexStatus", {
      workspaceId: wsId,
      connectionName,
    });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return status;
    knowledgeIndexByKey.update((prev) => ({ ...prev, [kbKey(wsId, connectionName)]: status }));
    return status;
  };

  const reindexKnowledgeConnection = async (
    connectionName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<KnowledgeIndexStatus> => {
    const status = await deps.daemon.call("connections.reindex", {
      workspaceId: wsId,
      connectionName,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      knowledgeIndexByKey.update((prev) => ({ ...prev, [kbKey(wsId, connectionName)]: status }));
    }
    pushToast({
      title: L(`Reindexed ${connectionName}`, `已重建 ${connectionName} 索引`),
      description: L(
        `${status.doc_count} docs · ${status.chunk_count} chunks`,
        `${status.doc_count} 篇文档 · ${status.chunk_count} 个分块`,
      ),
      tone: (status.failures?.length ?? 0) > 0 ? "warning" : "success",
    });
    return status;
  };

  const searchKnowledgePreview = async (
    connectionName: string,
    query: string,
    opts?: { top_k?: number; path_prefix?: string },
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<KnowledgeSearchResult> => {
    return await deps.daemon.call("connections.searchPreview", {
      workspaceId: wsId,
      connectionName,
      query,
      top_k: opts?.top_k,
      path_prefix: opts?.path_prefix,
    });
  };

  const upsertKnowledgeDocument = async (
    connectionName: string,
    doc: KnowledgeUpsertInput,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<KnowledgeUpsertResult> => {
    const res = await deps.daemon.call("connections.upsertDoc", {
      workspaceId: wsId,
      connectionName,
      doc,
    });
    const resolvedCount = res.resolved_feedback_count ?? 0;
    void fetchKnowledgeIndexStatus(connectionName, wsId).catch(() => {});
    pushToast({
      title: L(`Saved document ${res.doc_id}`, `已写入文档 ${res.doc_id}`),
      description:
        resolvedCount > 0
          ? L(
              `${res.chunks_indexed} chunk(s) indexed · ${resolvedCount} feedback resolved`,
              `已索引 ${res.chunks_indexed} 个分块 · 已解决 ${resolvedCount} 条反馈`,
            )
          : L(`${res.chunks_indexed} chunk(s) indexed`, `已索引 ${res.chunks_indexed} 个分块`),
      tone: "success",
    });
    return res;
  };

  const deleteKnowledgeDocument = async (
    connectionName: string,
    docId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<KnowledgeDeleteResult> => {
    const res = await deps.daemon.call("connections.deleteDoc", {
      workspaceId: wsId,
      connectionName,
      docId,
    });
    void fetchKnowledgeIndexStatus(connectionName, wsId).catch(() => {});
    pushToast({
      title: res.deleted
        ? L(`Deleted document ${docId}`, `已删除文档 ${docId}`)
        : L(`Document ${docId} not found`, `未找到文档 ${docId}`),
      tone: "info",
    });
    return res;
  };

  const refreshActors = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("workspaces.actorsGet", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    applyActorsOverview(res);
    return res;
  };

  const saveActorsGroups = async (
    groups: Record<string, string[]>,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("workspaces.actorsSave", {
      workspaceId: wsId,
      groups,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyActorsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
    }
    pushToast({
      title: L("Saved actor groups", "已保存执行主体分组"),
      tone: "success",
    });
    return res;
  };

  const saveActorsYaml = async (
    rawYaml: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("workspaces.actorsSave", {
      workspaceId: wsId,
      raw_yaml: rawYaml,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      applyActorsOverview(res);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
    }
    pushToast({
      title: L("Saved actors.yaml", "已保存 actors.yaml"),
      tone: "success",
    });
    return res;
  };

  const refreshWorkspaceConfig = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const cfg = await deps.daemon.call("workspaces.configGet", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return cfg;
    workspaceConfig.set(cfg);
    return cfg;
  };

  const saveWorkspaceConfig = async (
    patch: {
      timezone?: string | null;
      week_start?: WeekStart | null;
      default_token_budget?: WorkflowTokenBudget | null;
      kv_cache?: WorkspaceKvCacheConfigInput | null;
    },
    wsId: string = untracked(deps.getActiveWorkspaceId),
    toastTitle?: string,
  ) => {
    const cfg = await deps.daemon.call("workspaces.configSave", {
      workspaceId: wsId,
      ...patch,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      workspaceConfig.set(cfg);
      deps.onWorkspaceConfigSaved?.(wsId);
      if (deps.onWorkflowsNeedRefresh) await deps.onWorkflowsNeedRefresh(wsId);
      void refreshHealth();
    }
    pushToast({
      title: toastTitle ?? L("Saved workspace timezone & settings", "已保存工作区时区与设置"),
      tone: "success",
    });
    return cfg;
  };

  const testKvCacheConnection = async (req: {
    workspace_id?: string | null;
    backend: KvCacheBackend;
    redis_url: string;
    timeout_ms?: number;
  }): Promise<KvConnectionTestResult> => {
    return await deps.daemon.call("system.kvCacheTest", req);
  };

  const generateWorkspaceTypes = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<GeneratedTypesResult> => {
    const res = await deps.daemon.call("workspaces.generateTypes", { workspaceId: wsId });
    if (res.content) {
      deps.onMarkletEnvDtsGenerated?.(res.content);
    }
    pushToast({
      title: L("Generated editor types", "已生成编辑器类型声明"),
      description: res.path,
      tone: "success",
    });
    return res;
  };

  const spoolAttachment = async (dataUrl: string): Promise<SpooledAttachmentInfo> => {
    return await deps.daemon.call("attachments.spool", { dataUrl });
  };

  const fetchAttachmentPreview = async (filename: string): Promise<string> => {
    const cached = previewCache.get(filename);
    if (cached) return cached;
    const inflight = previewInflight.get(filename);
    if (inflight) return inflight;
    const promise = deps.daemon
      .call("attachments.preview", { filename })
      .then((res) => {
        if (!res.data_url) {
          throw new Error("Empty attachment preview payload");
        }
        if (previewCache.size >= 32) {
          const oldest = previewCache.keys().next().value;
          if (oldest) previewCache.delete(oldest);
        }
        previewCache.set(filename, res.data_url);
        return res.data_url;
      })
      .finally(() => {
        previewInflight.delete(filename);
      });
    previewInflight.set(filename, promise);
    return promise;
  };

  const resetWorkspaceScoped = () => {
    batch(() => {
      tools.set([]);
      mcpServers.set([]);
      a2aPeers.set([]);
      toolConfigs.set([]);
      mcpServerConfigs.set([]);
      a2aPeerConfigs.set([]);
      sandboxAllowedHosts.set([]);
      toolUsedBy.set({});
      mcpUsedBy.set({});
      a2aUsedBy.set({});
      toolConfigFiles.set(["config/tools.yaml"]);
      selectedToolsFile.set("config/tools.yaml");
      toolsYamlDraft.set("");
      models.set([]);
      defaultModel.set(null);
      modelsYamlDraft.set("");
      connections.set([]);
      connectionDiagnostics.set([]);
      connectionsYamlDraft.set("");
      knowledgeIndexByKey.set({});
      actorGroups.set({});
      actorsYamlDraft.set("");
      actorDiagnostics.set([]);
      workspaceConfig.set(null);
      secrets.set([]);
      schedules.set([]);
      serviceStatuses.set([]);
      servicesOverview.set({ raw_yaml: "" });
    });
  };

  return {
    // Accessors
    health: health as Accessor<DaemonHealth | null>,
    nodeIdentity: nodeIdentity as Accessor<NodeIdentityInfo | null>,
    storageStats: storageStats as Accessor<StorageStatsOverview | null>,
    statsOverview: statsOverview as Accessor<StatsOverview | null>,
    statsRange: statsRange as Accessor<StatsRange>,
    statsScope: statsScope as Accessor<StatsScope>,
    statsLoading: statsLoading as Accessor<boolean>,
    overviewProblems: overviewProblems as Accessor<OverviewProblemsResponse | null>,
    overviewSince: overviewSince as Accessor<OverviewSinceResponse | null>,
    overviewFocusTarget,
    setOverviewFocusTarget: (target: string | null) => overviewFocusTarget.set(target),

    schedules: schedules as Accessor<ScheduleStatusItem[]>,
    schedulesYamlDraft,
    setSchedulesYamlDraft: (v: string) => schedulesYamlDraft.set(v),
    servicesOverview: servicesOverview as Accessor<ManagedServicesOverview>,
    serviceStatuses: serviceStatuses as Accessor<ManagedServiceStatus[]>,
    setServiceStatuses: (next: ManagedServiceStatus[]) => serviceStatuses.set(next),
    networksOverview: networksOverview as Accessor<NetworksOverview | null>,
    networksYamlDraft,
    setNetworksYamlDraft: (v: string) => networksYamlDraft.set(v),
    secrets: secrets as Accessor<SecretInfo[]>,

    tools: tools as Accessor<UnifiedToolInfo[]>,
    mcpServers: mcpServers as Accessor<McpServerStatus[]>,
    setMcpServers: (next: McpServerStatus[]) => mcpServers.set(next),
    a2aPeers: a2aPeers as Accessor<A2aPeerStatus[]>,
    setA2aPeers: (next: A2aPeerStatus[]) => a2aPeers.set(next),
    toolConfigs: toolConfigs as Accessor<ToolConfig[]>,
    mcpServerConfigs: mcpServerConfigs as Accessor<McpServerConfig[]>,
    a2aPeerConfigs: a2aPeerConfigs as Accessor<A2aPeerConfig[]>,
    sandboxAllowedHosts: sandboxAllowedHosts as Accessor<string[]>,
    toolUsedBy: toolUsedBy as Accessor<Record<string, string[]>>,
    mcpUsedBy: mcpUsedBy as Accessor<Record<string, string[]>>,
    a2aUsedBy: a2aUsedBy as Accessor<Record<string, string[]>>,
    toolConfigFiles: toolConfigFiles as Accessor<string[]>,
    selectedToolsFile: selectedToolsFile as Accessor<string>,
    toolsYamlDraft,
    setToolsYamlDraft: (v: string) => toolsYamlDraft.set(v),
    toolsTab: toolsTab as Accessor<ToolsTab>,
    setToolsTab: (tab: ToolsTab) => toolsTab.set(tab),

    models: models as Accessor<ModelConfig[]>,
    defaultModel: defaultModel as Accessor<string | null>,
    modelsYamlDraft,
    setModelsYamlDraft: (v: string) => modelsYamlDraft.set(v),

    connections: connections as Accessor<ConnectionConfig[]>,
    connectionDiagnostics: connectionDiagnostics as Accessor<ConnectionConfigDiagnostic[]>,
    connectionsYamlDraft,
    setConnectionsYamlDraft: (v: string) => connectionsYamlDraft.set(v),
    getKnowledgeIndexStatusFor: (connectionName: string, wsId = deps.getActiveWorkspaceId()) =>
      knowledgeIndexByKey()[kbKey(wsId, connectionName)] ?? null,

    actorGroups: actorGroups as Accessor<Record<string, string[]>>,
    actorsYamlDraft,
    setActorsYamlDraft: (v: string) => actorsYamlDraft.set(v),
    actorDiagnostics: actorDiagnostics as Accessor<ActorsConfigDiagnostic[]>,
    workspaceConfig: workspaceConfig as Accessor<WorkspaceTimeConfig | null>,

    // Problem workflow count helper shared with Sidebar/Tray
    sidebarProblemWorkflowCount: computed(() => overviewProblems()?.problems?.length ?? 0),

    // Mutations
    setHealthDirect: (h: DaemonHealth | null) => health.set(h),
    refreshHealth,
    refreshNodeIdentity,
    refreshStorageStats,
    cleanupStorage,
    refreshStats,
    setStatsRange,
    setStatsScope,
    setStatsRangeSignalDirect: (range: StatsRange) => statsRange.set(range),
    setStatsScopeSignalDirect: (scope: StatsScope) => statsScope.set(scope),
    refreshOverviewProblems,
    refreshOverviewSince,
    refreshSchedules,
    previewSchedule,
    saveSchedulesYaml,
    refreshServices,
    saveServicesYaml,
    upsertManagedService,
    deleteManagedService,
    toggleManagedService,
    startManagedService: (id: string, wsId?: string) => runServiceLifecycle(id, "start", wsId),
    stopManagedService: (id: string, wsId?: string) => runServiceLifecycle(id, "stop", wsId),
    restartManagedService: (id: string, wsId?: string) => runServiceLifecycle(id, "restart", wsId),
    refreshNetworks,
    saveNetworksYaml,
    upsertNetworkProfile,
    deleteNetworkProfile,
    testNetworkProfile,
    refreshSecrets,
    saveSecret,
    removeSecret,
    refreshTools,
    loadToolsRawFile,
    saveToolsYaml,
    saveSandboxAllowedHosts,
    upsertTool,
    deleteTool,
    testToolExecution,
    upsertMcpServer,
    deleteMcpServer,
    reconnectMcpServer,
    upsertA2aPeer,
    deleteA2aPeer,
    refreshA2aPeer,
    refreshModels,
    saveModelsYaml,
    setDefaultModel,
    upsertModel,
    deleteModel,
    testModelConnectivity,
    refreshConnections,
    saveConnectionsYaml,
    upsertConnection,
    deleteConnection,
    testWorkspaceConnection,
    introspectWorkspaceConnection,
    fetchKnowledgeIndexStatus,
    reindexKnowledgeConnection,
    searchKnowledgePreview,
    upsertKnowledgeDocument,
    deleteKnowledgeDocument,
    refreshActors,
    saveActorsGroups,
    saveActorsYaml,
    refreshWorkspaceConfig,
    saveWorkspaceConfig,
    testKvCacheConnection,
    generateWorkspaceTypes,
    spoolAttachment,
    fetchAttachmentPreview,
    resetWorkspaceScoped,
    dispose: () => {
      previewCache.clear();
      previewInflight.clear();
    },
  };
}
