import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { A2aPeerConfig } from "../../store/types";
import {
  AdvancedSection,
  Button,
  colors,
  Field,
  Input,
  ModalDialog,
  SelectField,
} from "../../ui";

function splitCsvList(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function A2aPeerEditorDialog(props: {
  open: boolean;
  initial: A2aPeerConfig | null;
  onOpenChange: (open: boolean) => void;
  onSaved?: (peerName: string, isNew: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const name = signal("");
  const agentId = signal("");
  const url = signal("");
  const hubUrl = signal("");
  const authToken = signal("");
  const requireApprovalSkills = signal("");
  const sideEffectSkills = signal("");
  const timeoutMs = signal("30000");
  const maxOutputChars = signal("32000");
  const refreshIntervalSecs = signal("300");
  const sourceFile = signal("config/tools.yaml");
  const saving = signal(false);
  const errorText = signal<string | null>(null);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    const preferredFile = store.catalog.selectedToolsFile().startsWith("global:")
      ? "config/tools.yaml"
      : store.catalog.selectedToolsFile();
    name.set(init?.name ?? "");
    agentId.set(init?.agent_id ?? "");
    url.set(init?.url ?? "");
    hubUrl.set(init?.hub_url ?? "");
    authToken.set(init?.auth_token ?? "");
    requireApprovalSkills.set((init?.require_approval_skills ?? []).join(", "));
    sideEffectSkills.set((init?.side_effect_skills ?? []).join(", "));
    timeoutMs.set(String(init?.timeout_ms ?? 30000));
    maxOutputChars.set(String(init?.max_output_chars ?? 32000));
    refreshIntervalSecs.set(String(init?.refresh_interval_secs ?? 300));
    sourceFile.set(
      init?.source_file && !init.source_file.startsWith("global:")
        ? init.source_file
        : preferredFile,
    );
    saving.set(false);
    errorText.set(null);
  });

  const configuredAdvancedCount = () => {
    let count = 0;
    if (hubUrl().trim()) count += 1;
    if (authToken().trim()) count += 1;
    if (splitCsvList(requireApprovalSkills()).length > 0) count += 1;
    if (splitCsvList(sideEffectSkills()).length > 0) count += 1;
    if (timeoutMs().trim() && timeoutMs().trim() !== "30000") count += 1;
    if (maxOutputChars().trim() && maxOutputChars().trim() !== "32000") count += 1;
    if (refreshIntervalSecs().trim() && refreshIntervalSecs().trim() !== "300") count += 1;
    return count;
  };

  const handleSave = async () => {
    if (saving()) return;
    const trimmedName = name().trim();
    if (!trimmedName) {
      errorText.set(L("Peer alias is required.", "请填写对等节点别名。"));
      return;
    }
    if (!/^[a-zA-Z0-9_-]+$/.test(trimmedName)) {
      errorText.set(
        L(
          "Peer alias may only contain letters, digits, hyphens, and underscores.",
          "节点别名仅支持字母、数字、连字符和下划线。",
        ),
      );
      return;
    }

    const trimmedAgentId = agentId().trim();
    const trimmedUrl = url().trim();
    const trimmedHubUrl = hubUrl().trim();
    if (!trimmedAgentId && !trimmedUrl) {
      errorText.set(
        L(
          "Specify either a remote Agent ID (recommended for Hub/LAN) or a direct URL.",
          "请至少填写远程 Agent ID（推荐用于 Hub/局域网探测）或直连 URL。",
        ),
      );
      return;
    }
    if (trimmedAgentId && !/^[a-zA-Z0-9_-]{3,64}$/.test(trimmedAgentId)) {
      errorText.set(
        L(
          "Agent ID must be 3–64 characters matching [a-zA-Z0-9_-].",
          "Agent ID 长度需为 3–64 个字符，且仅含 [a-zA-Z0-9_-]。",
        ),
      );
      return;
    }
    if (trimmedUrl && !/^https?:\/\//i.test(trimmedUrl)) {
      errorText.set(L("Direct URL must start with http:// or https://.", "直连 URL 必须以 http:// 或 https:// 开头。"));
      return;
    }
    if (trimmedHubUrl && !/^https?:\/\//i.test(trimmedHubUrl)) {
      errorText.set(L("Hub URL must start with http:// or https://.", "Hub URL 必须以 http:// 或 https:// 开头。"));
      return;
    }

    const parsedTimeout = Number.parseInt(timeoutMs().trim() || "30000", 10);
    if (!Number.isFinite(parsedTimeout) || parsedTimeout < 1000) {
      errorText.set(L("Timeout must be at least 1000 ms.", "超时时间至少为 1000 毫秒。"));
      return;
    }
    const parsedMaxChars = Number.parseInt(maxOutputChars().trim() || "32000", 10);
    if (!Number.isFinite(parsedMaxChars) || parsedMaxChars < 1000) {
      errorText.set(L("Max output chars must be at least 1000.", "最大输出字符数至少为 1000。"));
      return;
    }
    const parsedRefresh = Number.parseInt(refreshIntervalSecs().trim() || "300", 10);
    if (!Number.isFinite(parsedRefresh) || parsedRefresh < 0) {
      errorText.set(L("Refresh interval must be 0 or greater.", "刷新间隔须为非负整数。"));
      return;
    }

    const payload: A2aPeerConfig = {
      name: trimmedName,
      agent_id: trimmedAgentId || null,
      hub_url: trimmedHubUrl || null,
      url: trimmedUrl || null,
      auth_token: authToken().trim() || null,
      require_approval_skills: splitCsvList(requireApprovalSkills()),
      side_effect_skills: splitCsvList(sideEffectSkills()),
      timeout_ms: parsedTimeout,
      max_output_chars: parsedMaxChars,
      refresh_interval_secs: parsedRefresh,
      source_file: sourceFile().trim() || "config/tools.yaml",
    };

    saving.set(true);
    errorText.set(null);
    try {
      await store.catalog.upsertA2aPeer(payload, props.initial?.name);
      props.onSaved?.(trimmedName, !props.initial);
      props.onOpenChange(false);
    } catch (err) {
      errorText.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  return (
    <ModalDialog
      open={props.open}
      title={props.initial ? L("Edit A2A peer", "编辑 A2A 对等节点") : L("Add A2A peer", "添加 A2A 对等节点")}
      description={L(
        "Peers expose <peer>.<skill> and <peer>.send_task tools inside workspace workflows.",
        "接入的节点会在工作区中自动注册为 <peer>.<skill> 与 <peer>.send_task 等工具。",
      )}
      testID="a2a-peer-editor-dialog"
      width={540}
      onOpenChange={props.onOpenChange}
    >
      <View style={{ gap: 14 }}>
        <Scroll style={{ maxHeight: 460 }}>
          <View style={{ gap: 14 }}>
            <Field
          label={L("Peer alias", "节点别名")}
          description={L(
            "Tool namespace prefix in workflows (e.g. `reviewer` registers `reviewer.send_task`).",
            "工作流中引用工具的前缀（如 `reviewer` 会注册 `reviewer.send_task`）。",
          )}
        >
          <Input
            testID="a2a-peer-name-input"
            value={name()}
            placeholder="reviewer"
            onChange={(v) => name.set(v)}
          />
        </Field>

        <Field
          label={L("Remote Agent ID", "远程 Agent ID")}
          description={L(
            "Recommended for Marklet Hub nodes: probes advertised LAN endpoints in 200ms with Ed25519 verification, then falls back cleanly to Hub relay.",
            "连接 Marklet 节点推荐填写：先进行 200ms Ed25519 局域网探测，失败时自动降级走 Hub 中继。",
          )}
        >
          <Input
            testID="a2a-peer-agent-id-input"
            value={agentId()}
            placeholder="marklet-node-b"
            onChange={(v) => agentId.set(v)}
          />
        </Field>

        <Field
          label={L("Direct / Fallback URL (optional)", "直连 / 兜底 URL（可选）")}
          description={L(
            "Explicit LAN/Tailscale URL or standalone external A2A endpoint when Agent ID is omitted.",
            "可填写指定局域网/Tailscale 地址；未填 Agent ID 时将直接访问此外部 A2A 端点。",
          )}
        >
          <Input
            testID="a2a-peer-url-input"
            value={url()}
            placeholder="https://peer.example.com"
            onChange={(v) => url.set(v)}
          />
        </Field>

        <AdvancedSection
          title={L("Advanced", "高级选项")}
          configuredCount={configuredAdvancedCount()}
          resetKey={props.initial?.name ?? (props.open ? "__new__" : "__closed__")}
          testID="a2a-peer-advanced-section"
        >
          <View style={{ gap: 12 }}>
            <If when={store.catalog.toolConfigFiles().length > 1}>
              <Field label={L("Config file", "所在配置文件")}>
                <SelectField
                  size="sm"
                  value={sourceFile()}
                  items={store.catalog
                    .toolConfigFiles()
                    .filter((f) => !f.startsWith("global:"))
                    .map((f) => ({ value: f, title: f }))}
                  onChange={(v) => {
                    if (v) sourceFile.set(v);
                  }}
                />
              </Field>
            </If>

            <Field
              label={L("Hub override URL", "自定义 Hub 地址")}
              description={L(
                "Leave blank to use this node's default configured Hub.",
                "留空则使用当前节点全局配置的 Hub 地址。",
              )}
            >
              <Input
                testID="a2a-peer-hub-url-input"
                value={hubUrl()}
                placeholder="https://hub.example.workers.dev"
                onChange={(v) => hubUrl.set(v)}
              />
            </Field>

            <Field
              label={L("Static Bearer token / secret ref", "静态 Bearer Token / 密钥引用")}
              description={L(
                "Only needed for non-Hub external A2A peers (supports `${SECRET_NAME}` or `env:NAME`).",
                "仅非 Hub 外部 A2A 节点需要（支持 `${SECRET_NAME}` 或 `env:NAME`）。",
              )}
            >
              <Input
                testID="a2a-peer-auth-token-input"
                value={authToken()}
                placeholder="${PEER_A2A_TOKEN}"
                onChange={(v) => authToken.set(v)}
              />
            </Field>

            <Field
              label={L("Approval-gated skills", "需人工审批的技能")}
              description={L(
                "Comma-separated skill IDs or `*` requiring approval before calling.",
                "逗号分隔的技能 ID（或 `*`），调用前会暂停等待人工审批。",
              )}
            >
              <Input
                testID="a2a-peer-approval-skills-input"
                value={requireApprovalSkills()}
                placeholder="deploy, publish_report"
                onChange={(v) => requireApprovalSkills.set(v)}
              />
            </Field>

            <Field
              label={L("Side-effect skills", "含副作用的技能")}
              description={L(
                "Comma-separated skill IDs that mutate external state (enforces strict recovery safety).",
                "逗号分隔的会修改外部状态的技能 ID（用于运行恢复安全校验）。",
              )}
            >
              <Input
                testID="a2a-peer-side-effect-skills-input"
                value={sideEffectSkills()}
                placeholder="deploy, write_ticket"
                onChange={(v) => sideEffectSkills.set(v)}
              />
            </Field>

            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field label={L("RPC timeout (ms)", "RPC 超时（毫秒）")}>
                  <Input
                    testID="a2a-peer-timeout-input"
                    value={timeoutMs()}
                    onChange={(v) => timeoutMs.set(v)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Refresh interval (s)", "卡片刷新间隔（秒）")}>
                  <Input
                    testID="a2a-peer-refresh-input"
                    value={refreshIntervalSecs()}
                    onChange={(v) => refreshIntervalSecs.set(v)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Max output chars", "最大输出字符")}>
                  <Input
                    testID="a2a-peer-max-output-input"
                    value={maxOutputChars()}
                    onChange={(v) => maxOutputChars.set(v)}
                  />
                </Field>
              </View>
            </View>
          </View>
        </AdvancedSection>
          </View>
        </Scroll>

        <If when={Boolean(errorText())}>
          <Text testID="a2a-peer-form-error" style={{ fontSize: 12.5, color: colors.danger }}>
            {errorText()!}
          </Text>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8, paddingTop: 4 }}>
          <Button
            size="sm"
            variant="ghost"
            label={L("Cancel", "取消")}
            onPress={() => props.onOpenChange(false)}
          />
          <Button
            size="sm"
            variant="primary"
            label={props.initial ? L("Save changes", "保存修改") : L("Add peer", "添加节点")}
            loading={saving()}
            testID="save-a2a-peer-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
