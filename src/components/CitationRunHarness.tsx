import { mount, Scroll, View } from "nsh";
import { RunExecutionView } from "./RunExecutionView";
import type { RunDetail } from "../store/types";

const CITATION_HARNESS_DETAIL: RunDetail = {
  run: {
    trace_id: "trace_cit_harness",
    session_id: "sess_cit_harness",
    workspace_id: "ws_cit_harness",
    workspace_name: "Citation Harness",
    workflow_name: "policy_qa",
    source: "studio",
    origin: { kind: "manual" },
    actor: { kind: "user", id: "user:local", display_name: "Local" },
    status: "failed",
    input_json: { question: "退款几天到账？" },
    final_output:
      "根据退款政策，微信或支付宝审核通过后 1 至 3 个工作日到账 [S1]，关联订单明细已核验 [S2]，补充条款待核对 [S99]。",
    error: "citation_invalid: unknown source id [S99] cited by step `reply`",
    total_tokens: { prompt_tokens: 42, completion_tokens: 28, total_tokens: 70 },
    latency_ms: 145,
    started_at: "2026-12-03T10:00:00Z",
    finished_at: "2026-12-03T10:00:01Z",
  },
  steps: [
    {
      id: 1,
      trace_id: "trace_cit_harness",
      step_index: 0,
      step_id: "retrieve",
      step_type: "tool",
      status: "completed",
      input_summary: "docs.search(退款几天到账)",
      output_text: "Matched 1 knowledge chunk and 1 SQL row",
      tool_calls: [
        {
          call_id: "tc_kb_1",
          tool_name: "docs.search",
          arguments: { query: "退款几天到账", top_k: 3 },
          output_summary: "1 hit in refund_policy.md",
          status: "completed",
          latency_ms: 18,
          require_approval: false,
          sources: [
            {
              id: "S1",
              kind: "knowledge",
              connection: "docs",
              title: "售后服务与退款政策",
              doc_id: "refund_policy",
              path: "knowledge/refund_policy.md",
              snippet: "审核通过后，微信或支付宝退款 1 至 3 个工作日原路到账。",
              updated_at: "2026-12-01T08:00:00Z",
              score: 0.94,
              retrieved_at: "2026-12-03T10:00:00Z",
            },
          ],
        },
        {
          call_id: "tc_sql_1",
          tool_name: "orders.query",
          arguments: { sql: "SELECT order_id, status FROM orders LIMIT 5" },
          output_summary: "1 row",
          status: "completed",
          latency_ms: 9,
          require_approval: false,
          executed_sql: "SELECT order_id, status FROM orders LIMIT 5",
          row_count: 1,
          limit_applied: true,
          sources: [
            {
              id: "S2",
              kind: "sql",
              connection: "orders",
              statement: "SELECT order_id, status FROM orders LIMIT 5",
              row_count: 1,
              limit_applied: true,
              retrieved_at: "2026-12-03T10:00:00Z",
            },
          ],
        },
      ],
      token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 30,
      started_at: "2026-12-03T10:00:00Z",
      finished_at: "2026-12-03T10:00:00Z",
    },
    {
      id: 2,
      trace_id: "trace_cit_harness",
      step_index: 1,
      step_id: "reply",
      step_type: "llm",
      status: "failed",
      model: "mock-smart",
      input_summary: "Answer user question with citations",
      output_text:
        "根据退款政策，微信或支付宝审核通过后 1 至 3 个工作日到账 [S1]，关联订单明细已核验 [S2]，补充条款待核对 [S99]。",
      tool_calls: [],
      citations: [
        {
          id: "S1",
          valid: true,
          source: {
            id: "S1",
            kind: "knowledge",
            connection: "docs",
            title: "售后服务与退款政策",
            doc_id: "refund_policy",
            path: "knowledge/refund_policy.md",
            snippet: "审核通过后，微信或支付宝退款 1 至 3 个工作日原路到账。",
            updated_at: "2026-12-01T08:00:00Z",
            score: 0.94,
            retrieved_at: "2026-12-03T10:00:00Z",
          },
        },
        {
          id: "S2",
          valid: true,
          source: {
            id: "S2",
            kind: "sql",
            connection: "orders",
            statement: "SELECT order_id, status FROM orders LIMIT 5",
            row_count: 1,
            retrieved_at: "2026-12-03T10:00:00Z",
          },
        },
        {
          id: "S99",
          valid: false,
          source: { id: "S99", kind: "unknown", retrieved_at: "" },
        },
      ],
      error: "citation_invalid: unknown source id [S99] cited by step `reply`",
      token_usage: { prompt_tokens: 42, completion_tokens: 28, total_tokens: 70 },
      latency_ms: 115,
      started_at: "2026-12-03T10:00:00Z",
      finished_at: "2026-12-03T10:00:01Z",
    },
  ],
  approvals: [],
  sibling_runs: [],
};

function CitationRunHarness() {
  return (
    <View style={{ flex: 1, padding: 20 }}>
      <Scroll style={{ flex: 1 }}>
        <RunExecutionView detail={CITATION_HARNESS_DETAIL} />
      </Scroll>
    </View>
  );
}

mount(CitationRunHarness);
