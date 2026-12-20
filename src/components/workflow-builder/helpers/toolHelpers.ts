import { L } from "../../../lib/i18n";
import type { UnifiedToolInfo } from "../../../store/types";

export function toolSchemaProperties(
  tool: UnifiedToolInfo | undefined,
): Array<{ name: string; type?: string; description: string; required: boolean }> {
  if (!tool || !tool.parameters || typeof tool.parameters !== "object") return [];
  const params = tool.parameters as {
    properties?: Record<string, { type?: unknown; description?: unknown }>;
    required?: unknown;
  };
  const props =
    params.properties && typeof params.properties === "object" ? params.properties : {};
  const requiredSet = new Set(
    Array.isArray(params.required)
      ? params.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(props).map(([name, def]) => ({
    name,
    type: typeof def?.type === "string" ? def.type : undefined,
    description: typeof def?.description === "string" ? def.description : "",
    required: requiredSet.has(name),
  }));
}

export function formatToolArgDraft(v: unknown): string {
  if (v === undefined || v === null) return "";
  return typeof v === "string" ? v : JSON.stringify(v);
}

export function draftsFromArgs(args: Record<string, unknown> | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(args ?? {})) {
    out[k] = formatToolArgDraft(v);
  }
  return out;
}

export function computeArgsForToolSwitch(
  prevArgs: Record<string, unknown> | undefined,
  nextTool: UnifiedToolInfo | undefined,
): Record<string, unknown> {
  const nextSchemaProps = toolSchemaProperties(nextTool);
  const nextPropNames = new Set(nextSchemaProps.map((p) => p.name));
  const nextArgs: Record<string, unknown> = {};

  for (const [k, v] of Object.entries(prevArgs ?? {})) {
    if (nextPropNames.has(k)) {
      nextArgs[k] = v;
      continue;
    }
    // Drop untouched auto-filled placeholders or empty args from the previous tool
    if (v === "" || v === `{{input.${k}}}`) {
      continue;
    }
    nextArgs[k] = v;
  }

  for (const p of nextSchemaProps) {
    if (p.required && !(p.name in nextArgs)) {
      nextArgs[p.name] = `{{input.${p.name}}}`;
    }
  }
  return nextArgs;
}

function dedupeStrings(items: string[]): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    if (!seen.has(item)) {
      seen.add(item);
      out.push(item);
    }
  }
  return out;
}

export function isBuiltinTool(t: UnifiedToolInfo): boolean {
  return t.source === "builtin";
}

export function connectionNameOfTool(t: UnifiedToolInfo): string | null {
  return typeof t.source === "object" && t.source && "connection" in t.source
    ? t.source.connection.connection
    : null;
}

export function isCustomWorkspaceTool(t: UnifiedToolInfo): boolean {
  if (t.source === "bash" || t.source === "http") return true;
  if (typeof t.source === "object" && t.source) {
    return "ts" in t.source || "sql" in t.source;
  }
  return false;
}

export function groupConnectionTools(
  tools: UnifiedToolInfo[],
): Array<{ connection: string; kind?: string; tools: UnifiedToolInfo[] }> {
  const grouped = new Map<string, { kind?: string; tools: UnifiedToolInfo[] }>();
  for (const t of tools) {
    const conn = connectionNameOfTool(t);
    if (!conn) continue;
    const kind =
      typeof t.source === "object" && t.source && "connection" in t.source
        ? t.source.connection.kind
        : undefined;
    const entry = grouped.get(conn) ?? { kind, tools: [] };
    entry.tools.push(t);
    grouped.set(conn, entry);
  }
  return Array.from(grouped.entries())
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([connection, entry]) => ({ connection, kind: entry.kind, tools: entry.tools }));
}

export function mcpServerOfTool(t: UnifiedToolInfo): string | null {
  return typeof t.source === "object" && t.source && "mcp" in t.source ? t.source.mcp.server : null;
}

export function a2aPeerOfTool(t: UnifiedToolInfo): string | null {
  return typeof t.source === "object" && t.source && "a2a" in t.source ? t.source.a2a.peer : null;
}

export function groupMcpTools(
  tools: UnifiedToolInfo[],
): Array<{ server: string; tools: UnifiedToolInfo[] }> {
  const grouped = new Map<string, UnifiedToolInfo[]>();
  for (const t of tools) {
    const srv = mcpServerOfTool(t);
    if (!srv) continue;
    const list = grouped.get(srv) ?? [];
    list.push(t);
    grouped.set(srv, list);
  }
  return Array.from(grouped.entries())
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([server, list]) => ({ server, tools: list }));
}

export function groupA2aTools(
  tools: UnifiedToolInfo[],
): Array<{ peer: string; tools: UnifiedToolInfo[] }> {
  const grouped = new Map<string, UnifiedToolInfo[]>();
  for (const t of tools) {
    const peer = a2aPeerOfTool(t);
    if (!peer) continue;
    const list = grouped.get(peer) ?? [];
    list.push(t);
    grouped.set(peer, list);
  }
  return Array.from(grouped.entries())
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([peer, list]) => ({ peer, tools: list }));
}

export function isToolAllowedByWhitelist(
  whitelist: string[] | undefined,
  toolName: string,
  mcpServer?: string | null,
): boolean {
  const list = whitelist ?? [];
  if (list.includes("*") || list.includes(toolName)) {
    return true;
  }
  if (mcpServer && list.includes(`${mcpServer}.*`)) {
    return true;
  }
  return false;
}

export function toggleMcpWildcardInWhitelist(
  current: string[] | undefined,
  mcpServer: string,
  serverToolNames: string[],
): string[] {
  const list = current ?? [];
  const wildcard = `${mcpServer}.*`;
  const serverSet = new Set(serverToolNames);
  if (list.includes(wildcard)) {
    return list.filter((t) => t !== wildcard && !serverSet.has(t));
  }
  return dedupeStrings([...list.filter((t) => !serverSet.has(t) && t !== wildcard), wildcard]);
}

export function toggleToolInWhitelist(
  current: string[] | undefined,
  toolName: string,
  mcpServer: string | null,
  serverToolNames: string[],
  allToolNames: string[] = [],
): string[] {
  const list = current ?? [];
  if (list.includes("*")) {
    const expanded: string[] = [];
    for (const entry of list) {
      if (entry === "*") {
        expanded.push(...allToolNames.filter((n) => n !== toolName));
      } else if (entry !== toolName) {
        expanded.push(entry);
      }
    }
    return dedupeStrings(expanded);
  }
  if (mcpServer) {
    const wildcard = `${mcpServer}.*`;
    if (list.includes(wildcard)) {
      const expanded: string[] = [];
      for (const entry of list) {
        if (entry === wildcard) {
          expanded.push(...serverToolNames.filter((n) => n !== toolName));
        } else if (entry !== toolName) {
          expanded.push(entry);
        }
      }
      return dedupeStrings(expanded);
    }
  }
  if (list.includes(toolName)) {
    return list.filter((t) => t !== toolName);
  }
  return dedupeStrings([...list, toolName]);
}

export function parseToolArgInput(
  rawText: string,
  expectedType?: string,
): { value: unknown; error?: string } {
  if (expectedType === "string") {
    return { value: rawText };
  }
  const trimmed = rawText.trim();
  const isTemplate = trimmed.includes("{{") && trimmed.includes("}}");

  if (expectedType === "array") {
    if (trimmed.startsWith("[")) {
      try {
        const parsed = JSON.parse(trimmed);
        if (Array.isArray(parsed)) {
          return { value: parsed };
        }
      } catch {
        // fall through to template/error check
      }
    }
    if (isTemplate) {
      return { value: rawText };
    }
    return {
      value: rawText,
      error: L(
        'Enter a JSON array (e.g. ["/ask", "@bot"]) or {{...}} template',
        '请输入 JSON 数组（如 ["/ask", "@bot"]）或 {{...}} 变量',
      ),
    };
  }

  if (expectedType === "object") {
    if (trimmed.startsWith("{") && !trimmed.startsWith("{{")) {
      try {
        const parsed = JSON.parse(trimmed);
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          return { value: parsed };
        }
      } catch {
        // fall through to template/error check
      }
    }
    if (isTemplate) {
      return { value: rawText };
    }
    return {
      value: rawText,
      error: L(
        'Enter a JSON object (e.g. {"key": "value"}) or {{...}} template',
        '请输入 JSON 对象（如 {"key": "value"}）或 {{...}} 变量',
      ),
    };
  }

  if (expectedType === undefined) {
    if (trimmed.startsWith("[") || (trimmed.startsWith("{") && !trimmed.startsWith("{{"))) {
      try {
        return { value: JSON.parse(trimmed) };
      } catch {
        return { value: rawText };
      }
    }
    return { value: rawText };
  }

  if (isTemplate) {
    return { value: rawText };
  }

  if (expectedType === "boolean") {
    if (trimmed === "true") return { value: true };
    if (trimmed === "false") return { value: false };
    return {
      value: rawText,
      error: L(
        "Enter true, false, or {{...}} template",
        "请输入 true、false 或 {{...}} 变量",
      ),
    };
  }

  if (expectedType === "integer") {
    const n = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(n)) {
      return { value: n };
    }
    return {
      value: rawText,
      error: L(
        "Enter an integer or {{...}} template",
        "请输入整数或 {{...}} 变量",
      ),
    };
  }

  if (expectedType === "number") {
    const n = Number(trimmed);
    if (trimmed !== "" && Number.isFinite(n)) {
      return { value: n };
    }
    return {
      value: rawText,
      error: L(
        "Enter a number or {{...}} template",
        "请输入数字或 {{...}} 变量",
      ),
    };
  }

  return { value: rawText };
}

/** Preview inferred JSON Schema for bash/http/sql/ts tools omitting explicit `parameters`. */
export function inferClientToolParameters(opts: {
  toolType: "bash" | "http" | "ts" | "sql";
  codeText?: string;
  argsLines: string[];
  url: string;
  headersText: string;
  bodyText: string;
  queryText?: string;
}): Record<string, unknown> {
  if (opts.toolType === "ts") {
    return { type: "object" };
  }
  const order: string[] = [];
  const reqMap = new Map<string, boolean>();
  if (opts.toolType === "sql") {
    const query = opts.queryText ?? "";
    const sqlRe = /(^|[^:]):([A-Za-z_][A-Za-z0-9_]*)/g;
    for (const m of query.matchAll(sqlRe)) {
      const name = m[2]?.trim() ?? "";
      if (!name) continue;
      if (!reqMap.has(name)) {
        order.push(name);
        reqMap.set(name, true);
      }
    }
  } else {
    const sources: string[] =
      opts.toolType === "bash"
        ? [opts.codeText ?? "", ...opts.argsLines]
        : [opts.url, opts.headersText, opts.bodyText];
    const re = /\{\{\s*([A-Za-z0-9_.-]+)(\?)?\s*\}\}/g;
    for (const src of sources) {
      for (const m of src.matchAll(re)) {
        const rawName = m[1].startsWith("input.") ? m[1].slice(6) : m[1];
        const name = rawName.split(".")[0]?.trim() ?? "";
        if (!name) continue;
        const isReq = !m[2];
        if (!reqMap.has(name)) {
          order.push(name);
          reqMap.set(name, isReq);
        } else if (isReq) {
          reqMap.set(name, true);
        }
      }
    }
  }
  const properties: Record<string, unknown> = {};
  const required: string[] = [];
  for (const name of order) {
    properties[name] = { type: "string" };
    if (reqMap.get(name)) required.push(name);
  }
  return {
    type: "object",
    properties,
    required,
    additionalProperties: false,
  };
}
