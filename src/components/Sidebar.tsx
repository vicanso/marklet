import { type Bounds, computed, effect, reduceMotion, Scroll, signal, Text, View, type JSX, type Signal } from "nsh";
import { L } from "../lib/i18n";
import {
  getQuickRunPresets,
  getSidebarSections,
  removeQuickRunPreset,
  setCustomizeTabActive,
  type QuickRunPreset,
} from "../lib/preferences";
import { resolveWorkspaceName } from "../lib/statusFormat";
import { since } from "../lib/time";
import { WorkspaceBadge } from "./SqlExecutionCard";
import { useWorkbenchStore } from "../store/workbenchStore";
import {
  ActionSurface,
  actionShortcutLabel,
  alpha,
  APP_ACTIONS,
  Badge,
  Button,
  chromeGlass,
  colors,
  corner,
  Count,
  DisclosureButton,
  DropdownMenu,
  duration,
  fill,
  focusRing,
  follow,
  hovered,
  Icon,
  IconButton,
  Indicator,
  Kbd,
  MenuRow,
  MenuSep,
  press,
  pushToast,
  Separator,
  SidebarRow,
  size,
  spring,
  springTiming,
  tracking,
  WindowTitleBar,
} from "../ui";
import { QuickRunPresetDialog } from "./QuickRunPresetDialog";

function SideHeading(props: {
  title: string;
  count?: number | string;
  accent?: boolean;
  open?: Signal<boolean>;
  isOpen?: boolean;
  onToggle?: () => void;
  action?: JSX.Element;
  testID?: string;
}) {
  const o = props.open;
  const collapsible = Boolean(o || props.onToggle);
  const expanded = () => (o ? o() : Boolean(props.isOpen));
  const handleToggle = o ? () => o.set(!o()) : props.onToggle;
  const headingContent = (
    <>
      <Text style={{ flexShrink: 1, fontSize: 12, fontWeight: "600", color: colors.muted, letterSpacing: tracking.eyebrow }}>
        {props.title}
      </Text>
      <If when={collapsible}>
        <Icon name={expanded() ? "chevron-up" : "chevron-down"} size={12} tint={colors.faint} />
      </If>
    </>
  );
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 4,
        paddingLeft: 20,
        paddingRight: 14,
        paddingTop: 18,
        paddingBottom: 6,
      }}
    >
      <If
        when={collapsible}
        else={
          <View
            testID={props.testID}
            style={{
              flex: 1,
              minWidth: 0,
              flexDirection: "row",
              alignItems: "center",
              gap: 4,
            }}
          >
            {headingContent}
          </View>
        }
      >
        <DisclosureButton
          expanded={expanded()}
          testID={props.testID}
          accessibilityLabel={props.title}
          onPress={() => handleToggle?.()}
          hoverStyle={{ opacity: 0.8 }}
          style={{
            flex: 1,
            minWidth: 0,
            flexDirection: "row",
            alignItems: "center",
            gap: 4,
            borderRadius: corner.icon,
          }}
        >
          {headingContent}
        </DisclosureButton>
      </If>
      <If when={props.count !== undefined && props.count !== 0}>
        <If
          when={props.accent}
          else={
            <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
              {String(props.count)}
            </Text>
          }
        >
          <Count value={props.count!} />
        </If>
      </If>
      <If when={Boolean(props.action)}>{props.action!}</If>
    </View>
  );
}

export function Sidebar() {
  const store = useWorkbenchStore();
  const quickRunsOpen = signal(false);
  const presetDialogOpen = signal(false);
  const editingPreset = signal<QuickRunPreset | null>(null);
  const launchingPresetId = signal<string | null>(null);
  const sidebarScrollY = signal(0);
  const sidebarScrolled = computed(() => sidebarScrollY() > 2);

  const primaryNavIndex = computed<number>(() => {
    const sec = store.shell.activeSection();
    if (sec === "overview") return 0;
    if (sec === "sessions" && !store.shell.isRunDetailOpen()) return 1;
    if (sec === "workflows" && !store.workflows.isEditorOpen()) return 2;
    if (sec === "tools") return 3;
    return -1;
  });

  const defaultRowMetrics = (idx: number) => ({
    y: 4 + 1 + idx * (size.row + 2),
    height: size.row,
  });
  const navRowMetrics = signal<Record<number, { y: number; height: number }>>({});
  const rowMetricFor = (idx: number) => navRowMetrics()[idx] ?? defaultRowMetrics(idx);
  const recordNavRowLayout = (idx: number, bounds: Bounds) => {
    const nextY = bounds.origin.y;
    const nextH = bounds.size.height;
    if (!(nextH > 0)) return;
    const prev = navRowMetrics()[idx];
    if (prev && Math.abs(prev.y - nextY) < 0.25 && Math.abs(prev.height - nextH) < 0.25) {
      return;
    }
    navRowMetrics.update((m) => ({ ...m, [idx]: { y: nextY, height: nextH } }));
    if (!prev && idx === primaryNavIndex()) {
      pillY.set(nextY);
    }
  };

  let lastValidNavIndex = (() => {
    const init = primaryNavIndex();
    return init >= 0 ? init : 0;
  })();
  const clampedNavIndex = computed(() => {
    const idx = primaryNavIndex();
    if (idx >= 0) {
      lastValidNavIndex = idx;
    }
    return lastValidNavIndex;
  });

  const pillY = follow(() => rowMetricFor(clampedNavIndex()).y, spring.control);
  let wasPrimaryNavActive = primaryNavIndex() >= 0;
  effect(() => {
    const idx = primaryNavIndex();
    const active = idx >= 0;
    if (active && !wasPrimaryNavActive) {
      pillY.set(rowMetricFor(idx).y);
    }
    wasPrimaryNavActive = active;
  });

  const rowText = (muted = false) =>
    ({
      flex: 1,
      minWidth: 0,
      fontSize: 14.5,
      color: muted ? colors.muted : colors.text,
      numberOfLines: 1,
    }) as const;

  const activeWs = () =>
    store.workspaces.items().find((w) => w.id === store.workspaces.activeWorkspaceId()) ??
    store.workspaces.items()[0] ??
    null;

  const pinnedPresets = () => getQuickRunPresets().filter((p) => p.pinned);

  const mcpSummary = () => {
    const h = store.catalog.health();
    if (!h || h.mcp_total === 0) return "";
    return `${h.mcp_connected}/${h.mcp_total}`;
  };

  const engineHealthy = () => {
    const h = store.catalog.health();
    return Boolean(h && (!h.status || h.status === "ok") && !store.bootError());
  };

  const openNewPreset = () => {
    editingPreset.set(null);
    presetDialogOpen.set(true);
  };

  const openEditPreset = (preset: QuickRunPreset) => {
    editingPreset.set(preset);
    presetDialogOpen.set(true);
  };

  const handleLaunchPreset = async (preset: QuickRunPreset) => {
    if (launchingPresetId()) return;
    launchingPresetId.set(preset.id);
    try {
      await store.runs.startRun({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: preset.workflow,
        input: preset.input,
        source: "studio",
        origin: "manual",
        switchToSessions: true,
      });
    } catch (err) {
      pushToast({
        title: L(`Failed to run "${preset.title}"`, `启动「${preset.title}」失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      launchingPresetId.set(null);
    }
  };

  const liveActiveRuns = () => {
    const fromStats = store.catalog.statsOverview()?.active_runs ?? [];
    if (fromStats.length > 0) return fromStats;
    return store.runs.sessions()
      .filter(
        (s) =>
          s.status === "running" ||
          s.status === "queued" ||
          s.status === "waiting_approval" ||
          s.status === "waiting_input",
      )
      .map((s) => ({ trace_id: s.latest_trace_id }));
  };

  const liveRunningCount = () =>
    Math.max(
      store.catalog.health()?.active_runs ?? 0,
      liveActiveRuns().length,
    );

  return (
    <View style={{ flex: 1, minWidth: 0, position: "relative", ...chromeGlass(colors.sidebar) }}>
      <Scroll
        testID="sidebar-scroll"
        scrollbarInset={{ top: size.bar }}
        onScroll={(e) => sidebarScrollY.set(e.offset.y)}
        style={{ flex: 1, minWidth: 0 }}
      >
        <View
          style={{
            width: "100%",
            minWidth: 0,
            overflow: "hidden",
            paddingTop: size.bar + 4,
            paddingBottom: 16,
          }}
        >
          {/* Workspace switcher, New run (⌘N), and Search (⌘K) */}
          <View style={{ paddingBottom: 4 }}>
            <DropdownMenu
              placement="bottom"
              align="start"
              trigger={
                <ActionSurface
                  hasPopup
                  testID="workspace-switcher"
                  accessibilityLabel={activeWs()?.name ?? L("Workspace switcher", "切换工作区")}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                  activeStyle={reduceMotion() ? { backgroundColor: alpha(colors.text, fill.ghostPress) } : { transform: [{ scale: press.row }] }}
                  style={{
                    minHeight: size.row,
                    minWidth: 0,
                    overflow: "hidden",
                    marginHorizontal: 10,
                    marginVertical: 1,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 10,
                    paddingHorizontal: 10,
                    borderRadius: corner.item,
                    borderCurve: "continuous",
                    transitionProperty: reduceMotion() ? "background-color" : "background-color, transform",
                    transitionDuration: duration.press,
                    transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
                  }}
                >
                  <>
                    <Icon name="folder" size={17} tint={colors.muted} />
                    <Text style={rowText()}>{activeWs()?.name ?? L("Starter Workspace", "示例工作区")}</Text>
                    <Icon name="chevron-down" size={14} tint={colors.faint} />
                  </>
                </ActionSurface>
              }
            >
              <>
                <Each of={store.workspaces.items()} key={(w) => w.id}>
                  {(w) => (
                    <MenuRow
                      label={w().name}
                      icon={w().id === store.workspaces.activeWorkspaceId() ? "check" : "folder"}
                      onSelect={() => void store.workspaces.select(w().id)}
                    />
                  )}
                </Each>
                <MenuSep />
                <MenuRow
                  testID="sidebar-new-workspace"
                  icon="plus"
                  label={L("New workspace…", "新建工作区…")}
                  onSelect={() => store.shell.setNewWorkspaceModalOpen(true)}
                />
                <MenuRow
                  icon="folder"
                  label={L("Open existing folder…", "打开已有文件夹…")}
                  onSelect={() => void store.workspaces.pickAndAdd()}
                />
                <MenuRow
                  icon="settings"
                  label={L("Manage workspaces", "管理工作区")}
                  onSelect={() => {
                    setCustomizeTabActive(false);
                    store.shell.setSettingsTab("workspaces");
                    store.shell.selectSection("settings");
                  }}
                />
              </>
            </DropdownMenu>

            <SidebarRow
              onPress={() => store.shell.setNewRunModalOpen(true)}
              testID="sidebar-new-run-btn"
              title={L("New run", "新建运行")}
            >
              <>
                <Icon name="plus" size={17} tint={colors.muted} />
                <Text style={rowText()}>{L("New run", "新建运行")}</Text>
                <Kbd action={APP_ACTIONS.newRun} fallbackKeystroke="mod+n" />
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => store.shell.setCommandPaletteOpen(true)}
              testID="sidebar-search-btn"
              title={L("Search commands and workflows", "搜索命令与工作流")}
            >
              <>
                <Icon name="search" size={17} tint={colors.muted} />
                <Text style={rowText(true)}>{L("Search…", "搜索…")}</Text>
                <Kbd action={APP_ACTIONS.commandPalette} fallbackKeystroke="mod+k" />
              </>
            </SidebarRow>
          </View>

          {/* Primary navigation (4 items) with single sliding selection pill */}
          <View testID="sidebar-primary-nav" style={{ paddingTop: 4, position: "relative" }}>
            <View
              testID="sidebar-nav-selection-pill"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              style={{
                pointerEvents: "none",
                position: "absolute",
                top: 0,
                left: 10,
                right: 10,
                height: rowMetricFor(clampedNavIndex()).height,
                borderRadius: corner.item,
                borderCurve: "continuous",
                backgroundColor: alpha(colors.text, fill.selected),
                opacity: primaryNavIndex() >= 0 ? 1 : 0,
                transform: [{ translateY: pillY }],
                transitionProperty: reduceMotion() ? "none" : "opacity, background-color",
                transitionDuration: reduceMotion() ? 0 : duration.quick,
                transitionTimingFunction: "ease-out",
              }}
            />

            <SidebarRow
              onPress={() => store.shell.selectSection("overview")}
              selected={store.shell.activeSection() === "overview"}
              hideSelectedFill
              onLayout={({ bounds }) => recordNavRowLayout(0, bounds)}
              testID="nav-overview"
              title={L("Overview", "概览")}
            >
              <>
                <Icon
                  name="overview"
                  size={17}
                  tint={store.shell.activeSection() === "overview" ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: store.shell.activeSection() === "overview" ? "600" : "400" }}>
                  {L("Overview", "概览")}
                </Text>
                <If when={store.catalog.sidebarProblemWorkflowCount() > 0}>
                  <Count
                    variant="danger"
                    value={store.catalog.sidebarProblemWorkflowCount()}
                    testID="nav-overview-problems-badge"
                  />
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => {
                store.shell.selectSection("sessions");
                store.shell.closeRunDetail();
              }}
              selected={store.shell.activeSection() === "sessions" && !store.shell.isRunDetailOpen()}
              hideSelectedFill
              onLayout={({ bounds }) => recordNavRowLayout(1, bounds)}
              testID="nav-sessions"
              title={L("Runs", "运行记录")}
            >
              <>
                <Icon
                  name="activity"
                  size={17}
                  tint={store.shell.activeSection() === "sessions" && !store.shell.isRunDetailOpen() ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: store.shell.activeSection() === "sessions" && !store.shell.isRunDetailOpen() ? "600" : "400" }}>
                  {L("Runs", "运行记录")}
                </Text>
                <If when={liveRunningCount() > 0}>
                  <View testID="nav-runs-live-badge">
                    <Badge
                      size="sm"
                      variant="info"
                      label={liveRunningCount() > 99 ? "99+" : String(liveRunningCount())}
                    />
                  </View>
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => {
                store.shell.selectSection("workflows");
                store.workflows.closeEditor();
              }}
              selected={store.shell.activeSection() === "workflows" && !store.workflows.isEditorOpen()}
              hideSelectedFill
              onLayout={({ bounds }) => recordNavRowLayout(2, bounds)}
              testID="nav-workflows"
              title={L("Workflows", "工作流")}
            >
              <>
                <Icon
                  name="workflow"
                  size={17}
                  tint={store.shell.activeSection() === "workflows" && !store.workflows.isEditorOpen() ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: store.shell.activeSection() === "workflows" && !store.workflows.isEditorOpen() ? "600" : "400" }}>
                  {L("Workflows", "工作流")}
                </Text>
                <If when={store.workflows.items().length > 0}>
                  <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {String(store.workflows.items().length)}
                  </Text>
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => store.shell.selectSection("tools")}
              selected={store.shell.activeSection() === "tools"}
              hideSelectedFill
              onLayout={({ bounds }) => recordNavRowLayout(3, bounds)}
              testID="nav-tools"
              title={L("Tools & Connections", "工具与连接")}
            >
              <>
                <Icon
                  name="plug"
                  size={17}
                  tint={store.shell.activeSection() === "tools" ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: store.shell.activeSection() === "tools" ? "600" : "400" }}>
                  {L("Tools & Connections", "工具与连接")}
                </Text>
                <If when={Boolean(mcpSummary())}>
                  <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {mcpSummary()}
                  </Text>
                </If>
              </>
            </SidebarRow>
          </View>

          {/* Needs attention: pending approvals & pending human inputs directly beneath primary nav */}
          <If when={getSidebarSections().approvals && store.needsMe.waitsCount() > 0}>
            <>
              <SideHeading
                title={L("Needs attention", "待处理")}
                count={store.needsMe.waitsCount() || undefined}
                accent
                testID="side-approvals"
              />
              <Each of={store.needsMe.approvals()} key={(a) => a.approval_id}>
                {(apr) => {
                  const wsName = () =>
                    resolveWorkspaceName(
                      apr().workspace_id,
                      apr().workspace_name,
                      store.workspaces.items(),
                    );
                  const showWs = () =>
                    store.workspaces.items().length > 1 ||
                    (Boolean(apr().workspace_id) && apr().workspace_id !== store.workspaces.activeWorkspaceId());
                  return (
                    <SidebarRow
                      onPress={() => void store.shell.openRunDetail(apr().trace_id)}
                      selected={
                        store.shell.activeSection() === "sessions" &&
                        store.shell.isRunDetailOpen() &&
                        store.runs.selectedTraceId() === apr().trace_id
                      }
                      testID={`side-approval-${apr().approval_id}`}
                      title={
                        showWs() && wsName() ? `${apr().tool_name} · ${wsName()}` : apr().tool_name
                      }
                    >
                      <>
                        <Indicator status="waiting" />
                        <Text style={rowText()}>{apr().tool_name}</Text>
                        <If when={showWs() && Boolean(wsName())}>
                          <WorkspaceBadge
                            name={wsName()}
                            maxWidth={78}
                            testID={`side-approval-ws-${apr().approval_id}`}
                          />
                        </If>
                        <Text
                          style={{
                            fontSize: 12.5,
                            color: colors.faint,
                            fontVariant: ["tabular-nums"],
                            flexShrink: 0,
                          }}
                        >
                          {since(apr().created_at)}
                        </Text>
                      </>
                    </SidebarRow>
                  );
                }}
              </Each>
              <Each of={store.needsMe.humanInputs()} key={(h) => h.request_id}>
                {(req) => {
                  const wfDisplay = () => req().workflow_title?.trim() || req().workflow_name;
                  const wsName = () =>
                    resolveWorkspaceName(
                      req().workspace_id,
                      req().workspace_name,
                      store.workspaces.items(),
                    );
                  const showWs = () =>
                    store.workspaces.items().length > 1 ||
                    (Boolean(req().workspace_id) && req().workspace_id !== store.workspaces.activeWorkspaceId());
                  return (
                    <SidebarRow
                      onPress={() => void store.shell.openRunDetail(req().trace_id)}
                      selected={
                        store.shell.activeSection() === "sessions" &&
                        store.shell.isRunDetailOpen() &&
                        store.runs.selectedTraceId() === req().trace_id
                      }
                      testID={`side-human-input-${req().request_id}`}
                      title={
                        showWs() && wsName()
                          ? `${wfDisplay()} · ${req().step_id} · ${wsName()}`
                          : `${wfDisplay()} · ${req().step_id}`
                      }
                    >
                      <>
                        <Indicator status="waiting" />
                        <Text style={rowText()}>{`${wfDisplay()} · ${req().step_id}`}</Text>
                        <If when={showWs() && Boolean(wsName())}>
                          <WorkspaceBadge
                            name={wsName()}
                            maxWidth={78}
                            testID={`side-human-input-ws-${req().request_id}`}
                          />
                        </If>
                        <Text
                          style={{
                            fontSize: 12.5,
                            color: colors.faint,
                            fontVariant: ["tabular-nums"],
                            flexShrink: 0,
                          }}
                        >
                          {since(req().created_at)}
                        </Text>
                      </>
                    </SidebarRow>
                  );
                }}
              </Each>
            </>
          </If>

          {/* Quick Runs: rendered only when presets exist and collapsed by default */}
          <If when={getSidebarSections().quickRuns && pinnedPresets().length > 0}>
            <>
              <SideHeading
                title={L("Quick Runs", "快捷运行")}
                open={quickRunsOpen}
                count={pinnedPresets().length}
                testID="side-quick-runs"
                action={
                  <IconButton
                    icon="plus"
                    size="sm"
                    testID="sidebar-add-preset-btn"
                    label={L("Add quick-run preset", "新建快捷运行预设")}
                    onPress={openNewPreset}
                  />
                }
              />
              <If when={quickRunsOpen()}>
                <Each of={pinnedPresets()} key={(p) => p.id}>
                  {(preset) => (
                    <SidebarRow
                      onPress={() => void handleLaunchPreset(preset())}
                      testID={`side-preset-${preset().id}`}
                      title={`${preset().title} (${preset().workflow})`}
                      menu={
                        <>
                          <MenuRow
                            icon="play"
                            label={L("Run now", "立即运行")}
                            onSelect={() => void handleLaunchPreset(preset())}
                          />
                          <MenuRow
                            icon="edit"
                            label={L("Edit preset…", "编辑预设…")}
                            onSelect={() => openEditPreset(preset())}
                          />
                          <MenuSep />
                          <MenuRow
                            icon="trash"
                            danger
                            label={L("Delete preset", "删除预设")}
                            onSelect={() => removeQuickRunPreset(preset().id)}
                          />
                        </>
                      }
                    >
                      <>
                        <Icon
                          name="zap"
                          size={14}
                          tint={launchingPresetId() === preset().id ? colors.info : colors.muted}
                        />
                        <Text style={rowText()}>{preset().title}</Text>
                        <Icon name="play" size={12} tint={colors.faint} />
                      </>
                    </SidebarRow>
                  )}
                </Each>
              </If>
            </>
          </If>
        </View>
      </Scroll>

      {/* Title header row aligned level with macOS traffic lights, floating over sidebar-scroll */}
      <WindowTitleBar
        testID="sidebar-title-bar"
        floating
        scrolled={sidebarScrolled()}
        style={{
          height: size.bar,
          paddingLeft: 12,
          paddingRight: 10,
          gap: 10,
          ...chromeGlass(colors.sidebar),
        }}
      >
        <Text style={{ flex: 1, fontSize: 16, lineHeight: 22, letterSpacing: tracking.title, fontWeight: "600", color: colors.text }}>Marklet</Text>
        <IconButton
          icon="sidebar"
          label={L("Hide sidebar", "收起侧栏")}
          shortcut={actionShortcutLabel(APP_ACTIONS.toggleSidebar, "mod+b")}
          onPress={() => store.shell.setSidebarOpen(false)}
        />
      </WindowTitleBar>

      {/* Single-row footer: engine health dot + Settings button */}
      <Separator />
      <View
        testID="sidebar-footer"
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 6,
          paddingVertical: 8,
          paddingHorizontal: 10,
        }}
      >
        <ActionSurface
          testID="sidebar-engine-status"
          accessibilityLabel={
            engineHealthy()
              ? L("Engine healthy — view engine settings", "引擎运行正常 — 查看引擎状态")
              : L("Engine abnormal — view engine settings", "引擎状态异常 — 查看引擎详情")
          }
          onPress={() => {
            setCustomizeTabActive(false);
            store.shell.setSettingsTab("engine");
            store.shell.selectSection("settings");
          }}
          hoverStyle={hovered()}
          activeStyle={reduceMotion() ? undefined : { transform: [{ scale: press.control }] }}
          focusStyle={focusRing()}
          style={{
            flex: 1,
            minWidth: 0,
            minHeight: size.controlSm,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 8,
            borderRadius: corner.control,
            borderCurve: "continuous",
            transitionProperty: reduceMotion() ? "background-color" : "background-color, transform",
            transitionDuration: duration.press,
            transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
          }}
        >
          <>
            <Indicator status={engineHealthy() ? "online" : "error"} />
            <Text
              style={{
                fontSize: 12.5,
                color: engineHealthy() ? colors.muted : colors.danger,
                numberOfLines: 1,
                flexShrink: 1,
              }}
            >
              {engineHealthy() ? L("Engine", "引擎正常") : L("Engine error", "引擎异常")}
            </Text>
          </>
        </ActionSurface>
        <Button
          size="sm"
          variant={store.shell.activeSection() === "settings" || store.shell.activeSection() === "gallery" ? "secondary" : "ghost"}
          icon="settings"
          label={L("Settings", "设置")}
          testID="nav-settings"
          onPress={() => store.shell.selectSection("settings")}
        />
      </View>

      <QuickRunPresetDialog
        open={presetDialogOpen()}
        initial={editingPreset()}
        onOpenChange={(open) => presetDialogOpen.set(open)}
      />
    </View>
  );
}
