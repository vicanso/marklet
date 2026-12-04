import { batch, effect, type JSX, signal, Text, untracked, View } from "nsh";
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
import type {
  ModelConfig,
  RunDetail,
  SecretInfo,
  StepDefinition,
  TokenBudgetStatus,
  UnifiedToolInfo,
  WorkflowDetail,
  WorkflowSummary,
} from "../store/types";
import {
  alpha,
  Button,
  colors,
  corner,
  Empty,
  Icon,
  Segmented,
  SplitPane,
  SplitPaneGroup,
  tints,
} from "../ui";
import { TokenBudgetAlertBanner } from "./TokenBudgetView";
import {
  buildModelOptions,
  deleteStepFromDoc,
  duplicateStepInDoc,
  renameStepInDoc,
} from "./workflow-builder/helpers";
import {
  applyTerminalFixInDoc,
  cleanDisallowedFieldsInDoc,
  type DiagnosticQuickFix,
} from "./workflow-builder/inspector/inlineDiagnostics";
import { WorkflowConfigurePanel } from "./workflow-builder/inspector/WorkflowConfigurePanel";
import { type FlowSelectionTarget, WorkflowFlowCanvas } from "./workflow-flow";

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
  selectedTarget?: FlowSelectionTarget | null;
  onSelectTarget?: (target: FlowSelectionTarget) => void;
  panelMode?: "configure" | "debug";
  onChangePanelMode?: (mode: "configure" | "debug") => void;
  focusTargetRequest?: { target: FlowSelectionTarget; seq: number } | null;
  onClearFocusTarget?: () => void;
  focusStepRequest?: { stepId: string; seq: number } | null;
  liveRunDetail?: RunDetail | null;
  compact?: boolean;
  onChangeMarkdown: (nextMarkdown: string) => void;
  onSwitchToMarkdown: () => void;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  renderDebugPanel?: () => JSX.Element;
}

export function WorkflowVisualBuilder(props: WorkflowVisualBuilderProps) {
  const doc = signal<EditableWorkflowDoc | null>(null);
  const localTarget = signal<FlowSelectionTarget>({ kind: "workflow" });
  const localPanelMode = signal<"configure" | "debug">("configure");
  const hydrateVersion = signal(0);
  const focusSeq = signal(0);
  const inputsOpen = signal(true);

  const inputRows = signal<InputFieldSchemaRow[]>([]);
  const enumDrafts = signal<Record<number, string>>({});

  let lastEmittedMarkdown: string | null = null;
  let lastWorkflowName: string | null = null;
  let lastWasStaleParsed = false;
  let lastFocusSeq = 0;
  let lastFocusTargetSeq = 0;

  const activeTarget = (): FlowSelectionTarget => props.selectedTarget ?? localTarget();
  const activePanelMode = (): "configure" | "debug" => props.panelMode ?? localPanelMode();

  const selectTarget = (target: FlowSelectionTarget) => {
    if (props.onSelectTarget) {
      props.onSelectTarget(target);
    } else {
      localTarget.set(target);
    }
  };

  const changePanelMode = (mode: "configure" | "debug") => {
    if (props.onChangePanelMode) {
      props.onChangePanelMode(mode);
    } else {
      localPanelMode.set(mode);
    }
  };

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
      });
      return;
    }

    const hydrated = parsedToEditableDoc(parsed, raw);
    lastEmittedMarkdown = raw;
    lastWasStaleParsed = isStaleParsed;
    const curTarget = untracked(() => activeTarget());
    const targetInvalidStep =
      curTarget.kind === "step" && !hydrated.steps.some((s) => s.id === curTarget.stepId);

    batch(() => {
      doc.set(hydrated);
      hydrateInputRows(hydrated.input_schema);

      if (workflowSwitched) {
        inputsOpen.set(true);
        if (!props.onSelectTarget) {
          selectTarget({ kind: "workflow" });
        }
      } else if (targetInvalidStep) {
        selectTarget({ kind: "workflow" });
      }

      hydrateVersion.update((v) => v + 1);
    });
  });

  effect(() => {
    const req = props.focusStepRequest;
    const curDoc = doc();
    if (!req || req.seq === lastFocusSeq || !curDoc) return;
    if (!curDoc.steps.some((s) => s.id === req.stepId)) return;
    lastFocusSeq = req.seq;
    focusSeq.update((n) => n + 1);
    selectTarget({ kind: "step", stepId: req.stepId });
    changePanelMode("configure");
  });

  effect(() => {
    const req = props.focusTargetRequest;
    const curDoc = doc();
    if (!req || req.seq === lastFocusTargetSeq || !curDoc) return;
    const target = req.target;
    if (
      target.kind === "step" &&
      !curDoc.steps.some((s) => s.id === target.stepId)
    ) {
      return;
    }
    lastFocusTargetSeq = req.seq;
    focusSeq.update((n) => n + 1);
    selectTarget(target);
    changePanelMode("configure");
    props.onClearFocusTarget?.();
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

  const updateStepAt = (
    stepIndex: number,
    updater: (step: StepDefinition) => StepDefinition,
  ) => {
    updateDoc((prev) => ({
      ...prev,
      steps: prev.steps.map((s, idx) => (idx === stepIndex ? updater(s) : s)),
    }));
  };

  const applyDocAndTarget = (
    nextDoc: EditableWorkflowDoc,
    nextTarget: FlowSelectionTarget,
    switchToConfigure = true,
  ) => {
    const md = serializeWorkflowMarkdown(nextDoc);
    lastEmittedMarkdown = md;
    lastWasStaleParsed = false;
    batch(() => {
      doc.set(nextDoc);
      selectTarget(nextTarget);
      if (switchToConfigure) {
        changePanelMode("configure");
      }
    });
    props.onChangeMarkdown(md);
  };

  const handleRenameStep = (oldId: string, nextId: string) => {
    const curDoc = doc();
    if (!curDoc) return;
    applyDocAndTarget(
      renameStepInDoc(curDoc, oldId, nextId),
      { kind: "step", stepId: nextId },
      true,
    );
  };

  const handleInsertAt = (
    insertIndex: number,
    created: {
      steps: StepDefinition[];
      prompts: Record<string, string>;
      selectId: string;
    },
  ) => {
    const curDoc = doc();
    if (!curDoc) return;
    const boundedIdx = Math.max(0, Math.min(insertIndex, curDoc.steps.length));
    const nextSteps = [...curDoc.steps];
    nextSteps.splice(boundedIdx, 0, ...created.steps);
    applyDocAndTarget(
      {
        ...curDoc,
        is_single_prompt: false,
        steps: nextSteps,
        prompts: { ...curDoc.prompts, ...created.prompts },
      },
      { kind: "step", stepId: created.selectId },
      true,
    );
  };

  const handleReorder = (fromIndex: number, toIndex: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    if (
      fromIndex < 0 ||
      toIndex < 0 ||
      fromIndex >= curDoc.steps.length ||
      toIndex >= curDoc.steps.length ||
      fromIndex === toIndex
    ) {
      return;
    }
    const nextSteps = [...curDoc.steps];
    const [moved] = nextSteps.splice(fromIndex, 1);
    nextSteps.splice(toIndex, 0, moved);
    commitDoc({ ...curDoc, steps: nextSteps });
  };

  const handleDuplicateStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    const res = duplicateStepInDoc(curDoc, index);
    if (res) applyDocAndTarget(res.nextDoc, { kind: "step", stepId: res.newId }, true);
  };

  const handleDeleteStep = (index: number) => {
    const curDoc = doc();
    if (!curDoc) return;
    const res = deleteStepFromDoc(curDoc, index);
    if (!res) return;
    const curTarget = activeTarget();
    if (curTarget.kind === "step" && curTarget.stepId === res.removedId) {
      applyDocAndTarget(
        res.nextDoc,
        res.fallbackId ? { kind: "step", stepId: res.fallbackId } : { kind: "workflow" },
        false,
      );
    } else {
      commitDoc(res.nextDoc);
    }
  };

  const handleApplyDocMutation = (
    nextDoc: EditableWorkflowDoc,
    selectStepId?: string | null,
  ) => {
    const curTarget = activeTarget();
    if (typeof selectStepId === "string" && selectStepId) {
      const targetExists = nextDoc.steps.some((s) => s.id === selectStepId);
      const isNewInsertion = !doc()?.steps.some((s) => s.id === selectStepId);
      if (targetExists) {
        applyDocAndTarget(
          nextDoc,
          { kind: "step", stepId: selectStepId },
          isNewInsertion,
        );
        return;
      }
    }
    if (
      curTarget.kind === "step" &&
      !nextDoc.steps.some((s) => s.id === curTarget.stepId)
    ) {
      const fallback = nextDoc.steps[0]?.id;
      applyDocAndTarget(
        nextDoc,
        fallback ? { kind: "step", stepId: fallback } : { kind: "workflow" },
        false,
      );
      return;
    }
    commitDoc(nextDoc);
  };

  const handleConvertToMultiStep = () => {
    const curDoc = doc();
    if (!curDoc) return;
    applyDocAndTarget(convertToMultiStep(curDoc), { kind: "step", stepId: "main" }, true);
  };

  const handleChangeSinglePrompt = (markdown: string) => {
    updateDoc((prev) => ({
      ...prev,
      prompts: { ...prev.prompts, main: markdown },
    }));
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

  const handleApplyQuickFix = (fix: DiagnosticQuickFix) => {
    const curDoc = doc();
    if (fix.kind === "set_terminal" && curDoc) {
      commitDoc(applyTerminalFixInDoc(curDoc, fix.targetStepId));
      return;
    }
    if (fix.kind === "remove_disallowed_fields" && curDoc) {
      commitDoc(cleanDisallowedFieldsInDoc(curDoc, fix.targetStepId));
      return;
    }
    props.onApplyQuickFix?.(fix);
  };

  const modelOptions = () =>
    buildModelOptions(props.models, props.secrets, doc()?.model, {
      includeWorkspaceDefault: true,
      defaultModel: props.defaultModel,
    });

  const parseErrors = () =>
    (props.detail?.diagnostics ?? []).filter((d) => d.severity === "error");

  return (
    <If
      when={doc()}
      else={
        <View style={{ flex: 1, padding: 24, justifyContent: "center", alignItems: "center" }}>
          <View
            testID="wf-visual-parse-fallback"
            style={{
              maxWidth: 580,
              width: "100%",
              padding: 18,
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
                  "Visual editor paused: invalid workflow definition",
                  "无法加载可视化编排：工作流定义存在语法错误",
                )}
              </Text>
            </View>
            <Text style={{ fontSize: 13, lineHeight: 19, color: colors.text }}>
              {L(
                "View in source to resolve syntax or unrecognized YAML fields. Your draft is safely preserved.",
                "请在源码视图中修复语法或未识别的 YAML 字段；当前草稿内容已完整保留。",
              )}
            </Text>
            <If when={parseErrors().length > 0}>
              <View style={{ gap: 4 }}>
                <Each
                  of={parseErrors().slice(0, 3)}
                  key={(d) => `${d.line}:${d.code}:${d.message}`}
                >
                  {(diag) => (
                    <Text style={{ fontSize: 12.5, color: colors.danger }}>
                      {diag().message}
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
                label={L("View in source", "在源码中查看")}
                testID="wf-view-in-source-btn"
                onPress={() => props.onSwitchToMarkdown()}
              />
            </View>
          </View>
        </View>
      }
    >
      {(activeDoc) => (
      <SplitPaneGroup axis="horizontal">
        {/* Left Pane: Interactive Flow Canvas (Start -> Steps -> Output) */}
        <SplitPane minSize={380} style={{ backgroundColor: colors.background }}>
          <View testID="wf-flow-canvas-pane" style={{ flex: 1 }}>
            <TokenBudgetAlertBanner
              status={props.budgetStatus}
              testID="wf-builder-budget-tripped"
            />

            <View style={{ flex: 1 }}>
              <WorkflowFlowCanvas
                doc={activeDoc()}
                selectedTarget={activeTarget()}
                onSelectTarget={selectTarget}
                diagnostics={props.detail?.diagnostics ?? []}
                parsed={props.detail?.parsed ?? null}
                tools={props.tools}
                workflows={props.workflows}
                onInsertAt={handleInsertAt}
                onApplyDocMutation={handleApplyDocMutation}
                onReorder={handleReorder}
                onDuplicateStep={handleDuplicateStep}
                onDeleteStep={handleDeleteStep}
                onConvertToMultiStep={handleConvertToMultiStep}
                onChangeSinglePrompt={handleChangeSinglePrompt}
                liveRunDetail={activePanelMode() === "debug" ? (props.liveRunDetail ?? null) : null}
                compact={props.compact}
              />
            </View>
          </View>
        </SplitPane>

        {/* Right Pane: Configure | Debug Inspector */}
        <SplitPane
          size={410}
          minSize={350}
          maxSize={520}
          style={{ backgroundColor: colors.surface }}
        >
          <View style={{ flex: 1 }}>
            <View
              style={{
                paddingHorizontal: 14,
                paddingVertical: 10,
                borderBottomWidth: 1,
                borderBottomColor: colors.line,
                backgroundColor: colors.surface,
              }}
            >
              <Segmented
                fill
                size="small"
                value={activePanelMode()}
                accessibilityLabel={L("Inspector mode", "检查器模式")}
                options={[
                  {
                    value: "configure",
                    label: L("Configure", "配置"),
                    testID: "wf-panel-mode-configure",
                  },
                  {
                    value: "debug",
                    label: L("Debug", "调试"),
                    testID: "wf-panel-mode-debug",
                  },
                ]}
                onChange={changePanelMode}
              />
            </View>

            <If
              when={activePanelMode() === "configure"}
              else={
                props.renderDebugPanel ? (
                  props.renderDebugPanel()
                ) : (
                  <Empty
                    icon="play"
                    title={L("Debug panel unavailable", "调试面板未挂载")}
                    description={L(
                      "Open this workflow in the editor to debug live runs.",
                      "请在工作流编辑器中运行调试。",
                    )}
                    style={{ flex: 1 }}
                  />
                )
              }
            >
              <WorkflowConfigurePanel
                target={activeTarget()}
                doc={activeDoc()}
                parsed={props.detail?.parsed ?? null}
                diagnostics={props.detail?.diagnostics ?? []}
                hydrateVersion={hydrateVersion()}
                focusSeq={focusSeq()}
                inputRows={inputRows()}
                inputSchemaOpen={inputsOpen()}
                onToggleInputSchemaOpen={() => inputsOpen.update((v) => !v)}
                enumDrafts={enumDrafts()}
                onCommitInputRows={commitInputRows}
                onSetEnumDrafts={(next) => enumDrafts.set(next)}
                onUpdateEnumDraft={(idx, val) =>
                  enumDrafts.update((prev) => ({ ...prev, [idx]: val }))
                }
                onScanInputs={handleScanInputs}
                onAddInputRow={handleAddInputRow}
                modelOptions={modelOptions()}
                models={props.models}
                secrets={props.secrets}
                tools={props.tools}
                workflows={props.workflows}
                budgetStatus={props.budgetStatus}
                onRenameStep={handleRenameStep}
                onUpdateDoc={updateDoc}
                onUpdateStep={updateStepAt}
                onApplyQuickFix={handleApplyQuickFix}
              />
            </If>
          </View>
        </SplitPane>
      </SplitPaneGroup>
      )}
    </If>
  );
}
