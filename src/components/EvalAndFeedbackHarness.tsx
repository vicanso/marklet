import { mount, Scroll, signal, View } from "nsh";
import { OverviewKnowledgeGapsSection } from "../pages/overview/OverviewKnowledgeGapsSection";
import { WorkflowEvalsPanel } from "../pages/workflows/WorkflowEvalsPanel";
import type {
  EvalRunSummary,
  EvalSuiteSummary,
  FeedbackRating,
  FeedbackRecord,
  KnowledgeGapsResponse,
  RunDetail,
} from "../store/types";
import { colors } from "../ui";
import { RunExecutionView } from "./RunExecutionView";
import { WorkflowEvolveDialog } from "./WorkflowEvolveDialog";

const SAMPLE_SUITE: EvalSuiteSummary = {
  workflow: "refund_qa",
  file_name: "refund_qa.eval.yaml",
  description: "Harness benchmark",
  judge_model: "mock-smart",
  model: "mock-smart",
  concurrency: 2,
  max_tokens: 100000,
  cases: [
    {
      id: "refund_eta_policy",
      input: { question: "退款几天到账？" },
      actor: { id: "user:alice", kind: "user", display_name: "Alice" },
      expect: {
        status: "completed",
        citations_include: [{ connection: "docs", path: "refund_policy.md" }],
        sql_result: { connection: "orders", contains_row: { order_id: "ORD-2026001" } },
        side_effect_args: { tool: "crm.issue_refund", contains: { order_id: "ORD-2026001" } },
        judge: { rubric: "Must cite refund SLA and correct order.", pass_score: 0.7 },
      },
    },
    {
      id: "vip_shipping_rule",
      input: { question: "VIP退货运费谁承担？" },
      expect: { status: "completed" },
    },
  ],
};

const SAMPLE_RUNS: EvalRunSummary[] = [
  {
    id: "eval-run-2",
    workspace_id: "ws-harness",
    workflow: "refund_qa",
    judge_model: "mock-smart",
    passed: 1,
    failed: 1,
    total_cases: 2,
    total_tokens: 640,
    duration_ms: 195,
    created_at: "2026-12-03T12:00:00Z",
    cases: [
      {
        eval_run_id: "eval-run-2",
        case_id: "refund_eta_policy",
        passed: false,
        diff_status: "regression",
        failures: ["LLM judge score 0.42 < pass_score 0.70"],
        assertions: [
          { kind: "citations_include", passed: true, detail: "Matched docs:refund_policy.md" },
          { kind: "sql_result", passed: true, detail: "Row {order_id: ORD-2026001} matched" },
          { kind: "side_effect_args", passed: false, detail: "Intercepted refund args missing priority" },
          { kind: "judge", passed: false, detail: "Score 0.42 < 0.70" },
        ],
        intercepted_calls: [
          { tool: "crm.issue_refund", arguments: { order_id: "ORD-2026001", amount_cents: 49900 } },
        ],
        judge: {
          score: 0.42,
          pass_score: 0.7,
          passed: false,
          reason: "Missing explicit 1-3 business days timeline.",
        },
        total_tokens: 410,
        duration_ms: 130,
      },
      {
        eval_run_id: "eval-run-2",
        case_id: "vip_shipping_rule",
        passed: true,
        diff_status: "fixed",
        failures: [],
        assertions: [{ kind: "status", passed: true, detail: "completed" }],
        intercepted_calls: [],
        total_tokens: 230,
        duration_ms: 65,
      },
    ],
  },
];

const SAMPLE_DETAIL: RunDetail = {
  run: {
    trace_id: "trace-harness-p9",
    session_id: "sess-harness-p9",
    workspace_id: "ws-harness",
    workspace_name: "Data QA",
    workflow_name: "refund_qa",
    status: "completed",
    source: "studio",
    origin: { kind: "studio" },
    actor: { id: "user:alice", kind: "user", display_name: "Alice" },
    input_json: { question: "退款几天到账？" },
    final_output: "审核通过后预计 **1-3 个工作日** 原路到账。",
    error: null,
    started_at: "2026-12-03T11:50:00Z",
    finished_at: "2026-12-03T11:50:01Z",
    latency_ms: 140,
    total_tokens: {
      prompt_tokens: 90,
      completion_tokens: 40,
      total_tokens: 130,
      cached_prompt_tokens: 0,
      reasoning_tokens: 0,
    },
  },
  steps: [],
  approvals: [],
  sibling_runs: [],
};

const SAMPLE_GAPS: KnowledgeGapsResponse = {
  days: 30,
  total_unresolved_down: 1,
  gaps: [
    {
      group_key: "海外订单怎么退税",
      sample_question: "海外订单怎么退税？",
      count: 3,
      signals: { empty: 1, citation: 1, down: 1 },
      latest_correction: "跨境订单请联系税务专员开具离境退税单。",
      latest_runs: [
        {
          trace_id: "trace-harness-p9",
          workflow_name: "refund_qa",
          started_at: "2026-12-03T11:50:00Z",
          actor: { id: "user:alice", kind: "user", display_name: "Alice" },
        },
      ],
      feedback_ids: ["fb-harness-1"],
    },
  ],
};

/** Standalone deterministic test harness for Phase 9 Evals, Run Feedback, and Overview Knowledge Gaps. */
function EvalAndFeedbackHarness() {
  const feedbackEntries = signal<FeedbackRecord[]>([]);

  const handleSubmit = (rating: FeedbackRating, correction?: string) => {
    feedbackEntries.update((prev) => [
      {
        id: `fb-${prev.length + 1}`,
        workspace_id: "ws-harness",
        run_id: "trace-harness-p9",
        rating,
        correction: correction ?? null,
        actor: { id: "user:alice", kind: "user", display_name: "Alice" },
        source: "studio",
        created_at: "2026-12-03T12:01:00Z",
        resolved_at: null,
      },
      ...prev,
    ]);
  };

  return (
    <View style={{ flex: 1, backgroundColor: colors.background }}>
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 20, gap: 24 }}>
          <WorkflowEvalsPanel
            workflowName="refund_qa"
            suiteOverride={SAMPLE_SUITE}
            runsOverride={SAMPLE_RUNS}
            diagnosticsOverride={[]}
          />
          <RunExecutionView
            detail={SAMPLE_DETAIL}
            feedbackEntries={feedbackEntries()}
            onSubmitFeedback={handleSubmit}
          />
          <OverviewKnowledgeGapsSection gapsOverride={SAMPLE_GAPS} />
        </View>
      </Scroll>
      <WorkflowEvolveDialog />
    </View>
  );
}

mount(EvalAndFeedbackHarness);
