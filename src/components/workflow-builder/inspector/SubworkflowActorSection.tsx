import { Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import type { ActorMappingConfig, StepDefinition } from "../../../store/types";
import { colors, Field, Input } from "../../../ui";

export function SubworkflowActorSection(props: {
  step: StepDefinition;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}) {
  const updateActorField = (patch: Partial<ActorMappingConfig>) => {
    props.onUpdateStep((step) => {
      const prev = step.actor;
      const nextId = (patch.id !== undefined ? patch.id : prev?.id) ?? "";
      const nextDisplayName =
        (patch.display_name !== undefined ? patch.display_name : prev?.display_name) ?? "";
      const cleanId = nextId.trim();
      const cleanDn = nextDisplayName.trim();
      if (!cleanId && !cleanDn) {
        return { ...step, actor: undefined };
      }
      return {
        ...step,
        actor: {
          id: nextId,
          ...(nextDisplayName ? { display_name: nextDisplayName } : {}),
        },
      };
    });
  };

  return (
    <View style={{ gap: 8 }}>
      <View style={{ gap: 2 }}>
        <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
          {L("Sub-workflow Actor Override", "子工作流执行主体覆盖")}
        </Text>
        <Text style={{ fontSize: 12, color: colors.muted }}>
          {L(
            "Optional. Overrides the calling actor passed to the target workflow when verifying allowed_actors (supports {{vars}}).",
            "可选。覆盖传给目标子工作流的执行主体用于校验 allowed_actors，支持 {{变量}} 模板。",
          )}
        </Text>
      </View>

      <View style={{ flexDirection: "row", gap: 10 }}>
        <View style={{ flex: 1, minWidth: 0 }}>
          <Field label={L("Actor ID", "主体 ID")}>
            <Input
              testID="step-subwf-actor-id"
              value={props.step.actor?.id ?? ""}
              placeholder="system:subworkflow"
              onChange={(val) => updateActorField({ id: val })}
            />
          </Field>
        </View>
        <View style={{ flex: 1, minWidth: 0 }}>
          <Field label={L("Display name", "显示名称")}>
            <Input
              testID="step-subwf-actor-display-name"
              value={props.step.actor?.display_name ?? ""}
              placeholder={L("Escalation Bot", "升级机器人")}
              onChange={(val) => updateActorField({ display_name: val })}
            />
          </Field>
        </View>
      </View>
    </View>
  );
}

export function SubworkflowConversationSection(props: {
  step: StepDefinition;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}) {
  return (
    <Field
      label={L("Conversation key (optional)", "会话键 (可选)")}
      description={L(
        "Preserve and inject {{conversation}} across calls to a conversation-enabled sub-workflow.",
        "在开启了多轮对话策略的子工作流多次调用之间保留并注入 {{conversation}}。",
      )}
    >
      <Input
        testID="step-subwf-conversation-key"
        accessibilityLabel={L("Sub-workflow conversation key", "子工作流会话键")}
        value={props.step.conversation?.key ?? ""}
        placeholder="{{item.chat_id}}:{{item.sender}}"
        onChange={(val) =>
          props.onUpdateStep((s) => ({
            ...s,
            conversation: val.trim() ? { key: val } : undefined,
          }))
        }
      />
    </Field>
  );
}
