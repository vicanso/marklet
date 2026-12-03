import { mount, Scroll, signal, Text, View } from "nsh";
import { SessionListRow } from "../pages/sessions/SessionListRow";
import { WorkflowChatPanel } from "../pages/workflows/WorkflowChatPanel";
import type {
  ConversationTurnView,
  RunDetail,
  SessionSummary,
  WorkflowDetail,
} from "../store/types";
import { colors } from "../ui";
import { RunExecutionView } from "./RunExecutionView";

const QUEUED_SESSION_SUMMARY: SessionSummary = {
  session_id: "sess_conv_harness",
  latest_trace_id: "trace_conv_queued",
  workspace_id: "ws_conv_harness",
  workspace_name: "Data QA",
  workflow_name: "refund_qa",
  source: "http",
  status: "queued",
  run_count: 3,
  pending_approvals: 0,
  input_preview: "Follow up on ORD-2026001 shipping refund",
  output_preview: "",
  total_tokens: {
    prompt_tokens: 0,
    completion_tokens: 0,
    total_tokens: 0,
    cached_prompt_tokens: 0,
    reasoning_tokens: 0,
  },
  latency_ms: 0,
  started_at: "2026-12-03T10:02:00Z",
  updated_at: "2026-12-03T10:02:00Z",
};

const QUEUED_RUN_DETAIL: RunDetail = {
  run: {
    trace_id: "trace_conv_queued",
    session_id: "sess_conv_harness",
    workspace_id: "ws_conv_harness",
    workspace_name: "Data QA",
    workflow_name: "refund_qa",
    source: "http",
    actor: { kind: "user", id: "user:alice", display_name: "Alice" },
    conversation_key: "room-42:user:alice",
    conversation_owner: "refund_qa",
    status: "queued",
    input_json: { question: "Follow up on ORD-2026001 shipping refund" },
    total_tokens: {
      prompt_tokens: 0,
      completion_tokens: 0,
      total_tokens: 0,
      cached_prompt_tokens: 0,
      reasoning_tokens: 0,
    },
    latency_ms: 0,
    started_at: "2026-12-03T10:02:00Z",
  },
  steps: [],
  approvals: [],
  sibling_runs: [],
};

const HARNESS_PRIOR_TURNS: ConversationTurnView[] = [
  {
    turn_index: 1,
    run_id: "trace_turn_1",
    actor: "user:alice",
    input: { question: "What is the refund status for ORD-2026001?" },
    output: "Order ORD-2026001 has a pending $49.00 refund [S1].",
    at: "2026-12-03T10:00:05Z",
  },
  {
    turn_index: 2,
    run_id: "trace_turn_2",
    actor: "user:alice",
    input: { question: "When does VIP refund settle?" },
    output: "VIP refunds settle within 24 hours back to the original payment method.",
    at: "2026-12-03T10:01:05Z",
  },
];

const HARNESS_RUN_DETAILS: Record<string, RunDetail> = {
  trace_turn_1: {
    run: {
      trace_id: "trace_turn_1",
      session_id: "sess_conv_harness",
      workspace_id: "ws_conv_harness",
      workspace_name: "Data QA",
      workflow_name: "refund_qa",
      source: "studio",
      actor: { kind: "user", id: "user:alice" },
      conversation_key: "room-42:user:alice",
      status: "completed",
      input_json: { question: "What is the refund status for ORD-2026001?" },
      final_output: "Order ORD-2026001 has a pending $49.00 refund [S1].",
      total_tokens: {
        prompt_tokens: 18,
        completion_tokens: 12,
        total_tokens: 30,
        cached_prompt_tokens: 0,
        reasoning_tokens: 0,
      },
      latency_ms: 85,
      started_at: "2026-12-03T10:00:00Z",
      finished_at: "2026-12-03T10:00:05Z",
    },
    steps: [
      {
        id: 1,
        trace_id: "trace_turn_1",
        step_index: 0,
        step_id: "investigate",
        step_type: "tool",
        status: "completed",
        input_summary: "docs.search(ORD-2026001)",
        output_text: "Order ORD-2026001 has a pending $49.00 refund [S1].",
        tool_calls: [
          {
            call_id: "tc_kb_1",
            tool_name: "docs.search",
            arguments: { query: "ORD-2026001" },
            output_summary: "1 hit in refund_policy.md",
            status: "completed",
            latency_ms: 15,
            require_approval: false,
            sources: [
              {
                id: "S1",
                kind: "knowledge",
                connection: "docs",
                title: "refund_policy.md — VIP Refunds",
                path: "knowledge/refund_policy.md",
                snippet: "VIP tier refunds under $200 settle within 24 hours.",
                score: 0.94,
                updated_at: "2026-12-01T08:00:00Z",
                retrieved_at: "2026-12-03T10:00:00Z",
              },
            ],
          },
        ],
        token_usage: {
          prompt_tokens: 18,
          completion_tokens: 12,
          total_tokens: 30,
          cached_prompt_tokens: 0,
          reasoning_tokens: 0,
        },
        latency_ms: 85,
        started_at: "2026-12-03T10:00:00Z",
        finished_at: "2026-12-03T10:00:05Z",
      },
    ],
    approvals: [],
    sibling_runs: [],
  },
};

const HARNESS_WORKFLOW_DETAIL: WorkflowDetail = {
  name: "refund_qa",
  file_name: "refund_qa.md",
  raw_markdown: "---\nname: refund_qa\nconversation:\n  max_turns: 10\n---\nAnswer.",
  parsed: {
    name: "refund_qa",
    max_tool_steps: 4,
    max_workflow_steps: 20,
    conversation: { max_turns: 10, ttl: "24h", max_chars: 8000 },
    steps: [{ id: "investigate", type: "llm" }],
  },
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
};

function ConversationRunHarness() {
  const cancelledCount = signal(0);
  const openedTurnId = signal<string | null>(null);

  return (
    <View style={{ flex: 1, flexDirection: "row" }}>
      <View style={{ flex: 1, padding: 16 }}>
        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 16 }}>
            <Text testID="harness-state-summary" style={{ fontSize: 12, color: colors.muted }}>
              {`cancelled=${cancelledCount()} opened=${openedTurnId() ?? "none"}`}
            </Text>
            <SessionListRow
              session={QUEUED_SESSION_SUMMARY}
              compact={false}
              showTopSeparator={false}
              onOpen={() => {}}
            />
            <RunExecutionView
              detail={QUEUED_RUN_DETAIL}
              compact
              showHeader
              cancelTestID="harness-cancel-queued"
              onCancel={() => cancelledCount.update((n) => n + 1)}
              conversationTurns={HARNESS_PRIOR_TURNS}
              onOpenTurnRun={(tid) => openedTurnId.set(tid)}
            />
          </View>
        </Scroll>
      </View>

      <View style={{ width: 440, borderLeftWidth: 1, borderColor: colors.line }}>
        <WorkflowChatPanel
          workflowName="refund_qa"
          detail={HARNESS_WORKFLOW_DETAIL}
          prefetchedTurns={HARNESS_PRIOR_TURNS}
          prefetchedRunDetails={HARNESS_RUN_DETAILS}
        />
      </View>
    </View>
  );
}

mount(ConversationRunHarness);
