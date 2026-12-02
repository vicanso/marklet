import { Clipboard, effect, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatScheduleBadgeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import { getActiveWorkspaceId, getDaemonUrl, previewSchedule } from "../../store/appStore";
import type { TokenBudgetStatus, TriggerConfig } from "../../store/types";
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
  mono,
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
  const copiedTriggerIdx = signal<number | null>(null);
  const triggerPathsDraft = signal<Record<number, string>>({});
  const triggerInputDraft = signal<Record<number, string>>({});
  const triggerInputErrors = signal<Record<number, string | null>>({});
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
      triggerPathsDraft.set({});
      triggerInputDraft.set({});
      triggerInputErrors.set({});
      copiedTriggerIdx.set(null);
    }
  });

  const triggersList = (): TriggerConfig[] => props.doc.triggers ?? [];

  const updateTriggerAt = (index: number, patch: Partial<TriggerConfig>) => {
    props.onUpdateDoc((prev) => {
      const next = [...(prev.triggers ?? [])];
      if (!next[index]) return prev;
      next[index] = { ...next[index], ...patch };
      return { ...prev, triggers: next };
    });
  };

  const addTrigger = (kind: "webhook" | "file_watch") => {
    props.onUpdateDoc((prev) => {
      const existing = prev.triggers ?? [];
      const baseId = kind === "webhook" ? "hook" : "watch";
      let suffix = existing.length + 1;
      let candidate = existing.length === 0 ? "default" : `${baseId}_${suffix}`;
      const used = new Set(existing.map((t) => (t.id ?? "default").trim() || "default"));
      while (used.has(candidate)) {
        suffix += 1;
        candidate = `${baseId}_${suffix}`;
      }
      const nextItem: TriggerConfig =
        kind === "webhook"
          ? { type: "webhook", id: candidate, enabled: true, secret: "env:HOOK_SECRET" }
          : {
              type: "file_watch",
              id: candidate,
              enabled: true,
              paths: ["inbox/*.md"],
              events: ["create", "modify"],
              debounce: "1s",
            };
      return { ...prev, triggers: [...existing, nextItem] };
    });
  };

  const removeTriggerAt = (index: number) => {
    props.onUpdateDoc((prev) => {
      const next = (prev.triggers ?? []).filter((_, i) => i !== index);
      return { ...prev, triggers: next };
    });
    triggerPathsDraft.set({});
    triggerInputDraft.set({});
    triggerInputErrors.set({});
  };

  const webhookUrlFor = (trigger: TriggerConfig) => {
    const rawBase = getDaemonUrl();
    const base =
      !rawBase || rawBase === "in-process"
        ? "http://127.0.0.1:41990"
        : rawBase.replace(/\/+$/, "");
    const ws = encodeURIComponent(getActiveWorkspaceId() || "starter");
    const wf = encodeURIComponent(props.doc.name.trim() || "workflow");
    const tid = encodeURIComponent((trigger.id ?? "").trim() || "default");
    return `${base}/hooks/${ws}/${wf}/${tid}`;
  };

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

                <Separator />

                {/* Triggers (webhook & file_watch) */}
                <View testID="wf-triggers-section" style={{ gap: 10 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <View style={{ flex: 1 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                        {L("Triggers", "事件触发器")}
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.faint }}>
                        {L(
                          "Start runs via authenticated HTTP webhooks or local file changes.",
                          "通过带密钥的本地 Webhook 或文件变动自动触发工作流。",
                        )}
                      </Text>
                    </View>
                    <View style={{ flexDirection: "row", gap: 6 }}>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="plus"
                        label={L("Webhook", "Webhook")}
                        testID="wf-trigger-add-webhook"
                        onPress={() => addTrigger("webhook")}
                      />
                      <Button
                        size="sm"
                        variant="outline"
                        icon="plus"
                        label={L("File watch", "文件监听")}
                        testID="wf-trigger-add-file-watch"
                        onPress={() => addTrigger("file_watch")}
                      />
                    </View>
                  </View>

                  <If when={triggersList().length > 0}>
                    <View style={{ gap: 10 }}>
                      <Each of={triggersList()} key={(_, i) => String(i)}>
                        {(trig, idx) => {
                          const eventsSet = () =>
                            new Set(
                              trig().events && trig().events!.length > 0
                                ? trig().events!
                                : ["create", "modify"],
                            );
                          const inputErr = () => triggerInputErrors()[idx()] ?? null;
                          const inputVal = () => {
                            const draft = triggerInputDraft()[idx()];
                            if (draft !== undefined) return draft;
                            const obj = trig().input;
                            return obj && Object.keys(obj).length > 0
                              ? JSON.stringify(obj, null, 2)
                              : "";
                          };
                          return (
                            <View
                              testID={`wf-trigger-item-${idx()}`}
                              style={{
                                gap: 10,
                                padding: 12,
                                borderRadius: corner.field,
                                borderCurve: "continuous",
                                borderWidth: 1,
                                borderColor: cardEdge(),
                                backgroundColor: colors.background,
                              }}
                            >
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  gap: 8,
                                  flexWrap: "wrap",
                                }}
                              >
                                <View style={{ width: 140 }}>
                                  <SelectField
                                    value={trig().type || "webhook"}
                                    items={[
                                      { value: "webhook", title: "Webhook" },
                                      { value: "file_watch", title: L("File watch", "文件监听") },
                                    ]}
                                    onChange={(nextType) => {
                                      if (!nextType) return;
                                      if (nextType === "webhook") {
                                        updateTriggerAt(idx(), {
                                          type: "webhook",
                                          secret: trig().secret || "env:HOOK_SECRET",
                                          paths: undefined,
                                          events: undefined,
                                          debounce: undefined,
                                        });
                                      } else {
                                        updateTriggerAt(idx(), {
                                          type: "file_watch",
                                          paths:
                                            trig().paths && trig().paths!.length > 0
                                              ? trig().paths
                                              : ["inbox/*.md"],
                                          events:
                                            trig().events && trig().events!.length > 0
                                              ? trig().events
                                              : ["create", "modify"],
                                          debounce: trig().debounce || "1s",
                                          secret: undefined,
                                        });
                                      }
                                    }}
                                  />
                                </View>
                                <View style={{ flex: 1, minWidth: 120 }}>
                                  <Input
                                    testID={`wf-trigger-id-${idx()}`}
                                    value={trig().id ?? ""}
                                    placeholder="default"
                                    onChange={(val) => updateTriggerAt(idx(), { id: val })}
                                  />
                                </View>
                                <Switch
                                  testID={`wf-trigger-enabled-${idx()}`}
                                  checked={trig().enabled !== false}
                                  onChange={(checked) => updateTriggerAt(idx(), { enabled: checked })}
                                />
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  icon="trash"
                                  label={L("Remove", "删除")}
                                  testID={`wf-trigger-remove-${idx()}`}
                                  onPress={() => removeTriggerAt(idx())}
                                />
                              </View>

                              <If when={trig().type === "webhook"}>
                                <View style={{ gap: 8 }}>
                                  <Field
                                    label={L("Secret reference", "密钥引用")}
                                    description={L(
                                      "Required. Use env:VAR or vault secret placeholder, verified via X-Marklet-Secret or Bearer.",
                                      "必填。使用 env:VAR 或密钥占位符，请求通过 X-Marklet-Secret 或 Bearer 鉴权。",
                                    )}
                                  >
                                    <Input
                                      testID={`wf-trigger-secret-${idx()}`}
                                      value={trig().secret ?? ""}
                                      placeholder="env:HOOK_SECRET"
                                      onChange={(val) => updateTriggerAt(idx(), { secret: val })}
                                    />
                                  </Field>
                                  <View
                                    style={{
                                      flexDirection: "row",
                                      alignItems: "center",
                                      gap: 8,
                                      paddingHorizontal: 10,
                                      paddingVertical: 7,
                                      borderRadius: corner.control,
                                      borderWidth: 1,
                                      borderColor: cardEdge(),
                                      backgroundColor: alpha(colors.text, 0.03),
                                    }}
                                  >
                                    <Text
                                      testID={`wf-trigger-webhook-url-${idx()}`}
                                      style={{
                                        flex: 1,
                                        fontFamily: mono,
                                        fontSize: 12,
                                        color: colors.muted,
                                        numberOfLines: 1,
                                      }}
                                    >
                                      {webhookUrlFor(trig())}
                                    </Text>
                                    <Button
                                      size="sm"
                                      variant="outline"
                                      icon="copy"
                                      label={
                                        copiedTriggerIdx() === idx()
                                          ? L("Copied", "已复制")
                                          : L("Copy URL", "复制 URL")
                                      }
                                      testID={`wf-trigger-copy-url-${idx()}`}
                                      onPress={() => {
                                        const url = webhookUrlFor(trig());
                                        void Clipboard.write({ text: url });
                                        copiedTriggerIdx.set(idx());
                                      }}
                                    />
                                  </View>
                                </View>
                              </If>

                              <If when={trig().type === "file_watch"}>
                                <View style={{ gap: 8 }}>
                                  <View style={{ flexDirection: "row", gap: 10, flexWrap: "wrap" }}>
                                    <View style={{ flex: 2, minWidth: 180 }}>
                                      <Field
                                        label={L("Watch paths (comma separated)", "监听路径（逗号分隔）")}
                                      >
                                        <Input
                                          testID={`wf-trigger-paths-${idx()}`}
                                          value={
                                            triggerPathsDraft()[idx()] ??
                                            (trig().paths ?? []).join(", ")
                                          }
                                          placeholder="inbox/*.md, exports/*.csv"
                                          onChange={(val) => {
                                            triggerPathsDraft.update((prev) => ({
                                              ...prev,
                                              [idx()]: val,
                                            }));
                                            const parsedPaths = val
                                              .split(",")
                                              .map((s) => s.trim())
                                              .filter(Boolean);
                                            updateTriggerAt(idx(), { paths: parsedPaths });
                                          }}
                                        />
                                      </Field>
                                    </View>
                                    <View style={{ flex: 1, minWidth: 110 }}>
                                      <Field label={L("Debounce (min 100ms)", "防抖（最小 100ms）")}>
                                        <Input
                                          testID={`wf-trigger-debounce-${idx()}`}
                                          value={trig().debounce ?? "1s"}
                                          placeholder="1s"
                                          onChange={(val) =>
                                            updateTriggerAt(idx(), { debounce: val })
                                          }
                                        />
                                      </Field>
                                    </View>
                                  </View>
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                                    <Text style={{ fontSize: 12.5, color: colors.faint }}>
                                      {L("Events:", "监听事件：")}
                                    </Text>
                                    <Each of={["create", "modify", "delete"]} key={(e) => e}>
                                      {(ev) => (
                                        <Button
                                          size="sm"
                                          variant={eventsSet().has(ev()) ? "primary" : "outline"}
                                          label={ev()}
                                          onPress={() => {
                                            const nextSet = new Set(eventsSet());
                                            if (nextSet.has(ev())) {
                                              if (nextSet.size > 1) nextSet.delete(ev());
                                            } else {
                                              nextSet.add(ev());
                                            }
                                            updateTriggerAt(idx(), {
                                              events: ["create", "modify", "delete"].filter((k) =>
                                                nextSet.has(k),
                                              ),
                                            });
                                          }}
                                        />
                                      )}
                                    </Each>
                                  </View>
                                </View>
                              </If>

                              <Field
                                label={L("Input mapping JSON (optional)", "输入映射 JSON（可选）")}
                                error={inputErr() ?? undefined}
                              >
                                <Textarea
                                  value={inputVal()}
                                  monospace
                                  minHeight={58}
                                  placeholder={
                                    trig().type === "webhook"
                                      ? '{"question": "{{body.issue.summary}}"}'
                                      : '{"path": "{{event.path}}"}'
                                  }
                                  onChange={(raw) => {
                                    triggerInputDraft.update((prev) => ({
                                      ...prev,
                                      [idx()]: raw,
                                    }));
                                    if (!raw.trim()) {
                                      triggerInputErrors.update((prev) => ({
                                        ...prev,
                                        [idx()]: null,
                                      }));
                                      updateTriggerAt(idx(), { input: undefined });
                                      return;
                                    }
                                    try {
                                      const parsed = JSON.parse(raw);
                                      if (
                                        !parsed ||
                                        typeof parsed !== "object" ||
                                        Array.isArray(parsed)
                                      ) {
                                        throw new Error("Input mapping must be a JSON object");
                                      }
                                      triggerInputErrors.update((prev) => ({
                                        ...prev,
                                        [idx()]: null,
                                      }));
                                      updateTriggerAt(idx(), {
                                        input: parsed as Record<string, unknown>,
                                      });
                                    } catch (err) {
                                      triggerInputErrors.update((prev) => ({
                                        ...prev,
                                        [idx()]: err instanceof Error ? err.message : String(err),
                                      }));
                                    }
                                  }}
                                />
                              </Field>
                            </View>
                          );
                        }}
                      </Each>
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
