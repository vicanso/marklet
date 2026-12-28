import { expect, test } from "nsh/test";
import type { RunDetail, WorkflowDetail } from "../../store/types";
import { InMemoryDaemonAdapter, openWithDaemon } from "../../store/testing/inMemoryDaemonAdapter";

test("Sessions RunExecutionView renders interactive [S1]/[S2] Citation Popovers and invalid [S99] step citation state", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_citations:";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "sessions",
  };
  daemon.preferencesExists = true;

  const wf: WorkflowDetail = {
    name: "citation_qa",
    title: "Citation QA",
    file_name: "citation_qa.md",
    raw_markdown:
      "---\nname: citation_qa\nmodel: mock-smart\nsteps:\n  - id: lookup\n    type: tool\n    tool: kb.search\n  - id: reply\n    type: llm\n    terminal: true\n---\nAnswer with citations\n",
    inputs: [
      {
        name: "question",
        title: "Question",
        field_type: "string",
        required: true,
        enum_values: [],
      },
    ],
    diagnostics: [],
    parsed: {
      name: "citation_qa",
      title: "Citation QA",
      description: "Citation test workflow",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [
        { id: "lookup", type: "tool", tool: "kb.search" },
        { id: "reply", type: "llm", terminal: true },
      ],
      raw_markdown: "",
      frontmatter_end_line: 8,
    },
  };
  daemon.seedWorkflow("starter", wf);

  const runDetail: RunDetail = {
    run: {
      trace_id: "trc_cit_1",
      session_id: "sess_cit_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "citation_qa",
      source: "studio",
      origin: { kind: "manual" },
      status: "failed",
      error: "Assertion failed on invalid citation [S99]",
      input_json: { question: "退款几天到账？" },
      final_output:
        "退款将在 1-3 个工作日原路到账 [S1]，当前订单记录如下 [S2]，另有未命中引用 [S99]。",
      total_tokens: { prompt_tokens: 120, completion_tokens: 60, total_tokens: 180 },
      latency_ms: 420,
      started_at: "2026-12-01T08:05:00Z",
      finished_at: "2026-12-01T08:05:01Z",
    },
    steps: [
      {
        id: 1,
        trace_id: "trc_cit_1",
        step_id: "lookup",
        step_index: 0,
        step_type: "tool",
        status: "completed",
        input_summary: "",
        output_text: "",
        tool_calls: [
          {
            call_id: "tc_1",
            tool_name: "kb.search",
            arguments: { query: "退款到账" },
            output_summary: "Matched 1 chunk",
            status: "ok",
            latency_ms: 35,
            require_approval: false,
            sources: [
              {
                id: "S1",
                kind: "knowledge",
                connection: "help_kb",
                title: "Refund Policy",
                path: "knowledge/refund_policy.md",
                snippet: "退款将在 1-3 个工作日原路到账。",
                score: 0.94,
                updated_at: "2026-12-01T08:00:00Z",
                retrieved_at: "2026-12-01T08:05:00Z",
              },
            ],
          },
          {
            call_id: "tc_2",
            tool_name: "db.query",
            arguments: { sql: "SELECT order_id, status FROM orders LIMIT 5" },
            output_summary: "[1 row]",
            status: "ok",
            latency_ms: 18,
            require_approval: false,
            sources: [
              {
                id: "S2",
                kind: "sql",
                connection: "orders_db",
                statement: "SELECT order_id, status FROM orders LIMIT 5",
                row_count: 1,
                retrieved_at: "2026-12-01T08:05:00Z",
              },
            ],
          },
        ],
        token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        latency_ms: 53,
        started_at: "2026-12-01T08:05:00Z",
        finished_at: "2026-12-01T08:05:00Z",
      },
      {
        id: 2,
        trace_id: "trc_cit_1",
        step_id: "reply",
        step_index: 1,
        step_type: "llm",
        status: "failed",
        error: "Unknown citation [S99]",
        input_summary: "",
        output_text: "结果含无效引用 [S99]",
        tool_calls: [],
        token_usage: { prompt_tokens: 120, completion_tokens: 60, total_tokens: 180 },
        latency_ms: 367,
        started_at: "2026-12-01T08:05:00Z",
        finished_at: "2026-12-01T08:05:01Z",
      },
    ],
    approvals: [],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  };
  daemon.seedRunDetail(runDetail);

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-sessions", { timeout: 10_000 });
    await app.press("id:nav-sessions");
    await app.waitFor("id:run-list-row-trc_cit_1", { timeout: 10_000 });
    await app.press("id:run-list-row-trc_cit_1");

    // 1. Valid Knowledge [S1] citation chip + Popover preview + Escape dismissal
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

    // 2. Valid SQL [S2] citation chip + Popover preview + Close button
    await app.press("id:run-citation-S2");
    await app.waitFor("id:run-citation-popover-content-S2", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("SELECT order_id, status FROM orders LIMIT 5"))).toBe(
      true,
    );
    await app.press("id:run-citation-close-S2");
    await app.waitFor("id:run-citation-popover-content-S2", { state: "gone", timeout: 10_000 });

    // 3. Invalid [S99] citation on auto-expanded failed step renders red / Unresolved Popover
    await app.waitFor("id:step-1-reply-cit-S99", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("[S99]") && (t.includes("Invalid") || t.includes("无效"))),
    ).toBe(true);
    await app.press("id:step-1-reply-cit-S99");
    await app.waitFor("id:step-1-reply-cit-popover-content-S99", { timeout: 10_000 });
    expect(
      app.texts().some((t) => t.includes("Unresolved") || t.includes("未解析")),
    ).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:step-1-reply-cit-popover-content-S99", {
      state: "gone",
      timeout: 10_000,
    });
  } finally {
    app.dispose();
  }
});
