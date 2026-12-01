import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import {
  modelReadinessSuffix,
  schedulePresetLabel,
  stepTypeLabel,
} from "../lib/workflowI18n";
import {
  type EditableWorkflowDoc,
  extractOutputSchemaFields,
  type InputFieldSchemaRow,
  inputSchemaToRows,
  isIntervalExpression,
  isModelReady,
  parsedToEditableDoc,
  rowsToInputSchema,
  scanInputVariables,
  serializeWorkflowMarkdown,
} from "../lib/workflowSerializer";
import {
  createDefaultStep,
  createUniqueStepId,
} from "../lib/workflowTemplates";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  UnifiedToolInfo,
  WorkflowDetail,
  WorkflowSummary,
} from "../store/types";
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
  IconButton,
  Input,
  mono,
  NumberField,
  press,
  Segmented,
  SelectField,
  Separator,
  Switch,
  Textarea,
  tints,
} from "../ui";

export interface WorkflowVisualBuilderProps {
  detail: WorkflowDetail | null;
  rawMarkdown: string;
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  compact?: boolean;
  onChangeMarkdown: (nextMarkdown: string) => void;
  onSwitchToMarkdown: () => void;
}

interface CaseRow {
  rowId: number;
  key: string;
  target: string;
}

const SCHEDULE_PRESETS = ["every 1m", "every 5m", "every 15m", "every 1h"] as const;

const INPUT_TYPE_OPTIONS = [
  { value: "string", title: "string" },
  { value: "number", title: "number" },
  { value: "integer", title: "integer" },
  { value: "boolean", title: "boolean" },
];

const DEFAULT_OUTPUT_SCHEMA_TEMPLATE = JSON.stringify(
  {
    type: "object",
    properties: {
      result: { type: "string" },
    },
    required: ["result"],
    additionalProperties: false,
  },
  null,
  2,
);

let nextCaseRowId = 1;

function casesToRows(cases: Record<string, string> | undefined): CaseRow[] {
  const entries = Object.entries(cases ?? {});
  const ordered = [
    ...entries.filter(([k]) => k !== "default"),
    ...entries.filter(([k]) => k === "default"),
  ];
  return ordered.map(([key, target]) => ({
    rowId: nextCaseRowId++,
    key,
    target,
  }));
}

function rowsToCases(rows: CaseRow[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const k = row.key.trim();
    if (!k) continue;
    out[k] = row.target;
  }
  return out;
}

function toolSchemaProperties(
  tool: UnifiedToolInfo | undefined,
): Array<{ name: string; description: string; required: boolean }> {
  if (!tool || !tool.parameters || typeof tool.parameters !== "object") return [];
  const params = tool.parameters as {
    properties?: Record<string, { description?: unknown }>;
    required?: unknown;
  };
  const props =
    params.properties && typeof params.properties === "object" ? params.properties : {};
  const requiredSet = new Set(
    Array.isArray(params.required)
      ? params.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(props).map(([name, def]) => ({
    name,
    description: typeof def?.description === "string" ? def.description : "",
    required: requiredSet.has(name),
  }));
}

export function WorkflowVisualBuilder(props: WorkflowVisualBuilderProps) {
  const doc = signal<EditableWorkflowDoc | null>(null);
  const selectedStepId = signal<string | null>(null);

  const settingsOpen = signal(true);
  const inputsOpen = signal(false);
  const outputSchemaOpen = signal(false);

  // Local text drafts to prevent mid-typing re-formatting/cursor jitter
  const scheduleInputDraft = signal("");
  const scheduleInputError = signal<string | null>(null);
  const inputRows = signal<InputFieldSchemaRow[]>([]);
  const enumDrafts = signal<Record<number, string>>({});

  const stepIdDraft = signal("");
  const stepIdError = signal<string | null>(null);
  const tempDraft = signal("");
  const outputSchemaDraft = signal("");
  const outputSchemaError = signal<string | null>(null);
  const caseRows = signal<CaseRow[]>([]);
  const workflowCaseRows = signal<CaseRow[]>([]);
  const newArgKey = signal("");
  const maxVisitsDraft = signal("");

  let lastEmittedMarkdown: string | null = null;
  let lastWorkflowName: string | null = null;
  let lastSyncedStepId: string | null = null;

  const hydrateInputRows = (schema: Record<string, unknown> | null) => {
    const rows = inputSchemaToRows(schema);
    inputRows.set(rows);
    const drafts: Record<number, string> = {};
    rows.forEach((r, i) => {
      drafts[i] = r.enumValues.join(", ");
    });
    enumDrafts.set(drafts);
  };

  const syncInspectorDrafts = (d: EditableWorkflowDoc | null, stepId: string | null) => {
    const step = d?.steps.find((s) => s.id === stepId) ?? null;
    if (!step) {
      stepIdDraft.set("");
      stepIdError.set(null);
      tempDraft.set("");
      outputSchemaDraft.set("");
      outputSchemaError.set(null);
      caseRows.set([]);
      workflowCaseRows.set([]);
      maxVisitsDraft.set("");
      return;
    }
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
    caseRows.set(casesToRows(step.cases));
    workflowCaseRows.set(casesToRows(step.workflow_cases));
    maxVisitsDraft.set(typeof step.max_visits === "number" ? String(step.max_visits) : "");
    newArgKey.set("");
  };

  // Re-hydrate local editable document when switching workflows or when Markdown is edited externally
  effect(() => {
    const det = props.detail;
    const raw = props.rawMarkdown;
    const wfName = det?.name ?? null;
    const parsed = det?.parsed ?? null;

    const workflowSwitched = wfName !== lastWorkflowName;
    if (!workflowSwitched && raw === lastEmittedMarkdown && doc() !== null) {
      return;
    }

    lastWorkflowName = wfName;
    if (!parsed) {
      doc.set(null);
      selectedStepId.set(null);
      lastSyncedStepId = null;
      return;
    }

    const hydrated = parsedToEditableDoc(parsed, raw);
    doc.set(hydrated);
    hydrateInputRows(hydrated.input_schema);
    scheduleInputDraft.set(
      hydrated.schedule?.input && Object.keys(hydrated.schedule.input).length > 0
        ? JSON.stringify(hydrated.schedule.input, null, 2)
        : "",
    );
    scheduleInputError.set(null);

    if (workflowSwitched) {
      inputsOpen.set(inputSchemaToRows(hydrated.input_schema).length > 0);
    }

    const curSelected = selectedStepId();
    const stillValid = curSelected && hydrated.steps.some((s) => s.id === curSelected);
    const nextSelected = stillValid ? curSelected : (hydrated.steps[0]?.id ?? null);
    selectedStepId.set(nextSelected);
    lastSyncedStepId = nextSelected;
    syncInspectorDrafts(hydrated, nextSelected);
  });

  // Sync inspector local drafts whenever user picks a different step
  effect(() => {
    const sid = selectedStepId();
    const d = doc();
    if (sid === lastSyncedStepId) return;
    lastSyncedStepId = sid;
    syncInspectorDrafts(d, sid);
  });

  const commitDoc = (next: EditableWorkflowDoc) => {
    doc.set(next);
    const md = serializeWorkflowMarkdown(next);
    lastEmittedMarkdown = md;
    props.onChangeMarkdown(md);
  };

  const updateDoc = (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => {
    const cur = doc();
    if (!cur) return;
    commitDoc(updater(cur));
  };

  const selectedStep = (): StepDefinition | null => {
    const d = doc();
    const sid = selectedStepId();
    if (!d || !sid) return null;
    return d.steps.find((s) => s.id === sid) ?? null;
  };

  const selectedStepIndex = (): number => {
    const d = doc();
    const sid = selectedStepId();
    if (!d || !sid) return -1;
    return d.steps.findIndex((s) => s.id === sid);
  };

  const updateSelectedStep = (updater: (step: StepDefinition) => StepDefinition) => {
    const sid = selectedStepId();
    if (!sid) return;
    updateDoc((prev) => ({
      ...prev,
      steps: prev.steps.map((s) => (s.id === sid ? updater(s) : s)),
    }));
  };

  const handleRenameStep = () => {
    const curDoc = doc();
    const curStep = selectedStep();
    if (!curDoc || !curStep) return;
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
    if (curDoc.steps.some((s) => s.id === nextId)) {
      stepIdError.set(L(`Step ID "${nextId}" already exists`, `步骤 ID "${nextId}" 已存在`));
      return;
    }

    const oldId = curStep.id;
    const nextPrompts: Record<string, string> = { ...curDoc.prompts };
    if (oldId in nextPrompts) {
      nextPrompts[nextId] = nextPrompts[oldId];
      delete nextPrompts[oldId];
    }

    const nextSteps = curDoc.steps.map((s) => {
      const updatedCases = s.cases
        ? Object.fromEntries(
            Object.entries(s.cases).map(([k, v]) => [k, v === oldId ? nextId : v]),
          )
        : undefined;
      return {
        ...s,
        id: s.id === oldId ? nextId : s.id,
        next: s.next === oldId ? nextId : s.next,
        on_limit: s.on_limit === oldId ? nextId : s.on_limit,
        cases: updatedCases,
      };
    });

    stepIdError.set(null);
    lastSyncedStepId = nextId;
    selectedStepId.set(nextId);
    commitDoc({
      ...curDoc,
      steps: nextSteps,
      prompts: nextPrompts,
    });
  };

  const handleAddStep = (kind: "llm" | "tool" | "branch" | "workflow") => {
    const curDoc = doc();
    if (!curDoc) return;
    const availWfs = (props.workflows ?? [])
      .map((w) => w.name)
      .filter((n) => n !== curDoc.name);
    const created = createDefaultStep(kind, curDoc.steps, props.tools, availWfs);
    const nextDoc: EditableWorkflowDoc = {
      ...curDoc,
      steps: [...curDoc.steps, ...created.steps],
      prompts: { ...curDoc.prompts, ...created.prompts },
    };
    commitDoc(nextDoc);
    selectedStepId.set(created.selectId);
    lastSyncedStepId = created.selectId;
    syncInspectorDrafts(nextDoc, created.selectId);
  };

  const handleMoveStep = (index: number, delta: -1 | 1) => {
    const curDoc = doc();
    if (!curDoc) return;
    const target = index + delta;
    if (target < 0 || target >= curDoc.steps.length) return;
    const nextSteps = [...curDoc.steps];
    const [moved] = nextSteps.splice(index, 1);
    nextSteps.splice(target, 0, moved);
    commitDoc({ ...curDoc, steps: nextSteps });
  };

  const handleDuplicateStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    const source = curDoc.steps[index];
    if (!source) return;
    const newId = createUniqueStepId(
      `${source.id}_copy`,
      curDoc.steps.map((s) => s.id),
    );
    const cloned: StepDefinition = JSON.parse(JSON.stringify(source)) as StepDefinition;
    cloned.id = newId;
    const nextSteps = [...curDoc.steps];
    nextSteps.splice(index + 1, 0, cloned);
    const nextPrompts = { ...curDoc.prompts };
    if (source.type === "llm") {
      nextPrompts[newId] = curDoc.prompts[source.id] ?? "";
    }
    const nextDoc: EditableWorkflowDoc = {
      ...curDoc,
      steps: nextSteps,
      prompts: nextPrompts,
    };
    commitDoc(nextDoc);
    selectedStepId.set(newId);
    lastSyncedStepId = newId;
    syncInspectorDrafts(nextDoc, newId);
  };

  const handleDeleteStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc || curDoc.steps.length <= 1) return;
    const removed = curDoc.steps[index];
    if (!removed) return;
    const nextSteps = curDoc.steps
      .filter((_, i) => i !== index)
      .map((s) => ({
        ...s,
        next: s.next === removed.id ? undefined : s.next,
      }));
    const nextPrompts = { ...curDoc.prompts };
    delete nextPrompts[removed.id];
    const nextDoc: EditableWorkflowDoc = {
      ...curDoc,
      steps: nextSteps,
      prompts: nextPrompts,
    };
    commitDoc(nextDoc);
    if (selectedStepId() === removed.id) {
      const fallback = nextSteps[Math.max(0, index - 1)]?.id ?? nextSteps[0]?.id ?? null;
      selectedStepId.set(fallback);
      lastSyncedStepId = fallback;
      syncInspectorDrafts(nextDoc, fallback);
    }
  };

  const commitInputRows = (nextRows: InputFieldSchemaRow[]) => {
    inputRows.set(nextRows);
    updateDoc((prev) => ({
      ...prev,
      input_schema: rowsToInputSchema(nextRows),
    }));
  };

  const handleScanInputs = () => {
    const curDoc = doc();
    if (!curDoc) return;
    const scanned = scanInputVariables(curDoc);
    const existing = inputRows();
    const existingNames = new Set(existing.map((r) => r.name.trim()));
    const added: InputFieldSchemaRow[] = [];
    for (const varName of scanned) {
      if (!existingNames.has(varName)) {
        added.push({
          name: varName,
          title: varName,
          type: "string",
          description: "",
          defaultValue: "",
          required: true,
          enumValues: [],
        });
      }
    }
    inputsOpen.set(true);
    if (added.length > 0) {
      const merged = [...existing, ...added];
      const nextDrafts = { ...enumDrafts() };
      merged.forEach((r, i) => {
        if (nextDrafts[i] === undefined) nextDrafts[i] = r.enumValues.join(", ");
      });
      enumDrafts.set(nextDrafts);
      commitInputRows(merged);
    }
  };

  const handleAddInputRow = () => {
    const existing = inputRows();
    const used = new Set(existing.map((r) => r.name));
    let candidate = "param";
    let idx = 1;
    while (used.has(candidate)) {
      candidate = `param_${idx}`;
      idx += 1;
    }
    const nextRows: InputFieldSchemaRow[] = [
      ...existing,
      {
        name: candidate,
        title: candidate,
        type: "string",
        description: "",
        defaultValue: "",
        required: false,
        enumValues: [],
      },
    ];
    enumDrafts.update((prev) => ({ ...prev, [nextRows.length - 1]: "" }));
    inputsOpen.set(true);
    commitInputRows(nextRows);
  };

  const modelOptions = () => {
    const items = props.models.map((m) => {
      const ready = isModelReady(m, props.secrets);
      const suffix = modelReadinessSuffix(ready, m.provider === "mock");
      return {
        value: m.name,
        title: `${m.name} · ${suffix}`,
      };
    });
    const curModel = doc()?.model;
    if (curModel && !items.some((i) => i.value === curModel)) {
      items.unshift({ value: curModel, title: curModel });
    }
    return items;
  };

  const stepModelOptions = () => {
    const d = doc();
    return [
      {
        value: "__default__",
        title: L(
          `Use workflow default (${d?.model ?? "default"})`,
          `继承工作流默认 (${d?.model ?? "默认"})`,
        ),
      },
      ...modelOptions(),
    ];
  };

  const nextStepOptions = () => {
    const d = doc();
    const sid = selectedStepId();
    const others = (d?.steps ?? [])
      .filter((s) => s.id !== sid)
      .map((s) => ({ value: s.id, title: s.id }));
    return [
      { value: "__auto__", title: L("Auto (next in sequence)", "自动（按顺序执行下一步）") },
      ...others,
    ];
  };

  const branchTargetOptions = () => {
    const d = doc();
    const sid = selectedStepId();
    return (d?.steps ?? [])
      .filter((s) => s.id !== sid)
      .map((s) => ({ value: s.id, title: s.id }));
  };

  const onLimitOptions = () => [
    { value: "__none__", title: L("Fail when exhausted", "超限直接失败") },
    ...branchTargetOptions(),
  ];

  const workspaceWorkflowOptions = () => {
    const curName = doc()?.name ?? "";
    return (props.workflows ?? [])
      .filter((w) => w.name !== curName)
      .map((w) => ({
        value: w.name,
        title: w.description ? `${w.name} — ${w.description}` : w.name,
      }));
  };

  const toolOptions = () => {
    const items = props.tools.map((t) => ({
      value: t.name,
      title: t.display_name ? `${t.display_name} (${t.name})` : t.name,
    }));
    const curTool = selectedStep()?.tool;
    if (curTool && !items.some((i) => i.value === curTool)) {
      items.unshift({ value: curTool, title: curTool });
    }
    return items;
  };

  /** Variable chips available to the currently selected step (inputs + preceding steps + context). */
  const variableChips = (): string[] => {
    const d = doc();
    if (!d) return [];
    const chips: string[] = [];
    const seen = new Set<string>();
    const add = (tok: string) => {
      if (!seen.has(tok)) {
        seen.add(tok);
        chips.push(tok);
      }
    };

    const rowInputs = inputRows().map((r) => r.name.trim()).filter(Boolean);
    const scanned = scanInputVariables(d);
    for (const inp of [...rowInputs, ...scanned]) {
      add(`{{input.${inp}}}`);
    }
    if (rowInputs.length === 0 && scanned.length === 0) {
      add("{{input.question}}");
    }

    const curIdx = selectedStepIndex();
    const limit = curIdx >= 0 ? curIdx : d.steps.length;
    for (let i = 0; i < limit; i += 1) {
      const prev = d.steps[i];
      if (prev.type === "branch") continue;
      add(`{{steps.${prev.id}.output}}`);
      for (const prop of extractOutputSchemaFields(prev.output_schema)) {
        add(`{{steps.${prev.id}.output.${prop}}}`);
      }
    }

    add("{{context}}");
    return chips;
  };

  /** Output expression chips useful for Branch `on` field. */
  const branchOnChips = (): string[] => {
    const d = doc();
    if (!d) return [];
    const curIdx = selectedStepIndex();
    const limit = curIdx >= 0 ? curIdx : d.steps.length;
    const chips: string[] = [];
    for (let i = limit - 1; i >= 0; i -= 1) {
      const prev = d.steps[i];
      if (prev.type === "branch") continue;
      const fields = extractOutputSchemaFields(prev.output_schema);
      for (const f of fields) {
        chips.push(`{{steps.${prev.id}.output.${f}}}`);
      }
      chips.push(`{{steps.${prev.id}.output}}`);
    }
    return chips.slice(0, 6);
  };

  const appendVariableToPrompt = (tokenStr: string) => {
    const sid = selectedStepId();
    if (!sid) return;
    updateDoc((prev) => {
      const existing = prev.prompts[sid] ?? "";
      const sep = existing.length === 0 || existing.endsWith("\n") || existing.endsWith(" ") ? "" : " ";
      return {
        ...prev,
        prompts: {
          ...prev.prompts,
          [sid]: `${existing}${sep}${tokenStr}`,
        },
      };
    });
  };

  const toggleAllowedTool = (toolName: string) => {
    updateSelectedStep((s) => {
      const current = s.tools ?? [];
      const exists = current.includes(toolName);
      const nextTools = exists
        ? current.filter((t) => t !== toolName)
        : [...current, toolName];
      return { ...s, tools: nextTools };
    });
  };

  const parseErrors = () =>
    (props.detail?.diagnostics ?? []).filter((d) => d.severity === "error");

  return (
    <Scroll style={{ flex: 1 }}>
      <View
        style={{
          padding: props.compact ? 14 : 20,
          gap: 16,
          maxWidth: 960,
          width: "100%",
          alignSelf: "center",
        }}
      >
        <If
          when={Boolean(doc())}
          else={
            <View
              testID="wf-visual-parse-fallback"
              style={{
                padding: 16,
                borderRadius: corner.field + 2,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: alpha(colors.danger, 0.35),
                backgroundColor: tints.danger,
                gap: 12,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Icon name="alert" size={18} tint={colors.danger} />
                <Text style={{ fontSize: 14.5, fontWeight: "600", color: colors.danger }}>
                  {L(
                    "Visual Builder paused: invalid YAML frontmatter",
                    "无法加载可视化编排：YAML Frontmatter 存在语法错误",
                  )}
                </Text>
              </View>
              <Text style={{ fontSize: 13, lineHeight: 19, color: colors.text }}>
                {L(
                  "Fix the frontmatter syntax in Markdown view first. Your raw Markdown draft is preserved safely.",
                  "请先在源码视图中修复语法错误；当前草稿内容已完整保留，不会被覆盖。",
                )}
              </Text>
              <If when={parseErrors().length > 0}>
                <View style={{ gap: 4 }}>
                  <Each of={parseErrors().slice(0, 3)} key={(d) => `${d.line}:${d.code}:${d.message}`}>
                    {(diag) => (
                      <Text style={{ fontFamily: mono, fontSize: 12, color: colors.danger }}>
                        {`L${diag().line + 1} [${diag().code}] ${diag().message}`}
                      </Text>
                    )}
                  </Each>
                </View>
              </If>
              <View style={{ flexDirection: "row" }}>
                <Button
                  size="sm"
                  variant="primary"
                  icon="edit"
                  label={L("Fix in Markdown", "前往源码修复")}
                  testID="wf-fix-in-markdown-btn"
                  onPress={() => props.onSwitchToMarkdown()}
                />
              </View>
            </View>
          }
        >
          <>
            {/* 1. Workflow Settings & Schedule Card */}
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
              <View
                role="button"
                testID="wf-settings-toggle"
                onPress={() => settingsOpen.update((v) => !v)}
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
                <Badge size="sm" variant="neutral" label={doc()!.model || "mock-smart"} />
                <If when={Boolean(doc()!.schedule?.enabled)}>
                  <Badge size="sm" variant="info" label={doc()!.schedule!.expression} />
                </If>
                <View style={{ flex: 1 }} />
                <View
                  style={{
                    transform: [{ rotate: settingsOpen() ? "90deg" : "0deg" }],
                    transitionProperty: "transform",
                    transitionDuration: duration.settle,
                  }}
                >
                  <Icon name="chevron" size={14} tint={colors.faint} />
                </View>
              </View>

              <If when={settingsOpen()}>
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
                          value={doc()!.name}
                          placeholder="workflow_name"
                          onChange={(val) =>
                            updateDoc((prev) => ({ ...prev, name: val }))
                          }
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <Field label={L("Default model", "默认模型")}>
                        <SelectField
                          testID="wf-setting-model"
                          value={doc()!.model}
                          items={modelOptions()}
                          placeholder={L("Select model", "选择模型")}
                          onChange={(val) => {
                            if (!val) return;
                            updateDoc((prev) => ({ ...prev, model: val }));
                          }}
                        />
                      </Field>
                    </View>
                  </View>

                  <Field label={L("Description", "描述说明")}>
                    <Input
                      testID="wf-setting-description"
                      value={doc()!.description}
                      placeholder={L("What this workflow automates…", "简要描述该工作流的用途…")}
                      onChange={(val) =>
                        updateDoc((prev) => ({ ...prev, description: val }))
                      }
                    />
                  </Field>

                  <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
                    <Field label={L("Max tool steps", "单步最大工具调用")}>
                      <NumberField
                        testID="wf-max-tool-steps"
                        value={doc()!.max_tool_steps}
                        min={1}
                        max={30}
                        step={1}
                        onChange={(v) =>
                          updateDoc((prev) => ({ ...prev, max_tool_steps: v }))
                        }
                      />
                    </Field>
                    <Field label={L("Max workflow steps", "全局最大步骤数")}>
                      <NumberField
                        testID="wf-max-workflow-steps"
                        value={doc()!.max_workflow_steps}
                        min={1}
                        max={200}
                        step={1}
                        onChange={(v) =>
                          updateDoc((prev) => ({ ...prev, max_workflow_steps: v }))
                        }
                      />
                    </Field>
                  </View>

                  <Separator />

                  {/* Visual Schedule Editor */}
                  <View style={{ gap: 10 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                        <Icon name="clock" size={14} tint={colors.muted} />
                        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                          {L("Scheduled trigger", "定时触发")}
                        </Text>
                        <If when={Boolean(doc()!.schedule)}>
                          <Badge
                            size="sm"
                            variant={doc()!.schedule!.enabled ? "info" : "neutral"}
                            label={
                              doc()!.schedule!.enabled
                                ? doc()!.schedule!.expression
                                : L("Paused", "已暂停")
                            }
                          />
                        </If>
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                        <If when={Boolean(doc()!.schedule)}>
                          <Button
                            size="sm"
                            variant="ghost"
                            label={L("Clear", "移除")}
                            onPress={() => {
                              scheduleInputDraft.set("");
                              scheduleInputError.set(null);
                              updateDoc((prev) => ({ ...prev, schedule: null }));
                            }}
                          />
                        </If>
                        <Switch
                          testID="wf-schedule-toggle"
                          label={L("Enable schedule", "启用定时触发")}
                          checked={Boolean(doc()!.schedule?.enabled)}
                          onChange={(checked) => {
                            updateDoc((prev) => {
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
                                schedule: prev.schedule
                                  ? { ...prev.schedule, enabled: false }
                                  : null,
                              };
                            });
                          }}
                        />
                      </View>
                    </View>

                    <If when={Boolean(doc()!.schedule)}>
                      <View
                        style={{
                          padding: 12,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          backgroundColor: colors.inset,
                          gap: 10,
                        }}
                      >
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                          <Segmented
                            size="small"
                            value={doc()!.schedule!.mode}
                            options={[
                              { value: "interval", label: L("Interval", "固定间隔") },
                              { value: "cron", label: "Cron" },
                            ]}
                            onChange={(mode) => {
                              updateDoc((prev) => {
                                if (!prev.schedule) return prev;
                                const nextExpr =
                                  mode === "interval"
                                    ? isIntervalExpression(prev.schedule.expression)
                                      ? prev.schedule.expression
                                      : "every 5m"
                                    : isIntervalExpression(prev.schedule.expression)
                                      ? "0 9 * * 1-5"
                                      : prev.schedule.expression;
                                return {
                                  ...prev,
                                  schedule: {
                                    ...prev.schedule,
                                    mode,
                                    expression: nextExpr,
                                  },
                                };
                              });
                            }}
                          />

                          <If when={doc()!.schedule!.mode === "interval"}>
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                              <Each of={[...SCHEDULE_PRESETS]} key={(p) => p}>
                                {(preset) => {
                                  const active = () => doc()!.schedule?.expression === preset();
                                  return (
                                    <Button
                                      size="sm"
                                      variant={active() ? "secondary" : "ghost"}
                                      checked={active()}
                                      label={schedulePresetLabel(preset())}
                                      onPress={() =>
                                        updateDoc((prev) =>
                                          prev.schedule
                                            ? {
                                                ...prev,
                                                schedule: {
                                                  ...prev.schedule,
                                                  mode: "interval",
                                                  expression: preset(),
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
                          </If>
                        </View>

                        <Field
                          label={
                            doc()!.schedule!.mode === "interval"
                              ? L("Interval expression", "间隔表达式")
                              : L("Cron expression (5 fields)", "Cron 表达式（5 段）")
                          }
                          description={
                            doc()!.schedule!.mode === "interval"
                              ? L("e.g. every 30s, every 5m, every 1h (minimum 10s)", "例如 every 30s、every 5m、every 1h（最小 10s）")
                              : L("min hour dom mon dow (e.g. 0 9 * * 1-5)", "分 时 日 月 周（例如 0 9 * * 1-5）")
                          }
                        >
                          <Input
                            testID="wf-schedule-expr-input"
                            value={doc()!.schedule!.expression}
                            placeholder={doc()!.schedule!.mode === "interval" ? "every 5m" : "0 9 * * 1-5"}
                            onChange={(val) =>
                              updateDoc((prev) =>
                                prev.schedule
                                  ? {
                                      ...prev,
                                      schedule: {
                                        ...prev.schedule,
                                        expression: val,
                                      },
                                    }
                                  : prev,
                              )
                            }
                          />
                        </Field>

                        <Field
                          label={L("Scheduled input JSON (optional)", "定时入参 JSON（可选）")}
                          error={scheduleInputError() ?? undefined}
                        >
                          <Textarea
                            monospace
                            minHeight={58}
                            value={scheduleInputDraft()}
                            placeholder='{"question": "Daily status digest"}'
                            onChange={(val) => {
                              scheduleInputDraft.set(val);
                              const trimmed = val.trim();
                              if (!trimmed) {
                                scheduleInputError.set(null);
                                updateDoc((prev) =>
                                  prev.schedule
                                    ? {
                                        ...prev,
                                        schedule: { ...prev.schedule, input: undefined },
                                      }
                                    : prev,
                                );
                                return;
                              }
                              try {
                                const parsed = JSON.parse(trimmed);
                                if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                                  scheduleInputError.set(L("Must be a JSON object", "必须是 JSON 对象"));
                                  return;
                                }
                                scheduleInputError.set(null);
                                updateDoc((prev) =>
                                  prev.schedule
                                    ? {
                                        ...prev,
                                        schedule: {
                                          ...prev.schedule,
                                          input: parsed as Record<string, unknown>,
                                        },
                                      }
                                    : prev,
                                );
                              } catch (err) {
                                scheduleInputError.set(
                                  err instanceof Error ? err.message : L("Invalid JSON", "JSON 格式无效"),
                                );
                              }
                            }}
                          />
                        </Field>
                      </View>
                    </If>
                  </View>
                </View>
              </If>
            </View>

            {/* 2. Visual Input Schema Card */}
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
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 14,
                  paddingVertical: 10,
                }}
              >
                <View
                  role="button"
                  testID="wf-inputs-toggle"
                  onPress={() => inputsOpen.update((v) => !v)}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                  style={{
                    flex: 1,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingVertical: 2,
                    borderRadius: corner.icon,
                  }}
                >
                  <Icon name="braces" size={15} tint={colors.muted} />
                  <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                    {L("Input schema", "输入参数定义")}
                  </Text>
                  <Badge size="sm" variant="neutral" label={`${inputRows().length}`} />
                  <View
                    style={{
                      transform: [{ rotate: inputsOpen() ? "90deg" : "0deg" }],
                      transitionProperty: "transform",
                      transitionDuration: duration.settle,
                    }}
                  >
                    <Icon name="chevron" size={14} tint={colors.faint} />
                  </View>
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="sparkles"
                    label={L("Scan {{input.*}}", "扫描 {{input.*}}")}
                    testID="wf-scan-inputs-btn"
                    onPress={handleScanInputs}
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    icon="plus"
                    label={L("Add field", "添加参数")}
                    testID="wf-add-input-field-btn"
                    onPress={handleAddInputRow}
                  />
                </View>
              </View>

              <If when={inputsOpen()}>
                <View
                  style={{
                    paddingHorizontal: 14,
                    paddingBottom: 14,
                    paddingTop: 10,
                    borderTopWidth: 1,
                    borderTopColor: cardEdge(),
                    gap: 10,
                  }}
                >
                  <If
                    when={inputRows().length > 0}
                    else={
                      <Text style={{ fontSize: 13, color: colors.muted }}>
                        {L(
                          'No explicit input schema yet. Click "Scan {{input.*}}" to import variables from prompts, or add fields manually.',
                          "暂未显式定义入参 Schema。点击「扫描 {{input.*}}」可自动提取提示词变量，或手动添加字段。",
                        )}
                      </Text>
                    }
                  >
                    <Each of={inputRows()} key={(_, i) => String(i)}>
                      {(row, idx) => (
                        <View
                          style={{
                            padding: 10,
                            borderRadius: corner.item,
                            borderCurve: "continuous",
                            backgroundColor: colors.inset,
                            gap: 8,
                          }}
                        >
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <View style={{ flex: 1, minWidth: 90 }}>
                              <Input
                                value={row().name}
                                placeholder="field_key"
                                onChange={(val) => {
                                  const next = inputRows().map((r, i) =>
                                    i === idx() ? { ...r, name: val } : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                            <View style={{ flex: 1, minWidth: 90 }}>
                              <Input
                                value={row().title}
                                placeholder={L("Display title", "显示名称")}
                                onChange={(val) => {
                                  const next = inputRows().map((r, i) =>
                                    i === idx() ? { ...r, title: val } : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                            <View style={{ width: 112 }}>
                              <SelectField
                                size="sm"
                                value={row().type}
                                items={INPUT_TYPE_OPTIONS}
                                onChange={(val) => {
                                  if (!val) return;
                                  const next = inputRows().map((r, i) =>
                                    i === idx()
                                      ? { ...r, type: val as InputFieldSchemaRow["type"] }
                                      : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                              <Text style={{ fontSize: 12, color: colors.muted }}>
                                {L("Req", "必填")}
                              </Text>
                              <Switch
                                checked={row().required}
                                label={L("Required", "必填")}
                                onChange={(checked) => {
                                  const next = inputRows().map((r, i) =>
                                    i === idx() ? { ...r, required: checked } : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                            <IconButton
                              icon="trash"
                              size="sm"
                              label={L("Remove field", "删除参数")}
                              onPress={() => {
                                const next = inputRows().filter((_, i) => i !== idx());
                                const nextDrafts: Record<number, string> = {};
                                next.forEach((r, i) => {
                                  nextDrafts[i] = r.enumValues.join(", ");
                                });
                                enumDrafts.set(nextDrafts);
                                commitInputRows(next);
                              }}
                            />
                          </View>

                          <View style={{ flexDirection: "row", gap: 8 }}>
                            <View style={{ flex: 1, minWidth: 0 }}>
                              <Input
                                value={row().defaultValue}
                                placeholder={L("Default value", "默认值")}
                                onChange={(val) => {
                                  const next = inputRows().map((r, i) =>
                                    i === idx() ? { ...r, defaultValue: val } : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                            <View style={{ flex: 1, minWidth: 0 }}>
                              <Input
                                value={enumDrafts()[idx()] ?? row().enumValues.join(", ")}
                                placeholder={L("Enum options (a, b, c)", "枚举选项（逗号分隔）")}
                                onChange={(val) => {
                                  enumDrafts.update((prev) => ({ ...prev, [idx()]: val }));
                                  const parsedEnums = val
                                    .split(",")
                                    .map((s) => s.trim())
                                    .filter(Boolean);
                                  const next = inputRows().map((r, i) =>
                                    i === idx() ? { ...r, enumValues: parsedEnums } : r,
                                  );
                                  commitInputRows(next);
                                }}
                              />
                            </View>
                          </View>
                        </View>
                      )}
                    </Each>
                  </If>
                </View>
              </If>
            </View>

            {/* 3. Interactive Step Pipeline */}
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
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  paddingHorizontal: 14,
                  paddingVertical: 10,
                  borderBottomWidth: 1,
                  borderBottomColor: cardEdge(),
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Icon name="steps" size={15} tint={colors.muted} />
                  <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                    {L("Step pipeline", "步骤编排")}
                  </Text>
                  <Badge size="sm" variant="neutral" label={`${doc()!.steps.length}`} />
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0, flexWrap: "wrap" }}>
                  <Button
                    size="sm"
                    variant="outline"
                    icon="bot"
                    label={L("+ LLM", "+ LLM")}
                    testID="wf-add-step-llm"
                    onPress={() => handleAddStep("llm")}
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    icon="tools"
                    label={L("+ Tool", "+ 工具")}
                    testID="wf-add-step-tool"
                    onPress={() => handleAddStep("tool")}
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    icon="workflow"
                    label={L("+ Subflow", "+ 子流")}
                    testID="wf-add-step-workflow"
                    onPress={() => handleAddStep("workflow")}
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    icon="branch"
                    label={L("+ Branch", "+ 分支")}
                    testID="wf-add-step-branch"
                    onPress={() => handleAddStep("branch")}
                  />
                </View>
              </View>

              <View style={{ padding: 10, gap: 4 }}>
                <Each of={doc()!.steps} key={(s) => s.id}>
                  {(st, idx) => {
                    const isSelected = () => selectedStepId() === st().id;
                    const stepSummary = () => {
                      const s = st();
                      if (s.type === "tool") {
                        return s.tool ? `→ ${s.tool}` : L("(no tool selected)", "（未选择工具）");
                      }
                      if (s.type === "workflow") {
                        if (s.workflow) return `⇒ ${s.workflow}`;
                        const cnt = Object.keys(s.workflow_cases ?? {}).length;
                        return L(`${cnt} routes`, `${cnt} 条子流路由`);
                      }
                      if (s.type === "branch") {
                        const cnt = Object.keys(s.cases ?? {}).length;
                        return L(`${cnt} cases`, `${cnt} 条分支`);
                      }
                      const parts: string[] = [];
                      if (s.model) parts.push(s.model);
                      if (s.tools && s.tools.length > 0) {
                        parts.push(L(`${s.tools.length} tools`, `${s.tools.length} 工具`));
                      }
                      if (s.output_schema) parts.push("JSON");
                      return parts.join(" · ");
                    };

                    return (
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 6,
                          paddingHorizontal: 8,
                          paddingVertical: 6,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: isSelected()
                            ? alpha(colors.info, 0.45)
                            : "transparent",
                          backgroundColor: isSelected() ? tints.info : colors.inset,
                          transitionProperty: "background-color, border-color",
                          transitionDuration: duration.quick,
                        }}
                      >
                        {/* Selectable body — sibling to IconButtons (never nested!) */}
                        <View
                          role="button"
                          testID={`wf-step-node-${st().id}`}
                          accessibilityLabel={st().id}
                          accessibilityState={{ selected: isSelected() }}
                          onPress={() => selectedStepId.set(st().id)}
                          hoverStyle={
                            isSelected()
                              ? undefined
                              : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                          }
                          activeStyle={{ transform: [{ scale: press.row }] }}
                          style={{
                            flex: 1,
                            minWidth: 0,
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            paddingVertical: 2,
                            paddingHorizontal: 4,
                            borderRadius: corner.icon,
                          }}
                        >
                          <Text
                            style={{
                              width: 18,
                              fontSize: 11.5,
                              fontFamily: mono,
                              color: colors.faint,
                              fontVariant: ["tabular-nums"],
                              textAlign: "right",
                            }}
                          >
                            {String(idx() + 1)}
                          </Text>
                          <Badge
                            size="sm"
                            label={st().type}
                            variant={
                              st().type === "branch"
                                ? "info"
                                : st().type === "workflow"
                                  ? "accent"
                                  : "neutral"
                            }
                          />
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 13.5,
                              fontWeight: isSelected() ? "600" : "500",
                              color: colors.text,
                              numberOfLines: 1,
                            }}
                          >
                            {st().id}
                          </Text>
                          <If when={Boolean(stepSummary())}>
                            <Text
                              style={{
                                flexShrink: 1,
                                minWidth: 0,
                                fontSize: 12,
                                color: colors.muted,
                                numberOfLines: 1,
                              }}
                            >
                              {stepSummary()}
                            </Text>
                          </If>
                          <View style={{ flex: 1 }} />
                          <If when={Boolean(st().append_context)}>
                            <Badge size="sm" variant="neutral" label={L("+ctx", "+上下文")} />
                          </If>
                          <If when={Boolean(st().terminal)}>
                            <Badge size="sm" variant="accent" label={L("terminal", "终点")} />
                          </If>
                          <If when={Boolean(st().next)}>
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 11.5,
                                color: colors.faint,
                                numberOfLines: 1,
                              }}
                            >
                              {`→ ${st().next}`}
                            </Text>
                          </If>
                        </View>

                        {/* Reorder / Duplicate / Delete sibling actions */}
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
                          <IconButton
                            icon="arrow-up"
                            size="sm"
                            label={L("Move up", "上移")}
                            testID={`wf-step-up-${st().id}`}
                            disabled={idx() === 0}
                            onPress={() => handleMoveStep(idx(), -1)}
                          />
                          <IconButton
                            icon="arrow-down"
                            size="sm"
                            label={L("Move down", "下移")}
                            testID={`wf-step-down-${st().id}`}
                            disabled={idx() >= doc()!.steps.length - 1}
                            onPress={() => handleMoveStep(idx(), 1)}
                          />
                          <IconButton
                            icon="copy"
                            size="sm"
                            label={L("Duplicate step", "复制步骤")}
                            testID={`wf-step-dup-${st().id}`}
                            onPress={() => handleDuplicateStep(idx())}
                          />
                          <IconButton
                            icon="trash"
                            size="sm"
                            label={L("Delete step", "删除步骤")}
                            testID={`wf-step-del-${st().id}`}
                            disabled={doc()!.steps.length <= 1}
                            onPress={() => handleDeleteStep(idx())}
                          />
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </View>

            {/* 4. Selected Step Inspector */}
            <If when={Boolean(selectedStep())}>
              <View
                testID="wf-step-inspector"
                style={{
                  borderRadius: corner.field + 2,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: colors.surface,
                  padding: 14,
                  gap: 14,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Badge
                    variant={selectedStep()!.type === "branch" ? "info" : "neutral"}
                    label={stepTypeLabel(selectedStep()!.type)}
                  />
                  <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "600", color: colors.text }}>
                    {selectedStep()!.id}
                  </Text>
                  <View style={{ flex: 1 }} />
                  <Text style={{ fontSize: 12, color: colors.faint }}>
                    {L("Step inspector", "步骤配置")}
                  </Text>
                </View>

                {/* Step ID & Flow Controls */}
                <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                  <View style={{ flex: 1, minWidth: 180 }}>
                    <Field
                      label={L("Step ID", "步骤标识")}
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
                        <If when={stepIdDraft().trim() !== selectedStep()!.id}>
                          <Button
                            size="sm"
                            variant="secondary"
                            label={L("Rename", "重命名")}
                            testID="wf-inspector-rename-btn"
                            onPress={handleRenameStep}
                          />
                        </If>
                      </View>
                    </Field>
                  </View>

                  <If when={selectedStep()!.type !== "branch"}>
                    <View style={{ flex: 1, minWidth: 180 }}>
                      <Field label={L("Next step", "下一步跳转 (next)")}>
                        <SelectField
                          value={selectedStep()!.next ?? "__auto__"}
                          items={nextStepOptions()}
                          onChange={(val) =>
                            updateSelectedStep((s) => ({
                              ...s,
                              next: !val || val === "__auto__" ? undefined : val,
                            }))
                          }
                        />
                      </Field>
                    </View>
                  </If>
                </View>

                <If when={selectedStep()!.type !== "branch"}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 20, flexWrap: "wrap" }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Switch
                        testID="wf-step-append-context-switch"
                        checked={Boolean(selectedStep()!.append_context)}
                        label={L("Append to {{context}}", "追加到 {{context}}")}
                        onChange={(checked) =>
                          updateSelectedStep((s) => ({ ...s, append_context: checked }))
                        }
                      />
                      <Text style={{ fontSize: 13, color: colors.text }}>
                        {L("Append output to Evidence Log", "输出追加到 {{context}}")}
                      </Text>
                    </View>

                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Switch
                        testID="wf-step-terminal-switch"
                        checked={Boolean(selectedStep()!.terminal)}
                        label={L("Terminal step", "终止步骤")}
                        onChange={(checked) =>
                          updateSelectedStep((s) => ({ ...s, terminal: checked }))
                        }
                      />
                      <Text style={{ fontSize: 13, color: colors.text }}>
                        {L("Terminal step (end workflow)", "终止步骤（结束工作流）")}
                      </Text>
                    </View>
                  </View>

                  {/* Loop Budget Controls */}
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
                              updateSelectedStep((s) => ({
                                ...s,
                                max_visits: undefined,
                                on_limit: undefined,
                              }));
                              return;
                            }
                            const n = Number.parseInt(trimmed, 10);
                            if (Number.isFinite(n) && n >= 1) {
                              updateSelectedStep((s) => ({ ...s, max_visits: n }));
                            }
                          }}
                        />
                      </Field>
                    </View>
                    <If when={typeof selectedStep()!.max_visits === "number"}>
                      <View style={{ flex: 1, minWidth: 180 }}>
                        <Field
                          label={L("On limit fallback (on_limit)", "超限兜底跳转 (on_limit)")}
                          description={L("Step jumped to when budget exhausted", "达到轮次上限后优雅跳转的目标步骤")}
                        >
                          <SelectField
                            testID="wf-step-on-limit-select"
                            value={selectedStep()!.on_limit ?? "__none__"}
                            items={onLimitOptions()}
                            onChange={(val) =>
                              updateSelectedStep((s) => ({
                                ...s,
                                on_limit: !val || val === "__none__" ? undefined : val,
                              }))
                            }
                          />
                        </Field>
                      </View>
                    </If>
                  </View>
                </If>

                <Separator />

                {/* LLM Step Inspector Body */}
                <If when={selectedStep()!.type === "llm"}>
                  <View style={{ gap: 14 }}>
                    <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                      <View style={{ flex: 2, minWidth: 200 }}>
                        <Field label={L("Model override", "步骤模型覆盖")}>
                          <SelectField
                            testID="wf-step-model-select"
                            value={selectedStep()!.model || "__default__"}
                            items={stepModelOptions()}
                            onChange={(val) =>
                              updateSelectedStep((s) => ({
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
                                updateSelectedStep((s) => ({ ...s, temperature: undefined }));
                                return;
                              }
                              const num = Number(trimmed);
                              if (Number.isFinite(num) && num >= 0 && num <= 2) {
                                updateSelectedStep((s) => ({ ...s, temperature: num }));
                              }
                            }}
                          />
                        </Field>
                      </View>
                    </View>

                    {/* Tool Whitelist Pills */}
                    <Field
                      label={L("Allowed tools (whitelist)", "允许调用的工具（白名单）")}
                      description={L(
                        "Click pills to allow this LLM step to invoke specific tools.",
                        "点击切换该 LLM 步骤可调用的工具权限。",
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
                        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                          <Each of={props.tools} key={(t) => t.name}>
                            {(tool) => {
                              const active = () =>
                                (selectedStep()!.tools ?? []).includes(tool().name);
                              return (
                                <View
                                  role="button"
                                  testID={`wf-tool-pill-${tool().name}`}
                                  accessibilityLabel={tool().name}
                                  accessibilityState={{ checked: active() }}
                                  onPress={() => toggleAllowedTool(tool().name)}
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
                                    borderColor: active()
                                      ? alpha(colors.info, 0.5)
                                      : colors.border,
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
                                    {tool().name}
                                  </Text>
                                  <If when={tool().require_approval}>
                                    <Icon name="shield" size={11} tint={colors.warn} />
                                  </If>
                                </View>
                              );
                            }}
                          </Each>
                        </View>
                      </If>
                    </Field>

                    {/* Prompt Template Editor + Clickable Variable Chips */}
                    <View style={{ gap: 6 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                          {L(`Prompt (## ${selectedStep()!.id})`, `提示词模板 (## ${selectedStep()!.id})`)}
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
                        value={doc()!.prompts[selectedStep()!.id] ?? ""}
                        placeholder={L(
                          "Write instructions for this LLM step…",
                          "编写该步骤的提示词指令…",
                        )}
                        onChange={(val) => {
                          const sid = selectedStep()!.id;
                          updateDoc((prev) => ({
                            ...prev,
                            prompts: { ...prev.prompts, [sid]: val },
                          }));
                        }}
                      />
                    </View>

                    {/* Optional Structured Output Schema */}
                    <View style={{ gap: 8 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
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
                          <If when={Boolean(selectedStep()!.output_schema)}>
                            <Badge size="sm" variant="info" label="JSON" />
                          </If>
                        </View>

                        <View style={{ flexDirection: "row", gap: 6 }}>
                          <If when={!selectedStep()!.output_schema}>
                            <Button
                              size="sm"
                              variant="ghost"
                              label={L("Add schema", "添加 Schema")}
                              onPress={() => {
                                outputSchemaDraft.set(DEFAULT_OUTPUT_SCHEMA_TEMPLATE);
                                outputSchemaError.set(null);
                                outputSchemaOpen.set(true);
                                updateSelectedStep((s) => ({
                                  ...s,
                                  output_schema: JSON.parse(DEFAULT_OUTPUT_SCHEMA_TEMPLATE),
                                }));
                              }}
                            />
                          </If>
                          <If when={Boolean(selectedStep()!.output_schema)}>
                            <Button
                              size="sm"
                              variant="ghost"
                              label={L("Clear", "清空")}
                              onPress={() => {
                                outputSchemaDraft.set("");
                                outputSchemaError.set(null);
                                updateSelectedStep((s) => ({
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
                                updateSelectedStep((s) => ({ ...s, output_schema: undefined }));
                                return;
                              }
                              try {
                                const parsed = JSON.parse(trimmed);
                                if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                                  outputSchemaError.set(L("Must be a JSON object", "必须是 JSON 对象"));
                                  return;
                                }
                                outputSchemaError.set(null);
                                updateSelectedStep((s) => ({ ...s, output_schema: parsed }));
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

                {/* Tool Step Inspector Body */}
                <If when={selectedStep()!.type === "tool"}>
                  <View style={{ gap: 14 }}>
                    <Field label={L("Tool", "调用工具")}>
                      <SelectField
                        testID="wf-step-tool-select"
                        value={selectedStep()!.tool ?? null}
                        items={toolOptions()}
                        placeholder={L("Select a registered tool", "选择已注册工具")}
                        onChange={(val) => {
                          if (!val) return;
                          const matchedTool = props.tools.find((t) => t.name === val);
                          const schemaProps = toolSchemaProperties(matchedTool);
                          updateSelectedStep((s) => {
                            const nextArgs: Record<string, unknown> = { ...(s.args ?? {}) };
                            for (const p of schemaProps) {
                              if (p.required && !(p.name in nextArgs)) {
                                nextArgs[p.name] = `{{input.${p.name}}}`;
                              }
                            }
                            return { ...s, tool: val, args: nextArgs };
                          });
                        }}
                      />
                    </Field>

                    {/* Schema-derived & custom Tool arguments */}
                    {(() => {
                      const matchedTool = () =>
                        props.tools.find((t) => t.name === selectedStep()?.tool);
                      const argEntries = () => {
                        const schemaProps = toolSchemaProperties(matchedTool());
                        const curArgs = selectedStep()?.args ?? {};
                        const seen = new Set<string>();
                        const rows: Array<{
                          key: string;
                          description: string;
                          required: boolean;
                          isExtra: boolean;
                        }> = [];
                        for (const p of schemaProps) {
                          seen.add(p.name);
                          rows.push({
                            key: p.name,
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

                      return (
                        <View style={{ gap: 10 }}>
                          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                            {L("Tool arguments", "工具入参")}
                          </Text>

                          <If
                            when={argEntries().length > 0}
                            else={
                              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                                {L("This tool takes no required parameters.", "该工具没有必填入参。")}
                              </Text>
                            }
                          >
                            <Each of={argEntries()} key={(e) => e.key}>
                              {(entry) => {
                                const valStr = () => {
                                  const raw = selectedStep()?.args?.[entry().key];
                                  if (raw === undefined || raw === null) return "";
                                  return typeof raw === "string" ? raw : JSON.stringify(raw);
                                };
                                return (
                                  <Field
                                    label={entry().key}
                                    required={entry().required}
                                    description={entry().description || undefined}
                                  >
                                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                                      <View style={{ flex: 1, minWidth: 0 }}>
                                        <Input
                                          value={valStr()}
                                          placeholder={`{{input.${entry().key}}}`}
                                          onChange={(val) =>
                                            updateSelectedStep((s) => {
                                              const nextArgs = { ...(s.args ?? {}) };
                                              if (val === "" && !entry().required && !entry().isExtra) {
                                                delete nextArgs[entry().key];
                                              } else {
                                                nextArgs[entry().key] = val;
                                              }
                                              return { ...s, args: nextArgs };
                                            })
                                          }
                                        />
                                      </View>
                                      <If when={entry().isExtra}>
                                        <IconButton
                                          icon="trash"
                                          size="sm"
                                          label={L("Remove argument", "移除参数")}
                                          onPress={() =>
                                            updateSelectedStep((s) => {
                                              const nextArgs = { ...(s.args ?? {}) };
                                              delete nextArgs[entry().key];
                                              return { ...s, args: nextArgs };
                                            })
                                          }
                                        />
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
                                onSubmit={() => {
                                  const k = newArgKey().trim();
                                  if (!k) return;
                                  updateSelectedStep((s) => ({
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
                                updateSelectedStep((s) => ({
                                  ...s,
                                  args: { ...(s.args ?? {}), [k]: `{{input.${k}}}` },
                                }));
                                newArgKey.set("");
                              }}
                            />
                          </View>
                        </View>
                      );
                    })()}
                  </View>
                </If>

                {/* Sub-workflow Step Inspector Body */}
                <If when={selectedStep()!.type === "workflow"}>
                  <View style={{ gap: 14 }}>
                    <Field label={L("Dispatch mode", "调度模式")}>
                      <Segmented
                        size="small"
                        fill
                        value={
                          selectedStep()!.workflow_on ||
                          Object.keys(selectedStep()!.workflow_cases ?? {}).length > 0
                            ? "dynamic"
                            : "static"
                        }
                        options={[
                          { value: "static", label: L("Single target", "指定单个子工作流") },
                          { value: "dynamic", label: L("Dynamic intent map", "按表达式动态路由") },
                        ]}
                        onChange={(mode) => {
                          if (mode === "static") {
                            workflowCaseRows.set([]);
                            updateSelectedStep((s) => ({
                              ...s,
                              workflow:
                                s.workflow ??
                                workspaceWorkflowOptions()[0]?.value ??
                                "sub_workflow",
                              workflow_on: undefined,
                              workflow_cases: undefined,
                            }));
                          } else {
                            const fallbackWf =
                              workspaceWorkflowOptions()[0]?.value ?? "sub_workflow";
                            const nextCases =
                              workflowCaseRows().length > 0
                                ? workflowCaseRows()
                                : [
                                    {
                                      rowId: nextCaseRowId++,
                                      key: "default",
                                      target: fallbackWf,
                                    },
                                  ];
                            workflowCaseRows.set(nextCases);
                            updateSelectedStep((s) => ({
                              ...s,
                              workflow: undefined,
                              workflow_on: s.workflow_on || "{{input.intent}}",
                              workflow_cases: rowsToCases(nextCases),
                            }));
                          }
                        }}
                      />
                    </Field>

                    <If
                      when={
                        !(
                          selectedStep()!.workflow_on ||
                          Object.keys(selectedStep()!.workflow_cases ?? {}).length > 0
                        )
                      }
                      else={
                        <View style={{ gap: 10 }}>
                          <Field label={L("Dispatch expression (workflow_on)", "路由表达式 (workflow_on)")}>
                            <Input
                              value={selectedStep()!.workflow_on ?? ""}
                              placeholder="{{steps.classify_intent.output.intent}}"
                              onChange={(val) =>
                                updateSelectedStep((s) => ({ ...s, workflow_on: val }))
                              }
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
                                {L("Workflow routes (value → workflow)", "子工作流映射 (匹配值 → 工作流名称)")}
                              </Text>
                              <Button
                                size="sm"
                                variant="outline"
                                icon="plus"
                                label={L("Add route", "添加映射")}
                                onPress={() => {
                                  const next = [
                                    ...workflowCaseRows(),
                                    {
                                      rowId: nextCaseRowId++,
                                      key: `intent_${workflowCaseRows().length + 1}`,
                                      target: workspaceWorkflowOptions()[0]?.value ?? "",
                                    },
                                  ];
                                  workflowCaseRows.set(next);
                                  updateSelectedStep((s) => ({
                                    ...s,
                                    workflow_cases: rowsToCases(next),
                                  }));
                                }}
                              />
                            </View>
                            <Each of={workflowCaseRows()} key={(r) => String(r.rowId)}>
                              {(row) => (
                                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                  <View style={{ flex: 1, minWidth: 90 }}>
                                    <Input
                                      value={row().key}
                                      placeholder="default"
                                      onChange={(val) => {
                                        const next = workflowCaseRows().map((r) =>
                                          r.rowId === row().rowId ? { ...r, key: val } : r,
                                        );
                                        workflowCaseRows.set(next);
                                        updateSelectedStep((s) => ({
                                          ...s,
                                          workflow_cases: rowsToCases(next),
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
                                        const next = workflowCaseRows().map((r) =>
                                          r.rowId === row().rowId ? { ...r, target: val } : r,
                                        );
                                        workflowCaseRows.set(next);
                                        updateSelectedStep((s) => ({
                                          ...s,
                                          workflow_cases: rowsToCases(next),
                                        }));
                                      }}
                                    />
                                  </View>
                                  <IconButton
                                    icon="trash"
                                    size="sm"
                                    label={L("Remove route", "删除映射")}
                                    onPress={() => {
                                      const next = workflowCaseRows().filter(
                                        (r) => r.rowId !== row().rowId,
                                      );
                                      workflowCaseRows.set(next);
                                      updateSelectedStep((s) => ({
                                        ...s,
                                        workflow_cases: rowsToCases(next),
                                      }));
                                    }}
                                  />
                                </View>
                              )}
                            </Each>
                          </View>
                        </View>
                      }
                    >
                      <Field label={L("Target workflow", "目标子工作流")}>
                        <Input
                          testID="wf-step-workflow-input"
                          value={selectedStep()!.workflow ?? ""}
                          placeholder="diagram_generator"
                          onChange={(val) =>
                            updateSelectedStep((s) => ({ ...s, workflow: val }))
                          }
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
                                  updateSelectedStep((s) => ({ ...s, workflow: opt().value }))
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

                    {/* Fan-out & Checkpoint */}
                    <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap" }}>
                      <View style={{ flex: 1, minWidth: 160 }}>
                        <Field label={L("Fan-out array (foreach)", "批量遍历列表 (foreach)")}>
                          <Input
                            testID="wf-step-foreach-input"
                            value={selectedStep()!.foreach ?? ""}
                            placeholder="{{steps.extract.output.items}}"
                            onChange={(val) =>
                              updateSelectedStep((s) => ({
                                ...s,
                                foreach: val.trim() ? val : undefined,
                              }))
                            }
                          />
                        </Field>
                      </View>
                      <View style={{ flex: 1, minWidth: 160 }}>
                        <Field label={L("Checkpoint key (dedup)", "去重键 (checkpoint_key)")}>
                          <Input
                            testID="wf-step-checkpoint-input"
                            value={selectedStep()!.checkpoint_key ?? ""}
                            placeholder="{{item.dedup_key}}"
                            onChange={(val) =>
                              updateSelectedStep((s) => ({
                                ...s,
                                checkpoint_key: val.trim() ? val : undefined,
                              }))
                            }
                          />
                        </Field>
                      </View>
                    </View>

                    {/* Sub-workflow Arguments */}
                    <View style={{ gap: 8 }}>
                      <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                        {L("Child workflow input (args)", "传入子工作流参数 (args)")}
                      </Text>
                      <Each of={Object.entries(selectedStep()!.args ?? {})} key={([k]) => k}>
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
                                    updateSelectedStep((s) => ({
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
                                  updateSelectedStep((s) => {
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
                              updateSelectedStep((s) => ({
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
                            updateSelectedStep((s) => ({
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

                {/* Branch Step Inspector Body */}
                <If when={selectedStep()!.type === "branch"}>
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
                          value={selectedStep()!.on ?? ""}
                          placeholder="{{steps.analyze_intent.output.intent}}"
                          onChange={(val) =>
                            updateSelectedStep((s) => ({ ...s, on: val }))
                          }
                        />
                      </Field>

                      <If when={branchOnChips().length > 0}>
                        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                          <Each of={branchOnChips()} key={(c) => c}>
                            {(chip) => (
                              <View
                                role="button"
                                accessibilityLabel={chip()}
                                onPress={() =>
                                  updateSelectedStep((s) => ({ ...s, on: chip() }))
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
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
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
                                    rowId: nextCaseRowId++,
                                    key: "default",
                                    target: fallbackTarget,
                                  },
                                ];
                                caseRows.set(next);
                                updateSelectedStep((s) => ({ ...s, cases: rowsToCases(next) }));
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
                                  rowId: nextCaseRowId++,
                                  key: `case_${caseRows().length + 1}`,
                                  target: fallbackTarget,
                                },
                              ];
                              caseRows.set(next);
                              updateSelectedStep((s) => ({ ...s, cases: rowsToCases(next) }));
                            }}
                          />
                        </View>
                      </View>

                      <Each of={caseRows()} key={(r) => String(r.rowId)}>
                        {(row) => (
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <View style={{ flex: 1, minWidth: 100 }}>
                              <Input
                                value={row().key}
                                placeholder={L("Match value (or default)", "匹配值（或 default）")}
                                onChange={(val) => {
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, key: val } : r,
                                  );
                                  caseRows.set(next);
                                  updateSelectedStep((s) => ({ ...s, cases: rowsToCases(next) }));
                                }}
                              />
                            </View>
                            <Text style={{ fontSize: 13, color: colors.faint }}>→</Text>
                            <View style={{ flex: 1, minWidth: 120 }}>
                              <SelectField
                                size="sm"
                                value={row().target || null}
                                items={branchTargetOptions()}
                                placeholder={L("Target step", "选择目标步骤")}
                                onChange={(val) => {
                                  if (!val) return;
                                  const next = caseRows().map((r) =>
                                    r.rowId === row().rowId ? { ...r, target: val } : r,
                                  );
                                  caseRows.set(next);
                                  updateSelectedStep((s) => ({ ...s, cases: rowsToCases(next) }));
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
                                updateSelectedStep((s) => ({ ...s, cases: rowsToCases(next) }));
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
          </>
        </If>
      </View>
    </Scroll>
  );
}
