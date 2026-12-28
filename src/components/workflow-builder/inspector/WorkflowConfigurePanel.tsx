import { Scroll, Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import {
  type DiagnosticQuickFix,
  type EditableWorkflowDoc,
  indexWorkflowDiagnostics,
  type InputFieldSchemaRow,
  type WorkflowDiagnosticIndex,
} from "../../../lib/workflowDocument";
import { stepTypeLabel } from "../../../lib/workflowI18n";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  TokenBudgetStatus,
  UnifiedToolInfo,
  WorkflowDiagnostic,
  WorkflowSummary,
} from "../../../store/types";
import { Badge, colors, Icon, mono, Separator } from "../../../ui";
import type { SelectOption } from "../helpers";
import { WorkflowAllowedActorsField } from "../WorkflowAllowedActorsField";
import { WorkflowOutputSchemaSection } from "../WorkflowBudgetAndContractSection";
import { WorkflowInputSchemaCard } from "../WorkflowInputSchemaCard";
import { WorkflowSettingsCard } from "../WorkflowSettingsCard";
import { WorkflowStepInspector } from "../WorkflowStepInspector";
import { WorkflowTriggersSection } from "../WorkflowTriggersSection";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export type ConfigureTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; stepId: string };

export interface WorkflowConfigurePanelProps {
  target: ConfigureTarget;
  doc: EditableWorkflowDoc;
  diagIndex?: WorkflowDiagnosticIndex | null;
  diagnostics?: WorkflowDiagnostic[];
  hydrateVersion: number;
  focusSeq?: number;
  inputRows: InputFieldSchemaRow[];
  inputSchemaOpen: boolean;
  onToggleInputSchemaOpen: () => void;
  enumDrafts: Record<number, string>;
  onCommitInputRows: (nextRows: InputFieldSchemaRow[]) => void;
  onSetEnumDrafts: (next: Record<number, string>) => void;
  onUpdateEnumDraft: (idx: number, val: string) => void;
  onScanInputs: () => void;
  onAddInputRow: () => void;
  modelOptions: SelectOption[];
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  budgetStatus?: TokenBudgetStatus | null;
  onRenameStep: (oldId: string, nextId: string) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateStep: (stepIndex: number, updater: (step: StepDefinition) => StepDefinition) => void;
  onApplyQuickFix: (fix: DiagnosticQuickFix) => void;
}

export function WorkflowConfigurePanel(props: WorkflowConfigurePanelProps) {
  const matchedStepIndex = (): number => {
    const t = props.target;
    if (t.kind !== "step") return -1;
    return props.doc.steps.findIndex((s) => s.id === t.stepId);
  };

  const matchedStep = (): StepDefinition | null => {
    const idx = matchedStepIndex();
    return idx >= 0 ? props.doc.steps[idx] : null;
  };

  const effectiveKind = (): "workflow" | "start" | "output" | "step" => {
    if (props.target.kind === "step") {
      return matchedStep() ? "step" : "workflow";
    }
    return props.target.kind;
  };

  const resolvedDiagIndex = () =>
    props.diagIndex ?? indexWorkflowDiagnostics(props.diagnostics, props.doc);
  const startDiags = () => resolvedDiagIndex().fieldsFor({ kind: "start" });
  const outputDiags = () => resolvedDiagIndex().fieldsFor({ kind: "output" });
  const workflowDiags = () => resolvedDiagIndex().fieldsFor({ kind: "workflow" });
  const stepDiags = () => {
    const st = matchedStep();
    return st ? resolvedDiagIndex().fieldsFor({ kind: "step", stepId: st.id }) : {};
  };

  return (
    <View testID="wf-configure-panel" style={{ flex: 1 }}>
      {/* Context header showing currently inspected node */}
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 14,
          paddingVertical: 10,
          borderBottomWidth: 1,
          borderBottomColor: colors.line,
          backgroundColor: colors.surface,
        }}
      >
        <If when={effectiveKind() === "workflow"}>
          <>
            <Icon name="sliders" size={14} tint={colors.muted} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
              {L("Workflow Settings", "工作流设置")}
            </Text>
          </>
        </If>
        <If when={effectiveKind() === "start"}>
          <>
            <Icon name="play" size={14} tint={colors.accent} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
              {L("Start · Inputs & Auto-run", "开始节点 · 入参与自动触发")}
            </Text>
          </>
        </If>
        <If when={effectiveKind() === "output"}>
          <>
            <Icon name="braces" size={14} tint={colors.info} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
              {L("Output · Contract", "输出节点 · 输出契约")}
            </Text>
          </>
        </If>
        <If when={effectiveKind() === "step" ? matchedStep() : null}>
          {(st) => (
            <>
              <Text style={{ fontSize: 12, fontFamily: mono, color: colors.muted }}>
                {`#${matchedStepIndex() + 1}`}
              </Text>
              <Text
                style={{
                  fontSize: 13.5,
                  fontWeight: "600",
                  color: colors.text,
                  flex: 1,
                  minWidth: 0,
                  numberOfLines: 1,
                }}
              >
                {st().title?.trim() || st().id}
              </Text>
              <Badge
                size="sm"
                variant={st().type === "branch" ? "info" : "neutral"}
                label={stepTypeLabel(st().type)}
              />
            </>
          )}
        </If>
      </View>

      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 14, gap: 14 }}>
          <If when={effectiveKind() === "workflow"}>
            <WorkflowSettingsCard
              embedded
              scope="workflow"
              doc={props.doc}
              focusSeq={props.focusSeq}
              modelOptions={props.modelOptions}
              budgetStatus={props.budgetStatus}
              fieldDiagnostics={workflowDiags()}
              onApplyQuickFix={props.onApplyQuickFix}
              onUpdateDoc={props.onUpdateDoc}
            />
          </If>

          <If when={effectiveKind() === "start"}>
            <View testID="wf-start-inspector" style={{ gap: 14 }}>
              <WorkflowInputSchemaCard
                open={props.inputSchemaOpen}
                onToggleOpen={props.onToggleInputSchemaOpen}
                inputRows={props.inputRows}
                enumDrafts={props.enumDrafts}
                onCommitInputRows={props.onCommitInputRows}
                onSetEnumDrafts={props.onSetEnumDrafts}
                onUpdateEnumDraft={props.onUpdateEnumDraft}
                onScanInputs={props.onScanInputs}
                onAddInputRow={props.onAddInputRow}
                fieldDiagnostic={startDiags().input_schema}
                onApplyQuickFix={props.onApplyQuickFix}
              />

              <View style={{ gap: 6 }}>
                <WorkflowAllowedActorsField doc={props.doc} onUpdateDoc={props.onUpdateDoc} />
                <InlineFieldDiagnosticCallout
                  summary={startDiags().allowed_actors}
                  onApplyQuickFix={props.onApplyQuickFix}
                  testIDPrefix="wf-diag-start-allowed-actors"
                />
              </View>

              <Separator />

              <View style={{ gap: 10 }}>
                <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                  {L("Auto-run & Triggers", "自动触发配置")}
                </Text>
                <WorkflowTriggersSection
                  doc={props.doc}
                  scheduleDiagnostic={startDiags().schedule}
                  triggersDiagnostic={startDiags().triggers}
                  onApplyQuickFix={props.onApplyQuickFix}
                  onUpdateDoc={props.onUpdateDoc}
                />
              </View>
            </View>
          </If>

          <If when={effectiveKind() === "output"}>
            <View testID="wf-output-inspector" style={{ gap: 12 }}>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L(
                  "Declare the expected output JSON Schema for workflow runs, sub-workflow calls, and eval validation.",
                  "定义工作流的期望输出结构，用于输出校验、子工作流复用及评测契约。",
                )}
              </Text>
              <WorkflowOutputSchemaSection
                defaultOpen
                doc={props.doc}
                fieldDiagnostic={outputDiags().output_schema}
                onApplyQuickFix={props.onApplyQuickFix}
                onUpdateDoc={props.onUpdateDoc}
              />
            </View>
          </If>

          <If when={effectiveKind() === "step" ? matchedStep() : null}>
            {(step) => (
              <WorkflowStepInspector
                embedded
                doc={props.doc}
                step={step()}
                stepIndex={matchedStepIndex()}
                hydrateVersion={props.hydrateVersion}
                focusSeq={props.focusSeq}
                inputRows={props.inputRows}
                models={props.models}
                secrets={props.secrets}
                tools={props.tools}
                workflows={props.workflows}
                fieldDiagnostics={stepDiags()}
                onApplyQuickFix={props.onApplyQuickFix}
                onRenameStep={props.onRenameStep}
                onUpdateDoc={props.onUpdateDoc}
                onUpdateStep={(updater) => props.onUpdateStep(matchedStepIndex(), updater)}
              />
            )}
          </If>
        </View>
      </Scroll>
    </View>
  );
}
