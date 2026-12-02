import { batch, effect, signal, Text, untracked, View } from "nsh";
import { L } from "../../lib/i18n";
import { stepTypeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../lib/workflowSerializer";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  UnifiedToolInfo,
  WorkflowSummary,
} from "../../store/types";
import {
  AdvancedSection,
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  duration,
  Field,
  fill,
  Icon,
  IconButton,
  Input,
  mono,
  press,
  Segmented,
  SelectField,
  Separator,
  Switch,
  Textarea,
  tints,
} from "../../ui";
import {
  applyBranchThen,
  buildBranchOnChips,
  buildBranchTargetOptions,
  buildNextStepOptions,
  buildOnLimitOptions,
  buildStepModelOptions,
  buildToolArgUpstreamChips,
  buildToolOptions,
  buildVariableChips,
  buildWorkspaceWorkflowOptions,
  type CaseRow,
  casesToRows,
  computeArgsForToolSwitch,
  computeSharedBranchTailCounts,
  countStepAdvancedConfig,
  createCaseRowId,
  DEFAULT_OUTPUT_SCHEMA_TEMPLATE,
  draftsFromArgs,
  formatToolArgDraft,
  groupMcpTools,
  isToolAllowedByWhitelist,
  mcpServerOfTool,
  parseToolArgInput,
  resolveBranchCaseTail,
  rowsToCases,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
  toolSchemaProperties,
} from "./helpers";

export interface WorkflowStepInspectorProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  stepIndex: number;
  hydrateVersion: number;
  inputRows: InputFieldSchemaRow[];
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  onCollapse: () => void;
  onRenameStep: (oldId: string, nextId: string) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function WorkflowStepInspector(props: WorkflowStepInspectorProps) {
  const stepIdDraft = signal("");
  const stepIdError = signal<string | null>(null);
  const tempDraft = signal("");
  const outputSchemaOpen = signal(false);
  const outputSchemaDraft = signal("");
  const outputSchemaError = signal<string | null>(null);
  const formSchemaDraft = signal("");
  const formSchemaError = signal<string | null>(null);
  const caseRows = signal<CaseRow[]>([]);
  const newArgKey = signal("");
  const newSetStateKey = signal("");
  const maxVisitsDraft = signal("");
  const concurrencyDraft = signal("");
  const retryMaxDraft = signal("");
  const retryBackoffDraft = signal("");
  const toolArgDrafts = signal<Record<string, string>>({});
  const toolArgErrors = signal<Record<string, string | null>>({});

  let lastSyncedStepId: string | null = null;
  let lastSyncedVersion = -1;

  const syncDrafts = (step: StepDefinition) => {
    batch(() => {
      stepIdDraft.set(step.id);
      stepIdError.set(null);
      tempDraft.set(
        typeof step.temperature === "number" && Number.isFinite(step.temperature)
          ? String(step.temperature)
          : "",
      );
      if (step.output_schema && typeof step.output_schema === "object") {
        outputSchemaDraft.set(JSON.stringify(step.output_schema, null, 2));
        outputSchemaOpen.set(true);
      } else {
        outputSchemaDraft.set("");
        outputSchemaOpen.set(false);
      }
      outputSchemaError.set(null);
      if (step.form_schema && typeof step.form_schema === "object") {
        formSchemaDraft.set(JSON.stringify(step.form_schema, null, 2));
      } else {
        formSchemaDraft.set("");
      }
      formSchemaError.set(null);
      caseRows.set(casesToRows(step.cases));
      maxVisitsDraft.set(typeof step.max_visits === "number" ? String(step.max_visits) : "");
      concurrencyDraft.set(
        typeof step.concurrency === "number" ? String(step.concurrency) : "",
      );
      if (typeof step.retry === "number") {
        retryMaxDraft.set(String(step.retry));
        retryBackoffDraft.set("1s");
      } else if (step.retry && typeof step.retry === "object") {
        retryMaxDraft.set(String(step.retry.max_attempts ?? ""));
        retryBackoffDraft.set(step.retry.backoff ?? "1s");
      } else {
        retryMaxDraft.set("");
        retryBackoffDraft.set("");
      }
      toolArgDrafts.set(draftsFromArgs(step.args));
      toolArgErrors.set({});
      newArgKey.set("");
      newSetStateKey.set("");
    });
  };

  effect(() => {
    const sid = props.step.id;
    const ver = props.hydrateVersion;
    if (sid === lastSyncedStepId && ver === lastSyncedVersion) return;
    lastSyncedStepId = sid;
    lastSyncedVersion = ver;
    syncDrafts(untracked(() => props.step));
  });

  const handleRenameStep = () => {
    const curStep = props.step;
    const nextId = stepIdDraft().trim();
    if (!nextId) {
      stepIdError.set(L("Step ID cannot be empty", "步骤 ID 不能为空"));
      return;
    }
    if (!/^[A-Za-z0-9_.-]+$/.test(nextId)) {
      stepIdError.set(L("Use letters, numbers, _, - or .", "仅支持字母、数字、_、- 或 ."));
      return;
    }
    if (nextId === curStep.id) {
      stepIdError.set(null);
      return;
    }
    if (props.doc.steps.some((s) => s.id === nextId)) {
      stepIdError.set(L(`Step ID "${nextId}" already exists`, `步骤 ID "${nextId}" 已存在`));
      return;
    }
    stepIdError.set(null);
    props.onRenameStep(curStep.id, nextId);
  };

  const stepModelOptions = () =>
    buildStepModelOptions(props.models, props.secrets, props.doc.model);
  const nextStepOptions = () => buildNextStepOptions(props.doc, props.step.id);
  const branchTargetOptions = () => buildBranchTargetOptions(props.doc, props.step.id);
  const onLimitOptions = () => buildOnLimitOptions(props.doc, props.step.id);
  const workspaceWorkflowOptions = () =>
    buildWorkspaceWorkflowOptions(props.workflows, props.doc.name);
  const toolOptions = () => buildToolOptions(props.tools, props.step.tool);
  const variableChips = () =>
    buildVariableChips(props.doc, props.inputRows, props.step, props.stepIndex);
  const branchOnChips = () => buildBranchOnChips(props.doc, props.stepIndex);
  const toolArgUpstreamChips = () =>
    buildToolArgUpstreamChips(props.doc, props.step, props.stepIndex);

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

  const localAllowedTools = (): UnifiedToolInfo[] =>
    props.tools.filter((t) => mcpServerOfTool(t) === null);

  const mcpAllowedToolGroups = () => groupMcpTools(props.tools);

  const toggleAllowedTool = (
    toolName: string,
    mcpServer: string | null = null,
    serverToolNames: string[] = [],
  ) => {
    const allNames = props.tools.map((t) => t.name);
    props.onUpdateStep((s) => ({
      ...s,
      tools: toggleToolInWhitelist(s.tools, toolName, mcpServer, serverToolNames, allNames),
    }));
  };

  const toggleMcpWildcard = (mcpServer: string, serverToolNames: string[]) => {
    props.onUpdateStep((s) => ({
      ...s,
      tools: toggleMcpWildcardInWhitelist(s.tools, mcpServer, serverToolNames),
    }));
  };

  const renderAllowedToolPill = (
    tool: () => UnifiedToolInfo,
    mcpServer: string | null,
    serverToolNames: () => string[],
    displayLabel: () => string,
  ) => {
    const active = () => isToolAllowedByWhitelist(props.step.tools, tool().name, mcpServer);
    return (
      <View
        role="button"
        testID={`wf-tool-pill-${tool().name}`}
        accessibilityLabel={tool().name}
        accessibilityState={{ checked: active() }}
        onPress={() => toggleAllowedTool(tool().name, mcpServer, serverToolNames())}
        hoverStyle={{
          backgroundColor: active() ? tints.info : alpha(colors.text, fill.ghostHover),
        }}
        activeStyle={{ transform: [{ scale: press.control }] }}
        style={{
          height: 28,
          paddingHorizontal: 10,
          flexDirection: "row",
          alignItems: "center",
          gap: 5,
          borderRadius: corner.control,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: active() ? alpha(colors.info, 0.5) : colors.border,
          backgroundColor: active() ? tints.info : colors.inset,
          transitionProperty: "background-color, border-color, transform",
          transitionDuration: duration.quick,
        }}
      >
        <If when={active()}>
          <Icon name="check" size={12} tint={colors.info} />
        </If>
        <Text
          style={{
            fontFamily: mono,
            fontSize: 12,
            fontWeight: active() ? "600" : "400",
            color: active() ? colors.info : colors.text,
          }}
        >
          {displayLabel()}
        </Text>
        <If when={tool().require_approval}>
          <Icon name="shield" size={11} tint={colors.warn} />
        </If>
      </View>
    );
  };

  const matchedTool = () => props.tools.find((t) => t.name === props.step.tool);
  const toolArgEntries = () => {
    const schemaProps = toolSchemaProperties(matchedTool());
    const curArgs = props.step.args ?? {};
    const seen = new Set<string>();
    const rows: Array<{
      key: string;
      type?: string;
      description: string;
      required: boolean;
      isExtra: boolean;
    }> = [];
    for (const p of schemaProps) {
      seen.add(p.name);
      rows.push({
        key: p.name,
        type: p.type,
        description: p.description,
        required: p.required,
        isExtra: false,
      });
    }
    for (const k of Object.keys(curArgs)) {
      if (!seen.has(k)) {
        rows.push({
          key: k,
          description: "",
          required: false,
          isExtra: true,
        });
      }
    }
    return rows;
  };

  const handleAddCustomToolArg = () => {
    const k = newArgKey().trim();
    if (!k) return;
    const defaultVal = `{{input.${k}}}`;
    toolArgDrafts.update((prev) => ({ ...prev, [k]: defaultVal }));
    toolArgErrors.update((prev) => ({ ...prev, [k]: null }));
    props.onUpdateStep((s) => ({
      ...s,
      args: { ...(s.args ?? {}), [k]: defaultVal },
    }));
    newArgKey.set("");
  };

  return (
    <View
      testID="wf-step-inspector"
      style={{
        padding: 14,
        gap: 14,
        backgroundColor: colors.surface,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Badge
          variant={props.step.type === "branch" ? "info" : "neutral"}
          label={stepTypeLabel(props.step.type)}
        />
        <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "600", color: colors.text }}>
          {props.step.id}
        </Text>
        <View style={{ flex: 1 }} />
        <Text style={{ fontSize: 12, color: colors.faint }}>
          {L("Step inspector", "步骤配置")}
        </Text>
        <Button
          size="sm"
          variant="ghost"
          icon="chevron-up"
          label={L("Collapse", "收起")}
          testID="wf-inspector-collapse-btn"
          onPress={() => props.onCollapse()}
        />
      </View>

      {/* Shared Basic Tier: Step ID */}
      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
        <View style={{ flex: 1, minWidth: 180 }}>
          <Field
            label={L("Step ID", "步骤标识")}
            description={
              stepIdDraft().trim() !== props.step.id
                ? L("Press Enter or click Rename to apply.", "按回车或点击右侧「重命名」按钮生效。")
                : undefined
            }
            error={stepIdError() ?? undefined}
          >
            <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Input
                  testID="wf-inspector-step-id"
                  value={stepIdDraft()}
                  placeholder="step_id"
                  onChange={(val) => {
                    stepIdDraft.set(val);
                    stepIdError.set(null);
                  }}
                  onSubmit={handleRenameStep}
                />
              </View>
              <If when={stepIdDraft().trim() !== props.step.id}>
                <Button
                  size="sm"
                  variant="primary"
                  label={L("Rename", "重命名")}
                  testID="wf-inspector-rename-btn"
                  onPress={handleRenameStep}
                />
              </If>
            </View>
          </Field>
        </View>
      </View>

      <Separator />

      {/* LLM Step Inspector Basic Tier */}
      <If when={props.step.type === "llm"}>
        <View style={{ gap: 14 }}>
          {/* Prompt Template Editor + Clickable Variable Chips */}
          <View style={{ gap: 6 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L(`Prompt (## ${props.step.id})`, `提示词模板 (## ${props.step.id})`)}
              </Text>
              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                {L("Click variable to insert", "点击变量插入")}
              </Text>
            </View>

            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
              <Each of={variableChips()} key={(c) => c}>
                {(chip) => (
                  <View
                    role="button"
                    accessibilityLabel={chip()}
                    onPress={() => appendVariableToPrompt(chip())}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                    activeStyle={{ transform: [{ scale: press.control }] }}
                    style={{
                      height: 24,
                      paddingHorizontal: 8,
                      justifyContent: "center",
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      backgroundColor: alpha(colors.text, fill.rest),
                      transitionProperty: "background-color, transform",
                      transitionDuration: duration.quick,
                    }}
                  >
                    <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.code }}>
                      {chip()}
                    </Text>
                  </View>
                )}
              </Each>
            </View>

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
                onPress={() => outputSchemaOpen.update((v) => !v)}
                hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingVertical: 3,
                  paddingHorizontal: 4,
                  borderRadius: corner.icon,
                }}
              >
                <View
                  style={{
                    transform: [{ rotate: outputSchemaOpen() ? "90deg" : "0deg" }],
                    transitionProperty: "transform",
                    transitionDuration: duration.settle,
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
          </View>
        </View>
      </If>

      {/* Tool Step Inspector Basic Tier */}
      <If when={props.step.type === "tool"}>
        <View style={{ gap: 14 }}>
          <If
            when={!(props.step.on || Object.keys(props.step.cases ?? {}).length > 0)}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Badge size="sm" variant="info" label="Case Map" />
                <Text style={{ fontSize: 12.5, color: colors.muted, flex: 1 }}>
                  {L(
                    `Dynamic tool dispatch on ${props.step.on || "..."} (configure routes in Advanced).`,
                    `按 ${props.step.on || "..."} 动态映射工具（在「高级」中配置映射规则）。`,
                  )}
                </Text>
              </View>
            }
          >
            <Field label={L("Tool", "调用工具")}>
              <SelectField
                testID="wf-step-tool-select"
                value={props.step.tool ?? null}
                items={toolOptions()}
                searchable={toolOptions().length > 5}
                placeholder={L("Select a registered tool", "选择已注册工具")}
                onChange={(val) => {
                  if (!val) return;
                  const nextTool = props.tools.find((t) => t.name === val);
                  const nextArgs = computeArgsForToolSwitch(props.step.args, nextTool);
                  batch(() => {
                    toolArgDrafts.set(draftsFromArgs(nextArgs));
                    toolArgErrors.set({});
                    props.onUpdateStep((s) => ({ ...s, tool: val, args: nextArgs }));
                  });
                }}
              />
            </Field>
          </If>

          {/* Schema-derived & custom Tool arguments */}
          <View style={{ gap: 10 }}>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
              {L("Tool arguments", "工具入参")}
            </Text>

            <If
              when={toolArgEntries().length > 0}
              else={
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L("This tool takes no required parameters.", "该工具没有必填入参。")}
                </Text>
              }
            >
              <Each of={toolArgEntries()} key={(e) => e.key}>
                {(entry) => {
                  const valStr = () => formatToolArgDraft(props.step.args?.[entry().key]);
                  const draftValue = () => {
                    const drafts = toolArgDrafts();
                    return entry().key in drafts ? drafts[entry().key] : valStr();
                  };
                  const argPlaceholder = () => {
                    const k = entry().key;
                    const t = entry().type;
                    if (t === "array") {
                      return L(`["a", "b"] or {{input.${k}}}`, `["/ask"] 或 {{input.${k}}}`);
                    }
                    if (t === "object") {
                      return L(
                        `{"key": "value"} or {{input.${k}}}`,
                        `{"key": "value"} 或 {{input.${k}}}`,
                      );
                    }
                    if (t === "boolean") {
                      return `true / false / {{input.${k}}}`;
                    }
                    return `{{input.${k}}}`;
                  };
                  return (
                    <Field
                      label={entry().key}
                      required={entry().required}
                      description={entry().description || undefined}
                      error={toolArgErrors()[entry().key] ?? undefined}
                    >
                      <View style={{ gap: 6 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <View style={{ flex: 1, minWidth: 0 }}>
                            <Input
                              testID={`wf-tool-arg-${entry().key}`}
                              value={draftValue()}
                              placeholder={argPlaceholder()}
                              onChange={(val) => {
                                const key = entry().key;
                                toolArgDrafts.update((prev) => ({ ...prev, [key]: val }));
                                if (val === "" && !entry().required && !entry().isExtra) {
                                  toolArgErrors.update((prev) => ({ ...prev, [key]: null }));
                                  props.onUpdateStep((s) => {
                                    const nextArgs = { ...(s.args ?? {}) };
                                    delete nextArgs[key];
                                    return { ...s, args: nextArgs };
                                  });
                                  return;
                                }
                                const parsed = parseToolArgInput(val, entry().type);
                                if (parsed.error) {
                                  toolArgErrors.update((prev) => ({
                                    ...prev,
                                    [key]: parsed.error!,
                                  }));
                                  return;
                                }
                                toolArgErrors.update((prev) => ({ ...prev, [key]: null }));
                                props.onUpdateStep((s) => ({
                                  ...s,
                                  args: { ...(s.args ?? {}), [key]: parsed.value },
                                }));
                              }}
                            />
                          </View>
                          <If when={entry().isExtra}>
                            <IconButton
                              icon="trash"
                              size="sm"
                              label={L("Remove argument", "移除参数")}
                              onPress={() => {
                                const key = entry().key;
                                toolArgDrafts.update((prev) => {
                                  const next = { ...prev };
                                  delete next[key];
                                  return next;
                                });
                                toolArgErrors.update((prev) => {
                                  const next = { ...prev };
                                  delete next[key];
                                  return next;
                                });
                                props.onUpdateStep((s) => {
                                  const nextArgs = { ...(s.args ?? {}) };
                                  delete nextArgs[key];
                                  return { ...s, args: nextArgs };
                                });
                              }}
                            />
                          </If>
                        </View>
                        <If when={toolArgUpstreamChips().length > 0}>
                          <View
                            style={{
                              flexDirection: "row",
                              flexWrap: "wrap",
                              alignItems: "center",
                              gap: 4,
                            }}
                          >
                            <Each of={toolArgUpstreamChips()} key={(c) => c}>
                              {(chip, chipIdx) => {
                                const isActive = () => draftValue() === chip();
                                return (
                                  <View
                                    role="button"
                                    testID={`wf-tool-arg-chip-${entry().key}-${chipIdx()}`}
                                    accessibilityLabel={chip()}
                                    onPress={() => {
                                      const key = entry().key;
                                      const token = chip();
                                      batch(() => {
                                        toolArgDrafts.update((prev) => ({ ...prev, [key]: token }));
                                        toolArgErrors.update((prev) => ({ ...prev, [key]: null }));
                                        props.onUpdateStep((s) => ({
                                          ...s,
                                          args: { ...(s.args ?? {}), [key]: token },
                                        }));
                                      });
                                    }}
                                    hoverStyle={{
                                      backgroundColor: alpha(colors.text, fill.hover),
                                    }}
                                    activeStyle={{ transform: [{ scale: press.control }] }}
                                    style={{
                                      height: 22,
                                      paddingHorizontal: 7,
                                      justifyContent: "center",
                                      borderRadius: corner.badge,
                                      borderCurve: "continuous",
                                      backgroundColor: isActive()
                                        ? tints.info
                                        : alpha(colors.text, fill.rest),
                                      transitionProperty: "background-color, transform",
                                      transitionDuration: duration.quick,
                                    }}
                                  >
                                    <Text
                                      style={{
                                        fontFamily: mono,
                                        fontSize: 11,
                                        color: isActive() ? colors.info : colors.code,
                                      }}
                                    >
                                      {chip()}
                                    </Text>
                                  </View>
                                );
                              }}
                            </Each>
                          </View>
                        </If>
                      </View>
                    </Field>
                  );
                }}
              </Each>
            </If>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Input
                  value={newArgKey()}
                  placeholder={L("Add custom argument key…", "添加自定义参数名…")}
                  onChange={(val) => newArgKey.set(val)}
                  onSubmit={handleAddCustomToolArg}
                />
              </View>
              <Button
                size="sm"
                variant="outline"
                icon="plus"
                label={L("Add arg", "添加")}
                onPress={handleAddCustomToolArg}
              />
            </View>
          </View>
        </View>
      </If>

      {/* Sub-workflow Step Inspector Basic Tier */}
      <If when={props.step.type === "workflow"}>
        <View style={{ gap: 14 }}>
          <If
            when={!(props.step.on || Object.keys(props.step.cases ?? {}).length > 0)}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Badge size="sm" variant="info" label="Case Map" />
                <Text style={{ fontSize: 12.5, color: colors.muted, flex: 1 }}>
                  {L(
                    `Dynamic sub-workflow routing on ${props.step.on || "..."} (configure routes in Advanced).`,
                    `按 ${props.step.on || "..."} 动态路由子工作流（在「高级」中配置映射规则）。`,
                  )}
                </Text>
              </View>
            }
          >
            <Field label={L("Target workflow", "目标子工作流")}>
              <Input
                testID="wf-step-workflow-input"
                value={props.step.workflow ?? ""}
                placeholder="diagram_generator"
                onChange={(val) => props.onUpdateStep((s) => ({ ...s, workflow: val }))}
              />
            </Field>
            <If when={workspaceWorkflowOptions().length > 0}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                <Each of={workspaceWorkflowOptions()} key={(opt) => opt.value}>
                  {(opt) => (
                    <View
                      role="button"
                      accessibilityLabel={opt().value}
                      onPress={() =>
                        props.onUpdateStep((s) => ({ ...s, workflow: opt().value }))
                      }
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                      style={{
                        height: 24,
                        paddingHorizontal: 8,
                        justifyContent: "center",
                        borderRadius: corner.badge,
                        borderCurve: "continuous",
                        backgroundColor: alpha(colors.text, fill.rest),
                      }}
                    >
                      <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.code }}>
                        {opt().value}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </If>

          {/* Sub-workflow Arguments */}
          <View style={{ gap: 8 }}>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
              {L("Child workflow input (args)", "传入子工作流参数 (args)")}
            </Text>
            <Each of={Object.entries(props.step.args ?? {})} key={([k]) => k}>
              {(pair) => (
                <Field label={pair()[0]}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <Input
                        value={(() => {
                          const raw = pair()[1];
                          return typeof raw === "string" ? raw : JSON.stringify(raw ?? "");
                        })()}
                        onChange={(val) =>
                          props.onUpdateStep((s) => ({
                            ...s,
                            args: { ...(s.args ?? {}), [pair()[0]]: val },
                          }))
                        }
                      />
                    </View>
                    <IconButton
                      icon="trash"
                      size="sm"
                      label={L("Remove arg", "删除参数")}
                      onPress={() =>
                        props.onUpdateStep((s) => {
                          const nextArgs = { ...(s.args ?? {}) };
                          delete nextArgs[pair()[0]];
                          return { ...s, args: nextArgs };
                        })
                      }
                    />
                  </View>
                </Field>
              )}
            </Each>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Input
                  value={newArgKey()}
                  placeholder={L("Add input field key…", "添加入参键名…")}
                  onChange={(val) => newArgKey.set(val)}
                  onSubmit={() => {
                    const k = newArgKey().trim();
                    if (!k) return;
                    props.onUpdateStep((s) => ({
                      ...s,
                      args: { ...(s.args ?? {}), [k]: `{{input.${k}}}` },
                    }));
                    newArgKey.set("");
                  }}
                />
              </View>
              <Button
                size="sm"
                variant="outline"
                icon="plus"
                label={L("Add arg", "添加")}
                onPress={() => {
                  const k = newArgKey().trim();
                  if (!k) return;
                  props.onUpdateStep((s) => ({
                    ...s,
                    args: { ...(s.args ?? {}), [k]: `{{input.${k}}}` },
                  }));
                  newArgKey.set("");
                }}
              />
            </View>
          </View>
        </View>
      </If>

      {/* Human Input Step Inspector Basic Tier */}
      <If when={props.step.type === "input"}>
        <View style={{ gap: 14 }}>
          <Field
            label={L("Form JSON Schema (form_schema)", "表单 Schema (form_schema)")}
            description={L(
              "JSON Schema defining required human input fields before the run continues.",
              "定义运行时暂停收集人工输入的 JSON Schema。",
            )}
            error={formSchemaError() ?? undefined}
          >
            <Textarea
              testID="wf-step-form-schema-input"
              monospace
              minHeight={130}
              value={formSchemaDraft()}
              placeholder={'{\n  "type": "object",\n  "properties": { "env": { "type": "string" } },\n  "required": ["env"]\n}'}
              onChange={(val) => {
                formSchemaDraft.set(val);
                const trimmed = val.trim();
                if (!trimmed) {
                  formSchemaError.set(L("form_schema is required", "必须提供 form_schema"));
                  return;
                }
                try {
                  const parsed = JSON.parse(trimmed);
                  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                    formSchemaError.set(L("Schema must be a JSON object", "Schema 必须是 JSON 对象"));
                    return;
                  }
                  formSchemaError.set(null);
                  props.onUpdateStep((s) => ({ ...s, form_schema: parsed }));
                } catch (err) {
                  formSchemaError.set(err instanceof Error ? err.message : String(err));
                }
              }}
            />
          </Field>

          <Field label={L(`Prompt (## ${props.step.id}, optional)`, `提示说明 (## ${props.step.id}，可选)`)}>
            <Textarea
              testID="wf-step-input-prompt"
              monospace
              minHeight={88}
              value={props.doc.prompts[props.step.id] ?? ""}
              placeholder={L(
                "Optional instructions shown above the form…",
                "可选：展示在表单上方的说明文案…",
              )}
              onChange={(val) => {
                const sid = props.step.id;
                props.onUpdateDoc((prev) => ({
                  ...prev,
                  prompts: { ...prev.prompts, [sid]: val },
                }));
              }}
            />
          </Field>
        </View>
      </If>

      {/* End Step Inspector Body */}
      <If when={props.step.type === "end"}>
        <View style={{ gap: 12 }}>
          <View
            style={{
              padding: 10,
              borderRadius: corner.control,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: alpha(colors.text, 0.025),
            }}
          >
            <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.muted }}>
              {L(
                "Zero-token static exit: does not call any LLM (0ms model latency, 0 tokens). Optionally write a static or {{variable}} response below; leave blank to keep upstream output.",
                "0 Token 静态结束节点：不调用任何大模型（0 模型耗时、0 Token）。可在下方填写固定或带 {{变量}} 的返回文案，留空则沿用上一步输出并立即结束流程。",
              )}
            </Text>
          </View>

          <View style={{ gap: 6 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L(`Static output (## ${props.step.id})`, `静态返回内容 (## ${props.step.id})`)}
              </Text>
              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                {L("Click variable to insert", "点击变量插入")}
              </Text>
            </View>

            <If when={variableChips().length > 0}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                <Each of={variableChips()} key={(c) => c}>
                  {(chip) => (
                    <View
                      role="button"
                      accessibilityLabel={chip()}
                      onPress={() => appendVariableToPrompt(chip())}
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                      activeStyle={{ transform: [{ scale: press.control }] }}
                      style={{
                        height: 24,
                        paddingHorizontal: 8,
                        justifyContent: "center",
                        borderRadius: corner.badge,
                        borderCurve: "continuous",
                        backgroundColor: alpha(colors.text, fill.rest),
                        transitionProperty: "background-color, transform",
                        transitionDuration: duration.quick,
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

            <Textarea
              testID="wf-end-template-input"
              monospace
              minHeight={110}
              value={props.doc.prompts[props.step.id] ?? ""}
              placeholder={L(
                "Optional static response or {{steps.prev.output}}…",
                "可选：填写固定结束语或 {{steps.prev.output}} 模板…",
              )}
              onChange={(val) => {
                const sid = props.step.id;
                props.onUpdateDoc((prev) => ({
                  ...prev,
                  prompts: { ...prev.prompts, [sid]: val },
                }));
              }}
            />
          </View>
        </View>
      </If>

      {/* Branch Step Inspector Body */}
      <If when={props.step.type === "branch"}>
        <View style={{ gap: 14 }}>
          <View style={{ gap: 6 }}>
            <Field
              label={L("Condition expression (on)", "判断表达式 (on)")}
              description={L(
                "Template value matched against the cases below.",
                "提取上一节点输出或输入变量的值，与下方分支条件匹配。",
              )}
            >
              <Input
                testID="wf-branch-on-input"
                value={props.step.on ?? ""}
                placeholder="{{steps.analyze_intent.output.intent}}"
                onChange={(val) => props.onUpdateStep((s) => ({ ...s, on: val }))}
              />
            </Field>

            <If when={branchOnChips().length > 0}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                <Each of={branchOnChips()} key={(c) => c}>
                  {(chip) => (
                    <View
                      role="button"
                      accessibilityLabel={chip()}
                      onPress={() => props.onUpdateStep((s) => ({ ...s, on: chip() }))}
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
                      style={{
                        height: 24,
                        paddingHorizontal: 8,
                        justifyContent: "center",
                        borderRadius: corner.badge,
                        borderCurve: "continuous",
                        backgroundColor: alpha(colors.text, fill.rest),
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

          {/* Branch Cases */}
          <View style={{ gap: 8 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L("Cases (match value → target step)", "分支路由 (匹配值 → 目标步骤)")}
              </Text>
              <View style={{ flexDirection: "row", gap: 6 }}>
                <If when={!caseRows().some((r) => r.key.trim() === "default")}>
                  <Button
                    size="sm"
                    variant="ghost"
                    label={L("+ default", "+ 默认分支")}
                    onPress={() => {
                      const fallbackTarget = branchTargetOptions()[0]?.value ?? "";
                      const next = [
                        ...caseRows(),
                        {
                          rowId: createCaseRowId(),
                          key: "default",
                          target: fallbackTarget,
                        },
                      ];
                      caseRows.set(next);
                      props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                    }}
                  />
                </If>
                <Button
                  size="sm"
                  variant="outline"
                  icon="plus"
                  label={L("Add case", "添加分支")}
                  testID="wf-branch-add-case-btn"
                  onPress={() => {
                    const fallbackTarget = branchTargetOptions()[0]?.value ?? "";
                    const next = [
                      ...caseRows(),
                      {
                        rowId: createCaseRowId(),
                        key: `case_${caseRows().length + 1}`,
                        target: fallbackTarget,
                      },
                    ];
                    caseRows.set(next);
                    props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                  }}
                />
              </View>
            </View>

            {/* Native empty / non-empty quick-hint chips */}
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                flexWrap: "wrap",
                gap: 5,
              }}
            >
              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                {L("Quick match:", "快捷匹配：")}
              </Text>
              <Each of={["__empty__", "__non_empty__", "true", "false"]} key={(k) => k}>
                {(matchKey) => {
                  const exists = () => caseRows().some((r) => r.key.trim() === matchKey());
                  return (
                    <View
                      role="button"
                      testID={`wf-branch-quick-case-${matchKey()}`}
                      accessibilityLabel={matchKey()}
                      onPress={() => {
                        if (exists()) return;
                        const fallbackTarget =
                          matchKey() === "__empty__"
                            ? (branchTargetOptions().find((o) => o.value === "__end__")?.value ??
                              branchTargetOptions()[0]?.value ??
                              "")
                            : (branchTargetOptions()[0]?.value ?? "");
                        const next = [
                          ...caseRows(),
                          {
                            rowId: createCaseRowId(),
                            key: matchKey(),
                            target: fallbackTarget,
                          },
                        ];
                        caseRows.set(next);
                        props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                      }}
                      hoverStyle={
                        exists() ? undefined : { backgroundColor: alpha(colors.text, fill.hover) }
                      }
                      style={{
                        height: 22,
                        paddingHorizontal: 7,
                        justifyContent: "center",
                        borderRadius: corner.badge,
                        borderCurve: "continuous",
                        opacity: exists() ? 0.5 : 1,
                        backgroundColor: exists()
                          ? tints.info
                          : alpha(colors.text, fill.rest),
                      }}
                    >
                      <Text
                        style={{
                          fontFamily: mono,
                          fontSize: 11,
                          color: exists() ? colors.info : colors.code,
                        }}
                      >
                        {`+ ${matchKey()}`}
                      </Text>
                    </View>
                  );
                }}
              </Each>
            </View>
            <Text style={{ fontSize: 11.5, color: colors.faint }}>
              {L(
                'Native match: "__empty__" (or "") matches blank values; "__non_empty__" matches any non-blank value.',
                '原生匹配："__empty__"（或空串 ""）匹配空值；"__non_empty__" 匹配任意非空值。',
              )}
            </Text>

            <Each of={caseRows()} key={(r) => String(r.rowId)}>
              {(row, rowIdx) => {
                const tail = () => resolveBranchCaseTail(props.doc.steps, row().target);
                const sharedCounts = () =>
                  computeSharedBranchTailCounts(
                    props.doc.steps,
                    caseRows().map((r) => r.target),
                  );
                const branchThenOptions = () => {
                  const t = tail();
                  const opts = [
                    { value: "__end__", title: L("End run", "结束运行") },
                  ];
                  for (const s of props.doc.steps) {
                    if (s.id === props.step.id || s.id === t.tailStepId) continue;
                    opts.push({
                      value: s.id,
                      title: L(`Continue to ${s.id}`, `继续执行 ${s.id}`),
                    });
                  }
                  if (!t.editable && t.value !== "__end__" && t.value !== "__fallthrough__" && !opts.some((o) => o.value === t.value)) {
                    opts.push({
                      value: t.value,
                      title: L(`Branch via ${t.value}`, `由 ${t.value} 继续分支`),
                    });
                  }
                  return opts;
                };
                return (
                  <View style={{ gap: 4 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                      <View style={{ flex: 1, minWidth: 96 }}>
                        <Input
                          value={row().key}
                          placeholder={L(
                            "Match value (e.g. __empty__, default)",
                            "匹配值（如 __empty__、default）",
                          )}
                          onChange={(val) => {
                            const next = caseRows().map((r) =>
                              r.rowId === row().rowId ? { ...r, key: val } : r,
                            );
                            caseRows.set(next);
                            props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                          }}
                        />
                      </View>
                      <Text style={{ fontSize: 13, color: colors.faint }}>→</Text>
                      <View style={{ flex: 1, minWidth: 112 }}>
                        <SelectField
                          size="sm"
                          value={row().target || null}
                          items={branchTargetOptions()}
                          searchable={branchTargetOptions().length > 5}
                          placeholder={L("Target step", "选择目标步骤")}
                          onChange={(val) => {
                            if (!val) return;
                            const next = caseRows().map((r) =>
                              r.rowId === row().rowId ? { ...r, target: val } : r,
                            );
                            caseRows.set(next);
                            props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                          }}
                        />
                      </View>
                      <Text style={{ fontSize: 12, color: colors.faint }}>
                        {L("Then", "然后")}
                      </Text>
                      <View style={{ flex: 1, minWidth: 126 }}>
                        <SelectField
                          size="sm"
                          testID={`wf-branch-then-${rowIdx()}`}
                          value={tail().value === "__fallthrough__" ? null : tail().value}
                          items={branchThenOptions()}
                          disabled={!tail().editable}
                          placeholder={L("Then… (required)", "后续动作（必选）")}
                          onChange={(choice) => {
                            const tid = tail().tailStepId;
                            if (!choice || !tid) return;
                            props.onUpdateDoc((prev) => ({
                              ...prev,
                              steps: applyBranchThen(prev.steps, tid, choice),
                            }));
                          }}
                        />
                      </View>
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Remove case", "删除分支")}
                        onPress={() => {
                          const next = caseRows().filter((r) => r.rowId !== row().rowId);
                          caseRows.set(next);
                          props.onUpdateStep((s) => ({ ...s, cases: rowsToCases(next, true) }));
                        }}
                      />
                    </View>
                    <If
                      when={Boolean(
                        tail().tailStepId && (sharedCounts()[tail().tailStepId!] ?? 0) >= 2,
                      )}
                    >
                      <Text style={{ fontSize: 11.5, color: colors.muted, paddingLeft: 4 }}>
                        {L(
                          `Shared tail \`${tail().tailStepId}\`: changing "Then" updates every case ending at this step.`,
                          `多个分支共用尾节点 \`${tail().tailStepId}\`：修改「然后」会同步更新所有到达该步骤的分支。`,
                        )}
                      </Text>
                    </If>
                  </View>
                );
              }}
            </Each>
          </View>
        </View>
      </If>

      {/* Action Steps Advanced Tier */}
      <If when={props.step.type !== "branch" && props.step.type !== "end"}>
        <AdvancedSection
          testID="wf-step-advanced"
          configuredCount={countStepAdvancedConfig(props.step)}
          resetKey={`${props.doc.name}:${props.step.id}`}
        >
          <View style={{ gap: 14 }}>
            {/* LLM-specific Advanced */}
            <If when={props.step.type === "llm"}>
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
                  </View>
                  <View style={{ flex: 1, minWidth: 110 }}>
                    <Field label={L("Temperature", "温度（可选）")}>
                      <Input
                        value={tempDraft()}
                        placeholder={L("Default", "默认")}
                        onChange={(val) => {
                          tempDraft.set(val);
                          const trimmed = val.trim();
                          if (!trimmed) {
                            props.onUpdateStep((s) => ({ ...s, temperature: undefined }));
                            return;
                          }
                          const num = Number(trimmed);
                          if (Number.isFinite(num) && num >= 0 && num <= 2) {
                            props.onUpdateStep((s) => ({ ...s, temperature: num }));
                          }
                        }}
                      />
                    </Field>
                  </View>
                </View>

                <Field
                  label={L("Allowed tools (whitelist)", "允许调用的工具（白名单）")}
                  description={L(
                    "Click pills to allow this LLM step to invoke specific tools, or toggle `<mcp>.*` for an entire MCP server.",
                    "点击切换工具白名单；支持对整个 MCP 服务一键开启 `<mcp>.*` 通配权限。",
                  )}
                >
                  <If
                    when={props.tools.length > 0}
                    else={
                      <Text style={{ fontSize: 12.5, color: colors.faint }}>
                        {L("No tools registered in this workspace.", "当前工作区尚未配置工具。")}
                      </Text>
                    }
                  >
                    <View style={{ gap: 10 }}>
                      <If when={(props.step.tools ?? []).includes("*")}>
                        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                          <View
                            role="button"
                            testID="wf-tool-wildcard-all"
                            accessibilityLabel="*"
                            accessibilityState={{ checked: true }}
                            onPress={() =>
                              props.onUpdateStep((s) => ({
                                ...s,
                                tools: (s.tools ?? []).filter((t) => t !== "*"),
                              }))
                            }
                            hoverStyle={{ backgroundColor: tints.info }}
                            activeStyle={{ transform: [{ scale: press.control }] }}
                            style={{
                              height: 28,
                              paddingHorizontal: 10,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 5,
                              borderRadius: corner.control,
                              borderCurve: "continuous",
                              borderWidth: 1,
                              borderColor: alpha(colors.info, 0.5),
                              backgroundColor: tints.info,
                            }}
                          >
                            <Icon name="check" size={12} tint={colors.info} />
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 12,
                                fontWeight: "600",
                                color: colors.info,
                              }}
                            >
                              {L("All tools (*)", "全部工具 (*)")}
                            </Text>
                          </View>
                        </View>
                      </If>

                      <If when={localAllowedTools().length > 0}>
                        <View style={{ gap: 6 }}>
                          <If when={mcpAllowedToolGroups().length > 0}>
                            <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                              {L("Local tools", "本地工具")}
                            </Text>
                          </If>
                          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                            <Each of={localAllowedTools()} key={(t) => t.name}>
                              {(tool) => renderAllowedToolPill(tool, null, () => [], () => tool().name)}
                            </Each>
                          </View>
                        </View>
                      </If>

                      <Each of={mcpAllowedToolGroups()} key={(g) => g.server}>
                        {(group) => {
                          const serverNames = () => group().tools.map((t) => t.name);
                          const hasWildcard = () =>
                            (props.step.tools ?? []).includes(`${group().server}.*`);
                          const selectedCount = () =>
                            group().tools.filter((t) =>
                              isToolAllowedByWhitelist(props.step.tools, t.name, group().server),
                            ).length;
                          return (
                            <View
                              style={{
                                padding: 8,
                                gap: 8,
                                borderRadius: corner.control,
                                borderCurve: "continuous",
                                borderWidth: 1,
                                borderColor: hasWildcard() ? alpha(colors.info, 0.4) : cardEdge(),
                                backgroundColor: alpha(colors.text, 0.02),
                              }}
                            >
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                  gap: 8,
                                  flexWrap: "wrap",
                                }}
                              >
                                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                                  <Badge size="sm" variant="neutral" label="MCP" />
                                  <Text
                                    style={{
                                      fontFamily: mono,
                                      fontSize: 12.5,
                                      fontWeight: "600",
                                      color: colors.text,
                                    }}
                                  >
                                    {group().server}
                                  </Text>
                                  <Text
                                    style={{
                                      fontSize: 11.5,
                                      fontVariant: ["tabular-nums"],
                                      color: colors.faint,
                                    }}
                                  >
                                    {`${selectedCount()}/${group().tools.length}`}
                                  </Text>
                                </View>
                                <View
                                  role="button"
                                  testID={`wf-mcp-wildcard-${group().server}`}
                                  accessibilityLabel={`${group().server}.*`}
                                  accessibilityState={{ checked: hasWildcard() }}
                                  onPress={() => toggleMcpWildcard(group().server, serverNames())}
                                  hoverStyle={{
                                    backgroundColor: hasWildcard()
                                      ? tints.info
                                      : alpha(colors.text, fill.ghostHover),
                                  }}
                                  activeStyle={{ transform: [{ scale: press.control }] }}
                                  style={{
                                    height: 24,
                                    paddingHorizontal: 9,
                                    flexDirection: "row",
                                    alignItems: "center",
                                    gap: 4,
                                    borderRadius: corner.badge,
                                    borderCurve: "continuous",
                                    borderWidth: 1,
                                    borderColor: hasWildcard()
                                      ? alpha(colors.info, 0.55)
                                      : colors.border,
                                    backgroundColor: hasWildcard() ? tints.info : colors.surface,
                                    transitionProperty: "background-color, border-color, transform",
                                    transitionDuration: duration.quick,
                                  }}
                                >
                                  <If when={hasWildcard()}>
                                    <Icon name="check" size={11} tint={colors.info} />
                                  </If>
                                  <Text
                                    style={{
                                      fontFamily: mono,
                                      fontSize: 11.5,
                                      fontWeight: hasWildcard() ? "600" : "500",
                                      color: hasWildcard() ? colors.info : colors.muted,
                                    }}
                                  >
                                    {hasWildcard()
                                      ? L(`${group().server}.* (All)`, `${group().server}.*（全部）`)
                                      : L(`Allow all (${group().server}.*)`, `允许全部 (${group().server}.*)`)}
                                  </Text>
                                </View>
                              </View>

                              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                                <Each of={group().tools} key={(t) => t.name}>
                                  {(tool) =>
                                    renderAllowedToolPill(tool, group().server, serverNames, () => {
                                      const prefix = `${group().server}.`;
                                      const fullName = tool().name;
                                      return fullName.startsWith(prefix)
                                        ? fullName.slice(prefix.length)
                                        : fullName;
                                    })
                                  }
                                </Each>
                              </View>
                            </View>
                          );
                        }}
                      </Each>
                    </View>
                  </If>
                </Field>

                {/* Callable Workflows as Tools (Phase 2 workflows:) */}
                <Field
                  label={L("Callable workflows (workflows)", "可作为工具调用的工作流 (workflows)")}
                  description={L(
                    "Only workflows declaring description, input_schema, and output_schema can be called by an LLM.",
                    "仅显示同时声明了 description、input_schema 和 output_schema 的可复用工作流。",
                  )}
                >
                  <If
                    when={(() => {
                      const avail = (props.workflows ?? [])
                        .filter((w) => w.callable_as_tool && w.name !== props.doc.name)
                        .map((w) => w.name);
                      const selected = props.step.workflows ?? [];
                      return avail.length > 0 || selected.length > 0;
                    })()}
                    else={
                      <Text style={{ fontSize: 12.5, color: colors.faint }}>
                        {L(
                          "No callable workflows in this workspace yet.",
                          "当前工作区暂无满足契约（描述+输入/输出 Schema）的工作流。",
                        )}
                      </Text>
                    }
                  >
                    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                      <Each
                        of={(() => {
                          const set = new Set<string>(props.step.workflows ?? []);
                          for (const w of props.workflows ?? []) {
                            if (w.callable_as_tool && w.name !== props.doc.name) {
                              set.add(w.name);
                            }
                          }
                          return Array.from(set).sort();
                        })()}
                        key={(name) => name}
                      >
                        {(wfName) => {
                          const active = () => (props.step.workflows ?? []).includes(wfName());
                          return (
                            <View
                              role="button"
                              testID={`wf-step-callable-wf-${wfName()}`}
                              accessibilityLabel={wfName()}
                              accessibilityState={{ checked: active() }}
                              onPress={() =>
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
                              hoverStyle={{
                                backgroundColor: active()
                                  ? tints.info
                                  : alpha(colors.text, fill.ghostHover),
                              }}
                              activeStyle={{ transform: [{ scale: press.control }] }}
                              style={{
                                height: 28,
                                paddingHorizontal: 10,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 5,
                                borderRadius: corner.control,
                                borderCurve: "continuous",
                                borderWidth: 1,
                                borderColor: active() ? alpha(colors.info, 0.5) : colors.border,
                                backgroundColor: active() ? tints.info : colors.inset,
                              }}
                            >
                              <If when={active()}>
                                <Icon name="check" size={12} tint={colors.info} />
                              </If>
                              <Text
                                style={{
                                  fontFamily: mono,
                                  fontSize: 12,
                                  fontWeight: active() ? "600" : "400",
                                  color: active() ? colors.info : colors.text,
                                }}
                              >
                                {`wf.${wfName()}`}
                              </Text>
                            </View>
                          );
                        }}
                      </Each>
                    </View>
                  </If>
                </Field>
              </View>
            </If>

            {/* Tool-specific Advanced: Case Map dispatch */}
            <If when={props.step.type === "tool"}>
              <View style={{ gap: 10 }}>
                <Field label={L("Dispatch mode", "调度模式")}>
                  <Segmented
                    size="small"
                    fill
                    value={
                      props.step.on || Object.keys(props.step.cases ?? {}).length > 0
                        ? "dynamic"
                        : "static"
                    }
                    options={[
                      { value: "static", label: L("Single tool", "指定单个工具") },
                      { value: "dynamic", label: L("Case Map (on/cases)", "按表达式动态映射") },
                    ]}
                    onChange={(mode) => {
                      if (mode === "static") {
                        caseRows.set([]);
                        props.onUpdateStep((s) => ({
                          ...s,
                          tool: s.tool ?? toolOptions()[0]?.value ?? "",
                          on: undefined,
                          cases: undefined,
                        }));
                      } else {
                        const fallbackTool = props.step.tool || toolOptions()[0]?.value || "";
                        const nextCases =
                          caseRows().length > 0
                            ? caseRows()
                            : [
                                {
                                  rowId: createCaseRowId(),
                                  key: "default",
                                  target: fallbackTool,
                                },
                              ];
                        caseRows.set(nextCases);
                        props.onUpdateStep((s) => ({
                          ...s,
                          tool: undefined,
                          on: s.on || "{{input.channel}}",
                          cases: rowsToCases(nextCases),
                        }));
                      }
                    }}
                  />
                </Field>

                <If when={Boolean(props.step.on || Object.keys(props.step.cases ?? {}).length > 0)}>
                  <View style={{ gap: 10 }}>
                    <Field label={L("Dispatch expression (on)", "映射表达式 (on)")}>
                      <Input
                        testID="wf-tool-case-on-input"
                        value={props.step.on ?? ""}
                        placeholder="{{input.channel}}"
                        onChange={(val) => props.onUpdateStep((s) => ({ ...s, on: val }))}
                      />
                    </Field>
                    <View style={{ gap: 8 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          justifyContent: "space-between",
                        }}
                      >
                        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                          {L("Tool routes (value → tool)", "工具映射 (匹配值 → 工具名称)")}
                        </Text>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="plus"
                          label={L("Add route", "添加映射")}
                          onPress={() => {
                            const next = [
                              ...caseRows(),
                              {
                                rowId: createCaseRowId(),
                                key: `case_${caseRows().length + 1}`,
                                target: toolOptions()[0]?.value ?? "",
                              },
                            ];
                            caseRows.set(next);
                            props.onUpdateStep((s) => ({
                              ...s,
                              cases: rowsToCases(next),
                            }));
                          }}
                        />
                      </View>
                      <Each of={caseRows()} key={(r) => String(r.rowId)}>
                        {(row) => (
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <View style={{ flex: 1, minWidth: 90 }}>
                              <Input
                                value={row().key}
                                placeholder="default"
                                onChange={(val) => {
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, key: val } : r,
                                  );
                                  caseRows.set(next);
                                  props.onUpdateStep((s) => ({
                                    ...s,
                                    cases: rowsToCases(next),
                                  }));
                                }}
                              />
                            </View>
                            <Text style={{ fontSize: 13, color: colors.faint }}>⇒</Text>
                            <View style={{ flex: 1, minWidth: 120 }}>
                              <SelectField
                                value={row().target || null}
                                items={toolOptions()}
                                searchable={toolOptions().length > 5}
                                placeholder={L("Select tool", "选择工具")}
                                onChange={(val) => {
                                  if (!val) return;
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, target: val } : r,
                                  );
                                  caseRows.set(next);
                                  props.onUpdateStep((s) => ({
                                    ...s,
                                    cases: rowsToCases(next),
                                  }));
                                }}
                              />
                            </View>
                            <IconButton
                              icon="trash"
                              size="sm"
                              label={L("Remove route", "删除映射")}
                              onPress={() => {
                                const next = caseRows().filter((r) => r.rowId !== row().rowId);
                                caseRows.set(next);
                                props.onUpdateStep((s) => ({
                                  ...s,
                                  cases: rowsToCases(next),
                                }));
                              }}
                            />
                          </View>
                        )}
                      </Each>
                    </View>
                  </View>
                </If>
              </View>
            </If>

            {/* Sub-workflow-specific Advanced: Case Map dispatch */}
            <If when={props.step.type === "workflow"}>
              <View style={{ gap: 10 }}>
                <Field label={L("Dispatch mode", "调度模式")}>
                  <Segmented
                    size="small"
                    fill
                    value={
                      props.step.on || Object.keys(props.step.cases ?? {}).length > 0
                        ? "dynamic"
                        : "static"
                    }
                    options={[
                      { value: "static", label: L("Single target", "指定单个子工作流") },
                      { value: "dynamic", label: L("Case Map (on/cases)", "按表达式动态路由") },
                    ]}
                    onChange={(mode) => {
                      if (mode === "static") {
                        caseRows.set([]);
                        props.onUpdateStep((s) => ({
                          ...s,
                          workflow:
                            s.workflow ?? workspaceWorkflowOptions()[0]?.value ?? "sub_workflow",
                          on: undefined,
                          cases: undefined,
                        }));
                      } else {
                        const fallbackWf = workspaceWorkflowOptions()[0]?.value ?? "sub_workflow";
                        const nextCases =
                          caseRows().length > 0
                            ? caseRows()
                            : [
                                {
                                  rowId: createCaseRowId(),
                                  key: "default",
                                  target: fallbackWf,
                                },
                              ];
                        caseRows.set(nextCases);
                        props.onUpdateStep((s) => ({
                          ...s,
                          workflow: undefined,
                          on: s.on || "{{input.intent}}",
                          cases: rowsToCases(nextCases),
                        }));
                      }
                    }}
                  />
                </Field>

                <If when={Boolean(props.step.on || Object.keys(props.step.cases ?? {}).length > 0)}>
                  <View style={{ gap: 10 }}>
                    <Field label={L("Dispatch expression (on)", "路由表达式 (on)")}>
                      <Input
                        value={props.step.on ?? ""}
                        placeholder="{{steps.classify_intent.output.intent}}"
                        onChange={(val) => props.onUpdateStep((s) => ({ ...s, on: val }))}
                      />
                    </Field>
                    <View style={{ gap: 8 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          justifyContent: "space-between",
                        }}
                      >
                        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                          {L(
                            "Workflow routes (value → workflow)",
                            "子工作流映射 (匹配值 → 工作流名称)",
                          )}
                        </Text>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="plus"
                          label={L("Add route", "添加映射")}
                          onPress={() => {
                            const next = [
                              ...caseRows(),
                              {
                                rowId: createCaseRowId(),
                                key: `intent_${caseRows().length + 1}`,
                                target: workspaceWorkflowOptions()[0]?.value ?? "",
                              },
                            ];
                            caseRows.set(next);
                            props.onUpdateStep((s) => ({
                              ...s,
                              cases: rowsToCases(next),
                            }));
                          }}
                        />
                      </View>
                      <Each of={caseRows()} key={(r) => String(r.rowId)}>
                        {(row) => (
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <View style={{ flex: 1, minWidth: 90 }}>
                              <Input
                                value={row().key}
                                placeholder="default"
                                onChange={(val) => {
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, key: val } : r,
                                  );
                                  caseRows.set(next);
                                  props.onUpdateStep((s) => ({
                                    ...s,
                                    cases: rowsToCases(next),
                                  }));
                                }}
                              />
                            </View>
                            <Text style={{ fontSize: 13, color: colors.faint }}>⇒</Text>
                            <View style={{ flex: 1, minWidth: 120 }}>
                              <Input
                                value={row().target}
                                placeholder="target_workflow"
                                onChange={(val) => {
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, target: val } : r,
                                  );
                                  caseRows.set(next);
                                  props.onUpdateStep((s) => ({
                                    ...s,
                                    cases: rowsToCases(next),
                                  }));
                                }}
                              />
                            </View>
                            <IconButton
                              icon="trash"
                              size="sm"
                              label={L("Remove route", "删除映射")}
                              onPress={() => {
                                const next = caseRows().filter((r) => r.rowId !== row().rowId);
                                caseRows.set(next);
                                props.onUpdateStep((s) => ({
                                  ...s,
                                  cases: rowsToCases(next),
                                }));
                              }}
                            />
                          </View>
                        )}
                      </Each>
                    </View>
                  </View>
                </If>
              </View>
            </If>

            {/* Action Modifiers: Fan-out, item_var, Checkpoint, Concurrency & Parallel group (not valid on `input`) */}
            <If when={props.step.type !== "input"}>
              <View style={{ gap: 14 }}>
                <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                  <View style={{ flex: 1, minWidth: 160 }}>
                    <Field label={L("Fan-out array (foreach)", "批量遍历列表 (foreach)")}>
                      <Input
                        testID="wf-step-foreach-input"
                        value={props.step.foreach ?? ""}
                        placeholder="{{steps.extract.output.items}}"
                        onChange={(val) =>
                          props.onUpdateStep((s) => ({
                            ...s,
                            foreach: val.trim() ? val : undefined,
                          }))
                        }
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1, minWidth: 110 }}>
                    <Field label={L("Item variable (item_var)", "迭代变量名")}>
                      <Input
                        testID="wf-step-item-var-input"
                        value={props.step.item_var ?? ""}
                        placeholder="item"
                        onChange={(val) =>
                          props.onUpdateStep((s) => ({
                            ...s,
                            item_var: val.trim() && val.trim() !== "item" ? val.trim() : undefined,
                          }))
                        }
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1, minWidth: 160 }}>
                    <Field label={L("Checkpoint key (dedup)", "去重键 (checkpoint_key)")}>
                      <Input
                        testID="wf-step-checkpoint-input"
                        value={props.step.checkpoint_key ?? ""}
                        placeholder="{{item.dedup_key}}"
                        onChange={(val) =>
                          props.onUpdateStep((s) => ({
                            ...s,
                            checkpoint_key: val.trim() ? val : undefined,
                          }))
                        }
                      />
                    </Field>
                  </View>
                </View>

                <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                  <View style={{ flex: 1, minWidth: 130 }}>
                    <Field label={L("Fan-out concurrency (1..16)", "并发数 concurrency (1..16)")}>
                      <Input
                        testID="wf-step-concurrency-input"
                        value={concurrencyDraft()}
                        placeholder="1"
                        onChange={(val) => {
                          concurrencyDraft.set(val);
                          const t = val.trim();
                          if (!t) {
                            props.onUpdateStep((s) => ({ ...s, concurrency: undefined }));
                            return;
                          }
                          const n = Number(t);
                          if (Number.isInteger(n) && n >= 1) {
                            props.onUpdateStep((s) => ({ ...s, concurrency: n }));
                          }
                        }}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1, minWidth: 160 }}>
                    <Field label={L("Parallel group (parallel)", "并行组名 (parallel)")}>
                      <Input
                        testID="wf-step-parallel-input"
                        value={props.step.parallel ?? ""}
                        placeholder="e.g. gather"
                        onChange={(val) =>
                          props.onUpdateStep((s) => ({
                            ...s,
                            parallel: val.trim() ? val : undefined,
                          }))
                        }
                      />
                    </Field>
                  </View>
                </View>
              </View>
            </If>

            {/* Resilience: timeout, retry, on_error */}
            <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 130 }}>
                <Field label={L("Attempt timeout", "单次超时 (timeout)")}>
                  <Input
                    testID="wf-step-timeout-input"
                    value={props.step.timeout ?? ""}
                    placeholder="e.g. 500ms, 15s"
                    onChange={(val) =>
                      props.onUpdateStep((s) => ({
                        ...s,
                        timeout: val.trim() ? val : undefined,
                      }))
                    }
                  />
                </Field>
              </View>
              <If when={props.step.type !== "input"}>
                <View style={{ flex: 1, minWidth: 110 }}>
                  <Field label={L("Retry attempts", "重试总次数 (1..10)")}>
                    <Input
                      testID="wf-step-retry-attempts-input"
                      value={retryMaxDraft()}
                      placeholder="1 (none)"
                      onChange={(val) => {
                        retryMaxDraft.set(val);
                        const trimmed = val.trim();
                        if (!trimmed) {
                          props.onUpdateStep((s) => ({ ...s, retry: undefined }));
                          return;
                        }
                        const n = Number.parseInt(trimmed, 10);
                        if (Number.isFinite(n) && n >= 1 && n <= 10) {
                          const backoff = retryBackoffDraft().trim() || "1s";
                          props.onUpdateStep((s) => ({
                            ...s,
                            retry: backoff === "1s" ? n : { max_attempts: n, backoff },
                          }));
                        }
                      }}
                    />
                  </Field>
                </View>
                <If when={Boolean(retryMaxDraft().trim())}>
                  <View style={{ flex: 1, minWidth: 110 }}>
                    <Field label={L("Retry backoff", "重试退避 (backoff)")}>
                    <Input
                      testID="wf-step-retry-backoff-input"
                      value={retryBackoffDraft()}
                      placeholder="1s"
                      onChange={(val) => {
                        retryBackoffDraft.set(val);
                        const n = Number.parseInt(retryMaxDraft().trim(), 10);
                        if (!Number.isFinite(n) || n < 1 || n > 10) return;
                        const backoff = val.trim() || "1s";
                        props.onUpdateStep((s) => ({
                          ...s,
                          retry: backoff === "1s" ? n : { max_attempts: n, backoff },
                        }));
                      }}
                    />
                    </Field>
                  </View>
                </If>
              </If>
              <View style={{ flex: 1, minWidth: 160 }}>
                <Field label={L("On error fallback (on_error)", "异常跳转 (on_error)")}>
                  <SelectField
                    testID="wf-step-on-error-select"
                    value={props.step.on_error ?? "__none__"}
                    items={onLimitOptions()}
                    searchable={onLimitOptions().length > 5}
                    onChange={(val) =>
                      props.onUpdateStep((s) => ({
                        ...s,
                        on_error: !val || val === "__none__" ? undefined : val,
                      }))
                    }
                  />
                </Field>
              </View>
            </View>

            {/* Shared Flow Controls: next, append_context, terminal, max_visits */}
            <Field label={L("Next step", "下一步跳转 (next)")}>
              <SelectField
                value={props.step.next ?? "__auto__"}
                items={nextStepOptions()}
                searchable={nextStepOptions().length > 5}
                onChange={(val) =>
                  props.onUpdateStep((s) => ({
                    ...s,
                    next: !val || val === "__auto__" ? undefined : val,
                  }))
                }
              />
            </Field>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 20, flexWrap: "wrap" }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Switch
                  testID="wf-step-append-context-switch"
                  checked={Boolean(props.step.append_context)}
                  label={L("Append to {{context}}", "追加到 {{context}}")}
                  onChange={(checked) => props.onUpdateStep((s) => ({ ...s, append_context: checked }))}
                />
                <Text style={{ fontSize: 13, color: colors.text }}>
                  {L("Append output to Evidence Log", "输出追加到 {{context}}")}
                </Text>
              </View>

              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Switch
                  testID="wf-step-terminal-switch"
                  checked={Boolean(props.step.terminal)}
                  label={L("Terminal step", "终止步骤")}
                  onChange={(checked) => props.onUpdateStep((s) => ({ ...s, terminal: checked }))}
                />
                <Text style={{ fontSize: 13, color: colors.text }}>
                  {L("Terminal step (end workflow)", "终止步骤（结束工作流）")}
                </Text>
              </View>
            </View>

            <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 160 }}>
                <Field
                  label={L("Loop Budget (max_visits)", "循环上限 (max_visits)")}
                  description={L("Leave blank for unlimited", "留空则受全局 max_workflow_steps 限制")}
                >
                  <Input
                    testID="wf-step-max-visits-input"
                    value={maxVisitsDraft()}
                    placeholder={L("e.g. 3", "例如 3")}
                    onChange={(val) => {
                      maxVisitsDraft.set(val);
                      const trimmed = val.trim();
                      if (!trimmed) {
                        props.onUpdateStep((s) => ({
                          ...s,
                          max_visits: undefined,
                          on_limit: undefined,
                        }));
                        return;
                      }
                      const n = Number.parseInt(trimmed, 10);
                      if (Number.isFinite(n) && n >= 1) {
                        props.onUpdateStep((s) => ({ ...s, max_visits: n }));
                      }
                    }}
                  />
                </Field>
              </View>
              <If when={typeof props.step.max_visits === "number"}>
                <View style={{ flex: 1, minWidth: 180 }}>
                  <Field
                    label={L("On limit fallback (on_limit)", "超限兜底跳转 (on_limit)")}
                    description={L("Step jumped to when budget exhausted", "达到轮次上限后优雅跳转的目标步骤")}
                  >
                    <SelectField
                      testID="wf-step-on-limit-select"
                      value={props.step.on_limit ?? "__none__"}
                      items={onLimitOptions()}
                      searchable={onLimitOptions().length > 5}
                      onChange={(val) =>
                        props.onUpdateStep((s) => ({
                          ...s,
                          on_limit: !val || val === "__none__" ? undefined : val,
                        }))
                      }
                    />
                  </Field>
                </View>
              </If>
            </View>

            {/* Shared State Writes (set_state) */}
            <View style={{ gap: 8 }}>
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L("State updates (set_state)", "写入共享状态 (set_state)")}
              </Text>
              <Each of={Object.entries(props.step.set_state ?? {})} key={([k]) => k}>
                {(pair) => (
                  <Field label={pair()[0]}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <View style={{ flex: 1, minWidth: 0 }}>
                        <Input
                          value={(() => {
                            const raw = pair()[1];
                            return typeof raw === "string" ? raw : JSON.stringify(raw ?? "");
                          })()}
                          onChange={(val) =>
                            props.onUpdateStep((s) => ({
                              ...s,
                              set_state: { ...(s.set_state ?? {}), [pair()[0]]: val },
                            }))
                          }
                        />
                      </View>
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Remove state key", "删除状态字段")}
                        onPress={() =>
                          props.onUpdateStep((s) => {
                            const nextState = { ...(s.set_state ?? {}) };
                            delete nextState[pair()[0]];
                            return {
                              ...s,
                              set_state: Object.keys(nextState).length > 0 ? nextState : undefined,
                            };
                          })
                        }
                      />
                    </View>
                  </Field>
                )}
              </Each>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Input
                    value={newSetStateKey()}
                    placeholder={L("Add state key (e.g. summary)…", "添加状态键名（如 summary）…")}
                    onChange={(val) => newSetStateKey.set(val)}
                    onSubmit={() => {
                      const k = newSetStateKey().trim();
                      if (!k) return;
                      const sid = props.step.id;
                      props.onUpdateStep((s) => ({
                        ...s,
                        set_state: { ...(s.set_state ?? {}), [k]: `{{steps.${sid}.output}}` },
                      }));
                      newSetStateKey.set("");
                    }}
                  />
                </View>
                <Button
                  size="sm"
                  variant="outline"
                  icon="plus"
                  label={L("Add state", "添加")}
                  onPress={() => {
                    const k = newSetStateKey().trim();
                    if (!k) return;
                    const sid = props.step.id;
                    props.onUpdateStep((s) => ({
                      ...s,
                      set_state: { ...(s.set_state ?? {}), [k]: `{{steps.${sid}.output}}` },
                    }));
                    newSetStateKey.set("");
                  }}
                />
              </View>
            </View>
          </View>
        </AdvancedSection>
      </If>
    </View>
  );
}
