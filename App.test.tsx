import { expect, open, test } from "nsh/test";
import type { MenuItem } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import {
  extractCitationIds,
  resolveRunOutputCitations,
  resolveStepCitations,
} from "./src/components/CitationChips";
import {
  computeEffectiveRunMetrics,
  parseRunRecoveryFailure,
} from "./src/components/RunExecutionView";
import {
  inferFieldsFromJsonSchema,
  initSchemaFormValues,
  reconcileSchemaFormValues,
} from "./src/components/SchemaInputForm";
import { buildGapDocDefaults } from "./src/pages/overview/OverviewKnowledgeGapWriteModal";
import {
  buildEvalCaseRows,
  evalAssertionLabel,
  evalDiffBadgeSpec,
} from "./src/pages/workflows/WorkflowEvalsPanel";
import { workflowUsesAdhocSqlQuery } from "./src/components/workflow-builder/WorkflowAllowedActorsField";
import { isSqlToolTrace, parseSqlRejectedError } from "./src/components/SqlExecutionCard";
import {
  buildStructuredFlowTree,
  canDropStepIntoContext,
  collectSubtreeStepIds,
  deleteStepInContext,
  type FlowTreeLoopNode,
  type FlowTreeParallelNode,
  type FlowTreeStepNode,
  insertStepsInContext,
  moveStepInContext,
  moveStepToContext,
  reorderStepFlat,
} from "./src/components/workflow-flow";
import {
  collectActiveDockPanels,
  reconcilePanelDockLayout,
} from "./src/components/panels/WorkspacePanelColumn";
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
  extractSchemaFields,
  isSideEffectTool,
  supportsSideEffectToggle,
} from "./src/pages/tools/toolRegistryUtils";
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
  buildStepSummary,
  buildVariableChips,
  countStepAdvancedConfig,
  countWorkflowAdvancedConfig,
  deriveWorkflowSlug,
  generateStepId,
  inferClientToolParameters,
  renameStepIdAndReferences,
  resolveBranchCaseTail,
  resolveWorkflowDiagnostics,
  validateStepId,
} from "./src/components/workflow-builder/helpers";
import {
  collectNodeFieldDiagnostics,
  collectStepFieldDiagnostics,
  mergeAllFieldDiagnostics,
} from "./src/components/workflow-builder/inspector/inlineDiagnostics";
import {
  getLangPref,
  localizeCandidateStatus,
  localizeEscalationKind,
  localizeFileChangeKind,
  localizeRevertMode,
  localizeRevisionKind,
  setLangPref,
} from "./src/lib/i18n";
import { parseQuickTriggerUrl } from "./src/lib/quickTriggerUrl";
import { isValidShortcutChord } from "./src/pages/settings/GeneralAndCustomizeTabs";
import {
  formatScheduleBadgeLabel,
  formatScheduleExpression,
  formatScheduleRuleLabel,
  stepTypeLabel,
} from "./src/lib/workflowI18n";
import {
  cleanSingleLinePreview,
  formatCompactTokens,
  formatExternalActorLabel,
  formatIntComma,
  formatTokenUsageParts,
  isExternalActor,
  isTerminalRunStatus,
  localizeOriginKind,
  resolveWorkspaceName,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "./src/lib/statusFormat";
import { formatDeadlineCountdown, formatLocalClock } from "./src/lib/time";
import {
  getHighContrast,
  getLastOverviewVisitAt,
  getRecentRunsLimit,
  getReduceTransparency,
  getShowTestRunnerByDefault,
  hydratePreferencesFromFile,
  isValidSessionStatus,
  resetPreferences,
  setHighContrast,
  setLastOverviewVisitAt,
  setRecentRunsLimit,
  setReduceTransparency,
  setShowTestRunnerByDefault,
} from "./src/lib/preferences";
import { buildWorkflowTemplate, createDefaultStep } from "./src/lib/workflowTemplates";
import {
  planApprovalExpiredNotification,
  planApprovalNotification,
  planFailureNotification,
  planHumanInputNotification,
  shouldNotifyFailedRun,
} from "./src/lib/systemNotifications";
import { resolveInitialToolDraft } from "./src/components/tool-editor/ToolApprovalAndLimits";
import { buildValidatedToolPayload } from "./src/components/tool-editor/toolPayloadHelpers";
import { joinLocalPath } from "./src/lib/desktopFiles";
import {
  buildDockMenuItems,
  buildTrayDescriptor,
  TRAY_CRASHED_SERVICE_TTL_MS,
  TRAY_RECENT_RUN_MAX_AGE_MS,
  type TrayMenuCallbacks,
} from "./src/lib/trayMenu";
import {
  actionShortcutLabel,
  APP_ACTIONS,
  cardEdge,
  chromeGlass,
  computeDiffStats,
  edge,
  focusRing,
  glass,
  menuGlass,
  parseUnifiedDiffStats,
  projectMomentum,
  rubberband,
  scrollEdgeSep,
  spring,
  springSpec,
} from "./src/ui";
import { resolveTsCompletions } from "./src/ui/tsCompletions";
import {
  convertToMultiStep,
  type EditableWorkflowDoc,
  isChatModel,
  parsedToEditableDoc,
  scheduleApiToModel,
  scheduleModelToApiSpec,
  serializeWorkflowMarkdown,
} from "./src/lib/workflowSerializer";
import {
  closeEvolveDialog,
  closeRevisionsDialog,
  consumeBackgroundDirtyFlags,
  getHiddenRunningCount,
  getOverviewVisitBaseline,
  getSelectedRevisionDetail,
  getSessions,
  getStagedRevertCandidate,
  getTrayMaturedTraceIds,
  getTrayRunningCount,
  handleIncomingEvent,
  hideMainWindowToTray,
  isEvolveDialogOpen,
  isRevisionsDialogOpen,
  isWindowVisible,
  markOverviewVisitedIfActive,
  openEvolveDialog,
  openOverviewProblems,
  openRevisionsDialog,
  reconcileTrayRunsWithHealth,
  resetTrayRunTracking,
  revealMainWindow,
  selectSection,
  trackTrayRunFinished,
  trackTrayRunStarted,
} from "./src/store/appStore";
import { storeSignals } from "./src/store/state";
import {
  extractEscalationReviewArgs,
  extractPromoteReviewArgs,
  inferDiffLanguage,
} from "./src/components/CandidateReviewSection";
import type {
  ApprovalRequestRecord,
  CandidateDetail,
  CandidateFileDiff,
  CandidateVerificationReport,
  EvalRunSummary,
  EvalSuiteSummary,
  InferredInputField,
  ModelConfig,
  ParsedWorkflow,
  ProblemWorkflowItem,
  RevisionDetail,
  RevisionSummary,
  RunDetail,
  RunRecord,
  StepExecutionRecord,
  ToolCallTrace,
  UnifiedToolInfo,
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
  expect(
    cleanSingleLinePreview(
      "ERROR: Error: kv_invalid_ttl: duration `45d` exceeds maximum allowed 2592000000ms",
    ),
  ).toBe("ERROR: Error: kv_invalid_ttl: duration 45d exceeds maximum allowed 2592000000ms");
  expect(
    cleanSingleLinePreview("_italic_ and __bold__ keep trace_id, global.__marklet_kv_set, and `__init__`"),
  ).toBe("italic and bold keep trace_id, global.__marklet_kv_set, and __init__");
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

test("computeEffectiveRunMetrics rolls up subworkflow child tokens without double-counting workflow_tool children", () => {
  const mkDetail = (
    parentTokens: number,
    childSource: string,
    childTotal: number,
  ): RunDetail => ({
    run: {
      trace_id: "trc_parent",
      session_id: "sess_parent",
      workspace_id: "ws1",
      workspace_name: "Starter",
      workflow_name: "patrol_router",
      source: "schedule",
      status: "completed",
      input_json: {},
      total_tokens: {
        prompt_tokens: parentTokens > 0 ? parentTokens : 0,
        completion_tokens: 0,
        total_tokens: parentTokens,
      },
      latency_ms: 14741,
      started_at: new Date().toISOString(),
    },
    steps: [],
    approvals: [],
    sibling_runs: [],
    child_runs: [
      {
        trace_id: "trc_child",
        session_id: "sess_parent",
        workspace_id: "ws1",
        workspace_name: "Starter",
        workflow_name: "child_worker",
        source: childSource,
        parent_trace_id: "trc_parent",
        status: "completed",
        input_json: {},
        total_tokens: {
          prompt_tokens: 400,
          completion_tokens: childTotal - 400,
          total_tokens: childTotal,
        },
        latency_ms: 14669,
        started_at: new Date().toISOString(),
      },
    ],
  });

  const subwfMetrics = computeEffectiveRunMetrics(
    mkDetail(0, "subworkflow:patrol_router", 640),
  );
  expect(subwfMetrics.totalTokens).toBe(640);
  expect(subwfMetrics.promptTokens).toBe(400);
  expect(subwfMetrics.completionTokens).toBe(240);

  const wfToolMetrics = computeEffectiveRunMetrics(
    mkDetail(900, "workflow_tool:helper", 640),
  );
  expect(wfToolMetrics.totalTokens).toBe(900);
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

test("System Tray menu descriptor covers engine health, Needs attention, Quick Runs, and Recent Runs", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  const makeCallbacks = (): {
    cb: TrayMenuCallbacks;
    calls: string[];
  } => {
    const calls: string[] = [];
    return {
      calls,
      cb: {
        onShowWindow: () => calls.push("show"),
        onOpenOverview: () => calls.push("overview"),
        onOpenRunsList: () => calls.push("runs"),
        onOpenRunDetail: (traceId) => calls.push(`run:${traceId}`),
        onOpenEngineSettings: () => calls.push("engine"),
        onOpenBackgroundServices: () => calls.push("services"),
        onNewRun: () => calls.push("new-run"),
        onLaunchPreset: (p) => calls.push(`preset:${p.id}`),
        onQuit: () => calls.push("quit"),
      },
    };
  };

  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (MenuItem | null | undefined | false)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    const healthyDaemon = {
      status: "ok",
      version: "0.1.0",
      pid: 101,
      uptime_secs: 42,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 1,
      mcp_total: 1,
    };

    // 1. Healthy idle state -> no title text, disabled Engine status & empty Quick/Recent Run placeholders
    const idleRun = makeCallbacks();
    const idle = buildTrayDescriptor(
      {
        workspaceName: "Starter Workspace",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      idleRun.cb,
    );
    expect(idle.title).toBeUndefined();
    const idleRows = labelItems(idle.menu);
    expect(idleRows[0].label).toBe("Show Marklet Window");
    expect(idleRows[1].label).toBe("Engine Healthy · Starter Workspace");
    expect(idleRows[1].disabled).toBe(true);
    expect(idleRows.some((m) => m.label === "Quick Runs (No pinned presets)" && m.disabled)).toBe(true);
    expect(idleRows.some((m) => m.label === "Recent Runs (None yet)" && m.disabled)).toBe(true);

    // 2. Pending approval + human input + pinned preset + mixed sessions (`debug` filtered out)
    const activeRun = makeCallbacks();
    const active = buildTrayDescriptor(
      {
        workspaceName: "Starter Workspace",
        daemonHealth: { ...healthyDaemon, active_runs: 1, pending_approvals: 1 },
        bootError: null,
        runningCount: 1,
        serviceStatuses: [],
        pendingApprovals: [
          {
            approval_id: "apr_1",
            trace_id: "trc_apr",
            session_id: "sess_apr",
            workspace_id: "ws_1",
            workflow_name: "after_sale_qa",
            step_id: "handle_refund",
            tool_name: "crm.issue_refund",
            arguments: {},
            status: "pending",
            created_at: "2026-12-05T07:30:00Z",
            expires_at: "2026-12-05T08:30:00Z",
          },
        ],
        pendingHumanInputs: [
          {
            request_id: "req_1",
            trace_id: "trc_hi",
            session_id: "sess_hi",
            workspace_id: "ws_1",
            workflow_name: "net_support",
            step_id: "collect_confirm",
            form_schema: {},
            created_at: "2026-12-05T07:35:00Z",
            expires_at: "2026-12-05T08:35:00Z",
          },
        ],
        pinnedPresets: [
          {
            id: "pre_1",
            title: "Morning Triage",
            workflow: "net_support",
            input: { question: "status?" },
            pinned: true,
            createdAt: "2026-12-05T07:00:00Z",
          },
        ],
        sessions: [
          {
            session_id: "s_debug",
            latest_trace_id: "trc_debug",
            workspace_id: "ws_1",
            workspace_name: "Starter Workspace",
            workflow_name: "net_support",
            source: "debug",
            origin: { kind: "debug" },
            status: "completed",
            run_count: 1,
            pending_approvals: 0,
            input_preview: "",
            output_preview: "",
            total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
            latency_ms: 500,
            started_at: "2026-12-05T07:40:00Z",
            updated_at: "2026-12-05T07:40:00Z",
          },
          {
            session_id: "s_manual",
            latest_trace_id: "trc_manual",
            workspace_id: "ws_1",
            workspace_name: "Starter Workspace",
            workflow_name: "net_support",
            source: "studio",
            origin: { kind: "manual" },
            status: "completed",
            run_count: 1,
            pending_approvals: 0,
            input_preview: "check",
            output_preview: "ok",
            total_tokens: { prompt_tokens: 10, completion_tokens: 20, total_tokens: 30 },
            latency_ms: 2500,
            started_at: "2026-12-05T07:20:00Z",
            updated_at: "2026-12-05T07:20:02Z",
          },
        ],
        workflows: [
          {
            name: "net_support",
            title: "客服-智能答疑",
            file_name: "net_support.md",
            step_count: 3,
            error_count: 0,
            warning_count: 0,
            inputs: [],
          },
        ],
        nowMs: Date.parse("2026-12-05T07:45:00Z"),
      },
      activeRun.cb,
    );
    expect(active.title).toEqual([{ text: " 2 pending" }]);
    const activeRows = labelItems(active.menu);
    expect(activeRows.some((m) => m.label === "Needs Attention (2)" && m.disabled)).toBe(true);
    const hiRow = activeRows.find((m) =>
      m.label?.includes("Input needed: 客服-智能答疑 · collect_confirm"),
    );
    const aprRow = activeRows.find((m) =>
      m.label?.includes("Approve: crm.issue_refund (after_sale_qa)"),
    );
    expect(hiRow).toBeDefined();
    expect(aprRow).toBeDefined();
    hiRow!.onSelect?.();
    aprRow!.onSelect?.();

    const quickSub = activeRows.find((m) => m.label === "Quick Runs (1)")?.submenu;
    expect(quickSub?.length).toBe(1);
    const presetItem = labelItems(quickSub!)[0];
    expect(presetItem.label).toBe("Morning Triage (客服-智能答疑)");
    presetItem.onSelect?.();

    const recentSub = activeRows.find((m) => m.label === "Recent Runs")?.submenu;
    expect(recentSub).toBeDefined();
    const recentItems = labelItems(recentSub!);
    // Excluded debug run; kept manual run + View All Runs...
    expect(recentItems.length).toBe(2);
    expect(recentItems[0].label).toContain("客服-智能答疑 — Completed");
    recentItems[0].onSelect?.();
    expect(activeRun.calls).toEqual(["run:trc_hi", "run:trc_apr", "preset:pre_1", "run:trc_manual"]);

    // 3. Crashed background service vs abnormal daemon
    const crashedRun = makeCallbacks();
    const crashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "svc_1",
            name: "MCP Poller",
            enabled: true,
            state: "crashed",
            restart_count: 2,
            restart_policy: "on_failure",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      crashedRun.cb,
    );
    expect(crashed.title).toEqual([{ text: " Abnormal" }]);
    const crashedRow = labelItems(crashed.menu)[1];
    expect(crashedRow.label).toBe("Background Services: 1 crashed — Manage…");
    crashedRow.onSelect?.();
    expect(crashedRun.calls).toEqual(["services"]);

    const brokenRun = makeCallbacks();
    const broken = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: null,
        bootError: "daemon died",
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      brokenRun.cb,
    );
    expect(broken.title).toEqual([{ text: " Abnormal" }]);
    labelItems(broken.menu)[1].onSelect?.();
    expect(brokenRun.calls).toEqual(["engine"]);
  } finally {
    setLangPref(prevLang);
  }
});

test("buildTrayDescriptor enforces timeliness for crashed services and pending attention items", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  try {
    const nowMs = Date.parse("2026-12-07T02:21:00Z");
    const healthyDaemon = {
      status: "ok",
      version: "0.1.0",
      pid: 101,
      uptime_secs: 1800,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 0,
      mcp_total: 0,
    };
    const noop = () => {};
    const cb: TrayMenuCallbacks = {
      onShowWindow: noop,
      onOpenOverview: noop,
      onOpenRunsList: noop,
      onOpenRunDetail: noop,
      onOpenEngineSettings: noop,
      onOpenBackgroundServices: noop,
      onNewRun: noop,
      onLaunchPreset: noop,
      onQuit: noop,
    };
    type ActionMenuItem = Extract<MenuItem, { label?: string }>;
    const labelItems = (items: MenuItem[]): ActionMenuItem[] =>
      items.filter(
        (m): m is ActionMenuItem =>
          m !== null &&
          m !== undefined &&
          typeof m === "object" &&
          !("type" in m && m.type === "separator"),
      );

    // 1. Fresh crashed service (5 minutes ago) still surfaces Abnormal and schedules TTL expiry
    const freshStoppedIso = new Date(nowMs - 5 * 60 * 1000).toISOString();
    const freshCrashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: new Date(nowMs - 6 * 60 * 1000).toISOString(),
            stopped_at: freshStoppedIso,
            exit_code: 1,
            restart_count: 0,
            last_error: "exited with status 1",
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(freshCrashed.title).toEqual([{ text: " Abnormal" }]);
    expect(labelItems(freshCrashed.menu)[1].label).toBe("Background Services: 1 crashed — Manage…");
    expect(freshCrashed.nextExpiryAtMs).toBe(Date.parse(freshStoppedIso) + TRAY_CRASHED_SERVICE_TTL_MS);

    // 2. Expired crashed service (26 minutes ago) no longer surfaces Abnormal in tray
    const expiredStoppedIso = new Date(nowMs - 26 * 60 * 1000).toISOString();
    const expiredCrashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: new Date(nowMs - 26 * 60 * 1000).toISOString(),
            stopped_at: expiredStoppedIso,
            exit_code: 1,
            restart_count: 0,
            last_error: "exited with status 1",
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(expiredCrashed.title).toBeUndefined();
    expect(labelItems(expiredCrashed.menu)[1].label).toBe("Engine Healthy · Starter");
    expect(expiredCrashed.nextExpiryAtMs).toBeNull();

    // 3. Crashed service with stopped_at=null falls back to started_at (26 minutes ago -> expired)
    const fallbackExpired = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: expiredStoppedIso,
            stopped_at: null,
            exit_code: 1,
            restart_count: 0,
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(fallbackExpired.title).toBeUndefined();
    expect(fallbackExpired.nextExpiryAtMs).toBeNull();

    // 4. Expired crashed service does not shadow active running workflows
    const expiredPlusRunning = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 1 },
        bootError: null,
        runningCount: 1,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            stopped_at: expiredStoppedIso,
            restart_count: 0,
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(expiredPlusRunning.title).toEqual([{ text: " 1 running" }]);

    // 5. Expired approvals/human inputs are filtered out; nextExpiryAtMs tracks earliest unexpired item
    const freshApprovalExp = nowMs + 90_000;
    const freshCrashStopped = nowMs - 2 * 60 * 1000;
    const mixedPending = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "svc_fresh",
            name: "svc_fresh",
            enabled: true,
            state: "crashed",
            stopped_at: new Date(freshCrashStopped).toISOString(),
            restart_count: 1,
            restart_policy: "on_failure",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [
          {
            approval_id: "apr_old",
            trace_id: "trc_old",
            session_id: "sess_old",
            workspace_id: "ws_1",
            workflow_name: "wf_a",
            step_id: "s1",
            tool_name: "old_tool",
            arguments: {},
            status: "pending",
            created_at: new Date(nowMs - 3_600_000).toISOString(),
            expires_at: new Date(nowMs).toISOString(),
          },
          {
            approval_id: "apr_live",
            trace_id: "trc_live",
            session_id: "sess_live",
            workspace_id: "ws_1",
            workflow_name: "wf_a",
            step_id: "s2",
            tool_name: "live_tool",
            arguments: {},
            status: "pending",
            created_at: new Date(nowMs - 60_000).toISOString(),
            expires_at: new Date(freshApprovalExp).toISOString(),
          },
        ],
        pendingHumanInputs: [
          {
            request_id: "hi_old",
            trace_id: "trc_hi_old",
            session_id: "sess_hi_old",
            workspace_id: "ws_1",
            workflow_name: "wf_b",
            step_id: "ask_old",
            form_schema: {},
            created_at: new Date(nowMs - 1_200_000).toISOString(),
            expires_at: new Date(nowMs - 10_000).toISOString(),
          },
        ],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const mixedRows = labelItems(mixedPending.menu);
    expect(mixedRows.some((m) => m.label === "Needs Attention (1)" && m.disabled)).toBe(true);
    expect(mixedRows.some((m) => m.label?.includes("live_tool"))).toBe(true);
    expect(mixedRows.some((m) => m.label?.includes("old_tool"))).toBe(false);
    expect(mixedRows.some((m) => m.label?.includes("ask_old"))).toBe(false);
    expect(mixedPending.nextExpiryAtMs).toBe(freshApprovalExp);
  } finally {
    setLangPref(prevLang);
  }
});

test("buildTrayDescriptor formats relative timestamps on Recent Runs and filters runs older than 3 days", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-07T05:31:00Z");
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
    onShowWindow: noop,
    onOpenOverview: noop,
    onOpenRunsList: noop,
    onOpenRunDetail: noop,
    onOpenEngineSettings: noop,
    onOpenBackgroundServices: noop,
    onNewRun: noop,
    onLaunchPreset: noop,
    onQuit: noop,
  };
  const healthyDaemon = {
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 1800,
    workspaces_count: 1,
    active_runs: 0,
    pending_approvals: 0,
    mcp_connected: 0,
    mcp_total: 0,
  };
  const mkSession = (id: string, workflow: string, ageMs: number, latencyMs = 1200) => {
    const ts = new Date(nowMs - ageMs).toISOString();
    return {
      session_id: `sess_${id}`,
      latest_trace_id: `trc_${id}`,
      workspace_id: "ws_1",
      workspace_name: "Starter",
      workflow_name: workflow,
      source: "schedule",
      status: "completed" as const,
      run_count: 1,
      pending_approvals: 0,
      input_preview: "",
      output_preview: "",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: latencyMs,
      started_at: ts,
      updated_at: ts,
    };
  };
  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    const sessions = [
      mkSession("now", "wf_patrol", 20 * 1000, 15),
      mkSession("hour", "wf_patrol", 65 * 60 * 1000, 14_700),
      mkSession("day", "wf_err", 25 * 60 * 60 * 1000, 5200),
      mkSession("edge_in", "wf_patrol", TRAY_RECENT_RUN_MAX_AGE_MS - 3_600_000, 500),
      mkSession("exact_3d", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS, 500),
      mkSession("old", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS + 60_000, 500),
    ];

    setLangPref("zh");
    const zhTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions,
        workflows: [],
        nowMs,
      },
      cb,
    );
    const zhRecent = labelItems(
      labelItems(zhTray.menu).find((m) => m.label === "最近运行")?.submenu ?? [],
    );
    expect(zhRecent.map((m) => m.label)).toEqual([
      "wf_patrol — 已完成 · 15ms · 刚刚",
      "wf_patrol — 已完成 · 14.7s · 1 小时前",
      "wf_err — 已完成 · 5.2s · 1 天前",
      "wf_patrol — 已完成 · 500ms · 2 天前",
      "查看全部运行记录…",
    ]);
    expect(zhTray.nextExpiryAtMs).toBe(nowMs + 40 * 1000);

    setLangPref("en");
    const enTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions,
        workflows: [],
        nowMs,
      },
      cb,
    );
    const enRecent = labelItems(
      labelItems(enTray.menu).find((m) => m.label === "Recent Runs")?.submenu ?? [],
    );
    expect(enRecent.map((m) => m.label)).toEqual([
      "wf_patrol — Completed · 15ms · just now",
      "wf_patrol — Completed · 14.7s · 1h ago",
      "wf_err — Completed · 5.2s · 1d ago",
      "wf_patrol — Completed · 500ms · 2d ago",
      "View All Runs…",
    ]);

    // When all sessions exceed 3 days, Recent Runs shows the empty disabled item
    const allExpiredTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [
          mkSession("exact_3d", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS),
          mkSession("old", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS + 60_000),
        ],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(allExpiredTray.menu).some(
        (m) => m.label === "Recent Runs (None yet)" && m.disabled === true,
      ),
    ).toBe(true);
    expect(allExpiredTray.nextExpiryAtMs).toBeNull();
  } finally {
    setLangPref(prevLang);
  }
});

test("buildTrayDescriptor names running workflow(s) and opens run detail directly from status row", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-07T05:50:00Z");
  const calls: string[] = [];
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
    onShowWindow: noop,
    onOpenOverview: noop,
    onOpenRunsList: () => calls.push("runs_list"),
    onOpenRunDetail: (traceId) => calls.push(`run:${traceId}`),
    onOpenEngineSettings: noop,
    onOpenBackgroundServices: noop,
    onNewRun: noop,
    onLaunchPreset: noop,
    onQuit: noop,
  };
  const healthyDaemon = {
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 1800,
    workspaces_count: 1,
    active_runs: 1,
    pending_approvals: 0,
    mcp_connected: 0,
    mcp_total: 0,
  };
  const workflows = [
    {
      name: "net_support",
      title: "客服-智能答疑",
      file_name: "net_support.md",
      step_count: 3,
      error_count: 0,
      warning_count: 0,
      inputs: [],
    },
    {
      name: "ops_monitor",
      title: "监控-接口异常巡检",
      file_name: "ops_monitor.md",
      step_count: 4,
      error_count: 0,
      warning_count: 0,
      inputs: [],
    },
  ];
  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    // 1. Single running workflow resolved from liveRunRecords even when sessions is empty
    const singleLive = {
      trc_live_1: {
        trace_id: "trc_live_1",
        workflow_name: "net_support",
        started_at: new Date(nowMs - 15_000).toISOString(),
        status: "running" as const,
      },
    };
    setLangPref("zh");
    const singleZh = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_live_1"],
        liveRunRecords: singleLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const singleZhStatus = labelItems(singleZh.menu)[1];
    expect(singleZhStatus.label).toBe("正在运行：客服-智能答疑 — 查看…");
    singleZhStatus.onSelect?.();

    setLangPref("en");
    const singleEn = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_live_1"],
        liveRunRecords: singleLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    expect(labelItems(singleEn.menu)[1].label).toBe("Running: 客服-智能答疑 — View…");
    expect(calls).toEqual(["run:trc_live_1"]);

    // 2. Multiple running workflows expose submenu with direct detail jump + View All Runs
    const multiLive = {
      ...singleLive,
      trc_live_2: {
        trace_id: "trc_live_2",
        workflow_name: "ops_monitor",
        started_at: new Date(nowMs - 2 * 60 * 1000).toISOString(),
        status: "running" as const,
      },
    };
    setLangPref("zh");
    const multiZh = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 2 },
        bootError: null,
        runningCount: 2,
        maturedRunningTraceIds: ["trc_live_1", "trc_live_2"],
        liveRunRecords: multiLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const multiZhStatus = labelItems(multiZh.menu)[1];
    expect(multiZhStatus.label).toBe("正在运行 (2)：客服-智能答疑 等");
    const multiZhSub = labelItems(multiZhStatus.submenu ?? []);
    expect(multiZhSub.map((m) => m.label)).toEqual([
      "客服-智能答疑 · 刚刚",
      "监控-接口异常巡检 · 2 分钟前",
      "查看全部运行记录…",
    ]);
    multiZhSub[1].onSelect?.();
    multiZhSub[2].onSelect?.();

    setLangPref("en");
    const multiEn = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 2 },
        bootError: null,
        runningCount: 2,
        maturedRunningTraceIds: ["trc_live_1", "trc_live_2"],
        liveRunRecords: multiLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const multiEnStatus = labelItems(multiEn.menu)[1];
    expect(multiEnStatus.label).toBe("Running (2): 客服-智能答疑 +1");
    expect(labelItems(multiEnStatus.submenu ?? []).map((m) => m.label)).toEqual([
      "客服-智能答疑 · just now",
      "监控-接口异常巡检 · 2m ago",
      "View All Runs…",
    ]);

    // 3. Fallback without run metadata keeps generic label -> runs list
    const fallbackTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_unknown"],
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const fallbackStatus = labelItems(fallbackTray.menu)[1];
    expect(fallbackStatus.label).toBe("Engine Healthy · 1 running — View Runs…");
    fallbackStatus.onSelect?.();

    expect(calls).toEqual(["run:trc_live_1", "run:trc_live_2", "runs_list", "runs_list"]);
  } finally {
    setLangPref(prevLang);
  }
});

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

test("suppresses background UI refreshes and toasts while hidden to tray", () => {
  const prevVisible = isWindowVisible();
  const prevSessions = storeSignals.sessions();
  const prevLiveRuns = storeSignals.liveRunRecords();
  consumeBackgroundDirtyFlags();

  try {
    storeSignals.sessions.set([]);
    storeSignals.liveRunRecords.set({});

    hideMainWindowToTray();
    expect(isWindowVisible()).toBe(false);

    const patrolRunStart: RunRecord = {
      trace_id: "trc_patrol_1",
      session_id: "sess_patrol_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "wecom_patrol",
      source: "schedule",
      origin: { kind: "schedule", trigger_id: "every:10s" },
      status: "running",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: "2026-12-05T09:00:00Z",
    };
    const patrolRunDone: RunRecord = {
      ...patrolRunStart,
      status: "completed",
      latency_ms: 2,
      finished_at: "2026-12-05T09:00:00Z",
    };

    handleIncomingEvent({ event: "run_started", data: { run: patrolRunStart } });
    handleIncomingEvent({ event: "run_finished", data: { run: patrolRunDone } });

    expect(getHiddenRunningCount()).toBe(0);
    // 0-token scheduled patrol must not churn sessions while hidden
    expect(getSessions()).toEqual([]);

    const dirtyAfterPatrol = consumeBackgroundDirtyFlags();
    expect(dirtyAfterPatrol.sessions).toBe(true);
    expect(dirtyAfterPatrol.health).toBe(true);
    expect(dirtyAfterPatrol.stats).toBe(true);
    expect(dirtyAfterPatrol.schedules).toBe(true);

    // Non-empty manual run updates sessions in-memory for Tray Recent Runs
    const manualRun: RunRecord = {
      trace_id: "trc_manual_tray_1",
      session_id: "sess_manual_tray_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "after_sale_qa",
      source: "http",
      origin: { kind: "api" },
      status: "completed",
      input_json: { question: "status" },
      final_output: "Checked OK",
      total_tokens: { prompt_tokens: 80, completion_tokens: 40, total_tokens: 120 },
      latency_ms: 850,
      started_at: "2026-12-05T09:01:00Z",
      finished_at: "2026-12-05T09:01:01Z",
    };

    handleIncomingEvent({ event: "run_started", data: { run: { ...manualRun, status: "running", total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 } } } });
    handleIncomingEvent({ event: "run_finished", data: { run: manualRun } });

    const sessionsNow = getSessions();
    expect(sessionsNow.length).toBe(1);
    expect(sessionsNow[0].latest_trace_id).toBe("trc_manual_tray_1");
    expect(sessionsNow[0].output_preview).toBe("Checked OK");
  } finally {
    consumeBackgroundDirtyFlags();
    storeSignals.sessions.set(prevSessions);
    storeSignals.liveRunRecords.set(prevLiveRuns);
    if (prevVisible) {
      revealMainWindow();
    } else {
      storeSignals.windowVisible.set(false);
    }
  }
});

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

test("delays tray running state by 1s and suppresses sub-1s runs across visible/hidden windows", async () => {
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const prevVisible = isWindowVisible();
  const prevSessions = getSessions();
  const prevLiveRuns = { ...storeSignals.liveRunRecords() };

  const mkRun = (traceId: string, status: "running" | "completed"): RunRecord => ({
    trace_id: traceId,
    session_id: `sess_${traceId}`,
    workspace_id: "starter",
    workspace_name: "Starter",
    workflow_name: "ops_diagnose",
    source: "studio",
    origin: { kind: "manual" },
    status,
    input_json: {},
    final_output: status === "completed" ? "done" : undefined,
    total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
    latency_ms: status === "completed" ? 120 : 0,
    started_at: "2026-12-05T10:00:00Z",
    finished_at: status === "completed" ? "2026-12-05T10:00:01Z" : undefined,
  });

  const noop = () => {};
  const trayCb: TrayMenuCallbacks = {
    onShowWindow: noop,
    onOpenOverview: noop,
    onOpenRunsList: noop,
    onOpenRunDetail: noop,
    onOpenEngineSettings: noop,
    onOpenBackgroundServices: noop,
    onNewRun: noop,
    onLaunchPreset: noop,
    onQuit: noop,
  };

  try {
    resetTrayRunTracking();
    storeSignals.windowVisible.set(true);

    // 1. Sub-1s run while window is visible never surfaces in tray title or Recent Runs
    handleIncomingEvent({ event: "run_started", data: { run: mkRun("trc_fast_vis", "running") } });
    expect(getTrayRunningCount()).toBe(0);
    await wait(200);
    expect(getTrayRunningCount()).toBe(0);

    const fastTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: {
          status: "ok",
          version: "0.1.0",
          pid: 101,
          uptime_secs: 5,
          workspaces_count: 1,
          active_runs: 1,
          pending_approvals: 0,
          mcp_connected: 0,
          mcp_total: 0,
        },
        bootError: null,
        runningCount: getTrayRunningCount(),
        maturedRunningTraceIds: getTrayMaturedTraceIds(),
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [
          {
            session_id: "sess_trc_fast_vis",
            latest_trace_id: "trc_fast_vis",
            workspace_id: "starter",
            workspace_name: "Starter",
            workflow_name: "ops_diagnose",
            source: "studio",
            origin: { kind: "manual" },
            status: "running",
            run_count: 1,
            pending_approvals: 0,
            input_preview: "",
            output_preview: "",
            total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
            latency_ms: 0,
            started_at: "2026-12-05T10:00:00Z",
            updated_at: "2026-12-05T10:00:00Z",
          },
        ],
        workflows: [],
      },
      trayCb,
    );
    expect(fastTray.title).toBeUndefined();
    const recentSub = fastTray.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" && m !== null && "label" in m && m.label === "Recent Runs (None yet)",
    );
    expect(recentSub?.disabled).toBe(true);

    handleIncomingEvent({ event: "run_finished", data: { run: mkRun("trc_fast_vis", "completed") } });
    expect(getTrayRunningCount()).toBe(0);

    // 2. Long (>= 1s) run matures at ~1s; overlapping <1s run does not bump matured count
    handleIncomingEvent({ event: "run_started", data: { run: mkRun("trc_slow", "running") } });
    expect(getTrayRunningCount()).toBe(0);
    await wait(1150);
    expect(getTrayRunningCount()).toBe(1);
    expect(getTrayMaturedTraceIds()).toEqual(["trc_slow"]);

    storeSignals.windowVisible.set(false);
    handleIncomingEvent({ event: "run_started", data: { run: mkRun("trc_fast_2", "running") } });
    await wait(150);
    expect(getTrayRunningCount()).toBe(1);
    handleIncomingEvent({ event: "run_finished", data: { run: mkRun("trc_fast_2", "completed") } });
    expect(getTrayRunningCount()).toBe(1);

    handleIncomingEvent({ event: "run_finished", data: { run: mkRun("trc_slow", "completed") } });
    expect(getTrayRunningCount()).toBe(0);
    expect(getTrayMaturedTraceIds()).toEqual([]);
  } finally {
    resetTrayRunTracking();
    consumeBackgroundDirtyFlags();
    storeSignals.sessions.set(prevSessions);
    storeSignals.liveRunRecords.set(prevLiveRuns);
    storeSignals.windowVisible.set(prevVisible);
  }
});

test("prevents stale tray running state from out-of-order finish events and zero active_runs health reconciliation", () => {
  try {
    resetTrayRunTracking();

    // 1. Finish arrives before stale start/refreshSessions: late trackTrayRunStarted must NOT resurrect trace
    trackTrayRunFinished("trc_oo_1");
    trackTrayRunStarted(
      {
        trace_id: "trc_oo_1",
        parent_trace_id: null,
        source: "schedule",
        origin: { kind: "schedule" },
      },
      0,
    );
    expect(getTrayRunningCount()).toBe(0);
    expect(getTrayMaturedTraceIds()).toEqual([]);

    // 2. Missed run_finished is self-healed when health reports active_runs=0 after run started
    trackTrayRunStarted(
      {
        trace_id: "trc_zombie",
        parent_trace_id: null,
        source: "schedule",
        origin: { kind: "schedule" },
      },
      0,
    );
    expect(getTrayRunningCount()).toBe(1);
    reconcileTrayRunsWithHealth(0, Date.now() + 1);
    expect(getTrayRunningCount()).toBe(0);
    expect(getTrayMaturedTraceIds()).toEqual([]);

    // 3. Health snapshot fetched BEFORE a brand new run started must not prematurely clear it
    const beforeStartMs = Date.now() - 10;
    trackTrayRunStarted(
      {
        trace_id: "trc_brand_new",
        parent_trace_id: null,
        source: "schedule",
        origin: { kind: "schedule" },
      },
      0,
    );
    expect(getTrayRunningCount()).toBe(1);
    reconcileTrayRunsWithHealth(0, beforeStartMs);
    expect(getTrayRunningCount()).toBe(1);
    expect(getTrayMaturedTraceIds()).toEqual(["trc_brand_new"]);
  } finally {
    resetTrayRunTracking();
  }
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

test("plans OS notifications for failed runs, approvals, and human inputs while honoring silent/muted modes and exclusions", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  try {
    const workflows = [{ name: "ops_patrol", title: "Ops Patrol" }];
    const failedRun: RunRecord = {
      trace_id: "trc_fail_1",
      session_id: "sess_fail_1",
      workspace_id: "ws1",
      workspace_name: "WS 1",
      workflow_name: "ops_patrol",
      source: "schedule",
      origin: { kind: "schedule" },
      status: "failed",
      input_json: {},
      error: "Database **timeout** after 10s",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 120,
      started_at: "2026-12-08T08:00:00Z",
      finished_at: "2026-12-08T08:00:01Z",
    };

    // 1. Exclusions: non-failed, sub-workflow children, debug, and eval runs do not notify
    expect(shouldNotifyFailedRun(failedRun)).toBe(true);
    expect(shouldNotifyFailedRun({ ...failedRun, status: "completed" })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, parent_trace_id: "trc_parent" })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, origin: { kind: "debug" } })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, source: "eval", origin: { kind: "eval" } })).toBe(false);

    // 2. Normal mode (`enabled`): resolves workflow title, cleans error markdown, requests attention
    const normalFail = planFailureNotification(
      failedRun,
      { mode: "enabled", onFailure: true, onApproval: true },
      workflows,
    );
    expect(normalFail).toEqual({
      id: "trace:trc_fail_1",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // 3. Silent mode: keeps banner, silences sound and Dock bounce
    const silentFail = planFailureNotification(
      failedRun,
      { mode: "silent", onFailure: true, onApproval: true },
      workflows,
    );
    expect(silentFail?.silent).toBe(true);
    expect(silentFail?.requestAttention).toBe(false);

    // 4. Muted mode or category disabled: returns null
    expect(
      planFailureNotification(
        failedRun,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();
    expect(
      planFailureNotification(
        failedRun,
        { mode: "enabled", onFailure: false, onApproval: true },
        workflows,
      ),
    ).toBeNull();

    // 5. Tool approval & human input honor mode and `onApproval`
    const apr = {
      trace_id: "trc_apr_1",
      workflow_name: "ops_patrol",
      tool_name: "shell.exec",
    };
    expect(
      planApprovalNotification(
        apr,
        { mode: "enabled", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toEqual({
      id: "trace:trc_apr_1",
      title: "Marklet Approval Required",
      body: "Ops Patrol wants to run shell.exec",
      silent: false,
      requestAttention: true,
    });
    expect(
      planApprovalNotification(
        apr,
        { mode: "silent", onFailure: true, onApproval: true },
        workflows,
      )?.silent,
    ).toBe(true);
    expect(
      planApprovalNotification(
        apr,
        { mode: "enabled", onFailure: true, onApproval: false },
        workflows,
      ),
    ).toBeNull();
    expect(
      planApprovalNotification(
        apr,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();

    const inp = {
      trace_id: "trc_inp_1",
      workflow_name: "ops_patrol",
      step_id: "confirm_step",
      prompt: "Please confirm target cluster",
    };
    expect(
      planHumanInputNotification(
        inp,
        { mode: "silent", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toEqual({
      id: "trace:trc_inp_1",
      title: "Marklet Input Required",
      body: "Ops Patrol · Please confirm target cluster",
      silent: true,
      requestAttention: false,
    });
    expect(
      planHumanInputNotification(
        inp,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();
    expect(
      planHumanInputNotification(
        inp,
        { mode: "enabled", onFailure: true, onApproval: false },
        workflows,
      ),
    ).toBeNull();
  } finally {
    setLangPref(prevLang);
  }
});

test("buildTrayDescriptor toggles one-click notification mute when callback is provided", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  const modeCalls: string[] = [];

  try {
    const baseState = {
      workspaceName: "Starter",
      daemonHealth: {
        status: "ok",
        version: "0.1.0",
        pid: 1,
        uptime_secs: 10,
        workspaces_count: 1,
        active_runs: 0,
        pending_approvals: 0,
        mcp_connected: 0,
        mcp_total: 0,
      },
      bootError: null,
      runningCount: 0,
      serviceStatuses: [],
      pendingApprovals: [],
      pendingHumanInputs: [],
      pinnedPresets: [],
      sessions: [],
      workflows: [],
    };
    const noop = () => {};
    const callbacks: TrayMenuCallbacks = {
      onShowWindow: noop,
      onOpenOverview: noop,
      onOpenRunsList: noop,
      onOpenRunDetail: noop,
      onOpenEngineSettings: noop,
      onOpenBackgroundServices: noop,
      onNewRun: noop,
      onLaunchPreset: noop,
      onSetNotificationMode: (m) => modeCalls.push(m),
      onQuit: noop,
    };

    const enabledTray = buildTrayDescriptor(
      { ...baseState, notificationMode: "enabled" },
      callbacks,
    );
    const muteItemEn = enabledTray.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "Mute System Notifications",
    );
    expect(muteItemEn).toBeDefined();
    expect(muteItemEn?.checked).toBe(false);
    muteItemEn?.onSelect?.();
    expect(modeCalls).toEqual(["muted"]);

    const mutedTray = buildTrayDescriptor(
      { ...baseState, notificationMode: "muted" },
      callbacks,
    );
    const muteItemMuted = mutedTray.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "Mute System Notifications",
    );
    expect(muteItemMuted?.checked).toBe(true);
    muteItemMuted?.onSelect?.();
    expect(modeCalls).toEqual(["muted", "enabled"]);
  } finally {
    setLangPref(prevLang);
  }
});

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

test("buildTrayDescriptor lists detached panels with focus and dock-all callbacks", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  try {
    const calls: string[] = [];
    const desc = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        detachedPanels: [
          {
            workspaceId: "starter",
            panelName: "companion",
            title: "Companion",
            workspaceName: "Starter",
          },
        ],
      },
      {
        onShowWindow: () => {},
        onOpenOverview: () => {},
        onOpenRunsList: () => {},
        onOpenRunDetail: () => {},
        onOpenEngineSettings: () => {},
        onOpenBackgroundServices: () => {},
        onNewRun: () => {},
        onLaunchPreset: () => {},
        onFocusDetachedPanel: (ws, name) => calls.push(`focus:${ws}:${name}`),
        onDockAllDetachedPanels: () => calls.push("dock-all"),
        onQuit: () => {},
      },
    );

    type ActionMenuItem = Extract<MenuItem, { label?: string }>;
    const topItems = desc.menu.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );
    const detachedParent = topItems.find((m) => m.label?.includes("Detached Panels"));
    expect(detachedParent).toBeTruthy();
    const subItems = (detachedParent?.submenu ?? []).filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );
    const focusItem = subItems.find((m) => m.label === "Companion (Starter)");
    const dockAllItem = subItems.find((m) => m.label?.includes("Dock All"));
    expect(focusItem).toBeTruthy();
    expect(dockAllItem).toBeTruthy();
    focusItem?.onSelect?.();
    dockAllItem?.onSelect?.();
    expect(calls).toEqual(["focus:starter:companion", "dock-all"]);
  } finally {
    setLangPref(prevLang);
  }
});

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

test("streak-aware failure notifications notify on 1st failure, stay silent on 2nd, notify Suspended on 3rd, and always notify manual runs", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  try {
    const workflows = [{ name: "ops_patrol", title: "Ops Patrol" }];
    const prefs = { mode: "enabled" as const, onFailure: true, onApproval: true };
    const autoFail: RunRecord = {
      trace_id: "trc_streak_1",
      session_id: "sess_streak_1",
      workspace_id: "ws1",
      workspace_name: "WS 1",
      workflow_name: "ops_patrol",
      source: "schedule",
      origin: { kind: "schedule" },
      status: "failed",
      input_json: {},
      error: "Database **timeout** after 10s",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 120,
      started_at: "2026-12-09T08:00:00Z",
      finished_at: "2026-12-09T08:00:01Z",
    };

    // 1st automatic failure: standard failure notification
    const fail1 = planFailureNotification(autoFail, prefs, workflows, {
      consecutive_failures: 1,
      suspended: false,
      newly_suspended: false,
    });
    expect(fail1).toEqual({
      id: "trace:trc_streak_1",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // 2nd automatic failure: silent (null)
    const fail2 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_2" },
      prefs,
      workflows,
      {
        consecutive_failures: 2,
        suspended: false,
        newly_suspended: false,
      },
    );
    expect(fail2).toBeNull();

    // 3rd automatic failure (newly_suspended): single Auto-run Suspension notification
    const fail3 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_3" },
      prefs,
      workflows,
      {
        consecutive_failures: 3,
        suspended: true,
        newly_suspended: true,
      },
    );
    expect(fail3).toEqual({
      id: "suspend:ws1:ops_patrol",
      title: "Auto-run suspended: Ops Patrol",
      body: "3 consecutive failures · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // Chinese locale copy for suspension notification
    setLangPref("zh");
    const fail3Zh = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_3" },
      prefs,
      workflows,
      {
        consecutive_failures: 3,
        suspended: true,
        newly_suspended: true,
      },
    );
    expect(fail3Zh).toEqual({
      id: "suspend:ws1:ops_patrol",
      title: "已挂起 Ops Patrol 的自动运行",
      body: "连续失败 3 次 · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });
    setLangPref("en");

    // Already suspended (!newly_suspended): silent (null)
    const fail4 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_4" },
      prefs,
      workflows,
      {
        consecutive_failures: 4,
        suspended: true,
        newly_suspended: false,
      },
    );
    expect(fail4).toBeNull();

    // Manual failure (no streakTransition): always notifies
    const manualFail = planFailureNotification(
      {
        ...autoFail,
        trace_id: "trc_manual_fail",
        source: "studio",
        origin: { kind: "manual" },
      },
      prefs,
      workflows,
      null,
    );
    expect(manualFail).toEqual({
      id: "trace:trc_manual_fail",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });
  } finally {
    setLangPref(prevLang);
  }
});

test("autorun_state_changed SSE event patches workflows, detail, schedules, and hidden dirty flags", () => {
  const prevWs = storeSignals.activeWorkspaceId();
  const prevWfs = storeSignals.workflows();
  const prevDetail = storeSignals.workflowDetail();
  const prevScheds = storeSignals.scheduleStatuses();
  const prevVisible = isWindowVisible();
  try {
    storeSignals.activeWorkspaceId.set("ws_m2");
    storeSignals.workflows.set([
      {
        name: "ops_patrol",
        title: "Ops Patrol",
        file_name: "ops_patrol.md",
        step_count: 1,
        error_count: 0,
        warning_count: 0,
        inputs: [],
      },
    ]);
    storeSignals.workflowDetail.set({
      name: "ops_patrol",
      title: "Ops Patrol",
      file_name: "ops_patrol.md",
      raw_markdown: "",
      inputs: [],
      diagnostics: [],
    });
    storeSignals.scheduleStatuses.set([
      {
        workspace_id: "ws_m2",
        workspace_name: "WS M2",
        workflow_name: "ops_patrol",
        expression: "every 1h",
        enabled: true,
      },
    ]);

    const suspendedState = {
      workspace_id: "ws_m2",
      workflow_name: "ops_patrol",
      consecutive_failures: 3,
      suspended: true,
      suspended_at: "2026-12-09T08:15:00Z",
      last_failure_trace_id: "trc_3",
      last_failure_error: "boom",
      last_failure_at: "2026-12-09T08:15:00Z",
      updated_at: "2026-12-09T08:15:00Z",
    };

    // Visible path patches in-memory signals immediately
    revealMainWindow();
    handleIncomingEvent({
      event: "autorun_state_changed",
      data: {
        workspace_id: "ws_m2",
        workflow_name: "ops_patrol",
        state: suspendedState,
      },
    });
    expect(storeSignals.workflows()[0]?.autorun_state?.suspended).toBe(true);
    expect(storeSignals.workflowDetail()?.autorun_state?.consecutive_failures).toBe(3);
    expect(storeSignals.scheduleStatuses()[0]?.autorun_state?.suspended).toBe(true);

    // Hidden path also patches signals and marks schedules + workflows dirty
    consumeBackgroundDirtyFlags();
    hideMainWindowToTray();
    const resumedState = {
      workspace_id: "ws_m2",
      workflow_name: "ops_patrol",
      consecutive_failures: 0,
      suspended: false,
      updated_at: "2026-12-09T08:20:00Z",
    };
    handleIncomingEvent({
      event: "autorun_state_changed",
      data: {
        workspace_id: "ws_m2",
        workflow_name: "ops_patrol",
        state: resumedState,
      },
    });
    expect(storeSignals.workflows()[0]?.autorun_state?.suspended).toBe(false);
    expect(storeSignals.scheduleStatuses()[0]?.autorun_state?.consecutive_failures).toBe(0);
    const dirty = consumeBackgroundDirtyFlags();
    expect(dirty.schedules).toBe(true);
    expect(dirty.workflows).toBe(true);
  } finally {
    storeSignals.activeWorkspaceId.set(prevWs);
    storeSignals.workflows.set(prevWfs);
    storeSignals.workflowDetail.set(prevDetail);
    storeSignals.scheduleStatuses.set(prevScheds);
    if (prevVisible) revealMainWindow();
    else hideMainWindowToTray();
  }
});

test("M3: planApprovalExpiredNotification, rearmed SSE suppression, and ToolEditor approval_timeout parity", () => {
  const prevLang = getLangPref();
  const prevVisible = isWindowVisible();
  const prevInputs = storeSignals.pendingHumanInputs();
  try {
    setLangPref("en");
    const prefs = { mode: "enabled" as const, onFailure: true, onApproval: true };
    const workflows = [{ name: "deploy_prod", title: "Deploy Prod" }];

    // 1. Approval expired by system:timeout produces dedicated notification
    const expPlan = planApprovalExpiredNotification(
      {
        approval_id: "apr_exp_1",
        workflow_name: "deploy_prod",
        tool_name: "k8s.rollout",
        status: "expired",
        decided_by: "system:timeout",
      },
      prefs,
      workflows,
    );
    expect(expPlan).toEqual({
      id: "apr-expired:apr_exp_1",
      title: "Marklet Approval Expired",
      body: "Deploy Prod · k8s.rollout expired before a decision was made",
      silent: false,
      requestAttention: true,
    });

    // Cancelled / interrupted / approved approvals return null
    expect(
      planApprovalExpiredNotification(
        {
          approval_id: "apr_can_1",
          workflow_name: "deploy_prod",
          tool_name: "k8s.rollout",
          status: "expired",
          decided_by: "system:cancelled",
        },
        prefs,
        workflows,
      ),
    ).toBeNull();
    expect(
      planApprovalExpiredNotification(
        {
          approval_id: "apr_int_1",
          workflow_name: "deploy_prod",
          tool_name: "k8s.rollout",
          status: "expired",
          decided_by: "system:interrupted",
        },
        prefs,
        workflows,
      ),
    ).toBeNull();
    expect(
      planApprovalExpiredNotification(
        {
          approval_id: "apr_ok_1",
          workflow_name: "deploy_prod",
          tool_name: "k8s.rollout",
          status: "approved",
          decided_by: "studio-user",
        },
        prefs,
        workflows,
      ),
    ).toBeNull();
    expect(
      planApprovalExpiredNotification(
        {
          approval_id: "apr_muted_1",
          workflow_name: "deploy_prod",
          tool_name: "k8s.rollout",
          status: "expired",
          decided_by: "system:timeout",
        },
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();

    // 2. rearmed human_input_requested still updates pendingHumanInputs and marks dirty without error
    revealMainWindow();
    storeSignals.pendingHumanInputs.set([]);
    handleIncomingEvent({
      event: "human_input_requested",
      data: {
        request_id: "hi_rearmed_1",
        trace_id: "trc_rearmed_1",
        session_id: "sess_rearmed_1",
        workspace_id: "ws_1",
        workflow_name: "deploy_prod",
        step_id: "confirm",
        form_schema: { type: "object", properties: {} },
        created_at: "2026-12-09T10:00:00Z",
        expires_at: "2026-12-10T10:00:00Z",
        rearmed: true,
      },
    });
    expect(storeSignals.pendingHumanInputs().some((h) => h.request_id === "hi_rearmed_1")).toBe(
      true,
    );

    // run_recovered marks background dirty flags when hidden
    consumeBackgroundDirtyFlags();
    hideMainWindowToTray();
    handleIncomingEvent({
      event: "run_recovered",
      data: {
        trace_id: "trc_rearmed_1",
        workspace_id: "ws_1",
        workflow_name: "deploy_prod",
        event: {
          recovered_at: "2026-12-09T10:05:00Z",
          step_id: "confirm",
          step_index: 1,
          previous_status: "waiting_input",
          reason: "daemon_restart",
        },
      },
    });
    const dirty = consumeBackgroundDirtyFlags();
    expect(dirty.sessions).toBe(true);
    expect(dirty.health).toBe(true);

    // 3. ToolEditor draft & payload parity for approval_timeout
    const loadedDraft = resolveInitialToolDraft(
      {
        name: "gated_deploy",
        type: "bash",
        description: "Deploy",
        command: "echo",
        args: ["ok"],
        timeout_ms: 10_000,
        max_output_chars: 8_000,
        require_approval: true,
        approval_timeout: "48h",
      },
      null,
    );
    expect(loadedDraft.approvalTimeout).toBe("48h");

    const builtOn = buildValidatedToolPayload({
      ...loadedDraft,
      paramMode: "form",
      baseSchema: null,
      params: [],
      schemaText: "{}",
      approvalTimeout: "3d",
    });
    expect(builtOn.error).toBeUndefined();
    expect(builtOn.payload?.approval_timeout).toBe("3d");

    // When require_approval is false, approval_timeout is omitted from payload
    const builtOff = buildValidatedToolPayload({
      ...loadedDraft,
      requireApproval: false,
      paramMode: "form",
      baseSchema: null,
      params: [],
      schemaText: "{}",
      approvalTimeout: "3d",
    });
    expect(builtOff.error).toBeUndefined();
    expect(builtOff.payload?.approval_timeout).toBeUndefined();
  } finally {
    setLangPref(prevLang);
    storeSignals.pendingHumanInputs.set(prevInputs);
    if (prevVisible) revealMainWindow();
    else hideMainWindowToTray();
  }
});

test("phase11 m4: tray attention priority, deadline countdown, recovery failure parser, preferences parity, and visit baseline", () => {
  const prevLang = getLangPref();
  const prevVisible = isWindowVisible();
  const prevSection = storeSignals.section();
  const prevVisit = getLastOverviewVisitAt();
  const prevBaseline = storeSignals.overviewVisitBaseline();
  try {
    setLangPref("en");

    // 1. Preferences parity: "completed" status filter is valid
    expect(isValidSessionStatus("completed")).toBe(true);
    expect(isValidSessionStatus("bogus")).toBe(false);

    // 2. Deadline countdown: final hour turns urgent (isFinalHour=true), beyond 1h is calm, expired flagged
    const now = Date.parse("2026-12-09T12:00:00Z");
    const urgent = formatDeadlineCountdown("2026-12-09T12:25:00Z", now);
    expect(urgent).not.toBeNull();
    expect(urgent!.isFinalHour).toBe(true);
    expect(urgent!.isExpired).toBe(false);
    expect(urgent!.shortRemaining).toContain("25m");

    const calm = formatDeadlineCountdown("2026-12-09T17:00:00Z", now);
    expect(calm).not.toBeNull();
    expect(calm!.isFinalHour).toBe(false);
    expect(calm!.isExpired).toBe(false);

    const past = formatDeadlineCountdown("2026-12-09T11:50:00Z", now);
    expect(past).not.toBeNull();
    expect(past!.isExpired).toBe(true);
    expect(past!.isFinalHour).toBe(true);

    // 3. Recovery failure parser: replay_diverged vs interrupted_side_effect_unknown vs ordinary
    const div = parseRunRecoveryFailure("replay_diverged: step list changed at step=summarize");
    expect(div?.kind).toBe("replay_diverged");
    const se = parseRunRecoveryFailure(
      "interrupted_side_effect_unknown: tool=crm.issue_refund step=refund",
    );
    expect(se?.kind).toBe("interrupted_side_effect_unknown");
    if (se?.kind === "interrupted_side_effect_unknown") {
      expect(se.toolName).toBe("crm.issue_refund");
    }
    expect(parseRunRecoveryFailure("ordinary network timeout")).toBeNull();

    // 4. Tray attention priority: Abnormal -> N pending -> N problems -> N running
    const healthyDaemon = {
      status: "ok",
      version: "0.1.0",
      pid: 12345,
      uptime_secs: 42,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 1,
      mcp_total: 1,
    };
    let problemsOpened = 0;
    const cb: TrayMenuCallbacks = {
      onShowWindow: () => {},
      onOpenOverview: () => {},
      onOpenOverviewProblems: () => {
        problemsOpened += 1;
      },
      onOpenRunsList: () => {},
      onOpenRunDetail: () => {},
      onOpenEngineSettings: () => {},
      onOpenBackgroundServices: () => {},
      onNewRun: () => {},
      onLaunchPreset: () => {},
      onQuit: () => {},
    };
    const labels = (items: MenuItem[]) =>
      items.filter(
        (m): m is Exclude<MenuItem, { type: "separator" }> =>
          !("type" in m && m.type === "separator"),
      );

    // 4a. Problems outrank Running
    const probOverRun = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 2 },
        bootError: null,
        runningCount: 2,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        problemWorkflowCount: 2,
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      cb,
    );
    expect(probOverRun.title).toEqual([{ text: " 2 problems" }]);
    const probRow = labels(probOverRun.menu).find((m) =>
      (m.label ?? "").includes("2 workflows have problems"),
    );
    expect(probRow).toBeDefined();
    probRow?.onSelect?.();
    expect(problemsOpened).toBe(1);

    // 4b. Pending outranks Problems (title shows pending, menu still surfaces problems row)
    const pendingOverProb = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, pending_approvals: 1 },
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [
          {
            approval_id: "apr_p1",
            trace_id: "trc_p1",
            session_id: "sess_p1",
            workspace_id: "starter",
            workflow_name: "after_sale_qa",
            step_id: "refund",
            tool_name: "crm.issue_refund",
            arguments: {},
            status: "pending",
            created_at: "2026-12-09T11:55:00Z",
            expires_at: "2026-12-09T12:55:00Z",
          },
        ],
        pendingHumanInputs: [],
        problemWorkflowCount: 2,
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs: Date.parse("2026-12-09T12:00:00Z"),
      },
      cb,
    );
    expect(pendingOverProb.title).toEqual([{ text: " 1 pending" }]);
    expect(
      labels(pendingOverProb.menu).some((m) =>
        (m.label ?? "").includes("2 workflows have problems"),
      ),
    ).toBe(true);

    // 4c. Abnormal outranks Pending & Problems
    const abnormalTop = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: null,
        bootError: "Engine unreachable",
        runningCount: 1,
        serviceStatuses: [],
        pendingApprovals: [
          {
            approval_id: "apr_p2",
            trace_id: "trc_p2",
            session_id: "sess_p2",
            workspace_id: "starter",
            workflow_name: "after_sale_qa",
            step_id: "refund",
            tool_name: "crm.issue_refund",
            arguments: {},
            status: "pending",
            created_at: "2026-12-09T11:55:00Z",
            expires_at: "2026-12-09T12:55:00Z",
          },
        ],
        pendingHumanInputs: [],
        problemWorkflowCount: 2,
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs: Date.parse("2026-12-09T12:00:00Z"),
      },
      cb,
    );
    expect(abnormalTop.title).toEqual([{ text: " Abnormal" }]);

    // 5. Visit baseline updates ONLY when leaving Overview or hiding window to tray
    revealMainWindow();
    const fixedBaseline = "2026-12-09T08:00:00.000Z";
    setLastOverviewVisitAt(fixedBaseline);
    storeSignals.overviewVisitBaseline.set(fixedBaseline);
    storeSignals.section.set("overview");
    // Staying on Overview must NOT bump last_overview_visit_at
    expect(getLastOverviewVisitAt()).toBe(fixedBaseline);
    expect(getOverviewVisitBaseline()).toBe(fixedBaseline);
    // Leaving Overview -> Sessions DOES bump last_overview_visit_at
    selectSection("sessions");
    const afterLeave = getLastOverviewVisitAt();
    expect(afterLeave).not.toBeNull();
    expect(afterLeave).not.toBe(fixedBaseline);
    // Hiding window to tray while on Overview ALSO bumps last_overview_visit_at
    const secondBaseline = "2026-12-09T09:00:00.000Z";
    setLastOverviewVisitAt(secondBaseline);
    storeSignals.section.set("overview");
    hideMainWindowToTray();
    expect(getLastOverviewVisitAt()).not.toBe(secondBaseline);

    // openOverviewProblems targets Overview problems section
    openOverviewProblems();
    expect(storeSignals.section()).toBe("overview");
    expect(storeSignals.overviewFocusTarget()).toBe("problems");
    storeSignals.overviewFocusTarget.set(null);
    markOverviewVisitedIfActive();
  } finally {
    setLangPref(prevLang);
    setLastOverviewVisitAt(prevVisit);
    storeSignals.overviewVisitBaseline.set(prevBaseline);
    storeSignals.section.set(prevSection);
    if (prevVisible) revealMainWindow();
    else hideMainWindowToTray();
  }
});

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

test("Quick Trigger: parses marklet:// deep links and validates shortcut chords", () => {
  const parsedJson = parseQuickTriggerUrl(
    "marklet://run/after_sale_qa?workspace=starter&input=%7B%22order_id%22%3A%22ORD-7%22%7D&clipboard=1",
  );
  expect(parsedJson).toEqual({
    workflow: "after_sale_qa",
    workspace: "starter",
    input: { order_id: "ORD-7" },
    clipboard: true,
  });

  const parsedQuery = parseQuickTriggerUrl(
    "marklet://run/after_sale_qa?question=hello%20world&autorun=1",
  );
  expect(parsedQuery).toEqual({
    workflow: "after_sale_qa",
    workspace: null,
    input: { question: "hello world" },
    clipboard: false,
  });

  expect(parseQuickTriggerUrl("https://evil.example.com/run/after_sale_qa")).toBeNull();
  expect(parseQuickTriggerUrl("marklet://unknown/foo")).toBeNull();

  expect(isValidShortcutChord("")).toBe(true);
  expect(isValidShortcutChord("mod+shift+m")).toBe(true);
  expect(isValidShortcutChord("alt+space")).toBe(true);
  expect(isValidShortcutChord("m")).toBe(false);
});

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

test("NSH 0.10.0: unit helpers — WorkspaceDock layout, Dock menu, DiffView.stats, paths, shortcuts & flow DnD", () => {
  // 1. WorkspaceDock layout reconciliation & active-panel collection
  const initialDock = reconcilePanelDockLayout(null, ["alpha", "beta"], "beta");
  expect(initialDock.center.type).toBe("split");
  expect(collectActiveDockPanels(initialDock)).toEqual(["beta"]);

  const multiSplitLayout = {
    center: {
      type: "split" as const,
      axis: "vertical" as const,
      children: [
        { type: "tabs" as const, panels: ["alpha", "beta"], activeIndex: 0 },
        { type: "tabs" as const, panels: ["gamma"], activeIndex: 0 },
      ],
    },
  };
  expect(collectActiveDockPanels(multiSplitLayout)).toEqual(["alpha", "gamma"]);
  const reconciled = reconcilePanelDockLayout(multiSplitLayout, ["alpha", "gamma", "delta"]);
  expect(reconciled.center.type).toBe("split");
  expect(collectActiveDockPanels(reconciled)).toEqual(["alpha", "gamma"]);
  if (reconciled.center.type === "split") {
    expect(reconciled.center.children.length).toBe(2);
    const first = reconciled.center.children[0];
    expect(first.type).toBe("tabs");
    if (first.type === "tabs") {
      expect(first.panels).toEqual(["alpha", "delta"]);
    }
  }
  const emptyDock = reconcilePanelDockLayout(multiSplitLayout, []);
  expect(emptyDock).toEqual({
    center: { type: "split", axis: "vertical", children: [] },
  });

  // 2. macOS Dock menu builder reuses tray items without duplicate Quit / Mute items
  const noopCallbacks: TrayMenuCallbacks = {
    onShowWindow: () => {},
    onOpenOverview: () => {},
    onOpenRunsList: () => {},
    onOpenRunDetail: () => {},
    onOpenEngineSettings: () => {},
    onOpenBackgroundServices: () => {},
    onNewRun: () => {},
    onLaunchPreset: () => {},
    onSetNotificationMode: () => {},
    onFocusDetachedPanel: () => {},
    onDockAllDetachedPanels: () => {},
    onQuit: () => {},
  };
  const dockMenu = buildDockMenuItems(
    {
      workspaceName: "Starter",
      daemonHealth: {
        status: "ok",
        version: "0.1.0",
        pid: 1234,
        uptime_secs: 10,
        workspaces_count: 1,
        active_runs: 0,
        pending_approvals: 1,
        mcp_connected: 0,
        mcp_total: 0,
      },
      runningCount: 0,
      serviceStatuses: [],
      pendingApprovals: [
        {
          approval_id: "apr_1",
          trace_id: "trc_1",
          session_id: "sess_1",
          workspace_id: "starter",
          workflow_name: "after_sale_qa",
          step_id: "refund",
          tool_name: "crm.issue_refund",
          arguments: {},
          status: "pending",
          created_at: new Date().toISOString(),
          expires_at: new Date(Date.now() + 60_000).toISOString(),
        },
      ],
      pendingHumanInputs: [],
      pinnedPresets: [
        {
          id: "preset_1",
          title: "Daily QA",
          workflow: "after_sale_qa",
          input: {},
          pinned: true,
          createdAt: new Date().toISOString(),
        },
      ],
      sessions: [],
      workflows: [],
      detachedPanels: [
        { workspaceId: "starter", panelName: "companion", title: "Companion" },
      ],
    },
    noopCallbacks,
  );
  const labels = dockMenu.map((item) => ("label" in item ? (item.label ?? "") : ""));
  expect(labels.some((l) => l.includes("New Workflow Run") || l.includes("新建工作流运行"))).toBe(true);
  expect(labels.some((l) => l.includes("Quick Runs") || l.includes("快捷运行"))).toBe(true);
  expect(labels.some((l) => l.includes("Detached Panels") || l.includes("独立面板窗口"))).toBe(true);
  expect(labels.some((l) => l.includes("Quit Marklet") || l.includes("退出 Marklet"))).toBe(false);
  expect(
    labels.some((l) => l.includes("Mute System Notifications") || l.includes("静默系统通知")),
  ).toBe(false);

  // 3. Pre-mount DiffView.stats + path joining + shortcut formatting
  const diff = computeDiffStats(
    JSON.stringify({ a: 1, b: "old" }, null, 2),
    JSON.stringify({ a: 1, b: "new", c: true }, null, 2),
  );
  expect(diff.added).toBeGreaterThanOrEqual(1);
  expect(diff.deleted).toBeGreaterThanOrEqual(1);
  expect(diff.hunks).toBeGreaterThanOrEqual(1);
  const noDiff = computeDiffStats('{\n  "ok": true\n}', '{\n  "ok": true\n}');
  expect(noDiff).toEqual({ added: 0, deleted: 0, hunks: 0 });

  expect(joinLocalPath("/Users/demo/ws/", "/workflows/qa.md")).toBe(
    "/Users/demo/ws/workflows/qa.md",
  );
  expect(joinLocalPath("C:\\ws\\", "workflows/qa.md")).toBe("C:\\ws\\workflows\\qa.md");
  expect(actionShortcutLabel(APP_ACTIONS.commandPalette, "mod+k").length).toBeGreaterThan(0);

  // 4. Native workflow DnD tree helpers (canDropStepIntoContext, moveStepToContext, reorderStepFlat)
  const sampleDoc: EditableWorkflowDoc = {
    name: "dnd_unit",
    description: "DnD test workflow",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 8,
    schedule: null,
    token_budget: null,
    input_schema: null,
    is_single_prompt: false,
    prompts: { step_a: "Prompt A", step_c: "Prompt C" },
    steps: [
      { id: "step_a", type: "llm", title: "Step A" },
      {
        id: "step_b",
        type: "branch",
        title: "Branch B",
        on: "{{steps.step_a.output}}",
        cases: { yes: "step_c", default: "__end__" },
      },
      { id: "step_c", type: "llm", title: "Step C", terminal: true },
    ],
  };
  expect(
    canDropStepIntoContext(sampleDoc, "step_b", {
      kind: "branch_empty_arm",
      branchStepId: "step_b",
      caseKeys: ["yes"],
      targetId: "step_c",
      insertIndex: 2,
    }),
  ).toBe(false);
  expect(
    canDropStepIntoContext(sampleDoc, "step_a", {
      kind: "arm_sequence",
      armKind: "branch",
      ownerStepId: "step_b",
      caseKeys: ["yes"],
      insertIndex: 2,
      prevStepId: null,
      nextStepId: "step_c",
      joinTargetId: null,
    }),
  ).toBe(true);
  const movedIntoBranch = moveStepToContext(sampleDoc, "step_a", {
    kind: "arm_sequence",
    armKind: "branch",
    ownerStepId: "step_b",
    caseKeys: ["yes"],
    insertIndex: 2,
    prevStepId: null,
    nextStepId: "step_c",
    joinTargetId: null,
  });
  expect(movedIntoBranch).toBeTruthy();
  expect(movedIntoBranch!.nextDoc.prompts.step_a).toBe("Prompt A");
  expect(movedIntoBranch!.nextDoc.steps[0]?.cases?.yes).toBe("step_a");

  expect(reorderStepFlat(sampleDoc.steps, "step_a", 1)).toBeNull();
  const reordered = reorderStepFlat(sampleDoc.steps, "step_c", 0);
  expect(reordered?.map((s) => s.id)).toEqual(["step_c", "step_a", "step_b"]);
});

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

test("reduced transparency and high contrast tokens adapt glass, edges, cardEdge, focusRing, and reset cleanly", () => {
  try {
    resetPreferences();
    expect(getReduceTransparency()).toBe(false);
    expect(getHighContrast()).toBe(false);
    expect(edge.rest).toBe(0.11);
    expect(edge.hover).toBe(0.18);
    expect(scrollEdgeSep().borderBottomWidth).toBe(0.5);
    expect(scrollEdgeSep(false).borderBottomWidth).toBe(0.5);
    expect(scrollEdgeSep(false).borderBottomColor).toBe("transparent");

    const baseCardEdge = cardEdge();
    const baseFocus = focusRing();
    const baseChrome = chromeGlass("#112233");
    const baseMenu = menuGlass("#112233", 10);
    const baseGlass = glass("#112233", 12);
    expect(baseChrome.backdropFilter).toBe("blur(24px) saturate(180%)");
    expect(baseMenu.backdropFilter).toBe("blur(20px) saturate(180%)");
    expect(baseGlass.backdropFilter).toBe("blur(20px) saturate(180%)");

    // 1. Reduced transparency collapses chromeGlass, menuGlass, and glass to solid tint without touching contrast edges
    setReduceTransparency(true);
    expect(getReduceTransparency()).toBe(true);
    expect(chromeGlass("#112233")).toEqual({ backgroundColor: "#112233" });
    expect(menuGlass("#112233", 10).backgroundColor).toBe("#112233");
    expect(menuGlass("#112233", 10).backdropFilter).toBeUndefined();
    expect(menuGlass("#112233", 10).glassEffect).toBeUndefined();
    expect(glass("#112233", 12).backgroundColor).toBe("#112233");
    expect(glass("#112233", 12).backdropFilter).toBeUndefined();
    expect(edge.rest).toBe(0.11);

    // 2. High contrast also collapses glass to near-solid AND steps up edge, scrollEdgeSep, cardEdge, and focusRing
    setReduceTransparency(false);
    setHighContrast(true);
    expect(getHighContrast()).toBe(true);
    expect(chromeGlass("#112233")).toEqual({ backgroundColor: "#112233" });
    expect(menuGlass("#112233", 10).backgroundColor).toBe("#112233");
    expect(menuGlass("#112233", 10).backdropFilter).toBeUndefined();
    expect(glass("#112233", 12).backgroundColor).toBe("#112233");
    expect(edge.rest).toBe(0.28);
    expect(edge.hover).toBe(0.42);
    expect(scrollEdgeSep().borderBottomWidth).toBe(1);
    expect(scrollEdgeSep(false).borderBottomWidth).toBe(1);
    expect(scrollEdgeSep(false).borderBottomColor).toBe("transparent");
    expect(cardEdge()).not.toBe(baseCardEdge);
    expect(cardEdge()).toContain("24%");
    expect(focusRing().outlineColor).not.toBe(baseFocus.outlineColor);
    expect(["rgba(245,245,245,0.28)", "rgba(17,17,17,0.24)"]).toContain(
      focusRing().outlineColor as string,
    );

    // 3. File hydration & resetPreferences round-trip
    const payload = hydratePreferencesFromFile(
      { reduce_transparency: true, high_contrast: true },
      true,
    );
    expect(payload.reduce_transparency).toBe(true);
    expect(payload.high_contrast).toBe(true);
    expect(getReduceTransparency()).toBe(true);
    expect(getHighContrast()).toBe(true);

    resetPreferences();
    expect(getReduceTransparency()).toBe(false);
    expect(getHighContrast()).toBe(false);
    expect(edge.rest).toBe(0.11);
    expect(edge.hover).toBe(0.18);
    expect(cardEdge()).toBe(baseCardEdge);
    expect(focusRing().outlineColor).toBe(baseFocus.outlineColor);
  } finally {
    resetPreferences();
  }
});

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

test("springSpec critical damping formula, projectMomentum exponential decay, and rubberband progressive boundary compression", () => {
  // 1. springSpec(dampingRatio, responseSeconds): ω₀ = 2π/T, k = round(ω₀²), c = round(2·ζ·ω₀)
  expect(springSpec(1.0, 0.16)).toEqual({ stiffness: 1542, damping: 79 });
  expect(springSpec(1.0, 0.25)).toEqual(spring.control);
  expect(springSpec(1.0, 0.35)).toEqual(spring.surface);
  expect(springSpec(0.82, 0.32)).toEqual(spring.momentum);

  // Critically damped ζ = 1.0 obeys c / (2 * sqrt(k)) ≈ 1.0; responseSeconds floor prevents division by 0
  for (const response of [0.16, 0.25, 0.35, 0.5]) {
    const spec = springSpec(1.0, response);
    const effectiveZeta = spec.damping / (2 * Math.sqrt(spec.stiffness));
    expect(Math.abs(effectiveZeta - 1.0) < 0.02).toBe(true);
  }
  const clampedFast = springSpec(1.0, 0);
  expect(clampedFast).toEqual(springSpec(1.0, 0.05));
  expect(Number.isFinite(clampedFast.stiffness) && clampedFast.stiffness > 0).toBe(true);

  // 2. projectMomentum(velocity, decelerationRate)
  expect(projectMomentum(0)).toBe(0);
  expect(Math.abs(projectMomentum(1000) - 499) < 1e-6).toBe(true);
  expect(Math.abs(projectMomentum(-850) + projectMomentum(850)) < 1e-9).toBe(true);
  expect(projectMomentum(600, 0.999) > projectMomentum(600, 0.995)).toBe(true);

  // 3. rubberband(overshoot, dimension, constant = 0.55)
  expect(rubberband(0, 300)).toBe(0);
  expect(rubberband(120, 0)).toBe(0);
  expect(rubberband(120, -50)).toBe(0);
  expect(Math.abs(rubberband(-120, 300) + rubberband(120, 300)) < 1e-9).toBe(true);

  const r60 = rubberband(60, 300);
  const r120 = rubberband(120, 300);
  const r500 = rubberband(500, 300);
  const rHuge = rubberband(100_000, 300);
  expect(r60 > 0 && r60 < 60).toBe(true);
  expect(r120 > r60 && r120 < 120).toBe(true);
  // Diminishing marginal movement (progressive resistance) and asymptotic bound < dimension
  expect(r120 - r60 < r60).toBe(true);
  expect(r500 > r120 && r500 < 300).toBe(true);
  expect(rHuge > r500 && rHuge < 300).toBe(true);
});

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
  const baseDoc = parsedToEditableDoc(parsedPub);
  expect(baseDoc.published).toBe(true);
  expect(countWorkflowAdvancedConfig(baseDoc)).toBeGreaterThanOrEqual(2);
  const pubMd = serializeWorkflowMarkdown(baseDoc);
  expect(pubMd).toContain("published: true");

  const privateDoc = parsedToEditableDoc({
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
  });
  expect(privateDoc.published).toBeUndefined();
  expect(serializeWorkflowMarkdown(privateDoc)).not.toContain("published:");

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
    },
    {
      line: 2,
      column: 0,
      end_line: 2,
      end_column: 80,
      severity: "error" as const,
      code: "PUBLISHED_WORKFLOW_MISSING_ACTORS",
      message: "Published workflow `pub_contract_demo` must declare non-empty `allowed_actors`",
    },
    {
      line: 12,
      column: 0,
      end_line: 12,
      end_column: 80,
      severity: "warning" as const,
      code: "PUBLISHED_UNAPPROVED_HOST_SIDE_EFFECT",
      message: "Published workflow `pub_contract_demo` step `code` can reach unapproved side-effecting host tool `unattended_coder`",
    },
  ];
  const parsedWithCodeStep: import("./src/store/types").ParsedWorkflow = {
    ...parsedPub,
    steps: [{ id: "code", type: "tool", tool: "unattended_coder" }],
  };
  const wfFields = collectNodeFieldDiagnostics(pubDiags, "workflow", parsedWithCodeStep);
  const codeFields = collectStepFieldDiagnostics(pubDiags, "code", parsedWithCodeStep);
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

test("resolveWorkspaceName, isExternalActor, formatExternalActorLabel, and cross-workspace Tray Needs Attention formatting", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-20T10:00:00Z");
  const futureExp = new Date(nowMs + 10 * 60_000).toISOString();
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
    onShowWindow: noop,
    onOpenOverview: noop,
    onOpenRunsList: noop,
    onOpenRunDetail: noop,
    onOpenEngineSettings: noop,
    onOpenBackgroundServices: noop,
    onNewRun: noop,
    onLaunchPreset: noop,
    onQuit: noop,
  };
  const mkHealth = (workspacesCount: number) => ({
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 600,
    workspaces_count: workspacesCount,
    active_runs: 0,
    pending_approvals: 1,
    mcp_connected: 0,
    mcp_total: 0,
  });

  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    setLangPref("en");

    expect(isExternalActor(null, "studio")).toBe(false);
    expect(isExternalActor({ kind: "user", id: "local", groups: [] }, "studio")).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "schedule", display_name: "Schedule", groups: [] },
        "schedule",
      ),
    ).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "file_watch:docs", display_name: "Watcher", groups: [] },
        "file_watch",
      ),
    ).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "webhook:pd", display_name: "Webhook", groups: [] },
        "webhook",
      ),
    ).toBe(true);
    expect(
      formatExternalActorLabel(
        { kind: "system", id: "webhook:pd", display_name: "Webhook", groups: [] },
        "webhook",
      ),
    ).toBe("Webhook · pd");
    expect(
      isExternalActor(
        { kind: "user", id: "partner_agent", display_name: "Partner Agent", groups: [] },
        "a2a",
      ),
    ).toBe(true);
    expect(isExternalActor(null, "mcp")).toBe(true);

    expect(
      formatExternalActorLabel(
        { kind: "user", id: "partner_agent", display_name: "Partner Agent", groups: [] },
        "a2a",
      ),
    ).toBe("A2A · Partner Agent");
    expect(
      formatExternalActorLabel(
        { kind: "user", id: "claude_mcp", groups: [] },
        "mcp",
      ),
    ).toBe("MCP · claude_mcp");

    expect(
      resolveWorkspaceName("ws_ops", undefined, [
        { id: "starter", name: "Starter" },
        { id: "ws_ops", name: "Ops Support" },
      ]),
    ).toBe("Ops Support");

    const multiWsApr = {
      approval_id: "apr_multi",
      trace_id: "trc_apr_multi",
      session_id: "sess_multi",
      workspace_id: "ws_ops",
      workspace_name: "Ops Support",
      workflow_name: "wf_refund",
      workflow_title: "Billing Refund",
      step_id: "refund_gate",
      tool_name: "billing.refund",
      arguments: {},
      status: "pending" as const,
      created_at: new Date(nowMs - 5_000).toISOString(),
      expires_at: futureExp,
    };
    const multiWsInp = {
      request_id: "inp_multi",
      trace_id: "trc_inp_multi",
      session_id: "sess_inp_multi",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "wf_order",
      workflow_title: "Order Check",
      step_id: "confirm_step",
      form_schema: {},
      created_at: new Date(nowMs - 4_000).toISOString(),
      expires_at: futureExp,
    };

    const enDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [
          { id: "starter", name: "Starter" },
          { id: "ws_ops", name: "Ops Support" },
        ],
        daemonHealth: mkHealth(2),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const enRows = labelItems(enDesc.menu);
    expect(
      enRows.some((m) => m.label === "Approve: billing.refund (Billing Refund · Ops Support)"),
    ).toBe(true);
    expect(
      enRows.some((m) => m.label === "Input needed: Order Check · confirm_step (Starter)"),
    ).toBe(true);

    // Non-active workspace item must also include workspace attribution even if `workspaces` is omitted
    const nonActiveDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        daemonHealth: mkHealth(1),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(nonActiveDesc.menu).some(
        (m) => m.label === "Approve: billing.refund (Billing Refund · Ops Support)",
      ),
    ).toBe(true);

    // Single-workspace active item keeps concise format without redundant workspace suffix
    const singleWsDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [{ id: "starter", name: "Starter" }],
        daemonHealth: mkHealth(1),
        runningCount: 0,
        pendingApprovals: [],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(singleWsDesc.menu).some(
        (m) => m.label === "Input needed: Order Check · confirm_step",
      ),
    ).toBe(true);

    setLangPref("zh");
    const zhDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [
          { id: "starter", name: "Starter" },
          { id: "ws_ops", name: "Ops Support" },
        ],
        daemonHealth: mkHealth(2),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const zhRows = labelItems(zhDesc.menu);
    expect(
      zhRows.some((m) => m.label === "待审批：billing.refund（Billing Refund · Ops Support）"),
    ).toBe(true);
    expect(
      zhRows.some((m) => m.label === "待填写：Order Check · confirm_step（Starter）"),
    ).toBe(true);
  } finally {
    setLangPref(prevLang);
  }
});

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

test("ADR-0021 unit: evolution argument parsers, diff language/stats, localized badges, and dialog intents", () => {
  expect(inferDiffLanguage("workflows/after_sale_qa.md")).toBe("markdown");
  expect(inferDiffLanguage("tools/check.ts")).toBe("typescript");
  expect(inferDiffLanguage("scripts/run.sh")).toBe("text");
  expect(inferDiffLanguage("queries/gap.sql")).toBe("sql");

  const stats = parseUnifiedDiffStats(
    [
      "--- a/workflows/after_sale_qa.md",
      "+++ b/workflows/after_sale_qa.md",
      "@@ -1,3 +1,4 @@",
      " # after_sale_qa",
      "-Old policy text",
      "+New policy text",
      "+Always cite KB",
    ].join("\n"),
  );
  expect(stats).toEqual({ added: 2, deleted: 1, hunks: 1 });

  expect(extractEscalationReviewArgs(null)).toEqual({ items: [] });
  const parsedEsc = extractEscalationReviewArgs({
    candidate_id: "cand_esc_1",
    target_workflow: "after_sale_qa",
    fingerprint: "fp_123",
    escalations: [
      {
        kind: "new_host_or_bash_tool",
        target: "notify_webhook",
        detail: "Uses host shell execution",
      },
      {
        kind: "new_secret_env_binding",
        target: "WEBHOOK_TOKEN",
        detail: "Binds secret environment variable",
      },
    ],
  });
  expect(parsedEsc.candidateId).toBe("cand_esc_1");
  expect(parsedEsc.targetWorkflow).toBe("after_sale_qa");
  expect(parsedEsc.fingerprint).toBe("fp_123");
  expect(parsedEsc.items.length).toBe(2);
  expect(parsedEsc.items[0]?.kind).toBe("new_host_or_bash_tool");

  const parsedEscNested = extractEscalationReviewArgs({
    escalation: {
      items: [{ kind: "sandbox_allowed_hosts_widened", target: "api.example.com", detail: "Added host" }],
    },
  });
  expect(parsedEscNested.items.length).toBe(1);
  expect(parsedEscNested.items[0]?.target).toBe("api.example.com");

  expect(extractPromoteReviewArgs("invalid")).toEqual({
    diffs: [],
    verification: null,
    unexecutedSideEffectScripts: [],
  });
  const parsedPromote = extractPromoteReviewArgs({
    candidate_id: "cand_promo_1",
    target_workflow: "after_sale_qa",
    summary: "Add citation check",
    unexecuted_side_effect_scripts: ["scripts/notify.sh"],
    verification: {
      passed: true,
      verified_at: "2026-12-21T10:00:00Z",
      content_fingerprint: "fp_p1",
      affected_workflows: ["after_sale_qa"],
      l1_passed: true,
      l1_errors: [],
      l1_warnings: [],
      l2_passed: true,
      l2_tests_summary: { passed: 1, failed: 0, total: 1 },
      l2_eval_regressions: [],
      l3_passed: true,
      l3_intercepted_side_effects: ["http_post(https://example.test/hook)"],
      unexecuted_side_effect_scripts: ["scripts/notify.sh", "scripts/audit.ts"],
      escalation: { items: [], fingerprint: "fp_0" },
      escalation_approved: true,
      missing_trial_input_fields: [],
    },
    diffs: [
      {
        path: "workflows/after_sale_qa.md",
        kind: "modified",
        unified_diff: "@@ -1 +1 @@\n-old\n+new",
        is_side_effect_script: false,
      },
      {
        path: "scripts/notify.sh",
        kind: "added",
        before: null,
        after: "echo hi",
        unified_diff: "",
        is_side_effect_script: true,
      },
    ],
  });
  expect(parsedPromote.candidateId).toBe("cand_promo_1");
  expect(parsedPromote.diffs.length).toBe(2);
  expect(parsedPromote.diffs[1]?.is_side_effect_script).toBe(true);
  expect(parsedPromote.unexecutedSideEffectScripts).toEqual([
    "scripts/notify.sh",
    "scripts/audit.ts",
  ]);

  const prevLang = getLangPref();
  try {
    setLangPref("en");
    expect(localizeRevisionKind("baseline")).toBe("Baseline");
    expect(localizeRevisionKind("promoted")).toBe("Promoted");
    expect(localizeRevisionKind("reverted")).toBe("Reverted");
    expect(localizeCandidateStatus("verified")).toBe("Verified");
    expect(localizeFileChangeKind("deleted")).toBe("Deleted");
    expect(localizeEscalationKind("new_host_or_bash_tool")).toBe("New host or bash tool");
    expect(localizeRevertMode("undo_revision")).toBe("Undo revision");

    setLangPref("zh");
    expect(localizeRevisionKind("baseline")).toBe("基线");
    expect(localizeRevisionKind("manual")).toBe("手动快照");
    expect(localizeCandidateStatus("verified")).toBe("已验证");
    expect(localizeFileChangeKind("added")).toBe("新增");
    expect(localizeEscalationKind("new_secret_env_binding")).toBe("新增密钥环境变量绑定");
    expect(localizeRevertMode("restore_snapshot")).toBe("恢复至此快照");
  } finally {
    setLangPref(prevLang);
  }

  try {
    openEvolveDialog({
      workflowName: "after_sale_qa",
      seedRunId: "trc_seed_1",
      feedbackId: "fb_1",
      gapQuery: "refund sla",
      requirement: "Fix SLA citation",
    });
    expect(isEvolveDialogOpen()).toBe(true);
    expect(storeSignals.evolveLaunchIntent()?.workflowName).toBe("after_sale_qa");
    expect(storeSignals.evolveLaunchIntent()?.seedRunId).toBe("trc_seed_1");
    closeEvolveDialog();
    expect(isEvolveDialogOpen()).toBe(false);

    openRevisionsDialog({ workflowName: "after_sale_qa" });
    expect(isRevisionsDialogOpen()).toBe(true);
    expect(storeSignals.revisionsLaunchIntent()?.workflowName).toBe("after_sale_qa");
    closeRevisionsDialog();
    expect(isRevisionsDialogOpen()).toBe(false);
    expect(getSelectedRevisionDetail()).toBeNull();
    expect(getStagedRevertCandidate()).toBeNull();
  } finally {
    closeEvolveDialog();
    closeRevisionsDialog();
  }
});

test(
  "ADR-0021 UI: EvalAndFeedbackHarness triggers Evolve dialog from failed Eval, negative Feedback, and Knowledge Gap",
  async () => {
    const app = await open("./src/components/EvalAndFeedbackHarness.tsx", {
      platform: "macos",
      width: 1200,
      height: 840,
    });
    try {
      // 1. Failed eval case offers Evolve Fix trigger prefilling workflow & failure details
      await app.waitFor("id:wf-eval-evolve-btn", { timeout: 10_000 });
      await app.press("id:wf-eval-evolve-btn");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      expect(app.shows("id:evolve-target-workflow-badge")).toBe(true);
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      // 2. Submitting negative feedback exposes per-entry Evolve button with feedback_id seed pill
      await app.waitFor("id:run-feedback-down-btn", { timeout: 10_000 });
      await app.press("id:run-feedback-down-btn");
      await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
      await app.type("id:run-feedback-correction-input", "Needs refund cutoff dates");
      await app.press("id:run-feedback-submit-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("Needs refund cutoff dates")),
        { timeout: 10_000 },
      );
      await app.waitFor("id:run-feedback-evolve-fb-1", { timeout: 10_000 });
      await app.press("id:run-feedback-evolve-fb-1");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      await app.waitFor("id:evolve-seed-feedback-pill", { timeout: 10_000 });
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

      // 3. Overview Knowledge Gap card triggers Evolve dialog with gap_query seed pill
      await app.waitFor("id:overview-gap-evolve-0", { timeout: 10_000 });
      await app.press("id:overview-gap-evolve-0");
      await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
      await app.waitFor("id:evolve-seed-gap-pill", { timeout: 10_000 });
      await app.press("id:evolve-cancel-btn");
      await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });
    } finally {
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












