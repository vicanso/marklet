import { cleanup, colorScheme, effect, keymap, LayoutAnimation, mount, reduceMotion, signal, Text, untracked, UrlScheme, View, type ViewRef } from "nsh";
import {
  Application,
  GlobalShortcut,
  isAvailable as desktopAvailable,
  Menu,
  type MenuItem,
  Tray,
  Window,
} from "nsh/desktop";
import { MarkletNative } from "marklet-native";
import trayIcon from "./assets/tray.svg";
import { NewRunDialog } from "./src/components/NewRunDialog";
import { NewWorkspaceDialog } from "./src/components/NewWorkspaceDialog";
import { WorkflowEvolveDialog } from "./src/components/WorkflowEvolveDialog";
import { WorkflowRevisionsDialog } from "./src/components/WorkflowRevisionsDialog";
import { DetachedPanelWindow } from "./src/components/panels/DetachedPanelWindow";
import { WorkspacePanelColumn } from "./src/components/panels/WorkspacePanelColumn";
import { Sidebar } from "./src/components/Sidebar";
import { getLangPref, getThemePref, L, setLangPref, setThemePref, toggleTheme } from "./src/lib/i18n";
import {
  flushPreferencesSave,
  getNotificationPrefs,
  getQuickRunPresets,
  getQuickRunShortcut,
  setCustomizeTabActive,
  setNotificationMode,
} from "./src/lib/preferences";
import { parseQuickTriggerUrl } from "./src/lib/quickTriggerUrl";
import { buildDockMenuItems, buildTrayDescriptor, type TrayMenuCallbacks, type TrayMenuState } from "./src/lib/trayMenu";
import { OverviewPage } from "./src/pages/OverviewPage";
import { SessionsPage } from "./src/pages/SessionsPage";
import { SettingsPage } from "./src/pages/SettingsPage";
import { ToolsMcpPage } from "./src/pages/ToolsMcpPage";
import { WorkflowsPage } from "./src/pages/WorkflowsPage";
import {
  activeSection,
  bootstrapApp,
  cancelPendingMemoryReclaim,
  closeRunDetail,
  closeWorkflowEditor,
  createStarterPanel,
  detachPanel,
  dockAllDetachedPanels,
  focusDetachedPanel,
  getActivePanelName,
  getActiveWorkspaceId,
  getBootError,
  getDaemonHealth,
  getDetachedPanels,
  getDockedPanels,
  getLiveRunRecords,
  getPanelColumnWidth,
  getPanelEntry,
  getPanelSnapshot,
  getPanelSnapshots,
  getPendingApprovals,
  getPendingHumanInputs,
  getSelectedTraceId,
  getSelectedWorkflowName,
  getServiceStatuses,
  getSessions,
  getSidebarProblemWorkflowCount,
  getTrayMaturedTraceIds,
  getWorkflowLiveTraceId,
  getWorkflows,
  getWorkspaces,
  hideMainWindowToTray,
  isBooted,
  isCommandPaletteOpen,
  isNewWorkspaceModalOpen,
  isPanelCapableSection,
  isRightPanelVisible,
  isSidebarOpen,
  isWindowVisible,
  markOverviewVisitedIfActive,
  mountPanel,
  openEvolveDialog,
  openOverviewProblems,
  openQuickRunModal,
  openRevisionsDialog,
  openRunDetail,
  openWorkflowEditor,
  panelKey,
  revealMainWindow,
  selectSection,
  setCommandPaletteOpen,
  setNewRunModalOpen,
  setNewWorkspaceModalOpen,
  setPanelColumnWidth,
  setSettingsTab,
  setSidebarOpen,
  setToolsTab,
  setWorkflowDirectoryFilter,
  startWorkflowRun,
  syncPanelWorkbenchContext,
  togglePanelColumn,
} from "./src/store/appStore";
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

  const surfaceLayoutSpring = {
    type: LayoutAnimation.Types.spring,
    ...spring.surface,
  } as const;
  let sidebarShellRef: ViewRef | null = null;
  let primaryPaneRef: ViewRef | null = null;
  let rightPaneShellRef: ViewRef | null = null;

  let wasBootedForSidebar = untracked(isBooted);
  let prevSidebarOpen = untracked(isSidebarOpen);
  effect(() => {
    const booted = isBooted();
    const nextOpen = isSidebarOpen();
    if (nextOpen !== prevSidebarOpen) {
      prevSidebarOpen = nextOpen;
      if (booted && wasBootedForSidebar && !reduceMotion()) {
        sidebarShellRef?.animateLayout(surfaceLayoutSpring);
        primaryPaneRef?.animateLayout(surfaceLayoutSpring);
      }
    }
    wasBootedForSidebar = booted;
  });

  let wasBootedForPanels = untracked(isBooted);
  let prevRightPanelVisible = untracked(isRightPanelVisible);
  effect(() => {
    const booted = isBooted();
    const nextVisible = isRightPanelVisible();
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
    if (!isBooted()) return;
    const wsId = getActiveWorkspaceId();
    const _sec = activeSection();
    const _wf = getSelectedWorkflowName();
    const _run = getSelectedTraceId() ?? getWorkflowLiveTraceId();
    const visible = isRightPanelVisible();
    const activePanel = getActivePanelName();
    const snaps = untracked(getPanelSnapshots);
    const detached = untracked(getDetachedPanels);
    if (visible || Object.keys(snaps).length > 0 || detached.length > 0) {
      void syncPanelWorkbenchContext(wsId);
    }
    if (
      visible &&
      activePanel &&
      !detached.some((d) => d.workspaceId === wsId && d.panelName === activePanel) &&
      !untracked(() => getPanelSnapshot(activePanel, wsId))
    ) {
      void mountPanel(activePanel, wsId);
    }
  });

  keymap.onAction(APP_ACTIONS.toggleSidebar, () => setSidebarOpen(!isSidebarOpen()));
  keymap.onAction(APP_ACTIONS.togglePanels, () => togglePanelColumn());
  keymap.onAction(APP_ACTIONS.commandPalette, () => setCommandPaletteOpen(!isCommandPaletteOpen()));
  keymap.onAction(APP_ACTIONS.navOverview, () => selectSection("overview"));
  keymap.onAction(APP_ACTIONS.navRuns, () => {
    selectSection("sessions");
    closeRunDetail();
  });
  keymap.onAction(APP_ACTIONS.navWorkflows, () => {
    selectSection("workflows");
    closeWorkflowEditor();
  });
  keymap.onAction(APP_ACTIONS.navTools, () => selectSection("tools"));
  keymap.onAction(APP_ACTIONS.navSettings, () => {
    setCustomizeTabActive(false);
    selectSection("settings");
  });
  keymap.onAction(APP_ACTIONS.newRun, () => setNewRunModalOpen(true));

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
            const wsId = getActiveWorkspaceId();
            const activePanel = getActivePanelName();
            const canDetach =
              Boolean(activePanel) &&
              getDockedPanels(wsId).some((p) => p.name === activePanel);
            const detached = getDetachedPanels();
            const items: CommandItem[] = [];
            if (canDetach && activePanel) {
              const entry = getPanelEntry(activePanel, wsId);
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
    for (const wf of getWorkflows()) {
      const displayTitle = ((wf as { title?: string | null }).title ?? "").trim() || wf.name;
      items.push({
        id: `wf:${wf.name}`,
        label: L(`Edit workflow: ${displayTitle}`, `编辑工作流：${displayTitle}`),
        group: wfGroup,
        keywords: [wf.name, wf.description ?? "", wf.model ?? ""],
      });
    }
    for (const sess of getSessions().slice(0, 15)) {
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
      selectSection("overview");
    } else if (id === "nav:sessions") {
      selectSection("sessions");
      closeRunDetail();
    } else if (id === "nav:workflows") {
      selectSection("workflows");
      closeWorkflowEditor();
    } else if (id === "nav:workflows-autorun") {
      setWorkflowDirectoryFilter("autorun");
      selectSection("workflows");
      closeWorkflowEditor();
    } else if (id === "nav:tools") {
      selectSection("tools");
    } else if (id === "nav:tools-services") {
      setToolsTab("services");
      selectSection("tools");
    } else if (id === "nav:settings") {
      setCustomizeTabActive(false);
      selectSection("settings");
    } else if (id === "nav:customize") {
      setCustomizeTabActive(true);
      selectSection("settings");
    } else if (id === "action:new-run") {
      setNewRunModalOpen(true);
    } else if (id === "action:evolve-workflow") {
      openEvolveDialog({
        workspaceId: getActiveWorkspaceId(),
        workflowName: getSelectedWorkflowName() ?? undefined,
      });
    } else if (id === "action:workspace-revisions") {
      openRevisionsDialog({
        workspaceId: getActiveWorkspaceId(),
        workflowName: getSelectedWorkflowName() ?? undefined,
      });
    } else if (id === "action:new-workspace") {
      setNewWorkspaceModalOpen(true);
    } else if (id === "action:toggle-sidebar") {
      setSidebarOpen(!isSidebarOpen());
    } else if (id === "action:toggle-panels") {
      togglePanelColumn();
    } else if (id === "action:new-panel") {
      void createStarterPanel();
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
      const wsId = getActiveWorkspaceId();
      const activePanel = getActivePanelName();
      if (activePanel && getDockedPanels(wsId).some((p) => p.name === activePanel)) {
        void detachPanel(activePanel, wsId);
      }
    } else if (id === "action:dock-all-panels") {
      void dockAllDetachedPanels({ focusMain: true });
    } else if (id.startsWith("preset:")) {
      const presetId = id.slice(7);
      const preset = getQuickRunPresets().find((p) => p.id === presetId);
      if (preset) {
        void startWorkflowRun({
          workspaceId: getActiveWorkspaceId(),
          workflowName: preset.workflow,
          input: preset.input,
          source: "studio",
          origin: "manual",
          switchToSessions: true,
        }).catch((err) => {
          pushToast({
            title: L(`Failed to run "${preset.title}"`, `启动「${preset.title}」失败`),
            description: err instanceof Error ? err.message : String(err),
            tone: "danger",
          });
        });
      }
    } else if (id.startsWith("wf:")) {
      void openWorkflowEditor(id.slice(3));
    } else if (id.startsWith("trace:")) {
      void openRunDetail(id.slice(6));
    }
  };

  return (
    <PageBarTrailingContext.Provider
      value={() =>
        isPanelCapableSection(activeSection()) ? (
          <IconButton
            testID="toggle-workspace-panels-btn"
            icon="panel-right"
            size="sm"
            selected={isRightPanelVisible()}
            shortcut={actionShortcutLabel(APP_ACTIONS.togglePanels, "mod+\\")}
            label={L("Toggle Workspace Panel", "切换工作区面板")}
            onPress={togglePanelColumn}
          />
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
          width: isSidebarOpen() ? size.sidebar : 0,
          overflow: "hidden",
          flexShrink: 0,
        }}
      >
        <If when={isSidebarOpen()}>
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
          borderTopLeftRadius: isSidebarOpen() ? 16 : 0,
          borderBottomLeftRadius: isSidebarOpen() ? 16 : 0,
          borderCurve: "continuous",
          overflow: "hidden",
          boxShadow: isSidebarOpen() ? pageShadow.boxShadow : "none",
          transitionProperty: reduceMotion() ? "none" : "all",
          transitionDuration: reduceMotion() ? 0 : duration.settle,
          transitionTimingFunction: reduceMotion() ? "linear" : springTiming(spring.surface),
        }}
      >
        <If
          when={isBooted()}
          else={
            <View style={{ flex: 1, alignItems: "center", justifyContent: "center", padding: 32 }}>
              <If
                when={Boolean(getBootError())}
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
                  description={getBootError() ?? ""}
                  action={
                    <Button
                      variant="primary"
                      label={L("Retry", "重试")}
                      onPress={() => void bootstrapApp({ force: true })}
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
                <If when={activeSection() === "overview"}>
                  <OverviewPage />
                </If>
                <If when={activeSection() === "sessions"}>
                  <SessionsPage />
                </If>
                <If when={activeSection() === "workflows"}>
                  <WorkflowsPage />
                </If>
                <If when={activeSection() === "tools"}>
                  <ToolsMcpPage />
                </If>
                <If when={activeSection() === "settings" || activeSection() === "gallery"}>
                  <SettingsPage />
                </If>
              </View>
            </SplitPane>
            <SplitPane
              size={getPanelColumnWidth()}
              minSize={260}
              maxSize={560}
              fixed
              visible={isRightPanelVisible()}
              onResize={({ size: nextSize }) => setPanelColumnWidth(nextSize)}
            >
              <View
                ref={(r) => {
                  rightPaneShellRef = r;
                }}
                style={{ flex: 1, minHeight: 0, overflow: "hidden" }}
              >
                <If when={isRightPanelVisible()}>
                  <WorkspacePanelColumn />
                </If>
              </View>
            </SplitPane>
          </SplitPaneGroup>
        </If>
      </View>

      <NewRunDialog />
      <WorkflowEvolveDialog />
      <WorkflowRevisionsDialog />
      <If when={isNewWorkspaceModalOpen()}>
        <NewWorkspaceDialog />
      </If>
      <CommandPalette
        open={isCommandPaletteOpen()}
        items={commandItems()}
        onOpenChange={(open) => setCommandPaletteOpen(open)}
        onSelect={handleCommandSelect}
      />
      <AppToastStack />
      </View>
    </PageBarTrailingContext.Provider>
  );
}

function App() {
  void bootstrapApp();

  const offUrlScheme = UrlScheme.on("open", ({ url }) => {
    const parsed = parseQuickTriggerUrl(url);
    if (!parsed) return;
    revealMainWindow();
    void openQuickRunModal({
      workflow: parsed.workflow,
      workspace: parsed.workspace,
      input: parsed.input,
      autoFillClipboard: parsed.clipboard,
    });
  });
  cleanup(offUrlScheme);

  if (desktopAvailable) {
    let registeredGlobalShortcut: string | null = null;
    cleanup(() => {
      if (registeredGlobalShortcut) {
        GlobalShortcut.unregister(registeredGlobalShortcut);
        registeredGlobalShortcut = null;
      }
    });
    effect(() => {
      const nextShortcut = getQuickRunShortcut().trim();
      if (registeredGlobalShortcut && registeredGlobalShortcut !== nextShortcut) {
        GlobalShortcut.unregister(registeredGlobalShortcut);
        registeredGlobalShortcut = null;
      }
      if (!nextShortcut || nextShortcut === registeredGlobalShortcut) return;
      registeredGlobalShortcut = nextShortcut;
      void GlobalShortcut.register(nextShortcut, () => {
        revealMainWindow();
        void openQuickRunModal({ autoFillClipboard: true });
      })
        .then((ok) => {
          if (!ok && registeredGlobalShortcut === nextShortcut) {
            registeredGlobalShortcut = null;
            pushToast({
              title: L(
                `Global shortcut "${nextShortcut}" could not be registered`,
                `全局快捷键「${nextShortcut}」注册失败，可能已被其他应用占用`,
              ),
              tone: "warning",
              timeoutMs: 3500,
            });
          }
        })
        .catch(() => {});
    });
    let quitting = false;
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
      try {
        Menu.setDockMenu(null);
      } catch {
        // Ignore on hosts without a Dock menu
      }
    });

    const shutdownAndQuit = async () => {
      if (quitting) return;
      quitting = true;
      clearTrayExpiryTimer();
      cancelPendingMemoryReclaim();
      markOverviewVisitedIfActive();
      try {
        await flushPreferencesSave();
      } catch {
        // best-effort flush before shutdown
      }
      try {
        await MarkletNative.shutdown();
      } catch {
        // best-effort shutdown before exiting
      }
      Application.quit();
    };

    Application.setQuitMode("explicit");
    Application.on("reopen", revealMainWindow);
    Application.on("quitRequest", () => {
      void shutdownAndQuit();
    });
    Application.on("quit", () => {
      cancelPendingMemoryReclaim();
      void MarkletNative.shutdown().catch(() => {});
    });

    effect(() => {
      const langPref = getLangPref();
      const themePref = getThemePref();
      const notifMode = getNotificationPrefs().mode;

      Menu.setApplicationMenu([
        {
          label: "Marklet",
          submenu: [
            { role: "about" },
            { type: "separator" },
            {
              label: L("Settings…", "设置…"),
              shortcut: "mod+,",
              onSelect: () => {
                revealMainWindow();
                setCustomizeTabActive(false);
                selectSection("settings");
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
                revealMainWindow();
                setNewRunModalOpen(true);
              },
            },
            {
              label: L("Command Palette…", "命令面板…"),
              shortcut: "mod+k",
              onSelect: () => {
                revealMainWindow();
                setCommandPaletteOpen(true);
              },
            },
            {
              label: L("Toggle Sidebar", "切换侧栏"),
              shortcut: "mod+b",
              onSelect: () => {
                revealMainWindow();
                setSidebarOpen(!isSidebarOpen());
              },
            },
            { type: "separator" },
            {
              label: L("Overview", "概览"),
              shortcut: "mod+1",
              onSelect: () => {
                revealMainWindow();
                selectSection("overview");
              },
            },
            {
              label: L("Runs", "运行记录"),
              shortcut: "mod+2",
              onSelect: () => {
                revealMainWindow();
                selectSection("sessions");
                closeRunDetail();
              },
            },
            {
              label: L("Workflows", "工作流"),
              shortcut: "mod+3",
              onSelect: () => {
                revealMainWindow();
                selectSection("workflows");
                closeWorkflowEditor();
              },
            },
            {
              label: L("Tools & Connections", "工具与连接"),
              shortcut: "mod+4",
              onSelect: () => {
                revealMainWindow();
                selectSection("tools");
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
            const detached = getDetachedPanels();
            const wsNameById = new Map(getWorkspaces().map((w) => [w.id, w.name]));
            const items: MenuItem[] = [
              {
                label: L("Show Main Window", "显示主窗口"),
                onSelect: () => revealMainWindow(),
              },
            ];
            if (detached.length > 0) {
              items.push({ type: "separator" });
              for (const d of detached) {
                const title = getPanelEntry(d.panelName, d.workspaceId)?.title?.trim() || d.panelName;
                const wsName = wsNameById.get(d.workspaceId);
                items.push({
                  label: wsName ? `${title} (${wsName})` : title,
                  onSelect: () => focusDetachedPanel(d.panelName, d.workspaceId),
                });
              }
              items.push({ type: "separator" });
              items.push({
                label: L("Dock All Panels to Main Window", "全部面板收回主窗口"),
                onSelect: () => void dockAllDetachedPanels({ focusMain: true }),
              });
            }
            return items;
          })(),
        },
      ]);
    });

    effect(() => {
      void getLangPref();
      void trayClockTick();
      const nowMs = Date.now();
      const workspaces = getWorkspaces();
      const activeWsId = getActiveWorkspaceId();
      const activeWs =
        workspaces.find((w) => w.id === activeWsId) ?? workspaces[0] ?? null;
      const daemonHealth = getDaemonHealth();
      const bootError = getBootError();
      const serviceStatuses = getServiceStatuses();
      const pendingApprovals = getPendingApprovals();
      const pendingHumanInputs = getPendingHumanInputs();
      const problemWorkflowCount = getSidebarProblemWorkflowCount();
      const pinnedPresets = getQuickRunPresets().filter((p) => p.pinned);
      const sessions = getSessions();
      const workflows = getWorkflows();
      const maturedRunningTraceIds = getTrayMaturedTraceIds();
      const runningCount = maturedRunningTraceIds.length;
      const liveRunRecords = runningCount > 0 ? getLiveRunRecords() : undefined;
      const notificationMode = getNotificationPrefs().mode;
      const wsNameById = new Map(workspaces.map((w) => [w.id, w.name]));
      const trayDetachedPanels = getDetachedPanels().map((d) => ({
        workspaceId: d.workspaceId,
        panelName: d.panelName,
        title: getPanelEntry(d.panelName, d.workspaceId)?.title,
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
      };
      const trayCallbacks: TrayMenuCallbacks = {
        onShowWindow: revealMainWindow,
        onOpenOverview: () => {
          revealMainWindow();
          selectSection("overview");
        },
        onOpenOverviewProblems: () => {
          revealMainWindow();
          openOverviewProblems();
        },
        onOpenRunsList: () => {
          revealMainWindow();
          selectSection("sessions");
          closeRunDetail();
        },
        onOpenRunDetail: (traceId) => {
          revealMainWindow();
          void openRunDetail(traceId);
        },
        onOpenEngineSettings: () => {
          revealMainWindow();
          setCustomizeTabActive(false);
          setSettingsTab("engine");
          selectSection("settings");
        },
        onOpenBackgroundServices: () => {
          revealMainWindow();
          setToolsTab("services");
          selectSection("tools");
        },
        onNewRun: () => {
          revealMainWindow();
          setNewRunModalOpen(true);
        },
        onLaunchPreset: (preset) => {
          revealMainWindow();
          void startWorkflowRun({
            workspaceId: getActiveWorkspaceId(),
            workflowName: preset.workflow,
            input: preset.input,
            source: "studio",
            origin: "manual",
            switchToSessions: true,
          }).catch((err) => {
            pushToast({
              title: L(`Failed to run "${preset.title}"`, `启动「${preset.title}」失败`),
              description: err instanceof Error ? err.message : String(err),
              tone: "danger",
            });
          });
        },
        onSetNotificationMode: (mode) => setNotificationMode(mode),
        onFocusDetachedPanel: (workspaceId, panelName) =>
          focusDetachedPanel(panelName, workspaceId),
        onDockAllDetachedPanels: () => void dockAllDetachedPanels({ focusMain: true }),
        onQuit: () => void shutdownAndQuit(),
      };

      const tray = buildTrayDescriptor(trayState, trayCallbacks);

      Tray.set({
        icon: trayIcon,
        tooltip: tray.tooltip,
        title: tray.title,
        menu: tray.menu,
      });

      try {
        Menu.setDockMenu(buildDockMenuItems(trayState, trayCallbacks));
      } catch {
        // Ignore on platforms/hosts without Dock menus
      }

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
    <>
      <Window
        id="main"
        title="Marklet"
        titleBar={{ style: "hidden", height: size.bar }}
        open={isWindowVisible()}
        closeOnPress={false}
        restoreBounds
        onClosePress={() => hideMainWindowToTray()}
        onOpenChange={(ev) => {
          if (!ev.open) hideMainWindowToTray();
        }}
      >
        <If when={isWindowVisible()}>
          <WorkbenchShell />
        </If>
      </Window>
      <If when={desktopAvailable && isBooted()}>
        <Each of={getDetachedPanels()} key={(d) => panelKey(d.workspaceId, d.panelName)}>
          {(d) => (
            <DetachedPanelWindow
              workspaceId={d().workspaceId}
              panelName={d().panelName}
              alwaysOnTop={d().alwaysOnTop}
            />
          )}
        </Each>
      </If>
    </>
  );
}

mount(App);
