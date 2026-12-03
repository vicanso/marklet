import { batch, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import {
  convertToMultiStep,
  type EditableWorkflowDoc,
  type InputFieldSchemaRow,
  inputSchemaToRows,
  parsedToEditableDoc,
  rowsToInputSchema,
  scanInputVariables,
  serializeWorkflowMarkdown,
} from "../lib/workflowSerializer";
import { createDefaultStep } from "../lib/workflowTemplates";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  TokenBudgetStatus,
  UnifiedToolInfo,
  WorkflowDetail,
  WorkflowSummary,
} from "../store/types";
import { alpha, Badge, Button, cardEdge, CodeEditor, colors, corner, Icon, mono, tints } from "../ui";
import { TokenBudgetAlertBanner } from "./TokenBudgetView";
import {
  buildModelOptions,
  deleteStepFromDoc,
  duplicateStepInDoc,
  moveStepInDoc,
  renameStepInDoc,
} from "./workflow-builder/helpers";
import { WorkflowInputSchemaCard } from "./workflow-builder/WorkflowInputSchemaCard";
import { WorkflowSettingsCard } from "./workflow-builder/WorkflowSettingsCard";
import { type AddStepKind, WorkflowStepList } from "./workflow-builder/WorkflowStepList";

export {
  computeArgsForToolSwitch,
  isToolAllowedByWhitelist,
  parseToolArgInput,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
} from "./workflow-builder/helpers";

export interface WorkflowVisualBuilderProps {
  detail: WorkflowDetail | null;
  rawMarkdown: string;
  models: ModelConfig[];
  defaultModel?: string | null;
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  budgetStatus?: TokenBudgetStatus | null;
  focusStepRequest?: { stepId: string; seq: number } | null;
  compact?: boolean;
  onChangeMarkdown: (nextMarkdown: string) => void;
  onSwitchToMarkdown: () => void;
}

export function WorkflowVisualBuilder(props: WorkflowVisualBuilderProps) {
  const doc = signal<EditableWorkflowDoc | null>(null);
  const selectedStepId = signal<string | null>(null);
  const inspectorExpanded = signal(false);
  const hydrateVersion = signal(0);

  const settingsOpen = signal(false);
  const inputsOpen = signal(false);

  // Local input schema drafts to prevent mid-typing re-formatting/cursor jitter
  const inputRows = signal<InputFieldSchemaRow[]>([]);
  const enumDrafts = signal<Record<number, string>>({});

  let lastEmittedMarkdown: string | null = null;
  let lastWorkflowName: string | null = null;
  let lastWasStaleParsed = false;
  let lastFocusSeq = 0;

  const hydrateInputRows = (schema: Record<string, unknown> | null) => {
    const rows = inputSchemaToRows(schema);
    inputRows.set(rows);
    const drafts: Record<number, string> = {};
    rows.forEach((r, i) => {
      drafts[i] = r.enumValues.join(", ");
    });
    enumDrafts.set(drafts);
  };

  // Re-hydrate local editable document when switching workflows or when Markdown is edited externally
  effect(() => {
    const det = props.detail;
    const raw = props.rawMarkdown;
    const wfName = det?.name ?? null;
    const parsed = det?.parsed ?? null;

    const normRaw = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    const parsedRaw =
      typeof parsed?.raw_markdown === "string"
        ? parsed.raw_markdown.replace(/\r\n/g, "\n").replace(/\r/g, "\n")
        : null;
    const isStaleParsed = parsedRaw !== null && parsedRaw !== normRaw;

    const workflowSwitched = wfName !== lastWorkflowName;
    if (
      !workflowSwitched &&
      raw === lastEmittedMarkdown &&
      !lastWasStaleParsed &&
      untracked(() => doc() !== null)
    ) {
      return;
    }

    lastWorkflowName = wfName;
    if (!parsed) {
      lastWasStaleParsed = false;
      batch(() => {
        doc.set(null);
        selectedStepId.set(null);
      });
      return;
    }

    const hydrated = parsedToEditableDoc(parsed, raw);
    lastEmittedMarkdown = raw;
    lastWasStaleParsed = isStaleParsed;
    const curSelected = untracked(() => selectedStepId());
    const stillValid = curSelected && hydrated.steps.some((s) => s.id === curSelected);
    const nextSelected = stillValid ? curSelected : (hydrated.steps[0]?.id ?? null);

    batch(() => {
      doc.set(hydrated);
      hydrateInputRows(hydrated.input_schema);

      if (workflowSwitched) {
        settingsOpen.set(false);
        inputsOpen.set(false);
        inspectorExpanded.set(false);
      }

      selectedStepId.set(nextSelected);
      hydrateVersion.update((v) => v + 1);
    });
  });

  effect(() => {
    const req = props.focusStepRequest;
    const curDoc = doc();
    if (!req || req.seq === lastFocusSeq || !curDoc) return;
    if (!curDoc.steps.some((s) => s.id === req.stepId)) return;
    lastFocusSeq = req.seq;
    batch(() => {
      selectedStepId.set(req.stepId);
      inspectorExpanded.set(true);
    });
  });

  const commitDoc = (next: EditableWorkflowDoc) => {
    doc.set(next);
    const md = serializeWorkflowMarkdown(next);
    lastEmittedMarkdown = md;
    lastWasStaleParsed = false;
    props.onChangeMarkdown(md);
  };

  const updateDoc = (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => {
    const cur = doc();
    if (!cur) return;
    commitDoc(updater(cur));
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

  const applyDocAndSelection = (
    nextDoc: EditableWorkflowDoc,
    nextStepId: string | null,
    expandInspector = false,
  ) => {
    const md = serializeWorkflowMarkdown(nextDoc);
    lastEmittedMarkdown = md;
    lastWasStaleParsed = false;
    batch(() => {
      selectedStepId.set(nextStepId);
      if (expandInspector) {
        inspectorExpanded.set(true);
      }
      doc.set(nextDoc);
    });
    props.onChangeMarkdown(md);
  };

  const handleRenameStep = (oldId: string, nextId: string) => {
    const curDoc = doc();
    if (!curDoc) return;
    applyDocAndSelection(renameStepInDoc(curDoc, oldId, nextId), nextId, true);
  };

  const handleAddStep = (kind: AddStepKind) => {
    const curDoc = doc();
    if (!curDoc) return;
    const availWfs = (props.workflows ?? [])
      .map((w) => w.name)
      .filter((n) => n !== curDoc.name);
    const selIdx = selectedStepIndex();
    const insertAt = selIdx >= 0 ? selIdx + 1 : curDoc.steps.length;
    const created = createDefaultStep(
      kind,
      curDoc.steps,
      props.tools,
      availWfs,
      selIdx >= 0 ? selIdx : undefined,
    );
    const nextSteps = [...curDoc.steps];
    nextSteps.splice(insertAt, 0, ...created.steps);
    applyDocAndSelection(
      {
        ...curDoc,
        is_single_prompt: false,
        steps: nextSteps,
        prompts: { ...curDoc.prompts, ...created.prompts },
      },
      created.selectId,
      true,
    );
  };

  const handleMoveStep = (index: number, delta: -1 | 1) => {
    const curDoc = doc();
    if (!curDoc) return;
    const nextDoc = moveStepInDoc(curDoc, index, delta);
    if (nextDoc) commitDoc(nextDoc);
  };

  const handleDuplicateStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    const res = duplicateStepInDoc(curDoc, index);
    if (res) applyDocAndSelection(res.nextDoc, res.newId, true);
  };

  const handleDeleteStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    const res = deleteStepFromDoc(curDoc, index);
    if (!res) return;
    if (selectedStepId() === res.removedId) {
      applyDocAndSelection(res.nextDoc, res.fallbackId);
    } else {
      commitDoc(res.nextDoc);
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

  const handleSelectStepToggle = (stepId: string) => {
    if (selectedStepId() === stepId) {
      inspectorExpanded.set(!inspectorExpanded());
    } else {
      batch(() => {
        selectedStepId.set(stepId);
        inspectorExpanded.set(true);
      });
    }
  };

  const modelOptions = () =>
    buildModelOptions(props.models, props.secrets, doc()?.model, {
      includeWorkspaceDefault: true,
      defaultModel: props.defaultModel,
    });

  const handleConvertToMultiStep = () => {
    const curDoc = doc();
    if (!curDoc) return;
    applyDocAndSelection(convertToMultiStep(curDoc), "main", true);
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
                  <Each
                    of={parseErrors().slice(0, 3)}
                    key={(d) => `${d.line}:${d.code}:${d.message}`}
                  >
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
            {/* Live Token Budget Tripped-Breaker Alert (visible even when Settings card is collapsed) */}
            <TokenBudgetAlertBanner
              status={props.budgetStatus}
              testID="wf-builder-budget-tripped"
            />

            {/* 1. Workflow Settings & Schedule Card */}
            <WorkflowSettingsCard
              doc={doc()!}
              open={settingsOpen()}
              onToggleOpen={() => settingsOpen.update((v) => !v)}
              modelOptions={modelOptions()}
              budgetStatus={props.budgetStatus}
              onUpdateDoc={updateDoc}
            />

            {/* 2. Visual Input Schema Card */}
            <WorkflowInputSchemaCard
              open={inputsOpen()}
              onToggleOpen={() => inputsOpen.update((v) => !v)}
              inputRows={inputRows()}
              enumDrafts={enumDrafts()}
              onCommitInputRows={commitInputRows}
              onSetEnumDrafts={(next) => enumDrafts.set(next)}
              onUpdateEnumDraft={(idx, val) =>
                enumDrafts.update((prev) => ({ ...prev, [idx]: val }))
              }
              onScanInputs={handleScanInputs}
              onAddInputRow={handleAddInputRow}
            />

            {/* 3. Single-Prompt Prompt Editor OR Interactive Step Pipeline */}
            <If
              when={Boolean(doc()?.is_single_prompt)}
              else={
                <WorkflowStepList
                  doc={doc()!}
                  selectedStepId={selectedStepId()}
                  inspectorExpanded={inspectorExpanded()}
                  hydrateVersion={hydrateVersion()}
                  inputRows={inputRows()}
                  models={props.models}
                  secrets={props.secrets}
                  tools={props.tools}
                  workflows={props.workflows}
                  diagnostics={props.detail?.diagnostics ?? []}
                  parsed={props.detail?.parsed ?? null}
                  onSelectStepToggle={handleSelectStepToggle}
                  onCollapseInspector={() => inspectorExpanded.set(false)}
                  onAddStep={handleAddStep}
                  onMoveStep={handleMoveStep}
                  onDuplicateStep={handleDuplicateStep}
                  onDeleteStep={handleDeleteStep}
                  onRenameStep={handleRenameStep}
                  onUpdateDoc={updateDoc}
                  onUpdateSelectedStep={updateSelectedStep}
                />
              }
            >
              <View
                testID="wf-single-prompt-card"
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
                    paddingVertical: 11,
                    borderBottomWidth: 1,
                    borderBottomColor: cardEdge(),
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Icon name="document" size={15} tint={colors.muted} />
                    <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                      {L("Prompt", "提示词正文")}
                    </Text>
                    <Badge
                      size="sm"
                      variant="info"
                      label={L("Single prompt", "单步模式")}
                    />
                  </View>
                  <Button
                    size="sm"
                    variant="outline"
                    icon="layers"
                    label={L("Convert to multi-step", "转为多步工作流")}
                    testID="wf-convert-multistep-btn"
                    onPress={handleConvertToMultiStep}
                  />
                </View>
                <View style={{ padding: 12 }}>
                  <CodeEditor
                    testID="wf-single-prompt-editor"
                    value={doc()?.prompts.main ?? ""}
                    language="markdown"
                    minHeight={220}
                    onChange={(val) =>
                      updateDoc((prev) => ({
                        ...prev,
                        prompts: { ...prev.prompts, main: val },
                      }))
                    }
                  />
                </View>
              </View>
            </If>
          </>
        </If>
      </View>
    </Scroll>
  );
}
