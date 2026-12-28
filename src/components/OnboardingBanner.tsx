import { signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { setCustomizeTabActive, setOnboardingDismissed } from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import {
  alpha,
  Appear,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Icon,
  IconButton,
  pushToast,
} from "../ui";

export function OnboardingBanner() {
  const store = useWorkbenchStore();
  const launchingDemo = signal(false);

  const starterWorkflow = () => {
    const list = store.workflows.items();
    return list.find((w) => w.name === "after_sale_qa") ?? list[0] ?? null;
  };

  const handleRunDemo = async () => {
    const wf = starterWorkflow();
    if (!wf || launchingDemo()) return;
    launchingDemo.set(true);
    try {
      const input: Record<string, unknown> = {};
      for (const field of wf.inputs) {
        if (field.default_value !== undefined && field.default_value !== null) {
          input[field.name] = field.default_value;
        }
      }
      if (wf.name === "after_sale_qa") {
        if (!input.order_id) input.order_id = "ORD-2026001";
        if (!input.question) {
          input.question = L(
            "I want to request a refund for my order.",
            "我想申请这笔订单的退款。",
          );
        }
      }
      await store.runs.startRun({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: wf.name,
        input,
        source: "studio",
        switchToSessions: true,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to launch starter demo", "启动示例运行失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      launchingDemo.set(false);
    }
  };

  const handleOpenModels = () => {
    setCustomizeTabActive(false);
    store.shell.setSettingsTab("models");
    store.shell.selectSection("settings");
  };

  const handleOpenWorkflows = () => {
    store.shell.selectSection("workflows");
    store.workflows.closeEditor();
  };

  return (
    <Appear>
      <View
        testID="onboarding-banner"
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          backgroundColor: colors.surface,
          padding: 18,
          gap: 14,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
          <View
            style={{
              width: 30,
              height: 30,
              borderRadius: corner.control,
              borderCurve: "continuous",
              backgroundColor: alpha(colors.accent, 0.12),
              alignItems: "center",
              justifyContent: "center",
              flexShrink: 0,
            }}
          >
            <Icon name="sparkles" size={16} tint={colors.accent} />
          </View>
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
                {L("Get started with Marklet", "快速上手 Marklet")}
              </Text>
              <Badge size="sm" variant="info" label={L("Zero-key demo ready", "免密钥可体验")} />
            </View>
            <Text style={{ fontSize: 13.5, lineHeight: 19, color: colors.muted }}>
              {L(
                "Try the built-in after-sales demo with human approval, connect your own LLM provider, or customize Markdown workflows visually.",
                "一键运行内置售后示例体验人工审批流，或配置你的大模型密钥与可视化工作流。",
              )}
            </Text>
          </View>
          <IconButton
            icon="close"
            size="sm"
            testID="onboarding-dismiss-btn"
            label={L("Dismiss welcome guide", "收起引导")}
            onPress={() => setOnboardingDismissed(true)}
          />
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
          <Button
            variant="primary"
            size="sm"
            icon="play"
            label={L("Run starter demo", "一键体验示例流程")}
            loading={launchingDemo()}
            disabled={!starterWorkflow()}
            testID="onboarding-demo-btn"
            onPress={() => void handleRunDemo()}
          />
          <Button
            variant="secondary"
            size="sm"
            icon="key"
            label={L("Connect a model", "配置大模型")}
            testID="onboarding-models-btn"
            onPress={handleOpenModels}
          />
          <Button
            variant="outline"
            size="sm"
            icon="workflow"
            label={L("Build a workflow", "编辑工作流")}
            testID="onboarding-workflows-btn"
            onPress={handleOpenWorkflows}
          />
        </View>
      </View>
    </Appear>
  );
}
