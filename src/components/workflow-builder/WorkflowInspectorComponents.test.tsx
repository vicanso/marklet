import { expect, test } from "nsh/test";
import { InMemoryDaemonAdapter, openWithDaemon } from "../../store/testing/inMemoryDaemonAdapter";
import type { WorkflowDetail } from "../../store/types";

function makeBaseDaemon() {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "wf_inspector_tests:";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
    default_editor_mode: "visual",
  };
  daemon.preferencesExists = true;
  daemon.seedTools("starter", {
    tools: [
      {
        name: "builtin.now",
        source: "builtin",
        description: "Current timestamp",
        require_approval: false,
        side_effect: false,
        timeout_ms: 5000,
        max_output_chars: 4000,
        parameters: { type: "object", properties: {} },
      },
    ],
    mcp_servers: [],
    raw_yaml: "tools: []\n",
  });
  return daemon;
}

test("WorkflowInputSchemaCard exposes x-secret toggle, preserves array/object + additionalProperties across Scan {{input.*}}, and keeps errored schedule block", async () => {
  const daemon = makeBaseDaemon();
  const rawMd = [
    "---",
    "name: schema_lossless_ui",
    "model: mock-smart",
    'schedule: { enabled: true, expression: "not-a-cron" }',
    "input_schema:",
    "  type: object",
    "  additionalProperties: false",
    "  required:",
    "    - api_token",
    "  properties:",
    "    api_token:",
    "      type: string",
    "      x-secret: true",
    "      pattern: ^tok_",
    "    tags:",
    "      type: array",
    "      items:",
    "        type: string",
    "steps:",
    "  - id: main",
    "    type: llm",
    "    terminal: true",
    "---",
    "",
    "## main",
    "Use {{input.api_token}} {{input.tags}} {{input.scanned_note}}",
    "",
  ].join("\n");

  const wf: WorkflowDetail = {
    name: "schema_lossless_ui",
    file_name: "schema_lossless_ui.md",
    raw_markdown: rawMd,
    inputs: [],
    diagnostics: [],
    parsed: {
      name: "schema_lossless_ui",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      schedule: null,
      input_schema: {
        type: "object",
        additionalProperties: false,
        required: ["api_token"],
        properties: {
          api_token: { type: "string", "x-secret": true, pattern: "^tok_" },
          tags: { type: "array", items: { type: "string" } },
        },
      },
      steps: [{ id: "main", type: "llm", terminal: true }],
      prompts: {
        main: {
          step_id: "main",
          line: 24,
          template: "Use {{input.api_token}} {{input.tags}} {{input.scanned_note}}",
        },
      },
      raw_markdown: rawMd,
      frontmatter_end_line: 22,
    },
  };
  daemon.seedWorkflow("starter", wf);
  daemon.onRoute("workflows.validate", (req) => ({
    workflow: {
      ...wf,
      raw_markdown: req.content,
      parsed: wf.parsed ? { ...wf.parsed, raw_markdown: req.content } : null,
    },
  }));

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-workflows", { timeout: 10_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-schema_lossless_ui", { timeout: 10_000 });
    await app.press("id:workflow-item-schema_lossless_ui");

    await app.waitFor("id:wf-node-start", { timeout: 10_000 });
    await app.press("id:wf-node-start");
    await app.waitFor("id:wf-input-secret-0", { timeout: 10_000 });
    await app.waitFor("id:wf-input-secret-1", { timeout: 10_000 });

    // Toggle secret on the `tags` array row and then run Scan {{input.*}}
    await app.press("id:wf-input-secret-1");
    await app.waitFor("id:wf-scan-inputs-btn", { timeout: 10_000 });
    await app.press("id:wf-scan-inputs-btn");
    await app.waitFor("id:wf-input-name-2", { timeout: 10_000 });

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => daemon.calls.some((c) => c.route === "workflows.save"),
      { timeout: 10_000 },
    );
    const savedCall = daemon.calls.find((c) => c.route === "workflows.save");
    const savedContent = (savedCall?.req as { content: string }).content;

    expect(savedContent).toContain('schedule: { enabled: true, expression: "not-a-cron" }');
    expect(savedContent).toContain("additionalProperties: false");
    expect(savedContent).toContain("pattern: ^tok_");
    expect(savedContent).toContain("x-secret: true");
    expect(savedContent).toContain("type: array");
    expect(savedContent).toContain("scanned_note:");
  } finally {
    app.dispose();
  }
});

test("ControlStepsSection edits boolean rules + default and converts cleanly to on/cases", async () => {
  const daemon = makeBaseDaemon();
  const rawMd = [
    "---",
    "name: rules_ui_wf",
    "model: mock-smart",
    "steps:",
    "  - id: route",
    "    type: branch",
    "    rules:",
    '      - when: "input.score >= 80"',
    "        to: fast",
    "    default: fallback",
    "  - id: fast",
    "    type: llm",
    "    terminal: true",
    "  - id: fallback",
    "    type: end",
    "---",
    "",
    "## fast",
    "Fast reply",
    "",
  ].join("\n");

  const wf: WorkflowDetail = {
    name: "rules_ui_wf",
    file_name: "rules_ui_wf.md",
    raw_markdown: rawMd,
    inputs: [],
    diagnostics: [
      {
        line: 8,
        column: 0,
        end_line: 8,
        end_column: 20,
        severity: "warning",
        code: "MISSING_CASE_DEFAULT",
        message: "Rule warning on cases",
        target: { kind: "step", step_id: "route" },
        field: "cases",
      },
      {
        line: 9,
        column: 0,
        end_line: 9,
        end_column: 20,
        severity: "error",
        code: "UNKNOWN_BRANCH_TARGET",
        message: "Target error on then",
        target: { kind: "step", step_id: "route" },
        field: "then",
      },
    ],
    parsed: {
      name: "rules_ui_wf",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [
        {
          id: "route",
          type: "branch",
          rules: [{ when: "input.score >= 80", to: "fast" }],
          default: "fallback",
        },
        { id: "fast", type: "llm", terminal: true },
        { id: "fallback", type: "end" },
      ],
      prompts: { fast: { step_id: "fast", line: 18, template: "Fast reply" } },
      raw_markdown: rawMd,
      frontmatter_end_line: 15,
    },
  };
  daemon.seedWorkflow("starter", wf);
  daemon.onRoute("workflows.validate", (req) => ({
    workflow: {
      ...wf,
      raw_markdown: req.content,
      parsed: wf.parsed ? { ...wf.parsed, raw_markdown: req.content } : null,
    },
  }));

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-workflows", { timeout: 10_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-rules_ui_wf", { timeout: 10_000 });
    await app.press("id:workflow-item-rules_ui_wf");

    await app.waitFor("id:wf-step-node-route", { timeout: 10_000 });
    await app.press("id:wf-step-node-route");

    await app.waitFor("id:wf-branch-rule-when-0", { timeout: 10_000 });
    await app.waitFor("id:wf-branch-default-select", { timeout: 10_000 });
    expect(app.value("id:wf-branch-rule-when-0")).toBe("input.score >= 80");

    // Multi-field merged callout shows BOTH `cases` warning and `then` error
    await app.waitFor("id:wf-diag-step-branch-cases", { timeout: 10_000 });
    expect(app.texts()).toContain("Rule warning on cases");
    expect(app.texts()).toContain("Target error on then");

    // Edit rule expression and add a second rule
    await app.clear("id:wf-branch-rule-when-0");
    await app.type("id:wf-branch-rule-when-0", "input.score >= 90");
    await app.press("id:wf-branch-add-rule-btn");
    await app.waitFor("id:wf-branch-rule-when-1", { timeout: 10_000 });

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => daemon.calls.some((c) => c.route === "workflows.save"),
      { timeout: 10_000 },
    );
    const rulesSave = daemon.calls.filter((c) => c.route === "workflows.save").pop();
    const rulesContent = (rulesSave?.req as { content: string }).content;
    expect(rulesContent).toContain('when: "input.score >= 90"');
    expect(rulesContent).toContain("default: fallback");
    expect(rulesContent).not.toContain("cases:");

    // Convert to Case Map
    await app.press("id:wf-branch-convert-casemap-btn");
    await app.waitFor("id:wf-branch-on-input", { timeout: 10_000 });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => daemon.calls.filter((c) => c.route === "workflows.save").length >= 2,
      { timeout: 10_000 },
    );
    const casesSave = daemon.calls.filter((c) => c.route === "workflows.save").pop();
    const casesContent = (casesSave?.req as { content: string }).content;
    expect(casesContent).toContain("cases:");
    expect(casesContent).not.toContain("rules:");
  } finally {
    app.dispose();
  }
});

test("CaseMapDispatchSection clears static tool/workflow and inspector callouts merge multi-field diagnostics", async () => {
  const daemon = makeBaseDaemon();
  const rawMd = [
    "---",
    "name: casemap_and_merge_wf",
    "model: mock-smart",
    "steps:",
    "  - id: dispatch_tool",
    "    type: tool",
    "    tool: old_static_tool",
    '    on: "{{input.channel}}"',
    "    cases:",
    "      a: builtin.now",
    "  - id: dispatch_wf",
    "    type: workflow",
    "    workflow: old_static_wf",
    '    on: "{{input.kind}}"',
    "    cases:",
    "      a: child_a",
    "  - id: mod_step",
    "    type: llm",
    "    max_visits: 2",
    "    on_limit: missing_limit",
    "    on_error: missing_err",
    "    retry: 1",
    "    next: missing_next",
    "---",
    "",
    "## mod_step",
    "Hi",
    "",
  ].join("\n");

  const wf: WorkflowDetail = {
    name: "casemap_and_merge_wf",
    file_name: "casemap_and_merge_wf.md",
    raw_markdown: rawMd,
    inputs: [],
    diagnostics: [
      {
        line: 3,
        column: 0,
        end_line: 3,
        end_column: 10,
        severity: "error",
        code: "EMPTY_STEPS",
        message: "Steps field diagnostic",
        target: { kind: "workflow" },
        field: "steps",
      },
      {
        line: 2,
        column: 0,
        end_line: 2,
        end_column: 10,
        severity: "warning",
        code: "GENERAL_WARN",
        message: "General field diagnostic",
        target: { kind: "workflow" },
        field: "general",
      },
      {
        line: 7,
        column: 0,
        end_line: 7,
        end_column: 15,
        severity: "error",
        code: "AMBIGUOUS_TOOL_TARGET",
        message: "Ambiguous tool target diagnostic",
        target: { kind: "step", step_id: "dispatch_tool" },
        field: "tool",
      },
      {
        line: 9,
        column: 0,
        end_line: 9,
        end_column: 15,
        severity: "warning",
        code: "MISSING_CASE_DEFAULT",
        message: "Tool cases missing default",
        target: { kind: "step", step_id: "dispatch_tool" },
        field: "cases",
      },
      {
        line: 13,
        column: 0,
        end_line: 13,
        end_column: 15,
        severity: "error",
        code: "AMBIGUOUS_WORKFLOW_TARGET",
        message: "Ambiguous workflow target diagnostic",
        target: { kind: "step", step_id: "dispatch_wf" },
        field: "workflow",
      },
      {
        line: 15,
        column: 0,
        end_line: 15,
        end_column: 15,
        severity: "warning",
        code: "MISSING_CASE_DEFAULT",
        message: "Workflow cases missing default",
        target: { kind: "step", step_id: "dispatch_wf" },
        field: "cases",
      },
      {
        line: 21,
        column: 0,
        end_line: 21,
        end_column: 15,
        severity: "error",
        code: "UNKNOWN_ON_ERROR_TARGET",
        message: "On error missing target",
        target: { kind: "step", step_id: "mod_step" },
        field: "on_error",
      },
      {
        line: 22,
        column: 0,
        end_line: 22,
        end_column: 15,
        severity: "warning",
        code: "RETRY_REQUESTS_APPROVAL_AGAIN",
        message: "Retry approval warning",
        target: { kind: "step", step_id: "mod_step" },
        field: "retry",
      },
      {
        line: 23,
        column: 0,
        end_line: 23,
        end_column: 15,
        severity: "error",
        code: "UNKNOWN_NEXT_STEP",
        message: "Next target missing",
        target: { kind: "step", step_id: "mod_step" },
        field: "next",
      },
      {
        line: 23,
        column: 0,
        end_line: 23,
        end_column: 15,
        severity: "warning",
        code: "TERMINAL_HINT",
        message: "Terminal field hint",
        target: { kind: "step", step_id: "mod_step" },
        field: "terminal",
      },
      {
        line: 19,
        column: 0,
        end_line: 19,
        end_column: 15,
        severity: "warning",
        code: "MAX_VISITS_WARN",
        message: "Max visits warning",
        target: { kind: "step", step_id: "mod_step" },
        field: "max_visits",
      },
      {
        line: 20,
        column: 0,
        end_line: 20,
        end_column: 15,
        severity: "error",
        code: "UNKNOWN_ON_LIMIT_TARGET",
        message: "On limit target missing",
        target: { kind: "step", step_id: "mod_step" },
        field: "on_limit",
      },
    ],
    parsed: {
      name: "casemap_and_merge_wf",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [
        {
          id: "dispatch_tool",
          type: "tool",
          tool: "old_static_tool",
          on: "{{input.channel}}",
          cases: { a: "builtin.now" },
        },
        {
          id: "dispatch_wf",
          type: "workflow",
          workflow: "old_static_wf",
          on: "{{input.kind}}",
          cases: { a: "child_a" },
        },
        {
          id: "mod_step",
          type: "llm",
          max_visits: 2,
          on_limit: "missing_limit",
          on_error: "missing_err",
          retry: 1,
          next: "missing_next",
        },
      ],
      prompts: { mod_step: { step_id: "mod_step", line: 26, template: "Hi" } },
      raw_markdown: rawMd,
      frontmatter_end_line: 24,
    },
  };
  daemon.seedWorkflow("starter", wf);
  daemon.onRoute("workflows.validate", (req) => ({
    workflow: {
      ...wf,
      raw_markdown: req.content,
      parsed: wf.parsed ? { ...wf.parsed, raw_markdown: req.content } : null,
    },
  }));

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-workflows", { timeout: 10_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-casemap_and_merge_wf", { timeout: 10_000 });
    await app.press("id:workflow-item-casemap_and_merge_wf");

    // 1. WorkflowSettingsCard merges `steps` + `general`
    await app.waitFor("id:wf-diag-workflow-general", { timeout: 10_000 });
    expect(app.texts()).toContain("Steps field diagnostic");
    expect(app.texts()).toContain("General field diagnostic");

    // 2. Tool Case Map merges `cases` + `tool` and clears static `tool` on edit
    await app.waitFor("id:wf-step-node-dispatch_tool", { timeout: 10_000 });
    await app.press("id:wf-step-node-dispatch_tool");
    await app.waitFor("id:wf-diag-step-casemap-cases", { timeout: 10_000 });
    expect(app.texts()).toContain("Tool cases missing default");
    expect(app.texts()).toContain("Ambiguous tool target diagnostic");
    await app.waitFor("id:wf-tool-case-on-input", { timeout: 10_000 });
    await app.clear("id:wf-tool-case-on-input");
    await app.type("id:wf-tool-case-on-input", "{{input.next_channel}}");

    // 3. Workflow Case Map merges `cases` + `workflow` and clears static `workflow` on edit
    await app.press("id:wf-step-node-dispatch_wf");
    await app.waitFor("id:wf-diag-step-casemap-cases", { timeout: 10_000 });
    expect(app.texts()).toContain("Workflow cases missing default");
    expect(app.texts()).toContain("Ambiguous workflow target diagnostic");
    await app.waitFor("id:wf-workflow-case-on-input", { timeout: 10_000 });
    await app.clear("id:wf-workflow-case-on-input");
    await app.type("id:wf-workflow-case-on-input", "{{input.next_kind}}");

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => daemon.calls.some((c) => c.route === "workflows.save"),
      { timeout: 10_000 },
    );
    const saved = daemon.calls.filter((c) => c.route === "workflows.save").pop();
    const content = (saved?.req as { content: string }).content;
    expect(content).not.toContain("tool: old_static_tool");
    expect(content).not.toContain("workflow: old_static_wf");
    expect(content).toContain('on: "{{input.next_channel}}"');
    expect(content).toContain('on: "{{input.next_kind}}"');

    // 4. StepModifiersSection merges (on_error, retry), (next, terminal), (max_visits, on_limit)
    await app.press("id:wf-step-node-mod_step");
    await app.waitFor("id:wf-diag-step-on-error", { timeout: 10_000 });
    expect(app.texts()).toContain("On error missing target");
    expect(app.texts()).toContain("Retry approval warning");
    expect(app.texts()).toContain("Next target missing");
    expect(app.texts()).toContain("Terminal field hint");
    expect(app.texts()).toContain("Max visits warning");
    expect(app.texts()).toContain("On limit target missing");
  } finally {
    app.dispose();
  }
});
