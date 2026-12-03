import { effect, signal, Text, untracked, View } from "nsh";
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
  Badge,
  Button,
  colors,
  Field,
  Input,
  mono,
  Separator,
} from "../../ui";
import { countStepAdvancedConfig } from "./helpers";
import { ControlStepsSection } from "./inspector/ControlStepsSection";
import { LlmAdvancedSection, LlmBasicSection } from "./inspector/LlmStepSection";
import { StepModifiersSection } from "./inspector/StepModifiersSection";
import {
  CaseMapDispatchSection,
  SubworkflowActorSection,
  SubworkflowConversationSection,
  SubworkflowBasicSection,
  ToolBasicSection,
} from "./inspector/ToolAndSubworkflowSection";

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

  let lastSyncedStepId: string | null = null;
  let lastSyncedVersion = -1;

  effect(() => {
    const sid = props.step.id;
    const ver = props.hydrateVersion;
    if (sid === lastSyncedStepId && ver === lastSyncedVersion) return;
    lastSyncedStepId = sid;
    lastSyncedVersion = ver;
    untracked(() => {
      stepIdDraft.set(props.step.id);
      stepIdError.set(null);
    });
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

      <If when={props.step.type === "llm"}>
        <LlmBasicSection
          doc={props.doc}
          step={props.step}
          stepIndex={props.stepIndex}
          hydrateVersion={props.hydrateVersion}
          inputRows={props.inputRows}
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
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      <If when={props.step.type === "workflow"}>
        <SubworkflowBasicSection
          doc={props.doc}
          step={props.step}
          hydrateVersion={props.hydrateVersion}
          workflows={props.workflows}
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
          onUpdateDoc={props.onUpdateDoc}
          onUpdateStep={props.onUpdateStep}
        />
      </If>

      {/* Action Steps Advanced Tier */}
      <If when={props.step.type !== "branch" && props.step.type !== "end"}>
        <AdvancedSection
          testID="wf-step-advanced"
          configuredCount={countStepAdvancedConfig(props.step)}
          resetKey={`${props.doc.name}:${props.step.id}`}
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
                  onUpdateStep={props.onUpdateStep}
                />
              </View>
            </If>

            <StepModifiersSection
              doc={props.doc}
              step={props.step}
              hydrateVersion={props.hydrateVersion}
              onUpdateStep={props.onUpdateStep}
            />
          </View>
        </AdvancedSection>
      </If>
    </View>
  );
}
