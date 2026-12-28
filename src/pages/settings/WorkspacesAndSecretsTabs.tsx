import { computed, linkedSignal, signal, Text, untracked, View } from "nsh";
import { isAvailable as desktopAvailable } from "nsh/desktop";
import { revealLocalPath } from "../../lib/desktopFiles";
import { L, localizeSecretSource } from "../../lib/i18n";
import { TOKEN_WINDOW_PRESETS } from "../../components/workflow-builder/helpers";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { WeekStart, WorkflowTokenBudget, WorkspaceRecord } from "../../store/types";
import {
  Badge,
  Button,
  colors,
  confirmDestructiveAction,
  corner,
  Field,
  Indicator,
  Input,
  ModalDialog,
  mono,
  NumberField,
  pushToast,
  Segmented,
  SettingsGroup,
  SettingsItem,
  Switch,
  ToggleChip,
  ToggleChipGroup,
  ComboboxField,
} from "../../ui";
import { ActorGroupsCard } from "./ActorGroupsCard";
import { WorkspaceKvCacheCard } from "../../components/KvCacheSettingsCard";

const COMMON_TIMEZONES = [
  "UTC",
  "America/New_York",
  "America/Chicago",
  "America/Denver",
  "America/Los_Angeles",
  "America/Sao_Paulo",
  "Europe/London",
  "Europe/Paris",
  "Europe/Berlin",
  "Asia/Dubai",
  "Asia/Kolkata",
  "Asia/Singapore",
  "Asia/Shanghai",
  "Asia/Hong_Kong",
  "Asia/Tokyo",
  "Asia/Seoul",
  "Australia/Sydney",
  "Pacific/Auckland",
];

export function WorkspacesSettingsTab() {
  const store = useWorkbenchStore();
  const manualPath = signal("");
  const wsCfgKey = computed(() => {
    const cfg = store.catalog.workspaceConfig();
    if (!cfg) return "";
    return JSON.stringify({
      tz: cfg.configured_timezone ?? cfg.timezone ?? "UTC",
      week_start: cfg.week_start ?? "monday",
      budget: cfg.default_token_budget ?? null,
    });
  });
  const tzDraft = linkedSignal(() => {
    void wsCfgKey();
    return untracked(() => {
      const cfg = store.catalog.workspaceConfig();
      return cfg?.configured_timezone ?? cfg?.timezone ?? "UTC";
    });
  });
  const weekStartDraft = linkedSignal<WeekStart>(() => {
    void wsCfgKey();
    return untracked(() => (store.catalog.workspaceConfig()?.week_start === "sunday" ? "sunday" : "monday"));
  });
  const budgetEnabled = linkedSignal(() => {
    void wsCfgKey();
    return untracked(() => {
      const defBudget = store.catalog.workspaceConfig()?.default_token_budget;
      return defBudget ? defBudget.enabled !== false : true;
    });
  });
  const budgetWindow = linkedSignal(() => {
    void wsCfgKey();
    return untracked(() => {
      const defBudget = store.catalog.workspaceConfig()?.default_token_budget;
      return defBudget ? (defBudget.window || "1h").trim() || "1h" : "1h";
    });
  });
  const budgetMaxTokens = linkedSignal<number | null>(() => {
    void wsCfgKey();
    return untracked(() => {
      const defBudget = store.catalog.workspaceConfig()?.default_token_budget;
      if (!defBudget) return 2000000;
      return typeof defBudget.max_tokens === "number" && defBudget.max_tokens > 0
        ? defBudget.max_tokens
        : null;
    });
  });
  const budgetMaxRunTokens = linkedSignal<number | null>(() => {
    void wsCfgKey();
    return untracked(() => {
      const defBudget = store.catalog.workspaceConfig()?.default_token_budget;
      if (!defBudget) return 300000;
      return typeof defBudget.max_run_tokens === "number" && defBudget.max_run_tokens > 0
        ? defBudget.max_run_tokens
        : null;
    });
  });
  const savingTimeConfig = signal(false);
  const timeConfigError = signal<string | null>(null);
  const savingBudgetConfig = signal(false);
  const budgetConfigError = signal<string | null>(null);
  const renamingWs = signal<WorkspaceRecord | null>(null);
  const renameDraft = signal("");
  const renaming = signal(false);
  const renameError = signal<string | null>(null);

  const buildDefaultTokenBudgetPayload = (): WorkflowTokenBudget => ({
    enabled: budgetEnabled(),
    window: budgetWindow().trim() || "1h",
    max_tokens:
      budgetMaxTokens() !== null && budgetMaxTokens()! > 0
        ? Math.round(budgetMaxTokens()!)
        : null,
    max_run_tokens:
      budgetMaxRunTokens() !== null && budgetMaxRunTokens()! > 0
        ? Math.round(budgetMaxRunTokens()!)
        : null,
  });

  const timezoneSelectItems = () =>
    COMMON_TIMEZONES.map((tz) => ({ value: tz, title: tz }));

  const handleSaveTimeConfig = async () => {
    if (savingTimeConfig()) return;
    timeConfigError.set(null);
    const trimmedTz = tzDraft().trim();
    if (!trimmedTz) {
      timeConfigError.set(L("Timezone cannot be empty.", "请填写有效的 IANA 时区名称。"));
      return;
    }
    savingTimeConfig.set(true);
    try {
      const cfg = store.catalog.workspaceConfig();
      await store.catalog.saveWorkspaceConfig({
        timezone: trimmedTz,
        week_start: weekStartDraft(),
        default_token_budget: cfg?.configured_default_token_budget ?? buildDefaultTokenBudgetPayload(),
        kv_cache: cfg?.configured_kv_cache ?? undefined,
      });
    } catch (err) {
      timeConfigError.set(err instanceof Error ? err.message : String(err));
    } finally {
      savingTimeConfig.set(false);
    }
  };

  const handleSaveBudgetConfig = async () => {
    if (savingBudgetConfig()) return;
    budgetConfigError.set(null);
    const payload = buildDefaultTokenBudgetPayload();
    if (payload.enabled && payload.max_tokens === null && payload.max_run_tokens === null) {
      budgetConfigError.set(
        L(
          "Specify max tokens and/or per-run cap, or disable the default budget.",
          "启用工作区默认熔断时，请至少填写窗口上限或单次运行上限。",
        ),
      );
      return;
    }
    savingBudgetConfig.set(true);
    try {
      const cfg = store.catalog.workspaceConfig();
      await store.catalog.saveWorkspaceConfig({
        timezone: cfg?.configured_timezone ?? cfg?.timezone ?? (tzDraft().trim() || null),
        week_start: (cfg?.configured_week_start as WeekStart | undefined) ?? weekStartDraft(),
        default_token_budget: payload,
        kv_cache: cfg?.configured_kv_cache ?? undefined,
      });
    } catch (err) {
      budgetConfigError.set(err instanceof Error ? err.message : String(err));
    } finally {
      savingBudgetConfig.set(false);
    }
  };

  const handleAddManualWorkspace = async () => {
    const p = manualPath().trim();
    if (!p) return;
    try {
      await store.workspaces.registerPath(p);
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
      await store.workspaces.remove(id);
    }
  };

  const openRenameDialog = (ws: WorkspaceRecord) => {
    renamingWs.set(ws);
    renameDraft.set(ws.name);
    renameError.set(null);
  };

  const closeRenameDialog = () => {
    if (renaming()) return;
    renamingWs.set(null);
    renameError.set(null);
  };

  const handleConfirmRename = async () => {
    const target = renamingWs();
    if (!target || renaming()) return;
    const trimmed = renameDraft().trim();
    if (!trimmed) {
      renameError.set(L("Workspace name cannot be empty.", "工作区名称不能为空。"));
      return;
    }
    if (trimmed === target.name) {
      renamingWs.set(null);
      renameError.set(null);
      return;
    }
    renaming.set(true);
    renameError.set(null);
    try {
      await store.workspaces.rename(target.id, trimmed);
      renamingWs.set(null);
    } catch (err) {
      renameError.set(err instanceof Error ? err.message : String(err));
    } finally {
      renaming.set(false);
    }
  };

  return (
    <View style={{ gap: 28 }}>
      <SettingsGroup
        title={L("Workspaces", "工作区")}
        hint={L(
          "Each workspace holds workflows/*.md, config/tools.yaml, config/models.yaml, and logs/.",
          "每个工作区包含 workflows/*.md、config/tools.yaml、config/models.yaml 与运行日志 logs/。",
        )}
      >
        <Each of={store.workspaces.items()} key={(w) => w.id}>
          {(ws, idx) => (
            <SettingsItem first={idx() === 0}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                      {ws().name}
                    </Text>
                    <If when={ws().id === store.workspaces.activeWorkspaceId()}>
                      <Badge size="sm" label={L("active", "当前使用")} variant="info" />
                    </If>
                  </View>
                  <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint, numberOfLines: 1 }}>
                    {ws().path}
                  </Text>
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <If when={ws().id !== store.workspaces.activeWorkspaceId()}>
                    <Button
                      size="sm"
                      variant="ghost"
                      label={L("Use", "切换")}
                      onPress={() => void store.workspaces.select(ws().id)}
                    />
                  </If>
                  <If when={desktopAvailable}>
                    <Button
                      size="sm"
                      variant="ghost"
                      icon="folder"
                      label={L("Reveal", "打开目录")}
                      testID={`ws-reveal-btn-${ws().id}`}
                      onPress={() => void revealLocalPath(ws().path)}
                    />
                  </If>
                  <Button
                    size="sm"
                    variant="ghost"
                    label={L("Rename", "重命名")}
                    testID={`ws-rename-btn-${ws().id}`}
                    onPress={() => openRenameDialog(ws())}
                  />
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

      <SettingsGroup
        testID="workspace-time-settings"
        title={L("Workspace Time & Calendar", "工作区时区与周起始日")}
        hint={L(
          "Sets default IANA timezone and week_start in config/workspace.yaml for relative dates and workflows.",
          "配置 config/workspace.yaml 中的默认 IANA 时区与每周起始日（周一/周日），供日期库与工作流使用。",
        )}
      >
        <SettingsItem first>
          <View style={{ gap: 12 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "flex-end",
                justifyContent: "space-between",
                gap: 12,
                flexWrap: "wrap",
              }}
            >
              <View style={{ flex: 1, minWidth: 220, maxWidth: 360 }}>
                <Field label={L("IANA Timezone", "时区 (IANA)")}>
                  <ComboboxField
                    freeText
                    cleanable
                    monospace
                    testID="ws-timezone-combobox"
                    inputTestID="ws-timezone-input"
                    value={tzDraft()}
                    items={timezoneSelectItems()}
                    placeholder="Asia/Shanghai"
                    onChange={(val) => tzDraft.set(val)}
                  />
                </Field>
              </View>

              <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12, flexWrap: "wrap" }}>
                <Field label={L("Week starts on", "每周第一天")}>
                  <Segmented
                    size="small"
                    value={weekStartDraft()}
                    options={[
                      { value: "monday", label: L("Monday", "周一"), testID: "ws-week-start-monday" },
                      { value: "sunday", label: L("Sunday", "周日"), testID: "ws-week-start-sunday" },
                    ]}
                    onChange={(v) => weekStartDraft.set(v)}
                  />
                </Field>
                <Button
                  size="sm"
                  variant="primary"
                  icon="save"
                  label={L("Save Time Settings", "保存时区设置")}
                  loading={savingTimeConfig()}
                  testID="ws-time-save-btn"
                  onPress={() => void handleSaveTimeConfig()}
                />
              </View>
            </View>

            <If when={Boolean(timeConfigError())}>
              <Text testID="ws-time-error" style={{ fontSize: 12.5, color: colors.danger }}>
                {timeConfigError()!}
              </Text>
            </If>
          </View>
        </SettingsItem>
      </SettingsGroup>

      <SettingsGroup
        testID="workspace-budget-settings"
        title={L("Default Token Budget", "工作区默认 Token 熔断预算")}
        hint={L(
          "Fallback token guardrail in config/workspace.yaml for workflows without explicit token_budget. Individual workflows can override or disable it.",
          "为未单独声明 token_budget 的工作流设置工作区级安全兜底阈值（保存于 config/workspace.yaml）；单个工作流仍可覆盖或显式关闭。",
        )}
      >
        <SettingsItem first>
          <View style={{ gap: 12 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
              }}
            >
              <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                {L("Enable fallback token guardrail", "启用工作区默认 Token 熔断")}
              </Text>
              <Switch
                testID="ws-budget-enabled-switch"
                label={L("Enable fallback token guardrail", "启用工作区默认 Token 熔断")}
                checked={budgetEnabled()}
                onChange={(checked) => budgetEnabled.set(checked)}
              />
            </View>

            <View
              style={{
                padding: 12,
                borderRadius: corner.item,
                borderCurve: "continuous",
                backgroundColor: colors.inset,
                gap: 10,
              }}
            >
              <ToggleChipGroup>
                <Each of={[...TOKEN_WINDOW_PRESETS]} key={(p) => p}>
                  {(preset) => (
                    <ToggleChip
                      label={preset()}
                      pressed={budgetWindow().trim() === preset()}
                      onChange={() => budgetWindow.set(preset())}
                    />
                  )}
                </Each>
              </ToggleChipGroup>

              <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                <View style={{ flex: 1, minWidth: 140 }}>
                  <Field
                    label={L("Time window", "统计时间窗口")}
                    description={L("e.g. 10m, 1h, 24h, 7d", "如 10m、1h、24h、7d")}
                  >
                    <Input
                      testID="ws-budget-window-input"
                      value={budgetWindow()}
                      placeholder="1h"
                      onChange={(val) => budgetWindow.set(val)}
                    />
                  </Field>
                </View>
                <View style={{ flex: 1, minWidth: 160 }}>
                  <Field
                    label={L("Max tokens (window)", "默认窗口上限")}
                    description={L("Default 2,000,000", "默认 2,000,000")}
                  >
                    <NumberField
                      allowEmpty
                      testID="ws-budget-max-tokens-input"
                      value={budgetMaxTokens()}
                      min={1}
                      step={10000}
                      width={150}
                      placeholder="2000000"
                      onChange={(val) =>
                        budgetMaxTokens.set(val !== null && val > 0 ? Math.round(val) : null)
                      }
                    />
                  </Field>
                </View>
                <View style={{ flex: 1, minWidth: 160 }}>
                  <Field
                    label={L("Max tokens (per run)", "默认单次运行上限")}
                    description={L("Default 300,000", "默认 300,000")}
                  >
                    <NumberField
                      allowEmpty
                      testID="ws-budget-max-run-tokens-input"
                      value={budgetMaxRunTokens()}
                      min={1}
                      step={10000}
                      width={150}
                      placeholder="300000"
                      onChange={(val) =>
                        budgetMaxRunTokens.set(val !== null && val > 0 ? Math.round(val) : null)
                      }
                    />
                  </Field>
                </View>
              </View>
            </View>

            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <Text style={{ fontSize: 12, color: colors.muted, flex: 1, minWidth: 200 }}>
                {L(
                  "Applies only to workflows that do not declare their own `token_budget`.",
                  "仅对未单独声明 `token_budget` 的工作流生效；纯工具无 LLM 工作流消耗为 0 不会触发。",
                )}
              </Text>
              <Button
                size="sm"
                variant="primary"
                icon="save"
                label={L("Save Budget Settings", "保存默认预算")}
                loading={savingBudgetConfig()}
                testID="ws-budget-save-btn"
                onPress={() => void handleSaveBudgetConfig()}
              />
            </View>

            <If when={Boolean(budgetConfigError())}>
              <Text testID="ws-budget-error" style={{ fontSize: 12.5, color: colors.danger }}>
                {budgetConfigError()!}
              </Text>
            </If>
          </View>
        </SettingsItem>
      </SettingsGroup>

      <WorkspaceKvCacheCard />

      <ActorGroupsCard />

      <SettingsGroup title={L("Add or create workspace", "新建或添加工作区")}>
        <SettingsItem first>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
              <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                {L("Create a new workspace", "创建新工作区")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Create a blank or starter-seeded workspace directory automatically.",
                  "输入名称即可自动创建空白工作区或含示例模板的工作区目录。",
                )}
              </Text>
            </View>
            <Button
              testID="settings-new-workspace-btn"
              size="md"
              variant="primary"
              icon="plus"
              label={L("New workspace…", "新建工作区…")}
              onPress={() => store.shell.setNewWorkspaceModalOpen(true)}
            />
          </View>
        </SettingsItem>
        <SettingsItem>
          <View style={{ gap: 8 }}>
            <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
              {L("Or open an existing workspace folder", "或关联已有工作区文件夹")}
            </Text>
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
                onPress={() => void store.workspaces.pickAndAdd()}
              />
            </View>
          </View>
        </SettingsItem>
      </SettingsGroup>

      <ModalDialog
        open={Boolean(renamingWs())}
        title={L("Rename Workspace", "重命名工作区")}
        description={L(
          "Updates the display name only; workspace ID and folder path stay unchanged.",
          "仅修改工作区显示名称，不会改变工作区 ID、磁盘路径或现有工作流。",
        )}
        onOpenChange={(open) => {
          if (!open) closeRenameDialog();
        }}
      >
        <View style={{ gap: 14 }}>
          <Field
            label={L("Workspace Name", "工作区名称")}
            required
            error={renameError() ?? undefined}
          >
            <Input
              testID="ws-rename-input"
              value={renameDraft()}
              placeholder={L("Enter workspace name", "输入工作区名称")}
              onChange={(val) => {
                renameDraft.set(val);
                if (renameError()) renameError.set(null);
              }}
              onSubmit={() => void handleConfirmRename()}
            />
          </Field>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              disabled={renaming()}
              testID="ws-rename-cancel-btn"
              onPress={closeRenameDialog}
            />
            <Button
              variant="primary"
              label={L("Save", "保存")}
              loading={renaming()}
              disabled={!renameDraft().trim()}
              testID="ws-rename-confirm-btn"
              onPress={() => void handleConfirmRename()}
            />
          </View>
        </View>
      </ModalDialog>
    </View>
  );
}

export function SecretsSettingsTab(props: {
  onOpenSecretModal: (key: string, remark?: string, isSet?: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const handleRemoveSecret = async (sec: { key: string; referenced_by: string[] }) => {
    const matchingModels = store.catalog.models()
      .filter((m) => Boolean(m.api_key && m.api_key.includes(sec.key)))
      .map((m) => m.name);
    const refs =
      matchingModels.length > 0
        ? sec.referenced_by.map((r) =>
            r === "config/models.yaml" ? `${r} (${matchingModels.join(", ")})` : r,
          )
        : sec.referenced_by;
    const confirmed = await confirmDestructiveAction({
      title: L(`Remove secret "${sec.key}"?`, `移除凭据“${sec.key}”？`),
      description:
        refs.length > 0
          ? L(
              `Removes "${sec.key}" from the system keychain. Referenced by: ${refs.join(", ")} — dependent items may fail to authenticate until a replacement secret is provided.`,
              `将从系统安全凭据库移除“${sec.key}”。当前被以下配置引用：${refs.join("、")}，移除后相关连接或模型将无法鉴权。`,
            )
          : L(
              `Removes "${sec.key}" from the system keychain immediately.`,
              `将从系统安全凭据库中移除“${sec.key}”，并立即生效。`,
            ),
      confirmLabel: L("Remove", "移除"),
    });
    if (!confirmed) return;
    await store.catalog.removeSecret(sec.key);
  };

  return (
    <SettingsGroup
      title={L("Secrets & Keychain", "凭据与钥匙串")}
      hint={L(
        "Resolved in order: Process Env → .env.local → SecretStore.",
        "读取优先级：进程环境变量 → .env.local → 系统安全凭据库。",
      )}
    >
      <>
        <Each of={store.catalog.secrets()} key={(s) => s.key}>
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
                  <If when={Boolean(sec().remark)}>
                    <Text style={{ fontSize: 13, color: colors.muted }}>
                      {sec().remark}
                    </Text>
                  </If>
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
                  testID={`secret-set-btn-${sec().key}`}
                  label={L("Set…", "设置…")}
                  onPress={() => props.onOpenSecretModal(sec().key, sec().remark ?? "", sec().is_set)}
                />
                <If when={sec().source === "keychain"}>
                  <Button
                    size="sm"
                    variant="ghost"
                    tone="danger"
                    testID={`secret-remove-btn-${sec().key}`}
                    label={L("Remove", "移除")}
                    onPress={() => void handleRemoveSecret(sec())}
                  />
                </If>
              </View>
            </SettingsItem>
          )}
        </Each>
        <SettingsItem first={store.catalog.secrets().length === 0}>
          <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
            <Button
              size="sm"
              variant="outline"
              icon="plus"
              testID="add-secret-btn"
              label={L("Add secret…", "添加凭据…")}
              onPress={() => props.onOpenSecretModal("", "", false)}
            />
          </View>
        </SettingsItem>
      </>
    </SettingsGroup>
  );
}
