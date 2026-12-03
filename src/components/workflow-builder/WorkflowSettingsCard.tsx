import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import type { TokenBudgetStatus } from "../../store/types";
import {
  AdvancedSection,
  alpha,
  Badge,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  duration,
  Field,
  fill,
  Icon,
  Input,
  NumberField,
  SelectField,
  Separator,
} from "../../ui";
import { TokenBudgetBadge } from "../TokenBudgetView";
import {
  countWorkflowAdvancedConfig,
  formatTokenBudgetLabel,
  type SelectOption,
} from "./helpers";
import { WorkflowAllowedActorsField } from "./WorkflowAllowedActorsField";
import { WorkflowBudgetAndContractSection } from "./WorkflowBudgetAndContractSection";
import { WorkflowConversationSection } from "./WorkflowConversationSection";
import { WorkflowTriggersSection } from "./WorkflowTriggersSection";

export interface WorkflowSettingsCardProps {
  doc: EditableWorkflowDoc;
  open: boolean;
  onToggleOpen: () => void;
  modelOptions: SelectOption[];
  budgetStatus?: TokenBudgetStatus | null;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

export function WorkflowSettingsCard(props: WorkflowSettingsCardProps) {
  return (
    <View
      style={{
        borderRadius: corner.field + 2,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.surface,
        overflow: "hidden",
      }}
    >
      <Collapsible
        open={props.open}
        content={
          <View
            style={{
              paddingHorizontal: 14,
              paddingBottom: 14,
              paddingTop: 12,
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
              gap: 12,
            }}
          >
            <View style={{ flexDirection: "row", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Field label={L("Name", "工作流标识")}>
                  <Input
                    testID="wf-setting-name"
                    value={props.doc.name}
                    placeholder="workflow_name"
                    onChange={(val) => props.onUpdateDoc((prev) => ({ ...prev, name: val }))}
                  />
                </Field>
              </View>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Field label={L("Description", "描述说明")}>
                  <Input
                    testID="wf-setting-description"
                    value={props.doc.description}
                    placeholder={L("What this workflow automates…", "简要描述该工作流的用途…")}
                    onChange={(val) => props.onUpdateDoc((prev) => ({ ...prev, description: val }))}
                  />
                </Field>
              </View>
            </View>

            <WorkflowAllowedActorsField doc={props.doc} onUpdateDoc={props.onUpdateDoc} />

            <AdvancedSection
              testID="wf-settings-advanced"
              configuredCount={countWorkflowAdvancedConfig(props.doc)}
              resetKey={props.doc.name}
            >
              <>
                <Field label={L("Workflow model override", "工作流默认模型")}>
                  <SelectField
                    testID="wf-setting-model"
                    value={props.doc.model || "__workspace_default__"}
                    items={props.modelOptions}
                    placeholder={L("Select model", "选择模型")}
                    onChange={(val) => {
                      if (!val) return;
                      props.onUpdateDoc((prev) => ({
                        ...prev,
                        model: val === "__workspace_default__" ? "" : val,
                      }));
                    }}
                  />
                </Field>

                <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
                  <Field label={L("Max tool steps", "单步最大工具调用")}>
                    <NumberField
                      testID="wf-max-tool-steps"
                      value={props.doc.max_tool_steps}
                      min={1}
                      max={30}
                      step={1}
                      onChange={(v) => props.onUpdateDoc((prev) => ({ ...prev, max_tool_steps: v }))}
                    />
                  </Field>
                  <Field label={L("Max workflow steps", "全局最大步骤数")}>
                    <NumberField
                      testID="wf-max-workflow-steps"
                      value={props.doc.max_workflow_steps}
                      min={1}
                      max={200}
                      step={1}
                      onChange={(v) => props.onUpdateDoc((prev) => ({ ...prev, max_workflow_steps: v }))}
                    />
                  </Field>
                  <View style={{ flex: 1, minWidth: 180 }}>
                    <Field
                      label={L("Run timeout (optional)", "单次总超时（可选）")}
                      description={L(
                        "e.g. 90s, 5m, 30m, 2h (min 10s, max 24h)",
                        "如 90s、5m、30m、2h（10s~24h，留空不限）",
                      )}
                    >
                      <Input
                        testID="wf-timeout-input"
                        value={props.doc.timeout ?? ""}
                        placeholder="5m"
                        onChange={(val) =>
                          props.onUpdateDoc((prev) => ({
                            ...prev,
                            timeout: val.trim() ? val : undefined,
                          }))
                        }
                      />
                    </Field>
                  </View>
                </View>

                <WorkflowBudgetAndContractSection
                  doc={props.doc}
                  budgetStatus={props.budgetStatus}
                  onUpdateDoc={props.onUpdateDoc}
                />

                <Separator />

                <WorkflowConversationSection
                  doc={props.doc}
                  onUpdateDoc={props.onUpdateDoc}
                />

                <Separator />

                <WorkflowTriggersSection doc={props.doc} onUpdateDoc={props.onUpdateDoc} />
              </>
            </AdvancedSection>
          </View>
        }
      >
        <DisclosureButton
          testID="wf-settings-toggle"
          expanded={props.open}
          accessibilityLabel={L("Workflow settings & schedule", "工作流配置与定时调度")}
          onPress={() => props.onToggleOpen()}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 14,
            paddingVertical: 11,
          }}
        >
          <Icon name="sliders" size={15} tint={colors.muted} />
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
            {L("Workflow settings & schedule", "工作流配置与定时调度")}
          </Text>
          <Badge size="sm" variant="neutral" label={props.doc.model || L("default", "默认模型")} />
          <If when={(props.doc.allowed_actors?.length ?? 0) > 0}>
            <Badge
              size="sm"
              variant="info"
              label={L(
                `${props.doc.allowed_actors!.length} actor(s)`,
                `${props.doc.allowed_actors!.length} 个允许主体`,
              )}
            />
          </If>
          <If when={Boolean(props.doc.schedule?.enabled)}>
            <Badge size="sm" variant="info" label={formatScheduleBadgeLabel(props.doc.schedule!)} />
          </If>
          <If when={Boolean(props.doc.conversation)}>
            <Badge
              size="sm"
              variant="info"
              label={L(
                `${props.doc.conversation?.max_turns ?? 10} turns`,
                `${props.doc.conversation?.max_turns ?? 10} 轮对话`,
              )}
            />
          </If>
          <If when={Boolean(props.doc.timeout?.trim())}>
            <Badge
              size="sm"
              variant="neutral"
              label={L(`Timeout ${props.doc.timeout!.trim()}`, `超时 ${props.doc.timeout!.trim()}`)}
            />
          </If>
          <If
            when={Boolean(props.budgetStatus?.enabled)}
            else={
              <If when={Boolean(props.doc.token_budget?.enabled)}>
                <Badge
                  size="sm"
                  variant="warn"
                  label={formatTokenBudgetLabel(props.doc.token_budget!)}
                />
              </If>
            }
          >
            <TokenBudgetBadge status={props.budgetStatus} testID="wf-builder-budget-badge" />
          </If>
          <View style={{ flex: 1 }} />
          <View
            style={{
              transform: [{ rotate: props.open ? "90deg" : "0deg" }],
              transitionProperty: "transform",
              transitionDuration: duration.settle,
            }}
          >
            <Icon name="chevron" size={14} tint={colors.faint} />
          </View>
        </DisclosureButton>
      </Collapsible>
    </View>
  );
}
