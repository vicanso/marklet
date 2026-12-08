import { batch } from "nsh";
import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { refreshKnowledgeGaps } from "./evalsAndFeedbackSlice";
import { refreshTools } from "./registrySlice";
import { refreshHealth, refreshSchedules } from "./schedulesAndSystemSlice";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  ActorsOverviewResponse,
  ConnectionConfig,
  ConnectionsOverviewResponse,
  ConnectionTestResult,
  GeneratedTypesResult,
  KnowledgeDeleteResult,
  KnowledgeIndexStatus,
  KnowledgeSearchResult,
  KnowledgeUpsertInput,
  KnowledgeUpsertResult,
  KvCacheBackend,
  KvConnectionTestResult,
  SqlIntrospectResponse,
  WeekStart,
  WorkflowTokenBudget,
  WorkspaceKvCacheConfigInput,
  WorkspaceTimeConfig,
} from "./types";
import { refreshActiveWorkflowDiagnostics, refreshWorkflows } from "./workflowsAndTestsSlice";

function knowledgeStatusKey(workspaceId: string, connectionName: string): string {
  return `${workspaceId}:${connectionName}`;
}

function setKnowledgeStatusCache(
  workspaceId: string,
  connectionName: string,
  status: KnowledgeIndexStatus,
) {
  const key = knowledgeStatusKey(workspaceId, connectionName);
  storeSignals.knowledgeIndexStatuses.update((prev) => ({
    ...prev,
    [key]: status,
  }));
}

async function refreshAllKnowledgeStatuses(
  connections: ConnectionConfig[],
  workspaceId: string,
) {
  const kbConns = connections.filter((c) => c.kind === "knowledge");
  if (kbConns.length === 0) return;
  await Promise.allSettled(
    kbConns.map((c) => fetchKnowledgeIndexStatus(c.name, workspaceId)),
  );
}

function applyConnectionsOverview(res: ConnectionsOverviewResponse, workspaceId: string) {
  batch(() => {
    storeSignals.connections.set(res.connections ?? []);
    storeSignals.connectionDiagnostics.set(res.diagnostics ?? []);
    storeSignals.connectionFiles.set(
      res.files && res.files.length > 0 ? res.files : ["config/connections.yaml"],
    );
    storeSignals.connectionsYamlDraft.set(res.raw_yaml ?? "");
  });
  void refreshAllKnowledgeStatuses(res.connections ?? [], workspaceId);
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
  applyConnectionsOverview(res, workspaceId);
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
  applyConnectionsOverview(res, workspaceId);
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
  applyConnectionsOverview(res, workspaceId);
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
  applyConnectionsOverview(res, workspaceId);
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

export async function fetchKnowledgeIndexStatus(
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<KnowledgeIndexStatus> {
  const status = await apiJson<KnowledgeIndexStatus>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/index-status`,
  );
  setKnowledgeStatusCache(workspaceId, connectionName, status);
  return status;
}

export async function reindexKnowledgeConnection(
  connectionName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<KnowledgeIndexStatus> {
  const status = await apiJson<KnowledgeIndexStatus>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/reindex`,
  );
  setKnowledgeStatusCache(workspaceId, connectionName, status);
  pushToast({
    title: L(`Reindexed ${connectionName}`, `已重建 ${connectionName} 索引`),
    description: L(
      `${status.doc_count} docs · ${status.chunk_count} chunks`,
      `${status.doc_count} 篇文档 · ${status.chunk_count} 个分块`,
    ),
    tone: status.failures.length > 0 ? "warning" : "success",
  });
  return status;
}

export async function searchKnowledgePreview(
  connectionName: string,
  params: { query: string; top_k?: number; path_prefix?: string },
  workspaceId: string = getActiveWorkspaceId(),
): Promise<KnowledgeSearchResult> {
  return apiJson<KnowledgeSearchResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/search-preview`,
    params,
  );
}

export async function upsertKnowledgeDocument(
  connectionName: string,
  doc: KnowledgeUpsertInput,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<KnowledgeUpsertResult> {
  const res = await apiJson<KnowledgeUpsertResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/documents`,
    doc,
  );
  void fetchKnowledgeIndexStatus(connectionName, workspaceId).catch(() => {});
  if (doc.resolve_gap_key || (doc.feedback_ids?.length ?? 0) > 0) {
    void refreshKnowledgeGaps(workspaceId).catch(() => {});
  }
  const resolvedCount = res.resolved_feedback_count ?? 0;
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
}

export async function deleteKnowledgeDocument(
  connectionName: string,
  docId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<KnowledgeDeleteResult> {
  const res = await apiJson<KnowledgeDeleteResult>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connectionName)}/documents/${encodeURIComponent(docId)}`,
  );
  void fetchKnowledgeIndexStatus(connectionName, workspaceId).catch(() => {});
  pushToast({
    title: res.deleted
      ? L(`Deleted document ${docId}`, `已删除文档 ${docId}`)
      : L(`Document ${docId} not found`, `未找到文档 ${docId}`),
    tone: "info",
  });
  return res;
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
  update: {
    timezone?: string | null;
    week_start?: WeekStart | null;
    default_token_budget?: WorkflowTokenBudget | null;
    kv_cache?: WorkspaceKvCacheConfigInput | null;
  },
  workspaceId: string = getActiveWorkspaceId(),
  toastTitle?: string,
): Promise<WorkspaceTimeConfig> {
  const res = await apiJson<WorkspaceTimeConfig>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workspace-config`,
    update,
  );
  storeSignals.workspaceConfig.set(res);
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshSchedules(workspaceId),
    refreshHealth(),
  ]);
  pushToast({
    title: toastTitle ?? L("Saved workspace timezone & settings", "已保存工作区时区与设置"),
    tone: "success",
  });
  return res;
}

export async function testKvCacheConnection(body: {
  workspace_id?: string | null;
  backend: KvCacheBackend;
  redis_url: string;
  timeout_ms?: number;
}): Promise<KvConnectionTestResult> {
  return await apiJson<KvConnectionTestResult>("POST", "/api/v1/kv-cache/test", body);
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
