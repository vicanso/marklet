import { expect, test } from "nsh/test";
import {
  extractCitationIds,
  resolveRunOutputCitations,
  resolveStepCitations,
} from "../components/CitationChips";
import {
  inferFieldsFromJsonSchema,
  initSchemaFormValues,
  reconcileSchemaFormValues,
} from "../components/SchemaInputForm";
import { isSqlToolTrace, parseSqlRejectedError } from "../components/SqlExecutionCard";
import { rowsFromSchema, rowsToSchema, schemaRequiresJsonMode } from "../components/ToolEditorDialog";
import {
  cloneSqlAdhocConfig,
  countConnectionAdvancedConfig,
  mergeIntrospectedAndAdhocTables,
  validateConnectionDraft,
} from "../components/tool-editor/connectionHelpers";
import {
  computeArgsForToolSwitch,
  countStepAdvancedConfig,
  countWorkflowAdvancedConfig,
  inferClientToolParameters,
  isToolAllowedByWhitelist,
  parseToolArgInput,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
} from "../components/workflow-builder/helpers";
import { workflowUsesAdhocSqlQuery } from "../components/workflow-builder/WorkflowAllowedActorsField";
import { extractSchemaFields } from "../pages/tools/toolRegistryUtils";
import type {
  InferredInputField,
  ModelConfig,
  SecretInfo,
  StepExecutionRecord,
  ToolCallTrace,
  UnifiedToolInfo,
} from "../store/types";
import { getLangPref, setLangPref } from "./i18n";
import {
  extractModelSecretKey,
  isChatModel,
  isModelReady,
  pickDefaultReadyModel,
} from "./modelReadiness";
import {
  isTerminalRunStatus,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "./statusFormat";
import {
  formatScheduleBadgeLabel,
  formatScheduleExpression,
  formatScheduleRuleLabel,
  stepTypeLabel,
} from "./workflowI18n";
import { createWorkflow, scheduleApiToModel } from "./workflowDocument";

test("tool parameter schema round-trips, x-secret fields, and argument parsing helpers", () => {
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

  // Switching array -> object drops stale `items`
  const mutated = rows.map((r) =>
    r.name === "triggers" ? { ...r, type: "object" as const } : r,
  );
  const mutatedSchema = rowsToSchema(mutated, original);
  const triggersProp = (mutatedSchema.properties as Record<string, Record<string, unknown>>)
    .triggers;
  expect(triggersProp.type).toBe("object");
  expect("items" in triggersProp).toBe(false);

  // x-secret preserved on string fields only
  const secretSchema = rowsToSchema([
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
  const secretProps = (secretSchema as { properties?: Record<string, Record<string, unknown>> })
    .properties;
  expect(secretProps?.webhook_url?.["x-secret"]).toBe(true);
  expect(secretProps?.retries?.["x-secret"]).toBeUndefined();
  expect(secretProps?.content?.["x-secret"]).toBeUndefined();

  expect(rowsFromSchema(secretSchema).find((r) => r.name === "webhook_url")?.secret).toBe(true);
  expect(rowsFromSchema(secretSchema).find((r) => r.name === "retries")?.secret).toBe(false);
  expect(inferFieldsFromJsonSchema(secretSchema).find((f) => f.name === "webhook_url")?.secret).toBe(
    true,
  );
  expect(extractSchemaFields(secretSchema).find((f) => f.name === "webhook_url")?.secret).toBe(
    true,
  );

  // parseToolArgInput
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

  expect(
    inferClientToolParameters({
      toolType: "bash",
      argsLines: ["--id", "{{id}}", "{{tag?}}"],
      url: "",
      headersText: "",
      bodyText: "",
    }),
  ).toEqual({
    type: "object",
    properties: { id: { type: "string" }, tag: { type: "string" } },
    required: ["id"],
    additionalProperties: false,
  });
});

test("tool-switch arg cleaning, MCP whitelist toggles, and step/workflow helpers", () => {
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

  expect(computeArgsForToolSwitch({ group: "{{input.group}}" }, checkNeedHandleTool)).toEqual({
    messages: "{{input.messages}}",
    triggers: "{{input.triggers}}",
  });
  expect(computeArgsForToolSwitch({ group: "研发技术支持群" }, checkNeedHandleTool)).toEqual({
    group: "研发技术支持群",
    messages: "{{input.messages}}",
    triggers: "{{input.triggers}}",
  });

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
  expect(computeArgsForToolSwitch({ group: "{{input.group}}" }, sharedGroupTool)).toEqual({
    group: "{{input.group}}",
  });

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
  expect(toggleMcpWildcardInWhitelist(["wecom_notify", "charts.*"], "charts", chartTools)).toEqual(
    ["wecom_notify"],
  );
  expect(
    toggleToolInWhitelist(["wecom_notify", "charts.*"], "charts.render_chart", "charts", chartTools),
  ).toEqual(["wecom_notify", "charts.get_chart_schema", "charts.list_chart_types"]);
  expect(
    toggleToolInWhitelist(["*"], "wecom_notify", null, [], ["wecom_notify", ...chartTools]),
  ).toEqual(chartTools);

  expect(countStepAdvancedConfig({ id: "draft", type: "llm", retry: 2 })).toBe(1);
  expect(countStepAdvancedConfig({ id: "clean", type: "llm" })).toBe(0);

  const { doc } = createWorkflow({
    kind: "parsed",
    parsed: {
      name: "refund_qa",
      model: "mock-smart",
      max_tool_steps: 4,
      max_workflow_steps: 10,
      steps: [
        {
          id: "fetch_orders",
          type: "tool",
          tool: "orders.query",
          args: { sql: "SELECT * FROM orders" },
        },
        { id: "answer", type: "llm", citations: "required", terminal: true },
      ],
    },
  });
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
  expect(countWorkflowAdvancedConfig(doc)).toBeGreaterThanOrEqual(0);
});

test("connectionHelpers, SQL trace parser, citations, modelReadiness, and schema reconcile", () => {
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

  const merged = mergeIntrospectedAndAdhocTables(
    [
      {
        name: "orders",
        columns: [
          { name: "order_id", type: "TEXT" },
          { name: "secret_note", type: "TEXT" },
        ],
      },
    ],
    { enabled: true, tables: { orders: { columns: ["order_id", "legacy_col"] } } },
  );
  expect(merged[0]?.columns.find((c) => c.name === "legacy_col")?.missing).toBe(true);

  const rejectedTable = parseSqlRejectedError(
    "tool failed: sql_rejected: table_not_allowed: table 'audit_logs' is not whitelisted (allowed tables: orders)",
  );
  expect(rejectedTable?.rule).toBe("table_not_allowed");
  expect(rejectedTable?.identifiers).toEqual(["audit_logs"]);
  expect(rejectedTable?.allowedTables).toBe("orders");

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

  // modelReadiness
  const chatDefault: ModelConfig = {
    name: "mock-smart",
    provider: "mock",
    model_id: "mock-smart",
    structured_output: "json_schema",
  };
  const deepseek: ModelConfig = {
    name: "deepseek-chat",
    provider: "openai_compatible",
    model_id: "deepseek-chat",
    api_key: "${DEEPSEEK_API_KEY}",
    structured_output: "auto",
    kind: "chat",
  };
  const embedModel: ModelConfig = {
    name: "embed-small",
    provider: "openai_compatible",
    model_id: "text-embedding-3-small",
    structured_output: "auto",
    kind: "embedding",
  };
  const secretsUnset: SecretInfo[] = [
    { key: "DEEPSEEK_API_KEY", source: "missing", is_set: false, referenced_by: [] },
  ];
  const secretsSet: SecretInfo[] = [
    { key: "DEEPSEEK_API_KEY", source: "keychain", is_set: true, referenced_by: [] },
  ];
  expect(extractModelSecretKey("${DEEPSEEK_API_KEY}")).toBe("DEEPSEEK_API_KEY");
  expect(extractModelSecretKey("env:OPENAI_API_KEY")).toBe("OPENAI_API_KEY");
  expect(isChatModel(chatDefault)).toBe(true);
  expect(isChatModel(embedModel)).toBe(false);
  expect(isModelReady(deepseek, secretsUnset)).toBe(false);
  expect(isModelReady(deepseek, secretsSet)).toBe(true);
  expect(pickDefaultReadyModel([embedModel, deepseek, chatDefault], secretsUnset)).toBe("mock-smart");
  expect(pickDefaultReadyModel([embedModel, deepseek, chatDefault], secretsSet)).toBe(
    "deepseek-chat",
  );

  // Citations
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
      output_text: "Ref [S1], fake [S99].",
      tool_calls: [],
      citations: [
        {
          id: "S1",
          valid: true,
          source: {
            id: "S1",
            kind: "knowledge",
            path: "refund_policy.md",
            retrieved_at: "2026-01-01T00:00:00Z",
          },
        },
        { id: "S99", valid: false, source: { id: "S99", kind: "unknown", retrieved_at: "" } },
      ],
      token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 10,
      started_at: "2026-01-01T00:00:00Z",
    },
  ];
  expect(resolveStepCitations(mockSteps[1]!, mockSteps).map((c) => `${c.id}:${c.valid}`)).toEqual([
    "S1:true",
    "S99:false",
  ]);
  expect(
    resolveRunOutputCitations("Summary [S1] and [S99].", mockSteps).map((c) => `${c.id}:${c.valid}`),
  ).toEqual(["S1:true", "S99:false"]);

  // reconcileSchemaFormValues + multimodal field inference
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
  ];
  const prevDefaults = initSchemaFormValues(prevFields);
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
  const reconciled = reconcileSchemaFormValues(
    { ...prevDefaults, title: "Custom User Title" },
    prevDefaults,
    nextDefaults,
    nextFields,
  );
  expect(reconciled.changed).toBe(true);
  expect(reconciled.values).toEqual({
    start: "2026-12-01T00:00:00Z",
    title: "Custom User Title",
    added_flag: "true",
  });

  const imgFields = inferFieldsFromJsonSchema({
    type: "object",
    required: ["screenshot"],
    properties: {
      screenshot: { type: "string", format: "image", title: "Screenshot" },
    },
  });
  expect(imgFields[0]?.format).toBe("image");
});

test("bilingual i18n formatting for schedules, step types, and run statuses", () => {
  const prevLang = getLangPref();
  try {
    expect(formatScheduleExpression("30 17 * * 1-5", "zh")).toBe("工作日 17:30");
    expect(formatScheduleExpression("30 17 * * 1-5", "en")).toBe("Mon-Fri 17:30");
    expect(formatScheduleExpression("0 17 * * 4", "zh")).toBe("每周四 17:00");
    expect(formatScheduleExpression("0 9 * * *", "en")).toBe("Daily 09:00");
    expect(formatScheduleExpression("every 5m", "zh")).toBe("每5分");
    expect(
      formatScheduleRuleLabel({ days: ["mon-fri"], window: "", expression: "30 17 * * *" }, "zh"),
    ).toBe("工作日 17:30");

    const singleRuleCron = scheduleApiToModel({
      enabled: true,
      network: ["office"],
      rules: [{ cron: "0 17 * * 4" }],
    });
    setLangPref("zh");
    expect(formatScheduleBadgeLabel(singleRuleCron)).toBe("每周四 17:00 · @office");
    expect(stepTypeLabel("llm")).toBe("AI 处理");
    expect(localizeOriginKind("manual")).toBe("手动");

    setLangPref("en");
    expect(formatScheduleBadgeLabel(singleRuleCron)).toBe("Thu 17:00 · @office");
    expect(stepTypeLabel("llm")).toBe("LLM Step");
    expect(localizeOriginKind("manual")).toBe("Manual");

    expect(runStatusIndicator("queued")).toBe("queued");
    expect(runStatusBadgeVariant("queued")).toBe("neutral");
    expect(["Queued", "排队中"]).toContain(runStatusLabel("queued"));
    expect(isTerminalRunStatus("queued")).toBe(false);
    expect(isTerminalRunStatus("completed")).toBe(true);
  } finally {
    setLangPref(prevLang);
  }
});
