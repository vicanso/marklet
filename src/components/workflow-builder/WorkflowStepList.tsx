import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { EditableWorkflowDoc, InputFieldSchemaRow } from "../../lib/workflowSerializer";
import type {
  ModelConfig,
  ParsedWorkflow,
  SecretInfo,
  StepDefinition,
  UnifiedToolInfo,
  WorkflowDiagnostic,
  WorkflowSummary,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  duration,
  fill,
  Icon,
  IconButton,
  mono,
  press,
  tints,
} from "../../ui";
import { buildStepSummary, resolveWorkflowDiagnostics } from "./helpers";
import { WorkflowStepInspector } from "./WorkflowStepInspector";

export type AddStepKind = "llm" | "tool" | "branch" | "workflow" | "input" | "end";

export interface WorkflowStepListProps {
  doc: EditableWorkflowDoc;
  selectedStepId: string | null;
  inspectorExpanded: boolean;
  hydrateVersion: number;
  inputRows: InputFieldSchemaRow[];
  models: ModelConfig[];
  secrets: SecretInfo[];
  tools: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  diagnostics?: WorkflowDiagnostic[];
  parsed?: ParsedWorkflow | null;
  onSelectStepToggle: (stepId: string) => void;
  onCollapseInspector: () => void;
  onAddStep: (kind: AddStepKind) => void;
  onMoveStep: (index: number, delta: -1 | 1) => void;
  onDuplicateStep: (index: number) => void;
  onDeleteStep: (index: number) => void;
  onRenameStep: (oldId: string, nextId: string) => void;
  onUpdateDoc: (updater: (prev: EditableWorkflowDoc) => EditableWorkflowDoc) => void;
  onUpdateSelectedStep: (updater: (step: StepDefinition) => StepDefinition) => void;
}

export function WorkflowStepList(props: WorkflowStepListProps) {
  const stepDiagsMap = () => {
    const map = new Map<string, WorkflowDiagnostic[]>();
    const resolved = resolveWorkflowDiagnostics(props.diagnostics ?? [], props.parsed);
    for (const item of resolved) {
      if (!item.stepId) continue;
      const list = map.get(item.stepId) ?? [];
      list.push(item.diag);
      map.set(item.stepId, list);
    }
    return map;
  };

  return (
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
          <Badge size="sm" variant="neutral" label={`${props.doc.steps.length}`} />
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            flexShrink: 0,
            flexWrap: "wrap",
          }}
        >
          <Button
            size="sm"
            variant="outline"
            icon="bot"
            label={L("+ LLM", "+ LLM")}
            testID="wf-add-step-llm"
            onPress={() => props.onAddStep("llm")}
          />
          <Button
            size="sm"
            variant="outline"
            icon="tools"
            label={L("+ Tool", "+ 工具")}
            testID="wf-add-step-tool"
            onPress={() => props.onAddStep("tool")}
          />
          <Button
            size="sm"
            variant="outline"
            icon="workflow"
            label={L("+ Subflow", "+ 子流")}
            testID="wf-add-step-workflow"
            onPress={() => props.onAddStep("workflow")}
          />
          <Button
            size="sm"
            variant="outline"
            icon="branch"
            label={L("+ Branch", "+ 分支")}
            testID="wf-add-step-branch"
            onPress={() => props.onAddStep("branch")}
          />
          <Button
            size="sm"
            variant="outline"
            icon="edit"
            label={L("+ Input", "+ 输入")}
            testID="wf-add-step-input"
            onPress={() => props.onAddStep("input")}
          />
          <Button
            size="sm"
            variant="outline"
            icon="stop-circle"
            label={L("+ End", "+ 静态结束")}
            testID="wf-add-step-end"
            onPress={() => props.onAddStep("end")}
          />
        </View>
      </View>

      <View style={{ padding: 10, gap: 4 }}>
        <Each of={props.doc.steps} key={(s) => s.id}>
          {(st, idx) => {
            const isSelected = () => props.selectedStepId === st().id;
            const isExpanded = () => isSelected() && props.inspectorExpanded;
            const stepSummary = () => buildStepSummary(st(), props.doc);
            const stepDiags = () => stepDiagsMap().get(st().id) ?? [];
            const errCount = () => stepDiags().filter((d) => d.severity === "error").length;
            const warnCount = () => stepDiags().filter((d) => d.severity === "warning").length;

            return (
              <View
                style={{
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: isSelected()
                    ? alpha(colors.info, 0.45)
                    : errCount() > 0
                      ? alpha(colors.danger, 0.45)
                      : warnCount() > 0
                        ? alpha(colors.warn, 0.4)
                        : "transparent",
                  backgroundColor: isExpanded()
                    ? colors.surface
                    : isSelected()
                      ? tints.info
                      : colors.inset,
                  overflow: "hidden",
                  transitionProperty: "background-color, border-color",
                  transitionDuration: duration.quick,
                }}
              >
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingHorizontal: 8,
                    paddingVertical: 6,
                    backgroundColor: isSelected() ? tints.info : "transparent",
                    borderBottomWidth: isExpanded() ? 1 : 0,
                    borderBottomColor: alpha(colors.info, 0.25),
                  }}
                >
                  {/* Selectable body — sibling to IconButtons (never nested!) */}
                  <View
                    role="button"
                    testID={`wf-step-node-${st().id}`}
                    accessibilityLabel={st().id}
                    accessibilityState={{ selected: isSelected(), expanded: isExpanded() }}
                    onPress={() => props.onSelectStepToggle(st().id)}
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
                    <Icon
                      name={isExpanded() ? "chevron-down" : "chevron"}
                      size={12}
                      tint={isSelected() ? colors.info : colors.faint}
                    />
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
                    <If when={errCount() > 0}>
                      <View testID={`wf-step-err-badge-${st().id}`}>
                        <Badge
                          size="sm"
                          variant="danger"
                          label={L(`${errCount()} error`, `${errCount()} 处错误`)}
                        />
                      </View>
                    </If>
                    <If when={errCount() === 0 && warnCount() > 0}>
                      <View testID={`wf-step-warn-badge-${st().id}`}>
                        <Badge
                          size="sm"
                          variant="warn"
                          label={L(`${warnCount()} warn`, `${warnCount()} 处警告`)}
                        />
                      </View>
                    </If>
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
                    <If
                      when={Boolean(
                        st().set_state && Object.keys(st().set_state!).length > 0,
                      )}
                    >
                      <Badge
                        size="sm"
                        variant="info"
                        label={`state×${Object.keys(st().set_state!).length}`}
                      />
                    </If>
                    <If when={typeof st().max_visits === "number" && st().max_visits! > 0}>
                      <Badge
                        size="sm"
                        variant="warn"
                        label={L(`≤${st().max_visits}×`, `≤${st().max_visits}轮`)}
                      />
                    </If>
                    <If when={Boolean(st().foreach && st().foreach!.trim())}>
                      <Badge size="sm" variant="neutral" label="foreach" />
                    </If>
                    <If when={Boolean(st().parallel && st().parallel!.trim())}>
                      <Badge size="sm" variant="info" label={`∥ ${st().parallel!.trim()}`} />
                    </If>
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
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 2,
                      flexShrink: 0,
                    }}
                  >
                    <IconButton
                      icon="arrow-up"
                      size="sm"
                      label={L("Move up", "上移")}
                      testID={`wf-step-up-${st().id}`}
                      disabled={idx() === 0}
                      onPress={() => props.onMoveStep(idx(), -1)}
                    />
                    <IconButton
                      icon="arrow-down"
                      size="sm"
                      label={L("Move down", "下移")}
                      testID={`wf-step-down-${st().id}`}
                      disabled={idx() >= props.doc.steps.length - 1}
                      onPress={() => props.onMoveStep(idx(), 1)}
                    />
                    <IconButton
                      icon="copy"
                      size="sm"
                      label={L("Duplicate step", "复制步骤")}
                      testID={`wf-step-dup-${st().id}`}
                      onPress={() => props.onDuplicateStep(idx())}
                    />
                    <IconButton
                      icon="trash"
                      size="sm"
                      label={L("Delete step", "删除步骤")}
                      testID={`wf-step-del-${st().id}`}
                      disabled={props.doc.steps.length <= 1}
                      onPress={() => props.onDeleteStep(idx())}
                    />
                  </View>
                </View>

                {/* Inline Step Inspector directly underneath the selected step */}
                <If when={isExpanded()}>
                  <>
                    <If when={stepDiags().length > 0}>
                      <View
                        testID={`wf-step-diag-strip-${st().id}`}
                        style={{
                          paddingHorizontal: 12,
                          paddingVertical: 8,
                          backgroundColor: errCount() > 0 ? tints.danger : tints.warn,
                          borderBottomWidth: 1,
                          borderBottomColor: cardEdge(),
                          gap: 3,
                        }}
                      >
                        <Each of={stepDiags()} key={(d, i) => `${d.line}:${d.code}:${i}`}>
                          {(diag) => (
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 12,
                                color: diag().severity === "error" ? colors.danger : colors.text,
                              }}
                            >
                              {`[${diag().code}] ${diag().message}`}
                            </Text>
                          )}
                        </Each>
                      </View>
                    </If>
                    <WorkflowStepInspector
                      doc={props.doc}
                      step={st()}
                      stepIndex={idx()}
                      hydrateVersion={props.hydrateVersion}
                      inputRows={props.inputRows}
                      models={props.models}
                      secrets={props.secrets}
                      tools={props.tools}
                      workflows={props.workflows}
                      onCollapse={() => props.onCollapseInspector()}
                      onRenameStep={(oldId, nextId) => props.onRenameStep(oldId, nextId)}
                      onUpdateDoc={(updater) => props.onUpdateDoc(updater)}
                      onUpdateStep={(updater) => props.onUpdateSelectedStep(updater)}
                    />
                  </>
                </If>
              </View>
            );
          }}
        </Each>
      </View>
    </View>
  );
}
