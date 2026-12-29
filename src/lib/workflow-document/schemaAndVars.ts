import type {
  ConversationPolicy,
  StepDefinition,
  TriggerConfig,
  WorkflowTokenBudget,
} from "../../store/types";
import type { WorkflowScheduleModel } from "./schedule";

export type ErroredFrontmatterField =
  | "timeout"
  | "schedule"
  | "token_budget"
  | "conversation";

export interface InputFieldSchemaRow {
  name: string;
  title: string;
  type: "string" | "image" | "number" | "integer" | "boolean";
  description: string;
  defaultValue: string;
  required: boolean;
  enumValues: string[];
  secret?: boolean;
  /** Hydrated non-scalar/composite schema label (`array`, `object`, `oneOf`, etc.) while preserved. */
  preservedType?: string;
  /** True when the user explicitly switched the field to a scalar type in the editor. */
  typeExplicitlySet?: boolean;
}

export interface WorkflowDocument {
  name: string;
  title?: string;
  description: string;
  model: string;
  published?: boolean;
  is_single_prompt?: boolean;
  max_tool_steps: number;
  max_workflow_steps: number;
  max_depth?: number;
  max_context_chars?: number;
  timeout?: string;
  schedule: WorkflowScheduleModel | null;
  token_budget: WorkflowTokenBudget | null;
  triggers?: TriggerConfig[];
  allowed_actors?: string[];
  conversation?: ConversationPolicy | null;
  input_schema: Record<string, unknown> | null;
  output_schema?: Record<string, unknown> | null;
  /** Raw frontmatter blocks preserved verbatim when `marklet-core` nulled a field due to validation errors. */
  preserved_frontmatter_blocks?: Partial<Record<ErroredFrontmatterField, string>>;
  steps: StepDefinition[];
  prompts: Record<string, string>;
}

export type EditableWorkflowDoc = WorkflowDocument;

const NON_SCALAR_SCHEMA_KEYS = new Set([
  "items",
  "prefixItems",
  "contains",
  "minItems",
  "maxItems",
  "uniqueItems",
  "properties",
  "patternProperties",
  "additionalProperties",
  "required",
  "minProperties",
  "maxProperties",
  "dependentRequired",
  "dependentSchemas",
  "oneOf",
  "anyOf",
  "allOf",
  "not",
]);

const STRING_SCHEMA_KEYS = new Set([
  "pattern",
  "minLength",
  "maxLength",
  "contentMediaType",
  "contentEncoding",
]);

const NUMERIC_SCHEMA_KEYS = new Set([
  "minimum",
  "maximum",
  "exclusiveMinimum",
  "exclusiveMaximum",
  "multipleOf",
]);

const HANDLED_ROW_SCHEMA_KEYS = new Set([
  "type",
  "title",
  "default",
  "description",
  "enum",
  "x-secret",
  "format",
]);

function cloneJsonValue<T>(value: T): T {
  if (value !== null && typeof value === "object") {
    return JSON.parse(JSON.stringify(value)) as T;
  }
  return value;
}

function isNonScalarSchemaDef(def: Record<string, unknown>): boolean {
  if (Array.isArray(def.type)) return true;
  if (def.type === "array" || def.type === "object") return true;
  if (Array.isArray(def.oneOf) || Array.isArray(def.anyOf) || Array.isArray(def.allOf)) {
    return true;
  }
  if (def.items !== undefined || def.properties !== undefined) return true;
  return false;
}

function describeNonScalarSchemaType(def: Record<string, unknown>): string {
  if (typeof def.type === "string" && def.type.trim()) return def.type.trim();
  if (Array.isArray(def.type)) {
    const joined = def.type.filter((x): x is string => typeof x === "string").join(" | ");
    return joined || "composite";
  }
  if (Array.isArray(def.oneOf)) return "oneOf";
  if (Array.isArray(def.anyOf)) return "anyOf";
  if (Array.isArray(def.allOf)) return "allOf";
  if (def.items !== undefined) return "array";
  if (def.properties !== undefined) return "object";
  return "schema";
}

function formatDefaultValueForRow(def: Record<string, unknown>): string {
  if (def.default === undefined || def.default === null) return "";
  if (typeof def.default === "object") return JSON.stringify(def.default);
  return String(def.default);
}

/** Convert JSON Schema `input_schema` into flat editable rows for the Visual Input Schema editor. */
export function inputSchemaToRows(schema: unknown): InputFieldSchemaRow[] {
  if (!schema || typeof schema !== "object" || Array.isArray(schema)) return [];
  const obj = schema as Record<string, unknown>;
  const props =
    obj.properties && typeof obj.properties === "object" && !Array.isArray(obj.properties)
      ? (obj.properties as Record<string, Record<string, unknown>>)
      : {};
  const requiredSet = new Set(
    Array.isArray(obj.required)
      ? obj.required.filter((x): x is string => typeof x === "string")
      : [],
  );

  return Object.entries(props).map(([name, rawDef]) => {
    const def =
      rawDef && typeof rawDef === "object" && !Array.isArray(rawDef)
        ? (rawDef as Record<string, unknown>)
        : {};
    const nonScalar = isNonScalarSchemaDef(def);
    const rawType = typeof def.type === "string" ? def.type : "string";
    const rawFormat = typeof def.format === "string" ? def.format : "";
    const type: InputFieldSchemaRow["type"] = nonScalar
      ? "string"
      : rawType === "number" || rawType === "integer" || rawType === "boolean"
        ? rawType
        : rawType === "string" && rawFormat === "image"
          ? "image"
          : "string";
    const enumValues = Array.isArray(def.enum)
      ? def.enum.filter((v): v is string => typeof v === "string")
      : [];
    const defaultValue = formatDefaultValueForRow(def);

    return {
      name,
      title: typeof def.title === "string" ? def.title : name,
      type,
      description: typeof def.description === "string" ? def.description : "",
      defaultValue,
      required: requiredSet.has(name),
      enumValues,
      secret: def["x-secret"] === true,
      ...(nonScalar ? { preservedType: describeNonScalarSchemaType(def) } : {}),
    };
  });
}

function mergeNonScalarProperty(
  key: string,
  row: InputFieldSchemaRow,
  orig: Record<string, unknown>,
): Record<string, unknown> {
  const entry = cloneJsonValue(orig);

  const trimmedTitle = row.title.trim();
  if (trimmedTitle && trimmedTitle !== key) {
    entry.title = trimmedTitle;
  } else if (orig.title !== key) {
    delete entry.title;
  }

  if (row.description.trim()) {
    entry.description = row.description.trim();
  } else {
    delete entry.description;
  }

  if (row.defaultValue.trim() === "") {
    delete entry.default;
  } else if (orig.default !== undefined && row.defaultValue === formatDefaultValueForRow(orig)) {
    entry.default = cloneJsonValue(orig.default);
  } else if (orig.type === "array" || orig.type === "object") {
    try {
      entry.default = JSON.parse(row.defaultValue.trim());
    } catch {
      entry.default = row.defaultValue;
    }
  } else {
    entry.default = row.defaultValue;
  }

  const cleanEnums = row.enumValues.map((v) => v.trim()).filter(Boolean);
  if (
    Array.isArray(orig.enum) &&
    !orig.enum.every((v) => typeof v === "string") &&
    cleanEnums.length === 0
  ) {
    entry.enum = cloneJsonValue(orig.enum);
  } else if (cleanEnums.length > 0) {
    entry.enum = cleanEnums;
  } else {
    delete entry.enum;
  }

  if (row.secret === true) {
    entry["x-secret"] = true;
  } else if (row.secret === false) {
    delete entry["x-secret"];
  }

  return entry;
}

function mergeScalarProperty(
  key: string,
  row: InputFieldSchemaRow,
  orig: Record<string, unknown> | null,
  origIsNonScalar: boolean,
): Record<string, unknown> {
  const entry: Record<string, unknown> = {};

  if (orig && !origIsNonScalar) {
    const isStringTarget = row.type === "string" || row.type === "image";
    const isNumericTarget = row.type === "number" || row.type === "integer";
    for (const [k, v] of Object.entries(orig)) {
      if (HANDLED_ROW_SCHEMA_KEYS.has(k) || NON_SCALAR_SCHEMA_KEYS.has(k)) continue;
      if (STRING_SCHEMA_KEYS.has(k)) {
        if (isStringTarget) entry[k] = cloneJsonValue(v);
        continue;
      }
      if (NUMERIC_SCHEMA_KEYS.has(k)) {
        if (isNumericTarget) entry[k] = cloneJsonValue(v);
        continue;
      }
      entry[k] = cloneJsonValue(v);
    }
  }

  if (row.type === "image") {
    entry.type = "string";
    entry.format = "image";
  } else {
    entry.type = row.type;
    if (orig && !origIsNonScalar && typeof orig.format === "string") {
      if (row.type === "string" && orig.format !== "image") {
        entry.format = orig.format;
      } else if (
        (row.type === "number" || row.type === "integer") &&
        (orig.type === "number" || orig.type === "integer")
      ) {
        entry.format = orig.format;
      }
    }
  }

  if (row.title.trim() && row.title.trim() !== key) {
    entry.title = row.title.trim();
  }
  if (row.defaultValue.trim() !== "") {
    if (row.type === "boolean") {
      entry.default = row.defaultValue.trim().toLowerCase() === "true";
    } else if (row.type === "number" || row.type === "integer") {
      const parsed = Number(row.defaultValue.trim());
      entry.default = Number.isFinite(parsed) ? parsed : row.defaultValue.trim();
    } else {
      entry.default = row.defaultValue;
    }
  }
  if (row.description.trim()) {
    entry.description = row.description.trim();
  }
  const cleanEnums = row.enumValues.map((v) => v.trim()).filter(Boolean);
  if (cleanEnums.length > 0) {
    entry.enum = cleanEnums;
  }

  if (row.secret === true) {
    entry["x-secret"] = true;
  } else if (row.secret === undefined && orig?.["x-secret"] === true) {
    entry["x-secret"] = true;
  }

  return entry;
}

/** Convert Visual Input Schema rows back into a valid JSON Schema object (or null if empty), preserving root & property keywords from `baseSchema`. */
export function rowsToInputSchema(
  rows: readonly InputFieldSchemaRow[],
  baseSchema?: Record<string, unknown> | null,
): Record<string, unknown> | null {
  const baseObj =
    baseSchema && typeof baseSchema === "object" && !Array.isArray(baseSchema)
      ? baseSchema
      : null;
  const baseProps =
    baseObj?.properties &&
    typeof baseObj.properties === "object" &&
    !Array.isArray(baseObj.properties)
      ? (baseObj.properties as Record<string, unknown>)
      : {};

  const properties: Record<string, unknown> = {};
  const required: string[] = [];

  for (const row of rows) {
    const key = row.name.trim();
    if (!key) continue;

    const origRaw = baseProps[key];
    const orig =
      origRaw && typeof origRaw === "object" && !Array.isArray(origRaw)
        ? (origRaw as Record<string, unknown>)
        : null;
    const origIsNonScalar = orig ? isNonScalarSchemaDef(orig) : false;
    const keepNonScalar =
      origIsNonScalar && row.type === "string" && !row.typeExplicitlySet;

    properties[key] =
      keepNonScalar && orig
        ? mergeNonScalarProperty(key, row, orig)
        : mergeScalarProperty(key, row, orig, origIsNonScalar);

    if (row.required) {
      required.push(key);
    }
  }

  if (Object.keys(properties).length === 0) return null;

  const rootRest: Record<string, unknown> = {};
  if (baseObj) {
    for (const [k, v] of Object.entries(baseObj)) {
      if (k === "type" || k === "properties" || k === "required") continue;
      rootRest[k] = cloneJsonValue(v);
    }
  }

  const out: Record<string, unknown> = {
    ...rootRest,
    type: "object",
    properties,
  };
  if (required.length > 0) {
    out.required = required;
  }
  return out;
}

/** Scan all `{{input.<field>}}` references across prompts, tool args, and branch expressions. */
export function scanInputVariables(doc: WorkflowDocument): string[] {
  const re = /\{\{\s*input\.([a-zA-Z0-9_]+)/g;
  const found = new Set<string>();
  const scanStr = (text: string) => {
    re.lastIndex = 0;
    let m: RegExpExecArray | null = re.exec(text);
    while (m) {
      found.add(m[1]);
      m = re.exec(text);
    }
  };

  for (const step of doc.steps) {
    if (step.on) scanStr(step.on);
    if (step.workflow) scanStr(step.workflow);
    if (step.foreach) scanStr(step.foreach);
    if (step.checkpoint_key) scanStr(step.checkpoint_key);
    if (Array.isArray(step.images)) {
      for (const img of step.images) {
        if (typeof img === "string") scanStr(img);
      }
    }
    if (step.args) {
      for (const val of Object.values(step.args)) {
        scanStr(typeof val === "string" ? val : JSON.stringify(val));
      }
    }
    if (step.set_state) {
      for (const val of Object.values(step.set_state)) {
        scanStr(typeof val === "string" ? val : JSON.stringify(val));
      }
    }
  }
  for (const prompt of Object.values(doc.prompts)) {
    scanStr(prompt);
  }
  return Array.from(found).sort();
}

/** Extract top-level property keys from a step's JSON `output_schema`. */
export function extractOutputSchemaFields(schema: unknown): string[] {
  if (!schema || typeof schema !== "object" || Array.isArray(schema)) return [];
  const props = (schema as Record<string, unknown>).properties;
  if (!props || typeof props !== "object" || Array.isArray(props)) return [];
  return Object.keys(props as Record<string, unknown>);
}

/** Collect all unique keys written by `set_state` across workflow steps (upstream-first order). */
export function collectStateKeys(steps: readonly StepDefinition[], focusIndex?: number): string[] {
  const keys: string[] = [];
  const seen = new Set<string>();
  const addFrom = (step: StepDefinition) => {
    if (!step.set_state || typeof step.set_state !== "object") return;
    for (const k of Object.keys(step.set_state)) {
      const trimmed = k.trim();
      if (trimmed && !seen.has(trimmed)) {
        seen.add(trimmed);
        keys.push(trimmed);
      }
    }
  };
  const limit =
    typeof focusIndex === "number" && focusIndex >= 0
      ? Math.min(focusIndex, steps.length)
      : steps.length;
  for (let i = 0; i < limit; i += 1) {
    addFrom(steps[i]);
  }
  for (let i = limit; i < steps.length; i += 1) {
    addFrom(steps[i]);
  }
  return keys;
}

/** Build a compact summary of distinct branch target step IDs for collapsed pipeline rows. */
export function summarizeBranchTargets(cases: Record<string, string> | undefined): string {
  const targets: string[] = [];
  const seen = new Set<string>();
  for (const target of Object.values(cases ?? {})) {
    const t = target.trim();
    if (t && !seen.has(t)) {
      seen.add(t);
      targets.push(t);
    }
  }
  if (targets.length === 0) return "";
  if (targets.length <= 3) return targets.join(", ");
  return `${targets.slice(0, 3).join(", ")} +${targets.length - 3}`;
}

const STEP_ID_RE = /^[A-Za-z0-9_.-]+$/;
const RESERVED_STEP_IDS = new Set(["prev", "__end__"]);

/** Validate a step identifier for syntax, reserved names, and uniqueness within a workflow. */
export function validateStepId(
  newId: string,
  existingIds: readonly string[],
  currentId?: string,
): string | null {
  if (typeof newId !== "string" || newId.trim().length === 0) {
    return "Step ID cannot be empty";
  }
  if (!STEP_ID_RE.test(newId)) {
    return "Step ID may only contain letters, numbers, '_', '-', or '.'";
  }
  if (RESERVED_STEP_IDS.has(newId)) {
    return `Step ID "${newId}" is reserved`;
  }
  if (newId !== currentId && existingIds.includes(newId)) {
    return `Step ID "${newId}" already exists`;
  }
  return null;
}

/** Generate a unique type-prefixed step ID (`llm_1`, `tool_1`, `workflow_1`, `branch_1`, `input_1`, `end_1`). */
export function generateStepId(
  type: StepDefinition["type"],
  existingIds: readonly string[],
): string {
  const taken = new Set(existingIds);
  let idx = 1;
  while (taken.has(`${type}_${idx}`)) idx += 1;
  return `${type}_${idx}`;
}

export function createUniqueStepId(base: string, existingIds: readonly string[]): string {
  const clean = base.replace(/[^a-zA-Z0-9_.-]+/g, "_").replace(/^_+|_+$/g, "") || "step";
  const taken = new Set(existingIds);
  if (!taken.has(clean)) return clean;
  let i = 2;
  while (taken.has(`${clean}_${i}`)) i += 1;
  return `${clean}_${i}`;
}

function escapeRegExp(str: string): string {
  return str.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function rewriteTemplateStepRefs(text: string, oldId: string, newId: string): string {
  if (!text || !text.includes("{{") || !text.includes(oldId)) {
    return text;
  }
  const escapedOld = escapeRegExp(oldId);
  const refRe = new RegExp(
    `(^|\\s)(steps|context|loop\\.visits)\\.${escapedOld}(?=[.?\\s]|$)`,
    "g",
  );
  return text.replace(/\{\{([\s\S]*?)\}\}/g, (full, inner: string) => {
    const updated = inner.replace(
      refRe,
      (_match, lead: string, prefix: string) => `${lead}${prefix}.${newId}`,
    );
    return updated === inner ? full : `{{${updated}}}`;
  });
}

function rewriteTemplateValue(value: unknown, oldId: string, newId: string): unknown {
  if (typeof value === "string") {
    return rewriteTemplateStepRefs(value, oldId, newId);
  }
  if (Array.isArray(value)) {
    return value.map((item) => rewriteTemplateValue(item, oldId, newId));
  }
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = rewriteTemplateValue(v, oldId, newId);
    }
    return out;
  }
  return value;
}

/**
 * Validate `newId` and atomically rename `oldId` -> `newId` across steps, prompts (`## <oldId>`),
 * routing targets (`next`, `cases`, `on_error`, `on_limit`), and `{{steps.<oldId>...}}` /
 * `{{context.<oldId>...}}` / `{{loop.visits.<oldId>}}` template expressions.
 */
export function renameStepIdAndReferences(
  doc: WorkflowDocument,
  oldId: string,
  newId: string,
): WorkflowDocument {
  const validationError = validateStepId(
    newId,
    doc.steps.map((s) => s.id),
    oldId,
  );
  if (validationError) {
    throw new Error(validationError);
  }
  if (newId === oldId) {
    return doc;
  }

  const nextPrompts: Record<string, string> = {};
  for (const [key, body] of Object.entries(doc.prompts)) {
    const targetKey = key === oldId ? newId : key;
    nextPrompts[targetKey] = rewriteTemplateStepRefs(body, oldId, newId);
  }

  const nextSteps = doc.steps.map((s): StepDefinition => {
    const updatedCases = s.cases
      ? Object.fromEntries(
          Object.entries(s.cases).map(([k, v]) => [
            k,
            s.type === "branch"
              ? v.trim() === oldId
                ? newId
                : v
              : rewriteTemplateStepRefs(v, oldId, newId),
          ]),
        )
      : undefined;

    return {
      ...s,
      id: s.id === oldId ? newId : s.id,
      next: s.next?.trim() === oldId ? newId : s.next,
      on_error: s.on_error?.trim() === oldId ? newId : s.on_error,
      on_limit: s.on_limit?.trim() === oldId ? newId : s.on_limit,
      cases: updatedCases,
      rules: s.rules
        ? s.rules.map((r) => ({
            when: rewriteTemplateStepRefs(r.when, oldId, newId),
            to: r.to.trim() === oldId ? newId : r.to,
          }))
        : s.rules,
      default: s.default?.trim() === oldId ? newId : s.default,
      transform:
        typeof s.transform === "string"
          ? rewriteTemplateStepRefs(s.transform, oldId, newId)
          : s.transform,
      on: typeof s.on === "string" ? rewriteTemplateStepRefs(s.on, oldId, newId) : s.on,
      workflow:
        typeof s.workflow === "string"
          ? rewriteTemplateStepRefs(s.workflow, oldId, newId)
          : s.workflow,
      foreach:
        typeof s.foreach === "string"
          ? rewriteTemplateStepRefs(s.foreach, oldId, newId)
          : s.foreach,
      checkpoint_key:
        typeof s.checkpoint_key === "string"
          ? rewriteTemplateStepRefs(s.checkpoint_key, oldId, newId)
          : s.checkpoint_key,
      args: s.args
        ? (rewriteTemplateValue(s.args, oldId, newId) as Record<string, unknown>)
        : undefined,
      set_state: s.set_state
        ? (rewriteTemplateValue(s.set_state, oldId, newId) as Record<string, unknown>)
        : undefined,
      actor: s.actor
        ? {
            ...s.actor,
            id: rewriteTemplateStepRefs(s.actor.id, oldId, newId),
            ...(s.actor.display_name !== undefined && s.actor.display_name !== null
              ? { display_name: rewriteTemplateStepRefs(s.actor.display_name, oldId, newId) }
              : {}),
          }
        : s.actor,
      conversation: s.conversation
        ? {
            ...s.conversation,
            key: rewriteTemplateStepRefs(s.conversation.key, oldId, newId),
          }
        : s.conversation,
    };
  });

  return {
    ...doc,
    steps: nextSteps,
    prompts: nextPrompts,
  };
}

/**
 * Strip all disallowed fields for each `StepType` matching `marklet-core`'s validation matrix,
 * plus remove `## <step_id>` prompt sections on non-prompt steps.
 */
export function sanitizeDisallowedStepFields(
  doc: WorkflowDocument,
  targetStepId?: string,
): WorkflowDocument {
  const disallowedPromptIds = new Set(
    doc.steps
      .filter(
        (s) =>
          (!targetStepId || s.id === targetStepId) &&
          s.type !== "llm" &&
          s.type !== "end" &&
          s.type !== "input",
      )
      .map((s) => s.id),
  );
  const cleanedPrompts: Record<string, string> = {};
  for (const [k, v] of Object.entries(doc.prompts)) {
    if (!disallowedPromptIds.has(k)) {
      cleanedPrompts[k] = v;
    }
  }
  const cleanedSteps = doc.steps.map((s): StepDefinition => {
    if (targetStepId && s.id !== targetStepId) return s;
    const isControl = s.type === "branch" || s.type === "end";
    return {
      ...s,
      tool: s.type === "tool" ? s.tool : undefined,
      workflow: s.type === "workflow" ? s.workflow : undefined,
      actor: s.type === "workflow" ? s.actor : undefined,
      conversation: s.type === "workflow" ? s.conversation : undefined,
      args: s.type === "tool" || s.type === "workflow" ? s.args : undefined,
      on: s.type === "tool" || s.type === "workflow" || s.type === "branch" ? s.on : undefined,
      cases: s.type === "tool" || s.type === "workflow" || s.type === "branch" ? s.cases : undefined,
      rules: s.type === "branch" ? s.rules : undefined,
      default: s.type === "branch" ? s.default : undefined,
      model: s.type === "llm" ? s.model : undefined,
      temperature: s.type === "llm" ? s.temperature : undefined,
      tools: s.type === "llm" ? s.tools : undefined,
      workflows: s.type === "llm" ? s.workflows : undefined,
      images: s.type === "llm" ? s.images : undefined,
      output_schema: s.type === "llm" ? s.output_schema : undefined,
      citations: s.type === "llm" ? s.citations : undefined,
      form_schema: s.type === "input" ? s.form_schema : undefined,
      foreach: isControl || s.type === "input" ? undefined : s.foreach,
      item_var: isControl || s.type === "input" ? undefined : s.item_var,
      concurrency: isControl || s.type === "input" ? undefined : s.concurrency,
      checkpoint_key: isControl || s.type === "input" ? undefined : s.checkpoint_key,
      retry: isControl || s.type === "input" ? undefined : s.retry,
      parallel: isControl || s.type === "input" ? undefined : s.parallel,
      timeout: isControl ? undefined : s.timeout,
      on_error: isControl ? undefined : s.on_error,
      append_context: isControl ? undefined : s.append_context,
      next: isControl ? undefined : s.next,
      terminal: isControl ? undefined : s.terminal,
      transform: isControl ? undefined : s.transform,
    };
  });
  return {
    ...doc,
    steps: cleanedSteps,
    prompts: cleanedPrompts,
  };
}

/**
 * Derive a unique ASCII snake_case workflow identifier from a human-readable `title`,
 * falling back to `workflow_<n>` when the title contains no ASCII alphanumeric characters.
 */
export function deriveWorkflowSlug(
  title: string,
  existingNames: readonly string[] = [],
): string {
  const taken = new Set(existingNames.map((n) => n.trim().toLowerCase()).filter(Boolean));
  const rawBase = title
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/['’]/g, "")
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1_$2")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/_+/g, "_")
    .replace(/^_+|_+$/g, "");

  if (!rawBase) {
    let idx = 1;
    while (taken.has(`workflow_${idx}`)) idx += 1;
    return `workflow_${idx}`;
  }

  if (!taken.has(rawBase)) {
    return rawBase;
  }
  let suffix = 2;
  while (taken.has(`${rawBase}_${suffix}`)) suffix += 1;
  return `${rawBase}_${suffix}`;
}
