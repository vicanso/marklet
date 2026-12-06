import { signal, Text, View } from "nsh";
import { formatNetworkReasonLabel } from "../../components/NetworkEditorDialog";
import { L } from "../../lib/i18n";
import { getEditorFontSize } from "../../lib/preferences";
import {
  deleteNetworkProfile,
  getNetworksOverview,
  getNetworksYamlDraft,
  refreshNetworks,
  saveNetworksYaml,
  setNetworksYamlDraft,
  testNetworkProfile,
} from "../../store/appStore";
import type { NetworkProfileOverviewItem } from "../../store/types";
import {
  Badge,
  Button,
  CodeEditor,
  colors,
  confirmDestructiveAction,
  IconButton,
  Indicator,
  mono,
  pushToast,
  Segmented,
  SettingsGroup,
  SettingsItem,
} from "../../ui";

export function NetworksSettingsTab(props: {
  onNewNetwork: () => void;
  onEditNetwork: (item: NetworkProfileOverviewItem) => void;
}) {
  const viewMode = signal<"list" | "yaml">("list");
  const savingYaml = signal(false);
  const refreshing = signal(false);
  const testingName = signal<string | null>(null);

  const profiles = () => getNetworksOverview()?.networks ?? [];
  const interfaces = () => getNetworksOverview()?.interfaces ?? [];
  const configPath = () => getNetworksOverview()?.path ?? "~/.marklet/config/networks.yaml";

  const handleRefreshAll = async () => {
    refreshing.set(true);
    try {
      await refreshNetworks();
    } finally {
      refreshing.set(false);
    }
  };

  const handleTestOne = async (name: string) => {
    testingName.set(name);
    try {
      await testNetworkProfile({ name });
    } catch (err) {
      pushToast({
        title: L(`Failed to test network "${name}"`, `检测网络“${name}”失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      testingName.set(null);
    }
  };

  const handleDelete = async (name: string) => {
    const confirmed = await confirmDestructiveAction({
      title: L(`Delete network "${name}"?`, `删除网络档案“${name}”？`),
      description: L(
        "Removes this profile from global config/networks.yaml. Any workflow still referencing it will stop firing until reconfigured.",
        "将从全局 config/networks.yaml 移除该档案；仍引用该名称的定时工作流将保持等待状态直到重新配置。",
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    try {
      await deleteNetworkProfile(name);
    } catch (err) {
      pushToast({
        title: L(`Failed to delete "${name}"`, `删除网络档案“${name}”失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleSaveYaml = async () => {
    savingYaml.set(true);
    try {
      await saveNetworksYaml(getNetworksYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid networks.yaml", "networks.yaml 格式无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingYaml.set(false);
    }
  };

  return (
    <View style={{ gap: 20 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <Segmented
          size="small"
          value={viewMode()}
          options={[
            { value: "list", label: L("Profiles", "网络档案"), testID: "networks-view-list" },
            { value: "yaml", label: "networks.yaml", testID: "networks-view-yaml" },
          ]}
          onChange={(v) => viewMode.set(v)}
        />
        <If
          when={viewMode() === "list"}
          else={
            <Button
              size="sm"
              variant="primary"
              icon="save"
              label={L("Save networks.yaml", "保存 networks.yaml")}
              loading={savingYaml()}
              testID="save-networks-yaml-btn"
              onPress={() => void handleSaveYaml()}
            />
          }
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              size="sm"
              variant="ghost"
              icon="refresh"
              label={L("Re-check", "立即检测")}
              loading={refreshing()}
              testID="refresh-networks-btn"
              onPress={() => void handleRefreshAll()}
            />
            <Button
              size="sm"
              variant="primary"
              icon="plus"
              label={L("Add network", "添加网络")}
              testID="add-network-btn"
              onPress={props.onNewNetwork}
            />
          </View>
        </If>
      </View>

      <If
        when={viewMode() === "list"}
        else={
          <SettingsGroup
            title="networks.yaml"
            hint={L(
              `Machine-local file at ${configPath()}. Shared by all workspaces.`,
              `本机全局配置文件（${configPath()}），所有工作区共享。`,
            )}
          >
            <>
              <SettingsItem first style={{ paddingHorizontal: 0, paddingVertical: 0 }}>
                <CodeEditor
                  testID="networks-yaml-editor"
                  value={getNetworksYamlDraft()}
                  language="yaml"
                  fontSize={getEditorFontSize()}
                  minHeight={320}
                  onChange={(val) => setNetworksYamlDraft(val)}
                />
              </SettingsItem>
              <SettingsItem>
                <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                  <Button
                    size="sm"
                    variant="primary"
                    icon="save"
                    label={L("Save networks.yaml", "保存 networks.yaml")}
                    loading={savingYaml()}
                    onPress={() => void handleSaveYaml()}
                  />
                </View>
              </SettingsItem>
            </>
          </SettingsGroup>
        }
      >
        <>
          <SettingsGroup
            title={L("Global network profiles", "全局网络档案")}
            hint={L(
              `Saved once in ${configPath()}; reference a profile name in any workspace Schedule without committing internal IPs to Git.`,
              `统一保存在本机 ${configPath()}；任何工作区的定时任务都可直接按名称选择（不入库 Git）。`,
            )}
          >
            <>
              <If when={profiles().length === 0}>
                <SettingsItem first>
                  <Text style={{ fontSize: 13.5, color: colors.faint }}>
                    {L(
                      "No network profiles configured yet. Add one (e.g. office) to restrict scheduled runs to company networks.",
                      "暂未配置网络档案。添加如 office 后，可让指定的定时工作流仅在公司网络时自动运行。",
                    )}
                  </Text>
                </SettingsItem>
              </If>
              <Each of={profiles()} key={(n) => n.name}>
                {(net, idx) => (
                  <SettingsItem first={idx() === 0} testID={`network-item-${net().name}`}>
                    <View style={{ gap: 6 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        <Indicator status={net().status.matched ? "done" : "idle"} />
                        <Text
                          style={{
                            fontFamily: mono,
                            fontSize: 14,
                            fontWeight: "600",
                            color: colors.text,
                          }}
                        >
                          {net().name}
                        </Text>
                        <If when={Boolean(net().label)}>
                          <Text style={{ fontSize: 13, color: colors.muted }}>{net().label!}</Text>
                        </If>
                        <Badge
                          size="sm"
                          variant={net().status.matched ? "info" : "neutral"}
                          label={
                            net().status.matched
                              ? L("Matched", "当前命中")
                              : L("Not matched", "当前未命中")
                          }
                        />
                        <If when={net().exclude_vpn}>
                          <Badge size="sm" variant="neutral" label={L("Exclude VPN", "排除 VPN")} />
                        </If>
                        <View style={{ flex: 1 }} />
                        <Button
                          size="sm"
                          variant="ghost"
                          label={L("Test", "检测")}
                          loading={testingName() === net().name}
                          testID={`test-network-${net().name}`}
                          onPress={() => void handleTestOne(net().name)}
                        />
                        <IconButton
                          icon="edit"
                          size="sm"
                          label={L("Edit network", "编辑网络")}
                          testID={`edit-network-${net().name}`}
                          onPress={() => props.onEditNetwork(net())}
                        />
                        <IconButton
                          icon="trash"
                          size="sm"
                          label={L("Delete network", "删除网络")}
                          testID={`delete-network-${net().name}`}
                          onPress={() => void handleDelete(net().name)}
                        />
                      </View>

                      <If when={net().cidrs.length > 0}>
                        <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                          {`CIDRs: ${net().cidrs.join(", ")}`}
                        </Text>
                      </If>
                      <If when={net().probes.length > 0}>
                        <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                          {`Probes: ${net().probes.join(", ")}`}
                        </Text>
                      </If>

                      <Text style={{ fontSize: 12, color: colors.faint }}>
                        {net().status.matched_ip
                          ? L(
                              `${formatNetworkReasonLabel(net().status.reason)} (${net().status.matched_interface ?? ""} · ${net().status.matched_ip}, ${net().status.duration_ms}ms)`,
                              `${formatNetworkReasonLabel(net().status.reason)}（${net().status.matched_interface ?? ""} · ${net().status.matched_ip}，${net().status.duration_ms}ms）`,
                            )
                          : `${formatNetworkReasonLabel(net().status.reason)} (${net().status.duration_ms}ms)`}
                      </Text>

                      <If when={net().referenced_by.length > 0}>
                        <Text style={{ fontSize: 12, color: colors.faint }}>
                          {L(
                            `Used by schedules: ${net().referenced_by.join(", ")}`,
                            `被定时工作流引用：${net().referenced_by.join("、")}`,
                          )}
                        </Text>
                      </If>
                    </View>
                  </SettingsItem>
                )}
              </Each>
            </>
          </SettingsGroup>

          <SettingsGroup
            title={L("Active local interfaces", "本机当前活跃网卡 IP")}
            hint={L(
              "Live snapshot from this machine to help author CIDR rules.",
              "供配置 CIDR 网段时参考（自动过滤回环与链路本地地址）。",
            )}
          >
            <If
              when={interfaces().length > 0}
              else={
                <SettingsItem first>
                  <Text style={{ fontSize: 13, color: colors.faint }}>
                    {L("No non-loopback network interfaces detected.", "暂未检测到非回环活跃网卡。")}
                  </Text>
                </SettingsItem>
              }
            >
              <Each of={interfaces()} key={(i) => `${i.name}:${i.ip}`}>
                {(iface, idx) => (
                  <SettingsItem first={idx() === 0}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Text style={{ fontFamily: mono, fontSize: 13, fontWeight: "500", color: colors.text }}>
                        {iface().name}
                      </Text>
                      <Text style={{ fontFamily: mono, fontSize: 13, color: colors.muted, flex: 1 }}>
                        {iface().ip}
                      </Text>
                      <If when={iface().is_vpn}>
                        <Badge size="sm" variant="warn" label="VPN" />
                      </If>
                    </View>
                  </SettingsItem>
                )}
              </Each>
            </If>
          </SettingsGroup>
        </>
      </If>
    </View>
  );
}
