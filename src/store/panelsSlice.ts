import { untracked } from "nsh";
import {
  savePersistedPanelColumnOpen,
  savePersistedPanelColumnWidth,
} from "../lib/preferences";
import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  AppSection,
  PanelEntry,
  PanelSourceResponse,
  PanelStateSnapshot,
  PanelWorkbenchState,
} from "./types";

interface PanelNavHandler {
  openRun: (traceId: string) => Promise<void>;
  openWorkflow: (workflowName: string) => Promise<void>;
}

let navHandler: PanelNavHandler | null = null;
const inFlightMounts = new Map<string, Promise<PanelStateSnapshot | null>>();
const panelEventQueues = new Map<string, Promise<void>>();

export function setPanelNavHandler(handler: PanelNavHandler): void {
  navHandler = handler;
}

export function isPanelCapableSection(sec: AppSection): boolean {
  return sec === "overview" || sec === "sessions" || sec === "workflows" || sec === "tools";
}

export function isRightPanelVisible(): boolean {
  if (!isPanelCapableSection(storeSignals.section())) {
    return false;
  }
  return storeSignals.panels().length > 0
    ? storeSignals.panelColumnOpen()
    : storeSignals.panelEmptyDrawerOpen();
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
  if (storeSignals.panels().length === 0) {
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
  savePersistedPanelColumnWidth(clamped);
}

export function applyPanelSnapshot(
  snap: PanelStateSnapshot,
  opts?: { resetRevision?: boolean },
): void {
  const prevSnap = untracked(storeSignals.panelSnapshots)[snap.panel_name];
  if (!opts?.resetRevision && prevSnap && snap.revision < prevSnap.revision) {
    return;
  }
  storeSignals.panelSnapshots.update((prev) => ({
    ...prev,
    [snap.panel_name]: snap,
  }));
  const cmds = snap.nav_commands ?? [];
  for (const cmd of cmds) {
    if (cmd.kind === "open_run" && navHandler) {
      void navHandler.openRun(cmd.trace_id);
    } else if (cmd.kind === "open_workflow" && navHandler) {
      void navHandler.openWorkflow(cmd.workflow_name);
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
    if (workspaceId !== untracked(getActiveWorkspaceId)) {
      return [];
    }
    const list = res.panels ?? [];
    storeSignals.panels.set(list);
    if (list.length > 0 && untracked(storeSignals.panelEmptyDrawerOpen)) {
      storeSignals.panelEmptyDrawerOpen.set(false);
    }
    const cur = untracked(storeSignals.activePanelName);
    const keepCur = cur && list.some((p) => p.name === cur);
    if (!keepCur) {
      storeSignals.activePanelName.set(list[0]?.name ?? null);
    }
    return list;
  } catch {
    return [];
  }
}

export async function mountPanel(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<PanelStateSnapshot | null> {
  const inflightKey = `${workspaceId}:${name}`;
  const existing = inFlightMounts.get(inflightKey);
  if (existing) return existing;

  const task = (async () => {
    storeSignals.panelLoading.set(true);
    try {
      const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
        "POST",
        `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/mount`,
        {
          workbench: untracked(currentWorkbenchState),
          paused: !untracked(isRightPanelVisible),
        },
      );
      if (workspaceId === untracked(getActiveWorkspaceId)) {
        applyPanelSnapshot(res.snapshot, { resetRevision: true });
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
      if (workspaceId === untracked(getActiveWorkspaceId)) {
        storeSignals.panelSnapshots.update((prev) => ({ ...prev, [name]: errSnap }));
      }
      return errSnap;
    } finally {
      inFlightMounts.delete(inflightKey);
      storeSignals.panelLoading.set(false);
    }
  })();

  inFlightMounts.set(inflightKey, task);
  return task;
}

export async function reloadPanel(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<PanelStateSnapshot | null> {
  storeSignals.panelLoading.set(true);
  try {
    const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/reload`,
      {
        workbench: untracked(currentWorkbenchState),
        paused: !untracked(isRightPanelVisible),
      },
    );
    if (workspaceId === untracked(getActiveWorkspaceId)) {
      applyPanelSnapshot(res.snapshot, { resetRevision: true });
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
    if (workspaceId === untracked(getActiveWorkspaceId)) {
      storeSignals.panelSnapshots.update((prev) => ({ ...prev, [name]: errSnap }));
    }
    return errSnap;
  } finally {
    storeSignals.panelLoading.set(false);
  }
}

export async function fetchPanelSnapshot(
  name: string,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  if (workspaceId !== untracked(getActiveWorkspaceId)) return;
  try {
    const res = await apiJson<{ snapshot: PanelStateSnapshot }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/snapshot`,
    );
    if (workspaceId === untracked(getActiveWorkspaceId)) {
      applyPanelSnapshot(res.snapshot);
    }
  } catch {
    // Panel may not be mounted yet; ignore
  }
}

export function dispatchPanelUiEvent(
  name: string,
  handlerId: string,
  value?: unknown,
  workspaceId: string = untracked(getActiveWorkspaceId),
): Promise<void> {
  const queueKey = `${workspaceId}:${name}`;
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
        if (workspaceId === untracked(getActiveWorkspaceId)) {
          applyPanelSnapshot(res.snapshot);
        }
      } catch (err) {
        pushToast({
          title: L(`Panel action failed (${name})`, `面板交互失败 (${name})`),
          description: err instanceof Error ? err.message : String(err),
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
  storeSignals.activePanelName.set(name);
  storeSignals.panelSourceDrawerOpen.set(false);
  if (!untracked(storeSignals.panelSnapshots)[name]) {
    void mountPanel(name);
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
    storeSignals.panelColumnOpen.set(true);
    savePersistedPanelColumnOpen(true);
    storeSignals.panelEmptyDrawerOpen.set(false);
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
): Promise<void> {
  storeSignals.panelSourceSaving.set(true);
  try {
    const res = await apiJson<{ panel: PanelSourceResponse }>(
      "PUT",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/panels/${encodeURIComponent(name)}/source`,
      { content },
    );
    storeSignals.panelSourceDraft.set(res.panel.content);
    storeSignals.panelSourceDiagnostics.set(res.panel.diagnostics ?? []);
    await refreshPanels(workspaceId);
    await reloadPanel(name, workspaceId);
    pushToast({
      title: L(`Saved panel ${name}`, `已保存面板 ${name}`),
      tone: "success",
      timeoutMs: 2200,
    });
  } catch (err) {
    pushToast({
      title: L("Failed to save panel source", "保存面板源码失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
  } finally {
    storeSignals.panelSourceSaving.set(false);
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
    storeSignals.panelSnapshots.update((prev) => {
      const next = { ...prev };
      delete next[name];
      return next;
    });
    storeSignals.panelSourceDrawerOpen.set(false);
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
      },
    );
  } catch {
    // Best-effort sync
  }
}

export async function disposeAllPanels(): Promise<void> {
  storeSignals.panelSnapshots.set({});
  await apiJson("POST", "/api/v1/panels/dispose", {}).catch(() => {});
}
