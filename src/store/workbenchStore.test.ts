import { expect, test } from "nsh/test";
import { getLangPref, setLangPref } from "../lib/i18n";
import { getLastOverviewVisitAt, setLastOverviewVisitAt } from "../lib/preferences";
import { planApprovalExpiredNotification } from "../lib/systemNotifications";
import { buildTrayDescriptor, type TrayMenuCallbacks } from "../lib/trayMenu";
import { InMemoryDaemonAdapter } from "./testing/inMemoryDaemonAdapter";
import { FakeDesktopHostAdapter } from "./testing/fakeDesktopHostAdapter";
import type {
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  RunRecord,
  WorkflowDetail,
} from "./protocolTypes";
import { createTrayAndRunTracker } from "./slices/trayAndRunTracker";
import { createWorkbenchStore } from "./workbenchStore";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

function makeTestStore(opts?: { now?: () => number; namespace?: string }) {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  if (opts?.namespace) daemon.namespace = opts.namespace;
  const host = new FakeDesktopHostAdapter();
  const store = createWorkbenchStore({ daemon, host, now: opts?.now });
  return { daemon, host, store };
}

test("workbenchStore isolates multiple instances and stops SSE mutations after dispose()", async () => {
  const a = makeTestStore({ namespace: "iso_a:" });
  const b = makeTestStore({ namespace: "iso_b:" });
  a.daemon.seedWorkspace({ id: "ws_a", name: "Alpha" });
  b.daemon.seedWorkspace({ id: "ws_b", name: "Beta" });

  try {
    await a.store.boot();
    await b.store.boot();

    expect(a.store.workspaces.items().some((w) => w.id === "ws_a")).toBe(true);
    expect(a.store.workspaces.items().some((w) => w.id === "ws_b")).toBe(false);
    expect(b.store.workspaces.items().some((w) => w.id === "ws_b")).toBe(true);
    expect(b.store.workspaces.items().some((w) => w.id === "ws_a")).toBe(false);

    const runA: RunRecord = {
      trace_id: "trc_iso_a",
      session_id: "sess_iso_a",
      workspace_id: "ws_a",
      workspace_name: "Alpha",
      workflow_name: "after_sale_qa",
      source: "studio",
      origin: { kind: "manual" },
      status: "running",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: new Date().toISOString(),
    };
    a.daemon.emitEvent({ event: "run_started", data: { run: runA } });
    expect(a.store.runs.liveRunRecords()["trc_iso_a"]).toBeDefined();
    expect(b.store.runs.liveRunRecords()["trc_iso_a"]).toBeUndefined();

    a.store.dispose();
    a.daemon.emitEvent({
      event: "run_finished",
      data: { run: { ...runA, status: "completed", finished_at: new Date().toISOString() } },
    });
    // Disposed store ignores further SSE events
    expect(a.store.runs.liveRunRecords()["trc_iso_a"]?.status).toBe("running");
  } finally {
    a.store.dispose();
    b.store.dispose();
  }
});

test("workbenchStore suppresses background refreshes while hidden and flushes dirty domains on reveal", async () => {
  const { daemon, store } = makeTestStore({ namespace: "bg_hide:" });
  try {
    await store.boot();
    store.consumeBackgroundDirtyFlags();

    store.shell.hideMainWindowToTray();
    expect(store.shell.isWindowVisible()).toBe(false);

    const patrolStart: RunRecord = {
      trace_id: "trc_patrol_1",
      session_id: "sess_patrol_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "wecom_patrol",
      source: "schedule",
      origin: { kind: "schedule", trigger_id: "every:10s" },
      status: "running",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: "2026-12-05T09:00:00Z",
    };
    const patrolDone: RunRecord = {
      ...patrolStart,
      status: "completed",
      latency_ms: 2,
      finished_at: "2026-12-05T09:00:00Z",
    };

    const sessionCallsBefore = daemon.calls.filter((c) => c.route === "sessions.list").length;
    daemon.emitEvent({ event: "run_started", data: { run: patrolStart } });
    daemon.emitEvent({ event: "run_finished", data: { run: patrolDone } });
    await wait(30);

    // Zero-token scheduled patrol does not churn sessions list or trigger HTTP refreshes while hidden
    expect(store.runs.sessions()).toEqual([]);
    expect(daemon.calls.filter((c) => c.route === "sessions.list").length).toBe(sessionCallsBefore);

    const dirtyAfterPatrol = store.consumeBackgroundDirtyFlags();
    expect(dirtyAfterPatrol.sessions).toBe(true);
    expect(dirtyAfterPatrol.stats).toBe(true);
    expect(dirtyAfterPatrol.schedules).toBe(true);
    expect(dirtyAfterPatrol.overviewProblems).toBe(true);
    expect(dirtyAfterPatrol.overviewSince).toBe(true);

    // Non-empty manual run updates liveRunRecords immediately while deferring sessions list refresh until reveal
    const manualRun: RunRecord = {
      trace_id: "trc_manual_tray_1",
      session_id: "sess_manual_tray_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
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
    daemon.emitEvent({
      event: "run_started",
      data: {
        run: {
          ...manualRun,
          status: "running",
          total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        },
      },
    });
    daemon.emitEvent({ event: "run_finished", data: { run: manualRun } });

    expect(store.runs.liveRunRecords()["trc_manual_tray_1"]?.final_output).toBe("Checked OK");

    // Reopening the window flushes deferred dirty slices from the daemon
    daemon.seedRunDetail({
      run: manualRun,
      steps: [],
      approvals: [],
      child_runs: [],
      sibling_runs: [],
    });
    store.shell.revealMainWindow();
    await wait(80);
    expect(daemon.calls.filter((c) => c.route === "sessions.list").length).toBeGreaterThan(
      sessionCallsBefore,
    );
    const sessionsNow = store.runs.sessions();
    expect(sessionsNow.length).toBe(1);
    expect(sessionsNow[0]?.latest_trace_id).toBe("trc_manual_tray_1");
    expect(sessionsNow[0]?.output_preview).toBe("Checked OK");
  } finally {
    store.dispose();
  }
});

test("workbenchStore workspace select cascades refresh across invalidationBus", async () => {
  const { daemon, store } = makeTestStore({ namespace: "ws_cascade:" });
  daemon.seedWorkspace({ id: "ws_ops", name: "Ops" });
  daemon.seedWorkflow("ws_ops", {
    name: "ops_deploy",
    file_name: "ops_deploy.md",
    raw_markdown: "---\nname: ops_deploy\n---\nDeploy step\n",
    inputs: [],
    diagnostics: [],
  });
  try {
    await store.boot();
    await store.workspaces.select("ws_ops");
    expect(store.workspaces.activeWorkspaceId()).toBe("ws_ops");
    expect(store.workflows.items().some((w) => w.name === "ops_deploy")).toBe(true);
    expect(
      daemon.calls.some(
        (c) =>
          c.route === "workflows.list" &&
          (c.req as { workspaceId: string }).workspaceId === "ws_ops",
      ),
    ).toBe(true);
  } finally {
    store.dispose();
  }
});

test("tray tracker delays running state by 1s and prevents stale out-of-order finish resurrection", async () => {
  const { daemon, store } = makeTestStore({ namespace: "tray_delay:" });
  const nowStr = () => new Date().toISOString();
  const mkRun = (traceId: string, status: "running" | "completed"): RunRecord => ({
    trace_id: traceId,
    session_id: `sess_${traceId}`,
    workspace_id: "starter",
    workspace_name: "Starter Workspace",
    workflow_name: "ops_diagnose",
    source: "studio",
    origin: { kind: "manual" },
    status,
    input_json: {},
    final_output: status === "completed" ? "done" : undefined,
    total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
    latency_ms: status === "completed" ? 120 : 0,
    started_at: nowStr(),
    finished_at: status === "completed" ? nowStr() : undefined,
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
    await store.boot();

    // 1. Sub-1s run never surfaces in trayMaturedTraceIds or tray title
    daemon.emitEvent({ event: "run_started", data: { run: mkRun("trc_fast_vis", "running") } });
    expect(store.runs.trayMaturedTraceIds().length).toBe(0);
    await wait(150);
    expect(store.runs.trayMaturedTraceIds().length).toBe(0);

    const fastTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: daemon.health,
        bootError: null,
        runningCount: store.runs.trayMaturedTraceIds().length,
        maturedRunningTraceIds: store.runs.trayMaturedTraceIds(),
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [
          {
            session_id: "sess_trc_fast_vis",
            latest_trace_id: "trc_fast_vis",
            workspace_id: "starter",
            workspace_name: "Starter Workspace",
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

    daemon.emitEvent({ event: "run_finished", data: { run: mkRun("trc_fast_vis", "completed") } });
    expect(store.runs.trayMaturedTraceIds()).toEqual([]);

    // 2. Run lasting >1s matures at ~1s; overlapping <1s run does not bump matured IDs
    daemon.emitEvent({ event: "run_started", data: { run: mkRun("trc_slow", "running") } });
    expect(store.runs.trayMaturedTraceIds()).toEqual([]);
    await wait(1150);
    expect(store.runs.trayMaturedTraceIds()).toEqual(["trc_slow"]);

    store.shell.hideMainWindowToTray();
    daemon.emitEvent({ event: "run_started", data: { run: mkRun("trc_fast_2", "running") } });
    await wait(150);
    expect(store.runs.trayMaturedTraceIds()).toEqual(["trc_slow"]);
    daemon.emitEvent({ event: "run_finished", data: { run: mkRun("trc_fast_2", "completed") } });
    expect(store.runs.trayMaturedTraceIds()).toEqual(["trc_slow"]);
    daemon.emitEvent({ event: "run_finished", data: { run: mkRun("trc_slow", "completed") } });
    expect(store.runs.trayMaturedTraceIds()).toEqual([]);
  } finally {
    store.dispose();
  }

  // 3. Direct createTrayAndRunTracker unit invariants (out-of-order finish & zero active_runs sync)
  const fakeHost = new FakeDesktopHostAdapter();
  const tracker = createTrayAndRunTracker({
    host: fakeHost,
    getNow: () => Date.now(),
    isWindowVisible: () => true,
    getWorkflows: () => [],
  });
  try {
    const baseRun: RunRecord = {
      trace_id: "trc_oo_1",
      session_id: "sess_oo_1",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "ops_patrol",
      source: "schedule",
      origin: { kind: "schedule" },
      status: "completed",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 10,
      started_at: new Date(Date.now() - 2000).toISOString(),
    };
    tracker.upsertLiveRun(baseRun);
    // Stale running update for same finished trace must NOT resurrect tray running state
    tracker.upsertLiveRun({ ...baseRun, status: "running" });
    expect(tracker.trayMaturedTraceIds()).toEqual([]);

    // Active run started >=1s ago matures immediately, and empty stats snapshot clears it
    tracker.upsertLiveRun({
      ...baseRun,
      trace_id: "trc_zombie",
      status: "running",
    });
    expect(tracker.trayMaturedTraceIds()).toEqual(["trc_zombie"]);
    tracker.syncTraySnapshotFromStats([]);
    expect(tracker.trayMaturedTraceIds()).toEqual([]);
  } finally {
    tracker.dispose();
  }
});

test("workbenchStore autorun_state_changed SSE patches workflow list, selected workflow, and hidden dirty flags", async () => {
  const { daemon, store } = makeTestStore({ namespace: "autorun_evt:" });
  const wfDetail: WorkflowDetail = {
    name: "ops_patrol",
    title: "Ops Patrol",
    file_name: "ops_patrol.md",
    raw_markdown: "---\nname: ops_patrol\n---\nCheck\n",
    inputs: [],
    diagnostics: [],
  };
  daemon.seedWorkspace({ id: "ws_m2", name: "WS M2" });
  daemon.seedWorkflow("ws_m2", wfDetail);

  try {
    await store.boot();
    await store.workspaces.select("ws_m2");
    await store.workflows.open("ops_patrol", "ws_m2");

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

    store.shell.revealMainWindow();
    daemon.emitEvent({
      event: "autorun_state_changed",
      data: {
        workspace_id: "ws_m2",
        workflow_name: "ops_patrol",
        state: suspendedState,
      },
    });
    expect(store.workflows.items()[0]?.autorun_state?.suspended).toBe(true);
    expect(store.workflows.selectedWorkflow()?.autorun_state?.consecutive_failures).toBe(3);

    store.consumeBackgroundDirtyFlags();
    store.shell.hideMainWindowToTray();
    const resumedState = {
      workspace_id: "ws_m2",
      workflow_name: "ops_patrol",
      consecutive_failures: 0,
      suspended: false,
      updated_at: "2026-12-09T08:20:00Z",
    };
    daemon.emitEvent({
      event: "autorun_state_changed",
      data: {
        workspace_id: "ws_m2",
        workflow_name: "ops_patrol",
        state: resumedState,
      },
    });
    expect(store.workflows.items()[0]?.autorun_state?.suspended).toBe(false);
    const dirty = store.consumeBackgroundDirtyFlags();
    expect(dirty.schedules).toBe(true);
    expect(dirty.overviewProblems).toBe(true);
    expect(dirty.overviewSince).toBe(true);
  } finally {
    store.dispose();
  }
});

test("workbenchStore handles expired approvals, rearmed human inputs, and overview/dialog intents", async () => {
  const prevLang = getLangPref();
  const prevVisit = getLastOverviewVisitAt();
  let fakeNow = Date.parse("2026-12-09T08:00:00.000Z");
  const { daemon, host, store } = makeTestStore({
    namespace: "intents_m3_m4:",
    now: () => fakeNow,
  });

  try {
    setLangPref("en");
    await store.boot();

    // 1. Approval expiration helper & store SSE human input / recovered event
    const expPlan = planApprovalExpiredNotification(
      {
        approval_id: "apr_exp_1",
        workflow_name: "deploy_prod",
        tool_name: "k8s.rollout",
        status: "expired",
        decided_by: "system:timeout",
      },
      { mode: "enabled", onFailure: true, onApproval: true },
      [{ name: "deploy_prod", title: "Deploy Prod" }],
    );
    expect(expPlan?.id).toBe("apr-expired:apr_exp_1");

    const hiReq: HumanInputRequestRecord = {
      request_id: "hi_rearmed_1",
      trace_id: "trc_rearmed_1",
      session_id: "sess_rearmed_1",
      workspace_id: "starter",
      workflow_name: "deploy_prod",
      step_id: "confirm",
      form_schema: { type: "object", properties: {} },
      created_at: "2026-12-09T10:00:00Z",
      expires_at: "2026-12-10T10:00:00Z",
    };
    daemon.emitEvent({
      event: "human_input_requested",
      data: { ...hiReq, rearmed: true },
    });
    expect(store.runs.humanInputs().some((h) => h.request_id === "hi_rearmed_1")).toBe(true);

    // Non-rearmed approval fires FakeDesktopHostAdapter notification
    const aprReq: ApprovalRequestRecord = {
      approval_id: "apr_host_1",
      trace_id: "trc_host_1",
      session_id: "sess_host_1",
      workspace_id: "starter",
      workflow_name: "deploy_prod",
      step_id: "gate",
      tool_name: "k8s.rollout",
      arguments: {},
      status: "pending",
      created_at: "2026-12-09T10:01:00Z",
      expires_at: "2026-12-10T10:01:00Z",
    };
    daemon.emitEvent({ event: "approval_requested", data: { approval: aprReq } });
    expect(host.notifications.some((n) => n.id === "trace:trc_host_1")).toBe(true);

    store.consumeBackgroundDirtyFlags();
    store.shell.hideMainWindowToTray();
    daemon.emitEvent({
      event: "run_recovered",
      data: {
        trace_id: "trc_rearmed_1",
        workspace_id: "starter",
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
    const dirty = store.consumeBackgroundDirtyFlags();
    expect(dirty.sessions).toBe(true);
    expect(dirty.overviewSince).toBe(true);
    expect(dirty.watchedTrace).toBe(true);

    // 2. Visit baseline advances when leaving Overview or hiding while on Overview
    store.shell.revealMainWindow();
    const fixedBaseline = "2026-12-09T08:00:00.000Z";
    setLastOverviewVisitAt(fixedBaseline);
    store.shell.selectSection("overview");
    expect(getLastOverviewVisitAt()).toBe(fixedBaseline);

    fakeNow = Date.parse("2026-12-09T08:10:00.000Z");
    store.shell.selectSection("sessions");
    expect(getLastOverviewVisitAt()).toBe("2026-12-09T08:10:00.000Z");

    const secondBaseline = "2026-12-09T09:00:00.000Z";
    setLastOverviewVisitAt(secondBaseline);
    store.shell.selectSection("overview");
    fakeNow = Date.parse("2026-12-09T09:05:00.000Z");
    store.shell.hideMainWindowToTray();
    expect(getLastOverviewVisitAt()).toBe("2026-12-09T09:05:00.000Z");

    store.shell.openOverviewProblems();
    expect(store.shell.activeSection()).toBe("overview");
    expect(store.catalog.overviewFocusTarget()).toBe("problems");

    // 3. Evolve & Revisions dialog intents + close reset
    store.evolution.openEvolveDialog({
      workflowName: "after_sale_qa",
      seedRunId: "trc_seed_1",
      feedbackId: "fb_1",
      gapQuery: "refund sla",
      requirement: "Fix SLA citation",
    });
    expect(store.evolution.evolveDialogOpen()).toBe(true);
    expect(store.evolution.evolveLaunchIntent()?.workflowName).toBe("after_sale_qa");
    expect(store.evolution.evolveLaunchIntent()?.seedRunId).toBe("trc_seed_1");
    store.evolution.closeEvolveDialog();
    expect(store.evolution.evolveDialogOpen()).toBe(false);

    store.evolution.openRevisionsDialog({ workflowName: "after_sale_qa" });
    expect(store.evolution.revisionsDialogOpen()).toBe(true);
    expect(store.evolution.revisionsLaunchIntent()?.workflowName).toBe("after_sale_qa");
    store.evolution.closeRevisionsDialog();
    expect(store.evolution.revisionsDialogOpen()).toBe(false);
    expect(store.evolution.selectedRevisionDetail()).toBeNull();
    expect(store.evolution.stagedRevertCandidate()).toBeNull();
  } finally {
    setLangPref(prevLang);
    setLastOverviewVisitAt(prevVisit);
    store.dispose();
  }
});
