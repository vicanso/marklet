import { effect, signal, Text, untracked, View } from "nsh";
import { L } from "../../../lib/i18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../../lib/workflowSerializer";
import type { StepDefinition } from "../../../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  fill,
  IconButton,
  Input,
  mono,
  SelectField,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../../ui";
import {
  applyBranchThen,
  buildBranchOnChips,
  buildBranchTargetOptions,
  buildVariableChips,
  type CaseRow,
  casesToRows,
  computeSharedBranchTailCounts,
  createCaseRowId,
  resolveBranchCaseTail,
  rowsToCases,
} from "../helpers";
import { VariableChipStrip } from "./LlmStepSection";
import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "./inlineDiagnostics";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export interface ControlStepsSectionProps {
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

const BRANCH_QUICK_MATCHES = ["__empty__", "__non_empty__", "true", "false"] as const;

export function ControlStepsSection(props: ControlStepsSectionProps) {
  const formSchemaDraft = signal("");
  const formSchemaError = signal<string | null>(null);
  const caseRows = signal<CaseRow[]>([]);

  let lastSyncedStepId: string | null = null;
  let lastSyncedVersion = -1;

  effect(() => {
    const sid = props.step.id;
    const ver = props.hydrateVersion;
    if (sid === lastSyncedStepId && ver === lastSyncedVersion) return;
    lastSyncedStepId = sid;
    lastSyncedVersion = ver;
    const step = untracked(() => props.step);
    formSchemaDraft.set(
      step.form_schema && typeof step.form_schema === "object"
        ? JSON.stringify(step.form_schema, null, 2)
        : "",
    );
    formSchemaError.set(null);
    caseRows.set(casesToRows(step.cases));
  });

  const branchTargetOptions = () => buildBranchTargetOptions(props.doc, props.step.id);
  const variableChips = () =>
    buildVariableChips(props.doc, props.inputRows, props.step, props.stepIndex);
  const branchOnChips = () => buildBranchOnChips(props.doc, props.stepIndex);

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
    <>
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
            <InlineFieldDiagnosticCallout
              summary={props.fieldDiagnostics?.form_schema}
              onApplyQuickFix={props.onApplyQuickFix}
              testIDPrefix="wf-diag-step-form-schema"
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
            <InlineFieldDiagnosticCallout
              summary={props.fieldDiagnostics?.prompt}
              onApplyQuickFix={props.onApplyQuickFix}
              testIDPrefix="wf-diag-step-input-prompt"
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
                "0 Token 固定输出节点：不调用任何大模型（0 模型耗时、0 Token）。可在下方填写固定或带 {{变量}} 的返回文案，留空则沿用上一步输出并立即结束流程。",
              )}
            </Text>
          </View>

          <View style={{ gap: 6 }}>
            <VariableChipStrip
              label={L(`Static output (## ${props.step.id})`, `静态返回内容 (## ${props.step.id})`)}
              chips={variableChips()}
              onInsert={appendVariableToPrompt}
            />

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
            <InlineFieldDiagnosticCallout
              summary={props.fieldDiagnostics?.prompt}
              onApplyQuickFix={props.onApplyQuickFix}
              testIDPrefix="wf-diag-step-end-prompt"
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
              <InlineFieldDiagnosticCallout
                summary={props.fieldDiagnostics?.on}
                onApplyQuickFix={props.onApplyQuickFix}
                testIDPrefix="wf-diag-step-branch-on"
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
                gap: 6,
              }}
            >
              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                {L("Quick match:", "快捷匹配：")}
              </Text>
              <ToggleChipGroup>
                <Each of={[...BRANCH_QUICK_MATCHES]} key={(k) => k}>
                  {(matchKey) => {
                    const exists = () => caseRows().some((r) => r.key.trim() === matchKey());
                    return (
                      <ToggleChip
                        size="xs"
                        monospace
                        testID={`wf-branch-quick-case-${matchKey()}`}
                        accessibilityLabel={matchKey()}
                        pressed={exists()}
                        disabled={exists()}
                        label={`+ ${matchKey()}`}
                        onChange={() => {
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
                      />
                    );
                  }}
                </Each>
              </ToggleChipGroup>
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
                  if (
                    !t.editable &&
                    t.value !== "__end__" &&
                    t.value !== "__fallthrough__" &&
                    !opts.some((o) => o.value === t.value)
                  ) {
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
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostics?.cases ?? props.fieldDiagnostics?.then}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-step-branch-cases"
          />
        </View>
      </If>
    </>
  );
}
