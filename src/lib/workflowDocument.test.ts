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
  rowsToInputSchema,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  validateStepId,
  type FlowTreeLoopNode,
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
