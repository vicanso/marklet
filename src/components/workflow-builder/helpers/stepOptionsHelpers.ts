import { L } from "../../../lib/i18n";
import { modelReadinessSuffix } from "../../../lib/workflowI18n";
import {
  collectStateKeys,
  deriveWorkflowSlug,
  type EditableWorkflowDoc,
  extractOutputSchemaFields,
  generateStepId,
  type InputFieldSchemaRow,
  isChatModel,
  isModelReady,
  renameStepIdAndReferences,
  scanInputVariables,
  validateStepId,
} from "../../../lib/workflowSerializer";
import { createUniqueStepId } from "../../../lib/workflowTemplates";
import { deleteStepInContext } from "../../workflow-flow/flowTree";

export {
  deriveWorkflowSlug,
  generateStepId,
  renameStepIdAndReferences,
  validateStepId,
};
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  ToolConfig,
  UnifiedToolInfo,
  WorkflowSummary,
  WorkflowTokenBudget,
} from "../../../store/types";

export interface SelectOption {
  value: string;
  title: string;
}

export const TOKEN_WINDOW_PRESETS = ["10m", "1h", "24h", "7d"] as const;

export const INPUT_TYPE_OPTIONS: SelectOption[] = [
  { value: "string", title: "string" },
  { value: "image", title: "image" },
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
  for (const m of models.filter(isChatModel)) {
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

function formatStepOptionTitle(step: StepDefinition): string {
  return step.title?.trim() ? `${step.title.trim()} (${step.id})` : step.id;
}

export function buildNextStepOptions(
  doc: EditableWorkflowDoc | null,
  currentStepId: string | null,
): SelectOption[] {
  const others = (doc?.steps ?? [])
    .filter((s) => s.id !== currentStepId)
    .map((s) => ({ value: s.id, title: formatStepOptionTitle(s) }));
  return [
    { value: "__auto__", title: L("Auto (next in sequence)", "自动（按顺序执行下一步）") },
    { value: "__end__", title: L("__end__ (End run)", "__end__（结束运行）") },
    ...others,
  ];
}

export function buildBranchTargetOptions(
  doc: EditableWorkflowDoc | null,
  currentStepId: string | null,
): SelectOption[] {
  const others = (doc?.steps ?? [])
    .filter((s) => s.id !== currentStepId)
    .map((s) => ({ value: s.id, title: formatStepOptionTitle(s) }));
  return [
    ...others,
    { value: "__end__", title: L("__end__ (End run)", "__end__（结束运行）") },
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
    .map((w) => {
      const display = w.title?.trim() ? `${w.title.trim()} (${w.name})` : w.name;
      return {
        value: w.name,
        title: w.description ? `${display} — ${w.description}` : display,
      };
    });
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

  if (doc.conversation) {
    add("{{conversation}}");
    add("{{conversation.key}}");
    add("{{conversation.last.output?}}");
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
    if (prev.type === "tool" || prev.type === "llm") {
      add(`{{steps.${prev.id}.meta.empty}}`);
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
    return L(`${cnt} routes`, `${cnt} 条工作流路由`);
  }
  if (step.type === "branch") {
    if (Array.isArray(step.rules) && step.rules.length > 0) {
      return L(`${step.rules.length} branch rules`, `${step.rules.length} 条条件分支`);
    }
    const expr = step.on?.trim();
    return expr
      ? L(`On: ${expr}`, `判断: ${expr}`)
      : L("(condition not set)", "（未配置判断条件）");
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
    return firstLine ? firstLine : L("End run", "结束运行");
  }
  const parts: string[] = [];
  if (step.model) parts.push(step.model);
  if (step.tools && step.tools.length > 0) {
    parts.push(L(`${step.tools.length} tools`, `${step.tools.length} 工具`));
  }
  if (step.citations === "required" || step.citations === "optional") {
    parts.push(L(`citations:${step.citations}`, `引用:${step.citations}`));
  }
  if (step.output_schema) parts.push("JSON");
  return parts.join(" · ");
}

function requiredToolArgNames(tool?: UnifiedToolInfo | null): string[] {
  const params = tool?.parameters as { required?: unknown } | undefined;
  if (Array.isArray(params?.required)) {
    return params.required.filter((x): x is string => typeof x === "string");
  }
  return [];
}

/**
 * Create a valid step definition (plus companion prompt/branch targets if needed)
 * using type-prefixed IDs (`llm_1`, `tool_1`, `workflow_1`, `branch_1`, `input_1`, `end_1`).
 */
export function createStepDefinition(
  kind: StepDefinition["type"],
  existingSteps: readonly StepDefinition[],
  opts?: {
    tools?: UnifiedToolInfo[];
    workflowNames?: readonly string[];
    anchorStepIndex?: number;
    toolName?: string;
    title?: string;
  },
): {
  steps: StepDefinition[];
  prompts: Record<string, string>;
  selectId: string;
} {
  const existingIds = existingSteps.map((s) => s.id);
  const startScan =
    opts?.anchorStepIndex !== undefined &&
    opts.anchorStepIndex >= 0 &&
    opts.anchorStepIndex < existingSteps.length
      ? opts.anchorStepIndex
      : existingSteps.length - 1;
  let prevStep: StepDefinition | undefined;
  for (let i = startScan; i >= 0; i -= 1) {
    const candidate = existingSteps[i];
    if (candidate && candidate.type !== "branch" && candidate.type !== "end") {
      prevStep = candidate;
      break;
    }
  }
  const titleProp = opts?.title?.trim() ? { title: opts.title.trim() } : {};

  if (kind === "workflow") {
    const id = generateStepId("workflow", existingIds);
    const defaultTarget = opts?.workflowNames?.[0] ?? "sub_workflow";
    const args: Record<string, unknown> = prevStep
      ? { upstream: `{{steps.${prevStep.id}.output}}`, question: "{{input.question?}}" }
      : { question: "{{input.question?}}" };
    return {
      steps: [{ id, ...titleProp, type: "workflow", workflow: defaultTarget, args }],
      prompts: {},
      selectId: id,
    };
  }

  if (kind === "llm") {
    const id = generateStepId("llm", existingIds);
    const prompt = prevStep
      ? `请结合上一步结果生成回复：\n- 上一步输出：{{steps.${prevStep.id}.output}}`
      : "请结合用户输入提供简洁清晰的回复：\n- 用户问题：{{input.question?}}";
    return {
      steps: [{ id, ...titleProp, type: "llm", terminal: existingSteps.length === 0 }],
      prompts: { [id]: prompt },
      selectId: id,
    };
  }

  if (kind === "tool") {
    const tools = opts?.tools ?? [];
    const isBuiltin = (src: UnifiedToolInfo["source"]) => src === "builtin";
    const isConnection = (src: UnifiedToolInfo["source"]) =>
      typeof src === "object" && src !== null && "connection" in src;
    const chosenTool = opts?.toolName
      ? tools.find((t) => t.name === opts.toolName)
      : (tools.find((t) => !isBuiltin(t.source) && !isConnection(t.source)) ??
          tools.find((t) => !isBuiltin(t.source)) ??
          tools[0]);
    const id = generateStepId("tool", existingIds);
    const args: Record<string, unknown> = {};
    for (const reqKey of requiredToolArgNames(chosenTool)) {
      args[reqKey] = `{{input.${reqKey}}}`;
    }
    return {
      steps: [
        {
          id,
          ...titleProp,
          type: "tool",
          tool: opts?.toolName ?? chosenTool?.name ?? "",
          args,
        },
      ],
      prompts: {},
      selectId: id,
    };
  }

  if (kind === "input") {
    const id = generateStepId("input", existingIds);
    return {
      steps: [
        {
          id,
          ...titleProp,
          type: "input",
          form_schema: {
            type: "object",
            properties: {
              confirm: { type: "string", title: "Decision" },
            },
            required: ["confirm"],
          },
        },
      ],
      prompts: { [id]: "Please provide input before continuing." },
      selectId: id,
    };
  }

  if (kind === "end") {
    const id = generateStepId("end", existingIds);
    return {
      steps: [{ id, ...titleProp, type: "end" }],
      prompts: { [id]: "当前无需继续处理，流程结束。" },
      selectId: id,
    };
  }

  const branchId = generateStepId("branch", existingIds);
  const taken = [...existingIds, branchId];
  const targetA = generateStepId("llm", taken);
  taken.push(targetA);
  const existingTerminal = existingSteps.find((s) => s.terminal);
  const onExpr = prevStep ? `{{steps.${prevStep.id}.output}}` : "{{input.route}}";

  if (existingTerminal) {
    return {
      steps: [
        {
          id: branchId,
          ...titleProp,
          type: "branch",
          on: onExpr,
          cases: {
            option_a: targetA,
            default: existingTerminal.id,
          },
        },
        {
          id: targetA,
          type: "llm",
          terminal: true,
        },
      ],
      prompts: {
        [targetA]: prevStep
          ? `处理匹配 option_a 的分支：\n- 上游输出：{{steps.${prevStep.id}.output}}`
          : "处理匹配 option_a 的分支：\n- 用户输入：{{input.question?}}",
      },
      selectId: branchId,
    };
  }

  const targetDefault = generateStepId("llm", taken);
  return {
    steps: [
      {
        id: branchId,
        ...titleProp,
        type: "branch",
        on: onExpr,
        cases: {
          option_a: targetA,
          default: targetDefault,
        },
      },
      {
        id: targetA,
        type: "llm",
        terminal: true,
      },
      {
        id: targetDefault,
        type: "llm",
        terminal: true,
      },
    ],
    prompts: {
      [targetA]: prevStep
        ? `处理匹配 option_a 的分支：\n- 上游输出：{{steps.${prevStep.id}.output}}`
        : "处理匹配 option_a 的分支：\n- 用户输入：{{input.question?}}",
      [targetDefault]: prevStep
        ? `处理默认分支：\n- 上游输出：{{steps.${prevStep.id}.output}}`
        : "处理默认分支：\n- 用户输入：{{input.question?}}",
    },
    selectId: branchId,
  };
}

export function renameStepInDoc(
  doc: EditableWorkflowDoc,
  oldId: string,
  nextId: string,
): EditableWorkflowDoc {
  return renameStepIdAndReferences(doc, oldId, nextId);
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
  if (
    source.type === "llm" ||
    source.type === "end" ||
    (source.type === "input" && source.id in doc.prompts)
  ) {
    nextPrompts[newId] = doc.prompts[source.id] ?? "";
  }
  return { nextDoc: { ...doc, steps: nextSteps, prompts: nextPrompts }, newId };
}

export function deleteStepFromDoc(
  doc: EditableWorkflowDoc,
  index: number,
): { nextDoc: EditableWorkflowDoc; removedId: string; fallbackId: string | null } | null {
  const removed = doc.steps[index];
  if (!removed) return null;
  return deleteStepInContext(doc, removed.id);
}

/** Count non-default fields belonging to the Workflow Settings `AdvancedSection`. */
export function countWorkflowAdvancedConfig(doc: EditableWorkflowDoc): number {
  let count = 0;
  if (doc.model.trim()) count += 1;
  if (doc.published) count += 1;
  if (doc.output_schema && Object.keys(doc.output_schema).length > 0) count += 1;
  if (doc.timeout && doc.timeout.trim()) count += 1;
  if (doc.max_tool_steps !== 5) count += 1;
  if (doc.max_workflow_steps !== 50) count += 1;
  if (typeof doc.max_depth === "number" && doc.max_depth !== 6) count += 1;
  if (typeof doc.max_context_chars === "number" && doc.max_context_chars !== 32000) count += 1;
  if (doc.token_budget) count += 1;
  if (doc.schedule) count += 1;
  if (doc.conversation) count += 1;
  if (Array.isArray(doc.triggers) && doc.triggers.length > 0) count += 1;
  return count;
}

/** Count non-default fields belonging to the Step Inspector `AdvancedSection`. */
export function countStepAdvancedConfig(step: StepDefinition): number {
  let count = 0;
  const isAction = step.type !== "branch" && step.type !== "end";
  if (isAction && step.next && step.next.trim()) count += 1;
  if (isAction && step.terminal) count += 1;
  if (step.set_state && Object.keys(step.set_state).length > 0) count += 1;
  if (isAction && step.transform && step.transform.trim()) count += 1;
  if (isAction && step.append_context) count += 1;
  if (typeof step.max_visits === "number" || (step.on_limit && step.on_limit.trim())) count += 1;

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

  if (step.type === "llm") {
    if (step.model && step.model.trim()) count += 1;
    if (typeof step.temperature === "number") count += 1;
    if (Array.isArray(step.tools) && step.tools.length > 0) count += 1;
    if (Array.isArray(step.workflows) && step.workflows.length > 0) count += 1;
    if (step.citations === "required" || step.citations === "optional") count += 1;
  } else if (step.type === "tool" || step.type === "workflow") {
    if (
      (step.on && step.on.trim()) ||
      (step.cases && Object.keys(step.cases).length > 0)
    ) {
      count += 1;
    }
    if (
      step.type === "workflow" &&
      step.actor &&
      (step.actor.id?.trim() || step.actor.display_name?.trim())
    ) {
      count += 1;
    }
    if (step.type === "workflow" && step.conversation?.key?.trim()) {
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
  allowedHostsText?: string | null;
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
  if (opts.toolType === "ts" && opts.envText && opts.envText.trim()) {
    count += 1;
  }
  if (
    opts.toolType === "ts" &&
    opts.tsRuntime !== "host" &&
    opts.allowedHostsText &&
    opts.allowedHostsText.trim()
  ) {
    count += 1;
  }
  if (opts.hasExplicitParams) count += 1;
  if (opts.outputSchemaText && opts.outputSchemaText.trim()) count += 1;
  return count;
}
