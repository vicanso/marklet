import { computed, linkedSignal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { stepTypeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../lib/workflowDocument";
import type {
  ModelConfig,
  SecretInfo,
  StepDefinition,
  UnifiedToolInfo,
  WorkflowSummary,
} from "../../store/types";
import {
  AdvancedSection,
  Badge,
  Button,
  colors,
  Field,
  Input,
  mono,
  Separator,
} from "../../ui";
import { countStepAdvancedConfig, validateStepId } from "./helpers";
import { ControlStepsSection } from "./inspector/ControlStepsSection";
import {
  type DiagnosticQuickFix,
  type FieldDiagnosticSummary,
  hasFieldErrors,
  mergeAllFieldDiagnostics,
} from "../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./inspector/InlineFieldDiagnosticCallout";
import { LlmAdvancedSection, LlmBasicSection } from "./inspector/LlmStepSection";
import { StepModifiersSection } from "./inspector/StepModifiersSection";
import {
  CaseMapDispatchSection,
  SubworkflowActorSection,
  SubworkflowBasicSection,
  SubworkflowConversationSection,
  ToolBasicSection,
} from "./inspector/ToolAndSubworkflowSection";

export interface WorkflowStepInspectorProps {
  doc: EditableWorkflowDoc;
  step: StepDefinition;
  stepIndex: number;
  hydrateVersion: number;
  focusSeq?: number;
  inputRows: InputFieldSchemaRow[];
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  embedded?: boolean;
  fieldDiagnostics?: Record<string, FieldDiagnosticSummary>;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onCollapse?: () => void;
  onRenameStep: (oldId: string, nextId: string) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

const STEP_ADVANCED_DIAG_KEYS = [
  "model",
  "tools",
  "workflows",
  "next",
  "terminal",
  "on_error",
  "max_visits",
  "on_limit",
  "retry",
  "timeout",
  "foreach",
  "concurrency",
  "parallel",
] as const;

export function WorkflowStepInspector(props: WorkflowStepInspectorProps) {
  const stepIdKey = computed(() => props.step.id);
  const stepIdDraft = linkedSignal(() => stepIdKey());
  const stepIdError = linkedSignal<string | null>(() => {
    void stepIdKey();
    return null;
  });

  const handleRenameStep = () => {
    const curStep = props.step;
    const nextId = stepIdDraft().trim();
    const validationErr = validateStepId(
      nextId,
      props.doc.steps.map((s) => s.id),
      curStep.id,
    );
    if (validationErr) {
      stepIdError.set(validationErr);
      return;
    }
    stepIdError.set(null);
    if (nextId === curStep.id) return;
    props.onRenameStep(curStep.id, nextId);
  };

  const diags = () => props.fieldDiagnostics ?? {};
  const stepSummaryDiag = () => mergeAllFieldDiagnostics(diags());
  const hasAdvancedDiag = () => {
    const map = diags();
    if (hasFieldErrors(map, STEP_ADVANCED_DIAG_KEYS)) return true;
    if (props.step.type === "tool" || props.step.type === "workflow") {
      const isDynamic =
        Boolean(props.step.on) || Object.keys(props.step.cases ?? {}).length > 0;
      return hasFieldErrors(
        map,
        isDynamic ? ["on", "cases", "tool", "workflow"] : ["on", "cases"],
      );
    }
    return false;
  };

  return (
    <View
      testID="wf-step-inspector"
      style={{
        padding: props.embedded ? 0 : 14,
        gap: 14,
        backgroundColor: props.embedded ? "transparent" : colors.surface,
      }}
    >
      <If when={!props.embedded}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Badge
            variant={props.step.type === "branch" ? "info" : "neutral"}
            label={stepTypeLabel(props.step.type)}
          />
          <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "600", color: colors.text }}>
            {props.step.title?.trim() || props.step.id}
          </Text>
          <View style={{ flex: 1 }} />
          <Text style={{ fontSize: 12, color: colors.faint }}>
            {L("Step inspector", "步骤配置")}
          </Text>
          <If when={Boolean(props.onCollapse)}>
            <Button
              size="sm"
              variant="ghost"
              icon="chevron-up"
              label={L("Collapse", "收起")}
              testID="wf-inspector-collapse-btn"
              onPress={() => props.onCollapse?.()}
            />
          </If>
        </View>
      </If>

      <InlineFieldDiagnosticCallout
        summary={stepSummaryDiag()}
        onApplyQuickFix={props.onApplyQuickFix}
        testIDPrefix="wf-diag-step-general"
      />

      {/* Shared Basic Tier: Optional Title + Stable Step ID */}
      <View style={{ gap: 10 }}>
        <Field label={L("Title (optional)", "步骤名称（可选）")}>
          <Input
            testID="wf-step-title-input"
            value={props.step.title ?? ""}
            placeholder={props.step.id}
            onChange={(val) =>
              props.onUpdateStep((s) => ({
                ...s,
                title: val ? val : undefined,
              }))
            }
          />
        </Field>

        <Field
          label={L("Step ID", "步骤标识 (id)")}
          description={
            stepIdDraft().trim() !== props.step.id
              ? L(
                  "Press Enter or click Rename to update step ID and all references.",
                  "按回车或点击「重命名」，将同步更新所有下游引用。",
                )
              : undefined
          }
          error={stepIdError() ?? undefined}
        >
          <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Input
                testID="wf-step-id-input"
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
        <InlineFieldDiagnosticCallout
          summary={diags().id}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-id"
        />
      </View>

      <Separator />

      <If when={props.step.type === "llm"}>
        <LlmBasicSection
          doc={props.doc}
          step={props.step}
          stepIndex={props.stepIndex}
          hydrateVersion={props.hydrateVersion}
          inputRows={props.inputRows}
          fieldDiagnostics={diags()}
          onApplyQuickFix={props.onApplyQuickFix}
          onUpdateDoc={props.onUpdateDoc}
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      <If when={props.step.type === "tool"}>
        <ToolBasicSection
          doc={props.doc}
          step={props.step}
          stepIndex={props.stepIndex}
          hydrateVersion={props.hydrateVersion}
          tools={props.tools}
          fieldDiagnostics={diags()}
          onApplyQuickFix={props.onApplyQuickFix}
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      <If when={props.step.type === "workflow"}>
        <SubworkflowBasicSection
          doc={props.doc}
          step={props.step}
          hydrateVersion={props.hydrateVersion}
          workflows={props.workflows}
          fieldDiagnostics={diags()}
          onApplyQuickFix={props.onApplyQuickFix}
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      <If
        when={
          props.step.type === "input" ||
          props.step.type === "end" ||
          props.step.type === "branch"
        }
      >
        <ControlStepsSection
          doc={props.doc}
          step={props.step}
          stepIndex={props.stepIndex}
          hydrateVersion={props.hydrateVersion}
          inputRows={props.inputRows}
          fieldDiagnostics={diags()}
          onApplyQuickFix={props.onApplyQuickFix}
          onUpdateDoc={props.onUpdateDoc}
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      {/* Action Steps Advanced Tier */}
      <If when={props.step.type !== "branch" && props.step.type !== "end"}>
        <AdvancedSection
          testID="wf-step-advanced"
          configuredCount={countStepAdvancedConfig(props.step)}
          defaultExpanded={hasAdvancedDiag() ? true : undefined}
          resetKey={`${props.doc.name}:${props.step.id}:${hasAdvancedDiag() ? `diag-${props.focusSeq ?? 0}` : 0}`}
        >
          <View style={{ gap: 14 }}>
            <If when={props.step.type === "llm"}>
              <LlmAdvancedSection
                doc={props.doc}
                step={props.step}
                models={props.models}
                secrets={props.secrets}
                tools={props.tools}
                workflows={props.workflows}
                fieldDiagnostics={diags()}
                onApplyQuickFix={props.onApplyQuickFix}
                onUpdateStep={props.onUpdateStep}
              />
            </If>

            <If when={props.step.type === "tool"}>
              <CaseMapDispatchSection
                mode="tool"
                doc={props.doc}
                step={props.step}
                hydrateVersion={props.hydrateVersion}
                tools={props.tools}
                workflows={props.workflows}
                fieldDiagnostics={diags()}
                onApplyQuickFix={props.onApplyQuickFix}
                onUpdateStep={props.onUpdateStep}
              />
            </If>

            <If when={props.step.type === "workflow"}>
              <View style={{ gap: 14 }}>
                <SubworkflowActorSection
                  step={props.step}
                  onUpdateStep={props.onUpdateStep}
                />
                <SubworkflowConversationSection
                  step={props.step}
                  onUpdateStep={props.onUpdateStep}
                />
                <CaseMapDispatchSection
                  mode="workflow"
                  doc={props.doc}
                  step={props.step}
                  hydrateVersion={props.hydrateVersion}
                  tools={props.tools}
                  workflows={props.workflows}
                  fieldDiagnostics={diags()}
                  onApplyQuickFix={props.onApplyQuickFix}
                  onUpdateStep={props.onUpdateStep}
                />
              </View>
            </If>

            <StepModifiersSection
              doc={props.doc}
              step={props.step}
              hydrateVersion={props.hydrateVersion}
              fieldDiagnostics={diags()}
              onApplyQuickFix={props.onApplyQuickFix}
              onUpdateStep={props.onUpdateStep}
            />
          </View>
        </AdvancedSection>
      </If>
    </View>
  );
}
