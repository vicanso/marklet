import { effect, signal, Text, untracked, View } from "nsh";
import { formatNetworkReasonLabel } from "../../components/NetworkEditorDialog";
import { SecretRefInput } from "../../components/SecretRefInput";
import { L } from "../../lib/i18n";
import {
  getEditorFontSize,
  getGlobalWebSearchPrefs,
  updateWebSearchPrefs,
  type WebSearchProviderPref,
} from "../../lib/preferences";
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
  Field,
  IconButton,
  Indicator,
  Input,
  mono,
  NumberField,
  pushToast,
  Segmented,
  SelectField,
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
  const wsProvider = signal<string>(getGlobalWebSearchPrefs().provider || "disabled");
  const wsApiKey = signal(getGlobalWebSearchPrefs().apiKey);
  const wsBaseUrl = signal(getGlobalWebSearchPrefs().baseUrl);
  const wsMaxResults = signal(getGlobalWebSearchPrefs().maxResults || 5);
  const savingWebSearch = signal(false);

  let lastHydratedWsKey = JSON.stringify(getGlobalWebSearchPrefs());
  effect(() => {
    const g = getGlobalWebSearchPrefs();
    const key = JSON.stringify(g);
    if (key === lastHydratedWsKey) return;
    lastHydratedWsKey = key;
    untracked(() => {
      wsProvider.set(g.provider || "disabled");
      wsApiKey.set(g.apiKey);
      wsBaseUrl.set(g.baseUrl);
      wsMaxResults.set(g.maxResults || 5);
    });
  });

  const isSecretRef = (raw: string): boolean => {
    const t = raw.trim();
    return t.startsWith("env:") || (t.includes("${") && t.includes("}"));
  };

  const handleSaveWebSearch = async () => {
    const rawProv = wsProvider();
    const provider: WebSearchProviderPref =
      rawProv === "tavily" || rawProv === "brave" || rawProv === "serper" || rawProv === "searxng"
        ? rawProv
        : "";
    const apiKey = wsApiKey().trim();
    const baseUrl = wsBaseUrl().trim().replace(/\/+$/, "");
    const maxResults = Math.min(10, Math.max(1, Math.round(wsMaxResults() || 5)));

    if (apiKey && !isSecretRef(apiKey)) {
      pushToast({
        title: L("Use a secret reference", "请使用凭据引用语法"),
        description: L(
          "API Key must reference a Secret such as ${TAVILY_API_KEY}, not plaintext.",
          "API Key 必须使用凭据引用（例如 ${TAVILY_API_KEY}），不可填写明文密钥。",
        ),
        tone: "danger",
      });
      return;
    }
    if ((provider === "tavily" || provider === "brave" || provider === "serper") && !apiKey) {
      pushToast({
        title: L("API Key required", "需要配置 API Key 凭据"),
        description: L(
          `Provider "${provider}" requires an API key reference such as \${TAVILY_API_KEY}.`,
          `搜索后端「${provider}」需要配置 API Key 凭据引用（如 \${TAVILY_API_KEY}）。`,
        ),
        tone: "danger",
      });
      return;
    }
    if (provider === "searxng" && !/^https?:\/\//i.test(baseUrl)) {
      pushToast({
        title: L("Base URL required", "需要配置 SearXNG 地址"),
        description: L(
          "SearXNG requires an http:// or https:// base URL (e.g. http://127.0.0.1:8080).",
          "SearXNG 需要以 http:// 或 https:// 开头的基础地址（如 http://127.0.0.1:8080）。",
        ),
        tone: "danger",
      });
      return;
    }
    if (baseUrl && !/^https?:\/\//i.test(baseUrl)) {
      pushToast({
        title: L("Invalid Base URL", "Base URL 格式无效"),
        description: L("Base URL must start with http:// or https://.", "Base URL 必须以 http:// 或 https:// 开头。"),
        tone: "danger",
      });
      return;
    }

    savingWebSearch.set(true);
    try {
      await updateWebSearchPrefs({
        provider,
        apiKey,
        baseUrl,
        maxResults,
      });
      lastHydratedWsKey = JSON.stringify(getGlobalWebSearchPrefs());
      pushToast({
        title: L("Web search settings saved", "已保存网页搜索配置"),
        tone: "success",
      });
    } finally {
      savingWebSearch.set(false);
    }
  };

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
            testID="web-search-settings-group"
            title={L("Web search (builtin.web_search)", "网页搜索 (builtin.web_search)")}
            hint={L(
              "Default backend and credentials for builtin.web_search; per-workspace overrides can be set in config/workspace.yaml.",
              "配置 builtin.web_search 的全局默认搜索服务与凭据；单个工作区可在 config/workspace.yaml 中覆盖。",
            )}
          >
            <SettingsItem first>
              <View style={{ gap: 12 }}>
                <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap", alignItems: "flex-end" }}>
                  <View style={{ flex: 1, minWidth: 180 }}>
                    <Field label={L("Search provider", "搜索提供商")}>
                      <SelectField
                        testID="web-search-provider-select"
                        value={wsProvider()}
                        items={[
                          { value: "disabled", title: L("Disabled", "未启用") },
                          { value: "tavily", title: "Tavily" },
                          { value: "brave", title: "Brave Search" },
                          { value: "serper", title: "Serper (Google)" },
                          { value: "searxng", title: "SearXNG (Self-hosted)" },
                        ]}
                        onChange={(val) => wsProvider.set(val || "disabled")}
                      />
                    </Field>
                  </View>
                  <View style={{ width: 136 }}>
                    <Field label={L("Max results", "默认返回条数")}>
                      <NumberField
                        testID="web-search-max-results-input"
                        value={wsMaxResults()}
                        min={1}
                        max={10}
                        step={1}
                        width={136}
                        onChange={(val) => wsMaxResults.set(val)}
                      />
                    </Field>
                  </View>
                </View>

                <If when={wsProvider() !== "disabled"}>
                  <View style={{ gap: 10 }}>
                    <Field
                      label={
                        wsProvider() === "searxng"
                          ? L("Bearer token secret (optional)", "Bearer 凭据引用（可选）")
                          : L("API Key secret reference", "API Key 凭据引用")
                      }
                      required={wsProvider() !== "searxng"}
                      description={L(
                        "Store keys in Secrets and reference them as ${SECRET_NAME}.",
                        "请先在「凭据」页保存密钥，再使用 ${SECRET_NAME} 引用。",
                      )}
                    >
                      <SecretRefInput
                        testID="web-search-api-key-input"
                        value={wsApiKey()}
                        placeholder={
                          wsProvider() === "brave"
                            ? "${BRAVE_API_KEY}"
                            : wsProvider() === "serper"
                              ? "${SERPER_API_KEY}"
                              : "${TAVILY_API_KEY}"
                        }
                        onChange={(val) => wsApiKey.set(val)}
                      />
                    </Field>

                    <Field
                      label={
                        wsProvider() === "searxng"
                          ? L("SearXNG Base URL", "SearXNG 服务地址")
                          : L("Custom endpoint URL (optional)", "自定义端点地址（可选）")
                      }
                      required={wsProvider() === "searxng"}
                    >
                      <Input
                        testID="web-search-base-url-input"
                        value={wsBaseUrl()}
                        placeholder={
                          wsProvider() === "searxng"
                            ? "http://127.0.0.1:8080"
                            : "https://..."
                        }
                        onChange={(val) => wsBaseUrl.set(val)}
                      />
                    </Field>
                  </View>
                </If>

                <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
                  <Button
                    size="sm"
                    variant="primary"
                    icon="save"
                    label={L("Save web search", "保存搜索配置")}
                    loading={savingWebSearch()}
                    testID="save-web-search-btn"
                    onPress={() => void handleSaveWebSearch()}
                  />
                </View>
              </View>
            </SettingsItem>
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
