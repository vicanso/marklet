import { effect, signal, Text, untracked, View } from "nsh";
import { L } from "../../../lib/i18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../../lib/workflowSerializer";
import type {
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
  cardEdge,
  colors,
  corner,
  duration,
  Field,
  fill,
  Icon,
  mono,
  NumberField,
  press,
  SelectField,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../../ui";
import {
  buildStepModelOptions,
  buildVariableChips,
  DEFAULT_OUTPUT_SCHEMA_TEMPLATE,
  groupMcpTools,
  isToolAllowedByWhitelist,
  mcpServerOfTool,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
} from "../helpers";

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
    </View>
  );
}

export interface LlmBasicSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  stepIndex: number;
  hydrateVersion: number;
  inputRows: InputFieldSchemaRow[];
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function LlmBasicSection(props: LlmBasicSectionProps) {
  const outputSchemaOpen = signal(false);
  const outputSchemaDraft = signal("");
  const outputSchemaError = signal<string | null>(null);

  let lastSyncedStepId: string | null = null;
  let lastSyncedVersion = -1;

  effect(() => {
    const sid = props.step.id;
    const ver = props.hydrateVersion;
    if (sid === lastSyncedStepId && ver === lastSyncedVersion) return;
    lastSyncedStepId = sid;
    lastSyncedVersion = ver;
    const step = untracked(() => props.step);
    if (step.output_schema && typeof step.output_schema === "object") {
      outputSchemaDraft.set(JSON.stringify(step.output_schema, null, 2));
      outputSchemaOpen.set(true);
    } else {
      outputSchemaDraft.set("");
      outputSchemaOpen.set(false);
    }
    outputSchemaError.set(null);
  });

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
  );
}

export interface LlmAdvancedSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function LlmAdvancedSection(props: LlmAdvancedSectionProps) {
  const stepModelOptions = () =>
    buildStepModelOptions(props.models, props.secrets, props.doc.model);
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

  const renderAllowedToolChip = (
    tool: () => UnifiedToolInfo,
    mcpServer: string | null,
    serverToolNames: () => string[],
    displayLabel: () => string,
  ) => (
    <ToggleChip
      showCheck
      monospace
      testID={`wf-tool-pill-${tool().name}`}
      accessibilityLabel={tool().name}
      pressed={isToolAllowedByWhitelist(props.step.tools, tool().name, mcpServer)}
      label={displayLabel()}
      trailingIcon={tool().require_approval ? "shield" : undefined}
      trailingTint={colors.warn}
      onChange={() => toggleAllowedTool(tool().name, mcpServer, serverToolNames())}
    />
  );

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
              <ToggleChipGroup>
                <ToggleChip
                  showCheck
                  monospace
                  testID="wf-tool-wildcard-all"
                  accessibilityLabel="*"
                  pressed
                  label={L("All tools (*)", "全部工具 (*)")}
                  onChange={() =>
                    props.onUpdateStep((s) => ({
                      ...s,
                      tools: (s.tools ?? []).filter((t) => t !== "*"),
                    }))
                  }
                />
              </ToggleChipGroup>
            </If>

            <If when={localAllowedTools().length > 0}>
              <View style={{ gap: 6 }}>
                <If when={mcpAllowedToolGroups().length > 0}>
                  <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                    {L("Local tools", "本地工具")}
                  </Text>
                </If>
                <ToggleChipGroup>
                  <Each of={localAllowedTools()} key={(t) => t.name}>
                    {(tool) => renderAllowedToolChip(tool, null, () => [], () => tool().name)}
                  </Each>
                </ToggleChipGroup>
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
                      <ToggleChip
                        size="xs"
                        showCheck
                        monospace
                        testID={`wf-mcp-wildcard-${group().server}`}
                        accessibilityLabel={`${group().server}.*`}
                        pressed={hasWildcard()}
                        label={
                          hasWildcard()
                            ? L(`${group().server}.* (All)`, `${group().server}.*（全部）`)
                            : L(`Allow all (${group().server}.*)`, `允许全部 (${group().server}.*)`)
                        }
                        onChange={() => toggleMcpWildcard(group().server, serverNames())}
                      />
                    </View>

                    <ToggleChipGroup>
                      <Each of={group().tools} key={(t) => t.name}>
                        {(tool) =>
                          renderAllowedToolChip(tool, group().server, serverNames, () => {
                            const prefix = `${group().server}.`;
                            const fullName = tool().name;
                            return fullName.startsWith(prefix)
                              ? fullName.slice(prefix.length)
                              : fullName;
                          })
                        }
                      </Each>
                    </ToggleChipGroup>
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
    </View>
  );
}
