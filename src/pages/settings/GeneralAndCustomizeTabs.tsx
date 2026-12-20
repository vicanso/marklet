import { computed, linkedSignal, signal, Text, View } from "nsh";
import { getLangPref, getThemePref, L, type LangPref, setLangPref, setThemePref, type ThemePref } from "../../lib/i18n";
import {
  type DefaultEditorMode,
  type DefaultHomeTab,
  type EditorFontSize,
  getCustomTemplates,
  getDefaultEditorMode,
  getDefaultHomeTab,
  getEditorFontSize,
  getHighContrast,
  getNotificationPrefs,
  getOnboardingDismissed,
  getQuickRunPresets,
  getQuickRunShortcut,
  getRecentRunsLimit,
  getReduceTransparency,
  getShowDevGallery,
  getShowTestRunnerByDefault,
  getSidebarSections,
  getUiDensity,
  type NotificationModePref,
  type QuickRunPreset,
  removeCustomTemplate,
  removeQuickRunPreset,
  resetPreferences,
  setDefaultEditorMode,
  setDefaultHomeTab,
  setEditorFontSize,
  setHighContrast,
  setNotificationMode,
  setOnboardingDismissed,
  setQuickRunShortcut,
  setRecentRunsLimit,
  setReduceTransparency,
  setShowDevGallery,
  setShowTestRunnerByDefault,
  setSidebarSections,
  setUiDensity,
  type UiDensity,
  updateNotificationPrefs,
} from "../../lib/preferences";
import {
  Badge,
  Button,
  colors,
  IconButton,
  Input,
  mono,
  pushToast,
  Segmented,
  SettingsChoices,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../../ui";

const SHORTCUT_PRESETS = ["mod+shift+m", "alt+space", "ctrl+shift+m"] as const;

export function isValidShortcutChord(raw: string): boolean {
  const trimmed = raw.trim().toLowerCase();
  if (!trimmed) return true;
  const parts = trimmed.split("+").map((p) => p.trim()).filter(Boolean);
  if (parts.length < 2) return false;
  const key = parts[parts.length - 1];
  const mods = parts.slice(0, -1);
  const validMods = new Set(["mod", "cmd", "command", "ctrl", "control", "alt", "option", "shift", "super", "meta"]);
  return mods.every((m) => validMods.has(m)) && /^[a-z0-9\\/\[\];',.`=-]|space|enter|tab|escape$/i.test(key);
}

export function GeneralSettingsTab() {
  const notif = () => getNotificationPrefs();
  const savedShortcut = computed(() => getQuickRunShortcut());
  const shortcutDraft = linkedSignal(() => savedShortcut());
  const shortcutError = linkedSignal<string | null>(() => {
    void savedShortcut();
    return null;
  });

  const applyShortcut = (raw: string) => {
    const trimmed = raw.trim().toLowerCase();
    if (!isValidShortcutChord(trimmed)) {
      shortcutError.set(
        L(
          "Use modifier + key format, e.g. mod+shift+m or alt+space.",
          "请使用「修饰键+按键」格式，例如 mod+shift+m 或 alt+space。",
        ),
      );
      return;
    }
    shortcutError.set(null);
    setQuickRunShortcut(trimmed);
    shortcutDraft.set(trimmed);
  };

  return (
    <View style={{ gap: 28 }}>
      <SettingsGroup
        title={L("Appearance", "外观")}
        hint={L(
          "Choose how Marklet looks or follow the system appearance.",
          "选择 Marklet 的界面配色主题，或自动跟随系统外观切换。",
        )}
      >
        <SettingsChoices
          label={L("Appearance", "外观")}
          selected={getThemePref()}
          onPick={(id) => setThemePref(id as ThemePref)}
          choices={[
            {
              id: "system",
              label: L("Follow System", "跟随系统"),
              detail: L(
                "Automatically switch between light and dark based on system settings.",
                "根据操作系统设置自动在浅色与深色模式间切换。",
              ),
              testID: "theme-system",
            },
            {
              id: "light",
              label: L("Light Mode", "浅色外观"),
              detail: L("Bright canvas suited for daylight work.", "明亮清爽的浅色工作区外观。"),
              testID: "theme-light",
            },
            {
              id: "dark",
              label: L("Dark Mode", "深色外观"),
              detail: L("Low-glare dark canvas for focused sessions.", "柔和护眼的深色工作区外观。"),
              testID: "theme-dark",
            },
          ]}
        />
      </SettingsGroup>

      <SettingsGroup
        title={L("Accessibility", "无障碍视觉")}
        hint={L(
          "Replace translucent glass with solid surfaces and sharpen borders for clearer visual separation.",
          "将半透明玻璃材质切换为实色背景，并强化边框与焦点环对比度以提升可读性。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Reduce transparency", "降低透明度")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Render sidebars, headers, menus, and dialogs with opaque backgrounds instead of blurred glass.",
                    "侧栏、顶栏、菜单与弹窗改用实色背景，关闭模糊半透明效果。",
                  )}
                </Text>
              </View>
              <Switch
                testID="pref-reduce-transparency-switch"
                label={L("Reduce transparency", "降低透明度")}
                checked={getReduceTransparency()}
                onChange={(checked) => setReduceTransparency(checked)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Increase contrast", "增强对比度")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Use solid surfaces with stronger control borders, card hairlines, and keyboard focus rings.",
                    "启用实色背景，并加深控件边框、卡片分割线与键盘焦点环对比度。",
                  )}
                </Text>
              </View>
              <Switch
                testID="pref-high-contrast-switch"
                label={L("Increase contrast", "增强对比度")}
                checked={getHighContrast()}
                onChange={(checked) => setHighContrast(checked)}
              />
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Language", "语言")}
        hint={L(
          "Switch interface language live across sidebars, editors, menus, and dialogs.",
          "实时切换侧栏、工作流编辑器、菜单与弹窗的界面语言。",
        )}
      >
        <SettingsChoices
          label={L("Language", "语言")}
          selected={getLangPref()}
          onPick={(id) => setLangPref(id as LangPref)}
          choices={[
            {
              id: "system",
              label: L("Follow System", "跟随系统"),
              detail: L(
                "Use your operating system's preferred display language.",
                "遵循操作系统的首选显示语言。",
              ),
              testID: "lang-system",
            },
            {
              id: "en",
              label: "English",
              detail: L("English interface", "英文界面"),
              testID: "lang-en",
            },
            {
              id: "zh",
              label: "简体中文",
              detail: L("Simplified Chinese interface", "简体中文界面"),
              testID: "lang-zh",
            },
          ]}
        />
      </SettingsGroup>

      <SettingsGroup
        title={L("System Notifications", "系统通知")}
        hint={L(
          "Receive OS alerts when workflows fail or pause for approval and input.",
          "在工作流运行失败或等待授权审批、人工输入时发送系统通知。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Notification Mode", "通知模式")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Show banner with sound, silent banner only, or mute all OS notifications.",
                    "选择正常提示音横幅、无声静音横幅，或静默关闭所有系统通知。",
                  )}
                </Text>
              </View>
              <Segmented
                size="small"
                value={notif().mode}
                options={[
                  { value: "enabled", label: L("Normal", "正常"), testID: "pref-notif-mode-enabled" },
                  { value: "silent", label: L("Silent", "静音"), testID: "pref-notif-mode-silent" },
                  { value: "muted", label: L("Muted", "静默关闭"), testID: "pref-notif-mode-muted" },
                ]}
                onChange={(v) => setNotificationMode(v as NotificationModePref)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Failed runs", "任务失败通知")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Alert when a top-level workflow run fails (excludes debug, eval, and sub-runs).",
                    "工作流任务运行失败时通知（自动排除调试、评测及子工作流）。",
                  )}
                </Text>
              </View>
              <Switch
                testID="pref-notif-failure-switch"
                checked={notif().onFailure}
                disabled={notif().mode === "muted"}
                onChange={(checked) => updateNotificationPrefs({ onFailure: checked })}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Approvals & human input", "授权审批与人工输入")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Alert when a workflow pauses waiting for tool approval or user input.",
                    "任务暂停等待工具授权审批或人工输入时通知。",
                  )}
                </Text>
              </View>
              <Switch
                testID="pref-notif-approval-switch"
                checked={notif().onApproval}
                disabled={notif().mode === "muted"}
                onChange={(checked) => updateNotificationPrefs({ onApproval: checked })}
              />
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Quick Trigger", "快速触发")}
        hint={L(
          "Summon Marklet from anywhere with a global shortcut (auto-fills clipboard) or launch via marklet://run/<workflow> links.",
          "设置全局快捷键随时唤起运行弹窗（自动填入剪贴板内容），也支持通过 marklet://run/<workflow> 深链接从 Raycast/快捷指令唤起。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ gap: 10 }}>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
                  <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                    {L("Global Quick-Run Shortcut", "全局快速运行快捷键")}
                  </Text>
                  <Text style={{ fontSize: 12.5, color: colors.muted }}>
                    {L(
                      "`mod` maps to ⌘ on macOS and Ctrl on Windows/Linux.",
                      "`mod` 在 macOS 上对应 ⌘，在 Windows/Linux 上对应 Ctrl。",
                    )}
                  </Text>
                </View>
                <Segmented
                  size="small"
                  value={
                    getQuickRunShortcut() === ""
                      ? "off"
                      : (SHORTCUT_PRESETS as readonly string[]).includes(getQuickRunShortcut())
                        ? getQuickRunShortcut()
                        : "custom"
                  }
                  options={[
                    { value: "off", label: L("Disabled", "关闭"), testID: "quick-run-shortcut-off" },
                    { value: "mod+shift+m", label: "⌘⇧M", testID: "quick-run-shortcut-mod-shift-m" },
                    { value: "alt+space", label: "⌥Space", testID: "quick-run-shortcut-alt-space" },
                    { value: "ctrl+shift+m", label: "⌃⇧M", testID: "quick-run-shortcut-ctrl-shift-m" },
                    ...(!getQuickRunShortcut() ||
                    (SHORTCUT_PRESETS as readonly string[]).includes(getQuickRunShortcut())
                      ? []
                      : [{ value: "custom", label: L("Custom", "自定义") }]),
                  ]}
                  onChange={(v) => {
                    if (v === "off") applyShortcut("");
                    else if (v !== "custom") applyShortcut(v);
                  }}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Input
                  testID="quick-run-shortcut-input"
                  value={shortcutDraft()}
                  placeholder="mod+shift+m"
                  onChange={(v) => {
                    shortcutDraft.set(v);
                    shortcutError.set(null);
                  }}
                  onSubmit={() => applyShortcut(shortcutDraft())}
                  style={{ flex: 1 }}
                />
                <Button
                  size="sm"
                  variant="secondary"
                  label={L("Apply", "应用")}
                  testID="quick-run-shortcut-apply"
                  onPress={() => applyShortcut(shortcutDraft())}
                />
                <Button
                  size="sm"
                  variant="ghost"
                  label={L("Clear", "清空")}
                  testID="quick-run-shortcut-clear"
                  disabled={!getQuickRunShortcut() && !shortcutDraft().trim()}
                  onPress={() => applyShortcut("")}
                />
              </View>
              <If when={Boolean(shortcutError())}>
                <Text style={{ fontSize: 12, color: colors.danger }}>{shortcutError()!}</Text>
              </If>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ gap: 4 }}>
              <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                {L("URL Scheme Deep Link", "URL Scheme 深链接")}
              </Text>
              <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                {"marklet://run/<workflow>?workspace=<id>&clipboard=1"}
              </Text>
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Developer", "开发者选项")}
        hint={L(
          "Optional internal tools hidden from everyday workflows.",
          "面向开发与界面调试的可选工具，默认关闭。",
        )}
      >
        <SettingsItem first>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
              <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                {L("Show UI Gallery tab", "显示组件库标签页")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Expose the internal component preview gallery in Settings.",
                  "在设置顶部显示内置 UI 组件预览标签页。",
                )}
              </Text>
            </View>
            <Switch
              testID="pref-dev-gallery-switch"
              checked={getShowDevGallery()}
              onChange={(checked) => setShowDevGallery(checked)}
            />
          </View>
        </SettingsItem>
      </SettingsGroup>
    </View>
  );
}

export function CustomizeSettingsTab(props: {
  onNewPreset: () => void;
  onEditPreset: (preset: QuickRunPreset) => void;
}) {
  const handleResetPreferences = () => {
    resetPreferences();
    pushToast({
      title: L("Preferences reset to defaults", "已恢复默认偏好设置"),
      tone: "info",
      timeoutMs: 2500,
    });
  };

  return (
    <View style={{ gap: 28 }}>
      <SettingsGroup
        title={L("Interface & Workflow Studio", "界面与工作流编辑器")}
        hint={L(
          "Tailor list density and your default workflow authoring setup.",
          "按个人习惯调整列表密度与工作流编辑器的默认布局。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Default Home Screen", "默认启动页")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("Page shown immediately when Marklet launches.", "打开 Marklet 时默认展示的一级页面。")}
                </Text>
              </View>
              <Segmented
                size="small"
                value={getDefaultHomeTab()}
                options={[
                  { value: "overview", label: L("Overview", "概览"), testID: "pref-home-overview" },
                  { value: "sessions", label: L("Runs", "运行记录"), testID: "pref-home-sessions" },
                ]}
                onChange={(v) => setDefaultHomeTab(v as DefaultHomeTab)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("UI Density", "界面密度")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("Adjust row padding on Runs and detail views.", "调整运行列表与详情页的行高与间距。")}
                </Text>
              </View>
              <Segmented
                size="small"
                value={getUiDensity()}
                options={[
                  { value: "comfortable", label: L("Comfortable", "舒适"), testID: "pref-density-comfortable" },
                  { value: "compact", label: L("Compact", "紧凑"), testID: "pref-density-compact" },
                ]}
                onChange={(v) => setUiDensity(v as UiDensity)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Default Editor Mode", "默认工作流视图")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("Initial mode when opening a workflow.", "打开工作流时默认进入的编辑视图。")}
                </Text>
              </View>
              <Segmented
                size="small"
                value={getDefaultEditorMode()}
                options={[
                  { value: "visual", label: L("Visual", "可视化"), testID: "pref-editor-visual" },
                  { value: "split", label: L("Split", "分栏"), testID: "pref-editor-split" },
                  { value: "editor", label: "Markdown", testID: "pref-editor-markdown" },
                ]}
                onChange={(v) => setDefaultEditorMode(v as DefaultEditorMode)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Code Editor Font Size", "代码编辑器字号")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("Applies to Markdown, tools.yaml, and models.yaml editors.", "应用于 Markdown、tools.yaml 与 models.yaml 编辑器。")}
                </Text>
              </View>
              <Segmented
                size="small"
                value={String(getEditorFontSize())}
                options={[
                  { value: "12", label: "12pt", testID: "pref-font-12" },
                  { value: "13", label: "13pt", testID: "pref-font-13" },
                  { value: "14", label: "14pt", testID: "pref-font-14" },
                  { value: "15", label: "15pt", testID: "pref-font-15" },
                ]}
                onChange={(v) => setEditorFontSize(Number(v) as EditorFontSize)}
              />
            </View>
          </SettingsItem>

          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                  {L("Expand Test Runner by default", "默认展开调试运行面板")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("Keep the right-side Test Runner open when editing workflows.", "打开工作流编辑器时默认显示右侧调试运行栏。")}
                </Text>
              </View>
              <Switch
                testID="pref-test-runner-switch"
                checked={getShowTestRunnerByDefault()}
                onChange={(checked) => setShowTestRunnerByDefault(checked)}
              />
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Sidebar", "侧栏显示")}
        hint={L("Choose which sections appear in the left sidebar.", "控制左侧导航栏中显示的快捷分组与条数。")}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Quick Runs", "快捷运行")}</Text>
              <Switch
                testID="pref-sidebar-quickRuns"
                checked={getSidebarSections().quickRuns}
                onChange={(checked) => setSidebarSections({ quickRuns: checked })}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Needs attention", "待处理")}</Text>
              <Switch
                testID="pref-sidebar-approvals"
                checked={getSidebarSections().approvals}
                onChange={(checked) => setSidebarSections({ approvals: checked })}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Running", "运行中")}</Text>
              <Switch
                testID="pref-sidebar-running"
                checked={getSidebarSections().running}
                onChange={(checked) => setSidebarSections({ running: checked })}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Recent runs", "最近运行")}</Text>
              <Switch
                testID="pref-sidebar-recent"
                checked={getSidebarSections().recent}
                onChange={(checked) => setSidebarSections({ recent: checked })}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Recent runs limit", "最近运行显示条数")}</Text>
              <Segmented
                size="small"
                value={String(getRecentRunsLimit())}
                options={[
                  { value: "5", label: "5" },
                  { value: "8", label: "8" },
                  { value: "15", label: "15" },
                ]}
                onChange={(v) => setRecentRunsLimit(Number(v))}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Show welcome guide on empty Runs", "空白运行页显示快速上手引导")}
                </Text>
              </View>
              <Switch
                checked={!getOnboardingDismissed()}
                onChange={(checked) => setOnboardingDismissed(!checked)}
              />
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Quick-Run Presets", "快捷运行预设")}
        hint={L("Pinned presets appear in Sidebar Quick Runs and ⌘K.", "已固定的预设会显示在侧栏「快捷运行」与 ⌘K 命令面板中。")}
      >
        <>
          <If when={getQuickRunPresets().length === 0}>
            <SettingsItem first>
              <Text style={{ fontSize: 13.5, color: colors.faint }}>
                {L("No quick-run presets saved yet.", "暂未保存快捷运行预设。")}
              </Text>
            </SettingsItem>
          </If>
          <Each of={getQuickRunPresets()} key={(p) => p.id}>
            {(preset, idx) => (
              <SettingsItem first={idx() === 0}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                        {preset().title}
                      </Text>
                      <Badge size="sm" variant="neutral" label={preset().workflow} />
                      <If when={preset().pinned}>
                        <Badge size="sm" variant="info" label={L("Pinned", "已固定")} />
                      </If>
                    </View>
                    <Text style={{ fontFamily: mono, fontSize: 12, color: colors.faint, numberOfLines: 1 }}>
                      {JSON.stringify(preset().input)}
                    </Text>
                  </View>
                  <IconButton
                    icon="edit"
                    size="sm"
                    label={L("Edit preset", "编辑预设")}
                    onPress={() => props.onEditPreset(preset())}
                  />
                  <IconButton
                    icon="trash"
                    size="sm"
                    label={L("Remove preset", "删除预设")}
                    onPress={() => removeQuickRunPreset(preset().id)}
                  />
                </View>
              </SettingsItem>
            )}
          </Each>
          <SettingsItem first={false}>
            <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
              <Button
                size="sm"
                variant="outline"
                icon="plus"
                label={L("New preset…", "新建预设…")}
                testID="settings-add-preset-btn"
                onPress={props.onNewPreset}
              />
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        title={L("Custom Workflow Templates", "自定义工作流模板")}
        hint={L(
          "Save any workflow as a reusable template from the Workflows page.",
          "可在「工作流」页面将任意工作流保存为可复用的自定义模板。",
        )}
      >
        <>
          <If when={getCustomTemplates().length === 0}>
            <SettingsItem first>
              <Text style={{ fontSize: 13.5, color: colors.faint }}>
                {L("No custom templates saved yet.", "暂未保存自定义工作流模板。")}
              </Text>
            </SettingsItem>
          </If>
          <Each of={getCustomTemplates()} key={(t) => t.id}>
            {(tpl, idx) => (
              <SettingsItem first={idx() === 0}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                      {tpl().name}
                    </Text>
                    <If when={Boolean(tpl().description)}>
                      <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
                        {tpl().description}
                      </Text>
                    </If>
                  </View>
                  <Button
                    size="sm"
                    variant="ghost"
                    tone="danger"
                    label={L("Remove", "移除")}
                    onPress={() => removeCustomTemplate(tpl().id)}
                  />
                </View>
              </SettingsItem>
            )}
          </Each>
        </>
      </SettingsGroup>

      <SettingsGroup title={L("Reset", "重置")}>
        <SettingsItem first>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
              <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                {L("Reset preferences to defaults", "恢复默认偏好设置")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Restores density, editor defaults, view filters, and sidebar state without deleting presets or templates.",
                  "恢复界面密度、编辑器默认设置、列表筛选项与侧栏状态，不会删除已保存的预设或模板。",
                )}
              </Text>
            </View>
            <Button
              size="sm"
              variant="outline"
              label={L("Reset", "恢复默认")}
              testID="pref-reset-btn"
              onPress={handleResetPreferences}
            />
          </View>
        </SettingsItem>
      </SettingsGroup>
    </View>
  );
}
