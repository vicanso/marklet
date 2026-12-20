import { computed, linkedSignal, reduceMotion, Text, untracked, View } from "nsh";
import { L } from "../../../lib/i18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../../lib/workflowSerializer";
import type {
  CitationMode,
  ModelConfig,
  SecretInfo,
  StepDefinition,
  UnifiedToolInfo,
  WorkflowSummary,
} from "../../../store/types";
import {
  alpha,
  Badge,
  Button,
  colors,
  corner,
  duration,
  Field,
  fill,
  focusRing,
  Icon,
  IconButton,
  Input,
  mono,
  NumberField,
  press,
  Segmented,
  SelectField,
  spring,
  springTiming,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../../ui";
import {
  buildStepModelOptions,
  buildVariableChips,
  DEFAULT_OUTPUT_SCHEMA_TEMPLATE,
} from "../helpers";
import { LlmAllowedToolsPicker } from "./LlmAllowedToolsPicker";

export interface VariableChipStripProps {
  label: string;
  chips: string[];
  onInsert: (token: string) => void;
}

export function VariableChipStrip(props: VariableChipStripProps) {
  return (
    <View style={{ gap: 6 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>{props.label}</Text>
        <Text style={{ fontSize: 11.5, color: colors.faint }}>
          {L("Click variable to insert", "点击变量插入")}
        </Text>
      </View>

      <If when={props.chips.length > 0}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
          <Each of={props.chips} key={(c) => c}>
            {(chip) => (
              <View
                role="button"
                accessibilityLabel={chip()}
                onPress={() => props.onInsert(chip())}
                hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                activeStyle={
                  reduceMotion()
                    ? { backgroundColor: alpha(colors.text, fill.press) }
                    : {
                        backgroundColor: alpha(colors.text, fill.press),
                        transform: [{ scale: press.control }],
                      }
                }
                focusVisibleStyle={focusRing()}
                style={{
                  height: 24,
                  paddingHorizontal: 8,
                  justifyContent: "center",
                  borderRadius: corner.badge,
                  borderCurve: "continuous",
                  backgroundColor: alpha(colors.text, fill.rest),
                  transitionProperty: reduceMotion()
                    ? "background-color"
                    : "background-color, transform",
                  transitionDuration: duration.press,
                  transitionTimingFunction: reduceMotion()
                    ? "ease-out"
                    : springTiming(spring.press),
                }}
              >
                <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.code }}>
                  {chip()}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "./inlineDiagnostics";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export interface LlmBasicSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  stepIndex: number;
  hydrateVersion: number;
  inputRows: InputFieldSchemaRow[];
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function LlmBasicSection(props: LlmBasicSectionProps) {
  const syncKey = computed(() => `${props.step.id}:${props.hydrateVersion}`);
  const outputSchemaOpen = linkedSignal(() => {
    void syncKey();
    return untracked(() => Boolean(props.step.output_schema && typeof props.step.output_schema === "object"));
  });
  const outputSchemaDraft = linkedSignal(() => {
    void syncKey();
    return untracked(() =>
      props.step.output_schema && typeof props.step.output_schema === "object"
        ? JSON.stringify(props.step.output_schema, null, 2)
        : "",
    );
  });
  const outputSchemaError = linkedSignal<string | null>(() => {
    void syncKey();
    return null;
  });
  const imagesOpen = linkedSignal(() => {
    void syncKey();
    return untracked(() => Array.isArray(props.step.images) && props.step.images.length > 0);
  });

  const imageVariableChips = () =>
    props.inputRows
      .filter((r) => r.type === "image" && r.name.trim())
      .map((r) => `{{input.${r.name.trim()}}}`);

  const appendImageSpec = (spec: string) => {
    const prev = props.step.images ?? [];
    if (prev.includes(spec)) return;
    imagesOpen.set(true);
    props.onUpdateStep((s) => ({
      ...s,
      images: [...(s.images ?? []), spec],
    }));
  };

  const variableChips = () =>
    buildVariableChips(props.doc, props.inputRows, props.step, props.stepIndex);

  const appendVariableToPrompt = (tokenStr: string) => {
    const sid = props.step.id;
    props.onUpdateDoc((prev) => {
      const existing = prev.prompts[sid] ?? "";
      const sep =
        existing.length === 0 || existing.endsWith("\n") || existing.endsWith(" ") ? "" : " ";
      return {
        ...prev,
        prompts: {
          ...prev.prompts,
          [sid]: `${existing}${sep}${tokenStr}`,
        },
      };
    });
  };

  return (
    <View style={{ gap: 14 }}>
      {/* Prompt Template Editor + Clickable Variable Chips */}
      <View style={{ gap: 6 }}>
        <VariableChipStrip
          label={L(`Prompt (## ${props.step.id})`, `提示词模板 (## ${props.step.id})`)}
          chips={variableChips()}
          onInsert={appendVariableToPrompt}
        />

        <Textarea
          testID="wf-step-prompt-input"
          minHeight={148}
          value={props.doc.prompts[props.step.id] ?? ""}
          placeholder={L("Write instructions for this LLM step…", "编写该步骤的提示词指令…")}
          onChange={(val) => {
            const sid = props.step.id;
            props.onUpdateDoc((prev) => ({
              ...prev,
              prompts: { ...prev.prompts, [sid]: val },
            }));
          }}
        />
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.prompt}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-prompt"
        />
      </View>

      {/* Optional Multimodal Images */}
      <View style={{ gap: 8 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <View
            role="button"
            accessibilityState={{ expanded: imagesOpen() }}
            onPress={() => imagesOpen.update((v) => !v)}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
            activeStyle={
              reduceMotion()
                ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                : {
                    backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                    transform: [{ scale: press.control }],
                  }
            }
            focusVisibleStyle={focusRing()}
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              paddingVertical: 3,
              paddingHorizontal: 4,
              borderRadius: corner.icon,
              borderCurve: "continuous",
              transitionProperty: reduceMotion()
                ? "background-color"
                : "background-color, transform",
              transitionDuration: duration.press,
              transitionTimingFunction: reduceMotion()
                ? "ease-out"
                : springTiming(spring.press),
            }}
          >
            <View
              style={{
                transform: [{ rotate: imagesOpen() ? "90deg" : "0deg" }],
                transitionProperty: reduceMotion() ? "none" : "transform",
                transitionDuration: reduceMotion() ? 0 : duration.settle,
                transitionTimingFunction: reduceMotion()
                  ? "ease-out"
                  : springTiming(spring.control),
              }}
            >
              <Icon name="chevron" size={13} tint={colors.faint} />
            </View>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.muted }}>
              {L("Images (multimodal)", "附带图片（多模态）")}
            </Text>
            <If when={(props.step.images?.length ?? 0) > 0}>
              <Badge size="sm" variant="info" label={String(props.step.images?.length ?? 0)} />
            </If>
          </View>

          <Button
            size="sm"
            variant="ghost"
            icon="plus"
            label={L("Add image", "添加图片")}
            testID="wf-step-add-image-btn"
            onPress={() => {
              imagesOpen.set(true);
              props.onUpdateStep((s) => ({
                ...s,
                images: [...(s.images ?? []), ""],
              }));
            }}
          />
        </View>

        <If when={imagesOpen()}>
          <View style={{ gap: 8 }}>
            <If when={imageVariableChips().length > 0}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                <Each of={imageVariableChips()} key={(c) => c}>
                  {(chip) => (
                    <View
                      role="button"
                      accessibilityLabel={chip()}
                      onPress={() => appendImageSpec(chip())}
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                      activeStyle={
                        reduceMotion()
                          ? { backgroundColor: alpha(colors.text, fill.press) }
                          : {
                              backgroundColor: alpha(colors.text, fill.press),
                              transform: [{ scale: press.control }],
                            }
                      }
                      focusVisibleStyle={focusRing()}
                      style={{
                        height: 24,
                        paddingHorizontal: 8,
                        justifyContent: "center",
                        borderRadius: corner.badge,
                        borderCurve: "continuous",
                        backgroundColor: alpha(colors.text, fill.rest),
                        transitionProperty: reduceMotion()
                          ? "background-color"
                          : "background-color, transform",
                        transitionDuration: duration.press,
                        transitionTimingFunction: reduceMotion()
                          ? "ease-out"
                          : springTiming(spring.press),
                      }}
                    >
                      <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.code }}>
                        {chip()}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            <If
              when={(props.step.images?.length ?? 0) > 0}
              else={
                <Text style={{ fontSize: 12.5, color: colors.faint }}>
                  {L(
                    "Attach {{input.*}} fields, local file paths, or <files_conn>:<path> references.",
                    "支持 {{input.*}} 变量、本地图片路径或 <files连接名>:<相对路径>。",
                  )}
                </Text>
              }
            >
              <Each of={props.step.images ?? []} key={(_, i) => String(i)}>
                {(item, idx) => (
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <Input
                        testID={`wf-step-image-input-${idx()}`}
                        value={item()}
                        placeholder="{{input.screenshot}} or files_conn:receipt.png"
                        onChange={(val) =>
                          props.onUpdateStep((s) => {
                            const next = [...(s.images ?? [])];
                            next[idx()] = val;
                            return { ...s, images: next };
                          })
                        }
                      />
                    </View>
                    <IconButton
                      icon="trash"
                      size="sm"
                      label={L("Remove image", "删除图片")}
                      onPress={() =>
                        props.onUpdateStep((s) => {
                          const next = (s.images ?? []).filter((_, i) => i !== idx());
                          return {
                            ...s,
                            images: next.length > 0 ? next : undefined,
                          };
                        })
                      }
                    />
                  </View>
                )}
              </Each>
            </If>
          </View>
        </If>
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.images}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-images"
        />
      </View>

      {/* Optional Structured Output Schema */}
      <View style={{ gap: 8 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <View
            role="button"
            accessibilityState={{ expanded: outputSchemaOpen() }}
            onPress={() => outputSchemaOpen.update((v) => !v)}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
            activeStyle={
              reduceMotion()
                ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                : {
                    backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                    transform: [{ scale: press.control }],
                  }
            }
            focusVisibleStyle={focusRing()}
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              paddingVertical: 3,
              paddingHorizontal: 4,
              borderRadius: corner.icon,
              borderCurve: "continuous",
              transitionProperty: reduceMotion()
                ? "background-color"
                : "background-color, transform",
              transitionDuration: duration.press,
              transitionTimingFunction: reduceMotion()
                ? "ease-out"
                : springTiming(spring.press),
            }}
          >
            <View
              style={{
                transform: [{ rotate: outputSchemaOpen() ? "90deg" : "0deg" }],
                transitionProperty: reduceMotion() ? "none" : "transform",
                transitionDuration: reduceMotion() ? 0 : duration.settle,
                transitionTimingFunction: reduceMotion()
                  ? "ease-out"
                  : springTiming(spring.control),
              }}
            >
              <Icon name="chevron" size={13} tint={colors.faint} />
            </View>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.muted }}>
              {L("Structured output_schema (JSON)", "结构化输出 output_schema (JSON)")}
            </Text>
            <If when={Boolean(props.step.output_schema)}>
              <Badge size="sm" variant="info" label="JSON" />
            </If>
          </View>

          <View style={{ flexDirection: "row", gap: 6 }}>
            <If when={!props.step.output_schema}>
              <Button
                size="sm"
                variant="ghost"
                label={L("Add schema", "添加 Schema")}
                onPress={() => {
                  outputSchemaDraft.set(DEFAULT_OUTPUT_SCHEMA_TEMPLATE);
                  outputSchemaError.set(null);
                  outputSchemaOpen.set(true);
                  props.onUpdateStep((s) => ({
                    ...s,
                    output_schema: JSON.parse(DEFAULT_OUTPUT_SCHEMA_TEMPLATE),
                  }));
                }}
              />
            </If>
            <If when={Boolean(props.step.output_schema)}>
              <Button
                size="sm"
                variant="ghost"
                label={L("Clear", "清空")}
                onPress={() => {
                  outputSchemaDraft.set("");
                  outputSchemaError.set(null);
                  props.onUpdateStep((s) => ({
                    ...s,
                    output_schema: undefined,
                  }));
                }}
              />
            </If>
          </View>
        </View>

        <If when={outputSchemaOpen()}>
          <Field
            label={L("JSON Schema", "JSON Schema 定义")}
            error={outputSchemaError() ?? undefined}
          >
            <Textarea
              monospace
              minHeight={120}
              value={outputSchemaDraft()}
              placeholder={DEFAULT_OUTPUT_SCHEMA_TEMPLATE}
              onChange={(val) => {
                outputSchemaDraft.set(val);
                const trimmed = val.trim();
                if (!trimmed) {
                  outputSchemaError.set(null);
                  props.onUpdateStep((s) => ({ ...s, output_schema: undefined }));
                  return;
                }
                try {
                  const parsed = JSON.parse(trimmed);
                  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                    outputSchemaError.set(L("Must be a JSON object", "必须是 JSON 对象"));
                    return;
                  }
                  outputSchemaError.set(null);
                  props.onUpdateStep((s) => ({ ...s, output_schema: parsed }));
                } catch (err) {
                  outputSchemaError.set(
                    err instanceof Error ? err.message : L("Invalid JSON", "JSON 格式无效"),
                  );
                }
              }}
            />
          </Field>
        </If>
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.output_schema}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-output-schema"
        />
      </View>
    </View>
  );
}

export interface LlmAdvancedSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function LlmAdvancedSection(props: LlmAdvancedSectionProps) {
  const stepModelOptions = () =>
    buildStepModelOptions(props.models, props.secrets, props.doc.model);

  const callableWorkflowNames = () => {
    const set = new Set<string>(props.step.workflows ?? []);
    for (const w of props.workflows ?? []) {
      if (w.callable_as_tool && w.name !== props.doc.name) {
        set.add(w.name);
      }
    }
    return Array.from(set).sort();
  };

  return (
    <View style={{ gap: 14 }}>
      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
        <View style={{ flex: 2, minWidth: 200 }}>
          <Field label={L("Model override", "步骤模型覆盖")}>
            <SelectField
              testID="wf-step-model-select"
              value={props.step.model || "__default__"}
              items={stepModelOptions()}
              onChange={(val) =>
                props.onUpdateStep((s) => ({
                  ...s,
                  model: !val || val === "__default__" ? undefined : val,
                }))
              }
            />
          </Field>
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostics?.model}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-model"
          />
        </View>
        <View style={{ flex: 1, minWidth: 110 }}>
          <Field label={L("Temperature", "温度（可选）")}>
            <NumberField
              allowEmpty
              value={props.step.temperature ?? null}
              min={0}
              max={2}
              step={0.1}
              width={110}
              placeholder={L("Default", "默认")}
              onChange={(val) =>
                props.onUpdateStep((s) => ({
                  ...s,
                  temperature: val !== null ? Math.round(val * 100) / 100 : undefined,
                }))
              }
            />
          </Field>
        </View>
      </View>

      <LlmAllowedToolsPicker
        tools={props.tools}
        whitelist={props.step.tools}
        fieldDiagnostic={props.fieldDiagnostics?.tools}
        onApplyQuickFix={props.onApplyQuickFix}
        onUpdateTools={(nextTools) =>
          props.onUpdateStep((s) => ({
            ...s,
            tools: nextTools,
          }))
        }
      />

      <Field
        label={L("Citations", "引用约束 (citations)")}
        description={L(
          "Optional tracks [S<n>] source markers; Required validates all [S<n>] markers against tool sources.",
          "可选模式跟踪 [S<n>] 来源标记；必需模式会校验答案中存在且仅引用工具返回的有效来源。",
        )}
      >
        <Segmented
          size="small"
          value={props.step.citations ?? "off"}
          options={[
            { value: "off", label: L("Off", "关闭"), testID: "wf-step-citations-off" },
            { value: "optional", label: L("Optional", "可选"), testID: "wf-step-citations-optional" },
            { value: "required", label: L("Required", "必需"), testID: "wf-step-citations-required" },
          ]}
          onChange={(val) =>
            props.onUpdateStep((s) => ({
              ...s,
              citations: val === "off" ? undefined : (val as CitationMode),
            }))
          }
        />
      </Field>

      {/* Callable Workflows as Tools (Phase 2 workflows:) */}
      <View testID="wf-tools-group-workflows">
        <Field
          label={L("Workflows (callable)", "工作流（可作为工具调用）")}
          description={L(
            "Only workflows declaring description, input_schema, and output_schema can be called by an LLM.",
            "仅显示同时声明了 description、input_schema 和 output_schema 的可复用工作流。",
          )}
        >
          <If
            when={callableWorkflowNames().length > 0}
            else={
              <Text style={{ fontSize: 12.5, color: colors.faint }}>
                {L(
                  "No callable workflows in this workspace yet.",
                  "当前工作区暂无满足契约（描述+输入/输出 Schema）的工作流。",
                )}
              </Text>
            }
          >
            <ToggleChipGroup>
              <Each of={callableWorkflowNames()} key={(name) => name}>
                {(wfName) => (
                  <ToggleChip
                    showCheck
                    monospace
                    testID={`wf-step-callable-wf-${wfName()}`}
                    accessibilityLabel={wfName()}
                    pressed={(props.step.workflows ?? []).includes(wfName())}
                    label={`wf.${wfName()}`}
                    onChange={() =>
                      props.onUpdateStep((s) => {
                        const prev = s.workflows ?? [];
                        const next = prev.includes(wfName())
                          ? prev.filter((x) => x !== wfName())
                          : [...prev, wfName()];
                        return {
                          ...s,
                          workflows: next.length > 0 ? next : undefined,
                        };
                      })
                    }
                  />
                )}
              </Each>
            </ToggleChipGroup>
          </If>
        </Field>
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.workflows}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-workflows"
        />
      </View>
    </View>
  );
}
