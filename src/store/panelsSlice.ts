import { batch, openUrl, untracked } from "nsh";
import { isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import { L } from "../lib/i18n";
import {
  type DetachedPanelPref,
  getPersistedDetachedPanels,
  savePersistedDetachedPanels,
  savePersistedPanelColumnOpen,
  savePersistedPanelColumnWidth,
} from "../lib/preferences";
import { pushToast } from "../ui";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  AppSection,
  PanelEntry,
  PanelSourceResponse,
  PanelStateSnapshot,
  PanelViewportState,
  PanelWorkbenchState,
} from "./types";

interface PanelNavHandler {
  openRun: (traceId: string, workspaceId?: string) => Promise<void>;
  openWorkflow: (workflowName: string, workspaceId?: string) => Promise<void>;
}

interface PanelHostHandler {
  revealMainWindow: () => void;
  selectWorkspace: (workspaceId: string) => Promise<void>;
  ensurePanelCapableSection: () => void;
}

export interface PanelSessionKeyPayload {
  workspace_id: string;
  panel_name: string;
}

let navHandler: PanelNavHandler | null = null;
let hostHandler: PanelHostHandler | null = null;
const inFlightMounts = new Map<string, Promise<PanelStateSnapshot | null>>();
const inFlightReloads = new Map<string, Promise<PanelStateSnapshot | null>>();
const panelEventQueues = new Map<string, Promise<void>>();
const panelViewports = new Map<string, PanelViewportState>();
const panelViewportTimers = new Map<string, ReturnType<typeof setTimeout>>();
const detachedSpawnPoints = new Map<string, { x: number; y: number }>();
let visibleDockedNames: string[] = [];
let panelWidthSaveTimer: ReturnType<typeof setTimeout> | null = null;

export function setVisibleDockedPanelNames(names: readonly string[]): void {
  visibleDockedNames = [...names];
}

export function getDetachedPanelSpawnPoint(
  workspaceId: string,
  panelName: string,
): { x: number; y: number } | null {
  return detachedSpawnPoints.get(panelKey(workspaceId, panelName)) ?? null;
}

function buildViewportPayload(
  workspaceId: string,
  name: string,
  detached: boolean,
): PanelViewportState {
  const cached = panelViewports.get(panelKey(workspaceId, name));
  const next: PanelViewportState = {
    detached,
    width: cached?.width ?? 0,
    height: cached?.height ?? 0,
  };
  panelViewports.set(panelKey(workspaceId, name), next);
  return next;
}

function clearViewportTimer(key: string): void {
  const t = panelViewportTimers.get(key);
  if (t) {
    clearTimeout(t);
    panelViewportTimers.delete(key);
  }
}

async function pushViewportToDaemon(
  workspaceId: string,
  name: string,
  vp: PanelViewportState,
): Promise<void> {
  try {
    const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/viewport`,
      vp,
    );
    if (isPanelActiveLocally(name, workspaceId)) {
      applyPanelSnapshot(workspaceId, res.snapshot);
    }
  } catch {
    // Panel may not be mounted yet or was disposed; ignore
  }
}

export function reportPanelViewport(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
  viewport: PanelViewportState,
  opts?: { immediate?: boolean; force?: boolean },
): void {
  const key = panelKey(workspaceId, name);
  const normalized: PanelViewportState = {
    detached: Boolean(viewport.detached),
    width: Number.isFinite(viewport.width) && viewport.width > 0 ? Math.round(viewport.width) : 0,
    height: Number.isFinite(viewport.height) && viewport.height > 0 ? Math.round(viewport.height) : 0,
  };
  const prev = panelViewports.get(key);
  const detachedChanged = prev ? prev.detached !== normalized.detached : true;
  const sizeClose =
    prev !== undefined &&
    Math.abs(normalized.width - prev.width) < 12 &&
    Math.abs(normalized.height - prev.height) < 24;
  if (!opts?.force && prev && !detachedChanged && sizeClose) {
    return;
  }
  panelViewports.set(key, normalized);

  if (!untracked(() => getPanelSnapshot(name, workspaceId))) {
    return;
  }

  clearViewportTimer(key);
  if (opts?.immediate || detachedChanged) {
    void pushViewportToDaemon(workspaceId, name, normalized);
    return;
  }

  const timer = setTimeout(() => {
    panelViewportTimers.delete(key);
    const latest = panelViewports.get(key) ?? normalized;
    void pushViewportToDaemon(workspaceId, name, latest);
  }, 120);
  panelViewportTimers.set(key, timer);
}

export function panelKey(workspaceId: string, panelName: string): string {
  return `${workspaceId}::${panelName}`;
}

export function detachedPanelWindowId(workspaceId: string, panelName: string): string {
  return `panel:${workspaceId}:${panelName}`;
}

export function setPanelNavHandler(handler: PanelNavHandler): void {
  navHandler = handler;
}

export function setPanelHostHandler(handler: PanelHostHandler): void {
  hostHandler = handler;
}

export function isPanelCapableSection(sec: AppSection): boolean {
  return sec === "overview" || sec === "sessions" || sec === "workflows" || sec === "tools";
}

export function isPanelDetached(
  panelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): boolean {
  return storeSignals
    .detachedPanels()
    .some((d) => d.workspaceId === workspaceId && d.panelName === panelName);
}

export function getDockedPanels(workspaceId: string = getActiveWorkspaceId()): PanelEntry[] {
  const list =
    workspaceId === getActiveWorkspaceId()
      ? storeSignals.panels()
      : (storeSignals.panelsByWorkspace()[workspaceId] ?? []);
  const detached = new Set(
    storeSignals
      .detachedPanels()
      .filter((d) => d.workspaceId === workspaceId)
      .map((d) => d.panelName),
  );
  if (detached.size === 0) return list;
  return list.filter((p) => !detached.has(p.name));
}

export function getPanelEntry(
  panelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): PanelEntry | null {
  const list =
    storeSignals.panelsByWorkspace()[workspaceId] ??
    (workspaceId === getActiveWorkspaceId() ? storeSignals.panels() : []);
  return list.find((p) => p.name === panelName) ?? null;
}

export function getPanelSnapshot(
  panelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): PanelStateSnapshot | null {
  return storeSignals.panelSnapshots()[panelKey(workspaceId, panelName)] ?? null;
}

export function isPanelKeyLoading(
  panelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): boolean {
  return Boolean(storeSignals.panelLoadingKeys()[panelKey(workspaceId, panelName)]);
}

function setKeyLoading(workspaceId: string, panelName: string, loading: boolean): void {
  const key = panelKey(workspaceId, panelName);
  storeSignals.panelLoadingKeys.update((prev) => {
    const next = { ...prev };
    if (loading) {
      next[key] = true;
    } else {
      delete next[key];
    }
    storeSignals.panelLoading.set(Object.keys(next).length > 0);
    return next;
  });
}

export function buildKeepPanelsPayload(
  extra: readonly { workspaceId: string; panelName: string }[] = [],
): PanelSessionKeyPayload[] {
  const seen = new Set<string>();
  const out: PanelSessionKeyPayload[] = [];
  const push = (ws: string, name: string) => {
    const k = panelKey(ws, name);
    if (!ws || !name || seen.has(k)) return;
    seen.add(k);
    out.push({ workspace_id: ws, panel_name: name });
  };
  for (const d of untracked(storeSignals.detachedPanels)) {
    push(d.workspaceId, d.panelName);
  }
  if (untracked(storeSignals.windowVisible) && untracked(isRightPanelVisible)) {
    const activeName = untracked(storeSignals.activePanelName);
    const activeWs = untracked(getActiveWorkspaceId);
    if (activeName) push(activeWs, activeName);
    for (const visName of visibleDockedNames) {
      push(activeWs, visName);
    }
  }
  for (const item of extra) {
    push(item.workspaceId, item.panelName);
  }
  return out;
}

export function isRightPanelVisible(): boolean {
  if (!isPanelCapableSection(storeSignals.section())) {
    return false;
  }
  const dockedCount = getDockedPanels().length;
  return dockedCount > 0 ? storeSignals.panelColumnOpen() : storeSignals.panelEmptyDrawerOpen();
}

export function currentWorkbenchState(): PanelWorkbenchState {
  return {
    active_section: storeSignals.section(),
    selected_workflow: storeSignals.selectedWorkflowName(),
    selected_run: storeSignals.selectedTraceId() ?? storeSignals.workflowLiveTraceId(),
  };
}

export function togglePanelColumn(): void {
  if (!isPanelCapableSection(storeSignals.section())) return;
  storeSignals.panelAutoCollapsed.set(false);
  if (getDockedPanels().length === 0) {
    storeSignals.panelEmptyDrawerOpen.update((v) => !v);
    return;
  }
  const next = !storeSignals.panelColumnOpen();
  storeSignals.panelColumnOpen.set(next);
  savePersistedPanelColumnOpen(next);
}

export function setPanelColumnWidth(width: number): void {
  const clamped = Math.round(Math.max(260, Math.min(560, Number.isFinite(width) ? width : 340)));
  if (storeSignals.panelColumnWidth() === clamped) return;
  storeSignals.panelColumnWidth.set(clamped);
  if (panelWidthSaveTimer) clearTimeout(panelWidthSaveTimer);
  panelWidthSaveTimer = setTimeout(() => {
    panelWidthSaveTimer = null;
    savePersistedPanelColumnWidth(storeSignals.panelColumnWidth());
  }, 300);
}

export function applyPanelSnapshot(
  workspaceId: string,
  snap: PanelStateSnapshot,
  opts?: { resetRevision?: boolean },
): void {
  const key = panelKey(workspaceId, snap.panel_name);
  const prevSnap = untracked(storeSignals.panelSnapshots)[key];
  if (!opts?.resetRevision && prevSnap) {
    const prevEpoch = prevSnap.epoch ?? 0;
    const nextEpoch = snap.epoch ?? 0;
    if (prevEpoch > 0 && nextEpoch > 0) {
      if (
        nextEpoch < prevEpoch ||
        (nextEpoch === prevEpoch && snap.revision < prevSnap.revision)
      ) {
        return;
      }
    } else if (snap.revision < prevSnap.revision) {
      return;
    }
  }
  storeSignals.panelSnapshots.update((prev) => ({
    ...prev,
    [key]: snap,
  }));
  const cmds = snap.nav_commands ?? [];
  for (const cmd of cmds) {
    if (cmd.kind === "open_run" && navHandler) {
      void navHandler.openRun(cmd.trace_id, workspaceId);
    } else if (cmd.kind === "open_workflow" && navHandler) {
      void navHandler.openWorkflow(cmd.workflow_name, workspaceId);
    } else if (cmd.kind === "open_url" && /^https?:\/\//i.test(cmd.url)) {
      void openUrl(cmd.url).catch(() => {});
    }
  }
}

export async function refreshPanels(
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<PanelEntry[]> {
  try {
    const res = await apiJson<{ panels: PanelEntry[] }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels`,
    );
    const list = res.panels ?? [];
    const existingNames = new Set(list.map((p) => p.name));

    batch(() => {
      storeSignals.panelsByWorkspace.update((prev) => ({
        ...prev,
        [workspaceId]: list,
      }));

      const prevDetached = untracked(storeSignals.detachedPanels);
      const nextDetached = prevDetached.filter(
        (d) => d.workspaceId !== workspaceId || existingNames.has(d.panelName),
      );
      if (nextDetached.length !== prevDetached.length) {
        storeSignals.detachedPanels.set(nextDetached);
        savePersistedDetachedPanels(nextDetached);
      }

      if (workspaceId === untracked(getActiveWorkspaceId)) {
        storeSignals.panels.set(list);
        const docked = list.filter(
          (p) =>
            !nextDetached.some((d) => d.workspaceId === workspaceId && d.panelName === p.name),
        );
        if (docked.length > 0 && untracked(storeSignals.panelEmptyDrawerOpen)) {
          storeSignals.panelEmptyDrawerOpen.set(false);
        }
        const cur = untracked(storeSignals.activePanelName);
        const keepCur = cur && docked.some((p) => p.name === cur);
        if (!keepCur) {
          storeSignals.activePanelName.set(docked[0]?.name ?? null);
        }
      }
    });
    return list;
  } catch {
    return [];
  }
}

function isPanelActiveLocally(name: string, workspaceId: string): boolean {
  return (
    workspaceId === untracked(getActiveWorkspaceId) ||
    untracked(() => isPanelDetached(name, workspaceId))
  );
}

export async function mountPanel(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<PanelStateSnapshot | null> {
  const inflightKey = panelKey(workspaceId, name);
  const existing = inFlightMounts.get(inflightKey);
  if (existing) return existing;

  const task = (async () => {
    setKeyLoading(workspaceId, name, true);
    try {
      const detached = untracked(() => isPanelDetached(name, workspaceId));
      const sentViewport = buildViewportPayload(workspaceId, name, detached);
      const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
        "POST",
        `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/mount`,
        {
          workbench: untracked(currentWorkbenchState),
          viewport: sentViewport,
          paused: detached ? false : !untracked(isRightPanelVisible),
          keep_panels: buildKeepPanelsPayload([{ workspaceId, panelName: name }]),
        },
      );
      if (isPanelActiveLocally(name, workspaceId)) {
        applyPanelSnapshot(workspaceId, res.snapshot, { resetRevision: true });
        const latestVp = panelViewports.get(inflightKey);
        if (
          latestVp &&
          (latestVp.detached !== sentViewport.detached ||
            latestVp.width !== sentViewport.width ||
            latestVp.height !== sentViewport.height)
        ) {
          void pushViewportToDaemon(workspaceId, name, latestVp);
        }
      }
      return res.snapshot;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      const errSnap: PanelStateSnapshot = {
        panel_name: name,
        revision: 1,
        mounted: false,
        paused: false,
        root: null,
        error: msg,
        logs: [],
        nav_commands: [],
      };
      if (isPanelActiveLocally(name, workspaceId)) {
        storeSignals.panelSnapshots.update((prev) => ({ ...prev, [inflightKey]: errSnap }));
      }
      return errSnap;
    } finally {
      inFlightMounts.delete(inflightKey);
      setKeyLoading(workspaceId, name, false);
    }
  })();

  inFlightMounts.set(inflightKey, task);
  return task;
}

export async function reloadPanel(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<PanelStateSnapshot | null> {
  const inflightKey = panelKey(workspaceId, name);
  const existing = inFlightReloads.get(inflightKey);
  if (existing) return existing;

  const task = (async () => {
    setKeyLoading(workspaceId, name, true);
    try {
      const detached = untracked(() => isPanelDetached(name, workspaceId));
      const sentViewport = buildViewportPayload(workspaceId, name, detached);
      const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
        "POST",
        `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/reload`,
        {
          workbench: untracked(currentWorkbenchState),
          viewport: sentViewport,
          paused: detached ? false : !untracked(isRightPanelVisible),
          keep_panels: buildKeepPanelsPayload([{ workspaceId, panelName: name }]),
        },
      );
      if (isPanelActiveLocally(name, workspaceId)) {
        applyPanelSnapshot(workspaceId, res.snapshot, { resetRevision: true });
        const latestVp = panelViewports.get(inflightKey);
        if (
          latestVp &&
          (latestVp.detached !== sentViewport.detached ||
            latestVp.width !== sentViewport.width ||
            latestVp.height !== sentViewport.height)
        ) {
          void pushViewportToDaemon(workspaceId, name, latestVp);
        }
      }
      return res.snapshot;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      const errSnap: PanelStateSnapshot = {
        panel_name: name,
        revision: 1,
        mounted: false,
        paused: false,
        root: null,
        error: msg,
        logs: [],
        nav_commands: [],
      };
      if (isPanelActiveLocally(name, workspaceId)) {
        storeSignals.panelSnapshots.update((prev) => ({ ...prev, [inflightKey]: errSnap }));
      }
      return errSnap;
    } finally {
      inFlightReloads.delete(inflightKey);
      setKeyLoading(workspaceId, name, false);
    }
  })();

  inFlightReloads.set(inflightKey, task);
  return task;
}

export async function fetchPanelSnapshot(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  if (!isPanelActiveLocally(name, workspaceId)) return;
  try {
    const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/snapshot`,
    );
    if (isPanelActiveLocally(name, workspaceId)) {
      applyPanelSnapshot(workspaceId, res.snapshot);
    }
  } catch {
    // Panel may not be mounted yet; ignore
  }
}

export function clearDisposedPanelSnapshot(workspaceId: string, panelName: string): void {
  const key = panelKey(workspaceId, panelName);
  clearViewportTimer(key);
  if (!(key in untracked(storeSignals.panelSnapshots))) return;
  storeSignals.panelSnapshots.update((prev) => {
    if (!(key in prev)) return prev;
    const next = { ...prev };
    delete next[key];
    return next;
  });
}

export function dispatchPanelUiEvent(
  name: string,
  handlerId: string,
  value?: unknown,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  const queueKey = panelKey(workspaceId, name);
  const prev = panelEventQueues.get(queueKey) ?? Promise.resolve();
  const next = prev
    .catch(() => {})
    .then(async () => {
      try {
        const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
          "POST",
          `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/event`,
          {
            handler_id: handlerId,
            value: value === undefined ? null : value,
          },
        );
        if (isPanelActiveLocally(name, workspaceId)) {
          applyPanelSnapshot(workspaceId, res.snapshot);
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.includes("is not mounted") && isPanelActiveLocally(name, workspaceId)) {
          clearDisposedPanelSnapshot(workspaceId, name);
          await mountPanel(name, workspaceId);
          return;
        }
        pushToast({
          title: L(`Panel action failed (${name})`, `面板交互失败 (${name})`),
          description: msg,
          tone: "danger",
        });
      }
    });
  const tracked = next.finally(() => {
    if (panelEventQueues.get(queueKey) === tracked) {
      panelEventQueues.delete(queueKey);
    }
  });
  panelEventQueues.set(queueKey, tracked);
  return tracked;
}

export function selectPanelTab(name: string): void {
  const wsId = untracked(getActiveWorkspaceId);
  storeSignals.activePanelName.set(name);
  storeSignals.panelSourceDrawerOpen.set(false);
  if (!untracked(() => getPanelSnapshot(name, wsId))) {
    void mountPanel(name, wsId);
  }
}

function pickUniquePanelName(existing: PanelEntry[]): string {
  const names = new Set(existing.map((p) => p.name));
  if (!names.has("companion")) return "companion";
  for (let i = 2; i < 100; i += 1) {
    const candidate = `companion-${i}`;
    if (!names.has(candidate)) return candidate;
  }
  return `panel-${Date.now().toString(36)}`;
}

export async function createStarterPanel(
  opts?: { name?: string; title?: string; content?: string },
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<string | null> {
  const name = (opts?.name?.trim() || pickUniquePanelName(untracked(storeSignals.panels))).toLowerCase();
  const title = opts?.title?.trim() || (name === "companion" ? "Workspace Companion" : name);
  try {
    await apiJson<{ panel: PanelSourceResponse }>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels`,
      {
        name,
        title,
        content: opts?.content,
      },
    );
    batch(() => {
      storeSignals.panelAutoCollapsed.set(false);
      storeSignals.panelColumnOpen.set(true);
      storeSignals.panelEmptyDrawerOpen.set(false);
    });
    savePersistedPanelColumnOpen(true);
    await refreshPanels(workspaceId);
    storeSignals.activePanelName.set(name);
    await mountPanel(name, workspaceId);
    return name;
  } catch (err) {
    pushToast({
      title: L("Failed to create Workspace Panel", "创建工作区面板失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return null;
  }
}

export async function openPanelSourceEditor(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  try {
    const res = await apiJson<{ panel: PanelSourceResponse }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/source`,
    );
    storeSignals.panelSourceDraft.set(res.panel.content);
    storeSignals.panelSourceDiagnostics.set(res.panel.diagnostics ?? []);
    storeSignals.panelSourceDrawerOpen.set(true);
  } catch (err) {
    pushToast({
      title: L("Failed to load panel source", "加载面板源码失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
  }
}

export function closePanelSourceEditor(): void {
  storeSignals.panelSourceDrawerOpen.set(false);
}

export function setPanelSourceDraft(content: string): void {
  storeSignals.panelSourceDraft.set(content);
}

export async function savePanelSource(
  name: string,
  content: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
  opts?: { updateMainDrawer?: boolean },
): Promise<PanelSourceResponse | null> {
  const updateDrawer = opts?.updateMainDrawer ?? true;
  if (updateDrawer) {
    storeSignals.panelSourceSaving.set(true);
  }
  try {
    const res = await apiJson<{ panel: PanelSourceResponse }>(
      "PUT",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/source`,
      { content },
    );
    if (updateDrawer) {
      storeSignals.panelSourceDraft.set(res.panel.content);
      storeSignals.panelSourceDiagnostics.set(res.panel.diagnostics ?? []);
    }
    await refreshPanels(workspaceId);
    await reloadPanel(name, workspaceId);
    pushToast({
      title: L(`Saved panel ${name}`, `已保存面板 ${name}`),
      tone: "success",
      timeoutMs: 2200,
    });
    return res.panel;
  } catch (err) {
    pushToast({
      title: L("Failed to save panel source", "保存面板源码失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return null;
  } finally {
    if (updateDrawer) {
      storeSignals.panelSourceSaving.set(false);
    }
  }
}

export async function deleteWorkspacePanel(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  try {
    await apiJson(
      "DELETE",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}`,
    );
    const key = panelKey(workspaceId, name);
    clearViewportTimer(key);
    panelViewports.delete(key);
    batch(() => {
      storeSignals.panelSnapshots.update((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      const prevDetached = untracked(storeSignals.detachedPanels);
      const nextDetached = prevDetached.filter(
        (d) => !(d.workspaceId === workspaceId && d.panelName === name),
      );
      if (nextDetached.length !== prevDetached.length) {
        storeSignals.detachedPanels.set(nextDetached);
        savePersistedDetachedPanels(nextDetached);
      }
      if (workspaceId === untracked(getActiveWorkspaceId)) {
        storeSignals.panelSourceDrawerOpen.set(false);
      }
    });
    await refreshPanels(workspaceId);
    pushToast({
      title: L(`Deleted panel ${name}`, `已删除面板 ${name}`),
      tone: "info",
      timeoutMs: 2200,
    });
  } catch (err) {
    pushToast({
      title: L("Failed to delete panel", "删除面板失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
  }
}

export async function syncPanelWorkbenchContext(
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  if (!untracked(storeSignals.booted)) return;
  try {
    await apiJson(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/workbench`,
      {
        ...untracked(currentWorkbenchState),
        paused: !untracked(isRightPanelVisible),
        keep_panels: buildKeepPanelsPayload(),
      },
    );
  } catch {
    // Best-effort sync
  }
}

export async function disposeAllPanels(): Promise<void> {
  for (const key of Array.from(panelViewportTimers.keys())) {
    clearViewportTimer(key);
  }
  storeSignals.panelSnapshots.set({});
  await apiJson("POST", "/api/v1/panels/dispose", {}).catch(() => {});
}

export async function disposeNonDetachedPanels(): Promise<void> {
  const detached = untracked(storeSignals.detachedPanels);
  if (detached.length === 0) {
    await disposeAllPanels();
    return;
  }
  const detachedKeys = new Set(detached.map((d) => panelKey(d.workspaceId, d.panelName)));
  storeSignals.panelSnapshots.update((prev) => {
    const next: Record<string, PanelStateSnapshot> = {};
    for (const [k, snap] of Object.entries(prev)) {
      if (detachedKeys.has(k)) next[k] = snap;
    }
    return next;
  });
  await apiJson("POST", "/api/v1/panels/dispose", {
    keep_panels: detached.map((d) => ({
      workspace_id: d.workspaceId,
      panel_name: d.panelName,
    })),
  }).catch(() => {});
}

export async function disposeSinglePanel(
  workspaceId: string,
  panelName: string,
): Promise<void> {
  const key = panelKey(workspaceId, panelName);
  clearViewportTimer(key);
  storeSignals.panelSnapshots.update((prev) => {
    if (!(key in prev)) return prev;
    const next = { ...prev };
    delete next[key];
    return next;
  });
  await apiJson("POST", "/api/v1/panels/dispose", {
    workspace_id: workspaceId,
    panel_name: panelName,
    keep_panels: buildKeepPanelsPayload(),
  }).catch(() => {});
}

export async function detachPanel(
  panelName: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
  opts?: {
    alwaysOnTop?: boolean;
    persist?: boolean;
    screenPoint?: { x: number; y: number } | null;
  },
): Promise<void> {
  const ws = workspaceId.trim();
  const name = panelName.trim();
  if (!ws || !name) return;

  if (untracked(() => isPanelDetached(name, ws))) {
    if (desktopAvailable) {
      Window.get(detachedPanelWindowId(ws, name))?.focus();
    }
    return;
  }

  const key = panelKey(ws, name);
  if (
    opts?.screenPoint &&
    Number.isFinite(opts.screenPoint.x) &&
    Number.isFinite(opts.screenPoint.y)
  ) {
    detachedSpawnPoints.set(key, {
      x: Math.round(opts.screenPoint.x),
      y: Math.round(opts.screenPoint.y),
    });
  } else {
    detachedSpawnPoints.delete(key);
  }

  const nextList: DetachedPanelPref[] = [
    ...untracked(storeSignals.detachedPanels),
    { workspaceId: ws, panelName: name, alwaysOnTop: Boolean(opts?.alwaysOnTop) },
  ];

  let nextMountDocked: string | null = null;
  batch(() => {
    storeSignals.detachedPanels.set(nextList);
    if (opts?.persist !== false) {
      savePersistedDetachedPanels(nextList);
    }
    if (ws === untracked(getActiveWorkspaceId)) {
      if (untracked(storeSignals.activePanelName) === name) {
        storeSignals.panelSourceDrawerOpen.set(false);
      }
      const remaining = getDockedPanels(ws);
      if (remaining.length === 0) {
        storeSignals.panelAutoCollapsed.set(true);
        storeSignals.panelColumnOpen.set(false);
        storeSignals.activePanelName.set(null);
      } else if (untracked(storeSignals.activePanelName) === name) {
        nextMountDocked = remaining[0].name;
        storeSignals.activePanelName.set(nextMountDocked);
      }
    }
  });

  try {
    MarkletNative.setUiVisible?.(true);
  } catch {
    // ignore on older/mocked native module
  }

  if (nextMountDocked && untracked(isRightPanelVisible) && !untracked(() => getPanelSnapshot(nextMountDocked!, ws))) {
    void mountPanel(nextMountDocked, ws);
  }

  if (!untracked(() => getPanelSnapshot(name, ws))) {
    await mountPanel(name, ws);
  } else {
    const cached = panelViewports.get(panelKey(ws, name));
    reportPanelViewport(
      name,
      ws,
      {
        detached: true,
        width: cached?.width ?? 0,
        height: cached?.height ?? 0,
      },
      { immediate: true, force: true },
    );
    void syncPanelWorkbenchContext(untracked(getActiveWorkspaceId));
  }
}

export async function dockPanel(
  panelName: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
  opts?: { focusMain?: boolean },
): Promise<void> {
  const current = untracked(storeSignals.detachedPanels);
  if (!current.some((d) => d.workspaceId === workspaceId && d.panelName === panelName)) {
    return;
  }
  detachedSpawnPoints.delete(panelKey(workspaceId, panelName));
  const next = current.filter(
    (d) => !(d.workspaceId === workspaceId && d.panelName === panelName),
  );
  storeSignals.detachedPanels.set(next);
  savePersistedDetachedPanels(next);

  if (opts?.focusMain) {
    hostHandler?.revealMainWindow();
    if (workspaceId !== untracked(getActiveWorkspaceId)) {
      await hostHandler?.selectWorkspace(workspaceId);
    }
    hostHandler?.ensurePanelCapableSection();
    batch(() => {
      storeSignals.panelAutoCollapsed.set(false);
      storeSignals.panelColumnOpen.set(true);
      storeSignals.panelEmptyDrawerOpen.set(false);
      storeSignals.activePanelName.set(panelName);
    });
    savePersistedPanelColumnOpen(true);
    if (!untracked(() => getPanelSnapshot(panelName, workspaceId))) {
      void mountPanel(panelName, workspaceId);
    } else {
      const cached = panelViewports.get(panelKey(workspaceId, panelName));
      reportPanelViewport(
        panelName,
        workspaceId,
        {
          detached: false,
          width: cached?.width ?? 0,
          height: cached?.height ?? 0,
        },
        { immediate: true, force: true },
      );
      void syncPanelWorkbenchContext(workspaceId);
    }
    return;
  }

  if (untracked(storeSignals.windowVisible)) {
    const activeWs = untracked(getActiveWorkspaceId);
    if (workspaceId === activeWs) {
      batch(() => {
        if (untracked(storeSignals.panelAutoCollapsed)) {
          storeSignals.panelAutoCollapsed.set(false);
          storeSignals.panelColumnOpen.set(true);
        }
        if (!untracked(storeSignals.activePanelName)) {
          storeSignals.activePanelName.set(panelName);
        }
      });
      const cached = panelViewports.get(panelKey(workspaceId, panelName));
      reportPanelViewport(
        panelName,
        workspaceId,
        {
          detached: false,
          width: cached?.width ?? 0,
          height: cached?.height ?? 0,
        },
        { immediate: true, force: true },
      );
      void syncPanelWorkbenchContext(workspaceId);
    } else {
      void disposeSinglePanel(workspaceId, panelName);
    }
  } else {
    await disposeSinglePanel(workspaceId, panelName);
    if (next.length === 0) {
      try {
        MarkletNative.setUiVisible?.(false);
      } catch {
        // ignore on older/mocked native module
      }
      void disposeAllPanels();
    }
  }
}

export async function dockAllDetachedPanels(opts?: { focusMain?: boolean }): Promise<void> {
  const prev = untracked(storeSignals.detachedPanels);
  if (prev.length === 0) return;

  for (const d of prev) {
    detachedSpawnPoints.delete(panelKey(d.workspaceId, d.panelName));
  }
  storeSignals.detachedPanels.set([]);
  savePersistedDetachedPanels([]);

  const activeWs = untracked(getActiveWorkspaceId);
  if (opts?.focusMain) {
    hostHandler?.revealMainWindow();
    hostHandler?.ensurePanelCapableSection();
    const firstActivePanel =
      prev.find((d) => d.workspaceId === activeWs)?.panelName ??
      getDockedPanels(activeWs)[0]?.name ??
      null;
    batch(() => {
      storeSignals.panelAutoCollapsed.set(false);
      storeSignals.panelColumnOpen.set(true);
      storeSignals.panelEmptyDrawerOpen.set(false);
      if (firstActivePanel && !untracked(storeSignals.activePanelName)) {
        storeSignals.activePanelName.set(firstActivePanel);
      }
    });
    savePersistedPanelColumnOpen(true);
    for (const d of prev) {
      if (d.workspaceId !== activeWs) {
        void disposeSinglePanel(d.workspaceId, d.panelName);
      }
    }
    if (firstActivePanel && !untracked(() => getPanelSnapshot(firstActivePanel, activeWs))) {
      void mountPanel(firstActivePanel, activeWs);
    } else {
      for (const d of prev) {
        if (d.workspaceId === activeWs && untracked(() => getPanelSnapshot(d.panelName, activeWs))) {
          const cached = panelViewports.get(panelKey(activeWs, d.panelName));
          reportPanelViewport(
            d.panelName,
            activeWs,
            {
              detached: false,
              width: cached?.width ?? 0,
              height: cached?.height ?? 0,
            },
            { immediate: true, force: true },
          );
        }
      }
      void syncPanelWorkbenchContext(activeWs);
    }
    return;
  }

  if (untracked(storeSignals.windowVisible)) {
    for (const d of prev) {
      if (d.workspaceId !== activeWs) {
        void disposeSinglePanel(d.workspaceId, d.panelName);
      } else if (untracked(() => getPanelSnapshot(d.panelName, activeWs))) {
        const cached = panelViewports.get(panelKey(activeWs, d.panelName));
        reportPanelViewport(
          d.panelName,
          activeWs,
          {
            detached: false,
            width: cached?.width ?? 0,
            height: cached?.height ?? 0,
          },
          { immediate: true, force: true },
        );
      }
    }
    const docked = getDockedPanels(activeWs);
    const firstActivePanel =
      prev.find((d) => d.workspaceId === activeWs)?.panelName ?? docked[0]?.name ?? null;
    batch(() => {
      storeSignals.panelEmptyDrawerOpen.set(false);
      if (untracked(storeSignals.panelAutoCollapsed) && docked.length > 0) {
        storeSignals.panelAutoCollapsed.set(false);
        storeSignals.panelColumnOpen.set(true);
      }
      if (firstActivePanel && !untracked(storeSignals.activePanelName)) {
        storeSignals.activePanelName.set(firstActivePanel);
      }
    });
    if (
      untracked(isRightPanelVisible) &&
      firstActivePanel &&
      !untracked(() => getPanelSnapshot(firstActivePanel, activeWs))
    ) {
      void mountPanel(firstActivePanel, activeWs);
    } else {
      void syncPanelWorkbenchContext(activeWs);
    }
  } else {
    try {
      MarkletNative.setUiVisible?.(false);
    } catch {
      // ignore
    }
    void disposeAllPanels();
  }
}

export function toggleDetachedPanelAlwaysOnTop(
  panelName: string,
  workspaceId: string = getActiveWorkspaceId(),
): void {
  let nextLevel: "floating" | "normal" | null = null;
  const next = untracked(storeSignals.detachedPanels).map((d) => {
    if (d.workspaceId === workspaceId && d.panelName === panelName) {
      const flipped = !d.alwaysOnTop;
      nextLevel = flipped ? "floating" : "normal";
      return { ...d, alwaysOnTop: flipped };
    }
    return d;
  });
  if (nextLevel === null) return;
  storeSignals.detachedPanels.set(next);
  savePersistedDetachedPanels(next);
  if (desktopAvailable) {
    Window.get(detachedPanelWindowId(workspaceId, panelName))?.set({ level: nextLevel });
  }
}

export function focusDetachedPanel(panelName: string, workspaceId: string): void {
  if (!desktopAvailable) return;
  Window.get(detachedPanelWindowId(workspaceId, panelName))?.focus();
}

export async function restorePersistedDetachedPanels(
  validWorkspaceIds: Set<string>,
): Promise<void> {
  const persisted = getPersistedDetachedPanels().filter((d) =>
    validWorkspaceIds.has(d.workspaceId),
  );
  if (persisted.length === 0) {
    if (getPersistedDetachedPanels().length > 0) {
      savePersistedDetachedPanels([]);
    }
    return;
  }

  const wsIds = [...new Set(persisted.map((d) => d.workspaceId))];
  await Promise.all(
    wsIds.map((wsId) => {
      if (untracked(storeSignals.panelsByWorkspace)[wsId]) return Promise.resolve([]);
      return refreshPanels(wsId);
    }),
  );

  const byWs = untracked(storeSignals.panelsByWorkspace);
  const validEntries = persisted.filter((d) =>
    (byWs[d.workspaceId] ?? []).some((p) => p.name === d.panelName),
  );
  if (validEntries.length !== getPersistedDetachedPanels().length) {
    savePersistedDetachedPanels(validEntries);
  }
  if (validEntries.length === 0) return;

  const activeWs = untracked(getActiveWorkspaceId);
  const activeWsHasDetached = validEntries.some((d) => d.workspaceId === activeWs);
  batch(() => {
    storeSignals.detachedPanels.set(validEntries);
    if (activeWsHasDetached) {
      const remaining = getDockedPanels(activeWs);
      if (remaining.length === 0) {
        storeSignals.panelAutoCollapsed.set(true);
        storeSignals.panelColumnOpen.set(false);
        storeSignals.activePanelName.set(null);
      } else if (
        untracked(storeSignals.activePanelName) &&
        !remaining.some((p) => p.name === untracked(storeSignals.activePanelName))
      ) {
        storeSignals.activePanelName.set(remaining[0].name);
      }
    }
  });

  try {
    MarkletNative.setUiVisible?.(true);
  } catch {
    // ignore on older/mocked native module
  }

  void Promise.allSettled(
    validEntries.map((entry) => mountPanel(entry.panelName, entry.workspaceId)),
  );
}
