import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  TriggerConfig,
  WorkflowTokenBudget,
} from "../../store/types";
import type { WorkflowScheduleModel } from "./scheduleModel";

export interface InputFieldSchemaRow {
  name: string;
  title: string;
  type: "string" | "image" | "number" | "integer" | "boolean";
  description: string;
  defaultValue: string;
  required: boolean;
  enumValues: string[];
}

export interface EditableWorkflowDoc {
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
  conversation?: import("../../store/types").ConversationPolicy | null;
  input_schema: Record<string, unknown> | null;
  output_schema?: Record<string, unknown> | null;
  steps: StepDefinition[];
  prompts: Record<string, string>;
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

  return Object.entries(props).map(([name, def]) => {
    const rawType = typeof def?.type === "string" ? def.type : "string";
    const rawFormat = typeof def?.format === "string" ? def.format : "";
    const type: InputFieldSchemaRow["type"] =
      rawType === "number" || rawType === "integer" || rawType === "boolean"
        ? rawType
        : rawType === "string" && rawFormat === "image"
          ? "image"
          : "string";
    const enumValues = Array.isArray(def?.enum)
      ? def.enum.filter((v): v is string => typeof v === "string")
      : [];
    const defaultValue =
      def?.default !== undefined && def?.default !== null ? String(def.default) : "";

    return {
      name,
      title: typeof def?.title === "string" ? def.title : name,
      type,
      description: typeof def?.description === "string" ? def.description : "",
      defaultValue,
      required: requiredSet.has(name),
      enumValues,
    };
  });
}

/** Convert Visual Input Schema rows back into a valid JSON Schema object (or null if empty). */
export function rowsToInputSchema(
  rows: InputFieldSchemaRow[],
): Record<string, unknown> | null {
  const properties: Record<string, unknown> = {};
  const required: string[] = [];

  for (const row of rows) {
    const key = row.name.trim();
    if (!key) continue;

    const entry: Record<string, unknown> =
      row.type === "image" ? { type: "string", format: "image" } : { type: row.type };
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

    properties[key] = entry;
    if (row.required) {
      required.push(key);
    }
  }

  if (Object.keys(properties).length === 0) return null;

  const out: Record<string, unknown> = {
    type: "object",
    properties,
  };
  if (required.length > 0) {
    out.required = required;
  }
  return out;
}

/** Scan all `{{input.<field>}}` references across prompts, tool args, and branch expressions. */
export function scanInputVariables(doc: EditableWorkflowDoc): string[] {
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
export function collectStateKeys(steps: StepDefinition[], focusIndex?: number): string[] {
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

/** Extract secret env variable key referenced by a model's `api_key` (e.g. `${DEEPSEEK_API_KEY}`). */
export function extractModelSecretKey(apiKey?: string | null): string | null {
  if (!apiKey) return null;
  const trimmed = apiKey.trim();
  const dollarMatch = /^\$\{([A-Za-z0-9_]+)\}$/.exec(trimmed);
  if (dollarMatch) return dollarMatch[1];
  const envMatch = /^env:([A-Za-z0-9_]+)$/i.exec(trimmed);
  if (envMatch) return envMatch[1];
  return null;
}

/** Whether a configured model supports chat/LLM completion (excludes `kind: "embedding"`). */
export function isChatModel(model: ModelConfig): boolean {
  return (model.kind ?? "chat") !== "embedding";
}

/** Check whether a model is ready to execute (mock, keyless local endpoint, or configured secret). */
export function isModelReady(model: ModelConfig, secrets: SecretInfo[]): boolean {
  if (model.provider === "mock") return true;
  if (!model.api_key || !model.api_key.trim()) return true;
  const envKey = extractModelSecretKey(model.api_key);
  if (!envKey) return true;
  const info = secrets.find((s) => s.key === envKey);
  return Boolean(info?.is_set);
}

/**
 * Pick the best default chat model for new workflows:
 * 1) First ready non-mock chat model (configured API key or keyless local endpoint)
 * 2) `mock-smart` if registered
 * 3) Any ready chat model
 * 4) First registered chat model or `"mock-smart"`
 */
export function pickDefaultReadyModel(models: ModelConfig[], secrets: SecretInfo[]): string {
  const chatModels = models.filter(isChatModel);
  const readyReal = chatModels.find(
    (m) => m.provider !== "mock" && isModelReady(m, secrets),
  );
  if (readyReal) return readyReal.name;
  const mockSmart = chatModels.find((m) => m.name === "mock-smart");
  if (mockSmart) return mockSmart.name;
  const anyReady = chatModels.find((m) => isModelReady(m, secrets));
  if (anyReady) return anyReady.name;
  return chatModels[0]?.name ?? "mock-smart";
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
  doc: EditableWorkflowDoc,
  oldId: string,
  newId: string,
): EditableWorkflowDoc {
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
