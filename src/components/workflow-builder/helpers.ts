import { L } from "../../lib/i18n";
import { modelReadinessSuffix } from "../../lib/workflowI18n";
import {
  collectStateKeys,
  type EditableWorkflowDoc,
  extractOutputSchemaFields,
  type InputFieldSchemaRow,
  isModelReady,
  scanInputVariables,
  summarizeBranchTargets,
} from "../../lib/workflowSerializer";
import { createUniqueStepId } from "../../lib/workflowTemplates";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  ToolConfig,
  UnifiedToolInfo,
  WorkflowSummary,
  WorkflowTokenBudget,
} from "../../store/types";

export interface CaseRow {
  rowId: number;
  key: string;
  target: string;
}

export interface SelectOption {
  value: string;
  title: string;
}

export const TOKEN_WINDOW_PRESETS = ["10m", "1h", "24h", "7d"] as const;

export const INPUT_TYPE_OPTIONS: SelectOption[] = [
  { value: "string", title: "string" },
  { value: "number", title: "number" },
  { value: "integer", title: "integer" },
  { value: "boolean", title: "boolean" },
];

export const DEFAULT_OUTPUT_SCHEMA_TEMPLATE = JSON.stringify(
  {
    type: "object",
    properties: {
      result: { type: "string" },
    },
    required: ["result"],
    additionalProperties: false,
  },
  null,
  2,
);

let nextCaseRowId = 1;

export function createCaseRowId(): number {
  return nextCaseRowId++;
}

export function casesToRows(cases: Record<string, string> | undefined): CaseRow[] {
  const entries = Object.entries(cases ?? {});
  const ordered = [
    ...entries.filter(([k]) => k !== "default"),
    ...entries.filter(([k]) => k === "default"),
  ];
  return ordered.map(([key, target]) => ({
    rowId: createCaseRowId(),
    key,
    target,
  }));
}

export function rowsToCases(rows: CaseRow[], allowEmptyKey = false): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const k = row.key.trim();
    if (!k && (!allowEmptyKey || !row.target.trim())) continue;
    out[k] = row.target;
  }
  return out;
}

export function formatCompactTokens(n: number): string {
  if (n >= 1_000_000 && n % 1_000_000 === 0) return `${n / 1_000_000}M`;
  if (n >= 1_000 && n % 1_000 === 0) return `${n / 1_000}k`;
  return String(n);
}

export function formatTokenBudgetLabel(tb: WorkflowTokenBudget): string {
  const parts: string[] = [];
  if (typeof tb.max_tokens === "number" && tb.max_tokens > 0) {
    parts.push(`${formatCompactTokens(tb.max_tokens)} / ${tb.window || "1h"}`);
  }
  if (typeof tb.max_run_tokens === "number" && tb.max_run_tokens > 0) {
    parts.push(`${formatCompactTokens(tb.max_run_tokens)} / run`);
  }
  return parts.join(" · ") || "Token budget";
}

export function parsePositiveIntInput(raw: string): number | null {
  const digits = raw.replace(/[^\d]/g, "");
  if (!digits) return null;
  const n = Number(digits);
  return Number.isFinite(n) && n > 0 ? Math.round(n) : null;
}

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

export function mcpServerOfTool(t: UnifiedToolInfo): string | null {
  return typeof t.source === "object" && t.source && "mcp" in t.source ? t.source.mcp.server : null;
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
        'Enter a JSON array (e.g. ["/ask"]) or {{...}} template',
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

export function buildModelOptions(
  models: ModelConfig[],
  secrets: SecretInfo[],
  currentModel?: string | null,
  opts?: { includeWorkspaceDefault?: boolean; defaultModel?: string | null },
): SelectOption[] {
  const items: SelectOption[] = [];
  if (opts?.includeWorkspaceDefault) {
    const defLabel = opts.defaultModel?.trim();
    items.push({
      value: "__workspace_default__",
      title: defLabel
        ? L(`Workspace default (${defLabel})`, `跟随工作区默认 (${defLabel})`)
        : L("Workspace default (unset)", "跟随工作区默认（未设置）"),
    });
  }
  for (const m of models) {
    const ready = isModelReady(m, secrets);
    const suffix = modelReadinessSuffix(ready, m.provider === "mock");
    items.push({
      value: m.name,
      title: `${m.name} · ${suffix}`,
    });
  }
  if (currentModel && currentModel.trim() && !items.some((i) => i.value === currentModel)) {
    items.unshift({ value: currentModel, title: currentModel });
  }
  return items;
}

export function buildStepModelOptions(
  models: ModelConfig[],
  secrets: SecretInfo[],
  workflowModel?: string | null,
  defaultModel?: string | null,
): SelectOption[] {
  const inherited = workflowModel?.trim() || defaultModel?.trim() || L("workspace default", "工作区默认");
  return [
    {
      value: "__default__",
      title: L(
        `Use workflow default (${inherited})`,
        `继承工作流默认 (${inherited})`,
      ),
    },
    ...buildModelOptions(models, secrets, workflowModel),
  ];
}

export function buildNextStepOptions(
  doc: EditableWorkflowDoc | null,
  currentStepId: string | null,
): SelectOption[] {
  const others = (doc?.steps ?? [])
    .filter((s) => s.id !== currentStepId)
    .map((s) => ({ value: s.id, title: s.id }));
  return [
    { value: "__auto__", title: L("Auto (next in sequence)", "自动（按顺序执行下一步）") },
    { value: "__end__", title: L("__end__ (End workflow · 0 token)", "__end__（直接结束流程 · 0 Token）") },
    ...others,
  ];
}

export function buildBranchTargetOptions(
  doc: EditableWorkflowDoc | null,
  currentStepId: string | null,
): SelectOption[] {
  const others = (doc?.steps ?? [])
    .filter((s) => s.id !== currentStepId)
    .map((s) => ({ value: s.id, title: s.id }));
  return [
    ...others,
    { value: "__end__", title: L("__end__ (End workflow · 0 token)", "__end__（直接结束流程 · 0 Token）") },
  ];
}

export function buildOnLimitOptions(
  doc: EditableWorkflowDoc | null,
  currentStepId: string | null,
): SelectOption[] {
  return [
    { value: "__none__", title: L("Fail when exhausted", "超限直接失败") },
    ...buildBranchTargetOptions(doc, currentStepId),
  ];
}

export function buildWorkspaceWorkflowOptions(
  workflows: WorkflowSummary[] | undefined,
  currentWorkflowName: string,
): SelectOption[] {
  return (workflows ?? [])
    .filter((w) => w.name !== currentWorkflowName)
    .map((w) => ({
      value: w.name,
      title: w.description ? `${w.name} — ${w.description}` : w.name,
    }));
}

export function buildToolOptions(
  tools: UnifiedToolInfo[],
  currentTool?: string | null,
): SelectOption[] {
  const items = tools.map((t) => ({
    value: t.name,
    title: t.display_name ? `${t.display_name} (${t.name})` : t.name,
  }));
  if (currentTool && !items.some((i) => i.value === currentTool)) {
    items.unshift({ value: currentTool, title: currentTool });
  }
  return items;
}

/** Variable chips available to a step (inputs + state + preceding steps + loop + context). */
export function buildVariableChips(
  doc: EditableWorkflowDoc,
  inputRows: InputFieldSchemaRow[],
  step: StepDefinition,
  stepIndex: number,
): string[] {
  const chips: string[] = [];
  const seen = new Set<string>();
  const add = (tok: string) => {
    if (!seen.has(tok)) {
      seen.add(tok);
      chips.push(tok);
    }
  };

  const rowInputs = inputRows.map((r) => r.name.trim()).filter(Boolean);
  const scanned = scanInputVariables(doc);
  for (const inp of [...rowInputs, ...scanned]) {
    add(`{{input.${inp}}}`);
  }
  if (rowInputs.length === 0 && scanned.length === 0) {
    add("{{input.question}}");
  }

  const limit = stepIndex >= 0 ? stepIndex : doc.steps.length;

  const stateKeys = collectStateKeys(doc.steps, limit);
  for (const key of stateKeys) {
    add(`{{state.${key}}}`);
    add(`{{state.${key}?}}`);
  }

  const prevNonBranch = doc.steps.slice(0, limit).filter((s) => s.type !== "branch");
  if (prevNonBranch.length > 0) {
    add("{{steps.prev.output}}");
  }
  for (const prev of prevNonBranch) {
    add(`{{steps.${prev.id}.output}}`);
    for (const prop of extractOutputSchemaFields(prev.output_schema)) {
      add(`{{steps.${prev.id}.output.${prop}}}`);
    }
  }

  add(`{{loop.visits.${step.id}}}`);
  for (const st of doc.steps) {
    if (typeof st.max_visits === "number" && st.max_visits > 0) {
      add(`{{loop.visits.${st.id}}}`);
    }
  }

  add("{{context}}");
  return chips;
}

/** Output, state & loop expression chips useful for Branch `on` field. */
export function buildBranchOnChips(
  doc: EditableWorkflowDoc,
  stepIndex: number,
): string[] {
  const limit = stepIndex >= 0 ? stepIndex : doc.steps.length;
  const chips: string[] = [];
  const seen = new Set<string>();
  const add = (tok: string) => {
    if (!seen.has(tok)) {
      seen.add(tok);
      chips.push(tok);
    }
  };
  let addedPrevAlias = false;
  for (let i = limit - 1; i >= 0; i -= 1) {
    const prev = doc.steps[i];
    if (prev.type === "branch") continue;
    const fields = extractOutputSchemaFields(prev.output_schema);
    if (!addedPrevAlias) {
      for (const f of fields) {
        add(`{{steps.prev.output.${f}}}`);
      }
      add("{{steps.prev.output}}");
      addedPrevAlias = true;
    }
    for (const f of fields) {
      add(`{{steps.${prev.id}.output.${f}}}`);
    }
    add(`{{steps.${prev.id}.output}}`);
  }
  for (const key of collectStateKeys(doc.steps, limit)) {
    add(`{{state.${key}?}}`);
    add(`{{state.${key}}}`);
  }
  for (const st of doc.steps) {
    if (typeof st.max_visits === "number" && st.max_visits > 0) {
      add(`{{loop.visits.${st.id}}}`);
    }
  }
  return chips.slice(0, 12);
}

/** Upstream step output, state & item variable chips for Tool Step arguments. */
export function buildToolArgUpstreamChips(
  doc: EditableWorkflowDoc,
  step: StepDefinition,
  stepIndex: number,
): string[] {
  const limit = stepIndex >= 0 ? stepIndex : doc.steps.length;
  const chips: string[] = [];
  const seen = new Set<string>();
  const add = (tok: string) => {
    if (!seen.has(tok)) {
      seen.add(tok);
      chips.push(tok);
    }
  };

  if (step.foreach && step.foreach.trim()) {
    add(`{{${step.item_var?.trim() || "item"}}}`);
  }

  for (const key of collectStateKeys(doc.steps, limit)) {
    add(`{{state.${key}?}}`);
  }

  const upstreamSteps: StepDefinition[] = [];
  for (let i = limit - 1; i >= 0; i -= 1) {
    const prev = doc.steps[i];
    if (prev.type !== "branch") {
      upstreamSteps.push(prev);
    }
  }
  if (upstreamSteps.length > 0) {
    add("{{steps.prev.output}}");
  }
  for (const prev of upstreamSteps) {
    add(`{{steps.${prev.id}.output}}`);
    for (const f of extractOutputSchemaFields(prev.output_schema)) {
      add(`{{steps.${prev.id}.output.${f}}}`);
    }
  }
  return chips.slice(0, 8);
}

export function buildStepSummary(step: StepDefinition, doc: EditableWorkflowDoc): string {
  if (step.type === "tool") {
    if (step.tool) return `→ ${step.tool}`;
    const cnt = Object.keys(step.cases ?? {}).length;
    if (cnt > 0) return L(`${cnt} tool cases`, `${cnt} 条工具映射`);
    return L("(no tool selected)", "（未选择工具）");
  }
  if (step.type === "workflow") {
    if (step.workflow) return `⇒ ${step.workflow}`;
    const cnt = Object.keys(step.cases ?? {}).length;
    return L(`${cnt} routes`, `${cnt} 条子流路由`);
  }
  if (step.type === "branch") {
    const cnt = Object.keys(step.cases ?? {}).length;
    const targets = summarizeBranchTargets(step.cases);
    const base = L(`${cnt} cases`, `${cnt} 条分支`);
    return targets ? `${base} → ${targets}` : base;
  }
  if (step.type === "input") {
    const propsCount =
      step.form_schema &&
      typeof step.form_schema === "object" &&
      "properties" in step.form_schema &&
      step.form_schema.properties &&
      typeof step.form_schema.properties === "object"
        ? Object.keys(step.form_schema.properties as Record<string, unknown>).length
        : 0;
    return propsCount > 0
      ? L(`${propsCount} form fields`, `${propsCount} 个表单字段`)
      : L("form input", "人工表单输入");
  }
  if (step.type === "end") {
    const firstLine = (doc.prompts[step.id] ?? "")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find(Boolean);
    return firstLine
      ? `0 tok · ${firstLine}`
      : L("0 tok · Static return", "0 Token · 静态结束");
  }
  const parts: string[] = [];
  if (step.model) parts.push(step.model);
  if (step.tools && step.tools.length > 0) {
    parts.push(L(`${step.tools.length} tools`, `${step.tools.length} 工具`));
  }
  if (step.output_schema) parts.push("JSON");
  return parts.join(" · ");
}

export function renameStepInDoc(
  doc: EditableWorkflowDoc,
  oldId: string,
  nextId: string,
): EditableWorkflowDoc {
  const nextPrompts: Record<string, string> = { ...doc.prompts };
  if (oldId in nextPrompts) {
    nextPrompts[nextId] = nextPrompts[oldId];
    delete nextPrompts[oldId];
  }
  const nextSteps = doc.steps.map((s) => {
    const updatedCases = s.cases
      ? Object.fromEntries(
          Object.entries(s.cases).map(([k, v]) => [k, v === oldId ? nextId : v]),
        )
      : undefined;
    return {
      ...s,
      id: s.id === oldId ? nextId : s.id,
      next: s.next === oldId ? nextId : s.next,
      on_limit: s.on_limit === oldId ? nextId : s.on_limit,
      cases: updatedCases,
    };
  });
  return { ...doc, steps: nextSteps, prompts: nextPrompts };
}

export function moveStepInDoc(
  doc: EditableWorkflowDoc,
  index: number,
  delta: -1 | 1,
): EditableWorkflowDoc | null {
  const target = index + delta;
  if (target < 0 || target >= doc.steps.length) return null;
  const nextSteps = [...doc.steps];
  const [moved] = nextSteps.splice(index, 1);
  nextSteps.splice(target, 0, moved);
  return { ...doc, steps: nextSteps };
}

export function duplicateStepInDoc(
  doc: EditableWorkflowDoc,
  index: number,
): { nextDoc: EditableWorkflowDoc; newId: string } | null {
  const source = doc.steps[index];
  if (!source) return null;
  const newId = createUniqueStepId(
    `${source.id}_copy`,
    doc.steps.map((s) => s.id),
  );
  const cloned: StepDefinition = JSON.parse(JSON.stringify(source)) as StepDefinition;
  cloned.id = newId;
  const nextSteps = [...doc.steps];
  nextSteps.splice(index + 1, 0, cloned);
  const nextPrompts = { ...doc.prompts };
  if (source.type === "llm" || source.type === "end") {
    nextPrompts[newId] = doc.prompts[source.id] ?? "";
  }
  return { nextDoc: { ...doc, steps: nextSteps, prompts: nextPrompts }, newId };
}

export function deleteStepFromDoc(
  doc: EditableWorkflowDoc,
  index: number,
): { nextDoc: EditableWorkflowDoc; removedId: string; fallbackId: string | null } | null {
  if (doc.steps.length <= 1) return null;
  const removed = doc.steps[index];
  if (!removed) return null;
  const nextSteps = doc.steps
    .filter((_, i) => i !== index)
    .map((s) => ({
      ...s,
      next: s.next === removed.id ? undefined : s.next,
    }));
  const nextPrompts = { ...doc.prompts };
  delete nextPrompts[removed.id];
  const fallbackId = nextSteps[Math.max(0, index - 1)]?.id ?? nextSteps[0]?.id ?? null;
  return {
    nextDoc: { ...doc, steps: nextSteps, prompts: nextPrompts },
    removedId: removed.id,
    fallbackId,
  };
}

/** Count non-default fields belonging to the Workflow Settings `AdvancedSection`. */
export function countWorkflowAdvancedConfig(doc: EditableWorkflowDoc): number {
  let count = 0;
  if (doc.model.trim()) count += 1;
  if (doc.output_schema && Object.keys(doc.output_schema).length > 0) count += 1;
  if (doc.timeout && doc.timeout.trim()) count += 1;
  if (doc.max_tool_steps !== 5) count += 1;
  if (doc.max_workflow_steps !== 50) count += 1;
  if (typeof doc.max_depth === "number" && doc.max_depth !== 6) count += 1;
  if (typeof doc.max_context_chars === "number" && doc.max_context_chars !== 32000) count += 1;
  if (doc.token_budget) count += 1;
  if (doc.schedule) count += 1;
  if (Array.isArray(doc.triggers) && doc.triggers.length > 0) count += 1;
  return count;
}

/** Count non-default fields belonging to the Step Inspector `AdvancedSection`. */
export function countStepAdvancedConfig(step: StepDefinition): number {
  let count = 0;
  const isAction = step.type !== "branch" && step.type !== "end";
  // Shared Advanced
  if (isAction && step.next && step.next.trim()) count += 1;
  if (isAction && step.terminal) count += 1;
  if (step.set_state && Object.keys(step.set_state).length > 0) count += 1;
  if (isAction && step.append_context) count += 1;
  if (typeof step.max_visits === "number" || (step.on_limit && step.on_limit.trim())) count += 1;

  // Action modifiers
  if (isAction) {
    if (step.type !== "input") {
      if (
        (step.foreach && step.foreach.trim()) ||
        (step.item_var && step.item_var.trim() && step.item_var.trim() !== "item") ||
        (typeof step.concurrency === "number" && step.concurrency !== 1)
      ) {
        count += 1;
      }
      if (step.parallel && step.parallel.trim()) count += 1;
      if (step.checkpoint_key && step.checkpoint_key.trim()) count += 1;
      if (step.retry !== undefined && step.retry !== null) count += 1;
    }
    if (step.timeout && step.timeout.trim()) count += 1;
    if (step.on_error && step.on_error.trim()) count += 1;
  }

  // Per-type Advanced
  if (step.type === "llm") {
    if (step.model && step.model.trim()) count += 1;
    if (typeof step.temperature === "number") count += 1;
    if (Array.isArray(step.tools) && step.tools.length > 0) count += 1;
    if (Array.isArray(step.workflows) && step.workflows.length > 0) count += 1;
  } else if (step.type === "tool" || step.type === "workflow") {
    if (
      (step.on && step.on.trim()) ||
      (step.cases && Object.keys(step.cases).length > 0)
    ) {
      count += 1;
    }
  }

  return count;
}

/** Count non-default fields belonging to the Tool Editor `AdvancedSection`. */
export function countToolAdvancedConfig(opts: {
  timeoutMs: string | number;
  maxOutputChars: string | number;
  cwd?: string | null;
  envText?: string | null;
  hasExplicitParams: boolean;
  outputSchemaText?: string | null;
  toolType: ToolConfig["type"];
  tsRuntime?: "sandbox" | "host";
}): number {
  let count = 0;
  const timeout =
    typeof opts.timeoutMs === "number" ? opts.timeoutMs : Number.parseInt(opts.timeoutMs, 10);
  if (Number.isFinite(timeout) && timeout !== 10000) count += 1;
  const maxChars =
    typeof opts.maxOutputChars === "number"
      ? opts.maxOutputChars
      : Number.parseInt(opts.maxOutputChars, 10);
  if (Number.isFinite(maxChars) && maxChars !== 8000) count += 1;
  if (
    (opts.toolType === "bash" || (opts.toolType === "ts" && opts.tsRuntime === "host")) &&
    opts.cwd &&
    opts.cwd.trim()
  ) {
    count += 1;
  }
  if (opts.toolType === "ts" && opts.tsRuntime === "host" && opts.envText && opts.envText.trim()) {
    count += 1;
  }
  if (opts.hasExplicitParams) count += 1;
  if (opts.outputSchemaText && opts.outputSchemaText.trim()) count += 1;
  return count;
}

/** Preview inferred JSON Schema for bash/http/ts tools omitting explicit `parameters`. */
export function inferClientToolParameters(opts: {
  toolType: "bash" | "http" | "ts";
  argsLines: string[];
  url: string;
  headersText: string;
  bodyText: string;
}): Record<string, unknown> {
  if (opts.toolType === "ts") {
    return { type: "object" };
  }
  const sources: string[] = [];
  if (opts.toolType === "bash") {
    sources.push(...opts.argsLines);
  } else {
    sources.push(opts.url, opts.headersText, opts.bodyText);
  }
  const order: string[] = [];
  const reqMap = new Map<string, boolean>();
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

export interface BranchTailResolution {
  tailStepId: string | null;
  value: string;
  editable: boolean;
}

function collectAllBranchTargets(steps: StepDefinition[]): Set<string> {
  const targets = new Set<string>();
  for (const s of steps) {
    if (s.type !== "branch" || !s.cases) continue;
    for (const target of Object.values(s.cases)) {
      const t = target?.trim();
      if (t && t !== "__end__") targets.add(t);
    }
  }
  return targets;
}

/**
 * Mirror `workflow.rs` linear fallthrough walk to find the tail step controlled by
 * a branch case's `"Then"` selector.
 */
export function resolveBranchCaseTail(
  steps: StepDefinition[],
  targetStepId: string,
): BranchTailResolution {
  const target = targetStepId.trim();
  if (!target || target === "__end__") {
    return { tailStepId: null, value: "__end__", editable: false };
  }
  const startIdx = steps.findIndex((s) => s.id === target);
  if (startIdx < 0) {
    return { tailStepId: null, value: "__fallthrough__", editable: false };
  }

  const branchTargets = collectAllBranchTargets(steps);
  let cursor = startIdx;
  const visited = new Set<number>();

  while (!visited.has(cursor)) {
    visited.add(cursor);
    const step = steps[cursor];
    if (step.type === "end") {
      return { tailStepId: step.id, value: "__end__", editable: false };
    }
    if (step.type === "branch") {
      return { tailStepId: step.id, value: step.id, editable: false };
    }
    if (step.terminal) {
      return { tailStepId: step.id, value: "__end__", editable: true };
    }
    if (step.next && step.next.trim()) {
      const nx = step.next.trim();
      return {
        tailStepId: step.id,
        value: nx === "__end__" ? "__end__" : nx,
        editable: true,
      };
    }
    if (cursor + 1 >= steps.length || branchTargets.has(steps[cursor + 1].id)) {
      return { tailStepId: step.id, value: "__fallthrough__", editable: true };
    }
    cursor += 1;
  }

  const tail = steps[cursor];
  return { tailStepId: tail?.id ?? null, value: "__fallthrough__", editable: Boolean(tail) };
}

/** Apply `"Then"` selection (`"__end__"` or step id) to the resolved branch chain-tail step. */
export function applyBranchThen(
  steps: StepDefinition[],
  tailStepId: string,
  choice: string,
): StepDefinition[] {
  if (!tailStepId || !choice || choice === "__fallthrough__") return steps;
  return steps.map((s) => {
    if (s.id !== tailStepId || s.type === "end" || s.type === "branch") return s;
    if (choice === "__end__") {
      return { ...s, terminal: true, next: undefined };
    }
    return { ...s, terminal: false, next: choice };
  });
}

/** Count how many branch cases resolve to the same tail step id (for shared-tail notice). */
export function computeSharedBranchTailCounts(
  steps: StepDefinition[],
  caseTargets: string[],
): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const t of caseTargets) {
    const res = resolveBranchCaseTail(steps, t);
    if (res.tailStepId) {
      counts[res.tailStepId] = (counts[res.tailStepId] ?? 0) + 1;
    }
  }
  return counts;
}
