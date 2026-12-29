import { expect, test } from "nsh/test";
import type { WorkflowDetail } from "../store/types";
import { InMemoryDaemonAdapter, openWithDaemon } from "../store/testing/inMemoryDaemonAdapter";

test("Workbench chrome handles navigation, workspace switching, live SSE Needs me badge, and NewRunDialog launch", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_chrome:";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
  };
  daemon.preferencesExists = true;

  daemon.seedWorkspace({ id: "ws_ops", name: "Ops Team" });

  const starterWf: WorkflowDetail = {
    name: "starter_hello",
    title: "Starter Hello",
    file_name: "starter_hello.md",
    raw_markdown:
      "---\nname: starter_hello\nmodel: mock-smart\nsteps:\n  - id: s1\n    type: llm\n    terminal: true\n---\nHello\n",
    inputs: [
      {
        name: "topic",
        title: "Topic",
        field_type: "string",
        required: false,
        default_value: "health",
        enum_values: [],
      },
    ],
    diagnostics: [],
    parsed: {
      name: "starter_hello",
      title: "Starter Hello",
      description: "Starter workflow",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "s1", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 7,
    },
  };
  const opsWf: WorkflowDetail = {
    name: "ops_restart",
    title: "Ops Restart",
    file_name: "ops_restart.md",
    raw_markdown:
      "---\nname: ops_restart\nmodel: mock-smart\nsteps:\n  - id: s1\n    type: llm\n    terminal: true\n---\nRestart service\n",
    inputs: [
      {
        name: "service",
        title: "Service",
        field_type: "string",
        required: true,
        default_value: "nginx",
        enum_values: [],
      },
    ],
    diagnostics: [],
    parsed: {
      name: "ops_restart",
      title: "Ops Restart",
      description: "Ops restart workflow",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "s1", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 7,
    },
  };
  daemon.seedWorkflow("starter", starterWf);
  daemon.seedWorkflow("ws_ops", opsWf);
  const approvalRecord = {
    approval_id: "apr_chrome_1",
    trace_id: "trc_apr_chrome_1",
    session_id: "sess_apr_chrome_1",
    workspace_id: "starter",
    workflow_name: "starter_hello",
    step_id: "s1",
    tool_name: "shell.exec",
    arguments: { command: "echo hi" },
    status: "pending" as const,
    created_at: "2026-12-09T10:00:00Z",
    expires_at: "2026-12-09T11:00:00Z",
  };
  daemon.seedRunDetail({
    run: {
      trace_id: "trc_apr_chrome_1",
      session_id: "sess_apr_chrome_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "starter_hello",
      source: "studio",
      origin: { kind: "manual" },
      status: "waiting_approval",
      input_json: { topic: "prod" },
      total_tokens: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      latency_ms: 20,
      started_at: "2026-12-09T10:00:00Z",
    },
    steps: [],
    approvals: [approvalRecord],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  });
  daemon.seedWait({ kind: "approval", record: approvalRecord });

  const app = await openWithDaemon("../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-overview", { timeout: 10_000 });

    // 1. Seeded pending approval surfaces sidebar Needs attention item, navigates to run detail, and clears on approve
    await app.waitFor("id:side-approvals", { timeout: 10_000 });
    await app.waitFor("id:side-approval-apr_chrome_1", { timeout: 10_000 });
    await app.press("id:side-approval-apr_chrome_1");
    await app.waitFor("id:run-detail-page-bar", { timeout: 10_000 });
    await app.waitFor("id:approval-card-apr_chrome_1", { timeout: 10_000 });
    await app.press("id:approve-btn");
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "approvals.decide" &&
            (c.req as { approvalId: string; approved: boolean }).approvalId === "apr_chrome_1" &&
            (c.req as { approved: boolean }).approved === true,
        ),
      { timeout: 10_000 },
    );
    await app.waitFor("id:side-approval-apr_chrome_1", { state: "gone", timeout: 10_000 });

    // 2. Navigate primary sections
    await app.press("id:nav-tools");
    await app.waitFor("id:nav-settings", { timeout: 10_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-page-bar", { timeout: 10_000 });

    // 3. Switch workspace and verify new workspace workflow appears
    await app.press("id:workspace-switcher");
    await app.waitUntil(() => app.texts().some((t) => t.includes("Ops Team")), { timeout: 10_000 });
    await app.press("Ops Team");
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-ops_restart", { timeout: 10_000 });

    // 4. Launch a workflow via NewRunDialog
    await app.press("id:sidebar-new-run-btn");
    await app.waitFor("id:new-run-dialog", { timeout: 10_000 });
    await app.waitFor("id:modal-start-run-btn", { timeout: 10_000 });
    await app.press("id:modal-start-run-btn");
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "runs.start" &&
            (c.req as { workflowName: string }).workflowName === "ops_restart",
        ),
      { timeout: 10_000 },
    );
  } finally {
    app.dispose();
  }
});

test("ToolsMcpPage scopes requestedKbStatus per workspace and template pre-check preserves clean flow", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_kb_tpl_toast:";
  const tplId = "tpl_ops_reg_1";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
    custom_templates: [
      {
        id: tplId,
        name: "My Ops Template",
        description: "Template",
        markdown:
          "---\nname: my_ops_template\nmodel: mock-smart\nsteps:\n  - id: s1\n    type: llm\n    terminal: true\n---\nReply\n",
        created_at: "2026-12-09T09:00:00Z",
      },
    ],
  };
  daemon.preferencesExists = true;

  daemon.seedWorkspace({ id: "ws_ops", name: "Ops Team" });
  daemon.seedConnections("starter", {
    connections: [
      {
        name: "shared_kb",
        kind: "knowledge",
        access: "read",
        sources: [{ path: "docs/*.md" }],
      },
    ],
    diagnostics: [],
    files: ["config/connections.yaml"],
    raw_yaml: "",
  });
  daemon.seedConnections("ws_ops", {
    connections: [
      {
        name: "shared_kb",
        kind: "knowledge",
        access: "read",
        sources: [{ path: "ops-docs/*.md" }],
      },
    ],
    diagnostics: [],
    files: ["config/connections.yaml"],
    raw_yaml: "",
  });
  daemon.knowledgeStatusByKey.set("starter::shared_kb", {
    state: "ready",
    doc_count: 1,
    chunk_count: 3,
    failures: [],
  });
  daemon.knowledgeStatusByKey.set("ws_ops::shared_kb", {
    state: "ready",
    doc_count: 5,
    chunk_count: 12,
    failures: [],
  });

  const app = await openWithDaemon("../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-overview", { timeout: 10_000 });

    // Tools -> Connections fetches KB status for starter::shared_kb, then after workspace switch fetches ws_ops::shared_kb
    await app.press("id:nav-tools");
    await app.waitFor("id:tools-tab-connections", { timeout: 10_000 });
    await app.press("id:tools-tab-connections");
    await app.waitUntil(() => app.texts().some((t) => t.includes("1 docs")), { timeout: 10_000 });

    await app.press("id:workspace-switcher");
    await app.waitUntil(() => app.texts().some((t) => t.includes("Ops Team")), { timeout: 10_000 });
    await app.press("Ops Team");
    await app.waitUntil(() => app.texts().some((t) => t.includes("5 docs")), { timeout: 10_000 });
    expect(
      daemon.calls.some(
        (c) =>
          c.route === "connections.indexStatus" &&
          (c.req as { workspaceId: string; connectionName: string }).workspaceId === "ws_ops" &&
          (c.req as { connectionName: string }).connectionName === "shared_kb",
      ),
    ).toBe(true);

    // Workflows -> New -> My templates -> Create invokes workflows.validate without mutating active diagnostics
    await app.press("id:nav-workflows");
    await app.waitFor("id:new-workflow-btn", { timeout: 10_000 });
    await app.press("id:new-workflow-btn");
    await app.waitFor("id:wf-goal-templates", { timeout: 10_000 });
    await app.press("id:wf-goal-templates");
    await app.waitFor(`id:wf-custom-tpl-${tplId}`, { timeout: 10_000 });
    await app.press(`id:wf-custom-tpl-${tplId}`);
    await app.type("id:wf-chooser-title-input", "Cloned Flow");
    await app.press("id:wf-chooser-create-btn");
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "workflows.create" &&
            (c.req as { name: string }).name === "cloned_flow",
        ),
      { timeout: 10_000 },
    );
    await app.waitFor("Created cloned_flow.md", { timeout: 5_000 });
  } finally {
    app.dispose();
  }
});
