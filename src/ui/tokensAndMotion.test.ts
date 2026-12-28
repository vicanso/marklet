import { expect, test } from "nsh/test";
import { canDropStepIntoContext, editWorkflow, type WorkflowDocument } from "../lib/workflowDocument";
import { collectActiveDockPanels, reconcilePanelDockLayout } from "../components/panels/WorkspacePanelColumn";
import { getHighContrast, getReduceTransparency, hydratePreferencesFromFile, resetPreferences, setHighContrast, setReduceTransparency } from "../lib/preferences";
import { joinLocalPath } from "../lib/desktopFiles";
import { buildDockMenuItems, type TrayMenuCallbacks } from "../lib/trayMenu";
import { actionShortcutLabel, APP_ACTIONS, cardEdge, chromeGlass, computeDiffStats, edge, focusRing, glass, menuGlass, projectMomentum, rubberband, scrollEdgeSep, spring, springSpec } from "../ui";

test("NSH 0.10.0: unit helpers — WorkspaceDock layout, Dock menu, DiffView.stats, paths, shortcuts & flow DnD", () => {
  // 1. WorkspaceDock layout reconciliation & active-panel collection
  const initialDock = reconcilePanelDockLayout(null, ["alpha", "beta"], "beta");
  expect(initialDock.center.type).toBe("split");
  expect(collectActiveDockPanels(initialDock)).toEqual(["beta"]);

  const multiSplitLayout = {
    center: {
      type: "split" as const,
      axis: "vertical" as const,
      children: [
        { type: "tabs" as const, panels: ["alpha", "beta"], activeIndex: 0 },
        { type: "tabs" as const, panels: ["gamma"], activeIndex: 0 },
      ],
    },
  };
  expect(collectActiveDockPanels(multiSplitLayout)).toEqual(["alpha", "gamma"]);
  const reconciled = reconcilePanelDockLayout(multiSplitLayout, ["alpha", "gamma", "delta"]);
  expect(reconciled.center.type).toBe("split");
  expect(collectActiveDockPanels(reconciled)).toEqual(["alpha", "gamma"]);
  if (reconciled.center.type === "split") {
    expect(reconciled.center.children.length).toBe(2);
    const first = reconciled.center.children[0];
    expect(first.type).toBe("tabs");
    if (first.type === "tabs") {
      expect(first.panels).toEqual(["alpha", "delta"]);
    }
  }
  const emptyDock = reconcilePanelDockLayout(multiSplitLayout, []);
  expect(emptyDock).toEqual({
    center: { type: "split", axis: "vertical", children: [] },
  });

  // 2. macOS Dock menu builder reuses tray items without duplicate Quit / Mute items
  const noopCallbacks: TrayMenuCallbacks = {
    onShowWindow: () => {},
    onOpenOverview: () => {},
    onOpenRunsList: () => {},
    onOpenRunDetail: () => {},
    onOpenEngineSettings: () => {},
    onOpenBackgroundServices: () => {},
    onNewRun: () => {},
    onLaunchPreset: () => {},
    onSetNotificationMode: () => {},
    onFocusDetachedPanel: () => {},
    onDockAllDetachedPanels: () => {},
    onQuit: () => {},
  };
  const dockMenu = buildDockMenuItems(
    {
      workspaceName: "Starter",
      daemonHealth: {
        status: "ok",
        version: "0.1.0",
        pid: 1234,
        uptime_secs: 10,
        workspaces_count: 1,
        active_runs: 0,
        pending_approvals: 1,
        mcp_connected: 0,
        mcp_total: 0,
      },
      runningCount: 0,
      serviceStatuses: [],
      pendingApprovals: [
        {
          approval_id: "apr_1",
          trace_id: "trc_1",
          session_id: "sess_1",
          workspace_id: "starter",
          workflow_name: "after_sale_qa",
          step_id: "refund",
          tool_name: "crm.issue_refund",
          arguments: {},
          status: "pending",
          created_at: new Date().toISOString(),
          expires_at: new Date(Date.now() + 60_000).toISOString(),
        },
      ],
      pendingHumanInputs: [],
      pinnedPresets: [
        {
          id: "preset_1",
          title: "Daily QA",
          workflow: "after_sale_qa",
          input: {},
          pinned: true,
          createdAt: new Date().toISOString(),
        },
      ],
      sessions: [],
      workflows: [],
      detachedPanels: [
        { workspaceId: "starter", panelName: "companion", title: "Companion" },
      ],
    },
    noopCallbacks,
  );
  const labels = dockMenu.map((item) => ("label" in item ? (item.label ?? "") : ""));
  expect(labels.some((l) => l.includes("New Workflow Run") || l.includes("新建工作流运行"))).toBe(true);
  expect(labels.some((l) => l.includes("Quick Runs") || l.includes("快捷运行"))).toBe(true);
  expect(labels.some((l) => l.includes("Detached Panels") || l.includes("独立面板窗口"))).toBe(true);
  expect(labels.some((l) => l.includes("Quit Marklet") || l.includes("退出 Marklet"))).toBe(false);
  expect(
    labels.some((l) => l.includes("Mute System Notifications") || l.includes("静默系统通知")),
  ).toBe(false);

  // 3. Pre-mount DiffView.stats + path joining + shortcut formatting
  const diff = computeDiffStats(
    JSON.stringify({ a: 1, b: "old" }, null, 2),
    JSON.stringify({ a: 1, b: "new", c: true }, null, 2),
  );
  expect(diff.added).toBeGreaterThanOrEqual(1);
  expect(diff.deleted).toBeGreaterThanOrEqual(1);
  expect(diff.hunks).toBeGreaterThanOrEqual(1);
  const noDiff = computeDiffStats('{\n  "ok": true\n}', '{\n  "ok": true\n}');
  expect(noDiff).toEqual({ added: 0, deleted: 0, hunks: 0 });

  expect(joinLocalPath("/Users/demo/ws/", "/workflows/qa.md")).toBe(
    "/Users/demo/ws/workflows/qa.md",
  );
  expect(joinLocalPath("C:\\ws\\", "workflows/qa.md")).toBe("C:\\ws\\workflows\\qa.md");
  expect(actionShortcutLabel(APP_ACTIONS.commandPalette, "mod+k").length).toBeGreaterThan(0);

  // 4. Native workflow DnD tree helpers (canDropStepIntoContext, moveStepToContext, reorderStepFlat)
  const sampleDoc: WorkflowDocument = {
    name: "dnd_unit",
    description: "DnD test workflow",
    model: "mock-smart",
    max_tool_steps: 4,
    max_workflow_steps: 8,
    schedule: null,
    token_budget: null,
    input_schema: null,
    is_single_prompt: false,
    prompts: { step_a: "Prompt A", step_c: "Prompt C" },
    steps: [
      { id: "step_a", type: "llm", title: "Step A" },
      {
        id: "step_b",
        type: "branch",
        title: "Branch B",
        on: "{{steps.step_a.output}}",
        cases: { yes: "step_c", default: "__end__" },
      },
      { id: "step_c", type: "llm", title: "Step C", terminal: true },
    ],
  };
  expect(
    canDropStepIntoContext(sampleDoc, "step_b", {
      kind: "branch_empty_arm",
      branchStepId: "step_b",
      caseKeys: ["yes"],
      targetId: "step_c",
      insertIndex: 2,
    }),
  ).toBe(false);
  expect(
    canDropStepIntoContext(sampleDoc, "step_a", {
      kind: "arm_sequence",
      armKind: "branch",
      ownerStepId: "step_b",
      caseKeys: ["yes"],
      insertIndex: 2,
      prevStepId: null,
      nextStepId: "step_c",
      joinTargetId: null,
    }),
  ).toBe(true);
  const movedIntoBranch = editWorkflow(sampleDoc, {
    kind: "move_step",
    stepId: "step_a",
    to: {
      kind: "context",
      context: {
        kind: "arm_sequence",
        armKind: "branch",
        ownerStepId: "step_b",
        caseKeys: ["yes"],
        insertIndex: 2,
        prevStepId: null,
        nextStepId: "step_c",
        joinTargetId: null,
      },
    },
  });
  expect(movedIntoBranch.ok).toBe(true);
  expect(movedIntoBranch.doc.prompts.step_a).toBe("Prompt A");
  expect(movedIntoBranch.doc.steps[0]?.cases?.yes).toBe("step_a");

  expect(
    editWorkflow(sampleDoc, {
      kind: "move_step",
      stepId: "step_a",
      to: { kind: "flat", insertIndex: 1 },
    }).ok,
  ).toBe(false);
  const reordered = editWorkflow(sampleDoc, {
    kind: "move_step",
    stepId: "step_c",
    to: { kind: "flat", insertIndex: 0 },
  });
  expect(reordered.ok).toBe(true);
  expect(reordered.doc.steps.map((s) => s.id)).toEqual(["step_c", "step_a", "step_b"]);
});
test("reduced transparency and high contrast tokens adapt glass, edges, cardEdge, focusRing, and reset cleanly", () => {
  try {
    resetPreferences();
    expect(getReduceTransparency()).toBe(false);
    expect(getHighContrast()).toBe(false);
    expect(edge.rest).toBe(0.11);
    expect(edge.hover).toBe(0.18);
    expect(scrollEdgeSep().borderBottomWidth).toBe(0.5);
    expect(scrollEdgeSep(false).borderBottomWidth).toBe(0.5);
    expect(scrollEdgeSep(false).borderBottomColor).toBe("transparent");

    const baseCardEdge = cardEdge();
    const baseFocus = focusRing();
    const baseChrome = chromeGlass("#112233");
    const baseMenu = menuGlass("#112233", 10);
    const baseGlass = glass("#112233", 12);
    expect(baseChrome.backdropFilter).toBe("blur(24px) saturate(180%)");
    expect(baseMenu.backdropFilter).toBe("blur(20px) saturate(180%)");
    expect(baseGlass.backdropFilter).toBe("blur(20px) saturate(180%)");

    // 1. Reduced transparency collapses chromeGlass, menuGlass, and glass to solid tint without touching contrast edges
    setReduceTransparency(true);
    expect(getReduceTransparency()).toBe(true);
    expect(chromeGlass("#112233")).toEqual({ backgroundColor: "#112233" });
    expect(menuGlass("#112233", 10).backgroundColor).toBe("#112233");
    expect(menuGlass("#112233", 10).backdropFilter).toBeUndefined();
    expect(menuGlass("#112233", 10).glassEffect).toBeUndefined();
    expect(glass("#112233", 12).backgroundColor).toBe("#112233");
    expect(glass("#112233", 12).backdropFilter).toBeUndefined();
    expect(edge.rest).toBe(0.11);

    // 2. High contrast also collapses glass to near-solid AND steps up edge, scrollEdgeSep, cardEdge, and focusRing
    setReduceTransparency(false);
    setHighContrast(true);
    expect(getHighContrast()).toBe(true);
    expect(chromeGlass("#112233")).toEqual({ backgroundColor: "#112233" });
    expect(menuGlass("#112233", 10).backgroundColor).toBe("#112233");
    expect(menuGlass("#112233", 10).backdropFilter).toBeUndefined();
    expect(glass("#112233", 12).backgroundColor).toBe("#112233");
    expect(edge.rest).toBe(0.28);
    expect(edge.hover).toBe(0.42);
    expect(scrollEdgeSep().borderBottomWidth).toBe(1);
    expect(scrollEdgeSep(false).borderBottomWidth).toBe(1);
    expect(scrollEdgeSep(false).borderBottomColor).toBe("transparent");
    expect(cardEdge()).not.toBe(baseCardEdge);
    expect(cardEdge()).toContain("24%");
    expect(focusRing().outlineColor).not.toBe(baseFocus.outlineColor);
    expect(["rgba(245,245,245,0.28)", "rgba(17,17,17,0.24)"]).toContain(
      focusRing().outlineColor as string,
    );

    // 3. File hydration & resetPreferences round-trip
    const payload = hydratePreferencesFromFile(
      { reduce_transparency: true, high_contrast: true },
      true,
    );
    expect(payload.reduce_transparency).toBe(true);
    expect(payload.high_contrast).toBe(true);
    expect(getReduceTransparency()).toBe(true);
    expect(getHighContrast()).toBe(true);

    resetPreferences();
    expect(getReduceTransparency()).toBe(false);
    expect(getHighContrast()).toBe(false);
    expect(edge.rest).toBe(0.11);
    expect(edge.hover).toBe(0.18);
    expect(cardEdge()).toBe(baseCardEdge);
    expect(focusRing().outlineColor).toBe(baseFocus.outlineColor);
  } finally {
    resetPreferences();
  }
});
test("springSpec critical damping formula, projectMomentum exponential decay, and rubberband progressive boundary compression", () => {
  // 1. springSpec(dampingRatio, responseSeconds): ω₀ = 2π/T, k = round(ω₀²), c = round(2·ζ·ω₀)
  expect(springSpec(1.0, 0.16)).toEqual({ stiffness: 1542, damping: 79 });
  expect(springSpec(1.0, 0.25)).toEqual(spring.control);
  expect(springSpec(1.0, 0.35)).toEqual(spring.surface);
  expect(springSpec(0.82, 0.32)).toEqual(spring.momentum);

  // Critically damped ζ = 1.0 obeys c / (2 * sqrt(k)) ≈ 1.0; responseSeconds floor prevents division by 0
  for (const response of [0.16, 0.25, 0.35, 0.5]) {
    const spec = springSpec(1.0, response);
    const effectiveZeta = spec.damping / (2 * Math.sqrt(spec.stiffness));
    expect(Math.abs(effectiveZeta - 1.0) < 0.02).toBe(true);
  }
  const clampedFast = springSpec(1.0, 0);
  expect(clampedFast).toEqual(springSpec(1.0, 0.05));
  expect(Number.isFinite(clampedFast.stiffness) && clampedFast.stiffness > 0).toBe(true);

  // 2. projectMomentum(velocity, decelerationRate)
  expect(projectMomentum(0)).toBe(0);
  expect(Math.abs(projectMomentum(1000) - 499) < 1e-6).toBe(true);
  expect(Math.abs(projectMomentum(-850) + projectMomentum(850)) < 1e-9).toBe(true);
  expect(projectMomentum(600, 0.999) > projectMomentum(600, 0.995)).toBe(true);

  // 3. rubberband(overshoot, dimension, constant = 0.55)
  expect(rubberband(0, 300)).toBe(0);
  expect(rubberband(120, 0)).toBe(0);
  expect(rubberband(120, -50)).toBe(0);
  expect(Math.abs(rubberband(-120, 300) + rubberband(120, 300)) < 1e-9).toBe(true);

  const r60 = rubberband(60, 300);
  const r120 = rubberband(120, 300);
  const r500 = rubberband(500, 300);
  const rHuge = rubberband(100_000, 300);
  expect(r60 > 0 && r60 < 60).toBe(true);
  expect(r120 > r60 && r120 < 120).toBe(true);
  // Diminishing marginal movement (progressive resistance) and asymptotic bound < dimension
  expect(r120 - r60 < r60).toBe(true);
  expect(r500 > r120 && r500 < 300).toBe(true);
  expect(rHuge > r500 && rHuge < 300).toBe(true);
});
