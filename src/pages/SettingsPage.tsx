import { computed, effect, linkedSignal, Scroll, type ScrollRef, signal, View } from "nsh";
import { ModelEditorDialog } from "../components/ModelEditorDialog";
import { NetworkEditorDialog } from "../components/NetworkEditorDialog";
import { QuickRunPresetDialog } from "../components/QuickRunPresetDialog";
import { L } from "../lib/i18n";
import {
  getShowDevGallery,
  isCustomizeTabActive,
  type QuickRunPreset,
  setCustomizeTabActive,
} from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { ModelConfig, NetworkProfileOverviewItem, SettingsTab } from "../store/types";
import {
  Button,
  Column,
  Field,
  Input,
  ModalDialog,
  PageBar,
  pushToast,
  Segmented,
  size,
} from "../ui";
import { CustomizeSettingsTab, GeneralSettingsTab } from "./settings/GeneralAndCustomizeTabs";
import { EngineSettingsTab, ModelsSettingsTab } from "./settings/ModelsAndEngineTabs";
import { NetworksSettingsTab } from "./settings/NetworksSettingsTab";
import { SecretsSettingsTab, WorkspacesSettingsTab } from "./settings/WorkspacesAndSecretsTabs";
import { UiGalleryPage } from "./UiGalleryPage";

type SettingsViewTab = SettingsTab | "customize";

export function SettingsPage() {
  const store = useWorkbenchStore();
  const modelDialogOpen = signal(false);
  const editingModel = signal<ModelConfig | null>(null);
  const networkDialogOpen = signal(false);
  const editingNetwork = signal<NetworkProfileOverviewItem | null>(null);
  const presetDialogOpen = signal(false);
  const editingPreset = signal<QuickRunPreset | null>(null);
  const secretDialogOpen = signal(false);
  const editingSecretKey = signal("");
  const editingSecretVal = signal("");
  const editingSecretRemark = signal("");
  const editingSecretExists = signal(false);
  let scrollRef: ScrollRef | null = null;

  // Sync external tab jumps (e.g., OnboardingBanner -> Models, Sidebar -> Workspaces)
  let lastStoreTab = store.shell.settingsTab();
  effect(() => {
    const current = store.shell.settingsTab();
    if (current !== lastStoreTab) {
      lastStoreTab = current;
      if (isCustomizeTabActive()) {
        setCustomizeTabActive(false);
      }
    }
  });

  // Ensure gallery tab falls back cleanly when developer toggle is disabled
  effect(() => {
    if (!getShowDevGallery() && store.shell.settingsTab() === "gallery") {
      store.shell.setSettingsTab("general");
    }
  });

  const activeTab = computed<SettingsViewTab>(() => {
    if (isCustomizeTabActive()) return "customize";
    const tab = store.shell.settingsTab();
    if (tab === "gallery" && !getShowDevGallery()) return "general";
    return tab;
  });
  const scrollY = linkedSignal(() => (void activeTab(), 0));
  const isScrolled = computed(() => scrollY() > 2);

  let lastActiveTab: SettingsViewTab = activeTab();
  effect(() => {
    const cur = activeTab();
    if (cur !== lastActiveTab) {
      lastActiveTab = cur;
      scrollRef?.scrollTo({ y: 0, animated: false });
    }
  });

  const handleSelectTab = (next: SettingsViewTab) => {
    if (next === "customize") {
      setCustomizeTabActive(true);
    } else {
      setCustomizeTabActive(false);
      store.shell.setSettingsTab(next);
    }
  };

  const tabOptions = () => {
    const base: { value: SettingsViewTab; label: string; testID: string }[] = [
      { value: "general", label: L("General", "常规"), testID: "settings-tab-general" },
      { value: "customize", label: L("Customize", "自定义"), testID: "settings-tab-customize" },
      { value: "workspaces", label: L("Workspaces", "工作区"), testID: "settings-tab-workspaces" },
      { value: "models", label: L("Models", "模型"), testID: "settings-tab-models" },
      { value: "networks", label: L("Networks", "网络"), testID: "settings-tab-networks" },
      { value: "secrets", label: L("Secrets", "凭据"), testID: "settings-tab-secrets" },
      { value: "engine", label: L("Engine", "引擎"), testID: "settings-tab-engine" },
    ];
    if (getShowDevGallery()) {
      base.push({ value: "gallery", label: L("UI Gallery", "组件库"), testID: "settings-tab-gallery" });
    }
    return base;
  };

  const openSecretModal = (key: string, remark = "", isSet = false) => {
    editingSecretKey.set(key);
    editingSecretVal.set("");
    editingSecretRemark.set(remark);
    editingSecretExists.set(isSet);
    secretDialogOpen.set(true);
  };

  const handleSaveSecret = async () => {
    const k = editingSecretKey().trim();
    const v = editingSecretVal();
    const r = editingSecretRemark().trim();
    if (!k || (!v && !editingSecretExists())) return;
    try {
      await store.catalog.saveSecret(k, v || undefined, r);
      secretDialogOpen.set(false);
    } catch (err) {
      pushToast({
        title: L("Failed to store secret", "保存凭据失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  return (
    <View style={{ flex: 1, position: "relative" }}>
      <Scroll
        ref={(r) => {
          scrollRef = r;
        }}
        testID="settings-scroll"
        style={{ flex: 1 }}
        contentStyle={{ paddingTop: size.bar }}
        scrollbarInset={{ top: size.bar }}
        onScroll={(e) => scrollY.set(e.offset.y)}
      >
        <Column max={activeTab() === "gallery" ? 760 : 720}>
          <If when={activeTab() === "general"}>
            <GeneralSettingsTab />
          </If>

          <If when={activeTab() === "customize"}>
            <CustomizeSettingsTab
              onNewPreset={() => {
                editingPreset.set(null);
                presetDialogOpen.set(true);
              }}
              onEditPreset={(preset) => {
                editingPreset.set(preset);
                presetDialogOpen.set(true);
              }}
            />
          </If>

          <If when={activeTab() === "workspaces"}>
            <WorkspacesSettingsTab />
          </If>

          <If when={activeTab() === "models"}>
            <ModelsSettingsTab
              onNewModel={() => {
                editingModel.set(null);
                modelDialogOpen.set(true);
              }}
              onEditModel={(model) => {
                editingModel.set(model);
                modelDialogOpen.set(true);
              }}
            />
          </If>

          <If when={activeTab() === "networks"}>
            <NetworksSettingsTab
              onNewNetwork={() => {
                editingNetwork.set(null);
                networkDialogOpen.set(true);
              }}
              onEditNetwork={(item) => {
                editingNetwork.set(item);
                networkDialogOpen.set(true);
              }}
            />
          </If>

          <If when={activeTab() === "secrets"}>
            <SecretsSettingsTab onOpenSecretModal={openSecretModal} />
          </If>

          <If when={activeTab() === "engine"}>
            <EngineSettingsTab />
          </If>

          <If when={activeTab() === "gallery" && getShowDevGallery()}>
            <UiGalleryPage />
          </If>
        </Column>
      </Scroll>

      <PageBar
        testID="settings-page-bar"
        floating
        scrolled={isScrolled()}
        title={L("Settings", "设置")}
        sidebarOpen={store.shell.sidebarOpen()}
        onOpenSidebar={() => store.shell.setSidebarOpen(true)}
      >
        <Segmented
          size="small"
          value={activeTab()}
          options={tabOptions()}
          onChange={(id) => handleSelectTab(id as SettingsViewTab)}
        />
      </PageBar>

      <If when={modelDialogOpen()}>
        <ModelEditorDialog
          open={modelDialogOpen()}
          initial={editingModel()}
          onOpenChange={(open) => modelDialogOpen.set(open)}
        />
      </If>

      <If when={networkDialogOpen()}>
        <NetworkEditorDialog
          open={networkDialogOpen()}
          initial={editingNetwork()}
          onOpenChange={(open) => networkDialogOpen.set(open)}
        />
      </If>

      <If when={presetDialogOpen()}>
        <QuickRunPresetDialog
          open={presetDialogOpen()}
          initial={editingPreset()}
          onOpenChange={(open) => presetDialogOpen.set(open)}
        />
      </If>

      <ModalDialog
        open={secretDialogOpen()}
        testID="secret-editor-dialog"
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
              testID="secret-key-input"
              value={editingSecretKey()}
              placeholder="OPENAI_API_KEY"
              onChange={(val) => editingSecretKey.set(val)}
            />
          </Field>
          <Field label={L("Secret Value", "凭据密钥值")} required={!editingSecretExists()}>
            <Input
              testID="secret-value-input"
              value={editingSecretVal()}
              placeholder={
                editingSecretExists()
                  ? L("Leave blank to keep current value", "留空则保持原密钥不变")
                  : "sk-..."
              }
              masked
              onChange={(val) => editingSecretVal.set(val)}
              onSubmit={() => void handleSaveSecret()}
            />
          </Field>
          <Field
            label={L("Remark", "备注")}
            description={L(
              "Optional note describing what this secret is used for.",
              "可选，用于说明该凭据的用途或对应服务。",
            )}
          >
            <Input
              testID="secret-remark-input"
              value={editingSecretRemark()}
              placeholder={L("e.g. WeCom Dev Group Webhook", "例如：研发群机器人 Webhook")}
              onChange={(val) => editingSecretRemark.set(val)}
              onSubmit={() => void handleSaveSecret()}
            />
          </Field>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => secretDialogOpen.set(false)} />
            <Button
              variant="primary"
              testID="secret-save-btn"
              disabled={!editingSecretKey().trim() || (!editingSecretVal() && !editingSecretExists())}
              label={L("Save Secret", "保存凭据")}
              onPress={() => void handleSaveSecret()}
            />
          </View>
        </View>
      </ModalDialog>
    </View>
  );
}
