import { batch } from "nsh";
import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { refreshHealth, refreshSecrets } from "./schedulesAndSystemSlice";
import { apiJson, getActiveWorkspaceId, getSelectedToolsFile, storeSignals } from "./state";
import type {
  A2aPeerConfig,
  A2aPeerStatus,
  McpServerConfig,
  McpServerStatus,
  ModelConfig,
  ToolConfig,
  ToolTestResult,
  UnifiedToolInfo,
} from "./types";
import { refreshActiveWorkflowDiagnostics, refreshWorkflows } from "./workflowsAndTestsSlice";

interface ToolsOverviewResponse {
  tools: UnifiedToolInfo[];
  mcp_servers: McpServerStatus[];
  a2a_peers?: A2aPeerStatus[];
  tool_configs?: ToolConfig[];
  mcp_server_configs?: McpServerConfig[];
  a2a_peer_configs?: A2aPeerConfig[];
  sandbox_allowed_hosts?: string[];
  tool_used_by?: Record<string, string[]>;
  mcp_used_by?: Record<string, string[]>;
  a2a_used_by?: Record<string, string[]>;
  raw_yaml: string;
  files?: string[];
}

function applyToolsOverview(
  res: ToolsOverviewResponse,
  opts?: { includeRaw?: boolean; forceRaw?: boolean },
) {
  batch(() => {
    storeSignals.tools.set(res.tools);
    storeSignals.mcpServers.set(res.mcp_servers);
    storeSignals.a2aPeers.set(res.a2a_peers ?? []);
    if (res.tool_configs) storeSignals.toolConfigs.set(res.tool_configs);
    if (res.mcp_server_configs) storeSignals.mcpServerConfigs.set(res.mcp_server_configs);
    storeSignals.a2aPeerConfigs.set(res.a2a_peer_configs ?? []);
    storeSignals.sandboxAllowedHosts.set(res.sandbox_allowed_hosts ?? []);
    storeSignals.toolUsedBy.set(res.tool_used_by ?? {});
    storeSignals.mcpUsedBy.set(res.mcp_used_by ?? {});
    storeSignals.a2aUsedBy.set(res.a2a_used_by ?? {});
    const nextFiles = res.files && res.files.length > 0 ? res.files : ["config/tools.yaml"];
    storeSignals.toolConfigFiles.set(nextFiles);
    if (!nextFiles.includes(getSelectedToolsFile())) {
      storeSignals.selectedToolsFile.set(nextFiles[0] ?? "config/tools.yaml");
    }
    if (
      getSelectedToolsFile() === "config/tools.yaml" &&
      opts?.includeRaw !== false &&
      (opts?.forceRaw || storeSignals.toolsYamlDraft() !== "")
    ) {
      storeSignals.toolsYamlDraft.set(res.raw_yaml);
    }
  });
}

export async function refreshTools(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<ToolsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools?include_raw=false`,
  );
  const hasDraft = storeSignals.toolsYamlDraft() !== "";
  applyToolsOverview(res, { includeRaw: false });
  if (hasDraft) {
    await loadToolsRawFile(getSelectedToolsFile(), workspaceId);
  }
}

export async function loadToolsRawFile(
  file: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ file: string; raw_yaml: string }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/raw?file=${encodeURIComponent(file)}`,
  );
  storeSignals.selectedToolsFile.set(res.file);
  storeSignals.toolsYamlDraft.set(res.raw_yaml);
}

export async function saveToolsYaml(
  rawYaml: string,
  workspaceId: string = getActiveWorkspaceId(),
  file: string = getSelectedToolsFile(),
): Promise<void> {
  const targetFile = file || "config/tools.yaml";
  const url =
    targetFile === "config/tools.yaml"
      ? `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools`
      : `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/raw?file=${encodeURIComponent(targetFile)}`;
  const res = await apiJson<ToolsOverviewResponse>("PUT", url, { raw_yaml: rawYaml });
  storeSignals.selectedToolsFile.set(targetFile);
  applyToolsOverview(res, { forceRaw: targetFile === "config/tools.yaml" });
  if (targetFile !== "config/tools.yaml") {
    storeSignals.toolsYamlDraft.set(rawYaml);
  }
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({ title: L("Reloaded tools & connections", "已重载工具与连接"), tone: "success" });
}

export async function saveSandboxAllowedHosts(
  allowedHosts: string[],
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tools/sandbox-network`,
    { allowed_hosts: allowedHosts },
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: L("Updated sandbox HTTP allowlist", "已更新沙箱 HTTP 域名白名单"),
    tone: "success",
  });
}

export async function upsertTool(
  tool: ToolConfig,
  originalName?: string,
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ mcp_servers: McpServerStatus[]; tools: UnifiedToolInfo[] }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/mcp/${encodeURIComponent(serverName)}/reconnect`,
  );
  storeSignals.mcpServers.set(res.mcp_servers);
  storeSignals.tools.set(res.tools);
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

export async function upsertA2aPeer(
  peer: A2aPeerConfig,
  originalName?: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/a2a-peers`,
    {
      original_name: originalName,
      peer,
    },
  );
  applyToolsOverview(res);
  await Promise.all([
    refreshActiveWorkflowDiagnostics(workspaceId),
    refreshWorkflows(workspaceId),
    refreshSecrets(workspaceId),
  ]);
  pushToast({
    title: originalName
      ? L(`Updated A2A peer ${peer.name}`, `已更新 A2A 对等节点 ${peer.name}`)
      : L(`Added A2A peer ${peer.name}`, `已添加 A2A 对等节点 ${peer.name}`),
    tone: "success",
  });
}

export async function deleteA2aPeer(
  peerName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ToolsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/a2a-peers/${encodeURIComponent(peerName)}`,
  );
  applyToolsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshSecrets(workspaceId)]);
  pushToast({
    title: L(`Removed A2A peer ${peerName}`, `已删除 A2A 对等节点 ${peerName}`),
    tone: "info",
  });
}

export async function refreshA2aPeer(
  peerName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<A2aPeerStatus> {
  const res = await apiJson<{ peer: A2aPeerStatus; a2a_peers: A2aPeerStatus[]; tools: UnifiedToolInfo[] }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/a2a-peers/${encodeURIComponent(peerName)}/refresh`,
  );
  batch(() => {
    storeSignals.a2aPeers.set(res.a2a_peers);
    storeSignals.tools.set(res.tools);
  });
  await Promise.all([refreshActiveWorkflowDiagnostics(workspaceId), refreshWorkflows(workspaceId)]);
  const ok = res.peer.state === "connected";
  pushToast({
    title: ok
      ? L(`Refreshed A2A peer ${peerName}`, `已刷新 A2A 节点 ${peerName}`)
      : L(`A2A peer ${peerName} is ${res.peer.state}`, `A2A 节点 ${peerName} 状态：${res.peer.state}`),
    description: res.peer.error ?? undefined,
    tone: ok ? "info" : "warning",
  });
  return res.peer;
}

export async function testToolExecution(
  toolName: string,
  args: unknown,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ToolTestResult> {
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
  storeSignals.defaultModel.set(res.default ?? null);
  storeSignals.models.set(res.models);
  storeSignals.modelsYamlDraft.set(res.raw_yaml);
}

export async function refreshModels(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<ModelsOverviewResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models`,
  );
  applyModelsOverview(res);
}

export async function saveModelsYaml(
  rawYaml: string,
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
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
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<ModelsOverviewResponse>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/item/${encodeURIComponent(modelName)}`,
  );
  applyModelsOverview(res);
  await Promise.all([refreshWorkflows(workspaceId), refreshHealth()]);
  pushToast({
    title: L(`Removed model ${modelName}`, `已删除模型 ${modelName}`),
    tone: "info",
  });
}

export async function testModelConnectivity(
  modelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<{ ok: boolean; message: string }> {
  return apiJson(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/models/${encodeURIComponent(modelName)}/test`,
  );
}
