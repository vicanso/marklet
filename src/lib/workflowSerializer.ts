import type {
  ModelConfig,
  ParsedWorkflow,
  SecretInfo,
  StepDefinition,
  TriggerConfig,
  WorkflowTokenBudget,
} from "../store/types";

export interface ScheduleRuleModel {
  mode: "interval" | "cron";
  expression: string;
  days: string[];
  window: string;
  input?: Record<string, unknown>;
}

export interface WorkflowScheduleModel {
  enabled: boolean;
  mode: "interval" | "cron";
  expression: string;
  input?: Record<string, unknown>;
  rules?: ScheduleRuleModel[];
}

export type ScheduleApiSpec =
  | string
  | {
      enabled?: boolean;
      every?: string;
      cron?: string;
      input?: Record<string, unknown>;
      rules?: Array<{
        days?: string[];
        window?: string;
        every?: string;
        cron?: string;
        input?: Record<string, unknown>;
      }>;
    };

export interface InputFieldSchemaRow {
  name: string;
  title: string;
  type: "string" | "number" | "integer" | "boolean";
  description: string;
  defaultValue: string;
  required: boolean;
  enumValues: string[];
}

export interface EditableWorkflowDoc {
  name: string;
  description: string;
  model: string;
  is_single_prompt?: boolean;
  max_tool_steps: number;
  max_workflow_steps: number;
  max_depth?: number;
  max_context_chars?: number;
  timeout?: string;
  schedule: WorkflowScheduleModel | null;
  token_budget: WorkflowTokenBudget | null;
  triggers?: TriggerConfig[];
  input_schema: Record<string, unknown> | null;
  output_schema?: Record<string, unknown> | null;
  steps: StepDefinition[];
  prompts: Record<string, string>;
}

const INTERVAL_RE = /^(?:every\s+)?\d+\s*[smhd]$/i;
const YAML_RESERVED_SCALAR_RE =
  /^(?:true|false|yes|no|on|off|null|~|[-+]?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][-+]?\d+)?|0x[0-9a-fA-F]+|0o[0-7]+|\.inf|-\.inf|\.nan)$/i;
const YAML_UNSAFE_CHARS_RE = /[:#[\]{},&*!|>'"%@`?\n\r\t]|^\s|\s$|^[-?]\s|^-\s*$|^\{\{|\}\}/;

export function isIntervalExpression(expr: string): boolean {
  return INTERVAL_RE.test(expr.trim());
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return Boolean(v) && typeof v === "object" && !Array.isArray(v);
}

/** Whether a schedule model uses multiple rules or per-rule day/window/input constraints. */
export function isMultiRuleSchedule(model: WorkflowScheduleModel | null | undefined): boolean {
  if (!model) return false;
  const rules = model.rules ?? [];
  if (rules.length > 1) return true;
  if (rules.length === 1) {
    const r = rules[0];
    return (
      (Array.isArray(r.days) && r.days.some((d) => d.trim().length > 0)) ||
      Boolean(r.window && r.window.trim()) ||
      Boolean(r.input && Object.keys(r.input).length > 0)
    );
  }
  return false;
}

/** Hydrate a string or structured schedule (`WorkflowSchedule` / `ScheduledJobConfig.schedule`) into `WorkflowScheduleModel`. */
export function scheduleApiToModel(raw: unknown, enabledFallback = true): WorkflowScheduleModel {
  if (typeof raw === "string") {
    const expr = raw.trim() || "every 5m";
    const mode: "interval" | "cron" = isIntervalExpression(expr) ? "interval" : "cron";
    return {
      enabled: enabledFallback,
      mode,
      expression: expr,
    };
  }

  if (isPlainObject(raw)) {
    const enabled = typeof raw.enabled === "boolean" ? raw.enabled : enabledFallback;
    const baseInput =
      isPlainObject(raw.input) && Object.keys(raw.input).length > 0
        ? (JSON.parse(JSON.stringify(raw.input)) as Record<string, unknown>)
        : undefined;

    if (Array.isArray(raw.rules) && raw.rules.length > 0) {
      const rules: ScheduleRuleModel[] = raw.rules
        .filter((item): item is Record<string, unknown> => isPlainObject(item))
        .map((r) => {
          const everyStr = typeof r.every === "string" ? r.every.trim() : "";
          const cronStr = typeof r.cron === "string" ? r.cron.trim() : "";
          const exprStr = typeof r.expression === "string" ? r.expression.trim() : "";
          const expr = everyStr || cronStr || exprStr || "every 5m";
          const mode: "interval" | "cron" = cronStr
            ? "cron"
            : everyStr
              ? "interval"
              : isIntervalExpression(expr)
                ? "interval"
                : "cron";
          const days = Array.isArray(r.days)
            ? r.days
                .filter((d): d is string => typeof d === "string")
                .map((d) => d.trim())
                .filter(Boolean)
            : [];
          const windowStr = typeof r.window === "string" ? r.window.trim() : "";
          const ruleInput =
            isPlainObject(r.input) && Object.keys(r.input).length > 0
              ? (JSON.parse(JSON.stringify(r.input)) as Record<string, unknown>)
              : undefined;
          return {
            mode,
            expression: expr,
            days,
            window: windowStr,
            input: ruleInput,
          };
        });

      if (rules.length > 0) {
        const primary = rules[0];
        const multi =
          rules.length > 1 ||
          primary.days.length > 0 ||
          Boolean(primary.window) ||
          Boolean(primary.input);
        return {
          enabled,
          mode: primary.mode,
          expression: primary.expression,
          input: baseInput,
          rules: multi ? rules : undefined,
        };
      }
    }

    const everyStr = typeof raw.every === "string" ? raw.every.trim() : "";
    const cronStr = typeof raw.cron === "string" ? raw.cron.trim() : "";
    const exprStr = typeof raw.expression === "string" ? raw.expression.trim() : "";
    const expr = everyStr || cronStr || exprStr || "every 5m";
    const mode: "interval" | "cron" = cronStr
      ? "cron"
      : everyStr
        ? "interval"
        : isIntervalExpression(expr)
          ? "interval"
          : "cron";
    return {
      enabled,
      mode,
      expression: expr,
      input: baseInput,
    };
  }

  return {
    enabled: enabledFallback,
    mode: "interval",
    expression: "every 5m",
  };
}

/**
 * Convert `WorkflowScheduleModel` into canonical `WorkflowScheduleInput` JSON
 * accepted by `POST /api/v1/schedules/preview` and `ScheduledJobConfig.schedule`.
 */
export function scheduleModelToApiSpec(
  model: WorkflowScheduleModel,
  opts?: { includeEnabled?: boolean; includeInput?: boolean },
): ScheduleApiSpec {
  const includeEnabled = opts?.includeEnabled ?? true;
  const includeInput = opts?.includeInput ?? true;
  const hasBaseInput =
    includeInput && Boolean(model.input && Object.keys(model.input).length > 0);

  if (isMultiRuleSchedule(model)) {
    const apiRules = (model.rules ?? []).map((r) => {
      const expr = r.expression.trim();
      const isInterval = r.mode === "interval" || isIntervalExpression(expr);
      const days = r.days.map((d) => d.trim()).filter(Boolean);
      const win = r.window.trim();
      const ruleObj: {
        days?: string[];
        window?: string;
        every?: string;
        cron?: string;
        input?: Record<string, unknown>;
      } = {};
      if (days.length > 0) ruleObj.days = days;
      if (win) ruleObj.window = win;
      if (isInterval) {
        ruleObj.every = expr;
      } else {
        ruleObj.cron = expr;
      }
      if (includeInput && r.input && Object.keys(r.input).length > 0) {
        ruleObj.input = r.input;
      }
      return ruleObj;
    });

    const out: {
      enabled?: boolean;
      input?: Record<string, unknown>;
      rules: typeof apiRules;
    } = { rules: apiRules };
    if (includeEnabled) out.enabled = model.enabled;
    if (hasBaseInput && model.input) out.input = model.input;
    return out;
  }

  const expr = (model.expression || model.rules?.[0]?.expression || "").trim();
  if ((!includeEnabled || model.enabled) && !hasBaseInput) {
    return expr;
  }

  const isInterval = model.mode === "interval" || isIntervalExpression(expr);
  const out: {
    enabled?: boolean;
    every?: string;
    cron?: string;
    input?: Record<string, unknown>;
  } = {};
  if (isInterval) {
    out.every = expr;
  } else {
    out.cron = expr;
  }
  if (includeEnabled) out.enabled = model.enabled;
  if (hasBaseInput && model.input) out.input = model.input;
  return out;
}

/** Format a YAML key safely (quote boolean/numeric/special keys so serde_yaml reads them as strings). */
export function formatYamlKey(key: string): string {
  if (key.length === 0) return '""';
  if (YAML_RESERVED_SCALAR_RE.test(key) || /[^a-zA-Z0-9_.-]/.test(key)) {
    return JSON.stringify(key);
  }
  return key;
}

/** Format a scalar YAML value safely. */
export function formatYamlScalar(value: unknown): string {
  if (value === null || value === undefined) return "null";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return Number.isFinite(value) ? String(value) : "null";
  const str = String(value);
  if (str.length === 0) return '""';
  if (
    YAML_RESERVED_SCALAR_RE.test(str) ||
    YAML_UNSAFE_CHARS_RE.test(str) ||
    str.includes("{{") ||
    str.includes("}}")
  ) {
    return JSON.stringify(str);
  }
  return str;
}

function isPrimitive(value: unknown): boolean {
  return (
    value === null ||
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  );
}

/** Serialize an arbitrary JSON/YAML value as clean indented YAML lines (without leading key). */
function serializeYamlBlock(value: unknown, indent: number): string[] {
  const pad = " ".repeat(indent);

  if (value === null || value === undefined) {
    return [`${pad}null`];
  }
  if (isPrimitive(value)) {
    return [`${pad}${formatYamlScalar(value)}`];
  }

  if (Array.isArray(value)) {
    if (value.length === 0) return [`${pad}[]`];
    const lines: string[] = [];
    for (const item of value) {
      if (isPrimitive(item)) {
        lines.push(`${pad}- ${formatYamlScalar(item)}`);
      } else if (Array.isArray(item)) {
        if (item.length === 0) {
          lines.push(`${pad}- []`);
        } else {
          lines.push(`${pad}-`);
          lines.push(...serializeYamlBlock(item, indent + 2));
        }
      } else if (typeof item === "object" && item !== null) {
        const entries = Object.entries(item as Record<string, unknown>).filter(
          ([, v]) => v !== undefined,
        );
        if (entries.length === 0) {
          lines.push(`${pad}- {}`);
        } else {
          entries.forEach(([k, v], idx) => {
            const prefix = idx === 0 ? `${pad}- ` : `${pad}  `;
            lines.push(...serializeYamlKeyValue(prefix, indent + 2, k, v));
          });
        }
      }
    }
    return lines;
  }

  const entries = Object.entries(value as Record<string, unknown>).filter(
    ([, v]) => v !== undefined,
  );
  if (entries.length === 0) return [`${pad}{}`];

  const lines: string[] = [];
  for (const [k, v] of entries) {
    lines.push(...serializeYamlKeyValue(pad, indent, k, v));
  }
  return lines;
}

function serializeYamlKeyValue(
  prefix: string,
  baseIndent: number,
  key: string,
  value: unknown,
): string[] {
  const formattedKey = formatYamlKey(key);

  if (value === null || value === undefined || isPrimitive(value)) {
    return [`${prefix}${formattedKey}: ${formatYamlScalar(value)}`];
  }

  if (Array.isArray(value)) {
    if (value.length === 0) {
      return [`${prefix}${formattedKey}: []`];
    }
    if (value.every(isPrimitive)) {
      const inline = `[${value.map((v) => JSON.stringify(v)).join(", ")}]`;
      if (inline.length <= 76 && !inline.includes("\n")) {
        return [`${prefix}${formattedKey}: ${inline}`];
      }
    }
    return [
      `${prefix}${formattedKey}:`,
      ...serializeYamlBlock(value, baseIndent + 2),
    ];
  }

  const entries = Object.entries(value as Record<string, unknown>).filter(
    ([, v]) => v !== undefined,
  );
  if (entries.length === 0) {
    return [`${prefix}${formattedKey}: {}`];
  }
  return [
    `${prefix}${formattedKey}:`,
    ...serializeYamlBlock(value, baseIndent + 2),
  ];
}

/** Fallback parser for `## <step_id>` sections from raw Markdown body. */
export function extractPromptsFromMarkdown(rawMarkdown: string): Record<string, string> {
  const normalized = rawMarkdown.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const lines = normalized.split("\n");
  let bodyStart = 0;
  if (lines[0]?.trim() === "---") {
    const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
    if (endIdx !== -1) bodyStart = endIdx + 1;
  }

  const prompts: Record<string, string> = {};
  const headingRe = /^##\s+([A-Za-z0-9_.-]+)\s*$/;
  let currentId: string | null = null;
  let buf: string[] = [];

  for (let i = bodyStart; i < lines.length; i += 1) {
    const line = lines[i];
    const match = headingRe.exec(line);
    if (match) {
      if (currentId !== null) {
        prompts[currentId] = buf.join("\n").trim();
      }
      currentId = match[1];
      buf = [];
    } else if (currentId !== null) {
      buf.push(line);
    }
  }
  if (currentId !== null) {
    prompts[currentId] = buf.join("\n").trim();
  }
  return prompts;
}

/** Convert daemon `ParsedWorkflow` (+ optional raw markdown fallback) into an editable structured doc. */
export function parsedToEditableDoc(
  parsed: ParsedWorkflow,
  rawMarkdown?: string,
): EditableWorkflowDoc {
  const prompts: Record<string, string> = {};
  if (parsed.prompts && typeof parsed.prompts === "object") {
    for (const [stepId, section] of Object.entries(parsed.prompts)) {
      if (section && typeof section.template === "string") {
        prompts[stepId] = section.template;
      }
    }
  } else if (rawMarkdown) {
    Object.assign(prompts, extractPromptsFromMarkdown(rawMarkdown));
  }

  let schedule: WorkflowScheduleModel | null = null;
  if (
    parsed.schedule &&
    (parsed.schedule.expression ||
      (Array.isArray(parsed.schedule.rules) && parsed.schedule.rules.length > 0))
  ) {
    schedule = scheduleApiToModel(parsed.schedule, parsed.schedule.enabled !== false);
  }

  let tokenBudget: WorkflowTokenBudget | null = null;
  if (parsed.token_budget) {
    tokenBudget = {
      enabled: parsed.token_budget.enabled !== false,
      window: (parsed.token_budget.window || "1h").trim() || "1h",
      max_tokens:
        typeof parsed.token_budget.max_tokens === "number" && parsed.token_budget.max_tokens > 0
          ? parsed.token_budget.max_tokens
          : null,
      max_run_tokens:
        typeof parsed.token_budget.max_run_tokens === "number" &&
        parsed.token_budget.max_run_tokens > 0
          ? parsed.token_budget.max_run_tokens
          : null,
    };
  }

  const inputSchema =
    parsed.input_schema &&
    typeof parsed.input_schema === "object" &&
    !Array.isArray(parsed.input_schema)
      ? (JSON.parse(JSON.stringify(parsed.input_schema)) as Record<string, unknown>)
      : null;

  const outputSchema =
    parsed.output_schema &&
    typeof parsed.output_schema === "object" &&
    !Array.isArray(parsed.output_schema)
      ? (JSON.parse(JSON.stringify(parsed.output_schema)) as Record<string, unknown>)
      : null;

  const steps: StepDefinition[] = (parsed.steps ?? []).map((st) => {
    const isAction = st.type !== "branch" && st.type !== "end";
    return {
      id: st.id,
      type: st.type,
      tool: st.tool ?? undefined,
      workflow: st.workflow ?? undefined,
      foreach: isAction ? (st.foreach ?? undefined) : undefined,
      item_var: isAction ? (st.item_var ?? undefined) : undefined,
      concurrency:
        isAction && typeof st.concurrency === "number" ? st.concurrency : undefined,
      parallel: isAction ? (st.parallel ?? undefined) : undefined,
      checkpoint_key: isAction ? (st.checkpoint_key ?? undefined) : undefined,
      retry: isAction && st.retry ? JSON.parse(JSON.stringify(st.retry)) : undefined,
      timeout: isAction ? (st.timeout ?? undefined) : undefined,
      on_error: isAction ? (st.on_error ?? undefined) : undefined,
      args: st.args ? (JSON.parse(JSON.stringify(st.args)) as Record<string, unknown>) : undefined,
      model: st.model ?? undefined,
      temperature: typeof st.temperature === "number" ? st.temperature : undefined,
      tools: Array.isArray(st.tools) ? [...st.tools] : undefined,
      workflows: Array.isArray(st.workflows) && st.workflows.length > 0 ? [...st.workflows] : undefined,
      output_schema:
        st.output_schema !== undefined && st.output_schema !== null
          ? JSON.parse(JSON.stringify(st.output_schema))
          : undefined,
      form_schema:
        st.type === "input" && st.form_schema !== undefined && st.form_schema !== null
          ? JSON.parse(JSON.stringify(st.form_schema))
          : undefined,
      on: st.on ?? undefined,
      cases: st.cases ? { ...st.cases } : undefined,
      next: isAction ? (st.next ?? undefined) : undefined,
      max_visits: typeof st.max_visits === "number" ? st.max_visits : undefined,
      on_limit: st.on_limit ?? undefined,
      set_state: st.set_state
        ? (JSON.parse(JSON.stringify(st.set_state)) as Record<string, unknown>)
        : undefined,
      terminal: isAction ? Boolean(st.terminal) : false,
      append_context: isAction ? Boolean(st.append_context) : false,
    };
  });

  return {
    name: parsed.name ?? "",
    description: parsed.description ?? "",
    model: parsed.model ?? "",
    is_single_prompt: Boolean(parsed.is_single_prompt),
    max_tool_steps: typeof parsed.max_tool_steps === "number" ? parsed.max_tool_steps : 5,
    max_workflow_steps:
      typeof parsed.max_workflow_steps === "number" ? parsed.max_workflow_steps : 50,
    max_depth: typeof parsed.max_depth === "number" ? parsed.max_depth : undefined,
    max_context_chars:
      typeof parsed.max_context_chars === "number" ? parsed.max_context_chars : undefined,
    timeout: parsed.timeout ?? undefined,
    schedule,
    token_budget: tokenBudget,
    triggers: Array.isArray(parsed.triggers)
      ? (JSON.parse(JSON.stringify(parsed.triggers)) as TriggerConfig[])
      : [],
    input_schema: inputSchema,
    output_schema: outputSchema,
    steps,
    prompts,
  };
}

function serializeStringMapYaml(
  fieldName: string,
  map: Record<string, string> | undefined,
): string[] {
  const entries = Object.entries(map ?? {}).filter(
    ([k, v]) => k.length > 0 || (fieldName === "cases" && v.trim().length > 0),
  );
  if (entries.length === 0) {
    return [`    ${fieldName}: {}`];
  }
  const lines = [`    ${fieldName}:`];
  const ordered = [
    ...entries.filter(([k]) => k !== "default"),
    ...entries.filter(([k]) => k === "default"),
  ];
  for (const [k, target] of ordered) {
    lines.push(`      ${formatYamlKey(k)}: ${formatYamlScalar(target)}`);
  }
  return lines;
}

/** Losslessly serialize an `EditableWorkflowDoc` into canonical Marklet Workflow Markdown. */
export function serializeWorkflowMarkdown(doc: EditableWorkflowDoc): string {
  const fm: string[] = ["---"];

  fm.push(`name: ${formatYamlScalar(doc.name.trim() || "untitled_workflow")}`);

  if (doc.description.trim()) {
    fm.push(`description: ${formatYamlScalar(doc.description.trim())}`);
  }

  if (doc.model.trim()) {
    fm.push(`model: ${formatYamlScalar(doc.model.trim())}`);
  }

  const maxToolSteps = Math.max(1, Math.round(doc.max_tool_steps || 5));
  if (!doc.is_single_prompt || maxToolSteps !== 5) {
    fm.push(`max_tool_steps: ${maxToolSteps}`);
  }

  const maxWorkflowSteps = Math.max(1, Math.round(doc.max_workflow_steps || 50));
  if (maxWorkflowSteps !== 50) {
    fm.push(`max_workflow_steps: ${maxWorkflowSteps}`);
  }

  if (typeof doc.max_depth === "number" && doc.max_depth !== 6) {
    fm.push(`max_depth: ${Math.max(1, Math.round(doc.max_depth))}`);
  }
  if (typeof doc.max_context_chars === "number" && doc.max_context_chars !== 32000) {
    fm.push(`max_context_chars: ${Math.max(1000, Math.round(doc.max_context_chars))}`);
  }
  if (doc.timeout && doc.timeout.trim().length > 0) {
    fm.push(`timeout: ${formatYamlScalar(doc.timeout.trim())}`);
  }

  if (doc.schedule) {
    const hasBaseInput =
      doc.schedule.input !== undefined && Object.keys(doc.schedule.input).length > 0;
    if (isMultiRuleSchedule(doc.schedule)) {
      const validRules = (doc.schedule.rules ?? []).filter((r) => r.expression.trim().length > 0);
      if (validRules.length > 0) {
        fm.push("schedule:");
        fm.push(`  enabled: ${doc.schedule.enabled ? "true" : "false"}`);
        if (hasBaseInput && doc.schedule.input) {
          fm.push(...serializeYamlKeyValue("  ", 2, "input", doc.schedule.input));
        }
        fm.push("  rules:");
        for (const rule of validRules) {
          const days = rule.days.map((d) => d.trim()).filter(Boolean);
          const win = rule.window.trim();
          const expr = rule.expression.trim();
          const isInterval = rule.mode === "interval" || isIntervalExpression(expr);
          const ruleEntries: Array<[string, unknown]> = [];
          if (days.length > 0) ruleEntries.push(["days", days]);
          if (win) ruleEntries.push(["window", win]);
          ruleEntries.push([isInterval ? "every" : "cron", expr]);
          if (rule.input && Object.keys(rule.input).length > 0) {
            ruleEntries.push(["input", rule.input]);
          }
          ruleEntries.forEach(([k, v], entryIdx) => {
            const prefix = entryIdx === 0 ? "    - " : "      ";
            if (k === "window" || k === "every" || k === "cron") {
              fm.push(`${prefix}${k}: ${JSON.stringify(String(v))}`);
            } else {
              fm.push(...serializeYamlKeyValue(prefix, 6, k, v));
            }
          });
        }
      }
    } else if (doc.schedule.expression.trim()) {
      const expr = doc.schedule.expression.trim();
      if (doc.schedule.enabled && !hasBaseInput) {
        fm.push(`schedule: ${JSON.stringify(expr)}`);
      } else {
        fm.push("schedule:");
        const isInterval =
          doc.schedule.mode === "interval" || isIntervalExpression(expr);
        if (isInterval) {
          fm.push(`  every: ${JSON.stringify(expr)}`);
        } else {
          fm.push(`  cron: ${JSON.stringify(expr)}`);
        }
        fm.push(`  enabled: ${doc.schedule.enabled ? "true" : "false"}`);
        if (hasBaseInput && doc.schedule.input) {
          fm.push(...serializeYamlKeyValue("  ", 2, "input", doc.schedule.input));
        }
      }
    }
  }

  if (doc.token_budget) {
    const maxWin =
      typeof doc.token_budget.max_tokens === "number" && doc.token_budget.max_tokens > 0
        ? Math.round(doc.token_budget.max_tokens)
        : null;
    const maxRun =
      typeof doc.token_budget.max_run_tokens === "number" && doc.token_budget.max_run_tokens > 0
        ? Math.round(doc.token_budget.max_run_tokens)
        : null;
    if (maxWin !== null || maxRun !== null) {
      fm.push("token_budget:");
      fm.push(`  enabled: ${doc.token_budget.enabled !== false ? "true" : "false"}`);
      const winExpr = (doc.token_budget.window || "1h").trim() || "1h";
      fm.push(`  window: ${formatYamlScalar(winExpr)}`);
      if (maxWin !== null) {
        fm.push(`  max_tokens: ${maxWin}`);
      }
      if (maxRun !== null) {
        fm.push(`  max_run_tokens: ${maxRun}`);
      }
    }
  }

  if (Array.isArray(doc.triggers) && doc.triggers.length > 0) {
    const cleanedTriggers = doc.triggers.map((trig) => {
      const obj: Record<string, unknown> = {
        type: trig.type,
      };
      if (trig.id && trig.id.trim()) obj.id = trig.id.trim();
      if (trig.enabled === false) obj.enabled = false;
      if (trig.type === "webhook" && trig.secret && trig.secret.trim()) {
        obj.secret = trig.secret.trim();
      }
      if (trig.type === "file_watch") {
        obj.paths = Array.isArray(trig.paths)
          ? trig.paths.map((p) => p.trim()).filter(Boolean)
          : [];
        if (Array.isArray(trig.events) && trig.events.length > 0) {
          obj.events = trig.events.map((e) => e.trim()).filter(Boolean);
        }
        if (trig.debounce && trig.debounce.trim()) {
          obj.debounce = trig.debounce.trim();
        }
      }
      if (trig.input && typeof trig.input === "object" && Object.keys(trig.input).length > 0) {
        obj.input = trig.input;
      }
      return obj;
    });
    fm.push(...serializeYamlKeyValue("", 0, "triggers", cleanedTriggers));
  }

  if (doc.input_schema && Object.keys(doc.input_schema).length > 0) {
    fm.push(...serializeYamlKeyValue("", 0, "input_schema", doc.input_schema));
  }
  if (doc.output_schema && Object.keys(doc.output_schema).length > 0) {
    fm.push(...serializeYamlKeyValue("", 0, "output_schema", doc.output_schema));
  }

  if (!doc.is_single_prompt) {
    if (doc.steps.length === 0) {
      fm.push("steps: []");
    } else {
      fm.push("steps:");
      doc.steps.forEach((step, idx) => {
        if (idx > 0) fm.push("");
        fm.push(`  - id: ${formatYamlScalar(step.id)}`);
        fm.push(`    type: ${step.type}`);
        const isAction = step.type !== "branch" && step.type !== "end";

        if (step.type === "tool") {
          if (step.tool && step.tool.trim()) {
            fm.push(`    tool: ${formatYamlScalar(step.tool.trim())}`);
          } else {
            if (step.on !== undefined && step.on !== null && step.on.trim()) {
              fm.push(`    on: ${JSON.stringify(step.on)}`);
            }
            if (step.cases && Object.keys(step.cases).length > 0) {
              fm.push(...serializeStringMapYaml("cases", step.cases));
            }
          }
          const args = step.args ?? {};
          if (Object.keys(args).length === 0) {
            fm.push("    args: {}");
          } else {
            fm.push(...serializeYamlKeyValue("    ", 4, "args", args));
          }
        } else if (step.type === "llm") {
          if (step.model && step.model.trim()) {
            fm.push(`    model: ${formatYamlScalar(step.model.trim())}`);
          }
          if (typeof step.temperature === "number" && Number.isFinite(step.temperature)) {
            fm.push(`    temperature: ${step.temperature}`);
          }
          if (Array.isArray(step.tools) && step.tools.length > 0) {
            const inline = `[${step.tools.map((t) => JSON.stringify(t)).join(", ")}]`;
            if (inline.length <= 72) {
              fm.push(`    tools: ${inline}`);
            } else {
              fm.push("    tools:");
              for (const t of step.tools) {
                fm.push(`      - ${formatYamlScalar(t)}`);
              }
            }
          }
          if (Array.isArray(step.workflows) && step.workflows.length > 0) {
            const inline = `[${step.workflows.map((w) => JSON.stringify(w)).join(", ")}]`;
            if (inline.length <= 72) {
              fm.push(`    workflows: ${inline}`);
            } else {
              fm.push("    workflows:");
              for (const w of step.workflows) {
                fm.push(`      - ${formatYamlScalar(w)}`);
              }
            }
          }
          if (step.output_schema && typeof step.output_schema === "object") {
            fm.push(...serializeYamlKeyValue("    ", 4, "output_schema", step.output_schema));
          }
        } else if (step.type === "branch") {
          if (step.on !== undefined && step.on !== null) {
            fm.push(`    on: ${JSON.stringify(step.on)}`);
          }
          fm.push(...serializeStringMapYaml("cases", step.cases));
        } else if (step.type === "workflow") {
          if (step.workflow && step.workflow.trim()) {
            fm.push(`    workflow: ${formatYamlScalar(step.workflow.trim())}`);
          } else {
            if (step.on !== undefined && step.on !== null && step.on.trim()) {
              fm.push(`    on: ${JSON.stringify(step.on)}`);
            }
            if (step.cases && Object.keys(step.cases).length > 0) {
              fm.push(...serializeStringMapYaml("cases", step.cases));
            }
          }
          const args = step.args ?? {};
          if (Object.keys(args).length > 0) {
            fm.push(...serializeYamlKeyValue("    ", 4, "args", args));
          }
        } else if (step.type === "input") {
          if (step.form_schema && typeof step.form_schema === "object") {
            fm.push(...serializeYamlKeyValue("    ", 4, "form_schema", step.form_schema));
          }
        }

        if (isAction) {
          if (step.type !== "input") {
            if (step.foreach && step.foreach.trim()) {
              fm.push(`    foreach: ${JSON.stringify(step.foreach.trim())}`);
            }
            if (step.item_var && step.item_var.trim() && step.item_var.trim() !== "item") {
              fm.push(`    item_var: ${formatYamlScalar(step.item_var.trim())}`);
            }
            if (
              typeof step.concurrency === "number" &&
              Number.isFinite(step.concurrency) &&
              step.concurrency !== 1
            ) {
              fm.push(`    concurrency: ${Math.round(step.concurrency)}`);
            }
            if (step.parallel && step.parallel.trim()) {
              fm.push(`    parallel: ${formatYamlScalar(step.parallel.trim())}`);
            }
            if (step.checkpoint_key && step.checkpoint_key.trim()) {
              fm.push(`    checkpoint_key: ${JSON.stringify(step.checkpoint_key.trim())}`);
            }
            if (typeof step.retry === "number") {
              fm.push(`    retry: ${Math.round(step.retry)}`);
            } else if (step.retry && typeof step.retry === "object") {
              fm.push("    retry:");
              fm.push(`      max_attempts: ${Math.round(step.retry.max_attempts)}`);
              if (
                step.retry.backoff &&
                step.retry.backoff.trim() &&
                step.retry.backoff.trim() !== "1s"
              ) {
                fm.push(`      backoff: ${formatYamlScalar(step.retry.backoff.trim())}`);
              }
            }
          }
          if (step.timeout && step.timeout.trim()) {
            fm.push(`    timeout: ${formatYamlScalar(step.timeout.trim())}`);
          }
          if (step.on_error && step.on_error.trim()) {
            fm.push(`    on_error: ${formatYamlScalar(step.on_error.trim())}`);
          }
        }
        if (typeof step.max_visits === "number" && step.max_visits >= 1) {
          fm.push(`    max_visits: ${Math.round(step.max_visits)}`);
        }
        if (step.on_limit && step.on_limit.trim()) {
          fm.push(`    on_limit: ${formatYamlScalar(step.on_limit.trim())}`);
        }
        if (step.set_state && Object.keys(step.set_state).length > 0) {
          fm.push(...serializeYamlKeyValue("    ", 4, "set_state", step.set_state));
        }

        if (isAction) {
          if (step.append_context) {
            fm.push("    append_context: true");
          }
          if (step.terminal) {
            fm.push("    terminal: true");
          }
          if (step.next && step.next.trim()) {
            fm.push(`    next: ${formatYamlScalar(step.next.trim())}`);
          }
        }
      });
    }
  }

  fm.push("---");

  if (doc.is_single_prompt) {
    const rawBody = (doc.prompts.main ?? Object.values(doc.prompts)[0] ?? "").trim();
    if (!rawBody) {
      return `${fm.join("\n")}\n`;
    }
    return `${fm.join("\n")}\n\n${rawBody}\n`;
  }

  // Emit `## <step_id>` prompt sections in step order for all LLM steps,
  // plus preserve any remaining non-empty prompt sections to keep serialization lossless.
  const bodyBlocks: string[] = [];
  const emitted = new Set<string>();

  for (const step of doc.steps) {
    if (step.type !== "llm" && step.type !== "end" && step.type !== "input") continue;
    const body = (doc.prompts[step.id] ?? "").trim();
    if ((step.type === "end" || step.type === "input") && !body) continue;
    emitted.add(step.id);
    bodyBlocks.push(`## ${step.id}\n${body}`);
  }

  for (const [stepId, body] of Object.entries(doc.prompts)) {
    if (emitted.has(stepId)) continue;
    if (body.trim()) {
      bodyBlocks.push(`## ${stepId}\n${body.trim()}`);
    }
  }

  if (bodyBlocks.length === 0) {
    return `${fm.join("\n")}\n`;
  }
  return `${fm.join("\n")}\n\n${bodyBlocks.join("\n\n")}\n`;
}

/** Materialize a single-prompt Workflow into standard multi-step `steps: [main]` + `## main` form. */
export function convertToMultiStep(doc: EditableWorkflowDoc): EditableWorkflowDoc {
  const promptBody = doc.prompts.main ?? Object.values(doc.prompts)[0] ?? "";
  return {
    ...doc,
    is_single_prompt: false,
    steps:
      doc.steps.length > 0
        ? doc.steps
        : [{ id: "main", type: "llm", terminal: true }],
    prompts: {
      ...doc.prompts,
      main: promptBody,
    },
  };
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
    const type: InputFieldSchemaRow["type"] =
      rawType === "number" || rawType === "integer" || rawType === "boolean"
        ? rawType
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

    const entry: Record<string, unknown> = { type: row.type };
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
 * Pick the best default model for new workflows:
 * 1) First ready non-mock model (configured API key or keyless local endpoint)
 * 2) `mock-smart` if registered
 * 3) Any ready model
 * 4) First registered model or `"mock-smart"`
 */
export function pickDefaultReadyModel(models: ModelConfig[], secrets: SecretInfo[]): string {
  const readyReal = models.find(
    (m) => m.provider !== "mock" && isModelReady(m, secrets),
  );
  if (readyReal) return readyReal.name;
  const mockSmart = models.find((m) => m.name === "mock-smart");
  if (mockSmart) return mockSmart.name;
  const anyReady = models.find((m) => isModelReady(m, secrets));
  if (anyReady) return anyReady.name;
  return models[0]?.name ?? "mock-smart";
}
