import { L } from "./i18n";
import { formatYamlScalar } from "./serializer/yamlFormat";

export interface DataQaSqlSelection {
  connection: string;
  tables: string[];
}

export interface DataQaTemplateOptions {
  name: string;
  title?: string;
  defaultModel?: string | null;
  sqlSelections: DataQaSqlSelection[];
  knowledgeConnections: string[];
  actorGroups?: string[];
}

function yamlQuotedListItem(value: string): string {
  return `  - "${value.replace(/"/g, '\\"')}"`;
}

export function buildDataQaWorkflowTemplate(opts: DataQaTemplateOptions): string {
  const model = opts.defaultModel?.trim() || "";
  const cleanTitle = opts.title?.trim() || "";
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

  const lines: string[] = [
    "---",
    `name: ${formatYamlScalar(opts.name)}`,
    ...(cleanTitle ? [`title: ${formatYamlScalar(cleanTitle)}`] : []),
    `description: ${formatYamlScalar(L("Data and Knowledge Base Q&A workflow with verified citations and empty-result fallback.", "数据与知识库联合答疑工作流，包含来源引用校验与空结果兜底分支。"))}`,
    ...(model ? [`model: ${formatYamlScalar(model)}`] : []),
    "max_tool_steps: 6",
    "allowed_actors:",
    ...Array.from(actorSet).map(yamlQuotedListItem),
    "input_schema:",
    "  type: object",
    "  required:",
    "    - question",
    "  properties:",
    "    question:",
    "      type: string",
    "      title: Question",
    '      description: "需要结合业务数据库或知识库文档解答的问题"',
    "steps:",
    "  - id: investigate",
    `    title: ${formatYamlScalar(L("Search data & knowledge", "检索数据与知识库"))}`,
    "    type: llm",
    "    tools:",
    ...tools.map((t) => `      - ${t}`),
    "",
    "  - id: check_empty",
    `    title: ${formatYamlScalar(L("Check if results found", "判断是否查到依据"))}`,
    "    type: branch",
    '    on: "{{steps.investigate.meta.empty}}"',
    "    cases:",
    '      "true": fallback',
    '      "false": answer',
    "      default: answer",
    "",
    "  - id: answer",
    `    title: ${formatYamlScalar(L("Answer with citations", "生成带引用回答"))}`,
    "    type: llm",
    ...(hasSources
      ? [
          "    citations: required",
          "    retry:",
          "      max_attempts: 2",
          '      backoff: "0s"',
          "    on_error: fallback",
        ]
      : ["    citations: optional"]),
    "    terminal: true",
    "",
    "  - id: fallback",
    `    title: ${formatYamlScalar(L("Handle no results", "空结果兜底回复"))}`,
    "    type: llm",
    "    terminal: true",
    "---",
    "",
    "## investigate",
    "你是一名严谨的数据与政策答疑助手，必须基于真实检索结果回答。",
    "当前调用者：`{{run.actor.id}}`。",
    "1. 如问题涉及相对时间（如今天/本周/近7天），请先调用 `builtin.now` 获取当前时间。",
    ...sqlGuidanceLines,
    ...kbGuidanceLines,
    "2. 严禁编造任何数值或政策条款；若未查询到匹配结果，请在汇总中如实说明。",
    "",
    "用户问题：{{input.question}}",
    "",
    "## answer",
    hasSources
      ? "请严格基于 `investigate` 步骤检索到的真实数据与文档片段回答用户问题，并在每个事实论断后标注来源标记（如 `[S1]`、`[S2]`）。如展示结构化明细，请保持字段与查询结果一致。"
      : "请结合 `investigate` 步骤收集到的信息简洁作答。",
    "",
    "用户问题：{{input.question}}",
    "",
    "检索发现：",
    "{{steps.investigate.output}}",
    "",
    "## fallback",
    "当前检索步骤未找到与 `{{input.question}}` 匹配的数据库记录或知识库文档（`meta.empty = true`）。",
    "请明确告知用户未查询到足够依据，并说明可尝试补充的关键字、时间范围或订单编号；不要编造数据或结论。",
    "",
  ];

  return lines.join("\n");
}

export const buildDataQaWorkflowMarkdown = buildDataQaWorkflowTemplate;
