import { L } from "../../lib/i18n";
import {
  deleteConnection,
  deleteMcpServer,
  deleteTool,
  getMcpServerConfigs,
  testToolExecution,
  upsertMcpServer,
} from "../../store/appStore";
import type { ToolTestResult, UnifiedToolInfo, UnifiedToolSource } from "../../store/types";
import { confirmDestructiveAction, pushToast } from "../../ui";
import {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  parseFormArgs,
  sourceLabel,
} from "./toolRegistryUtils";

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

export function isLocalOrConnToolSource(src: UnifiedToolSource): boolean {
  return (
    src === "bash" ||
    src === "http" ||
    src === "builtin" ||
    (typeof src === "object" &&
      Boolean(src) &&
      ("ts" in src || "sql" in src || "connection" in src))
  );
}

export function filterWorkspaceTools(
  allTools: UnifiedToolInfo[],
  mode: string,
  searchQuery: string,
) {
  const q = searchQuery.trim().toLowerCase();
  const matches = (t: UnifiedToolInfo) =>
    !q ||
    t.name.toLowerCase().includes(q) ||
    (t.display_name ?? "").toLowerCase().includes(q) ||
    t.description.toLowerCase().includes(q) ||
    sourceLabel(t.source).toLowerCase().includes(q);

  const builtinTools = allTools.filter((t) => isBuiltinToolSource(t.source) && matches(t));
  const nonBuiltinTools = allTools.filter((t) => !isBuiltinToolSource(t.source));
  const localToolsCount = nonBuiltinTools.filter((t) => isLocalOrConnToolSource(t.source)).length;
  const mcpToolsCount = nonBuiltinTools.filter((t) => !isLocalOrConnToolSource(t.source)).length;
  const filteredTools = nonBuiltinTools.filter((t) => {
    if (mode === "local" && !isLocalOrConnToolSource(t.source)) return false;
    if (mode === "mcp" && isLocalOrConnToolSource(t.source)) return false;
    return matches(t);
  });
  return { builtinTools, nonBuiltinTools, localToolsCount, mcpToolsCount, filteredTools };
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

export async function confirmAndDeleteConnection(name: string): Promise<boolean> {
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
    await deleteConnection(name);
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

export async function confirmAndDeleteTool(toolName: string): Promise<boolean> {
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
    await deleteTool(toolName);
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

export async function confirmAndDeleteMcp(serverName: string): Promise<boolean> {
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
    await deleteMcpServer(serverName);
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

export async function updateMcpToolApproval(
  serverName: string,
  fullToolName: string,
  requireApproval: boolean,
): Promise<void> {
  const cfg = getMcpServerConfigs().find((s) => s.name === serverName);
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
  await upsertMcpServer(
    { ...cfg, require_approval_tools: requireApproval ? [...existing, shortName] : existing },
    cfg.name,
  );
}

export async function executeToolTestWithInput(opts: {
  toolName: string;
  schema: unknown;
  mode: "form" | "json";
  rawJson: string;
  formValues: Record<string, string>;
}): Promise<ToolTestResult | null> {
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
    return await testToolExecution(opts.toolName, args);
  } catch (err) {
    return {
      ok: false,
      output: err instanceof Error ? err.message : String(err),
      latency_ms: 0,
    };
  }
}
