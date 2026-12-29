import { expect, test } from "nsh/test";
import type { ParsedWorkflow, UnifiedToolInfo, WorkflowDiagnostic } from "../store/types";
import {
  buildStructuredFlowTree,
  canDropStepIntoContext,
  createSteps,
  createWorkflow,
  createWorkflowDraftSync,
  deriveWorkflowSlug,
  editWorkflow,
  generateStepId,
  indexWorkflowDiagnostics,
  inputSchemaToRows,
  mergeAllFieldDiagnostics,
  mergeFieldDiagnosticSummaries,
  rowsToInputSchema,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  validateStepId,
  type FieldDiagnosticSummary,
  type FlowTreeLoopNode,
  type InputFieldSchemaRow,
  type WorkflowDocument,
  type WorkflowTemplateId,
} from "./workflowDocument";

const ALL_TEMPLATES: readonly WorkflowTemplateId[] = [
  "simple",
  "tool_pipeline",
  "investigate",
  "decision_loop",
  "composable_loop_router",
  "data_qa_assistant",
  "scheduled_script",
  "event_trigger",
  "blank",
];

test("createWorkflow generates all 9 built-in templates with valid structure", () => {
  const sampleTool: UnifiedToolInfo = {
    name: "query_order_db",
    source: "builtin",
    description: "Query order record",
    require_approval: false,
    side_effect: false,
    timeout_ms: 5000,
    max_output_chars: 4000,
    parameters: {
      type: "object",
      properties: { order_id: { type: "string" } },
      required: ["order_id"],
    },
  };

  for (const template of ALL_TEMPLATES) {
    const { doc, markdown } = createWorkflow({
      kind: "template",
      name: `tpl_${template}`,
      title: `Template ${template}`,
      template,
      defaultModel: "mock-smart",
      firstTool: sampleTool,
      dataQa: {
        sqlSelections: [{ connection: "orders", tables: ["orders", "refunds"] }],
        knowledgeConnections: ["docs"],
        actorGroups: ["support_team"],
      },
      schedule: { expression: "every 5m", toolName: "query_order_db" },
      trigger: { preset: "webhook", paths: ["inbox/*.md"] },
    });
    expect(doc.name).toBe(`tpl_${template}`);
    expect(markdown.startsWith("---\n")).toBe(true);
    expect(markdown).toContain(`name: tpl_${template}`);
    if (template === "data_qa_assistant") {
      expect(markdown).toContain("builtin.now");
      expect(markdown).toContain("orders.describe");
      expect(markdown).toContain("orders.query");
      expect(markdown).toContain("builtin.render_table");
      expect(markdown).toContain("docs.search");
      expect(markdown).toContain("citations: required");
      expect(markdown).toContain("group:support_team");
      expect(markdown).toContain("{{steps.investigate.meta.empty}}");
    }
    if (template === "scheduled_script") {
      expect(markdown).toContain('schedule: "every 5m"');
    }
  }
});

test("createWorkflow round-trips parsed workflows, citations, schedules, conversation, token_budget, x-secret, and images", () => {
  const parsed: ParsedWorkflow = {
    name: "full_roundtrip",
    title: "售后全量回环",
    description: "End-to-end round-trip fixture",
    model: "mock-smart",
    published: true,
    max_tool_steps: 4,
    max_workflow_steps: 12,
    timeout: "3m",
    allowed_actors: ["group:support", "system:schedule"],
    token_budget: {
      enabled: false,
      window: "1h",
    },
    conversation: {
      max_turns: 12,
      ttl: "48h",
      max_chars: 12000,
    },
    schedule: {
      expression: "0 9 * * *",
      enabled: true,
      network: ["office"],
      catch_up: true,
      rules: [{ expression: "0 9 * * *", input: { mode: "daily" } }],
    },
    triggers: [
      {
        id: "hook1",
        type: "webhook",
        enabled: true,
        secret: "env:HOOK_SECRET",
        actor: { id: "webhook:bot", display_name: "Bot" },
        conversation: { key: "ticket:{{body.id}}" },
      },
    ],
    input_schema: rowsToInputSchema([
      {
        name: "question",
        title: "Question",
        type: "string",
        required: true,
        defaultValue: "",
        description: "User question",
        enumValues: [],
      },
      {
        name: "screenshot",
        title: "Screenshot",
        type: "image",
        required: false,
        defaultValue: "",
        description: "Image",
        enumValues: [],
      },
    ]),
    output_schema: {
      type: "object",
      properties: { summary: { type: "string" } },
      required: ["summary"],
      additionalProperties: false,
    },
    steps: [
      {
        id: "fetch",
        title: "查询",
        type: "tool",
        tool: "orders.query",
        timeout: "30s",
        retry: { max_attempts: 2, backoff: "1s" },
        on_error: "fallback",
        cases: { default: "orders.query" },
      },
      {
        id: "answer",
        title: "答复",
        type: "llm",
        citations: "required",
        images: ["{{input.screenshot}}"],
        terminal: true,
      },
      {
        id: "fallback",
        type: "end",
      },
    ],
    prompts: {
      answer: { step_id: "answer", line: 20, template: "Cite [S1] for {{steps.fetch.output}}" },
      fallback: { step_id: "fallback", line: 24, template: "Done." },
    },
  };

  const { doc, markdown } = createWorkflow({ kind: "parsed", parsed });
  expect(doc.title).toBe("售后全量回环");
  expect(doc.published).toBe(true);
  expect(doc.token_budget?.enabled).toBe(false);
  expect(doc.schedule?.catchUp).toBe(true);
  expect(doc.schedule?.network).toEqual(["office"]);
  expect(doc.steps[1]?.citations).toBe("required");
  expect(doc.steps[1]?.images).toEqual(["{{input.screenshot}}"]);

  const schedApi = scheduleModelToApiSpec(doc.schedule!);
  expect(typeof schedApi === "object" && schedApi !== null && "catch_up" in schedApi).toBe(true);

  const inputRows = inputSchemaToRows(doc.input_schema);
  expect(inputRows.find((r) => r.name === "question")?.required).toBe(true);
  expect(inputRows.find((r) => r.name === "screenshot")?.type).toBe("image");

  expect(markdown).toContain("published: true");
  expect(markdown).toContain("enabled: false");
  expect(markdown).toContain("catch_up: true");
  expect(markdown).toContain("citations: required");
  expect(markdown).toContain("format: image");
  expect(markdown).toContain("max_turns: 12");
});

test("editWorkflow executes atomic batches with rollback, upgrades single-prompt workflows, and guards broken drafts", () => {
  const { doc: singleDoc } = createWorkflow({
    kind: "parsed",
    parsed: {
      name: "single_wf",
      description: "",
      model: "mock-smart",
      max_tool_steps: 4,
      max_workflow_steps: 10,
      is_single_prompt: true,
      steps: [{ id: "main", type: "llm", terminal: true }],
      prompts: { main: { step_id: "main", line: 5, template: "Answer {{input.question}}" } },
    },
  });
  expect(singleDoc.is_single_prompt).toBe(true);

  // Inserting a step into a single-prompt workflow upgrades it automatically
  const upgraded = editWorkflow(singleDoc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Review" },
  });
  expect(upgraded.ok).toBe(true);
  expect(upgraded.doc.is_single_prompt).toBe(false);
  expect(upgraded.doc.steps.length).toBe(2);
  expect(upgraded.markdown).toContain("## main\nAnswer {{input.question}}");

  // Batch atomicity: second failing command rolls back the first command cleanly
  const beforeMd = createWorkflow({ kind: "document", doc: upgraded.doc }).markdown;
  const failedBatch = editWorkflow(upgraded.doc, [
    { kind: "set_identity", title: "ShouldRollback" },
    { kind: "rename_step", oldId: "main", newId: "prev" }, // reserved id -> fails
  ]);
  expect(failedBatch.ok).toBe(false);
  expect(failedBatch.doc.title).toBe(upgraded.doc.title);
  expect(failedBatch.markdown).toBe(beforeMd);

  // Broken YAML draft: scalar set_identity falls back cleanly, while structural edits fail without mutating rawMarkdown
  const brokenYaml = "---\nname: old_name\nmodel: old-model\nsteps:\n  - id: [broken\n---\n";
  const scalarIdentity = editWorkflow(
    { kind: "draft", rawMarkdown: brokenYaml, parsed: null },
    { kind: "set_identity", name: "new_name", title: "New Title", model: "mock-smart" },
  );
  expect(scalarIdentity.ok).toBe(true);
  expect(scalarIdentity.markdown).toContain("name: new_name");
  expect(scalarIdentity.markdown).toContain("model: mock-smart");

  const blockedStructural = editWorkflow(
    { kind: "draft", rawMarkdown: brokenYaml, parsed: null },
    { kind: "insert_step", spec: { kind: "llm" } },
  );
  expect(blockedStructural.ok).toBe(false);
  expect(blockedStructural.markdown).toBe(brokenYaml);

  const blockedQuickFix = editWorkflow(
    { kind: "draft", rawMarkdown: brokenYaml, parsed: null },
    { kind: "apply_quick_fix", fix: { kind: "remove_disallowed_fields", targetStepId: "route" } },
  );
  expect(blockedQuickFix.ok).toBe(false);
  expect(blockedQuickFix.markdown).toBe(brokenYaml);
});

test("editWorkflow supports atomic rename_step, quick fixes, scan_inputs, createSteps anchors, and flow tree mutations", () => {
  expect(generateStepId("llm", [])).toBe("llm_1");
  expect(generateStepId("llm", ["llm_1"])).toBe("llm_2");
  expect(validateStepId("prev", [])).not.toBeNull();
  expect(validateStepId("__end__", [])).not.toBeNull();
  expect(deriveWorkflowSlug("Refund Policy Q&A", [])).toBe("refund_policy_q_a");
  expect(deriveWorkflowSlug("售后退款答疑", [])).toBe("workflow_1");

  const baseDoc: WorkflowDocument = {
    name: "flow_ops",
    description: "",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    schedule: null,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: null,
    output_schema: null,
    is_single_prompt: false,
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
        retry: { max_attempts: 2, backoff: "1s" }, // disallowed on branch
        cases: { retry: "old_step", default: "summarize" },
      },
      {
        id: "summarize",
        type: "tool",
        tool: "orders.query",
        args: {
          body: "{{steps.old_step.output}} / {{context.old_step}} / {{loop.visits.old_step}} / {{input.order_id}}",
        },
        next: "old_step",
      },
      { id: "fallback_end", type: "end" },
    ],
    prompts: {
      old_step: "Check {{steps.old_step.output}} for {{input.question}}",
      fallback_end: "From {{context.old_step.msg}}",
    },
  };

  // Atomic rename_step + remove_disallowed_fields + set_terminal + scan_inputs
  const edited = editWorkflow(baseDoc, [
    { kind: "rename_step", oldId: "old_step", newId: "diagnose_issue" },
    { kind: "apply_quick_fix", fix: { kind: "remove_disallowed_fields", targetStepId: "route" } },
    { kind: "apply_quick_fix", fix: { kind: "set_terminal", targetStepId: "summarize" } },
    { kind: "scan_inputs" },
  ]);
  expect(edited.ok).toBe(true);
  expect(edited.doc.steps[0]?.id).toBe("diagnose_issue");
  expect(edited.doc.steps[0]?.on_error).toBe("diagnose_issue");
  expect(edited.doc.steps[0]?.set_state?.last).toBe("{{steps.diagnose_issue.output}}");
  expect(edited.doc.steps[1]?.cases?.retry).toBe("diagnose_issue");
  expect(edited.doc.steps[1]?.retry).toBeUndefined();
  expect(edited.doc.steps[2]?.terminal).toBe(true);
  expect(edited.doc.steps[2]?.next).toBeUndefined();
  expect(edited.doc.prompts.old_step).toBeUndefined();
  expect(edited.doc.prompts.diagnose_issue).toBe(
    "Check {{steps.diagnose_issue.output}} for {{input.question}}",
  );
  expect(edited.doc.prompts.fallback_end).toBe("From {{context.diagnose_issue.msg}}");
  const scannedProps = (
    edited.doc.input_schema as { properties?: Record<string, unknown> } | null
  )?.properties;
  expect(Boolean(scannedProps?.order_id) && Boolean(scannedProps?.question)).toBe(true);

  // createSteps upstream anchor wiring skips terminal steps
  const anchorSteps = [
    { id: "fetch_source", type: "tool" as const, tool: "capture" },
    { id: "check_need", type: "llm" as const },
    { id: "skip", type: "llm" as const, terminal: true },
  ];
  const createdLlm = createSteps(anchorSteps, { kind: "llm", anchorStepIndex: 0 });
  expect(createdLlm.prompts[createdLlm.selectId]).toContain("{{steps.fetch_source.output}}");
  expect(createdLlm.prompts[createdLlm.selectId]).not.toContain("{{steps.skip.output}}");

  // Flow tree projection + sibling/context moves + duplicate + delete
  const { doc: investigateDoc } = createWorkflow({
    kind: "template",
    name: "tree_probe",
    template: "investigate",
    defaultModel: "mock-smart",
  });
  const tree = buildStructuredFlowTree(investigateDoc.steps);
  const loopNode = tree.items.find((n): n is FlowTreeLoopNode => n.kind === "loop");
  expect(Boolean(loopNode)).toBe(true);
  expect(loopNode?.headerStepId).toBe("gather_info");

  expect(
    canDropStepIntoContext(edited.doc, "route", {
      kind: "spine",
      insertIndex: 0,
      prevSubtreeStepIds: [],
      nextSpineStepId: "diagnose_issue",
    }),
  ).toBe(true);

  const duped = editWorkflow(edited.doc, { kind: "duplicate_step", stepId: "diagnose_issue" });
  expect(duped.ok).toBe(true);
  expect(duped.doc.steps.length).toBe(edited.doc.steps.length + 1);
  if (duped.ok && duped.selectTarget?.kind === "step") {
    const deleted = editWorkflow(duped.doc, {
      kind: "delete_step",
      stepId: duped.selectTarget.stepId,
    });
    expect(deleted.ok).toBe(true);
    expect(deleted.doc.steps.length).toBe(edited.doc.steps.length);
  }
});

test("indexWorkflowDiagnostics consumes structured Wire metadata without regex heuristics and sync handles echoes", () => {
  const parsed: ParsedWorkflow = {
    name: "diag_demo",
    model: "missing-model",
    max_tool_steps: 4,
    max_workflow_steps: 10,
    steps: [
      { id: "route", type: "branch", on: "{{input.x}}", cases: { default: "answer" } },
      { id: "answer", type: "llm", terminal: true },
    ],
  };

  const diags: WorkflowDiagnostic[] = [
    {
      line: 2,
      column: 0,
      end_line: 2,
      end_column: 20,
      severity: "error",
      code: "UNKNOWN_MODEL",
      message: "Default model `missing-model` is not registered",
      target: { kind: "workflow" },
      field: "model",
      fix: { kind: "open_model_settings" },
    },
    {
      line: 5,
      column: 0,
      end_line: 5,
      end_column: 12,
      severity: "error",
      code: "INVALID_INPUT_SCHEMA",
      message: "Bad schema",
      target: { kind: "start" },
      field: "input_schema",
    },
    {
      line: 6,
      column: 0,
      end_line: 6,
      end_column: 14,
      severity: "warning",
      code: "OUTPUT_SCHEMA_UNVERIFIED",
      message: "Unverified output",
      target: { kind: "output" },
      field: "output_schema",
    },
    {
      line: 8,
      column: 0,
      end_line: 8,
      end_column: 20,
      severity: "error",
      code: "STEP_FIELD_NOT_ALLOWED",
      message: "Field `retry` is not allowed",
      target: { kind: "step", step_id: "route" },
      field: "disallowed_fields",
      fix: { kind: "remove_disallowed_fields", step_id: "route" },
    },
    {
      line: 9,
      column: 0,
      end_line: 9,
      end_column: 20,
      severity: "warning",
      code: "MCP_SERVER_UNAVAILABLE",
      message: "MCP offline",
      target: { kind: "step", step_id: "route" },
      field: "disallowed_fields",
      fix: { kind: "reconnect_mcp", server_name: "crm" },
    },
    {
      line: 25,
      column: 0,
      end_line: 25,
      end_column: 12,
      severity: "warning",
      code: "UNUSED_PROMPT_SECTION",
      message: "Orphan section",
      target: { kind: "source" },
    },
    {
      line: 3,
      column: 0,
      end_line: 3,
      end_column: 10,
      severity: "error",
      code: "STALE_DELETED_STEP",
      message: "Removed locally before revalidation completed",
      target: { kind: "step", step_id: "deleted_step_id" },
      field: "tool",
    },
  ];

  const idx = indexWorkflowDiagnostics(diags, parsed);
  expect(idx.errorCount).toBe(4);
  expect(idx.warningCount).toBe(3);
  expect(idx.hasSourceOnly).toBe(true);
  expect(idx.editorMarkers.length).toBe(diags.length);
  expect(idx.fieldsFor({ kind: "workflow" }).model?.quickFixes[0]?.kind).toBe("open_model_settings");
  expect(idx.fieldsFor({ kind: "workflow" }).general?.severity).toBe("error"); // stale step fallback
  expect(idx.fieldsFor({ kind: "start" }).input_schema?.severity).toBe("error");
  expect(idx.fieldsFor({ kind: "output" }).output_schema?.severity).toBe("warning");
  expect(idx.forStep("route").errorCount).toBe(1);
  expect(idx.forStep("route").warningCount).toBe(1);

  const merged = mergeAllFieldDiagnostics(idx.fieldsFor({ kind: "step", stepId: "route" }));
  expect(merged?.severity).toBe("error");
  expect(merged?.quickFixes.map((f) => f.kind)).toEqual([
    "remove_disallowed_fields",
    "reconnect_mcp",
  ]);

  // createWorkflowDraftSync echo suppression & target fallback
  const sync = createWorkflowDraftSync();
  const initialMd = createWorkflow({ kind: "parsed", parsed }).markdown;
  const first = sync.reconcile({
    workflowName: "diag_demo",
    rawMarkdown: initialMd,
    parsed: { ...parsed, raw_markdown: initialMd },
    activeTarget: { kind: "step", stepId: "answer" },
    hasCurrentDoc: false,
  });
  expect(first.kind).toBe("hydrated");
  if (first.kind === "hydrated") {
    const emitted = sync.serializeCommit(first.doc);
    const echo = sync.reconcile({
      workflowName: "diag_demo",
      rawMarkdown: emitted,
      parsed: { ...parsed, raw_markdown: emitted },
      activeTarget: { kind: "step", stepId: "answer" },
      hasCurrentDoc: true,
    });
    expect(echo.kind).toBe("noop");
  }

  const externalRemoved = sync.reconcile({
    workflowName: "diag_demo",
    rawMarkdown: initialMd.replace("id: answer", "id: final_answer"),
    parsed: {
      ...parsed,
      steps: [{ id: "route", type: "branch" }, { id: "final_answer", type: "llm", terminal: true }],
    },
    activeTarget: { kind: "step", stepId: "answer" },
    hasCurrentDoc: true,
  });
  expect(externalRemoved.kind).toBe("hydrated");
  if (externalRemoved.kind === "hydrated") {
    expect(externalRemoved.target).toEqual({ kind: "workflow" });
  }
});

test("rowsToInputSchema losslessly preserves x-secret, array/object/composite schemas, scalar constraints, and root keywords across Scan {{input.*}}", () => {
  const originalSchema: Record<string, unknown> = {
    $schema: "https://json-schema.org/draft/2020-12/schema",
    title: "Ticket Intake",
    description: "Structured payload",
    type: "object",
    additionalProperties: false,
    properties: {
      api_token: {
        type: "string",
        title: "API Token",
        minLength: 8,
        maxLength: 64,
        pattern: "^tok_[a-z0-9]+$",
        format: "password",
        "x-secret": true,
      },
      tags: {
        type: "array",
        title: "Tags",
        description: "Tag list",
        items: { type: "string" },
        minItems: 1,
        default: ["urgent"],
      },
      metadata: {
        type: "object",
        title: "Metadata",
        properties: {
          env: { type: "string" },
          priority: { type: "integer" },
        },
        required: ["env"],
        additionalProperties: false,
      },
      choice: {
        oneOf: [{ type: "string" }, { type: "number" }],
        title: "Choice",
      },
      retries: {
        type: "integer",
        minimum: 1,
        maximum: 10,
      },
      screenshot: {
        type: "string",
        format: "image",
      },
    },
    required: ["api_token", "tags"],
  };

  const hydrated = inputSchemaToRows(originalSchema);
  expect(hydrated.find((r) => r.name === "api_token")?.secret).toBe(true);
  expect(hydrated.find((r) => r.name === "tags")?.preservedType).toBe("array");
  expect(hydrated.find((r) => r.name === "metadata")?.preservedType).toBe("object");
  expect(hydrated.find((r) => r.name === "choice")?.preservedType).toBe("oneOf");

  // Edit title/required/secret on existing fields and preserve non-scalar & root keywords
  const editedRows: InputFieldSchemaRow[] = hydrated.map((r) => {
    if (r.name === "tags") return { ...r, title: "Updated Tags", secret: true };
    if (r.name === "metadata") return { ...r, required: true, description: "Extra context" };
    return r;
  });
  const rebuilt = rowsToInputSchema(editedRows, originalSchema);
  expect(rebuilt?.$schema).toBe("https://json-schema.org/draft/2020-12/schema");
  expect(rebuilt?.title).toBe("Ticket Intake");
  expect(rebuilt?.description).toBe("Structured payload");
  expect(rebuilt?.additionalProperties).toBe(false);
  expect(rebuilt?.required).toEqual(["api_token", "tags", "metadata"]);

  const props = rebuilt?.properties as Record<string, Record<string, unknown>>;
  expect(props.api_token["x-secret"]).toBe(true);
  expect(props.api_token.pattern).toBe("^tok_[a-z0-9]+$");
  expect(props.api_token.minLength).toBe(8);
  expect(props.api_token.maxLength).toBe(64);
  expect(props.api_token.format).toBe("password");

  expect(props.tags.type).toBe("array");
  expect(props.tags.items).toEqual({ type: "string" });
  expect(props.tags.minItems).toBe(1);
  expect(props.tags.default).toEqual(["urgent"]);
  expect(props.tags.title).toBe("Updated Tags");
  expect(props.tags["x-secret"]).toBe(true);

  expect(props.metadata.type).toBe("object");
  expect(props.metadata.properties).toEqual({
    env: { type: "string" },
    priority: { type: "integer" },
  });
  expect(props.metadata.required).toEqual(["env"]);
  expect(props.metadata.additionalProperties).toBe(false);
  expect(props.metadata.description).toBe("Extra context");

  expect(props.choice.oneOf).toEqual([{ type: "string" }, { type: "number" }]);
  expect(props.retries.minimum).toBe(1);
  expect(props.retries.maximum).toBe(10);

  // Manual row with secret omitted preserves x-secret from baseSchema; secret: false explicitly removes it
  const omittedSecret = rowsToInputSchema(
    [
      {
        name: "api_token",
        title: "API Token",
        type: "string",
        description: "",
        defaultValue: "",
        required: true,
        enumValues: [],
      },
    ],
    originalSchema,
  );
  expect(
    (omittedSecret?.properties as Record<string, Record<string, unknown>>).api_token["x-secret"],
  ).toBe(true);

  const unsetSecret = rowsToInputSchema(
    hydrated.map((r) => (r.name === "api_token" ? { ...r, secret: false } : r)),
    originalSchema,
  );
  expect(
    (unsetSecret?.properties as Record<string, Record<string, unknown>>).api_token["x-secret"],
  ).toBeUndefined();

  // Switching non-scalar -> scalar drops array/object keywords; incompatible scalar keywords are dropped
  const switched = rowsToInputSchema(
    hydrated.map((r) => {
      if (r.name === "tags") {
        return { ...r, type: "string", preservedType: undefined, typeExplicitlySet: true };
      }
      if (r.name === "metadata") {
        return { ...r, type: "number", preservedType: undefined };
      }
      if (r.name === "api_token") {
        return { ...r, type: "integer" };
      }
      if (r.name === "screenshot") {
        return { ...r, type: "string" };
      }
      return r;
    }),
    originalSchema,
  );
  const swProps = switched?.properties as Record<string, Record<string, unknown>>;
  expect(swProps.tags).toEqual({ type: "string", title: "Tags", description: "Tag list", default: '["urgent"]' });
  expect(swProps.metadata).toEqual({ type: "number", title: "Metadata" });
  expect(swProps.api_token.pattern).toBeUndefined();
  expect(swProps.api_token.format).toBeUndefined();
  expect(swProps.screenshot.format).toBeUndefined();

  // Scan {{input.*}} via editWorkflow preserves original schema keywords + newly scanned field
  const baseDoc: WorkflowDocument = {
    name: "scan_preserve",
    description: "",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 10,
    schedule: null,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: originalSchema,
    output_schema: null,
    steps: [{ id: "main", type: "llm", terminal: true }],
    prompts: { main: "Use {{input.api_token}}, {{input.tags}}, and {{input.extra_query}}" },
  };
  const scannedRes = editWorkflow(baseDoc, { kind: "scan_inputs" });
  expect(scannedRes.ok).toBe(true);
  expect(scannedRes.doc.input_schema?.additionalProperties).toBe(false);
  expect(scannedRes.doc.input_schema?.$schema).toBe("https://json-schema.org/draft/2020-12/schema");
  const scannedProps = scannedRes.doc.input_schema?.properties as Record<
    string,
    Record<string, unknown>
  >;
  expect(scannedProps.api_token["x-secret"]).toBe(true);
  expect(scannedProps.tags.type).toBe("array");
  expect(scannedProps.tags.items).toEqual({ type: "string" });
  expect(scannedProps.metadata.type).toBe("object");
  expect(scannedProps.extra_query).toEqual({ type: "string" });
});

test("Visual mode serialization preserves errored schedule, conversation, token_budget, and timeout frontmatter blocks", () => {
  const erroredRaw = [
    "---",
    "name: errored_fm",
    "model: mock-smart",
    'timeout: "5s"',
    "conversation:",
    "  max_turns: 0",
    '  ttl: "0s"',
    "schedule:",
    "  enabled: true",
    '  expression: "not-a-cron"',
    "token_budget:",
    "  enabled: true",
    '  window: "1h"',
    "steps:",
    "  - id: step_a",
    "    type: llm",
    "    terminal: true",
    "---",
    "",
    "## step_a",
    "Original prompt",
    "",
  ].join("\n");

  const parsedWithNulls: ParsedWorkflow = {
    name: "errored_fm",
    model: "mock-smart",
    max_tool_steps: 5,
    max_workflow_steps: 50,
    timeout: null,
    schedule: null,
    token_budget: null,
    conversation: null,
    conversation_error: "invalid conversation",
    steps: [{ id: "step_a", type: "llm", terminal: true }],
    prompts: { step_a: { step_id: "step_a", line: 20, template: "Original prompt" } },
    raw_markdown: erroredRaw,
    frontmatter_end_line: 18,
  };

  // Editing step prompt or workflow title via editWorkflow(draft) must keep all 4 errored YAML blocks
  const promptEdited = editWorkflow(
    { kind: "draft", rawMarkdown: erroredRaw, parsed: parsedWithNulls },
    [
      { kind: "set_identity", title: "Edited Title" },
      {
        kind: "patch",
        update: (d) => ({
          ...d,
          prompts: { ...d.prompts, step_a: "Updated prompt body" },
        }),
      },
    ],
  );
  expect(promptEdited.ok).toBe(true);
  expect(promptEdited.markdown).toContain('timeout: "5s"');
  expect(promptEdited.markdown).toContain('conversation:\n  max_turns: 0\n  ttl: "0s"');
  expect(promptEdited.markdown).toContain('schedule:\n  enabled: true\n  expression: "not-a-cron"');
  expect(promptEdited.markdown).toContain('token_budget:\n  enabled: true\n  window: "1h"');
  expect(promptEdited.markdown).toContain("## step_a\nUpdated prompt body");

  // Single-line flow form (`schedule: { enabled: true, expression: "not-a-cron" }`) via draftSync is also preserved
  const singleLineRaw = [
    "---",
    "name: single_line_sched",
    "model: mock-smart",
    'schedule: { enabled: true, expression: "not-a-cron" }',
    "steps:",
    "  - id: check_step",
    "    type: llm",
    "    terminal: true",
    "---",
    "",
    "## check_step",
    "Run check",
    "",
  ].join("\n");
  const sync = createWorkflowDraftSync();
  const hydrated = sync.reconcile({
    workflowName: "single_line_sched",
    rawMarkdown: singleLineRaw,
    parsed: {
      name: "single_line_sched",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      schedule: null,
      steps: [{ id: "check_step", type: "llm", terminal: true }],
      prompts: { check_step: { step_id: "check_step", line: 10, template: "Run check" } },
      raw_markdown: singleLineRaw,
      frontmatter_end_line: 9,
    },
    activeTarget: { kind: "workflow" },
    hasCurrentDoc: false,
  });
  expect(hydrated.kind).toBe("hydrated");
  if (hydrated.kind === "hydrated") {
    const outMd = sync.serializeCommit({
      ...hydrated.doc,
      prompts: { ...hydrated.doc.prompts, check_step: "Edited in Visual" },
    });
    expect(outMd).toContain('schedule: { enabled: true, expression: "not-a-cron" }');
    expect(outMd).toContain("## check_step\nEdited in Visual");
  }

  // Explicitly replacing timeout in Visual Mode clears the preserved errored block and stays cleared if later removed
  const fixedTimeout = editWorkflow(promptEdited.doc!, {
    kind: "patch",
    update: (d) => ({ ...d, timeout: "30s" }),
  });
  expect(fixedTimeout.ok).toBe(true);
  expect(fixedTimeout.markdown).toContain("timeout: 30s");
  expect(fixedTimeout.markdown).not.toContain('timeout: "5s"');

  const clearedTimeout = editWorkflow(fixedTimeout.doc, {
    kind: "patch",
    update: (d) => ({ ...d, timeout: undefined }),
  });
  expect(clearedTimeout.ok).toBe(true);
  expect(clearedTimeout.markdown).not.toContain("timeout:");
});

test("Boolean-rule branch (rules + default) supports step insertion, arm reordering, and canonical serialization", () => {
  const baseDoc: WorkflowDocument = {
    name: "rules_branch_wf",
    description: "",
    model: "mock-smart",
    max_tool_steps: 5,
    max_workflow_steps: 20,
    schedule: null,
    token_budget: null,
    triggers: [],
    allowed_actors: [],
    conversation: null,
    input_schema: null,
    output_schema: null,
    steps: [
      {
        id: "route",
        type: "branch",
        rules: [
          { when: "input.score >= 80", to: "fast_step" },
          { when: "", to: "review_step" },
        ],
        default: "fallback_end",
      },
      { id: "fast_step", type: "llm", terminal: true },
      { id: "review_step", type: "llm", terminal: true },
      { id: "fallback_end", type: "end" },
    ],
    prompts: {
      fast_step: "Fast",
      review_step: "Review",
      fallback_end: "Done",
    },
  };

  // 1. Insert step on empty default arm (`branch_empty_arm`) updates `default`, not dead `cases`
  const insertedDefault = editWorkflow(baseDoc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Log Default" },
    at: {
      kind: "branch_empty_arm",
      branchStepId: "route",
      caseKeys: ["default"],
      targetId: "fallback_end",
      insertIndex: 3,
    },
  });
  expect(insertedDefault.ok).toBe(true);
  const routeAfterDefault = insertedDefault.doc.steps[0];
  expect(routeAfterDefault.cases).toBeUndefined();
  expect(routeAfterDefault.default).toBe("llm_1");
  expect(insertedDefault.doc.steps[3]?.id).toBe("llm_1");
  expect(insertedDefault.doc.steps[3]?.next).toBe("fallback_end");
  expect(insertedDefault.markdown).toContain("default: llm_1");
  expect(insertedDefault.markdown).not.toContain("cases:");

  // 2. Insert step at the head of rule arm (`arm_sequence`, prevStepId: null) updates `rules[idx].to`
  const insertedRuleArm = editWorkflow(insertedDefault.doc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Precheck" },
    at: {
      kind: "arm_sequence",
      armKind: "branch",
      ownerStepId: "route",
      caseKeys: ["input.score >= 80"],
      insertIndex: 1,
      prevStepId: null,
      nextStepId: "fast_step",
      joinTargetId: null,
    },
  });
  expect(insertedRuleArm.ok).toBe(true);
  expect(insertedRuleArm.doc.steps[0]?.rules?.[0]?.to).toBe("llm_2");
  expect(insertedRuleArm.doc.steps[0]?.cases).toBeUndefined();
  expect(insertedRuleArm.doc.steps[1]?.id).toBe("llm_2");
  expect(insertedRuleArm.doc.steps[1]?.next).toBe("fast_step");

  // 3. Reordering steps inside the rule arm (`moveStepInContext`) rewires `rules[0].to` to the new first step
  const movedDown = editWorkflow(insertedRuleArm.doc, {
    kind: "move_step",
    stepId: "llm_2",
    to: { kind: "sibling", delta: 1 },
  });
  expect(movedDown.ok).toBe(true);
  expect(movedDown.doc.steps[0]?.rules?.[0]?.to).toBe("fast_step");
  expect(movedDown.doc.steps[1]?.id).toBe("fast_step");
  expect(movedDown.doc.steps[1]?.next).toBe("llm_2");
  expect(movedDown.doc.steps[2]?.id).toBe("llm_2");
  expect(movedDown.doc.steps[2]?.terminal).toBe(true);

  // 4. Unnamed rule arm (`rule_2`) also updates `rules[1].to`
  const insertedUnnamedRule = editWorkflow(movedDown.doc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Prep Review" },
    at: {
      kind: "arm_sequence",
      armKind: "branch",
      ownerStepId: "route",
      caseKeys: ["rule_2"],
      insertIndex: 3,
      prevStepId: null,
      nextStepId: "review_step",
      joinTargetId: null,
    },
  });
  expect(insertedUnnamedRule.ok).toBe(true);
  expect(insertedUnnamedRule.doc.steps[0]?.rules?.[1]?.to).toBe("llm_3");

  // 5. Shared "__end__" arms: inserting on ["default"] only updates `default`, not rules also pointing to "__end__"
  const sharedEndDoc: WorkflowDocument = {
    ...baseDoc,
    name: "shared_end_rules_wf",
    steps: [
      {
        id: "route",
        type: "branch",
        rules: [
          { when: "input.fast == true", to: "__end__" },
          { when: "input.skip == true", to: "__end__" },
        ],
        default: "__end__",
      },
    ],
    prompts: {},
  };

  const insertedSharedDefault = editWorkflow(sharedEndDoc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Default Handler" },
    at: {
      kind: "branch_empty_arm",
      branchStepId: "route",
      caseKeys: ["default"],
      targetId: "__end__",
      insertIndex: 1,
    },
  });
  expect(insertedSharedDefault.ok).toBe(true);
  expect(insertedSharedDefault.doc.steps[0]?.default).toBe("llm_1");
  expect(insertedSharedDefault.doc.steps[0]?.rules?.[0]?.to).toBe("__end__");
  expect(insertedSharedDefault.doc.steps[0]?.rules?.[1]?.to).toBe("__end__");
  expect(insertedSharedDefault.doc.steps[1]?.id).toBe("llm_1");
  expect(insertedSharedDefault.doc.steps[1]?.terminal).toBe(true);

  const insertedSingleRule = editWorkflow(insertedSharedDefault.doc, {
    kind: "insert_step",
    spec: { kind: "llm", title: "Fast Handler" },
    at: {
      kind: "branch_empty_arm",
      branchStepId: "route",
      caseKeys: ["input.fast == true"],
      targetId: "__end__",
      insertIndex: 1,
    },
  });
  expect(insertedSingleRule.ok).toBe(true);
  expect(insertedSingleRule.doc.steps[0]?.rules?.[0]?.to).toBe("llm_2");
  expect(insertedSingleRule.doc.steps[0]?.rules?.[1]?.to).toBe("__end__");
  expect(insertedSingleRule.doc.steps[0]?.default).toBe("llm_1");
});

test("mergeFieldDiagnosticSummaries combines multiple field diagnostics and keeps error severity over warning", () => {
  expect(mergeFieldDiagnosticSummaries(undefined, null)).toBeNull();

  const warnSummary: FieldDiagnosticSummary = {
    severity: "warning",
    messages: ["Missing default case", "Shared message"],
    quickFixes: [{ kind: "open_model_settings", label: "Open model settings" }],
  };
  const errSummary: FieldDiagnosticSummary = {
    severity: "error",
    messages: ["Target step missing", "Shared message"],
    quickFixes: [
      { kind: "open_model_settings", label: "Open model settings" },
      { kind: "set_terminal", label: "Set terminal", targetStepId: "s1" },
    ],
  };

  const merged = mergeFieldDiagnosticSummaries(warnSummary, null, errSummary, undefined);
  expect(merged).not.toBeNull();
  expect(merged?.severity).toBe("error");
  expect(merged?.messages).toEqual([
    "Target step missing",
    "Shared message",
    "Missing default case",
  ]);
  expect(merged?.quickFixes.map((f) => f.kind)).toEqual([
    "open_model_settings",
    "set_terminal",
  ]);

  const warnOnly = mergeFieldDiagnosticSummaries(warnSummary);
  expect(warnOnly?.severity).toBe("warning");
});
