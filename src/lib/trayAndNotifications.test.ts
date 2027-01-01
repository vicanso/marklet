import { expect, test } from "nsh/test";
import type { MenuItem } from "nsh/desktop";
import { computeEffectiveRunMetrics } from "../components/RunExecutionView";
import { getLangPref, setLangPref } from "../lib/i18n";
import { parseMarkletDeepLink, parseQuickTriggerUrl } from "../lib/quickTriggerUrl";
import { isValidShortcutChord } from "../pages/settings/GeneralAndCustomizeTabs";
import { cleanSingleLinePreview, formatCompactTokens, formatExternalActorLabel, formatIntComma, formatTokenUsageParts, isExternalActor, localizeOriginKind, resolveWorkspaceName } from "../lib/statusFormat";
import { formatLocalClock } from "../lib/time";
import { planApprovalNotification, planFailureNotification, planHumanInputNotification, shouldNotifyFailedRun } from "../lib/systemNotifications";
import { buildTrayDescriptor, TRAY_CRASHED_SERVICE_TTL_MS, TRAY_RECENT_RUN_MAX_AGE_MS, type TrayMenuCallbacks } from "../lib/trayMenu";
import type { RunDetail, RunRecord } from "../store/types";

test("formatIntComma, formatTokenUsageParts, and computeEffectiveRunMetrics format comma tokens and input/output breakdown", () => {
  expect(formatIntComma(0)).toBe("0");
  expect(formatIntComma(733)).toBe("733");
  expect(formatIntComma(351915)).toBe("351,915");
  expect(formatCompactTokens(3450)).toBe("3,450");
  expect(formatCompactTokens(12500)).toBe("12.5K");

  const parts = formatTokenUsageParts({
    total_tokens: 351915,
    prompt_tokens: 342000,
    completion_tokens: 9915,
    cached_prompt_tokens: 239360,
    reasoning_tokens: 733,
    estimated: false,
  });
  expect(parts[0]).toBe("351,915 tokens");
  expect(parts[1] === "in 342,000 / out 9,915" || parts[1] === "输入 342,000 / 输出 9,915").toBe(
    true,
  );
  expect(parts[2] === "cached 239,360" || parts[2] === "缓存 239,360").toBe(true);
  expect(parts[3] === "reasoning 733" || parts[3] === "推理 733").toBe(true);

  expect(cleanSingleLinePreview("## Summary\n`check` **ok**")).toBe("Summary check ok");
  expect(
    cleanSingleLinePreview(
      "ERROR: Error: kv_invalid_ttl: duration `45d` exceeds maximum allowed 2592000000ms",
    ),
  ).toBe("ERROR: Error: kv_invalid_ttl: duration 45d exceeds maximum allowed 2592000000ms");
  expect(
    cleanSingleLinePreview("_italic_ and __bold__ keep trace_id, global.__marklet_kv_set, and `__init__`"),
  ).toBe("italic and bold keep trace_id, global.__marklet_kv_set, and __init__");
  expect(localizeOriginKind("schedule", { kind: "schedule" }).length).toBeGreaterThan(0);
  expect(formatLocalClock("2026-12-03T13:34:05Z", true)).toMatch(/^\d{2}:\d{2}:\d{2}$/);

  const inProgressDetail: RunDetail = {
    run: {
      trace_id: "trc_live",
      session_id: "sess_live",
      workspace_id: "ws1",
      workspace_name: "Starter",
      workflow_name: "wf",
      source: "studio",
      status: "running",
      input_json: {},
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 0,
      started_at: new Date(Date.now() - 1500).toISOString(),
    },
    steps: [
      {
        id: 1,
        trace_id: "trc_live",
        step_id: "s1",
        step_index: 0,
        step_type: "llm",
        status: "completed",
        input_summary: "prompt",
        output_text: "reply",
        tool_calls: [],
        token_usage: {
          prompt_tokens: 1200,
          completion_tokens: 345,
          total_tokens: 1545,
          cached_prompt_tokens: 400,
          reasoning_tokens: 50,
          estimated: true,
        },
        latency_ms: 420,
        started_at: new Date().toISOString(),
      },
    ],
    approvals: [],
    sibling_runs: [],
  };
  const liveMetrics = computeEffectiveRunMetrics(inProgressDetail);
  expect(liveMetrics.latencyMs).toBe(420);
  expect(liveMetrics.totalTokens).toBe(1545);
  expect(liveMetrics.promptTokens).toBe(1200);
  expect(liveMetrics.completionTokens).toBe(345);
  expect(liveMetrics.cachedPromptTokens).toBe(400);
  expect(liveMetrics.reasoningTokens).toBe(50);
  expect(liveMetrics.estimated).toBe(true);
});
test("computeEffectiveRunMetrics rolls up subworkflow child tokens without double-counting workflow_tool children", () => {
  const mkDetail = (
    parentTokens: number,
    childSource: string,
    childTotal: number,
  ): RunDetail => ({
    run: {
      trace_id: "trc_parent",
      session_id: "sess_parent",
      workspace_id: "ws1",
      workspace_name: "Starter",
      workflow_name: "patrol_router",
      source: "schedule",
      status: "completed",
      input_json: {},
      total_tokens: {
        prompt_tokens: parentTokens > 0 ? parentTokens : 0,
        completion_tokens: 0,
        total_tokens: parentTokens,
      },
      latency_ms: 14741,
      started_at: new Date().toISOString(),
    },
    steps: [],
    approvals: [],
    sibling_runs: [],
    child_runs: [
      {
        trace_id: "trc_child",
        session_id: "sess_parent",
        workspace_id: "ws1",
        workspace_name: "Starter",
        workflow_name: "child_worker",
        source: childSource,
        parent_trace_id: "trc_parent",
        status: "completed",
        input_json: {},
        total_tokens: {
          prompt_tokens: 400,
          completion_tokens: childTotal - 400,
          total_tokens: childTotal,
        },
        latency_ms: 14669,
        started_at: new Date().toISOString(),
      },
    ],
  });

  const subwfMetrics = computeEffectiveRunMetrics(
    mkDetail(0, "subworkflow:patrol_router", 640),
  );
  expect(subwfMetrics.totalTokens).toBe(640);
  expect(subwfMetrics.promptTokens).toBe(400);
  expect(subwfMetrics.completionTokens).toBe(240);

  const wfToolMetrics = computeEffectiveRunMetrics(
    mkDetail(900, "workflow_tool:helper", 640),
  );
  expect(wfToolMetrics.totalTokens).toBe(900);
});
test("System Tray menu descriptor covers engine health, Needs attention, Quick Runs, and Recent Runs", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  const makeCallbacks = (): {
    cb: TrayMenuCallbacks;
    calls: string[];
  } => {
    const calls: string[] = [];
    return {
      calls,
      cb: {
        onShowWindow: () => calls.push("show"),
        onOpenOverview: () => calls.push("overview"),
        onOpenRunsList: () => calls.push("runs"),
        onOpenRunDetail: (traceId) => calls.push(`run:${traceId}`),
        onOpenEngineSettings: () => calls.push("engine"),
        onOpenBackgroundServices: () => calls.push("services"),
        onNewRun: () => calls.push("new-run"),
        onLaunchPreset: (p) => calls.push(`preset:${p.id}`),
        onQuit: () => calls.push("quit"),
      },
    };
  };

  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (MenuItem | null | undefined | false)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    const healthyDaemon = {
      status: "ok",
      version: "0.1.0",
      pid: 101,
      uptime_secs: 42,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 1,
      mcp_total: 1,
    };

    // 1. Healthy idle state -> no title text, disabled Engine status & empty Quick/Recent Run placeholders
    const idleRun = makeCallbacks();
    const idle = buildTrayDescriptor(
      {
        workspaceName: "Starter Workspace",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      idleRun.cb,
    );
    expect(idle.title).toBeUndefined();
    const idleRows = labelItems(idle.menu);
    expect(idleRows[0].label).toBe("Show Marklet Window");
    expect(idleRows[1].label).toBe("Engine Healthy · Starter Workspace");
    expect(idleRows[1].disabled).toBe(true);
    expect(idleRows.some((m) => m.label === "Quick Runs (No pinned presets)" && m.disabled)).toBe(true);
    expect(idleRows.some((m) => m.label === "Recent Runs (None yet)" && m.disabled)).toBe(true);

    // 2. Pending approval + human input + pinned preset + mixed sessions (`debug` filtered out)
    const activeRun = makeCallbacks();
    const active = buildTrayDescriptor(
      {
        workspaceName: "Starter Workspace",
        daemonHealth: { ...healthyDaemon, active_runs: 1, pending_approvals: 1 },
        bootError: null,
        runningCount: 1,
        serviceStatuses: [],
        pendingApprovals: [
          {
            approval_id: "apr_1",
            trace_id: "trc_apr",
            session_id: "sess_apr",
            workspace_id: "ws_1",
            workflow_name: "after_sale_qa",
            step_id: "handle_refund",
            tool_name: "crm.issue_refund",
            arguments: {},
            status: "pending",
            created_at: "2026-12-05T07:30:00Z",
            expires_at: "2026-12-05T08:30:00Z",
          },
        ],
        pendingHumanInputs: [
          {
            request_id: "req_1",
            trace_id: "trc_hi",
            session_id: "sess_hi",
            workspace_id: "ws_1",
            workflow_name: "net_support",
            step_id: "collect_confirm",
            form_schema: {},
            created_at: "2026-12-05T07:35:00Z",
            expires_at: "2026-12-05T08:35:00Z",
          },
        ],
        pinnedPresets: [
          {
            id: "pre_1",
            title: "Morning Triage",
            workflow: "net_support",
            input: { question: "status?" },
            pinned: true,
            createdAt: "2026-12-05T07:00:00Z",
          },
        ],
        sessions: [
          {
            session_id: "s_debug",
            latest_trace_id: "trc_debug",
            workspace_id: "ws_1",
            workspace_name: "Starter Workspace",
            workflow_name: "net_support",
            source: "debug",
            origin: { kind: "debug" },
            status: "completed",
            run_count: 1,
            pending_approvals: 0,
            input_preview: "",
            output_preview: "",
            total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
            latency_ms: 500,
            started_at: "2026-12-05T07:40:00Z",
            updated_at: "2026-12-05T07:40:00Z",
          },
          {
            session_id: "s_manual",
            latest_trace_id: "trc_manual",
            workspace_id: "ws_1",
            workspace_name: "Starter Workspace",
            workflow_name: "net_support",
            source: "studio",
            origin: { kind: "manual" },
            status: "completed",
            run_count: 1,
            pending_approvals: 0,
            input_preview: "check",
            output_preview: "ok",
            total_tokens: { prompt_tokens: 10, completion_tokens: 20, total_tokens: 30 },
            latency_ms: 2500,
            started_at: "2026-12-05T07:20:00Z",
            updated_at: "2026-12-05T07:20:02Z",
          },
        ],
        workflows: [
          {
            name: "net_support",
            title: "客服-智能答疑",
            file_name: "net_support.md",
            step_count: 3,
            error_count: 0,
            warning_count: 0,
            inputs: [],
          },
        ],
        nowMs: Date.parse("2026-12-05T07:45:00Z"),
      },
      activeRun.cb,
    );
    expect(active.title).toEqual([{ text: " 2 pending" }]);
    const activeRows = labelItems(active.menu);
    expect(activeRows.some((m) => m.label === "Needs Attention (2)" && m.disabled)).toBe(true);
    const hiRow = activeRows.find((m) =>
      m.label?.includes("Input needed: 客服-智能答疑 · collect_confirm"),
    );
    const aprRow = activeRows.find((m) =>
      m.label?.includes("Approve: crm.issue_refund (after_sale_qa)"),
    );
    expect(hiRow).toBeDefined();
    expect(aprRow).toBeDefined();
    hiRow!.onSelect?.();
    aprRow!.onSelect?.();

    const quickSub = activeRows.find((m) => m.label === "Quick Runs (1)")?.submenu;
    expect(quickSub?.length).toBe(1);
    const presetItem = labelItems(quickSub!)[0];
    expect(presetItem.label).toBe("Morning Triage (客服-智能答疑)");
    presetItem.onSelect?.();

    const recentSub = activeRows.find((m) => m.label === "Recent Runs")?.submenu;
    expect(recentSub).toBeDefined();
    const recentItems = labelItems(recentSub!);
    // Excluded debug run; kept manual run + View All Runs...
    expect(recentItems.length).toBe(2);
    expect(recentItems[0].label).toContain("客服-智能答疑 — Completed");
    recentItems[0].onSelect?.();
    expect(activeRun.calls).toEqual(["run:trc_hi", "run:trc_apr", "preset:pre_1", "run:trc_manual"]);

    // 3. Crashed background service vs abnormal daemon
    const crashedRun = makeCallbacks();
    const crashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "svc_1",
            name: "MCP Poller",
            enabled: true,
            state: "crashed",
            restart_count: 2,
            restart_policy: "on_failure",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      crashedRun.cb,
    );
    expect(crashed.title).toEqual([{ text: " Abnormal" }]);
    const crashedRow = labelItems(crashed.menu)[1];
    expect(crashedRow.label).toBe("Background Services: 1 crashed — Manage…");
    crashedRow.onSelect?.();
    expect(crashedRun.calls).toEqual(["services"]);

    const brokenRun = makeCallbacks();
    const broken = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: null,
        bootError: "daemon died",
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
      },
      brokenRun.cb,
    );
    expect(broken.title).toEqual([{ text: " Abnormal" }]);
    labelItems(broken.menu)[1].onSelect?.();
    expect(brokenRun.calls).toEqual(["engine"]);
  } finally {
    setLangPref(prevLang);
  }
});
test("buildTrayDescriptor enforces timeliness for crashed services and pending attention items", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  try {
    const nowMs = Date.parse("2026-12-07T02:21:00Z");
    const healthyDaemon = {
      status: "ok",
      version: "0.1.0",
      pid: 101,
      uptime_secs: 1800,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 0,
      mcp_total: 0,
    };
    const noop = () => {};
    const cb: TrayMenuCallbacks = {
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
    type ActionMenuItem = Extract<MenuItem, { label?: string }>;
    const labelItems = (items: MenuItem[]): ActionMenuItem[] =>
      items.filter(
        (m): m is ActionMenuItem =>
          m !== null &&
          m !== undefined &&
          typeof m === "object" &&
          !("type" in m && m.type === "separator"),
      );

    // 1. Fresh crashed service (5 minutes ago) still surfaces Abnormal and schedules TTL expiry
    const freshStoppedIso = new Date(nowMs - 5 * 60 * 1000).toISOString();
    const freshCrashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: new Date(nowMs - 6 * 60 * 1000).toISOString(),
            stopped_at: freshStoppedIso,
            exit_code: 1,
            restart_count: 0,
            last_error: "exited with status 1",
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(freshCrashed.title).toEqual([{ text: " Abnormal" }]);
    expect(labelItems(freshCrashed.menu)[1].label).toBe("Background Services: 1 crashed — Manage…");
    expect(freshCrashed.nextExpiryAtMs).toBe(Date.parse(freshStoppedIso) + TRAY_CRASHED_SERVICE_TTL_MS);

    // 2. Expired crashed service (26 minutes ago) no longer surfaces Abnormal in tray
    const expiredStoppedIso = new Date(nowMs - 26 * 60 * 1000).toISOString();
    const expiredCrashed = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: new Date(nowMs - 26 * 60 * 1000).toISOString(),
            stopped_at: expiredStoppedIso,
            exit_code: 1,
            restart_count: 0,
            last_error: "exited with status 1",
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(expiredCrashed.title).toBeUndefined();
    expect(labelItems(expiredCrashed.menu)[1].label).toBe("Engine Healthy · Starter");
    expect(expiredCrashed.nextExpiryAtMs).toBeNull();

    // 3. Crashed service with stopped_at=null falls back to started_at (26 minutes ago -> expired)
    const fallbackExpired = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            started_at: expiredStoppedIso,
            stopped_at: null,
            exit_code: 1,
            restart_count: 0,
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(fallbackExpired.title).toBeUndefined();
    expect(fallbackExpired.nextExpiryAtMs).toBeNull();

    // 4. Expired crashed service does not shadow active running workflows
    const expiredPlusRunning = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 1 },
        bootError: null,
        runningCount: 1,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "failing_worker",
            name: "failing_worker",
            enabled: false,
            state: "crashed",
            stopped_at: expiredStoppedIso,
            restart_count: 0,
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(expiredPlusRunning.title).toEqual([{ text: " 1 running" }]);

    // 5. Expired approvals/human inputs are filtered out; nextExpiryAtMs tracks earliest unexpired item
    const freshApprovalExp = nowMs + 90_000;
    const freshCrashStopped = nowMs - 2 * 60 * 1000;
    const mixedPending = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [
          {
            workspace_id: "ws_1",
            workspace_name: "Starter",
            id: "svc_fresh",
            name: "svc_fresh",
            enabled: true,
            state: "crashed",
            stopped_at: new Date(freshCrashStopped).toISOString(),
            restart_count: 1,
            restart_policy: "on_failure",
            has_stop_command: false,
            recent_logs: [],
          },
        ],
        pendingApprovals: [
          {
            approval_id: "apr_old",
            trace_id: "trc_old",
            session_id: "sess_old",
            workspace_id: "ws_1",
            workflow_name: "wf_a",
            step_id: "s1",
            tool_name: "old_tool",
            arguments: {},
            status: "pending",
            created_at: new Date(nowMs - 3_600_000).toISOString(),
            expires_at: new Date(nowMs).toISOString(),
          },
          {
            approval_id: "apr_live",
            trace_id: "trc_live",
            session_id: "sess_live",
            workspace_id: "ws_1",
            workflow_name: "wf_a",
            step_id: "s2",
            tool_name: "live_tool",
            arguments: {},
            status: "pending",
            created_at: new Date(nowMs - 60_000).toISOString(),
            expires_at: new Date(freshApprovalExp).toISOString(),
          },
        ],
        pendingHumanInputs: [
          {
            request_id: "hi_old",
            trace_id: "trc_hi_old",
            session_id: "sess_hi_old",
            workspace_id: "ws_1",
            workflow_name: "wf_b",
            step_id: "ask_old",
            form_schema: {},
            created_at: new Date(nowMs - 1_200_000).toISOString(),
            expires_at: new Date(nowMs - 10_000).toISOString(),
          },
        ],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const mixedRows = labelItems(mixedPending.menu);
    expect(mixedRows.some((m) => m.label === "Needs Attention (1)" && m.disabled)).toBe(true);
    expect(mixedRows.some((m) => m.label?.includes("live_tool"))).toBe(true);
    expect(mixedRows.some((m) => m.label?.includes("old_tool"))).toBe(false);
    expect(mixedRows.some((m) => m.label?.includes("ask_old"))).toBe(false);
    expect(mixedPending.nextExpiryAtMs).toBe(freshApprovalExp);
  } finally {
    setLangPref(prevLang);
  }
});
test("buildTrayDescriptor formats relative timestamps on Recent Runs and filters runs older than 3 days", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-07T05:31:00Z");
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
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
  const healthyDaemon = {
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 1800,
    workspaces_count: 1,
    active_runs: 0,
    pending_approvals: 0,
    mcp_connected: 0,
    mcp_total: 0,
  };
  const mkSession = (id: string, workflow: string, ageMs: number, latencyMs = 1200) => {
    const ts = new Date(nowMs - ageMs).toISOString();
    return {
      session_id: `sess_${id}`,
      latest_trace_id: `trc_${id}`,
      workspace_id: "ws_1",
      workspace_name: "Starter",
      workflow_name: workflow,
      source: "schedule",
      status: "completed" as const,
      run_count: 1,
      pending_approvals: 0,
      input_preview: "",
      output_preview: "",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: latencyMs,
      started_at: ts,
      updated_at: ts,
    };
  };
  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    const sessions = [
      mkSession("now", "wf_patrol", 20 * 1000, 15),
      mkSession("hour", "wf_patrol", 65 * 60 * 1000, 14_700),
      mkSession("day", "wf_err", 25 * 60 * 60 * 1000, 5200),
      mkSession("edge_in", "wf_patrol", TRAY_RECENT_RUN_MAX_AGE_MS - 3_600_000, 500),
      mkSession("exact_3d", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS, 500),
      mkSession("old", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS + 60_000, 500),
    ];

    setLangPref("zh");
    const zhTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions,
        workflows: [],
        nowMs,
      },
      cb,
    );
    const zhRecent = labelItems(
      labelItems(zhTray.menu).find((m) => m.label === "最近运行")?.submenu ?? [],
    );
    expect(zhRecent.map((m) => m.label)).toEqual([
      "wf_patrol — 已完成 · 15ms · 刚刚",
      "wf_patrol — 已完成 · 14.7s · 1 小时前",
      "wf_err — 已完成 · 5.2s · 1 天前",
      "wf_patrol — 已完成 · 500ms · 2 天前",
      "查看全部运行记录…",
    ]);
    expect(zhTray.nextExpiryAtMs).toBe(nowMs + 40 * 1000);

    setLangPref("en");
    const enTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions,
        workflows: [],
        nowMs,
      },
      cb,
    );
    const enRecent = labelItems(
      labelItems(enTray.menu).find((m) => m.label === "Recent Runs")?.submenu ?? [],
    );
    expect(enRecent.map((m) => m.label)).toEqual([
      "wf_patrol — Completed · 15ms · just now",
      "wf_patrol — Completed · 14.7s · 1h ago",
      "wf_err — Completed · 5.2s · 1d ago",
      "wf_patrol — Completed · 500ms · 2d ago",
      "View All Runs…",
    ]);

    // When all sessions exceed 3 days, Recent Runs shows the empty disabled item
    const allExpiredTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [
          mkSession("exact_3d", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS),
          mkSession("old", "wf_err", TRAY_RECENT_RUN_MAX_AGE_MS + 60_000),
        ],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(allExpiredTray.menu).some(
        (m) => m.label === "Recent Runs (None yet)" && m.disabled === true,
      ),
    ).toBe(true);
    expect(allExpiredTray.nextExpiryAtMs).toBeNull();
  } finally {
    setLangPref(prevLang);
  }
});
test("buildTrayDescriptor names running workflow(s) and opens run detail directly from status row", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-07T05:50:00Z");
  const calls: string[] = [];
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
    onShowWindow: noop,
    onOpenOverview: noop,
    onOpenRunsList: () => calls.push("runs_list"),
    onOpenRunDetail: (traceId) => calls.push(`run:${traceId}`),
    onOpenEngineSettings: noop,
    onOpenBackgroundServices: noop,
    onNewRun: noop,
    onLaunchPreset: noop,
    onQuit: noop,
  };
  const healthyDaemon = {
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 1800,
    workspaces_count: 1,
    active_runs: 1,
    pending_approvals: 0,
    mcp_connected: 0,
    mcp_total: 0,
  };
  const workflows = [
    {
      name: "net_support",
      title: "客服-智能答疑",
      file_name: "net_support.md",
      step_count: 3,
      error_count: 0,
      warning_count: 0,
      inputs: [],
    },
    {
      name: "ops_monitor",
      title: "监控-接口异常巡检",
      file_name: "ops_monitor.md",
      step_count: 4,
      error_count: 0,
      warning_count: 0,
      inputs: [],
    },
  ];
  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    // 1. Single running workflow resolved from liveRunRecords even when sessions is empty
    const singleLive = {
      trc_live_1: {
        trace_id: "trc_live_1",
        workflow_name: "net_support",
        started_at: new Date(nowMs - 15_000).toISOString(),
        status: "running" as const,
      },
    };
    setLangPref("zh");
    const singleZh = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_live_1"],
        liveRunRecords: singleLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const singleZhStatus = labelItems(singleZh.menu)[1];
    expect(singleZhStatus.label).toBe("正在运行：客服-智能答疑 — 查看…");
    singleZhStatus.onSelect?.();

    setLangPref("en");
    const singleEn = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_live_1"],
        liveRunRecords: singleLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    expect(labelItems(singleEn.menu)[1].label).toBe("Running: 客服-智能答疑 — View…");
    expect(calls).toEqual(["run:trc_live_1"]);

    // 2. Multiple running workflows expose submenu with direct detail jump + View All Runs
    const multiLive = {
      ...singleLive,
      trc_live_2: {
        trace_id: "trc_live_2",
        workflow_name: "ops_monitor",
        started_at: new Date(nowMs - 2 * 60 * 1000).toISOString(),
        status: "running" as const,
      },
    };
    setLangPref("zh");
    const multiZh = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 2 },
        bootError: null,
        runningCount: 2,
        maturedRunningTraceIds: ["trc_live_1", "trc_live_2"],
        liveRunRecords: multiLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const multiZhStatus = labelItems(multiZh.menu)[1];
    expect(multiZhStatus.label).toBe("正在运行 (2)：客服-智能答疑 等");
    const multiZhSub = labelItems(multiZhStatus.submenu ?? []);
    expect(multiZhSub.map((m) => m.label)).toEqual([
      "客服-智能答疑 · 刚刚",
      "监控-接口异常巡检 · 2 分钟前",
      "查看全部运行记录…",
    ]);
    multiZhSub[1].onSelect?.();
    multiZhSub[2].onSelect?.();

    setLangPref("en");
    const multiEn = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: { ...healthyDaemon, active_runs: 2 },
        bootError: null,
        runningCount: 2,
        maturedRunningTraceIds: ["trc_live_1", "trc_live_2"],
        liveRunRecords: multiLive,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const multiEnStatus = labelItems(multiEn.menu)[1];
    expect(multiEnStatus.label).toBe("Running (2): 客服-智能答疑 +1");
    expect(labelItems(multiEnStatus.submenu ?? []).map((m) => m.label)).toEqual([
      "客服-智能答疑 · just now",
      "监控-接口异常巡检 · 2m ago",
      "View All Runs…",
    ]);

    // 3. Fallback without run metadata keeps generic label -> runs list
    const fallbackTray = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: healthyDaemon,
        bootError: null,
        runningCount: 1,
        maturedRunningTraceIds: ["trc_unknown"],
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows,
        nowMs,
      },
      cb,
    );
    const fallbackStatus = labelItems(fallbackTray.menu)[1];
    expect(fallbackStatus.label).toBe("Engine Healthy · 1 running — View Runs…");
    fallbackStatus.onSelect?.();

    expect(calls).toEqual(["run:trc_live_1", "run:trc_live_2", "runs_list", "runs_list"]);
  } finally {
    setLangPref(prevLang);
  }
});
test("plans OS notifications for failed runs, approvals, and human inputs while honoring silent/muted modes and exclusions", () => {
  const prevLang = getLangPref();
  setLangPref("en");

  try {
    const workflows = [{ name: "ops_patrol", title: "Ops Patrol" }];
    const failedRun: RunRecord = {
      trace_id: "trc_fail_1",
      session_id: "sess_fail_1",
      workspace_id: "ws1",
      workspace_name: "WS 1",
      workflow_name: "ops_patrol",
      source: "schedule",
      origin: { kind: "schedule" },
      status: "failed",
      input_json: {},
      error: "Database **timeout** after 10s",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 120,
      started_at: "2026-12-08T08:00:00Z",
      finished_at: "2026-12-08T08:00:01Z",
    };

    // 1. Exclusions: non-failed, sub-workflow children, debug, and eval runs do not notify
    expect(shouldNotifyFailedRun(failedRun)).toBe(true);
    expect(shouldNotifyFailedRun({ ...failedRun, status: "completed" })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, parent_trace_id: "trc_parent" })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, origin: { kind: "debug" } })).toBe(false);
    expect(shouldNotifyFailedRun({ ...failedRun, source: "eval", origin: { kind: "eval" } })).toBe(false);

    // 2. Normal mode (`enabled`): resolves workflow title, cleans error markdown, requests attention
    const normalFail = planFailureNotification(
      failedRun,
      { mode: "enabled", onFailure: true, onApproval: true },
      workflows,
    );
    expect(normalFail).toEqual({
      id: "trace:trc_fail_1",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // 3. Silent mode: keeps banner, silences sound and Dock bounce
    const silentFail = planFailureNotification(
      failedRun,
      { mode: "silent", onFailure: true, onApproval: true },
      workflows,
    );
    expect(silentFail?.silent).toBe(true);
    expect(silentFail?.requestAttention).toBe(false);

    // 4. Muted mode or category disabled: returns null
    expect(
      planFailureNotification(
        failedRun,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();
    expect(
      planFailureNotification(
        failedRun,
        { mode: "enabled", onFailure: false, onApproval: true },
        workflows,
      ),
    ).toBeNull();

    // 5. Tool approval & human input honor mode and `onApproval`
    const apr = {
      trace_id: "trc_apr_1",
      workflow_name: "ops_patrol",
      tool_name: "shell.exec",
    };
    expect(
      planApprovalNotification(
        apr,
        { mode: "enabled", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toEqual({
      id: "trace:trc_apr_1",
      title: "Marklet Approval Required",
      body: "Ops Patrol wants to run shell.exec",
      silent: false,
      requestAttention: true,
    });
    expect(
      planApprovalNotification(
        apr,
        { mode: "silent", onFailure: true, onApproval: true },
        workflows,
      )?.silent,
    ).toBe(true);
    expect(
      planApprovalNotification(
        apr,
        { mode: "enabled", onFailure: true, onApproval: false },
        workflows,
      ),
    ).toBeNull();
    expect(
      planApprovalNotification(
        apr,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();

    const inp = {
      trace_id: "trc_inp_1",
      workflow_name: "ops_patrol",
      step_id: "confirm_step",
      prompt: "Please confirm target cluster",
    };
    expect(
      planHumanInputNotification(
        inp,
        { mode: "silent", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toEqual({
      id: "trace:trc_inp_1",
      title: "Marklet Input Required",
      body: "Ops Patrol · Please confirm target cluster",
      silent: true,
      requestAttention: false,
    });
    expect(
      planHumanInputNotification(
        inp,
        { mode: "muted", onFailure: true, onApproval: true },
        workflows,
      ),
    ).toBeNull();
    expect(
      planHumanInputNotification(
        inp,
        { mode: "enabled", onFailure: true, onApproval: false },
        workflows,
      ),
    ).toBeNull();
  } finally {
    setLangPref(prevLang);
  }
});
test("buildTrayDescriptor toggles one-click notification mute when callback is provided", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  const modeCalls: string[] = [];

  try {
    const baseState = {
      workspaceName: "Starter",
      daemonHealth: {
        status: "ok",
        version: "0.1.0",
        pid: 1,
        uptime_secs: 10,
        workspaces_count: 1,
        active_runs: 0,
        pending_approvals: 0,
        mcp_connected: 0,
        mcp_total: 0,
      },
      bootError: null,
      runningCount: 0,
      serviceStatuses: [],
      pendingApprovals: [],
      pendingHumanInputs: [],
      pinnedPresets: [],
      sessions: [],
      workflows: [],
    };
    const noop = () => {};
    const callbacks: TrayMenuCallbacks = {
      onShowWindow: noop,
      onOpenOverview: noop,
      onOpenRunsList: noop,
      onOpenRunDetail: noop,
      onOpenEngineSettings: noop,
      onOpenBackgroundServices: noop,
      onNewRun: noop,
      onLaunchPreset: noop,
      onSetNotificationMode: (m) => modeCalls.push(m),
      onQuit: noop,
    };

    const enabledTray = buildTrayDescriptor(
      { ...baseState, notificationMode: "enabled" },
      callbacks,
    );
    const muteItemEn = enabledTray.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "Mute System Notifications",
    );
    expect(muteItemEn).toBeDefined();
    expect(muteItemEn?.checked).toBe(false);
    muteItemEn?.onSelect?.();
    expect(modeCalls).toEqual(["muted"]);

    const mutedTray = buildTrayDescriptor(
      { ...baseState, notificationMode: "muted" },
      callbacks,
    );
    const muteItemMuted = mutedTray.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "Mute System Notifications",
    );
    expect(muteItemMuted?.checked).toBe(true);
    muteItemMuted?.onSelect?.();
    expect(modeCalls).toEqual(["muted", "enabled"]);
  } finally {
    setLangPref(prevLang);
  }
});
test("buildTrayDescriptor lists detached panels with focus and dock-all callbacks", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  try {
    const calls: string[] = [];
    const desc = buildTrayDescriptor(
      {
        workspaceName: "Starter",
        daemonHealth: null,
        runningCount: 0,
        serviceStatuses: [],
        pendingApprovals: [],
        pendingHumanInputs: [],
        pinnedPresets: [],
        sessions: [],
        workflows: [],
        detachedPanels: [
          {
            workspaceId: "starter",
            panelName: "companion",
            title: "Companion",
            workspaceName: "Starter",
          },
        ],
      },
      {
        onShowWindow: () => {},
        onOpenOverview: () => {},
        onOpenRunsList: () => {},
        onOpenRunDetail: () => {},
        onOpenEngineSettings: () => {},
        onOpenBackgroundServices: () => {},
        onNewRun: () => {},
        onLaunchPreset: () => {},
        onFocusDetachedPanel: (ws, name) => calls.push(`focus:${ws}:${name}`),
        onDockAllDetachedPanels: () => calls.push("dock-all"),
        onQuit: () => {},
      },
    );

    type ActionMenuItem = Extract<MenuItem, { label?: string }>;
    const topItems = desc.menu.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );
    const detachedParent = topItems.find((m) => m.label?.includes("Detached Panels"));
    expect(detachedParent).toBeTruthy();
    const subItems = (detachedParent?.submenu ?? []).filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );
    const focusItem = subItems.find((m) => m.label === "Companion (Starter)");
    const dockAllItem = subItems.find((m) => m.label?.includes("Dock All"));
    expect(focusItem).toBeTruthy();
    expect(dockAllItem).toBeTruthy();
    focusItem?.onSelect?.();
    dockAllItem?.onSelect?.();
    expect(calls).toEqual(["focus:starter:companion", "dock-all"]);
  } finally {
    setLangPref(prevLang);
  }
});
test("streak-aware failure notifications notify on 1st failure, stay silent on 2nd, notify Suspended on 3rd, and always notify manual runs", () => {
  const prevLang = getLangPref();
  setLangPref("en");
  try {
    const workflows = [{ name: "ops_patrol", title: "Ops Patrol" }];
    const prefs = { mode: "enabled" as const, onFailure: true, onApproval: true };
    const autoFail: RunRecord = {
      trace_id: "trc_streak_1",
      session_id: "sess_streak_1",
      workspace_id: "ws1",
      workspace_name: "WS 1",
      workflow_name: "ops_patrol",
      source: "schedule",
      origin: { kind: "schedule" },
      status: "failed",
      input_json: {},
      error: "Database **timeout** after 10s",
      total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      latency_ms: 120,
      started_at: "2026-12-09T08:00:00Z",
      finished_at: "2026-12-09T08:00:01Z",
    };

    // 1st automatic failure: standard failure notification
    const fail1 = planFailureNotification(autoFail, prefs, workflows, {
      consecutive_failures: 1,
      suspended: false,
      newly_suspended: false,
    });
    expect(fail1).toEqual({
      id: "trace:trc_streak_1",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // 2nd automatic failure: silent (null)
    const fail2 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_2" },
      prefs,
      workflows,
      {
        consecutive_failures: 2,
        suspended: false,
        newly_suspended: false,
      },
    );
    expect(fail2).toBeNull();

    // 3rd automatic failure (newly_suspended): single Auto-run Suspension notification
    const fail3 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_3" },
      prefs,
      workflows,
      {
        consecutive_failures: 3,
        suspended: true,
        newly_suspended: true,
      },
    );
    expect(fail3).toEqual({
      id: "suspend:ws1:ops_patrol",
      title: "Auto-run suspended: Ops Patrol",
      body: "3 consecutive failures · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });

    // Chinese locale copy for suspension notification
    setLangPref("zh");
    const fail3Zh = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_3" },
      prefs,
      workflows,
      {
        consecutive_failures: 3,
        suspended: true,
        newly_suspended: true,
      },
    );
    expect(fail3Zh).toEqual({
      id: "suspend:ws1:ops_patrol",
      title: "已挂起 Ops Patrol 的自动运行",
      body: "连续失败 3 次 · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });
    setLangPref("en");

    // Already suspended (!newly_suspended): silent (null)
    const fail4 = planFailureNotification(
      { ...autoFail, trace_id: "trc_streak_4" },
      prefs,
      workflows,
      {
        consecutive_failures: 4,
        suspended: true,
        newly_suspended: false,
      },
    );
    expect(fail4).toBeNull();

    // Manual failure (no streakTransition): always notifies
    const manualFail = planFailureNotification(
      {
        ...autoFail,
        trace_id: "trc_manual_fail",
        source: "studio",
        origin: { kind: "manual" },
      },
      prefs,
      workflows,
      null,
    );
    expect(manualFail).toEqual({
      id: "trace:trc_manual_fail",
      title: "Marklet Run Failed",
      body: "Ops Patrol · Database timeout after 10s",
      silent: false,
      requestAttention: true,
    });
  } finally {
    setLangPref(prevLang);
  }
});
test("Quick Trigger: parses marklet:// deep links and validates shortcut chords", () => {
  const parsedJson = parseQuickTriggerUrl(
    "marklet://run/after_sale_qa?workspace=starter&input=%7B%22order_id%22%3A%22ORD-7%22%7D&clipboard=1",
  );
  expect(parsedJson).toEqual({
    workflow: "after_sale_qa",
    workspace: "starter",
    input: { order_id: "ORD-7" },
    clipboard: true,
  });

  const parsedQuery = parseQuickTriggerUrl(
    "marklet://run/after_sale_qa?question=hello%20world&autorun=1",
  );
  expect(parsedQuery).toEqual({
    workflow: "after_sale_qa",
    workspace: null,
    input: { question: "hello world" },
    clipboard: false,
  });

  expect(parseQuickTriggerUrl("https://evil.example.com/run/after_sale_qa")).toBeNull();
  expect(parseQuickTriggerUrl("marklet://unknown/foo")).toBeNull();

  expect(isValidShortcutChord("")).toBe(true);
  expect(isValidShortcutChord("mod+shift+m")).toBe(true);
  expect(isValidShortcutChord("alt+space")).toBe(true);
  expect(isValidShortcutChord("m")).toBe(false);
});
test("resolveWorkspaceName, isExternalActor, formatExternalActorLabel, and cross-workspace Tray Needs Attention formatting", () => {
  const prevLang = getLangPref();
  const nowMs = Date.parse("2026-12-20T10:00:00Z");
  const futureExp = new Date(nowMs + 10 * 60_000).toISOString();
  const noop = () => {};
  const cb: TrayMenuCallbacks = {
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
  const mkHealth = (workspacesCount: number) => ({
    status: "ok",
    version: "0.1.0",
    pid: 101,
    uptime_secs: 600,
    workspaces_count: workspacesCount,
    active_runs: 0,
    pending_approvals: 1,
    mcp_connected: 0,
    mcp_total: 0,
  });

  type ActionMenuItem = Extract<MenuItem, { label?: string }>;
  const labelItems = (
    items: readonly (false | MenuItem | null | undefined)[],
  ): ActionMenuItem[] =>
    items.filter(
      (m): m is ActionMenuItem =>
        m !== null &&
        m !== undefined &&
        typeof m === "object" &&
        !("type" in m && m.type === "separator"),
    );

  try {
    setLangPref("en");

    expect(isExternalActor(null, "studio")).toBe(false);
    expect(isExternalActor({ kind: "user", id: "local", groups: [] }, "studio")).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "schedule", display_name: "Schedule", groups: [] },
        "schedule",
      ),
    ).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "file_watch:docs", display_name: "Watcher", groups: [] },
        "file_watch",
      ),
    ).toBe(false);
    expect(
      isExternalActor(
        { kind: "system", id: "webhook:pd", display_name: "Webhook", groups: [] },
        "webhook",
      ),
    ).toBe(true);
    expect(
      formatExternalActorLabel(
        { kind: "system", id: "webhook:pd", display_name: "Webhook", groups: [] },
        "webhook",
      ),
    ).toBe("Webhook · pd");
    expect(
      isExternalActor(
        { kind: "user", id: "partner_agent", display_name: "Partner Agent", groups: [] },
        "a2a",
      ),
    ).toBe(true);
    expect(isExternalActor(null, "mcp")).toBe(true);

    expect(
      formatExternalActorLabel(
        { kind: "user", id: "partner_agent", display_name: "Partner Agent", groups: [] },
        "a2a",
      ),
    ).toBe("A2A · Partner Agent");
    expect(
      formatExternalActorLabel(
        { kind: "user", id: "claude_mcp", groups: [] },
        "mcp",
      ),
    ).toBe("MCP · claude_mcp");

    expect(
      resolveWorkspaceName("ws_ops", undefined, [
        { id: "starter", name: "Starter" },
        { id: "ws_ops", name: "Ops Support" },
      ]),
    ).toBe("Ops Support");

    const multiWsApr = {
      approval_id: "apr_multi",
      trace_id: "trc_apr_multi",
      session_id: "sess_multi",
      workspace_id: "ws_ops",
      workspace_name: "Ops Support",
      workflow_name: "wf_refund",
      workflow_title: "Billing Refund",
      step_id: "refund_gate",
      tool_name: "billing.refund",
      arguments: {},
      status: "pending" as const,
      created_at: new Date(nowMs - 5_000).toISOString(),
      expires_at: futureExp,
    };
    const multiWsInp = {
      request_id: "inp_multi",
      trace_id: "trc_inp_multi",
      session_id: "sess_inp_multi",
      workspace_id: "starter",
      workspace_name: "Starter",
      workflow_name: "wf_order",
      workflow_title: "Order Check",
      step_id: "confirm_step",
      form_schema: {},
      created_at: new Date(nowMs - 4_000).toISOString(),
      expires_at: futureExp,
    };

    const enDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [
          { id: "starter", name: "Starter" },
          { id: "ws_ops", name: "Ops Support" },
        ],
        daemonHealth: mkHealth(2),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const enRows = labelItems(enDesc.menu);
    expect(
      enRows.some((m) => m.label === "Approve: billing.refund (Billing Refund · Ops Support)"),
    ).toBe(true);
    expect(
      enRows.some((m) => m.label === "Input needed: Order Check · confirm_step (Starter)"),
    ).toBe(true);

    // Non-active workspace item must also include workspace attribution even if `workspaces` is omitted
    const nonActiveDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        daemonHealth: mkHealth(1),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(nonActiveDesc.menu).some(
        (m) => m.label === "Approve: billing.refund (Billing Refund · Ops Support)",
      ),
    ).toBe(true);

    // Single-workspace active item keeps concise format without redundant workspace suffix
    const singleWsDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [{ id: "starter", name: "Starter" }],
        daemonHealth: mkHealth(1),
        runningCount: 0,
        pendingApprovals: [],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    expect(
      labelItems(singleWsDesc.menu).some(
        (m) => m.label === "Input needed: Order Check · confirm_step",
      ),
    ).toBe(true);

    setLangPref("zh");
    const zhDesc = buildTrayDescriptor(
      {
        activeWorkspaceId: "starter",
        workspaceName: "Starter",
        workspaces: [
          { id: "starter", name: "Starter" },
          { id: "ws_ops", name: "Ops Support" },
        ],
        daemonHealth: mkHealth(2),
        runningCount: 0,
        pendingApprovals: [multiWsApr],
        pendingHumanInputs: [multiWsInp],
        sessions: [],
        liveRunRecords: {},
        serviceStatuses: [],
        pinnedPresets: [],
        workflows: [],
        nowMs,
      },
      cb,
    );
    const zhRows = labelItems(zhDesc.menu);
    expect(
      zhRows.some((m) => m.label === "待审批：billing.refund（Billing Refund · Ops Support）"),
    ).toBe(true);
    expect(
      zhRows.some((m) => m.label === "待填写：Order Check · confirm_step（Starter）"),
    ).toBe(true);
  } finally {
    setLangPref(prevLang);
  }
});

test("buildTrayDescriptor includes bilingual Update Available item when availableUpdateVersion is present", () => {
  const prevLang = getLangPref();
  const opened: string[] = [];
  const cb: TrayMenuCallbacks = {
    onShowWindow: () => {},
    onOpenOverview: () => {},
    onOpenRunsList: () => {},
    onOpenRunDetail: () => {},
    onOpenEngineSettings: () => {},
    onOpenBackgroundServices: () => {},
    onNewRun: () => {},
    onLaunchPreset: () => {},
    onOpenUpdate: () => opened.push("update"),
    onQuit: () => {},
  };
  const baseState = {
    workspaceName: "Starter",
    daemonHealth: {
      status: "ok",
      version: "0.2.0",
      pid: 101,
      uptime_secs: 10,
      workspaces_count: 1,
      active_runs: 0,
      pending_approvals: 0,
      mcp_connected: 0,
      mcp_total: 0,
    },
    bootError: null,
    runningCount: 0,
    serviceStatuses: [],
    pendingApprovals: [],
    pendingHumanInputs: [],
    pinnedPresets: [],
    sessions: [],
    workflows: [],
  };

  try {
    setLangPref("en");
    const none = buildTrayDescriptor({ ...baseState, availableUpdateVersion: null }, cb);
    expect(
      none.menu.some(
        (m) =>
          typeof m === "object" &&
          m !== null &&
          "label" in m &&
          String(m.label).includes("Update Available"),
      ),
    ).toBe(false);

    const enDesc = buildTrayDescriptor({ ...baseState, availableUpdateVersion: "v0.3.0" }, cb);
    const enItem = enDesc.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "Update Available: v0.3.0 — View…",
    );
    expect(enItem).toBeDefined();
    enItem?.onSelect?.();
    expect(opened).toEqual(["update"]);

    setLangPref("zh");
    const zhDesc = buildTrayDescriptor({ ...baseState, availableUpdateVersion: "0.3.0" }, cb);
    const zhItem = zhDesc.menu.find(
      (m): m is Extract<MenuItem, { label?: string }> =>
        typeof m === "object" &&
        m !== null &&
        "label" in m &&
        m.label === "发现新版本 v0.3.0 — 查看…",
    );
    expect(zhItem).toBeDefined();
  } finally {
    setLangPref(prevLang);
  }
});

test("parseMarkletDeepLink parses overview, runs, workflows, panel, settings, and quick_run deep links safely", () => {
  expect(parseMarkletDeepLink("marklet://overview?workspace=ops&focus=needs-me")).toEqual({
    kind: "overview",
    workspace: "ops",
    focus: "needs-me",
  });
  expect(parseMarkletDeepLink("marklet://overview?focus=problems")).toEqual({
    kind: "overview",
    workspace: null,
    focus: "problems",
  });
  expect(parseMarkletDeepLink("marklet://overview?focus=services")).toEqual({
    kind: "overview",
    workspace: null,
    focus: "services",
  });
  expect(parseMarkletDeepLink("marklet://overview?focus=invalid")).toEqual({
    kind: "overview",
    workspace: null,
    focus: null,
  });

  expect(parseMarkletDeepLink("marklet://runs/trc_123?workspace=ops")).toEqual({
    kind: "runs",
    traceId: "trc_123",
    workspace: "ops",
  });
  expect(parseMarkletDeepLink("marklet://workflows/daily_digest?workspace=ops")).toEqual({
    kind: "workflows",
    workflow: "daily_digest",
    workspace: "ops",
  });
  expect(parseMarkletDeepLink("marklet://panels/ops_board?workspace=ops")).toEqual({
    kind: "panel",
    panelName: "ops_board",
    workspace: "ops",
  });
  expect(parseMarkletDeepLink("marklet://settings/customize")).toEqual({
    kind: "settings",
    tab: "customize",
  });
  expect(parseMarkletDeepLink("marklet://settings/unknown_tab")).toEqual({
    kind: "settings",
    tab: "general",
  });

  // Legacy quick-trigger helper keeps matching only run/workflow links
  expect(parseQuickTriggerUrl("marklet://overview?focus=needs-me")).toBeNull();
  expect(parseQuickTriggerUrl("marklet://run/daily_digest?workspace=ops&clipboard=1")).toEqual({
    workflow: "daily_digest",
    workspace: "ops",
    input: null,
    clipboard: true,
  });
});
