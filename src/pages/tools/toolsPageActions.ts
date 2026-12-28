import { L } from "../../lib/i18n";
import type { ToolTestResult, UnifiedToolInfo, UnifiedToolSource } from "../../store/types";
import type { WorkbenchStore } from "../../store/workbenchStore";
import { confirmDestructiveAction, pushToast } from "../../ui";
import {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  parseFormArgs,
  sourceLabel,
} from "./toolRegistryUtils";

export type ToolsRegistryFilter = "all" | "builtin" | "custom" | "connection" | "mcp" | "a2a";

export function buildInitialToolTestDraft(schema: unknown): {
  formValues: Record<string, string>;
  rawJson: string;
} {
  const fields = extractSchemaFields(schema);
  const formValues = initialFormValues(fields);
  return {
    formValues,
    rawJson: JSON.stringify(buildArgsFromForm(fields, formValues), null, 2),
  };
}

export function classifyToolSource(src: UnifiedToolSource): Exclude<ToolsRegistryFilter, "all"> {
  if (src === "builtin") return "builtin";
  if (typeof src === "object" && src) {
    if ("connection" in src) return "connection";
    if ("mcp" in src) return "mcp";
    if ("a2a" in src) return "a2a";
  }
  return "custom";
}

export function filterWorkspaceTools(
  allTools: UnifiedToolInfo[],
  mode: ToolsRegistryFilter | string,
  searchQuery: string,
) {
  const q = searchQuery.trim().toLowerCase();
  const matches = (t: UnifiedToolInfo) =>
    !q ||
    t.name.toLowerCase().includes(q) ||
    (t.display_name ?? "").toLowerCase().includes(q) ||
    t.description.toLowerCase().includes(q) ||
    sourceLabel(t.source).toLowerCase().includes(q);

  const allCount = allTools.length;
  const builtinAll = allTools.filter((t) => isBuiltinToolSource(t.source));
  const nonBuiltinAll = allTools.filter((t) => !isBuiltinToolSource(t.source));
  const builtinCount = builtinAll.length;
  const customCount = nonBuiltinAll.filter((t) => classifyToolSource(t.source) === "custom").length;
  const connectionCount = nonBuiltinAll.filter(
    (t) => classifyToolSource(t.source) === "connection",
  ).length;
  const mcpCount = nonBuiltinAll.filter((t) => classifyToolSource(t.source) === "mcp").length;
  const a2aCount = nonBuiltinAll.filter((t) => classifyToolSource(t.source) === "a2a").length;

  const builtinTools =
    mode === "all" || mode === "builtin" ? builtinAll.filter(matches) : [];
  const filteredTools =
    mode === "builtin"
      ? []
      : nonBuiltinAll.filter((t) => {
          if (mode === "custom" && classifyToolSource(t.source) !== "custom") return false;
          if (mode === "connection" && classifyToolSource(t.source) !== "connection") return false;
          if (mode === "mcp" && classifyToolSource(t.source) !== "mcp") return false;
          if (mode === "a2a" && classifyToolSource(t.source) !== "a2a") return false;
          return matches(t);
        });

  return {
    allCount,
    builtinCount,
    customCount,
    connectionCount,
    mcpCount,
    a2aCount,
    builtinTools,
    filteredTools,
  };
}

export function convertToolTestInputs(
  nextMode: "form" | "json",
  schema: unknown,
  formValues: Record<string, string>,
  rawJson: string,
): { formValues: Record<string, string>; rawJson: string } {
  const fields = extractSchemaFields(schema);
  if (nextMode === "json") {
    return {
      formValues,
      rawJson: JSON.stringify(buildArgsFromForm(fields, formValues), null, 2),
    };
  }
  try {
    const parsed = JSON.parse(rawJson) as Record<string, unknown>;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      const next: Record<string, string> = {};
      for (const f of fields) {
        const v = parsed[f.name];
        next[f.name] = v === undefined || v === null ? "" : typeof v === "string" ? v : JSON.stringify(v);
      }
      return { formValues: next, rawJson };
    }
  } catch {
    // keep current form values if raw JSON is malformed
  }
  return { formValues, rawJson };
}

export async function confirmAndDeleteConnection(
  store: WorkbenchStore,
  name: string,
): Promise<boolean> {
  const confirmed = await confirmDestructiveAction({
    title: L(`Remove connection "${name}"?`, `删除连接“${name}”？`),
    description: L(
      "Removes this connection from config/connections.yaml immediately.",
      "将从 config/connections.yaml 中移除该连接。",
    ),
    confirmLabel: L("Remove", "移除"),
  });
  if (!confirmed) return false;
  try {
    await store.catalog.deleteConnection(name);
    return true;
  } catch (err) {
    pushToast({
      title: L(`Failed to delete connection ${name}`, `删除连接 ${name} 失败`),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

export async function confirmAndDeleteTool(
  store: WorkbenchStore,
  toolName: string,
): Promise<boolean> {
  const confirmed = await confirmDestructiveAction({
    title: L(`Delete tool "${toolName}"?`, `删除工具“${toolName}”？`),
    description: L(
      "Removes this tool from config/tools.yaml immediately.",
      "将从 config/tools.yaml 中移除该工具配置，并立即生效。",
    ),
    confirmLabel: L("Delete", "删除"),
  });
  if (!confirmed) return false;
  try {
    await store.catalog.deleteTool(toolName);
    return true;
  } catch (err) {
    pushToast({
      title: L(`Failed to delete ${toolName}`, `删除工具 ${toolName} 失败`),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

export async function confirmAndDeleteMcp(
  store: WorkbenchStore,
  serverName: string,
): Promise<boolean> {
  const confirmed = await confirmDestructiveAction({
    title: L(`Remove MCP server "${serverName}"?`, `删除 MCP 服务“${serverName}”？`),
    description: L(
      "Disconnects this server and removes it from config/tools.yaml.",
      "将断开连接并从 config/tools.yaml 中移除该服务。",
    ),
    confirmLabel: L("Remove", "移除"),
  });
  if (!confirmed) return false;
  try {
    await store.catalog.deleteMcpServer(serverName);
    return true;
  } catch (err) {
    pushToast({
      title: L(`Failed to remove ${serverName}`, `删除 MCP 服务 ${serverName} 失败`),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

export async function confirmAndDeleteService(
  store: WorkbenchStore,
  serviceId: string,
): Promise<boolean> {
  const confirmed = await confirmDestructiveAction({
    title: L(`Delete background service "${serviceId}"?`, `删除后台服务“${serviceId}”？`),
    description: L(
      "Stops any running process for this service immediately and removes it from config/schedules.yaml.",
      "将立即停止该服务的运行进程组，并从 config/schedules.yaml 中移除配置。",
    ),
    confirmLabel: L("Delete", "删除"),
  });
  if (!confirmed) return false;
  try {
    await store.catalog.deleteManagedService(serviceId);
    return true;
  } catch (err) {
    pushToast({
      title: L("Failed to delete service", "删除服务失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

export async function updateMcpToolApproval(
  store: WorkbenchStore,
  serverName: string,
  fullToolName: string,
  requireApproval: boolean,
): Promise<void> {
  const cfg = store.catalog.mcpServerConfigs().find((s) => s.name === serverName);
  if (!cfg) {
    pushToast({
      title: L(`MCP server "${serverName}" config not found`, `未找到 MCP 服务 ${serverName} 的配置`),
      tone: "danger",
    });
    return;
  }
  const shortName = fullToolName.startsWith(`${serverName}.`)
    ? fullToolName.slice(serverName.length + 1)
    : fullToolName;
  const existing = (cfg.require_approval_tools ?? []).filter(
    (n) => n !== shortName && n !== fullToolName,
  );
  await store.catalog.upsertMcpServer(
    { ...cfg, require_approval_tools: requireApproval ? [...existing, shortName] : existing },
    cfg.name,
  );
}

export async function confirmAndDeleteA2aPeer(
  store: WorkbenchStore,
  peerName: string,
): Promise<boolean> {
  const confirmed = await confirmDestructiveAction({
    title: L(`Remove A2A peer "${peerName}"?`, `删除 A2A 节点“${peerName}”？`),
    description: L(
      "Removes this peer and its registered skills from config/tools.yaml.",
      "将从 config/tools.yaml 中移除该节点及其注册技能。",
    ),
    confirmLabel: L("Remove", "移除"),
  });
  if (!confirmed) return false;
  try {
    await store.catalog.deleteA2aPeer(peerName);
    return true;
  } catch (err) {
    pushToast({
      title: L(`Failed to remove ${peerName}`, `删除 A2A 节点 ${peerName} 失败`),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

export async function updateA2aToolApproval(
  store: WorkbenchStore,
  peerName: string,
  fullToolName: string,
  requireApproval: boolean,
): Promise<void> {
  const cfg = store.catalog.a2aPeerConfigs().find((p) => p.name === peerName);
  if (!cfg) {
    pushToast({
      title: L(`A2A peer "${peerName}" config not found`, `未找到 A2A 节点 ${peerName} 的配置`),
      tone: "danger",
    });
    return;
  }
  const shortName = fullToolName.startsWith(`${peerName}.`)
    ? fullToolName.slice(peerName.length + 1)
    : fullToolName;
  const existing = (cfg.require_approval_skills ?? []).filter(
    (n) => n !== shortName && n !== fullToolName,
  );
  await store.catalog.upsertA2aPeer(
    { ...cfg, require_approval_skills: requireApproval ? [...existing, shortName] : existing },
    cfg.name,
  );
}

export async function executeToolTestWithInput(
  store: WorkbenchStore,
  opts: {
    toolName: string;
    schema: unknown;
    mode: "form" | "json";
    rawJson: string;
    formValues: Record<string, string>;
  },
): Promise<ToolTestResult | null> {
  const fields = extractSchemaFields(opts.schema);
  let args: unknown;
  if (opts.mode === "json") {
    try {
      args = JSON.parse(opts.rawJson);
    } catch (err) {
      pushToast({
        title: L("Invalid test arguments JSON", "测试参数 JSON 格式无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
      return null;
    }
  } else {
    const parsed = parseFormArgs(fields, opts.formValues);
    if (parsed.invalidField) {
      pushToast({
        title:
          parsed.invalidField.kind === "array"
            ? L(
                `Invalid JSON array for parameter ${parsed.invalidField.name}`,
                `参数 ${parsed.invalidField.name} 必须是有效的 JSON 数组`,
              )
            : L(
                `Invalid JSON object for parameter ${parsed.invalidField.name}`,
                `参数 ${parsed.invalidField.name} 必须是有效的 JSON 对象`,
              ),
        tone: "danger",
      });
      return null;
    }
    args = parsed.args;
  }

  try {
    return await store.catalog.testToolExecution(opts.toolName, args);
  } catch (err) {
    return {
      ok: false,
      output: err instanceof Error ? err.message : String(err),
      latency_ms: 0,
    };
  }
}
