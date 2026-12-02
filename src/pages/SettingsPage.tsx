import { Clipboard, effect, Scroll, signal, Text, View } from "nsh";
import { ModelEditorDialog } from "../components/ModelEditorDialog";
import { QuickRunPresetDialog } from "../components/QuickRunPresetDialog";
import {
  getLangPref,
  getThemePref,
  L,
  localizeSecretSource,
  type LangPref,
  setLangPref,
  setThemePref,
  type ThemePref,
} from "../lib/i18n";
import {
  formatProviderLabel,
} from "../lib/modelI18n";
import {
  getCustomTemplates,
  getDefaultEditorMode,
  getDefaultHomeTab,
  getEditorFontSize,
  getOnboardingDismissed,
  getQuickRunPresets,
  getRecentRunsLimit,
  getShowDevGallery,
  getShowTestRunnerByDefault,
  getSidebarSections,
  getUiDensity,
  isCustomizeTabActive,
  removeCustomTemplate,
  removeQuickRunPreset,
  resetPreferences,
  setCustomizeTabActive,
  setDefaultEditorMode,
  setDefaultHomeTab,
  setEditorFontSize,
  setOnboardingDismissed,
  setRecentRunsLimit,
  setShowDevGallery,
  setShowTestRunnerByDefault,
  setSidebarSections,
  setUiDensity,
  type DefaultEditorMode,
  type DefaultHomeTab,
  type EditorFontSize,
  type QuickRunPreset,
  type UiDensity,
} from "../lib/preferences";
import { formatDuration } from "../lib/time";
import {
  deleteModel,
  getActiveWorkspaceId,
  getDaemonHealth,
  getDaemonMode,
  getDaemonUrl,
  getDefaultModel,
  getModels,
  getModelsYamlDraft,
  getSecrets,
  getSettingsTab,
  getWorkspaces,
  isSidebarOpen,
  pickAndAddWorkspace,
  registerWorkspacePath,
  removeSecret,
  removeWorkspace,
  saveModelsYaml,
  saveSecret,
  selectWorkspace,
  setDefaultModel,
  setModelsYamlDraft,
  setSettingsTab,
  setSidebarOpen,
  type SettingsTab,
  testModelConnectivity,
} from "../store/appStore";
import type { ModelConfig } from "../store/types";
import {
  Badge,
  Button,
  CodeBlock,
  CodeEditor,
  Column,
  colors,
  confirmDestructiveAction,
  Field,
  IconButton,
  Indicator,
  Input,
  ModalDialog,
  mono,
  PageBar,
  pushToast,
  Segmented,
  SettingsChoices,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../ui";
import { UiGalleryPage } from "./UiGalleryPage";

type SettingsViewTab = SettingsTab | "customize";

function extractSecretVarName(apiKey?: string | null): string | null {
  if (!apiKey) return null;
  const trimmed = apiKey.trim();
  if (!trimmed) return null;
  const braceMatch = trimmed.match(/^\{\{\s*secret\.([A-Za-z0-9_]+)\s*\}\}$/);
  if (braceMatch) return braceMatch[1];
  const dollarMatch = trimmed.match(/^\$\{([A-Za-z0-9_]+)\}$/);
  if (dollarMatch) return dollarMatch[1];
  const envMatch = trimmed.match(/^env:([A-Za-z0-9_]+)$/);
  if (envMatch) return envMatch[1];
  if (/^[A-Z][A-Z0-9_]*$/.test(trimmed)) return trimmed;
  return null;
}

export function SettingsPage() {
  const manualPath = signal("");
  const modelsView = signal<"list" | "yaml">("list");
  const savingModels = signal(false);
  const modelTests = signal<Record<string, { ok: boolean; message: string }>>({});
  const testingModel = signal<string | null>(null);
  const modelDialogOpen = signal(false);
  const editingModel = signal<ModelConfig | null>(null);

  const presetDialogOpen = signal(false);
  const editingPreset = signal<QuickRunPreset | null>(null);

  const secretDialogOpen = signal(false);
  const editingSecretKey = signal("");
  const editingSecretVal = signal("");

  // Sync external tab jumps (e.g., OnboardingBanner -> Models, Sidebar -> Workspaces)
  let lastStoreTab = getSettingsTab();
  effect(() => {
    const current = getSettingsTab();
    if (current !== lastStoreTab) {
      lastStoreTab = current;
      if (isCustomizeTabActive()) {
        setCustomizeTabActive(false);
      }
    }
  });

  // Ensure gallery tab falls back cleanly when developer toggle is disabled
  effect(() => {
    if (!getShowDevGallery() && getSettingsTab() === "gallery") {
      setSettingsTab("general");
    }
  });

  const activeTab = (): SettingsViewTab => {
    if (isCustomizeTabActive()) return "customize";
    const tab = getSettingsTab();
    if (tab === "gallery" && !getShowDevGallery()) return "general";
    return tab;
  };

  const handleSelectTab = (next: SettingsViewTab) => {
    if (next === "customize") {
      setCustomizeTabActive(true);
    } else {
      setCustomizeTabActive(false);
      setSettingsTab(next);
    }
  };

  const tabOptions = () => {
    const base: { value: SettingsViewTab; label: string; testID: string }[] = [
      { value: "general", label: L("General", "常规"), testID: "settings-tab-general" },
      { value: "customize", label: L("Customize", "自定义"), testID: "settings-tab-customize" },
      { value: "workspaces", label: L("Workspaces", "工作区"), testID: "settings-tab-workspaces" },
      { value: "models", label: L("Models", "模型"), testID: "settings-tab-models" },
      { value: "secrets", label: L("Secrets", "凭据"), testID: "settings-tab-secrets" },
      { value: "engine", label: L("Engine", "引擎"), testID: "settings-tab-engine" },
    ];
    if (getShowDevGallery()) {
      base.push({ value: "gallery", label: L("UI Gallery", "组件库"), testID: "settings-tab-gallery" });
    }
    return base;
  };

  const modelKeyReadiness = (model: ModelConfig): { ready: boolean; label: string } => {
    if (model.provider === "mock") {
      return { ready: true, label: L("Ready", "已就绪") };
    }
    const keyRef = model.api_key?.trim() ?? "";
    if (!keyRef) {
      const url = (model.base_url ?? "").toLowerCase();
      if (url.includes("localhost") || url.includes("127.0.0.1")) {
        return { ready: true, label: L("Ready (local)", "已就绪（本地）") };
      }
      return { ready: false, label: L("Missing key", "缺少密钥") };
    }
    const varName = extractSecretVarName(keyRef);
    if (varName) {
      const sec = getSecrets().find((s) => s.key === varName);
      if (sec?.is_set) {
        return { ready: true, label: L("Ready", "已就绪") };
      }
      return { ready: false, label: L("Missing key", "缺少密钥") };
    }
    return { ready: true, label: L("Ready", "已就绪") };
  };

  const handleAddManualWorkspace = async () => {
    const p = manualPath().trim();
    if (!p) return;
    try {
      await registerWorkspacePath(p);
      manualPath.set("");
    } catch (err) {
      pushToast({
        title: L("Failed to add workspace", "添加工作区失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleRemoveWorkspace = async (id: string, name: string) => {
    const confirmed = await confirmDestructiveAction({
      title: L(`Remove "${name}"?`, `移除工作区“${name}”？`),
      description: L(
        "Unregisters the workspace from Marklet without deleting files on disk.",
        "仅从 Marklet 中取消关联该工作区，不会删除磁盘上的任何文件。",
      ),
      confirmLabel: L("Remove", "移除"),
    });
    if (confirmed) {
      await removeWorkspace(id);
    }
  };

  const openNewModel = () => {
    editingModel.set(null);
    modelDialogOpen.set(true);
  };

  const openEditModel = (model: ModelConfig) => {
    editingModel.set(model);
    modelDialogOpen.set(true);
  };

  const handleDeleteModel = async (name: string) => {
    const confirmed = await confirmDestructiveAction({
      title: L(`Delete model "${name}"?`, `删除模型“${name}”？`),
      description: L(
        "Removes this model entry from config/models.yaml immediately.",
        "将从 config/models.yaml 中移除该模型配置，并立即生效。",
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    try {
      await deleteModel(name);
    } catch (err) {
      pushToast({
        title: L(`Failed to delete ${name}`, `删除模型 ${name} 失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleTestModel = async (name: string) => {
    testingModel.set(name);
    try {
      const res = await testModelConnectivity(name);
      modelTests.update((prev) => ({ ...prev, [name]: res }));
    } catch (err) {
      modelTests.update((prev) => ({
        ...prev,
        [name]: { ok: false, message: err instanceof Error ? err.message : String(err) },
      }));
    } finally {
      testingModel.set(null);
    }
  };

  const handleSaveModels = async () => {
    savingModels.set(true);
    try {
      await saveModelsYaml(getModelsYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid models.yaml", "models.yaml 格式无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingModels.set(false);
    }
  };

  const openSecretModal = (key: string) => {
    editingSecretKey.set(key);
    editingSecretVal.set("");
    secretDialogOpen.set(true);
  };

  const handleSaveSecret = async () => {
    const k = editingSecretKey().trim();
    const v = editingSecretVal();
    if (!k || !v) return;
    try {
      await saveSecret(k, v);
      secretDialogOpen.set(false);
    } catch (err) {
      pushToast({
        title: L("Failed to store secret", "保存凭据失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleResetPreferences = () => {
    resetPreferences();
    pushToast({
      title: L("Preferences reset to defaults", "已恢复默认偏好设置"),
      tone: "info",
      timeoutMs: 2500,
    });
  };

  const isInProcess = () =>
    getDaemonMode() === "in_process" || !getDaemonUrl().startsWith("http");

  const httpBaseUrl = () => (isInProcess() ? "http://127.0.0.1:41990" : getDaemonUrl());

  const formattedUptime = () => {
    const h = getDaemonHealth();
    const ms =
      typeof h?.uptime_ms === "number" && Number.isFinite(h.uptime_ms)
        ? h.uptime_ms
        : (h?.uptime_secs ?? 0) * 1000;
    if (ms < 1000) return L("< 1s", "小于 1 秒");
    return formatDuration(ms);
  };

  const cliSnippet = () => {
    const lines: string[] = [];
    if (isInProcess()) {
      lines.push(
        L(
          "# Start the local HTTP daemon first (in-process mode does not bind an HTTP port):",
          "# 先启动本地 HTTP 引擎（进程内置模式不监听 HTTP 端口）：",
        ),
      );
    }
    lines.push("marklet serve");
    lines.push(
      `marklet run after_sale_qa --input '{"order_id":"ORD-2026001","question":"我想申请退款"}'`,
    );
    lines.push(
      `curl -N -X POST ${httpBaseUrl()}/api/v1/runs?stream=true -H 'Content-Type: application/json' -d '{"workspace_id":"${getActiveWorkspaceId()}","workflow_name":"after_sale_qa","input":{"order_id":"ORD-2026001","question":"我想申请退款"}}'`,
    );
    return lines.join("\n\n");
  };

  return (
    <View style={{ flex: 1 }}>
      <PageBar
        title={L("Settings", "设置")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <Segmented
          size="small"
          value={activeTab()}
          options={tabOptions()}
          onChange={(id) => handleSelectTab(id as SettingsViewTab)}
        />
      </PageBar>

      <Scroll style={{ flex: 1 }}>
        <Column max={activeTab() === "gallery" ? 760 : 720}>
          <If when={activeTab() === "general"}>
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
          </If>

          <If when={activeTab() === "customize"}>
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
                            onPress={() => {
                              editingPreset.set(preset());
                              presetDialogOpen.set(true);
                            }}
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
                        onPress={() => {
                          editingPreset.set(null);
                          presetDialogOpen.set(true);
                        }}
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
                          "Restores density, editor defaults, and sidebar sections without deleting presets or templates.",
                          "恢复界面密度、编辑器默认设置与侧栏选项，不会删除已保存的预设或模板。",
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
          </If>

          <If when={activeTab() === "workspaces"}>
            <View style={{ gap: 28 }}>
              <SettingsGroup
                title={L("Workspaces", "工作区")}
                hint={L(
                  "Each workspace holds workflows/*.md, config/tools.yaml, config/models.yaml, and logs/.",
                  "每个工作区包含 workflows/*.md、config/tools.yaml、config/models.yaml 与运行日志 logs/。",
                )}
              >
                <Each of={getWorkspaces()} key={(w) => w.id}>
                  {(ws, idx) => (
                    <SettingsItem first={idx() === 0}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                              {ws().name}
                            </Text>
                            <If when={ws().id === getActiveWorkspaceId()}>
                              <Badge size="sm" label={L("active", "当前使用")} variant="info" />
                            </If>
                          </View>
                          <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint, numberOfLines: 1 }}>
                            {ws().path}
                          </Text>
                        </View>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <If when={ws().id !== getActiveWorkspaceId()}>
                            <Button
                              size="sm"
                              variant="ghost"
                              label={L("Use", "切换")}
                              onPress={() => void selectWorkspace(ws().id)}
                            />
                          </If>
                          <If when={ws().id !== "starter"}>
                            <Button
                              size="sm"
                              variant="ghost"
                              tone="danger"
                              label={L("Remove", "移除")}
                              onPress={() => void handleRemoveWorkspace(ws().id, ws().name)}
                            />
                          </If>
                        </View>
                      </View>
                    </SettingsItem>
                  )}
                </Each>
              </SettingsGroup>

              <SettingsGroup title={L("Add workspace", "添加工作区")}>
                <SettingsItem first>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Input
                      value={manualPath()}
                      placeholder="/path/to/workspace"
                      onChange={(val) => manualPath.set(val)}
                      onSubmit={() => void handleAddManualWorkspace()}
                      style={{ flex: 1 }}
                    />
                    <Button
                      size="md"
                      variant="outline"
                      label={L("Add", "添加")}
                      disabled={!manualPath().trim()}
                      onPress={() => void handleAddManualWorkspace()}
                    />
                    <Button
                      size="md"
                      variant="secondary"
                      icon="folder"
                      label={L("Choose folder…", "选择文件夹…")}
                      onPress={() => void pickAndAddWorkspace()}
                    />
                  </View>
                </SettingsItem>
              </SettingsGroup>
            </View>
          </If>

          <If when={activeTab() === "models"}>
            <View style={{ gap: 20 }}>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <Segmented
                  size="small"
                  value={modelsView()}
                  options={[
                    { value: "list", label: L("List", "模型列表"), testID: "models-view-list" },
                    { value: "yaml", label: "models.yaml", testID: "models-view-yaml" },
                  ]}
                  onChange={(v) => modelsView.set(v)}
                />
                <If
                  when={modelsView() === "list"}
                  else={
                    <Button
                      size="sm"
                      variant="primary"
                      icon="save"
                      label={L("Save models.yaml", "保存 models.yaml")}
                      loading={savingModels()}
                      onPress={() => void handleSaveModels()}
                    />
                  }
                >
                  <Button
                    size="sm"
                    variant="primary"
                    icon="plus"
                    label={L("Add model", "添加模型")}
                    testID="add-model-btn"
                    onPress={openNewModel}
                  />
                </If>
              </View>

              <If
                when={modelsView() === "list"}
                else={
                  <SettingsGroup title="models.yaml">
                    <>
                      <SettingsItem first style={{ paddingHorizontal: 0, paddingVertical: 0 }}>
                        <CodeEditor
                          testID="models-yaml-editor"
                          value={getModelsYamlDraft()}
                          language="yaml"
                          fontSize={getEditorFontSize()}
                          minHeight={340}
                          onChange={(val) => setModelsYamlDraft(val)}
                        />
                      </SettingsItem>
                      <SettingsItem>
                        <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                          <Button
                            size="sm"
                            variant="primary"
                            icon="save"
                            label={L("Save models.yaml", "保存 models.yaml")}
                            loading={savingModels()}
                            onPress={() => void handleSaveModels()}
                          />
                        </View>
                      </SettingsItem>
                    </>
                  </SettingsGroup>
                }
              >
                <SettingsGroup
                  title={L("Configured models", "已配置模型")}
                  hint={L(
                    "Supports OpenAI-compatible gateways, native Anthropic Claude, Google Gemini, Ollama, and offline mock-smart.",
                    "原生支持 OpenAI 兼容网关、Anthropic Claude、Google Gemini、本地 Ollama 及离线 mock-smart 测试模型。",
                  )}
                >
                  <>
                    <If when={getModels().length === 0}>
                      <SettingsItem first>
                        <Text style={{ fontSize: 13.5, color: colors.faint }}>
                          {L("No models configured yet.", "尚未配置任何模型。")}
                        </Text>
                      </SettingsItem>
                    </If>
                    <Each of={getModels()} key={(m) => m.name}>
                      {(model, idx) => {
                        const probe = () => modelTests()[model().name];
                        const readiness = () => modelKeyReadiness(model());
                        return (
                          <SettingsItem first={idx() === 0}>
                            <View style={{ gap: 6 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                <Indicator status={readiness().ready ? "done" : "waiting"} />
                                <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "500", color: colors.text }}>
                                  {model().name}
                                </Text>
                                <If when={getDefaultModel() === model().name}>
                                  <View testID={`default-model-badge-${model().name}`}>
                                    <Badge
                                      size="sm"
                                      variant="info"
                                      label={L("Default", "默认")}
                                    />
                                  </View>
                                </If>
                                <Badge
                                  size="sm"
                                  variant={readiness().ready ? "neutral" : "warn"}
                                  label={readiness().label}
                                />
                                <Badge
                                  size="sm"
                                  variant="neutral"
                                  label={formatProviderLabel(model().provider)}
                                />
                                <If when={Boolean(model().pricing)}>
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={`${model().pricing!.currency === "CNY" ? "¥" : "$"}${model().pricing!.input_per_1m}/${model().pricing!.output_per_1m}`}
                                  />
                                </If>
                                <Text style={{ flex: 1, fontFamily: mono, fontSize: 12.5, color: colors.faint, numberOfLines: 1 }}>
                                  {model().model_id}
                                </Text>
                                <If when={Boolean(probe())}>
                                  <Badge
                                    size="sm"
                                    variant={probe()!.ok ? "info" : "danger"}
                                    label={probe()!.ok ? L("Connected", "连通") : L("Failed", "失败")}
                                  />
                                </If>
                                <If when={getDefaultModel() !== model().name}>
                                  <Button
                                    size="sm"
                                    variant="ghost"
                                    label={L("Set as default", "设为默认")}
                                    testID={`set-default-model-${model().name}`}
                                    onPress={() => void setDefaultModel(model().name)}
                                  />
                                </If>
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  label={L("Test", "测试")}
                                  loading={testingModel() === model().name}
                                  testID={`test-model-${model().name}`}
                                  onPress={() => void handleTestModel(model().name)}
                                />
                                <IconButton
                                  icon="edit"
                                  size="sm"
                                  label={L("Edit model", "编辑模型")}
                                  testID={`edit-model-${model().name}`}
                                  onPress={() => openEditModel(model())}
                                />
                                <If when={model().name !== "mock-smart"}>
                                  <IconButton
                                    icon="trash"
                                    size="sm"
                                    label={L("Delete model", "删除模型")}
                                    testID={`delete-model-${model().name}`}
                                    onPress={() => void handleDeleteModel(model().name)}
                                  />
                                </If>
                              </View>
                              <If when={Boolean(probe()?.message)}>
                                <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                                  {probe()!.message}
                                </Text>
                              </If>
                            </View>
                          </SettingsItem>
                        );
                      }}
                    </Each>
                  </>
                </SettingsGroup>
              </If>
            </View>
          </If>

          <If when={activeTab() === "secrets"}>
            <SettingsGroup
              title={L("Secrets & Keychain", "凭据与钥匙串")}
              hint={L(
                "Resolved in order: Process Env → .env.local → SecretStore.",
                "读取优先级：进程环境变量 → .env.local → 系统安全凭据库。",
              )}
            >
              <>
                <Each of={getSecrets()} key={(s) => s.key}>
                  {(sec, idx) => (
                    <SettingsItem first={idx() === 0}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                        <Indicator status={sec().is_set ? "done" : "waiting"} />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <Text style={{ fontFamily: mono, fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                              {sec().key}
                            </Text>
                            <Badge
                              size="sm"
                              variant={sec().is_set ? "neutral" : "warn"}
                              label={localizeSecretSource(sec().source)}
                            />
                          </View>
                          <Text style={{ fontSize: 12.5, color: colors.faint }}>
                            {sec().referenced_by.length > 0
                              ? L(
                                  `Referenced by: ${sec().referenced_by.join(", ")}`,
                                  `被引用：${sec().referenced_by.join(", ")}`,
                                )
                              : L("Standard provider variable", "通用模型供应商环境变量")}
                          </Text>
                        </View>
                        <Button
                          size="sm"
                          variant="ghost"
                          label={L("Set…", "设置…")}
                          onPress={() => openSecretModal(sec().key)}
                        />
                        <If when={sec().source === "keychain"}>
                          <Button
                            size="sm"
                            variant="ghost"
                            tone="danger"
                            label={L("Remove", "移除")}
                            onPress={() => void removeSecret(sec().key)}
                          />
                        </If>
                      </View>
                    </SettingsItem>
                  )}
                </Each>
                <SettingsItem first={getSecrets().length === 0}>
                  <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                    <Button
                      size="sm"
                      variant="outline"
                      icon="plus"
                      label={L("Add secret…", "添加凭据…")}
                      onPress={() => openSecretModal("")}
                    />
                  </View>
                </SettingsItem>
              </>
            </SettingsGroup>
          </If>

          <If when={activeTab() === "engine"}>
            <View style={{ gap: 28 }}>
              <SettingsGroup title={L("Engine", "运行引擎")}>
                <>
                  <SettingsItem first>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("Mode", "运行模式")}</Text>
                      <Badge
                        variant="info"
                        label={getDaemonMode() === "external" ? L("external", "外部守护进程") : L("in-process", "进程内置")}
                      />
                    </View>
                  </SettingsItem>
                  <SettingsItem>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("Endpoint", "监听端点")}</Text>
                      <Text style={{ fontFamily: isInProcess() ? undefined : mono, fontSize: 13, color: colors.muted }}>
                        {isInProcess()
                          ? L("In-process (no HTTP port bound)", "进程内置（未监听 HTTP 端口）")
                          : getDaemonUrl()}
                      </Text>
                    </View>
                  </SettingsItem>
                  <SettingsItem>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("PID", "进程 PID")}</Text>
                      <Text style={{ fontFamily: mono, fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                        {String(getDaemonHealth()?.pid ?? 0)}
                      </Text>
                    </View>
                  </SettingsItem>
                  <SettingsItem>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("Uptime", "运行时长")}</Text>
                      <Text style={{ fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                        {formattedUptime()}
                      </Text>
                    </View>
                  </SettingsItem>
                  <SettingsItem>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("Active runs", "活跃运行")}</Text>
                      <Text style={{ fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                        {String(getDaemonHealth()?.active_runs ?? 0)}
                      </Text>
                    </View>
                  </SettingsItem>
                  <SettingsItem>
                    <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                      <Text style={{ fontSize: 14, color: colors.text }}>{L("MCP servers", "MCP 服务")}</Text>
                      <Text style={{ fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                        {`${getDaemonHealth()?.mcp_connected ?? 0}/${getDaemonHealth()?.mcp_total ?? 0}`}
                      </Text>
                    </View>
                  </SettingsItem>
                </>
              </SettingsGroup>

              <SettingsGroup
                title={L("CLI & HTTP examples", "CLI 与 HTTP 调用示例")}
                hint={
                  isInProcess()
                    ? L(
                        "Run `marklet serve` in a terminal to expose the local HTTP API at http://127.0.0.1:41990.",
                        "进程内置模式不绑定本地端口；如需 HTTP 调用，请在终端运行 `marklet serve` 启动 http://127.0.0.1:41990。",
                      )
                    : undefined
                }
              >
                <SettingsItem first>
                  <View style={{ gap: 10 }}>
                    <CodeBlock text={cliSnippet()} />
                    <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="copy"
                        label={L("Copy commands", "复制命令")}
                        onPress={() => {
                          void Clipboard.write({ text: cliSnippet() });
                          pushToast({ title: L("CLI examples copied", "已复制 CLI 调用示例"), tone: "info" });
                        }}
                      />
                    </View>
                  </View>
                </SettingsItem>
              </SettingsGroup>
            </View>
          </If>

          <If when={activeTab() === "gallery" && getShowDevGallery()}>
            <UiGalleryPage />
          </If>
        </Column>
      </Scroll>

      <ModelEditorDialog
        open={modelDialogOpen()}
        initial={editingModel()}
        onOpenChange={(open) => modelDialogOpen.set(open)}
      />

      <QuickRunPresetDialog
        open={presetDialogOpen()}
        initial={editingPreset()}
        onOpenChange={(open) => presetDialogOpen.set(open)}
      />

      <ModalDialog
        open={secretDialogOpen()}
        title={L("Store Secret", "保存凭据")}
        description={L(
          "Plaintext secrets are never written to YAML files or JSONL traces.",
          "明文密钥绝不会写入 YAML 配置文件或 JSONL 运行日志。",
        )}
        onOpenChange={(open) => secretDialogOpen.set(open)}
      >
        <View style={{ gap: 14 }}>
          <Field label={L("Variable Name", "环境变量名")} required>
            <Input
              value={editingSecretKey()}
              placeholder="OPENAI_API_KEY"
              onChange={(val) => editingSecretKey.set(val)}
            />
          </Field>
          <Field label={L("Secret Value", "凭据密钥值")} required>
            <Input
              value={editingSecretVal()}
              placeholder="sk-..."
              masked
              onChange={(val) => editingSecretVal.set(val)}
              onSubmit={() => void handleSaveSecret()}
            />
          </Field>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => secretDialogOpen.set(false)} />
            <Button variant="primary" label={L("Save Secret", "保存凭据")} onPress={() => void handleSaveSecret()} />
          </View>
        </View>
      </ModalDialog>
    </View>
  );
}
