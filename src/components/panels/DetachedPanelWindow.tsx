import { effect, signal, Text, View } from "nsh";
import { currentWindow, isAvailable as desktopAvailable, Window } from "nsh/desktop";
import { L } from "../../lib/i18n";
import { useWorkbenchStore, WorkbenchContext, type WorkbenchStore } from "../../store/workbenchStore";
import type { PanelDiagnostic } from "../../store/types";
import { Badge, colors, Icon, IconButton, pushToast, size, Toolbar, WindowTitleBar } from "../../ui";
import { PanelBodyView } from "./PanelBodyView";
import { safePanelIcon } from "./panelHelpers";

function DetachedPanelContent(props: {
  workspaceId: string;
  panelName: string;
  alwaysOnTop: boolean;
}) {
  const store = useWorkbenchStore();
  const win = desktopAvailable ? currentWindow() : null;
  effect(() => {
    const bounds = win?.state()?.contentBounds;
    if (!bounds) return;
    const w = Math.round(bounds.size.width);
    const h = Math.round(bounds.size.height);
    if (w > 0 && h > 0) {
      store.panels.reportViewport(props.panelName, props.workspaceId, {
        detached: true,
        width: w,
        height: h,
      });
    }
  });
  const sourceOpen = signal(false);
  const sourceDraft = signal("");
  const sourceDiagnostics = signal<PanelDiagnostic[]>([]);
  const sourceSaving = signal(false);

  const meta = () => store.panels.panelEntry(props.panelName, props.workspaceId);
  const snap = () => store.panels.panelSnapshot(props.panelName, props.workspaceId);
  const workspaceName = () => {
    const ws = store.workspaces.items().find((w) => w.id === props.workspaceId);
    return ws?.name?.trim() || props.workspaceId;
  };
  const showWorkspaceBadge = () => props.workspaceId !== store.workspaces.activeWorkspaceId();
  const activeError = () => {
    const s = snap();
    if (s?.error) return s.error;
    const m = meta();
    if (m?.has_errors) {
      return m.diagnostics
        .filter((d) => d.severity === "error")
        .map((d) => `[${d.code}] ${d.message}`)
        .join("\n");
    }
    return null;
  };

  const openLocalSourceEditor = async () => {
    try {
      const panel = await store.panels.fetchSource(props.panelName, props.workspaceId);
      sourceDraft.set(panel.content);
      sourceDiagnostics.set(panel.diagnostics ?? []);
      sourceOpen.set(true);
    } catch (err) {
      pushToast({
        title: L("Failed to load panel source", "加载面板源码失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const saveLocalSource = async () => {
    if (sourceSaving()) return;
    sourceSaving.set(true);
    try {
      const saved = await store.panels.saveSource(
        props.panelName,
        sourceDraft(),
        props.workspaceId,
      );
      if (saved) {
        sourceDraft.set(saved.content);
        sourceDiagnostics.set(saved.diagnostics ?? []);
      }
    } finally {
      sourceSaving.set(false);
    }
  };

  const prefix = `detached-panel-${props.panelName}`;

  return (
    <View
      testID={`detached-panel-window-${props.panelName}`}
      style={{ flex: 1, minHeight: 0, minWidth: 0, backgroundColor: colors.inset }}
    >
      {/* Native title bar: handles drag, double-click zoom, and macOS traffic-light insets */}
      <WindowTitleBar
        style={{
          height: size.bar,
          paddingLeft: 12,
          paddingRight: 10,
          gap: 6,
          borderBottomWidth: 0.5,
          borderBottomColor: colors.line,
          backgroundColor: colors.background,
        }}
      >
        <View
          style={{
            flex: 1,
            minWidth: 0,
            alignSelf: "stretch",
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
          }}
        >
          <Icon
            name={safePanelIcon(meta()?.icon)}
            size={14}
            tint={colors.muted}
          />
          <Text
            style={{
              flexShrink: 1,
              minWidth: 0,
              fontSize: 13.5,
              fontWeight: "600",
              color: colors.text,
              numberOfLines: 1,
            }}
          >
            {meta()?.title || props.panelName}
          </Text>
          <If when={showWorkspaceBadge()}>
            <Badge size="sm" variant="neutral" label={workspaceName()} />
          </If>
        </View>

        <Toolbar
          accessibilityLabel={L("Panel actions", "面板操作")}
          style={{ gap: 2, flexShrink: 0 }}
        >
          <IconButton
            testID={`detached-panel-pin-${props.panelName}`}
            icon="pin"
            size="sm"
            selected={props.alwaysOnTop}
            label={
              props.alwaysOnTop
                ? L("Unpin window", "取消置顶")
                : L("Always on top", "窗口置顶")
            }
            onPress={() => store.panels.toggleDetachedAlwaysOnTop(props.panelName, props.workspaceId)}
          />
          <IconButton
            testID={`detached-panel-edit-${props.panelName}`}
            icon="braces"
            size="sm"
            selected={sourceOpen()}
            label={L("Edit panel source", "编辑面板源码")}
            onPress={() => {
              if (sourceOpen()) {
                sourceOpen.set(false);
              } else {
                void openLocalSourceEditor();
              }
            }}
          />
          <IconButton
            testID={`detached-panel-reload-${props.panelName}`}
            icon="refresh"
            size="sm"
            label={L("Reload panel", "重新加载面板")}
            onPress={() => void store.panels.reload(props.panelName, props.workspaceId)}
          />
          <IconButton
            testID={`detached-panel-dock-${props.panelName}`}
            icon="dock-panel"
            size="sm"
            label={L("Return to main window", "收回主窗口")}
            onPress={() => void store.panels.dock(props.panelName, props.workspaceId, { focusMain: true })}
          />
        </Toolbar>
      </WindowTitleBar>

      <PanelBodyView
        panelName={props.panelName}
        snapshot={snap()}
        errorText={activeError()}
        loading={store.panels.isKeyLoading(props.panelName, props.workspaceId)}
        sourceOpen={sourceOpen()}
        sourceDraft={sourceDraft()}
        sourceDiagnostics={sourceDiagnostics()}
        sourceSaving={sourceSaving()}
        testIdPrefix={prefix}
        scrollTestID={`detached-panel-scroll-${props.panelName}`}
        onDraftChange={(v) => sourceDraft.set(v)}
        onOpenSource={() => void openLocalSourceEditor()}
        onCloseSource={() => sourceOpen.set(false)}
        onSaveSource={() => void saveLocalSource()}
        onDelete={() => void store.panels.remove(props.panelName, props.workspaceId)}
        onReload={() => void store.panels.reload(props.panelName, props.workspaceId)}
        onInvoke={(handlerId, val) =>
          store.panels.dispatchUiEvent(props.panelName, handlerId, val, props.workspaceId)
        }
        onViewportChange={(w, h) =>
          store.panels.reportViewport(props.panelName, props.workspaceId, {
            detached: true,
            width: w,
            height: h,
          })
        }
      />
    </View>
  );
}

/** Standalone OS window hosting one detached Workspace Panel (`panel:<workspaceId>:<panelName>`). */
export function DetachedPanelWindow(props: {
  workspaceId: string;
  panelName: string;
  alwaysOnTop: boolean;
  store?: WorkbenchStore;
}) {
  const store = props.store ?? useWorkbenchStore();
  const meta = () => store.panels.panelEntry(props.panelName, props.workspaceId);
  const workspaceName = () => {
    const ws = store.workspaces.items().find((w) => w.id === props.workspaceId);
    return ws?.name?.trim() || props.workspaceId;
  };
  const windowTitle = () => {
    const title = meta()?.title || props.panelName;
    return props.workspaceId !== store.workspaces.activeWorkspaceId()
      ? `${title} · ${workspaceName()}`
      : title;
  };
  const initialWidth = Math.max(340, Math.min(720, meta()?.default_width ?? 420));
  const spawnPoint = () => store.panels.getDetachedSpawnPoint(props.workspaceId, props.panelName);

  return (
    <Window
      id={store.panels.detachedWindowId(props.workspaceId, props.panelName)}
      title={windowTitle()}
      titleBar={{ style: "hidden", height: size.bar }}
      defaultSize={{ width: initialWidth, height: 640 }}
      defaultPosition={spawnPoint() ?? undefined}
      minSize={{ width: 300, height: 320 }}
      restoreBounds={!spawnPoint()}
      level={props.alwaysOnTop ? "floating" : "normal"}
      workspaces="current"
      closeOnPress={false}
      onClosePress={() => void store.panels.dock(props.panelName, props.workspaceId, { focusMain: false })}
      onOpenChange={(ev) => {
        if (!ev.open) {
          void store.panels.dock(props.panelName, props.workspaceId, { focusMain: false });
        }
      }}
    >
      <WorkbenchContext.Provider value={store}>
        <DetachedPanelContent
          workspaceId={props.workspaceId}
          panelName={props.panelName}
          alwaysOnTop={props.alwaysOnTop}
        />
      </WorkbenchContext.Provider>
    </Window>
  );
}
