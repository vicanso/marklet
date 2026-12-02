import { effect, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import type { TokenBudgetStatus } from "../../store/types";
import {
  Badge,
  Button,
  colors,
  corner,
  Field,
  Icon,
  Input,
  NumberField,
  Separator,
  Switch,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";
import { TokenBudgetMeter } from "../TokenBudgetView";
import {
  DEFAULT_OUTPUT_SCHEMA_TEMPLATE,
  formatTokenBudgetLabel,
  TOKEN_WINDOW_PRESETS,
} from "./helpers";

export interface WorkflowBudgetAndContractSectionProps {
  doc: EditableWorkflowDoc;
  budgetStatus?: TokenBudgetStatus | null;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
}

export function WorkflowBudgetAndContractSection(
  props: WorkflowBudgetAndContractSectionProps,
) {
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
    <>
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
            <ToggleChipGroup>
              <Each of={[...TOKEN_WINDOW_PRESETS]} key={(p) => p}>
                {(preset) => (
                  <ToggleChip
                    label={preset()}
                    pressed={props.doc.token_budget?.window === preset()}
                    onChange={() =>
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
                )}
              </Each>
            </ToggleChipGroup>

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
                  <NumberField
                    allowEmpty
                    testID="wf-token-budget-max-tokens"
                    value={props.doc.token_budget!.max_tokens ?? null}
                    min={1}
                    step={1000}
                    width={140}
                    placeholder="200000"
                    onChange={(val) =>
                      props.onUpdateDoc((prev) =>
                        prev.token_budget
                          ? {
                              ...prev,
                              token_budget: {
                                ...prev.token_budget,
                                max_tokens: val !== null && val > 0 ? Math.round(val) : null,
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
                  <NumberField
                    allowEmpty
                    testID="wf-token-budget-max-run-tokens"
                    value={props.doc.token_budget!.max_run_tokens ?? null}
                    min={1}
                    step={1000}
                    width={140}
                    placeholder="50000"
                    onChange={(val) =>
                      props.onUpdateDoc((prev) =>
                        prev.token_budget
                          ? {
                              ...prev,
                              token_budget: {
                                ...prev.token_budget,
                                max_run_tokens: val !== null && val > 0 ? Math.round(val) : null,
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
  );
}
