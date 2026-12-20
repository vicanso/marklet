import type { ToolConfig, UnifiedToolInfo, UnifiedToolSource } from "../../store/types";

export interface ToolSchemaField {
  name: string;
  type: "string" | "number" | "integer" | "boolean" | "array" | "object" | "any";
  description?: string;
  required: boolean;
  enumValues: string[];
  defaultValue?: unknown;
  secret?: boolean;
}

const KNOWN_SCHEMA_FIELD_TYPES = new Set<ToolSchemaField["type"]>([
  "string",
  "number",
  "integer",
  "boolean",
  "array",
  "object",
]);

export function sourceLabel(src: UnifiedToolSource): string {
  if (src === "bash") return "bash";
  if (src === "http") return "http";
  if (src === "builtin") return "builtin";
  if (typeof src === "object" && src) {
    if ("sql" in src) return `sql:${src.sql.connection}`;
    if ("ts" in src) return `ts:${src.ts.runtime}`;
    if ("connection" in src) return `${src.connection.kind}:${src.connection.connection}`;
    if ("workflow" in src) {
      const wf = typeof src.workflow === "string" ? src.workflow : src.workflow.workflow;
      return `workflow:${wf}`;
    }
    if ("mcp" in src) return `mcp:${src.mcp.server}`;
    if ("a2a" in src) return `a2a:${src.a2a.peer}`;
  }
  return "tool";
}

export function isBuiltinToolSource(src: UnifiedToolSource): boolean {
  return src === "builtin";
}

export function supportsSideEffectToggle(toolType: ToolConfig["type"]): boolean {
  return toolType === "bash" || toolType === "ts";
}

export function isSideEffectTool(
  tool: Pick<UnifiedToolInfo, "require_approval" | "side_effect">,
): boolean {
  return Boolean(tool.require_approval || tool.side_effect);
}

export function isEditableToolSource(src: UnifiedToolSource): boolean {
  if (src === "bash" || src === "http") return true;
  if (typeof src === "object" && src) {
    return "ts" in src || "sql" in src;
  }
  return false;
}

export function mcpServerNameOf(src: UnifiedToolSource): string | null {
  if (typeof src === "object" && src && "mcp" in src) {
    return src.mcp.server;
  }
  return null;
}

export function a2aPeerNameOf(src: UnifiedToolSource): string | null {
  if (typeof src === "object" && src && "a2a" in src) {
    return src.a2a.peer;
  }
  return null;
}

export function extractSchemaFields(schema: unknown): ToolSchemaField[] {
  if (!schema || typeof schema !== "object") return [];
  const obj = schema as {
    properties?: Record<string, Record<string, unknown>>;
    required?: unknown[];
  };
  if (!obj.properties || typeof obj.properties !== "object") return [];
  const requiredSet = new Set(
    Array.isArray(obj.required)
      ? obj.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(obj.properties).map(([name, def]) => {
    const rawType = typeof def?.type === "string" ? def.type : undefined;
    const type: ToolSchemaField["type"] =
      rawType && KNOWN_SCHEMA_FIELD_TYPES.has(rawType as ToolSchemaField["type"])
        ? (rawType as ToolSchemaField["type"])
        : "any";
    const enumValues = Array.isArray(def?.enum) ? def.enum.map((v) => String(v)) : [];
    return {
      name,
      type,
      description: typeof def?.description === "string" ? def.description : undefined,
      required: requiredSet.has(name),
      enumValues,
      defaultValue: def?.default,
      secret: def?.["x-secret"] === true,
    };
  });
}

export function initialFormValues(fields: ToolSchemaField[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const f of fields) {
    if (f.defaultValue !== undefined && f.defaultValue !== null) {
      out[f.name] =
        typeof f.defaultValue === "string" ? f.defaultValue : JSON.stringify(f.defaultValue);
    } else if (f.type === "boolean") {
      out[f.name] = "false";
    } else if (f.type === "array") {
      out[f.name] = "[]";
    } else if (f.type === "object") {
      out[f.name] = "{}";
    } else if (f.enumValues.length > 0 && f.required) {
      out[f.name] = f.enumValues[0];
    } else {
      out[f.name] = "";
    }
  }
  return out;
}

export function buildArgsFromForm(
  fields: ToolSchemaField[],
  values: Record<string, string>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of fields) {
    const raw = values[f.name] ?? "";
    const trimmed = raw.trim();
    if (!trimmed && !f.required) continue;
    if (f.type === "boolean") {
      out[f.name] = trimmed === "true";
    } else if (f.type === "integer" || f.type === "number") {
      if (!trimmed) continue;
      const num = Number(trimmed);
      out[f.name] = Number.isFinite(num) ? num : raw;
    } else if (f.type === "array" || f.type === "object") {
      if (!trimmed) continue;
      try {
        out[f.name] = JSON.parse(trimmed);
      } catch {
        out[f.name] = raw;
      }
    } else {
      out[f.name] = raw;
    }
  }
  return out;
}

export function parseFormArgs(
  fields: ToolSchemaField[],
  values: Record<string, string>,
): { args: Record<string, unknown>; invalidField?: { name: string; kind: "array" | "object" } } {
  const args: Record<string, unknown> = {};
  for (const f of fields) {
    const raw = values[f.name] ?? "";
    const trimmed = raw.trim();
    if (!trimmed && !f.required) continue;
    if (f.type === "boolean") {
      args[f.name] = trimmed === "true";
    } else if (f.type === "integer" || f.type === "number") {
      if (!trimmed) continue;
      const num = Number(trimmed);
      args[f.name] = Number.isFinite(num) ? num : raw;
    } else if (f.type === "array" || f.type === "object") {
      if (!trimmed) continue;
      try {
        const parsed = JSON.parse(trimmed) as unknown;
        if (f.type === "array" && !Array.isArray(parsed)) {
          return { args, invalidField: { name: f.name, kind: "array" } };
        }
        if (f.type === "object" && (!parsed || typeof parsed !== "object" || Array.isArray(parsed))) {
          return { args, invalidField: { name: f.name, kind: "object" } };
        }
        args[f.name] = parsed;
      } catch {
        return { args, invalidField: { name: f.name, kind: f.type } };
      }
    } else {
      args[f.name] = raw;
    }
  }
  return { args };
}
