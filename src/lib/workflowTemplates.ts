import type { StepDefinition, UnifiedToolInfo } from "../store/types";
import type { IconName } from "../ui";
import { buildDataQaWorkflowTemplate, type DataQaSqlSelection } from "./dataQaTemplate";
import { L } from "./i18n";
import { formatYamlScalar } from "./serializer/yamlFormat";

export type WorkflowGoalId =
  | "answer"
  | "data"
  | "investigate"
  | "schedule"
  | "trigger"
  | "blank"
  | "templates";

export interface WorkflowGoalDescriptor {
  id: WorkflowGoalId;
  testID: string;
  icon: IconName;
  titleEn: string;
  titleZh: string;
  summaryEn: string;
  summaryZh: string;
}

export const WORKFLOW_GOALS: readonly WorkflowGoalDescriptor[] = [
  {
    id: "answer",
    testID: "wf-goal-answer",
    icon: "sparkles",
    titleEn: "Answer a question",
    titleZh: "回答问题",
    summaryEn: "Single-step AI response from a user question.",
    summaryZh: "单步 AI 处理，直接理解并回答用户提问。",
  },
  {
    id: "data",
    testID: "wf-goal-data",
    icon: "search",
    titleEn: "Query data then answer",
    titleZh: "查数据再回答",
    summaryEn: "Look up databases, knowledge bases, or tools first, then synthesize an answer.",
    summaryZh: "先查询业务数据库、知识库或调用工具，再结合结果生成答复。",
  },
  {
    id: "investigate",
    testID: "wf-goal-investigate",
    icon: "refresh",
    titleEn: "Investigate in rounds until conclusive",
    titleZh: "多轮排查直到有结论",
    summaryEn: "Gather findings step by step, check sufficiency, and stop once conclusive or at the round cap.",
    summaryZh: "分轮收集线索并判断是否已有足够依据，不足时继续补充，达到上限后自动总结。",
  },
  {
    id: "schedule",
    testID: "wf-goal-schedule",
    icon: "calendar-clock",
    titleEn: "Run a script on a schedule",
    titleZh: "定时执行脚本",
    summaryEn: "Run a shell script, TypeScript, or existing tool automatically on a recurring cadence.",
    summaryZh: "按固定间隔或 Cron 计划自动执行脚本或已有工具。",
  },
  {
    id: "trigger",
    testID: "wf-goal-trigger",
    icon: "zap",
    titleEn: "React to external events",
    titleZh: "响应外部事件",
    summaryEn: "Start automatically when an inbound Webhook arrives or local files change.",
    summaryZh: "在收到外部 Webhook 请求或本地文件变动时自动触发运行。",
  },
  {
    id: "blank",
    testID: "wf-goal-blank",
    icon: "document",
    titleEn: "Start blank",
    titleZh: "从空白开始",
    summaryEn: "Clean minimal workflow ready to add your own steps.",
    summaryZh: "创建极简空白工作流，进入画布后自由添加步骤。",
  },
  {
    id: "templates",
    testID: "wf-goal-templates",
    icon: "bookmark",
    titleEn: "My templates",
    titleZh: "我的模板",
    summaryEn: "Reuse or manage workflow structures you saved earlier.",
    summaryZh: "选择或管理此前保存的自定义工作流模板。",
  },
];

export type WorkflowTemplateId =
  | "simple"
  | "tool_pipeline"
  | "investigate"
  | "decision_loop"
  | "composable_loop_router"
  | "data_qa_assistant"
  | "scheduled_script"
  | "event_trigger"
  | "blank";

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
    titleEn: "Answer a question",
    titleZh: "回答问题",
    summaryEn: "One concise AI step taking `{{input.question}}`.",
    summaryZh: "单步 AI 处理，直接响应 `{{input.question}}`。",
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
    id: "investigate",
    titleEn: "Investigate in rounds",
    titleZh: "多轮排查",
    summaryEn: "Gather findings, evaluate sufficiency, and loop until conclusive with a round cap.",
    summaryZh: "分轮收集线索、评估是否充足并在达到上限时自动汇总。",
    stepCount: 4,
  },
  {
    id: "decision_loop",
    titleEn: "Decision Loop",
    titleZh: "决策循环",
    summaryEn: "Fetch -> triage -> intent branch -> context accumulation -> evaluate loop.",
    summaryZh: "数据采集 -> 触发判断 -> 意图分支 -> 上下文累加 -> 循环评估骨架。",
    stepCount: 11,
  },
  {
    id: "composable_loop_router",
    titleEn: "Multi-Round Loop",
    titleZh: "多轮分析循环",
    summaryEn: "Gather findings, save state across rounds, and summarize at the round limit.",
    summaryZh: "分轮收集线索并跨轮次保留关键事实，达到轮次上限后自动收口。",
    stepCount: 4,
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

export function pickPreferredStarterTool(tools: readonly UnifiedToolInfo[]): UnifiedToolInfo | null {
  const isBuiltin = (src: UnifiedToolInfo["source"]) => src === "builtin";
  const isConnection = (src: UnifiedToolInfo["source"]) =>
    typeof src === "object" && src !== null && "connection" in src;
  return (
    tools.find((t) => !isBuiltin(t.source) && !isConnection(t.source)) ??
    tools.find((t) => !isBuiltin(t.source)) ??
    tools[0] ??
    null
  );
}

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
  title?: string;
  template: WorkflowTemplateId;
  defaultModel?: string | null;
  firstTool?: UnifiedToolInfo | null;
  dataQa?: {
    sqlSelections: DataQaSqlSelection[];
    knowledgeConnections: string[];
    actorGroups?: string[];
  };
  schedule?: {
    expression?: string;
    toolName?: string;
  };
  trigger?: {
    preset: "webhook" | "file_watch";
    paths?: string[];
  };
}): string {
  const model = opts.defaultModel?.trim() || "";
  const cleanTitle = opts.title?.trim() || "";
  const titleLine = cleanTitle ? [`title: ${formatYamlScalar(cleanTitle)}`] : [];
  const modelLine = model ? [`model: ${formatYamlScalar(model)}`] : [];

  if (opts.template === "data_qa_assistant") {
    return buildDataQaWorkflowTemplate({
      name: opts.name,
      title: cleanTitle || undefined,
      defaultModel: model || undefined,
      sqlSelections: opts.dataQa?.sqlSelections ?? [],
      knowledgeConnections: opts.dataQa?.knowledgeConnections ?? [],
      actorGroups: opts.dataQa?.actorGroups,
    });
  }

  if (opts.template === "blank") {
    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      ...modelLine,
      "steps: []",
      "---",
      "",
    ].join("\n");
  }

  if (opts.template === "scheduled_script") {
    const expr = opts.schedule?.expression?.trim() || "every 5m";
    const toolName = opts.schedule?.toolName?.trim() || opts.name;
    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      `description: ${formatYamlScalar(L("Scheduled task execution workflow", "定时自动执行脚本或工具的工作流"))}`,
      ...modelLine,
      `schedule: ${JSON.stringify(expr)}`,
      "steps:",
      "  - id: run",
      `    title: ${formatYamlScalar(L("Run scheduled task", "执行定时任务"))}`,
      "    type: tool",
      `    tool: ${formatYamlScalar(toolName)}`,
      "    args: {}",
      "    terminal: true",
      "---",
      "",
    ].join("\n");
  }

  if (opts.template === "event_trigger") {
    const preset = opts.trigger?.preset ?? "webhook";
    if (preset === "file_watch") {
      const paths = (opts.trigger?.paths ?? ["inbox/*.md"])
        .map((p) => p.trim())
        .filter(Boolean);
      const effectivePaths = paths.length > 0 ? paths : ["inbox/*.md"];
      return [
        "---",
        `name: ${formatYamlScalar(opts.name)}`,
        ...titleLine,
        `description: ${formatYamlScalar(L("Triggered automatically when matching local files change.", "当指定目录中的文件新增或更新时自动运行。"))}`,
        ...modelLine,
        "max_tool_steps: 4",
        "triggers:",
        "  - type: file_watch",
        "    id: watch",
        "    enabled: true",
        "    paths:",
        ...effectivePaths.map((p) => `      - ${formatYamlScalar(p)}`),
        '    events: ["create", "modify"]',
        '    debounce: "1s"',
        "steps:",
        "  - id: handle_file",
        `    title: ${formatYamlScalar(L("Process file change", "处理文件变动"))}`,
        "    type: llm",
        "    terminal: true",
        "---",
        "",
        "## handle_file",
        "请根据本地文件变动事件生成处理摘要与后续建议：",
        "- 文件路径：{{input.path?}}",
        "- 变动类型：{{input.event?}}",
        "",
      ].join("\n");
    }

    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      `description: ${formatYamlScalar(L("Triggered automatically by an inbound HTTP Webhook.", "收到外部 HTTP Webhook 请求时自动运行。"))}`,
      ...modelLine,
      "max_tool_steps: 4",
      "triggers:",
      "  - type: webhook",
      "    id: default",
      "    enabled: true",
      '    secret: "env:HOOK_SECRET"',
      "steps:",
      "  - id: handle_webhook",
      `    title: ${formatYamlScalar(L("Handle webhook event", "处理 Webhook 事件"))}`,
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## handle_webhook",
      "请解析并处理外部系统传入的事件内容，输出清晰的执行结论：",
      "- 请求内容：{{input.payload?}}",
      "",
    ].join("\n");
  }

  if (opts.template === "simple") {
    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      `description: ${formatYamlScalar(L("Single-step AI Q&A workflow", "单步问答工作流"))}`,
      ...modelLine,
      "max_tool_steps: 4",
      "steps:",
      "  - id: answer",
      `    title: ${formatYamlScalar(L("Answer question", "回答问题"))}`,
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
        `name: ${formatYamlScalar(opts.name)}`,
        ...titleLine,
        `description: ${formatYamlScalar(L("Fetch structured data first, then synthesize an answer.", "先调用工具采集数据，再归纳生成回答。"))}`,
        ...modelLine,
        "max_tool_steps: 4",
        "steps:",
        "  - id: fetch_data",
        `    title: ${formatYamlScalar(t.display_name?.trim() || L("Fetch data", "查询数据"))}`,
        "    type: tool",
        `    tool: ${formatYamlScalar(t.name)}`,
        ...argsBlock,
        "",
        "  - id: analyze",
        `    title: ${formatYamlScalar(L("Analyze & answer", "归纳并回答"))}`,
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
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      `description: ${formatYamlScalar(L("Gather data first, then synthesize an answer.", "先采集关键数据，再整理生成最终答复。"))}`,
      ...modelLine,
      "max_tool_steps: 4",
      "steps:",
      "  - id: fetch_data",
      `    title: ${formatYamlScalar(L("Gather data", "查询与整理数据"))}`,
      "    type: llm",
      "    append_context: true",
      "",
      "  - id: analyze",
      `    title: ${formatYamlScalar(L("Analyze & answer", "归纳并回答"))}`,
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## fetch_data",
      "请整理与以下主题相关的关键事实（后续可替换为具体工具步骤）：",
      "- 输入信息：{{input.question}}",
      "",
      "## analyze",
      "请基于收集到的信息输出清晰答复：",
      "{{context}}",
      "",
    ].join("\n");
  }

  if (opts.template === "investigate") {
    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      `description: ${formatYamlScalar(L("Iteratively gather findings and evaluate until conclusive.", "分轮收集线索、评估是否充足并自动总结结论。"))}`,
      ...modelLine,
      "max_tool_steps: 4",
      "max_workflow_steps: 24",
      "steps:",
      "  - id: gather_info",
      `    title: ${formatYamlScalar(L("Gather findings", "收集本轮线索"))}`,
      "    type: llm",
      "    append_context: true",
      "    max_visits: 3",
      "    on_limit: summarize",
      "    set_state:",
      '      last_query: "{{input.question}}"',
      "",
      "  - id: evaluate",
      `    title: ${formatYamlScalar(L("Evaluate sufficiency", "判断是否已有结论"))}`,
      "    type: llm",
      "    output_schema:",
      "      type: object",
      "      properties:",
      "        satisfied:",
      "          type: boolean",
      "        next_question:",
      "          type: string",
      '      required: ["satisfied"]',
      "      additionalProperties: false",
      "    set_state:",
      '      next_question: "{{steps.evaluate.output.next_question?}}"',
      "",
      "  - id: check_conclusive",
      `    title: ${formatYamlScalar(L("Ready to conclude?", "分流：继续排查或总结"))}`,
      "    type: branch",
      '    on: "{{steps.evaluate.output.satisfied}}"',
      "    cases:",
      '      "true": summarize',
      "      default: gather_info",
      "",
      "  - id: summarize",
      `    title: ${formatYamlScalar(L("Summarize conclusion", "汇总最终结论"))}`,
      "    type: llm",
      "    terminal: true",
      "---",
      "",
      "## gather_info",
      "第 {{loop.visits.gather_info}} 轮排查与信息收集。",
      "- 用户问题：{{input.question}}",
      "- 补充方向（如有）：{{state.next_question?}}",
      "- 已收集线索：",
      "{{context}}",
      "",
      "## evaluate",
      "判断目前已收集的信息是否已经足以给出准确结论；如仍不足，请在 `next_question` 中写明下一轮需要补充的方向。",
      "- 用户问题：{{input.question}}",
      "- 已收集线索：",
      "{{context}}",
      "",
      "## summarize",
      "综合所有已确认线索给出结构化结论（如因达到排查轮次上限收口，请说明已确认事实与待确认项）：",
      "- reached_limit={{state.loop_budget_exhausted?}}",
      "- 用户问题：{{input.question}}",
      "{{context}}",
      "",
    ].join("\n");
  }

  if (opts.template === "composable_loop_router") {
    return [
      "---",
      `name: ${formatYamlScalar(opts.name)}`,
      ...titleLine,
      "description: 带中间状态、轮次上限与多轮收敛的多轮分析循环",
      ...modelLine,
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
      "- 累计线索：",
      "{{context}}",
      "",
      "## evaluate",
      "判断已有线索是否足够回答问题；不足则在 `next_query` 给出下一轮补充方向。",
      "- 用户问题：{{input.question}}",
      "- 累计线索：",
      "{{context}}",
      "",
      "## synthesize",
      "综合所有累计线索给出结构化答复（若达到轮次上限请说明已确认事实与仍缺信息）：",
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
    `name: ${formatYamlScalar(opts.name)}`,
    ...titleLine,
    "description: 数据采集 -> 处理决策 -> 意图分流 -> 评估收敛多轮循环工作流",
    ...modelLine,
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

function upsertFrontmatterScalar(
  rawMarkdown: string,
  key: string,
  value: string,
  insertAfterKey?: string,
): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  const keyRe = new RegExp(`^${key}\\s*:`);
  const existingIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && keyRe.test(l));
  const nextLine = `${key}: ${formatYamlScalar(value)}`;
  if (existingIdx !== -1) {
    lines[existingIdx] = nextLine;
  } else {
    let insertAt = 1;
    if (insertAfterKey) {
      const afterRe = new RegExp(`^${insertAfterKey}\\s*:`);
      const afterIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && afterRe.test(l));
      insertAt = afterIdx !== -1 ? afterIdx + 1 : Math.min(2, endIdx);
    }
    lines.splice(insertAt, 0, nextLine);
  }
  return lines.join("\n");
}

/** Update or insert `name:` in YAML frontmatter (used when duplicating or spawning from custom template). */
export function applyTemplateName(rawMarkdown: string, newName: string): string {
  return upsertFrontmatterScalar(rawMarkdown, "name", newName);
}

/** Update or insert `title:` right after `name:` in YAML frontmatter. */
export function applyTemplateTitle(rawMarkdown: string, newTitle: string): string {
  const trimmed = newTitle.trim();
  if (!trimmed) return rawMarkdown;
  return upsertFrontmatterScalar(rawMarkdown, "title", trimmed, "name");
}

/** Update both `name:` and optional `title:` in YAML frontmatter. */
export function applyTemplateIdentity(
  rawMarkdown: string,
  newName: string,
  newTitle?: string,
): string {
  const withName = applyTemplateName(rawMarkdown, newName);
  return newTitle?.trim() ? applyTemplateTitle(withName, newTitle) : withName;
}

/** Update `model:` in YAML frontmatter if present (inserting when non-empty). */
export function upsertModelInFrontmatter(rawMarkdown: string, modelName: string): string {
  const trimmed = modelName.trim();
  if (!trimmed) return rawMarkdown;
  return upsertFrontmatterScalar(rawMarkdown, "model", trimmed, "name");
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
