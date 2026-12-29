import { reduceMotion, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowDocument";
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
  spring,
  springTiming,
  Switch,
} from "../../ui";
import { TokenBudgetBadge } from "../TokenBudgetView";
import {
  countWorkflowAdvancedConfig,
  formatTokenBudgetLabel,
  parsePositiveIntInput,
  type SelectOption,
} from "./helpers";
import {
  type DiagnosticQuickFix,
  type FieldDiagnosticSummary,
  hasFieldErrors,
  mergeFieldDiagnosticSummaries,
} from "../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./inspector/InlineFieldDiagnosticCallout";
import { WorkflowAllowedActorsField } from "./WorkflowAllowedActorsField";
import {
  WorkflowBudgetAndContractSection,
  WorkflowTokenBudgetSection,
} from "./WorkflowBudgetAndContractSection";
import { WorkflowConversationSection } from "./WorkflowConversationSection";
import { WorkflowTriggersSection } from "./WorkflowTriggersSection";

export interface WorkflowSettingsCardProps {
  doc: EditableWorkflowDoc;
  open?: boolean;
  onToggleOpen?: () => void;
  embedded?: boolean;
  scope?: "workflow" | "all";
  focusSeq?: number;
  modelOptions: SelectOption[];
  budgetStatus?: TokenBudgetStatus | null;
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

function countWorkflowOnlyAdvancedConfig(doc: EditableWorkflowDoc): number {
  let count = 0;
  if (doc.published) count++;
  if (doc.model.trim()) count++;
  if (doc.timeout?.trim()) count++;
  if (doc.max_tool_steps !== 5) count++;
  if (doc.max_workflow_steps !== 50) count++;
  if (doc.max_depth !== undefined) count++;
  if (doc.max_context_chars !== undefined) count++;
  if (doc.token_budget?.enabled) count++;
  if (doc.conversation) count++;
  return count;
}

const WORKFLOW_ADVANCED_DIAG_KEYS = [
  "name",
  "published",
  "model",
  "timeout",
  "max_depth",
  "max_tool_steps",
  "max_workflow_steps",
  "max_context_chars",
  "token_budget",
  "conversation",
] as const;

export function WorkflowSettingsCard(props: WorkflowSettingsCardProps) {
  const diags = () => props.fieldDiagnostics ?? {};
  const includeAll = () => props.scope === "all" && !props.embedded;
  const hasAdvancedDiag = () =>
    hasFieldErrors(diags(), WORKFLOW_ADVANCED_DIAG_KEYS);
  const configuredCount = () =>
    includeAll()
      ? countWorkflowAdvancedConfig(props.doc)
      : countWorkflowOnlyAdvancedConfig(props.doc);

  const renderContent = () => (
    <View style={{ gap: 12 }}>
      <InlineFieldDiagnosticCallout
        summary={mergeFieldDiagnosticSummaries(diags().steps, diags().general) ?? undefined}
        onApplyQuickFix={props.onApplyQuickFix}
        testIDPrefix="wf-diag-workflow-general"
      />

      <Field label={L("Title", "显示标题")}>
        <Input
          testID="wf-setting-title"
          value={props.doc.title ?? ""}
          placeholder={props.doc.name || L("Human-friendly workflow title", "可读的工作流名称")}
          onChange={(val) =>
            props.onUpdateDoc((prev) => ({
              ...prev,
              title: val ? val : undefined,
            }))
          }
        />
      </Field>

      <Field label={L("Description", "描述说明")}>
        <Input
          testID="wf-setting-description"
          value={props.doc.description}
          placeholder={L("What this workflow automates…", "简要描述该工作流的用途…")}
          onChange={(val) => props.onUpdateDoc((prev) => ({ ...prev, description: val }))}
        />
      </Field>

      <If when={includeAll()}>
        <WorkflowAllowedActorsField doc={props.doc} onUpdateDoc={props.onUpdateDoc} />
      </If>

      <AdvancedSection
        testID="wf-settings-advanced"
        configuredCount={configuredCount()}
        defaultExpanded={hasAdvancedDiag() ? true : undefined}
        resetKey={`${props.doc.name}:${hasAdvancedDiag() ? `diag-${props.focusSeq ?? 0}` : 0}`}
      >
        <>
          <Field
            label={L("Workflow ID (name)", "工作流标识（name）")}
            description={L(
              "Stable slug identifier referenced by runs, schedules, and sub-workflows.",
              "用于运行记录、定时任务及子工作流引用的稳定标识符。",
            )}
          >
            <Input
              testID="wf-setting-name"
              value={props.doc.name}
              placeholder="workflow_name"
              onChange={(val) => props.onUpdateDoc((prev) => ({ ...prev, name: val }))}
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={diags().name}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-workflow-name"
          />

          <Field
            label={L("Published Workflow", "发布为对外工作流")}
            description={L(
              "Expose this workflow to external MCP/A2A callers. Requires description, input/output schemas, and non-empty allowed_actors.",
              "将工作流暴露给外部 MCP/A2A 调用方。需要填写描述、输入/输出 Schema 及非空的允许主体（allowed_actors）。",
            )}
          >
            <Switch
              testID="wf-setting-published"
              label={L("Publish externally (published: true)", "对外发布（published: true）")}
              checked={Boolean(props.doc.published)}
              onChange={(val) =>
                props.onUpdateDoc((prev) => ({
                  ...prev,
                  published: val ? true : undefined,
                }))
              }
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={diags().published}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-workflow-published"
          />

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
          <InlineFieldDiagnosticCallout
            summary={diags().model}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-workflow-model"
          />

          <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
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
          </View>

          <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 140 }}>
              <Field label={L("Max subworkflow depth", "最大嵌套深度（可选）")}>
                <Input
                  testID="wf-max-depth-input"
                  value={props.doc.max_depth !== undefined ? String(props.doc.max_depth) : ""}
                  placeholder="3"
                  onChange={(val) =>
                    props.onUpdateDoc((prev) => ({
                      ...prev,
                      max_depth: parsePositiveIntInput(val) ?? undefined,
                    }))
                  }
                />
              </Field>
              <InlineFieldDiagnosticCallout
                summary={diags().max_depth}
                onApplyQuickFix={props.onApplyQuickFix}
                testIDPrefix="wf-diag-workflow-max-depth"
              />
            </View>
            <View style={{ flex: 1, minWidth: 140 }}>
              <Field label={L("Max context chars", "上下文字符上限（可选）")}>
                <Input
                  testID="wf-max-context-chars-input"
                  value={
                    props.doc.max_context_chars !== undefined
                      ? String(props.doc.max_context_chars)
                      : ""
                  }
                  placeholder="64000"
                  onChange={(val) =>
                    props.onUpdateDoc((prev) => ({
                      ...prev,
                      max_context_chars: parsePositiveIntInput(val) ?? undefined,
                    }))
                  }
                />
              </Field>
            </View>
          </View>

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
          <InlineFieldDiagnosticCallout
            summary={diags().timeout}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-workflow-timeout"
          />

          <If
            when={includeAll()}
            else={
              <WorkflowTokenBudgetSection
                doc={props.doc}
                budgetStatus={props.budgetStatus}
                fieldDiagnostic={diags().token_budget}
                onApplyQuickFix={props.onApplyQuickFix}
                onUpdateDoc={props.onUpdateDoc}
              />
            }
          >
            <WorkflowBudgetAndContractSection
              doc={props.doc}
              budgetStatus={props.budgetStatus}
              onUpdateDoc={props.onUpdateDoc}
            />
          </If>

          <Separator />

          <WorkflowConversationSection
            doc={props.doc}
            onUpdateDoc={props.onUpdateDoc}
          />
          <InlineFieldDiagnosticCallout
            summary={diags().conversation}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-workflow-conversation"
          />

          <If when={includeAll()}>
            <Separator />
            <WorkflowTriggersSection doc={props.doc} onUpdateDoc={props.onUpdateDoc} />
          </If>
        </>
      </AdvancedSection>
    </View>
  );

  return (
    <If
      when={!props.embedded}
      else={<View style={{ gap: 12 }}>{renderContent()}</View>}
    >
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
          open={props.open ?? true}
          content={
            <View
              style={{
                paddingHorizontal: 14,
                paddingBottom: 14,
                paddingTop: 12,
                borderTopWidth: 1,
                borderTopColor: cardEdge(),
              }}
            >
              {renderContent()}
            </View>
          }
        >
          <DisclosureButton
            testID="wf-settings-toggle"
            expanded={props.open ?? true}
            accessibilityLabel={L("Workflow settings", "工作流配置")}
            onPress={() => props.onToggleOpen?.()}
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
              {L("Workflow settings", "工作流配置")}
            </Text>
            <If when={Boolean(props.doc.published)}>
              <Badge
                testID="wf-settings-published-badge"
                size="sm"
                variant="info"
                label={L("Published", "已发布")}
              />
            </If>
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
                transform: [{ rotate: (props.open ?? true) ? "90deg" : "0deg" }],
                transitionProperty: reduceMotion() ? "none" : "transform",
                transitionDuration: reduceMotion() ? 0 : duration.settle,
                transitionTimingFunction: reduceMotion()
                  ? "ease-out"
                  : springTiming(spring.control),
              }}
            >
              <Icon name="chevron" size={14} tint={colors.faint} />
            </View>
          </DisclosureButton>
        </Collapsible>
      </View>
    </If>
  );
}
