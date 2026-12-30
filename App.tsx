import { cleanup, colorScheme, effect, keymap, LayoutAnimation, mount, reduceMotion, signal, Text, untracked, View, type ViewRef } from "nsh";
import {
  isAvailable as desktopAvailable,
  type MenuItem,
  Window,
} from "nsh/desktop";
import trayIcon from "./assets/tray.svg";
import { AboutDialog } from "./src/components/AboutDialog";
import { NewRunDialog } from "./src/components/NewRunDialog";
import { NewWorkspaceDialog } from "./src/components/NewWorkspaceDialog";
import { TitlebarUpdateChip } from "./src/components/TitlebarUpdateChip";
import { WorkflowEvolveDialog } from "./src/components/WorkflowEvolveDialog";
import { WorkflowRevisionsDialog } from "./src/components/WorkflowRevisionsDialog";
import { DetachedPanelWindow } from "./src/components/panels/DetachedPanelWindow";
import { WorkspacePanelColumn } from "./src/components/panels/WorkspacePanelColumn";
import { Sidebar } from "./src/components/Sidebar";
import { getLangPref, getThemePref, L, setLangPref, setThemePref, toggleTheme } from "./src/lib/i18n";
import {
  getNotificationPrefs,
  getQuickRunPresets,
  getQuickRunShortcut,
  setCustomizeTabActive,
  setNotificationMode,
} from "./src/lib/preferences";
import { buildDockMenuItems, buildTrayDescriptor, type TrayMenuCallbacks, type TrayMenuState } from "./src/lib/trayMenu";
import { OverviewPage } from "./src/pages/OverviewPage";
import { SessionsPage } from "./src/pages/SessionsPage";
import { SettingsPage } from "./src/pages/SettingsPage";
import { ToolsMcpPage } from "./src/pages/ToolsMcpPage";
import { WorkflowsPage } from "./src/pages/WorkflowsPage";
import { createNshDesktopHostAdapter } from "./src/store/adapters/nshDesktopHostAdapter";
import { createWorkbenchStore, useWorkbenchStore, WorkbenchContext } from "./src/store/workbenchStore";
import {
  actionShortcutLabel,
  APP_ACTIONS,
  AppToastStack,
  Button,
  colors,
  type CommandItem,
  CommandPalette,
  duration,
  Empty,
  IconButton,
  PageBarTrailingContext,
  pageShadow,
  pushToast,
  size,
  Spinner,
  SplitPane,
  SplitPaneGroup,
  spring,
  springTiming,
} from "./src/ui";

let appKeymapLoaded = false;

function ensureAppKeymapLoaded() {
  if (appKeymapLoaded) return;
  appKeymapLoaded = true;
  keymap.load([
    {
      bindings: {
        "mod+b": APP_ACTIONS.toggleSidebar,
        "mod+\\": APP_ACTIONS.togglePanels,
        "mod+k": APP_ACTIONS.commandPalette,
        "mod+n": APP_ACTIONS.newRun,
        "mod+s": APP_ACTIONS.saveWorkflow,
        "mod+enter": APP_ACTIONS.runWorkflow,
        "mod+1": APP_ACTIONS.navOverview,
        "mod+2": APP_ACTIONS.navRuns,
        "mod+3": APP_ACTIONS.navWorkflows,
        "mod+4": APP_ACTIONS.navTools,
        "mod+5": APP_ACTIONS.navSettings,
        "mod+,": APP_ACTIONS.navSettings,
      },
    },
  ]);
}

function WorkbenchShell() {
  ensureAppKeymapLoaded();
  const store = useWorkbenchStore();

  const surfaceLayoutSpring = {
    type: LayoutAnimation.Types.spring,
    ...spring.surface,
  } as const;
  let sidebarShellRef: ViewRef | null = null;
  let primaryPaneRef: ViewRef | null = null;
  let rightPaneShellRef: ViewRef | null = null;

  let wasBootedForSidebar = untracked(store.booted);
  let prevSidebarOpen = untracked(store.shell.sidebarOpen);
  effect(() => {
    const booted = store.booted();
    const nextOpen = store.shell.sidebarOpen();
    if (nextOpen !== prevSidebarOpen) {
      prevSidebarOpen = nextOpen;
      if (booted && wasBootedForSidebar && !reduceMotion()) {
        sidebarShellRef?.animateLayout(surfaceLayoutSpring);
        primaryPaneRef?.animateLayout(surfaceLayoutSpring);
      }
    }
    wasBootedForSidebar = booted;
  });

  let wasBootedForPanels = untracked(store.booted);
  let prevRightPanelVisible = untracked(store.panels.isRightPanelVisible);
  effect(() => {
    const booted = store.booted();
    const nextVisible = store.panels.isRightPanelVisible();
    if (nextVisible !== prevRightPanelVisible) {
      prevRightPanelVisible = nextVisible;
      if (booted && wasBootedForPanels && !reduceMotion()) {
        primaryPaneRef?.animateLayout(surfaceLayoutSpring);
        rightPaneShellRef?.animateLayout(surfaceLayoutSpring);
      }
    }
    wasBootedForPanels = booted;
  });

  effect(() => {
    if (!store.booted()) return;
    const wsId = store.workspaces.activeWorkspaceId();
    const _sec = store.shell.activeSection();
    const _wf = store.workflows.selectedWorkflowName();
    const _run = store.runs.selectedTraceId() ?? store.runs.workflowLiveTraceId();
    const visible = store.panels.isRightPanelVisible();
    const activePanel = store.panels.activePanelName();
    const snaps = untracked(store.panels.snapshots);
    const detached = untracked(store.panels.detachedPanels);
    if (visible || Object.keys(snaps).length > 0 || detached.length > 0) {
      void store.panels.syncWorkbenchContext(wsId);
    }
    if (
      visible &&
      activePanel &&
      !detached.some((d) => d.workspaceId === wsId && d.panelName === activePanel) &&
      !untracked(() => store.panels.panelSnapshot(activePanel, wsId))
    ) {
      void store.panels.mount(activePanel, wsId);
    }
  });

  keymap.onAction(APP_ACTIONS.toggleSidebar, () =>
    store.shell.setSidebarOpen(!store.shell.sidebarOpen()),
  );
  keymap.onAction(APP_ACTIONS.togglePanels, () => store.panels.toggleColumn());
  keymap.onAction(APP_ACTIONS.commandPalette, () =>
    store.shell.setCommandPaletteOpen(!store.shell.isCommandPaletteOpen()),
  );
  keymap.onAction(APP_ACTIONS.navOverview, () => store.shell.selectSection("overview"));
  keymap.onAction(APP_ACTIONS.navRuns, () => {
    store.shell.selectSection("sessions");
    store.shell.closeRunDetail();
  });
  keymap.onAction(APP_ACTIONS.navWorkflows, () => {
    store.shell.selectSection("workflows");
    store.workflows.closeEditor();
  });
  keymap.onAction(APP_ACTIONS.navTools, () => store.shell.selectSection("tools"));
  keymap.onAction(APP_ACTIONS.navSettings, () => {
    setCustomizeTabActive(false);
    store.shell.selectSection("settings");
  });
  keymap.onAction(APP_ACTIONS.newRun, () => store.shell.setNewRunModalOpen(true));

  const commandItems = (): CommandItem[] => {
    const navGroup = L("Navigation", "导航");
    const presetGroup = L("Quick Runs", "快捷运行");
    const actionGroup = L("Actions", "操作");
    const wfGroup = L("Workflows", "工作流");
    const recentGroup = L("Recent runs", "最近运行");
    const items: CommandItem[] = [
      { id: "nav:overview", label: L("Go to Overview", "前往概览工作台"), group: navGroup, shortcut: "mod+1" },
      { id: "nav:sessions", label: L("Go to Runs", "前往运行记录"), group: navGroup, shortcut: "mod+2" },
      { id: "nav:workflows", label: L("Go to Workflows", "前往工作流"), group: navGroup, shortcut: "mod+3" },
      {
        id: "nav:workflows-autorun",
        label: L("Go to Auto-run Workflows", "前往自动运行工作流"),
        group: navGroup,
        keywords: ["schedule", "cron", "timer", "webhook", "file_watch", "autorun", "定时", "自动运行", "触发器"],
      },
      { id: "nav:tools", label: L("Go to Tools & Connections", "前往工具与连接"), group: navGroup, shortcut: "mod+4" },
      {
        id: "nav:tools-services",
        label: L("Go to Background Services", "前往后台服务"),
        group: navGroup,
        keywords: ["service", "daemon", "background", "常驻", "服务", "后台服务"],
      },
      { id: "nav:settings", label: L("Go to Settings", "前往设置"), group: navGroup, shortcut: "mod+5" },
      {
        id: "nav:customize",
        label: L("Customize Marklet…", "自定义偏好设置…"),
        group: navGroup,
        keywords: ["customize", "preferences", "density", "sidebar", "font", "自定义", "密度", "侧栏", "偏好"],
      },
      { id: "action:new-run", label: L("New workflow run…", "新建工作流运行…"), group: actionGroup, shortcut: "mod+n" },
      {
        id: "action:evolve-workflow",
        label: L("Evolve workflow…", "优化工作流…"),
        group: actionGroup,
        keywords: ["evolve", "optimize", "improve", "candidate", "优化", "迭代", "候选"],
      },
      {
        id: "action:workspace-revisions",
        label: L("Workspace revisions…", "工作区修订历史…"),
        group: actionGroup,
        keywords: ["revisions", "history", "snapshot", "revert", "修订", "历史", "快照", "回退"],
      },
      {
        id: "action:new-workspace",
        label: L("New Workspace…", "新建工作区…"),
        group: actionGroup,
        keywords: ["workspace", "new", "create", "工作区", "新建"],
      },
      {
        id: "action:check-updates",
        label: L("Check for Updates…", "检查更新…"),
        group: actionGroup,
        keywords: ["update", "upgrade", "version", "release", "更新", "升级", "版本"],
      },
      {
        id: "action:about",
        label: L("About Marklet", "关于 Marklet"),
        group: actionGroup,
        keywords: ["about", "version", "info", "关于", "版本"],
      },
      { id: "action:toggle-sidebar", label: L("Toggle sidebar", "切换侧栏"), group: actionGroup, shortcut: "mod+b" },
      { id: "action:toggle-panels", label: L("Toggle Workspace Panel", "切换工作区面板"), group: actionGroup, shortcut: "mod+\\" },
      { id: "action:new-panel", label: L("New Workspace Panel", "新建工作区面板"), group: actionGroup },
      {
        id: "action:toggle-theme",
        label: colorScheme() === "dark" ? L("Switch to Light Mode", "切换到浅色外观") : L("Switch to Dark Mode", "切换到深色外观"),
        group: actionGroup,
        keywords: ["theme", "appearance", "light", "dark", "外观", "浅色", "深色"],
      },
      {
        id: "action:lang-zh",
        label: L("Language: 简体中文", "语言：简体中文"),
        group: actionGroup,
        keywords: ["language", "chinese", "zh", "中文"],
      },
      {
        id: "action:lang-en",
        label: L("Language: English", "语言：English"),
        group: actionGroup,
        keywords: ["language", "english", "en", "英文"],
      },
      {
        id: "action:lang-system",
        label: L("Language: Follow System", "语言：跟随系统"),
        group: actionGroup,
        keywords: ["language", "system", "系统"],
      },
      {
        id: "action:toggle-notif-mute",
        label:
          getNotificationPrefs().mode === "muted"
            ? L("Unmute System Notifications", "恢复系统通知")
            : L("Mute System Notifications", "静默系统通知（免打扰）"),
        group: actionGroup,
        keywords: ["notify", "notification", "silent", "mute", "dnd", "通知", "静默", "免打扰"],
      },
      ...(desktopAvailable
        ? (() => {
            const wsId = store.workspaces.activeWorkspaceId();
            const activePanel = store.panels.activePanelName();
            const canDetach =
              Boolean(activePanel) &&
              store.panels.dockedPanels(wsId).some((p) => p.name === activePanel);
            const detached = store.panels.detachedPanels();
            const items: CommandItem[] = [];
            if (canDetach && activePanel) {
              const entry = store.panels.panelEntry(activePanel, wsId);
              const title = entry?.title?.trim() || activePanel;
              items.push({
                id: "action:detach-panel",
                label: L(
                  `Detach Panel "${title}" to Window`,
                  `将面板「${title}」脱离为独立窗口`,
                ),
                group: actionGroup,
                keywords: ["panel", "detach", "popout", "window", "面板", "脱离", "独立窗口"],
              });
            }
            if (detached.length > 0) {
              items.push({
                id: "action:dock-all-panels",
                label: L(
                  `Dock All Detached Panels (${detached.length})`,
                  `将全部独立面板收回主窗口 (${detached.length})`,
                ),
                group: actionGroup,
                keywords: ["panel", "dock", "return", "window", "面板", "收回", "主窗口"],
              });
            }
            return items;
          })()
        : []),
    ];
    for (const preset of getQuickRunPresets().filter((p) => p.pinned)) {
      items.push({
        id: `preset:${preset.id}`,
        label: L(`Quick Run: ${preset.title}`, `快捷运行：${preset.title}`),
        group: presetGroup,
        keywords: [preset.workflow, "preset", "quick", "快捷"],
      });
    }
    for (const wf of store.workflows.items()) {
      const displayTitle = ((wf as { title?: string | null }).title ?? "").trim() || wf.name;
      items.push({
        id: `wf:${wf.name}`,
        label: L(`Edit workflow: ${displayTitle}`, `编辑工作流：${displayTitle}`),
        group: wfGroup,
        keywords: [wf.name, wf.description ?? "", wf.model ?? ""],
      });
    }
    for (const sess of store.runs.sessions().slice(0, 15)) {
      items.push({
        id: `trace:${sess.latest_trace_id}`,
        label: L(`Run: ${sess.workflow_name} (${sess.status})`, `运行：${sess.workflow_name} (${sess.status})`),
        group: recentGroup,
        keywords: [sess.session_id, sess.input_preview],
      });
    }
    return items;
  };

  const handleCommandSelect = (id: string) => {
    if (id === "nav:overview") {
      store.shell.selectSection("overview");
    } else if (id === "nav:sessions") {
      store.shell.selectSection("sessions");
      store.shell.closeRunDetail();
    } else if (id === "nav:workflows") {
      store.shell.selectSection("workflows");
      store.workflows.closeEditor();
    } else if (id === "nav:workflows-autorun") {
      store.workflows.setDirectoryFilter("autorun");
      store.shell.selectSection("workflows");
      store.workflows.closeEditor();
    } else if (id === "nav:tools") {
      store.shell.selectSection("tools");
    } else if (id === "nav:tools-services") {
      store.catalog.setToolsTab("services");
      store.shell.selectSection("tools");
    } else if (id === "nav:settings") {
      setCustomizeTabActive(false);
      store.shell.selectSection("settings");
    } else if (id === "nav:customize") {
      setCustomizeTabActive(true);
      store.shell.selectSection("settings");
    } else if (id === "action:new-run") {
      store.shell.setNewRunModalOpen(true);
    } else if (id === "action:evolve-workflow") {
      store.evolution.openEvolveDialog({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: store.workflows.selectedWorkflowName() ?? undefined,
      });
    } else if (id === "action:workspace-revisions") {
      store.evolution.openRevisionsDialog({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: store.workflows.selectedWorkflowName() ?? undefined,
      });
    } else if (id === "action:new-workspace") {
      store.shell.setNewWorkspaceModalOpen(true);
    } else if (id === "action:check-updates") {
      void store.updater.checkManual();
    } else if (id === "action:about") {
      store.shell.setAboutModalOpen(true);
    } else if (id === "action:toggle-sidebar") {
      store.shell.setSidebarOpen(!store.shell.sidebarOpen());
    } else if (id === "action:toggle-panels") {
      store.panels.toggleColumn();
    } else if (id === "action:new-panel") {
      void store.panels.createStarter();
    } else if (id === "action:toggle-theme") {
      toggleTheme();
    } else if (id === "action:lang-zh") {
      setLangPref("zh");
    } else if (id === "action:lang-en") {
      setLangPref("en");
    } else if (id === "action:lang-system") {
      setLangPref("system");
    } else if (id === "action:toggle-notif-mute") {
      setNotificationMode(getNotificationPrefs().mode === "muted" ? "enabled" : "muted");
    } else if (id === "action:detach-panel") {
      const wsId = store.workspaces.activeWorkspaceId();
      const activePanel = store.panels.activePanelName();
      if (activePanel && store.panels.dockedPanels(wsId).some((p) => p.name === activePanel)) {
        void store.panels.detach(activePanel, wsId);
      }
    } else if (id === "action:dock-all-panels") {
      void store.panels.dockAll({ focusMain: true });
    } else if (id.startsWith("preset:")) {
      const presetId = id.slice(7);
      const preset = getQuickRunPresets().find((p) => p.id === presetId);
      if (preset) {
        void store.runs
          .startRun({
            workspaceId: store.workspaces.activeWorkspaceId(),
            workflowName: preset.workflow,
            input: preset.input,
            source: "studio",
            origin: "manual",
            switchToSessions: true,
          })
          .catch((err) => {
            pushToast({
              title: L(`Failed to run "${preset.title}"`, `启动「${preset.title}」失败`),
              description: err instanceof Error ? err.message : String(err),
              tone: "danger",
            });
          });
      }
    } else if (id.startsWith("wf:")) {
      void store.shell.openWorkflowEditor(id.slice(3));
    } else if (id.startsWith("trace:")) {
      void store.shell.openRunDetail(id.slice(6));
    }
  };

  return (
    <PageBarTrailingContext.Provider
      value={() =>
        store.updater.isChipVisible() ||
        store.panels.isPanelCapableSection(store.shell.activeSection()) ? (
          <>
            <TitlebarUpdateChip />
            <If when={store.panels.isPanelCapableSection(store.shell.activeSection())}>
              <IconButton
                testID="toggle-workspace-panels-btn"
                icon="panel-right"
                size="sm"
                selected={store.panels.isRightPanelVisible()}
                shortcut={actionShortcutLabel(APP_ACTIONS.togglePanels, "mod+\\")}
                label={L("Toggle Workspace Panel", "切换工作区面板")}
                onPress={store.panels.toggleColumn}
              />
            </If>
          </>
        ) : null
      }
    >
      <View style={{ flex: 1, flexDirection: "row", backgroundColor: colors.sidebar, overflow: "hidden" }}>
      <View
        ref={(r) => {
          sidebarShellRef = r;
        }}
        testID="sidebar-shell"
        style={{
          width: store.shell.sidebarOpen() ? size.sidebar : 0,
          overflow: "hidden",
          flexShrink: 0,
        }}
      >
        <If when={store.shell.sidebarOpen()}>
          <View style={{ width: size.sidebar, flex: 1 }}>
            <Sidebar />
          </View>
        </If>
      </View>

      {/* Rounded floating page over the sidebar */}
      <View
        testID="main-page-shell"
        style={{
          flex: 1,
          minWidth: 0,
          backgroundColor: colors.background,
          borderTopLeftRadius: store.shell.sidebarOpen() ? 16 : 0,
          borderBottomLeftRadius: store.shell.sidebarOpen() ? 16 : 0,
          borderCurve: "continuous",
          overflow: "hidden",
          boxShadow: store.shell.sidebarOpen() ? pageShadow.boxShadow : "none",
          transitionProperty: reduceMotion() ? "none" : "all",
          transitionDuration: reduceMotion() ? 0 : duration.settle,
          transitionTimingFunction: reduceMotion() ? "linear" : springTiming(spring.surface),
        }}
      >
        <If
          when={store.booted()}
          else={
            <View style={{ flex: 1, alignItems: "center", justifyContent: "center", padding: 32 }}>
              <If
                when={Boolean(store.bootError())}
                else={
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                    <Spinner size={18} tint={colors.muted} />
                    <Text style={{ fontSize: 13.5, color: colors.muted }}>
                      {L("Starting Marklet…", "正在启动 Marklet…")}
                    </Text>
                  </View>
                }
              >
                <Empty
                  icon="alert"
                  title={L("Failed to start Marklet engine", "Marklet 引擎启动失败")}
                  description={store.bootError() ?? ""}
                  action={
                    <Button
                      variant="primary"
                      label={L("Retry", "重试")}
                      onPress={() => void store.boot()}
                    />
                  }
                />
              </If>
            </View>
          }
        >
          <SplitPaneGroup axis="horizontal">
            <SplitPane style={{ minWidth: 0 }}>
              <View
                ref={(r) => {
                  primaryPaneRef = r;
                }}
                testID="primary-workbench-pane"
                style={{ flex: 1, minHeight: 0 }}
              >
                <If when={store.shell.activeSection() === "overview"}>
                  <OverviewPage />
                </If>
                <If when={store.shell.activeSection() === "sessions"}>
                  <SessionsPage />
                </If>
                <If when={store.shell.activeSection() === "workflows"}>
                  <WorkflowsPage />
                </If>
                <If when={store.shell.activeSection() === "tools"}>
                  <ToolsMcpPage />
                </If>
                <If when={store.shell.activeSection() === "settings" || store.shell.activeSection() === "gallery"}>
                  <SettingsPage />
                </If>
              </View>
            </SplitPane>
            <SplitPane
              size={store.panels.columnWidth()}
              minSize={260}
              maxSize={560}
              fixed
              visible={store.panels.isRightPanelVisible()}
              onResize={({ size: nextSize }) => store.panels.setColumnWidth(nextSize)}
            >
              <View
                ref={(r) => {
                  rightPaneShellRef = r;
                }}
                style={{ flex: 1, minHeight: 0, overflow: "hidden" }}
              >
                <If when={store.panels.isRightPanelVisible()}>
                  <WorkspacePanelColumn />
                </If>
              </View>
            </SplitPane>
          </SplitPaneGroup>
        </If>
      </View>

      <NewRunDialog />
      <AboutDialog />
      <WorkflowEvolveDialog />
      <WorkflowRevisionsDialog />
      <If when={store.shell.isNewWorkspaceModalOpen()}>
        <NewWorkspaceDialog />
      </If>
      <CommandPalette
        open={store.shell.isCommandPaletteOpen()}
        items={commandItems()}
        onOpenChange={(open) => store.shell.setCommandPaletteOpen(open)}
        onSelect={handleCommandSelect}
      />
      <AppToastStack />
      </View>
    </PageBarTrailingContext.Provider>
  );
}

function App() {
  const host = createNshDesktopHostAdapter({ trayIcon });
  const store = createWorkbenchStore({ host });
  cleanup(() => store.dispose());
  void store.boot();

  let activeGlobalShortcut: string | null = null;
  let offGlobalShortcut: (() => void) | null = null;
  cleanup(() => {
    offGlobalShortcut?.();
    offGlobalShortcut = null;
  });
  effect(() => {
    const nextShortcut = getQuickRunShortcut().trim();
    if (activeGlobalShortcut === nextShortcut) return;
    offGlobalShortcut?.();
    offGlobalShortcut = null;
    activeGlobalShortcut = nextShortcut || null;
    if (activeGlobalShortcut) {
      offGlobalShortcut = store.host.setGlobalShortcut(activeGlobalShortcut, () => {
        store.shell.revealMainWindow();
        void store.shell.openQuickRunModal({ autoFillClipboard: true });
      });
    }
  });

  if (store.host.isDesktop) {
    const trayClockTick = signal(0);
    let trayExpiryTimer: ReturnType<typeof setTimeout> | null = null;
    const clearTrayExpiryTimer = () => {
      if (trayExpiryTimer !== null) {
        clearTimeout(trayExpiryTimer);
        trayExpiryTimer = null;
      }
    };
    cleanup(() => {
      clearTrayExpiryTimer();
      store.host.syncChrome({
        windowVisible: false,
        dockBadgeCount: 0,
        dockMenu: null,
      });
    });

    effect(() => {
      const langPref = getLangPref();
      const themePref = getThemePref();
      const notifMode = getNotificationPrefs().mode;
      const appMenu: MenuItem[] = [
        {
          label: "Marklet",
          submenu: [
            {
              label: L("About Marklet", "关于 Marklet"),
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.setAboutModalOpen(true);
              },
            },
            {
              label: store.updater.available()
                ? L(
                    `Update Available (v${store.updater.available()!.version})…`,
                    `发现新版本 (v${store.updater.available()!.version})…`,
                  )
                : L("Check for Updates…", "检查更新…"),
              disabled: store.updater.phase() !== "idle" && store.updater.phase() !== "ready",
              onSelect: () => {
                store.shell.revealMainWindow();
                if (store.updater.phase() === "ready") {
                  void store.updater.restartToApplyUpdate();
                } else if (store.updater.available()) {
                  store.updater.setPopoverOpen(true);
                } else {
                  void store.updater.checkManual();
                }
              },
            },
            { type: "separator" },
            {
              label: L("Settings…", "设置…"),
              shortcut: "mod+,",
              onSelect: () => {
                store.shell.revealMainWindow();
                setCustomizeTabActive(false);
                store.shell.selectSection("settings");
              },
            },
            {
              label: L("Appearance", "外观"),
              submenu: [
                { label: L("Follow System", "跟随系统"), checked: themePref === "system", onSelect: () => setThemePref("system") },
                { label: L("Light Mode", "浅色外观"), checked: themePref === "light", onSelect: () => setThemePref("light") },
                { label: L("Dark Mode", "深色外观"), checked: themePref === "dark", onSelect: () => setThemePref("dark") },
              ],
            },
            {
              label: L("Language", "语言"),
              submenu: [
                { label: L("Follow System", "跟随系统"), checked: langPref === "system", onSelect: () => setLangPref("system") },
                { label: "English", checked: langPref === "en", onSelect: () => setLangPref("en") },
                { label: "简体中文", checked: langPref === "zh", onSelect: () => setLangPref("zh") },
              ],
            },
            {
              label: L("Notifications", "系统通知"),
              submenu: [
                { label: L("Normal", "正常"), checked: notifMode === "enabled", onSelect: () => setNotificationMode("enabled") },
                { label: L("Silent", "静音"), checked: notifMode === "silent", onSelect: () => setNotificationMode("silent") },
                { label: L("Muted (Do Not Disturb)", "静默关闭（免打扰）"), checked: notifMode === "muted", onSelect: () => setNotificationMode("muted") },
              ],
            },
            { type: "separator" },
            { role: "hide" },
            { role: "hideOthers" },
            { type: "separator" },
            { role: "quit" },
          ],
        },
        {
          label: L("Workflow", "工作流"),
          submenu: [
            {
              label: L("New Run…", "新建运行…"),
              shortcut: "mod+n",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.setNewRunModalOpen(true);
              },
            },
            {
              label: L("Command Palette…", "命令面板…"),
              shortcut: "mod+k",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.setCommandPaletteOpen(true);
              },
            },
            {
              label: L("Toggle Sidebar", "切换侧栏"),
              shortcut: "mod+b",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.setSidebarOpen(!store.shell.sidebarOpen());
              },
            },
            { type: "separator" },
            {
              label: L("Overview", "概览"),
              shortcut: "mod+1",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.selectSection("overview");
              },
            },
            {
              label: L("Runs", "运行记录"),
              shortcut: "mod+2",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.selectSection("sessions");
                store.shell.closeRunDetail();
              },
            },
            {
              label: L("Workflows", "工作流"),
              shortcut: "mod+3",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.selectSection("workflows");
                store.workflows.closeEditor();
              },
            },
            {
              label: L("Tools & Connections", "工具与连接"),
              shortcut: "mod+4",
              onSelect: () => {
                store.shell.revealMainWindow();
                store.shell.selectSection("tools");
              },
            },
          ],
        },
        {
          label: L("Edit", "编辑"),
          submenu: [
            { role: "undo" },
            { role: "redo" },
            { type: "separator" },
            { role: "cut" },
            { role: "copy" },
            { role: "paste" },
            { role: "selectAll" },
          ],
        },
        {
          label: L("Window", "窗口"),
          submenu: (() => {
            const detached = store.panels.detachedPanels();
            const wsNameById = new Map(store.workspaces.items().map((w) => [w.id, w.name]));
            const items: MenuItem[] = [
              {
                label: L("Show Main Window", "显示主窗口"),
                onSelect: () => store.shell.revealMainWindow(),
              },
            ];
            if (detached.length > 0) {
              items.push({ type: "separator" });
              for (const d of detached) {
                const title = store.panels.panelEntry(d.panelName, d.workspaceId)?.title?.trim() || d.panelName;
                const wsName = wsNameById.get(d.workspaceId);
                items.push({
                  label: wsName ? `${title} (${wsName})` : title,
                  onSelect: () => store.panels.focusDetached(d.panelName, d.workspaceId),
                });
              }
              items.push({ type: "separator" });
              items.push({
                label: L("Dock All Panels to Main Window", "全部面板收回主窗口"),
                onSelect: () => void store.panels.dockAll({ focusMain: true }),
              });
            }
            return items;
          })(),
        },
      ];

      void trayClockTick();
      const nowMs = store.now();
      const workspaces = store.workspaces.items();
      const activeWsId = store.workspaces.activeWorkspaceId();
      const activeWs =
        workspaces.find((w) => w.id === activeWsId) ?? workspaces[0] ?? null;
      const daemonHealth = store.catalog.health();
      const bootError = store.bootError();
      const serviceStatuses = store.catalog.serviceStatuses();
      const pendingApprovals = store.runs.approvals();
      const pendingHumanInputs = store.runs.humanInputs();
      const problemWorkflowCount = store.catalog.sidebarProblemWorkflowCount();
      const pinnedPresets = getQuickRunPresets().filter((p) => p.pinned);
      const sessions = store.runs.sessions();
      const workflows = store.workflows.items();
      const maturedRunningTraceIds = store.runs.trayMaturedTraceIds();
      const runningCount = maturedRunningTraceIds.length;
      const liveRunRecords = runningCount > 0 ? store.runs.liveRunRecords() : undefined;
      const notificationMode = notifMode;
      const wsNameById = new Map(workspaces.map((w) => [w.id, w.name]));
      const trayDetachedPanels = store.panels.detachedPanels().map((d) => ({
        workspaceId: d.workspaceId,
        panelName: d.panelName,
        title: store.panels.panelEntry(d.panelName, d.workspaceId)?.title,
        workspaceName: wsNameById.get(d.workspaceId),
      }));

      const trayState: TrayMenuState = {
        activeWorkspaceId: activeWsId,
        workspaceName: activeWs?.name,
        workspaces,
        daemonHealth,
        bootError,
        runningCount,
        maturedRunningTraceIds,
        liveRunRecords,
        serviceStatuses,
        pendingApprovals,
        pendingHumanInputs,
        problemWorkflowCount,
        pinnedPresets,
        sessions,
        workflows,
        nowMs,
        notificationMode,
        detachedPanels: trayDetachedPanels,
        availableUpdateVersion: store.updater.available()?.version ?? null,
      };
      const trayCallbacks: TrayMenuCallbacks = {
        onShowWindow: store.shell.revealMainWindow,
        onOpenOverview: () => {
          store.shell.revealMainWindow();
          store.shell.selectSection("overview");
        },
        onOpenOverviewProblems: () => {
          store.shell.revealMainWindow();
          store.shell.openOverviewProblems();
        },
        onOpenRunsList: () => {
          store.shell.revealMainWindow();
          store.shell.selectSection("sessions");
          store.shell.closeRunDetail();
        },
        onOpenRunDetail: (traceId) => {
          store.shell.revealMainWindow();
          void store.shell.openRunDetail(traceId);
        },
        onOpenEngineSettings: () => {
          store.shell.revealMainWindow();
          setCustomizeTabActive(false);
          store.shell.setSettingsTab("engine");
          store.shell.selectSection("settings");
        },
        onOpenBackgroundServices: () => {
          store.shell.revealMainWindow();
          store.catalog.setToolsTab("services");
          store.shell.selectSection("tools");
        },
        onNewRun: () => {
          store.shell.revealMainWindow();
          store.shell.setNewRunModalOpen(true);
        },
        onLaunchPreset: (preset) => {
          store.shell.revealMainWindow();
          void store.runs
            .startRun({
              workspaceId: store.workspaces.activeWorkspaceId(),
              workflowName: preset.workflow,
              input: preset.input,
              source: "studio",
              origin: "manual",
              switchToSessions: true,
            })
            .catch((err) => {
              pushToast({
                title: L(`Failed to run "${preset.title}"`, `启动「${preset.title}」失败`),
                description: err instanceof Error ? err.message : String(err),
                tone: "danger",
              });
            });
        },
        onSetNotificationMode: (mode) => setNotificationMode(mode),
        onFocusDetachedPanel: (workspaceId, panelName) =>
          store.panels.focusDetached(panelName, workspaceId),
        onDockAllDetachedPanels: () => void store.panels.dockAll({ focusMain: true }),
        onOpenUpdate: () => {
          store.shell.revealMainWindow();
          if (store.updater.phase() === "ready") {
            void store.updater.restartToApplyUpdate();
          } else {
            store.updater.setPopoverOpen(true);
          }
        },
        onQuit: () => void store.shell.shutdownAndQuit(),
      };

      const tray = buildTrayDescriptor(trayState, trayCallbacks);
      const dockMenu = buildDockMenuItems(trayState, trayCallbacks);
      store.host.syncChrome({
        windowVisible: store.shell.isWindowVisible(),
        dockBadgeCount: store.needsMe.waitsCount(),
        tray,
        dockMenu,
        applicationMenu: appMenu,
      });

      clearTrayExpiryTimer();
      if (tray.nextExpiryAtMs !== null) {
        const delayMs = Math.max(50, Math.min(tray.nextExpiryAtMs - nowMs + 50, 2_147_483_647));
        trayExpiryTimer = setTimeout(() => {
          trayExpiryTimer = null;
          trayClockTick.update((n) => n + 1);
        }, delayMs);
      }
    });
  }

  return (
    <WorkbenchContext.Provider value={store}>
      <Window
        id="main"
        title="Marklet"
        titleBar={{ style: "hidden", height: size.bar }}
        open={store.shell.isWindowVisible()}
        closeOnPress={false}
        restoreBounds
        onClosePress={() => store.shell.hideMainWindowToTray()}
        onOpenChange={(ev) => {
          if (!ev.open) store.shell.hideMainWindowToTray();
        }}
      >
        <If when={store.shell.isWindowVisible()}>
          <WorkbenchShell />
        </If>
      </Window>
      <If when={desktopAvailable && store.booted()}>
        <Each of={store.panels.detachedPanels()} key={(d) => store.panels.panelKey(d.workspaceId, d.panelName)}>
          {(d) => (
            <DetachedPanelWindow
              store={store}
              workspaceId={d().workspaceId}
              panelName={d().panelName}
              alwaysOnTop={d().alwaysOnTop}
            />
          )}
        </Each>
      </If>
    </WorkbenchContext.Provider>
  );
}

mount(App);
