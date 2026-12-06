import { Scroll, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  closePanelSourceEditor,
  createStarterPanel,
  deleteWorkspacePanel,
  dispatchPanelUiEvent,
  getActivePanelName,
  getMarkletEnvDts,
  getPanels,
  getPanelSnapshots,
  getPanelSourceDiagnostics,
  getPanelSourceDraft,
  isPanelLoading,
  isPanelSourceDrawerOpen,
  isPanelSourceSaving,
  openPanelSourceEditor,
  reloadPanel,
  savePanelSource,
  selectPanelTab,
  setPanelSourceDraft,
  togglePanelColumn,
} from "../../store/appStore";
import {
  alpha,
  Badge,
  Button,
  CodeEditor,
  colors,
  Empty,
  Icon,
  IconButton,
  type IconName,
  mono,
  Separator,
  size,
  Spinner,
  tints,
} from "../../ui";
import { corner, fill } from "../../ui/tokens";
import { PanelNodeRenderer } from "./PanelNodeRenderer";

function safePanelIcon(raw: string): IconName {
  switch (raw) {
    case "activity":
    case "alert":
    case "bookmark":
    case "bot":
    case "brain":
    case "chart":
    case "clock":
    case "document":
    case "gauge":
    case "globe":
    case "layers":
    case "panel-right":
    case "plug":
    case "search":
    case "server":
    case "sliders":
    case "sparkles":
    case "steps":
    case "terminal":
    case "tools":
    case "workflow":
    case "zap":
      return raw;
    default:
      return "panel-right";
  }
}

export function WorkspacePanelColumn() {
  const logsOpen = signal(false);

  const panels = getPanels;
  const activeName = () => {
    const cur = getActivePanelName();
    if (cur && panels().some((p) => p.name === cur)) return cur;
    return panels()[0]?.name ?? null;
  };
  const activeMeta = () => panels().find((p) => p.name === activeName()) ?? null;
  const activeSnap = () => {
    const n = activeName();
    return n ? (getPanelSnapshots()[n] ?? null) : null;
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
        <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 4 }}>
          <If
            when={panels().length > 0}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingLeft: 4 }}>
                <Icon name="panel-right" size={14} tint={colors.muted} />
                <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                  {L("Workspace Panels", "工作区面板")}
                </Text>
              </View>
            }
          >
            <Each of={panels()} key={(p) => p.name}>
              {(p) => {
                const selected = () => activeName() === p().name;
                return (
                  <View
                    testID={`panel-tab-${p().name}`}
                    role="tab"
                    onPress={() => selectPanelTab(p().name)}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                    style={{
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
        when={panels().length > 0}
        else={
          <View style={{ flex: 1, justifyContent: "center", padding: 20 }}>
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
          </View>
        }
      >
        <View style={{ flex: 1, minHeight: 0 }}>
          {/* Collapsible built-in source editor drawer */}
          <If when={isPanelSourceDrawerOpen() && Boolean(activeName())}>
            <View
              testID="panel-source-drawer"
              style={{
                borderBottomWidth: 1,
                borderBottomColor: colors.line,
                backgroundColor: colors.background,
                padding: 10,
                gap: 8,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <Text style={{ fontSize: 12, fontFamily: mono, color: colors.muted }}>
                  {`panels/${activeName()}.tsx`}
                </Text>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Button
                    testID="panel-delete-btn"
                    size="sm"
                    variant="danger"
                    label={L("Delete", "删除")}
                    onPress={() => {
                      const n = activeName();
                      if (n) void deleteWorkspacePanel(n);
                    }}
                  />
                  <Button
                    testID="panel-close-source-btn"
                    size="sm"
                    variant="ghost"
                    label={L("Close", "关闭")}
                    onPress={closePanelSourceEditor}
                  />
                  <Button
                    testID="panel-save-source-btn"
                    size="sm"
                    variant="primary"
                    loading={isPanelSourceSaving()}
                    label={L("Save & Reload", "保存并重载")}
                    onPress={() => {
                      const n = activeName();
                      if (n) void savePanelSource(n, getPanelSourceDraft());
                    }}
                  />
                </View>
              </View>
              <View
                style={{
                  borderWidth: 1,
                  borderColor: colors.border,
                  borderRadius: corner.field,
                  overflow: "hidden",
                }}
              >
                <CodeEditor
                  testID="panel-source-editor"
                  value={getPanelSourceDraft()}
                  language="typescript"
                  minHeight={180}
                  maxRows={14}
                  typeDefinitions={getMarkletEnvDts()}
                  onChange={setPanelSourceDraft}
                />
              </View>
              <If when={getPanelSourceDiagnostics().length > 0}>
                <View style={{ gap: 4 }}>
                  <Each of={getPanelSourceDiagnostics()} key={(d, i) => `${d.code}:${i}`}>
                    {(d) => (
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Badge
                          size="sm"
                          variant={d().severity === "error" ? "danger" : "warn"}
                          label={d().code}
                        />
                        <Text style={{ flex: 1, fontSize: 11.5, color: colors.muted }}>
                          {d().message}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>

          {/* Runtime or validation error card */}
          <If
            when={!activeError()}
            else={
              <Scroll style={{ flex: 1, minHeight: 0 }} contentStyle={{ padding: 14, gap: 12 }}>
                <View
                  testID="panel-error-card"
                  style={{
                    padding: 12,
                    gap: 8,
                    borderRadius: corner.field,
                    borderWidth: 1,
                    borderColor: alpha(colors.danger, 0.35),
                    backgroundColor: tints.danger,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <Icon name="alert" size={15} tint={colors.danger} />
                    <Text style={{ fontSize: 13, fontWeight: "600", color: colors.danger }}>
                      {L("Panel Error", "面板运行或校验错误")}
                    </Text>
                  </View>
                  <View selectable>
                    <Text style={{ fontSize: 12, fontFamily: mono, color: colors.text }}>
                      {activeError() ?? ""}
                    </Text>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 4 }}>
                    <Button
                      testID="panel-error-edit-btn"
                      size="sm"
                      variant="secondary"
                      label={L("Edit Source", "编辑源码")}
                      onPress={() => {
                        const n = activeName();
                        if (n) void openPanelSourceEditor(n);
                      }}
                    />
                    <Button
                      testID="panel-error-reload-btn"
                      size="sm"
                      variant="primary"
                      icon="refresh"
                      label={L("Reload", "重试加载")}
                      onPress={() => {
                        const n = activeName();
                        if (n) void reloadPanel(n);
                      }}
                    />
                  </View>
                </View>
              </Scroll>
            }
          >
            {/* Live mounted panel tree */}
            <If
              when={!isPanelLoading() || Boolean(activeSnap()?.root)}
              else={
                <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 8 }}>
                  <Spinner size={18} tint={colors.muted} />
                  <Text style={{ fontSize: 12.5, color: colors.muted }}>
                    {L("Loading panel…", "正在加载面板…")}
                  </Text>
                </View>
              }
            >
              <Scroll
                testID="workspace-panel-scroll"
                style={{ flex: 1, minHeight: 0 }}
                contentStyle={{ padding: 14, gap: 12 }}
              >
                <PanelNodeRenderer
                  root={() => activeSnap()?.root ?? null}
                  onInvoke={(handlerId, val) => {
                    const n = activeName();
                    if (n) return dispatchPanelUiEvent(n, handlerId, val);
                  }}
                />
              </Scroll>
            </If>
          </If>

          {/* Optional panel console log strip */}
          <If when={(activeSnap()?.logs?.length ?? 0) > 0}>
            <View
              style={{
                borderTopWidth: 0.5,
                borderTopColor: colors.line,
                backgroundColor: colors.background,
                paddingHorizontal: 10,
                paddingVertical: 6,
                gap: 6,
              }}
            >
              <View
                role="button"
                onPress={() => logsOpen.update((v) => !v)}
                style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}
              >
                <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                  {L(
                    `Panel Console (${activeSnap()?.logs.length ?? 0})`,
                    `面板日志 (${activeSnap()?.logs.length ?? 0})`,
                  )}
                </Text>
                <Icon
                  name={logsOpen() ? "chevron-down" : "chevron"}
                  size={12}
                  tint={colors.faint}
                />
              </View>
              <If when={logsOpen()}>
                <Separator />
                <Scroll style={{ maxHeight: 110 }} contentStyle={{ gap: 2 }}>
                  <Each of={activeSnap()?.logs ?? []} key={(l, i) => `${i}:${l}`}>
                    {(line) => (
                      <View selectable>
                        <Text style={{ fontSize: 11, fontFamily: mono, color: colors.muted }}>
                          {line()}
                        </Text>
                      </View>
                    )}
                  </Each>
                </Scroll>
              </If>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}
