import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { EditableWorkflowDoc } from "../../lib/workflowDocument";
import { Button, colors, Field, Input, NumberField, Switch } from "../../ui";

export interface WorkflowConversationSectionProps {
  doc: EditableWorkflowDoc;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

const VALID_TTL_RE = /^\d+[smhd]$/;

export function WorkflowConversationSection(props: WorkflowConversationSectionProps) {
  const isEnabled = () => Boolean(props.doc.conversation);
  const policy = () =>
    props.doc.conversation ?? { max_turns: 10, ttl: "24h", max_chars: 8000 };
  const ttlValue = () => policy().ttl ?? "24h";
  const isTtlValid = () => VALID_TTL_RE.test(ttlValue().trim());

  const updatePolicy = (
    patch: Partial<{ max_turns: number; ttl: string; max_chars: number; compact: boolean }>,
  ) => {
    props.onUpdateDoc((prev) => ({
      ...prev,
      conversation: {
        max_turns: patch.max_turns ?? prev.conversation?.max_turns ?? 10,
        ttl: patch.ttl ?? prev.conversation?.ttl ?? "24h",
        max_chars: patch.max_chars ?? prev.conversation?.max_chars ?? 8000,
        ...(typeof (patch.compact ?? prev.conversation?.compact) === "boolean"
          ? { compact: patch.compact ?? prev.conversation?.compact }
          : {}),
      },
    }));
  };

  return (
    <View style={{ gap: 10 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
        }}
      >
        <View style={{ flex: 1, gap: 2 }}>
          <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
            {L("Multi-turn conversation", "多轮对话历史")}
          </Text>
          <Text style={{ fontSize: 12, color: colors.muted }}>
            {L(
              "Persist turns per conversation.key and inject {{conversation}} + {{conversation.last}}.",
              "按 conversation.key 持久化多轮对话历史，并注入 {{conversation}} 与 {{conversation.last}}。",
            )}
          </Text>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <If when={!isEnabled() && Boolean(props.doc.preserved_frontmatter_blocks?.conversation)}>
            <Button
              size="sm"
              variant="ghost"
              testID="wf-conversation-clear-btn"
              label={L("Clear", "移除")}
              onPress={() =>
                props.onUpdateDoc((prev) => {
                  const nextBlocks = prev.preserved_frontmatter_blocks
                    ? { ...prev.preserved_frontmatter_blocks }
                    : undefined;
                  if (nextBlocks) delete nextBlocks.conversation;
                  return {
                    ...prev,
                    conversation: null,
                    preserved_frontmatter_blocks:
                      nextBlocks && Object.keys(nextBlocks).length > 0 ? nextBlocks : undefined,
                  };
                })
              }
            />
          </If>
          <Switch
            testID="wf-setting-conversation-enabled"
            label={L("Enable multi-turn conversation", "启用多轮对话历史")}
            checked={isEnabled()}
            onChange={(next) => {
              props.onUpdateDoc((prev) => ({
                ...prev,
                conversation: next
                  ? prev.conversation ?? { max_turns: 10, ttl: "24h", max_chars: 8000 }
                  : null,
              }));
            }}
          />
        </View>
      </View>

      <If when={isEnabled()}>
        <View style={{ gap: 10 }}>
          <View style={{ flexDirection: "row", gap: 10 }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Field label={L("Max turns", "保留轮次")}>
                <NumberField
                  testID="wf-setting-conversation-max-turns"
                  accessibilityLabel={L("Max conversation turns", "最大保留对话轮次")}
                  value={policy().max_turns ?? 10}
                  min={1}
                  max={50}
                  step={1}
                  onChange={(val) => {
                    if (Number.isFinite(val)) {
                      updatePolicy({ max_turns: Math.max(1, Math.min(50, Math.round(val))) });
                    }
                  }}
                />
              </Field>
            </View>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Field label={L("Idle TTL", "对话过期 (TTL)")}>
                <Input
                  testID="wf-setting-conversation-ttl"
                  accessibilityLabel={L("Conversation idle TTL", "对话空闲过期时间")}
                  value={ttlValue()}
                  placeholder="24h"
                  onChange={(val) => updatePolicy({ ttl: val })}
                />
              </Field>
            </View>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Field label={L("Max chars", "历史字符上限")}>
                <NumberField
                  testID="wf-setting-conversation-max-chars"
                  accessibilityLabel={L("Max conversation characters", "历史上下文字符上限")}
                  value={policy().max_chars ?? 8000}
                  min={500}
                  max={100000}
                  step={500}
                  onChange={(val) => {
                    if (Number.isFinite(val)) {
                      updatePolicy({ max_chars: Math.max(500, Math.min(100000, Math.round(val))) });
                    }
                  }}
                />
              </Field>
            </View>
          </View>
          <If when={!isTtlValid()}>
            <Text style={{ fontSize: 11.5, color: colors.warn }}>
              {L(
                "Use duration format 1m..30d (e.g. 30m, 24h, 7d).",
                "请使用 1m..30d 时长格式（如 30m、24h、7d）。",
              )}
            </Text>
          </If>
        </View>
      </If>
    </View>
  );
}
