import { type Accessor, batch, computed, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import {
  getPersistedDetachedPanels,
  getPersistedPanelColumnOpen,
  getPersistedPanelColumnWidth,
  savePersistedDetachedPanels,
  savePersistedPanelColumnOpen,
  savePersistedPanelColumnWidth,
} from "../../lib/preferences";
import { pushToast } from "../../ui";
import type { DaemonPort } from "../ports/daemonRoutes";
import type { DesktopHostPort } from "../ports/desktopHostPort";
import type {
  PanelDiagnostic,
  PanelEntry,
  PanelNavCommand,
  PanelSessionKeyPayload,
  PanelSourceResponse,
  PanelStateSnapshot,
  PanelViewportState,
  PanelWorkbenchState,
} from "../protocolTypes";
import type { AppSection } from "../uiTypes";

export interface DetachedPanelRecord {
  workspaceId: string;
  panelName: string;
  alwaysOnTop: boolean;
}

export interface DetachedPanelSpawnPoint {
  x: number;
  y: number;
}

export interface PanelsFacetDeps {
  daemon: DaemonPort;
  host: DesktopHostPort;
  getActiveWorkspaceId: () => string;
  getActiveSection: () => AppSection;
  getSelectedWorkflowName: () => string | null;
  getSelectedTraceId: () => string | null;
  getWorkflowLiveTraceId: () => string | null;
  isWindowVisible: () => boolean;
  onNavigateRun: (traceId: string) => void;
  onNavigateWorkflow: (workflowName: string, workspaceId?: string) => void;
}

export function isPanelCapableSection(section: AppSection): boolean {
  return (
    section === "overview" ||
    section === "sessions" ||
    section === "workflows" ||
    section === "tools"
  );
}

export function makePanelKey(workspaceId: string, panelName: string): string {
  return `${workspaceId}::${panelName}`;
}

export function makeDetachedPanelWindowId(workspaceId: string, panelName: string): string {
  return `panel:${workspaceId}:${panelName}`;
}

function clampColumnWidth(width: number): number {
  const n = Number.isFinite(width) ? Math.round(width) : 340;
  return Math.max(260, Math.min(560, n));
}

function buildUniquePanelName(existing: readonly PanelEntry[]): string {
  const taken = new Set(existing.map((p) => p.name));
  if (!taken.has("companion")) return "companion";
  for (let i = 2; i < 100; i += 1) {
    const candidate = `companion-${i}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `panel-${Date.now().toString(36)}`;
}

/**
 * Instance-scoped state and daemon coordination for Workspace Panels
 * (docked dock area, detached standalone windows, mount/reload serialization,
 * viewport debounce, and live panel source editing).
 */
export function createPanelsFacet(deps: PanelsFacetDeps) {
  const panelsByWorkspace = signal<Record<string, PanelEntry[]>>({});
  const snapshots = signal<Record<string, PanelStateSnapshot>>({});
  const loadingKeys = signal<Record<string, boolean>>({});
  const activePanelByWorkspace = signal<Record<string, string | null>>({});

  const columnOpen = signal<boolean>(getPersistedPanelColumnOpen());
  const autoCollapsed = signal<boolean>(false);
  const emptyDrawerOpen = signal<boolean>(false);
  const columnWidth = signal<number>(getPersistedPanelColumnWidth());
  const detachedPanels = signal<DetachedPanelRecord[]>(
    getPersistedDetachedPanels().map((d) => ({
      workspaceId: d.workspaceId,
      panelName: d.panelName,
      alwaysOnTop: Boolean(d.alwaysOnTop),
    })),
  );

  const sourceDrawerOpen = signal(false);
  const sourceSaving = signal(false);
  const sourcePanelName = signal<string | null>(null);
  const sourceWorkspaceId = signal<string | null>(null);
  const sourceDraft = signal("");
  const sourceDiagnostics = signal<PanelDiagnostic[]>([]);
  const markletEnvDts = signal("");

  // Instance-scoped coordination state (never shared at module scope).
  const inFlightMounts = new Set<string>();
  const inFlightReloads = new Set<string>();
  const panelEventQueues = new Map<string, Promise<void>>();
  const panelViewports = new Map<string, PanelViewportState>();
  const panelViewportTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const detachedSpawnPoints = new Map<string, DetachedPanelSpawnPoint>();
  let visibleDockedNames: string[] = [];
  let panelWidthSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let sourceOpenSeq = 0;

  const setKeyLoading = (key: string, busy: boolean) => {
    loadingKeys.update((prev) => {
      if (Boolean(prev[key]) === busy) return prev;
      if (!busy) {
        const next = { ...prev };
        delete next[key];
        return next;
      }
      return { ...prev, [key]: true };
    });
  };

  const applyNavCommands = (commands?: readonly PanelNavCommand[], wsId?: string) => {
    if (!commands || commands.length === 0) return;
    for (const cmd of commands) {
      if (cmd.kind === "open_run" && cmd.trace_id) {
        deps.onNavigateRun(cmd.trace_id);
      } else if (cmd.kind === "open_workflow" && cmd.workflow_name) {
        deps.onNavigateWorkflow(cmd.workflow_name, wsId);
      } else if (cmd.kind === "open_url" && cmd.url && /^https?:\/\//i.test(cmd.url)) {
        deps.host.openExternalUrl(cmd.url);
      }
    }
  };

  const storeSnapshot = (
    key: string,
    snap: PanelStateSnapshot,
    wsId: string,
    runNav = true,
  ) => {
    const prev = untracked(snapshots)[key];
    if (prev) {
      const prevEpoch = prev.epoch ?? 0;
      const snapEpoch = snap.epoch ?? 0;
      if (
        prevEpoch > snapEpoch ||
        (prevEpoch === snapEpoch && prev.revision > snap.revision)
      ) {
        return;
      }
    }
    snapshots.update((prevMap) => ({ ...prevMap, [key]: snap }));
    if (runNav) {
      applyNavCommands(snap.nav_commands, wsId);
    }
  };

  const panelsForWorkspace = (wsId: string = deps.getActiveWorkspaceId()): PanelEntry[] =>
    wsId ? panelsByWorkspace()[wsId] ?? [] : [];

  const isDetached = (panelName: string, wsId: string = deps.getActiveWorkspaceId()): boolean =>
    detachedPanels().some((d) => d.workspaceId === wsId && d.panelName === panelName);

  const dockedPanels = (wsId: string = deps.getActiveWorkspaceId()): PanelEntry[] => {
    const detachedSet = new Set(
      detachedPanels()
        .filter((d) => d.workspaceId === wsId)
        .map((d) => d.panelName),
    );
    return panelsForWorkspace(wsId).filter((p) => !detachedSet.has(p.name));
  };

  const isRightPanelVisible = computed(() => {
    if (!isPanelCapableSection(deps.getActiveSection())) return false;
    const wsId = deps.getActiveWorkspaceId();
    if (!wsId) return false;
    const docked = dockedPanels(wsId);
    if (docked.length === 0) return emptyDrawerOpen();
    if (autoCollapsed()) return false;
    return columnOpen();
  });

  const activePanelName = computed<string | null>(() => {
    const wsId = deps.getActiveWorkspaceId();
    if (!wsId) return null;
    const docked = dockedPanels(wsId);
    const chosen = activePanelByWorkspace()[wsId];
    if (chosen && docked.some((p) => p.name === chosen)) return chosen;
    return docked[0]?.name ?? null;
  });

  const currentWorkbenchState = (): PanelWorkbenchState => ({
    active_section: deps.getActiveSection(),
    selected_workflow: deps.getSelectedWorkflowName(),
    selected_run: deps.getSelectedTraceId() ?? deps.getWorkflowLiveTraceId(),
  });

  const buildKeepPanelsPayload = (
    extra: PanelSessionKeyPayload[] = [],
  ): PanelSessionKeyPayload[] => {
    const out: PanelSessionKeyPayload[] = [];
    const seen = new Set<string>();
    const push = (workspace_id: string, panel_name: string) => {
      if (!workspace_id || !panel_name) return;
      const k = makePanelKey(workspace_id, panel_name);
      if (seen.has(k)) return;
      seen.add(k);
      out.push({ workspace_id, panel_name });
    };
    for (const item of extra) push(item.workspace_id, item.panel_name);
    for (const d of detachedPanels()) push(d.workspaceId, d.panelName);
    if (untracked(deps.isWindowVisible) && untracked(isRightPanelVisible)) {
      const ws = untracked(deps.getActiveWorkspaceId);
      const active = untracked(activePanelName);
      if (ws && active) push(ws, active);
      for (const name of visibleDockedNames) {
        if (ws) push(ws, name);
      }
    }
    return out;
  };

  const defaultViewportFor = (panelName: string, wsId: string): PanelViewportState => {
    const k = makePanelKey(wsId, panelName);
    const cached = panelViewports.get(k);
    if (cached) return cached;
    return {
      detached: isDetached(panelName, wsId),
      width: untracked(columnWidth),
      height: 520,
    };
  };

  const persistDetached = (next: DetachedPanelRecord[]) => {
    detachedPanels.set(next);
    savePersistedDetachedPanels(next);
  };

  const mount = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelStateSnapshot | null> => {
    if (!wsId || !panelName) return null;
    const k = makePanelKey(wsId, panelName);
    if (inFlightMounts.has(k)) return untracked(() => snapshots()[k] ?? null);
    inFlightMounts.add(k);
    setKeyLoading(k, true);
    try {
      const detached = untracked(() => isDetached(panelName, wsId));
      const res = await deps.daemon.call("panels.mount", {
        workspaceId: wsId,
        panelName,
        workbench: untracked(currentWorkbenchState),
        viewport: defaultViewportFor(panelName, wsId),
        paused: detached ? false : !untracked(isRightPanelVisible),
        keep_panels: untracked(() =>
          buildKeepPanelsPayload([{ workspace_id: wsId, panel_name: panelName }]),
        ),
      });
      storeSnapshot(k, res.snapshot, wsId, false);
      return res.snapshot;
    } finally {
      inFlightMounts.delete(k);
      setKeyLoading(k, false);
    }
  };

  const reload = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelStateSnapshot | null> => {
    if (!wsId || !panelName) return null;
    const k = makePanelKey(wsId, panelName);
    if (inFlightReloads.has(k)) return untracked(() => snapshots()[k] ?? null);
    inFlightReloads.add(k);
    setKeyLoading(k, true);
    try {
      const detached = untracked(() => isDetached(panelName, wsId));
      const res = await deps.daemon.call("panels.reload", {
        workspaceId: wsId,
        panelName,
        workbench: untracked(currentWorkbenchState),
        viewport: defaultViewportFor(panelName, wsId),
        paused: detached ? false : !untracked(isRightPanelVisible),
        keep_panels: untracked(() =>
          buildKeepPanelsPayload([{ workspace_id: wsId, panel_name: panelName }]),
        ),
      });
      storeSnapshot(k, res.snapshot, wsId, false);
      return res.snapshot;
    } finally {
      inFlightReloads.delete(k);
      setKeyLoading(k, false);
    }
  };

  const refresh = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
    opts?: { reloadAffectedSnapshots?: boolean },
  ): Promise<PanelEntry[]> => {
    if (!wsId) return [];
    const res = await deps.daemon.call("panels.list", { workspaceId: wsId });
    const list = res.panels ?? [];
    const validNames = new Set(list.map((p) => p.name));

    panelsByWorkspace.update((prev) => ({ ...prev, [wsId]: list }));

    // Drop stale snapshots for panels removed from disk in this workspace.
    snapshots.update((prev) => {
      let mutated = false;
      const next = { ...prev };
      const prefix = `${wsId}::`;
      for (const k of Object.keys(next)) {
        if (k.startsWith(prefix) && !validNames.has(k.slice(prefix.length))) {
          delete next[k];
          mutated = true;
        }
      }
      return mutated ? next : prev;
    });

    const curDetached = untracked(detachedPanels);
    const prunedDetached = curDetached.filter(
      (d) => d.workspaceId !== wsId || validNames.has(d.panelName),
    );
    if (prunedDetached.length !== curDetached.length) {
      persistDetached(prunedDetached);
    }

    if (opts?.reloadAffectedSnapshots) {
      const entryByName = new Map(list.map((p) => [p.name, p]));
      const curSnaps = untracked(snapshots);
      const mountedKeys = untracked(buildKeepPanelsPayload).filter((kp) => {
        if (kp.workspace_id !== wsId) return false;
        const entry = entryByName.get(kp.panel_name);
        if (!entry) return false;
        const hasSnapshot = Boolean(curSnaps[makePanelKey(wsId, kp.panel_name)]);
        return !entry.mounted || !hasSnapshot;
      });
      await Promise.allSettled(mountedKeys.map((kp) => reload(kp.panel_name, kp.workspace_id)));
    } else if (wsId === untracked(deps.getActiveWorkspaceId)) {
      const visible = untracked(isRightPanelVisible);
      const firstActive = untracked(activePanelName);
      if (visible && firstActive && !untracked(snapshots)[makePanelKey(wsId, firstActive)]) {
        void mount(firstActive, wsId);
      }
    }

    return list;
  };

  const fetchSnapshot = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelStateSnapshot> => {
    const res = await deps.daemon.call("panels.snapshot", { workspaceId: wsId, panelName });
    storeSnapshot(makePanelKey(wsId, panelName), res.snapshot, wsId, true);
    return res.snapshot;
  };

  const dispatchUiEvent = (
    panelName: string,
    handlerId: string,
    value: unknown,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<void> => {
    if (!wsId || !panelName) return Promise.resolve();
    const k = makePanelKey(wsId, panelName);
    const prev = panelEventQueues.get(k) ?? Promise.resolve();
    const next = prev
      .catch(() => {})
      .then(async () => {
        try {
          const res = await deps.daemon.call("panels.event", {
            workspaceId: wsId,
            panelName,
            handlerId,
            value,
          });
          storeSnapshot(k, res.snapshot, wsId, true);
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          pushToast({
            title: L(`Panel action failed (${panelName})`, `面板交互失败 (${panelName})`),
            description: msg,
            tone: "danger",
          });
        }
      });
    panelEventQueues.set(k, next);
    return next.finally(() => {
      if (panelEventQueues.get(k) === next) {
        panelEventQueues.delete(k);
      }
    });
  };

  const reportViewport = (
    panelName: string,
    wsId: string,
    viewport: PanelViewportState,
  ): void => {
    if (!wsId || !panelName) return;
    const k = makePanelKey(wsId, panelName);
    panelViewports.set(k, viewport);
    const existing = panelViewportTimers.get(k);
    if (existing) clearTimeout(existing);
    const timer = setTimeout(() => {
      panelViewportTimers.delete(k);
      const snap = untracked(snapshots)[k];
      if (!snap?.mounted) return;
      void deps.daemon
        .call("panels.viewport", { workspaceId: wsId, panelName, viewport })
        .then((res) => storeSnapshot(k, res.snapshot, wsId, false))
        .catch(() => {});
    }, 150);
    panelViewportTimers.set(k, timer);
  };

  const selectTab = (panelName: string, wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId || !panelName) return;
    activePanelByWorkspace.update((prev) => ({ ...prev, [wsId]: panelName }));
    const k = makePanelKey(wsId, panelName);
    if (!untracked(snapshots)[k] && untracked(isRightPanelVisible)) {
      void mount(panelName, wsId);
    }
  };

  const setColumnWidth = (width: number) => {
    const clamped = clampColumnWidth(width);
    columnWidth.set(clamped);
    if (panelWidthSaveTimer) clearTimeout(panelWidthSaveTimer);
    panelWidthSaveTimer = setTimeout(() => {
      panelWidthSaveTimer = null;
      savePersistedPanelColumnWidth(untracked(columnWidth));
    }, 180);
  };

  const toggleColumn = (_wsId?: string) => {
    if (!isPanelCapableSection(untracked(deps.getActiveSection))) return;
    autoCollapsed.set(false);
    if (dockedPanels().length === 0) {
      emptyDrawerOpen.update((v) => !v);
      return;
    }
    const next = !untracked(columnOpen);
    columnOpen.set(next);
    savePersistedPanelColumnOpen(next);
    if (next) {
      const ws = untracked(deps.getActiveWorkspaceId);
      const active = untracked(activePanelName);
      if (ws && active && !untracked(snapshots)[makePanelKey(ws, active)]) {
        void mount(active, ws);
      }
    }
  };

  const fetchSource = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelSourceResponse> => {
    const res = await deps.daemon.call("panels.sourceGet", { workspaceId: wsId, panelName });
    return res.panel;
  };

  const openSourceEditor = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const seq = ++sourceOpenSeq;
    sourcePanelName.set(panelName);
    sourceWorkspaceId.set(wsId);
    sourceDrawerOpen.set(true);
    try {
      const panel = await fetchSource(panelName, wsId);
      if (seq !== sourceOpenSeq) return;
      batch(() => {
        sourceDraft.set(panel.content);
        sourceDiagnostics.set(panel.diagnostics ?? []);
      });
    } catch {
      if (seq === sourceOpenSeq) sourceDiagnostics.set([]);
    }
  };

  const closeSourceEditor = () => {
    sourceOpenSeq += 1;
    sourceDrawerOpen.set(false);
    sourcePanelName.set(null);
    sourceWorkspaceId.set(null);
  };

  const saveSource = async (
    panelName: string,
    content: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelSourceResponse> => {
    sourceSaving.set(true);
    try {
      const res = await deps.daemon.call("panels.sourceSave", {
        workspaceId: wsId,
        panelName,
        content,
      });
      if (untracked(sourcePanelName) === panelName) {
        batch(() => {
          sourceDraft.set(res.panel.content);
          sourceDiagnostics.set(res.panel.diagnostics ?? []);
        });
      }
      await refresh(wsId);
      if (untracked(snapshots)[makePanelKey(wsId, panelName)]) {
        await reload(panelName, wsId);
      }
      pushToast({
        title: L(`Saved panel ${panelName}`, `已保存面板 ${panelName}`),
        tone: "success",
        timeoutMs: 2200,
      });
      return res.panel;
    } finally {
      sourceSaving.set(false);
    }
  };

  const createStarter = async (
    opts?: { name?: string; title?: string; content?: string },
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<PanelSourceResponse> => {
    const existing = untracked(() => panelsForWorkspace(wsId));
    const name = (opts?.name?.trim() || buildUniquePanelName(existing)).toLowerCase();
    const title = opts?.title?.trim() || (name === "companion" ? "Workspace Companion" : name);
    const res = await deps.daemon.call("panels.create", {
      workspaceId: wsId,
      name,
      title,
      content: opts?.content,
    });
    emptyDrawerOpen.set(false);
    autoCollapsed.set(false);
    columnOpen.set(true);
    savePersistedPanelColumnOpen(true);
    await refresh(wsId);
    selectTab(res.panel.name, wsId);
    await mount(res.panel.name, wsId);
    return res.panel;
  };

  const remove = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    await deps.daemon.call("panels.remove", { workspaceId: wsId, panelName });
    if (untracked(sourcePanelName) === panelName && untracked(sourceWorkspaceId) === wsId) {
      closeSourceEditor();
    }
    persistDetached(
      untracked(detachedPanels).filter(
        (d) => !(d.workspaceId === wsId && d.panelName === panelName),
      ),
    );
    await refresh(wsId);
    pushToast({
      title: L(`Deleted panel ${panelName}`, `已删除面板 ${panelName}`),
      tone: "info",
      timeoutMs: 2200,
    });
  };

  const sendViewportImmediate = async (
    panelName: string,
    wsId: string,
    viewport: PanelViewportState,
  ) => {
    const k = makePanelKey(wsId, panelName);
    const pendingTimer = panelViewportTimers.get(k);
    if (pendingTimer) {
      clearTimeout(pendingTimer);
      panelViewportTimers.delete(k);
    }
    panelViewports.set(k, viewport);
    await deps.daemon
      .call("panels.viewport", { workspaceId: wsId, panelName, viewport })
      .then((res) => storeSnapshot(k, res.snapshot, wsId, false))
      .catch(() => {});
  };

  const detach = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
    opts?: { screenPoint?: DetachedPanelSpawnPoint | null; alwaysOnTop?: boolean },
  ) => {
    if (!wsId || !panelName) return;
    if (opts?.screenPoint) {
      detachedSpawnPoints.set(makePanelKey(wsId, panelName), opts.screenPoint);
    }
    const existing = untracked(detachedPanels);
    if (!existing.some((d) => d.workspaceId === wsId && d.panelName === panelName)) {
      persistDetached([
        ...existing,
        { workspaceId: wsId, panelName, alwaysOnTop: Boolean(opts?.alwaysOnTop) },
      ]);
    }

    let nextMountDocked: string | null = null;
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      if (untracked(sourcePanelName) === panelName) {
        sourceDrawerOpen.set(false);
      }
      const remaining = untracked(() => dockedPanels(wsId));
      if (remaining.length === 0) {
        batch(() => {
          autoCollapsed.set(true);
          columnOpen.set(false);
          emptyDrawerOpen.set(false);
        });
      } else if (untracked(activePanelByWorkspace)[wsId] === panelName || !untracked(activePanelName)) {
        nextMountDocked = remaining[0].name;
        activePanelByWorkspace.update((prev) => ({ ...prev, [wsId]: nextMountDocked }));
      }
    }

    const winId = makeDetachedPanelWindowId(wsId, panelName);
    deps.host.focusWindow(winId);

    if (
      nextMountDocked &&
      untracked(isRightPanelVisible) &&
      !untracked(snapshots)[makePanelKey(wsId, nextMountDocked)]
    ) {
      void mount(nextMountDocked, wsId);
    }

    const k = makePanelKey(wsId, panelName);
    if (!untracked(snapshots)[k]) {
      await mount(panelName, wsId);
    } else {
      const cached = panelViewports.get(k);
      await sendViewportImmediate(panelName, wsId, {
        detached: true,
        width: cached?.width ?? 420,
        height: cached?.height ?? 560,
      });
      void syncWorkbenchContext(untracked(deps.getActiveWorkspaceId));
    }
  };

  const dock = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
    opts?: { focusMain?: boolean },
  ) => {
    if (!wsId || !panelName) return;
    const cur = untracked(detachedPanels);
    if (!cur.some((d) => d.workspaceId === wsId && d.panelName === panelName)) {
      return;
    }
    persistDetached(
      cur.filter((d) => !(d.workspaceId === wsId && d.panelName === panelName)),
    );
    const k = makePanelKey(wsId, panelName);
    detachedSpawnPoints.delete(k);

    if (opts?.focusMain) {
      batch(() => {
        autoCollapsed.set(false);
        columnOpen.set(true);
        emptyDrawerOpen.set(false);
        activePanelByWorkspace.update((prev) => ({ ...prev, [wsId]: panelName }));
      });
      savePersistedPanelColumnOpen(true);
      deps.host.focusWindow("main");
      if (!untracked(snapshots)[k]) {
        void mount(panelName, wsId);
      } else {
        const cached = panelViewports.get(k);
        await sendViewportImmediate(panelName, wsId, {
          detached: false,
          width: cached?.width ?? untracked(columnWidth),
          height: cached?.height ?? 520,
        });
        void syncWorkbenchContext(wsId);
      }
      return;
    }

    if (untracked(deps.isWindowVisible) && wsId === untracked(deps.getActiveWorkspaceId)) {
      batch(() => {
        if (untracked(autoCollapsed)) {
          autoCollapsed.set(false);
          columnOpen.set(true);
        }
        emptyDrawerOpen.set(false);
        activePanelByWorkspace.update((prev) => ({ ...prev, [wsId]: prev[wsId] ?? panelName }));
      });
      if (!untracked(snapshots)[k]) {
        void mount(panelName, wsId);
      } else {
        const cached = panelViewports.get(k);
        await sendViewportImmediate(panelName, wsId, {
          detached: false,
          width: cached?.width ?? untracked(columnWidth),
          height: cached?.height ?? 520,
        });
        void syncWorkbenchContext(wsId);
      }
    }
  };

  const dockAll = async (opts?: { focusMain?: boolean }) => {
    const cur = untracked(detachedPanels);
    if (cur.length === 0) return;
    const activeWs = untracked(deps.getActiveWorkspaceId);
    const first = cur.find((d) => d.workspaceId === activeWs) ?? cur[0];
    persistDetached([]);
    detachedSpawnPoints.clear();
    batch(() => {
      autoCollapsed.set(false);
      columnOpen.set(true);
      emptyDrawerOpen.set(false);
      if (first) {
        activePanelByWorkspace.update((prev) => ({ ...prev, [first.workspaceId]: first.panelName }));
      }
    });
    savePersistedPanelColumnOpen(true);
    if (opts?.focusMain) {
      deps.host.focusWindow("main");
    }
    if (first && first.workspaceId === activeWs && !untracked(snapshots)[makePanelKey(activeWs, first.panelName)]) {
      void mount(first.panelName, activeWs);
    }
    await Promise.allSettled(
      cur.map((d) => {
        const dk = makePanelKey(d.workspaceId, d.panelName);
        const cached = panelViewports.get(dk);
        return sendViewportImmediate(d.panelName, d.workspaceId, {
          detached: false,
          width: cached?.width ?? untracked(columnWidth),
          height: cached?.height ?? 520,
        });
      }),
    );
  };

  const restorePersistedDetached = async (validWorkspaceIds: ReadonlySet<string>) => {
    const rawDetached = untracked(detachedPanels);
    const candidateEntries = rawDetached.filter((d) => validWorkspaceIds.has(d.workspaceId));
    if (candidateEntries.length === 0) {
      if (rawDetached.length > 0) {
        persistDetached([]);
      }
      return;
    }
    const wsIds = [...new Set(candidateEntries.map((d) => d.workspaceId))];
    await Promise.allSettled(
      wsIds.map((wsId) =>
        untracked(panelsByWorkspace)[wsId] ? Promise.resolve([]) : refresh(wsId),
      ),
    );
    const byWs = untracked(panelsByWorkspace);
    const validEntries = candidateEntries.filter((d) =>
      (byWs[d.workspaceId] ?? []).some((p) => p.name === d.panelName),
    );
    if (validEntries.length !== rawDetached.length) {
      persistDetached(validEntries);
    }
    if (validEntries.length === 0) return;

    const activeWs = untracked(deps.getActiveWorkspaceId);
    if (
      activeWs &&
      validEntries.some((d) => d.workspaceId === activeWs) &&
      dockedPanels(activeWs).length === 0
    ) {
      batch(() => {
        autoCollapsed.set(true);
        columnOpen.set(false);
        emptyDrawerOpen.set(false);
      });
    }
    await Promise.allSettled(validEntries.map((d) => mount(d.panelName, d.workspaceId)));
  };

  const focusDetached = (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    deps.host.focusWindow(makeDetachedPanelWindowId(wsId, panelName));
  };

  const toggleDetachedAlwaysOnTop = (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    let nextTop = false;
    const nextList = untracked(detachedPanels).map((d) => {
      if (d.workspaceId === wsId && d.panelName === panelName) {
        nextTop = !d.alwaysOnTop;
        return { ...d, alwaysOnTop: nextTop };
      }
      return d;
    });
    persistDetached(nextList);
    deps.host.setWindowAlwaysOnTop(makeDetachedPanelWindowId(wsId, panelName), nextTop);
  };

  const syncWorkbenchContext = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    if (!wsId) return;
    await deps.daemon.call("panels.workbench", {
      workspaceId: wsId,
      workbench: untracked(currentWorkbenchState),
      paused: !untracked(isRightPanelVisible),
      keep_panels: untracked(buildKeepPanelsPayload),
    });
  };

  const disposeNonDetached = async () => {
    await deps.daemon
      .call("panels.dispose", { keep_panels: untracked(buildKeepPanelsPayload) })
      .catch(() => {});
  };

  const fetchMarkletEnvDts = async () => {
    const res = await deps.daemon.call("system.markletEnvDts");
    markletEnvDts.set(res.content);
    return res.content;
  };

  const handlePanelUpdated = (workspaceId: string, panelName: string, revision: number) => {
    const k = makePanelKey(workspaceId, panelName);
    const cur = untracked(snapshots)[k];
    if (cur && cur.revision >= revision) return;
    if (
      untracked(() => isDetached(panelName, workspaceId)) ||
      (untracked(deps.isWindowVisible) &&
        workspaceId === untracked(deps.getActiveWorkspaceId) &&
        untracked(isRightPanelVisible))
    ) {
      void fetchSnapshot(panelName, workspaceId).catch(() => {});
    }
  };

  const handlePanelDisposed = (workspaceId: string, panelName: string) => {
    const k = makePanelKey(workspaceId, panelName);
    snapshots.update((prev) => {
      if (!prev[k]) return prev;
      const next = { ...prev };
      delete next[k];
      return next;
    });
  };

  const dispose = () => {
    if (panelWidthSaveTimer) {
      clearTimeout(panelWidthSaveTimer);
      panelWidthSaveTimer = null;
    }
    for (const timer of panelViewportTimers.values()) {
      clearTimeout(timer);
    }
    panelViewportTimers.clear();
    panelViewports.clear();
    detachedSpawnPoints.clear();
    panelEventQueues.clear();
    inFlightMounts.clear();
    inFlightReloads.clear();
  };

  const openOrFocusPanel = async (
    panelName: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<void> => {
    if (!wsId || !panelName) return;
    if (!panelsByWorkspace()[wsId]) {
      await refresh(wsId);
    }
    if (isDetached(panelName, wsId)) {
      await focusDetached(wsId, panelName);
      return;
    }
    autoCollapsed.set(false);
    columnOpen.set(true);
    savePersistedPanelColumnOpen(true);
    await selectTab(panelName, wsId);
  };

  return {
    panelsForActiveWorkspace: computed(() => panelsForWorkspace(deps.getActiveWorkspaceId())),
    panels: computed(() => panelsForWorkspace(deps.getActiveWorkspaceId())),
    dockedPanels,
    detachedPanels: detachedPanels as Accessor<DetachedPanelRecord[]>,
    snapshots: snapshots as Accessor<Record<string, PanelStateSnapshot>>,
    activePanelName,
    isRightPanelVisible,
    columnWidth: columnWidth as Accessor<number>,
    isSourceDrawerOpen: sourceDrawerOpen as Accessor<boolean>,
    isSourceSaving: sourceSaving as Accessor<boolean>,
    sourceDraft: sourceDraft as Accessor<string>,
    setSourceDraft: (draft: string) => sourceDraft.set(draft),
    sourceDiagnostics: sourceDiagnostics as Accessor<PanelDiagnostic[]>,
    markletEnvDts: markletEnvDts as Accessor<string>,

    panelEntry: (name: string, wsId = deps.getActiveWorkspaceId()) =>
      panelsForWorkspace(wsId).find((p) => p.name === name) ?? null,
    panelSnapshot: (name: string, wsId = deps.getActiveWorkspaceId()) =>
      snapshots()[makePanelKey(wsId, name)] ?? null,
    isKeyLoading: (name: string, wsId = deps.getActiveWorkspaceId()) =>
      Boolean(loadingKeys()[makePanelKey(wsId, name)]),
    hasDetachedInWorkspace: (wsId: string) =>
      detachedPanels().some((d) => d.workspaceId === wsId),
    getDetachedSpawnPoint: (wsId: string, name: string) =>
      detachedSpawnPoints.get(makePanelKey(wsId, name)) ?? null,
    setVisibleDockedNames: (names: readonly string[]) => {
      visibleDockedNames = [...names];
    },

    panelKey: makePanelKey,
    detachedWindowId: makeDetachedPanelWindowId,
    isPanelCapableSection,

    refresh,
    mount,
    reload,
    fetchSnapshot,
    dispatchUiEvent,
    reportViewport,
    selectTab,
    setColumnWidth,
    toggleColumn,
    fetchSource,
    openSourceEditor,
    closeSourceEditor,
    saveSource,
    createStarter,
    remove,
    detach,
    dock,
    dockAll,
    restorePersistedDetached,
    focusDetached,
    openOrFocusPanel,
    toggleDetachedAlwaysOnTop,
    syncWorkbenchContext,
    disposeNonDetached,
    fetchMarkletEnvDts,
    setMarkletEnvDts: (content: string) => markletEnvDts.set(content),
    handlePanelUpdated,
    handlePanelDisposed,
    setAutoCollapsedDirect: (v: boolean) => autoCollapsed.set(v),
    resetForWorkspaceSwitch: () => {
      batch(() => {
        sourceDrawerOpen.set(false);
        emptyDrawerOpen.set(false);
        autoCollapsed.set(false);
      });
    },
    resetToDefaultPreferences: () => {
      batch(() => {
        columnOpen.set(true);
        columnWidth.set(340);
        detachedPanels.set([]);
        autoCollapsed.set(false);
        emptyDrawerOpen.set(false);
      });
    },
    hydrateFromPreferences: (opts: {
      panelColumnOpen?: boolean;
      panelColumnWidth?: number;
      detachedPanels?: DetachedPanelRecord[];
    }) => {
      batch(() => {
        if (typeof opts.panelColumnOpen === "boolean") {
          columnOpen.set(opts.panelColumnOpen);
        }
        if (typeof opts.panelColumnWidth === "number") {
          columnWidth.set(clampColumnWidth(opts.panelColumnWidth));
        }
        if (Array.isArray(opts.detachedPanels)) {
          detachedPanels.set(opts.detachedPanels);
        }
        emptyDrawerOpen.set(false);
      });
    },
    dispose,
  };
}
