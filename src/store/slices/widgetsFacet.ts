import { type Accessor, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import { pushToast } from "../../ui";
import type { DaemonPort } from "../ports/daemonRoutes";
import type { WidgetCardRecord } from "../protocolTypes";

export interface WidgetsFacetDeps {
  daemon: DaemonPort;
}

/**
 * Instance-scoped state and actions for published macOS custom widget cards (`ctx.widgets`).
 */
export function createWidgetsFacet(deps: WidgetsFacetDeps) {
  const cards = signal<WidgetCardRecord[]>([]);
  const snapshotPath = signal<string>("");
  const isLoading = signal<boolean>(false);
  const isReloading = signal<boolean>(false);
  const refreshingCompositeId = signal<string | null>(null);
  let fetchSeq = 0;

  const refresh = async (): Promise<void> => {
    const seq = ++fetchSeq;
    isLoading.set(true);
    try {
      const res = await deps.daemon.call("widgets.list");
      if (seq !== fetchSeq) return;
      cards.set(res.cards ?? []);
      if (res.snapshot_path) {
        snapshotPath.set(res.snapshot_path);
      }
    } catch {
      // Ignore transient errors when daemon is shutting down
    } finally {
      if (seq === fetchSeq) {
        isLoading.set(false);
      }
    }
  };

  const reloadTimeline = async (showToast = true): Promise<void> => {
    if (untracked(isReloading)) return;
    isReloading.set(true);
    try {
      const res = await deps.daemon.call("widgets.reload");
      if (res.snapshot_path) {
        snapshotPath.set(res.snapshot_path);
      }
      deps.daemon.reloadWidgets();
      await refresh();
      if (showToast) {
        pushToast({
          title: L("Refreshed macOS widgets", "已刷新 macOS 小组件"),
          tone: "success",
          timeoutMs: 2500,
        });
      }
    } catch (err) {
      if (showToast) {
        pushToast({
          title: L("Failed to refresh widgets", "刷新小组件失败"),
          description: err instanceof Error ? err.message : String(err),
          tone: "danger",
        });
      }
    } finally {
      isReloading.set(false);
    }
  };

  const refreshCard = async (workspaceId: string, widgetId: string): Promise<void> => {
    const composite = `${workspaceId}:${widgetId}`;
    if (untracked(refreshingCompositeId) === composite) return;
    refreshingCompositeId.set(composite);
    try {
      await deps.daemon.call("widgets.refreshCard", { workspaceId, widgetId });
      deps.daemon.reloadWidgets();
      await refresh();
      pushToast({
        title: L("Synced widget card", "已同步小组件卡片"),
        tone: "success",
        timeoutMs: 2500,
      });
    } catch (err) {
      pushToast({
        title: L("Widget sync failed", "同步小组件卡片失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      if (untracked(refreshingCompositeId) === composite) {
        refreshingCompositeId.set(null);
      }
    }
  };

  const removeCard = async (workspaceId: string, widgetId: string): Promise<void> => {
    try {
      const res = await deps.daemon.call("widgets.remove", { workspaceId, widgetId });
      if (res.deleted) {
        deps.daemon.reloadWidgets();
      }
      await refresh();
      pushToast({
        title: L("Removed widget card", "已移除小组件卡片"),
        tone: "info",
        timeoutMs: 2500,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to remove widget card", "移除小组件卡片失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  return {
    cards: cards as Accessor<WidgetCardRecord[]>,
    snapshotPath: snapshotPath as Accessor<string>,
    isLoading: isLoading as Accessor<boolean>,
    isReloading: isReloading as Accessor<boolean>,
    refreshingCompositeId: refreshingCompositeId as Accessor<string | null>,
    refresh,
    reloadTimeline,
    refreshCard,
    removeCard,
  };
}
