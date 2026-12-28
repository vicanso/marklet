import { expect, test } from "nsh/test";
import type { EvalRunSummary, RunDetail, WorkflowDetail } from "../../store/types";
import { InMemoryDaemonAdapter, openWithDaemon } from "../../store/testing/inMemoryDaemonAdapter";

test("Evals panel breakdown, Run Feedback submission, Overview Knowledge Gaps, and WorkflowEvolveDialog triggers work end-to-end against InMemoryDaemonAdapter", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_evals_feedback:";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
  };
  daemon.preferencesExists = true;

  const wf: WorkflowDetail = {
    name: "after_sale_qa",
    title: "After Sale QA",
    file_name: "after_sale_qa.md",
    raw_markdown:
      "---\nname: after_sale_qa\nmodel: mock-smart\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\nHandle after-sale policy\n",
    inputs: [
      {
        name: "order_id",
        title: "Order ID",
        field_type: "string",
        required: true,
        enum_values: [],
      },
    ],
    diagnostics: [],
    parsed: {
      name: "after_sale_qa",
      title: "After Sale QA",
      description: "Handle after-sale policy",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "answer", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 7,
    },
  };
  daemon.seedWorkflow("starter", wf);

  const prevEvalRun: EvalRunSummary = {
    id: "eval_prev_1",
    workspace_id: "starter",
    workflow: "after_sale_qa",
    passed: 1,
    failed: 1,
    total_cases: 2,
    total_tokens: 200,
    duration_ms: 800,
    created_at: "2026-12-08T09:00:00Z",
    cases: [
      {
        case_id: "refund_eta_policy",
        passed: true,
        diff_status: "unchanged_pass",
        failures: [],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 100,
        duration_ms: 400,
      },
      {
        case_id: "damaged_item_policy",
        passed: false,
        diff_status: "unchanged_fail",
        failures: ["Missing apology"],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 100,
        duration_ms: 400,
      },
    ],
  };

  const latestEvalRun: EvalRunSummary = {
    id: "eval_latest_2",
    workspace_id: "starter",
    workflow: "after_sale_qa",
    passed: 1,
    failed: 1,
    total_cases: 2,
    total_tokens: 220,
    duration_ms: 750,
    created_at: "2026-12-09T09:00:00Z",
    cases: [
      {
        case_id: "refund_eta_policy",
        passed: false,
        trace_id: "trc_eval_case_1",
        diff_status: "regression",
        failures: ["Missing explicit 1-3 business days timeline."],
        assertions: [
          {
            kind: "citations_include",
            passed: true,
            detail: "Matched docs:refund_policy.md",
          },
          {
            kind: "sql_result",
            passed: true,
            detail: "Matched row ORD-2026001",
          },
        ],
        intercepted_calls: [
          {
            tool: "crm.issue_refund",
            arguments: { order_id: "ORD-2026001" },
          },
        ],
        judge: {
          score: 0.42,
          pass_score: 0.7,
          passed: false,
          reason: "Missing explicit 1-3 business days timeline.",
        },
        total_tokens: 120,
        duration_ms: 410,
      },
      {
        case_id: "damaged_item_policy",
        passed: true,
        diff_status: "fixed",
        failures: [],
        assertions: [],
        intercepted_calls: [],
        total_tokens: 100,
        duration_ms: 340,
      },
    ],
  };

  daemon.seedEvalSuite("starter", {
    workflow: "after_sale_qa",
    file_name: "after_sale_qa.eval.yaml",
    concurrency: 1,
    cases: [
      {
        id: "refund_eta_policy",
        input: { order_id: "ORD-2026001" },
        expect: { status: "completed" },
      },
      {
        id: "damaged_item_policy",
        input: { order_id: "ORD-2026002" },
        expect: { status: "completed" },
      },
    ],
    latest_run: latestEvalRun,
  });
  daemon.seedEvalRuns("starter", "after_sale_qa", [latestEvalRun, prevEvalRun]);

  const terminalRun: RunDetail = {
    run: {
      trace_id: "trc_fb_1",
      session_id: "sess_fb_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "after_sale_qa",
      source: "studio",
      origin: { kind: "manual" },
      status: "completed",
      input_json: { order_id: "ORD-2026001" },
      final_output: "您的退款申请已受理。",
      total_tokens: { prompt_tokens: 80, completion_tokens: 40, total_tokens: 120 },
      latency_ms: 300,
      started_at: "2026-12-09T08:00:00Z",
      finished_at: "2026-12-09T08:00:01Z",
    },
    steps: [],
    approvals: [],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  };
  daemon.seedRunDetail(terminalRun);

  daemon.seedKnowledgeGaps("starter", {
    days: 30,
    total_unresolved_down: 1,
    gaps: [
      {
        group_key: "gap:tax-refund",
        sample_question: "海外订单怎么退税？",
        count: 3,
        signals: { empty: 1, citation: 1, down: 1 },
        latest_correction: "跨境订单请联系税务专员开具离境退税单。",
        latest_runs: [
          {
            trace_id: "trc_fb_1",
            workflow_name: "after_sale_qa",
            started_at: "2026-12-09T08:00:00Z",
            actor: { kind: "user", id: "user:alice" },
          },
        ],
        feedback_ids: ["fb_gap_1"],
      },
    ],
  });

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    // 1. Overview Knowledge Gaps section renders counts/signals/correction and triggers Evolve dialog with gap_query pill
    await app.waitFor("id:overview-knowledge-gaps-section", { timeout: 10_000 });
    await app.waitFor("id:overview-gap-card-0", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("海外订单怎么退税？"))).toBe(true);
    expect(app.texts().some((t) => t.includes("跨境订单请联系税务专员开具离境退税单。"))).toBe(
      true,
    );
    expect(app.shows("id:overview-gap-add-eval-0")).toBe(true);
    expect(app.shows("id:overview-gap-write-kb-0")).toBe(true);
    expect(app.shows("id:overview-gap-dismiss-0")).toBe(true);

    await app.press("id:overview-gap-evolve-0");
    await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
    await app.waitFor("id:evolve-seed-gap-pill", { timeout: 10_000 });
    await app.press("id:evolve-cancel-btn");
    await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

    // 2. Sessions -> Run Detail -> Submit negative Run Feedback -> Evolve button opens dialog with feedback pill
    await app.press("id:nav-sessions");
    await app.waitFor("id:run-list-row-trc_fb_1", { timeout: 10_000 });
    await app.press("id:run-list-row-trc_fb_1");

    await app.waitFor("id:run-feedback-down-btn", { timeout: 10_000 });
    await app.press("id:run-feedback-down-btn");
    await app.waitFor("id:run-feedback-correction-input", { timeout: 10_000 });
    await app.type("id:run-feedback-correction-input", "Include refund_policy.md [S1] citation");
    await app.press("id:run-feedback-submit-btn");
    await app.waitFor("id:run-feedback-list", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("Include refund_policy.md [S1] citation"))).toBe(
      true,
    );

    const submittedFbId = daemon.feedbackByRunId.get("trc_fb_1")?.[0]?.id;
    expect(submittedFbId).toBeTruthy();
    await app.waitFor(`id:run-feedback-evolve-${submittedFbId}`, { timeout: 10_000 });
    await app.press(`id:run-feedback-evolve-${submittedFbId}`);
    await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
    await app.waitFor("id:evolve-seed-feedback-pill", { timeout: 10_000 });
    await app.press("id:evolve-cancel-btn");
    await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });

    // 3. Workflows -> after_sale_qa -> Evals tab renders 50%, Regression/Fixed badges, Judge/Intercepted breakdown & Evolve trigger
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-after_sale_qa", { timeout: 10_000 });
    await app.press("id:workflow-item-after_sale_qa");
    await app.waitFor("id:wf-top-tab-evals", { timeout: 10_000 });
    await app.press("id:wf-top-tab-evals");

    await app.waitFor("id:wf-evals-panel", { timeout: 10_000 });
    await app.waitFor("id:wf-eval-pass-rate", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("50%"))).toBe(true);
    expect(app.texts().some((t) => t === "Regression" || t === "回归")).toBe(true);
    expect(app.texts().some((t) => t === "Fixed" || t === "已修复")).toBe(true);

    await app.press("id:wf-eval-case-trigger-refund_eta_policy");
    await app.waitFor("id:wf-eval-judge-refund_eta_policy", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("0.42 / 0.70"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Missing explicit 1-3 business days timeline."))).toBe(
      true,
    );
    await app.waitFor("id:wf-eval-intercepted-refund_eta_policy", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("crm.issue_refund"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Matched docs:refund_policy.md"))).toBe(true);
    expect(app.texts().some((t) => t.includes("ORD-2026001"))).toBe(true);

    await app.waitFor("id:wf-eval-evolve-btn", { timeout: 10_000 });
    await app.press("id:wf-eval-evolve-btn");
    await app.waitFor("id:workflow-evolve-dialog", { timeout: 10_000 });
    expect(app.shows("id:evolve-target-workflow-badge")).toBe(true);
    await app.press("id:evolve-cancel-btn");
    await app.waitFor("id:workflow-evolve-dialog", { state: "gone", timeout: 10_000 });
  } finally {
    app.dispose();
  }
});
