import { expect, test } from "nsh/test";
import type { RunDetail, WorkflowDetail } from "../../store/types";
import { InMemoryDaemonAdapter, openWithDaemon } from "../../store/testing/inMemoryDaemonAdapter";

test("Conversational workflows render Queued badge/cancel, Accordion prior turns, and Chat List [S1] Citation Popover", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_conversation:";
  daemon.preferences = {
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "sessions",
  };
  daemon.preferencesExists = true;

  const wf: WorkflowDetail = {
    name: "conv_support",
    title: "Conv Support",
    file_name: "conv_support.md",
    raw_markdown:
      "---\nname: conv_support\nmodel: mock-smart\nconversation:\n  enabled: true\n  key: studio:conv_support\n  max_turns: 10\nsteps:\n  - id: reply\n    type: llm\n    terminal: true\n---\nReply helpfully\n",
    inputs: [
      {
        name: "message",
        title: "Message",
        field_type: "string",
        required: true,
        enum_values: [],
      },
    ],
    diagnostics: [],
    parsed: {
      name: "conv_support",
      title: "Conv Support",
      description: "Conversational support workflow",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      conversation: { max_turns: 10 },
      steps: [{ id: "reply", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 10,
    },
  };
  daemon.seedWorkflow("starter", wf);

  const turn1Detail: RunDetail = {
    run: {
      trace_id: "trace_turn_1",
      session_id: "sess_conv_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "conv_support",
      source: "studio",
      origin: { kind: "manual" },
      actor: { kind: "user", id: "user:alice", display_name: "Alice" },
      conversation_key: "room-42:user:alice",
      status: "completed",
      input_json: { message: "退款几天到账？" },
      final_output: "退款将在 1-3 个工作日原路到账 [S1]。",
      total_tokens: { prompt_tokens: 90, completion_tokens: 30, total_tokens: 120 },
      latency_ms: 210,
      started_at: "2026-12-02T09:00:00Z",
      finished_at: "2026-12-02T09:00:01Z",
    },
    steps: [
      {
        id: 1,
        trace_id: "trace_turn_1",
        step_id: "reply",
        step_index: 0,
        step_type: "llm",
        status: "completed",
        input_summary: "",
        output_text: "退款将在 1-3 个工作日原路到账 [S1]。",
        tool_calls: [
          {
            call_id: "tc_conv_1",
            tool_name: "kb.search",
            arguments: { query: "退款" },
            output_summary: "Matched",
            status: "ok",
            latency_ms: 15,
            require_approval: false,
            sources: [
              {
                id: "S1",
                kind: "knowledge",
                connection: "help_kb",
                title: "Refund Policy",
                path: "knowledge/refund_policy.md",
                snippet: "1-3 个工作日原路退回",
                score: 0.92,
                retrieved_at: "2026-12-02T09:00:00Z",
              },
            ],
          },
        ],
        token_usage: { prompt_tokens: 90, completion_tokens: 30, total_tokens: 120 },
        latency_ms: 210,
        started_at: "2026-12-02T09:00:00Z",
        finished_at: "2026-12-02T09:00:01Z",
      },
    ],
    approvals: [],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  };

  const turn2Completed: RunDetail = {
    run: {
      trace_id: "trace_turn_2",
      session_id: "sess_conv_studio",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "conv_support",
      source: "studio",
      origin: { kind: "manual" },
      conversation_key: "studio:conv_support",
      status: "completed",
      input_json: { message: "加急怎么处理？" },
      final_output: "可联系人工客服加急处理。",
      total_tokens: { prompt_tokens: 60, completion_tokens: 20, total_tokens: 80 },
      latency_ms: 140,
      started_at: "2026-12-02T09:02:00Z",
      finished_at: "2026-12-02T09:02:01Z",
    },
    steps: [],
    approvals: [],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  };

  const queuedRun: RunDetail = {
    run: {
      trace_id: "trace_queued_2",
      session_id: "sess_conv_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "conv_support",
      source: "webhook",
      origin: { kind: "webhook", trigger_id: "wecom" },
      actor: { kind: "user", id: "user:alice", display_name: "Alice" },
      conversation_key: "room-42:user:alice",
      status: "queued",
      input_json: { message: "加急可以吗？" },
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: "2026-12-02T09:05:00Z",
    },
    steps: [],
    approvals: [],
    pending_human_inputs: [],
    child_runs: [],
    sibling_runs: [],
  };

  daemon.seedRunDetail(turn1Detail);
  daemon.seedRunDetail(turn2Completed);
  daemon.seedRunDetail(queuedRun);

  const policy = {
    max_turns: 10,
    ttl: "7d",
    ttl_ms: 604800000,
    max_chars: 16000,
  };
  const roomTurn1 = {
    turn_index: 0,
    run_id: "trace_turn_1",
    actor: "user:alice",
    input: { message: "退款几天到账？" },
    output: "退款将在 1-3 个工作日原路到账 [S1]。",
    at: "2026-12-02T09:00:00Z",
  };
  daemon.seedConversation({
    workspace_id: "starter",
    workflow: "conv_support",
    key: "room-42:user:alice",
    policy,
    last: roomTurn1,
    markdown: "",
    summary: "Prior customer refund inquiry",
    turns: [roomTurn1],
  });

  const studioTurn2 = {
    turn_index: 1,
    run_id: "trace_turn_2",
    actor: "user:local",
    input: { message: "加急怎么处理？" },
    output: "可联系人工客服加急处理。",
    at: "2026-12-02T09:02:00Z",
  };
  daemon.seedConversation({
    workspace_id: "starter",
    workflow: "conv_support",
    key: "studio:conv_support",
    policy,
    last: studioTurn2,
    markdown: "",
    summary: "Studio conversation summary",
    turns: [roomTurn1, studioTurn2],
  });

  const app = await openWithDaemon("../../../App.tsx", daemon);
  try {
    await app.waitFor("id:nav-sessions", { timeout: 10_000 });
    await app.press("id:nav-sessions");
    await app.waitFor("id:run-list-row-trace_queued_2", { timeout: 10_000 });
    await app.press("id:run-list-row-trace_queued_2");

    // 1. Queued status in SessionsPage header + conversation_key beside Actor
    await app.waitFor("id:session-run-conversation-badge", { timeout: 10_000 });
    expect(app.texts().some((t) => t === "Queued" || t === "排队中")).toBe(true);
    expect(app.texts().some((t) => t.includes("Alice") || t.includes("user:alice"))).toBe(true);
    expect(app.texts().some((t) => t.includes("room-42:user:alice"))).toBe(true);

    // 2. Accordion prior turns -> expand Turn 1 and invoke Open run
    await app.waitFor("id:run-conversation-turns-accordion", { timeout: 10_000 });
    await app.press("id:run-prior-turn-trigger-0");
    await app.waitFor("id:run-prior-turn-open-0", { timeout: 10_000 });
    await app.press("id:run-prior-turn-open-0");
    await app.waitFor("id:run-citation-S1", { timeout: 10_000 });

    // Reopen queued run and verify cancel button invokes runs.cancel
    await app.press("id:nav-sessions");
    await app.waitFor("id:run-list-row-trace_queued_2", { timeout: 10_000 });
    await app.press("id:run-list-row-trace_queued_2");
    await app.waitFor("id:cancel-run-btn", { timeout: 10_000 });
    await app.press("id:cancel-run-btn");
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "runs.cancel" &&
            (c.req as { traceId: string }).traceId === "trace_queued_2",
        ),
      { timeout: 10_000 },
    );

    // 3. Workflows -> Debug -> Chat panel renders virtualized turns, [S1] Citation Popover, and Add to Eval Suite
    await app.press("id:nav-workflows");
    await app.waitFor("id:workflow-item-conv_support", { timeout: 10_000 });
    await app.press("id:workflow-item-conv_support");
    await app.waitFor("id:wf-panel-mode-debug", { timeout: 10_000 });
    await app.press("id:wf-panel-mode-debug");
    await app.waitFor("id:wf-debug-mode-chat", { timeout: 10_000 });
    await app.press("id:wf-debug-mode-chat");

    await app.waitFor("id:wf-chat-turns-list", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-turn-0", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-turn-1", { timeout: 10_000 });
    await app.waitFor("id:wf-chat-citation-0-S1", { timeout: 10_000 });
    await app.press("id:wf-chat-citation-0-S1");
    await app.waitFor("id:wf-chat-citation-0-popover-content-S1", { timeout: 10_000 });
    expect(app.texts().some((t) => t.includes("knowledge/refund_policy.md"))).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:wf-chat-citation-0-popover-content-S1", {
      state: "gone",
      timeout: 10_000,
    });

    await app.waitFor("id:wf-chat-add-eval-0", { timeout: 10_000 });
    expect(app.shows("id:wf-chat-add-eval-0-tooltip-anchor")).toBe(false);
    expect(app.shows("id:wf-chat-add-eval-1")).toBe(true);
  } finally {
    app.dispose();
  }
});
