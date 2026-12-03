import type { StepDefinition, UnifiedToolInfo } from "../store/types";
import { buildDataQaWorkflowTemplate, type DataQaSqlSelection } from "./dataQaTemplate";

export type WorkflowTemplateId =
  | "simple"
  | "tool_pipeline"
  | "decision_loop"
  | "composable_loop_router"
  | "data_qa_assistant";

export interface BuiltinTemplateDescriptor {
  id: WorkflowTemplateId;
  titleEn: string;
  titleZh: string;
  summaryEn: string;
  summaryZh: string;
  stepCount: number;
}

export const BUILTIN_WORKFLOW_TEMPLATES: readonly BuiltinTemplateDescriptor[] = [
  {
    id: "simple",
    titleEn: "Single Step",
    titleZh: "基础单步",
    summaryEn: "One concise LLM step taking `{{input.question}}`.",
    summaryZh: "单个 LLM 推理步骤，直接响应 `{{input.question}}`。",
    stepCount: 1,
  },
  {
    id: "tool_pipeline",
    titleEn: "Tool Pipeline",
    titleZh: "工具采集",
    summaryEn: "Fetch structured data with a tool, then synthesize an answer.",
    summaryZh: "先调用工具采集数据，再由模型归纳生成结论。",
    stepCount: 2,
  },
  {
    id: "decision_loop",
    titleEn: "Decision Loop",
    titleZh: "决策循环",
    summaryEn: "Fetch → triage → intent branch → context accumulation → evaluate loop.",
    summaryZh: "数据采集 → 触发判断 → 意图分支 → 上下文累加 → 循环评估骨架。",
    stepCount: 11,
  },
  {
    id: "composable_loop_router",
    titleEn: "Composable Loop",
    titleZh: "可组合循环",
    summaryEn: "Intent classify + Evidence Log + Workflow State + Loop Budget (`max_visits` / `on_limit`).",
    summaryZh: "意图分流 + Evidence Log + Workflow State + Loop Budget 兜底收口。",
    stepCount: 5,
  },
  {
    id: "data_qa_assistant",
    titleEn: "Data Q&A assistant",
    titleZh: "数据答疑助手",
    summaryEn: "Pick SQL tables and/or Knowledge Bases to generate a cited Q&A workflow with empty-result fallback.",
    summaryZh: "引导勾选 SQL 数据表与知识库，生成带引用校验、参与者控制与空结果分支的答疑工作流。",
    stepCount: 4,
  },
];

function requiredArgNames(tool: UnifiedToolInfo): string[] {
  const params = tool.parameters as { required?: unknown; properties?: unknown } | undefined;
  if (Array.isArray(params?.required)) {
    return params.required.filter((x): x is string => typeof x === "string");
  }
  return [];
}

function requiredArgLines(tool: UnifiedToolInfo, indent: string): string[] {
  const req = requiredArgNames(tool);
  if (req.length === 0) return [];
  return req.map((k) => `${indent}${k}: "{{input.${k}}}"`);
}

export function createUniqueStepId(base: string, existingIds: string[]): string {
  const clean = base.replace(/[^a-zA-Z0-9_.-]+/g, "_").replace(/^_+|_+$/g, "") || "step";
  const taken = new Set(existingIds);
  if (!taken.has(clean)) return clean;
  let i = 2;
  while (taken.has(`${clean}_${i}`)) i += 1;
  return `${clean}_${i}`;
}

export function buildWorkflowTemplate(opts: {
  name: string;
  template: WorkflowTemplateId;
  defaultModel: string;
  firstTool?: UnifiedToolInfo | null;
  dataQa?: {
    sqlSelections: DataQaSqlSelection[];
    knowledgeConnections: string[];
    actorGroups?: string[];
  };
}): string {
  const model = opts.defaultModel || "mock-smart";

  if (opts.template === "data_qa_assistant") {
    return buildDataQaWorkflowTemplate({
      name: opts.name,
      defaultModel: model,
      sqlSelections: opts.dataQa?.sqlSelections ?? [],
      knowledgeConnections: opts.dataQa?.knowledgeConnections ?? [],
      actorGroups: opts.dataQa?.actorGroups,
    });
  }

  if (opts.template === "simple") {
    return [
      "---",
      `name: ${opts.name}`,
      "description: 新建轻量级工作流",
      `model: ${model}`,
      "max_tool_steps: 4",
      "steps:",
      "  - id: answer",
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## answer",
      "请结合用户输入提供简洁清晰的回复：",
      "- 用户问题：{{input.question}}",
      "",
    ].join("\n");
  }

  if (opts.template === "tool_pipeline") {
    const t = opts.firstTool;
    if (t) {
      const argLines = requiredArgLines(t, "      ");
      const argsBlock = argLines.length > 0 ? ["    args:", ...argLines] : ["    args: {}"];
      return [
        "---",
        `name: ${opts.name}`,
        "description: 工具采集与智能分析流水线",
        `model: ${model}`,
        "max_tool_steps: 4",
        "steps:",
        "  - id: fetch_data",
        "    type: tool",
        `    tool: ${t.name}`,
        ...argsBlock,
        "",
        "  - id: analyze",
        "    type: llm",
        "    terminal: true",
        "---",
        "",
        "## analyze",
        "请基于以下工具采集结果生成清晰结论：",
        "- 采集输出：{{steps.fetch_data.output}}",
        "- 补充问题：{{input.question}}",
        "",
      ].join("\n");
    }
    return [
      "---",
      `name: ${opts.name}`,
      "description: 工具采集与智能分析流水线",
      `model: ${model}`,
      "max_tool_steps: 4",
      "steps:",
      "  - id: fetch_data",
      "    type: llm",
      "    append_context: true",
      "",
      "  - id: analyze",
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## fetch_data",
      "请整理与以下主题相关的关键事实（后续可替换为 `type: tool`）：",
      "- 输入信息：{{input.question}}",
      "",
      "## analyze",
      "请基于收集到的信息输出清晰答复：",
      "{{context}}",
      "",
    ].join("\n");
  }

  if (opts.template === "composable_loop_router") {
    return [
      "---",
      `name: ${opts.name}`,
      "description: 带 Workflow State、Loop Budget 与可复用子工作流扩展位的多轮分析循环",
      `model: ${model}`,
      "max_tool_steps: 4",
      "max_workflow_steps: 24",
      "max_depth: 6",
      "steps:",
      "  - id: gather_evidence",
      "    type: llm",
      "    append_context: true",
      "    max_visits: 3",
      "    on_limit: synthesize",
      "    set_state:",
      '      last_query: "{{input.question}}"',
      "",
      "  - id: evaluate",
      "    type: llm",
      "    output_schema:",
      "      type: object",
      "      properties:",
      "        satisfied:",
      "          type: boolean",
      "        next_query:",
      "          type: string",
      "        need_extra:",
      "          type: boolean",
      '      required: ["satisfied"]',
      "      additionalProperties: false",
      "    set_state:",
      '      next_query: "{{steps.evaluate.output.next_query?}}"',
      '      need_extra: "{{steps.evaluate.output.need_extra?}}"',
      "",
      "  - id: route_satisfied",
      "    type: branch",
      '    on: "{{steps.evaluate.output.satisfied}}"',
      "    cases:",
      '      "true": synthesize',
      "      default: gather_evidence",
      "",
      "  - id: synthesize",
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## gather_evidence",
      "第 {{loop.visits.gather_evidence}} 轮信息收集。",
      "- 用户问题：{{input.question}}",
      "- 补充查询词（如有）：{{state.next_query?}}",
      "- 累计 Evidence Log：",
      "{{context}}",
      "",
      "## evaluate",
      "判断已有 Evidence Log 是否足够回答问题；不足则在 `next_query` 给出下一轮补充方向。",
      "- 用户问题：{{input.question}}",
      "- 累计 Evidence Log：",
      "{{context}}",
      "",
      "## synthesize",
      "综合所有 Evidence Log 给出结构化答复（若达到 Loop Budget 请说明已确认事实与仍缺信息）：",
      "- budget_exhausted={{state.loop_budget_exhausted?}}",
      "- 用户问题：{{input.question}}",
      "{{context}}",
      "",
    ].join("\n");
  }

  // decision_loop template: cyclic triage -> intent -> multi-branch +context -> evaluate -> loop/reply
  const t = opts.firstTool;
  const fetchStepLines = t
    ? (() => {
        const argLines = requiredArgLines(t, "      ");
        const argsBlock = argLines.length > 0 ? ["    args:", ...argLines] : ["    args: {}"];
        return ["  - id: fetch_source", "    type: tool", `    tool: ${t.name}`, ...argsBlock];
      })()
    : ["  - id: fetch_source", "    type: llm"];

  const fetchPromptBlock = t
    ? []
    : [
        "## fetch_source",
        "读取当前输入与待检查上下文：",
        "- 原始输入：{{input.question}}",
        "",
      ];

  return [
    "---",
    `name: ${opts.name}`,
    "description: 数据采集 → 处理决策 → 意图分流 → 评估收敛多轮循环工作流",
    `model: ${model}`,
    "max_tool_steps: 4",
    "max_workflow_steps: 24",
    '# 取消下一行注释即可启用原生定时调度（支持 "every 5m" 或标准 5 段 Cron）',
    '# schedule: "every 5m"',
    "steps:",
    ...fetchStepLines,
    "",
    "  - id: check_need_handle",
    "    type: llm",
    "    output_schema:",
    "      type: object",
    "      properties:",
    "        need_handle:",
    "          type: boolean",
    "        question:",
    "          type: string",
    '      required: ["need_handle", "question"]',
    "      additionalProperties: false",
    "",
    "  - id: route_handle",
    "    type: branch",
    '    on: "{{steps.check_need_handle.output.need_handle}}"',
    "    cases:",
    '      "true": classify_intent',
    "      default: skip",
    "",
    "  - id: classify_intent",
    "    type: llm",
    "    output_schema:",
    "      type: object",
    "      properties:",
    "        intent:",
    "          type: string",
    '          enum: ["data", "code", "general"]',
    "        reason:",
    "          type: string",
    '      required: ["intent", "reason"]',
    "      additionalProperties: false",
    "",
    "  - id: route_intent",
    "    type: branch",
    '    on: "{{steps.classify_intent.output.intent}}"',
    "    cases:",
    "      data: handle_data",
    "      code: handle_code",
    "      default: handle_general",
    "",
    "  - id: handle_data",
    "    type: llm",
    "    append_context: true",
    "    next: evaluate",
    "",
    "  - id: handle_code",
    "    type: llm",
    "    append_context: true",
    "    next: evaluate",
    "",
    "  - id: handle_general",
    "    type: llm",
    "    append_context: true",
    "    next: evaluate",
    "",
    "  - id: evaluate",
    "    type: llm",
    "    append_context: true",
    "    output_schema:",
    "      type: object",
    "      properties:",
    "        satisfied:",
    "          type: boolean",
    "        missing_info:",
    "          type: string",
    '      required: ["satisfied", "missing_info"]',
    "      additionalProperties: false",
    "",
    "  - id: route_satisfied",
    "    type: branch",
    '    on: "{{steps.evaluate.output.satisfied}}"',
    "    cases:",
    '      "true": final_reply',
    "      default: classify_intent",
    "",
    "  - id: final_reply",
    "    type: llm",
    "    terminal: true",
    "",
    "  - id: skip",
    "    type: end",
    "---",
    "",
    ...fetchPromptBlock,
    "## check_need_handle",
    "判断当前采集到的数据中是否包含需要处理的请求（例如特定指令或 @ 提问）：",
    "- 采集数据：{{steps.fetch_source.output}}",
    "- 手动输入（如有）：{{input.question}}",
    "",
    "## classify_intent",
    "第 {{loop.visits.classify_intent}} 轮意图分析。请结合问题、已有累计上下文与上一轮缺口判断下一步查询方向：",
    "- 待处理问题：{{steps.check_need_handle.output.question}}",
    "- 上一轮缺少信息：{{steps.evaluate.output.missing_info?}}",
    "- 累计上下文：",
    "{{context}}",
    "",
    "## handle_data",
    "从业务数据/看板类线索补充信息（可在此配置对应 MCP 工具）：",
    "- 问题：{{steps.check_need_handle.output.question}}",
    "- 累计上下文：{{context}}",
    "",
    "## handle_code",
    "从代码与业务流程实现线索分析细节（可在此配置代码分析工具）：",
    "- 问题：{{steps.check_need_handle.output.question}}",
    "- 累计上下文：{{context}}",
    "",
    "## handle_general",
    "结合已知信息直接分析原因与关键点：",
    "- 问题：{{steps.check_need_handle.output.question}}",
    "- 累计上下文：{{context}}",
    "",
    "## evaluate",
    "判断当前累计上下文是否已经足以准确回答提问；若不足请在 `missing_info` 中写明仍需补充的信息。",
    "- 问题：{{steps.check_need_handle.output.question}}",
    "- 累计上下文：",
    "{{context}}",
    "",
    "## final_reply",
    "请综合以下已验证的上下文，给出清晰、准确且直接面向提问者的最终答复：",
    "- 提问：{{steps.check_need_handle.output.question}}",
    "- 累计上下文：",
    "{{context}}",
    "",
    "## skip",
    "当前没有需要处理的消息，本次巡检结束。",
    "",
  ].join("\n");
}

/** Update or insert `name:` in YAML frontmatter (used when duplicating or spawning from custom template). */
export function applyTemplateName(rawMarkdown: string, newName: string): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  const nameIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && /^name\s*:/.test(l));
  const nextLine = `name: ${newName}`;
  if (nameIdx !== -1) {
    lines[nameIdx] = nextLine;
  } else {
    lines.splice(1, 0, nextLine);
  }
  return lines.join("\n");
}

/** Update `model:` in YAML frontmatter if present. */
export function upsertModelInFrontmatter(rawMarkdown: string, modelName: string): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  const modelIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && /^model\s*:/.test(l));
  const nextLine = `model: ${modelName}`;
  if (modelIdx !== -1) {
    lines[modelIdx] = nextLine;
  } else {
    lines.splice(Math.min(2, endIdx), 0, nextLine);
  }
  return lines.join("\n");
}

export function upsertScheduleInFrontmatter(rawMarkdown: string, scheduleExpr: string): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  const schedLine = `schedule: "${scheduleExpr}"`;
  const existingIdx = lines.findIndex(
    (l, idx) => idx > 0 && idx < endIdx && /^#?\s*schedule\s*:/.test(l),
  );
  if (existingIdx !== -1) {
    // If existing schedule was a multi-line YAML mapping, remove its indented child lines first
    let removeCount = 1;
    if (!lines[existingIdx].trim().startsWith("#") && lines[existingIdx].trim().endsWith(":")) {
      while (
        existingIdx + removeCount < endIdx &&
        /^\s+\S/.test(lines[existingIdx + removeCount])
      ) {
        removeCount += 1;
      }
    }
    lines.splice(existingIdx, removeCount, schedLine);
    return lines.join("\n");
  }

  const stepsIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && /^steps\s*:/.test(l));
  const insertAt = stepsIdx !== -1 ? stepsIdx : endIdx;
  lines.splice(insertAt, 0, schedLine);
  return lines.join("\n");
}

export function insertStepIntoWorkflowMarkdown(
  rawMarkdown: string,
  stepLines: string[],
  promptSection?: string,
): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  lines.splice(endIdx, 0, "", ...stepLines);
  let joined = lines.join("\n");
  if (promptSection && promptSection.trim()) {
    if (!joined.endsWith("\n")) joined += "\n";
    joined += `\n${promptSection.trim()}\n`;
  }
  return joined;
}

export function buildLlmStepSnippet(existingStepIds: string[]): {
  stepLines: string[];
  promptSection: string;
} {
  const id = createUniqueStepId("llm_step", existingStepIds);
  const prevId = existingStepIds[existingStepIds.length - 1];
  const promptLines = [
    `## ${id}`,
    "请根据上下文生成简洁清晰的响应：",
    prevId ? `- 上一步输出：{{steps.${prevId}.output}}` : "- 用户输入：{{input.question}}",
  ];
  return {
    stepLines: [`  - id: ${id}`, "    type: llm", "    terminal: true"],
    promptSection: promptLines.join("\n"),
  };
}

export function buildToolStepLines(tool: UnifiedToolInfo, existingStepIds: string[]): string[] {
  const id = createUniqueStepId(`call_${tool.name}`, existingStepIds);
  const argLines = requiredArgLines(tool, "      ");
  return [
    `  - id: ${id}`,
    "    type: tool",
    `    tool: ${tool.name}`,
    ...(argLines.length > 0 ? ["    args:", ...argLines] : ["    args: {}"]),
    "    append_context: true",
  ];
}

/**
 * Build a self-contained, immediately valid branch snippet:
 * wires `on` to the latest existing step (or `{{input.route}}`) and creates real terminal
 * target LLM steps with matching `## <id>` prompt sections so validation stays at 0 errors.
 */
export function buildBranchSnippet(existingStepIds: string[]): {
  stepLines: string[];
  promptSection: string;
} {
  const routeId = createUniqueStepId("route_next", existingStepIds);
  const targetA = createUniqueStepId("branch_a", [...existingStepIds, routeId]);
  const targetDefault = createUniqueStepId("branch_default", [...existingStepIds, routeId, targetA]);
  const prevId = existingStepIds[existingStepIds.length - 1];
  const onExpr = prevId ? `{{steps.${prevId}.output}}` : "{{input.route}}";

  return {
    stepLines: [
      `  - id: ${routeId}`,
      "    type: branch",
      `    on: "${onExpr}"`,
      "    cases:",
      `      option_a: ${targetA}`,
      `      default: ${targetDefault}`,
      "",
      `  - id: ${targetA}`,
      "    type: llm",
      "    terminal: true",
      "",
      `  - id: ${targetDefault}`,
      "    type: llm",
      "    terminal: true",
    ],
    promptSection: [
      `## ${targetA}`,
      "处理匹配 `option_a` 分支的场景：",
      prevId ? `- 上游结果：{{steps.${prevId}.output}}` : "- 用户输入：{{input.question}}",
      "",
      `## ${targetDefault}`,
      "处理默认分支场景并输出最终结果：",
      prevId ? `- 上游结果：{{steps.${prevId}.output}}` : "- 用户输入：{{input.question}}",
    ].join("\n"),
  };
}

/** Backwards-compatible wrapper returning step lines for a valid branch snippet. */
export function buildBranchSnippetLines(existingStepIds: string[]): string[] {
  return buildBranchSnippet(existingStepIds).stepLines;
}

/**
 * Build a valid loop-evaluate snippet whose `default` retry target always resolves to
 * an existing step (or `evalId` itself if none exist), preventing `UNKNOWN_BRANCH_TARGET`.
 */
export function buildLoopEvaluateSnippet(existingStepIds: string[]): {
  stepLines: string[];
  promptSection: string;
} {
  const evalId = createUniqueStepId("evaluate_loop", existingStepIds);
  const routeId = createUniqueStepId("route_satisfied", [...existingStepIds, evalId]);
  const replyId = createUniqueStepId("final_reply", [...existingStepIds, evalId, routeId]);
  const retryTarget = existingStepIds.includes("classify_intent")
    ? "classify_intent"
    : (existingStepIds[0] ?? evalId);

  return {
    stepLines: [
      `  - id: ${evalId}`,
      "    type: llm",
      "    append_context: true",
      "    output_schema:",
      "      type: object",
      "      properties:",
      "        satisfied:",
      "          type: boolean",
      "        missing_info:",
      "          type: string",
      '      required: ["satisfied", "missing_info"]',
      "      additionalProperties: false",
      "",
      `  - id: ${routeId}`,
      "    type: branch",
      `    on: "{{steps.${evalId}.output.satisfied}}"`,
      "    cases:",
      `      "true": ${replyId}`,
      `      default: ${retryTarget}`,
      "",
      `  - id: ${replyId}`,
      "    type: llm",
      "    terminal: true",
    ],
    promptSection: [
      `## ${evalId}`,
      "结合当前累计上下文判断是否已收集到足够信息回答问题：",
      "{{context}}",
      "",
      `## ${replyId}`,
      "综合所有上下文给出最终回答：",
      "{{context}}",
    ].join("\n"),
  };
}

/**
 * Structured step factory for the Visual Workflow Builder.
 * Always produces immediately valid step(s) + prompt section(s) with zero broken targets.
 */
export function createDefaultStep(
  kind: "llm" | "tool" | "branch" | "workflow" | "input" | "end",
  existingSteps: StepDefinition[],
  tools: UnifiedToolInfo[],
  workflowNames: string[] = [],
  anchorStepIndex?: number,
): {
  steps: StepDefinition[];
  prompts: Record<string, string>;
  selectId: string;
} {
  const existingIds = existingSteps.map((s) => s.id);
  const prevStep =
    anchorStepIndex !== undefined && anchorStepIndex >= 0 && anchorStepIndex < existingSteps.length
      ? existingSteps[anchorStepIndex]
      : existingSteps[existingSteps.length - 1];

  if (kind === "workflow") {
    const id = createUniqueStepId("call_subworkflow", existingIds);
    const defaultTarget = workflowNames[0] ?? "sub_workflow";
    const args: Record<string, unknown> = prevStep
      ? { upstream: `{{steps.${prevStep.id}.output}}`, question: "{{input.question}}" }
      : { question: "{{input.question}}" };
    return {
      steps: [
        {
          id,
          type: "workflow",
          workflow: defaultTarget,
          args,
        },
      ],
      prompts: {},
      selectId: id,
    };
  }

  if (kind === "llm") {
    const id = createUniqueStepId("llm_step", existingIds);
    const prompt = prevStep
      ? `请结合上一步结果生成回复：\n- 上一步输出：{{steps.${prevStep.id}.output}}`
      : "请结合用户输入提供简洁清晰的回复：\n- 用户问题：{{input.question}}";
    return {
      steps: [
        {
          id,
          type: "llm",
          terminal: existingSteps.length === 0,
        },
      ],
      prompts: { [id]: prompt },
      selectId: id,
    };
  }

  if (kind === "tool") {
    const isBuiltin = (src: UnifiedToolInfo["source"]) => src === "builtin";
    const isConnection = (src: UnifiedToolInfo["source"]) =>
      typeof src === "object" && src !== null && "connection" in src;
    const firstTool =
      tools.find((t) => !isBuiltin(t.source) && !isConnection(t.source)) ??
      tools.find((t) => !isBuiltin(t.source)) ??
      tools[0];
    const id = createUniqueStepId(firstTool ? `call_${firstTool.name}` : "tool_step", existingIds);
    const args: Record<string, unknown> = {};
    if (firstTool) {
      for (const reqKey of requiredArgNames(firstTool)) {
        args[reqKey] = `{{input.${reqKey}}}`;
      }
    }
    return {
      steps: [
        {
          id,
          type: "tool",
          tool: firstTool?.name ?? "",
          args,
        },
      ],
      prompts: {},
      selectId: id,
    };
  }

  if (kind === "input") {
    const id = createUniqueStepId("confirm_input", existingIds);
    return {
      steps: [
        {
          id,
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
    const id = createUniqueStepId("end_step", existingIds);
    return {
      steps: [
        {
          id,
          type: "end",
        },
      ],
      prompts: { [id]: "当前无需继续处理，流程结束。" },
      selectId: id,
    };
  }

  // kind === "branch": scaffold valid branch + terminal targets if needed so validation stays green
  const routeId = createUniqueStepId("route_next", existingIds);
  const taken = [...existingIds, routeId];
  const targetA = createUniqueStepId("branch_a", taken);
  taken.push(targetA);

  const existingTerminal = existingSteps.find((s) => s.terminal);
  const onExpr = prevStep ? `{{steps.${prevStep.id}.output}}` : "{{input.route}}";

  if (existingTerminal) {
    return {
      steps: [
        {
          id: routeId,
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
          : "处理匹配 option_a 的分支：\n- 用户输入：{{input.question}}",
      },
      selectId: routeId,
    };
  }

  const targetDefault = createUniqueStepId("branch_default", taken);
  return {
    steps: [
      {
        id: routeId,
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
        : "处理匹配 option_a 的分支：\n- 用户输入：{{input.question}}",
      [targetDefault]: prevStep
        ? `处理默认分支：\n- 上游输出：{{steps.${prevStep.id}.output}}`
        : "处理默认分支：\n- 用户输入：{{input.question}}",
    },
    selectId: routeId,
  };
}
