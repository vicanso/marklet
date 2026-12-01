import { expect, open, test } from "nsh/test";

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
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("query_order_db")) &&
        app.texts().some((t) => t.includes("crm")),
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
  "creates and edits a bash tool via the Tools & MCP visual dialog",
  async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1320,
      height: 840,
    });

    await app.waitFor("id:nav-tools", { timeout: 15_000 });
    await app.press("id:nav-tools");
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

    await app.waitFor("id:wf-step-inspector", { timeout: 10_000 });
    await app.waitFor("id:wf-add-step-llm", { timeout: 10_000 });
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

    expect(app.shows("id:side-running")).toBe(true);
    await app.press("id:pref-sidebar-running");
    await app.waitUntil(() => !app.shows("id:side-running"), { timeout: 5_000 });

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
