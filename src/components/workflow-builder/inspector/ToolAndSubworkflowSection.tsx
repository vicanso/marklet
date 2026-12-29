import { batch, computed, linkedSignal, reduceMotion, Text, untracked, View } from "nsh";
import { L } from "../../../lib/i18n";
import type {
  StepDefinition,
  UnifiedToolInfo,
  WorkflowSummary,
} from "../../../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  Button,
  colors,
  corner,
  duration,
  Field,
  fill,
  focusRing,
  IconButton,
  Input,
  mono,
  press,
  Segmented,
  SelectField,
  spring,
  springTiming,
  tints,
} from "../../../ui";
import {
  buildToolArgUpstreamChips,
  buildToolOptions,
  buildWorkspaceWorkflowOptions,
  type CaseRow,
  casesToRows,
  computeArgsForToolSwitch,
  createCaseRowId,
  draftsFromArgs,
  formatToolArgDraft,
  parseToolArgInput,
  rowsToCases,
  toolSchemaProperties,
} from "../helpers";
import {
  type DiagnosticQuickFix,
  type EditableWorkflowDoc,
  type FieldDiagnosticSummary,
  mergeFieldDiagnosticSummaries,
} from "../../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export interface ToolBasicSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  stepIndex: number;
  hydrateVersion: number;
  tools: UnifiedToolInfo[];
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function ToolBasicSection(props: ToolBasicSectionProps) {
  const syncKey = computed(() => `${props.step.id}:${props.hydrateVersion}`);
  const newArgKey = linkedSignal(() => {
    void syncKey();
    return "";
  });
  const toolArgDrafts = linkedSignal<Record<string, string>>(() => {
    void syncKey();
    return untracked(() => draftsFromArgs(props.step.args));
  });
  const toolArgErrors = linkedSignal<Record<string, string | null>>(() => {
    void syncKey();
    return {};
  });

  const toolOptions = () => buildToolOptions(props.tools, props.step.tool);
  const toolArgUpstreamChips = () =>
    buildToolArgUpstreamChips(props.doc, props.step, props.stepIndex);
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
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostics?.tool}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-tool"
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
                  return L(`["a", "b"] or {{input.${k}}}`, `["/ask", "@bot"] 或 {{input.${k}}}`);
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
                              <ActionSurface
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
                                activeStyle={
                                  reduceMotion()
                                    ? {
                                        backgroundColor: isActive()
                                          ? tints.info
                                          : alpha(colors.text, fill.press),
                                      }
                                    : {
                                        backgroundColor: isActive()
                                          ? tints.info
                                          : alpha(colors.text, fill.press),
                                        transform: [{ scale: press.control }],
                                      }
                                }
                                focusVisibleStyle={focusRing()}
                                style={{
                                  height: 22,
                                  paddingHorizontal: 7,
                                  justifyContent: "center",
                                  borderRadius: corner.badge,
                                  borderCurve: "continuous",
                                  backgroundColor: isActive()
                                    ? tints.info
                                    : alpha(colors.text, fill.rest),
                                  transitionProperty: reduceMotion()
                                    ? "background-color"
                                    : "background-color, transform",
                                  transitionDuration: duration.press,
                                  transitionTimingFunction: reduceMotion()
                                    ? "ease-out"
                                    : springTiming(spring.press),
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
                              </ActionSurface>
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
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.args}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-tool-args"
        />
      </View>
    </View>
  );
}

export interface SubworkflowBasicSectionProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  hydrateVersion: number;
  workflows?: WorkflowSummary[];
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function SubworkflowBasicSection(props: SubworkflowBasicSectionProps) {
  const syncKey = computed(() => `${props.step.id}:${props.hydrateVersion}`);
  const newArgKey = linkedSignal(() => {
    void syncKey();
    return "";
  });

  const workspaceWorkflowOptions = () =>
    buildWorkspaceWorkflowOptions(props.workflows, props.doc.name);

  const addChildArg = () => {
    const k = newArgKey().trim();
    if (!k) return;
    props.onUpdateStep((s) => ({
      ...s,
      args: { ...(s.args ?? {}), [k]: `{{input.${k}}}` },
    }));
    newArgKey.set("");
  };

  return (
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
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostics?.workflow}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-workflow"
          />
        </Field>
        <If when={workspaceWorkflowOptions().length > 0}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
            <Each of={workspaceWorkflowOptions()} key={(opt) => opt.value}>
              {(opt) => (
                <ActionSurface
                  accessibilityLabel={opt().value}
                  onPress={() =>
                    props.onUpdateStep((s) => ({ ...s, workflow: opt().value }))
                  }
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
                    {opt().value}
                  </Text>
                </ActionSurface>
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
              onSubmit={addChildArg}
            />
          </View>
          <Button
            size="sm"
            variant="outline"
            icon="plus"
            label={L("Add arg", "添加")}
            onPress={addChildArg}
          />
        </View>
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostics?.args}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-workflow-args"
        />
      </View>
    </View>
  );
}

export interface CaseMapDispatchSectionProps {
  mode: "tool" | "workflow";
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  hydrateVersion: number;
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function CaseMapDispatchSection(props: CaseMapDispatchSectionProps) {
  const syncKey = computed(() => `${props.step.id}:${props.hydrateVersion}`);
  const caseRows = linkedSignal<CaseRow[]>(() => {
    void syncKey();
    return untracked(() => casesToRows(props.step.cases));
  });

  const toolOptions = () => buildToolOptions(props.tools, props.step.tool);
  const workspaceWorkflowOptions = () =>
    buildWorkspaceWorkflowOptions(props.workflows, props.doc.name);
  const isDynamic = () =>
    Boolean(props.step.on || Object.keys(props.step.cases ?? {}).length > 0);

  const updateDynamicDispatch = (patch: {
    on?: string;
    cases?: Record<string, string>;
  }) => {
    props.onUpdateStep((s) => ({
      ...s,
      ...(props.mode === "tool" ? { tool: undefined } : { workflow: undefined }),
      ...patch,
    }));
  };

  return (
    <View style={{ gap: 10 }}>
      <Field label={L("Dispatch mode", "调度模式")}>
        <Segmented
          size="small"
          fill
          value={isDynamic() ? "dynamic" : "static"}
          options={[
            {
              value: "static",
              label:
                props.mode === "tool"
                  ? L("Single tool", "指定单个工具")
                  : L("Single target", "指定单个子工作流"),
            },
            {
              value: "dynamic",
              label:
                props.mode === "tool"
                  ? L("Case Map (on/cases)", "按表达式动态映射")
                  : L("Case Map (on/cases)", "按表达式动态路由"),
            },
          ]}
          onChange={(sel) => {
            if (sel === "static") {
              caseRows.set([]);
              props.onUpdateStep((s) =>
                props.mode === "tool"
                  ? {
                      ...s,
                      tool: s.tool ?? toolOptions()[0]?.value ?? "",
                      on: undefined,
                      cases: undefined,
                    }
                  : {
                      ...s,
                      workflow:
                        s.workflow ?? workspaceWorkflowOptions()[0]?.value ?? "sub_workflow",
                      on: undefined,
                      cases: undefined,
                    },
              );
            } else {
              const fallbackTarget =
                props.mode === "tool"
                  ? props.step.tool || toolOptions()[0]?.value || ""
                  : workspaceWorkflowOptions()[0]?.value ?? "sub_workflow";
              const nextCases =
                caseRows().length > 0
                  ? caseRows()
                  : [
                      {
                        rowId: createCaseRowId(),
                        key: "default",
                        target: fallbackTarget,
                      },
                    ];
              caseRows.set(nextCases);
              props.onUpdateStep((s) =>
                props.mode === "tool"
                  ? {
                      ...s,
                      tool: undefined,
                      on: s.on || "{{input.channel}}",
                      cases: rowsToCases(nextCases),
                    }
                  : {
                      ...s,
                      workflow: undefined,
                      on: s.on || "{{input.intent}}",
                      cases: rowsToCases(nextCases),
                    },
              );
            }
          }}
        />
      </Field>

      <If when={isDynamic()}>
        <View style={{ gap: 10 }}>
          <Field
            label={
              props.mode === "tool"
                ? L("Dispatch expression (on)", "映射表达式 (on)")
                : L("Dispatch expression (on)", "路由表达式 (on)")
            }
          >
            <Input
              testID={
                props.mode === "tool" ? "wf-tool-case-on-input" : "wf-workflow-case-on-input"
              }
              value={props.step.on ?? ""}
              placeholder={
                props.mode === "tool"
                  ? "{{input.channel}}"
                  : "{{steps.classify_intent.output.intent}}"
              }
              onChange={(val) => updateDynamicDispatch({ on: val })}
            />
            <InlineFieldDiagnosticCallout
              summary={props.fieldDiagnostics?.on}
              onApplyQuickFix={props.onApplyQuickFix}
              testIDPrefix="wf-diag-step-casemap-on"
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
                {props.mode === "tool"
                  ? L("Tool routes (value → tool)", "工具映射 (匹配值 → 工具名称)")
                  : L(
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
                  const defaultKey =
                    props.mode === "tool"
                      ? `case_${caseRows().length + 1}`
                      : `intent_${caseRows().length + 1}`;
                  const defaultTarget =
                    props.mode === "tool"
                      ? (toolOptions()[0]?.value ?? "")
                      : (workspaceWorkflowOptions()[0]?.value ?? "");
                  const next = [
                    ...caseRows(),
                    {
                      rowId: createCaseRowId(),
                      key: defaultKey,
                      target: defaultTarget,
                    },
                  ];
                  caseRows.set(next);
                  updateDynamicDispatch({ cases: rowsToCases(next) });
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
                        updateDynamicDispatch({ cases: rowsToCases(next) });
                      }}
                    />
                  </View>
                  <Text style={{ fontSize: 13, color: colors.faint }}>⇒</Text>
                  <View style={{ flex: 1, minWidth: 120 }}>
                    <If
                      when={props.mode === "tool"}
                      else={
                        <Input
                          value={row().target}
                          placeholder="target_workflow"
                          onChange={(val) => {
                            const next = caseRows().map((r) =>
                              r.rowId === row().rowId ? { ...r, target: val } : r,
                            );
                            caseRows.set(next);
                            updateDynamicDispatch({ cases: rowsToCases(next) });
                          }}
                        />
                      }
                    >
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
                          updateDynamicDispatch({ cases: rowsToCases(next) });
                        }}
                      />
                    </If>
                  </View>
                  <IconButton
                    icon="trash"
                    size="sm"
                    label={L("Remove route", "删除映射")}
                    onPress={() => {
                      const next = caseRows().filter((r) => r.rowId !== row().rowId);
                      caseRows.set(next);
                      updateDynamicDispatch({ cases: rowsToCases(next) });
                    }}
                  />
                </View>
              )}
            </Each>
          </View>
          <InlineFieldDiagnosticCallout
            summary={
              mergeFieldDiagnosticSummaries(
                props.fieldDiagnostics?.cases,
                props.mode === "tool"
                  ? props.fieldDiagnostics?.tool
                  : props.fieldDiagnostics?.workflow,
              ) ?? undefined
            }
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-casemap-cases"
          />
        </View>
      </If>
    </View>
  );
}

export { SubworkflowActorSection, SubworkflowConversationSection } from "./SubworkflowActorSection";
