import { expect, open, test } from "nsh/test";
import {
  extractCitationIds,
  resolveRunOutputCitations,
  resolveStepCitations,
} from "./src/components/CitationChips";
import { computeEffectiveRunMetrics } from "./src/components/RunExecutionView";
import { buildGapDocDefaults } from "./src/pages/overview/OverviewKnowledgeGapWriteModal";
import {
  buildEvalCaseRows,
  evalAssertionLabel,
  evalDiffBadgeSpec,
} from "./src/pages/workflows/WorkflowEvalsPanel";
import { workflowUsesAdhocSqlQuery } from "./src/components/workflow-builder/WorkflowAllowedActorsField";
import { isSqlToolTrace, parseSqlRejectedError } from "./src/components/SqlExecutionCard";
import {
  cloneSqlAdhocConfig,
  countConnectionAdvancedConfig,
  mergeIntrospectedAndAdhocTables,
  validateConnectionDraft,
} from "./src/components/tool-editor/connectionHelpers";
import {
  rowsFromSchema,
  rowsToSchema,
  schemaRequiresJsonMode,
} from "./src/components/ToolEditorDialog";
import {
  computeArgsForToolSwitch,
  isToolAllowedByWhitelist,
  parseToolArgInput,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
} from "./src/components/WorkflowVisualBuilder";
import {
  applyBranchThen,
  buildBranchOnChips,
  buildVariableChips,
  countStepAdvancedConfig,
  countWorkflowAdvancedConfig,
  inferClientToolParameters,
  resolveBranchCaseTail,
  resolveWorkflowDiagnostics,
} from "./src/components/workflow-builder/helpers";
import {
  cleanSingleLinePreview,
  formatCompactTokens,
  formatIntComma,
  formatTokenUsageParts,
  isTerminalRunStatus,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "./src/lib/statusFormat";
import { formatLocalClock } from "./src/lib/time";
import { buildWorkflowTemplate, createDefaultStep } from "./src/lib/workflowTemplates";
import { resolveTsCompletions } from "./src/ui/tsCompletions";
import {
  convertToMultiStep,
  isChatModel,
  parsedToEditableDoc,
  serializeWorkflowMarkdown,
} from "./src/lib/workflowSerializer";
import type {
  EvalRunSummary,
  EvalSuiteSummary,
  ModelConfig,
  ParsedWorkflow,
  RunDetail,
  StepExecutionRecord,
  ToolCallTrace,
  UnifiedToolInfo,
} from "./src/store/types";

test(
  "boots starter workspace and navigates across studio sections",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-sessions", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Starter Workspace")),
      { timeout: 10_000 },
    );

    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("after_sale_qa"))).toBe(true);
    expect(app.texts().some((t) => t.includes("ops_diagnose"))).toBe(true);

    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-connections", { timeout: 10_000 });
    expect(app.shows("id:tools-tab-tools")).toBe(true);
    expect(app.shows("id:tools-tab-mcp")).toBe(true);
    expect(app.shows("id:tools-tab-network")).toBe(true);

    await app.press("id:tools-tab-tools");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("query_order_db")),
      { timeout: 10_000 },
    );

    await app.press("id:tools-tab-mcp");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm")),
      { timeout: 10_000 },
    );

    await app.press("id:nav-settings");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });

    await app.press("id:settings-tab-workspaces");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Starter Workspace")),
      { timeout: 10_000 },
    );

    await app.press("id:settings-tab-models");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("mock-smart")),
      { timeout: 10_000 },
    );

    expect(app.shows("id:settings-tab-gallery")).toBe(false);
    await app.press("id:settings-tab-general");
    await app.waitFor("id:pref-dev-gallery-switch", { timeout: 10_000 });
    await app.press("id:pref-dev-gallery-switch");
    await app.waitFor("id:settings-tab-gallery", { timeout: 10_000 });
    await app.press("id:settings-tab-gallery");
    await app.waitFor("id:ui-gallery-root", { timeout: 10_000 });

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
  },
  30_000,
);

test(
  "onboarding 1-click starter demo runs after_sale_qa and places Final Output above Steps",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:onboarding-banner", { timeout: 15_000 });
    await app.press("id:onboarding-demo-btn");

    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm.issue_refund")),
      { timeout: 10_000 },
    );

    await app.press("id:approve-btn");
    await app.waitFor("id:run-final-output-section", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("售后退款已受理")),
      { timeout: 20_000 },
    );

    const outputBox = app.layout("id:run-final-output-section");
    const firstStepBox = app.layout("id:step-row-fetch_data");
    expect(outputBox).not.toBeNull();
    expect(firstStepBox).not.toBeNull();
    expect(outputBox!.y).toBeLessThan(firstStepBox!.y);
  },
  45_000,
);

test(
  "runs after_sale_qa, pauses for refund approval, and completes on approve",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:sidebar-new-run-btn", { timeout: 15_000 });
    await app.press("id:sidebar-new-run-btn");

    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("订单号")),
      { timeout: 10_000 },
    );

    await app.press("id:modal-start-run-btn");

    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm.issue_refund")),
      { timeout: 10_000 },
    );

    await app.press("id:approve-btn");

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("售后退款已受理")),
      { timeout: 20_000 },
    );
  },
  45_000,
);

test(
  "runs ops_diagnose in studio, rejects restart_service, and renders graceful denial",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");

    await app.waitFor("id:workflow-item-ops_diagnose", { timeout: 10_000 });
    await app.press("id:workflow-item-ops_diagnose");

    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("workflows/ops_diagnose.md")) &&
        app.texts().some((t) => t.includes("服务名称")),
      { timeout: 10_000 },
    );

    await app.press("id:studio-run-workflow-btn");

    await app.waitFor("id:reject-btn", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm.restart_service")),
      { timeout: 10_000 },
    );

    await app.press("id:reject-btn");

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("操作未获批准")),
      { timeout: 20_000 },
    );
  },
  45_000,
);

test(
  "switches language between Simplified Chinese and English and toggles appearance",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });

    await app.press("id:lang-zh");
    await app.waitFor("id:choice-check-lang-zh", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t.includes("外观")) &&
          list.some((t) => t.includes("语言")) &&
          list.some((t) => t.includes("工作流")) &&
          list.some((t) => t.includes("运行记录"))
        );
      },
      { timeout: 10_000 },
    );

    await app.press("id:theme-light");
    await app.waitFor("id:choice-check-theme-light", { timeout: 10_000 });

    await app.press("id:theme-dark");
    await app.waitFor("id:choice-check-theme-dark", { timeout: 10_000 });

    await app.press("id:lang-en");
    await app.waitFor("id:choice-check-lang-en", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t.includes("Appearance")) &&
          list.some((t) => t.includes("Language")) &&
          list.some((t) => t.includes("Workflows")) &&
          list.some((t) => t.includes("Runs"))
        );
      },
      { timeout: 10_000 },
    );

    await app.press("id:sidebar-theme-btn");
    await app.waitFor("id:choice-check-theme-light", { timeout: 10_000 });

    await app.press("id:theme-system");
    await app.waitFor("id:choice-check-theme-system", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Follow System"))).toBe(true);
  },
  30_000,
);

test(
  "creates and edits a bash tool via the Tools & Connections visual dialog",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });

    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-quick-cmd-input", { timeout: 10_000 });

    await app.type(
      "id:tool-quick-cmd-input",
      'fetch-logs "Support Team" --all --json --limit 5',
    );
    await app.press("id:tool-parse-cmd-btn");

    await app.waitUntil(
      () =>
        app.value("id:tool-name-input") === "fetch_logs" &&
        app.value("id:tool-command-input") === "fetch-logs",
      { timeout: 10_000 },
    );

    await app.type("id:tool-display-name-input", "服务日志查询");
    await app.type("id:tool-desc-input", "Fetch recent service logs");
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });

    await app.waitFor("id:tool-row-fetch_logs", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("服务日志查询"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Fetch recent service logs"))).toBe(true);

    await app.press("id:edit-tool-fetch_logs");
    await app.waitFor("id:tool-command-input", { timeout: 10_000 });
    expect(app.value("id:tool-command-input")).toBe("fetch-logs");

    await app.clear("id:tool-desc-input");
    await app.type("id:tool-desc-input", "Fetch latest filtered logs");
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Fetch latest filtered logs")),
      { timeout: 10_000 },
    );

    await app.press("id:tool-row-fetch_logs");
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });
  },
  45_000,
);

test(
  "creates a decision-loop workflow from template and renders loop topology",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });

    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", "qa_loop_demo");
    await app.press("id:wf-template-decision_loop");
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:create-workflow-submit-btn"), { timeout: 10_000 });

    await app.waitFor("id:wf-insert-snippet-btn", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t.includes("workflows/qa_loop_demo.md")) &&
          list.some((t) => t.includes("classify_intent")) &&
          list.some((t) => t.includes("evaluate")) &&
          list.some((t) => t.includes("route_satisfied")) &&
          list.some((t) => t === "valid" || t === "通过")
        );
      },
      { timeout: 10_000 },
    );
  },
  35_000,
);

test(
  "adds an OpenAI-compatible model visually with inline secret and persists to models.yaml",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitFor("id:add-model-btn", { timeout: 10_000 });

    await app.press("id:add-model-btn");
    await app.waitFor("id:model-editor-dialog", { timeout: 10_000 });
    await app.press("id:model-preset-openrouter");
    await app.type("id:model-secret-value-input", "sk-test-openrouter-123");
    await app.press("id:model-save-btn");
    await app.waitUntil(() => !app.shows("id:model-editor-dialog"), { timeout: 10_000 });

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("openrouter-gpt-4o-mini")),
      { timeout: 10_000 },
    );

    await app.press("id:settings-tab-secrets");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("OPENROUTER_API_KEY")) &&
        !app.texts().some((t) => t.includes("sk-test-openrouter-123")),
      { timeout: 10_000 },
    );
  },
  35_000,
);

test(
  "edits workflow visually, inserts valid branch snippet, toggles Test Runner, and saves custom template",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    await app.waitFor("id:wf-add-step-llm", { timeout: 10_000 });
    expect(app.shows("id:wf-step-inspector")).toBe(false);
    await app.press("id:wf-add-step-llm");

    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t === "unsaved" || t === "未保存") &&
          list.some((t) => t === "valid" || t === "通过")
        );
      },
      { timeout: 10_000 },
    );

    await app.press("id:wf-insert-snippet-btn");
    await app.waitFor("text:Insert branch step", { timeout: 5_000 });
    await app.press("text:Insert branch step");
    await app.wait(400);

    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-diagnostics-banner"),
      { timeout: 10_000 },
    );

    expect(app.shows("id:wf-test-runner-pane")).toBe(true);
    await app.press("id:wf-toggle-runner-btn");
    await app.waitUntil(() => !app.shows("id:wf-test-runner-pane"), { timeout: 5_000 });
    await app.press("id:wf-toggle-runner-btn");
    await app.waitFor("id:wf-test-runner-pane", { timeout: 5_000 });

    await app.press("id:wf-editor-save-template-btn");
    await app.waitFor("id:save-template-dialog", { timeout: 10_000 });
    await app.type("id:template-name-input", "Support Custom Tpl");
    await app.press("id:save-template-submit-btn");
    await app.waitUntil(() => !app.shows("id:save-template-dialog"), { timeout: 10_000 });

    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-workflow-dialog", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Support Custom Tpl")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "customizes density and sidebar sections and launches pinned Quick-Run Preset from sidebar",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-customize", { timeout: 10_000 });
    await app.press("id:settings-tab-customize");

    await app.waitFor("id:pref-density-compact", { timeout: 10_000 });
    await app.press("id:pref-density-compact");

    // Idle sidebar hides empty running/approval subsections in favor of sidebar-live-status
    expect(app.shows("id:sidebar-live-status")).toBe(true);
    expect(app.shows("id:side-running")).toBe(false);

    // Toggling a visible sidebar section hides and restores it live
    expect(app.shows("id:side-quick-runs")).toBe(true);
    await app.press("id:pref-sidebar-quickRuns");
    await app.waitUntil(() => !app.shows("id:side-quick-runs"), { timeout: 5_000 });
    await app.press("id:pref-sidebar-quickRuns");
    await app.waitFor("id:side-quick-runs", { timeout: 5_000 });

    await app.press("id:settings-add-preset-btn");
    await app.waitFor("id:quick-run-preset-dialog", { timeout: 10_000 });
    await app.type("id:preset-title-input", "Refund Fast Check");
    await app.press("id:preset-save-btn");
    await app.waitUntil(() => !app.shows("id:quick-run-preset-dialog"), { timeout: 10_000 });

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Refund Fast Check")),
      { timeout: 10_000 },
    );
    await app.press("text:Refund Fast Check");

    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm.issue_refund")),
      { timeout: 10_000 },
    );

    await app.waitFor("id:cancel-run-btn", { timeout: 10_000 });
    await app.press("id:cancel-run-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Cancelled" || t === "已取消"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "overview dashboard shows live run, jumps via sidebar status strip, cancels run, and updates token stats",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:overview-page", { timeout: 15_000 });
    await app.waitFor("id:overview-kpi-strip", { timeout: 10_000 });
    await app.waitFor("id:sidebar-live-status", { timeout: 10_000 });

    await app.waitFor("id:sidebar-new-run-btn", { timeout: 10_000 });
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");
    await app.waitFor("id:approve-btn", { timeout: 20_000 });

    // Switch back to Overview while approval is pending and verify active run + approval appear
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-live-section", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("crm.issue_refund")) &&
        app.texts().some((t) => t.includes("1 running") || t.includes("1 运行中")),
      { timeout: 10_000 },
    );

    // Click always-visible sidebar live status strip -> jumps directly to waiting approval run
    await app.press("id:sidebar-live-status");
    await app.waitFor("id:cancel-run-btn", { timeout: 10_000 });
    await app.press("id:cancel-run-btn");

    await app.waitUntil(
      () => app.texts().some((t) => t === "Cancelled" || t === "已取消"),
      { timeout: 10_000 },
    );

    // Overview now reflects idle live status, recorded runs, and recorded tokens
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-kpi-runs", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("Idle") || t.includes("当前空闲")) &&
        app.texts().some((t) => t.includes("mock-smart")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "adds an Anthropic model with pricing via visual preset and persists to models.yaml",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitFor("id:add-model-btn", { timeout: 10_000 });

    await app.press("id:add-model-btn");
    await app.waitFor("id:model-editor-dialog", { timeout: 10_000 });
    await app.press("id:model-preset-anthropic");

    await app.waitUntil(
      () =>
        app.value("id:model-name-input") === "claude-sonnet" &&
        app.value("id:model-id-input") === "claude-sonnet-4-5",
      { timeout: 5_000 },
    );

    await app.press("id:model-toggle-pricing-btn");
    await app.waitFor("id:model-price-in-input", { timeout: 5_000 });
    expect(app.value("id:model-price-in-input")).toBe("3");

    await app.type("id:model-secret-value-input", "sk-ant-test-xyz");
    await app.press("id:model-save-btn");
    await app.waitUntil(() => !app.shows("id:model-editor-dialog"), { timeout: 10_000 });

    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("claude-sonnet")) &&
        app.texts().some((t) => t.includes("Anthropic")) &&
        app.texts().some((t) => t.includes("$3/15")),
      { timeout: 10_000 },
    );

    await app.press("id:models-view-yaml");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("provider: anthropic")) &&
        app.texts().some((t) => t.includes("currency: USD")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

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

test(
  "preserves array and untyped (any) parameters when creating and reopening a TypeScript tool",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });

    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-ts", { timeout: 10_000 });
    await app.press("id:tool-type-ts");
    await app.type("id:tool-name-input", "check_trigger_ts");
    await app.press("id:tool-ts-source-code");

    await app.waitFor("id:tool-advanced-section", { timeout: 10_000 });
    await app.press("id:tool-advanced-section");
    await app.waitFor("id:tool-param-mode-json", { timeout: 10_000 });
    await app.press("id:tool-param-mode-json");
    await app.waitFor("id:tool-schema-json-input", { timeout: 10_000 });

    const schemaJson = JSON.stringify({
      type: "object",
      properties: {
        messages: { description: "raw chat messages" },
        triggers: {
          type: "array",
          items: { type: "string" },
          description: "trigger keywords",
        },
      },
      required: ["messages", "triggers"],
      additionalProperties: false,
    });
    await app.clear("id:tool-schema-json-input");
    await app.type("id:tool-schema-json-input", schemaJson);

    await app.press("id:tool-param-mode-form");
    await app.waitFor("id:tool-param-name-0", { timeout: 10_000 });
    await app.waitFor("id:tool-param-item-type-1", { timeout: 10_000 });
    expect(app.value("id:tool-param-name-0")).toBe("messages");
    expect(app.value("id:tool-param-name-1")).toBe("triggers");

    await app.press("id:tool-param-mode-json");
    await app.waitFor("id:tool-schema-json-input", { timeout: 10_000 });
    const roundTripped = JSON.parse(app.value("id:tool-schema-json-input") ?? "{}") as {
      properties: Record<string, Record<string, unknown>>;
    };
    expect(roundTripped.properties.triggers.type).toBe("array");
    expect((roundTripped.properties.triggers.items as Record<string, unknown>).type).toBe("string");
    expect("type" in roundTripped.properties.messages).toBe(false);

    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:edit-tool-check_trigger_ts", { timeout: 10_000 });

    await app.press("id:edit-tool-check_trigger_ts");
    await app.waitFor("id:tool-advanced-section", { timeout: 10_000 });
    await app.waitFor("id:tool-param-name-0", { timeout: 10_000 });
    await app.waitFor("id:tool-param-item-type-1", { timeout: 10_000 });

    await app.press("id:tool-param-mode-json");
    await app.waitFor("id:tool-schema-json-input", { timeout: 10_000 });
    const reopened = JSON.parse(app.value("id:tool-schema-json-input") ?? "{}") as {
      properties: Record<string, Record<string, unknown>>;
    };
    expect(reopened.properties.triggers.type).toBe("array");
    expect((reopened.properties.triggers.items as Record<string, unknown>).type).toBe("string");
    expect("type" in reopened.properties.messages).toBe(false);
  },
  45_000,
);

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

test(
  "inserts newly added steps immediately after the currently selected step",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    await app.waitFor("id:wf-step-node-fetch_data", { timeout: 10_000 });
    await app.waitFor("id:wf-add-step-tool", { timeout: 10_000 });
    expect(app.shows("id:wf-step-inspector")).toBe(false);

    // Clicking a step opens its inspector; clicking the already-expanded step header collapses it
    await app.press("id:wf-step-node-fetch_data");
    await app.waitUntil(() => app.value("id:wf-inspector-step-id") === "fetch_data", {
      timeout: 5_000,
    });
    await app.press("id:wf-step-node-fetch_data");
    await app.waitUntil(() => !app.shows("id:wf-step-inspector"), { timeout: 5_000 });
    await app.press("id:wf-step-node-fetch_data");
    await app.waitUntil(() => app.value("id:wf-inspector-step-id") === "fetch_data", {
      timeout: 5_000,
    });

    await app.press("id:wf-add-step-tool");
    await app.waitUntil(
      () => {
        const sid = app.value("id:wf-inspector-step-id");
        return Boolean(sid && sid !== "fetch_data");
      },
      { timeout: 10_000 },
    );
    const insertedToolId = app.value("id:wf-inspector-step-id")!;

    const firstArgKey = app.shows("id:wf-tool-arg-chip-order_id-0") ? "order_id" : "service";
    await app.waitFor(`id:wf-tool-arg-chip-${firstArgKey}-0`, { timeout: 5_000 });
    await app.press(`id:wf-tool-arg-chip-${firstArgKey}-0`);
    await app.waitUntil(
      () => app.value(`id:wf-tool-arg-${firstArgKey}`) === "{{steps.prev.output}}",
      { timeout: 5_000 },
    );
    await app.waitFor(`id:wf-tool-arg-chip-${firstArgKey}-1`, { timeout: 5_000 });
    await app.press(`id:wf-tool-arg-chip-${firstArgKey}-1`);
    await app.waitUntil(
      () => app.value(`id:wf-tool-arg-${firstArgKey}`) === "{{steps.fetch_data.output}}",
      { timeout: 5_000 },
    );

    await app.press("id:wf-add-step-llm");
    await app.waitUntil(() => app.value("id:wf-inspector-step-id") === "llm_step", {
      timeout: 10_000,
    });

    const texts = app.texts();
    const idxFetch = texts.indexOf("fetch_data");
    const idxTool = texts.indexOf(insertedToolId);
    const idxLlm = texts.indexOf("llm_step");
    const idxInspector = texts.findIndex((t) => t === "Step inspector" || t === "步骤配置");
    const idxAnalyze = texts.indexOf("analyze_intent");

    expect(idxFetch).toBeGreaterThanOrEqual(0);
    expect(idxTool).toBeGreaterThan(idxFetch);
    expect(idxLlm).toBeGreaterThan(idxTool);
    expect(idxInspector).toBeGreaterThan(idxLlm);
    expect(idxAnalyze).toBeGreaterThan(idxInspector);
    expect(texts.some((t) => t.includes(`{{steps.${insertedToolId}.output}}`))).toBe(true);

    await app.press("id:wf-inspector-collapse-btn");
    await app.waitUntil(() => !app.shows("id:wf-step-inspector"), { timeout: 5_000 });
    await app.press("id:wf-step-node-llm_step");
    await app.waitFor("id:wf-step-inspector", { timeout: 5_000 });

    await app.clear("id:wf-inspector-step-id");
    await app.type("id:wf-inspector-step-id", "check_messages_step");
    await app.waitFor("id:wf-inspector-rename-btn", { timeout: 5_000 });
    await app.press("id:wf-inspector-rename-btn");

    await app.waitFor("id:wf-step-node-check_messages_step", { timeout: 10_000 });
    await app.waitUntil(() => app.value("id:wf-inspector-step-id") === "check_messages_step", {
      timeout: 5_000,
    });
    expect(app.shows("id:wf-step-inspector")).toBe(true);
  },
  45_000,
);

test("cleans untouched default arguments when switching tools while preserving custom values", () => {
  const checkNeedHandleTool: UnifiedToolInfo = {
    name: "check_need_handle",
    source: { ts: { runtime: "sandbox" } },
    description: "Check whether trigger exists",
    require_approval: false,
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

test(
  "toggles MCP server wildcard pill cleanly inside workflow LLM step inspector",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    await app.waitFor("id:wf-step-node-handle_refund", { timeout: 10_000 });
    await app.press("id:wf-step-node-handle_refund");
    await app.waitFor("id:wf-mcp-wildcard-crm", { timeout: 10_000 });
    await app.waitFor("id:wf-tool-pill-crm.issue_refund", { timeout: 10_000 });

    await app.press("id:wf-mcp-wildcard-crm");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.startsWith("crm.*")) &&
        app.texts().some((t) => t === "4/4"),
      { timeout: 10_000 },
    );

    // Unchecking one child tool degrades `crm.*` to the remaining 3 concrete tools cleanly
    await app.press("id:wf-tool-pill-crm.issue_refund");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "3/4") &&
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-diagnostics-banner"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "creates scheduled script into scheduled-scripts.yaml + workflow, runs, inspects log, and toggles schedule",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-schedules", { timeout: 15_000 });
    await app.press("id:nav-schedules");
    await app.waitFor("id:schedules-add-btn", { timeout: 10_000 });

    await app.press("id:schedules-add-btn");
    await app.waitFor("id:sched-id-input", { timeout: 10_000 });

    await app.type("id:sched-id-input", "hello_script");
    await app.press("id:sched-preset-5m");
    await app.type("id:sched-bash-command", 'echo "hello_from_schedule"');
    await app.press("id:sched-save-btn");
    await app.waitUntil(() => !app.shows("id:schedule-editor-dialog"), { timeout: 10_000 });

    await app.waitFor("id:schedule-workflow-row-hello_script", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("hello_script"))).toBe(true);

    await app.press("id:schedule-workflow-run-hello_script");
    await app.waitFor("id:schedule-workflow-log-hello_script", { timeout: 10_000 });
    await app.press("id:schedule-workflow-log-hello_script");

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("hello_from_schedule")),
      { timeout: 15_000 },
    );

    await app.press("id:nav-schedules");
    await app.waitFor("id:schedule-workflow-toggle-hello_script", { timeout: 10_000 });
    await app.press("id:schedule-workflow-toggle-hello_script");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Paused") || t.includes("已暂停")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "creates, auto-starts, streams logs, stops, and persists an app-lifecycle background service",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-schedules", { timeout: 15_000 });
    await app.press("id:nav-schedules");
    await app.waitFor("id:schedules-add-service-btn", { timeout: 10_000 });

    await app.press("id:schedules-add-service-btn");
    await app.waitFor("id:service-id-input", { timeout: 10_000 });

    await app.type("id:service-id-input", "demo_watcher");
    await app.type("id:service-command-input", 'echo "watcher_started_ok"; sleep 30');
    await app.press("id:service-save-btn");
    await app.waitUntil(() => !app.shows("id:service-editor-dialog"), { timeout: 10_000 });

    await app.waitFor("id:service-row-demo_watcher", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.startsWith("Running") || t.startsWith("运行中")),
      { timeout: 10_000 },
    );

    await app.press("id:service-logs-btn-demo_watcher");
    await app.waitFor("id:service-logs-panel-demo_watcher", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("watcher_started_ok")),
      { timeout: 10_000 },
    );

    await app.waitFor("id:service-stop-demo_watcher", { timeout: 10_000 });
    await app.press("id:service-stop-demo_watcher");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Stopped" || t === "已停止"),
      { timeout: 10_000 },
    );

    await app.press("id:schedules-tab-yaml");
    await app.waitFor("id:schedules-yaml-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const val = app.value("id:schedules-yaml-editor") ?? "";
        return (
          (val.includes("services:") && val.includes("demo_watcher")) ||
          app.texts().some((t) => t.includes("demo_watcher"))
        );
      },
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "inserts a zero-token end step visually without validation errors",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    await app.waitFor("id:wf-add-step-end", { timeout: 10_000 });
    await app.press("id:wf-add-step-end");

    await app.waitFor("id:wf-end-template-input", { timeout: 10_000 });
    await app.clear("id:wf-end-template-input");
    await app.type("id:wf-end-template-input", "Static reply: {{steps.prev.output}}");

    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-diagnostics-banner"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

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

test(
  "sets workspace default model and converts a single-prompt workflow visually",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitFor("id:set-default-model-mock-smart", { timeout: 10_000 });
    await app.press("id:set-default-model-mock-smart");
    await app.waitFor("id:default-model-badge-mock-smart", { timeout: 10_000 });

    await app.press("id:models-view-yaml");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("default: mock-smart")),
      { timeout: 10_000 },
    );

    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });

    await app.clear("id:wf-markdown-editor");
    await app.type(
      "id:wf-markdown-editor",
      "---\nname: after_sale_qa\ndescription: Single prompt check\n---\n\nAnswer {{input.topic}} concisely.\n",
    );

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-single-prompt-card", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("topic")),
      { timeout: 10_000 },
    );

    await app.waitFor("id:wf-convert-multistep-btn", { timeout: 10_000 });
    await app.press("id:wf-convert-multistep-btn");
    await app.waitFor("id:wf-step-node-main", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "valid" || t === "通过"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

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

test(
  "discloses step advanced settings progressively, edits branch Then tail, and quick-fixes fallthrough",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });

    const yamlWithBranchAndRetry = [
      "---",
      "name: after_sale_qa",
      "description: Branch Then and Progressive Disclosure test",
      "model: mock-smart",
      'steps: [{"id":"prep","type":"llm"},{"id":"classify","type":"branch","on":"{{input.kind}}","cases":{"a":"handle_a","b":"handle_b"}},{"id":"handle_a","type":"llm","retry":2},{"id":"handle_b","type":"llm","terminal":true},{"id":"done","type":"llm","terminal":true}]',
      "---",
      "",
      "## prep",
      "Prepare {{input.kind}}.",
      "",
      "## handle_a",
      "Handle A.",
      "",
      "## handle_b",
      "Handle B.",
      "",
      "## done",
      "Finalize.",
      "",
    ].join("\n");

    await app.clear("id:wf-markdown-editor");
    await app.type("id:wf-markdown-editor", yamlWithBranchAndRetry);

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-diag-set-terminal-btn", { timeout: 10_000 });

    // 1. All-default step (`prep`) starts with Advanced collapsed
    await app.waitFor("id:wf-step-node-prep", { timeout: 10_000 });
    await app.press("id:wf-step-node-prep");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    expect(app.shows("id:wf-step-model-select")).toBe(false);

    // 2. Step with non-default `retry: 2` (`handle_a`) auto-expands Advanced showing `1 configured`
    await app.press("id:wf-step-node-handle_a");
    await app.waitFor("id:wf-step-retry-attempts-input", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("1 configured") || t.includes("已配置 1 项")),
    ).toBe(true);

    // Manual collapse persists while staying on `handle_a`
    await app.press("id:wf-step-advanced");
    await app.waitUntil(() => !app.shows("id:wf-step-retry-attempts-input"), { timeout: 10_000 });

    // 3. Diagnostic quick fix sets terminal on `handle_a` and clears fallthrough banner
    await app.press("id:wf-diag-set-terminal-btn");
    await app.waitUntil(() => !app.shows("id:wf-diag-set-terminal-btn"), { timeout: 10_000 });

    // 4. Branch `"Then"` selector reads `End run` on `handle_a`, then switches to `Continue to done` and back to `End run`
    await app.press("id:wf-step-node-classify");
    await app.waitFor("id:wf-branch-then-0", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0");
    await app.waitFor("id:wf-branch-then-0-opt-done", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0-opt-done");

    // Verify Markdown reflects `next: done` on `handle_a`
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => (app.value("id:wf-markdown-editor") ?? "").includes("next: done"),
      { timeout: 10_000 },
    );

    // Now switch `"Then"` on `handle_a` back to `"End run"`
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-step-node-classify", { timeout: 10_000 });
    await app.press("id:wf-step-node-classify");
    await app.waitFor("id:wf-branch-then-0", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0");
    await app.waitFor("id:wf-branch-then-0-opt-__end__", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0-opt-__end__");

    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => (app.value("id:wf-markdown-editor") ?? "").includes("terminal: true"),
      { timeout: 10_000 },
    );

    // 5. Legacy `type: end` with `terminal: true` surfaces quick-fix button to strip disallowed field
    const yamlWithEndTerminal = [
      "---",
      "name: after_sale_qa",
      "description: Disallowed terminal on end test",
      "model: mock-smart",
      'steps: [{"id":"route","type":"branch","on":"{{input.kind}}","cases":{"a":"finish","default":"skip"}},{"id":"finish","type":"end","terminal":true},{"id":"skip","type":"end","terminal":true}]',
      "---",
      "",
      "## finish",
      "Done.",
      "",
      "## skip",
      "Skipped.",
      "",
    ].join("\n");
    await app.clear("id:wf-markdown-editor");
    await app.type("id:wf-markdown-editor", yamlWithEndTerminal);
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-diag-clean-fields-btn", { timeout: 10_000 });
    await app.press("id:wf-diag-clean-fields-btn");
    await app.waitUntil(
      () =>
        !app.shows("id:wf-diag-clean-fields-btn") &&
        app.texts().some((t) => t === "valid" || t === "通过"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "renders Needs attention sidebar, editable approval notice/toggle, and visual human input step editor",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    // 1. Trigger ops_diagnose approval pause to verify Sidebar "Needs attention" + restart notice + Edit arguments toggle
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");

    await app.waitFor("id:workflow-item-ops_diagnose", { timeout: 10_000 });
    await app.press("id:workflow-item-ops_diagnose");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("workflows/ops_diagnose.md")),
      { timeout: 10_000 },
    );

    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:approval-restart-notice", { timeout: 20_000 });
    await app.waitFor("id:side-approvals", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("Needs attention") || t.includes("待处理")),
    ).toBe(true);
    expect(
      app
        .texts()
        .some(
          (t) =>
            t.includes("Restarting the engine aborts runs waiting for input/approval") ||
            t.includes("重启引擎会中止正在等待输入或审批的运行"),
        ),
    ).toBe(true);

    // Toggle editable approval arguments and approve cleanly
    await app.waitFor("id:approval-edit-args-toggle", { timeout: 10_000 });
    await app.press("id:approval-edit-args-toggle");
    await app.press("id:approve-btn");
    await app.waitUntil(() => !app.shows("id:approve-btn"), { timeout: 20_000 });

    // 2. In Workflows visual builder, add a `type: input` step and verify form_schema Basic editor + disallowed modifier hiding
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-add-step-input", { timeout: 10_000 });
    await app.press("id:wf-add-step-input");
    await app.waitFor("id:wf-step-form-schema-input", { timeout: 10_000 });
    expect(app.shows("id:wf-step-input-prompt")).toBe(true);
  },
  45_000,
);

test(
  "saves finished run as test case and runs debounced Tests suite on workflow save",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    const wfName = `p4_ui_${Date.now().toString(36)}`;

    // 1. Create a fresh workflow and run it to completion in Workflows studio
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", wfName);
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:create-workflow-submit-btn"), { timeout: 10_000 });

    await app.waitFor("id:studio-run-workflow-btn", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes(`workflows/${wfName}.md`)),
      { timeout: 10_000 },
    );
    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:wf-live-open-detail-btn", { timeout: 15_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "Completed" || t === "已完成") &&
        !app.shows("id:wf-live-cancel-btn"),
      { timeout: 20_000 },
    );
    await app.press("id:wf-live-open-detail-btn");

    // 2. Click "Save as test case" on finished run detail and open Tests tab
    await app.waitFor("id:save-as-test-case-btn", { timeout: 10_000 });
    await app.press("id:save-as-test-case-btn");
    await app.waitFor("id:saved-test-case-banner", { timeout: 10_000 });
    await app.waitFor("id:open-saved-test-btn", { timeout: 10_000 });
    await app.press("id:open-saved-test-btn");

    // 3. Verify WorkflowsPage Tests tab opens with the exported test case
    await app.waitFor("id:wf-tests-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-pane-tab-tests", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("from run ")),
      { timeout: 10_000 },
    );

    // 4. Saving workflow triggers 1000ms-debounced test run and updates badge to Passed
    await app.waitFor("id:save-workflow-btn", { timeout: 10_000 });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Passed" || t === "通过"),
      { timeout: 15_000 },
    );

    // 5. Manual "Run tests" button and switching back to Run pane work cleanly
    await app.waitFor("id:wf-run-tests-btn", { timeout: 10_000 });
    await app.press("id:wf-run-tests-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Passed" || t === "通过"),
      { timeout: 15_000 },
    );
    await app.press("id:wf-pane-tab-run");
    await app.waitFor("id:studio-run-workflow-btn", { timeout: 10_000 });
  },
  60_000,
);

test(
  "configures workspace sandbox HTTP allowlist and creates sandbox TS tool with env and host subset",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-network", { timeout: 10_000 });
    await app.press("id:tools-tab-network");
    await app.waitFor("id:sandbox-allowed-hosts-input", { timeout: 10_000 });

    // 1. Save workspace-wide sandbox HTTP allowlist in Tools & Connections -> Network
    await app.clear("id:sandbox-allowed-hosts-input");
    await app.type("id:sandbox-allowed-hosts-input", "api.github.com\n*.weixin.qq.com");
    await app.press("id:save-sandbox-hosts-btn");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "api.github.com") &&
        app.texts().some((t) => t === "*.weixin.qq.com"),
      { timeout: 10_000 },
    );

    // 2. Create a runtime: sandbox TS tool with env + narrowed allowed_hosts
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-ts", { timeout: 10_000 });
    await app.press("id:tool-type-ts");
    await app.type("id:tool-name-input", "sandbox_http_tool");
    await app.press("id:tool-ts-source-code");

    await app.waitFor("id:tool-advanced-section", { timeout: 10_000 });
    await app.press("id:tool-advanced-section");
    await app.waitFor("id:tool-ts-env-input", { timeout: 10_000 });
    expect(app.shows("id:tool-ts-allowed-hosts-input")).toBe(true);

    await app.clear("id:tool-ts-env-input");
    await app.type("id:tool-ts-env-input", "API_KEY=${OPENAI_API_KEY}");
    await app.waitFor("id:tool-ts-host-chip-api.github.com", { timeout: 10_000 });
    await app.press("id:tool-ts-host-chip-api.github.com");
    expect(app.value("id:tool-ts-allowed-hosts-input")).toBe("api.github.com");

    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:edit-tool-sandbox_http_tool", { timeout: 10_000 });

    // 3. Re-open tool editor and verify persisted env & narrowed allowed_hosts auto-expand and round-trip
    await app.press("id:edit-tool-sandbox_http_tool");
    await app.waitFor("id:tool-editor-dialog", { timeout: 10_000 });
    await app.waitFor("id:tool-ts-env-input", { timeout: 10_000 });
    expect(app.value("id:tool-ts-env-input")).toBe("API_KEY=${OPENAI_API_KEY}");
    expect(app.value("id:tool-ts-allowed-hosts-input")).toBe("api.github.com");
  },
  45_000,
);

test(
  "expands MCP server row to display all discovered tools and jumps to tool tester",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");

    // Filter Tools list to Local only so MCP tools are hidden there
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:tools-filter-local", { timeout: 10_000 });
    await app.press("id:tools-filter-local");
    await app.waitUntil(() => !app.shows("id:tool-row-crm.issue_refund"), { timeout: 10_000 });

    // Switch to MCP tab, verify server row starts collapsed and expands all 4 tools
    await app.press("id:tools-tab-mcp");
    await app.waitFor("id:mcp-row-crm", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("4 tools") || t.includes("4 个工具")),
      { timeout: 10_000 },
    );
    expect(app.shows("id:mcp-tools-panel-crm")).toBe(false);

    // Expand crm MCP server row and verify all 4 discovered tools render inline
    await app.press("id:mcp-row-crm");
    await app.waitFor("id:mcp-tools-panel-crm", { timeout: 10_000 });
    await app.waitFor("id:mcp-tool-item-crm.get_refund_policy", { timeout: 10_000 });
    await app.waitFor("id:mcp-tool-item-crm.track_shipment", { timeout: 10_000 });
    await app.waitFor("id:mcp-tool-item-crm.issue_refund", { timeout: 10_000 });
    await app.waitFor("id:mcp-tool-item-crm.restart_service", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Execute a full or partial refund"))).toBe(true);

    // Clicking Test jumps directly into the Tools tab tester and clears conflicting Local filter
    await app.press("id:mcp-inspect-tool-crm.issue_refund");
    await app.waitFor("id:tool-row-crm.issue_refund", { timeout: 10_000 });
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });

    // Switch back to MCP tab and click crm server row again to collapse its tools list
    await app.press("id:tools-tab-mcp");
    await app.waitFor("id:mcp-row-crm", { timeout: 10_000 });
    await app.press("id:mcp-row-crm");
    await app.waitUntil(() => !app.shows("id:mcp-tools-panel-crm"), { timeout: 10_000 });
  },
  45_000,
);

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

test(
  "displays step identifier on diagnostics banner, badges failing step, and click-locates step inspector",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });

    const invalidWorkflow = [
      "---",
      "name: after_sale_qa",
      "model: mock-smart",
      'steps: [{"id":"first_ok","type":"llm"},{"id":"bad_eval","type":"llm","model":"unregistered_model_xyz","terminal":true}]',
      "---",
      "",
      "## first_ok",
      "Step one",
      "",
      "## bad_eval",
      "Step two",
      "",
    ].join("\n");
    await app.clear("id:wf-markdown-editor");
    await app.type("id:wf-markdown-editor", invalidWorkflow);

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-diagnostics-banner", { timeout: 10_000 });
    await app.waitFor("id:wf-diag-locate-step-btn", { timeout: 10_000 });
    await app.waitFor("id:wf-step-err-badge-bad_eval", { timeout: 10_000 });
    expect(
      app
        .texts()
        .some((t) => (t.includes("#2") && t.includes("bad_eval")) && t.includes("UNKNOWN_STEP_MODEL")),
    ).toBe(true);

    // Inspector is collapsed initially; pressing Locate opens step #2 (`bad_eval`) with inline diagnostic strip
    expect(app.shows("id:wf-step-inspector")).toBe(false);
    await app.press("id:wf-diag-locate-step-btn");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });
    await app.waitFor("id:wf-step-diag-strip-bad_eval", { timeout: 10_000 });
  },
  45_000,
);

test("formatIntComma, formatTokenUsageParts, and computeEffectiveRunMetrics format comma tokens and input/output breakdown", () => {
  expect(formatIntComma(0)).toBe("0");
  expect(formatIntComma(733)).toBe("733");
  expect(formatIntComma(351915)).toBe("351,915");
  expect(formatCompactTokens(3450)).toBe("3,450");
  expect(formatCompactTokens(12500)).toBe("12.5K");

  const parts = formatTokenUsageParts({
    total_tokens: 351915,
    prompt_tokens: 342000,
    completion_tokens: 9915,
    cached_prompt_tokens: 239360,
    reasoning_tokens: 733,
    estimated: false,
  });
  expect(parts[0]).toBe("351,915 tokens");
  expect(parts[1] === "in 342,000 / out 9,915" || parts[1] === "输入 342,000 / 输出 9,915").toBe(
    true,
  );
  expect(parts[2] === "cached 239,360" || parts[2] === "缓存 239,360").toBe(true);
  expect(parts[3] === "reasoning 733" || parts[3] === "推理 733").toBe(true);

  expect(cleanSingleLinePreview("## Summary\n`check` **ok**")).toBe("Summary check ok");
  expect(localizeOriginKind("schedule", { kind: "schedule" }).length).toBeGreaterThan(0);
  expect(formatLocalClock("2026-12-03T13:34:05Z", true)).toMatch(/^\d{2}:\d{2}:\d{2}$/);

  const inProgressDetail: RunDetail = {
    run: {
      trace_id: "trc_live",
      session_id: "sess_live",
      workspace_id: "ws1",
      workspace_name: "Starter",
      workflow_name: "wf",
      source: "studio",
      status: "running",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: new Date(Date.now() - 1500).toISOString(),
    },
    steps: [
      {
        id: 1,
        trace_id: "trc_live",
        step_id: "s1",
        step_index: 0,
        step_type: "llm",
        status: "completed",
        input_summary: "prompt",
        output_text: "reply",
        tool_calls: [],
        token_usage: {
          prompt_tokens: 1200,
          completion_tokens: 345,
          total_tokens: 1545,
          cached_prompt_tokens: 400,
          reasoning_tokens: 50,
          estimated: true,
        },
        latency_ms: 420,
        started_at: new Date().toISOString(),
      },
    ],
    approvals: [],
    sibling_runs: [],
  };
  const liveMetrics = computeEffectiveRunMetrics(inProgressDetail);
  expect(liveMetrics.latencyMs).toBe(420);
  expect(liveMetrics.totalTokens).toBe(1545);
  expect(liveMetrics.promptTokens).toBe(1200);
  expect(liveMetrics.completionTokens).toBe(345);
  expect(liveMetrics.cachedPromptTokens).toBe(400);
  expect(liveMetrics.reasoningTokens).toBe(50);
  expect(liveMetrics.estimated).toBe(true);
});

test(
  "displays input/output token breakdown in Run Detail & StepTimeline and rich telemetry on Runs list rows",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:sidebar-new-run-btn", { timeout: 15_000 });
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");

    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    await app.press("id:approve-btn");
    await app.waitFor("id:run-final-output-section", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("售后退款已受理")),
      { timeout: 20_000 },
    );

    // Run Detail metadata strip + StepTimeline show total AND explicit input/output breakdown
    await app.waitUntil(
      () =>
        app.texts().some(
          (t) =>
            t.includes("tokens") &&
            ((t.includes("in ") && t.includes(" / out ")) ||
              (t.includes("输入 ") && t.includes(" / 输出 "))),
        ) &&
        app.texts().some(
          (t) =>
            (t.includes("Total ") && t.includes("In ") && t.includes("Out ")) ||
            (t.includes("总计 ") && t.includes("输入 ") && t.includes("输出 ")),
        ),
      { timeout: 10_000 },
    );

    // Return to Runs list and verify enriched row displays tokens, I/O split, duration, and output preview
    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("tok")) &&
        app.texts().some((t) => t.includes(" / 出 ") || t.includes(" / out ")) &&
        app.texts().some((t) => t.includes(" → ")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "persists session filters, schedule/tool filters, and overview range across app reopen via preferences.yaml",
  async () => {
    const app1 = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app1.waitFor("id:nav-sessions", { timeout: 15_000 });
    await app1.press("id:nav-sessions");
    await app1.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app1.waitUntil(
      () =>
        app1.texts().some(
          (t) => t.includes("after_sale_qa") || t.includes("售后退款已受理"),
        ),
      { timeout: 10_000 },
    );

    await app1.press("id:sessions-hide-empty-switch");
    await app1.press("id:sessions-source-schedule");
    await app1.waitUntil(
      () => app1.texts().some((t) => t === "No runs yet" || t === "暂无运行记录"),
      { timeout: 10_000 },
    );

    await app1.press("id:nav-overview");
    await app1.waitFor("id:overview-range-30d", { timeout: 10_000 });
    await app1.press("id:overview-range-30d");

    await app1.press("id:nav-schedules");
    await app1.waitFor("id:schedules-filter-workflows", { timeout: 10_000 });
    await app1.press("id:schedules-filter-workflows");
    await app1.waitUntil(
      () =>
        !app1.texts().some(
          (t) => t.includes("App Lifecycle Services") || t.includes("随应用启停 · 常驻脚本"),
        ),
      { timeout: 10_000 },
    );

    await app1.press("id:nav-tools");
    await app1.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app1.press("id:tools-tab-tools");
    await app1.waitFor("id:tools-filter-mcp", { timeout: 10_000 });
    await app1.press("id:tools-filter-mcp");

    await app1.wait(250);
    app1.dispose();

    const app2 = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app2.waitFor("id:nav-settings", { timeout: 15_000 });
    await app2.press("id:nav-settings");
    await app2.waitFor("id:settings-tab-engine", { timeout: 10_000 });
    await app2.press("id:settings-tab-engine");
    await app2.waitUntil(
      () => app2.texts().some((t) => t.includes("preferences.yaml")),
      { timeout: 10_000 },
    );

    await app2.press("id:nav-sessions");
    await app2.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app2.waitUntil(
      () => app2.texts().some((t) => t === "No runs yet" || t === "暂无运行记录"),
      { timeout: 10_000 },
    );

    await app2.press("id:nav-schedules");
    await app2.waitFor("id:schedules-filter-workflows", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        !app2.texts().some(
          (t) => t.includes("App Lifecycle Services") || t.includes("随应用启停 · 常驻脚本"),
        ),
      { timeout: 10_000 },
    );

    await app2.press("id:nav-settings");
    await app2.waitFor("id:settings-tab-customize", { timeout: 10_000 });
    await app2.press("id:settings-tab-customize");
    await app2.waitFor("id:pref-reset-btn", { timeout: 10_000 });
    await app2.press("id:pref-reset-btn");
    await app2.wait(250);

    await app2.press("id:nav-sessions");
    await app2.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        app2.texts().some(
          (t) => t.includes("after_sale_qa") || t.includes("售后退款已受理"),
        ),
      { timeout: 10_000 },
    );
  },
  60_000,
);

async function openUiGallery(app: Awaited<ReturnType<typeof open>>) {
  await app.waitFor("id:nav-settings", { timeout: 15_000 });
  await app.press("id:nav-settings");
  await app.waitFor("id:settings-tab-general", { timeout: 10_000 });
  if (!app.shows("id:settings-tab-gallery")) {
    await app.waitFor("id:pref-dev-gallery-switch", { timeout: 10_000 });
    await app.press("id:pref-dev-gallery-switch");
    await app.waitFor("id:settings-tab-gallery", { timeout: 10_000 });
  }
  await app.press("id:settings-tab-gallery");
  await app.waitFor("id:ui-gallery-root", { timeout: 10_000 });
}

test(
  "ui-kit Checkbox, Popover, Accordion, DataTable, and Table work interactively and under reducedMotion",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });

    await openUiGallery(app);

    // 1. Checkbox: indeterminate -> checked -> unchecked, disabled guard
    await app.waitFor("id:gallery-checkbox-all", { timeout: 10_000 });
    expect(app.accessibility("id:gallery-checkbox-all")?.checked).toBe("mixed");
    expect(app.accessibility("id:gallery-checkbox-a")?.checked).toBe("true");
    expect(app.accessibility("id:gallery-checkbox-b")?.checked).toBe("false");
    expect(app.enabled("id:gallery-checkbox-disabled")).toBe(false);
    await expect(app.press("id:gallery-checkbox-disabled")).rejects.toMatchObject({
      code: "ERR_NSH_TEST_DISABLED",
    });

    await app.press("id:gallery-checkbox-b");
    await app.waitUntil(
      () => app.accessibility("id:gallery-checkbox-all")?.checked === "true",
      { timeout: 10_000 },
    );
    await app.press("id:gallery-checkbox-all");
    await app.waitUntil(
      () =>
        app.accessibility("id:gallery-checkbox-all")?.checked === "false" &&
        app.accessibility("id:gallery-checkbox-a")?.checked === "false" &&
        app.accessibility("id:gallery-checkbox-b")?.checked === "false",
      { timeout: 10_000 },
    );

    // 2. Popover: trigger opens, Escape dismisses, close button dismisses
    await app.press("id:gallery-popover-trigger");
    await app.waitFor("id:gallery-popover-content", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Source S1"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:gallery-popover-content", { state: "gone", timeout: 10_000 });

    await app.press("id:gallery-popover-trigger");
    await app.waitFor("id:gallery-popover-close", { timeout: 10_000 });
    await app.press("id:gallery-popover-close");
    await app.waitFor("id:gallery-popover-content", { state: "gone", timeout: 10_000 });

    // 3. Accordion: defaultValue open, single-item switching, collapse toggle
    await app.waitFor("id:gallery-acc-trigger-sql", { timeout: 10_000 });
    expect(app.accessibility("id:gallery-acc-trigger-sql")?.expanded).toBe(true);
    expect(app.accessibility("id:gallery-acc-trigger-kb")?.expanded).toBe(false);
    expect(app.texts().some((t) => t.includes("orders (id, status, amount_cents)"))).toBe(true);

    await app.press("id:gallery-acc-trigger-kb");
    await app.waitUntil(
      () =>
        app.accessibility("id:gallery-acc-trigger-kb")?.expanded === true &&
        app.accessibility("id:gallery-acc-trigger-sql")?.expanded === false &&
        app.texts().some((t) => t.includes("14 documents")),
      { timeout: 10_000 },
    );

    await app.press("id:gallery-acc-trigger-kb");
    await app.waitUntil(
      () => app.accessibility("id:gallery-acc-trigger-kb")?.expanded === false,
      { timeout: 10_000 },
    );

    // 4. DataTable & Table: non-zero layout, bilingual empty fallback, simple Table cells
    await app.waitFor("id:gallery-datatable", { timeout: 10_000 });
    const dtBox = app.layout("id:gallery-datatable");
    expect(dtBox).not.toBeNull();
    expect(dtBox!.height).toBeGreaterThan(80);
    expect(app.texts().some((t) => t.includes("policy_lookup"))).toBe(true);

    await app.press("id:gallery-datatable-toggle-empty");
    await app.waitUntil(
      () => app.texts().some((t) => t === "No data" || t === "暂无数据"),
      { timeout: 10_000 },
    );
    await app.press("id:gallery-datatable-toggle-empty");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("policy_lookup")),
      { timeout: 10_000 },
    );

    await app.waitFor("id:gallery-simple-table", { timeout: 10_000 });
    const texts = app.texts();
    expect(texts.some((t) => t.includes("citations_include"))).toBe(true);
    expect(texts.some((t) => t.includes("0.95"))).toBe(true);
    expect(
      texts.some((t) => t.includes("Deterministic eval summary") || t.includes("确定性评测摘要")),
    ).toBe(true);
  },
  30_000,
);

test(
  "ui-kit primitives animate cleanly with default motion, support HoverCard and theme switches",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      colorScheme: "light",
    });

    await openUiGallery(app);

    // Popover with default motion (PopIn enter + exit)
    await app.press("id:gallery-popover-trigger");
    await app.waitFor("id:gallery-popover-content", { timeout: 10_000 });
    await app.keyboard.press("escape");
    await app.waitFor("id:gallery-popover-content", { state: "gone", timeout: 10_000 });

    // HoverCard opens on pointer hover
    await app.hover("id:gallery-hovercard-trigger");
    await app.waitFor("id:gallery-hovercard-content", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("0.94 RRF"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:gallery-hovercard-content", { state: "gone", timeout: 10_000 });

    // DataTable row selection and sortable column button interaction
    await app.press("text:policy_lookup");
    await app.waitUntil(
      () => {
        const dt = app.accessibility("id:gallery-datatable");
        return Boolean(dt?.children.some((row) => row.name.includes("policy_lookup") && row.selected));
      },
      { timeout: 10_000 },
    );

    await app.press("role:columnheader[Latency (ms)] >> role:button");
    await app.waitUntil(
      () => {
        const list = app.texts();
        const policyIdx = list.indexOf("policy_lookup");
        const opsIdx = list.indexOf("ops_diagnose");
        return policyIdx >= 0 && opsIdx >= 0 && policyIdx < opsIdx;
      },
      { timeout: 10_000 },
    );

    // Switch appearance light -> dark while gallery primitives remain mounted & interactive
    await app.setColorScheme("dark");
    await app.press("id:gallery-acc-trigger-kb");
    await app.waitUntil(
      () => app.accessibility("id:gallery-acc-trigger-kb")?.expanded === true,
      { timeout: 10_000 },
    );
  },
  30_000,
);

test(
  "Tools & Connections 4-tab workbench, read-only Built-in group, and Generate editor types",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    expect(
      app.texts().some((t) => t === "Tools & Connections" || t === "工具与连接"),
    ).toBe(true);

    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-connections", { timeout: 10_000 });
    expect(app.shows("id:tools-tab-tools")).toBe(true);
    expect(app.shows("id:tools-tab-mcp")).toBe(true);
    expect(app.shows("id:tools-tab-network")).toBe(true);

    await app.press("id:tools-tab-tools");
    await app.waitFor("id:tools-builtin-group", { timeout: 10_000 });
    await app.waitFor("id:tool-row-builtin.calc", { timeout: 10_000 });
    await app.waitFor("id:tool-row-builtin.now", { timeout: 10_000 });
    expect(app.shows("id:edit-tool-builtin.calc")).toBe(false);
    expect(app.shows("id:delete-tool-builtin.calc")).toBe(false);

    // Execute built-in tool calc from the read-only group
    await app.press("id:tool-row-builtin.calc");
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });

    // Generate editor types (scripts/marklet-env.d.ts) and verify TS completion helper
    await app.waitFor("id:generate-types-btn", { timeout: 10_000 });
    await app.press("id:generate-types-btn");
    await app.waitUntil(
      () =>
        app.texts().some(
          (t) =>
            t.includes("Generated editor types") ||
            t.includes("已生成编辑器类型声明") ||
            t.includes("marklet-env.d.ts"),
        ),
      { timeout: 10_000 },
    );

    const ctxItems = resolveTsCompletions({
      code: "ctx.",
      offset: 4,
      dtsText: "",
      connectionOptions: [{ name: "orders_db", kind: "sql" }],
    });
    expect(ctxItems.some((item) => item.label === "conn")).toBe(true);
    expect(ctxItems.some((item) => item.label === "log")).toBe(true);

    const connNames = resolveTsCompletions({
      code: 'ctx.conn("',
      offset: 10,
      dtsText: "",
      connectionOptions: [{ name: "orders_db", kind: "sql" }],
    });
    expect(connNames.some((item) => item.label === "orders_db")).toBe(true);
  },
  45_000,
);

test(
  "ConnectionEditorDialog creates, tests, and round-trips Basic/Advanced connection fields",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:add-connection-btn", { timeout: 10_000 });
    await app.press("id:add-connection-btn");
    await app.waitFor("id:conn-editor-dialog", { timeout: 10_000 });

    // Safety control stays visible in Basic tier
    expect(app.shows("id:conn-require-approval-writes-switch")).toBe(true);

    // 1. Create an HTTP connection with custom Advanced timeout & headers
    await app.type("id:conn-name-input", "orders_api");
    await app.type("id:conn-desc-input", "Orders REST API");
    await app.type("id:conn-base-url-input", "https://httpbin.org");

    await app.press("id:conn-advanced-section");
    await app.waitFor("id:conn-timeout-input", { timeout: 10_000 });
    await app.clear("id:conn-timeout-input");
    await app.type("id:conn-timeout-input", "8000");
    await app.type("id:conn-headers-input", "X-Env: test");
    await app.type("id:conn-allowed-methods-input", "GET, HEAD");
    await app.press("id:conn-save-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:conn-row-orders_api", { timeout: 10_000 });

    // Re-open HTTP connection and verify Advanced section auto-expands with non-default fields
    await app.press("id:edit-conn-orders_api");
    await app.waitFor("id:conn-timeout-input", { timeout: 10_000 });
    expect(app.value("id:conn-headers-input")).toBe("X-Env: test");
    expect(app.value("id:conn-allowed-methods-input")).toBe("GET, HEAD");
    await app.press("id:conn-cancel-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 10_000 });

    // 2. Create a SQLite :memory: SQL connection and run Test connection in-dialog
    await app.press("id:add-connection-btn");
    await app.waitFor("id:conn-kind-sql", { timeout: 10_000 });
    await app.press("id:conn-kind-sql");
    await app.type("id:conn-name-input", "local_sql");
    await app.type("id:conn-sql-url-input", ":memory:");
    await app.press("id:conn-test-btn");
    await app.waitFor("id:conn-test-result", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("Connected") || t.includes("连接成功") || t.includes("connected")),
    ).toBe(true);
    await app.press("id:conn-save-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:conn-row-local_sql", { timeout: 10_000 });

    // 3. ToolEditorDialog supports type: sql and sandbox TS connections + ctx.log output
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-sql", { timeout: 10_000 });
    await app.press("id:tool-type-sql");
    await app.type("id:tool-name-input", "sql_ping");
    await app.type("id:tool-desc-input", "Run parameterized SQL ping");
    await app.type("id:tool-sql-query-input", "SELECT :num AS ok");
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:tool-row-sql_ping", { timeout: 10_000 });

    // Create sandbox TS tool binding local_sql via Checkbox and printing ctx.log
    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-ts", { timeout: 10_000 });
    await app.press("id:tool-type-ts");
    await app.type("id:tool-name-input", "ts_log_probe");
    await app.press("id:tool-ts-source-code");
    await app.waitFor("id:tool-ts-conn-local_sql", { timeout: 10_000 });
    await app.press("id:tool-ts-conn-local_sql");
    await app.clear("id:tool-ts-code-input");
    await app.type(
      "id:tool-ts-code-input",
      'export default async (_input: unknown, ctx: any) => [ctx.log("probe-log-line"), await ctx.conn("local_sql").query("SELECT 1 AS n")];\n',
    );
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });

    await app.waitFor("id:tool-row-ts_log_probe", { timeout: 10_000 });
    await app.press("id:tool-row-ts_log_probe");
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });
    await app.press("id:execute-tool-test-btn");
    await app.waitFor("id:tool-test-logs", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("probe-log-line"))).toBe(true);
    await app.waitFor("id:tool-test-connection-calls", { timeout: 10_000 });
    expect(app.shows("id:tool-test-duration")).toBe(true);
  },
  60_000,
);

test(
  "LlmStepSection groups tools picker and SettingsPage persists workspace timezone & week_start",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    // 1. Verify grouped tools picker on LLM step in Workflow Visual Builder
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-step-node-analyze_intent", { timeout: 10_000 });
    await app.press("id:wf-step-node-analyze_intent");
    await app.waitFor("id:wf-tools-group-builtin", { timeout: 10_000 });
    expect(app.shows("id:wf-tools-group-connections")).toBe(true);
    expect(app.shows("id:wf-tools-group-custom")).toBe(true);
    expect(app.shows("id:wf-tools-group-mcp")).toBe(true);
    expect(app.shows("id:wf-tools-group-workflows")).toBe(true);

    // 2. Configure workspace timezone & week_start in SettingsPage -> Workspaces
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:workspace-time-settings", { timeout: 10_000 });

    await app.clear("id:ws-timezone-input");
    await app.type("id:ws-timezone-input", "Asia/Tokyo");
    await app.press("id:ws-week-start-sunday");
    await app.press("id:ws-time-save-btn");
    await app.waitUntil(
      () =>
        app.texts().some(
          (t) =>
            t.includes("Saved workspace timezone") ||
            t.includes("已保存工作区时区"),
        ),
      { timeout: 10_000 },
    );

    // Switch away and back to confirm persisted state
    await app.press("id:settings-tab-general");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:ws-timezone-input", { timeout: 10_000 });
    expect(app.value("id:ws-timezone-input")).toBe("Asia/Tokyo");
  },
  45_000,
);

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

test(
  "Phase 6B E2E: Actor Groups, SQL Schema Browser /introspect, Workflow allowed_actors, SQL DataTable card & sql_rejected highlight",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    // 1. SettingsPage -> Workspaces -> Actor Groups card saves config/actors.yaml
    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:actors-groups-card", { timeout: 10_000 });

    await app.type("id:actors-new-group-name", "support_team");
    await app.type("id:actors-new-group-members", "user:alice, user:bob");
    await app.press("id:actors-add-group-btn");
    await app.press("id:actors-save-btn");
    await app.waitUntil(
      () =>
        app.texts().some(
          (t) => t.includes("Saved actor groups") || t.includes("已保存执行主体分组"),
        ),
      { timeout: 10_000 },
    );

    await app.press("id:settings-tab-general");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:actors-group-name-0", { timeout: 10_000 });
    expect(app.value("id:actors-group-name-0")).toBe("support_team");

    // 2. Seed real SQLite database inside isolated workspace via bash tool
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-bash", { timeout: 10_000 });
    await app.press("id:tool-type-bash");
    await app.type("id:tool-name-input", "seed_qa_db");
    await app.type("id:tool-desc-input", "Seed SQLite QA database");
    await app.type("id:tool-command-input", "sh");
    await app.type(
      "id:tool-args-input",
      "-c\nmkdir -p data && rm -f data/qa.db && sqlite3 data/qa.db \"CREATE TABLE orders (order_id TEXT PRIMARY KEY, total_cents INTEGER, secret_note TEXT); CREATE TABLE audit_logs (log_id INTEGER PRIMARY KEY); INSERT INTO orders VALUES ('ORD-1', 4200, 'vip'), ('ORD-2', 9900, 'std');\"",
    );
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:tool-row-seed_qa_db", { timeout: 10_000 });
    await app.press("id:tool-row-seed_qa_db");
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });
    await app.press("id:execute-tool-test-btn");
    await app.waitFor("id:tool-test-duration", { timeout: 10_000 });

    // 3. ConnectionEditorDialog (SQL): Allow ad-hoc SQL Basic toggle + Schema Browser (/introspect)
    await app.press("id:tools-tab-connections");
    await app.waitFor("id:add-connection-btn", { timeout: 10_000 });
    await app.press("id:add-connection-btn");
    await app.waitFor("id:conn-kind-sql", { timeout: 10_000 });
    await app.press("id:conn-kind-sql");
    await app.type("id:conn-name-input", "qa_orders");
    await app.type("id:conn-sql-url-input", "./data/qa.db");

    // Basic tier ad-hoc switch visible before expanding Advanced
    expect(app.shows("id:conn-adhoc-enabled-switch")).toBe(true);
    await app.press("id:conn-adhoc-enabled-switch");
    await app.waitFor("id:conn-adhoc-schema-browser", { timeout: 10_000 });
    await app.waitFor("id:conn-adhoc-invisible-note", { timeout: 10_000 });

    // Set max_rows = 1 in Advanced to verify LIMIT applied badge later
    await app.press("id:conn-advanced-section");
    await app.waitFor("id:conn-max-rows-input", { timeout: 10_000 });
    await app.clear("id:conn-max-rows-input");
    await app.type("id:conn-max-rows-input", "1");

    // Fetch live SQLite schema via /introspect
    await app.press("id:conn-adhoc-introspect-btn");
    await app.waitFor("id:conn-adhoc-table-orders", { timeout: 10_000 });
    expect(app.shows("id:conn-adhoc-table-audit_logs")).toBe(true);

    // Enable orders table, then uncheck secret_note column so it stays invisible
    await app.press("id:conn-adhoc-table-orders");
    await app.waitFor("id:conn-adhoc-col-orders-secret_note", { timeout: 10_000 });
    await app.press("id:conn-adhoc-col-orders-secret_note");

    await app.press("id:conn-save-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:conn-row-qa_orders", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("Ad-hoc SQL") || t.includes("临时 SQL")),
    ).toBe(true);

    // 4. WorkflowSettingsCard Basic allowed_actors + Webhook actor + Subworkflow actor UI
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-settings-toggle", { timeout: 10_000 });
    await app.press("id:wf-settings-toggle");
    await app.waitFor("id:wf-allowed-actors-editor", { timeout: 10_000 });
    expect(app.shows("id:wf-allowed-actor-chip-all")).toBe(true);
    expect(app.shows("id:wf-allowed-actor-chip-system__")).toBe(true);
    expect(app.texts().includes("group:*")).toBe(false);
    expect(app.texts().includes("user:*")).toBe(false);
    await app.waitFor("id:wf-allowed-actor-chip-group_support_team", { timeout: 10_000 });
    await app.press("id:wf-allowed-actor-chip-group_support_team");
    await app.type("id:wf-allowed-actors-input", "user:charlie");
    await app.press("id:wf-allowed-actors-add-btn");

    if (!app.shows("id:wf-trigger-add-webhook")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-trigger-add-webhook", { timeout: 10_000 });
    }
    await app.press("id:wf-trigger-add-webhook");
    await app.waitFor("id:wf-trigger-actor-id-0", { timeout: 10_000 });
    await app.type("id:wf-trigger-actor-id-0", "webhook:zendesk");
    await app.type("id:wf-trigger-actor-dn-0", "Zendesk Bot");

    await app.press("id:wf-add-step-workflow");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    if (!app.shows("id:step-subwf-actor-id")) {
      await app.press("id:wf-step-advanced");
      await app.waitFor("id:step-subwf-actor-id", { timeout: 10_000 });
    }
    await app.type("id:step-subwf-actor-id", "user:bob");
    await app.type("id:step-subwf-actor-display-name", "Bob");

    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    const draftAfterBuilder = app.value("id:wf-markdown-editor");
    expect(draftAfterBuilder).toContain("allowed_actors:");
    expect(draftAfterBuilder).toContain("group:support_team");
    expect(draftAfterBuilder).toContain("user:charlie");
    expect(draftAfterBuilder).toContain("webhook:zendesk");
    expect(draftAfterBuilder).toContain("user:bob");

    // 5. Run live SQL ad-hoc query workflow -> verifies RunActorBadge + SQL DataTable Card + LIMIT applied
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", "sql_preview_qa");
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:new-workflow-dialog"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.type(
      "id:wf-markdown-editor",
      [
        "---",
        "name: sql_preview_qa",
        "model: mock-smart",
        'allowed_actors: ["group:support_team"]',
        'steps: [{ id: run_sql, type: tool, tool: qa_orders.query, args: { sql: "SELECT order_id, total_cents FROM orders ORDER BY order_id" } }]',
        "---",
        "",
        "SQL preview check.",
      ].join("\n"),
    );
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );
    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:run-actor-badge", { timeout: 10_000 });
    await app.waitUntil(() => app.texts().some((t) => t.includes("ORD-1")), { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("qa_orders.query"))).toBe(true);
    expect(
      app.texts().some((t) => t.includes("1 rows") || t.includes("1 行")),
    ).toBe(true);
    expect(
      app.texts().some((t) => t.includes("LIMIT applied") || t.includes("已自动限制行数")),
    ).toBe(true);
    expect(app.texts().some((t) => t.includes("Actor: local") || t.includes("主体: local"))).toBe(true);

    // 6. Trigger real sql_rejected violation (unlisted column secret_note) -> highlights rule & offending identifier
    await app.clear("id:wf-markdown-editor");
    await app.type(
      "id:wf-markdown-editor",
      [
        "---",
        "name: sql_preview_qa",
        "model: mock-smart",
        'allowed_actors: ["group:support_team"]',
        'steps: [{ id: run_bad_sql, type: tool, tool: qa_orders.query, args: { sql: "SELECT order_id, secret_note FROM orders" } }]',
        "---",
        "",
        "SQL rejection check.",
      ].join("\n"),
    );
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );
    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:sql-rejected-rule-badge", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("column_not_allowed"))).toBe(true);
    expect(app.texts().some((t) => t.includes("secret_note"))).toBe(true);
    expect(app.shows("id:sql-rejected-ident-secret_note")).toBe(true);
  },
  90_000,
);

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

test(
  "Phase 7B: embedding ModelEditorDialog, Knowledge Base inspector & Try-Search, Data Q&A wizard, and LlmStepSection citations",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    // 1. ModelEditorDialog: add kind: embedding model & verify picker/default isolation
    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitFor("id:add-model-btn", { timeout: 10_000 });

    await app.press("id:add-model-btn");
    await app.waitFor("id:model-kind-embedding", { timeout: 10_000 });
    await app.press("id:model-kind-embedding");
    await app.press("id:model-provider-mock");
    await app.clear("id:model-name-input");
    await app.type("id:model-name-input", "embed-mock");
    expect(app.texts().includes("Structured Output")).toBe(false);
    await app.press("id:model-save-btn");
    await app.waitUntil(() => !app.shows("id:model-editor-dialog"), { timeout: 10_000 });
    await app.waitUntil(() => app.texts().some((t) => t.includes("embed-mock")), { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Embedding") || t.includes("向量"))).toBe(true);

    // 2. Seed Chinese KB Markdown + corrupt.pdf in isolated workspace via bash tool
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
    await app.press("id:add-tool-btn");
    await app.waitFor("id:tool-type-bash", { timeout: 10_000 });
    await app.press("id:tool-type-bash");
    await app.type("id:tool-name-input", "seed_kb_docs");
    await app.type("id:tool-desc-input", "Seed Knowledge Base docs and corrupt PDF");
    await app.type("id:tool-command-input", "sh");
    await app.type(
      "id:tool-args-input",
      "-c\nmkdir -p knowledge/ingested && printf '# 退款政策说明\\n\\n审核通过后，微信或支付宝退款 1 至 3 个工作日原路到账，银行卡 3 至 7 个工作日到账。\\n' > knowledge/refund_faq.md && printf 'not-a-real-pdf-stream' > knowledge/corrupt.pdf",
    );
    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:tool-row-seed_kb_docs", { timeout: 10_000 });
    await app.press("id:tool-row-seed_kb_docs");
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });
    await app.press("id:execute-tool-test-btn");
    await app.waitFor("id:tool-test-duration", { timeout: 10_000 });

    // 3. Create Knowledge connection -> embedding_model picker shows ONLY embed-mock, Advanced chunk fields
    await app.press("id:tools-tab-connections");
    await app.waitFor("id:add-connection-btn", { timeout: 10_000 });
    await app.press("id:add-connection-btn");
    await app.waitFor("id:conn-kind-knowledge", { timeout: 10_000 });
    await app.press("id:conn-kind-knowledge");
    await app.type("id:conn-name-input", "docs_kb");
    await app.press("id:conn-access-read_write");
    await app.clear("id:conn-kb-source-include-0");
    await app.type("id:conn-kb-ingest-dir-input", "./knowledge/ingested");

    // Embedding picker shows embed-mock (embedding) and excludes mock-smart (chat)
    await app.press("id:conn-kb-embedding-model-select");
    await app.waitUntil(() => app.texts().some((t) => t.includes("embed-mock")), { timeout: 5_000 });
    expect(app.texts().some((t) => t.includes("mock-smart"))).toBe(false);
    await app.press("text:embed-mock (text-embedding-3-small)");

    await app.press("id:conn-advanced-section");
    await app.waitFor("id:conn-kb-chunk-max-chars", { timeout: 10_000 });
    await app.clear("id:conn-kb-chunk-max-chars");
    await app.type("id:conn-kb-chunk-max-chars", "800");
    await app.press("id:conn-save-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 10_000 });

    // 4. Knowledge detail inspector: Reindex -> status, failures (corrupt.pdf), live Try-Search, & doc upsert
    await app.waitFor("id:kb-docs_kb-panel", { timeout: 15_000 });
    await app.press("id:kb-docs_kb-reindex-btn");
    await app.waitFor("id:kb-docs_kb-failures", { timeout: 15_000 });
    await app.waitFor("id:kb-docs_kb-doc-count", { timeout: 10_000 });
    await app.waitFor("id:kb-docs_kb-chunk-count", { timeout: 10_000 });
    await app.waitFor("id:kb-docs_kb-last-indexed", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("corrupt.pdf"))).toBe(true);

    await app.type("id:kb-docs_kb-search-input", "退款几天到账");
    await app.press("id:kb-docs_kb-search-btn");
    await app.waitFor("id:kb-docs_kb-hit-0", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("refund_faq.md"))).toBe(true);
    expect(app.texts().some((t) => t.includes("工作日"))).toBe(true);

    await app.press("id:kb-docs_kb-toggle-upsert-btn");
    await app.waitFor("id:kb-docs_kb-upsert-form", { timeout: 10_000 });
    await app.type("id:kb-docs_kb-doc-id-input", "shipping_note");
    await app.type("id:kb-docs_kb-doc-title-input", "运费政策");
    await app.type("id:kb-docs_kb-doc-content-input", "单笔满 99 元全国包邮，每日 16:00 前订单当日出库。");
    await app.press("id:kb-docs_kb-save-doc-btn");
    await app.waitUntil(() => !app.shows("id:kb-docs_kb-upsert-form"), { timeout: 10_000 });
    await app.clear("id:kb-docs_kb-search-input");
    await app.type("id:kb-docs_kb-search-input", "全国包邮");
    await app.press("id:kb-docs_kb-search-btn");
    await app.waitUntil(() => app.texts().some((t) => t.includes("shipping_note")), { timeout: 10_000 });

    // 5. Data Q&A assistant wizard + chat model picker exclusion + LlmStepSection citations field
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });

    // Workflow model selector excludes embedding model
    await app.press("id:new-wf-model-select");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mock-smart")), { timeout: 5_000 });
    expect(app.texts().some((t) => t.includes("embed-mock"))).toBe(false);
    await app.keyboard.press("escape");

    await app.type("id:new-wf-name-input", "wizard_kb_qa");
    await app.press("id:wf-template-data_qa_assistant");
    await app.waitFor("id:data-qa-wizard-section", { timeout: 10_000 });
    await app.waitFor("id:wizard-kb-conn-docs_kb", { timeout: 10_000 });
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:new-workflow-dialog"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "valid" || t === "通过"),
      { timeout: 10_000 },
    );
    const wizardMd = app.value("id:wf-markdown-editor");
    expect(wizardMd).toContain("docs_kb.search");
    expect(wizardMd).toContain("citations: required");
    expect(wizardMd).toContain("allowed_actors:");
    expect(wizardMd).toContain("meta.empty");

    // Inspect answer step -> LlmStepSection Advanced shows citations selector + excludes embed-mock
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-step-node-answer", { timeout: 10_000 });
    await app.press("id:wf-step-node-answer");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-step-citations-required")) {
      await app.press("id:wf-step-advanced");
      await app.waitFor("id:wf-step-citations-required", { timeout: 10_000 });
    }
    expect(app.shows("id:wf-step-citations-off")).toBe(true);
    expect(app.shows("id:wf-step-citations-optional")).toBe(true);
    expect(app.shows("id:wf-step-citations-required")).toBe(true);
    await app.press("id:wf-step-model-select");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mock-smart")), { timeout: 5_000 });
    expect(app.texts().some((t) => t.includes("embed-mock"))).toBe(false);
    await app.keyboard.press("escape");
  },
  90_000,
);

test(
  "Phase 7B: RunExecutionView renders interactive [S1]/[S2] Citation Popover chips and invalid [S99] red state",
  async () => {
    const app = await open("./src/components/CitationRunHarness.tsx", {
      platform: "macos",
      width: 1120,
      height: 820,
    });

    // 1. Valid Knowledge [S1] citation chip + Popover preview (snippet, doc path, updated_at, score) + Escape/Close dismissal
    await app.waitFor("id:run-citation-S1", { timeout: 10_000 });
    expect(app.shows("id:run-citation-S2")).toBe(true);
    expect(app.shows("id:run-citation-S99")).toBe(true);
    await app.press("id:run-citation-S1");
    await app.waitFor("id:run-citation-popover-content-S1", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("knowledge/refund_policy.md"))).toBe(true);
    expect(app.texts().some((t) => t.includes("2026-12-01T08:00:00Z"))).toBe(true);
    expect(app.texts().some((t) => t.includes("0.94"))).toBe(true);
    expect(app.texts().some((t) => t.includes("原路到账"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:run-citation-popover-content-S1", { state: "gone", timeout: 10_000 });

    // 2. Valid SQL [S2] citation chip + Popover preview (statement) + Close button
    await app.press("id:run-citation-S2");
    await app.waitFor("id:run-citation-popover-content-S2", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("SELECT order_id, status FROM orders LIMIT 5"))).toBe(true);
    await app.press("id:run-citation-close-S2");
    await app.waitFor("id:run-citation-popover-content-S2", { state: "gone", timeout: 10_000 });

    // 3. Invalid [S99] citation rendered in red / Unresolved Popover on auto-expanded failed StepTimeline step
    await app.waitFor("id:step-1-reply-cit-S99", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("[S99]") && (t.includes("Invalid") || t.includes("无效")))).toBe(true);
    await app.press("id:step-1-reply-cit-S99");
    await app.waitFor("id:step-1-reply-cit-popover-content-S99", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Unresolved") || t.includes("未解析"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:step-1-reply-cit-popover-content-S99", { state: "gone", timeout: 10_000 });
  },
  35_000,
);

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

test(
  "Phase 8B: ConversationRunHarness renders Queued badge/cancel, Accordion prior turns, and Chat List [S1] Citation Popover + enabled Add to Eval Suite",
  async () => {
    const app = await open("./src/components/ConversationRunHarness.tsx", {
      platform: "macos",
      width: 1280,
      height: 840,
    });

    // 1. Queued status in SessionListRow & RunExecutionView header + conversation_key beside Actor
    await app.waitFor("id:run-conversation-key-badge", { timeout: 10_000 });
    expect(app.texts().some((t) => t === "Queued" || t === "排队中")).toBe(true);
    expect(app.texts().some((t) => t.includes("Alice") || t.includes("user:alice"))).toBe(true);
    expect(app.texts().some((t) => t.includes("room-42:user:alice"))).toBe(true);

    // 2. Cancel queued run
    await app.waitFor("id:harness-cancel-queued", { timeout: 10_000 });
    await app.press("id:harness-cancel-queued");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("cancelled=1")),
      { timeout: 10_000 },
    );

    // 3. Accordion prior turns -> expand Turn 1 and invoke Open run
    await app.waitFor("id:run-conversation-turns-accordion", { timeout: 10_000 });
    await app.press("id:run-prior-turn-trigger-0");
    await app.waitFor("id:run-prior-turn-open-0", { timeout: 10_000 });
    await app.press("id:run-prior-turn-open-0");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("opened=trace_turn_1")),
      { timeout: 10_000 },
    );

    // 4. Virtualized Chat List turns, [S1] Citation Popover, and disabled Add to Eval Suite
    await app.waitFor("id:wf-chat-turns-list", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-turn-0", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-turn-1", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-citation-0-S1", { timeout: 10_000 });
    await app.press("id:wf-chat-citation-0-S1");
    await app.waitFor("id:wf-chat-citation-0-popover-content-S1", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("knowledge/refund_policy.md"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:wf-chat-citation-0-popover-content-S1", { state: "gone", timeout: 10_000 });

    // Completed turn enables "Add to Eval Suite" and removes legacy Phase 9 placeholder tooltip
    await app.waitFor("id:wf-chat-add-eval-0", { timeout: 10_000 });
    expect(app.shows("id:wf-chat-add-eval-0-tooltip-anchor")).toBe(false);
    expect(app.shows("id:wf-chat-add-eval-1")).toBe(true);
  },
  35_000,
);

test(
  "Phase 8B E2E: Conversation settings & trigger/step builders, Test Runner Chat mode, Actor picker, Save as test case, New conversation, and SessionsPage Accordion",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    const suffix = Date.now().toString(36);
    const builderWfName = `p8_builder_${suffix}`;
    const chatWfName = `p8_chat_${suffix}`;

    // 1. Verify non-conversation workflow hides "Chat" tab and builder edits serialize conversation fields
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", builderWfName);
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:create-workflow-submit-btn"), { timeout: 10_000 });

    await app.waitFor("id:wf-test-runner-pane", { timeout: 10_000 });
    expect(app.shows("id:wf-pane-tab-chat")).toBe(false);

    await app.press("id:wf-settings-toggle");
    await app.waitFor("id:wf-settings-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-setting-conversation-enabled")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-setting-conversation-enabled", { timeout: 10_000 });
    }
    await app.press("id:wf-setting-conversation-enabled");
    await app.waitFor("id:wf-setting-conversation-ttl", { timeout: 10_000 });
    await app.clear("id:wf-setting-conversation-ttl");
    await app.type("id:wf-setting-conversation-ttl", "6h");

    await app.waitFor("id:wf-trigger-add-webhook", { timeout: 10_000 });
    await app.press("id:wf-trigger-add-webhook");
    await app.waitFor("id:wf-trigger-conversation-key-0", { timeout: 10_000 });
    await app.type("id:wf-trigger-conversation-key-0", "hook:{{body.user_id}}");

    await app.press("id:wf-add-step-workflow");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    if (!app.shows("id:step-subwf-conversation-key")) {
      await app.press("id:wf-step-advanced");
      await app.waitFor("id:step-subwf-conversation-key", { timeout: 10_000 });
    }
    await app.type("id:step-subwf-conversation-key", "{{item.chat_id}}:{{item.sender}}");

    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    const serialized = app.value("id:wf-markdown-editor");
    expect(serialized).toContain("conversation:");
    expect(serialized).toContain("max_turns: 10");
    expect(serialized).toContain("ttl: 6h");
    expect(serialized).toContain('key: "hook:{{body.user_id}}"');
    expect(serialized).toContain('key: "{{item.chat_id}}:{{item.sender}}"');

    // 2. Create clean single-prompt conversation workflow, save, and run multi-turn Chat
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", chatWfName);
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:create-workflow-submit-btn"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-settings-toggle", { timeout: 10_000 });
    await app.press("id:wf-settings-toggle");
    await app.waitFor("id:wf-settings-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-setting-conversation-enabled")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-setting-conversation-enabled", { timeout: 10_000 });
    }
    await app.press("id:wf-setting-conversation-enabled");
    await app.waitFor("id:save-workflow-btn", { timeout: 10_000 });
    await app.press("id:save-workflow-btn");

    // 3. "Chat" tab appears after workflow declares `conversation:`
    await app.waitFor("id:wf-pane-tab-chat", { timeout: 15_000 });
    await app.press("id:wf-pane-tab-chat");
    await app.waitFor("id:wf-chat-turns-list", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-empty", { timeout: 10_000 });

    // Simulated Actor preset
    await app.waitFor("id:wf-chat-actor-preset-user:alice", { timeout: 10_000 });
    await app.press("id:wf-chat-actor-preset-user:alice");
    expect(app.value("id:wf-chat-actor-id")).toBe("user:alice");

    const initialConvKey = app.value("id:wf-chat-conversation-key") ?? "";
    expect(initialConvKey.length).toBeGreaterThan(0);

    // Send Turn 1
    await app.type("id:wf-chat-input", "First multi-turn question");
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-0", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("First multi-turn question")),
      { timeout: 15_000 },
    );

    // Send Turn 2
    await app.type("id:wf-chat-input", "Second follow-up question");
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-1", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Second follow-up question")),
      { timeout: 15_000 },
    );

    // Wait for Turn 1 & Turn 2 completion + verify disabled Add to Eval Suite and Save as test case
    await app.waitFor("id:wf-chat-save-test-0", { timeout: 15_000 });
    expect(app.shows("id:wf-chat-add-eval-0")).toBe(true);
    await app.press("id:wf-chat-save-test-0");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Saved as test case") || t.includes("已保存为测试用例")),
      { timeout: 10_000 },
    );

    // 4. Open Turn 2 trace in SessionsPage -> verify conversation_key badge + Accordion prior turn linking to Turn 1
    await app.waitFor("id:wf-chat-open-run-1", { timeout: 10_000 });
    await app.press("id:wf-chat-open-run-1");
    await app.waitFor("id:session-run-actor-badge", { timeout: 10_000 });
    await app.waitFor("id:session-run-conversation-badge", { timeout: 10_000 });
    await app.waitFor("id:run-conversation-turns-accordion", { timeout: 10_000 });
    await app.waitFor("id:run-prior-turn-trigger-0", { timeout: 10_000 });
    await app.press("id:run-prior-turn-trigger-0");
    await app.waitFor("id:run-prior-turn-open-0", { timeout: 10_000 });
    await app.press("id:run-prior-turn-open-0");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("First multi-turn question")),
      { timeout: 10_000 },
    );

    // 5. Return to Workflows Chat mode and test "New conversation" reset
    await app.press("id:nav-workflows");
    await app.waitFor(`id:workflow-item-${chatWfName}`, { timeout: 10_000 });
    await app.press(`id:workflow-item-${chatWfName}`);
    await app.waitFor("id:wf-pane-tab-chat", { timeout: 10_000 });
    await app.press("id:wf-pane-tab-chat");
    await app.waitFor("id:wf-chat-new-conversation", { timeout: 10_000 });
    await app.press("id:wf-chat-new-conversation");
    await app.waitFor("id:wf-chat-empty", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const nextKey = app.value("id:wf-chat-conversation-key") ?? "";
        return nextKey.length > 0 && nextKey !== initialConvKey;
      },
      { timeout: 10_000 },
    );
  },
  90_000,
);

test("Phase 9B unit: eval case merger, diff badges, assertion labels, KB gap doc defaults, and eval run origin", () => {
  expect(evalDiffBadgeSpec("regression").variant).toBe("danger");
  expect(evalDiffBadgeSpec("fixed").variant).toBe("info");
  expect(evalDiffBadgeSpec("unchanged_fail").variant).toBe("warn");
  expect(evalDiffBadgeSpec("unchanged_pass").variant).toBe("neutral");
  expect(evalDiffBadgeSpec("new").variant).toBe("accent");

  expect(["Status", "状态"]).toContain(evalAssertionLabel("status"));
  expect(["Citations", "引用"]).toContain(evalAssertionLabel("citations_include"));
  expect(["SQL result", "SQL 结果"]).toContain(evalAssertionLabel("sql_result"));
  expect(["Side-effect args", "副作用参数"]).toContain(evalAssertionLabel("side_effect_args"));
  expect(["LLM Judge", "LLM 评审"]).toContain(evalAssertionLabel("judge"));

  expect(["Eval", "评测"]).toContain(localizeOriginKind("eval", { kind: "eval" }));

  const suite: EvalSuiteSummary = {
    workflow: "refund_qa",
    file_name: "refund_qa.eval.yaml",
    concurrency: 1,
    cases: [
      { id: "c1", input: { question: "q1" }, expect: { status: "completed" } },
      { id: "c2", input: { question: "q2" }, expect: { status: "completed" } },
    ],
  };
  const run: EvalRunSummary = {
    id: "r1",
    workspace_id: "ws1",
    workflow: "refund_qa",
    passed: 1,
    failed: 1,
    total_cases: 2,
    total_tokens: 120,
    duration_ms: 80,
    created_at: "2026-12-03T12:00:00Z",
    cases: [
      {
        case_id: "c1",
        passed: false,
        diff_status: "regression",
        failures: ["mismatch"],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 60,
        duration_ms: 40,
      },
      {
        case_id: "legacy_case",
        passed: true,
        diff_status: "unchanged_pass",
        failures: [],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 60,
        duration_ms: 40,
      },
    ],
  };
  const merged = buildEvalCaseRows(suite, run);
  expect(merged.map((m) => m.caseId)).toEqual(["c1", "c2", "legacy_case"]);
  expect(merged[0]?.result?.diff_status).toBe("regression");
  expect(merged[1]?.result).toBeUndefined();
  expect(merged[2]?.spec).toBeUndefined();

  const defaults = buildGapDocDefaults({
    group_key: "refund arrival sla",
    sample_question: "When will refunds arrive?",
    count: 2,
    signals: { empty: 1, citation: 0, down: 1 },
    latest_correction: "Approved refunds arrive in 1-3 business days.",
    latest_runs: [],
    feedback_ids: ["fb-1"],
  });
  expect(defaults.docId).toBe("gap-refund-arrival-sla");
  expect(defaults.title).toBe("When will refunds arrive?");
  expect(defaults.content).toContain("Approved refunds arrive in 1-3 business days.");
});

test(
  "Phase 9B: EvalAndFeedbackHarness renders Evals regression/judge/SQL/citation/intercepted breakdowns, Run Feedback submission, and Knowledge Gaps card",
  async () => {
    const app = await open("./src/components/EvalAndFeedbackHarness.tsx", {
      platform: "macos",
      width: 1280,
      height: 880,
    });

    // 1. Evals panel pass rate + Regression / Fixed badges + expanded breakdown
    await app.waitFor("id:wf-evals-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-eval-pass-rate", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("50%"))).toBe(true);
    expect(app.texts().some((t) => t === "Regression" || t === "回归")).toBe(true);
    expect(app.texts().some((t) => t === "Fixed" || t === "已修复")).toBe(true);

    await app.press("id:wf-eval-case-trigger-refund_eta_policy");
    await app.waitFor("id:wf-eval-judge-refund_eta_policy", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("0.42 / 0.70"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Missing explicit 1-3 business days timeline."))).toBe(true);
    await app.waitFor("id:wf-eval-intercepted-refund_eta_policy", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("crm.issue_refund"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Matched docs:refund_policy.md"))).toBe(true);
    expect(app.texts().some((t) => t.includes("ORD-2026001"))).toBe(true);

    // 2. Run Feedback form submission (down + correction) -> list entry appears
    await app.waitFor("id:run-feedback-down-btn", { timeout: 10_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "Include refund_policy.md [S1] citation");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:run-feedback-list", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Include refund_policy.md [S1] citation"))).toBe(true);

    // 3. Overview Knowledge Gaps section renders counts, signals, and latest correction
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-gap-card-0", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("海外订单怎么退税？"))).toBe(true);
    expect(app.texts().some((t) => t.includes("跨境订单请联系税务专员开具离境退税单。"))).toBe(true);
    expect(app.shows("id:overview-gap-add-eval-0")).toBe(true);
    expect(app.shows("id:overview-gap-write-kb-0")).toBe(true);
    expect(app.shows("id:overview-gap-dismiss-0")).toBe(true);
  },
  35_000,
);

test(
  "Phase 9B E2E: Chat Add to Eval Suite, Evals tab execution & regression badge, Run Feedback, Overview Knowledge Gaps + KB write modal + Dismiss, and Sidebar unresolved count",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    const suffix = Date.now().toString(36);
    const wfName = `p9_eval_wf_${suffix}`;

    // 1. Add a read_write knowledge connection (`kb_corrections`) for human-approved gap remediation
    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-connections", { timeout: 10_000 });
    await app.press("id:tools-tab-connections");
    await app.waitFor("id:add-connection-btn", { timeout: 10_000 });
    await app.press("id:add-connection-btn");
    await app.waitFor("id:conn-kind-knowledge", { timeout: 10_000 });
    await app.press("id:conn-kind-knowledge");
    await app.type("id:conn-name-input", "kb_corrections");
    await app.press("id:conn-access-read_write");
    await app.type("id:conn-kb-ingest-dir-input", "./knowledge/ingested");
    await app.press("id:conn-save-btn");
    await app.waitUntil(() => !app.shows("id:conn-editor-dialog"), { timeout: 15_000 });

    // 2. Create conversation-enabled workflow and run one Chat turn
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:new-wf-name-input", { timeout: 10_000 });
    await app.type("id:new-wf-name-input", wfName);
    await app.press("id:create-workflow-submit-btn");
    await app.waitUntil(() => !app.shows("id:create-workflow-submit-btn"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-editor", { timeout: 10_000 });
    await app.press("id:wf-view-editor");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.type(
      "id:wf-markdown-editor",
      [
        "---",
        `name: ${wfName}`,
        "description: Phase 9 interactive eval and feedback workflow",
        "model: mock-smart",
        'conversation: { max_turns: 10, ttl: "24h" }',
        'input_schema: { type: object, properties: { question: { type: string, title: Question, default: "When will my refund arrive?" } }, required: ["question"] }',
        "---",
        "",
        "Answer refund SLA question cleanly: {{input.question}}",
      ].join("\n"),
    );
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    // Send a multi-turn chat message and click enabled "Add to Eval Suite"
    await app.waitFor("id:wf-pane-tab-chat", { timeout: 15_000 });
    await app.press("id:wf-pane-tab-chat");
    await app.waitFor("id:wf-chat-input", { timeout: 10_000 });
    await app.type("id:wf-chat-input", "When does VIP refund arrive?");
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-0", { timeout: 15_000 });
    await app.waitFor("id:wf-chat-add-eval-0", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("处理完成")),
      { timeout: 15_000 },
    );
    await app.press("id:wf-chat-add-eval-0");
    await app.waitFor("id:wf-chat-open-evals-0", { timeout: 15_000 });

    // 3. Switch to "Evals" tab -> run Run 1 (pass, New) -> break workflow citations -> run Run 2 (fail, Regression!)
    await app.press("id:wf-chat-open-evals-0");
    await app.waitFor("id:wf-evals-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-run-evals-btn", { timeout: 10_000 });
    await app.press("id:wf-run-evals-btn");
    await app.waitFor("id:wf-eval-pass-rate", { timeout: 20_000 });
    expect(app.texts().some((t) => t.includes("100%"))).toBe(true);
    expect(app.texts().some((t) => t === "New" || t === "新增")).toBe(true);

    // Update workflow to require citations without searching so Run 2 fails -> real backend Regression badge
    await app.clear("id:wf-markdown-editor");
    await app.type(
      "id:wf-markdown-editor",
      [
        "---",
        `name: ${wfName}`,
        "description: Trigger citation_missing regression on second eval run",
        "model: mock-smart",
        "conversation: { max_turns: 10 }",
        'input_schema: { type: object, properties: { question: { type: string, title: Question, default: "When will my refund arrive?" } }, required: ["question"] }',
        "steps: [{ id: answer, type: llm, citations: required, terminal: true }]",
        "---",
        "",
        "## answer",
        "Cite policy for {{input.question}}",
      ].join("\n"),
    );
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );
    await app.press("id:wf-run-evals-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("0%")) && app.texts().some((t) => t === "Regression" || t === "回归"),
      { timeout: 25_000 },
    );

    // 4. Open run detail via Runs -> submit 👎 Run Feedback -> verify list + Sidebar Needs attention unresolved count
    await app.press("id:wf-pane-tab-chat");
    await app.waitFor("id:wf-chat-open-run-0", { timeout: 10_000 });
    await app.press("id:wf-chat-open-run-0");
    await app.waitFor("id:run-feedback-down-btn", { timeout: 10_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "VIP refunds settle within 1-3 business days.");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:run-feedback-list", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("VIP refunds settle within 1-3 business days.")),
      { timeout: 10_000 },
    );

    // Sidebar Needs attention shows unresolved feedback item -> clicking jumps to Overview Knowledge Gaps
    await app.waitFor("id:side-approvals", { timeout: 10_000 });
    await app.waitFor("id:side-unresolved-feedback", { timeout: 10_000 });
    await app.press("id:side-unresolved-feedback");

    // 5. Overview "Feedback & knowledge gaps" + Add to Eval Suite + KB Write Modal + verification of resolved feedback
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-gap-card-0", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("When does VIP refund arrive?"))).toBe(true);
    await app.press("id:overview-gap-add-eval-0");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("eval suite") || t.includes("评测集")),
      { timeout: 10_000 },
    );
    await app.press("id:overview-gap-write-kb-0");
    await app.waitFor("id:overview-gap-write-modal", { timeout: 10_000 });
    await app.waitFor("id:gap-write-doc-id-input", { timeout: 10_000 });
    expect(app.value("id:gap-write-content-input")).toContain("VIP refunds settle within 1-3 business days.");
    await app.press("id:gap-write-confirm-btn");
    await app.waitUntil(() => !app.shows("id:overview-gap-write-modal"), { timeout: 15_000 });
    await app.waitUntil(
      () => !app.shows("id:side-unresolved-feedback"),
      { timeout: 15_000 },
    );

    // 6. Verify Dismiss workflow on a fresh second negative feedback item
    await app.press("id:nav-sessions");
    await app.waitUntil(
      () => app.texts().some((t) => t === wfName),
      { timeout: 10_000 },
    );
    await app.press(`text:${wfName}`);
    await app.waitFor("id:run-feedback-down-btn", { timeout: 10_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "Duplicate SLA feedback to dismiss");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:side-unresolved-feedback", { timeout: 15_000 });
    await app.press("id:side-unresolved-feedback");
    await app.waitFor("id:overview-gap-dismiss-0", { timeout: 10_000 });
    await app.press("id:overview-gap-dismiss-0");
    await app.waitUntil(
      () => !app.shows("id:overview-gap-dismiss-0") && !app.shows("id:side-unresolved-feedback"),
      { timeout: 15_000 },
    );
  },
  90_000,
);






