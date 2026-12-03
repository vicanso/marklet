import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { refreshTools } from "./registrySlice";
import { refreshHealth } from "./schedulesAndSystemSlice";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  ActorsOverviewResponse,
  ConnectionConfig,
  ConnectionsOverviewResponse,
  ConnectionTestResult,
  GeneratedTypesResult,
  SqlIntrospectResponse,
  WeekStart,
  WorkspaceTimeConfig,
} from "./types";
import { refreshActiveWorkflowDiagnostics, refreshWorkflows } from "./workflowsAndTestsSlice";

function applyConnectionsOverview(res: ConnectionsOverviewResponse) {
  storeSignals.connections.set(res.connections ?? []);
  storeSignals.connectionDiagnostics.set(res.diagnostics ?? []);
  storeSignals.connectionFiles.set(
    res.files && res.files.length > 0 ? res.files : ["config/connections.yaml"],
  );
  storeSignals.connectionsYamlDraft.set(res.raw_yaml ?? "");
}

async function afterConnectionMutation(workspaceId: string) {
  await Promise.all([
    refreshTools(workspaceId),
    refreshWorkflows(workspaceId),
    refreshActiveWorkflowDiagnostics(workspaceId),
    refreshHealth(),
  ]);
}

export async function refreshConnections(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<ConnectionsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections`,
  );
  applyConnectionsOverview(res);
}

export async function saveConnectionsYaml(
  rawYaml: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ConnectionsOverviewResponse>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections`,
    { raw_yaml: rawYaml },
  );
  applyConnectionsOverview(res);
  await afterConnectionMutation(workspaceId);
  pushToast({
    title: L("Saved connections.yaml", "已保存 connections.yaml"),
    tone: "success",
  });
}

export async function upsertConnection(
  connection: ConnectionConfig,
  originalName?: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ConnectionsOverviewResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/item`,
    { original_name: originalName || undefined, connection },
  );
  applyConnectionsOverview(res);
  await afterConnectionMutation(workspaceId);
  pushToast({
    title: originalName
      ? L(`Updated connection ${connection.name}`, `已更新连接 ${connection.name}`)
      : L(`Added connection ${connection.name}`, `已添加连接 ${connection.name}`),
    tone: "success",
  });
}

export async function deleteConnection(
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ConnectionsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/item/${encodeURIComponent(connectionName)}`,
  );
  applyConnectionsOverview(res);
  await afterConnectionMutation(workspaceId);
  pushToast({
    title: L(`Removed connection ${connectionName}`, `已删除连接 ${connectionName}`),
    tone: "info",
  });
}

export async function testWorkspaceConnection(
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ConnectionTestResult> {
  const startedAt = Date.now();
  const res = await apiJson<ConnectionTestResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/test`,
  );
  return {
    ...res,
    latency_ms: res.latency_ms ?? Math.max(0, Date.now() - startedAt),
  };
}

export async function introspectWorkspaceConnection(
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<SqlIntrospectResponse> {
  return apiJson<SqlIntrospectResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/introspect`,
  );
}

function applyActorsOverview(res: ActorsOverviewResponse) {
  storeSignals.actorGroups.set(res.groups ?? {});
  storeSignals.actorsYamlDraft.set(res.raw_yaml ?? "");
  storeSignals.actorDiagnostics.set(res.diagnostics ?? []);
}

export async function refreshActors(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ActorsOverviewResponse> {
  const res = await apiJson<ActorsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/actors`,
  );
  applyActorsOverview(res);
  return res;
}

export async function saveActorsGroups(
  groups: Record<string, string[]>,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ActorsOverviewResponse> {
  const res = await apiJson<ActorsOverviewResponse>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/actors`,
    { groups },
  );
  applyActorsOverview(res);
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshActiveWorkflowDiagnostics(workspaceId),
    refreshHealth(),
  ]);
  pushToast({
    title: L("Saved actor groups", "已保存执行主体分组"),
    tone: "success",
  });
  return res;
}

export async function saveActorsYaml(
  rawYaml: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ActorsOverviewResponse> {
  const res = await apiJson<ActorsOverviewResponse>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/actors`,
    { raw_yaml: rawYaml },
  );
  applyActorsOverview(res);
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshActiveWorkflowDiagnostics(workspaceId),
    refreshHealth(),
  ]);
  pushToast({
    title: L("Saved actors.yaml", "已保存 actors.yaml"),
    tone: "success",
  });
  return res;
}

export async function refreshWorkspaceConfig(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<WorkspaceTimeConfig>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workspace-config`,
  );
  storeSignals.workspaceConfig.set(res);
  return res;
}

export async function saveWorkspaceConfig(
  update: { timezone?: string | null; week_start?: WeekStart | null },
  workspaceId: string = getActiveWorkspaceId(),
): Promise<WorkspaceTimeConfig> {
  const res = await apiJson<WorkspaceTimeConfig>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workspace-config`,
    update,
  );
  storeSignals.workspaceConfig.set(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: L("Saved workspace timezone & calendar", "已保存工作区时区与周起始日"),
    tone: "success",
  });
  return res;
}

export async function generateWorkspaceTypes(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<GeneratedTypesResult> {
  const res = await apiJson<GeneratedTypesResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/types/generate`,
  );
  if (res.content) {
    storeSignals.markletEnvDts.set(res.content);
  }
  pushToast({
    title: L("Generated editor types", "已生成编辑器类型声明"),
    description: res.path,
    tone: "success",
  });
  return res;
}

export async function fetchMarkletEnvDts(forceRefresh = false): Promise<string> {
  if (!forceRefresh && storeSignals.markletEnvDts().trim()) {
    return storeSignals.markletEnvDts();
  }
  try {
    const res = await apiJson<{ content: string }>("GET", "/api/v1/types/marklet-env.d.ts");
    const content = res.content ?? "";
    if (content) {
      storeSignals.markletEnvDts.set(content);
    }
    return content;
  } catch {
    return storeSignals.markletEnvDts();
  }
}
