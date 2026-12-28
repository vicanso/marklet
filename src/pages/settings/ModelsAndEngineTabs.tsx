import { Clipboard, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatProviderLabel } from "../../lib/modelI18n";
import {
  getEditorFontSize,
  getPreferencesFilePath,
  getRetentionPolicy,
  updateRetentionPolicy,
} from "../../lib/preferences";
import { formatBytes, formatIntComma } from "../../lib/statusFormat";
import { formatDuration } from "../../lib/time";
import { extractModelSecretKey } from "../../lib/workflowSerializer";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { ModelConfig } from "../../store/types";
import {
  AdvancedSection,
  Badge,
  Button,
  CodeBlock,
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
  Switch,
  tracking,
} from "../../ui";
import { GlobalKvCacheCard } from "../../components/KvCacheSettingsCard";
import { SandboxNetworkCard } from "../tools/SandboxNetworkCard";

export function ModelsSettingsTab(props: {
  onNewModel: () => void;
  onEditModel: (model: ModelConfig) => void;
}) {
  const store = useWorkbenchStore();
  const modelsView = signal<"list" | "yaml">("list");
  const savingModels = signal(false);
  const modelTests = signal<Record<string, { ok: boolean; message: string }>>({});
  const testingModel = signal<string | null>(null);

  const resolveSecretVar = (apiKey?: string | null): string | null => {
    const viaSerializer = extractModelSecretKey(apiKey);
    if (viaSerializer) return viaSerializer;
    const trimmed = apiKey?.trim();
    if (!trimmed) return null;
    const braceMatch = trimmed.match(/^\{\{\s*secret\.([A-Za-z0-9_]+)\s*\}\}$/);
    if (braceMatch) return braceMatch[1];
    if (/^[A-Z][A-Z0-9_]*$/.test(trimmed)) return trimmed;
    return null;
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
    const varName = resolveSecretVar(keyRef);
    if (varName) {
      const sec = store.catalog.secrets().find((s) => s.key === varName);
      if (sec?.is_set) {
        return { ready: true, label: L("Ready", "已就绪") };
      }
      return { ready: false, label: L("Missing key", "缺少密钥") };
    }
    return { ready: true, label: L("Ready", "已就绪") };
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
      await store.catalog.deleteModel(name);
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
      const res = await store.catalog.testModelConnectivity(name);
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
      await store.catalog.saveModelsYaml(store.catalog.modelsYamlDraft());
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

  return (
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
            onPress={props.onNewModel}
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
                  value={store.catalog.modelsYamlDraft()}
                  language="yaml"
                  fontSize={getEditorFontSize()}
                  minHeight={340}
                  onChange={(val) => store.catalog.setModelsYamlDraft(val)}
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
            <If when={store.catalog.models().length === 0}>
              <SettingsItem first>
                <Text style={{ fontSize: 13.5, color: colors.faint }}>
                  {L("No models configured yet.", "尚未配置任何模型。")}
                </Text>
              </SettingsItem>
            </If>
            <Each of={store.catalog.models()} key={(m) => m.name}>
              {(model, idx) => {
                const probe = () => modelTests()[model().name];
                const readiness = () => modelKeyReadiness(model());
                return (
                  <SettingsItem first={idx() === 0} testID={`model-row-${model().name}`}>
                    <View style={{ gap: 6 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 12,
                        }}
                      >
                        <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              flexWrap: "wrap",
                              gap: 8,
                            }}
                          >
                            <Indicator status={readiness().ready ? "done" : "waiting"} />
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 14,
                                fontWeight: "500",
                                color: colors.text,
                              }}
                            >
                              {model().name}
                            </Text>
                            <If when={store.catalog.defaultModel() === model().name}>
                              <View testID={`default-model-badge-${model().name}`}>
                                <Badge size="sm" variant="info" label={L("Default", "默认")} />
                              </View>
                            </If>
                            <Badge
                              size="sm"
                              variant={model().kind === "embedding" ? "accent" : "neutral"}
                              label={
                                model().kind === "embedding"
                                  ? L("Embedding", "向量")
                                  : L("Chat", "对话")
                              }
                            />
                            <Badge
                              size="sm"
                              variant={readiness().ready ? "neutral" : "warn"}
                              label={readiness().label}
                            />
                            <If when={Boolean(probe())}>
                              <Badge
                                size="sm"
                                variant={probe()!.ok ? "info" : "danger"}
                                label={probe()!.ok ? L("Connected", "连通") : L("Failed", "失败")}
                              />
                            </If>
                          </View>

                          <View
                            testID={`model-meta-${model().name}`}
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              flexWrap: "wrap",
                              gap: 6,
                              paddingLeft: 16,
                            }}
                          >
                            <Text
                              style={{
                                fontSize: 12.5,
                                letterSpacing: tracking.meta,
                                color: colors.muted,
                              }}
                            >
                              {formatProviderLabel(model().provider)}
                            </Text>
                            <Text style={{ fontSize: 12.5, color: colors.faint }}>{"·"}</Text>
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 12.5,
                                color: colors.muted,
                                flexShrink: 1,
                                numberOfLines: 1,
                              }}
                            >
                              {model().model_id}
                            </Text>
                            <If when={Boolean(model().pricing)}>
                              <Text style={{ fontSize: 12.5, color: colors.faint }}>{"·"}</Text>
                              <Text
                                style={{
                                  fontSize: 12.5,
                                  letterSpacing: tracking.meta,
                                  color: colors.muted,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {`${model().pricing!.currency === "CNY" ? "¥" : "$"}${model().pricing!.input_per_1m}/${model().pricing!.output_per_1m}`}
                              </Text>
                            </If>
                          </View>
                        </View>

                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 6,
                            flexShrink: 0,
                          }}
                        >
                          <If when={store.catalog.defaultModel() !== model().name && model().kind !== "embedding"}>
                            <Button
                              size="sm"
                              variant="ghost"
                              label={L("Set as default", "设为默认")}
                              testID={`set-default-model-${model().name}`}
                              onPress={() => void store.catalog.setDefaultModel(model().name)}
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
                            onPress={() => props.onEditModel(model())}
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
                      </View>
                      <If when={Boolean(probe()?.message)}>
                        <Text
                          style={{
                            fontFamily: mono,
                            fontSize: 12,
                            color: colors.muted,
                            paddingLeft: 16,
                          }}
                        >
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
  );
}

export function EngineSettingsTab() {
  const store = useWorkbenchStore();
  const savingSandboxHosts = signal(false);
  const cleaningStorage = signal(false);
  const refreshingIdentity = signal(false);
  void store.catalog.refreshTools().catch(() => {});
  void store.catalog.refreshStorageStats().catch(() => {});
  void store.catalog.refreshNodeIdentity().catch(() => {});

  const handleRefreshIdentity = async () => {
    if (refreshingIdentity()) return;
    refreshingIdentity.set(true);
    try {
      await store.catalog.refreshNodeIdentity();
    } finally {
      refreshingIdentity.set(false);
    }
  };

  const handleCleanupStorage = async () => {
    if (cleaningStorage()) return;
    cleaningStorage.set(true);
    try {
      await store.catalog.cleanupStorage(true);
    } catch (err) {
      pushToast({
        title: L("Storage cleanup failed", "存储清理失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      cleaningStorage.set(false);
    }
  };

  const handleSaveSandboxHosts = async (hosts: string[]) => {
    if (savingSandboxHosts()) return;
    savingSandboxHosts.set(true);
    try {
      await store.catalog.saveSandboxAllowedHosts(hosts);
    } catch (err) {
      pushToast({
        title: L("Invalid sandbox host pattern", "沙箱域名规则无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingSandboxHosts.set(false);
    }
  };

  const isInProcess = () =>
    store.daemonMode() === "in_process" || !store.daemonUrl().startsWith("http");

  const httpBaseUrl = () => (isInProcess() ? "http://127.0.0.1:41990" : store.daemonUrl());

  const formattedUptime = () => {
    const h = store.catalog.health();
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
      `curl -N -X POST ${httpBaseUrl()}/api/v1/runs?stream=true -H 'Content-Type: application/json' -d '{"workspace_id":"${store.workspaces.activeWorkspaceId()}","workflow_name":"after_sale_qa","input":{"order_id":"ORD-2026001","question":"我想申请退款"}}'`,
    );
    return lines.join("\n\n");
  };

  return (
    <View style={{ gap: 28 }}>
      <SettingsGroup title={L("Engine", "运行引擎")}>
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Mode", "运行模式")}</Text>
              <Badge
                variant="info"
                label={store.daemonMode() === "external" ? L("external", "外部守护进程") : L("in-process", "进程内置")}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Endpoint", "监听端点")}</Text>
              <Text style={{ fontFamily: isInProcess() ? undefined : mono, fontSize: 13, color: colors.muted }}>
                {isInProcess()
                  ? L("In-process (no HTTP port bound)", "进程内置（未监听 HTTP 端口）")
                  : store.daemonUrl()}
              </Text>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("PID", "进程 PID")}</Text>
              <Text style={{ fontFamily: mono, fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                {String(store.catalog.health()?.pid ?? 0)}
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
                {String(store.catalog.health()?.active_runs ?? 0)}
              </Text>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("MCP servers", "MCP 服务")}</Text>
              <Text style={{ fontSize: 13, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                {`${store.catalog.health()?.mcp_connected ?? 0}/${store.catalog.health()?.mcp_total ?? 0}`}
              </Text>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Preferences file", "偏好配置文件")}</Text>
              <Text style={{ flexShrink: 1, fontFamily: mono, fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
                {getPreferencesFilePath() || "~/.marklet/config/preferences.yaml"}
              </Text>
            </View>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SettingsGroup
        testID="settings-engine-identity-card"
        title={L("Node Identity & Hub", "节点身份与 Hub 中继")}
        hint={L(
          "Ed25519 node keypair used for LAN peer verification and optional Hub relay routing.",
          "用于局域网节点双向 Ed25519 身份认证与 Hub 跨网段中继的本地节点身份。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Agent ID", "节点 ID")}</Text>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Text
                  testID="node-identity-agent-id"
                  style={{ fontFamily: mono, fontSize: 13, color: colors.text }}
                >
                  {store.catalog.nodeIdentity()?.agent_id ?? "—"}
                </Text>
                <IconButton
                  icon="refresh"
                  size="sm"
                  label={L("Refresh node identity", "刷新节点身份状态")}
                  testID="node-identity-refresh-btn"
                  disabled={refreshingIdentity()}
                  onPress={() => void handleRefreshIdentity()}
                />
              </View>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Hub status", "Hub 连接状态")}</Text>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Indicator
                  status={
                    !store.catalog.nodeIdentity()?.hub_enabled
                      ? "idle"
                      : store.catalog.nodeIdentity()?.hub_connected
                        ? "online"
                        : "waiting"
                  }
                />
                <Text
                  testID="node-identity-hub-status"
                  style={{ fontSize: 13, color: colors.muted }}
                >
                  {!store.catalog.nodeIdentity()?.hub_enabled
                    ? L("Disabled", "未启用")
                    : store.catalog.nodeIdentity()?.hub_connected
                      ? L("Connected", "已连接")
                      : L("Disconnected", "未连接")}
                </Text>
                <If when={Boolean(store.catalog.nodeIdentity()?.hub_url)}>
                  <Text
                    testID="node-identity-hub-url"
                    style={{ fontFamily: mono, fontSize: 12, color: colors.faint, numberOfLines: 1 }}
                  >
                    {store.catalog.nodeIdentity()!.hub_url!}
                  </Text>
                </If>
              </View>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>{L("Public key", "公钥")}</Text>
              <View style={{ flex: 1, minWidth: 0, flexDirection: "row", justifyContent: "flex-end", alignItems: "center", gap: 6 }}>
                <Text
                  testID="node-identity-public-key"
                  style={{
                    flexShrink: 1,
                    fontFamily: mono,
                    fontSize: 12,
                    color: colors.muted,
                    numberOfLines: 1,
                  }}
                >
                  {store.catalog.nodeIdentity()?.public_key ?? "—"}
                </Text>
                <If when={Boolean(store.catalog.nodeIdentity()?.public_key)}>
                  <IconButton
                    icon="copy"
                    size="sm"
                    label={L("Copy public key", "复制公钥")}
                    testID="node-identity-copy-pubkey-btn"
                    onPress={() => {
                      const pk = store.catalog.nodeIdentity()?.public_key;
                      if (!pk) return;
                      void Clipboard.write({ text: pk });
                      pushToast({
                        title: L("Public key copied", "已复制节点公钥"),
                        tone: "info",
                      });
                    }}
                  />
                </If>
              </View>
            </View>
          </SettingsItem>
          <SettingsItem>
            <AdvancedSection
              title={L("Advanced identity & PKI", "高级身份与 PKI 详情")}
              configuredCount={0}
              testID="node-identity-advanced-section"
            >
              <View style={{ gap: 10 }}>
                <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
                  <Text style={{ fontSize: 13, color: colors.muted }}>{L("Fingerprint", "密钥指纹")}</Text>
                  <Text testID="node-identity-fingerprint" style={{ fontFamily: mono, fontSize: 12, color: colors.text }}>
                    {store.catalog.nodeIdentity()?.fingerprint ?? "—"}
                  </Text>
                </View>
                <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
                  <Text style={{ fontSize: 13, color: colors.muted }}>{L("LAN advertise", "局域网广播")}</Text>
                  <Badge
                    size="sm"
                    variant={store.catalog.nodeIdentity()?.lan_advertise ? "info" : "neutral"}
                    label={store.catalog.nodeIdentity()?.lan_advertise ? L("Enabled", "已开启") : L("Disabled", "已关闭")}
                  />
                </View>
                <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
                  <Text style={{ fontSize: 13, color: colors.muted }}>{L("PKI directory cache", "本地 PKI 缓存")}</Text>
                  <Text style={{ fontSize: 12.5, color: colors.text, fontVariant: ["tabular-nums"] }}>
                    {L(
                      `${store.catalog.nodeIdentity()?.pki_active_count ?? 0} active / ${store.catalog.nodeIdentity()?.pki_agents_count ?? 0} total`,
                      `${store.catalog.nodeIdentity()?.pki_active_count ?? 0} 个有效 / 共 ${store.catalog.nodeIdentity()?.pki_agents_count ?? 0} 个节点`,
                    )}
                  </Text>
                </View>
                <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
                  <Text style={{ fontSize: 13, color: colors.muted }}>{L("Offline inbox TTL", "离线任务保留")}</Text>
                  <Text style={{ fontSize: 12.5, color: colors.text, fontVariant: ["tabular-nums"] }}>
                    {formatDuration((store.catalog.nodeIdentity()?.offline_task_ttl_secs ?? 86400) * 1000)}
                  </Text>
                </View>
              </View>
            </AdvancedSection>
          </SettingsItem>
        </>
      </SettingsGroup>

      <SandboxNetworkCard
        testID="settings-engine-network-card"
        allowedHosts={store.catalog.sandboxAllowedHosts()}
        saving={savingSandboxHosts()}
        onSave={(hosts) => void handleSaveSandboxHosts(hosts)}
      />

      <GlobalKvCacheCard />

      <SettingsGroup
        testID="settings-engine-retention-card"
        title={L("Storage & Data Retention", "存储与数据清理")}
        hint={L(
          "Automatically expires 0-token scheduled patrols, older run history, and JSONL trace logs, and lets you compact SQLite pages.",
          "自动按时清理 0 Token 定时空巡检、过期运行记录与 JSONL 轨迹日志，并支持压缩 SQLite 空间。",
        )}
      >
        <>
          <SettingsItem first>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Local storage footprint", "当前本地存储占用")}
                </Text>
                <Text testID="storage-footprint-summary" style={{ fontSize: 12.5, color: colors.muted }}>
                  {(() => {
                    const st = store.catalog.storageStats();
                    if (!st) return L("Calculating database and trace log size…", "正在统计数据库与日志占用…");
                    const dbTotal = st.db_bytes + st.wal_bytes;
                    return L(
                      `Total ${formatBytes(st.total_bytes)} · SQLite ${formatBytes(dbTotal)} (${formatIntComma(st.runs_count)} runs, ${formatIntComma(st.empty_patrol_runs_count)} empty patrols) · JSONL ${formatBytes(st.trace_logs_bytes)} (${st.trace_log_files} files)`,
                      `共 ${formatBytes(st.total_bytes)} · 数据库 ${formatBytes(dbTotal)}（${formatIntComma(st.runs_count)} 条运行，含 ${formatIntComma(st.empty_patrol_runs_count)} 条空巡检）· JSONL 日志 ${formatBytes(st.trace_logs_bytes)}（${st.trace_log_files} 个文件）`,
                    );
                  })()}
                </Text>
              </View>
              <Button
                size="sm"
                variant="outline"
                icon="trash"
                testID="storage-cleanup-btn"
                label={L("Clean Up & Compact", "立即清理并压缩")}
                loading={cleaningStorage()}
                onPress={() => void handleCleanupStorage()}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Empty patrol retention", "空巡检保留时长")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "How long to keep completed 0-token scheduled checks.",
                    "已完成且未消耗 Token 的定时空巡检保留时长。",
                  )}
                </Text>
              </View>
              <View testID="retention-empty-patrol">
                <Segmented
                  size="small"
                  value={String(
                    [2, 6, 24, 72, 0].includes(getRetentionPolicy().emptyPatrolRetentionHours)
                      ? getRetentionPolicy().emptyPatrolRetentionHours
                      : 2,
                  )}
                  options={[
                    { value: "2", label: L("2h", "2 小时"), testID: "retention-empty-patrol-2" },
                    { value: "6", label: L("6h", "6 小时"), testID: "retention-empty-patrol-6" },
                    { value: "24", label: L("24h", "24 小时"), testID: "retention-empty-patrol-24" },
                    { value: "72", label: L("72h", "72 小时"), testID: "retention-empty-patrol-72" },
                    { value: "0", label: L("Same as runs", "同常规"), testID: "retention-empty-patrol-0" },
                  ]}
                  onChange={(v) => updateRetentionPolicy({ emptyPatrolRetentionHours: Number(v) })}
                />
              </View>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Skip empty patrol JSONL logs", "跳过空巡检 JSONL 日志写入")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Only write disk trace JSONL for scheduled patrols when they fail, consume tokens, or trigger sub-workflows.",
                    "定时巡检未出错、未消耗 Token 且未触发子工作流时，不写入磁盘 traces-*.jsonl 文件。",
                  )}
                </Text>
              </View>
              <Switch
                testID="retention-skip-empty-jsonl"
                checked={getRetentionPolicy().skipEmptyPatrolTraceLogs}
                onChange={(checked) => updateRetentionPolicy({ skipEmptyPatrolTraceLogs: checked })}
              />
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Run history retention", "运行记录保留时长")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Unresolved negative-feedback runs are preserved automatically.",
                    "带有未处理负反馈（差评）的运行记录会自动豁免保留。",
                  )}
                </Text>
              </View>
              <View testID="retention-runs-days">
                <Segmented
                  size="small"
                  value={String(
                    [7, 14, 30, 90, 0].includes(getRetentionPolicy().runRetentionDays)
                      ? getRetentionPolicy().runRetentionDays
                      : 30,
                  )}
                  options={[
                    { value: "7", label: L("7d", "7 天"), testID: "retention-runs-days-7" },
                    { value: "14", label: L("14d", "14 天"), testID: "retention-runs-days-14" },
                    { value: "30", label: L("30d", "30 天"), testID: "retention-runs-days-30" },
                    { value: "90", label: L("90d", "90 天"), testID: "retention-runs-days-90" },
                    { value: "0", label: L("Forever", "永久"), testID: "retention-runs-days-0" },
                  ]}
                  onChange={(v) => updateRetentionPolicy({ runRetentionDays: Number(v) })}
                />
              </View>
            </View>
          </SettingsItem>
          <SettingsItem>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
                <Text style={{ fontSize: 14, color: colors.text }}>
                  {L("Trace log retention", "JSONL 日志保留时长")}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Automatically prunes expired workspaces/*/logs/traces-*.jsonl files.",
                    "自动清理超过期限的 workspaces/*/logs/traces-*.jsonl 历史日志文件。",
                  )}
                </Text>
              </View>
              <View testID="retention-logs-days">
                <Segmented
                  size="small"
                  value={String(
                    [3, 7, 14, 30, 0].includes(getRetentionPolicy().traceLogRetentionDays)
                      ? getRetentionPolicy().traceLogRetentionDays
                      : 7,
                  )}
                  options={[
                    { value: "3", label: L("3d", "3 天"), testID: "retention-logs-days-3" },
                    { value: "7", label: L("7d", "7 天"), testID: "retention-logs-days-7" },
                    { value: "14", label: L("14d", "14 天"), testID: "retention-logs-days-14" },
                    { value: "30", label: L("30d", "30 天"), testID: "retention-logs-days-30" },
                    { value: "0", label: L("Forever", "永久"), testID: "retention-logs-days-0" },
                  ]}
                  onChange={(v) => updateRetentionPolicy({ traceLogRetentionDays: Number(v) })}
                />
              </View>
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
  );
}
