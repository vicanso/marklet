import { effect, signal, Text, View } from "nsh";
import { L, localizeSecretSource } from "../../lib/i18n";
import {
  getActiveWorkspaceId,
  getSecrets,
  getWorkspaceConfig,
  getWorkspaces,
  pickAndAddWorkspace,
  registerWorkspacePath,
  removeSecret,
  removeWorkspace,
  saveWorkspaceConfig,
  selectWorkspace,
} from "../../store/appStore";
import type { WeekStart } from "../../store/types";
import {
  Badge,
  Button,
  colors,
  confirmDestructiveAction,
  Field,
  Indicator,
  Input,
  mono,
  pushToast,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
} from "../../ui";
import { ActorGroupsCard } from "./ActorGroupsCard";

const COMMON_TIMEZONES = [
  "UTC",
  "America/New_York",
  "America/Chicago",
  "America/Los_Angeles",
  "Europe/London",
  "Europe/Berlin",
  "Asia/Shanghai",
  "Asia/Tokyo",
  "Asia/Singapore",
  "Australia/Sydney",
];

export function WorkspacesSettingsTab() {
  const manualPath = signal("");
  const tzDraft = signal("UTC");
  const weekStartDraft = signal<WeekStart>("monday");
  const savingTimeConfig = signal(false);
  const timeConfigError = signal<string | null>(null);

  effect(() => {
    const cfg = getWorkspaceConfig();
    if (!cfg) return;
    tzDraft.set(cfg.configured_timezone ?? cfg.timezone ?? "UTC");
    weekStartDraft.set(cfg.week_start === "sunday" ? "sunday" : "monday");
  });

  const timezoneSelectItems = () => {
    const cur = tzDraft().trim();
    const set = new Set(COMMON_TIMEZONES);
    if (cur && !set.has(cur)) set.add(cur);
    return Array.from(set).map((tz) => ({ value: tz, title: tz }));
  };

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
      await saveWorkspaceConfig({
        timezone: trimmedTz,
        week_start: weekStartDraft(),
      });
    } catch (err) {
      timeConfigError.set(err instanceof Error ? err.message : String(err));
    } finally {
      savingTimeConfig.set(false);
    }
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

  return (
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
            <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap", alignItems: "flex-end" }}>
              <View style={{ flex: 1, minWidth: 200 }}>
                <Field label={L("Quick select IANA timezone", "常用时区")}>
                  <SelectField
                    testID="ws-timezone-preset-select"
                    value={tzDraft().trim() || null}
                    items={timezoneSelectItems()}
                    onChange={(val) => {
                      if (val) tzDraft.set(val);
                    }}
                  />
                </Field>
              </View>
              <View style={{ flex: 1, minWidth: 200 }}>
                <Field label={L("Custom IANA timezone", "时区标识符 (IANA)")}>
                  <Input
                    testID="ws-timezone-input"
                    value={tzDraft()}
                    placeholder="Asia/Shanghai"
                    onChange={(val) => tzDraft.set(val)}
                  />
                </Field>
              </View>
            </View>

            <View style={{ flexDirection: "row", alignItems: "flex-end", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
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

            <If when={Boolean(timeConfigError())}>
              <Text testID="ws-time-error" style={{ fontSize: 12.5, color: colors.danger }}>
                {timeConfigError()!}
              </Text>
            </If>
          </View>
        </SettingsItem>
      </SettingsGroup>

      <ActorGroupsCard />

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
  );
}

export function SecretsSettingsTab(props: { onOpenSecretModal: (key: string) => void }) {
  return (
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
                  onPress={() => props.onOpenSecretModal(sec().key)}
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
              onPress={() => props.onOpenSecretModal("")}
            />
          </View>
        </SettingsItem>
      </>
    </SettingsGroup>
  );
}
