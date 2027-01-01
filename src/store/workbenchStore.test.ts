import { expect, test } from "nsh/test";
import { getLangPref, setLangPref } from "../lib/i18n";
import {
  flushPreferencesSave,
  getLastOverviewVisitAt,
  getUiDensity,
  isCustomizeTabActive,
  setCustomizeTabActive,
  setLastOverviewVisitAt,
  setUiDensity,
} from "../lib/preferences";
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
import { createWorkbenchStore, isToastSuppressedByStore } from "./workbenchStore";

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

test("panels handlePanelUpdated fetches snapshot (not reload), enforces (epoch, revision) monotonicity, skips mounted VMs on refresh, and runs nav commands", async () => {
  const { daemon, host, store } = makeTestStore({ namespace: "panels_nav:" });
  daemon.preferences = {
    active_workspace_id: "starter",
    panel_column_open: true,
    detached_panels: [],
  };
  daemon.preferencesExists = true;
  daemon.seedWorkspace({ id: "ws_other", name: "Other WS" });
  daemon.seedWorkflow("ws_other", {
    name: "ops_flow",
    title: "Ops Flow",
    file_name: "ops_flow.md",
    raw_markdown: "---\nname: ops_flow\n---\nOps\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedRunDetail({
    run: {
      trace_id: "trc_nav_1",
      session_id: "sess_nav_1",
      workspace_id: "ws_other",
      workspace_name: "Other WS",
      workflow_name: "ops_flow",
      source: "studio",
      status: "completed",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 10,
      started_at: "2026-12-09T10:00:00Z",
      finished_at: "2026-12-09T10:00:01Z",
    },
    steps: [],
    approvals: [],
    child_runs: [],
    sibling_runs: [],
  });

  daemon.seedPanel(
    "starter",
    {
      name: "companion",
      file_name: "companion.panel.tsx",
      title: "Companion",
      icon: "panel-right",
      order: 0,
      connections: [],
      allowed_hosts: [],
      diagnostics: [],
      has_errors: false,
      mounted: true,
    },
    undefined,
    {
      panel_name: "companion",
      epoch: 2,
      revision: 1,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [],
    },
  );
  daemon.seedPanel(
    "ws_other",
    {
      name: "detached_ops",
      file_name: "detached_ops.panel.tsx",
      title: "Detached Ops",
      icon: "panel-right",
      order: 0,
      connections: [],
      allowed_hosts: [],
      diagnostics: [],
      has_errors: false,
      mounted: true,
    },
    undefined,
    {
      panel_name: "detached_ops",
      epoch: 1,
      revision: 1,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [],
    },
  );

  try {
    await store.boot();
    await store.panels.mount("companion", "starter");
    expect(store.panels.panelSnapshot("companion", "starter")?.revision).toBe(1);

    const reloadCountBefore = daemon.calls.filter((c) => c.route === "panels.reload").length;
    const snapCountBefore = daemon.calls.filter((c) => c.route === "panels.snapshot").length;

    // 1. SSE panel_updated triggers panels.snapshot (NOT panels.reload) and runs open_url validation
    daemon.panelSnapshotsByKey.set("starter::companion", {
      panel_name: "companion",
      epoch: 2,
      revision: 2,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [
        { kind: "open_url", url: "https://example.com/docs" },
        { kind: "open_url", url: "javascript:alert(1)" },
      ],
    });
    daemon.emitEvent({
      event: "panel_updated",
      data: { workspace_id: "starter", panel_name: "companion", revision: 2 },
    });
    await wait(30);

    expect(daemon.calls.filter((c) => c.route === "panels.snapshot").length).toBe(snapCountBefore + 1);
    expect(daemon.calls.filter((c) => c.route === "panels.reload").length).toBe(reloadCountBefore);
    expect(store.panels.panelSnapshot("companion", "starter")?.revision).toBe(2);
    expect(host.openedUrls).toEqual(["https://example.com/docs"]);

    // 2. Monotonicity: stale lower-epoch or lower-revision snapshots are dropped without executing nav_commands
    daemon.panelSnapshotsByKey.set("starter::companion", {
      panel_name: "companion",
      epoch: 1,
      revision: 99,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [{ kind: "open_url", url: "https://stale-epoch.example.com" }],
    });
    daemon.emitEvent({
      event: "panel_updated",
      data: { workspace_id: "starter", panel_name: "companion", revision: 99 },
    });
    await wait(30);
    expect(store.panels.panelSnapshot("companion", "starter")?.epoch).toBe(2);
    expect(store.panels.panelSnapshot("companion", "starter")?.revision).toBe(2);
    expect(host.openedUrls).toEqual(["https://example.com/docs"]);

    daemon.panelSnapshotsByKey.set("starter::companion", {
      panel_name: "companion",
      epoch: 2,
      revision: 1,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [{ kind: "open_url", url: "https://stale-rev.example.com" }],
    });
    await store.panels.fetchSnapshot("companion", "starter");
    expect(store.panels.panelSnapshot("companion", "starter")?.revision).toBe(2);
    expect(host.openedUrls).toEqual(["https://example.com/docs"]);

    // 3. reloadAffectedSnapshots skips mounted panels with cached snapshot, reloads unmounted panels
    await store.panels.refresh("starter", { reloadAffectedSnapshots: true });
    expect(daemon.calls.filter((c) => c.route === "panels.reload").length).toBe(reloadCountBefore);

    const existingList = daemon.panelsByWs.get("starter") ?? [];
    daemon.panelsByWs.set(
      "starter",
      existingList.map((p) => (p.name === "companion" ? { ...p, mounted: false } : p)),
    );
    daemon.panelSnapshotsByKey.set("starter::companion", {
      panel_name: "companion",
      epoch: 3,
      revision: 1,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [],
    });
    await store.panels.refresh("starter", { reloadAffectedSnapshots: true });
    expect(daemon.calls.filter((c) => c.route === "panels.reload").length).toBe(reloadCountBefore + 1);

    // 4. Detached cross-workspace panel nav commands reveal hidden main window and pass workspaceId
    await store.panels.detach("detached_ops", "ws_other");
    store.shell.hideMainWindowToTray();
    expect(store.shell.isWindowVisible()).toBe(false);

    daemon.panelSnapshotsByKey.set("ws_other::detached_ops", {
      panel_name: "detached_ops",
      epoch: 1,
      revision: 2,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [{ kind: "open_workflow", workflow_name: "ops_flow" }],
    });
    daemon.emitEvent({
      event: "panel_updated",
      data: { workspace_id: "ws_other", panel_name: "detached_ops", revision: 2 },
    });
    await wait(60);

    expect(store.shell.isWindowVisible()).toBe(true);
    expect(host.focusedWindows).toContain("main");
    expect(store.workspaces.activeWorkspaceId()).toBe("ws_other");
    expect(store.shell.activeSection()).toBe("workflows");
    expect(store.workflows.selectedWorkflowName()).toBe("ops_flow");

    // 5. open_run also reveals hidden main window and opens run detail
    store.shell.hideMainWindowToTray();
    daemon.panelSnapshotsByKey.set("ws_other::detached_ops", {
      panel_name: "detached_ops",
      epoch: 1,
      revision: 3,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [{ kind: "open_run", trace_id: "trc_nav_1" }],
    });
    daemon.emitEvent({
      event: "panel_updated",
      data: { workspace_id: "ws_other", panel_name: "detached_ops", revision: 3 },
    });
    await wait(60);

    expect(store.shell.isWindowVisible()).toBe(true);
    expect(store.shell.activeSection()).toBe("sessions");
    expect(store.runs.selectedTraceId()).toBe("trc_nav_1");
  } finally {
    store.dispose();
  }
});

test("cross-workspace candidate_promoted isolation and stale workspace refresh* switch guards", async () => {
  const { daemon, store } = makeTestStore({ namespace: "ws_iso_promote:" });
  daemon.preferences = {
    active_workspace_id: "starter",
    panel_column_open: true,
    detached_panels: [],
  };
  daemon.preferencesExists = true;
  daemon.seedWorkspace({ id: "ws_other", name: "Other WS" });
  daemon.seedWorkflow("starter", {
    name: "starter_wf",
    file_name: "starter_wf.md",
    raw_markdown: "---\nname: starter_wf\n---\nStarter\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedWorkflow("ws_other", {
    name: "other_wf",
    file_name: "other_wf.md",
    raw_markdown: "---\nname: other_wf\n---\nOther\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedTools("starter", {
    tools: [
      {
        name: "starter_tool",
        description: "starter",
        source: "bash",
        parameters: { type: "object", properties: {} },
        require_approval: false,
        side_effect: false,
        timeout_ms: 5000,
        max_output_chars: 16000,
      },
    ],
  });
  daemon.seedTools("ws_other", {
    tools: [
      {
        name: "other_tool",
        description: "other",
        source: "bash",
        parameters: { type: "object", properties: {} },
        require_approval: false,
        side_effect: false,
        timeout_ms: 5000,
        max_output_chars: 16000,
      },
    ],
  });
  daemon.seedConnections("starter", {
    connections: [{ name: "starter_conn", kind: "http", access: "read", base_url: "https://a.test" }],
    diagnostics: [],
    files: ["config/connections.yaml"],
    raw_yaml: "",
  });
  daemon.seedConnections("ws_other", {
    connections: [{ name: "other_conn", kind: "http", access: "read", base_url: "https://b.test" }],
    diagnostics: [],
    files: ["config/connections.yaml"],
    raw_yaml: "",
  });
  daemon.testsByWs.set("starter", {
    suites: [{ workflow: "starter_wf", file_name: "starter_wf.test.yaml", cases: [] }],
    diagnostics: [],
  });
  daemon.testsByWs.set("ws_other", {
    suites: [{ workflow: "other_wf", file_name: "other_wf.test.yaml", cases: [] }],
    diagnostics: [],
  });
  daemon.seedEvalSuite("starter", { workflow: "starter_wf", file_name: "starter_wf.eval.yaml", concurrency: 1, cases: [] });
  daemon.seedEvalSuite("ws_other", { workflow: "other_wf", file_name: "other_wf.eval.yaml", concurrency: 1, cases: [] });
  daemon.schedulesByWs.set("starter", [
    {
      kind: "workflow",
      workspace_id: "starter",
      workspace_name: "Starter Workspace",
      workflow_name: "starter_wf",
      expression: "every 5m",
      enabled: true,
    },
  ]);
  daemon.schedulesByWs.set("ws_other", [
    {
      kind: "workflow",
      workspace_id: "ws_other",
      workspace_name: "Other WS",
      workflow_name: "other_wf",
      expression: "every 5m",
      enabled: true,
    },
  ]);

  try {
    await store.boot();
    expect(store.workflows.items().map((w) => w.name)).toEqual(["starter_wf"]);
    expect(store.catalog.tools().map((t) => t.name)).toEqual(["starter_tool"]);

    const problemsBefore = daemon.calls.filter((c) => c.route === "system.overviewProblems").length;
    const statsBefore = daemon.calls.filter((c) => c.route === "system.stats").length;
    const wfCallsBefore = daemon.calls.filter((c) => c.route === "workflows.list").length;

    // 1. Background workspace candidate_promoted only refreshes global stats/overviewProblems
    daemon.emitEvent({
      event: "approval_resolved",
      data: {
        approval: {
          approval_id: "apr_cand_other",
          trace_id: "trc_cand_other",
          session_id: "sess_cand_other",
          workspace_id: "ws_other",
          workflow_name: "other_wf",
          step_id: "promote",
          tool_name: "candidate.promote",
          arguments: {},
          status: "approved",
          created_at: "2026-12-09T10:00:00Z",
          expires_at: "2026-12-09T11:00:00Z",
        },
      },
    });
    await wait(40);

    expect(store.workflows.items().map((w) => w.name)).toEqual(["starter_wf"]);
    expect(store.catalog.tools().map((t) => t.name)).toEqual(["starter_tool"]);
    expect(store.catalog.connections().map((c) => c.name)).toEqual(["starter_conn"]);
    expect(store.quality.testSuites().map((s) => s.workflow)).toEqual(["starter_wf"]);
    expect(store.quality.evalSuites().map((s) => s.workflow)).toEqual(["starter_wf"]);
    expect(store.catalog.schedules().map((s) => s.workflow_name)).toEqual(["starter_wf"]);
    expect(daemon.calls.filter((c) => c.route === "workflows.list").length).toBe(wfCallsBefore);
    expect(daemon.calls.filter((c) => c.route === "system.overviewProblems").length).toBeGreaterThan(problemsBefore);
    expect(daemon.calls.filter((c) => c.route === "system.stats").length).toBeGreaterThan(statsBefore);

    // 2. Slow in-flight workspace-scoped refreshes from ws_other do not overwrite active starter after workspace switch
    let resolveDelayedWf!: () => void;
    let resolveDelayedTools!: () => void;
    daemon.onRoute("workflows.list", async (req, fallback) => {
      if (req.workspaceId === "ws_other") {
        await new Promise<void>((r) => {
          resolveDelayedWf = r;
        });
      }
      return fallback();
    });
    daemon.onRoute("tools.overview", async (req, fallback) => {
      if (req.workspaceId === "ws_other") {
        await new Promise<void>((r) => {
          resolveDelayedTools = r;
        });
      }
      return fallback();
    });

    const switchToOther = store.workspaces.select("ws_other");
    await wait(10);
    // Switch back to starter while ws_other's workflows.list and tools.overview are still in flight
    await store.workspaces.select("starter");
    expect(store.workspaces.activeWorkspaceId()).toBe("starter");
    expect(store.workflows.items().map((w) => w.name)).toEqual(["starter_wf"]);
    expect(store.catalog.tools().map((t) => t.name)).toEqual(["starter_tool"]);

    resolveDelayedWf();
    resolveDelayedTools();
    await switchToOther;
    await wait(20);

    expect(store.workflows.items().map((w) => w.name)).toEqual(["starter_wf"]);
    expect(store.catalog.tools().map((t) => t.name)).toEqual(["starter_tool"]);
  } finally {
    store.dispose();
  }
});

test("validateWorkflowDraft guards out-of-order responses, closed editor, and updateActiveState=false", async () => {
  const { daemon, store } = makeTestStore({ namespace: "val_seq:" });
  daemon.preferences = {
    active_workspace_id: "starter",
    panel_column_open: true,
    detached_panels: [],
  };
  daemon.preferencesExists = true;
  daemon.seedWorkflow("starter", {
    name: "wf_a",
    file_name: "wf_a.md",
    raw_markdown: "---\nname: wf_a\n---\nA\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedWorkflow("starter", {
    name: "wf_b",
    file_name: "wf_b.md",
    raw_markdown: "---\nname: wf_b\n---\nB\n",
    inputs: [],
    diagnostics: [],
  });

  try {
    await store.boot();
    await store.workflows.open("wf_a", "starter");

    let releaseSlow!: () => void;
    daemon.onRoute("workflows.validate", async (req) => {
      if (req.content === "slow_bad") {
        await new Promise<void>((r) => {
          releaseSlow = r;
        });
        return {
          workflow: {
            name: req.name ?? "wf_a",
            file_name: "wf_a.md",
            raw_markdown: req.content,
            inputs: [],
            diagnostics: [
              {
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
                severity: "error",
                code: "SLOW_ERR",
                message: "stale bad",
              },
            ],
          },
        };
      }
      if (req.content === "tpl_bad") {
        return {
          workflow: {
            name: req.name ?? "tpl_slug",
            file_name: "tpl_slug.md",
            raw_markdown: req.content,
            inputs: [],
            diagnostics: [
              {
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
                severity: "error",
                code: "TPL_ERR",
                message: "template err",
              },
            ],
          },
        };
      }
      return {
        workflow: {
          name: req.name ?? "wf_a",
          file_name: "wf_a.md",
          raw_markdown: req.content,
          inputs: [],
          diagnostics: [],
        },
      };
    });

    // 1. Out-of-order response is dropped when a newer validateDraft ran
    const slowProm = store.workflows.validateDraft("slow_bad", "wf_a");
    await store.workflows.validateDraft("fast_good", "wf_a");
    expect(store.workflows.diagnostics()).toEqual([]);
    releaseSlow();
    await slowProm;
    expect(store.workflows.diagnostics()).toEqual([]);

    // 2. Closed editor drops pending validateDraft diagnostics
    const closedProm = store.workflows.validateDraft("slow_bad", "wf_a");
    store.workflows.closeEditor();
    releaseSlow();
    await closedProm;
    expect(store.workflows.isEditorOpen()).toBe(false);
    expect(store.workflows.diagnostics()).toEqual([]);

    // 3. updateActiveState=false returns diagnostics without mutating active editor diagnostics
    await store.workflows.open("wf_a", "starter");
    const tplRes = await store.workflows.validateDraft("tpl_bad", "tpl_slug", "starter", {
      updateActiveState: false,
    });
    expect(tplRes.diagnostics.map((d) => d.code)).toEqual(["TPL_ERR"]);
    expect(store.workflows.diagnostics()).toEqual([]);
    expect(store.workflows.selectedWorkflow()?.name).toBe("wf_a");
  } finally {
    store.dispose();
  }
});

test("tray workspace_changed isolates background workspaces, refreshes detached panels, and syncs workspaceAll on reopen", async () => {
  const { daemon, store } = makeTestStore({ namespace: "tray_ws_all:" });
  daemon.preferences = {
    active_workspace_id: "starter",
    panel_column_open: true,
    detached_panels: [],
  };
  daemon.preferencesExists = true;
  daemon.seedWorkspace({ id: "ws_other", name: "Other WS" });
  daemon.seedWorkflow("starter", {
    name: "active_wf",
    file_name: "active_wf.md",
    raw_markdown: "---\nname: active_wf\n---\nActive\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedPanel(
    "starter",
    {
      name: "docked_panel",
      file_name: "docked_panel.panel.tsx",
      title: "Docked",
      icon: "panel-right",
      order: 0,
      connections: [],
      allowed_hosts: [],
      diagnostics: [],
      has_errors: false,
      mounted: false,
    },
  );
  daemon.seedPanel(
    "ws_other",
    {
      name: "detached_other",
      file_name: "detached_other.panel.tsx",
      title: "Detached Other",
      icon: "panel-right",
      order: 0,
      connections: [],
      allowed_hosts: [],
      diagnostics: [],
      has_errors: false,
      mounted: true,
    },
    undefined,
    {
      panel_name: "detached_other",
      epoch: 1,
      revision: 1,
      mounted: true,
      paused: false,
      root: null,
      logs: [],
      nav_commands: [],
    },
  );

  try {
    await store.boot();
    await store.workflows.open("active_wf", "starter");
    await store.panels.detach("detached_other", "ws_other");
    // Mark detached panel unmounted on disk so workspace_changed reloads it while main window is hidden
    daemon.panelsByWs.set("ws_other", [
      {
        name: "detached_other",
        file_name: "detached_other.panel.tsx",
        title: "Detached Other",
        icon: "panel-right",
        order: 0,
        connections: [],
        allowed_hosts: [],
        diagnostics: [],
        has_errors: false,
        mounted: false,
      },
    ]);
    store.consumeBackgroundDirtyFlags();

    store.shell.hideMainWindowToTray();
    const reloadsBefore = daemon.calls.filter(
      (c) => c.route === "panels.reload" && (c.req as { workspaceId: string }).workspaceId === "ws_other",
    ).length;

    // Inactive workspace_changed while hidden refreshes its detached panel and only dirties global stats/overviewProblems
    daemon.emitEvent({ event: "workspace_changed", data: { workspace_id: "ws_other" } });
    await wait(350);

    const reloadsAfterOther = daemon.calls.filter(
      (c) => c.route === "panels.reload" && (c.req as { workspaceId: string }).workspaceId === "ws_other",
    ).length;
    expect(reloadsAfterOther).toBe(reloadsBefore + 1);

    const dirtyAfterOther = store.consumeBackgroundDirtyFlags();
    expect(dirtyAfterOther.stats).toBe(true);
    expect(dirtyAfterOther.overviewProblems).toBe(true);
    expect(dirtyAfterOther.workspaceAll).toBe(false);
    expect(dirtyAfterOther.workflows).toBe(false);
    expect(dirtyAfterOther.tools).toBe(false);

    // Active workspace_changed while hidden marks workspaceAll=true
    daemon.emitEvent({ event: "workspace_changed", data: { workspace_id: "starter" } });
    await wait(350);
    expect(store.consumeBackgroundDirtyFlags().workspaceAll).toBe(true);

    // Re-emit active workspace_changed and revealMainWindow -> syncAfterWindowReopen refreshes diagnostics + panels.reload
    daemon.emitEvent({ event: "workspace_changed", data: { workspace_id: "starter" } });
    await wait(350);
    const wfGetBefore = daemon.calls.filter(
      (c) =>
        c.route === "workflows.get" &&
        (c.req as { workspaceId: string; name: string }).workspaceId === "starter" &&
        (c.req as { name: string }).name === "active_wf",
    ).length;
    const starterReloadBefore = daemon.calls.filter(
      (c) => c.route === "panels.reload" && (c.req as { workspaceId: string }).workspaceId === "starter",
    ).length;

    store.shell.revealMainWindow();
    await wait(60);

    const wfGetAfter = daemon.calls.filter(
      (c) =>
        c.route === "workflows.get" &&
        (c.req as { workspaceId: string; name: string }).workspaceId === "starter" &&
        (c.req as { name: string }).name === "active_wf",
    ).length;
    const starterReloadAfter = daemon.calls.filter(
      (c) => c.route === "panels.reload" && (c.req as { workspaceId: string }).workspaceId === "starter",
    ).length;

    expect(wfGetAfter).toBeGreaterThan(wfGetBefore);
    expect(starterReloadAfter).toBeGreaterThan(starterReloadBefore);
  } finally {
    store.dispose();
  }
});

test("dispose() preserves newer store preferencesFileSaver, restores previous saver, and clears toast suppression without cross-instance leaks", async () => {
  const prevDensity = getUiDensity();
  const a = makeTestStore({ namespace: "prefs_a:" });
  const b = makeTestStore({ namespace: "prefs_b:" });
  try {
    await a.store.boot();
    await b.store.boot();

    // Toast suppression tracks per-store instances and cleans up on dispose()
    expect(isToastSuppressedByStore()).toBe(false);
    a.store.shell.hideMainWindowToTray();
    expect(isToastSuppressedByStore()).toBe(true);
    b.store.shell.hideMainWindowToTray();
    a.store.dispose();
    // B is still hidden, so suppression remains active until B reveals or disposes
    expect(isToastSuppressedByStore()).toBe(true);
    b.store.shell.revealMainWindow();
    expect(isToastSuppressedByStore()).toBe(false);

    // Re-hide B and dispose B -> suppression clears cleanly
    b.store.shell.hideMainWindowToTray();
    expect(isToastSuppressedByStore()).toBe(true);
    b.store.dispose();
    expect(isToastSuppressedByStore()).toBe(false);

    // Preferences saver stack test on fresh instances
    const d = makeTestStore({ namespace: "prefs_d:" });
    const e = makeTestStore({ namespace: "prefs_e:" });
    try {
      await d.store.boot();
      await e.store.boot();

      const dCallsBefore = d.daemon.calls.filter((c) => c.route === "system.preferencesSave").length;
      const eCallsBefore = e.daemon.calls.filter((c) => c.route === "system.preferencesSave").length;

      // Disposing D must not clobber E's active preferencesFileSaver
      d.store.dispose();
      setUiDensity(prevDensity === "compact" ? "comfortable" : "compact");
      await flushPreferencesSave();

      expect(d.daemon.calls.filter((c) => c.route === "system.preferencesSave").length).toBe(dCallsBefore);
      expect(e.daemon.calls.filter((c) => c.route === "system.preferencesSave").length).toBe(eCallsBefore + 1);

      // Creating F and disposing F restores E's saver on the stack
      const f = makeTestStore({ namespace: "prefs_f:" });
      await f.store.boot();
      f.store.dispose();
      setUiDensity(prevDensity);
      await flushPreferencesSave();
      expect(e.daemon.calls.filter((c) => c.route === "system.preferencesSave").length).toBe(eCallsBefore + 2);
    } finally {
      d.store.dispose();
      e.store.dispose();
    }
  } finally {
    setUiDensity(prevDensity);
    a.store.dispose();
    b.store.dispose();
  }
});

test("workbenchStore routes marklet:// deep links and manages store.widgets state and reloads", async () => {
  const { daemon, host, store } = makeTestStore({ namespace: "widgets_store_1:" });
  daemon.seedWorkspace({ id: "ws_ops", name: "Ops Team" });
  daemon.seedWorkflow("starter", {
    name: "after_sale_qa",
    title: "After Sale QA",
    file_name: "after_sale_qa.md",
    raw_markdown: "---\nname: after_sale_qa\nsteps: []\n---\n",
    inputs: [],
    diagnostics: [],
  });
  daemon.seedRunDetail({
    run: {
      trace_id: "trc_404_check",
      session_id: "sess_1",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "after_sale_qa",
      source: "studio",
      status: "completed",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 10,
      started_at: "2027-01-01T00:00:00Z",
      finished_at: "2027-01-01T00:00:01Z",
    },
    steps: [],
    approvals: [],
    sibling_runs: [],
  });
  daemon.seedPanel("ws_ops", {
    name: "ops_board",
    file_name: "ops_board.tsx",
    title: "Ops Board",
    icon: "activity",
    order: 1,
    default_width: 340,
    connections: [],
    allowed_hosts: [],
    diagnostics: [],
    has_errors: false,
    mounted: false,
  });
  daemon.seedWidgetCard({
    workspaceId: "ws_ops",
    workspaceName: "Ops Team",
    widgetId: "ops-health",
    compositeId: "ws_ops:ops-health",
    spec: {
      template: "status",
      title: "Ops Health",
      refreshWorkflow: { name: "after_sale_qa", input: {} },
      statuses: [{ label: "API", state: "ok", detail: "Healthy" }],
    },
    staleAfterMs: 300_000,
    createdAt: new Date().toISOString(),
    updatedAt: new Date().toISOString(),
  });

  try {
    await store.boot();
    expect(store.widgets.cards().length).toBe(1);
    expect(store.widgets.cards()[0].compositeId).toBe("ws_ops:ops-health");

    // 1. url_open -> overview with workspace switch + focus target
    host.emit({ kind: "url_open", url: "marklet://overview?workspace=ws_ops&focus=needs-me" });
    await wait(40);
    expect(store.workspaces.activeWorkspaceId()).toBe("ws_ops");
    expect(store.shell.activeSection()).toBe("overview");
    expect(store.catalog.overviewFocusTarget()).toBe("needs-me");

    // 2. url_open -> panel, workflows, runs, and settings/customize
    host.emit({ kind: "url_open", url: "marklet://panels/ops_board?workspace=ws_ops" });
    await wait(40);
    expect(store.panels.activePanelName()).toBe("ops_board");

    host.emit({ kind: "url_open", url: "marklet://workflows/after_sale_qa?workspace=starter" });
    await wait(40);
    expect(store.shell.activeSection()).toBe("workflows");

    host.emit({ kind: "url_open", url: "marklet://runs/trc_404_check?workspace=starter" });
    await wait(40);
    expect(store.shell.activeSection()).toBe("sessions");

    host.emit({ kind: "url_open", url: "marklet://settings/customize" });
    await wait(40);
    expect(store.shell.activeSection()).toBe("settings");
    expect(isCustomizeTabActive()).toBe(true);

    // 3. widget_updated SSE refreshes card list; reloadTimeline, refreshCard, and removeCard call daemon + native reloadWidgets
    const reloadBefore = daemon.reloadWidgetsCalls;
    await store.widgets.reloadTimeline(false);
    expect(daemon.reloadWidgetsCalls).toBe(reloadBefore + 1);
    expect(daemon.calls.some((c) => c.route === "widgets.reload")).toBe(true);

    await store.widgets.refreshCard("ws_ops", "ops-health");
    expect(daemon.reloadWidgetsCalls).toBe(reloadBefore + 2);
    expect(daemon.calls.some((c) => c.route === "widgets.refreshCard")).toBe(true);

    daemon.seedWidgetCard({
      workspaceId: "starter",
      workspaceName: "Starter",
      widgetId: "daily-brief",
      compositeId: "starter:daily-brief",
      spec: { template: "text", title: "Daily Brief", summary: "All good" },
      createdAt: new Date().toISOString(),
      updatedAt: new Date().toISOString(),
    });
    daemon.emitEvent({
      event: "widget_updated",
      data: { workspace_id: "starter", widget_id: "daily-brief" },
    });
    await wait(30);
    expect(store.widgets.cards().some((c) => c.compositeId === "starter:daily-brief")).toBe(true);

    await store.widgets.removeCard("ws_ops", "ops-health");
    expect(store.widgets.cards().some((c) => c.compositeId === "ws_ops:ops-health")).toBe(false);
    expect(daemon.reloadWidgetsCalls).toBe(reloadBefore + 3);
  } finally {
    setCustomizeTabActive(false);
    store.dispose();
  }
});
