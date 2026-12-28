import type { StepDefinition, UnifiedToolInfo } from "../../store/types";
import { L } from "../i18n";
import { scheduleApiToModel } from "./schedule";
import type { CreatedStepsPayload } from "./flowTopology";
import { generateStepId, type WorkflowDocument } from "./schemaAndVars";

export interface DataQaSqlSelection {
  connection: string;
  tables: string[];
}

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

export interface WorkflowTemplateOptions {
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
}

export type StepInsertSpec =
  | {
      kind: StepDefinition["type"];
      toolName?: string;
      title?: string;
      anchorStepIndex?: number;
    }
  | {
      kind: "loop_evaluate";
      insertIndex?: number;
      labels?: {
        evalTitle: string;
        branchTitle: string;
        summaryTitle: string;
      };
    };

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

function requiredToolArgNames(tool?: UnifiedToolInfo | null): string[] {
  const params = tool?.parameters as { required?: unknown } | undefined;
  if (Array.isArray(params?.required)) {
    return params.required.filter((x): x is string => typeof x === "string");
  }
  return [];
}

function baseDoc(
  opts: {
    name: string;
    title?: string;
    description?: string;
    model?: string | null;
    max_tool_steps?: number;
    max_workflow_steps?: number;
    max_depth?: number;
  },
): WorkflowDocument {
  const cleanTitle = opts.title?.trim() || "";
  return {
    name: opts.name.trim() || "untitled_workflow",
    ...(cleanTitle ? { title: cleanTitle } : {}),
    description: opts.description ?? "",
    model: opts.model?.trim() || "",
    max_tool_steps: opts.max_tool_steps ?? 5,
    max_workflow_steps: opts.max_workflow_steps ?? 50,
    ...(opts.max_depth !== undefined ? { max_depth: opts.max_depth } : {}),
    schedule: null,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: null,
    output_schema: null,
    steps: [],
    prompts: {},
  };
}

function buildDataQaWorkflowDoc(opts: {
  name: string;
  title?: string;
  defaultModel?: string | null;
  sqlSelections: DataQaSqlSelection[];
  knowledgeConnections: string[];
  actorGroups?: string[];
}): WorkflowDocument {
  const sqlSelections = opts.sqlSelections.filter((s) => s.connection.trim().length > 0);
  const knowledgeConns = opts.knowledgeConnections.filter((k) => k.trim().length > 0);
  const hasSql = sqlSelections.length > 0;
  const hasKnowledge = knowledgeConns.length > 0;
  const hasSources = hasSql || hasKnowledge;

  const tools: string[] = ["builtin.now"];
  for (const s of sqlSelections) {
    tools.push(`${s.connection}.describe`);
    tools.push(`${s.connection}.query`);
  }
  if (hasSql) {
    tools.push("builtin.render_table");
  }
  for (const k of knowledgeConns) {
    tools.push(`${k}.search`);
  }

  const actorSet = new Set<string>(["user:local"]);
  for (const grp of opts.actorGroups ?? []) {
    const clean = grp.trim();
    if (clean) actorSet.add(`group:${clean}`);
  }
  actorSet.add("system:schedule");

  const sqlGuidanceLines = sqlSelections.map((s) =>
    s.tables.length > 0
      ? `- SQL connection \`${s.connection}\`: inspect schema via \`${s.connection}.describe\` and query allowed tables (${s.tables.join(", ")}) with \`${s.connection}.query\`; format tabular metrics with \`builtin.render_table\`.`
      : `- SQL connection \`${s.connection}\`: inspect schema via \`${s.connection}.describe\` and query relevant records with \`${s.connection}.query\`; format tabular metrics with \`builtin.render_table\`.`,
  );
  const kbGuidanceLines = knowledgeConns.map(
    (k) => `- Knowledge Base \`${k}\`: search policy/FAQ passages using \`${k}.search\`.`,
  );

  const doc = baseDoc({
    name: opts.name,
    title: opts.title,
    description: L(
      "Data and Knowledge Base Q&A workflow with verified citations and empty-result fallback.",
      "数据与知识库联合答疑工作流，包含来源引用校验与空结果兜底分支。",
    ),
    model: opts.defaultModel,
    max_tool_steps: 6,
  });

  doc.allowed_actors = Array.from(actorSet);
  doc.input_schema = {
    type: "object",
    required: ["question"],
    properties: {
      question: {
        type: "string",
        title: "Question",
        description: "需要结合业务数据库或知识库文档解答的问题",
      },
    },
  };
  doc.steps = [
    {
      id: "investigate",
      title: L("Search data & knowledge", "检索数据与知识库"),
      type: "llm",
      tools,
    },
    {
      id: "check_empty",
      title: L("Check if results found", "判断是否查到依据"),
      type: "branch",
      on: "{{steps.investigate.meta.empty}}",
      cases: {
        true: "fallback",
        false: "answer",
        default: "answer",
      },
    },
    {
      id: "answer",
      title: L("Answer with citations", "生成带引用回答"),
      type: "llm",
      citations: hasSources ? "required" : "optional",
      ...(hasSources
        ? {
            retry: { max_attempts: 2, backoff: "0s" },
            on_error: "fallback",
          }
        : {}),
      terminal: true,
    },
    {
      id: "fallback",
      title: L("Handle no results", "空结果兜底回复"),
      type: "llm",
      terminal: true,
    },
  ];
  doc.prompts = {
    investigate: [
      "你是一名严谨的数据与政策答疑助手，必须基于真实检索结果回答。",
      "当前调用者：`{{run.actor.id}}`。",
      "1. 如问题涉及相对时间（如今天/本周/近7天），请先调用 `builtin.now` 获取当前时间。",
      ...sqlGuidanceLines,
      ...kbGuidanceLines,
      "2. 严禁编造任何数值或政策条款；若未查询到匹配结果，请在汇总中如实说明。",
      "",
      "用户问题：{{input.question}}",
    ].join("\n"),
    answer: [
      hasSources
        ? "请严格基于 `investigate` 步骤检索到的真实数据与文档片段回答用户问题，并在每个事实论断后标注来源标记（如 `[S1]`、`[S2]`）。如展示结构化明细，请保持字段与查询结果一致。"
        : "请结合 `investigate` 步骤收集到的信息简洁作答。",
      "",
      "用户问题：{{input.question}}",
      "",
      "检索发现：",
      "{{steps.investigate.output}}",
    ].join("\n"),
    fallback: [
      "当前检索步骤未找到与 `{{input.question}}` 匹配的数据库记录或知识库文档（`meta.empty = true`）。",
      "请明确告知用户未查询到足够依据，并说明可尝试补充的关键字、时间范围或订单编号；不要编造数据或结论。",
    ].join("\n"),
  };

  return doc;
}

/** Construct a structured `WorkflowDocument` for any of the 9 built-in templates. */
export function createTemplateDoc(opts: WorkflowTemplateOptions): WorkflowDocument {
  if (opts.template === "data_qa_assistant") {
    return buildDataQaWorkflowDoc({
      name: opts.name,
      title: opts.title,
      defaultModel: opts.defaultModel,
      sqlSelections: opts.dataQa?.sqlSelections ?? [],
      knowledgeConnections: opts.dataQa?.knowledgeConnections ?? [],
      actorGroups: opts.dataQa?.actorGroups,
    });
  }

  if (opts.template === "blank") {
    return baseDoc({
      name: opts.name,
      title: opts.title,
      description: "",
      model: opts.defaultModel,
      max_tool_steps: 5,
    });
  }

  if (opts.template === "scheduled_script") {
    const expr = opts.schedule?.expression?.trim() || "every 5m";
    const toolName = opts.schedule?.toolName?.trim() || opts.name;
    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: L("Scheduled task execution workflow", "定时自动执行脚本或工具的工作流"),
      model: opts.defaultModel,
      max_tool_steps: 5,
    });
    doc.schedule = scheduleApiToModel(expr, true);
    doc.steps = [
      {
        id: "run",
        title: L("Run scheduled task", "执行定时任务"),
        type: "tool",
        tool: toolName,
        args: {},
        terminal: true,
      },
    ];
    return doc;
  }

  if (opts.template === "event_trigger") {
    const preset = opts.trigger?.preset ?? "webhook";
    if (preset === "file_watch") {
      const rawPaths = (opts.trigger?.paths ?? ["inbox/*.md"])
        .map((p) => p.trim())
        .filter(Boolean);
      const effectivePaths = rawPaths.length > 0 ? rawPaths : ["inbox/*.md"];
      const doc = baseDoc({
        name: opts.name,
        title: opts.title,
        description: L(
          "Triggered automatically when matching local files change.",
          "当指定目录中的文件新增或更新时自动运行。",
        ),
        model: opts.defaultModel,
        max_tool_steps: 4,
      });
      doc.triggers = [
        {
          type: "file_watch",
          id: "watch",
          enabled: true,
          paths: effectivePaths,
          events: ["create", "modify"],
          debounce: "1s",
        },
      ];
      doc.steps = [
        {
          id: "handle_file",
          title: L("Process file change", "处理文件变动"),
          type: "llm",
          terminal: true,
        },
      ];
      doc.prompts = {
        handle_file: [
          "请根据本地文件变动事件生成处理摘要与后续建议：",
          "- 文件路径：{{input.path?}}",
          "- 变动类型：{{input.event?}}",
        ].join("\n"),
      };
      return doc;
    }

    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: L(
        "Triggered automatically by an inbound HTTP Webhook.",
        "收到外部 HTTP Webhook 请求时自动运行。",
      ),
      model: opts.defaultModel,
      max_tool_steps: 4,
    });
    doc.triggers = [
      {
        type: "webhook",
        id: "default",
        enabled: true,
        secret: "env:HOOK_SECRET",
      },
    ];
    doc.steps = [
      {
        id: "handle_webhook",
        title: L("Handle webhook event", "处理 Webhook 事件"),
        type: "llm",
        terminal: true,
      },
    ];
    doc.prompts = {
      handle_webhook: [
        "请解析并处理外部系统传入的事件内容，输出清晰的执行结论：",
        "- 请求内容：{{input.payload?}}",
      ].join("\n"),
    };
    return doc;
  }

  if (opts.template === "simple") {
    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: L("Single-step AI Q&A workflow", "单步问答工作流"),
      model: opts.defaultModel,
      max_tool_steps: 4,
    });
    doc.steps = [
      {
        id: "answer",
        title: L("Answer question", "回答问题"),
        type: "llm",
        terminal: true,
      },
    ];
    doc.prompts = {
      answer: "请结合用户输入提供简洁清晰的回复：\n- 用户问题：{{input.question}}",
    };
    return doc;
  }

  if (opts.template === "tool_pipeline") {
    const t = opts.firstTool;
    if (t) {
      const args: Record<string, unknown> = {};
      for (const key of requiredToolArgNames(t)) {
        args[key] = `{{input.${key}}}`;
      }
      const doc = baseDoc({
        name: opts.name,
        title: opts.title,
        description: L(
          "Fetch structured data first, then synthesize an answer.",
          "先调用工具采集数据，再归纳生成回答。",
        ),
        model: opts.defaultModel,
        max_tool_steps: 4,
      });
      doc.steps = [
        {
          id: "fetch_data",
          title: t.display_name?.trim() || L("Fetch data", "查询数据"),
          type: "tool",
          tool: t.name,
          args,
        },
        {
          id: "analyze",
          title: L("Analyze & answer", "归纳并回答"),
          type: "llm",
          terminal: true,
        },
      ];
      doc.prompts = {
        analyze: [
          "请基于以下工具采集结果生成清晰结论：",
          "- 采集输出：{{steps.fetch_data.output}}",
          "- 补充问题：{{input.question}}",
        ].join("\n"),
      };
      return doc;
    }

    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: L(
        "Gather data first, then synthesize an answer.",
        "先采集关键数据，再整理生成最终答复。",
      ),
      model: opts.defaultModel,
      max_tool_steps: 4,
    });
    doc.steps = [
      {
        id: "fetch_data",
        title: L("Gather data", "查询与整理数据"),
        type: "llm",
        append_context: true,
      },
      {
        id: "analyze",
        title: L("Analyze & answer", "归纳并回答"),
        type: "llm",
        terminal: true,
      },
    ];
    doc.prompts = {
      fetch_data:
        "请整理与以下主题相关的关键事实（后续可替换为具体工具步骤）：\n- 输入信息：{{input.question}}",
      analyze: "请基于收集到的信息输出清晰答复：\n{{context}}",
    };
    return doc;
  }

  if (opts.template === "investigate") {
    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: L(
        "Iteratively gather findings and evaluate until conclusive.",
        "分轮收集线索、评估是否充足并自动总结结论。",
      ),
      model: opts.defaultModel,
      max_tool_steps: 4,
      max_workflow_steps: 24,
    });
    doc.steps = [
      {
        id: "gather_info",
        title: L("Gather findings", "收集本轮线索"),
        type: "llm",
        append_context: true,
        max_visits: 3,
        on_limit: "summarize",
        set_state: { last_query: "{{input.question}}" },
      },
      {
        id: "evaluate",
        title: L("Evaluate sufficiency", "判断是否已有结论"),
        type: "llm",
        output_schema: {
          type: "object",
          properties: {
            satisfied: { type: "boolean" },
            next_question: { type: "string" },
          },
          required: ["satisfied"],
          additionalProperties: false,
        },
        set_state: { next_question: "{{steps.evaluate.output.next_question?}}" },
      },
      {
        id: "check_conclusive",
        title: L("Ready to conclude?", "分流：继续排查或总结"),
        type: "branch",
        on: "{{steps.evaluate.output.satisfied}}",
        cases: {
          true: "summarize",
          default: "gather_info",
        },
      },
      {
        id: "summarize",
        title: L("Summarize conclusion", "汇总最终结论"),
        type: "llm",
        terminal: true,
      },
    ];
    doc.prompts = {
      gather_info: [
        "第 {{loop.visits.gather_info}} 轮排查与信息收集。",
        "- 用户问题：{{input.question}}",
        "- 补充方向（如有）：{{state.next_question?}}",
        "- 已收集线索：",
        "{{context}}",
      ].join("\n"),
      evaluate: [
        "判断目前已收集的信息是否已经足以给出准确结论；如仍不足，请在 `next_question` 中写明下一轮需要补充的方向。",
        "- 用户问题：{{input.question}}",
        "- 已收集线索：",
        "{{context}}",
      ].join("\n"),
      summarize: [
        "综合所有已确认线索给出结构化结论（如因达到排查轮次上限收口，请说明已确认事实与待确认项）：",
        "- reached_limit={{state.loop_budget_exhausted?}}",
        "- 用户问题：{{input.question}}",
        "{{context}}",
      ].join("\n"),
    };
    return doc;
  }

  if (opts.template === "composable_loop_router") {
    const doc = baseDoc({
      name: opts.name,
      title: opts.title,
      description: "带中间状态、轮次上限与多轮收敛的多轮分析循环",
      model: opts.defaultModel,
      max_tool_steps: 4,
      max_workflow_steps: 24,
      max_depth: 6,
    });
    doc.steps = [
      {
        id: "gather_evidence",
        type: "llm",
        append_context: true,
        max_visits: 3,
        on_limit: "synthesize",
        set_state: { last_query: "{{input.question}}" },
      },
      {
        id: "evaluate",
        type: "llm",
        output_schema: {
          type: "object",
          properties: {
            satisfied: { type: "boolean" },
            next_query: { type: "string" },
            need_extra: { type: "boolean" },
          },
          required: ["satisfied"],
          additionalProperties: false,
        },
        set_state: {
          next_query: "{{steps.evaluate.output.next_query?}}",
          need_extra: "{{steps.evaluate.output.need_extra?}}",
        },
      },
      {
        id: "route_satisfied",
        type: "branch",
        on: "{{steps.evaluate.output.satisfied}}",
        cases: {
          true: "synthesize",
          default: "gather_evidence",
        },
      },
      {
        id: "synthesize",
        type: "llm",
        terminal: true,
      },
    ];
    doc.prompts = {
      gather_evidence: [
        "第 {{loop.visits.gather_evidence}} 轮信息收集。",
        "- 用户问题：{{input.question}}",
        "- 补充查询词（如有）：{{state.next_query?}}",
        "- 累计线索：",
        "{{context}}",
      ].join("\n"),
      evaluate: [
        "判断已有线索是否足够回答问题；不足则在 `next_query` 给出下一轮补充方向。",
        "- 用户问题：{{input.question}}",
        "- 累计线索：",
        "{{context}}",
      ].join("\n"),
      synthesize: [
        "综合所有累计线索给出结构化答复（若达到轮次上限请说明已确认事实与仍缺信息）：",
        "- budget_exhausted={{state.loop_budget_exhausted?}}",
        "- 用户问题：{{input.question}}",
        "{{context}}",
      ].join("\n"),
    };
    return doc;
  }

  // decision_loop
  const t = opts.firstTool;
  const fetchArgs: Record<string, unknown> = {};
  if (t) {
    for (const key of requiredToolArgNames(t)) {
      fetchArgs[key] = `{{input.${key}}}`;
    }
  }
  const fetchStep: StepDefinition = t
    ? { id: "fetch_source", type: "tool", tool: t.name, args: fetchArgs }
    : { id: "fetch_source", type: "llm" };

  const doc = baseDoc({
    name: opts.name,
    title: opts.title,
    description: "数据采集 -> 处理决策 -> 意图分流 -> 评估收敛多轮循环工作流",
    model: opts.defaultModel,
    max_tool_steps: 4,
    max_workflow_steps: 24,
  });
  doc.steps = [
    fetchStep,
    {
      id: "check_need_handle",
      type: "llm",
      output_schema: {
        type: "object",
        properties: {
          need_handle: { type: "boolean" },
          question: { type: "string" },
        },
        required: ["need_handle", "question"],
        additionalProperties: false,
      },
    },
    {
      id: "route_handle",
      type: "branch",
      on: "{{steps.check_need_handle.output.need_handle}}",
      cases: {
        true: "classify_intent",
        default: "skip",
      },
    },
    {
      id: "classify_intent",
      type: "llm",
      output_schema: {
        type: "object",
        properties: {
          intent: { type: "string", enum: ["data", "code", "general"] },
          reason: { type: "string" },
        },
        required: ["intent", "reason"],
        additionalProperties: false,
      },
    },
    {
      id: "route_intent",
      type: "branch",
      on: "{{steps.classify_intent.output.intent}}",
      cases: {
        data: "handle_data",
        code: "handle_code",
        default: "handle_general",
      },
    },
    { id: "handle_data", type: "llm", append_context: true, next: "evaluate" },
    { id: "handle_code", type: "llm", append_context: true, next: "evaluate" },
    { id: "handle_general", type: "llm", append_context: true, next: "evaluate" },
    {
      id: "evaluate",
      type: "llm",
      append_context: true,
      output_schema: {
        type: "object",
        properties: {
          satisfied: { type: "boolean" },
          missing_info: { type: "string" },
        },
        required: ["satisfied", "missing_info"],
        additionalProperties: false,
      },
    },
    {
      id: "route_satisfied",
      type: "branch",
      on: "{{steps.evaluate.output.satisfied}}",
      cases: {
        true: "final_reply",
        default: "classify_intent",
      },
    },
    { id: "final_reply", type: "llm", terminal: true },
    { id: "skip", type: "end" },
  ];
  doc.prompts = {
    ...(t
      ? {}
      : {
          fetch_source: "读取当前输入与待检查上下文：\n- 原始输入：{{input.question}}",
        }),
    check_need_handle: [
      "判断当前采集到的数据中是否包含需要处理的请求（例如特定指令或 @ 提问）：",
      "- 采集数据：{{steps.fetch_source.output}}",
      "- 手动输入（如有）：{{input.question}}",
    ].join("\n"),
    classify_intent: [
      "第 {{loop.visits.classify_intent}} 轮意图分析。请结合问题、已有累计上下文与上一轮缺口判断下一步查询方向：",
      "- 待处理问题：{{steps.check_need_handle.output.question}}",
      "- 上一轮缺少信息：{{steps.evaluate.output.missing_info?}}",
      "- 累计上下文：",
      "{{context}}",
    ].join("\n"),
    handle_data:
      "从业务数据/看板类线索补充信息（可在此配置对应 MCP 工具）：\n- 问题：{{steps.check_need_handle.output.question}}\n- 累计上下文：{{context}}",
    handle_code:
      "从代码与业务流程实现线索分析细节（可在此配置代码分析工具）：\n- 问题：{{steps.check_need_handle.output.question}}\n- 累计上下文：{{context}}",
    handle_general:
      "结合已知信息直接分析原因与关键点：\n- 问题：{{steps.check_need_handle.output.question}}\n- 累计上下文：{{context}}",
    evaluate: [
      "判断当前累计上下文是否已经足以准确回答提问；若不足请在 `missing_info` 中写明仍需补充的信息。",
      "- 问题：{{steps.check_need_handle.output.question}}",
      "- 累计上下文：",
      "{{context}}",
    ].join("\n"),
    final_reply: [
      "请综合以下已验证的上下文，给出清晰、准确且直接面向提问者的最终答复：",
      "- 提问：{{steps.check_need_handle.output.question}}",
      "- 累计上下文：",
      "{{context}}",
    ].join("\n"),
    skip: "当前没有需要处理的消息，本次巡检结束。",
  };
  return doc;
}

/** Unified factory for inserting single steps (`llm`/`tool`/`workflow`/`branch`/`input`/`end`) or multi-step patterns (`loop_evaluate`). */
export function createSteps(
  existingSteps: readonly StepDefinition[],
  spec: StepInsertSpec,
  ctx?: {
    tools?: readonly UnifiedToolInfo[];
    workflowNames?: readonly string[];
    insertIndex?: number;
  },
): CreatedStepsPayload {
  const existingIds = existingSteps.map((s) => s.id);
  const insertIndex = ctx?.insertIndex ?? existingSteps.length;

  if (spec.kind === "loop_evaluate") {
    const labels = spec.labels ?? {
      evalTitle: L("Evaluate progress", "评估当前进展"),
      branchTitle: L("Check if conclusive", "判断是否已有结论"),
      summaryTitle: L("Summarize conclusion", "汇总最终结论"),
    };
    const taken = [...existingIds];
    const evalId = generateStepId("llm", taken);
    taken.push(evalId);
    const branchId = generateStepId("branch", taken);
    taken.push(branchId);

    let retryTarget = evalId;
    const at = spec.insertIndex ?? insertIndex;
    for (let i = Math.min(at - 1, existingSteps.length - 1); i >= 0; i -= 1) {
      const candidate = existingSteps[i];
      if (candidate.type === "branch" || candidate.type === "end") continue;
      const pGroup = candidate.parallel?.trim();
      if (pGroup) {
        let headIdx = i;
        while (headIdx > 0 && existingSteps[headIdx - 1].parallel?.trim() === pGroup) {
          headIdx -= 1;
        }
        retryTarget = existingSteps[headIdx].id;
      } else {
        retryTarget = candidate.id;
      }
      break;
    }

    const postStep = at < existingSteps.length ? existingSteps[at] : null;
    const postInMiddleOfParallel =
      Boolean(postStep?.parallel?.trim()) &&
      at > 0 &&
      existingSteps[at - 1].parallel?.trim() === postStep?.parallel?.trim();
    const postReachesEndSafely = (() => {
      if (!postStep || postInMiddleOfParallel) return false;
      for (let k = at; k < existingSteps.length; k += 1) {
        const s = existingSteps[k];
        if (s.type === "end" || s.terminal || s.next?.trim() || s.type === "branch") return true;
      }
      return false;
    })();

    if (postStep && postReachesEndSafely) {
      const targetId = postStep.id;
      return {
        steps: [
          {
            id: evalId,
            title: labels.evalTitle,
            type: "llm",
            append_context: true,
            max_visits: 3,
            on_limit: targetId,
            output_schema: {
              type: "object",
              properties: {
                satisfied: { type: "boolean" },
                next_query: { type: "string" },
              },
              required: ["satisfied"],
              additionalProperties: false,
            },
          },
          {
            id: branchId,
            title: labels.branchTitle,
            type: "branch",
            on: `{{steps.${evalId}.output.satisfied}}`,
            cases: {
              true: targetId,
              default: retryTarget,
            },
          },
        ],
        prompts: {
          [evalId]:
            "Evaluate whether accumulated context is sufficient to answer.\n- Question: {{input.question}}\n- Context:\n{{context}}",
        },
        selectId: evalId,
      };
    }

    const summaryId = generateStepId("llm", taken);
    return {
      steps: [
        {
          id: evalId,
          title: labels.evalTitle,
          type: "llm",
          append_context: true,
          max_visits: 3,
          on_limit: summaryId,
          output_schema: {
            type: "object",
            properties: {
              satisfied: { type: "boolean" },
              next_query: { type: "string" },
            },
            required: ["satisfied"],
            additionalProperties: false,
          },
        },
        {
          id: branchId,
          title: labels.branchTitle,
          type: "branch",
          on: `{{steps.${evalId}.output.satisfied}}`,
          cases: {
            true: summaryId,
            default: retryTarget,
          },
        },
        {
          id: summaryId,
          title: labels.summaryTitle,
          type: "llm",
          terminal: true,
        },
      ],
      prompts: {
        [evalId]:
          "Evaluate whether accumulated context is sufficient to answer.\n- Question: {{input.question}}\n- Context:\n{{context}}",
        [summaryId]:
          "Synthesize a clear final conclusion from all gathered context (note any gaps if loop budget was reached).\n- Question: {{input.question}}\n- Loop budget exhausted: {{state.loop_budget_exhausted?}}\n{{context}}",
      },
      selectId: evalId,
    };
  }

  const startScan =
    spec.anchorStepIndex !== undefined &&
    spec.anchorStepIndex >= 0 &&
    spec.anchorStepIndex < existingSteps.length
      ? spec.anchorStepIndex
      : existingSteps.length - 1;
  let prevStep: StepDefinition | undefined;
  for (let i = startScan; i >= 0; i -= 1) {
    const candidate = existingSteps[i];
    if (candidate && candidate.type !== "branch" && candidate.type !== "end") {
      prevStep = candidate;
      break;
    }
  }
  const titleProp = spec.title?.trim() ? { title: spec.title.trim() } : {};

  if (spec.kind === "workflow") {
    const id = generateStepId("workflow", existingIds);
    const defaultTarget = ctx?.workflowNames?.[0] ?? "sub_workflow";
    const args: Record<string, unknown> = prevStep
      ? { upstream: `{{steps.${prevStep.id}.output}}`, question: "{{input.question?}}" }
      : { question: "{{input.question?}}" };
    return {
      steps: [{ id, ...titleProp, type: "workflow", workflow: defaultTarget, args }],
      prompts: {},
      selectId: id,
    };
  }

  if (spec.kind === "llm") {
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

  if (spec.kind === "tool") {
    const tools = ctx?.tools ?? [];
    const chosenTool = spec.toolName
      ? tools.find((t) => t.name === spec.toolName)
      : (pickPreferredStarterTool(tools) ?? undefined);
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
          tool: spec.toolName ?? chosenTool?.name ?? "",
          args,
        },
      ],
      prompts: {},
      selectId: id,
    };
  }

  if (spec.kind === "input") {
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

  if (spec.kind === "end") {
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
