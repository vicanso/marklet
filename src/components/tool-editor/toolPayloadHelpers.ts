import { L } from "../../lib/i18n";
import { extractTemplateParams, parseKeyValueLines } from "../../lib/shellSplit";
import type { ToolConfig } from "../../store/types";
import { extractSqlBindParams } from "./connectionHelpers";
import { type ParamRow, rowsFromSchema, rowsToSchema } from "./ToolSchemaBuilder";
import { parseAllowedHostsText } from "./ToolTsFields";

export function detectToolTemplateParams(opts: {
  toolType: ToolConfig["type"];
  bashSourceMode?: "command" | "code";
  command: string;
  bashCode?: string;
  argsText: string;
  cwd: string;
  url: string;
  headersText: string;
  bodyText: string;
  sqlQuery: string;
}): string[] {
  if (opts.toolType === "bash") {
    return extractTemplateParams([
      opts.command,
      opts.bashSourceMode === "code" ? (opts.bashCode ?? "") : "",
      opts.argsText,
      opts.cwd,
    ]);
  }
  if (opts.toolType === "http") return extractTemplateParams([opts.url, opts.headersText, opts.bodyText]);
  if (opts.toolType === "sql") return extractSqlBindParams(opts.sqlQuery);
  return [];
}

export function switchToolParamSchemaMode(opts: {
  nextMode: "form" | "json";
  params: ParamRow[];
  baseSchema: Record<string, unknown> | null;
  schemaText: string;
}): { mode: "form" | "json"; baseSchema?: Record<string, unknown>; params?: ParamRow[]; schemaText?: string; error?: string } {
  if (opts.nextMode === "json") {
    return {
      mode: "json",
      schemaText: JSON.stringify(rowsToSchema(opts.params, opts.baseSchema), null, 2),
    };
  }
  try {
    const parsed = JSON.parse(opts.schemaText) as Record<string, unknown>;
    return { mode: "form", baseSchema: parsed, params: rowsFromSchema(parsed) };
  } catch (err) {
    return {
      mode: "json",
      error: L(
        `Invalid parameters JSON schema: ${err instanceof Error ? err.message : String(err)}`,
        `参数 JSON Schema 格式错误：${err instanceof Error ? err.message : String(err)}`,
      ),
    };
  }
}

export interface ToolEditorDraft {
  toolType: ToolConfig["type"];
  displayName: string;
  name: string;
  description: string;
  bashSourceMode: "command" | "code";
  command: string;
  bashCode: string;
  argsText: string;
  cwd: string;
  httpConnection: string | null;
  method: string | null;
  url: string;
  headersText: string;
  bodyText: string;
  sqlConnection: string | null;
  sqlQuery: string;
  tsRuntime: "sandbox" | "host";
  tsSourceMode: "script" | "code";
  tsScript: string;
  tsCode: string;
  tsConnections: string[];
  tsEnvText: string;
  tsAllowedHostsText: string;
  paramMode: "form" | "json";
  hasExplicitParams: boolean;
  baseSchema: Record<string, unknown> | null;
  params: ParamRow[];
  schemaText: string;
  outputSchemaText: string;
  timeoutMs: number | null;
  maxOutputChars: number | null;
  requireApproval: boolean;
  sideEffect?: boolean;
  approvalTimeout?: string;
}

export function buildValidatedToolPayload(draft: ToolEditorDraft): {
  payload?: ToolConfig;
  error?: string;
} {
  const toolName = draft.name.trim();
  if (!toolName) {
    return { error: L("Tool name is required.", "请输入工具名称。") };
  }
  if (!/^[a-z0-9_.-]+$/.test(toolName)) {
    return {
      error: L(
        "Tool name may only contain lowercase letters, digits, _, ., and -.",
        "工具名称仅支持小写字母、数字、下划线、点号与连字符。",
      ),
    };
  }

  let parameters: Record<string, unknown> | undefined;
  if (draft.paramMode === "json") {
    try {
      parameters = JSON.parse(draft.schemaText) as Record<string, unknown>;
    } catch (err) {
      return {
        error: L(
          `Invalid parameters JSON schema: ${err instanceof Error ? err.message : String(err)}`,
          `参数 JSON Schema 格式无效：${err instanceof Error ? err.message : String(err)}`,
        ),
      };
    }
  } else if (draft.params.length > 0 || draft.hasExplicitParams) {
    parameters = rowsToSchema(draft.params, draft.baseSchema);
  }

  let outputSchema: Record<string, unknown> | undefined;
  const rawOutSchema = draft.outputSchemaText.trim();
  if (rawOutSchema) {
    try {
      const parsedOut = JSON.parse(rawOutSchema) as unknown;
      if (!parsedOut || typeof parsedOut !== "object" || Array.isArray(parsedOut)) {
        throw new Error("must be a JSON object");
      }
      outputSchema = parsedOut as Record<string, unknown>;
    } catch (err) {
      return {
        error: L(
          `Invalid output_schema JSON: ${err instanceof Error ? err.message : String(err)}`,
          `output_schema JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
        ),
      };
    }
  }

  let parsedBody: unknown = undefined;
  if (draft.toolType === "http" && draft.bodyText.trim()) {
    try {
      parsedBody = JSON.parse(draft.bodyText);
    } catch {
      parsedBody = draft.bodyText;
    }
  }

  const currentType = draft.toolType;
  const isTs = currentType === "ts";
  const parsedTsEnv = isTs ? parseKeyValueLines(draft.tsEnvText, "=") : undefined;
  const parsedTsAllowedHosts =
    isTs && draft.tsRuntime === "sandbox"
      ? parseAllowedHostsText(draft.tsAllowedHostsText)
      : undefined;

  const payload: ToolConfig = {
    name: toolName,
    display_name: draft.displayName.trim() || undefined,
    type: currentType,
    description: draft.description.trim(),
    command: currentType === "bash" ? draft.command.trim() || undefined : undefined,
    args:
      currentType === "bash"
        ? draft.argsText
            .split(/\r?\n/)
            .map((line) => line.trimEnd())
            .filter((line) => line.length > 0)
        : undefined,
    cwd:
      (currentType === "bash" || (isTs && draft.tsRuntime === "host")) && draft.cwd.trim()
        ? draft.cwd.trim()
        : undefined,
    connection:
      currentType === "sql"
        ? draft.sqlConnection || undefined
        : currentType === "http"
          ? draft.httpConnection || undefined
          : undefined,
    query: currentType === "sql" ? draft.sqlQuery.trim() || undefined : undefined,
    connections:
      isTs && draft.tsRuntime === "sandbox" && draft.tsConnections.length > 0
        ? draft.tsConnections
        : undefined,
    runtime: isTs ? draft.tsRuntime : undefined,
    script: isTs && draft.tsSourceMode === "script" ? draft.tsScript.trim() || undefined : undefined,
    code:
      currentType === "bash"
        ? draft.bashSourceMode === "code" && draft.bashCode.trim()
          ? draft.bashCode
          : undefined
        : isTs && draft.tsSourceMode === "code"
          ? draft.tsCode.trim()
            ? draft.tsCode
            : undefined
          : undefined,
    env: parsedTsEnv && Object.keys(parsedTsEnv).length > 0 ? parsedTsEnv : undefined,
    allowed_hosts:
      parsedTsAllowedHosts && parsedTsAllowedHosts.length > 0 ? parsedTsAllowedHosts : undefined,
    url: currentType === "http" ? draft.url.trim() || undefined : undefined,
    method: currentType === "http" ? (draft.method ?? "GET") : undefined,
    headers: currentType === "http" ? parseKeyValueLines(draft.headersText, ":") : undefined,
    body: currentType === "http" ? parsedBody : undefined,
    timeout_ms:
      draft.timeoutMs !== null && Number.isFinite(draft.timeoutMs) && draft.timeoutMs >= 100
        ? Math.round(draft.timeoutMs)
        : 10000,
    max_output_chars:
      draft.maxOutputChars !== null &&
      Number.isFinite(draft.maxOutputChars) &&
      draft.maxOutputChars > 0
        ? Math.round(draft.maxOutputChars)
        : 8000,
    require_approval: draft.requireApproval,
    side_effect: Boolean(draft.sideEffect),
    approval_timeout:
      draft.requireApproval && draft.approvalTimeout?.trim()
        ? draft.approvalTimeout.trim()
        : undefined,
    parameters,
    output_schema: outputSchema,
  };

  if (payload.type === "bash") {
    if (draft.bashSourceMode === "code") {
      if (!payload.code) {
        return {
          error: L("Inline shell script is required.", "请填写内联 Shell 脚本。"),
        };
      }
    } else if (!payload.command) {
      return {
        error: L("Executable command is required for Bash tools.", "Bash 工具必须填写可执行命令。"),
      };
    }
  }
  if (payload.type === "http" && !payload.url) {
    return { error: L("Request URL is required for HTTP tools.", "HTTP 工具必须填写请求 URL。") };
  }
  if (payload.type === "sql" && !payload.connection) {
    return { error: L("SQL connection is required.", "请选择 SQL 数据库连接。") };
  }
  if (payload.type === "sql" && !payload.query) {
    return { error: L("SQL query is required.", "请填写参数化 SQL 查询语句。") };
  }
  if (payload.type === "ts" && !payload.script && !payload.code) {
    return {
      error:
        draft.tsSourceMode === "script"
          ? L("Script file path is required for TypeScript tools.", "请填写 TypeScript 脚本路径。")
          : L("Inline TypeScript code is required.", "请填写内联 TypeScript 代码。"),
    };
  }
  return { payload };
}
