import { Text, View } from "nsh";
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
  openPanelSourceEditor,
  reloadPanel,
  reportPanelViewport,
  savePanelSource,
  selectPanelTab,
  setPanelSourceDraft,
  togglePanelColumn,
} from "../../store/appStore";
import {
  alpha,
  Button,
  colors,
  Empty,
  Icon,
  IconButton,
  size,
} from "../../ui";
import { corner, fill } from "../../ui/tokens";
import { PanelBodyView } from "./PanelBodyView";
import { safePanelIcon } from "./panelHelpers";

export function WorkspacePanelColumn() {
  const allPanels = getPanels;
  const dockedPanels = () => getDockedPanels();
  const activeName = () => {
    const docked = dockedPanels();
    const cur = getActivePanelName();
    if (cur && docked.some((p) => p.name === cur)) return cur;
    return docked[0]?.name ?? null;
  };
  const activeMeta = () => dockedPanels().find((p) => p.name === activeName()) ?? null;
  const activeSnap = () => {
    const n = activeName();
    return n ? getPanelSnapshot(n, getActiveWorkspaceId()) : null;
  };
  const activeError = () => {
    const snap = activeSnap();
    if (snap?.error) return snap.error;
    const meta = activeMeta();
    if (meta?.has_errors) {
      return meta.diagnostics
        .filter((d) => d.severity === "error")
        .map((d) => `[${d.code}] ${d.message}`)
        .join("\n");
    }
    return null;
  };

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
      {/* Panel column header & tab bar */}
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
        <View style={{ flex: 1, minWidth: 0, overflow: "hidden", flexDirection: "row", alignItems: "center", gap: 4 }}>
          <If
            when={dockedPanels().length > 0}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingLeft: 4 }}>
                <Icon name="panel-right" size={14} tint={colors.muted} />
                <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                  {L("Workspace Panels", "工作区面板")}
                </Text>
              </View>
            }
          >
            <Each of={dockedPanels()} key={(p) => p.name}>
              {(p) => {
                const selected = () => activeName() === p().name;
                return (
                  <View
                    testID={`panel-tab-${p().name}`}
                    role="tab"
                    onPress={() => selectPanelTab(p().name)}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                    style={{
                      flexShrink: 1,
                      minWidth: 0,
                      overflow: "hidden",
                      height: 28,
                      paddingHorizontal: 8,
                      borderRadius: corner.control,
                      borderCurve: "continuous",
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 5,
                      backgroundColor: selected()
                        ? alpha(colors.text, fill.selected)
                        : "transparent",
                    }}
                  >
                    <Icon
                      name={safePanelIcon(p().icon)}
                      size={13}
                      tint={selected() ? colors.text : colors.muted}
                    />
                    <Text
                      style={{
                        flexShrink: 1,
                        minWidth: 0,
                        fontSize: 12.5,
                        fontWeight: selected() ? "600" : "500",
                        color: selected() ? colors.text : colors.muted,
                        numberOfLines: 1,
                        maxWidth: 120,
                      }}
                    >
                      {p().title}
                    </Text>
                    <If when={p().has_errors}>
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
            </Each>
          </If>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
          <IconButton
            testID="panel-new-btn"
            icon="plus"
            size="sm"
            label={L("New Workspace Panel", "新建工作区面板")}
            onPress={() => void createStarterPanel()}
          />
          <If when={Boolean(activeName())}>
            <If when={desktopAvailable}>
              <IconButton
                testID="panel-detach-btn"
                icon="popout"
                size="sm"
                label={L("Open in standalone window", "脱离到独立窗口")}
                onPress={() => {
                  const name = activeName();
                  if (name) void detachPanel(name);
                }}
              />
            </If>
            <IconButton
              testID="panel-edit-source-btn"
              icon="braces"
              size="sm"
              selected={isPanelSourceDrawerOpen()}
              label={L("Edit panel source", "编辑面板源码")}
              onPress={() => {
                const name = activeName();
                if (!name) return;
                if (isPanelSourceDrawerOpen()) {
                  closePanelSourceEditor();
                } else {
                  void openPanelSourceEditor(name);
                }
              }}
            />
            <IconButton
              testID="panel-reload-btn"
              icon="refresh"
              size="sm"
              label={L("Reload panel", "重新加载面板")}
              onPress={() => {
                const name = activeName();
                if (name) void reloadPanel(name);
              }}
            />
          </If>
          <IconButton
            testID="panel-collapse-btn"
            icon="close"
            size="sm"
            label={L("Collapse panel column", "收起右侧面板栏")}
            shortcut="⌘\\"
            onPress={togglePanelColumn}
          />
        </View>
      </View>

      {/* Main panel body */}
      <If
        when={Boolean(activeName())}
        else={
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
        }
      >
        <PanelBodyView
          panelName={activeName()!}
          snapshot={activeSnap()}
          errorText={activeError()}
          loading={isPanelKeyLoading(activeName()!, getActiveWorkspaceId())}
          sourceOpen={isPanelSourceDrawerOpen()}
          sourceDraft={getPanelSourceDraft()}
          sourceDiagnostics={getPanelSourceDiagnostics()}
          sourceSaving={isPanelSourceSaving()}
          testIdPrefix="panel"
          scrollTestID="workspace-panel-scroll"
          onDraftChange={setPanelSourceDraft}
          onOpenSource={() => {
            const n = activeName();
            if (n) void openPanelSourceEditor(n);
          }}
          onCloseSource={closePanelSourceEditor}
          onSaveSource={() => {
            const n = activeName();
            if (n) void savePanelSource(n, getPanelSourceDraft());
          }}
          onDelete={() => {
            const n = activeName();
            if (n) void deleteWorkspacePanel(n);
          }}
          onReload={() => {
            const n = activeName();
            if (n) void reloadPanel(n);
          }}
          onInvoke={(handlerId, val) => {
            const n = activeName();
            if (n) return dispatchPanelUiEvent(n, handlerId, val);
          }}
          onViewportChange={(w, h) => {
            const n = activeName();
            if (n) {
              reportPanelViewport(n, getActiveWorkspaceId(), {
                detached: false,
                width: w,
                height: h,
              });
            }
          }}
        />
      </If>
    </View>
  );
}
