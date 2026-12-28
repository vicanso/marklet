import {
  expect,
  open,
  test,
} from "nsh/test";
import { MarkletNative } from "marklet-native";
import { isSideEffectTool, supportsSideEffectToggle } from "./src/pages/tools/toolRegistryUtils";
import { countWorkflowAdvancedConfig } from "./src/components/workflow-builder/helpers";
import { createWorkflow, indexWorkflowDiagnostics } from "./src/lib/workflowDocument";
import {
  getRecentRunsLimit,
  getShowTestRunnerByDefault,
  resetPreferences,
  setRecentRunsLimit,
  setShowTestRunnerByDefault,
} from "./src/lib/preferences";
import { resolveInitialToolDraft } from "./src/components/tool-editor/ToolApprovalAndLimits";
import { buildValidatedToolPayload } from "./src/components/tool-editor/toolPayloadHelpers";
import {
  edge,
  rubberband,
  spring,
} from "./src/ui";
import { resolveTsCompletions } from "./src/ui/tsCompletions";
import type {
  ApprovalRequestRecord,
  CandidateDetail,
  CandidateFileDiff,
  CandidateVerificationReport,
  ParsedWorkflow,
  ProblemWorkflowItem,
  RevisionDetail,
  RevisionSummary,
  RunDetail,
  RunRecord,
  StepExecutionRecord,
} from "./src/store/types";

async function dismissVisibleToasts(app: Awaited<ReturnType<typeof open>>): Promise<void> {
  for (let i = 0; i < 6 && app.shows("id:app-toast-dismiss"); i += 1) {
    await app.press("id:app-toast-dismiss");
    await app.wait(550);
  }
  if (app.shows("id:app-toast-stack")) {
    await app.waitUntil(() => !app.shows("id:app-toast-stack"), { timeout: 5_000 });
  }
}

test(
  "boots starter workspace and navigates across studio sections",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-sessions", { timeout: 15_000 });
    expect(app.shows("id:nav-overview")).toBe(true);
    expect(app.shows("id:nav-workflows")).toBe(true);
    expect(app.shows("id:nav-tools")).toBe(true);
    expect(app.shows("id:nav-schedules")).toBe(false);
    expect(app.shows("id:sidebar-search-btn")).toBe(true);
    expect(app.shows("id:sidebar-engine-status")).toBe(true);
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
    expect(app.shows("id:tools-tab-services")).toBe(true);
    expect(app.shows("id:tools-tab-mcp")).toBe(false);
    expect(app.shows("id:tools-tab-network")).toBe(false);

    await app.press("id:tools-tab-tools");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("query_order_db")) && app.texts().some((t) => t.includes("crm")),
      { timeout: 10_000 },
    );

    await app.press("id:tools-tab-services");
    await app.waitFor("id:services-list-group", { timeout: 10_000 });

    await app.press("id:nav-settings");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });

    await app.press("id:settings-tab-engine");
    await app.waitFor("id:settings-engine-network-card", { timeout: 10_000 });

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
    const executionFlowBox = app.layout("id:run-execution-flow");
    const firstStepBox = app.layout("id:wf-step-node-fetch_data");
    expect(outputBox).not.toBeNull();
    expect(executionFlowBox).not.toBeNull();
    expect(firstStepBox).not.toBeNull();
    expect(outputBox!.y).toBeLessThan(executionFlowBox!.y);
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
        app.texts().some((t) => t.includes("5 steps") || t.includes("5 步")),
      { timeout: 10_000 },
    );

    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("服务名称")),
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

    await app.press("id:theme-light");
    await app.waitFor("id:choice-check-theme-light", { timeout: 10_000 });

    await app.press("id:theme-system");
    await app.waitFor("id:choice-check-theme-system", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Follow System"))).toBe(true);
    expect(app.shows("id:sidebar-theme-btn")).toBe(false);
    expect(app.shows("id:sidebar-lang-btn")).toBe(false);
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
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.press("id:wf-goal-investigate");
    await app.type("id:wf-chooser-title-input", "qa_loop_demo");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-flow-canvas-pane", { timeout: 10_000 });
    await app.waitFor("id:wf-node-start", { timeout: 10_000 });
    await app.waitFor("id:wf-node-output", { timeout: 10_000 });
    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t.includes("workflows/qa_loop_demo.md")) &&
          list.some((t) => t.includes("gather_info")) &&
          list.some((t) => t.includes("evaluate")) &&
          list.some((t) => t.includes("check_conclusive")) &&
          list.some((t) => t.includes("summarize")) &&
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

    await app.waitFor("id:wf-insert-at-6", { timeout: 10_000 });
    await app.press("id:wf-insert-at-6");
    await app.waitFor("id:wf-insert-pick-llm", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-llm");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });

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

    // Source mode houses the Markdown snippet menu (`Insert`) and inline source strip
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-insert-snippet-btn", { timeout: 10_000 });
    await app.press("id:wf-insert-snippet-btn");
    await app.waitFor("text:Insert branch step", { timeout: 5_000 });
    await app.press("text:Insert branch step");
    await app.wait(400);

    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-source-diagnostics-strip"),
      { timeout: 10_000 },
    );

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:wf-test-runner-pane", { timeout: 5_000 });
    await app.press("id:wf-panel-mode-configure");
    await app.waitFor("id:wf-configure-panel", { timeout: 5_000 });

    await app.press("id:wf-editor-save-template-btn");
    await app.waitFor("id:save-template-dialog", { timeout: 10_000 });
    await app.type("id:template-name-input", "Support Custom Tpl");
    await app.press("id:save-template-submit-btn");
    await app.waitUntil(() => !app.shows("id:save-template-dialog"), { timeout: 10_000 });

    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.press("id:wf-goal-templates");
    await app.waitFor("id:wf-chooser-templates-section", { timeout: 10_000 });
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

    // Slimmed sidebar omits top live status line and Running/Recent lists; Quick Runs only renders once presets exist
    expect(app.shows("id:sidebar-live-status")).toBe(false);
    expect(app.shows("id:side-running")).toBe(false);
    expect(app.shows("id:side-recent")).toBe(false);
    expect(app.shows("id:side-quick-runs")).toBe(false);

    await app.press("id:settings-add-preset-btn");
    await app.waitFor("id:quick-run-preset-dialog", { timeout: 10_000 });
    await app.type("id:preset-title-input", "Refund Fast Check");
    await app.press("id:preset-save-btn");
    await app.waitUntil(() => !app.shows("id:quick-run-preset-dialog"), { timeout: 10_000 });

    // Quick Runs renders collapsed by default once presets exist, and Customize switch hides/restores it live
    await app.waitFor("id:side-quick-runs", { timeout: 5_000 });
    await app.press("id:pref-sidebar-quickRuns");
    await app.waitUntil(() => !app.shows("id:side-quick-runs"), { timeout: 5_000 });
    await app.press("id:pref-sidebar-quickRuns");
    await app.waitFor("id:side-quick-runs", { timeout: 5_000 });

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    expect(app.shows("text:Refund Fast Check")).toBe(false);
    await app.press("id:side-quick-runs");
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
  "overview dashboard surfaces pending Needs me item, jumps to cancel run, and updates collapsed Usage & cost stats",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:overview-page", { timeout: 15_000 });
    await app.waitFor("id:overview-needs-me-section", { timeout: 10_000 });
    await app.waitFor("id:overview-since-last-visit-section", { timeout: 10_000 });
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-healthy-autoruns-section", { timeout: 10_000 });
    await app.waitFor("id:overview-usage-cost-section", { timeout: 10_000 });
    expect(app.shows("id:overview-kpi-strip")).toBe(false);

    await app.waitFor("id:sidebar-new-run-btn", { timeout: 10_000 });
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");
    await app.waitFor("id:approve-btn", { timeout: 20_000 });

    // Switch back to Overview while approval is pending and verify Needs me accordion + Sidebar live badge & Needs attention
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-needs-me-section", { timeout: 10_000 });
    await app.waitFor("id:nav-runs-live-badge", { timeout: 10_000 });
    await app.waitFor("id:side-approvals", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("crm.issue_refund")),
      { timeout: 10_000 },
    );

    // Needs me items start collapsed; expand accordion item -> click Open run to jump to waiting approval run
    expect(app.shows("id:approve-btn")).toBe(false);
    await app.press("id:overview-needs-me-accordion >> text:crm.issue_refund");
    await app.waitFor("id:approve-btn", { timeout: 10_000 });
    await app.press("text:Open run");
    await app.waitFor("id:cancel-run-btn", { timeout: 10_000 });
    await app.press("id:cancel-run-btn");

    await app.waitUntil(
      () => app.texts().some((t) => t === "Cancelled" || t === "已取消"),
      { timeout: 10_000 },
    );

    // Expand Usage & cost on Overview and verify recorded runs and model breakdown
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-usage-cost-toggle", { timeout: 10_000 });
    await app.press("id:overview-usage-cost-toggle");
    await app.waitFor("id:overview-kpi-runs", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("mock-smart")),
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
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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
    await app.waitFor("id:wf-insert-at-1", { timeout: 10_000 });
    expect(app.shows("id:wf-step-inspector")).toBe(false);

    // Clicking a step opens it in the right Configure inspector; clicking header returns to Workflow Settings
    await app.press("id:wf-step-node-fetch_data");
    await app.waitUntil(() => app.value("id:wf-step-id-input") === "fetch_data", {
      timeout: 5_000,
    });
    await app.press("id:wf-flow-header");
    await app.waitUntil(() => !app.shows("id:wf-step-inspector"), { timeout: 5_000 });
    await app.press("id:wf-step-node-fetch_data");
    await app.waitUntil(() => app.value("id:wf-step-id-input") === "fetch_data", {
      timeout: 5_000,
    });

    // Insert a tool step directly in the slot after `fetch_data` (index 1)
    await app.press("id:wf-insert-at-1");
    await app.waitFor("id:wf-insert-pick-tool", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-tool");
    await app.waitUntil(
      () => {
        const sid = app.value("id:wf-step-id-input");
        return Boolean(sid && sid !== "fetch_data");
      },
      { timeout: 10_000 },
    );
    const insertedToolId = app.value("id:wf-step-id-input")!;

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

    // Insert an LLM step right after `insertedToolId` (index 2)
    await app.press("id:wf-insert-at-2");
    await app.waitFor("id:wf-insert-pick-llm", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-llm");
    await app.waitUntil(
      () => {
        const sid = app.value("id:wf-step-id-input");
        return Boolean(sid && sid.startsWith("llm_"));
      },
      { timeout: 10_000 },
    );
    const insertedLlmId = app.value("id:wf-step-id-input")!;

    const texts = app.texts();
    const idxFetch = texts.indexOf("fetch_data");
    const idxTool = texts.indexOf(insertedToolId);
    const idxLlm = texts.indexOf(insertedLlmId);
    const idxAnalyze = texts.indexOf("analyze_intent");

    expect(idxFetch).toBeGreaterThanOrEqual(0);
    expect(idxTool).toBeGreaterThan(idxFetch);
    expect(idxLlm).toBeGreaterThan(idxTool);
    expect(idxAnalyze).toBeGreaterThan(idxLlm);
    expect(texts.some((t) => t.includes(`{{steps.${insertedToolId}.output}}`))).toBe(true);

    // Select Start node then switch back to inserted LLM step to test atomic ID rename
    await app.press("id:wf-node-start");
    await app.waitUntil(() => !app.shows("id:wf-step-inspector"), { timeout: 5_000 });
    await app.press(`id:wf-step-node-${insertedLlmId}`);
    await app.waitFor("id:wf-step-inspector", { timeout: 5_000 });

    await app.clear("id:wf-step-id-input");
    await app.type("id:wf-step-id-input", "check_messages_step");
    await app.waitFor("id:wf-inspector-rename-btn", { timeout: 5_000 });
    await app.press("id:wf-inspector-rename-btn");

    await app.waitFor("id:wf-step-node-check_messages_step", { timeout: 10_000 });
    await app.waitUntil(() => app.value("id:wf-step-id-input") === "check_messages_step", {
      timeout: 5_000,
    });
    expect(app.shows("id:wf-step-inspector")).toBe(true);
  },
  45_000,
);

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
  "creates scheduled script into scheduled-scripts.yaml + workflow, filters Auto-run, runs, and toggles schedule",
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.press("id:wf-goal-schedule");
    await app.waitFor("id:wf-chooser-schedule-section", { timeout: 10_000 });
    await app.press("id:wf-chooser-sched-5m");
    await app.clear("id:wf-chooser-sched-bash-cmd");
    await app.type("id:wf-chooser-sched-bash-cmd", 'echo "hello_from_schedule"');
    await app.type("id:wf-chooser-title-input", "hello_script");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });
    await app.waitFor("id:wf-flow-canvas-pane", { timeout: 10_000 });
    await app.press("id:nav-workflows");

    await app.waitFor("id:workflow-item-hello_script", { timeout: 10_000 });
    await app.waitFor("id:wf-autorun-hello_script", { timeout: 10_000 });
    await app.press("id:wf-dir-filter-autorun");
    await app.waitFor("id:workflow-item-hello_script", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("hello_script"))).toBe(true);

    await app.press("id:wf-quick-run-hello_script");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("hello_from_schedule")),
      { timeout: 15_000 },
    );

    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-dir-schedule-toggle-hello_script", { timeout: 10_000 });
    await app.press("id:wf-dir-schedule-toggle-hello_script");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Paused") || t.includes("已暂停")),
      { timeout: 10_000 },
    );
  },
  45_000,
);

test(
  "creates, auto-starts, streams logs, stops, and persists a background service under Tools & Connections",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-services", { timeout: 10_000 });
    await app.press("id:tools-tab-services");
    await app.waitFor("id:services-add-btn", { timeout: 10_000 });

    await app.press("id:services-add-btn");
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

    await app.press("id:tools-overflow-menu-btn");
    await app.waitFor("id:schedules-tab-yaml", { timeout: 10_000 });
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

    await app.waitFor("id:wf-insert-at-6", { timeout: 10_000 });
    await app.press("id:wf-insert-at-6");
    await app.waitFor("id:wf-insert-pick-end", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-end");

    await app.waitFor("id:wf-end-template-input", { timeout: 10_000 });
    await app.clear("id:wf-end-template-input");
    await app.type("id:wf-end-template-input", "Static reply: {{steps.prev.output}}");

    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-problems-badge"),
      { timeout: 10_000 },
    );
  },
  45_000,
);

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
    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });

    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: "---\nname: after_sale_qa\ndescription: Single prompt check\n---\n\nAnswer {{input.topic}} concisely.\n",
    });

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
    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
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
    await app.paste("id:wf-markdown-editor", { text: yamlWithBranchAndRetry });

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-problems-badge", { timeout: 10_000 });
    expect(app.shows("id:wf-diagnostics-banner")).toBe(false);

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

    // 3. Re-locate `handle_a` via "N problems" popover and apply inline quick fix beside Next/Terminal
    await app.press("id:wf-problems-badge");
    await app.waitFor("id:wf-problem-item-handle_a", { timeout: 10_000 });
    expect(app.shows("id:wf-view-in-source-btn")).toBe(false);
    await app.press("id:wf-problem-item-handle_a");
    await app.waitFor("id:wf-diag-step-next-fix-set_terminal", { timeout: 10_000 });
    await app.press("id:wf-diag-step-next-fix-set_terminal");
    await app.waitUntil(() => !app.shows("id:wf-diag-step-next-fix-set_terminal"), {
      timeout: 10_000,
    });

    // 4. Branch `"Then"` selector reads `End run` on `handle_a`, then switches to `Continue to done` and back to `End run`
    await app.press("id:wf-step-node-classify");
    await app.waitFor("id:wf-branch-then-0", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0");
    await app.waitFor("id:wf-branch-then-0-opt-done", { timeout: 10_000 });
    await app.press("id:wf-branch-then-0-opt-done");

    // Verify Markdown reflects `next: done` on `handle_a`
    await app.press("id:wf-view-source");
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

    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => (app.value("id:wf-markdown-editor") ?? "").includes("terminal: true"),
      { timeout: 10_000 },
    );

    // 5. Legacy `type: end` with `terminal: true` surfaces inline quick-fix button to strip disallowed field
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
    await app.paste("id:wf-markdown-editor", { text: yamlWithEndTerminal });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-problems-badge", { timeout: 10_000 });
    await app.press("id:wf-problems-badge");
    await app.waitUntil(
      () =>
        app.shows("id:wf-problem-item-finish") ||
        app.shows("id:wf-problem-item-workflow"),
      { timeout: 10_000 },
    );
    if (app.shows("id:wf-problem-item-finish")) {
      await app.press("id:wf-problem-item-finish");
      await app.waitFor("id:wf-diag-step-general-fix-remove_disallowed_fields", { timeout: 10_000 });
      await app.press("id:wf-diag-step-general-fix-remove_disallowed_fields");
    } else {
      await app.press("id:wf-problem-item-workflow >> nth=0");
      await app.waitFor("id:wf-diag-workflow-general-fix-remove_disallowed_fields", {
        timeout: 10_000,
      });
      await app.press("id:wf-diag-workflow-general-fix-remove_disallowed_fields");
    }
    await app.waitUntil(
      () =>
        !app.shows("id:wf-problems-badge") &&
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

    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:studio-run-workflow-btn", { timeout: 10_000 });
    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    await app.waitFor("id:side-approvals", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("Needs attention") || t.includes("待处理")),
    ).toBe(true);
    // Per ADR-0015 / DESIGN.md §4: pending runs now survive daemon restart, so the old restart-aborts notice is gone.
    expect(app.shows("id:approval-restart-notice")).toBe(false);
    expect(
      app
        .texts()
        .some(
          (t) =>
            t.includes("Restarting the engine aborts runs waiting for input/approval") ||
            t.includes("重启引擎会中止正在等待输入或审批的运行"),
        ),
    ).toBe(false);

    // Toggle editable approval arguments and approve cleanly
    await app.waitFor("id:approval-edit-args-toggle", { timeout: 10_000 });
    await app.press("id:approval-edit-args-toggle");
    await app.press("id:approve-btn");
    await app.waitUntil(() => !app.shows("id:approve-btn"), { timeout: 20_000 });

    // 2. In Workflows visual builder, insert a `type: input` step via "+" picker and verify form_schema Basic editor
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-insert-at-5", { timeout: 10_000 });
    await app.press("id:wf-insert-at-5");
    await app.waitFor("id:wf-insert-pick-input", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-input");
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", wfName);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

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

    // 2. Click "Save as test" on finished run detail and open Tests tab
    await app.waitFor("id:run-save-test-btn", { timeout: 10_000 });
    await app.press("id:run-save-test-btn");
    await app.waitFor("id:saved-test-case-banner", { timeout: 10_000 });
    await app.waitFor("id:open-saved-test-btn", { timeout: 10_000 });
    await app.press("id:open-saved-test-btn");

    // 3. Verify WorkflowsPage top-level Tests tab opens with the exported test case
    await app.waitFor("id:wf-tests-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-top-tab-tests", { timeout: 10_000 });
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

    // 5. Manual "Run tests" button and returning to Flow Debug pane work cleanly
    await app.waitFor("id:wf-run-tests-btn", { timeout: 10_000 });
    await app.press("id:wf-run-tests-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Passed" || t === "通过"),
      { timeout: 15_000 },
    );
    await app.press("id:wf-top-tab-flow");
    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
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

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-engine", { timeout: 10_000 });
    await app.press("id:settings-tab-engine");
    await app.waitFor("id:settings-engine-network-card", { timeout: 10_000 });
    await app.waitFor("id:sandbox-allowed-hosts-input", { timeout: 10_000 });

    // 1. Save workspace-wide sandbox HTTP allowlist in Settings -> Engine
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
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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

    // Filter Tools list to Custom only so MCP tools and MCP server cards are hidden
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:tools-filter-custom", { timeout: 10_000 });
    await app.press("id:tools-filter-custom");
    await app.waitUntil(() => !app.shows("id:tool-row-crm.issue_refund"), { timeout: 10_000 });

    // Switch to From MCP source filter inside Tools and verify MCP server row expansion
    await app.press("id:tools-filter-mcp");
    await app.waitFor("id:mcp-row-crm", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("4 tools") || t.includes("4 个工具")),
      { timeout: 10_000 },
    );
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Used in 2") || t.includes("2 个工作流使用")),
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
    expect(app.texts().some((t) => t === "In use" || t === "已使用")).toBe(true);

    // Clicking Test jumps directly into the tool tester inside Tools
    await app.press("id:mcp-inspect-tool-crm.issue_refund");
    await app.waitFor("id:tool-row-crm.issue_refund", { timeout: 10_000 });
    await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });

    // Collapse crm MCP server row again
    await app.press("id:mcp-row-crm");
    await app.waitUntil(() => !app.shows("id:mcp-tools-panel-crm"), { timeout: 10_000 });
  },
  45_000,
);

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

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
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
    await app.paste("id:wf-markdown-editor", { text: invalidWorkflow });

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-problems-badge", { timeout: 10_000 });
    expect(app.shows("id:wf-diagnostics-banner")).toBe(false);
    await app.waitFor("id:wf-step-err-badge-bad_eval", { timeout: 10_000 });
    await app.waitFor("id:wf-step-diag-preview-bad_eval", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("unregistered_model_xyz"))).toBe(true);

    // Open "N problems" popover: shows `#2 bad_eval` diagnostic without offering "View in source"
    await app.press("id:wf-problems-badge");
    await app.waitFor("id:wf-problem-item-bad_eval", { timeout: 10_000 });
    expect(app.shows("id:wf-view-in-source-btn")).toBe(false);
    expect(
      app
        .texts()
        .some((t) => t.includes("#2") && t.includes("bad_eval")) &&
        app.texts().some((t) => t.includes("unregistered_model_xyz")),
    ).toBe(true);

    // Pressing the problem item jumps Configure straight to step #2 (`bad_eval`) with inline field callout & quick fix
    expect(app.shows("id:wf-step-inspector")).toBe(false);
    await app.press("id:wf-problem-item-bad_eval");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });
    expect(app.value("id:wf-step-id-input")).toBe("bad_eval");
    await app.waitFor("id:wf-diag-step-general", { timeout: 10_000 });
    await app.waitFor("id:wf-diag-step-model", { timeout: 10_000 });
    await app.waitFor("id:wf-diag-step-model-fix-open_model_settings", { timeout: 10_000 });
  },
  45_000,
);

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
  "persists session filters and overview range across app reopen via preferences.yaml",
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
    await app1.press("id:sessions-origin-schedule");
    await app1.waitUntil(
      () =>
        app1.texts().some(
          (t) =>
            t === "No runs yet" ||
            t === "暂无运行记录" ||
            t === "No matching runs" ||
            t === "未找到匹配的运行记录",
        ),
      { timeout: 10_000 },
    );

    await app1.press("id:nav-settings");
    await app1.waitFor("id:pref-reduce-transparency-switch", { timeout: 10_000 });
    expect(app1.accessibility("id:pref-reduce-transparency-switch")?.checked).toBe("false");
    expect(app1.accessibility("id:pref-high-contrast-switch")?.checked).toBe("false");
    await app1.press("id:pref-reduce-transparency-switch");
    await app1.press("id:pref-high-contrast-switch");
    await app1.waitUntil(
      () =>
        app1.accessibility("id:pref-reduce-transparency-switch")?.checked === "true" &&
        app1.accessibility("id:pref-high-contrast-switch")?.checked === "true",
      { timeout: 5_000 },
    );

    await app1.press("id:nav-overview");
    await app1.waitFor("id:overview-range-30d", { timeout: 10_000 });
    await app1.waitFor("id:overview-scope-all", { timeout: 10_000 });
    expect(app1.accessibility("id:overview-scope-all")?.selected).toBe(true);
    await app1.press("id:overview-scope-workspace");
    await app1.waitUntil(
      () => app1.accessibility("id:overview-scope-workspace")?.selected === true,
      { timeout: 5_000 },
    );
    await app1.press("id:overview-range-30d");

    await app1.wait(250);
    app1.dispose();

    const app2 = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app2.waitFor("id:nav-settings", { timeout: 15_000 });
    await app2.press("id:nav-settings");
    await app2.waitFor("id:pref-reduce-transparency-switch", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        app2.accessibility("id:pref-reduce-transparency-switch")?.checked === "true" &&
        app2.accessibility("id:pref-high-contrast-switch")?.checked === "true",
      { timeout: 10_000 },
    );
    await app2.waitFor("id:settings-tab-engine", { timeout: 10_000 });
    await app2.press("id:settings-tab-engine");
    await app2.waitUntil(
      () => app2.texts().some((t) => t.includes("preferences.yaml")),
      { timeout: 10_000 },
    );

    await app2.press("id:nav-sessions");
    await app2.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        app2.texts().some(
          (t) =>
            t === "No runs yet" ||
            t === "暂无运行记录" ||
            t === "No matching runs" ||
            t === "未找到匹配的运行记录",
        ),
      { timeout: 10_000 },
    );

    await app2.press("id:nav-overview");
    await app2.waitFor("id:overview-scope-workspace", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        app2.accessibility("id:overview-scope-workspace")?.selected === true &&
        app2.accessibility("id:overview-range-30d")?.selected === true,
      { timeout: 10_000 },
    );

    await app2.press("id:nav-settings");
    await app2.waitFor("id:settings-tab-customize", { timeout: 10_000 });
    await app2.press("id:settings-tab-customize");
    await app2.waitFor("id:pref-reset-btn", { timeout: 10_000 });
    await app2.press("id:pref-reset-btn");
    await app2.wait(250);

    await app2.press("id:settings-tab-general");
    await app2.waitFor("id:pref-reduce-transparency-switch", { timeout: 10_000 });
    expect(app2.accessibility("id:pref-reduce-transparency-switch")?.checked).toBe("false");
    expect(app2.accessibility("id:pref-high-contrast-switch")?.checked).toBe("false");

    await app2.press("id:nav-overview");
    await app2.waitFor("id:overview-scope-all", { timeout: 10_000 });
    await app2.waitUntil(
      () =>
        app2.accessibility("id:overview-scope-all")?.selected === true &&
        app2.accessibility("id:overview-range-7d")?.selected === true,
      { timeout: 10_000 },
    );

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

    // ModalDialog & CommandPalette symmetric enter + delayed-unmount exit and query reset
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:new-run-dialog", { timeout: 10_000 });
    await app.keyboard.press("escape");
    await app.waitFor("id:new-run-dialog", { state: "gone", timeout: 10_000 });

    await app.press("id:sidebar-search-btn");
    await app.waitFor("id:command-palette-dialog", { timeout: 10_000 });
    await app.type("id:command-palette-dialog", "Background Services");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "Go to Auto-run Workflows"),
      { timeout: 5_000 },
    );
    await app.press("id:command-palette-backdrop", { position: { x: 12, y: 12 } });
    await app.waitFor("id:command-palette-dialog", { state: "gone", timeout: 10_000 });

    await app.press("id:sidebar-search-btn");
    await app.waitFor("id:command-palette-dialog", { timeout: 10_000 });
    await app.waitFor("text:Go to Auto-run Workflows", { timeout: 5_000 });
    await app.keyboard.press("escape");
    await app.waitFor("id:command-palette-dialog", { state: "gone", timeout: 10_000 });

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

    // Gallery reduced-transparency preview switch toggles opaque fallback cleanly
    await app.waitFor("id:gallery-reduced-transparency-switch", { timeout: 10_000 });
    expect(app.texts().some((t) => t === "blur(24px) saturate(180%)")).toBe(true);
    await app.press("id:gallery-reduced-transparency-switch");
    await app.waitUntil(
      () => app.texts().some((t) => t === "opaque fallback" || t === "实色降级"),
      { timeout: 5_000 },
    );
    await app.press("id:gallery-reduced-transparency-switch");
    await app.waitUntil(
      () => app.texts().some((t) => t === "blur(24px) saturate(180%)"),
      { timeout: 5_000 },
    );
  },
  30_000,
);

test(
  "Tools & Connections 3-tab workbench, source filters, read-only Built-in group, and Generate editor types",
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
    await app.waitFor("id:tools-filter-all", { timeout: 10_000 });
    expect(app.shows("id:tools-tab-tools")).toBe(true);
    expect(app.shows("id:tools-tab-connections")).toBe(true);
    expect(app.shows("id:tools-tab-services")).toBe(true);
    expect(app.shows("id:tools-tab-mcp")).toBe(false);
    expect(app.shows("id:tools-tab-network")).toBe(false);
    expect(app.shows("id:tools-filter-builtin")).toBe(true);
    expect(app.shows("id:tools-filter-custom")).toBe(true);
    expect(app.shows("id:tools-filter-connection")).toBe(true);
    expect(app.shows("id:tools-filter-mcp")).toBe(true);
    await app.waitFor("id:tool-row-query_order_db", { timeout: 10_000 });
    expect(app.texts().some((t) => t.startsWith("Used in ") || t.includes("个工作流使用"))).toBe(
      true,
    );
    await app.waitFor("id:tools-builtin-group", { timeout: 10_000 });
    await app.waitFor("id:tool-row-builtin.calc", { timeout: 10_000 });
    await app.waitFor("id:tool-row-builtin.now", { timeout: 10_000 });
    expect(app.shows("id:edit-tool-builtin.calc")).toBe(false);
    expect(app.shows("id:delete-tool-builtin.calc")).toBe(false);

    await app.press("id:tools-filter-custom");
    await app.waitUntil(() => !app.shows("id:tool-row-builtin.now"), { timeout: 10_000 });

    await app.press("id:tools-filter-builtin");
    await app.waitFor("id:tools-builtin-group", { timeout: 10_000 });
    await app.waitFor("id:tool-row-builtin.calc", { timeout: 10_000 });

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
    await app.waitFor("id:tools-tab-connections", { timeout: 10_000 });
    await app.press("id:tools-tab-connections");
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
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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
    await app.press("id:add-tool-source-btn");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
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

    // 2. Configure workspace timezone, week_start & default_token_budget in SettingsPage -> Workspaces
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:workspace-time-settings", { timeout: 10_000 });
    await app.waitFor("id:workspace-budget-settings", { timeout: 10_000 });
    expect(app.value("id:ws-budget-max-tokens-input")).toBe("2000000");
    expect(app.value("id:ws-budget-max-run-tokens-input")).toBe("300000");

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

    // Update default token budget and persist via ws-budget-save-btn
    await app.clear("id:ws-budget-max-run-tokens-input");
    await app.type("id:ws-budget-max-run-tokens-input", "450000");
    await app.press("id:ws-budget-save-btn");
    await app.waitUntil(
      () => app.value("id:ws-budget-max-run-tokens-input") === "450000",
      { timeout: 10_000 },
    );

    // Switch away and back to confirm persisted state
    await app.press("id:settings-tab-general");
    await app.waitFor("id:lang-zh", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");
    await app.waitFor("id:ws-timezone-input", { timeout: 10_000 });
    expect(app.value("id:ws-timezone-input")).toBe("Asia/Tokyo");
    expect(app.value("id:ws-budget-max-run-tokens-input")).toBe("450000");
  },
  45_000,
);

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
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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

    // 4. Start node Basic allowed_actors + Webhook actor + Subworkflow actor UI
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-node-start", { timeout: 10_000 });
    await app.press("id:wf-node-start");
    await app.waitFor("id:wf-allowed-actors-editor", { timeout: 10_000 });
    expect(app.shows("id:wf-allowed-actor-chip-all")).toBe(true);
    expect(app.shows("id:wf-allowed-actor-chip-system__")).toBe(true);
    expect(app.texts().includes("group:*")).toBe(false);
    expect(app.texts().includes("user:*")).toBe(false);
    await app.waitFor("id:wf-allowed-actor-chip-group_support_team", { timeout: 10_000 });
    await app.press("id:wf-allowed-actor-chip-group_support_team");
    await app.type("id:wf-allowed-actors-input", "user:charlie");
    await app.press("id:wf-allowed-actors-add-btn");

    await app.waitFor("id:wf-trigger-add-webhook", { timeout: 10_000 });
    await app.press("id:wf-trigger-add-webhook");
    await app.waitFor("id:wf-trigger-actor-id-0", { timeout: 10_000 });
    await app.type("id:wf-trigger-actor-id-0", "webhook:zendesk");
    await app.type("id:wf-trigger-actor-dn-0", "Zendesk Bot");

    await app.press("id:wf-insert-at-6");
    await app.waitFor("id:wf-insert-pick-workflow", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-workflow");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    if (!app.shows("id:step-subwf-actor-id")) {
      await app.press("id:wf-step-advanced");
      await app.waitFor("id:step-subwf-actor-id", { timeout: 10_000 });
    }
    await app.type("id:step-subwf-actor-id", "user:bob");
    await app.type("id:step-subwf-actor-display-name", "Bob");

    await app.press("id:wf-view-source");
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "sql_preview_qa");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: sql_preview_qa",
        "model: mock-smart",
        'allowed_actors: ["group:support_team"]',
        'steps: [{ id: run_sql, type: tool, tool: qa_orders.query, args: { sql: "SELECT order_id, total_cents FROM orders ORDER BY order_id" } }]',
        "---",
        "",
        "SQL preview check.",
      ].join("\n"),
    });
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
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: sql_preview_qa",
        "model: mock-smart",
        'allowed_actors: ["group:support_team"]',
        'steps: [{ id: run_bad_sql, type: tool, tool: qa_orders.query, args: { sql: "SELECT order_id, secret_note FROM orders" } }]',
        "---",
        "",
        "SQL rejection check.",
      ].join("\n"),
    });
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
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });

    // Workflow model selector (when no workspace default is set) & step inspector exclude embedding model
    if (app.shows("id:wf-chooser-model-select")) {
      await app.press("id:wf-chooser-model-select");
      await app.waitUntil(() => app.texts().some((t) => t.includes("mock-smart")), { timeout: 5_000 });
      expect(app.texts().some((t) => t.includes("embed-mock"))).toBe(false);
      await app.keyboard.press("escape");
    }

    await app.press("id:wf-goal-data");
    await app.waitFor("id:wf-goal-data-qa", { timeout: 10_000 });
    await app.waitFor("id:data-qa-wizard-section", { timeout: 10_000 });
    await app.waitFor("id:wizard-kb-conn-docs_kb", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "wizard_kb_qa");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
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

    // Switch to Visual Configure -> inspect answer step -> LlmStepSection Advanced shows citations selector + excludes embed-mock
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-panel-mode-configure", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-configure");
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
    await dismissVisibleToasts(app);
    await app.press("id:wf-step-model-select");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mock-smart")), { timeout: 5_000 });
    expect(app.texts().some((t) => t.includes("embed-mock"))).toBe(false);
    await app.keyboard.press("escape");
  },
  90_000,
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

    // 1. Verify non-conversation workflow shows disabled empty state in Debug › Chat, and builder edits serialize conversation fields
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", builderWfName);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-debug-mode-chat", { timeout: 10_000 });
    await app.press("id:wf-debug-mode-chat");
    await app.waitFor("id:wf-debug-enable-conversation-btn", { timeout: 10_000 });
    expect(app.shows("id:wf-chat-turns-list")).toBe(false);

    await app.press("id:wf-debug-enable-conversation-btn");
    await app.waitFor("id:wf-settings-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-setting-conversation-enabled")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-setting-conversation-enabled", { timeout: 10_000 });
    }
    await app.press("id:wf-setting-conversation-enabled");
    await app.waitFor("id:wf-setting-conversation-ttl", { timeout: 10_000 });
    await app.clear("id:wf-setting-conversation-ttl");
    await app.type("id:wf-setting-conversation-ttl", "6h");

    await app.press("id:wf-node-start");
    await app.waitFor("id:wf-trigger-add-webhook", { timeout: 10_000 });
    await app.press("id:wf-trigger-add-webhook");
    await app.waitFor("id:wf-trigger-conversation-key-0", { timeout: 10_000 });
    await app.type("id:wf-trigger-conversation-key-0", "hook:{{body.user_id}}");

    await app.press("id:wf-insert-at-1");
    await app.waitFor("id:wf-insert-pick-workflow", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-workflow");
    await app.waitFor("id:wf-step-advanced", { timeout: 10_000 });
    if (!app.shows("id:step-subwf-conversation-key")) {
      await app.press("id:wf-step-advanced");
      await app.waitFor("id:step-subwf-conversation-key", { timeout: 10_000 });
    }
    await app.type("id:step-subwf-conversation-key", "{{item.chat_id}}:{{item.sender}}");

    await app.press("id:wf-view-source");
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", chatWfName);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-panel-mode-configure", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-configure");
    await app.waitFor("id:wf-settings-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-setting-conversation-enabled")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-setting-conversation-enabled", { timeout: 10_000 });
    }
    await app.press("id:wf-setting-conversation-enabled");
    await app.waitFor("id:save-workflow-btn", { timeout: 10_000 });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    // 3. Switch to Debug › Chat after workflow declares `conversation:`
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:wf-debug-mode-chat", { timeout: 10_000 });
    await app.press("id:wf-debug-mode-chat");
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
    await dismissVisibleToasts(app);
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-0", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("First multi-turn question")),
      { timeout: 15_000 },
    );

    // Send Turn 2
    await app.type("id:wf-chat-input", "Second follow-up question");
    await dismissVisibleToasts(app);
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-1", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Second follow-up question")),
      { timeout: 15_000 },
    );

    // Wait for Turn 1 & Turn 2 completion + Save as test case -> auto-navigates to top-level Tests tab
    await app.waitFor("id:wf-chat-save-test-0", { timeout: 15_000 });
    await app.waitUntil(
      () =>
        !app.texts().some(
          (t) => t === "Running" || t === "运行中" || t === "Queued" || t === "排队中",
        ),
      { timeout: 15_000 },
    );
    expect(app.shows("id:wf-chat-add-eval-0")).toBe(true);
    await app.press("id:wf-chat-save-test-0");
    await app.waitFor("id:wf-tests-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-tests-highlighted-banner", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("from run ")),
      { timeout: 10_000 },
    );

    // Return to Flow Debug Chat and open Turn 2 trace in SessionsPage
    await app.press("id:wf-top-tab-flow");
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

    // 5. Return to Workflows Debug Chat mode and test "New conversation" reset
    await app.press("id:nav-workflows");
    await app.waitFor(`id:workflow-item-${chatWfName}`, { timeout: 10_000 });
    await app.press(`id:workflow-item-${chatWfName}`);
    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:wf-debug-mode-chat", { timeout: 10_000 });
    await app.press("id:wf-debug-mode-chat");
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

    // Prior conversation remains intact on disk and reloads when switching back to `initialConvKey`
    const persistedConv = JSON.parse(
      await MarkletNative.request(
        "GET",
        `/api/v1/workspaces/starter/workflows/${encodeURIComponent(chatWfName)}/conversations/${encodeURIComponent(initialConvKey)}`,
        undefined,
      ),
    ) as { turns?: unknown[] };
    expect((persistedConv.turns ?? []).length).toBe(2);
    await app.clear("id:wf-chat-conversation-key");
    await app.type("id:wf-chat-conversation-key", initialConvKey);
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("First multi-turn question")),
      { timeout: 10_000 },
    );
  },
  90_000,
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
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", wfName);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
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
    });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    // Send a multi-turn chat message and click enabled "Add to Eval Suite" (auto-navigates to Evals tab)
    await app.waitFor("id:wf-debug-mode-chat", { timeout: 15_000 });
    await app.press("id:wf-debug-mode-chat");
    await app.waitFor("id:wf-chat-input", { timeout: 10_000 });
    await app.type("id:wf-chat-input", "When does VIP refund arrive?");
    await dismissVisibleToasts(app);
    await app.press("id:wf-chat-send-btn");
    await app.waitFor("id:wf-chat-turn-0", { timeout: 15_000 });
    await app.waitFor("id:wf-chat-add-eval-0", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("处理完成")),
      { timeout: 15_000 },
    );
    await app.press("id:wf-chat-add-eval-0");
    await app.waitUntil(
      () => app.shows("id:wf-evals-panel") || app.shows("id:wf-chat-open-evals-0"),
      { timeout: 15_000 },
    );
    if (!app.shows("id:wf-evals-panel") && app.shows("id:wf-chat-open-evals-0")) {
      await app.press("id:wf-chat-open-evals-0");
    }

    // 3. Inside top-level "Evals" tab -> run Run 1 (pass, New) -> break workflow citations in Source -> run Run 2 (fail, Regression!)
    await app.waitFor("id:wf-evals-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-run-evals-btn", { timeout: 10_000 });
    await app.press("id:wf-run-evals-btn");
    await app.waitFor("id:wf-eval-pass-rate", { timeout: 20_000 });
    expect(app.texts().some((t) => t.includes("100%"))).toBe(true);
    expect(app.texts().some((t) => t === "New" || t === "新增")).toBe(true);

    // Switch back to Flow Source tab to update workflow to require citations without searching so Run 2 fails -> Regression badge
    await app.press("id:wf-top-tab-flow");
    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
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
    });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );
    await app.press("id:wf-top-tab-evals");
    await app.waitFor("id:wf-run-evals-btn", { timeout: 10_000 });
    await app.press("id:wf-run-evals-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("0%")) && app.texts().some((t) => t === "Regression" || t === "回归"),
      { timeout: 25_000 },
    );

    // 4. Confirm debug/eval runs stay isolated from Knowledge Gaps, then trigger a normal manual run and submit 👎 Feedback
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    expect(app.shows("id:overview-gap-card-0")).toBe(false);
    expect(app.shows("id:overview-quality-unresolved-badge")).toBe(false);
    expect(app.shows("id:nav-overview-feedback-badge")).toBe(false);

    // Run wfName as a normal manual run via NewRunDialog (confirming Session Group ID is retired)
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:new-run-workflow-select", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Session Group ID"))).toBe(false);
    await app.press("id:new-run-workflow-select");
    await app.waitFor(`text:${wfName} — Trigger citation_missing regression on second eval run`, { timeout: 5_000 });
    await app.press(`text:${wfName} — Trigger citation_missing regression on second eval run`);
    await app.press("id:modal-start-run-btn");
    await app.waitFor("id:run-feedback-down-btn", { timeout: 15_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "VIP refunds settle within 1-3 business days.");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:run-feedback-list", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("VIP refunds settle within 1-3 business days.")),
      { timeout: 10_000 },
    );

    // Unresolved negative feedback badge lives in Overview's Quality header (no longer on Sidebar Overview row)
    expect(app.shows("id:nav-overview-feedback-badge")).toBe(false);
    await app.press("id:nav-overview");

    // 5. Overview "Feedback & knowledge gaps" + Add to Eval Suite + KB Write Modal + verification of resolved feedback
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-quality-unresolved-badge", { timeout: 10_000 });
    await app.waitFor("id:overview-gap-card-0", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("When will my refund arrive?"))).toBe(true);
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
      () => !app.shows("id:overview-quality-unresolved-badge"),
      { timeout: 15_000 },
    );

    // 6. Verify Dismiss workflow on a fresh second negative feedback item (wfName remains selected in NewRunDialog)
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");
    await app.waitFor("id:run-feedback-down-btn", { timeout: 15_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "Duplicate SLA feedback to dismiss");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:run-feedback-list", { timeout: 15_000 });
    await app.press("id:nav-overview");
    await app.waitFor("id:overview-quality-unresolved-badge", { timeout: 15_000 });
    await app.waitFor("id:overview-gap-dismiss-0", { timeout: 10_000 });
    await app.press("id:overview-gap-dismiss-0");
    await app.waitUntil(
      () =>
        !app.shows("id:overview-gap-dismiss-0") &&
        !app.shows("id:overview-gap-card-0") &&
        !app.shows("id:overview-quality-unresolved-badge") &&
        app
          .texts()
          .some(
            (t) =>
              t.includes("Dismissed knowledge gap") || t.includes("已忽略该知识缺口"),
          ),
      { timeout: 15_000 },
    );
    await app.waitFor("id:overview-knowledge-gaps-empty", { timeout: 5_000 });
  },
  90_000,
);

test(
  "Phase 10 Wave 1: 4-item nav, CommandPalette routing, Workflows Auto-run & titles, Tools 3 tabs, crashed service alert, Overview ordering, and retired Session IDs",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    // 1. Slim 4-item navigation & no Schedules section / removed sidebar lists
    await app.waitFor("id:nav-overview", { timeout: 15_000 });
    expect(app.shows("id:nav-sessions")).toBe(true);
    expect(app.shows("id:nav-workflows")).toBe(true);
    expect(app.shows("id:nav-tools")).toBe(true);
    expect(app.shows("id:nav-schedules")).toBe(false);
    expect(app.shows("id:sidebar-live-status")).toBe(false);
    expect(app.shows("id:side-running")).toBe(false);
    expect(app.shows("id:side-recent")).toBe(false);
    expect(app.shows("id:sidebar-theme-btn")).toBe(false);
    expect(app.shows("id:sidebar-lang-btn")).toBe(false);
    expect(app.shows("id:overview-service-alert")).toBe(false);

    // 2. Footer Engine indicator navigates directly to Settings -> Engine with SandboxNetworkCard
    await app.press("id:sidebar-engine-status");
    await app.waitFor("id:settings-engine-network-card", { timeout: 10_000 });

    // 3. Retired Session ID inputs in NewRunDialog
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:new-run-dialog", { timeout: 10_000 });
    expect(app.texts().some((t) => /session/i.test(t))).toBe(false);
    await app.keyboard.press("escape");
    await app.waitUntil(() => !app.shows("id:new-run-dialog"), { timeout: 5_000 });

    // 4. Workflow with Chinese title + schedule + webhook renders title & Auto-run chips in Workflows directory
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "autorun_title_demo");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    // Verify retired Session ID input in WorkflowRunAndTestsPane & Chat copy
    expect(app.texts().some((t) => t.includes("Session ID"))).toBe(false);
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: autorun_title_demo",
        "title: 售后工单自动分流",
        "model: mock-smart",
        'schedule: { expression: "every 10m", enabled: true }',
        'triggers: [{ id: "hook_1", type: "webhook", enabled: true }]',
        "conversation: { max_turns: 5 }",
        "---",
        "",
        "Handle {{input.question}}",
      ].join("\n"),
    });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    await app.waitFor("id:wf-debug-mode-chat", { timeout: 10_000 });
    await app.press("id:wf-debug-mode-chat");
    await app.waitFor("id:wf-chat-new-conversation", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("新会话") || t.includes("会话键"))).toBe(false);

    // 5. CommandPalette routing: service -> Tools & Connections › Background Services; schedule -> Workflows (Auto-run)
    await app.press("id:sidebar-search-btn");
    await app.waitFor("text:Go to Background Services", { timeout: 10_000 });
    await app.press("text:Go to Background Services");
    await app.waitFor("id:services-add-btn", { timeout: 10_000 });
    expect(app.shows("id:tools-tab-connections")).toBe(true);
    expect(app.shows("id:tools-tab-tools")).toBe(true);
    expect(app.shows("id:tools-tab-services")).toBe(true);

    // Create a crashing background service -> verify top alert + author-centric Overview ordering
    await app.press("id:services-add-btn");
    await app.waitFor("id:service-id-input", { timeout: 10_000 });
    await app.type("id:service-id-input", "failing_worker");
    await app.type("id:service-command-input", "exit 1");
    await app.press("id:service-save-btn");
    await app.waitUntil(() => !app.shows("id:service-editor-dialog"), { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Crashed" || t === "异常退出"),
      { timeout: 15_000 },
    );

    // CommandPalette -> Auto-run Workflows shows title + Auto-run chips
    await app.press("id:sidebar-search-btn");
    await app.waitFor("text:Go to Auto-run Workflows", { timeout: 10_000 });
    await app.press("text:Go to Auto-run Workflows");
    await app.waitFor("id:wf-dir-filter-autorun", { timeout: 10_000 });
    await app.waitFor("id:wf-autorun-autorun_title_demo", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("售后工单自动分流"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Webhook"))).toBe(true);

    // Trigger a pending approval so Needs me renders alongside crashed service alert on Overview
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");
    await app.waitFor("id:approve-btn", { timeout: 20_000 });

    await app.press("id:nav-overview");
    await app.waitFor("id:overview-service-alert", { timeout: 15_000 });
    await app.waitFor("id:overview-needs-me-section", { timeout: 10_000 });
    await app.waitFor("id:overview-since-last-visit-section", { timeout: 10_000 });
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-healthy-autoruns-section", { timeout: 10_000 });
    await app.waitFor("id:overview-usage-cost-section", { timeout: 10_000 });

    // Collapsed Usage & cost hides overview-kpi-strip until toggled
    expect(app.shows("id:overview-kpi-strip")).toBe(false);
    const alertBox = app.layout("id:overview-service-alert");
    const needsMeBox = app.layout("id:overview-needs-me-section");
    const sinceBox = app.layout("id:overview-since-last-visit-section");
    const qualityBox = app.layout("id:overview-knowledge-gaps-section");
    const healthyBox = app.layout("id:overview-healthy-autoruns-section");
    const usageBox = app.layout("id:overview-usage-cost-section");
    expect(alertBox).not.toBeNull();
    expect(needsMeBox).not.toBeNull();
    expect(sinceBox).not.toBeNull();
    expect(qualityBox).not.toBeNull();
    expect(healthyBox).not.toBeNull();
    expect(usageBox).not.toBeNull();
    expect(alertBox!.y).toBeLessThan(needsMeBox!.y);
    expect(needsMeBox!.y).toBeLessThan(sinceBox!.y);
    expect(sinceBox!.y).toBeLessThan(qualityBox!.y);
    expect(qualityBox!.y).toBeLessThan(healthyBox!.y);
    expect(healthyBox!.y).toBeLessThan(usageBox!.y);

    // Clicking Manage on crashed service alert jumps directly to Tools -> Background Services
    await app.press("id:overview-manage-services-btn");
    await app.waitFor("id:service-row-failing_worker", { timeout: 10_000 });
  },
  60_000,
);

test(
  "Phase 10 Wave 2: Flow canvas layout, '+' searchable picker, Debug overlay & StepDebugInspector, and Flow | Tests | Evals top tabs",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");

    // 1. Two-column Flow layout + Top tabs (Flow | Tests | Evals) & Visual | Source (no Split view)
    await app.waitFor("id:wf-flow-canvas-pane", { timeout: 10_000 });
    expect(app.shows("id:wf-flow-header")).toBe(true);
    expect(app.shows("id:wf-node-start")).toBe(true);
    expect(app.shows("id:wf-node-output")).toBe(true);
    expect(app.shows("id:wf-configure-panel")).toBe(true);
    expect(app.shows("id:wf-panel-mode-configure")).toBe(true);
    expect(app.shows("id:wf-panel-mode-debug")).toBe(true);
    expect(app.shows("id:wf-top-tab-flow")).toBe(true);
    expect(app.shows("id:wf-top-tab-tests")).toBe(true);
    expect(app.shows("id:wf-top-tab-evals")).toBe(true);
    expect(app.shows("id:wf-view-visual")).toBe(true);
    expect(app.shows("id:wf-view-source")).toBe(true);
    expect(app.shows("id:wf-view-split")).toBe(false);

    // 2. Selection mapping in Configure: Start & Output nodes
    await app.press("id:wf-node-start");
    await app.waitFor("id:wf-start-inspector", { timeout: 10_000 });
    expect(app.shows("id:wf-triggers-section")).toBe(true);
    expect(app.shows("id:wf-allowed-actors-editor")).toBe(true);

    await app.press("id:wf-node-output");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Output · Contract") || t.includes("输出节点 · 输出契约")),
      { timeout: 10_000 },
    );

    // 3. Switch to Debug mode -> run -> inspect executed step on left flow -> StepDebugInspector -> Back to Configure -> Save as Test -> Tests highlight
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:studio-run-workflow-btn", { timeout: 10_000 });
    await app.press("id:studio-run-workflow-btn");
    await app.waitFor("id:approve-btn", { timeout: 20_000 });

    // Left flow overlays live status badge while waiting for approval; clicking `fetch_data` opens StepDebugInspector
    await app.press("id:wf-step-node-fetch_data");
    await app.waitFor("id:wf-step-debug-inspector", { timeout: 10_000 });
    await app.waitFor("id:wf-debug-back-to-configure", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("query_order_db")),
      { timeout: 10_000 },
    );

    // Back to Configure jumps straight to Configure panel for that step
    await app.press("id:wf-debug-back-to-configure");
    await app.waitFor("id:wf-configure-panel", { timeout: 10_000 });
    expect(app.value("id:wf-step-id-input")).toBe("fetch_data");

    // Return to Debug summary, approve, and click "Save as Test" -> navigates to top-level Tests tab + highlights new case
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:approve-btn", { timeout: 10_000 });
    await app.press("id:approve-btn");
    await app.waitFor("id:wf-debug-save-test-btn", { timeout: 20_000 });
    await app.press("id:wf-debug-save-test-btn");
    await app.waitFor("id:wf-tests-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-tests-highlighted-banner", { timeout: 10_000 });

    // Switch top-level Evals tab -> back to Flow
    await app.press("id:wf-top-tab-evals");
    await app.waitFor("id:wf-evals-panel", { timeout: 10_000 });
    await app.press("id:wf-top-tab-flow");
    await app.waitFor("id:wf-flow-canvas-pane", { timeout: 10_000 });

    // 4. Unified "+" insertion button opens searchable Popover with Actions, Tools, Controls & Common Patterns ("Loop evaluate")
    await app.press("id:wf-insert-at-6");
    await app.waitFor("id:wf-insert-search-6", { timeout: 5_000 });
    expect(app.shows("id:wf-insert-pick-llm")).toBe(true);
    expect(app.shows("id:wf-insert-pick-branch")).toBe(true);
    expect(app.shows("id:wf-insert-pick-end")).toBe(true);
    expect(app.shows("id:wf-insert-pick-pattern-loop-eval")).toBe(true);

    await app.type("id:wf-insert-search-6", "loop");
    await app.waitFor("id:wf-insert-pick-pattern-loop-eval", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-pattern-loop-eval");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Evaluate progress") || t.includes("评估当前进展")),
      { timeout: 10_000 },
    );
  },
  90_000,
);

test(
  "Phase 10 Wave 2: Inline field diagnostics, quick fixes, 'N problems' popover, Source syntax fallback, and Debug run guard",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "p3_diag_demo");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    // 1. Seed a workflow with Start (INVALID_SCHEDULE) + Step (UNKNOWN_STEP_MODEL) errors
    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: p3_diag_demo",
        'schedule: { enabled: true, expression: "not-a-cron" }',
        'steps: [{ id: "check_step", type: "llm", model: "missing_model_99", terminal: true }]',
        "---",
        "",
        "## check_step",
        "Run check",
      ].join("\n"),
    });

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-problems-badge", { timeout: 10_000 });
    expect(app.shows("id:wf-diagnostics-banner")).toBe(false);
    await app.waitFor("id:wf-step-err-badge-check_step", { timeout: 10_000 });

    // Debug mode disables Run button and surfaces notice while validation errors exist
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:wf-debug-run-blocked-notice", { timeout: 10_000 });

    // Open "N problems" popover: visualizable errors do not offer "View in source"
    await app.press("id:wf-problems-badge");
    await app.waitFor("id:wf-problem-item-start", { timeout: 10_000 });
    await app.waitFor("id:wf-problem-item-check_step", { timeout: 10_000 });
    expect(app.shows("id:wf-view-in-source-btn")).toBe(false);

    // Click Start problem -> jumps directly to Start node with inline schedule error
    await app.press("id:wf-problem-item-start");
    await app.waitFor("id:wf-diag-schedule", { timeout: 10_000 });

    // Click Step problem -> jumps directly to `check_step` inspector, auto-expands Advanced & shows quick fix
    await app.press("id:wf-problems-badge");
    await app.waitFor("id:wf-problem-item-check_step", { timeout: 10_000 });
    await app.press("id:wf-problem-item-check_step");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });
    expect(app.value("id:wf-step-id-input")).toBe("check_step");
    await app.waitFor("id:wf-diag-step-model", { timeout: 10_000 });
    await app.waitFor("id:wf-diag-step-model-fix-open_model_settings", { timeout: 10_000 });

    // 2. Introduce non-visualizable YAML syntax error -> Source strips L<n> [code] & Visual offers "View in source"
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: "---\nname: p3_diag_demo\nsteps: [{ id: broken\n---\n\nBody\n",
    });
    await app.waitFor("id:wf-source-diagnostics-strip", { timeout: 10_000 });
    expect(app.texts().some((t) => /^L\d+\s+\[[A-Z_]+\]/.test(t))).toBe(true);

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-visual-parse-fallback", { timeout: 10_000 });
    await app.waitFor("id:wf-view-in-source-btn", { timeout: 10_000 });
    await app.press("id:wf-view-in-source-btn");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
  },
  60_000,
);

test(
  "Phase 10 Wave 2: Workflow & step titles in Flow UI + atomic step ID rename across prompts, templates, and branch cases",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "p3_rename_demo");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: p3_rename_demo",
        "model: mock-smart",
        'steps: [{"id":"entry","type":"branch","on":"{{input.mode}}","cases":{"fast":"summarize","default":"check_order"}},{"id":"check_order","title":"订单检查","type":"llm","next":"summarize"},{"id":"summarize","type":"llm","terminal":true}]',
        "---",
        "",
        "## check_order",
        "Inspect {{input.order_id}}",
        "",
        "## summarize",
        "Summary: {{steps.check_order.output}} / {{context.check_order.last}}",
      ].join("\n"),
    });

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-p3_rename_demo", { timeout: 10_000 });
    await app.press("id:workflow-item-p3_rename_demo");
    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-step-node-check_order", { timeout: 10_000 });
    await app.waitFor("id:wf-panel-mode-configure", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-configure");
    await app.waitFor("id:wf-setting-title", { timeout: 10_000 });
    await app.type("id:wf-setting-title", "订单核查流程");

    await app.waitUntil(
      () => {
        const list = app.texts();
        return (
          list.some((t) => t === "订单核查流程") &&
          list.some((t) => t === "订单检查") &&
          list.some((t) => t === "check_order")
        );
      },
      { timeout: 10_000 },
    );

    // Rename `check_order` -> `verify_order` and verify title preserved, 0 errors, and all YAML/prompt refs updated
    await app.press("id:wf-step-node-check_order");
    await app.waitFor("id:wf-step-title-input", { timeout: 10_000 });
    expect(app.value("id:wf-step-title-input")).toBe("订单检查");
    await app.clear("id:wf-step-id-input");
    await app.type("id:wf-step-id-input", "verify_order");
    await app.waitFor("id:wf-inspector-rename-btn", { timeout: 5_000 });
    await app.press("id:wf-inspector-rename-btn");

    await app.waitFor("id:wf-step-node-verify_order", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-problems-badge"),
      { timeout: 10_000 },
    );

    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    const renamedMd = app.value("id:wf-markdown-editor") ?? "";
    expect(renamedMd).toContain("title: 订单核查流程");
    expect(renamedMd).toContain("default: verify_order");
    expect(renamedMd).toContain("## verify_order");
    expect(renamedMd).toContain("{{steps.verify_order.output}}");
    expect(renamedMd).toContain("{{context.verify_order.last}}");
    expect(renamedMd).not.toContain("check_order");
  },
  60_000,
);

test(
  "Phase 10 Wave 3: Goal-based chooser (no-model prompt -> default inheritance -> Chinese slug -> Debug landing) & Result-First Run detail with child call tree",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    // 1. Chooser exposes all 7 goals without internal jargon and shows inline model prompt when no workspace default is set
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });

    expect(app.shows("id:new-workflow-dialog")).toBe(false);
    expect(app.shows("id:wf-goal-answer")).toBe(true);
    expect(app.shows("id:wf-goal-data")).toBe(true);
    expect(app.shows("id:wf-goal-investigate")).toBe(true);
    expect(app.shows("id:wf-goal-schedule")).toBe(true);
    expect(app.shows("id:wf-goal-trigger")).toBe(true);
    expect(app.shows("id:wf-goal-blank")).toBe(true);
    expect(app.shows("id:wf-goal-templates")).toBe(true);
    expect(app.texts().some((t) => /Evidence Log|Loop Budget/i.test(t))).toBe(false);

    // Trigger goal surfaces webhook & file-watch options cleanly
    await app.press("id:wf-goal-trigger");
    await app.waitFor("id:wf-chooser-trigger-section", { timeout: 10_000 });
    await app.press("id:wf-chooser-trigger-file-watch");
    await app.waitFor("id:wf-chooser-trigger-paths", { timeout: 10_000 });

    // 2. Ensure workspace default is configured (if unset in fresh workspace, verify inline prompt & jump)
    if (app.shows("id:wf-chooser-model-prompt")) {
      await app.waitFor("id:wf-chooser-model-settings-btn", { timeout: 10_000 });
      await app.press("id:wf-chooser-model-settings-btn");
      await app.waitFor("id:set-default-model-mock-smart", { timeout: 10_000 });
      await app.press("id:set-default-model-mock-smart");
      await app.wait(300);

      await app.press("id:nav-workflows");
      await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
      await app.press("id:new-workflow-btn");
      await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    }

    // With workspace default set, chooser hides model prompt, derives ASCII slug from Chinese title, and lands in Debug mode
    await app.press("id:wf-goal-answer");
    expect(app.shows("id:wf-chooser-model-prompt")).toBe(false);

    // Sidebar Workflows navigation while in chooser closes chooser back to directory
    await app.press("id:nav-workflows");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });

    await app.type("id:wf-chooser-title-input", "售后退款排查");
    await app.waitFor("id:wf-chooser-slug-preview", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("workflows/workflow_1.md"))).toBe(true);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    // Created workflow opens in Visual Flow + Debug mode immediately
    await app.waitFor("id:wf-flow-canvas-pane", { timeout: 10_000 });
    await app.waitFor("id:studio-run-workflow-btn", { timeout: 10_000 });
    expect(app.shows("id:wf-configure-panel")).toBe(false);
    expect(app.texts().some((t) => t.includes("售后退款排查"))).toBe(true);

    // Source omits hardcoded `model:` so workspace default is inherited
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    const createdMd = app.value("id:wf-markdown-editor") ?? "";
    expect(createdMd).toContain("title: 售后退款排查");
    expect(createdMd).not.toMatch(/^model:/m);

    // 3. Seed child + parent workflows, execute parent run manually, and verify Result-First Run Detail + Child Call Tree
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "child_echo");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: child_echo",
        "title: 子流程回显",
        'input_schema: { type: object, properties: { question: { type: string, default: "child_default" } } }',
        'steps: [{"id":"child_reply","title":"子步骤答复","type":"llm","terminal":true}]',
        "---",
        "",
        "## child_reply",
        "Child handled: {{input.question}}",
      ].join("\n"),
    });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "parent_dispatch");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: parent_dispatch",
        "title: 父级调度流程",
        'input_schema: { type: object, properties: { question: { type: string, default: "售后退款怎么处理" } }, required: ["question"] }',
        'steps: [{"id":"call_child","title":"调用子流程","type":"workflow","workflow":"child_echo","args":{"question":"{{input.question}}"}},{"id":"summarize_parent","title":"汇总父级答复","type":"llm","terminal":true}]',
        "---",
        "",
        "## summarize_parent",
        "Parent summary from child: {{steps.call_child.output}}",
      ].join("\n"),
    });
    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-quick-run-parent_dispatch", { timeout: 10_000 });
    await app.press("id:wf-quick-run-parent_dispatch");

    // 4. Verify Result-First Run Detail: PageBar actions, collapsed Input, Output+Feedback above Execution flow, and child call tree
    await app.waitFor("id:run-final-output-section", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Completed" || t === "已完成"),
      { timeout: 20_000 },
    );
    expect(app.shows("id:run-open-editor-btn")).toBe(true);
    expect(app.shows("id:run-rerun-btn")).toBe(true);
    expect(app.shows("id:run-save-test-btn")).toBe(true);
    expect(app.shows("id:run-add-eval-btn")).toBe(true);
    expect(app.shows("id:run-copy-id-btn")).toBe(true);
    expect(app.shows("id:run-detail-workflow-title")).toBe(true);
    expect(app.texts().some((t) => t.includes("父级调度流程"))).toBe(true);
    expect(app.texts().some((t) => /^Session\s*·/.test(t))).toBe(false);

    // Input starts collapsed beneath header and expands on click
    await app.waitFor("id:run-input-summary-toggle", { timeout: 10_000 });
    expect(app.shows("id:run-input-details")).toBe(false);
    await app.press("id:run-input-summary-toggle");
    await app.waitFor("id:run-input-details", { timeout: 10_000 });

    // Output & Feedback precede read-only Execution WorkflowFlowCanvas
    const outBox = app.layout("id:run-final-output-section");
    const fbBox = app.layout("id:run-feedback-section");
    const flowBox = app.layout("id:run-execution-flow");
    expect(outBox).not.toBeNull();
    expect(fbBox).not.toBeNull();
    expect(flowBox).not.toBeNull();
    expect(outBox!.y).toBeLessThan(fbBox!.y);
    expect(fbBox!.y).toBeLessThan(flowBox!.y);

    // Clicking the Workflow Step expands its inline ChildRunsCallTree (workflow_call)
    await app.waitFor("id:wf-step-node-call_child", { timeout: 10_000 });
    await app.press("id:wf-step-node-call_child");
    await app.waitFor("id:step-child-runs-call_child", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("子流程回显") || t.includes("child_echo")) &&
        app.texts().some((t) => t === "Workflow call" || t === "上游调用"),
      { timeout: 10_000 },
    );

    // Expand inline child call tree row to inspect child steps without leaving parent Run Detail
    await app.press("label:Toggle child run 子流程回显");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("child_reply") || t.includes("子步骤答复")),
      { timeout: 10_000 },
    );

    // Top-level Runs list shows parent_dispatch while hiding child workflow_call run
    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("父级调度流程"))).toBe(true);
    expect(app.texts().some((t) => t.includes("子流程回显") || t === "child_echo")).toBe(false);

    // Deleted workflow still renders Execution Flow cleanly via trace fallback
    app.onDialog((d) => d.buttons.find((b) => b === "Delete" || b === "删除") ?? null);
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-delete-parent_dispatch", { timeout: 10_000 });
    await app.press("id:wf-delete-parent_dispatch");
    await app.waitUntil(() => !app.shows("id:workflow-item-parent_dispatch"), { timeout: 10_000 });

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    await app.press("text:parent_dispatch");
    await app.waitFor("id:run-execution-flow", { timeout: 10_000 });
    await app.waitFor("id:wf-step-node-call_child", { timeout: 10_000 });
  },
  90_000,
);

test(
  "hide_empty retains the latest empty run at the top of Today until a newer run arrives",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    // Ensure workspace default model exists so the non-empty LLM workflow can run cleanly
    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitUntil(
      () => app.texts().some((t) => t === "mock-smart"),
      { timeout: 10_000 },
    );
    if (app.shows("id:set-default-model-mock-smart")) {
      await app.press("id:set-default-model-mock-smart");
      await app.wait(200);
    }

    const createWorkflowFromSource = async (name: string, lines: string[]) => {
      await app.press("id:nav-workflows");
      await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
      await app.press("id:new-workflow-btn");
      await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
      await app.type("id:wf-chooser-title-input", name);
      await dismissVisibleToasts(app);
      await app.press("id:wf-chooser-create-btn");
      await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });
      await app.waitFor("id:wf-view-source", { timeout: 10_000 });
      await app.press("id:wf-view-source");
      await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
      await app.clear("id:wf-markdown-editor");
      await app.paste("id:wf-markdown-editor", { text: lines.join("\n") });
      await app.press("id:save-workflow-btn");
      await app.waitUntil(
        () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
        { timeout: 10_000 },
      );
    };

    // Create two 0-token End workflows and one token-consuming LLM workflow
    await createWorkflowFromSource("patrol_tick_alpha", [
      "---",
      "name: patrol_tick_alpha",
      "title: 巡检心跳甲",
      'steps: [{"id":"noop","title":"无新消息","type":"end"}]',
      "---",
      "",
      "## noop",
      "No pending items alpha",
    ]);

    await createWorkflowFromSource("patrol_tick_beta", [
      "---",
      "name: patrol_tick_beta",
      "title: 巡检心跳乙",
      'steps: [{"id":"noop","title":"无新消息","type":"end"}]',
      "---",
      "",
      "## noop",
      "No pending items beta",
    ]);

    await createWorkflowFromSource("real_task_echo", [
      "---",
      "name: real_task_echo",
      "title: 真实答疑任务",
      'steps: [{"id":"reply","title":"生成答复","type":"llm","terminal":true}]',
      "---",
      "",
      "## reply",
      "Answer customer query directly.",
    ]);

    // Enable "Hide empty ticks" on Runs list
    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-hide-empty-switch", { timeout: 10_000 });
    await app.press("id:sessions-hide-empty-switch");

    // 1. Run patrol_tick_alpha -> stays visible as the global latest run under Today
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-quick-run-patrol_tick_alpha", { timeout: 10_000 });
    await app.press("id:wf-quick-run-patrol_tick_alpha");
    await app.waitFor("id:run-final-output-section", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Completed" || t === "已完成"),
      { timeout: 15_000 },
    );

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-hide-empty-switch", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("巡检心跳甲")),
      { timeout: 10_000 },
    );

    // 2. Run patrol_tick_beta -> stays visible at top while older empty tick 巡检心跳甲 disappears
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-quick-run-patrol_tick_beta", { timeout: 10_000 });
    await app.press("id:wf-quick-run-patrol_tick_beta");
    await app.waitFor("id:run-final-output-section", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Completed" || t === "已完成"),
      { timeout: 15_000 },
    );

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-hide-empty-switch", { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("巡检心跳乙")),
      { timeout: 10_000 },
    );
    expect(app.texts().some((t) => t.includes("巡检心跳甲"))).toBe(false);

    // 3. Run real_task_echo -> non-empty run supersedes and clears 巡检心跳乙 immediately
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-quick-run-real_task_echo", { timeout: 10_000 });
    await app.press("id:wf-quick-run-real_task_echo");
    await app.waitFor("id:run-final-output-section", { timeout: 15_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Completed" || t === "已完成"),
      { timeout: 15_000 },
    );

    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-hide-empty-switch", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("真实答疑任务")) &&
        !app.texts().some((t) => t.includes("巡检心跳乙")),
      { timeout: 10_000 },
    );
  },
  90_000,
);

test(
  "Structured Flow Tree indentation, context '+' arm insertion, and untaken branch auto-collapse in Run Detail",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 860,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
    await app.press("id:settings-tab-models");
    await app.waitUntil(
      () => app.texts().some((t) => t === "mock-smart"),
      { timeout: 10_000 },
    );
    if (app.shows("id:set-default-model-mock-smart")) {
      await app.press("id:set-default-model-mock-smart");
      await app.wait(200);
    }

    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", "tree_demo_wf");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-source", { timeout: 10_000 });
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.clear("id:wf-markdown-editor");

    const stepsJson = JSON.stringify([
      {
        id: "route_main",
        title: "主路由",
        type: "branch",
        on: "{{input.mode}}",
        cases: { fast: "fast_a", default: "finalize" },
      },
      { id: "fast_a", title: "快速通道A", type: "llm", next: "fast_b" },
      { id: "fast_b", title: "快速通道B", type: "llm", next: "finalize" },
      {
        id: "finalize",
        title: "汇合总结",
        type: "llm",
        on_error: "handle_err",
        next: "finish_end",
      },
      { id: "handle_err", title: "异常兜底", type: "llm", next: "finish_end" },
      { id: "finish_end", title: "流程结束", type: "end" },
    ]);

    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        "name: tree_demo_wf",
        "title: 缩进流程树演示",
        'input_schema: {"type":"object","properties":{"mode":{"type":"string","default":"normal"}}}',
        `steps: ${stepsJson}`,
        "---",
        "",
        "## fast_a",
        "Fast step A",
        "",
        "## fast_b",
        "Fast step B",
        "",
        "## finalize",
        "Finalize response",
        "",
        "## handle_err",
        "Recover from error",
      ].join("\n"),
    });

    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-step-node-route_main", { timeout: 10_000 });
    await app.waitFor("id:wf-step-node-fast_a", { timeout: 10_000 });
    await app.waitFor("id:wf-step-node-finalize", { timeout: 10_000 });
    await app.waitFor("id:wf-step-node-handle_err", { timeout: 10_000 });

    // Verify true visual indentation: nested branch & error children sit strictly further right than parent spine
    const routeBox = app.layout("id:wf-step-node-route_main")!;
    const fastABox = app.layout("id:wf-step-node-fast_a")!;
    const finalizeBox = app.layout("id:wf-step-node-finalize")!;
    const handleErrBox = app.layout("id:wf-step-node-handle_err")!;
    expect(fastABox.x).toBeGreaterThan(routeBox.x + 12);
    expect(Math.abs(finalizeBox.x - routeBox.x)).toBeLessThanOrEqual(4);
    expect(handleErrBox.x).toBeGreaterThan(finalizeBox.x + 12);

    // Click inline "+" on empty default branch arm -> wires llm_1 into default -> finalize
    await app.waitFor("id:wf-insert-arm-route_main-default", { timeout: 10_000 });
    await app.press("id:wf-insert-arm-route_main-default");
    await app.waitFor("id:wf-insert-pick-llm", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-llm");
    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });

    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "valid" || t === "通过") &&
        !app.shows("id:wf-problems-badge"),
      { timeout: 10_000 },
    );

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    // Verify Source YAML automatically wired `default -> llm_1` and `llm_1.next -> finalize`
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    const wiredMd = app.value("id:wf-markdown-editor") ?? "";
    expect(wiredMd).toContain("default: llm_1");
    expect(wiredMd).toContain("next: finalize");

    // Quick-run `tree_demo_wf` (mode="normal" -> default arm -> llm_1 -> finalize -> finish_end)
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-quick-run-tree_demo_wf", { timeout: 10_000 });
    await app.press("id:wf-quick-run-tree_demo_wf");
    await app.waitFor("id:run-execution-flow", { timeout: 20_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t === "Completed" || t === "已完成"),
      { timeout: 20_000 },
    );

    // Taken steps stay expanded; untaken branch arm (`fast`) and untriggered `on_error` (`handle_err`) auto-collapse
    await app.waitFor("id:wf-step-node-llm_1", { timeout: 10_000 });
    await app.waitFor("id:wf-step-node-finalize", { timeout: 10_000 });
    expect(app.shows("id:wf-branch-arm-toggle-route_main-fast")).toBe(true);
    expect(app.shows("id:wf-step-node-fast_a")).toBe(false);
    expect(app.shows("id:wf-error-arm-toggle-finalize")).toBe(true);
    expect(app.shows("id:wf-step-node-handle_err")).toBe(false);

    // Clicking the collapsed untaken headers reveals their nested child steps
    await app.press("id:wf-branch-arm-toggle-route_main-fast");
    await app.waitFor("id:wf-step-node-fast_a", { timeout: 10_000 });
    await app.press("id:wf-error-arm-toggle-finalize");
    await app.waitFor("id:wf-step-node-handle_err", { timeout: 10_000 });
  },
  90_000,
);

test(
  "clears all views on close-to-tray and restores workflow draft and run detail on reopen",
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

    // Select a specific step, insert an unsaved LLM step, and switch to Source editor
    await app.waitFor("id:wf-step-node-fetch_data", { timeout: 10_000 });
    await app.press("id:wf-insert-at-1");
    await app.waitFor("id:wf-insert-pick-llm", { timeout: 5_000 });
    await app.press("id:wf-insert-pick-llm");
    await app.waitUntil(
      () => {
        const sid = app.value("id:wf-step-id-input");
        return Boolean(sid && sid.startsWith("llm_"));
      },
      { timeout: 10_000 },
    );
    const insertedStepId = app.value("id:wf-step-id-input")!;

    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    await app.waitUntil(
      () => (app.value("id:wf-markdown-editor") ?? "").includes(insertedStepId),
      { timeout: 5_000 },
    );

    // Closing the main window hides to tray and unmounts all workbench views
    await app.window("main").pressClose();
    expect(app.quit()).toBe(false);
    expect(app.windowIds()).toEqual([]);
    expect(app.window("main").state()).toBeNull();
    expect(app.shows("id:nav-workflows")).toBe(false);
    expect(app.shows("id:wf-markdown-editor")).toBe(false);
    expect(app.texts()).toEqual([]);

    // Reopening from Dock / Tray remounts and restores editor mode, draft, and selected step
    await app.reopen();
    expect(app.windowIds()).toEqual(["main"]);
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    expect(app.value("id:wf-markdown-editor") ?? "").toContain(insertedStepId);
    expect(app.texts().some((t) => t.includes("after_sale_qa"))).toBe(true);
    expect(app.texts().some((t) => t === "unsaved" || t === "未保存")).toBe(true);

    await app.press("id:wf-view-visual");
    await app.waitFor(`id:wf-step-node-${insertedStepId}`, { timeout: 10_000 });
    await app.waitUntil(() => app.value("id:wf-step-id-input") === insertedStepId, {
      timeout: 5_000,
    });

    // Navigate to Sessions and launch starter demo (or start after_sale_qa via New Run when prior runs hide onboarding), then verify Run Detail restores across close/reopen
    await app.press("id:nav-sessions");
    await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
    if (app.shows("id:onboarding-demo-btn")) {
      await app.press("id:onboarding-demo-btn");
    } else {
      await app.press("id:sessions-new-run-btn");
      await app.waitFor("id:new-run-workflow-select", { timeout: 10_000 });
      const afterSaleOption =
        "after_sale_qa — 售后问题短上下文查询、意图路由与受控退款审批演示工作流";
      if (!app.texts().includes(afterSaleOption)) {
        await app.press("id:new-run-workflow-select");
        await app.waitFor(`text:${afterSaleOption}`, { timeout: 5_000 });
        await app.press(`text:${afterSaleOption}`);
      }
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("订单号")),
        { timeout: 10_000 },
      );
      await app.press("id:modal-start-run-btn");
    }
    await app.waitFor("id:approve-btn", { timeout: 20_000 });
    expect(app.shows("id:run-execution-flow")).toBe(true);

    await app.window("main").pressClose();
    expect(app.quit()).toBe(false);
    expect(app.windowIds()).toEqual([]);
    expect(app.shows("id:approve-btn")).toBe(false);
    expect(app.texts()).toEqual([]);

    await app.reopen();
    expect(app.windowIds()).toEqual(["main"]);
    await app.waitFor("id:approve-btn", { timeout: 10_000 });
    expect(app.shows("id:run-execution-flow")).toBe(true);

    await app.press("id:approve-btn");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("售后退款已受理")),
      { timeout: 20_000 },
    );
  },
  60_000,
);

test(
  "renders engine storage footprint, updates retention preferences, and runs cleanup",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-engine", { timeout: 10_000 });
      await app.press("id:settings-tab-engine");

      await app.waitFor("id:settings-engine-retention-card", { timeout: 10_000 });
      await app.scroll("id:settings-engine-retention-card", 450);
      await app.waitFor("id:storage-footprint-summary", { timeout: 10_000 });
      await app.waitFor("id:storage-cleanup-btn", { timeout: 10_000 });

      await app.waitUntil(
        () =>
          app.texts().some(
            (t) => t.includes("SQLite") || t.includes("数据库"),
          ),
        { timeout: 10_000 },
      );

      expect(app.accessibility("id:retention-empty-patrol-2")?.selected).toBe(true);
      expect(app.accessibility("id:retention-skip-empty-jsonl")?.checked).toBe("true");

      await app.press("id:retention-empty-patrol-6");
      await app.waitUntil(
        () => app.accessibility("id:retention-empty-patrol-6")?.selected === true,
        { timeout: 5_000 },
      );

      await app.press("id:retention-runs-days-14");
      await app.waitUntil(
        () => app.accessibility("id:retention-runs-days-14")?.selected === true,
        { timeout: 5_000 },
      );

      await app.press("id:retention-skip-empty-jsonl");
      await app.waitUntil(
        () => app.accessibility("id:retention-skip-empty-jsonl")?.checked === "false",
        { timeout: 5_000 },
      );

      const readStoredRetention = () => {
        const entry = Object.entries(app.storage()).find(([k]) =>
          k.endsWith("marklet.prefs.v1"),
        );
        return entry ? JSON.parse(entry[1])?.retention : null;
      };
      await app.waitUntil(
        () => readStoredRetention()?.emptyPatrolRetentionHours === 6,
        { timeout: 5_000 },
      );
      expect(readStoredRetention()).toEqual({
        emptyPatrolRetentionHours: 6,
        runRetentionDays: 14,
        traceLogRetentionDays: 7,
        skipEmptyPatrolTraceLogs: false,
      });

      await app.press("id:storage-cleanup-btn");
      await app.waitUntil(
        () =>
          app.texts().some(
            (t) =>
              t.includes("Storage cleanup complete") ||
              t.includes("存储清理完成"),
          ),
        { timeout: 10_000 },
      );

      await app.press("id:settings-tab-customize");
      await app.waitFor("id:pref-reset-btn", { timeout: 10_000 });
      await dismissVisibleToasts(app);
      await app.press("id:pref-reset-btn");
      await app.wait(200);
    } finally {
      appRef?.dispose();
    }
  },
  30_000,
);

test(
  "keeps long multi-rule schedule badges inside Auto-run column without overlapping Status column",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      const fixtures: Array<[string, string]> = [
        [
          "patrol_window",
          [
            "---",
            "name: patrol_window",
            "title: 监控-接口异常巡检",
            "model: mock-smart",
            'schedule: { enabled: true, rules: [{ days: ["mon-fri"], window: "08:30-19:00", every: "5m" }, { days: ["sat-sun"], window: "09:00-18:00", every: "30m" }] }',
            'token_budget: { window: "24h", max_tokens: 2000000 }',
            "---",
            "",
            "Monitor {{input.question}}",
          ].join("\n"),
        ],
        [
          "patrol_extreme",
          [
            "---",
            "name: patrol_extreme",
            "title: 超长定时规则巡检测试",
            "model: mock-smart",
            'schedule: { enabled: true, rules: [{ days: ["mon", "tue", "wed", "thu", "fri"], window: "08:30-12:00", every: "15s" }, { days: ["sat"], window: "10:00-14:00", every: "1m" }, { every: "1h" }] }',
            'token_budget: { window: "24h", max_tokens: 2000000 }',
            "---",
            "",
            "Monitor {{input.question}}",
          ].join("\n"),
        ],
      ];

      await app.waitFor("id:nav-workflows", { timeout: 15_000 });
      await app.press("id:nav-workflows");

      for (const [name, md] of fixtures) {
        await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
        await app.press("id:new-workflow-btn");
        await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
        await app.type("id:wf-chooser-title-input", name);
        await app.press("id:wf-chooser-create-btn");
        await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });
        await app.waitFor("id:wf-view-source", { timeout: 10_000 });
        await app.press("id:wf-view-source");
        await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
        await app.clear("id:wf-markdown-editor");
        await app.paste("id:wf-markdown-editor", { text: md });
        await app.press("id:save-workflow-btn");
        await app.waitUntil(
          () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
          { timeout: 10_000 },
        );
        await app.press("id:nav-workflows");
      }

      await app.waitFor("id:wf-dir-col-autorun", { timeout: 10_000 });
      await app.waitFor("id:wf-autorun-patrol_window", { timeout: 10_000 });
      await app.waitFor("id:wf-autorun-patrol_extreme", { timeout: 10_000 });
      await app.waitFor("id:wf-autorun-schedule-badge-patrol_window", { timeout: 10_000 });
      await app.waitFor("id:wf-autorun-schedule-badge-patrol_extreme", { timeout: 10_000 });
      await app.waitFor("id:wf-list-budget-patrol_window", { timeout: 10_000 });
      await app.waitFor("id:wf-list-budget-patrol_extreme", { timeout: 10_000 });

      const headerAutorun = app.layout("id:wf-dir-col-autorun")!;
      const headerStatus = app.layout("id:wf-dir-col-status")!;
      expect(headerAutorun).not.toBeNull();
      expect(headerStatus).not.toBeNull();

      for (const wfName of ["patrol_window", "patrol_extreme"]) {
        const autorunBox = app.layout(`id:wf-autorun-${wfName}`)!;
        const badgeBox = app.layout(`id:wf-autorun-schedule-badge-${wfName}`)!;
        const statusBox = app.layout(`id:wf-status-${wfName}`)!;
        expect(autorunBox).not.toBeNull();
        expect(badgeBox).not.toBeNull();
        expect(statusBox).not.toBeNull();

        expect(badgeBox.x + badgeBox.width).toBeLessThanOrEqual(
          autorunBox.x + autorunBox.width + 0.5,
        );
        expect(autorunBox.x + autorunBox.width + 4).toBeLessThanOrEqual(statusBox.x);
        expect(Math.abs(headerAutorun.x - autorunBox.x)).toBeLessThanOrEqual(1);
        expect(
          Math.abs(headerStatus.x + headerStatus.width - (statusBox.x + statusBox.width)),
        ).toBeLessThanOrEqual(1);
      }
    } finally {
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "configures global Engine KV cache defaults and workspace KV override",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app1 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app1;

      await app1.waitFor("id:nav-settings", { timeout: 15_000 });
      await app1.press("id:nav-settings");
      await app1.waitFor("id:settings-tab-engine", { timeout: 10_000 });
      await app1.press("id:settings-tab-engine");
      await app1.waitFor("id:settings-engine-kv-card", { timeout: 10_000 });

      await app1.press("id:engine-kv-mode-redis");
      await app1.waitFor("id:engine-kv-url-input", { timeout: 10_000 });
      await app1.clear("id:engine-kv-url-input");
      await app1.type("id:engine-kv-url-input", "redis://127.0.0.1:6399/0");
      await app1.press("id:engine-kv-save-btn");
      await app1.waitUntil(
        () =>
          app1.texts().some(
            (t) =>
              t.includes("Saved global KV cache defaults") ||
              t.includes("已保存全局 KV 缓存默认配置"),
          ),
        { timeout: 10_000 },
      );

      await app1.press("id:settings-tab-workspaces");
      await app1.waitFor("id:workspace-kv-settings", { timeout: 10_000 });
      await app1.press("id:ws-kv-mode-local");
      await app1.press("id:ws-kv-save-btn");
      await app1.waitUntil(
        () =>
          app1.texts().some(
            (t) =>
              t.includes("Saved workspace KV cache") ||
              t.includes("已保存工作区 KV 缓存"),
          ),
        { timeout: 10_000 },
      );

      await app1.wait(200);
      app1.dispose();
      appRef = null;

      const app2 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app2;

      await app2.waitFor("id:nav-settings", { timeout: 15_000 });
      await app2.press("id:nav-settings");
      await app2.waitFor("id:settings-tab-engine", { timeout: 10_000 });
      await app2.press("id:settings-tab-engine");
      await app2.waitFor("id:engine-kv-url-input", { timeout: 10_000 });
      expect(app2.value("id:engine-kv-url-input")).toBe("redis://127.0.0.1:6399/0");
    } finally {
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "scaffolds, interacts with, persists across sections, and collapses a Workspace Panel",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      // 1. Starter workspace begins with 0 panels: column is hidden, toggle button present
      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      expect(app.texts().some((t) => t.includes("Workspace Scratch Note"))).toBe(false);

      // 2. Open empty panel drawer and scaffold the starter panel
      await app.press("id:toggle-workspace-panels-btn");
      await app.waitFor("id:panel-create-starter-btn", { timeout: 10_000 });
      await app.press("id:panel-create-starter-btn");

      // 3. Interact with starter panel: write shared KV note and verify update
      await app.waitFor("id:starter-panel-note-input", { timeout: 12_000 });
      await app.clear("id:starter-panel-note-input");
      await app.type("id:starter-panel-note-input", "panel-kv-hello");
      await app.press("id:starter-panel-save-note-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Saved: panel-kv-hello")),
        { timeout: 10_000 },
      );

      // 4. Switch sections (Workflows -> Runs) and verify panel keeps its mounted state
      await app.press("id:nav-workflows");
      await app.waitFor("id:nav-sessions", { timeout: 10_000 });
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Saved: panel-kv-hello")),
        { timeout: 5_000 },
      );
      await app.press("id:nav-sessions");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Saved: panel-kv-hello")),
        { timeout: 5_000 },
      );

      // 5. Collapse the panel column and re-open it
      await app.press("id:panel-collapse-btn");
      await app.waitUntil(
        () => !app.texts().some((t) => t.includes("Saved: panel-kv-hello")),
        { timeout: 5_000 },
      );
      await app.press("id:toggle-workspace-panels-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Saved: panel-kv-hello")),
        { timeout: 5_000 },
      );
    } finally {
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "configures global network profile in Settings and selects it on a Workflow Schedule",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-networks", { timeout: 10_000 });
    await app.press("id:settings-tab-networks");
    await app.waitFor("id:add-network-btn", { timeout: 10_000 });

    // Create global network profile `office` via modal + live draft test
    await app.press("id:add-network-btn");
    await app.waitFor("id:network-editor-dialog", { timeout: 10_000 });
    await app.type("id:network-editor-name", "office");
    await app.type("id:network-editor-label", "Office LAN");
    await app.type("id:network-editor-cidrs", "10.20.0.0/16");

    await app.press("id:network-editor-test-btn");
    await app.waitFor("id:network-editor-test-result", { timeout: 10_000 });

    await app.press("id:network-editor-save-btn");
    await app.waitUntil(() => !app.shows("id:network-editor-dialog"), { timeout: 10_000 });
    await app.waitFor("id:network-item-office", { timeout: 10_000 });

    // Open a workflow and verify `office` appears directly inside ScheduleEditor across workspace
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-node-start", { timeout: 10_000 });
    await app.press("id:wf-node-start");
    await app.waitFor("id:wf-schedule-toggle", { timeout: 10_000 });
    await app.press("id:wf-schedule-toggle");
    await app.waitFor("id:sched-network-chip-office", { timeout: 10_000 });
    await app.press("id:sched-network-chip-office");

    await app.waitUntil(
      () => app.texts().some((t) => t.includes("@office")),
      { timeout: 10_000 },
    );

    // Clean up test mutations so workspace remains clean for subsequent tests
    await app.press("id:wf-schedule-clear-btn");
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-networks", { timeout: 10_000 });
    await app.press("id:settings-tab-networks");
    await app.waitFor("id:delete-network-office", { timeout: 10_000 });
  },
  60_000,
);

test(
  "jumps to per-workflow run history from Directory & Editor and clears filters cleanly",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-workflows", { timeout: 15_000 });

    const createEndWorkflow = async (name: string, title: string, markerText: string) => {
      await app.press("id:nav-workflows");
      await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
      await app.press("id:new-workflow-btn");
      await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
      await app.type("id:wf-chooser-title-input", name);
      await app.press("id:wf-chooser-create-btn");
      await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });
      await app.waitFor("id:wf-view-source", { timeout: 10_000 });
      await app.press("id:wf-view-source");
      await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
      await app.clear("id:wf-markdown-editor");
      await app.paste("id:wf-markdown-editor", {
        text: [
          "---",
          `name: ${name}`,
          `title: ${title}`,
          'steps: [{"id":"done","type":"end"}]',
          "---",
          "",
          "## done",
          markerText,
        ].join("\n"),
      });
      await app.press("id:save-workflow-btn");
      await app.waitUntil(
        () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
        { timeout: 10_000 },
      );
    };

    await createEndWorkflow("hist_alpha", "历史测试甲", "MARKERALPHARUN");
    await createEndWorkflow("hist_beta", "历史测试乙", "MARKERBETARUN");

    for (const wfName of ["hist_alpha", "hist_beta"]) {
      await app.press("id:nav-workflows");
      await app.waitFor(`id:wf-quick-run-${wfName}`, { timeout: 10_000 });
      await app.press(`id:wf-quick-run-${wfName}`);
      await app.waitFor("id:run-final-output-section", { timeout: 15_000 });
      await app.waitUntil(
        () => app.texts().some((t) => t === "Completed" || t === "已完成"),
        { timeout: 15_000 },
      );
    }

    // 1. Directory row quick action jumps to Runs filtered to hist_alpha only
    await app.press("id:nav-workflows");
    await app.waitFor("id:wf-runs-hist_alpha", { timeout: 10_000 });
    await app.press("id:wf-runs-hist_alpha");
    await app.waitFor("id:sessions-workflow-select", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("MARKERALPHARUN")) &&
        !app.texts().some((t) => t.includes("MARKERBETARUN")),
      { timeout: 10_000 },
    );

    // 2. Editor PageBar button jumps to Runs filtered to hist_beta only
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-hist_beta", { timeout: 10_000 });
    await app.press("id:workflow-item-hist_beta");
    await app.waitFor("id:wf-editor-runs-btn", { timeout: 10_000 });
    await app.press("id:wf-editor-runs-btn");
    await app.waitFor("id:sessions-workflow-select", { timeout: 10_000 });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("MARKERBETARUN")) &&
        !app.texts().some((t) => t.includes("MARKERALPHARUN")),
      { timeout: 10_000 },
    );

    // 3. Filtering to Failed shows empty clear-filters CTA; clearing restores both runs
    await app.press("id:sessions-filter-failed");
    await app.waitFor("id:sessions-clear-filters-btn", { timeout: 10_000 });
    await app.press("id:sessions-clear-filters-btn");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("MARKERALPHARUN")) &&
        app.texts().some((t) => t.includes("MARKERBETARUN")),
      { timeout: 10_000 },
    );
  },
  90_000,
);

test(
  "renames starter workspace from Settings -> Workspaces and updates sidebar label",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-settings", { timeout: 15_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
    await app.press("id:settings-tab-workspaces");

    await app.waitFor("id:ws-rename-btn-starter", { timeout: 10_000 });
    await app.press("id:ws-rename-btn-starter");

    await app.waitFor("id:ws-rename-input", { timeout: 10_000 });
    await app.clear("id:ws-rename-input");
    await app.type("id:ws-rename-input", "Ops Control");
    await app.press("id:ws-rename-confirm-btn");

    await app.waitUntil(
      () =>
        !app.shows("id:ws-rename-input") &&
        app.texts().filter((t) => t === "Ops Control").length >= 2,
      { timeout: 10_000 },
    );
  },
  60_000,
);

test(
  "shows Runs loading state without flashing empty message when switching origin filters",
  async () => {
    const manualRun: RunRecord = {
      trace_id: "trc_loading_manual_1",
      session_id: "sess_loading_manual_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "ops_manual_wf",
      source: "studio",
      origin: { kind: "manual" },
      status: "completed",
      input_json: { question: "RUNMANUALMARKER" },
      final_output: "RUNMANUALMARKER done",
      total_tokens: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      latency_ms: 40,
      started_at: "2026-12-08T08:00:00Z",
      finished_at: "2026-12-08T08:00:01Z",
    };
    const scheduleRun: RunRecord = {
      trace_id: "trc_loading_sched_1",
      session_id: "sess_loading_sched_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "ops_sched_wf",
      source: "schedule",
      origin: { kind: "schedule", trigger_id: "every:10m" },
      status: "completed",
      input_json: {},
      final_output: "RUNSCHEDMARKER done",
      total_tokens: { prompt_tokens: 12, completion_tokens: 6, total_tokens: 18 },
      latency_ms: 50,
      started_at: "2026-12-08T07:59:00Z",
      finished_at: "2026-12-08T07:59:01Z",
    };
    const toSession = (r: RunRecord) => ({
      session_id: r.session_id,
      latest_trace_id: r.trace_id,
      workspace_id: r.workspace_id,
      workspace_name: r.workspace_name,
      workflow_name: r.workflow_name,
      source: r.source,
      origin: r.origin,
      status: r.status,
      run_count: 1,
      pending_approvals: 0,
      input_preview: typeof r.input_json === "object" ? JSON.stringify(r.input_json) : "",
      output_preview: r.final_output ?? "",
      total_tokens: r.total_tokens,
      latency_ms: r.latency_ms,
      started_at: r.started_at,
      updated_at: r.finished_at ?? r.started_at,
    });

    interface PendingSessionsCall {
      path: string;
      resolve: (payload: string) => void;
    }
    let gateSessionsCalls = false;
    const seenSessionPaths: string[] = [];
    const pendingByOrigin = new Map<string, PendingSessionsCall>();
    const onCallNotify = new Map<string, () => void>();
    const waitForSessionsCall = (originToken: string) => {
      if (pendingByOrigin.has(originToken)) return Promise.resolve();
      return new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => {
          onCallNotify.delete(originToken);
          reject(
            new Error(
              `Timed out waiting for /api/v1/sessions origin=${originToken}; seen=${JSON.stringify(seenSessionPaths)}`,
            ),
          );
        }, 5_000);
        onCallNotify.set(originToken, () => {
          clearTimeout(timer);
          resolve();
        });
      });
    };
    const resolveSessionsCall = (originToken: string, runs: RunRecord[]) => {
      const pending = pendingByOrigin.get(originToken);
      if (!pending) {
        throw new Error(`Expected pending /api/v1/sessions call for origin=${originToken}`);
      }
      pendingByOrigin.delete(originToken);
      pending.resolve(
        JSON.stringify({
          sessions: runs.map(toSession),
          runs,
          has_more: false,
        }),
      );
    };

    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
        modules: {
          "marklet-native": {
            "MarkletNative.request": async (
              method: string,
              path: string,
              body?: string | null,
            ) => {
              if (method === "GET" && path.startsWith("/api/v1/sessions")) {
                seenSessionPaths.push(path);
                if (!gateSessionsCalls) {
                  return JSON.stringify({
                    sessions: [manualRun, scheduleRun].map(toSession),
                    runs: [manualRun, scheduleRun],
                    has_more: false,
                  });
                }
                const match = /[?&]origin=([^&]+)/.exec(path);
                const originToken = match ? decodeURIComponent(match[1]) : "all";
                return await new Promise<string>((resolve) => {
                  pendingByOrigin.set(originToken, { path, resolve });
                  const notify = onCallNotify.get(originToken);
                  if (notify) {
                    onCallNotify.delete(originToken);
                    notify();
                  }
                });
              }
              return await MarkletNative.request(method, path, body ?? null);
            },
          },
        },
      });

      await app.waitFor("id:nav-sessions", { timeout: 15_000 });
      await app.press("id:nav-sessions");
      await app.waitFor("id:sessions-origin-all", { timeout: 10_000 });
      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes("RUNMANUALMARKER")) &&
          app.texts().some((t) => t.includes("RUNSCHEDMARKER")),
        { timeout: 10_000 },
      );

      const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
      const pollUntil = async (fn: () => boolean, label: string, timeoutMs = 5_000) => {
        const deadline = Date.now() + timeoutMs;
        while (!fn()) {
          if (Date.now() > deadline) {
            throw new Error(
              `pollUntil(${label}) timed out; screen=${JSON.stringify(app.texts())}`,
            );
          }
          await wait(15);
        }
      };

      // 1. Switch to `debug` (not present in cached `runs`): must show loading state, never empty flash.
      gateSessionsCalls = true;
      const debugStarted = waitForSessionsCall("debug");
      const debugPress = app.press("id:sessions-origin-debug");
      await debugStarted;

      await pollUntil(
        () => app.shows("id:sessions-loading-empty"),
        "sessions-loading-empty for debug",
      );
      expect(app.shows("id:sessions-clear-filters-btn")).toBe(false);
      expect(
        app.texts().some((t) => t === "No matching runs" || t === "未找到匹配的运行记录"),
      ).toBe(false);
      expect(
        app.texts().some((t) => t === "Loading runs…" || t === "正在加载运行记录…"),
      ).toBe(true);

      resolveSessionsCall("debug", []);
      await debugPress;
      await app.waitFor("id:sessions-clear-filters-btn", { timeout: 5_000 });
      expect(app.shows("id:sessions-loading-empty")).toBe(false);

      // 2. Restore `all` cached rows, then switch to `manual` (already has cached row):
      //    must keep row visible and show inline loading indicator without empty overlay.
      const allStarted = waitForSessionsCall("all");
      const allPress = app.press("id:sessions-origin-all");
      await allStarted;
      resolveSessionsCall("all", [manualRun, scheduleRun]);
      await allPress;
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("RUNMANUALMARKER")),
        { timeout: 5_000 },
      );

      const manualStarted = waitForSessionsCall("manual");
      const manualPress = app.press("id:sessions-origin-manual");
      await manualStarted;
      await pollUntil(
        () => app.shows("id:sessions-loading-indicator"),
        "sessions-loading-indicator for manual",
      );
      expect(app.shows("id:sessions-loading-empty")).toBe(false);
      expect(app.texts().some((t) => t.includes("RUNMANUALMARKER"))).toBe(true);

      resolveSessionsCall("manual", [manualRun]);
      await manualPress;
      await app.waitFor("id:sessions-loading-indicator", { state: "gone", timeout: 5_000 });
      expect(app.texts().some((t) => t.includes("RUNMANUALMARKER"))).toBe(true);

      // 3. Out-of-order response guard (`sessionsFetchSeq`): stale `schedule` resolving after
      //    `webhook` must not overwrite `webhook` empty result.
      const schedStarted = waitForSessionsCall("schedule");
      const schedPress = app.press("id:sessions-origin-schedule");
      await schedStarted;
      const webhookStarted = waitForSessionsCall("webhook");
      const webhookPress = app.press("id:sessions-origin-webhook");
      await webhookStarted;

      await pollUntil(
        () => app.shows("id:sessions-loading-empty"),
        "sessions-loading-empty for webhook",
      );
      resolveSessionsCall("webhook", []);
      await webhookPress;
      await app.waitFor("id:sessions-clear-filters-btn", { timeout: 5_000 });
      expect(app.shows("id:sessions-loading-empty")).toBe(false);

      // Resolve stale `schedule` response late -> UI stays on empty `webhook` result.
      resolveSessionsCall("schedule", [scheduleRun]);
      await schedPress;
      await app.wait(100);
      expect(app.shows("id:sessions-clear-filters-btn")).toBe(true);
      expect(app.texts().some((t) => t.includes("RUNSCHEDMARKER"))).toBe(false);
    } finally {
      for (const pending of pendingByOrigin.values()) {
        pending.resolve(JSON.stringify({ sessions: [], runs: [], has_more: false }));
      }
      pendingByOrigin.clear();
    }
  },
  60_000,
);

test(
  "configures system notification mode and category toggles in Settings -> General and persists across reopen",
  async () => {
    let app1: Awaited<ReturnType<typeof open>> | null = null;
    let app2: Awaited<ReturnType<typeof open>> | null = null;
    try {
      app1 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });

      await app1.waitFor("id:nav-settings", { timeout: 15_000 });
      await app1.press("id:nav-settings");
      await app1.waitFor("id:settings-tab-general", { timeout: 10_000 });
      await app1.press("id:settings-tab-general");

      await app1.waitFor("id:pref-notif-mode-silent", { timeout: 10_000 });
      expect(app1.accessibility("id:pref-notif-mode-enabled")?.selected).toBe(true);
      expect(app1.accessibility("id:pref-notif-failure-switch")?.checked).toBe("true");
      expect(app1.accessibility("id:pref-notif-approval-switch")?.checked).toBe("true");

      // Switch to silent mode & toggle failure notifications off
      await app1.press("id:pref-notif-mode-silent");
      await app1.waitUntil(
        () => app1!.accessibility("id:pref-notif-mode-silent")?.selected === true,
        { timeout: 5_000 },
      );
      await app1.press("id:pref-notif-failure-switch");
      await app1.waitUntil(
        () => app1!.accessibility("id:pref-notif-failure-switch")?.checked === "false",
        { timeout: 5_000 },
      );

      await app1.wait(300);
      app1.dispose();
      app1 = null;

      // Reopen app and confirm notification prefs persisted across restart
      app2 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      await app2.waitFor("id:nav-settings", { timeout: 15_000 });
      await app2.press("id:nav-settings");
      await app2.waitFor("id:settings-tab-general", { timeout: 10_000 });
      await app2.press("id:settings-tab-general");

      await app2.waitFor("id:pref-notif-mode-silent", { timeout: 10_000 });
      await app2.waitUntil(
        () =>
          app2!.accessibility("id:pref-notif-mode-silent")?.selected === true &&
          app2!.accessibility("id:pref-notif-failure-switch")?.checked === "false" &&
          app2!.accessibility("id:pref-notif-approval-switch")?.checked === "true",
        { timeout: 10_000 },
      );

      // Muting disables category switches without losing their saved toggle states
      await app2.press("id:pref-notif-mode-muted");
      await app2.waitUntil(
        () =>
          app2!.accessibility("id:pref-notif-mode-muted")?.selected === true &&
          !app2!.enabled("id:pref-notif-failure-switch") &&
          !app2!.enabled("id:pref-notif-approval-switch"),
        { timeout: 5_000 },
      );

      // Reset preferences cleanly so later tests see defaults
      await app2.press("id:settings-tab-customize");
      await app2.waitFor("id:pref-reset-btn", { timeout: 10_000 });
      await app2.press("id:pref-reset-btn");
      await app2.wait(250);
    } finally {
      app1?.dispose();
      app2?.dispose();
    }
  },
  90_000,
);

test(
  "detaches Workspace Panel into standalone window, persists across reopen, and docks back",
  async () => {
    let app1: Awaited<ReturnType<typeof open>> | null = null;
    let app2: Awaited<ReturnType<typeof open>> | null = null;
    try {
      app1 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });

      await app1.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      if (!app1.shows("id:panel-detach-btn")) {
        await app1.press("id:toggle-workspace-panels-btn");
        await app1.waitUntil(
          () =>
            app1!.shows("id:panel-detach-btn") ||
            app1!.shows("id:panel-create-starter-btn"),
          { timeout: 10_000 },
        );
        if (app1.shows("id:panel-create-starter-btn")) {
          await app1.press("id:panel-create-starter-btn");
          await app1.waitFor("id:panel-detach-btn", { timeout: 12_000 });
        }
      }
      if (app1.shows("id:panel-tab-companion")) {
        await app1.press("id:panel-tab-companion");
      }

      // Detach starter `companion` panel into a standalone window
      await app1.press("id:panel-detach-btn");
      await app1.waitUntil(
        () => app1!.windowIds().includes("panel:starter:companion"),
        { timeout: 10_000 },
      );
      expect(app1.shows("id:panel-tab-companion")).toBe(false);

      // Pin detached window (`alwaysOnTop`), wait for debounced prefs persist, and restart
      await app1.waitFor("id:detached-panel-pin-companion", { timeout: 10_000 });
      await app1.press("id:detached-panel-pin-companion");
      await app1.wait(350);
      app1.dispose();
      app1 = null;

      // Reopen app and confirm detached panel window auto-restores
      app2 = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      await app2.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      await app2.waitUntil(
        () => app2!.windowIds().includes("panel:starter:companion"),
        { timeout: 15_000 },
      );

      // Dock back via toolbar dock button
      await app2.waitFor("id:detached-panel-dock-companion", { timeout: 10_000 });
      await app2.press("id:detached-panel-dock-companion");
      await app2.waitUntil(
        () => !app2!.windowIds().includes("panel:starter:companion"),
        { timeout: 10_000 },
      );
      await app2.waitFor("id:panel-tab-companion", { timeout: 10_000 });

      // Re-detach and test closing detached window silently docks it back
      await app2.press("id:panel-detach-btn");
      await app2.waitUntil(
        () => app2!.windowIds().includes("panel:starter:companion"),
        { timeout: 10_000 },
      );
      await app2.window("panel:starter:companion").pressClose();
      await app2.waitUntil(
        () => !app2!.windowIds().includes("panel:starter:companion"),
        { timeout: 10_000 },
      );
      await app2.waitFor("id:panel-tab-companion", { timeout: 10_000 });

      // Reset preferences cleanly
      await app2.press("id:nav-settings");
      await app2.waitFor("id:settings-tab-customize", { timeout: 10_000 });
      await app2.press("id:settings-tab-customize");
      await app2.waitFor("id:pref-reset-btn", { timeout: 10_000 });
      await app2.press("id:pref-reset-btn");
      await app2.wait(250);
    } finally {
      app1?.dispose();
      app2?.dispose();
    }
  },
  90_000,
);

test(
  "renders multi-series LineChart with axes and legend inside a Workspace Panel",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      if (!app.shows("id:panel-detach-btn")) {
        await app.press("id:toggle-workspace-panels-btn");
      }

      const ts0 = 1796778000000;
      const ts1 = 1796778300000;
      const ts2 = 1796778600000;
      const fmtLocal = (ms: number) => {
        const d = new Date(ms);
        return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
      };
      const expectedStart = fmtLocal(ts0);
      const expectedEnd = fmtLocal(ts2);

      const panelCode = [
        `import { View, Text } from "nsh";`,
        `import { LineChart } from "marklet:ui";`,
        `export const panel = { title: "Line Chart Probe", icon: "activity", order: 99 };`,
        `export default function ChartProbe() {`,
        `  const rows = [`,
        `    { time: "00:00", time_full: "00:00", ts_ms: ${ts0}, svc_0: 2, svc_1: 1, total: 3 },`,
        `    { time: "00:05", time_full: "00:05", ts_ms: ${ts1}, svc_0: 5, svc_1: 0, total: 5 },`,
        `    { time: "00:10", time_full: "00:10", ts_ms: ${ts2}, svc_0: 1, svc_1: 4, total: 5 },`,
        `  ];`,
        `  const series = [`,
        `    { key: "svc_0", label: "nbop", total: 8 },`,
        `    { key: "svc_1", label: "hs", total: 5 },`,
        `  ];`,
        `  return (`,
        `    <View style={{ gap: 8 }}>`,
        `      <Text>Multi-Series Fail Count</Text>`,
        `      <LineChart data={rows} xKey="time" xTimeKey="ts_ms" yKey="total" tooltipTitleKey="time_full" series={series} height={180} curve="linear" dot={false} xTicks={3} showYAxis showLegend />`,
        `    </View>`,
        `  );`,
        `}`,
      ].join("\n");

      const saveRes = await MarkletNative.request(
        "PUT",
        "/api/v1/workspaces/starter/panels/line_probe/source",
        JSON.stringify({ content: panelCode }),
      );
      expect(JSON.parse(saveRes).error).toBeUndefined();

      await app.press("id:toggle-workspace-panels-btn");
      await app.wait(100);
      if (!app.shows("id:panel-tab-line_probe")) {
        await app.press("id:toggle-workspace-panels-btn");
      }
      await app.waitFor("id:panel-tab-line_probe", { timeout: 10_000 });
      await app.press("id:panel-tab-line_probe");

      await app.waitUntil(
        () => {
          const texts = app.texts();
          return (
            texts.some((t) => t.includes("Multi-Series Fail Count")) &&
            texts.some((t) => t === "nbop") &&
            texts.some((t) => t === "hs") &&
            texts.some((t) => t === "8") &&
            texts.some((t) => t === "5") &&
            texts.some((t) => t === expectedStart) &&
            texts.some((t) => t === expectedEnd)
          );
        },
        { timeout: 12_000 },
      );

      expect(app.texts().some((t) => t.includes("Unsupported panel tag"))).toBe(false);
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/panels/line_probe",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "opens Sheet-backed panel source drawer and edits TimeField multi-rule schedule window",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      // 1. Open panel column & scaffold starter panel if needed, then verify Sheet source drawer
      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      if (!app.shows("id:panel-edit-source-btn") && !app.shows("id:panel-create-starter-btn")) {
        await app.press("id:toggle-workspace-panels-btn");
      }
      await app.waitUntil(
        () => app.shows("id:panel-edit-source-btn") || app.shows("id:panel-create-starter-btn"),
        { timeout: 10_000 },
      );
      if (app.shows("id:panel-create-starter-btn")) {
        await app.press("id:panel-create-starter-btn");
        await app.waitFor("id:panel-edit-source-btn", { timeout: 12_000 });
      }

      await app.press("id:panel-edit-source-btn");
      await app.waitFor("id:panel-source-drawer", { timeout: 10_000 });
      await app.waitFor("id:panel-source-editor", { timeout: 10_000 });
      await app.press("id:panel-close-source-btn");
      await app.waitFor("id:panel-source-editor", { state: "gone", timeout: 10_000 });
      await app.press("id:panel-collapse-btn");

      // 2. Open workflow schedule and verify TimeField multi-rule window controls
      await app.press("id:nav-workflows");
      await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
      await app.press("id:workflow-item-after_sale_qa");
      await app.waitFor("id:wf-node-start", { timeout: 10_000 });
      await app.press("id:wf-node-start");
      await app.waitFor("id:wf-schedule-toggle", { timeout: 10_000 });
      await app.press("id:wf-schedule-toggle");
      await app.waitFor("id:schedule-mode-multi", { timeout: 10_000 });
      await app.press("id:schedule-mode-multi");

      await app.waitFor("id:sched-rule-window-start-0", { timeout: 10_000 });
      await app.waitFor("id:sched-rule-window-end-0", { timeout: 10_000 });
      await app.press("id:sched-rule-window-clear-0");
      await app.waitFor("id:sched-rule-window-enable-0", { timeout: 10_000 });
      await app.press("id:sched-rule-window-enable-0");
      await app.waitFor("id:sched-rule-window-start-0", { timeout: 10_000 });

      await app.press("id:wf-schedule-clear-btn");
    } finally {
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "ScheduleEditor shows catch_up switch for cron schedules and auto-catch-up note for intervals",
  async () => {
    let appRef: Awaited<ReturnType<typeof open>> | null = null;
    try {
      const app = await open("./App.tsx", {
        platform: "macos",
        width: 1320,
        height: 840,
      });
      appRef = app;

      await app.waitFor("id:nav-workflows", { timeout: 15_000 });
      await app.press("id:nav-workflows");
      await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
      await app.press("id:workflow-item-after_sale_qa");
      await app.waitFor("id:wf-node-start", { timeout: 10_000 });
      await app.press("id:wf-node-start");
      await app.waitFor("id:wf-schedule-toggle", { timeout: 10_000 });
      await app.press("id:wf-schedule-toggle");

      // Default interval mode hides sched-catch-up-switch and shows interval auto-catch-up note
      await app.waitFor("id:sched-interval-catch-up-note", { timeout: 10_000 });
      expect(app.shows("id:sched-catch-up-switch")).toBe(false);

      // Switching to Cron mode reveals sched-catch-up-switch and hides interval note
      await app.press("id:sched-single-mode-cron");
      await app.waitFor("id:sched-catch-up-switch", { timeout: 10_000 });
      expect(app.shows("id:sched-interval-catch-up-note")).toBe(false);

      // Toggle catch_up on, then switch back to Interval mode
      await app.press("id:sched-catch-up-switch");
      await app.press("id:sched-single-mode-interval");
      await app.waitFor("id:sched-interval-catch-up-note", { timeout: 10_000 });
      expect(app.shows("id:sched-catch-up-switch")).toBe(false);

      await app.press("id:wf-schedule-clear-btn");
    } finally {
      appRef?.dispose();
    }
  },
  60_000,
);

test(
  "phase11 m4: Overview Needs me inline approval, Problem workflows & Healthy auto-runs split, Since last visit filter jump, and Workflows Suspended independence",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    const createdWorkflows: string[] = [];
    const createWf = async (name: string, content: string) => {
      const res = await MarkletNative.request(
        "POST",
        "/api/v1/workspaces/starter/workflows",
        JSON.stringify({ name, content }),
      );
      const parsed = JSON.parse(res);
      expect(parsed.error).toBeUndefined();
      createdWorkflows.push(name);
    };

    try {
      await app.waitFor("id:overview-page", { timeout: 15_000 });
      await app.waitFor("id:overview-needs-me-section", { timeout: 10_000 });
      await app.waitFor("id:overview-since-last-visit-section", { timeout: 10_000 });
      await app.waitFor("id:overview-healthy-autoruns-section", { timeout: 10_000 });

      // 1. Trigger a real pending approval -> verify collapsed Needs me Accordion -> expand -> approve inline -> toast appears
      await app.press("id:sidebar-new-run-btn");
      await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
      await app.press("id:modal-start-run-btn");
      await app.waitFor("id:approve-btn", { timeout: 20_000 });

      // Navigate back to Overview while approval is pending
      await app.press("id:nav-overview");
      await app.waitFor("id:overview-needs-me-accordion", { timeout: 10_000 });
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("crm.issue_refund")),
        { timeout: 10_000 },
      );
      // Collapsed by default
      expect(app.shows("id:approve-btn")).toBe(false);
      // Expand soonest inline accordion item (nth=0 in case an earlier test left an approval pending)
      await app.press("id:overview-needs-me-accordion >> text:crm.issue_refund >> nth=0");
      await app.waitFor("id:approve-btn", { timeout: 10_000 });
      expect(app.shows("id:approval-restart-notice")).toBe(false);
      // Approve directly inside Overview -> toast confirms approval & item clears
      await app.press("id:approve-btn");
      await app.waitUntil(() => !app.shows("id:approve-btn"), { timeout: 15_000 });
      await app.waitUntil(
        () =>
          app
            .texts()
            .some(
              (t) =>
                t.includes("Approved crm.issue_refund") || t.includes("已批准 crm.issue_refund"),
            ),
        { timeout: 10_000 },
      );
      await dismissVisibleToasts(app);

      // 2. Seed real Problem workflows (unconfigured_network + autorun_suspended) and Healthy auto-runs via daemon API
      const createToolRes = await MarkletNative.request(
        "POST",
        "/api/v1/workspaces/starter/tools/item",
        JSON.stringify({
          tool: {
            name: "m4.always_fail",
            type: "bash",
            description: "Always fails for M4 auto-run suspension test",
            command: "sh",
            args: ["-c", "echo 'upstream 503' >&2; exit 1"],
            timeout_ms: 5000,
            max_output_chars: 2000,
          },
        }),
      );
      expect(JSON.parse(createToolRes).error).toBeUndefined();

      await createWf(
        "m4_unconfigured_net",
        [
          "---",
          "name: m4_unconfigured_net",
          "title: VPN Report",
          "model: mock-smart",
          "schedule:",
          "  enabled: true",
          '  cron: "0 10 * * *"',
          "  network: missing_vpn",
          "---",
          "Say ok.",
        ].join("\n"),
      );
      await createWf(
        "m4_healthy_sched",
        [
          "---",
          "name: m4_healthy_sched",
          "title: Healthy Sync",
          "model: mock-smart",
          "schedule:",
          "  enabled: true",
          '  cron: "0 11 * * *"',
          "---",
          "Say ok.",
        ].join("\n"),
      );
      await createWf(
        "m4_suspend_wf",
        [
          "---",
          "name: m4_suspend_wf",
          "title: Failing Digest",
          "model: mock-smart",
          "schedule:",
          "  enabled: true",
          '  cron: "0 9 * * *"',
          "steps:",
          "  - id: fail_step",
          "    type: tool",
          "    tool: m4.always_fail",
          "    terminal: true",
          "---",
          "",
        ].join("\n"),
      );

      // Trigger 3 consecutive schedule-origin failures on m4_suspend_wf -> trips real Auto-run Suspension
      for (let i = 0; i < 3; i += 1) {
        const runRes = JSON.parse(
          await MarkletNative.request(
            "POST",
            "/api/v1/runs",
            JSON.stringify({
              workspace_id: "starter",
              workflow_name: "m4_suspend_wf",
              input: {},
              source: "schedule",
              origin: { kind: "schedule", detail: "0 9 * * *" },
            }),
          ),
        );
        const traceId = runRes?.run?.trace_id;
        expect(traceId).toBeTruthy();
        // Wait for each failing run to finish before starting next so streak transitions sequentially
        for (let tries = 0; tries < 40; tries += 1) {
          const detail = JSON.parse(
            await MarkletNative.request("GET", `/api/v1/runs/${traceId}`, undefined),
          );
          if (detail?.run?.status === "failed" || detail?.run?.status === "completed") break;
          await app.wait(100);
        }
      }

      // Navigate away and back to Overview so Overview refreshes problems & healthy auto-runs from daemon
      await app.press("id:nav-workflows");
      await app.waitFor("id:wf-dir-schedule-toggle-m4_suspend_wf", { timeout: 10_000 });

      // 3. Workflows list: Suspended badge + Resume button render independently of schedule.enabled Switch
      await app.waitFor("id:wf-autorun-suspended-badge-m4_suspend_wf", { timeout: 10_000 });
      await app.waitFor("id:wf-autorun-resume-m4_suspend_wf", { timeout: 10_000 });

      // Back to Overview -> verify Sidebar danger badge, Problem workflows rows, layout order, and Healthy auto-runs
      await app.press("id:nav-overview");
      await app.waitFor("id:nav-overview-problems-badge", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-workflows-section", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-row-m4_suspend_wf", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-row-m4_unconfigured_net", { timeout: 10_000 });
      expect(app.shows("id:overview-problem-action-m4_suspend_wf")).toBe(true);
      expect(app.shows("id:overview-problem-menu-m4_suspend_wf")).toBe(true);

      const needsBox = app.layout("id:overview-needs-me-section")!;
      const probBox = app.layout("id:overview-problem-workflows-section")!;
      const sinceBox = app.layout("id:overview-since-last-visit-section")!;
      expect(needsBox.y).toBeLessThan(probBox.y);
      expect(probBox.y).toBeLessThan(sinceBox.y);

      // Healthy auto-runs is collapsed by default; expanding shows m4_healthy_sched
      expect(app.shows("id:overview-healthy-autoruns-content")).toBe(false);
      await app.press("id:overview-healthy-autoruns-toggle");
      await app.waitFor("id:overview-healthy-row-m4_healthy_sched", { timeout: 10_000 });

      // Resuming m4_suspend_wf from Problem workflows clears its row cleanly WITHOUT a toast
      await dismissVisibleToasts(app);
      await app.press("id:overview-problem-action-m4_suspend_wf");
      await app.waitUntil(() => !app.shows("id:overview-problem-row-m4_suspend_wf"), {
        timeout: 10_000,
      });
      expect(app.shows("id:app-toast-stack")).toBe(false);

      // 4. Clicking "Since last visit" total runs button jumps to Runs with clearable Since last visit filter
      await app.waitFor("id:overview-since-count-total", { timeout: 10_000 });
      await app.press("id:overview-since-count-total");
      await app.waitFor("id:sessions-filter-since", { timeout: 10_000 });
      await app.press("id:sessions-filter-since");
      await app.waitUntil(() => !app.shows("id:sessions-filter-since"), { timeout: 10_000 });
    } finally {
      for (const name of createdWorkflows) {
        try {
          await MarkletNative.request(
            "DELETE",
            `/api/v1/workspaces/starter/workflows/${name}`,
            undefined,
          );
        } catch {
          // ignore cleanup errors
        }
      }
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/tools/item/m4.always_fail",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  90_000,
);


test(
  "creates and reopens an inline-script bash tool without splitting multi-line code into args",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    const multilineScript = 'target="$1"\necho "dir=$target"\necho "prefix={{prefix?}}"';
    try {
      await app.waitFor("id:nav-tools", { timeout: 15_000 });
      await app.press("id:nav-tools");
      await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
      await app.press("id:tools-tab-tools");
      await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
      await app.press("id:add-tool-source-btn");
      await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
      await app.press("id:add-tool-btn");

      await app.waitFor("id:tool-bash-mode-code", { timeout: 10_000 });
      await app.press("id:tool-bash-mode-code");
      await app.waitFor("id:tool-bash-code-input", { timeout: 10_000 });

      await app.type("id:tool-name-input", "inline_bash_demo");
      await app.type("id:tool-desc-input", "Inline multi-line bash tool");
      await app.type("id:tool-bash-code-input", multilineScript);
      await app.type("id:tool-args-input", "{{dir}}");

      await app.press("id:tool-save-btn");
      await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
      await app.waitFor("id:tool-row-inline_bash_demo", { timeout: 10_000 });

      await app.press("id:edit-tool-inline_bash_demo");
      await app.waitFor("id:tool-bash-code-input", { timeout: 10_000 });
      expect(app.shows("id:tool-command-input")).toBe(false);
      expect(app.value("id:tool-bash-code-input")).toBe(multilineScript);
      expect(app.value("id:tool-args-input")).toBe("{{dir}}");

      await app.press("id:tool-save-btn");
      await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });

      await app.press("id:tool-row-inline_bash_demo");
      await app.waitFor("id:execute-tool-test-btn", { timeout: 10_000 });
      expect(app.texts().some((t) => t.includes("dir"))).toBe(true);
      expect(app.texts().some((t) => t.includes("prefix"))).toBe(true);
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/tools/item/inline_bash_demo",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "creates a new blank workspace from NewWorkspaceDialog, switches into it, and shows empty workflows",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    let createdWorkspaceId: string | null = null;
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
      await app.press("id:settings-tab-workspaces");

      await app.waitFor("id:settings-new-workspace-btn", { timeout: 10_000 });
      await app.press("id:settings-new-workspace-btn");

      await app.waitFor("id:new-ws-name-input", { timeout: 10_000 });
      await app.waitFor("id:new-ws-default-path-preview", { timeout: 10_000 });

      await app.type("id:new-ws-name-input", "Ops Team");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("/ops-team") || t.includes("\\ops-team")),
        { timeout: 10_000 },
      );

      await app.press("id:new-ws-submit");
      await app.waitUntil(
        () =>
          !app.shows("id:new-workspace-dialog") &&
          app.accessibility("id:workspace-switcher")?.label === "Ops Team" &&
          app.texts().filter((t) => t === "Ops Team").length >= 2,
        { timeout: 15_000 },
      );

      const wsRaw = await MarkletNative.request("GET", "/api/v1/workspaces", undefined);
      const wsList = (JSON.parse(wsRaw) as { workspaces: { id: string; name: string }[] })
        .workspaces;
      const created = wsList.find((w) => w.name === "Ops Team" && w.id.startsWith("ops-team-"));
      expect(created).toBeTruthy();
      createdWorkspaceId = created!.id;

      await app.press("id:nav-workflows");
      await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
      const wfsRaw = await MarkletNative.request(
        "GET",
        `/api/v1/workspaces/${encodeURIComponent(createdWorkspaceId)}/workflows`,
        undefined,
      );
      const wfs = (JSON.parse(wfsRaw) as { workflows: unknown[] }).workflows;
      expect(wfs.length).toBe(0);
    } finally {
      try {
        await MarkletNative.request(
          "PUT",
          "/api/v1/preferences",
          JSON.stringify({ active_workspace_id: "starter" }),
        );
        if (createdWorkspaceId) {
          await MarkletNative.request(
            "DELETE",
            `/api/v1/workspaces/${encodeURIComponent(createdWorkspaceId)}`,
            undefined,
          );
        }
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "configures x-secret in ToolEditorDialog and picks secret refs in ToolTester and NewRunDialog",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    const toolName = "secret_picker_demo";
    const wfName = "secret_picker_wf";

    try {
      await app.waitFor("id:nav-tools", { timeout: 15_000 });

      const wfRes = JSON.parse(
        await MarkletNative.request(
          "POST",
          "/api/v1/workspaces/starter/workflows",
          JSON.stringify({
            name: wfName,
            content: [
              "---",
              `name: ${wfName}`,
              "description: Secret Picker Test Workflow",
              "model: mock-smart",
              "input_schema:",
              "  type: object",
              "  properties:",
              "    webhook_url:",
              "      type: string",
              "      title: Webhook URL",
              "      x-secret: true",
              '      default: "${OPENAI_API_KEY}"',
              "steps:",
              "  - id: done",
              "    type: tool",
              "    tool: crm.get_order",
              "    args:",
              '      order_id: "ORD-1"',
              "    terminal: true",
              "---",
              "",
            ].join("\n"),
          }),
        ),
      );
      expect(wfRes.error).toBeUndefined();

      await app.press("id:nav-tools");
      await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
      await app.press("id:tools-tab-tools");
      await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
      await app.press("id:add-tool-source-btn");
      await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
      await app.press("id:add-tool-btn");

      await app.waitFor("id:tool-type-ts", { timeout: 10_000 });
      await app.press("id:tool-type-ts");
      await app.type("id:tool-name-input", toolName);
      await app.press("id:tool-ts-source-code");

      await app.waitFor("id:tool-advanced-section", { timeout: 10_000 });
      await app.press("id:tool-advanced-section");

      await app.waitFor("id:tool-add-param-btn", { timeout: 10_000 });
      await app.press("id:tool-add-param-btn");
      await app.waitFor("id:tool-param-name-0", { timeout: 10_000 });
      await app.type("id:tool-param-name-0", "webhook_url");
      await app.waitFor("id:tool-param-secret-0", { timeout: 10_000 });
      await app.press("id:tool-param-secret-0");

      await app.press("id:tool-param-mode-json");
      await app.waitFor("id:tool-schema-json-input", { timeout: 10_000 });
      const editedSchema = JSON.parse(app.value("id:tool-schema-json-input") ?? "{}") as {
        properties?: Record<string, Record<string, unknown>>;
      };
      expect(editedSchema.properties?.webhook_url?.["x-secret"]).toBe(true);

      await app.press("id:tool-save-btn");
      await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
      await app.waitFor(`id:tool-row-${toolName}`, { timeout: 10_000 });

      await app.press(`id:tool-row-${toolName}`);
      await app.waitFor("id:tool-test-field-webhook_url-secret-picker", { timeout: 10_000 });
      const toolInputBox = app.layout("id:tool-test-field-webhook_url");
      const toolPickerBox = app.layout("id:tool-test-field-webhook_url-secret-picker");
      expect(toolInputBox).not.toBeNull();
      expect(toolPickerBox).not.toBeNull();
      expect(toolPickerBox!.height).toBe(toolInputBox!.height);
      expect(toolPickerBox!.y).toBe(toolInputBox!.y);
      await app.press("id:tool-test-field-webhook_url-secret-picker");
      await app.waitFor("id:tool-test-field-webhook_url-secret-picker-opt-OPENAI_API_KEY", {
        timeout: 10_000,
      });
      const optBox = app.layout("id:tool-test-field-webhook_url-secret-picker-opt-OPENAI_API_KEY");
      expect(optBox).not.toBeNull();
      expect(optBox!.width).toBeGreaterThanOrEqual(250);
      await app.press("id:tool-test-field-webhook_url-secret-picker-opt-OPENAI_API_KEY");
      expect(app.value("id:tool-test-field-webhook_url")).toBe("${OPENAI_API_KEY}");

      await app.type("id:tool-test-field-webhook_url", ",");
      await app.press("id:tool-test-field-webhook_url-secret-picker");
      await app.waitFor("id:tool-test-field-webhook_url-secret-picker-opt-GEMINI_API_KEY", {
        timeout: 10_000,
      });
      await app.press("id:tool-test-field-webhook_url-secret-picker-opt-GEMINI_API_KEY");
      expect(app.value("id:tool-test-field-webhook_url")).toBe("${OPENAI_API_KEY},${GEMINI_API_KEY}");

      await app.press("id:nav-workflows");
      await app.waitFor(`id:workflow-item-${wfName}`, { timeout: 10_000 });
      await app.press("id:sidebar-new-run-btn");
      await app.waitFor("id:new-run-workflow-select", { timeout: 10_000 });
      await app.press("id:new-run-workflow-select");
      await app.waitFor(`text:${wfName} — Secret Picker Test Workflow`, { timeout: 10_000 });
      await app.press(`text:${wfName} — Secret Picker Test Workflow`);
      await app.waitFor("id:new-run-field-webhook_url-secret-picker", { timeout: 10_000 });
      const newRunInputBox = app.layout("id:new-run-field-webhook_url");
      const newRunPickerBox = app.layout("id:new-run-field-webhook_url-secret-picker");
      expect(newRunInputBox).not.toBeNull();
      expect(newRunPickerBox).not.toBeNull();
      expect(newRunPickerBox!.height).toBe(newRunInputBox!.height);
      expect(newRunPickerBox!.y).toBe(newRunInputBox!.y);
      expect(app.value("id:new-run-field-webhook_url")).toBe("${OPENAI_API_KEY}");

      await app.press("id:new-run-field-webhook_url-secret-picker");
      await app.waitFor("id:new-run-field-webhook_url-secret-picker-opt-GEMINI_API_KEY", {
        timeout: 10_000,
      });
      await app.press("id:new-run-field-webhook_url-secret-picker-opt-GEMINI_API_KEY");
      expect(app.value("id:new-run-field-webhook_url")).toBe("${GEMINI_API_KEY}");
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          `/api/v1/workspaces/starter/tools/item/${toolName}`,
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      try {
        await MarkletNative.request(
          "DELETE",
          `/api/v1/workspaces/starter/workflows/${wfName}`,
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "stores and updates secret remark without re-entering value and displays it in Settings and SecretRefInput",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    const secretKey = "CUSTOM_REMARK_HOOK";
    const secretVal = "https://example.invalid/secret-hook-value";
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-secrets", { timeout: 10_000 });
      await app.press("id:settings-tab-secrets");

      await app.waitFor("id:add-secret-btn", { timeout: 10_000 });
      await app.press("id:add-secret-btn");
      await app.waitFor("id:secret-editor-dialog", { timeout: 10_000 });

      await app.type("id:secret-key-input", secretKey);
      await app.type("id:secret-value-input", secretVal);
      await app.type("id:secret-remark-input", "研发群机器人");
      await app.press("id:secret-save-btn");
      await app.waitUntil(() => !app.shows("id:secret-editor-dialog"), { timeout: 10_000 });

      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes(secretKey)) &&
          app.texts().some((t) => t.includes("研发群机器人")) &&
          !app.texts().some((t) => t.includes(secretVal)),
        { timeout: 10_000 },
      );

      // Re-open Set... modal -> remark is prefilled, leave secret value blank, update only remark
      await app.waitFor(`id:secret-set-btn-${secretKey}`, { timeout: 10_000 });
      await app.press(`id:secret-set-btn-${secretKey}`);
      await app.waitFor("id:secret-editor-dialog", { timeout: 10_000 });
      expect(app.value("id:secret-remark-input")).toBe("研发群机器人");
      expect(app.value("id:secret-value-input")).toBe("");

      await app.clear("id:secret-remark-input");
      await app.type("id:secret-remark-input", "业务群机器人");
      await app.press("id:secret-save-btn");
      await app.waitUntil(() => !app.shows("id:secret-editor-dialog"), { timeout: 10_000 });

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("业务群机器人")),
        { timeout: 10_000 },
      );

      // Confirm secret remains set and picker displays key · remark
      const secretsRes = JSON.parse(
        await MarkletNative.request("GET", "/api/v1/workspaces/starter/secrets", undefined),
      ) as { secrets: Array<{ key: string; is_set: boolean; remark?: string }> };
      const savedEntry = secretsRes.secrets.find((s) => s.key === secretKey);
      expect(savedEntry?.is_set).toBe(true);
      expect(savedEntry?.remark).toBe("业务群机器人");

      await app.press("id:nav-tools");
      await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
      await app.press("id:tools-tab-tools");
      await app.waitFor("id:tool-row-wecom_notify", { timeout: 10_000 });
      await app.press("id:tool-row-wecom_notify");
      await app.waitFor("id:tool-test-field-webhook_url-secret-picker", { timeout: 10_000 });
      await app.press("id:tool-test-field-webhook_url-secret-picker");
      await app.waitUntil(
        () =>
          app.texts().some(
            (t) => t.includes(`${secretKey} · 业务群机器人`),
          ),
        { timeout: 10_000 },
      );
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          `/api/v1/secrets/${secretKey}`,
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "wraps secondary Runs filters and scrolls origin Segmented and PageBar actions horizontally when narrow",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:nav-sessions", { timeout: 15_000 });
      await app.press("id:nav-sessions");
      await app.waitFor("id:sessions-origin-all", { timeout: 10_000 });
      await app.waitFor("id:sessions-origin-scroll", { timeout: 10_000 });
      await app.waitFor("id:sessions-page-bar-actions-scroll", { timeout: 10_000 });
      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 10_000 });

      const collapsedInitialPanel = app.shows("id:panel-collapse-btn");
      if (collapsedInitialPanel) {
        await app.press("id:panel-collapse-btn");
        await app.waitUntil(() => !app.shows("id:panel-collapse-btn"), { timeout: 5_000 });
      }

      const wideAll = app.layout("id:sessions-origin-all")!;
      const wideDebug = app.layout("id:sessions-origin-debug")!;
      const wideNewRun = app.layout("id:sessions-new-run-btn")!;
      const widePanelToggle = app.layout("id:toggle-workspace-panels-btn")!;
      expect(wideAll.width).toBeGreaterThan(0);
      expect(wideAll.clipped).toBe(false);
      expect(wideDebug.width).toBeGreaterThan(0);
      expect(wideDebug.clipped).toBe(false);
      expect(wideNewRun.width).toBeGreaterThan(0);
      expect(wideNewRun.clipped).toBe(false);
      expect(widePanelToggle.width).toBeGreaterThan(0);
      expect(widePanelToggle.clipped).toBe(false);

      await app.setViewport(560, 720);
      await app.wait(60);

      const barBox = app.layout("id:sessions-secondary-filters")!;
      const scrollBox = app.layout("id:sessions-origin-scroll")!;
      expect(scrollBox.width).toBeGreaterThan(0);
      expect(scrollBox.x + scrollBox.width).toBeLessThanOrEqual(barBox.x + barBox.width + 1);

      await app.scroll("id:sessions-origin-scroll", 300);
      expect(app.layout("id:sessions-origin-debug")?.clipped).toBe(false);
      await app.press("id:sessions-origin-debug");

      expect(app.layout("id:toggle-workspace-panels-btn")?.clipped).toBe(false);
      await app.scroll("id:sessions-page-bar-actions-scroll", 600);
      expect(app.layout("id:sessions-new-run-btn")?.clipped).toBe(false);
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "Quick Trigger: deep link pre-fills NewRunDialog without auto-run, clipboard button fills input, and Settings persists shortcut",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      clipboard: JSON.stringify({ question: "Clipboard pasted question" }),
    });
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:quick-run-shortcut-mod-shift-m", { timeout: 10_000 });
      await app.press("id:quick-run-shortcut-mod-shift-m");
      await app.waitFor("id:quick-run-shortcut-input", { timeout: 5_000 });
      expect(app.texts("id:quick-run-shortcut-input").join("")).toMatch(/(⌘|Ctrl).*M/i);
      await app.press("id:quick-run-shortcut-clear");
      await app.waitUntil(
        () => !/(⌘|Ctrl).*M/i.test(app.texts("id:quick-run-shortcut-input").join("")),
        { timeout: 5_000 },
      );
      await app.press("id:quick-run-shortcut-mod-shift-m");
      await app.waitUntil(
        () => /(⌘|Ctrl).*M/i.test(app.texts("id:quick-run-shortcut-input").join("")),
        { timeout: 5_000 },
      );

      // Open via marklet:// deep link (even with &autorun=1, it must NOT start without confirmation)
      await app.openWithUrl("marklet://run/after_sale_qa?order_id=ORD-DEEP-1&autorun=1");
      await app.waitFor("id:new-run-dialog", { timeout: 10_000 });
      await app.waitFor("id:new-run-field-order_id", { timeout: 10_000 });
      await app.waitUntil(() => app.value("id:new-run-field-order_id") === "ORD-DEEP-1", {
        timeout: 5_000,
      });

      // Manual Paste from clipboard fills question while preserving pre-filled order_id
      await app.waitFor("id:new-run-paste-clipboard", { timeout: 5_000 });
      await app.press("id:new-run-paste-clipboard");
      await app.waitUntil(
        () => app.value("id:new-run-field-question") === "Clipboard pasted question",
        { timeout: 5_000 },
      );
      expect(app.value("id:new-run-field-order_id")).toBe("ORD-DEEP-1");

      // Confirm and run manually
      await app.press("id:modal-start-run-btn");
      await app.waitUntil(() => !app.shows("id:new-run-dialog"), { timeout: 10_000 });
    } finally {
      app.dispose();
    }
  },
  60_000,
);

test(
  "Multimodal: SchemaInputForm uploads pasted data:image/ URI in NewRunDialog and renders thumbnail preview",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:nav-workflows", { timeout: 15_000 });
      await MarkletNative.request(
        "PUT",
        "/api/v1/workspaces/starter/workflows/ui_vision_demo",
        JSON.stringify({
          content: `---
name: ui_vision_demo
title: UI Vision Demo
model: mock-smart
images:
  - "{{input.screenshot}}"
input_schema:
  type: object
  required:
    - screenshot
  properties:
    screenshot:
      type: string
      format: image
      title: Screenshot
---
Inspect screenshot.
`,
        }),
      );

      await app.press("id:nav-workflows");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("ui_vision_demo") || t.includes("UI Vision Demo")),
        { timeout: 10_000 },
      );

      await app.openWithUrl("marklet://run/ui_vision_demo");
      await app.waitFor("id:new-run-dialog", { timeout: 10_000 });
      await app.waitFor("id:new-run-field-screenshot", { timeout: 10_000 });

      const tinyPngUri =
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
      await app.paste("id:new-run-field-screenshot", { text: tinyPngUri });

      await app.waitFor("id:new-run-field-screenshot-preview", { timeout: 10_000 });
      await app.waitUntil(
        () => /attachments[\\/][0-9a-f]{64}\.png$/i.test(app.value("id:new-run-field-screenshot") ?? ""),
        { timeout: 10_000 },
      );

      await app.press("id:modal-start-run-btn");
      await app.waitUntil(() => !app.shows("id:new-run-dialog"), { timeout: 10_000 });

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("[attached_images: 1]")),
        { timeout: 15_000 },
      );
    } finally {
      app.dispose();
    }
  },
  60_000,
);

test(
  "Web Search: configures global builtin.web_search provider in Settings -> Networks and persists preferences",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-networks", { timeout: 10_000 });
      await app.press("id:settings-tab-networks");

      await app.waitFor("id:web-search-settings-group", { timeout: 10_000 });
      await app.press("id:web-search-provider-select");
      await app.waitFor("id:web-search-provider-select-opt-tavily", { timeout: 5_000 });
      await app.press("id:web-search-provider-select-opt-tavily");

      await app.waitFor("id:web-search-api-key-input", { timeout: 5_000 });
      await app.type("id:web-search-api-key-input", "${TAVILY_API_KEY}");
      await app.press("id:save-web-search-btn");
      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes("Web search settings saved") || t.includes("已保存网页搜索配置")),
        { timeout: 10_000 },
      );

      const rawPrefs = await MarkletNative.request("GET", "/api/v1/preferences", null);
      const parsed = JSON.parse(rawPrefs) as {
        preferences?: {
          web_search?: { provider?: string; api_key?: string; max_results?: number };
        };
      };
      expect(parsed.preferences?.web_search?.provider).toBe("tavily");
      expect(parsed.preferences?.web_search?.api_key).toBe("${TAVILY_API_KEY}");
      expect(parsed.preferences?.web_search?.max_results).toBe(5);
    } finally {
      app.dispose();
    }
  },
  45_000,
);

function findAccessibilityNodes(
  root: ReturnType<Awaited<ReturnType<typeof open>>["accessibility"]>,
  pred: (node: NonNullable<typeof root>) => boolean,
): NonNullable<typeof root>[] {
  const out: NonNullable<typeof root>[] = [];
  const visit = (node: typeof root) => {
    if (!node) return;
    if (pred(node)) out.push(node);
    for (const child of node.children ?? []) {
      visit(child);
    }
  };
  visit(root);
  return out;
}

test(
  "NSH 0.10.0: ComboboxField unifies workspace timezone selection and custom IANA input",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
      await app.press("id:settings-tab-workspaces");

      await app.waitFor("id:ws-timezone-combobox", { timeout: 10_000 });
      await app.waitFor("id:ws-timezone-input", { timeout: 10_000 });
      expect(app.shows("id:ws-timezone-preset-select")).toBe(false);
      expect(app.shows("id:ws-reveal-btn-starter")).toBe(true);

      await app.clear("id:ws-timezone-input");
      await app.type("id:ws-timezone-input", "Europe/Paris");
      await app.press("id:ws-time-save-btn");
      await app.waitUntil(
        () =>
          app.texts().some(
            (t) => t.includes("Saved workspace timezone") || t.includes("已保存工作区时区"),
          ),
        { timeout: 10_000 },
      );
      expect(app.value("id:ws-timezone-input")).toBe("Europe/Paris");
    } finally {
      try {
        await app.clear("id:ws-timezone-input");
        await app.type("id:ws-timezone-input", "UTC");
        await app.press("id:ws-time-save-btn");
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "NSH 0.10.0: native cross-view step drag and drop reorders workflow steps in WorkflowFlowCanvas",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:nav-workflows", { timeout: 15_000 });
      await MarkletNative.request(
        "PUT",
        "/api/v1/workspaces/starter/workflows/dnd_flow_reorder_e2e",
        JSON.stringify({
          content: `---
name: dnd_flow_reorder_e2e
title: DnD Flow E2E
model: mock-smart
steps:
  - id: first_step
    type: llm
    title: First Step
  - id: second_step
    type: llm
    title: Second Step
    terminal: true
---
## first_step
First prompt.

## second_step
Second prompt.
`,
        }),
      );

      await app.press("id:nav-workflows");
      await app.waitFor("id:workflow-item-dnd_flow_reorder_e2e", { timeout: 15_000 });
      await app.press("id:workflow-item-dnd_flow_reorder_e2e");

      await app.waitFor("id:wf-step-drag-second_step", { timeout: 10_000 });
      await app.waitFor("id:wf-drop-slot-root-0", { timeout: 10_000 });
      expect(app.shows("id:wf-editor-file-menu-btn")).toBe(true);

      const firstBefore = app.layout("id:wf-step-node-first_step");
      const secondBefore = app.layout("id:wf-step-node-second_step");
      expect(firstBefore).toBeTruthy();
      expect(secondBefore).toBeTruthy();
      expect(firstBefore!.y).toBeLessThan(secondBefore!.y);

      await app.drag("id:wf-step-drag-second_step", "id:wf-drop-slot-root-0");

      await app.waitUntil(() => {
        const a = app.layout("id:wf-step-node-first_step");
        const b = app.layout("id:wf-step-node-second_step");
        return Boolean(a && b && b.y < a.y);
      }, { timeout: 10_000 });

      await app.press("id:save-workflow-btn");
      await app.waitUntil(
        () =>
          app.texts().some(
            (t) => t.includes("Saved dnd_flow_reorder_e2e.md") || t.includes("已保存"),
          ),
        { timeout: 10_000 },
      );

      const wfJson = await MarkletNative.request(
        "GET",
        "/api/v1/workspaces/starter/workflows/dnd_flow_reorder_e2e",
        null,
      );
      const body = JSON.parse(wfJson) as { workflow?: { parsed?: { steps?: { id: string }[] } } };
      expect(body.workflow?.parsed?.steps?.map((s) => s.id)).toEqual([
        "second_step",
        "first_step",
      ]);
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/workflows/dnd_flow_reorder_e2e",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  60_000,
);

test(
  "NSH 0.10.0: Toast accessibility role grades info/success as status and danger as alert",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-networks", { timeout: 10_000 });
      await app.press("id:settings-tab-networks");

      // 1. Trigger a danger toast (missing API key for Tavily) -> role="alert"
      await app.waitFor("id:web-search-provider-select", { timeout: 10_000 });
      await app.press("id:web-search-provider-select");
      await app.waitFor("id:web-search-provider-select-opt-tavily", { timeout: 5_000 });
      await app.press("id:web-search-provider-select-opt-tavily");
      await app.clear("id:web-search-api-key-input");
      await app.press("id:save-web-search-btn");
      await app.waitFor("id:app-toast-stack", { timeout: 10_000 });

      await app.waitUntil(() => {
        const tree = app.accessibility();
        const alerts = findAccessibilityNodes(tree, (n) => n.role === "alert");
        return alerts.some((n) => n.name.includes("API Key") || n.name.includes("凭据"));
      }, { timeout: 5_000 });

      await dismissVisibleToasts(app);

      // 2. Trigger a success toast (resetting web search to disabled) -> role="status"
      await app.press("id:web-search-provider-select");
      await app.waitFor("id:web-search-provider-select-opt-disabled", { timeout: 5_000 });
      await app.press("id:web-search-provider-select-opt-disabled");
      await app.press("id:save-web-search-btn");
      await app.waitFor("id:app-toast-stack", { timeout: 10_000 });

      await app.waitUntil(() => {
        const tree = app.accessibility();
        const statuses = findAccessibilityNodes(tree, (n) => n.role === "status");
        return statuses.some(
          (n) => n.name.includes("Web search settings saved") || n.name.includes("已保存网页搜索配置"),
        );
      }, { timeout: 5_000 });
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "NSH 0.10.0: WorkspaceDock hosts multiple workspace panels with tab switching and toolbar controls",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 15_000 });
      if (!app.shows("id:panel-collapse-btn")) {
        await app.press("id:toggle-workspace-panels-btn");
      }
      await app.waitUntil(
        () =>
          app.shows("id:panel-create-starter-btn") || app.shows("id:panel-new-btn"),
        { timeout: 10_000 },
      );

      if (app.shows("id:panel-create-starter-btn")) {
        await app.press("id:panel-create-starter-btn");
        await app.waitFor("id:workspace-panel-dock", { timeout: 12_000 });
      }
      await app.waitFor("id:panel-new-btn", { timeout: 10_000 });
      await app.press("id:panel-new-btn");
      await app.waitFor("id:panel-tab-companion-2", { timeout: 12_000 });

      expect(app.shows("id:panel-tab-companion")).toBe(true);
      expect(app.shows("id:panel-edit-source-btn")).toBe(true);
      expect(app.shows("id:panel-reload-btn")).toBe(true);

      await app.press("id:panel-tab-companion");
      await app.waitUntil(() => {
        const dockTree = app.accessibility("id:workspace-panel-dock");
        const tabs = findAccessibilityNodes(dockTree, (n) => n.role === "tab");
        return tabs.length >= 2 && tabs[0].selected === true && tabs[1].selected === false;
      }, { timeout: 5_000 });

      await app.press("id:panel-tab-companion-2");
      await app.waitUntil(() => {
        const dockTree = app.accessibility("id:workspace-panel-dock");
        const tabs = findAccessibilityNodes(dockTree, (n) => n.role === "tab");
        return tabs.length >= 2 && tabs[0].selected === false && tabs[1].selected === true;
      }, { timeout: 5_000 });

      await app.press("id:panel-collapse-btn");
      await app.waitUntil(() => !app.shows("id:workspace-panel-dock"), { timeout: 5_000 });
    } finally {
      for (const name of ["companion", "companion-2"]) {
        try {
          await MarkletNative.request(
            "DELETE",
            `/api/v1/workspaces/starter/panels/${name}`,
            undefined,
          );
        } catch {
          // ignore cleanup errors
        }
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "floating translucent PageBar and Sidebar header show scroll-edge hairline on scroll, reset on tab switch, and step aside for YAML CodeEditor",
  async () => {
    const isTransparentBorder = (color?: string) => !color || color.toLowerCase().endsWith("00");
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 620,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:overview-page-bar", { timeout: 15_000 });
      await app.waitFor("id:overview-scroll", { timeout: 10_000 });

      // 1. Overview floating PageBar sits at y=0 over full-height Scroll with transparent bottom hairline at rest
      const overviewBar = app.layout("id:overview-page-bar")!;
      const overviewScroll = app.layout("id:overview-scroll")!;
      expect(overviewBar.y).toBe(0);
      expect(overviewBar.height).toBe(52);
      expect(overviewScroll.y).toBe(0);
      expect(isTransparentBorder(app.viewStyle("id:overview-page-bar")?.borderColors?.[2])).toBe(
        true,
      );

      // 2. Settings floating PageBar reveals hairline on scroll, keeps pointer events above Scroll, and resets on tab switch
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-page-bar", { timeout: 10_000 });
      await app.waitFor("id:settings-scroll", { timeout: 10_000 });
      expect(isTransparentBorder(app.viewStyle("id:settings-page-bar")?.borderColors?.[2])).toBe(
        true,
      );

      await app.scroll("id:settings-scroll", 160);
      await app.waitUntil(
        () => !isTransparentBorder(app.viewStyle("id:settings-page-bar")?.borderColors?.[2]),
        { timeout: 5_000 },
      );

      await app.press("id:settings-tab-models");
      await app.waitUntil(
        () => isTransparentBorder(app.viewStyle("id:settings-page-bar")?.borderColors?.[2]),
        { timeout: 5_000 },
      );

      // 3. Tools & Connections floats over list Scroll, and switches to non-floating flow above full-bleed YAML CodeEditor
      await app.press("id:nav-tools");
      await app.waitFor("id:tools-page-bar", { timeout: 10_000 });
      await app.press("id:tools-tab-connections");
      await app.waitFor("id:tools-connections-scroll", { timeout: 10_000 });
      expect(app.layout("id:tools-page-bar")?.y).toBe(0);
      expect(app.layout("id:tools-connections-scroll")?.y).toBe(0);
      expect(isTransparentBorder(app.viewStyle("id:tools-page-bar")?.borderColors?.[2])).toBe(true);

      await app.press("id:tools-overflow-menu-btn");
      await app.waitFor("id:connections-yaml-toggle", { timeout: 5_000 });
      await app.press("id:connections-yaml-toggle");
      await app.waitFor("id:connections-yaml-editor", { timeout: 10_000 });

      const yamlBar = app.layout("id:tools-page-bar")!;
      const yamlEditor = app.layout("id:connections-yaml-editor")!;
      expect(yamlBar.y).toBe(0);
      expect(yamlEditor.y).toBeGreaterThanOrEqual(yamlBar.height);
      expect(isTransparentBorder(app.viewStyle("id:tools-page-bar")?.borderColors?.[2])).toBe(
        false,
      );

      // 4. Sidebar floating WindowTitleBar glides over sidebar-scroll and triggers scroll-edge hairline
      await app.setViewport(1320, 260);
      await app.wait(60);
      expect(app.layout("id:sidebar-title-bar")?.y).toBe(0);
      expect(app.layout("id:sidebar-scroll")?.y).toBe(0);
      expect(isTransparentBorder(app.viewStyle("id:sidebar-title-bar")?.borderColors?.[2])).toBe(
        true,
      );

      await app.scroll("id:sidebar-scroll", 70);
      await app.waitUntil(
        () => !isTransparentBorder(app.viewStyle("id:sidebar-title-bar")?.borderColors?.[2]),
        { timeout: 5_000 },
      );
      expect(app.layout("id:workspace-switcher")!.y).toBeLessThan(52);
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "spring layout transitions glide Sidebar (mod+b), Right Panel (mod+\\), and sliding primary nav pill cleanly",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: false,
    });
    try {
      await app.waitFor("id:sidebar-nav-selection-pill", { timeout: 15_000 });
      await app.waitFor("id:nav-overview", { timeout: 10_000 });

      // 1. Sliding primary nav pill owns the active fill while rows stay transparent and ARIA-selected
      expect(app.accessibility("id:nav-overview")?.selected).toBe(true);
      expect(app.accessibility("id:nav-workflows")?.selected).toBe(false);
      expect(app.viewStyle("id:nav-overview")?.backgroundColor).toBeUndefined();
      expect(app.viewStyle("id:sidebar-nav-selection-pill")?.opacity).toBe(1);
      expect(app.viewStyle("id:sidebar-nav-selection-pill")?.backgroundColor).toBeTruthy();

      const overviewRow = app.layout("id:nav-overview")!;
      const pillInitial = app.layout("id:sidebar-nav-selection-pill")!;
      expect(pillInitial.width).toBe(overviewRow.width);
      expect(pillInitial.height).toBe(overviewRow.height);

      await app.press("id:nav-workflows");
      await app.waitFor("id:workflows-directory-page-bar", { timeout: 10_000 });
      expect(app.accessibility("id:nav-overview")?.selected).toBe(false);
      expect(app.accessibility("id:nav-workflows")?.selected).toBe(true);
      expect(app.viewStyle("id:nav-workflows")?.backgroundColor).toBeUndefined();
      expect(app.viewStyle("id:sidebar-nav-selection-pill")?.opacity).toBe(1);

      // 2. Switching to Settings fades the primary nav pill to opacity 0; returning fades back in cleanly
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-page-bar", { timeout: 10_000 });
      await app.waitUntil(
        () => app.viewStyle("id:sidebar-nav-selection-pill")?.opacity === 0,
        { timeout: 5_000 },
      );

      await app.press("id:nav-overview");
      await app.waitFor("id:overview-page-bar", { timeout: 10_000 });
      await app.waitUntil(
        () => app.viewStyle("id:sidebar-nav-selection-pill")?.opacity === 1,
        { timeout: 5_000 },
      );

      // 3. Sidebar mod+b collapse & expand transitions width (264 <-> 0) and page corner radii (16 <-> 0)
      expect(app.layout("id:sidebar-shell")?.width).toBe(264);
      expect(app.layout("id:main-page-shell")?.x).toBe(264);
      expect(app.viewStyle("id:main-page-shell")?.cornerRadii?.[0]).toBe(16);
      expect(app.viewStyle("id:main-page-shell")?.cornerRadii?.[3]).toBe(16);

      await app.keyboard.press("mod+b");
      await app.waitUntil(
        () =>
          !app.shows("id:nav-overview") &&
          (app.layout("id:sidebar-shell")?.width ?? 0) === 0 &&
          app.layout("id:main-page-shell")?.x === 0 &&
          (app.viewStyle("id:main-page-shell")?.cornerRadii?.[0] ?? 0) === 0,
        { timeout: 5_000 },
      );

      await app.keyboard.press("mod+b");
      await app.waitUntil(
        () =>
          app.shows("id:nav-overview") &&
          app.layout("id:sidebar-shell")?.width === 264 &&
          app.layout("id:main-page-shell")?.x === 264 &&
          app.viewStyle("id:main-page-shell")?.cornerRadii?.[0] === 16,
        { timeout: 5_000 },
      );

      // 4. Right panel mod+\ expand & collapse resizes primary workbench pane without locking input
      const paneWidthClosed = app.layout("id:primary-workbench-pane")!.width;
      await app.keyboard.press("mod+\\");
      await app.waitFor("id:panel-collapse-btn", { timeout: 10_000 });
      expect(app.layout("id:primary-workbench-pane")!.width).toBeLessThan(paneWidthClosed);

      await app.keyboard.press("mod+\\");
      await app.waitUntil(
        () =>
          !app.shows("id:panel-collapse-btn") &&
          app.layout("id:primary-workbench-pane")?.width === paneWidthClosed,
        { timeout: 5_000 },
      );
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "Overview knowledge gap dismiss clears exiting testIDs, fades gently under reducedMotion, and shows completion toast",
  async () => {
    const wfName = "item6_gap_fade_e2e";
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await app.waitFor("id:overview-page", { timeout: 15_000 });

      const wfMd = [
        "---",
        `name: ${wfName}`,
        "title: Item 6 Gap Fade",
        "inputs:",
        "  question:",
        "    type: string",
        "    default: How does reduced motion dismiss work?",
        "steps:",
        "  - id: done_step",
        "    type: end",
        "    output: Static answer",
        "---",
        "",
      ].join("\n");
      const createRes = JSON.parse(
        await MarkletNative.request(
          "POST",
          "/api/v1/workspaces/starter/workflows",
          JSON.stringify({ name: wfName, content: wfMd }),
        ),
      );
      expect(createRes.error).toBeUndefined();

      const runRes = JSON.parse(
        await MarkletNative.request(
          "POST",
          "/api/v1/runs",
          JSON.stringify({
            workspace_id: "starter",
            workflow_name: wfName,
            input: { question: "How does reduced motion dismiss work?" },
            origin: { kind: "manual" },
          }),
        ),
      ) as { run?: { trace_id?: string } };
      const traceId = runRes?.run?.trace_id;
      expect(traceId).toBeTruthy();

      let runCompleted = false;
      for (let attempt = 0; attempt < 100; attempt += 1) {
        const res = JSON.parse(
          await MarkletNative.request("GET", `/api/v1/runs/${traceId}`, undefined),
        ) as { detail?: { run?: { status?: string } }; run?: { status?: string } };
        const st = res.detail?.run?.status ?? res.run?.status;
        if (st === "completed") {
          runCompleted = true;
          break;
        }
        await app.wait(40);
      }
      expect(runCompleted).toBe(true);

      const fbRes = JSON.parse(
        await MarkletNative.request(
          "POST",
          `/api/v1/runs/${traceId}/feedback`,
          JSON.stringify({
            rating: "down",
            correction: "Clarify reduced-motion cross-fade timing.",
            source: "studio",
          }),
        ),
      );
      expect(fbRes.error).toBeUndefined();

      await app.press("id:overview-gaps-refresh-btn");
      await app.waitFor("id:overview-gap-card-0", { timeout: 10_000 });
      expect(app.shows("id:overview-gap-add-eval-0")).toBe(true);
      expect(app.shows("id:overview-gap-write-kb-0")).toBe(true);
      expect(app.shows("id:overview-gap-trace-0")).toBe(true);
      expect(app.shows("id:overview-gap-dismiss-0")).toBe(true);

      await dismissVisibleToasts(app);
      await app.press("id:overview-gap-dismiss-0");

      await app.waitUntil(
        () =>
          !app.shows("id:overview-gap-card-0") &&
          !app.shows("id:overview-gap-add-eval-0") &&
          !app.shows("id:overview-gap-write-kb-0") &&
          !app.shows("id:overview-gap-trace-0") &&
          !app.shows("id:overview-gap-dismiss-0") &&
          app
            .texts()
            .some(
              (t) =>
                t.includes("Dismissed knowledge gap") || t.includes("已忽略该知识缺口"),
            ),
        { timeout: 10_000 },
      );

      await app.waitFor("id:overview-knowledge-gaps-empty", { timeout: 5_000 });
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          `/api/v1/workspaces/starter/workflows/${wfName}`,
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  45_000,
);

test(
  "applies size-specific optical tracking, toolbar icon craft, and inline model metadata hierarchy",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:overview-page", { timeout: 15_000 });

      // 1. Optical tracking & leading across display headlines, segmented controls, and KPI metrics
      const approx = (actual: number, expected: number) => Math.abs(actual - expected) < 0.005;
      const workbenchTitle = app.spanStyle("text:Workspace Workbench");
      expect(workbenchTitle.fontSize).toBe(20);
      expect(workbenchTitle.lineHeight).toBe(26);
      expect(approx(workbenchTitle.letterSpacing, -0.4)).toBe(true);

      const segLabel = app.spanStyle("id:overview-range-today >> text:Today");
      expect(segLabel.fontSize).toBe(12);
      expect(approx(segLabel.letterSpacing, 0.12)).toBe(true);

      await app.press("id:overview-usage-cost-toggle");
      await app.waitFor("id:overview-kpi-runs", { timeout: 10_000 });
      const kpiTexts = app.texts();
      const runsLabelIdx = kpiTexts.indexOf("Workflow Runs");
      expect(runsLabelIdx).toBeGreaterThan(-1);
      const metricVal = app.spanStyle(`id:overview-kpi-runs >> text:${kpiTexts[runsLabelIdx + 1]}`);
      expect(metricVal.fontSize).toBe(22);
      expect(metricVal.lineHeight).toBe(28);
      expect(approx(metricVal.letterSpacing, -0.4)).toBe(true);

      // 2. ToolsPageHeader overflow trigger uses nsh-icon instead of Unicode "…" and opens menu cleanly
      await app.press("id:nav-tools");
      await app.waitFor("id:tools-overflow-menu-btn", { timeout: 10_000 });
      expect(app.shows("id:tools-overflow-menu-btn >> text:…")).toBe(false);
      await app.press("id:tools-overflow-menu-btn");
      await app.waitFor("id:tools-tab-yaml", { timeout: 5_000 });
      await app.keyboard.press("Escape");
      await app.waitUntil(() => !app.shows("id:tools-tab-yaml"), { timeout: 5_000 });

      // 3. SettingsGroup tracking, Field tracking, and ModelsSettingsTab inline metadata hierarchy
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-models", { timeout: 10_000 });
      await app.press("id:settings-tab-models");
      await app.waitFor("id:model-meta-mock-smart", { timeout: 10_000 });

      const groupTitle = app.spanStyle("text:Configured models");
      expect(groupTitle.fontSize).toBe(15);
      expect(approx(groupTitle.letterSpacing, -0.15)).toBe(true);

      expect(app.shows("id:model-meta-mock-smart >> text:·")).toBe(true);
      const metaDot = app.spanStyle("id:model-meta-mock-smart >> text:·");
      expect(metaDot.fontSize).toBe(12.5);

      await app.press("id:settings-tab-secrets");
      await app.waitFor("id:add-secret-btn", { timeout: 10_000 });
      await app.press("id:add-secret-btn");
      await app.waitFor("id:secret-editor-dialog", { timeout: 10_000 });
      const fieldLabel = app.spanStyle("id:secret-editor-dialog >> text:Variable Name");
      expect(fieldLabel.fontSize).toBe(13);
      expect(approx(fieldLabel.letterSpacing, 0.05)).toBe(true);
      const fieldDesc = app.spanStyle(
        "id:secret-editor-dialog >> text:Optional note describing what this secret is used for.",
      );
      expect(fieldDesc.fontSize).toBe(12.5);
      expect(approx(fieldDesc.letterSpacing, 0.12)).toBe(true);
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "prunes orphaned Customize settings while preserving preference exports and guards destructive deletions",
  async () => {
    // 1. Underlying preferences.ts compatibility exports stay intact
    setShowTestRunnerByDefault(false);
    expect(getShowTestRunnerByDefault()).toBe(false);
    setRecentRunsLimit(15);
    expect(getRecentRunsLimit()).toBe(15);
    resetPreferences();
    expect(getShowTestRunnerByDefault()).toBe(true);
    expect(getRecentRunsLimit()).toBe(8);

    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    const seenDialogs: Array<{ title: string; message: string }> = [];
    try {
      // 2. CustomizeSettingsTab hides dead controls and keeps live Visual/Markdown + Quick Runs/Needs attention
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-customize", { timeout: 10_000 });
      await app.press("id:settings-tab-customize");
      await app.waitFor("id:pref-editor-visual", { timeout: 10_000 });

      expect(app.shows("id:pref-editor-visual")).toBe(true);
      expect(app.shows("id:pref-editor-markdown")).toBe(true);
      expect(app.shows("id:pref-editor-split")).toBe(false);
      expect(app.shows("id:pref-test-runner-switch")).toBe(false);
      expect(app.shows("id:pref-sidebar-quickRuns")).toBe(true);
      expect(app.shows("id:pref-sidebar-approvals")).toBe(true);
      expect(app.shows("id:pref-sidebar-running")).toBe(false);
      expect(app.shows("id:pref-sidebar-recent")).toBe(false);
      expect(
        app.texts().some((t) => t.includes("Recent runs limit") || t.includes("最近运行显示条数")),
      ).toBe(false);

      // 3. Quick-Run Preset & Custom Template deletions require confirmation (cancel preserves, confirm removes)
      await dismissVisibleToasts(app);
      await app.press("id:settings-add-preset-btn");
      await app.waitFor("id:quick-run-preset-dialog", { timeout: 10_000 });
      await app.type("id:preset-title-input", "Item9GuardPreset");
      await app.press("id:preset-save-btn");
      await app.waitUntil(() => !app.shows("id:quick-run-preset-dialog"), { timeout: 10_000 });
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Item9GuardPreset")),
        { timeout: 5_000 },
      );

      await app.press("id:nav-workflows");
      await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
      await app.press("id:workflow-item-after_sale_qa");
      await app.waitFor("id:wf-editor-save-template-btn", { timeout: 10_000 });
      await app.press("id:wf-editor-save-template-btn");
      await app.waitFor("id:save-template-dialog", { timeout: 10_000 });
      await app.clear("id:template-name-input");
      await app.type("id:template-name-input", "Item9GuardTemplate");
      await app.press("id:save-template-submit-btn");
      await app.waitUntil(() => !app.shows("id:save-template-dialog"), { timeout: 10_000 });

      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-customize", { timeout: 10_000 });
      await app.press("id:settings-tab-customize");
      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes("Item9GuardPreset")) &&
          app.texts().some((t) => t.includes("Item9GuardTemplate")),
        { timeout: 10_000 },
      );
      await dismissVisibleToasts(app);

      const cancelDialog = (d: { title?: string | null; message?: string | null; buttons: string[] }) => {
        seenDialogs.push({ title: d.title ?? "", message: d.message ?? "" });
        return d.buttons.find((b) => b === "Cancel" || b === "取消") ?? null;
      };

      app.onDialog(cancelDialog);
      await app.press("label:Remove preset Item9GuardPreset");
      expect(seenDialogs[seenDialogs.length - 1]?.title.includes("Item9GuardPreset")).toBe(true);
      expect(app.texts().some((t) => t.includes("Item9GuardPreset"))).toBe(true);

      await app.press("label:Remove template Item9GuardTemplate");
      expect(seenDialogs[seenDialogs.length - 1]?.title.includes("Item9GuardTemplate")).toBe(true);
      expect(app.texts().some((t) => t.includes("Item9GuardTemplate"))).toBe(true);

      app.onDialog(
        (d) => d.buttons.find((b) => b === "Remove" || b === "删除" || b === "移除") ?? null,
      );
      await app.press("label:Remove preset Item9GuardPreset");
      await app.waitUntil(
        () => !app.texts().some((t) => t.includes("Item9GuardPreset")),
        { timeout: 5_000 },
      );
      await app.press("label:Remove template Item9GuardTemplate");
      await app.waitUntil(
        () => !app.texts().some((t) => t.includes("Item9GuardTemplate")),
        { timeout: 5_000 },
      );

      // 4. Keychain Secret removal requires confirmation and explicitly names referenced_by models
      await app.press("id:settings-tab-models");
      await app.waitFor("id:add-model-btn", { timeout: 10_000 });
      await app.press("id:add-model-btn");
      await app.waitFor("id:model-editor-dialog", { timeout: 10_000 });
      await app.press("id:model-preset-openrouter");
      await app.clear("id:model-name-input");
      await app.type("id:model-name-input", "item9-ref-model");
      await app.clear("id:model-api-key-ref-input");
      await app.type("id:model-api-key-ref-input", "${ITEM9_REF_KEY}");
      await app.type("id:model-secret-value-input", "sk-item9-secret-val");
      await app.press("id:model-save-btn");
      await app.waitUntil(() => !app.shows("id:model-editor-dialog"), { timeout: 10_000 });

      await app.press("id:settings-tab-secrets");
      await app.waitFor("id:secret-remove-btn-ITEM9_REF_KEY", { timeout: 10_000 });
      await dismissVisibleToasts(app);

      app.onDialog(cancelDialog);
      await app.press("id:secret-remove-btn-ITEM9_REF_KEY");
      const secDialog = seenDialogs[seenDialogs.length - 1]!;
      expect(secDialog.title.includes("ITEM9_REF_KEY")).toBe(true);
      expect(secDialog.message.includes("config/models.yaml")).toBe(true);
      expect(secDialog.message.includes("item9-ref-model")).toBe(true);
      expect(app.shows("id:secret-remove-btn-ITEM9_REF_KEY")).toBe(true);

      app.onDialog((d) => d.buttons.find((b) => b === "Remove" || b === "移除") ?? null);
      await app.press("id:secret-remove-btn-ITEM9_REF_KEY");
      await app.waitUntil(
        () => !app.shows("id:secret-remove-btn-ITEM9_REF_KEY"),
        { timeout: 10_000 },
      );

      // 5. Workspace Panel deletion guards panels/<name>.tsx permanent file deletion via confirmDestructiveAction
      await app.press("id:nav-overview");
      await app.waitFor("id:toggle-workspace-panels-btn", { timeout: 10_000 });
      if (!app.shows("id:workspace-panel-column")) {
        await app.press("id:toggle-workspace-panels-btn");
        await app.waitFor("id:workspace-panel-column", { timeout: 10_000 });
      }
      await app.waitUntil(
        () => app.shows("id:panel-new-btn") || app.shows("id:panel-create-starter-btn"),
        { timeout: 10_000 },
      );
      if (app.shows("id:panel-create-starter-btn")) {
        await app.press("id:panel-create-starter-btn");
      } else {
        await app.press("id:panel-new-btn");
      }
      await app.waitUntil(
        () => app.shows("id:panel-tab-companion") || app.shows("id:panel-tab-companion-2"),
        { timeout: 12_000 },
      );
      const createdPanel = app.shows("id:panel-tab-companion-2") ? "companion-2" : "companion";
      await app.press(`id:panel-tab-${createdPanel}`);
      await app.waitFor("id:panel-edit-source-btn", { timeout: 10_000 });
      await dismissVisibleToasts(app);
      await app.press("id:panel-edit-source-btn");
      await app.waitFor("id:panel-delete-btn", { timeout: 10_000 });

      app.onDialog(cancelDialog);
      await app.press("id:panel-delete-btn");
      const panelDialog = seenDialogs[seenDialogs.length - 1]!;
      expect(panelDialog.title.includes(`panels/${createdPanel}.tsx`)).toBe(true);
      expect(panelDialog.message.includes(`panels/${createdPanel}.tsx`)).toBe(true);
      expect(app.shows("id:panel-delete-btn")).toBe(true);

      app.onDialog((d) => d.buttons.find((b) => b === "Delete" || b === "删除") ?? null);
      await app.press("id:panel-delete-btn");
      await app.waitFor("id:panel-delete-btn", { state: "gone", timeout: 10_000 });
      await app.waitUntil(() => !app.shows(`id:panel-tab-${createdPanel}`), { timeout: 10_000 });
      if (app.shows("id:panel-collapse-btn")) {
        await app.press("id:panel-collapse-btn");
      }
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/models/item9-ref-model",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  60_000,
);

test(
  "UI Gallery momentum projection & rubber-banding specimen projects flick detents, compresses boundary overshoots, and honors reducedMotion",
  async () => {
    const parseOvershootPair = (texts: string[]): { raw: number; rb: number } | null => {
      const line = texts.find(
        (t) => (t.startsWith("Overshoot:") || t.startsWith("越界阻尼:")) && t.includes("→"),
      );
      if (!line) return null;
      const m = /(-?\d+)pt\s*→\s*(-?\d+)pt/.exec(line);
      if (!m) return null;
      return { raw: Number(m[1]), rb: Number(m[2]) };
    };

    const scrollToMomentumSpecimen = async (targetApp: Awaited<ReturnType<typeof open>>) => {
      try {
        await targetApp.wheel("id:settings-scroll", { y: 3600 });
      } catch {
        await targetApp.scroll("id:settings-scroll", 3600);
      }
    };

    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: false,
    });
    try {
      await openUiGallery(app);
      await scrollToMomentumSpecimen(app);
      await app.waitFor("id:gallery-momentum", { timeout: 10_000 });
      await app.waitFor("id:gallery-momentum-puck", { timeout: 10_000 });

      expect(app.accessibility("id:gallery-momentum-puck")?.role).toBe("adjustable");
      expect(app.accessibility("id:gallery-momentum-puck")?.value).toBe("0%");
      expect(app.texts().some((t) => t === "spring.momentum")).toBe(true);

      // 1. Moderate flick from 0% projects onto the 50% detent and settles natively via spring.momentum
      await app.press("id:gallery-momentum-flick-mid");
      await app.waitUntil(
        () =>
          app.accessibility("id:gallery-momentum-puck")?.value === "50%" &&
          app.texts().some((t) => t === "spring.momentum"),
        { timeout: 5_000 },
      );
      expect(
        app.texts().some((t) => (t.startsWith("Detent:") || t.startsWith("吸附点:")) && t.includes("50%")),
      ).toBe(true);

      // 2. Fast flick from 0% projects past 50% straight onto the 100% detent
      await app.press("id:gallery-momentum-flick-end");
      await app.waitUntil(
        () =>
          app.accessibility("id:gallery-momentum-puck")?.value === "100%" &&
          app.texts().some((t) => t === "spring.momentum"),
        { timeout: 5_000 },
      );

      // 3. Boundary pull controls compress ±120pt overshoots via rubberband() and snap back on release
      await app.press("id:gallery-momentum-pull-left");
      const leftPull = parseOvershootPair(app.texts());
      expect(leftPull).not.toBeNull();
      expect(leftPull!.raw).toBe(-120);
      expect(leftPull!.rb < 0 && leftPull!.rb > -120).toBe(true);

      await app.press("id:gallery-momentum-release");
      await app.waitUntil(
        () => {
          const pair = parseOvershootPair(app.texts());
          return (
            pair?.raw === 0 &&
            pair?.rb === 0 &&
            app.accessibility("id:gallery-momentum-puck")?.value === "0%" &&
            app.texts().some((t) => t === "spring.momentum")
          );
        },
        { timeout: 5_000 },
      );

      await app.press("id:gallery-momentum-pull-right");
      const rightPull = parseOvershootPair(app.texts());
      expect(rightPull).not.toBeNull();
      expect(rightPull!.raw).toBe(120);
      expect(rightPull!.rb > 0 && rightPull!.rb < 120).toBe(true);

      await app.press("id:gallery-momentum-release");
      await app.waitUntil(
        () =>
          parseOvershootPair(app.texts())?.raw === 0 &&
          app.accessibility("id:gallery-momentum-puck")?.value === "100%",
        { timeout: 5_000 },
      );

      // 4. Direct pointer manipulation: dragAndHold past left bound shows live rubber-banding, drop snaps back,
      // and a short brisk pointer flick rightwards projects forward via release velocity
      await app.press("id:gallery-momentum-reset");
      expect(app.accessibility("id:gallery-momentum-puck")?.value).toBe("0%");

      await app.dragAndHold("id:gallery-momentum-puck", { x: -100 }, { hold: 20 });
      const heldDrag = parseOvershootPair(app.texts());
      expect(heldDrag).not.toBeNull();
      expect(heldDrag!.raw < -50).toBe(true);
      expect(heldDrag!.rb < 0 && Math.abs(heldDrag!.rb) < Math.abs(heldDrag!.raw)).toBe(true);

      await app.wait(100);
      await app.drop();
      await app.waitUntil(
        () =>
          parseOvershootPair(app.texts())?.raw === 0 &&
          app.accessibility("id:gallery-momentum-puck")?.value === "0%",
        { timeout: 5_000 },
      );

      await app.drag("id:gallery-momentum-puck", { x: 90 }, { hold: 20 });
      await app.waitUntil(
        () => app.accessibility("id:gallery-momentum-puck")?.value !== "0%",
        { timeout: 5_000 },
      );
    } finally {
      app.dispose();
    }

    // 5. Under reducedMotion: true, flicks and boundary releases snap instantaneously without spring oscillation
    const appReduced = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      reducedMotion: true,
    });
    try {
      await openUiGallery(appReduced);
      await scrollToMomentumSpecimen(appReduced);
      await appReduced.waitFor("id:gallery-momentum", { timeout: 10_000 });

      expect(
        appReduced
          .texts()
          .some((t) => t === "instant (reduceMotion)" || t === "瞬时定位 (减少动态)"),
      ).toBe(true);

      await appReduced.press("id:gallery-momentum-flick-end");
      expect(appReduced.accessibility("id:gallery-momentum-puck")?.value).toBe("100%");
      expect(
        appReduced
          .texts()
          .some((t) => t === "spring.momentum" || t === "spring.momentum · active"),
      ).toBe(false);

      await appReduced.press("id:gallery-momentum-pull-left");
      expect(parseOvershootPair(appReduced.texts())?.raw).toBe(-120);
      await appReduced.press("id:gallery-momentum-release");
      expect(parseOvershootPair(appReduced.texts())?.raw).toBe(0);
      expect(appReduced.accessibility("id:gallery-momentum-puck")?.value).toBe("0%");
    } finally {
      appReduced.dispose();
    }
  },
  90_000,
);

test("toolRegistryUtils and ToolEditorDialog decouple side_effect from require_approval on bash and ts tools", async () => {
  expect(supportsSideEffectToggle("bash")).toBe(true);
  expect(supportsSideEffectToggle("ts")).toBe(true);
  expect(supportsSideEffectToggle("http")).toBe(false);
  expect(supportsSideEffectToggle("sql")).toBe(false);

  expect(isSideEffectTool({ require_approval: false, side_effect: false })).toBe(false);
  expect(isSideEffectTool({ require_approval: false, side_effect: true })).toBe(true);
  expect(isSideEffectTool({ require_approval: true, side_effect: false })).toBe(true);

  const loadedUnapprovedSideEffect = resolveInitialToolDraft(
    {
      name: "worktree_coder",
      type: "bash",
      description: "Mutates worktree unattended",
      command: "echo",
      args: ["ok"],
      timeout_ms: 10_000,
      max_output_chars: 8_000,
      require_approval: false,
      side_effect: true,
    },
    null,
  );
  expect(loadedUnapprovedSideEffect.requireApproval).toBe(false);
  expect(loadedUnapprovedSideEffect.sideEffect).toBe(true);

  const builtPayload = buildValidatedToolPayload({
    ...loadedUnapprovedSideEffect,
    paramMode: "form",
    baseSchema: null,
    params: [],
    schemaText: "{}",
  });
  expect(builtPayload.error).toBeUndefined();
  expect(builtPayload.payload?.require_approval).toBe(false);
  expect(builtPayload.payload?.side_effect).toBe(true);

  const app = await open("./App.tsx", {
    platform: "macos",
    width: 1320,
    height: 840,
  });
  const toolName = "adr19_unattended_se_tool";
  try {
    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
    await app.press("id:tools-tab-tools");
    await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
    await app.press("id:add-tool-source-btn");
    await app.waitFor("id:add-tool-btn", { timeout: 10_000 });
    await app.press("id:add-tool-btn");

    await app.waitFor("id:tool-type-bash", { timeout: 10_000 });
    await app.press("id:tool-type-bash");
    await app.type("id:tool-name-input", toolName);
    await app.type("id:tool-desc-input", "Runs side-effecting bash without approval");
    await app.type("id:tool-command-input", "echo");
    await app.type("id:tool-args-input", "ok");

    // Toggle side_effect ON while keeping require_approval OFF
    await app.waitFor("id:tool-side-effect-switch", { timeout: 10_000 });
    expect(app.accessibility("id:tool-require-approval-switch")?.checked).toBe("false");
    expect(app.accessibility("id:tool-side-effect-switch")?.checked).toBe("false");
    await app.press("id:tool-side-effect-switch");
    await app.waitUntil(
      () =>
        app.accessibility("id:tool-side-effect-switch")?.checked === "true" &&
        app.accessibility("id:tool-require-approval-switch")?.checked === "false",
      { timeout: 5_000 },
    );

    await app.press("id:tool-save-btn");
    await app.waitUntil(() => !app.shows("id:tool-editor-dialog"), { timeout: 10_000 });
    await app.waitFor(`id:tool-row-${toolName}`, { timeout: 10_000 });
    await app.waitFor(`id:tool-side-effect-badge-${toolName}`, { timeout: 10_000 });

    // Re-open editor and verify side_effect persisted independently of require_approval
    await app.press(`id:edit-tool-${toolName}`);
    await app.waitFor("id:tool-side-effect-switch", { timeout: 10_000 });
    expect(app.accessibility("id:tool-side-effect-switch")?.checked).toBe("true");
    expect(app.accessibility("id:tool-require-approval-switch")?.checked).toBe("false");

    // Switching to TypeScript preserves independent side_effect toggle
    await app.press("id:tool-type-ts");
    await app.waitFor("id:tool-side-effect-switch", { timeout: 10_000 });
    expect(app.accessibility("id:tool-side-effect-switch")?.checked).toBe("true");

    // Toggle require_approval ON independently without clearing side_effect
    await app.press("id:tool-require-approval-switch");
    await app.waitUntil(
      () =>
        app.accessibility("id:tool-require-approval-switch")?.checked === "true" &&
        app.accessibility("id:tool-side-effect-switch")?.checked === "true",
      { timeout: 5_000 },
    );

    const overviewRaw = await MarkletNative.request(
      "GET",
      "/api/v1/workspaces/starter/tools?include_raw=false",
      undefined,
    );
    const overview = JSON.parse(overviewRaw) as {
      tools: Array<{ name: string; require_approval: boolean; side_effect: boolean }>;
      tool_configs: Array<{ name: string; require_approval: boolean; side_effect?: boolean }>;
    };
    const unified = overview.tools.find((t) => t.name === toolName);
    const cfg = overview.tool_configs.find((t) => t.name === toolName);
    expect(unified?.require_approval).toBe(false);
    expect(unified?.side_effect).toBe(true);
    expect(cfg?.require_approval).toBe(false);
    expect(cfg?.side_effect).toBe(true);
  } finally {
    try {
      await MarkletNative.request(
        "DELETE",
        `/api/v1/workspaces/starter/tools/item/${toolName}`,
        undefined,
      );
    } catch {
      // ignore cleanup errors
    }
    app.dispose();
  }
}, 60_000);

test("ADR-0018/0019 Published Workflow contract, serializer round-trip, UI toggle & directory badge", async () => {
  // 1. Serializer & advanced config counter round-trip
  const parsedPub: import("./src/store/types").ParsedWorkflow = {
    name: "pub_contract_demo",
    title: "Published Demo",
    description: "External contract workflow",
    model: "",
    published: true,
    max_depth: 3,
    max_context_chars: undefined,
    max_tool_steps: 5,
    max_workflow_steps: 50,
    timeout: null,
    allowed_actors: ["alice@acme.com"],
    triggers: [],
    token_budget: null,
    conversation: null,
    schedule: null,
    input_schema: {
      type: "object",
      properties: { q: { type: "string" } },
      required: ["q"],
    },
    output_schema: {
      type: "object",
      properties: { answer: { type: "string" } },
    },
    steps: [{ id: "done", type: "end" }],
    raw_markdown: "",
    frontmatter_end_line: 10,
  };
  const { doc: baseDoc, markdown: pubMd } = createWorkflow({ kind: "parsed", parsed: parsedPub });
  expect(baseDoc.published).toBe(true);
  expect(countWorkflowAdvancedConfig(baseDoc)).toBeGreaterThanOrEqual(2);
  expect(pubMd).toContain("published: true");

  const { doc: privateDoc, markdown: privateMd } = createWorkflow({
    kind: "parsed",
    parsed: {
      name: "priv_demo",
      description: "Internal",
      model: "",
      published: false,
      max_depth: 3,
      max_context_chars: undefined,
      max_tool_steps: 5,
      max_workflow_steps: 50,
      timeout: null,
      allowed_actors: [],
      triggers: [],
      token_budget: null,
      conversation: null,
      schedule: null,
      input_schema: null,
      output_schema: null,
      steps: [{ id: "done", type: "end" }],
      raw_markdown: "",
      frontmatter_end_line: 6,
    },
  });
  expect(privateDoc.published).toBeUndefined();
  expect(privateMd).not.toContain("published:");

  // 2. Diagnostic mapping for Published contract & unapproved host side-effect
  const pubDiags = [
    {
      line: 2,
      column: 0,
      end_line: 2,
      end_column: 80,
      severity: "error" as const,
      code: "PUBLISHED_WORKFLOW_MISSING_CONTRACT",
      message: "Published workflow `pub_contract_demo` must declare output_schema",
      target: { kind: "workflow" as const },
      field: "published",
    },
    {
      line: 2,
      column: 0,
      end_line: 2,
      end_column: 80,
      severity: "error" as const,
      code: "PUBLISHED_WORKFLOW_MISSING_ACTORS",
      message: "Published workflow `pub_contract_demo` must declare non-empty `allowed_actors`",
      target: { kind: "workflow" as const },
      field: "published",
    },
    {
      line: 12,
      column: 0,
      end_line: 12,
      end_column: 80,
      severity: "warning" as const,
      code: "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT",
      message: "Published workflow `pub_contract_demo` step `code` can reach unapproved side-effecting host tool `unattended_coder`",
      target: { kind: "step" as const, step_id: "code" },
      field: "tool",
    },
  ];
  const parsedWithCodeStep: import("./src/store/types").ParsedWorkflow = {
    ...parsedPub,
    steps: [{ id: "code", type: "tool", tool: "unattended_coder" }],
  };
  const pubIndex = indexWorkflowDiagnostics(pubDiags, parsedWithCodeStep);
  const wfFields = pubIndex.fieldsFor({ kind: "workflow" });
  const codeFields = pubIndex.fieldsFor({ kind: "step", stepId: "code" });
  expect(wfFields.published?.severity).toBe("error");
  expect(wfFields.published?.messages.length).toBe(2);
  expect(codeFields.tool?.severity).toBe("warning");

  // 3. Full-stack UI E2E: toggle published in Configure panel, observe missing-contract diagnostic, publish valid contract, verify Directory badge
  const app = await open("./App.tsx", {
    platform: "macos",
    width: 1320,
    height: 840,
  });
  const wfName = "adr18_pub_ui_wf";
  try {
    await app.waitFor("id:nav-workflows", { timeout: 15_000 });

    // Contract check: every built-in template in workflowDocument parses & validates with 0 errors in marklet-core
    for (const tpl of [
      "simple",
      "tool_pipeline",
      "investigate",
      "decision_loop",
      "composable_loop_router",
      "data_qa_assistant",
      "scheduled_script",
      "event_trigger",
      "blank",
    ] as const) {
      const { markdown } = createWorkflow({
        kind: "template",
        name: `tpl_valid_${tpl}`,
        title: `Template ${tpl}`,
        template: tpl,
        defaultModel: "mock-smart",
        firstTool: {
          name: "query_order_db",
          source: "builtin",
          description: "Query order",
          require_approval: false,
          side_effect: false,
          timeout_ms: 5000,
          max_output_chars: 4000,
          parameters: {
            type: "object",
            properties: { order_id: { type: "string" } },
            required: ["order_id"],
          },
        },
        dataQa: { sqlSelections: [], knowledgeConnections: [], actorGroups: [] },
        schedule: { expression: "every 5m", toolName: "query_order_db" },
        trigger: { preset: "webhook" },
      });
      const valRes = JSON.parse(
        await MarkletNative.request(
          "POST",
          "/api/v1/workspaces/starter/workflows/validate",
          JSON.stringify({ content: markdown, name: `tpl_valid_${tpl}` }),
        ),
      ) as {
        workflow: {
          parsed: unknown | null;
          diagnostics?: Array<{
            severity: string;
            code: string;
            message: string;
            target?: { kind: string };
            field?: string | null;
          }>;
        };
      };
      expect(valRes.workflow.parsed).not.toBeNull();
      const errs = (valRes.workflow.diagnostics ?? []).filter((d) => d.severity === "error");
      if (tpl === "blank") {
        expect(errs.map((e) => e.code)).toEqual(["EMPTY_STEPS"]);
        expect(errs[0]?.target).toEqual({ kind: "workflow" });
        expect(errs[0]?.field).toBe("steps");
      } else {
        expect(errs).toEqual([]);
      }
    }

    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-new-chooser", { timeout: 10_000 });
    await app.type("id:wf-chooser-title-input", wfName);
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(() => !app.shows("id:wf-new-chooser"), { timeout: 10_000 });

    await app.waitFor("id:wf-view-visual", { timeout: 10_000 });
    await app.press("id:wf-view-visual");
    await app.waitFor("id:wf-panel-mode-configure", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-configure");
    await app.waitFor("id:wf-settings-advanced", { timeout: 10_000 });
    if (!app.shows("id:wf-setting-published")) {
      await app.press("id:wf-settings-advanced");
      await app.waitFor("id:wf-setting-published", { timeout: 10_000 });
    }
    expect(app.accessibility("id:wf-setting-published")?.checked).toBe("false");
    await app.press("id:wf-setting-published");
    await app.waitUntil(
      () => app.accessibility("id:wf-setting-published")?.checked === "true",
      { timeout: 5_000 },
    );

    // Inline diagnostic callout appears right below wf-setting-published when contract/actors are incomplete
    await app.waitFor("id:wf-diag-workflow-published", { timeout: 10_000 });

    // Switch to source and confirm published: true was serialized, then supply full valid contract
    await app.press("id:wf-view-source");
    await app.waitFor("id:wf-markdown-editor", { timeout: 10_000 });
    expect(app.value("id:wf-markdown-editor")).toContain("published: true");

    await app.clear("id:wf-markdown-editor");
    await app.paste("id:wf-markdown-editor", {
      text: [
        "---",
        `name: ${wfName}`,
        "description: Published MCP workflow E2E",
        "published: true",
        'allowed_actors: ["alice@acme.com"]',
        "input_schema:",
        "  type: object",
        "  properties:",
        "    q:",
        "      type: string",
        "output_schema:",
        "  type: object",
        "  properties:",
        "    ok:",
        "      type: boolean",
        'steps: [{"id":"done","type":"end"}]',
        "---",
        "",
        "## done",
        "ok",
      ].join("\n"),
    });

    await app.press("id:save-workflow-btn");
    await app.waitUntil(
      () => !app.texts().some((t) => t === "unsaved" || t === "未保存"),
      { timeout: 10_000 },
    );

    // Verify Directory view badge reflects Published · MCP
    await app.press("id:nav-workflows");
    await app.waitFor(`id:wf-published-badge-${wfName}`, { timeout: 10_000 });
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Published · MCP") || t.includes("已发布 · MCP")),
      { timeout: 5_000 },
    );
  } finally {
    try {
      await MarkletNative.request(
        "DELETE",
        `/api/v1/workspaces/starter/workflows/${wfName}`,
        undefined,
      );
    } catch {
      // ignore cleanup errors
    }
    app.dispose();
  }
}, 60_000);

test(
  "aggregates cross-workspace Needs me, Problem workflows, Sidebar badges, and Since last visit external delegations with Workspace | All toggle",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    let wsOpsId: string | null = null;
    let aprOpsId: string | null = null;

    try {
      await app.waitFor("id:nav-overview", { timeout: 15_000 });
      await app.press("id:nav-overview");
      await app.waitFor("id:overview-scope-all", { timeout: 10_000 });
      expect(app.accessibility("id:overview-scope-all")?.selected).toBe(true);

      // Leave Overview so `markOverviewVisitedIfActive()` captures a fresh `last_overview_visit_at`
      // timestamp strictly before we seed our cross-workspace external runs.
      await app.press("id:nav-sessions");
      await app.waitFor("id:sessions-new-run-btn", { timeout: 10_000 });
      await app.wait(100);

      // Create second workspace ("Ops Support") while keeping "starter" as active workspace
      const wsResRaw = await MarkletNative.request(
        "POST",
        "/api/v1/workspaces",
        JSON.stringify({
          name: "Ops Support",
          seed_if_empty: false,
          create_if_missing: true,
        }),
      );
      const wsRes = JSON.parse(wsResRaw) as { workspace: { id: string; name: string } };
      wsOpsId = wsRes.workspace.id;

      await MarkletNative.request(
        "PUT",
        "/api/v1/preferences",
        JSON.stringify({ active_workspace_id: "starter" }),
      );

      // Add deterministic bash tools to Ops Support (gated, always_fail, fast ping)
      for (const tool of [
        {
          name: "ops.gated",
          type: "bash",
          description: "Gated ops command",
          command: "sh",
          args: ["-c", "echo ok"],
          require_approval: true,
        },
        {
          name: "ops.always_fail",
          type: "bash",
          description: "Always exits 1",
          command: "sh",
          args: ["-c", "exit 1"],
        },
        {
          name: "ops.ping",
          type: "bash",
          description: "Echoes pong",
          command: "sh",
          args: ["-c", "echo pong"],
        },
      ]) {
        const tRaw = await MarkletNative.request(
          "POST",
          `/api/v1/workspaces/${encodeURIComponent(wsOpsId)}/tools/item`,
          JSON.stringify({ tool }),
        );
        expect(JSON.parse(tRaw).error).toBeUndefined();
      }

      // Create deterministic workflows in Ops Support
      for (const wf of [
        {
          name: "wf_ops_gate",
          content: `---
name: wf_ops_gate
title: Ops Escalation
model: mock-smart
steps:
  - id: approve_step
    type: tool
    tool: ops.gated
---
`,
        },
        {
          name: "wf_ops_ping",
          content: `---
name: wf_ops_ping
title: Ops Ping
model: mock-smart
steps:
  - id: ping_step
    type: tool
    tool: ops.ping
---
`,
        },
        {
          name: "wf_ops_webhook",
          content: `---
name: wf_ops_webhook
title: Ops PagerDuty Hook
model: mock-smart
triggers:
  - type: webhook
    id: pd_hook
    secret: test-wh-secret
steps:
  - id: fail_step
    type: tool
    tool: ops.always_fail
---
`,
        },
        {
          name: "wf_ops_sched",
          content: `---
name: wf_ops_sched
title: Ops Scheduled Job
model: mock-smart
schedule:
  enabled: true
  cron: "0 9 * * *"
steps:
  - id: fail_step
    type: tool
    tool: ops.always_fail
---
`,
        },
      ]) {
        const wRaw = await MarkletNative.request(
          "POST",
          `/api/v1/workspaces/${encodeURIComponent(wsOpsId)}/workflows`,
          JSON.stringify(wf),
        );
        expect(JSON.parse(wRaw).error).toBeUndefined();
      }

      const waitRunTerminal = async (traceId: string) => {
        const deadline = Date.now() + 15_000;
        while (Date.now() < deadline) {
          const detRaw = await MarkletNative.request(
            "GET",
            `/api/v1/runs/${encodeURIComponent(traceId)}`,
            undefined,
          );
          const det = JSON.parse(detRaw) as { detail?: { run?: { status?: string } } };
          const status = det.detail?.run?.status;
          if (status === "completed" || status === "failed" || status === "cancelled" || status === "rejected") {
            return status;
          }
          await app.wait(80);
        }
        throw new Error(`Timed out waiting for run ${traceId} to complete`);
      };

      // 1. Trigger MCP completed delegation in Ops Support (wf_ops_ping)
      const mcpStartRaw = await MarkletNative.request(
        "POST",
        "/api/v1/runs",
        JSON.stringify({
          workspace_id: wsOpsId,
          workflow_name: "wf_ops_ping",
          input: {},
          source: "mcp",
          origin: { kind: "mcp", ref: "claude" },
          actor: {
            kind: "user",
            id: "claude_mcp",
            display_name: "Claude Desktop",
            groups: [],
          },
        }),
      );
      const trcMcpOk = (JSON.parse(mcpStartRaw) as { run: { trace_id: string } }).run.trace_id;
      expect(await waitRunTerminal(trcMcpOk)).toBe("completed");

      // 2. Trigger 2 consecutive webhook failures from PagerDuty -> failing_streak problem + actor badge
      for (let i = 0; i < 2; i += 1) {
        const whRaw = await MarkletNative.request(
          "POST",
          "/api/v1/runs",
          JSON.stringify({
            workspace_id: wsOpsId,
            workflow_name: "wf_ops_webhook",
            input: {},
            source: "webhook",
            origin: { kind: "webhook", ref: "/hooks/pd" },
            actor: {
              kind: "user",
              id: "pd_relay",
              display_name: "PagerDuty",
              groups: [],
            },
          }),
        );
        const whTid = (JSON.parse(whRaw) as { run: { trace_id: string } }).run.trace_id;
        expect(await waitRunTerminal(whTid)).toBe("failed");
      }

      // 3. Trigger 3 consecutive schedule failures -> autorun_suspended in Problem workflows & Since last visit
      let trcSchedLast = "";
      for (let i = 0; i < 3; i += 1) {
        const schedRaw = await MarkletNative.request(
          "POST",
          "/api/v1/runs",
          JSON.stringify({
            workspace_id: wsOpsId,
            workflow_name: "wf_ops_sched",
            input: {},
            source: "schedule",
            origin: { kind: "schedule", ref: "0 9 * * *" },
            actor: { kind: "system", id: "schedule", display_name: "Schedule", groups: [] },
          }),
        );
        trcSchedLast = (JSON.parse(schedRaw) as { run: { trace_id: string } }).run.trace_id;
        expect(await waitRunTerminal(trcSchedLast)).toBe("failed");
      }

      // 4. Trigger A2A approval-gated run in Ops Support -> pauses in Needs me & Sidebar
      await MarkletNative.request(
        "POST",
        "/api/v1/runs",
        JSON.stringify({
          workspace_id: wsOpsId,
          workflow_name: "wf_ops_gate",
          input: {},
          source: "a2a",
          origin: { kind: "a2a", ref: "partner" },
          actor: {
            kind: "user",
            id: "partner_agent",
            display_name: "Partner Agent",
            groups: [],
          },
        }),
      );

      const aprDeadline = Date.now() + 15_000;
      while (Date.now() < aprDeadline && !aprOpsId) {
        const aprsRaw = await MarkletNative.request("GET", "/api/v1/approvals", undefined);
        const aprs = (JSON.parse(aprsRaw) as {
          approvals: Array<{ approval_id: string; workspace_id: string }>;
        }).approvals;
        const match = aprs.find((a) => a.workspace_id === wsOpsId);
        if (match) {
          aprOpsId = match.approval_id;
          break;
        }
        await app.wait(80);
      }
      expect(aprOpsId).toBeTruthy();

      // Switch to Overview while "starter" remains the active workspace
      await app.press("id:nav-overview");
      await app.waitFor(`id:overview-pending-apr-${aprOpsId}`, { timeout: 15_000 });

      // Cross-workspace Needs me shows workspace badge ("Ops Support") AND external Actor badge ("A2A · Partner Agent")
      await app.waitFor(`id:overview-needs-me-ws-apr:${aprOpsId}`, { timeout: 10_000 });
      await app.waitFor(`id:overview-needs-me-actor-apr:${aprOpsId}`, { timeout: 10_000 });
      await app.waitUntil(
        () =>
          app.texts().some((t) => t === "Ops Support") &&
          app.texts().some((t) => t === "A2A · Partner Agent"),
        { timeout: 5_000 },
      );

      // Sidebar -> Needs attention shows workspace badge even while "starter" is active
      await app.waitFor(`id:side-approval-${aprOpsId}`, { timeout: 10_000 });
      await app.waitFor(`id:side-approval-ws-${aprOpsId}`, { timeout: 10_000 });
      expect(app.shows("id:nav-overview-problems-badge")).toBe(true);

      // Problem workflows shows Ops PagerDuty Hook with workspace + "Webhook · PagerDuty" badges, and suspended wf_ops_sched
      await app.waitFor("id:overview-problem-row-wf_ops_webhook", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-ws-wf_ops_webhook", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-actor-wf_ops_webhook", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-row-wf_ops_sched", { timeout: 10_000 });
      await app.waitFor("id:overview-problem-ws-wf_ops_sched", { timeout: 10_000 });
      expect(app.texts().some((t) => t === "Webhook · PagerDuty")).toBe(true);

      // Since last visit shows external_delegation (MCP · Claude Desktop) and autorun_suspended with workspace badges
      await app.waitFor(`id:overview-since-event-external_delegation-${trcMcpOk}`, {
        timeout: 10_000,
      });
      await app.waitFor(`id:overview-since-event-ws-external_delegation-${trcMcpOk}`, {
        timeout: 10_000,
      });
      await app.waitFor(`id:overview-since-event-actor-external_delegation-${trcMcpOk}`, {
        timeout: 10_000,
      });
      expect(app.texts().some((t) => t === "MCP · Claude Desktop")).toBe(true);
      await app.waitFor(`id:overview-since-event-autorun_suspended-${trcSchedLast}`, {
        timeout: 10_000,
      });

      // Switch Overview scope to "Workspace" -> cross-workspace Ops Support items hide in Overview,
      // while Sidebar Needs attention stays global
      await app.press("id:overview-scope-workspace");
      await app.waitUntil(
        () =>
          app.accessibility("id:overview-scope-workspace")?.selected === true &&
          !app.shows(`id:overview-pending-apr-${aprOpsId}`) &&
          !app.shows("id:overview-problem-row-wf_ops_webhook") &&
          !app.shows(`id:overview-since-event-external_delegation-${trcMcpOk}`),
        { timeout: 10_000 },
      );
      expect(app.shows(`id:side-approval-${aprOpsId}`)).toBe(true);
      expect(app.shows(`id:side-approval-ws-${aprOpsId}`)).toBe(true);

      // Switch Overview scope back to "All" -> cross-workspace items reappear
      await app.press("id:overview-scope-all");
      await app.waitFor(`id:overview-pending-apr-${aprOpsId}`, { timeout: 10_000 });
      await app.waitFor(`id:overview-since-event-external_delegation-${trcMcpOk}`, {
        timeout: 10_000,
      });

      // Click external_delegation row in Since last visit -> opens Run detail with workspace & Actor badges
      await app.press(`id:overview-since-event-external_delegation-${trcMcpOk}`);
      await app.waitFor("id:run-detail-scroll", { timeout: 10_000 });
      await app.waitFor("id:session-run-workspace-badge", { timeout: 10_000 });
      await app.waitFor("id:session-run-actor-badge", { timeout: 10_000 });
      expect(app.texts().some((t) => t === "Ops Support")).toBe(true);
      expect(app.texts().some((t) => t.includes("Claude Desktop"))).toBe(true);
    } finally {
      if (aprOpsId) {
        try {
          await MarkletNative.request(
            "POST",
            `/api/v1/approvals/${encodeURIComponent(aprOpsId)}/decide`,
            JSON.stringify({ approved: false, reason: "test cleanup" }),
          );
        } catch {
          // ignore cleanup errors
        }
      }
      try {
        await MarkletNative.request(
          "PUT",
          "/api/v1/preferences",
          JSON.stringify({ active_workspace_id: "starter" }),
        );
      } catch {
        // ignore
      }
      if (wsOpsId) {
        try {
          await MarkletNative.request(
            "DELETE",
            `/api/v1/workspaces/${encodeURIComponent(wsOpsId)}`,
            undefined,
          );
        } catch {
          // ignore cleanup errors
        }
      }
      app.dispose();
    }
  },
  90_000,
);

test(
  "Settings -> Engine renders Node Identity & Hub card with copyable public key and advanced details",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-engine", { timeout: 10_000 });
      await app.press("id:settings-tab-engine");
      await app.waitFor("id:settings-engine-identity-card", { timeout: 10_000 });
      await app.waitFor("id:node-identity-agent-id", { timeout: 10_000 });
      const idRaw = await MarkletNative.request("GET", "/api/v1/identity", undefined);
      const idInfo = JSON.parse(idRaw) as { agent_id: string; fingerprint: string; public_key: string };
      await app.waitUntil(
        () => app.texts().some((t) => t === idInfo.agent_id),
        { timeout: 10_000 },
      );

      expect(app.shows("id:node-identity-hub-status")).toBe(true);
      expect(app.shows("id:node-identity-public-key")).toBe(true);
      expect(app.shows("id:node-identity-copy-pubkey-btn")).toBe(true);
      await app.press("id:node-identity-copy-pubkey-btn");

      // Expand Advanced identity & PKI details
      await app.press("id:node-identity-advanced-section");
      await app.waitFor("id:node-identity-fingerprint", { timeout: 10_000 });
      await app.waitUntil(
        () => app.texts().some((t) => t === idInfo.fingerprint),
        { timeout: 10_000 },
      );
    } finally {
      app.dispose();
    }
  },
  45_000,
);

test(
  "creates, edits, filters, refreshes, and deletes an A2A peer via A2aPeerEditorDialog and A2aPeersCard",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });
    try {
      await app.waitFor("id:nav-tools", { timeout: 15_000 });
      await app.press("id:nav-tools");
      await app.waitFor("id:tools-tab-tools", { timeout: 10_000 });
      await app.press("id:tools-tab-tools");
      await app.waitFor("id:add-tool-source-btn", { timeout: 10_000 });
      await app.press("id:add-tool-source-btn");
      await app.waitFor("id:add-a2a-peer-btn", { timeout: 10_000 });
      await app.press("id:add-a2a-peer-btn");

      await app.waitFor("id:a2a-peer-editor-dialog", { timeout: 10_000 });
      await app.type("id:a2a-peer-name-input", "ui_a2a_peer");
      await app.type("id:a2a-peer-agent-id-input", "peer-agent-b");
      await app.type("id:a2a-peer-url-input", "http://127.0.0.1:9");

      // Progressive disclosure: expand Advanced section to set side_effect_skills
      await app.press("id:a2a-peer-advanced-section");
      await app.waitFor("id:a2a-peer-side-effect-skills-input", { timeout: 10_000 });
      await app.type("id:a2a-peer-side-effect-skills-input", "summarize");

      await app.press("id:save-a2a-peer-btn");
      await app.waitUntil(() => !app.shows("id:a2a-peer-editor-dialog"), { timeout: 10_000 });

      // A2aPeersCard shows newly added peer & A2A filter pill
      await app.waitFor("id:tools-filter-a2a", { timeout: 10_000 });
      await app.waitFor("id:a2a-peer-row-ui_a2a_peer", { timeout: 10_000 });
      await app.waitFor("id:a2a-peer-error-ui_a2a_peer", { timeout: 10_000 });

      // Refresh peer cleanly via daemon route
      await app.press("id:a2a-refresh-btn-ui_a2a_peer");
      await app.waitFor("id:a2a-peer-row-ui_a2a_peer", { timeout: 10_000 });

      // Edit peer via card button -> verify persisted advanced field opens automatically
      await app.press("id:a2a-edit-btn-ui_a2a_peer");
      await app.waitFor("id:a2a-peer-editor-dialog", { timeout: 10_000 });
      await app.waitFor("id:a2a-peer-side-effect-skills-input", { timeout: 10_000 });
      expect(app.value("id:a2a-peer-agent-id-input")).toBe("peer-agent-b");
      expect(app.value("id:a2a-peer-side-effect-skills-input")).toBe("summarize");
      await app.clear("id:a2a-peer-timeout-input");
      await app.type("id:a2a-peer-timeout-input", "12000");
      await app.press("id:save-a2a-peer-btn");
      await app.waitUntil(() => !app.shows("id:a2a-peer-editor-dialog"), { timeout: 10_000 });

      // Delete peer cleanly via native confirmation dialog
      app.onDialog((d) => d.buttons.find((b) => b !== "Cancel" && b !== "取消") ?? null);
      await app.press("id:a2a-delete-btn-ui_a2a_peer");
      await app.waitUntil(() => !app.shows("id:a2a-peer-row-ui_a2a_peer"), { timeout: 10_000 });
    } finally {
      try {
        await MarkletNative.request(
          "DELETE",
          "/api/v1/workspaces/starter/a2a-peers/ui_a2a_peer",
          undefined,
        );
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  60_000,
);

test(
  "ADR-0021 UI E2E: WorkflowEvolveDialog contextual entry points, ApprovalCard candidate gates, and WorkflowRevisionsDialog validated revert",
  async () => {
    const sampleDiffs: CandidateFileDiff[] = [
      {
        path: "workflows/after_sale_qa.md",
        kind: "modified",
        before: "# after_sale_qa\nAnswer customer question.",
        after: "# after_sale_qa\nAlways cite knowledge base and notify on escalation.",
        unified_diff: [
          "--- a/workflows/after_sale_qa.md",
          "+++ b/workflows/after_sale_qa.md",
          "@@ -1,2 +1,2 @@",
          " # after_sale_qa",
          "-Answer customer question.",
          "+Always cite knowledge base and notify on escalation.",
        ].join("\n"),
        is_side_effect_script: false,
      },
      {
        path: "scripts/notify.sh",
        kind: "added",
        before: null,
        after: "#!/bin/sh\necho notify",
        unified_diff: [
          "--- /dev/null",
          "+++ b/scripts/notify.sh",
          "@@ -0,0 +1,2 @@",
          "+#!/bin/sh",
          "+echo notify",
        ].join("\n"),
        is_side_effect_script: true,
      },
    ];

    const sampleVerification: CandidateVerificationReport = {
      passed: true,
      verified_at: "2026-12-21T12:00:00Z",
      content_fingerprint: "fp_cand_evolve_1",
      affected_workflows: ["after_sale_qa"],
      l1_passed: true,
      l1_errors: [],
      l1_warnings: [],
      l2_passed: true,
      l2_tests_summary: { passed: 2, failed: 0, total: 2 },
      l2_eval_regressions: [],
      l3_passed: true,
      l3_skipped_reason: null,
      l3_trial_input: { question: "Refund deadline?" },
      l3_trial_status: "completed",
      l3_trial_output: "Refunds process in 3-5 business days.",
      l3_trial_error: null,
      l3_intercepted_side_effects: ["http_post(https://hooks.example.test/after_sale)"],
      unexecuted_side_effect_scripts: ["scripts/notify.sh"],
      escalation: { items: [], fingerprint: "fp_esc_none" },
      escalation_approved: true,
      missing_trial_input_fields: [],
    };

    const rev1: RevisionSummary = {
      revision_id: "rev_001",
      workspace_id: "starter",
      target_workflow: "after_sale_qa",
      kind: "baseline",
      summary: "Baseline starter workspace",
      source_trace_id: null,
      candidate_id: null,
      reverted_from_revision_id: null,
      changed_files: ["workflows/after_sale_qa.md"],
      verification_passed: true,
      created_at: "2026-12-20T09:00:00Z",
    };

    const rev2: RevisionSummary = {
      revision_id: "rev_002",
      workspace_id: "starter",
      target_workflow: "after_sale_qa",
      kind: "promoted",
      summary: "Promoted escalation & citation policy",
      source_trace_id: "trc_prev_evolve",
      candidate_id: "cand_prev_1",
      reverted_from_revision_id: null,
      changed_files: ["workflows/after_sale_qa.md", "scripts/notify.sh"],
      verification_passed: true,
      created_at: "2026-12-21T10:00:00Z",
    };

    const revisionsState: RevisionSummary[] = [rev2, rev1];
    const revisionDetailsById = new Map<string, RevisionDetail>([
      [
        "rev_001",
        {
          revision: rev1,
          diffs: [],
          verification: null,
          files: { "workflows/after_sale_qa.md": "# after_sale_qa\nAnswer customer question." },
        },
      ],
      [
        "rev_002",
        {
          revision: rev2,
          diffs: sampleDiffs,
          verification: sampleVerification,
          files: {
            "workflows/after_sale_qa.md": "# after_sale_qa\nAlways cite knowledge base.",
            "scripts/notify.sh": "#!/bin/sh\necho notify",
          },
        },
      ],
    ]);

    const revertCandidate: CandidateDetail = {
      candidate_id: "cand_revert_1",
      workspace_id: "starter",
      target_workflow: "after_sale_qa",
      status: "verified",
      summary: "Revert promoted revision rev_002",
      source_trace_id: null,
      revert_of_revision_id: "rev_002",
      base_revision_id: "rev_002",
      created_at: "2026-12-21T12:10:00Z",
      updated_at: "2026-12-21T12:11:00Z",
      approved_escalation_fingerprint: null,
      diffs: [
        {
          path: "workflows/after_sale_qa.md",
          kind: "modified",
          before: "# after_sale_qa\nAlways cite knowledge base.",
          after: "# after_sale_qa\nAnswer customer question.",
          unified_diff: "--- a/workflows/after_sale_qa.md\n+++ b/workflows/after_sale_qa.md\n@@ -1 +1 @@\n-Always cite knowledge base.\n+Answer customer question.",
          is_side_effect_script: false,
        },
        {
          path: "scripts/notify.sh",
          kind: "deleted",
          before: "#!/bin/sh\necho notify",
          after: null,
          unified_diff: "--- a/scripts/notify.sh\n+++ /dev/null\n@@ -1 +0,0 @@\n-#!/bin/sh\n-echo notify",
          is_side_effect_script: true,
        },
      ],
      verification: {
        ...sampleVerification,
        l3_intercepted_side_effects: [],
        unexecuted_side_effect_scripts: [],
      },
    };

    let evolveStarted = false;
    let evolvePhase: "escalation" | "promote" | "completed" = "escalation";
    let revertDiscarded = false;
    let revertPromoted = false;
    let baselineWorkflowLoads = 0;
    let baselineToolLoads = 0;
    let workflowLoadsAfterPromote = 0;
    let toolLoadsAfterPromote = 0;
    let countingAfterPromote = false;

    const evolveRequests: Array<{ workflow: string; body: Record<string, unknown> }> = [];
    const approvalDecisions: Array<{ id: string; approved: boolean }> = [];
    const snapshotBodies: Array<Record<string, unknown>> = [];
    const revertRequests: Array<{ revisionId: string; mode?: string }> = [];
    const discardedCandidateIds: string[] = [];
    const promotedCandidateIds: string[] = [];

    const escApproval: ApprovalRequestRecord = {
      approval_id: "apr_esc_1",
      trace_id: "trc_evolve_1",
      session_id: "sess_evolve_1",
      workspace_id: "starter",
      workflow_name: "builtin.evolve_workflow",
      step_id: "verify_candidate",
      tool_name: "candidate.approve_escalation",
      arguments: {
        candidate_id: "cand_evolve_1",
        target_workflow: "after_sale_qa",
        fingerprint: "fp_esc_1",
        escalations: [
          {
            kind: "new_host_or_bash_tool",
            target: "scripts/notify.sh",
            detail: "Executes host shell script during notification step",
          },
          {
            kind: "new_secret_env_binding",
            target: "AFTER_SALE_HOOK_KEY",
            detail: "Reads webhook secret from environment",
          },
        ],
      },
      status: "pending",
      created_at: "2026-12-21T12:00:00Z",
      expires_at: "2026-12-21T12:30:00Z",
      workspace_name: "Starter",
      origin: { kind: "manual" },
    };

    const promoteApproval: ApprovalRequestRecord = {
      approval_id: "apr_promote_1",
      trace_id: "trc_evolve_1",
      session_id: "sess_evolve_1",
      workspace_id: "starter",
      workflow_name: "builtin.evolve_workflow",
      step_id: "promote_candidate",
      tool_name: "candidate.promote",
      arguments: {
        candidate_id: "cand_evolve_1",
        target_workflow: "after_sale_qa",
        summary: "Add citation check and webhook notification",
        diffs: sampleDiffs,
        verification: sampleVerification,
        unexecuted_side_effect_scripts: ["scripts/notify.sh"],
      },
      status: "pending",
      created_at: "2026-12-21T12:01:00Z",
      expires_at: "2026-12-21T12:30:00Z",
      workspace_name: "Starter",
      origin: { kind: "manual" },
    };

    const evolveRunBase: RunRecord = {
      trace_id: "trc_evolve_1",
      session_id: "sess_evolve_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "builtin.evolve_workflow",
      source: "studio",
      origin: { kind: "manual" },
      status: "waiting_approval",
      input_json: { target_workflow: "after_sale_qa" },
      final_output: null,
      total_tokens: { prompt_tokens: 40, completion_tokens: 20, total_tokens: 60 },
      latency_ms: 180,
      started_at: "2026-12-21T12:00:00Z",
      finished_at: null,
    };

    const failedSeedRun: RunRecord = {
      trace_id: "trc_failed_seed_1",
      session_id: "sess_failed_seed_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "after_sale_qa",
      source: "studio",
      origin: { kind: "manual" },
      status: "failed",
      error: "Citation check failed: no KB document cited",
      input_json: { question: "What is the refund deadline?" },
      final_output: null,
      total_tokens: { prompt_tokens: 18, completion_tokens: 8, total_tokens: 26 },
      latency_ms: 95,
      started_at: "2026-12-21T11:30:00Z",
      finished_at: "2026-12-21T11:30:01Z",
    };

    const makeStep = (traceId: string, stepId: string): StepExecutionRecord => ({
      id: 1,
      trace_id: traceId,
      step_index: 0,
      step_id: stepId,
      step_type: "llm",
      status: traceId === "trc_failed_seed_1" ? "failed" : "completed",
      model: "mock-smart",
      input_summary: "{}",
      output_text: traceId === "trc_failed_seed_1" ? "" : "Candidate generated",
      tool_calls: [],
      token_usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      latency_ms: 50,
      error: traceId === "trc_failed_seed_1" ? "Citation check failed" : null,
      started_at: "2026-12-21T11:30:00Z",
      finished_at: "2026-12-21T11:30:01Z",
    });

    const suspendedProblem: ProblemWorkflowItem = {
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "after_sale_qa",
      workflow_title: "after_sale_qa",
      kind: "autorun_suspended",
      consecutive_failures: 3,
      suspended: true,
      suspended_at: "2026-12-21T11:35:00Z",
      latest_error: "Citation check failed: no KB document cited",
      latest_trace_id: "trc_failed_seed_1",
      latest_run_at: "2026-12-21T11:30:01Z",
      has_schedule: true,
      trigger_kinds: ["schedule"],
    };

    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      modules: {
        "marklet-native": {
          "MarkletNative.request": async (method: string, path: string, body?: string) => {
            const parsedBody = body ? (JSON.parse(body) as Record<string, unknown>) : {};

            // 1. Track workflow & tool refreshes (used to verify candidate.promote and Revert promotion refresh!)
            if (method === "GET" && path === "/api/v1/workspaces/starter/workflows") {
              baselineWorkflowLoads += 1;
              if (countingAfterPromote) workflowLoadsAfterPromote += 1;
              return MarkletNative.request(method, path, body);
            }
            if (method === "GET" && path.startsWith("/api/v1/workspaces/starter/tools")) {
              baselineToolLoads += 1;
              if (countingAfterPromote) toolLoadsAfterPromote += 1;
              return MarkletNative.request(method, path, body);
            }

            // 2. Patch workflow detail for after_sale_qa so Auto-run Suspension banner renders in Editor
            if (method === "GET" && path === "/api/v1/workspaces/starter/workflows/after_sale_qa") {
              const raw = await MarkletNative.request(method, path, body);
              const parsed = JSON.parse(raw) as { workflow: Record<string, unknown> };
              parsed.workflow.autorun_state = {
                workspace_id: "starter",
                workflow_name: "after_sale_qa",
                consecutive_failures: 3,
                suspended: true,
                suspended_at: "2026-12-21T11:35:00Z",
                last_failure_trace_id: "trc_failed_seed_1",
                last_failure_error: "Citation check failed",
                last_failure_at: "2026-12-21T11:30:01Z",
                updated_at: "2026-12-21T11:35:00Z",
              };
              return JSON.stringify(parsed);
            }

            // 3. Inject suspended problem workflow + knowledge gap on Overview
            if (method === "GET" && path.startsWith("/api/v1/overview/problems")) {
              return JSON.stringify({ problems: [suspendedProblem] });
            }
            if (method === "GET" && path.startsWith("/api/v1/workspaces/starter/knowledge-gaps")) {
              return JSON.stringify({
                days: 7,
                total_unresolved_down: 1,
                gaps: [
                  {
                    group_key: "gap_refund_sla",
                    sample_question: "What is the international refund SLA?",
                    count: 2,
                    signals: { empty: 0, citation: 1, down: 1 },
                    latest_correction: "Include 7-10 day window for cross-border cards",
                    latest_runs: [
                      {
                        trace_id: "trc_failed_seed_1",
                        workflow_name: "after_sale_qa",
                        started_at: "2026-12-21T11:30:00Z",
                        actor: { kind: "user", label: "Operator" },
                        feedback_id: "fb_gap_1",
                      },
                    ],
                    feedback_ids: ["fb_gap_1"],
                  },
                ],
              });
            }

            // 4. Evolution start endpoint
            const evolveMatch = path.match(/^\/api\/v1\/workspaces\/starter\/workflows\/([^/]+)\/evolve$/);
            if (method === "POST" && evolveMatch) {
              const targetWf = decodeURIComponent(evolveMatch[1]);
              evolveRequests.push({ workflow: targetWf, body: parsedBody });
              evolveStarted = true;
              return JSON.stringify({
                trace_id: "trc_evolve_1",
                session_id: "sess_evolve_1",
                candidate_id: "cand_evolve_1",
                target_workflow: targetWf,
              });
            }

            // 5. Revisions & Candidates endpoints
            if (method === "GET" && path.startsWith("/api/v1/workspaces/starter/revisions?")) {
              const qWfMatch = path.match(/[?&]workflow=([^&]+)/);
              const filterWf = qWfMatch ? decodeURIComponent(qWfMatch[1]) : null;
              const filtered = filterWf
                ? revisionsState.filter((r) => r.target_workflow === filterWf)
                : revisionsState;
              return JSON.stringify({ revisions: filtered });
            }
            if (method === "GET" && path === "/api/v1/workspaces/starter/revisions") {
              return JSON.stringify({ revisions: revisionsState });
            }
            if (method === "POST" && path === "/api/v1/workspaces/starter/revisions/snapshot") {
              snapshotBodies.push(parsedBody);
              const snapId = `rev_snap_${snapshotBodies.length}`;
              const snap: RevisionSummary = {
                revision_id: snapId,
                workspace_id: "starter",
                target_workflow:
                  typeof parsedBody.workflow === "string" ? parsedBody.workflow : null,
                kind: "manual",
                summary:
                  typeof parsedBody.summary === "string" && parsedBody.summary.trim()
                    ? parsedBody.summary.trim()
                    : "Manual snapshot",
                source_trace_id: null,
                candidate_id: null,
                reverted_from_revision_id: null,
                changed_files: ["workflows/after_sale_qa.md"],
                verification_passed: true,
                created_at: "2026-12-21T12:05:00Z",
              };
              revisionsState.unshift(snap);
              const detail: RevisionDetail = {
                revision: snap,
                diffs: [],
                verification: null,
                files: { "workflows/after_sale_qa.md": "# Snapshot copy" },
              };
              revisionDetailsById.set(snapId, detail);
              return JSON.stringify({ revision: detail });
            }
            const revDetailMatch = path.match(/^\/api\/v1\/workspaces\/starter\/revisions\/([^/]+)$/);
            if (method === "GET" && revDetailMatch) {
              const rid = decodeURIComponent(revDetailMatch[1]);
              const detail = revisionDetailsById.get(rid);
              if (!detail) {
                throw new Error(JSON.stringify({ error: `Revision ${rid} not found` }));
              }
              return JSON.stringify({ revision: detail });
            }
            const revertMatch = path.match(
              /^\/api\/v1\/workspaces\/starter\/revisions\/([^/]+)\/revert$/,
            );
            if (method === "POST" && revertMatch) {
              const rid = decodeURIComponent(revertMatch[1]);
              revertRequests.push({
                revisionId: rid,
                mode: typeof parsedBody.mode === "string" ? parsedBody.mode : undefined,
              });
              revertDiscarded = false;
              return JSON.stringify({ candidate: revertCandidate });
            }
            const candPromoteMatch = path.match(
              /^\/api\/v1\/workspaces\/starter\/candidates\/([^/]+)\/promote$/,
            );
            if (method === "POST" && candPromoteMatch) {
              const cid = decodeURIComponent(candPromoteMatch[1]);
              promotedCandidateIds.push(cid);
              revertPromoted = true;
              const revBack: RevisionSummary = {
                revision_id: "rev_003",
                workspace_id: "starter",
                target_workflow: "after_sale_qa",
                kind: "reverted",
                summary: "Reverted rev_002 cleanly",
                source_trace_id: null,
                candidate_id: cid,
                reverted_from_revision_id: "rev_002",
                changed_files: ["workflows/after_sale_qa.md", "scripts/notify.sh"],
                verification_passed: true,
                created_at: "2026-12-21T12:15:00Z",
              };
              revisionsState.unshift(revBack);
              const detail: RevisionDetail = {
                revision: revBack,
                diffs: revertCandidate.diffs,
                verification: revertCandidate.verification,
                files: { "workflows/after_sale_qa.md": "# after_sale_qa\nAnswer customer question." },
              };
              revisionDetailsById.set("rev_003", detail);
              return JSON.stringify({ revision: detail });
            }
            const candDeleteMatch = path.match(
              /^\/api\/v1\/workspaces\/starter\/candidates\/([^/]+)$/,
            );
            if (method === "DELETE" && candDeleteMatch) {
              discardedCandidateIds.push(decodeURIComponent(candDeleteMatch[1]));
              revertDiscarded = true;
              return JSON.stringify({ ok: true });
            }

            // 6. Sessions, Runs, Approvals for Evolve flow + Failed Seed Run
            if (method === "GET" && path.startsWith("/api/v1/sessions")) {
              const raw = await MarkletNative.request(method, path, body);
              const parsed = JSON.parse(raw) as {
                sessions?: Array<Record<string, unknown>>;
                runs?: RunRecord[];
                total?: number;
              };
              const syntheticSessions: Array<Record<string, unknown>> = [];
              const syntheticRuns: RunRecord[] = [];
              if (evolveStarted) {
                const evolveRunCurrent: RunRecord = {
                  ...evolveRunBase,
                  status: evolvePhase === "completed" ? "completed" : "waiting_approval",
                  final_output:
                    evolvePhase === "completed" ? "Promoted cand_evolve_1 to rev_002" : null,
                  finished_at: evolvePhase === "completed" ? "2026-12-21T12:02:00Z" : null,
                };
                syntheticRuns.push(evolveRunCurrent);
                syntheticSessions.push({
                  session_id: "sess_evolve_1",
                  latest_trace_id: "trc_evolve_1",
                  workspace_id: "starter",
                  workspace_name: "Starter",
                  workflow_name: "builtin.evolve_workflow",
                  source: "studio",
                  origin: { kind: "manual" },
                  status: evolveRunCurrent.status,
                  run_count: 1,
                  pending_approvals: evolvePhase === "completed" ? 0 : 1,
                  input_preview: '{"target_workflow":"after_sale_qa"}',
                  output_preview: evolvePhase === "completed" ? "Promoted candidate" : "",
                  total_tokens: { prompt_tokens: 40, completion_tokens: 20, total_tokens: 60 },
                  latency_ms: 180,
                  started_at: "2026-12-21T12:00:00Z",
                  updated_at: "2026-12-21T12:01:00Z",
                });
              }
              syntheticRuns.push(failedSeedRun);
              syntheticSessions.push({
                session_id: "sess_failed_seed_1",
                latest_trace_id: "trc_failed_seed_1",
                workspace_id: "starter",
                workspace_name: "Starter",
                workflow_name: "after_sale_qa",
                source: "studio",
                origin: { kind: "manual" },
                status: "failed",
                run_count: 1,
                pending_approvals: 0,
                input_preview: '{"question":"What is the refund deadline?"}',
                output_preview: "",
                total_tokens: { prompt_tokens: 18, completion_tokens: 8, total_tokens: 26 },
                latency_ms: 95,
                started_at: "2026-12-21T11:30:00Z",
                updated_at: "2026-12-21T11:30:01Z",
              });
              const mergedSessions = [...syntheticSessions, ...(parsed.sessions ?? [])];
              const mergedRuns = [...syntheticRuns, ...(parsed.runs ?? [])];
              return JSON.stringify({
                ...parsed,
                sessions: mergedSessions,
                runs: mergedRuns,
                total: mergedSessions.length,
              });
            }

            if (method === "GET" && path === "/api/v1/runs/trc_evolve_1") {
              const approvals: ApprovalRequestRecord[] = [];
              if (evolvePhase === "escalation") {
                approvals.push(escApproval);
              } else if (evolvePhase === "promote") {
                approvals.push(
                  { ...escApproval, status: "approved", decided_by: "operator" },
                  promoteApproval,
                );
              } else {
                approvals.push(
                  { ...escApproval, status: "approved", decided_by: "operator" },
                  { ...promoteApproval, status: "approved", decided_by: "operator" },
                );
              }
              const detail: RunDetail = {
                run: {
                  ...evolveRunBase,
                  status: evolvePhase === "completed" ? "completed" : "waiting_approval",
                  final_output:
                    evolvePhase === "completed" ? "Promoted cand_evolve_1 to rev_002" : null,
                  finished_at: evolvePhase === "completed" ? "2026-12-21T12:02:00Z" : null,
                },
                steps: [makeStep("trc_evolve_1", "verify_candidate")],
                approvals,
                pending_human_inputs: [],
                sibling_runs: [],
                child_runs: [],
              };
              return JSON.stringify({ detail });
            }

            if (method === "GET" && path === "/api/v1/runs/trc_failed_seed_1") {
              const detail: RunDetail = {
                run: failedSeedRun,
                steps: [makeStep("trc_failed_seed_1", "answer")],
                approvals: [],
                pending_human_inputs: [],
                sibling_runs: [],
                child_runs: [],
              };
              return JSON.stringify({ detail });
            }

            if (method === "GET" && path === "/api/v1/approvals") {
              const pending: ApprovalRequestRecord[] = [];
              if (evolveStarted && evolvePhase === "escalation") pending.push(escApproval);
              if (evolveStarted && evolvePhase === "promote") pending.push(promoteApproval);
              return JSON.stringify({ approvals: pending });
            }

            if (method === "POST" && path === "/api/v1/approvals/apr_esc_1/decide") {
              const approved = Boolean(parsedBody.approved);
              approvalDecisions.push({ id: "apr_esc_1", approved });
              if (approved) evolvePhase = "promote";
              return JSON.stringify({ ok: true });
            }

            if (method === "POST" && path === "/api/v1/approvals/apr_promote_1/decide") {
              const approved = Boolean(parsedBody.approved);
              approvalDecisions.push({ id: "apr_promote_1", approved });
              if (approved) {
                countingAfterPromote = true;
                workflowLoadsAfterPromote = 0;
                toolLoadsAfterPromote = 0;
                evolvePhase = "completed";
              }
              return JSON.stringify({ ok: true });
            }

            return MarkletNative.request(method, path, body);
          },
        },
      },
    });

    try {
      // A. Directory row Evolve trigger & Revisions PageBar trigger
      await app.waitFor("id:nav-workflows", { timeout: 15_000 });
      await app.press("id:nav-workflows");
      await app.waitFor("id:wf-dir-revisions-btn", { timeout: 10_000 });
      await app.waitFor("id:wf-evolve-after_sale_qa", { timeout: 10_000 });
      await app.press("id:wf-evolve-after_sale_qa");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      expect(app.shows("id:evolve-target-workflow-badge")).toBe(true);
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      // B. Workflow Editor Evolve & Auto-run Suspension banner -> Submit Evolution -> Run Detail
      await app.press("id:workflow-item-after_sale_qa");
      await app.waitFor("id:wf-editor-evolve-btn", { timeout: 10_000 });
      await app.waitFor("id:wf-editor-revisions-btn", { timeout: 10_000 });
      await app.waitFor("id:wf-editor-autorun-suspended-banner", { timeout: 10_000 });
      await app.press("id:wf-editor-suspended-evolve-btn");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });

      await app.clear("id:evolve-requirement-input");
      await app.type("id:evolve-requirement-input", "Always cite KB and trigger notification hook");
      await app.press("id:evolve-sample-input-toggle");
      await app.waitFor("id:evolve-sample-input-json", { timeout: 5_000 });
      await app.clear("id:evolve-sample-input-json");
      await app.paste("id:evolve-sample-input-json", { text: '{"question":"Refund deadline?"}' });
      await app.press("id:evolve-submit-btn");

      // Should call POST .../evolve and navigate straight to Run Detail!
      await app.waitFor("id:run-detail-scroll", { timeout: 15_000 });
      expect(evolveRequests.length).toBe(1);
      expect(evolveRequests[0]?.workflow).toBe("after_sale_qa");
      expect(evolveRequests[0]?.body.requirement).toBe(
        "Always cite KB and trigger notification hook",
      );
      expect(evolveRequests[0]?.body.sample_input).toEqual({ question: "Refund deadline?" });
      // `builtin.evolve_workflow` runs must not display the generic "Evolve" rerun trigger
      expect(app.shows("id:run-evolve-btn")).toBe(false);

      // C. ApprovalCard 1: `candidate.approve_escalation`
      await app.waitFor("id:approval-card-apr_esc_1", { timeout: 10_000 });
      expect(app.shows("id:escalation-review")).toBe(true);
      expect(app.shows("id:escalation-warning-callout")).toBe(true);
      expect(app.shows("id:escalation-item-0")).toBe(true);
      expect(app.shows("id:escalation-item-1")).toBe(true);
      expect(app.shows("id:approval-edit-args-toggle")).toBe(false);
      await app.press("id:approve-btn");

      // D. ApprovalCard 2: `candidate.promote` (L1/L2/L3 + intercepted + unexecuted script warning + collapsible diffs)
      await app.waitFor("id:approval-card-apr_promote_1", { timeout: 10_000 });
      expect(app.shows("id:candidate-promote-review")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-summary")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-affected-workflows")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-l1")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-l2")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-l3")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-l3-intercepted")).toBe(true);
      expect(app.shows("id:candidate-promote-verify-unexecuted-scripts-warning")).toBe(true);
      expect(app.shows("id:candidate-promote-diff-list")).toBe(true);
      expect(app.shows("id:candidate-promote-diff-body-0")).toBe(true);
      expect(app.shows("id:approval-edit-args-toggle")).toBe(false);

      // Collapse and re-expand first diff block + inspect raw JSON toggle
      await app.press("id:candidate-promote-diff-toggle-0");
      await app.waitFor("id:candidate-promote-diff-body-0", { state: "gone", timeout: 5_000 });
      await app.press("id:candidate-promote-diff-toggle-0");
      await app.waitFor("id:candidate-promote-diff-body-0", { timeout: 5_000 });
      await app.press("id:approval-raw-args-toggle");

      await app.press("id:approve-btn");
      await app.waitFor("id:approval-card-apr_promote_1", { state: "gone", timeout: 10_000 });
      await app.waitUntil(
        () => workflowLoadsAfterPromote >= 1 && toolLoadsAfterPromote >= 1,
        { timeout: 10_000 },
      );
      expect(approvalDecisions).toEqual([
        { id: "apr_esc_1", approved: true },
        { id: "apr_promote_1", approved: true },
      ]);

      // E. Failed Run -> `run-evolve-btn` & `run-exec-evolve-btn` prefill `seed_run_id`
      await app.press("id:nav-sessions");
      await app.waitFor("id:run-list-row-trc_failed_seed_1", { timeout: 10_000 });
      await app.press("id:run-list-row-trc_failed_seed_1");
      await app.waitFor("id:run-exec-failed-evolve-bar", { timeout: 10_000 });
      expect(app.shows("id:run-evolve-btn")).toBe(true);
      await app.press("id:run-exec-evolve-btn");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      expect(app.shows("id:evolve-seed-run-pill")).toBe(true);
      await app.press("id:evolve-clear-seed-run-btn");
      await app.waitFor("id:evolve-seed-run-pill", { state: "gone", timeout: 5_000 });
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      // F. Overview Auto-run Suspension banner, Problem workflow menu, Knowledge Gap entry
      await app.press("id:nav-overview");
      await app.waitFor("id:overview-autorun-suspended-banner", { timeout: 10_000 });
      await app.press("id:overview-suspended-evolve-btn");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      await app.waitFor("id:overview-gap-evolve-0", { timeout: 10_000 });
      await app.press("id:overview-gap-evolve-0");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      expect(app.shows("id:evolve-seed-gap-pill")).toBe(true);
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      await app.press("id:overview-problem-menu-after_sale_qa");
      await app.waitFor("id:overview-problem-menu-evolve-after_sale_qa", { timeout: 10_000 });
      await app.press("id:overview-problem-menu-evolve-after_sale_qa");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      // G. WorkflowRevisionsDialog: Snapshot, Inspect Diffs, Stage Revert -> Discard, Stage Revert -> Confirm Revert
      await app.press("id:overview-suspended-revisions-btn");
      await app.waitFor("id:workflow-revisions-dialog", { timeout: 10_000 });

      // Switch scope workspace <-> workflow
      await app.press("id:revisions-scope-workspace");
      await app.waitFor("id:revision-row-rev_002", { timeout: 10_000 });

      // Create snapshot
      await app.press("id:revisions-snapshot-btn");
      await app.waitFor("id:revisions-snapshot-summary-input", { timeout: 5_000 });
      await app.type("id:revisions-snapshot-summary-input", "Pre-revert checkpoint");
      await app.press("id:revisions-snapshot-confirm-btn");
      await app.waitFor("id:revision-row-rev_snap_1", { timeout: 10_000 });
      expect(snapshotBodies.length).toBe(1);

      // Inspect promoted rev_002 diffs & verification, then stage Undo Revert and Discard
      await app.press("id:revision-row-rev_002");
      await app.waitFor("id:revision-detail-verify-summary", { timeout: 10_000 });
      expect(app.shows("id:revision-diff-list")).toBe(true);
      await app.press("id:revision-mode-restore");
      await app.press("id:revision-mode-undo");
      await app.press("id:revision-revert-btn");
      await app.waitFor("id:revert-candidate-review", { timeout: 10_000 });
      expect(app.shows("id:revert-verify-summary")).toBe(true);
      expect(app.shows("id:revert-verify-affected-workflows")).toBe(true);
      expect(app.shows("id:revert-diff-list")).toBe(true);

      await app.press("id:revert-discard-btn");
      await app.waitFor("id:revert-candidate-review", { state: "gone", timeout: 10_000 });
      expect(revertDiscarded).toBe(true);
      expect(discardedCandidateIds).toEqual(["cand_revert_1"]);

      // Re-stage Revert and Confirm Revert -> refreshes workflows & tools and appends rev_003
      workflowLoadsAfterPromote = 0;
      toolLoadsAfterPromote = 0;
      await app.press("id:revision-revert-btn");
      await app.waitFor("id:revert-confirm-btn", { timeout: 10_000 });
      await app.press("id:revert-confirm-btn");
      await app.waitFor("id:revert-candidate-review", { state: "gone", timeout: 10_000 });
      await app.waitFor("id:revision-row-rev_003", { timeout: 10_000 });
      await app.waitUntil(
        () => workflowLoadsAfterPromote >= 1 && toolLoadsAfterPromote >= 1,
        { timeout: 10_000 },
      );
      expect(revertPromoted).toBe(true);
      expect(promotedCandidateIds).toEqual(["cand_revert_1"]);
      expect(revertRequests.length).toBe(2);
      expect(baselineWorkflowLoads).toBeGreaterThanOrEqual(1);
      expect(baselineToolLoads).toBeGreaterThanOrEqual(1);
    } finally {
      app.dispose();
    }
  },
  60_000,
);

test(
  "WorkflowEvolveDialog resolves ready non-mock chat model when workspace default is unset and guides to Model settings when unconfigured",
  async () => {
    const evolveCalls: Array<{
      workflow: string;
      body: Record<string, unknown>;
      traceId?: string;
    }> = [];

    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
      modules: {
        "marklet-native": {
          "MarkletNative.request": async (method: string, path: string, body?: string) => {
            const raw = await MarkletNative.request(method, path, body);
            const evolveMatch = path.match(/^\/api\/v1\/workspaces\/[^/]+\/workflows\/([^/]+)\/evolve$/);
            if (method === "POST" && evolveMatch) {
              const parsedBody = body ? (JSON.parse(body) as Record<string, unknown>) : {};
              const parsedResp = JSON.parse(raw) as { trace_id?: string };
              evolveCalls.push({
                workflow: decodeURIComponent(evolveMatch[1]!),
                body: parsedBody,
                traceId: parsedResp.trace_id,
              });
            }
            return raw;
          },
        },
      },
    });

    let createdWorkspaceId: string | null = null;
    try {
      // 1. Create a fresh blank workspace with zero configured ready chat models and no `default:`
      await app.waitFor("id:nav-settings", { timeout: 15_000 });
      await app.press("id:nav-settings");
      await app.waitFor("id:settings-tab-workspaces", { timeout: 10_000 });
      await app.press("id:settings-tab-workspaces");
      await app.waitFor("id:settings-new-workspace-btn", { timeout: 10_000 });
      await app.press("id:settings-new-workspace-btn");

      await app.waitFor("id:new-ws-name-input", { timeout: 10_000 });
      await app.type("id:new-ws-name-input", "Evolve Model Probe");
      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes("/evolve-model-probe") || t.includes("\\evolve-model-probe")),
        { timeout: 10_000 },
      );
      await app.press("id:new-ws-submit");
      await app.waitUntil(
        () =>
          !app.shows("id:new-workspace-dialog") &&
          app.accessibility("id:workspace-switcher")?.label === "Evolve Model Probe",
        { timeout: 15_000 },
      );

      const wsRaw = await MarkletNative.request("GET", "/api/v1/workspaces", undefined);
      const wsList = (JSON.parse(wsRaw) as { workspaces: { id: string; name: string }[] })
        .workspaces;
      const created = wsList.find(
        (w) => w.name === "Evolve Model Probe" && w.id.startsWith("evolve-model-probe"),
      );
      expect(created).toBeTruthy();
      createdWorkspaceId = created!.id;

      // 2. Seed a tool-only workflow without `model:` in frontmatter
      const createWfRes = await MarkletNative.request(
        "POST",
        `/api/v1/workspaces/${encodeURIComponent(createdWorkspaceId)}/workflows`,
        JSON.stringify({
          name: "gh_issue_sync",
          content:
            "---\nname: gh_issue_sync\ndescription: Issue sync\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n",
        }),
      );
      expect(JSON.parse(createWfRes).error).toBeUndefined();

      // 3. Open WorkflowEvolveDialog: verify setup banner is shown (no false "Workspace default" option)
      await app.press("id:nav-workflows");
      await app.waitFor("id:wf-evolve-gh_issue_sync", { timeout: 10_000 });
      await app.press("id:wf-evolve-gh_issue_sync");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      await app.waitFor("id:evolve-model-setup-banner", { timeout: 5_000 });
      expect(app.shows("id:evolve-open-model-settings-btn")).toBe(true);
      expect(
        app.texts().some((t) => t === "工作区默认模型" || t === "Workspace default"),
      ).toBe(false);

      // 4. Jump straight to Settings › Models and configure a ready non-mock chat model (still without setting `default:`)
      await app.press("id:evolve-open-model-settings-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });
      await app.waitFor("id:add-model-btn", { timeout: 10_000 });

      await app.press("id:add-model-btn");
      await app.waitFor("id:model-editor-dialog", { timeout: 10_000 });
      await app.press("id:model-preset-ollama");
      await app.clear("id:model-name-input");
      await app.type("id:model-name-input", "local-evolve-llm");
      await app.clear("id:model-base-url-input");
      await app.paste("id:model-base-url-input", { text: "http://127.0.0.1:9/v1" });
      await app.press("id:model-save-btn");
      await app.waitUntil(() => !app.shows("id:model-editor-dialog"), { timeout: 10_000 });
      await app.waitFor("id:model-row-local-evolve-llm", { timeout: 10_000 });

      // 5. Re-open WorkflowEvolveDialog: verify auto-selected `local-evolve-llm`, no setup banner, and submit succeeds!
      await app.press("id:nav-workflows");
      await app.waitFor("id:wf-evolve-gh_issue_sync", { timeout: 10_000 });
      await app.press("id:wf-evolve-gh_issue_sync");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      expect(app.shows("id:evolve-model-setup-banner")).toBe(false);
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("local-evolve-llm")),
        { timeout: 5_000 },
      );

      await app.type("id:evolve-requirement-input", "Retry gh issue list on transient EOF");
      await app.press("id:evolve-submit-btn");

      await app.waitFor("id:run-detail-scroll", { timeout: 15_000 });
      expect(app.shows("id:evolve-dialog-error")).toBe(false);
      expect(evolveCalls.length).toBe(1);
      expect(evolveCalls[0]?.workflow).toBe("gh_issue_sync");
      expect(evolveCalls[0]?.body.model).toBe("local-evolve-llm");
      expect(Boolean(evolveCalls[0]?.traceId)).toBe(true);
    } finally {
      for (const call of evolveCalls) {
        if (call.traceId) {
          try {
            await MarkletNative.request(
              "POST",
              `/api/v1/runs/${encodeURIComponent(call.traceId)}/cancel`,
              undefined,
            );
          } catch {
            // ignore cleanup errors
          }
        }
      }
      try {
        await MarkletNative.request(
          "PUT",
          "/api/v1/preferences",
          JSON.stringify({ active_workspace_id: "starter" }),
        );
        if (createdWorkspaceId) {
          await MarkletNative.request(
            "DELETE",
            `/api/v1/workspaces/${encodeURIComponent(createdWorkspaceId)}`,
            undefined,
          );
        }
      } catch {
        // ignore cleanup errors
      }
      app.dispose();
    }
  },
  60_000,
);












