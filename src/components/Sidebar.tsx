import { colorScheme, keymap, Scroll, signal, Text, View, type JSX, type Signal } from "nsh";
import { isAvailable as hasWindow, titleBar } from "nsh/desktop";
import { getLangPref, L, setLangPref, toggleTheme } from "../lib/i18n";
import { runStatusIndicator } from "../lib/statusFormat";
import {
  getQuickRunPresets,
  getRecentRunsLimit,
  getSidebarRecentOpen,
  getSidebarSections,
  removeQuickRunPreset,
  setCustomizeTabActive,
  setSidebarRecentOpen,
  type QuickRunPreset,
} from "../lib/preferences";
import { since } from "../lib/time";
import {
  activeSection,
  closeRunDetail,
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getDaemonHealth,
  getDaemonMode,
  getPendingApprovalCount,
  getPendingApprovals,
  getPendingAttentionCount,
  getPendingHumanInputs,
  getScheduleStatuses,
  getSelectedTraceId,
  getServiceStatuses,
  getSessions,
  getStatsOverview,
  getUnresolvedFeedbackCount,
  getWorkflows,
  getWorkspaces,
  isRunDetailOpen,
  isWorkflowEditorOpen,
  openRunDetail,
  pickAndAddWorkspace,
  selectSection,
  selectWorkspace,
  setNewRunModalOpen,
  setSettingsTab,
  setSidebarOpen,
  startWorkflowRun,
} from "../store/appStore";
import type { SessionSummary } from "../store/types";
import {
  alpha,
  cardEdge,
  colors,
  corner,
  Count,
  DropdownMenu,
  duration,
  fill,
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
} from "../ui";
import { QuickRunPresetDialog } from "./QuickRunPresetDialog";

const SIDEBAR_INSET = 8;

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
      <View
        testID={props.testID}
        onPress={handleToggle}
        role={collapsible ? "button" : undefined}
        hoverStyle={collapsible ? { opacity: 0.8 } : undefined}
        style={{
          flex: 1,
          minWidth: 0,
          flexDirection: "row",
          alignItems: "center",
          gap: 4,
        }}
      >
        <Text style={{ flexShrink: 1, fontSize: 12, fontWeight: "600", color: colors.muted, letterSpacing: 0.4 }}>
          {props.title}
        </Text>
        <If when={collapsible}>
          <Icon name={expanded() ? "chevron-up" : "chevron-down"} size={12} tint={colors.faint} />
        </If>
      </View>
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

function SideEmpty(props: { text: string }) {
  return (
    <Text style={{ fontSize: 13.5, color: colors.faint, paddingHorizontal: 20, paddingVertical: 6 }}>
      {props.text}
    </Text>
  );
}

export function Sidebar() {
  const presetDialogOpen = signal(false);
  const editingPreset = signal<QuickRunPreset | null>(null);
  const launchingPresetId = signal<string | null>(null);

  const rowText = (muted = false) =>
    ({
      flex: 1,
      minWidth: 0,
      fontSize: 14.5,
      color: muted ? colors.muted : colors.text,
      numberOfLines: 1,
    }) as const;

  const activeWs = () =>
    getWorkspaces().find((w) => w.id === getActiveWorkspaceId()) ?? getWorkspaces()[0] ?? null;

  const pinnedPresets = () => getQuickRunPresets().filter((p) => p.pinned);
  const runningSessions = () =>
    getSessions().filter((s) => s.status === "running" || s.status === "queued");
  const recentSessions = () => {
    const limit = getRecentRunsLimit();
    const out: SessionSummary[] = [];
    const seenEmptyScheduledWf = new Set<string>();
    for (const s of getSessions()) {
      if (s.status === "running" || s.status === "queued") continue;
      const isEmptyScheduledTick =
        s.source === "schedule" &&
        s.status === "completed" &&
        (s.total_tokens?.total_tokens ?? 0) === 0;
      if (isEmptyScheduledTick) {
        if (seenEmptyScheduledWf.has(s.workflow_name)) continue;
        seenEmptyScheduledWf.add(s.workflow_name);
      }
      out.push(s);
      if (out.length >= limit) break;
    }
    return out;
  };

  const mcpSummary = () => {
    const h = getDaemonHealth();
    if (!h || h.mcp_total === 0) return "";
    return `${h.mcp_connected}/${h.mcp_total}`;
  };

  const enabledScheduleCount = () =>
    getScheduleStatuses().filter((s) => s.enabled).length +
    getServiceStatuses().filter((s) => s.state === "running" || s.state === "starting" || s.enabled)
      .length;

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
      await startWorkflowRun({
        workspaceId: getActiveWorkspaceId(),
        workflowName: preset.workflow,
        input: preset.input,
        source: "studio",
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
    const fromStats = getStatsOverview()?.active_runs ?? [];
    if (fromStats.length > 0) return fromStats;
    return getSessions()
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
      getDaemonHealth()?.active_runs ?? 0,
      liveActiveRuns().length,
    );

  const handleLiveStatusPress = () => {
    const firstApr = getPendingApprovals()[0];
    if (firstApr) {
      void openRunDetail(firstApr.trace_id);
      return;
    }
    const firstActive = liveActiveRuns()[0];
    if (firstActive) {
      void openRunDetail(firstActive.trace_id);
      return;
    }
    selectSection("overview");
  };

  return (
    <View style={{ flex: 1, minWidth: 0 }}>
      {/* Title header row aligned level with macOS traffic lights */}
      <View
        desktop={{ windowDrag: true }}
        style={{
          height: size.bar - SIDEBAR_INSET,
          paddingBottom: SIDEBAR_INSET,
          flexDirection: "row",
          alignItems: "center",
          gap: 10,
          paddingLeft: (hasWindow ? Math.max(0, titleBar().left - SIDEBAR_INSET) : 0) + 18,
          paddingRight: 10,
        }}
      >
        <Text style={{ flex: 1, fontSize: 16, fontWeight: "600", color: colors.text }}>Marklet</Text>
        <IconButton
          icon="sidebar"
          label={L("Hide sidebar", "收起侧栏")}
          shortcut={keymap.label("mod+b")}
          onPress={() => setSidebarOpen(false)}
        />
      </View>

      <Scroll testID="sidebar-scroll" style={{ flex: 1, minWidth: 0 }}>
        <View style={{ width: "100%", minWidth: 0, overflow: "hidden", paddingBottom: 16 }}>
          {/* Workspace switcher dropdown */}
          <View style={{ paddingTop: 4, paddingBottom: 4 }}>
            <DropdownMenu
              placement="bottom"
              align="start"
              trigger={
                <View
                  role="button"
                  testID="workspace-switcher"
                  accessibilityLabel={activeWs()?.name ?? L("Workspace switcher", "切换工作区")}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                  activeStyle={{ transform: [{ scale: press.row }] }}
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
                    transitionProperty: "background-color, transform",
                    transitionDuration: duration.settle,
                    transitionTimingFunction: "ease-out",
                  }}
                >
                  <Icon name="folder" size={17} tint={colors.muted} />
                  <Text style={rowText()}>{activeWs()?.name ?? L("Starter Workspace", "示例工作区")}</Text>
                  <Icon name="chevron-down" size={14} tint={colors.faint} />
                </View>
              }
            >
              <>
                <Each of={getWorkspaces()} key={(w) => w.id}>
                  {(w) => (
                    <MenuRow
                      label={w().name}
                      icon={w().id === getActiveWorkspaceId() ? "check" : "folder"}
                      onSelect={() => void selectWorkspace(w().id)}
                    />
                  )}
                </Each>
                <MenuSep />
                <MenuRow
                  icon="plus"
                  label={L("Add workspace…", "添加工作区…")}
                  onSelect={() => void pickAndAddWorkspace()}
                />
                <MenuRow
                  icon="settings"
                  label={L("Manage workspaces", "管理工作区")}
                  onSelect={() => {
                    setCustomizeTabActive(false);
                    setSettingsTab("workspaces");
                    selectSection("settings");
                  }}
                />
              </>
            </DropdownMenu>

            <SidebarRow
              onPress={() => setNewRunModalOpen(true)}
              testID="sidebar-new-run-btn"
              title={L("New run", "新建运行")}
            >
              <>
                <Icon name="plus" size={17} tint={colors.muted} />
                <Text style={rowText()}>{L("New run", "新建运行")}</Text>
                <Kbd keys={keymap.label("mod+n") || "⌘N"} />
              </>
            </SidebarRow>
          </View>

          {/* Always-visible live session status strip */}
          <View
            role="button"
            testID="sidebar-live-status"
            accessibilityLabel={L("Live engine session status", "实时会话状态")}
            onPress={handleLiveStatusPress}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
            activeStyle={{ transform: [{ scale: press.row }] }}
            style={{
              minHeight: 32,
              marginHorizontal: 10,
              marginTop: 4,
              marginBottom: 4,
              paddingHorizontal: 10,
              borderRadius: corner.item,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: alpha(colors.text, 0.025),
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
            }}
          >
            <Indicator
              status={
                getPendingAttentionCount() > 0
                  ? "waiting"
                  : liveRunningCount() > 0
                    ? "running"
                    : "done"
              }
            />
            <Text style={{ flex: 1, fontSize: 12.5, color: colors.muted, numberOfLines: 1, fontVariant: ["tabular-nums"] }}>
              {liveRunningCount() > 0 || getPendingAttentionCount() > 0
                ? L(
                    `${liveRunningCount()} running · ${getPendingAttentionCount()} pending`,
                    `${liveRunningCount()} 运行中 · ${getPendingAttentionCount()} 待处理`,
                  )
                : L("Idle · No active runs", "空闲 · 无运行中会话")}
            </Text>
          </View>

          {/* Primary sections */}
          <View style={{ paddingTop: 4 }}>
            <SidebarRow
              onPress={() => selectSection("overview")}
              selected={activeSection() === "overview"}
              testID="nav-overview"
              title={L("Overview", "概览")}
            >
              <>
                <Icon
                  name="overview"
                  size={17}
                  tint={activeSection() === "overview" ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: activeSection() === "overview" ? "600" : "400" }}>
                  {L("Overview", "概览")}
                </Text>
                <If when={liveRunningCount() > 0}>
                  <Text style={{ fontSize: 12.5, color: colors.info, fontVariant: ["tabular-nums"] }}>
                    {String(liveRunningCount())}
                  </Text>
                </If>
                <If when={getUnresolvedFeedbackCount() > 0}>
                  <Count value={getUnresolvedFeedbackCount()} />
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => {
                selectSection("sessions");
                closeRunDetail();
              }}
              selected={activeSection() === "sessions" && !isRunDetailOpen()}
              testID="nav-sessions"
              title={L("Runs", "运行记录")}
            >
              <>
                <Icon
                  name="activity"
                  size={17}
                  tint={activeSection() === "sessions" && !isRunDetailOpen() ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: activeSection() === "sessions" && !isRunDetailOpen() ? "600" : "400" }}>
                  {L("Runs", "运行记录")}
                </Text>
                <If when={getPendingApprovalCount() > 0}>
                  <Count value={getPendingApprovalCount()} />
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => {
                selectSection("workflows");
                closeWorkflowEditor();
              }}
              selected={activeSection() === "workflows" && !isWorkflowEditorOpen()}
              testID="nav-workflows"
              title={L("Workflows", "工作流")}
            >
              <>
                <Icon
                  name="workflow"
                  size={17}
                  tint={activeSection() === "workflows" && !isWorkflowEditorOpen() ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: activeSection() === "workflows" && !isWorkflowEditorOpen() ? "600" : "400" }}>
                  {L("Workflows", "工作流")}
                </Text>
                <If when={getWorkflows().length > 0}>
                  <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {String(getWorkflows().length)}
                  </Text>
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => selectSection("schedules")}
              selected={activeSection() === "schedules"}
              testID="nav-schedules"
              title={L("Tasks & Services", "任务与服务")}
            >
              <>
                <Icon
                  name="calendar-clock"
                  size={17}
                  tint={activeSection() === "schedules" ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: activeSection() === "schedules" ? "600" : "400" }}>
                  {L("Tasks & Services", "任务与服务")}
                </Text>
                <If when={enabledScheduleCount() > 0}>
                  <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {String(enabledScheduleCount())}
                  </Text>
                </If>
              </>
            </SidebarRow>

            <SidebarRow
              onPress={() => selectSection("tools")}
              selected={activeSection() === "tools"}
              testID="nav-tools"
              title={L("Tools & Connections", "工具与连接")}
            >
              <>
                <Icon
                  name="plug"
                  size={17}
                  tint={activeSection() === "tools" ? colors.text : colors.muted}
                />
                <Text style={{ ...rowText(), fontWeight: activeSection() === "tools" ? "600" : "400" }}>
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

          {/* Quick Runs (pinned presets) */}
          <If when={getSidebarSections().quickRuns}>
            <>
              <SideHeading
                title={L("Quick Runs", "快捷运行")}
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
              <If when={pinnedPresets().length === 0}>
                <SideEmpty text={L("Pin frequent runs for 1-click launch", "固定常用运行以便一键启动")} />
              </If>
            </>
          </If>

          {/* Pending attention items: approvals & human inputs (only shown when active items exist) */}
          <If when={getSidebarSections().approvals && getPendingAttentionCount() > 0}>
            <>
              <SideHeading
                title={L("Needs attention", "待处理")}
                count={getPendingAttentionCount() || undefined}
                accent
                testID="side-approvals"
              />
              <Each of={getPendingApprovals()} key={(a) => a.approval_id}>
                {(apr) => (
                  <SidebarRow
                    onPress={() => void openRunDetail(apr().trace_id)}
                    selected={
                      activeSection() === "sessions" &&
                      isRunDetailOpen() &&
                      getSelectedTraceId() === apr().trace_id
                    }
                    testID={`side-approval-${apr().approval_id}`}
                    title={apr().tool_name}
                  >
                    <>
                      <Indicator status="waiting" />
                      <Text style={rowText()}>{apr().tool_name}</Text>
                      <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {since(apr().created_at)}
                      </Text>
                    </>
                  </SidebarRow>
                )}
              </Each>
              <Each of={getPendingHumanInputs()} key={(h) => h.request_id}>
                {(req) => (
                  <SidebarRow
                    onPress={() => void openRunDetail(req().trace_id)}
                    selected={
                      activeSection() === "sessions" &&
                      isRunDetailOpen() &&
                      getSelectedTraceId() === req().trace_id
                    }
                    testID={`side-human-input-${req().request_id}`}
                    title={req().step_id}
                  >
                    <>
                      <Indicator status="waiting" />
                      <Text style={rowText()}>{`${req().workflow_name} · ${req().step_id}`}</Text>
                      <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {since(req().created_at)}
                      </Text>
                    </>
                  </SidebarRow>
                )}
              </Each>
              <If when={getUnresolvedFeedbackCount() > 0}>
                <SidebarRow
                  onPress={() => selectSection("overview")}
                  selected={activeSection() === "overview"}
                  testID="side-unresolved-feedback"
                  title={L("Unresolved feedback", "待处理负向反馈")}
                >
                  <>
                    <Icon name="feedback-gap" size={14} tint={colors.danger} />
                    <Text style={rowText()}>{L("Unresolved feedback", "待处理负向反馈")}</Text>
                    <Count value={getUnresolvedFeedbackCount()} />
                  </>
                </SidebarRow>
              </If>
            </>
          </If>

          {/* Running (only shown when active items exist) */}
          <If when={getSidebarSections().running && runningSessions().length > 0}>
            <>
              <SideHeading
                title={L("Running", "运行中")}
                count={runningSessions().length || undefined}
                testID="side-running"
              />
              <Each of={runningSessions()} key={(s) => s.session_id}>
                {(sess) => (
                  <SidebarRow
                    onPress={() => void openRunDetail(sess().latest_trace_id)}
                    selected={
                      activeSection() === "sessions" &&
                      isRunDetailOpen() &&
                      getSelectedTraceId() === sess().latest_trace_id
                    }
                    testID={`side-running-${sess().session_id}`}
                    title={`${sess().workflow_name} · ${sess().input_preview || sess().session_id}`}
                  >
                    <>
                      <Indicator status="running" />
                      <Text style={rowText()}>
                        {sess().input_preview
                          ? `${sess().workflow_name} · ${sess().input_preview}`
                          : sess().workflow_name}
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {since(sess().started_at)}
                      </Text>
                    </>
                  </SidebarRow>
                )}
              </Each>
            </>
          </If>

          {/* Recent */}
          <If when={getSidebarSections().recent && recentSessions().length > 0}>
            <>
              <SideHeading
                title={L("Recent", "最近运行")}
                isOpen={getSidebarRecentOpen()}
                onToggle={() => setSidebarRecentOpen(!getSidebarRecentOpen())}
                testID="side-recent"
              />
              <Each of={getSidebarRecentOpen() ? recentSessions() : []} key={(s) => s.session_id}>
                {(sess) => (
                  <SidebarRow
                    onPress={() => void openRunDetail(sess().latest_trace_id)}
                    selected={
                      activeSection() === "sessions" &&
                      isRunDetailOpen() &&
                      getSelectedTraceId() === sess().latest_trace_id
                    }
                    testID={`side-recent-${sess().session_id}`}
                    title={`${sess().workflow_name} · ${sess().input_preview || sess().session_id}`}
                  >
                    <>
                      <Indicator status={runStatusIndicator(sess().status)} />
                      <Text style={rowText(true)}>
                        {sess().input_preview
                          ? `${sess().workflow_name} · ${sess().input_preview}`
                          : sess().workflow_name}
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {since(sess().updated_at)}
                      </Text>
                    </>
                  </SidebarRow>
                )}
              </Each>
            </>
          </If>
        </View>
      </Scroll>

      {/* Pinned footer */}
      <Separator />
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 6,
          paddingVertical: 10,
          paddingHorizontal: 14,
        }}
      >
        <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Indicator status={getDaemonHealth() ? "online" : "error"} />
          <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 1, flexShrink: 1 }}>
            {L("Engine", "本地引擎")}
          </Text>
          <Text style={{ fontSize: 11.5, color: colors.faint, numberOfLines: 1 }}>
            {getDaemonMode() === "external" ? L("ext", "外部") : L("local", "内置")}
          </Text>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
          <DropdownMenu
            placement="top"
            align="end"
            trigger={
              <View
                role="button"
                testID="sidebar-lang-btn"
                accessibilityLabel={L("Language", "切换语言")}
                hoverStyle={hovered()}
                activeStyle={{ transform: [{ scale: press.control }] }}
                style={{
                  width: 28,
                  height: 28,
                  alignItems: "center",
                  justifyContent: "center",
                  borderRadius: corner.control,
                  borderCurve: "continuous",
                  transitionProperty: "background-color, transform",
                  transitionDuration: duration.settle,
                  transitionTimingFunction: "ease-out",
                }}
              >
                <Icon name="globe" size={16} tint={colors.muted} />
              </View>
            }
          >
            <>
              <MenuRow
                label={L("Follow System", "跟随系统")}
                icon={getLangPref() === "system" ? "check" : "monitor"}
                onSelect={() => setLangPref("system")}
              />
              <MenuRow
                label="English"
                icon={getLangPref() === "en" ? "check" : "globe"}
                onSelect={() => setLangPref("en")}
              />
              <MenuRow
                label="简体中文"
                icon={getLangPref() === "zh" ? "check" : "globe"}
                onSelect={() => setLangPref("zh")}
              />
            </>
          </DropdownMenu>
          <IconButton
            icon={colorScheme() === "dark" ? "sun" : "moon"}
            label={
              colorScheme() === "dark"
                ? L("Switch to Light Mode", "切换到浅色外观")
                : L("Switch to Dark Mode", "切换到深色外观")
            }
            testID="sidebar-theme-btn"
            onPress={() => toggleTheme()}
          />
          <IconButton
            icon="settings"
            label={L("Settings", "设置")}
            testID="nav-settings"
            selected={activeSection() === "settings" || activeSection() === "gallery"}
            onPress={() => selectSection("settings")}
          />
        </View>
      </View>

      <QuickRunPresetDialog
        open={presetDialogOpen()}
        initial={editingPreset()}
        onOpenChange={(open) => presetDialogOpen.set(open)}
      />
    </View>
  );
}
