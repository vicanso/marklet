import { batch, effect, signal, Text, View } from "nsh";
import { isAvailable as desktopAvailable } from "nsh/desktop";
import { L } from "../../lib/i18n";
import {
  closePanelSourceEditor,
  createStarterPanel,
  deleteWorkspacePanel,
  detachPanel,
  dispatchPanelUiEvent,
  dockAllDetachedPanels,
  getActivePanelName,
  getActiveWorkspaceId,
  getDockedPanels,
  getPanels,
  getPanelSnapshot,
  getPanelSourceDiagnostics,
  getPanelSourceDraft,
  isPanelKeyLoading,
  isPanelSourceDrawerOpen,
  isPanelSourceSaving,
  mountPanel,
  openPanelSourceEditor,
  reloadPanel,
  reportPanelViewport,
  savePanelSource,
  selectPanelTab,
  setPanelSourceDraft,
  setVisibleDockedPanelNames,
  togglePanelColumn,
} from "../../store/appStore";
import type { PanelEntry } from "../../store/types";
import {
  actionShortcutLabel,
  alpha,
  APP_ACTIONS,
  Button,
  colors,
  corner,
  type DockAreaLayout,
  type DockNode,
  Empty,
  fill,
  Icon,
  IconButton,
  menuGlass,
  size,
  Toolbar,
  WorkspaceDock,
} from "../../ui";
import { PanelBodyView } from "./PanelBodyView";
import { safePanelIcon } from "./panelHelpers";

function pruneDockNode(
  node: DockNode,
  validSet: ReadonlySet<string>,
  placed: Set<string>,
  preferredActive?: string | null,
): DockNode | null {
  if (node.type === "tabs") {
    const filtered: string[] = [];
    for (const p of node.panels) {
      if (validSet.has(p) && !placed.has(p)) {
        placed.add(p);
        filtered.push(p);
      }
    }
    if (filtered.length === 0) return null;
    let activeIndex =
      typeof node.activeIndex === "number"
        ? Math.max(0, Math.min(node.activeIndex, filtered.length - 1))
        : 0;
    if (preferredActive) {
      const prefIdx = filtered.indexOf(preferredActive);
      if (prefIdx >= 0) activeIndex = prefIdx;
    }
    return {
      type: "tabs",
      ...(node.id !== undefined ? { id: node.id } : {}),
      panels: filtered,
      activeIndex,
    };
  }

  const nextChildren: DockNode[] = [];
  const nextSizes: (number | null)[] = [];
  for (let i = 0; i < node.children.length; i += 1) {
    const pruned = pruneDockNode(node.children[i], validSet, placed, preferredActive);
    if (pruned) {
      nextChildren.push(pruned);
      nextSizes.push(node.sizes?.[i] ?? null);
    }
  }
  if (nextChildren.length === 0) return null;
  if (nextChildren.length === 1) return nextChildren[0];
  return {
    type: "split",
    ...(node.id !== undefined ? { id: node.id } : {}),
    axis: node.axis,
    children: nextChildren,
    ...(node.sizes ? { sizes: nextSizes } : {}),
  };
}

function appendMissingPanelsToFirstGroup(
  node: DockNode,
  missing: readonly string[],
  preferredActive?: string | null,
): { node: DockNode; inserted: boolean } {
  if (node.type === "tabs") {
    const merged = [...node.panels, ...missing];
    let activeIndex =
      typeof node.activeIndex === "number"
        ? Math.max(0, Math.min(node.activeIndex, merged.length - 1))
        : 0;
    if (preferredActive) {
      const prefIdx = merged.indexOf(preferredActive);
      if (prefIdx >= 0) activeIndex = prefIdx;
    }
    return {
      node: {
        ...node,
        panels: merged,
        activeIndex,
      },
      inserted: true,
    };
  }

  let inserted = false;
  const children = node.children.map((child) => {
    if (inserted) return child;
    const res = appendMissingPanelsToFirstGroup(child, missing, preferredActive);
    if (res.inserted) inserted = true;
    return res.node;
  });
  return {
    node: { ...node, children },
    inserted,
  };
}

/**
 * Reconcile a persisted/controlled `DockAreaLayout` against the current docked panel list
 * and preferred active panel, guaranteeing `center` always stays a `"split"` root.
 */
export function reconcilePanelDockLayout(
  prev: DockAreaLayout | null,
  panelNames: readonly string[],
  preferredActive?: string | null,
): DockAreaLayout {
  const validSet = new Set(panelNames);
  const placed = new Set<string>();
  const pruned = prev?.center ? pruneDockNode(prev.center, validSet, placed, preferredActive) : null;
  const missing = panelNames.filter((name) => !placed.has(name));

  let rootChild: DockNode | null = pruned;
  if (missing.length > 0) {
    if (!rootChild) {
      const activeIdx =
        preferredActive && missing.includes(preferredActive)
          ? missing.indexOf(preferredActive)
          : 0;
      rootChild = {
        type: "tabs",
        panels: [...missing],
        activeIndex: Math.max(0, activeIdx),
      };
    } else {
      rootChild = appendMissingPanelsToFirstGroup(rootChild, missing, preferredActive).node;
    }
  }

  if (!rootChild) {
    return {
      center: { type: "split", axis: "vertical", children: [] },
    };
  }
  const center: DockNode =
    rootChild.type === "split"
      ? rootChild
      : { type: "split", axis: "vertical", children: [rootChild] };

  return {
    ...(prev ?? {}),
    center,
  };
}

function collectActiveFromNode(node: DockNode | null | undefined, out: string[]): void {
  if (!node) return;
  if (node.type === "tabs") {
    if (node.panels.length === 0) return;
    const idx = Math.max(0, Math.min(node.activeIndex ?? 0, node.panels.length - 1));
    const active = node.panels[idx];
    if (active && !out.includes(active)) out.push(active);
    return;
  }
  for (const child of node.children) {
    collectActiveFromNode(child, out);
  }
}

/** Collect the displayed active panel name of every tab group in a `DockAreaLayout`. */
export function collectActiveDockPanels(layout: DockAreaLayout): string[] {
  const out: string[] = [];
  collectActiveFromNode(layout.center, out);
  collectActiveFromNode(layout.left?.layout, out);
  collectActiveFromNode(layout.right?.layout, out);
  collectActiveFromNode(layout.bottom?.layout, out);
  return out;
}

function findFirstTabsGroupId(node: DockNode): number | null {
  if (node.type === "tabs") return node.id ?? null;
  for (const child of node.children) {
    const found = findFirstTabsGroupId(child);
    if (found !== null) return found;
  }
  return null;
}

export function WorkspacePanelColumn() {
  const allPanels = getPanels;
  const dockedPanels = () => getDockedPanels();
  const dockLayoutsByWs = signal<Record<string, DockAreaLayout>>({});

  const activeName = () => {
    const docked = dockedPanels();
    const cur = getActivePanelName();
    if (cur && docked.some((p) => p.name === cur)) return cur;
    return docked[0]?.name ?? null;
  };

  const currentDockLayout = (): DockAreaLayout => {
    const wsId = getActiveWorkspaceId();
    const names = dockedPanels().map((p) => p.name);
    const saved = dockLayoutsByWs()[wsId] ?? null;
    return reconcilePanelDockLayout(saved, names, activeName());
  };

  const panelErrorFor = (panelName: string, meta?: PanelEntry | null): string | null => {
    const snap = getPanelSnapshot(panelName, getActiveWorkspaceId());
    if (snap?.error) return snap.error;
    const entry = meta ?? dockedPanels().find((p) => p.name === panelName) ?? null;
    if (entry?.has_errors) {
      return entry.diagnostics
        .filter((d) => d.severity === "error")
        .map((d) => `[${d.code}] ${d.message}`)
        .join("\n");
    }
    return null;
  };

  effect(() => {
    const wsId = getActiveWorkspaceId();
    const docked = dockedPanels();
    if (docked.length === 0) {
      setVisibleDockedPanelNames([]);
      return;
    }
    const visibleNames = collectActiveDockPanels(currentDockLayout());
    setVisibleDockedPanelNames(visibleNames);
    for (const name of visibleNames) {
      if (!getPanelSnapshot(name, wsId)) {
        queueMicrotask(() => {
          if (!getPanelSnapshot(name, wsId)) {
            void mountPanel(name, wsId);
          }
        });
      }
    }
  });

  return (
    <View
      testID="workspace-panel-column"
      style={{
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        backgroundColor: colors.inset,
      }}
    >
      <If
        when={dockedPanels().length > 0}
        else={
          <>
            <View
              style={{
                height: size.bar,
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
                paddingHorizontal: 10,
                borderBottomWidth: 0.5,
                borderBottomColor: colors.line,
                backgroundColor: colors.background,
              }}
            >
              <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 6, paddingLeft: 4 }}>
                <Icon name="panel-right" size={14} tint={colors.muted} />
                <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                  {L("Workspace Panels", "工作区面板")}
                </Text>
              </View>
              <Toolbar
                accessibilityLabel={L("Panel column actions", "面板栏操作")}
                style={{ gap: 2, flexShrink: 0 }}
              >
                <IconButton
                  testID="panel-new-btn"
                  icon="plus"
                  size="sm"
                  label={L("New Workspace Panel", "新建工作区面板")}
                  onPress={() => void createStarterPanel()}
                />
                <IconButton
                  testID="panel-collapse-btn"
                  icon="close"
                  size="sm"
                  label={L("Collapse panel column", "收起右侧面板栏")}
                  shortcut={actionShortcutLabel(APP_ACTIONS.togglePanels, "mod+\\")}
                  onPress={togglePanelColumn}
                />
              </Toolbar>
            </View>

            <View style={{ flex: 1, justifyContent: "center", padding: 20 }}>
              <If
                when={allPanels().length > 0 && dockedPanels().length === 0}
                else={
                  <Empty
                    icon="panel-right"
                    title={L("No Workspace Panels", "暂无工作区面板")}
                    description={L(
                      "Create a TSX panel in `panels/*.tsx` for read-only connection views, shared KV notes, and one-click workflow triggers.",
                      "在工作区 `panels/*.tsx` 创建 NSH TypeScript 视图，支持只读连接查询、共享 KV 状态与一键触发工作流。",
                    )}
                    action={
                      <Button
                        testID="panel-create-starter-btn"
                        variant="primary"
                        icon="plus"
                        label={L("Create Starter Panel", "创建示例面板")}
                        onPress={() => void createStarterPanel()}
                      />
                    }
                  />
                }
              >
                <Empty
                  icon="popout"
                  title={L("All panels are detached", "全部面板已在独立窗口中打开")}
                  description={L(
                    "Detached panels continue updating in their own windows, or return them here anytime.",
                    "独立面板窗口会持续实时更新，也可以随时收回主窗口右侧栏。",
                  )}
                  action={
                    <Button
                      testID="panel-dock-all-btn"
                      variant="secondary"
                      icon="dock-panel"
                      label={L("Dock all panels", "全部收回主窗口")}
                      onPress={() => void dockAllDetachedPanels({ focusMain: true })}
                    />
                  }
                />
              </If>
            </View>
          </>
        }
      >
        <WorkspaceDock
          testID="workspace-panel-dock"
          layout={currentDockLayout()}
          panels={dockedPanels().map((p) => ({ id: p.name, closable: false, zoomable: false }))}
          onLayoutChange={({ layout }) => {
            const wsId = getActiveWorkspaceId();
            const prevActives = collectActiveDockPanels(currentDockLayout());
            const nextActives = collectActiveDockPanels(layout);
            const curActive = activeName();
            const newlyActive =
              nextActives.find((p) => !prevActives.includes(p)) ??
              (curActive && !nextActives.includes(curActive) ? (nextActives[0] ?? null) : null);
            batch(() => {
              dockLayoutsByWs.update((prev) => ({ ...prev, [wsId]: layout }));
              if (newlyActive && newlyActive !== curActive) {
                selectPanelTab(newlyActive);
              }
            });
          }}
          onPanelActiveChange={({ panel, active }) => {
            if (active) selectPanelTab(panel);
          }}
          onPanelDropOutside={({ panel, screenPoint }) => {
            if (desktopAvailable) {
              void detachPanel(panel, getActiveWorkspaceId(), { screenPoint });
            }
          }}
          renderTab={(tab) => {
            const entry = () => dockedPanels().find((p) => p.name === tab.panel);
            return (
              <View
                testID={`panel-tab-${tab.panel}`}
                accessibilityLabel={entry()?.title ?? tab.panel}
                hoverStyle={
                  tab.active ? undefined : { backgroundColor: alpha(colors.text, fill.ghostHover) }
                }
                style={{
                  height: 26,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 5,
                  paddingHorizontal: 8,
                  borderRadius: corner.icon,
                  borderCurve: "continuous",
                  backgroundColor: tab.active ? alpha(colors.text, fill.selected) : "transparent",
                }}
              >
                <Icon
                  name={safePanelIcon(entry()?.icon)}
                  size={13}
                  tint={tab.active ? colors.text : colors.muted}
                />
                <Text
                  style={{
                    flexShrink: 1,
                    minWidth: 0,
                    fontSize: 12.5,
                    fontWeight: tab.active ? "600" : "500",
                    color: tab.active ? colors.text : colors.muted,
                    numberOfLines: 1,
                    maxWidth: 120,
                  }}
                >
                  {entry()?.title ?? tab.panel}
                </Text>
                <If when={Boolean(entry()?.has_errors)}>
                  <View
                    style={{
                      flexShrink: 0,
                      width: 6,
                      height: 6,
                      borderRadius: 3,
                      backgroundColor: colors.danger,
                    }}
                  />
                </If>
              </View>
            );
          }}
          renderDragPreview={(tab) => {
            const entry = () => dockedPanels().find((p) => p.name === tab.panel);
            return (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 10,
                  paddingVertical: 6,
                  ...menuGlass(colors.popover, corner.control, { elevated: true }),
                }}
              >
                <Icon name={safePanelIcon(entry()?.icon)} size={13} tint={colors.text} />
                <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                  {entry()?.title ?? tab.panel}
                </Text>
              </View>
            );
          }}
          renderToolbar={(tab) => {
            const primaryGroupId = findFirstTabsGroupId(currentDockLayout().center);
            const isPrimaryGroup = primaryGroupId === null || tab.group === primaryGroupId;
            const suffix = isPrimaryGroup ? "" : `-${tab.panel}`;
            const isSourceOpenHere = () =>
              tab.panel === activeName() && isPanelSourceDrawerOpen();
            return (
              <Toolbar
                accessibilityLabel={L("Panel column actions", "面板栏操作")}
                style={{
                  gap: 2,
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "flex-end",
                }}
              >
                <If when={isPrimaryGroup}>
                  <IconButton
                    testID="panel-new-btn"
                    icon="plus"
                    size="sm"
                    label={L("New Workspace Panel", "新建工作区面板")}
                    onPress={() => void createStarterPanel()}
                  />
                </If>
                <If when={desktopAvailable}>
                  <IconButton
                    testID={`panel-detach-btn${suffix}`}
                    icon="popout"
                    size="sm"
                    label={L("Open in standalone window", "脱离到独立窗口")}
                    onPress={() => void detachPanel(tab.panel)}
                  />
                </If>
                <IconButton
                  testID={`panel-edit-source-btn${suffix}`}
                  icon="braces"
                  size="sm"
                  selected={isSourceOpenHere()}
                  label={L("Edit panel source", "编辑面板源码")}
                  onPress={() => {
                    if (isSourceOpenHere()) {
                      closePanelSourceEditor();
                    } else {
                      selectPanelTab(tab.panel);
                      void openPanelSourceEditor(tab.panel);
                    }
                  }}
                />
                <IconButton
                  testID={`panel-reload-btn${suffix}`}
                  icon="refresh"
                  size="sm"
                  label={L("Reload panel", "重新加载面板")}
                  onPress={() => void reloadPanel(tab.panel)}
                />
                <If when={isPrimaryGroup}>
                  <IconButton
                    testID="panel-collapse-btn"
                    icon="close"
                    size="sm"
                    label={L("Collapse panel column", "收起右侧面板栏")}
                    shortcut={actionShortcutLabel(APP_ACTIONS.togglePanels, "mod+\\")}
                    onPress={togglePanelColumn}
                  />
                </If>
              </Toolbar>
            );
          }}
          renderPanel={(panel) => {
            const name = panel.id;
            const meta = () => dockedPanels().find((p) => p.name === name) ?? null;
            const isPrimaryActive = () => name === activeName();
            return (
              <PanelBodyView
                panelName={name}
                snapshot={getPanelSnapshot(name, getActiveWorkspaceId())}
                errorText={panelErrorFor(name, meta())}
                loading={isPanelKeyLoading(name, getActiveWorkspaceId())}
                sourceOpen={isPrimaryActive() && isPanelSourceDrawerOpen()}
                sourceDraft={getPanelSourceDraft()}
                sourceDiagnostics={getPanelSourceDiagnostics()}
                sourceSaving={isPanelSourceSaving()}
                testIdPrefix={isPrimaryActive() ? "panel" : `panel-${name}`}
                scrollTestID={
                  isPrimaryActive()
                    ? "workspace-panel-scroll"
                    : `workspace-panel-scroll-${name}`
                }
                onDraftChange={setPanelSourceDraft}
                onOpenSource={() => {
                  selectPanelTab(name);
                  void openPanelSourceEditor(name);
                }}
                onCloseSource={closePanelSourceEditor}
                onSaveSource={() => void savePanelSource(name, getPanelSourceDraft())}
                onDelete={() => void deleteWorkspacePanel(name)}
                onReload={() => void reloadPanel(name)}
                onInvoke={(handlerId, val) => dispatchPanelUiEvent(name, handlerId, val)}
                onViewportChange={(w, h) =>
                  reportPanelViewport(name, getActiveWorkspaceId(), {
                    detached: false,
                    width: w,
                    height: h,
                  })
                }
              />
            );
          }}
        />
      </If>
    </View>
  );
}
