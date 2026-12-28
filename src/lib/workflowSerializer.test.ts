import { expect, test } from "nsh/test";
import { extractCitationIds, resolveRunOutputCitations, resolveStepCitations } from "../components/CitationChips";
import { inferFieldsFromJsonSchema, initSchemaFormValues, reconcileSchemaFormValues } from "../components/SchemaInputForm";
import { workflowUsesAdhocSqlQuery } from "../components/workflow-builder/WorkflowAllowedActorsField";
import { isSqlToolTrace, parseSqlRejectedError } from "../components/SqlExecutionCard";
import { buildStructuredFlowTree, collectSubtreeStepIds, deleteStepInContext, type FlowTreeLoopNode, type FlowTreeParallelNode, type FlowTreeStepNode, insertStepsInContext, moveStepInContext } from "../components/workflow-flow";
import { cloneSqlAdhocConfig, countConnectionAdvancedConfig, mergeIntrospectedAndAdhocTables, validateConnectionDraft } from "../components/tool-editor/connectionHelpers";
import { rowsFromSchema, rowsToSchema, schemaRequiresJsonMode } from "../components/ToolEditorDialog";
import { extractSchemaFields } from "../pages/tools/toolRegistryUtils";
import { computeArgsForToolSwitch, isToolAllowedByWhitelist, parseToolArgInput, toggleMcpWildcardInWhitelist, toggleToolInWhitelist } from "../components/WorkflowVisualBuilder";
import { applyBranchThen, buildBranchOnChips, buildStepSummary, buildVariableChips, countStepAdvancedConfig, countWorkflowAdvancedConfig, deriveWorkflowSlug, generateStepId, inferClientToolParameters, renameStepIdAndReferences, resolveBranchCaseTail, resolveWorkflowDiagnostics, validateStepId } from "../components/workflow-builder/helpers";
import { mergeAllFieldDiagnostics } from "../components/workflow-builder/inspector/inlineDiagnostics";
import { getLangPref, setLangPref } from "../lib/i18n";
import { formatScheduleBadgeLabel, formatScheduleExpression, formatScheduleRuleLabel, stepTypeLabel } from "../lib/workflowI18n";
import { isTerminalRunStatus, localizeOriginKind, runStatusBadgeVariant, runStatusIndicator, runStatusLabel } from "../lib/statusFormat";
import { buildWorkflowTemplate, createDefaultStep } from "../lib/workflowTemplates";
import { convertToMultiStep, type EditableWorkflowDoc, isChatModel, parsedToEditableDoc, scheduleApiToModel, scheduleModelToApiSpec, serializeWorkflowMarkdown } from "../lib/workflowSerializer";
import type { InferredInputField, ModelConfig, ParsedWorkflow, StepExecutionRecord, ToolCallTrace, UnifiedToolInfo } from "../store/types";

test("round-trips array, object, and any tool parameter schemas without degrading to string", () => {
  const original: Record<string, unknown> = {
    type: "object",
    additionalProperties: true,
    properties: {
      messages: {
        description: "raw chat messages",
      },
      triggers: {
        type: "array",
        items: { type: "string" },
        description: "trigger keywords",
      },
      filters: {
        type: "array",
        items: {
          type: "object",
          properties: { key: { type: "string" } },
        },
        description: "complex items array",
      },
      meta: {
        type: "object",
        additionalProperties: true,
        default: { env: "prod" },
      },
      mode: {
        type: "string",
        enum: ["fast", "deep"],
      },
    },
    required: ["messages", "triggers"],
  };

  expect(schemaRequiresJsonMode(original)).toBe(false);
  expect(
    schemaRequiresJsonMode({
      type: "object",
      properties: { a: { type: ["string", "array"] } },
    }),
  ).toBe(true);
  expect(
    schemaRequiresJsonMode({
      type: "object",
      oneOf: [{ required: ["a"] }],
    }),
  ).toBe(true);

  const rows = rowsFromSchema(original);
  expect(rows.map((r) => [r.name, r.type, r.itemType])).toEqual([
    ["messages", "any", "string"],
    ["triggers", "array", "string"],
    ["filters", "array", "any"],
    ["meta", "object", "string"],
    ["mode", "string", "string"],
  ]);

  expect(rowsToSchema(rows, original)).toEqual(original);

  // Switching an array row to object drops stale `items`
  const mutated = rows.map((r) => (r.name === "triggers" ? { ...r, type: "object" as const } : r));
  const mutatedSchema = rowsToSchema(mutated, original);
  const triggersProp = (mutatedSchema.properties as Record<string, Record<string, unknown>>).triggers;
  expect(triggersProp.type).toBe("object");
  expect("items" in triggersProp).toBe(false);
});
test("parses structured workflow tool argument inputs while preserving templates", () => {
  expect(parseToolArgInput('["/ask", "@bot"]', "array")).toEqual({
    value: ["/ask", "@bot"],
  });
  expect(parseToolArgInput('["/ask", "{{input.extra}}"]', "array")).toEqual({
    value: ["/ask", "{{input.extra}}"],
  });
  expect(parseToolArgInput('{"a": 1}', "array").error).toBeTruthy();
  expect(parseToolArgInput("not-array", "array").error).toBeTruthy();
  expect(parseToolArgInput("{{input.triggers}}", "array")).toEqual({
    value: "{{input.triggers}}",
  });

  expect(parseToolArgInput('{"group": "qa"}', "object")).toEqual({
    value: { group: "qa" },
  });
  expect(parseToolArgInput("[]", "object").error).toBeTruthy();

  expect(parseToolArgInput("true", "boolean")).toEqual({ value: true });
  expect(parseToolArgInput("false", "boolean")).toEqual({ value: false });
  expect(parseToolArgInput("yes", "boolean").error).toBeTruthy();

  expect(parseToolArgInput("42", "integer")).toEqual({ value: 42 });
  expect(parseToolArgInput("3.5", "integer").error).toBeTruthy();
  expect(parseToolArgInput("3.5", "number")).toEqual({ value: 3.5 });

  expect(parseToolArgInput('["a"]', undefined)).toEqual({ value: ["a"] });
  expect(parseToolArgInput("plain", undefined)).toEqual({ value: "plain" });
  expect(parseToolArgInput("{{steps.fetch.output}}", undefined)).toEqual({
    value: "{{steps.fetch.output}}",
  });
});
test("anchors createDefaultStep upstream references to the selected anchor step", () => {
  const steps = [
    { id: "fetch_source", type: "tool" as const, tool: "capture" },
    { id: "check_need_handle", type: "llm" as const },
    { id: "skip", type: "llm" as const, terminal: true },
  ];

  const llmCreated = createDefaultStep("llm", steps, [], [], 0);
  expect(llmCreated.prompts[llmCreated.selectId]).toContain("{{steps.fetch_source.output}}");
  expect(llmCreated.prompts[llmCreated.selectId]).not.toContain("{{steps.skip.output}}");

  const branchCreated = createDefaultStep("branch", steps, [], [], 1);
  expect(branchCreated.steps[0].on).toBe("{{steps.check_need_handle.output}}");

  const subflowCreated = createDefaultStep("workflow", steps, [], ["child_wf"], 1);
  expect(subflowCreated.steps[0].args?.upstream).toBe("{{steps.check_need_handle.output}}");
});
test("cleans untouched default arguments when switching tools while preserving custom values", () => {
  const checkNeedHandleTool: UnifiedToolInfo = {
    name: "check_need_handle",
    source: { ts: { runtime: "sandbox" } },
    description: "Check whether trigger exists",
    require_approval: false,
    side_effect: false,
    timeout_ms: 5000,
    max_output_chars: 4000,
    parameters: {
      type: "object",
      properties: {
        messages: { description: "upstream messages" },
        triggers: { type: "array", items: { type: "string" } },
      },
      required: ["messages", "triggers"],
    },
  };

  // Drops untouched `group: "{{input.group}}"` from capture-wecom-message
  expect(
    computeArgsForToolSwitch({ group: "{{input.group}}" }, checkNeedHandleTool),
  ).toEqual({
    messages: "{{input.messages}}",
    triggers: "{{input.triggers}}",
  });

  // Preserves manually customized values even when key is not on next tool
  expect(
    computeArgsForToolSwitch({ group: "研发技术支持群" }, checkNeedHandleTool),
  ).toEqual({
    group: "研发技术支持群",
    messages: "{{input.messages}}",
    triggers: "{{input.triggers}}",
  });

  // Preserves shared parameter key even when its value is `{{input.<key>}}`
  const sharedGroupTool: UnifiedToolInfo = {
    ...checkNeedHandleTool,
    name: "another_group_tool",
    parameters: {
      type: "object",
      properties: {
        group: { type: "string" },
        limit: { type: "integer" },
      },
      required: ["group"],
    },
  };
  expect(
    computeArgsForToolSwitch({ group: "{{input.group}}" }, sharedGroupTool),
  ).toEqual({
    group: "{{input.group}}",
  });
});
test("toggles MCP wildcard and individual tool whitelist entries cleanly", () => {
  const chartTools = [
    "charts.get_chart_schema",
    "charts.list_chart_types",
    "charts.render_chart",
  ];

  expect(isToolAllowedByWhitelist(["charts.*"], "charts.render_chart", "charts")).toBe(true);
  expect(isToolAllowedByWhitelist(["charts.*"], "crm.issue_refund", "crm")).toBe(false);
  expect(isToolAllowedByWhitelist(["*"], "crm.issue_refund", "crm")).toBe(true);

  expect(
    toggleMcpWildcardInWhitelist(["wecom_notify", "charts.render_chart"], "charts", chartTools),
  ).toEqual(["wecom_notify", "charts.*"]);

  expect(
    toggleMcpWildcardInWhitelist(["wecom_notify", "charts.*"], "charts", chartTools),
  ).toEqual(["wecom_notify"]);

  expect(
    toggleToolInWhitelist(
      ["wecom_notify", "charts.*"],
      "charts.render_chart",
      "charts",
      chartTools,
    ),
  ).toEqual(["wecom_notify", "charts.get_chart_schema", "charts.list_chart_types"]);

  expect(
    toggleToolInWhitelist(
      ["*"],
      "wecom_notify",
      null,
      [],
      ["wecom_notify", ...chartTools],
    ),
  ).toEqual(chartTools);
});
test("round-trips output_schema, retry, timeout, on_error, and tool/workflow Case Maps without loss", () => {
  const parsed: ParsedWorkflow = {
    name: "resilient_roundtrip",
    description: "Tests Phase 0 fields",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    output_schema: {
      type: "object",
      properties: { answer: { type: "string" } },
      required: ["answer"],
    },
    steps: [
      {
        id: "route_tool",
        type: "tool",
        on: "{{input.ch}}",
        cases: { a: "tool_a", default: "tool_b" },
        args: { id: "{{input.id}}" },
        timeout: "500ms",
        retry: { max_attempts: 3, backoff: "2s" },
        on_error: "recover",
      },
      {
        id: "route_wf",
        type: "workflow",
        on: "{{steps.route_tool.output}}",
        cases: { ok: "wf_ok", default: "wf_fb" },
        args: { q: "{{input.q}}" },
        terminal: true,
      },
      {
        id: "recover",
        type: "end",
        terminal: true,
      },
    ],
    prompts: {
      recover: { step_id: "recover", line: 1, template: "{\"answer\":\"recovered\"}" },
    },
  };

  const doc = parsedToEditableDoc(parsed);
  // End step should strip disallowed terminal: true
  expect(doc.steps[2].terminal).toBe(false);
  expect(doc.output_schema).toEqual(parsed.output_schema);
  expect(doc.steps[0].on).toBe("{{input.ch}}");
  expect(doc.steps[0].cases).toEqual({ a: "tool_a", default: "tool_b" });
  expect(doc.steps[0].retry).toEqual({ max_attempts: 3, backoff: "2s" });
  expect(doc.steps[0].timeout).toBe("500ms");
  expect(doc.steps[0].on_error).toBe("recover");

  const md = serializeWorkflowMarkdown(doc);
  expect(md.includes("output_schema:")).toBe(true);
  expect(md.includes("workflow_on:")).toBe(false);
  expect(md.includes("workflow_cases:")).toBe(false);
  expect(md.includes("max_attempts: 3")).toBe(true);
  expect(md.includes("backoff: 2s")).toBe(true);
  expect(md.includes("timeout: 500ms")).toBe(true);
  expect(md.includes("on_error: recover")).toBe(true);
  expect(md.includes("- id: recover\n    type: end\n---")).toBe(true);
});
test("serializes single-prompt workflows without model/steps and converts to multi-step", () => {
  const parsed: ParsedWorkflow = {
    name: "quick_note",
    description: "Quick summary",
    model: null,
    is_single_prompt: true,
    max_tool_steps: 5,
    max_workflow_steps: 50,
    steps: [
      {
        id: "main",
        type: "llm",
        terminal: true,
      },
    ],
    prompts: {
      main: { step_id: "main", line: 5, template: "Summarize {{input.notes}}" },
    },
  };

  const doc = parsedToEditableDoc(parsed);
  expect(doc.model).toBe("");
  expect(doc.is_single_prompt).toBe(true);

  const singleMd = serializeWorkflowMarkdown(doc);
  expect(singleMd.includes("model:")).toBe(false);
  expect(singleMd.includes("steps:")).toBe(false);
  expect(singleMd.includes("## main")).toBe(false);
  expect(singleMd.endsWith("---\n\nSummarize {{input.notes}}\n")).toBe(true);

  const converted = convertToMultiStep(doc);
  expect(converted.is_single_prompt).toBe(false);
  const multiMd = serializeWorkflowMarkdown(converted);
  expect(multiMd.includes("steps:")).toBe(true);
  expect(multiMd.includes("- id: main")).toBe(true);
  expect(multiMd.includes("## main\nSummarize {{input.notes}}")).toBe(true);
});
test("progressive disclosure helpers count advanced fields, infer params, and resolve branch tails", () => {
  expect(
    countStepAdvancedConfig({
      id: "draft",
      type: "llm",
      retry: 2,
    }),
  ).toBe(1);
  expect(
    countStepAdvancedConfig({
      id: "clean",
      type: "llm",
    }),
  ).toBe(0);

  const steps = [
    { id: "classify", type: "branch" as const, on: "{{input.kind}}", cases: { a: "handle_a", b: "handle_b" } },
    { id: "handle_a", type: "llm" as const },
    { id: "handle_b", type: "llm" as const, terminal: true },
    { id: "done", type: "llm" as const, terminal: true },
  ];
  expect(resolveBranchCaseTail(steps, "handle_a")).toEqual({
    tailStepId: "handle_a",
    value: "__fallthrough__",
    editable: true,
  });

  const ended = applyBranchThen(steps, "handle_a", "__end__");
  expect(ended.find((s) => s.id === "handle_a")?.terminal).toBe(true);
  expect(ended.find((s) => s.id === "handle_a")?.next).toBeUndefined();

  const continued = applyBranchThen(steps, "handle_a", "done");
  expect(continued.find((s) => s.id === "handle_a")?.terminal).toBe(false);
  expect(continued.find((s) => s.id === "handle_a")?.next).toBe("done");

  const inferred = inferClientToolParameters({
    toolType: "bash",
    argsLines: ["--id", "{{id}}", "{{tag?}}"],
    url: "",
    headersText: "",
    bodyText: "",
  });
  expect(inferred).toEqual({
    type: "object",
    properties: { id: { type: "string" }, tag: { type: "string" } },
    required: ["id"],
    additionalProperties: false,
  });
});
test("resolves workflow diagnostics to step id and index via lines, messages, and spans", () => {
  const parsed: ParsedWorkflow = {
    name: "demo",
    model: "gateway-llm",
    max_tool_steps: 10,
    max_workflow_steps: 30,
    frontmatter_end_line: 30,
    step_lines: { classify: 10, evaluate: 20, final_reply: 26 },
    steps: [
      { id: "classify", type: "llm" },
      { id: "evaluate", type: "llm", model: "gateway-free" },
      { id: "final_reply", type: "llm" },
    ],
    prompts: {
      classify: { step_id: "classify", line: 32, template: "hi" },
      evaluate: { step_id: "evaluate", line: 40, template: "check {{steps.unknown.output}}" },
    },
  };

  const resolved = resolveWorkflowDiagnostics(
    [
      {
        line: 22,
        column: 0,
        end_line: 22,
        end_column: 80,
        severity: "error",
        code: "UNKNOWN_STEP_MODEL",
        message: "Step `evaluate` references unregistered model `gateway-free`",
      },
      {
        line: 42,
        column: 0,
        end_line: 42,
        end_column: 80,
        severity: "error",
        code: "UNKNOWN_VAR",
        message: "Template variable missing",
      },
      {
        line: 2,
        column: 0,
        end_line: 2,
        end_column: 80,
        severity: "warning",
        code: "WORKFLOW_INFO",
        message: "Workflow-level hint",
      },
    ],
    parsed,
  );

  expect(resolved.map((r) => [r.stepIndex, r.stepId])).toEqual([
    [1, "evaluate"],
    [1, "evaluate"],
    [null, null],
  ]);
});
test("mergeAllFieldDiagnostics merges step errors before warnings and deduplicates messages and quick fixes", () => {
  expect(mergeAllFieldDiagnostics(undefined)).toBeUndefined();
  expect(mergeAllFieldDiagnostics({})).toBeUndefined();

  const merged = mergeAllFieldDiagnostics({
    prompt: {
      severity: "warning",
      messages: ["Prompt warning"],
      quickFixes: [{ kind: "open_model_settings", label: "Open models" }],
    },
    tools: {
      severity: "error",
      messages: ["Tool error", "Prompt warning"],
      quickFixes: [
        { kind: "reconnect_mcp", serverName: "charts", label: "Reconnect charts" },
        { kind: "open_model_settings", label: "Open models" },
      ],
    },
    general: {
      severity: "error",
      messages: ["Tool error"],
      quickFixes: [
        { kind: "reconnect_mcp", serverName: "charts", label: "Reconnect charts" },
      ],
    },
  });

  expect(merged).toBeDefined();
  expect(merged!.severity).toBe("error");
  expect(merged!.messages).toEqual(["Tool error", "Prompt warning"]);
  expect(merged!.quickFixes.map((f) => f.kind)).toEqual([
    "reconnect_mcp",
    "open_model_settings",
  ]);
});
test("Phase 6B serializer, connectionHelpers, SQL trace parser, and step helpers round-trip cleanly", () => {
  // 1. Round-trip allowed_actors, webhook triggers[].actor, and workflow step actor
  const parsed: ParsedWorkflow = {
    name: "refund_qa",
    description: "Ad-hoc SQL QA",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 3,
    allowed_actors: ["group:support_team", "system:schedule"],
    triggers: [
      {
        id: "zendesk_hook",
        type: "webhook",
        enabled: true,
        secret: "env:HOOK_SECRET",
        actor: { id: "webhook:zendesk", display_name: "Zendesk Bot" },
      },
    ],
    steps: [
      {
        id: "fetch_orders",
        type: "tool",
        tool: "orders.query",
        args: { sql: "SELECT order_id FROM orders" },
      },
      {
        id: "escalate",
        type: "workflow",
        workflow: "notify_team",
        actor: { id: "user:bob", display_name: "Bob Escalation" },
      },
    ],
  };
  const doc = parsedToEditableDoc(parsed, "# Body");
  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("allowed_actors:");
  expect(md).toContain('"group:support_team"');
  expect(md).toContain('"system:schedule"');
  expect(md).toContain('id: "webhook:zendesk"');
  expect(md).toContain("display_name: Zendesk Bot");
  expect(md).toContain('id: "user:bob"');
  expect(md).toContain("display_name: Bob Escalation");
  // Ensure tool steps never accidentally emit actor:
  const toolBlock = md.split("- id: escalate")[0] ?? "";
  expect(toolBlock).not.toContain('id: "user:bob"');

  // Step advanced counter, meta.empty branch chips, and adhoc SQL detector (llm + tool + cases)
  expect(countStepAdvancedConfig(parsed.steps[1]!)).toBe(1);
  const chips = buildBranchOnChips(doc, 1);
  expect(chips.includes("{{steps.fetch_orders.meta.empty}}")).toBe(true);
  expect(workflowUsesAdhocSqlQuery(doc)).toBe(true);
  expect(
    workflowUsesAdhocSqlQuery({
      ...doc,
      steps: [{ id: "route_sql", type: "tool", on: "{{input.mode}}", cases: { a: "orders.query" } }],
    }),
  ).toBe(true);
  expect(
    workflowUsesAdhocSqlQuery({
      ...doc,
      steps: [{ id: "plain_llm", type: "llm", tools: ["orders.describe"] }],
    }),
  ).toBe(false);

  // 2. connectionHelpers SQL adhoc validation & schema merge
  const writeAdhoc = validateConnectionDraft({
    kind: "sql",
    name: "orders",
    description: "",
    access: "read_write",
    requireApprovalWrites: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "./data/orders.db",
    filesRoot: "",
    timeoutMs: 15000,
    statementTimeoutMs: 10000,
    maxRows: 100,
    maxResponseBytes: null,
    maxFileBytes: null,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
    adhoc: { enabled: true, tables: { orders: { columns: ["order_id"] } } },
  });
  expect(writeAdhoc.error).toBeDefined();

  const emptyAdhoc = validateConnectionDraft({
    kind: "sql",
    name: "orders",
    description: "",
    access: "read",
    requireApprovalWrites: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "./data/orders.db",
    filesRoot: "",
    timeoutMs: 15000,
    statementTimeoutMs: 10000,
    maxRows: 100,
    maxResponseBytes: null,
    maxFileBytes: null,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
    adhoc: { enabled: true, tables: {} },
  });
  expect(emptyAdhoc.error).toBeDefined();

  const validAdhoc = validateConnectionDraft({
    kind: "sql",
    name: "orders",
    description: "",
    access: "read",
    requireApprovalWrites: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "./data/orders.db",
    filesRoot: "",
    timeoutMs: 15000,
    statementTimeoutMs: 10000,
    maxRows: 100,
    maxResponseBytes: null,
    maxFileBytes: null,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
    adhoc: cloneSqlAdhocConfig({
      enabled: true,
      tables: { orders: { columns: ["order_id", "total_cents"] } },
    }),
  });
  expect(validAdhoc.payload?.adhoc?.enabled).toBe(true);
  expect(validAdhoc.payload?.adhoc?.tables?.orders?.columns).toEqual(["order_id", "total_cents"]);

  const merged = mergeIntrospectedAndAdhocTables(
    [{ name: "orders", columns: [{ name: "order_id", type: "TEXT" }, { name: "secret_note", type: "TEXT" }] }],
    { enabled: true, tables: { orders: { columns: ["order_id", "legacy_col"] } } },
  );
  expect(merged[0]?.columns.find((c) => c.name === "legacy_col")?.missing).toBe(true);

  // 3. SQL error parsing & trace detection
  const rejectedTable = parseSqlRejectedError(
    "tool failed: sql_rejected: table_not_allowed: table 'audit_logs' is not whitelisted (allowed tables: orders)",
  );
  expect(rejectedTable?.rule).toBe("table_not_allowed");
  expect(rejectedTable?.identifiers).toEqual(["audit_logs"]);
  expect(rejectedTable?.allowedTables).toBe("orders");

  const rejectedCol = parseSqlRejectedError(
    "sql_rejected: column_not_allowed: column 'orders.secret_note' is not whitelisted (allowed tables: orders)",
  );
  expect(rejectedCol?.rule).toBe("column_not_allowed");
  expect(rejectedCol?.identifiers).toEqual(["orders.secret_note"]);

  const sqlTrace: ToolCallTrace = {
    call_id: "c1",
    tool_name: "orders.query",
    arguments: { sql: "SELECT order_id FROM orders" },
    output_summary: "",
    status: "completed",
    executed_sql: "SELECT order_id FROM orders LIMIT 10",
    limit_applied: true,
    row_count: 2,
    result_preview: [{ order_id: "ORD-1" }],
    latency_ms: 12,
    require_approval: false,
  };
  expect(isSqlToolTrace(sqlTrace)).toBe(true);
});
test("Phase 7B: serializer citations round-trip, embedding model filtering, knowledge config, citation resolver, and Data Q&A wizard", () => {
  // 1. Model kind filtering
  const chatDefault: ModelConfig = { name: "mock-smart", provider: "mock", model_id: "mock-smart", structured_output: "json_schema" };
  const chatExplicit: ModelConfig = { name: "gpt-4o", provider: "openai_compatible", model_id: "gpt-4o", structured_output: "auto", kind: "chat" };
  const embedModel: ModelConfig = { name: "embed-small", provider: "openai_compatible", model_id: "text-embedding-3-small", structured_output: "auto", kind: "embedding" };
  expect(isChatModel(chatDefault)).toBe(true);
  expect(isChatModel(chatExplicit)).toBe(true);
  expect(isChatModel(embedModel)).toBe(false);

  // 2. Citations round-trip in Markdown serializer & Advanced count
  const parsedWithCit: ParsedWorkflow = {
    name: "kb_qa",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 2,
    steps: [
      { id: "search", type: "tool", tool: "docs.search", args: { query: "{{input.question}}" } },
      { id: "answer", type: "llm", citations: "required", terminal: true },
      { id: "opt", type: "llm", citations: "optional" },
    ],
    prompts: {
      answer: { step_id: "answer", line: 10, template: "Use [S1] to answer." },
      opt: { step_id: "opt", line: 14, template: "Optional citations." },
    },
  };
  const doc = parsedToEditableDoc(parsedWithCit);
  expect(doc.steps[1].citations).toBe("required");
  expect(doc.steps[2].citations).toBe("optional");
  expect(countStepAdvancedConfig({ id: "plain", type: "llm", citations: "required" })).toBe(1);
  expect(countStepAdvancedConfig(doc.steps[1])).toBe(2);
  expect(countStepAdvancedConfig({ id: "plain", type: "llm" })).toBe(0);

  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("citations: required");
  expect(md).toContain("citations: optional");

  // 3. Knowledge Connection draft validation & Advanced chunk count
  const badChunk = validateConnectionDraft({
    kind: "knowledge",
    name: "docs",
    description: "",
    access: "read",
    requireApprovalWrites: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "",
    filesRoot: "",
    timeoutMs: 15000,
    statementTimeoutMs: 5000,
    maxRows: 500,
    maxResponseBytes: 1048576,
    maxFileBytes: 2097152,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
    knowledgeSources: [{ path: "./knowledge", includeText: "**/*.md" }],
    chunkMaxChars: 100,
    chunkOverlapChars: 20,
  });
  expect(badChunk.payload).toBeUndefined();
  expect(badChunk.error).toContain("200");

  const validKb = validateConnectionDraft({
    kind: "knowledge",
    name: "docs",
    description: "Policy FAQ",
    access: "read_write",
    requireApprovalWrites: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "",
    filesRoot: "",
    timeoutMs: 15000,
    statementTimeoutMs: 5000,
    maxRows: 500,
    maxResponseBytes: 1048576,
    maxFileBytes: 2097152,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
    knowledgeSources: [{ path: "./knowledge", includeText: "**/*.md\n**/*.txt" }],
    ingestDir: "./knowledge/ingested",
    embeddingModel: "embed-small",
    chunkMaxChars: 800,
    chunkOverlapChars: 120,
  });
  expect(validKb.error).toBeUndefined();
  expect(validKb.payload?.kind).toBe("knowledge");
  expect(validKb.payload?.sources?.[0]).toEqual({ path: "./knowledge", include: ["**/*.md", "**/*.txt"] });
  expect(validKb.payload?.ingest_dir).toBe("./knowledge/ingested");
  expect(validKb.payload?.embedding_model).toBe("embed-small");
  expect(validKb.payload?.chunk).toEqual({ max_chars: 800, overlap_chars: 120 });
  expect(
    countConnectionAdvancedConfig({
      kind: "knowledge",
      timeoutMs: 15000,
      statementTimeoutMs: 5000,
      maxRows: 500,
      maxResponseBytes: 1048576,
      maxFileBytes: 2097152,
      headersText: "",
      allowedMethodsText: "",
      includeText: "",
      chunkMaxChars: 800,
      chunkOverlapChars: 120,
    }),
  ).toBe(2);

  const filesWithUnapprovedDel = validateConnectionDraft({
    kind: "files",
    name: "notes_box",
    description: "",
    access: "read_write",
    requireApprovalWrites: false,
    allowUnapprovedDelete: true,
    baseUrl: "",
    sqlDriver: "sqlite",
    sqlUrl: "",
    filesRoot: "./notes",
    timeoutMs: 15000,
    statementTimeoutMs: null,
    maxRows: null,
    maxResponseBytes: null,
    maxFileBytes: null,
    headersText: "",
    allowedMethodsText: "",
    includeText: "",
  });
  expect(filesWithUnapprovedDel.error).toBeUndefined();
  expect(filesWithUnapprovedDel.payload?.allow_unapproved_delete).toBe(true);
  expect(
    countConnectionAdvancedConfig({
      kind: "files",
      timeoutMs: 15000,
      statementTimeoutMs: null,
      maxRows: null,
      maxResponseBytes: null,
      maxFileBytes: null,
      headersText: "",
      allowedMethodsText: "",
      includeText: "",
      allowUnapprovedDelete: true,
    }),
  ).toBe(1);

  // 4. Citation resolution across Knowledge + SQL sources & unresolved [S99]
  expect(extractCitationIds("见 [S1] 与 [S99] 和 [S1]。")).toEqual(["S1", "S99"]);
  const mockSteps: StepExecutionRecord[] = [
    {
      id: 1,
      trace_id: "t1",
      step_index: 0,
      step_id: "search",
      step_type: "tool",
      status: "completed",
      input_summary: "",
      output_text: "ok",
      tool_calls: [
        {
          call_id: "c1",
          tool_name: "docs.search",
          arguments: {},
          output_summary: "",
          status: "completed",
          latency_ms: 5,
          require_approval: false,
          sources: [
            {
              id: "S1",
              kind: "knowledge",
              connection: "docs",
              title: "Refund Policy",
              path: "refund_policy.md",
              snippet: "1-3 business days",
              updated_at: "2026-01-01T00:00:00Z",
              score: 0.92,
              retrieved_at: "2026-01-01T00:00:00Z",
            },
          ],
        },
        {
          call_id: "c2",
          tool_name: "orders.query",
          arguments: {},
          output_summary: "",
          status: "completed",
          latency_ms: 8,
          require_approval: false,
          sources: [
            {
              id: "S2",
              kind: "sql",
              connection: "orders",
              statement: "SELECT order_id FROM orders LIMIT 5",
              row_count: 2,
              retrieved_at: "2026-01-01T00:00:00Z",
            },
          ],
        },
      ],
      token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 15,
      started_at: "2026-01-01T00:00:00Z",
    },
    {
      id: 2,
      trace_id: "t1",
      step_index: 1,
      step_id: "answer",
      step_type: "llm",
      status: "failed",
      input_summary: "",
      output_text: "Ref [S1], order [S2], fake [S99].",
      tool_calls: [],
      citations: [
        { id: "S1", valid: true, source: { id: "S1", kind: "knowledge", path: "refund_policy.md", retrieved_at: "2026-01-01T00:00:00Z" } },
        { id: "S99", valid: false, source: { id: "S99", kind: "unknown", retrieved_at: "" } },
      ],
      token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 10,
      started_at: "2026-01-01T00:00:00Z",
    },
  ];
  const stepResolved = resolveStepCitations(mockSteps[1], mockSteps);
  expect(stepResolved.map((c) => `${c.id}:${c.valid}`)).toEqual(["S1:true", "S99:false", "S2:true"]);
  const runResolved = resolveRunOutputCitations("Summary [S1] and [S99].", mockSteps);
  expect(runResolved.map((c) => `${c.id}:${c.valid}`)).toEqual(["S1:true", "S99:false"]);

  // 5. Data Q&A assistant wizard template builder
  const generatedMd = buildWorkflowTemplate({
    name: "support_assistant",
    template: "data_qa_assistant",
    defaultModel: "mock-smart",
    dataQa: {
      sqlSelections: [{ connection: "orders", tables: ["orders", "refunds"] }],
      knowledgeConnections: ["docs"],
      actorGroups: ["support_team"],
    },
  });
  expect(generatedMd).toContain("builtin.now");
  expect(generatedMd).toContain("orders.describe");
  expect(generatedMd).toContain("orders.query");
  expect(generatedMd).toContain("builtin.render_table");
  expect(generatedMd).toContain("docs.search");
  expect(generatedMd).toContain("citations: required");
  expect(generatedMd).toContain("group:support_team");
  expect(generatedMd).toContain("{{steps.investigate.meta.empty}}");
  expect(generatedMd).toContain("fallback");
});
test("Phase 8B: serializer conversation round-trip, advanced counters, variable chips, and queued status helpers", () => {
  const parsed: ParsedWorkflow = {
    name: "refund_qa",
    description: "Multi-turn support assistant",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    conversation: {
      max_turns: 12,
      ttl: "48h",
      max_chars: 12000,
    },
    triggers: [
      {
        id: "zendesk_hook",
        type: "webhook",
        actor: { id: "webhook:zendesk", display_name: "Zendesk Bot" },
        conversation: { key: "zendesk:{{body.ticket_id}}" },
      },
    ],
    steps: [
      {
        id: "fanout",
        type: "workflow",
        workflow: "refund_qa",
        foreach: "{{input.messages}}",
        concurrency: 3,
        actor: { id: "{{item.sender}}" },
        conversation: { key: "{{item.chat_id}}:{{item.sender}}" },
        args: { question: "{{item.question}}" },
      },
    ],
  };

  const doc = parsedToEditableDoc(parsed, "# Prompt body");
  expect(doc.conversation).toEqual({
    max_turns: 12,
    ttl: "48h",
    max_chars: 12000,
  });
  expect(doc.triggers?.[0]?.conversation?.key).toBe("zendesk:{{body.ticket_id}}");
  expect(doc.steps[0]?.conversation?.key).toBe("{{item.chat_id}}:{{item.sender}}");

  expect(countWorkflowAdvancedConfig(doc)).toBeGreaterThanOrEqual(2);
  expect(countStepAdvancedConfig(doc.steps[0]!)).toBeGreaterThanOrEqual(3);

  const chips = buildVariableChips(doc, [], doc.steps[0]!, 0);
  expect(chips).toContain("{{conversation}}");
  expect(chips).toContain("{{conversation.key}}");
  expect(chips).toContain("{{conversation.last.output?}}");

  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("conversation:");
  expect(md).toContain("max_turns: 12");
  expect(md).toContain("ttl: 48h");
  expect(md).toContain("max_chars: 12000");
  expect(md).toContain('key: "zendesk:{{body.ticket_id}}"');
  expect(md).toContain('key: "{{item.chat_id}}:{{item.sender}}"');

  // Queued status parity
  expect(runStatusIndicator("queued")).toBe("queued");
  expect(runStatusBadgeVariant("queued")).toBe("neutral");
  expect(["Queued", "排队中"]).toContain(runStatusLabel("queued"));
  expect(isTerminalRunStatus("queued")).toBe(false);
});
test("reconcileSchemaFormValues updates unedited schema defaults and preserves user edits", () => {
  const prevFields: InferredInputField[] = [
    {
      name: "start",
      title: "Start",
      field_type: "string",
      required: false,
      default_value: "2026-12-05T00:00:00Z",
      enum_values: [],
    },
    {
      name: "title",
      title: "Title",
      field_type: "string",
      required: false,
      default_value: "Old Title",
      enum_values: [],
    },
    {
      name: "legacy_unedited",
      title: "Legacy",
      field_type: "string",
      required: false,
      default_value: "drop-me",
      enum_values: [],
    },
    {
      name: "legacy_edited",
      title: "Legacy Edited",
      field_type: "string",
      required: false,
      default_value: "orig",
      enum_values: [],
    },
  ];
  const prevDefaults = initSchemaFormValues(prevFields);
  const current = {
    ...prevDefaults,
    title: "Custom User Title",
    legacy_edited: "user kept this",
  };

  const nextFields: InferredInputField[] = [
    {
      name: "start",
      title: "Start",
      field_type: "string",
      required: false,
      default_value: "2026-12-01T00:00:00Z",
      enum_values: [],
    },
    {
      name: "title",
      title: "Title",
      field_type: "string",
      required: false,
      default_value: "New Title",
      enum_values: [],
    },
    {
      name: "added_flag",
      title: "Added Flag",
      field_type: "boolean",
      required: false,
      default_value: true,
      enum_values: [],
    },
  ];
  const nextDefaults = initSchemaFormValues(nextFields);
  const { values, changed } = reconcileSchemaFormValues(
    current,
    prevDefaults,
    nextDefaults,
    nextFields,
  );

  expect(changed).toBe(true);
  expect(values.start).toBe("2026-12-01T00:00:00Z");
  expect(values.title).toBe("Custom User Title");
  expect(values.added_flag).toBe("true");
  expect("legacy_unedited" in values).toBe(false);
  expect(values.legacy_edited).toBe("user kept this");

  const second = reconcileSchemaFormValues(values, nextDefaults, nextDefaults, nextFields);
  expect(second.changed).toBe(false);
});
test("serializeWorkflowMarkdown preserves explicit token_budget disabled opt-out", () => {
  const doc = parsedToEditableDoc(
    {
      name: "opt_out_wf",
      description: "",
      model: "mock-smart",
      max_tool_steps: 4,
      max_workflow_steps: 10,
      token_budget: {
        enabled: false,
        window: "1h",
        max_tokens: null,
        max_run_tokens: null,
      },
      steps: [{ id: "ask", type: "llm", terminal: true }],
    },
    "## ask\nHi\n",
  );
  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("token_budget:\n  enabled: false");
});
test("Phase 10 P2 unit: workflow/step title round-trip, type-prefixed IDs, atomic id rename, slug derivation, and canonical vocabulary", () => {
  // 1. Optional Chinese title round-trip on workflow & steps
  const parsedWithTitles: ParsedWorkflow = {
    name: "refund_qa",
    title: "售后退款答疑",
    description: "Handle after-sale refund inquiries",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    steps: [
      { id: "lookup_order", title: "查询订单状态", type: "tool", tool: "orders.query" },
      {
        id: "check_policy",
        title: "判断是否符合退款条件",
        type: "branch",
        on: "{{steps.lookup_order.output.eligible}}",
        cases: { true: "draft_reply", default: "escalate" },
      },
      {
        id: "draft_reply",
        title: "起草回复",
        type: "llm",
        next: "finish",
        args: { order: "{{steps.lookup_order.output.id}}" },
      },
      { id: "escalate", title: "人工兜底", type: "end" },
      { id: "finish", type: "end" },
    ],
    prompts: {
      draft_reply: { step_id: "draft_reply", line: 12, template: "Order: {{steps.lookup_order.output}}" },
      escalate: { step_id: "escalate", line: 16, template: "Escalate {{context.lookup_order.summary}}" },
      finish: { step_id: "finish", line: 19, template: "Done" },
    },
  };
  const doc = parsedToEditableDoc(parsedWithTitles);
  expect(doc.title).toBe("售后退款答疑");
  expect(doc.steps[0]?.title).toBe("查询订单状态");
  expect(doc.steps[1]?.title).toBe("判断是否符合退款条件");

  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("title: 售后退款答疑");
  expect(md).toContain("title: 查询订单状态");
  expect(md).toContain("title: 判断是否符合退款条件");

  // 2. Type-prefixed ID generation & validation
  expect(generateStepId("llm", [])).toBe("llm_1");
  expect(generateStepId("llm", ["llm_1"])).toBe("llm_2");
  expect(generateStepId("tool", [])).toBe("tool_1");
  expect(generateStepId("workflow", [])).toBe("workflow_1");
  expect(generateStepId("branch", [])).toBe("branch_1");
  expect(generateStepId("input", [])).toBe("input_1");
  expect(generateStepId("end", [])).toBe("end_1");
  expect(validateStepId("", ["a"])).not.toBeNull();
  expect(validateStepId("prev", ["a"])).not.toBeNull();
  expect(validateStepId("__end__", ["a"])).not.toBeNull();
  expect(validateStepId("a", ["a", "b"], "b")).not.toBeNull();
  expect(validateStepId("valid_id_2", ["a", "b"], "a")).toBeNull();

  // 3. Slug derivation (ASCII + Chinese fallback + collision suffix)
  expect(deriveWorkflowSlug("Refund Policy Q&A", [])).toBe("refund_policy_q_a");
  expect(deriveWorkflowSlug("Refund Policy Q&A", ["refund_policy_q_a"])).toBe("refund_policy_q_a_2");
  expect(deriveWorkflowSlug("售后退款答疑", [])).toBe("workflow_1");
  expect(deriveWorkflowSlug("异常排查", ["workflow_1"])).toBe("workflow_2");

  // 4. Atomic ID rename across prompts, {{steps.x...}}, {{context.x...}}, {{loop.visits.x}}, next, cases, on_error, on_limit
  const renameDoc = parsedToEditableDoc({
    name: "rename_test",
    description: "",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    steps: [
      {
        id: "old_step",
        title: "初始排查",
        type: "llm",
        max_visits: 3,
        on_limit: "fallback_end",
        on_error: "old_step",
        set_state: { last: "{{steps.old_step.output}}" },
      },
      {
        id: "route",
        type: "branch",
        on: "{{steps.old_step.output.ok}}",
        cases: { retry: "old_step", default: "summarize" },
      },
      {
        id: "summarize",
        type: "tool",
        tool: "orders.query",
        args: {
          body: "{{steps.old_step.output}} / {{context.old_step}} / {{loop.visits.old_step}}",
        },
        next: "old_step",
      },
      { id: "fallback_end", type: "end" },
    ],
    prompts: {
      old_step: { step_id: "old_step", line: 10, template: "Check {{steps.old_step.output}}" },
      fallback_end: { step_id: "fallback_end", line: 14, template: "From {{context.old_step.msg}}" },
    },
  });
  const renamed = renameStepIdAndReferences(renameDoc, "old_step", "diagnose_issue");
  expect(renamed.steps[0]?.id).toBe("diagnose_issue");
  expect(renamed.steps[0]?.title).toBe("初始排查");
  expect(renamed.steps[0]?.on_error).toBe("diagnose_issue");
  expect(renamed.steps[0]?.set_state?.last).toBe("{{steps.diagnose_issue.output}}");
  expect(renamed.steps[1]?.on).toBe("{{steps.diagnose_issue.output.ok}}");
  expect(renamed.steps[1]?.cases?.retry).toBe("diagnose_issue");
  expect(renamed.steps[2]?.next).toBe("diagnose_issue");
  expect(renamed.steps[2]?.args?.body).toBe(
    "{{steps.diagnose_issue.output}} / {{context.diagnose_issue}} / {{loop.visits.diagnose_issue}}",
  );
  expect(renamed.prompts.old_step).toBeUndefined();
  expect(renamed.prompts.diagnose_issue).toBe("Check {{steps.diagnose_issue.output}}");
  expect(renamed.prompts.fallback_end).toBe("From {{context.diagnose_issue.msg}}");

  // 5. Canonical bilingual step type & RunOrigin labels with zero rejected terms
  const prevLang = getLangPref();
  try {
    setLangPref("en");
    expect(stepTypeLabel("llm")).toBe("LLM Step");
    expect(stepTypeLabel("tool")).toBe("Tool Step");
    expect(stepTypeLabel("workflow")).toBe("Workflow Step");
    expect(stepTypeLabel("input")).toBe("Human Input Step");
    expect(stepTypeLabel("branch")).toBe("Branch");
    expect(stepTypeLabel("end")).toBe("End");
    expect(localizeOriginKind("manual")).toBe("Manual");
    expect(localizeOriginKind("debug")).toBe("Debug");
    expect(localizeOriginKind("schedule")).toBe("Schedule");
    expect(localizeOriginKind("webhook")).toBe("Webhook");
    expect(localizeOriginKind("file_watch")).toBe("File watch");
    expect(localizeOriginKind("api")).toBe("API/CLI");
    expect(localizeOriginKind("workflow_call")).toBe("Workflow call");
    expect(localizeOriginKind("eval")).toBe("Eval");

    setLangPref("zh");
    expect(stepTypeLabel("llm")).toBe("AI 处理");
    expect(stepTypeLabel("tool")).toBe("调用工具");
    expect(stepTypeLabel("workflow")).toBe("调用工作流");
    expect(stepTypeLabel("input")).toBe("人工输入");
    expect(stepTypeLabel("branch")).toBe("条件分支");
    expect(stepTypeLabel("end")).toBe("结束运行");
    expect(localizeOriginKind("manual")).toBe("手动");
    expect(localizeOriginKind("debug")).toBe("调试");
    expect(localizeOriginKind("schedule")).toBe("定时");
    expect(localizeOriginKind("webhook")).toBe("Webhook");
    expect(localizeOriginKind("file_watch")).toBe("文件监听");
    expect(localizeOriginKind("api")).toBe("API/CLI");
    expect(localizeOriginKind("workflow_call")).toBe("上游调用");
    expect(localizeOriginKind("eval")).toBe("评测");
  } finally {
    setLangPref(prevLang);
  }
});
test("Structured Flow Tree projection & context-aware mutations", () => {
  // 1. Nested branch + on_error sub-block + shared reconvergence (客服-智能答疑 topology)
  const qaSteps: EditableWorkflowDoc["steps"] = [
    {
      id: "route_ack_enabled",
      type: "branch",
      on: "{{input.send_ack?}}",
      cases: { true: "route_ack_webhook", default: "investigate_and_answer" },
    },
    {
      id: "route_ack_webhook",
      type: "branch",
      on: "empty:{{input.webhook_url?}}",
      cases: { "empty:": "investigate_and_answer", default: "send_ack_notify" },
    },
    {
      id: "send_ack_notify",
      type: "tool",
      tool: "wecom_notify",
      on_error: "investigate_and_answer",
      next: "investigate_and_answer",
    },
    {
      id: "investigate_and_answer",
      type: "llm",
      on_error: "fallback_reply",
      next: "route_notify",
    },
    {
      id: "fallback_reply",
      type: "llm",
      model: "gateway-flash",
      next: "route_notify",
    },
    {
      id: "route_notify",
      type: "branch",
      on: "empty:{{input.webhook_url?}}",
      cases: { "empty:": "finish", default: "send_wecom_notify" },
    },
    {
      id: "send_wecom_notify",
      type: "tool",
      tool: "wecom_notify",
      next: "finish",
    },
    { id: "finish", type: "end" },
  ];

  const qaTree = buildStructuredFlowTree(qaSteps);
  const qaRootIds = qaTree.items.map((it) => (it as FlowTreeStepNode).step.id);
  expect(qaRootIds).toEqual([
    "route_ack_enabled",
    "investigate_and_answer",
    "route_notify",
    "finish",
  ]);
  const qaRenderedAll = qaTree.items.flatMap(collectSubtreeStepIds);
  expect(qaRenderedAll.length).toBe(qaSteps.length);
  expect(new Set(qaRenderedAll).size).toBe(qaSteps.length);

  const routeAck = qaTree.stepNodeById.get("route_ack_enabled")!;
  expect(routeAck.branchArms.map((a) => a.keys)).toEqual([["true"], ["default"]]);
  expect(routeAck.branchArms[0].children.map((c) => (c as FlowTreeStepNode).step.id)).toEqual([
    "route_ack_webhook",
  ]);
  expect(routeAck.branchArms[1].children.length).toBe(0);
  expect(routeAck.branchArms[1].outcome).toEqual({
    kind: "jump",
    targetStepId: "investigate_and_answer",
    targetStepIndex: 3,
    isNaturalJoin: true,
  });

  const webhookNode = qaTree.stepNodeById.get("route_ack_webhook")!;
  expect(webhookNode.branchArms.map((a) => a.keys)).toEqual([["empty:"], ["default"]]);
  const sendAckNode = qaTree.stepNodeById.get("send_ack_notify")!;
  expect(sendAckNode.explicitJumpTargetId).toBeNull();
  expect(sendAckNode.errorArm?.children.length).toBe(0);
  expect(sendAckNode.errorArm?.outcome.kind).toBe("jump");

  const invNode = qaTree.stepNodeById.get("investigate_and_answer")!;
  expect(invNode.errorArm?.children.map((c) => (c as FlowTreeStepNode).step.id)).toEqual([
    "fallback_reply",
  ]);

  // Parent branch summary keeps only the expression (no redundant case -> target dump)
  const dummyDoc: EditableWorkflowDoc = {
    name: "qa",
    description: "",
    model: "mock-smart",
    is_single_prompt: false,
    max_tool_steps: 5,
    max_workflow_steps: 20,
    schedule: null,
    token_budget: null,
    input_schema: null,
    output_schema: null,
    steps: qaSteps,
    prompts: {},
  };
  const branchSummary = buildStepSummary(qaSteps[0], dummyDoc);
  expect(branchSummary).toContain("{{input.send_ack?}}");
  expect(branchSummary).not.toContain("route_ack_webhook");

  // 2. Same-branch multi-case merge (监控-接口异常巡检 topology)
  const monSteps: EditableWorkflowDoc["steps"] = [
    { id: "inspect_health", type: "tool", tool: "inspect_http_error_health" },
    {
      id: "route_decision",
      type: "branch",
      on: "{{steps.inspect_health.output.decision}}",
      cases: {
        alert: "analyze_incident",
        escalate: "analyze_incident",
        recovered: "route_recovery_webhook",
        default: "finish_silent",
      },
    },
    { id: "analyze_incident", type: "llm", on_error: "fallback_alert", next: "route_alert_webhook" },
    { id: "fallback_alert", type: "llm", next: "route_alert_webhook" },
    {
      id: "route_alert_webhook",
      type: "branch",
      on: "empty:{{input.webhook_url?}}",
      cases: { "empty:": "finish_alert", default: "send_alert_notify" },
    },
    { id: "send_alert_notify", type: "tool", tool: "wecom_notify", next: "finish_alert" },
    {
      id: "route_recovery_webhook",
      type: "branch",
      on: "empty:{{input.webhook_url?}}",
      cases: { "empty:": "finish_recovered", default: "send_recovery_notify" },
    },
    { id: "send_recovery_notify", type: "tool", tool: "wecom_notify", next: "finish_recovered" },
    { id: "finish_alert", type: "end" },
    { id: "finish_recovered", type: "end" },
    { id: "finish_silent", type: "end" },
  ];
  const monTree = buildStructuredFlowTree(monSteps);
  const monAllIds = monTree.items.flatMap(collectSubtreeStepIds);
  expect(monAllIds.length).toBe(monSteps.length);
  expect(new Set(monAllIds).size).toBe(monSteps.length);

  const decNode = monTree.stepNodeById.get("route_decision")!;
  expect(decNode.branchArms.length).toBe(3);
  expect(decNode.branchArms[0].keys).toEqual(["alert", "escalate"]);
  expect(
    decNode.branchArms[0].children.map((c) => (c as FlowTreeStepNode).step.id),
  ).toEqual(["analyze_incident", "route_alert_webhook", "finish_alert"]);
  expect(
    monTree.stepNodeById.get("analyze_incident")?.errorArm?.children.map(
      (c) => (c as FlowTreeStepNode).step.id,
    ),
  ).toEqual(["fallback_alert"]);

  // 3. Parallel group container nested inside Loop container + hoisted exit (issue_triage_loop topology)
  const loopSteps: EditableWorkflowDoc["steps"] = [
    { id: "search_codebase", type: "tool", tool: "search_codebase", parallel: "gather" },
    { id: "query_logs", type: "tool", tool: "query_service_logs", parallel: "gather" },
    { id: "maybe_lookup_jira", type: "workflow", workflow: "jira_query_loop", parallel: "gather" },
    { id: "evaluate", type: "llm", max_visits: 2, on_limit: "synthesize_triage" },
    {
      id: "route_satisfied",
      type: "branch",
      on: "{{steps.evaluate.output.satisfied}}",
      cases: { true: "synthesize_triage", default: "search_codebase" },
    },
    { id: "synthesize_triage", type: "llm", terminal: true },
  ];
  const loopTree = buildStructuredFlowTree(loopSteps);
  expect(loopTree.items.length).toBe(2);
  const loopContainer = loopTree.items[0] as FlowTreeLoopNode;
  expect(loopContainer.kind).toBe("loop");
  expect(loopContainer.budget?.maxVisits).toBe(2);
  expect(loopContainer.budget?.onLimit).toBe("synthesize_triage");
  const parallelContainer = loopContainer.children[0] as FlowTreeParallelNode;
  expect(parallelContainer.kind).toBe("parallel");
  expect(parallelContainer.groupName).toBe("gather");
  expect(parallelContainer.steps.map((s) => s.step.id)).toEqual([
    "search_codebase",
    "query_logs",
    "maybe_lookup_jira",
  ]);
  expect((loopTree.items[1] as FlowTreeStepNode).step.id).toBe("synthesize_triage");
  expect(
    loopTree.stepNodeById.get("route_satisfied")?.branchArms.find((a) => a.keys[0] === "default")
      ?.outcome.kind,
  ).toBe("loop_back");

  // 4. Context-aware mutations: insert onto empty branch arm, move inside arm, delete error fallback
  const afterArmInsert = insertStepsInContext(
    dummyDoc,
    {
      kind: "branch_empty_arm",
      branchStepId: "route_ack_enabled",
      caseKeys: ["default"],
      targetId: "investigate_and_answer",
      insertIndex: 1,
    },
    {
      steps: [{ id: "llm_ack_skip", type: "llm" }],
      prompts: { llm_ack_skip: "Precheck" },
      selectId: "llm_ack_skip",
    },
  );
  const updatedBranch = afterArmInsert.nextDoc.steps.find((s) => s.id === "route_ack_enabled")!;
  expect(updatedBranch.cases?.default).toBe("llm_ack_skip");
  const insertedArmStep = afterArmInsert.nextDoc.steps.find((s) => s.id === "llm_ack_skip")!;
  expect(insertedArmStep.next).toBe("investigate_and_answer");
  expect(insertedArmStep.terminal).toBe(false);

  // Move fallback step swap test inside two-step error arm
  const errArmDoc: EditableWorkflowDoc = {
    ...dummyDoc,
    steps: [
      { id: "main_work", type: "llm", on_error: "err_1", next: "final_end" },
      { id: "err_1", type: "llm", next: "err_2" },
      { id: "err_2", type: "llm", next: "final_end" },
      { id: "final_end", type: "end" },
    ],
  };
  const swappedDoc = moveStepInContext(errArmDoc, "err_1", 1);
  expect(swappedDoc).not.toBeNull();
  const movedOwner = swappedDoc!.steps.find((s) => s.id === "main_work")!;
  expect(movedOwner.on_error).toBe("err_2");
  expect(swappedDoc!.steps.find((s) => s.id === "err_2")?.next).toBe("err_1");
  expect(swappedDoc!.steps.find((s) => s.id === "err_1")?.next).toBe("final_end");

  // Delete sole fallback clears owner's on_error cleanly
  const deletedErr = deleteStepInContext(dummyDoc, "fallback_reply");
  expect(deletedErr).not.toBeNull();
  expect(
    deletedErr!.nextDoc.steps.find((s) => s.id === "investigate_and_answer")?.on_error,
  ).toBeUndefined();
});
test("serializes and hydrates schedule.network while keeping unrestricted schedules compact", () => {
  const plainModel = scheduleApiToModel({ every: "5m", enabled: true });
  expect(plainModel.network).toBeUndefined();
  expect(scheduleModelToApiSpec(plainModel)).toBe("5m");
  expect(scheduleModelToApiSpec(scheduleApiToModel("every 5m"))).toBe("every 5m");

  const gatedModel = scheduleApiToModel({
    every: "10m",
    enabled: true,
    network: "office",
  });
  expect(gatedModel.network).toEqual(["office"]);
  expect(scheduleModelToApiSpec(gatedModel)).toEqual({
    every: "10m",
    enabled: true,
    network: "office",
  });

  const multiNetModel = scheduleApiToModel({
    cron: "0 9 * * 1-5",
    enabled: true,
    network: ["office", "lab"],
  });
  expect(multiNetModel.network).toEqual(["office", "lab"]);
  expect(scheduleModelToApiSpec(multiNetModel)).toEqual({
    cron: "0 9 * * 1-5",
    enabled: true,
    network: ["office", "lab"],
  });

  const doc: EditableWorkflowDoc = {
    name: "office_daily",
    title: "Office Daily",
    description: "Runs only at office",
    model: "mock-smart",
    is_single_prompt: true,
    max_tool_steps: 4,
    max_workflow_steps: 10,
    schedule: gatedModel,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: null,
    output_schema: null,
    steps: [
      {
        id: "main",
        type: "llm",
        terminal: true,
      },
    ],
    prompts: { main: "Summarize today." },
  };
  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("schedule:");
  expect(md).toContain("network: office");
});
test("serializes and hydrates schedule.catch_up without collapsing to string shorthand", () => {
  const plainCron = scheduleApiToModel({ cron: "0 9 * * *", enabled: true });
  expect(plainCron.catchUp).toBeUndefined();
  expect(scheduleModelToApiSpec(plainCron)).toBe("0 9 * * *");

  const catchUpCron = scheduleApiToModel({
    cron: "0 9 * * *",
    enabled: true,
    catch_up: true,
  });
  expect(catchUpCron.catchUp).toBe(true);
  expect(scheduleModelToApiSpec(catchUpCron)).toEqual({
    cron: "0 9 * * *",
    enabled: true,
    catch_up: true,
  });

  const multiCatchUp = scheduleApiToModel({
    enabled: true,
    catch_up: true,
    rules: [
      { window: "09:00-18:00", cron: "0 9 * * *" },
      { every: "1h" },
    ],
  });
  expect(multiCatchUp.catchUp).toBe(true);
  expect(scheduleModelToApiSpec(multiCatchUp)).toEqual({
    enabled: true,
    catch_up: true,
    rules: [
      { window: "09:00-18:00", cron: "0 9 * * *" },
      { every: "1h" },
    ],
  });

  const doc: EditableWorkflowDoc = {
    name: "morning_digest",
    title: "Morning Digest",
    description: "Catches up missed morning run",
    model: "mock-smart",
    is_single_prompt: true,
    max_tool_steps: 4,
    max_workflow_steps: 10,
    schedule: catchUpCron,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: null,
    output_schema: null,
    steps: [{ id: "main", type: "llm", terminal: true }],
    prompts: { main: "Summarize today." },
  };
  const md = serializeWorkflowMarkdown(doc);
  expect(md).toContain("schedule:");
  expect(md).toContain('cron: "0 9 * * *"');
  expect(md).toContain("catch_up: true");
});
test("formats cron and structured schedule rules into unified bilingual labels", () => {
  const prevLang = getLangPref();
  try {
    expect(formatScheduleExpression("30 17 * * 1-5", "zh")).toBe("工作日 17:30");
    expect(formatScheduleExpression("30 17 * * 1-5", "en")).toBe("Mon-Fri 17:30");

    expect(formatScheduleExpression("0 17 * * 4", "zh")).toBe("每周四 17:00");
    expect(formatScheduleExpression("0 17 * * 4", "en")).toBe("Thu 17:00");

    expect(formatScheduleExpression("0 9 * * *", "zh")).toBe("每天 09:00");
    expect(formatScheduleExpression("0 9 * * *", "en")).toBe("Daily 09:00");

    expect(formatScheduleExpression("0 9 * * 1,3,5", "zh")).toBe("周一、三、五 09:00");
    expect(formatScheduleExpression("0 9 * * 1,3,5", "en")).toBe("Mon,Wed,Fri 09:00");

    expect(formatScheduleExpression("0 10 * * 6,0", "zh")).toBe("周末 10:00");
    expect(formatScheduleExpression("0 10 * * 6,0", "en")).toBe("Sat-Sun 10:00");

    expect(formatScheduleExpression("0 9 1 * *", "zh")).toBe("每月1日 09:00");
    expect(formatScheduleExpression("0 9 1 * *", "en")).toBe("Day 1 09:00");

    expect(formatScheduleExpression("5m", "zh")).toBe("每5分");
    expect(formatScheduleExpression("5m", "en")).toBe("every 5m");
    expect(formatScheduleExpression("every 5m", "zh")).toBe("每5分");
    expect(formatScheduleExpression("every 5m", "en")).toBe("every 5m");

    expect(formatScheduleExpression("mon-fri 08:30-19:30 5m", "zh")).toBe(
      "工作日 08:30-19:30 每5分",
    );
    expect(formatScheduleExpression("mon-fri 08:30-19:30 5m", "en")).toBe(
      "Mon-Fri 08:30-19:30 5m",
    );

    expect(formatScheduleExpression("mon-fri 08:00-18:00 every 10s; +1", "zh")).toBe(
      "工作日 08:00-18:00 每10秒 +1",
    );
    expect(formatScheduleExpression("mon-fri 08:00-18:00 every 10s; +1", "en")).toBe(
      "Mon-Fri 08:00-18:00 10s +1",
    );

    expect(formatScheduleExpression("mon,tue,wed,thu,fri 08:30-12:00 15s; +2", "zh")).toBe(
      "工作日 08:30-12:00 每15秒 +2",
    );
    expect(formatScheduleExpression("mon,tue,wed,thu,fri 08:30-12:00 15s; +2", "en")).toBe(
      "Mon-Fri 08:30-12:00 15s +2",
    );

    expect(
      formatScheduleRuleLabel({ days: ["mon-fri"], window: "", expression: "30 17 * * *" }, "zh"),
    ).toBe("工作日 17:30");
    expect(
      formatScheduleRuleLabel(
        { days: ["mon-fri"], window: "09:00-18:00", expression: "0 * * * *" },
        "zh",
      ),
    ).toBe("工作日 09:00-18:00 每小时");

    expect(formatScheduleExpression("0 9 1-15 1,6 *", "zh")).toBe("0 9 1-15 1,6 *");
    expect(formatScheduleExpression("0 9 1-15 1,6 *", "en")).toBe("0 9 1-15 1,6 *");

    // Verify reactive currentLang() integration via formatScheduleBadgeLabel
    const singleRuleCron = scheduleApiToModel({
      enabled: true,
      network: ["office"],
      rules: [{ cron: "0 17 * * 4", input: { start: "-205h", stop: "-37h" } }],
    });
    const singleRuleInterval = scheduleApiToModel({
      enabled: true,
      network: ["office"],
      rules: [{ days: ["mon-fri"], window: "08:30-19:30", every: "5m" }],
    });

    setLangPref("zh");
    expect(formatScheduleBadgeLabel(singleRuleCron)).toBe("每周四 17:00 · @office");
    expect(formatScheduleBadgeLabel(singleRuleInterval)).toBe(
      "工作日 08:30-19:30 每5分 · @office",
    );

    setLangPref("en");
    expect(formatScheduleBadgeLabel(singleRuleCron)).toBe("Thu 17:00 · @office");
    expect(formatScheduleBadgeLabel(singleRuleInterval)).toBe(
      "Mon-Fri 08:30-19:30 5m · @office",
    );
  } finally {
    setLangPref(prevLang);
  }
});
test("x-secret schema helpers round-trip and preserve secret flag on string fields only", () => {
  const schema = rowsToSchema([
    {
      id: 1,
      name: "webhook_url",
      type: "string",
      itemType: "string",
      description: "WeCom webhook",
      required: true,
      secret: true,
    },
    {
      id: 2,
      name: "retries",
      type: "number",
      itemType: "string",
      description: "Retry count",
      required: false,
      secret: true,
    },
    {
      id: 3,
      name: "content",
      type: "string",
      itemType: "string",
      description: "Body",
      required: false,
      secret: false,
    },
  ]);

  const props = (schema as { properties?: Record<string, Record<string, unknown>> }).properties;
  expect(props?.webhook_url?.["x-secret"]).toBe(true);
  expect(props?.retries?.["x-secret"]).toBeUndefined();
  expect(props?.content?.["x-secret"]).toBeUndefined();

  const rows = rowsFromSchema(schema);
  expect(rows.find((r) => r.name === "webhook_url")?.secret).toBe(true);
  expect(rows.find((r) => r.name === "retries")?.secret).toBe(false);
  expect(rows.find((r) => r.name === "content")?.secret).toBe(false);

  const inferred = inferFieldsFromJsonSchema(schema);
  expect(inferred.find((f) => f.name === "webhook_url")?.secret).toBe(true);
  expect(Boolean(inferred.find((f) => f.name === "retries")?.secret)).toBe(false);
  expect(Boolean(inferred.find((f) => f.name === "content")?.secret)).toBe(false);

  const extracted = extractSchemaFields(schema);
  expect(extracted.find((f) => f.name === "webhook_url")?.secret).toBe(true);
  expect(Boolean(extracted.find((f) => f.name === "retries")?.secret)).toBe(false);
  expect(Boolean(extracted.find((f) => f.name === "content")?.secret)).toBe(false);
});
test("Multimodal: serializes image input schema and step images round-trip for single and multi-step workflows", () => {
  const fields = inferFieldsFromJsonSchema({
    type: "object",
    required: ["screenshot"],
    properties: {
      screenshot: { type: "string", format: "image", title: "Screenshot" },
      note: { type: "string" },
    },
  });
  expect(fields).toHaveLength(2);
  expect(fields[0]?.format).toBe("image");

  const singleDoc = parsedToEditableDoc({
    name: "vision_single",
    description: "Inspect a receipt",
    model: "mock-smart",
    is_single_prompt: true,
    max_tool_steps: 5,
    max_workflow_steps: 50,
    input_schema: {
      type: "object",
      properties: {
        screenshot: { type: "string", format: "image" },
      },
      required: ["screenshot"],
    },
    frontmatter_images: ["{{input.screenshot}}", "docs:receipt.png"],
    steps: [
      {
        id: "main",
        type: "llm",
        images: ["{{input.screenshot}}", "docs:receipt.png"],
        terminal: true,
      },
    ],
    prompts: { main: { step_id: "main", line: 10, template: "Read the receipt." } },
  });
  const singleMd = serializeWorkflowMarkdown(singleDoc);
  expect(singleMd).toContain("images:");
  expect(singleMd).toContain("{{input.screenshot}}");
  expect(singleMd).toContain("docs:receipt.png");

  const multiDoc = convertToMultiStep(singleDoc);
  const multiMd = serializeWorkflowMarkdown(multiDoc);
  expect(multiMd).toContain("steps:");
  expect(multiMd).toContain('images: ["{{input.screenshot}}", "docs:receipt.png"]');
});
