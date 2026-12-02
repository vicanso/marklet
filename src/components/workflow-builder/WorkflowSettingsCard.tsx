import { effect, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import { previewSchedule } from "../../store/appStore";
import type { TokenBudgetStatus } from "../../store/types";
import {
  AdvancedSection,
  alpha,
  Badge,
  Button,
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
  Switch,
  Textarea,
} from "../../ui";
import { ScheduleEditor } from "../ScheduleEditor";
import { TokenBudgetBadge, TokenBudgetMeter } from "../TokenBudgetView";
import {
  countWorkflowAdvancedConfig,
  DEFAULT_OUTPUT_SCHEMA_TEMPLATE,
  formatTokenBudgetLabel,
  parsePositiveIntInput,
  type SelectOption,
  TOKEN_WINDOW_PRESETS,
} from "./helpers";

export interface WorkflowSettingsCardProps {
  doc: EditableWorkflowDoc;
  open: boolean;
  onToggleOpen: () => void;
  modelOptions: SelectOption[];
  budgetStatus?: TokenBudgetStatus | null;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

export function WorkflowSettingsCard(props: WorkflowSettingsCardProps) {
  const wfOutputSchemaOpen = signal(Boolean(props.doc.output_schema));
  const wfOutputSchemaDraft = signal(
    props.doc.output_schema && typeof props.doc.output_schema === "object"
      ? JSON.stringify(props.doc.output_schema, null, 2)
      : "",
  );
  const wfOutputSchemaError = signal<string | null>(null);
  let lastWfName: string | null = props.doc.name;

  effect(() => {
    const name = props.doc.name;
    const schema = props.doc.output_schema;
    if (name !== lastWfName) {
      lastWfName = name;
      wfOutputSchemaDraft.set(
        schema && typeof schema === "object" ? JSON.stringify(schema, null, 2) : "",
      );
      wfOutputSchemaOpen.set(Boolean(schema));
      wfOutputSchemaError.set(null);
    }
  });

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

                {/* Workflow-level Output Schema */}
                <View style={{ gap: 8 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                    }}
                  >
                    <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                      {L("Workflow output_schema (JSON)", "工作流输出契约 output_schema (JSON)")}
                    </Text>
                    <View style={{ flexDirection: "row", gap: 6 }}>
                      <Button
                        size="sm"
                        variant="ghost"
                        label={
                          wfOutputSchemaOpen()
                            ? L("Hide schema", "收起定义")
                            : props.doc.output_schema
                              ? L("Edit schema", "编辑定义")
                              : L("Add output schema", "添加输出契约")
                        }
                        onPress={() => wfOutputSchemaOpen.set(!wfOutputSchemaOpen())}
                      />
                      <If when={!props.doc.output_schema}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L("Insert schema", "填充模板")}
                          onPress={() => {
                            wfOutputSchemaDraft.set(DEFAULT_OUTPUT_SCHEMA_TEMPLATE);
                            wfOutputSchemaError.set(null);
                            wfOutputSchemaOpen.set(true);
                            props.onUpdateDoc((prev) => ({
                              ...prev,
                              output_schema: JSON.parse(DEFAULT_OUTPUT_SCHEMA_TEMPLATE),
                            }));
                          }}
                        />
                      </If>
                      <If when={Boolean(props.doc.output_schema)}>
                        <Button
                          size="sm"
                          variant="ghost"
                          label={L("Clear", "清除")}
                          onPress={() => {
                            wfOutputSchemaDraft.set("");
                            wfOutputSchemaError.set(null);
                            props.onUpdateDoc((prev) => ({ ...prev, output_schema: null }));
                          }}
                        />
                      </If>
                    </View>
                  </View>
                  <If when={wfOutputSchemaOpen()}>
                    <Field
                      label={L("JSON Schema", "JSON Schema 定义")}
                      error={wfOutputSchemaError() ?? undefined}
                    >
                      <Textarea
                        testID="wf-setting-output-schema"
                        monospace
                        minHeight={110}
                        value={wfOutputSchemaDraft()}
                        placeholder={DEFAULT_OUTPUT_SCHEMA_TEMPLATE}
                        onChange={(val) => {
                          wfOutputSchemaDraft.set(val);
                          const trimmed = val.trim();
                          if (!trimmed) {
                            wfOutputSchemaError.set(null);
                            props.onUpdateDoc((prev) => ({ ...prev, output_schema: null }));
                            return;
                          }
                          try {
                            const parsed = JSON.parse(trimmed);
                            if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                              wfOutputSchemaError.set(L("Must be a JSON object", "必须是 JSON 对象"));
                              return;
                            }
                            wfOutputSchemaError.set(null);
                            props.onUpdateDoc((prev) => ({ ...prev, output_schema: parsed }));
                          } catch (err) {
                            wfOutputSchemaError.set(
                              err instanceof Error ? err.message : L("Invalid JSON", "JSON 格式无效"),
                            );
                          }
                        }}
                      />
                    </Field>
                  </If>
                </View>

                <Separator />

                {/* Visual Schedule Editor */}
                <View style={{ gap: 10 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Icon name="clock" size={14} tint={colors.muted} />
                      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                        {L("Scheduled trigger", "定时触发")}
                      </Text>
                      <If when={Boolean(props.doc.schedule)}>
                        <Badge
                          size="sm"
                          variant={props.doc.schedule!.enabled ? "info" : "neutral"}
                          label={
                            props.doc.schedule!.enabled
                              ? formatScheduleBadgeLabel(props.doc.schedule!)
                              : L("Paused", "已暂停")
                          }
                        />
                      </If>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                      <If when={Boolean(props.doc.schedule)}>
                        <Button
                          size="sm"
                          variant="ghost"
                          label={L("Clear", "移除")}
                          onPress={() => props.onUpdateDoc((prev) => ({ ...prev, schedule: null }))}
                        />
                      </If>
                      <Switch
                        testID="wf-schedule-toggle"
                        label={L("Enable schedule", "启用定时触发")}
                        checked={Boolean(props.doc.schedule?.enabled)}
                        onChange={(checked) => {
                          props.onUpdateDoc((prev) => {
                            if (checked) {
                              return {
                                ...prev,
                                schedule: prev.schedule
                                  ? { ...prev.schedule, enabled: true }
                                  : {
                                      enabled: true,
                                      mode: "interval",
                                      expression: "every 5m",
                                    },
                              };
                            }
                            return {
                              ...prev,
                              schedule: prev.schedule ? { ...prev.schedule, enabled: false } : null,
                            };
                          });
                        }}
                      />
                    </View>
                  </View>

                  <If when={Boolean(props.doc.schedule)}>
                    <ScheduleEditor
                      value={props.doc.schedule!}
                      showInputOverride
                      previewFetcher={previewSchedule}
                      expressionTestID="wf-schedule-expr-input"
                      onChange={(nextSchedule) =>
                        props.onUpdateDoc((prev) => ({
                          ...prev,
                          schedule: nextSchedule,
                        }))
                      }
                    />
                  </If>
                </View>

                <Separator />

                {/* Token Budget Guardrail Editor */}
                <View style={{ gap: 10 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Icon name="shield" size={14} tint={colors.muted} />
                      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                        {L("Token budget", "Token 熔断预算")}
                      </Text>
                      <If when={Boolean(props.doc.token_budget)}>
                        <Badge
                          size="sm"
                          variant={props.doc.token_budget!.enabled ? "warn" : "neutral"}
                          label={
                            props.doc.token_budget!.enabled
                              ? formatTokenBudgetLabel(props.doc.token_budget!)
                              : L("Paused", "已暂停")
                          }
                        />
                      </If>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                      <If when={Boolean(props.doc.token_budget)}>
                        <Button
                          size="sm"
                          variant="ghost"
                          label={L("Clear", "移除")}
                          onPress={() => props.onUpdateDoc((prev) => ({ ...prev, token_budget: null }))}
                        />
                      </If>
                      <Switch
                        testID="wf-token-budget-toggle"
                        label={L("Enable token budget", "启用 Token 熔断")}
                        checked={Boolean(props.doc.token_budget?.enabled)}
                        onChange={(checked) => {
                          props.onUpdateDoc((prev) => {
                            if (checked) {
                              return {
                                ...prev,
                                token_budget: prev.token_budget
                                  ? { ...prev.token_budget, enabled: true }
                                  : {
                                      enabled: true,
                                      window: "1h",
                                      max_tokens: 200000,
                                      max_run_tokens: null,
                                    },
                              };
                            }
                            return {
                              ...prev,
                              token_budget: prev.token_budget
                                ? { ...prev.token_budget, enabled: false }
                                : null,
                            };
                          });
                        }}
                      />
                    </View>
                  </View>

                  <TokenBudgetMeter status={props.budgetStatus} testID="wf-builder-budget-live" />

                  <If when={Boolean(props.doc.token_budget)}>
                    <View
                      style={{
                        padding: 12,
                        borderRadius: corner.item,
                        borderCurve: "continuous",
                        backgroundColor: colors.inset,
                        gap: 10,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                        <Each of={[...TOKEN_WINDOW_PRESETS]} key={(p) => p}>
                          {(preset) => {
                            const active = () => props.doc.token_budget?.window === preset();
                            return (
                              <Button
                                size="sm"
                                variant={active() ? "secondary" : "ghost"}
                                checked={active()}
                                label={preset()}
                                onPress={() =>
                                  props.onUpdateDoc((prev) =>
                                    prev.token_budget
                                      ? {
                                          ...prev,
                                          token_budget: {
                                            ...prev.token_budget,
                                            window: preset(),
                                          },
                                        }
                                      : prev,
                                  )
                                }
                              />
                            );
                          }}
                        </Each>
                      </View>

                      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                        <View style={{ flex: 1, minWidth: 140 }}>
                          <Field
                            label={L("Time window", "统计时间窗口")}
                            description={L("e.g. 10m, 1h, 24h, 7d (min 1m)", "如 10m、1h、24h、7d（最短 1m）")}
                          >
                            <Input
                              testID="wf-token-budget-window"
                              value={props.doc.token_budget!.window}
                              placeholder="1h"
                              onChange={(val) =>
                                props.onUpdateDoc((prev) =>
                                  prev.token_budget
                                    ? {
                                        ...prev,
                                        token_budget: {
                                          ...prev.token_budget,
                                          window: val,
                                        },
                                      }
                                    : prev,
                                )
                              }
                            />
                          </Field>
                        </View>
                        <View style={{ flex: 1, minWidth: 160 }}>
                          <Field
                            label={L("Max tokens (window)", "窗口 Token 上限")}
                            description={L("Leave blank for no window cap", "留空则不限制时间窗口总量")}
                          >
                            <Input
                              testID="wf-token-budget-max-tokens"
                              value={
                                props.doc.token_budget!.max_tokens !== undefined &&
                                props.doc.token_budget!.max_tokens !== null
                                  ? String(props.doc.token_budget!.max_tokens)
                                  : ""
                              }
                              placeholder="200000"
                              onChange={(val) =>
                                props.onUpdateDoc((prev) =>
                                  prev.token_budget
                                    ? {
                                        ...prev,
                                        token_budget: {
                                          ...prev.token_budget,
                                          max_tokens: parsePositiveIntInput(val),
                                        },
                                      }
                                    : prev,
                                )
                              }
                            />
                          </Field>
                        </View>
                        <View style={{ flex: 1, minWidth: 160 }}>
                          <Field
                            label={L("Max tokens (per run)", "单次运行上限（可选）")}
                            description={L("Leave blank for no per-run cap", "留空则不限制单次运行消耗")}
                          >
                            <Input
                              testID="wf-token-budget-max-run-tokens"
                              value={
                                props.doc.token_budget!.max_run_tokens !== undefined &&
                                props.doc.token_budget!.max_run_tokens !== null
                                  ? String(props.doc.token_budget!.max_run_tokens)
                                  : ""
                              }
                              placeholder="50000"
                              onChange={(val) =>
                                props.onUpdateDoc((prev) =>
                                  prev.token_budget
                                    ? {
                                        ...prev,
                                        token_budget: {
                                          ...prev.token_budget,
                                          max_run_tokens: parsePositiveIntInput(val),
                                        },
                                      }
                                    : prev,
                                )
                              }
                            />
                          </Field>
                        </View>
                      </View>

                      <Text style={{ fontSize: 11.5, color: colors.muted }}>
                        {L(
                          "Automatically skips scheduled triggers and halts active runs once the token cap is reached.",
                          "达到窗口或单次上限后，将自动跳过定时触发并在下次 LLM 调用前熔断终止当前运行。",
                        )}
                      </Text>
                    </View>
                  </If>
                </View>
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
          <If when={Boolean(props.doc.schedule?.enabled)}>
            <Badge size="sm" variant="info" label={formatScheduleBadgeLabel(props.doc.schedule!)} />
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
