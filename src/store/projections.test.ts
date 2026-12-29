import { signal } from "nsh";
import { expect, test } from "nsh/test";
import { InMemoryDaemonAdapter } from "./testing/inMemoryDaemonAdapter";
import { FakeDesktopHostAdapter } from "./testing/fakeDesktopHostAdapter";
import type { RunDetail, WorkflowDetail } from "./protocolTypes";
import { createWorkbenchStore } from "./workbenchStore";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

test("store.needsMe sorts waits soonest-deadline first, respects statsScope, and indexes by trace", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "proj_needsme:";
  daemon.seedWorkspace({ id: "ws_other", name: "Other" });
  daemon.seedWorkflow("starter", {
    name: "refund_flow",
    title: "Refund Flow",
    file_name: "refund_flow.md",
    raw_markdown: "---\nname: refund_flow\n---\nRefund\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedWait({
    kind: "approval",
    record: {
      approval_id: "apr_late",
      trace_id: "trc_late",
      session_id: "sess_late",
      workspace_id: "starter",
      workflow_name: "refund_flow",
      step_id: "s1",
      tool_name: "crm.issue_refund",
      arguments: {},
      status: "pending",
      created_at: "2026-12-09T10:00:00Z",
      expires_at: "2026-12-09T18:00:00Z",
    },
  });
  daemon.seedWait({
    kind: "human_input",
    record: {
      request_id: "hi_soon",
      trace_id: "trc_soon",
      session_id: "sess_soon",
      workspace_id: "starter",
      workflow_name: "refund_flow",
      step_id: "ask",
      form_schema: { type: "object", properties: {} },
      created_at: "2026-12-09T10:05:00Z",
      expires_at: "2026-12-09T11:00:00Z",
    },
  });
  daemon.seedWait({
    kind: "approval",
    record: {
      approval_id: "apr_other_ws",
      trace_id: "trc_other_ws",
      session_id: "sess_other_ws",
      workspace_id: "ws_other",
      workflow_name: "other_wf",
      step_id: "s2",
      tool_name: "shell.exec",
      arguments: {},
      status: "pending",
      created_at: "2026-12-09T10:02:00Z",
      expires_at: "2026-12-09T10:30:00Z",
    },
  });

  const store = createWorkbenchStore({
    daemon,
    host: new FakeDesktopHostAdapter(),
  });
  try {
    await store.boot();
    expect(store.needsMe.waitsCount()).toBe(3);
    expect(store.needsMe.items().map((i) => i.key)).toEqual([
      "apr:apr_other_ws",
      "inp:hi_soon",
      "apr:apr_late",
    ]);
    expect(store.needsMe.countByTrace().get("trc_soon")).toBe(1);

    // Workspace scope filters out ws_other; All scope includes it
    store.catalog.setStatsScope("workspace");
    expect(store.needsMe.scopedItems().map((i) => i.key)).toEqual([
      "inp:hi_soon",
      "apr:apr_late",
    ]);
    store.catalog.setStatsScope("all");
    expect(store.needsMe.scopedItems().map((i) => i.key)).toEqual([
      "apr:apr_other_ws",
      "inp:hi_soon",
      "apr:apr_late",
    ]);
  } finally {
    store.dispose();
  }
});

test("store.runs.observe streams deltas, loads flowDoc/feedback/child details, and cleans up on dispose", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "proj_runobs:";
  const childDetail: RunDetail = {
    run: {
      trace_id: "trc_child_1",
      session_id: "sess_parent_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "child_subflow",
      parent_trace_id: "trc_parent_1",
      source: "workflow",
      status: "completed",
      input_json: { id: "1" },
      final_output: "child ok",
      total_tokens: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      latency_ms: 40,
      started_at: "2026-12-09T10:00:01Z",
      finished_at: "2026-12-09T10:00:02Z",
    },
    steps: [],
    approvals: [],
    child_runs: [],
    sibling_runs: [],
  };
  const parentDetail: RunDetail = {
    run: {
      trace_id: "trc_parent_1",
      session_id: "sess_parent_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "parent_wf",
      source: "studio",
      status: "running",
      input_json: { q: "hi" },
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: "2026-12-09T10:00:00Z",
    },
    steps: [
      {
        id: 1,
        trace_id: "trc_parent_1",
        step_id: "answer",
        step_index: 0,
        step_type: "llm",
        status: "running",
        input_summary: "",
        output_text: "",
        tool_calls: [],
        token_usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        latency_ms: 0,
        started_at: "2026-12-09T10:00:00Z",
      },
    ],
    approvals: [],
    child_runs: [childDetail.run],
    sibling_runs: [],
  };
  const wfDetail: WorkflowDetail = {
    name: "parent_wf",
    file_name: "parent_wf.md",
    raw_markdown: "---\nname: parent_wf\nmodel: mock-smart\nsteps:\n  - id: answer\n    type: llm\n    terminal: true\n---\nReply\n",
    inputs: [],
    diagnostics: [],
    parsed: {
      name: "parent_wf",
      description: "",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "answer", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 6,
    },
  };
  daemon.seedWorkflow("starter", wfDetail);
  daemon.seedRunDetail(parentDetail);
  daemon.seedRunDetail(childDetail, { alsoAddSession: false });
  daemon.seedFeedback("trc_parent_1", [
    {
      id: "fb_1",
      run_id: "trc_parent_1",
      workspace_id: "starter",
      rating: "up",
      actor: { kind: "user", id: "user:local" },
      source: "studio",
      created_at: "2026-12-09T10:00:05Z",
    },
  ]);

  const store = createWorkbenchStore({
    daemon,
    host: new FakeDesktopHostAdapter(),
  });
  let obs: ReturnType<typeof store.runs.observe> | null = null;
  try {
    await store.boot();
    const traceSig = signal<string | null>("trc_parent_1");
    obs = store.runs.observe(traceSig, { hydrateFlowDoc: () => true });

    await wait(50);
    expect(obs.detail()?.run.trace_id).toBe("trc_parent_1");
    expect(obs.flowDoc()?.name).toBe("parent_wf");

    daemon.emitEvent({
      event: "step_stream_delta",
      data: { trace_id: "trc_parent_1", session_id: "sess_parent_1", step_id: "answer", delta: "Hello " },
    });
    daemon.emitEvent({
      event: "step_stream_delta",
      data: { trace_id: "trc_parent_1", session_id: "sess_parent_1", step_id: "answer", delta: "World" },
    });
    expect(obs.streamingText()).toBe("Hello World");
    expect(obs.effectiveOutput()).toBe("Hello World");

    // Transition run to completed -> RunObserver automatically loads terminal run feedback
    daemon.seedRunDetail({
      ...parentDetail,
      run: {
        ...parentDetail.run,
        status: "completed",
        final_output: "Hello World",
        finished_at: "2026-12-09T10:00:04Z",
      },
    });
    daemon.emitEvent({
      event: "run_finished",
      data: {
        run: {
          ...parentDetail.run,
          status: "completed",
          final_output: "Hello World",
          finished_at: "2026-12-09T10:00:04Z",
        },
      },
    });
    await wait(80);
    expect(obs.feedback().length).toBe(1);

    const loadedChild = await obs.loadChildDetail("trc_child_1");
    expect(loadedChild.run.final_output).toBe("child ok");

    // Switching traceId to null cleanly clears observation
    traceSig.set(null);
    expect(obs.detail()).toBeNull();
  } finally {
    obs?.dispose();
    store.dispose();
  }
});

test("store.conversations.open hydrates persisted turns, detail citations, and supports send()", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "proj_conv:";
  const chatWf: WorkflowDetail = {
    name: "chat_support",
    file_name: "chat_support.md",
    raw_markdown: "---\nname: chat_support\nmodel: mock-smart\nconversation:\n  enabled: true\nsteps:\n  - id: reply\n    type: llm\n    terminal: true\n---\nReply\n",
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
      name: "chat_support",
      description: "",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      conversation: { max_turns: 10 },
      steps: [{ id: "reply", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 9,
    },
  };
  daemon.seedWorkflow("starter", chatWf);
  daemon.seedRunDetail({
    run: {
      trace_id: "trc_turn_1",
      session_id: "sess_turn_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "chat_support",
      conversation_key: "studio:chat_support",
      source: "studio",
      status: "completed",
      input_json: { message: "Refund window?" },
      final_output: "Up to 7 days [S1].",
      total_tokens: { prompt_tokens: 20, completion_tokens: 10, total_tokens: 30 },
      latency_ms: 120,
      started_at: "2026-12-09T09:00:00Z",
      finished_at: "2026-12-09T09:00:01Z",
    },
    steps: [],
    approvals: [],
    child_runs: [],
    sibling_runs: [],
  });
  const firstTurn = {
    turn_index: 0,
    run_id: "trc_turn_1",
    actor: "user:local",
    input: { message: "Refund window?" },
    output: "Up to 7 days [S1].",
    at: "2026-12-09T09:00:00Z",
  };
  daemon.seedConversation({
    workspace_id: "starter",
    workflow: "chat_support",
    key: "studio:chat_support",
    policy: {
      max_turns: 10,
      ttl: "7d",
      ttl_ms: 604800000,
      max_chars: 16000,
    },
    last: firstTurn,
    markdown: "",
    summary: "Refund discussion",
    turns: [firstTurn],
  });

  const store = createWorkbenchStore({
    daemon,
    host: new FakeDesktopHostAdapter(),
  });
  let session: ReturnType<typeof store.conversations.open> | null = null;
  try {
    await store.boot();
    session = store.conversations.open(() => ({
      workspaceId: "starter",
      workflowName: "chat_support",
      detail: chatWf,
    }));

    await wait(60);
    expect(session.summary()).toBe("Refund discussion");
    expect(session.turns().length).toBe(1);
    expect(session.turns()[0]?.runId).toBe("trc_turn_1");
    expect(session.runDetailsById()["trc_turn_1"]?.run.final_output).toBe("Up to 7 days [S1].");

    const ok = await session.send("What about damaged items?", "");
    expect(ok).toBe(true);
    expect(
      daemon.calls.some(
        (c) =>
          c.route === "runs.start" &&
          (c.req as { workflowName: string }).workflowName === "chat_support",
      ),
    ).toBe(true);
  } finally {
    session?.dispose();
    store.dispose();
  }
});

test("RunObserver isolates flowDoc across workspaces with same workflow name and uses convSeq-guarded conversation loads", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "proj_runobs_ws:";
  daemon.seedWorkspace({ id: "ws_other", name: "Other WS" });

  daemon.seedWorkflow("starter", {
    name: "shared_wf",
    file_name: "shared_wf.md",
    raw_markdown:
      "---\nname: shared_wf\nmodel: mock-smart\nsteps:\n  - id: starter_step\n    type: llm\n    terminal: true\n---\nStarter\n",
    inputs: [],
    diagnostics: [],
    parsed: {
      name: "shared_wf",
      description: "",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "starter_step", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 6,
    },
  });

  daemon.seedWorkflow("ws_other", {
    name: "shared_wf",
    file_name: "shared_wf.md",
    raw_markdown:
      "---\nname: shared_wf\nmodel: mock-smart\nsteps:\n  - id: other_step\n    type: llm\n    terminal: true\n---\nOther\n",
    inputs: [],
    diagnostics: [],
    parsed: {
      name: "shared_wf",
      description: "",
      model: "mock-smart",
      max_tool_steps: 5,
      max_workflow_steps: 50,
      steps: [{ id: "other_step", type: "llm", terminal: true }],
      raw_markdown: "",
      frontmatter_end_line: 6,
    },
  });

  const otherRunDetail: RunDetail = {
    run: {
      trace_id: "trc_other_ws_1",
      session_id: "sess_other_ws_1",
      workspace_id: "ws_other",
      workspace_name: "Other WS",
      workflow_name: "shared_wf",
      conversation_key: "room-other",
      source: "studio",
      status: "completed",
      input_json: {},
      final_output: "done",
      total_tokens: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      latency_ms: 20,
      started_at: "2026-12-09T10:00:00Z",
      finished_at: "2026-12-09T10:00:01Z",
    },
    steps: [],
    approvals: [],
    child_runs: [],
    sibling_runs: [],
  };
  daemon.seedRunDetail(otherRunDetail);

  let convCallCount = 0;
  let releaseFirstConv!: () => void;
  daemon.onRoute("conversations.get", async () => {
    convCallCount += 1;
    if (convCallCount === 1) {
      await new Promise<void>((r) => {
        releaseFirstConv = r;
      });
      return {
        workspace_id: "ws_other",
        workflow: "shared_wf",
        key: "room-other",
        policy: { max_turns: 10, ttl: "24h", ttl_ms: 86_400_000, max_chars: 8000 },
        turns: [
          {
            turn_index: 0,
            run_id: "trc_stale_turn",
            actor: "user:local",
            input: { message: "stale" },
            output: "stale",
            at: "2026-12-09T09:00:00Z",
          },
        ],
        last: null,
        markdown: "",
        summary: null,
      };
    }
    return {
      workspace_id: "ws_other",
      workflow: "shared_wf",
      key: "room-other",
      policy: { max_turns: 10, ttl: "24h", ttl_ms: 86_400_000, max_chars: 8000 },
      turns: [
        {
          turn_index: 0,
          run_id: "trc_fresh_turn",
          actor: "user:local",
          input: { message: "fresh" },
          output: "fresh",
          at: "2026-12-09T09:30:00Z",
        },
      ],
      last: null,
      markdown: "",
      summary: null,
    };
  });

  const store = createWorkbenchStore({
    daemon,
    host: new FakeDesktopHostAdapter(),
  });
  let obs: ReturnType<typeof store.runs.observe> | null = null;
  try {
    await store.boot();
    // Open starter's shared_wf in the active editor
    await store.workflows.open("shared_wf", "starter");
    expect(store.workflows.selectedWorkflow()?.parsed?.steps.map((s) => s.id)).toEqual(["starter_step"]);

    const traceSig = signal<string | null>("trc_other_ws_1");
    obs = store.runs.observe(traceSig, { hydrateFlowDoc: true });
    await wait(30);

    // Must load ws_other's workflow doc rather than reusing starter's active workflow detail
    expect(obs.flowDoc()?.steps.map((s) => s.id)).toEqual(["other_step"]);

    // Bump conversation revision while first conversations.get is still pending -> out-of-order first response dropped
    store.workflows.bumpConversationRevision();
    await wait(20);
    expect(obs.priorTurns().map((t) => t.run_id)).toEqual(["trc_fresh_turn"]);

    releaseFirstConv();
    await wait(20);
    expect(obs.priorTurns().map((t) => t.run_id)).toEqual(["trc_fresh_turn"]);
  } finally {
    obs?.dispose();
    store.dispose();
  }
});
