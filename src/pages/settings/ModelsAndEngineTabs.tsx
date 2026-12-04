import { Clipboard, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatProviderLabel } from "../../lib/modelI18n";
import { getEditorFontSize, getPreferencesFilePath } from "../../lib/preferences";
import { formatDuration } from "../../lib/time";
import { extractModelSecretKey } from "../../lib/workflowSerializer";
import {
  deleteModel,
  getActiveWorkspaceId,
  getDaemonHealth,
  getDaemonMode,
  getDaemonUrl,
  getDefaultModel,
  getModels,
  getModelsYamlDraft,
  getSandboxAllowedHosts,
  getSecrets,
  refreshTools,
  saveModelsYaml,
  saveSandboxAllowedHosts,
  setDefaultModel,
  setModelsYamlDraft,
  testModelConnectivity,
} from "../../store/appStore";
import type { ModelConfig } from "../../store/types";
import {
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
} from "../../ui";
import { SandboxNetworkCard } from "../tools/SandboxNetworkCard";

export function ModelsSettingsTab(props: {
  onNewModel: () => void;
  onEditModel: (model: ModelConfig) => void;
}) {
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
      const sec = getSecrets().find((s) => s.key === varName);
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
                            <Badge size="sm" variant="info" label={L("Default", "默认")} />
                          </View>
                        </If>
                        <Badge
                          size="sm"
                          variant={model().kind === "embedding" ? "accent" : "neutral"}
                          label={model().kind === "embedding" ? L("Embedding", "向量") : L("Chat", "对话")}
                        />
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
                        <If when={getDefaultModel() !== model().name && model().kind !== "embedding"}>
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
  );
}

export function EngineSettingsTab() {
  const savingSandboxHosts = signal(false);
  void refreshTools().catch(() => {});

  const handleSaveSandboxHosts = async (hosts: string[]) => {
    if (savingSandboxHosts()) return;
    savingSandboxHosts.set(true);
    try {
      await saveSandboxAllowedHosts(hosts);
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

      <SandboxNetworkCard
        testID="settings-engine-network-card"
        allowedHosts={getSandboxAllowedHosts()}
        saving={savingSandboxHosts()}
        onSave={(hosts) => void handleSaveSandboxHosts(hosts)}
      />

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
