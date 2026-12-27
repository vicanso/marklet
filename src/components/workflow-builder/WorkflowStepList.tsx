import { computed, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { stepTypeLabel } from "../../lib/workflowI18n";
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
  ActionSurface,
  alpha,
  Badge,
  cardEdge,
  colors,
  corner,
  duration,
  fill,
  finish,
  focusRing,
  Icon,
  IconButton,
  mono,
  press,
  tints,
} from "../../ui";
import {
  computeFlowGeometry,
  isWorkflowStepDragPayload,
  LoopBudgetBanner,
  RailGapGutter,
  RailStepGutter,
  reorderStepFlat,
  stepDisplayLabel,
  type WorkflowStepDragPayload,
} from "../workflow-flow";
import { FlowInsertionSlot } from "../workflow-flow/StepInsertPicker";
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

/**
 * Legacy step list wrapper updated for Phase 10: removes the 6 header `+ <type>` buttons
 * in favor of unified per-slot `StepInsertPicker` triggers, flow rail tracks, and author-friendly badges.
 */
export function WorkflowStepList(props: WorkflowStepListProps) {
  const geometry = computed(() => computeFlowGeometry(props.doc.steps));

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

  const handleInsertAt = (
    insertIndex: number,
    created: { steps: StepDefinition[]; prompts: Record<string, string>; selectId: string },
  ) => {
    props.onUpdateDoc((prev) => {
      const nextSteps = [...prev.steps];
      nextSteps.splice(insertIndex, 0, ...created.steps);
      return {
        ...prev,
        is_single_prompt: false,
        steps: nextSteps,
        prompts: { ...prev.prompts, ...created.prompts },
      };
    });
    if (created.selectId !== props.selectedStepId) {
      props.onSelectStepToggle(created.selectId);
    }
  };

  const applyFlatReorderDrop = (draggedStepId: string, insertIndex: number) => {
    const nextSteps = reorderStepFlat(props.doc.steps, draggedStepId, insertIndex);
    if (!nextSteps) return;
    props.onUpdateDoc((prev) => ({ ...prev, steps: nextSteps }));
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
      </View>

      <View style={{ padding: 10, gap: 0 }}>
        <If
          when={props.doc.steps.length > 0}
          else={
            <FlowInsertionSlot
              slotTestID="wf-list-drop-slot-0"
              insertIndex={0}
              variant="empty"
              doc={props.doc}
              tools={props.tools}
              workflows={props.workflows}
              onInsert={handleInsertAt}
            />
          }
        >
          <>
            <FlowInsertionSlot
              slotTestID="wf-list-drop-slot-0"
              insertIndex={0}
              variant="between"
              doc={props.doc}
              tools={props.tools}
              workflows={props.workflows}
              onInsert={handleInsertAt}
              canDropStep={(p) => Boolean(reorderStepFlat(props.doc.steps, p.stepId, 0))}
              onDropStep={(p) => applyFlatReorderDrop(p.stepId, 0)}
            />
            <Each of={geometry().nodes} key={(n) => n.step.id}>
              {(nodeAccessor, idx) => {
                const dropEdge = signal<"before" | "after" | null>(null);
                const st = () => nodeAccessor().step;
                const node = () => nodeAccessor();
                const isSelected = () => props.selectedStepId === st().id;
                const isExpanded = () => isSelected() && props.inspectorExpanded;
                const stepSummary = () => buildStepSummary(st(), props.doc);
                const stepDiags = () => stepDiagsMap().get(st().id) ?? [];
                const errCount = () => stepDiags().filter((d) => d.severity === "error").length;
                const warnCount = () => stepDiags().filter((d) => d.severity === "warning").length;
                const setStateCount = () =>
                  st().set_state ? Object.keys(st().set_state!).length : 0;

                const canAcceptCardDrop = (v: unknown, edge?: "before" | "after"): boolean => {
                  if (!isWorkflowStepDragPayload(v) || v.stepId === st().id) return false;
                  if (edge) {
                    const insertAt = edge === "before" ? idx() : idx() + 1;
                    return Boolean(reorderStepFlat(props.doc.steps, v.stepId, insertAt));
                  }
                  return (
                    Boolean(reorderStepFlat(props.doc.steps, v.stepId, idx())) ||
                    Boolean(reorderStepFlat(props.doc.steps, v.stepId, idx() + 1))
                  );
                };

                return (
                  <>
                    <View style={{ flexDirection: "row", alignItems: "stretch" }}>
                      <RailStepGutter
                        geometry={geometry()}
                        stepIndex={idx()}
                        selected={isSelected()}
                        hasError={errCount() > 0}
                        overlay={null}
                      />

                      <View
                        canDrop={(v) => canAcceptCardDrop(v)}
                        onDragOver={(e) => {
                          const edge: "before" | "after" = e.y < e.height / 2 ? "before" : "after";
                          if (canAcceptCardDrop(e.value, edge)) {
                            dropEdge.set(edge);
                          } else {
                            const alt: "before" | "after" = edge === "before" ? "after" : "before";
                            dropEdge.set(canAcceptCardDrop(e.value, alt) ? alt : null);
                          }
                        }}
                        onDragLeave={() => dropEdge.set(null)}
                        onDrop={(e) => {
                          const edge: "before" | "after" = e.y < e.height / 2 ? "before" : "after";
                          dropEdge.set(null);
                          if (!isWorkflowStepDragPayload(e.value)) return;
                          if (canAcceptCardDrop(e.value, edge)) {
                            applyFlatReorderDrop(e.value.stepId, edge === "before" ? idx() : idx() + 1);
                          } else {
                            const alt: "before" | "after" = edge === "before" ? "after" : "before";
                            if (canAcceptCardDrop(e.value, alt)) {
                              applyFlatReorderDrop(e.value.stepId, alt === "before" ? idx() : idx() + 1);
                            }
                          }
                        }}
                        style={{
                          position: "relative",
                          flex: 1,
                          minWidth: 0,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: dropEdge()
                            ? alpha(colors.info, 0.55)
                            : isSelected()
                              ? alpha(colors.info, 0.45)
                              : errCount() > 0
                                ? alpha(colors.danger, 0.45)
                                : warnCount() > 0
                                  ? alpha(colors.warn, 0.4)
                                  : cardEdge(),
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
                        <If when={dropEdge() === "before"}>
                          <View
                            style={{
                              position: "absolute",
                              left: 0,
                              right: 0,
                              top: 0,
                              height: 2.5,
                              backgroundColor: colors.info,
                            }}
                          />
                        </If>
                        <If when={dropEdge() === "after"}>
                          <View
                            style={{
                              position: "absolute",
                              left: 0,
                              right: 0,
                              bottom: 0,
                              height: 2.5,
                              backgroundColor: colors.info,
                            }}
                          />
                        </If>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 4,
                            paddingHorizontal: 8,
                            paddingVertical: 6,
                            backgroundColor: isSelected() ? tints.info : "transparent",
                            borderBottomWidth: isExpanded() ? 1 : 0,
                            borderBottomColor: alpha(colors.info, 0.25),
                          }}
                        >
                          <View
                            testID={`wf-step-drag-${st().id}`}
                            accessibilityLabel={L("Drag to reorder step", "拖动调整步骤顺序")}
                            dragValue={{
                              kind: "marklet-workflow-step",
                              stepId: st().id,
                              stepType: st().type,
                              sourceIndex: idx(),
                            } satisfies WorkflowStepDragPayload}
                            dragPreview={
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  gap: 8,
                                  paddingHorizontal: 12,
                                  paddingVertical: 8,
                                  borderRadius: corner.control,
                                  borderCurve: "continuous",
                                  borderWidth: 1,
                                  borderColor: alpha(colors.info, 0.45),
                                  backgroundColor: colors.popover,
                                  boxShadow: finish.menu.boxShadow,
                                }}
                              >
                                <Icon name="grip" size={13} tint={colors.info} />
                                <Badge size="sm" label={stepTypeLabel(st().type)} variant="info" />
                                <Text style={{ fontFamily: mono, fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                                  {st().id}
                                </Text>
                              </View>
                            }
                            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                            style={{
                              width: 18,
                              height: 24,
                              alignItems: "center",
                              justifyContent: "center",
                              borderRadius: corner.icon,
                              cursor: "grab",
                              flexShrink: 0,
                            }}
                          >
                            <Icon name="grip" size={13} tint={colors.faint} />
                          </View>

                          {/* Selectable body — sibling to IconButtons (never nested!) */}
                          <ActionSurface
                            testID={`wf-step-node-${st().id}`}
                            accessibilityLabel={stepDisplayLabel(st())}
                            selected={isSelected()}
                            expanded={isExpanded()}
                            onPress={() => props.onSelectStepToggle(st().id)}
                            hoverStyle={
                              isSelected()
                                ? undefined
                                : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                            }
                            activeStyle={{ transform: [{ scale: press.row }] }}
                            focusStyle={focusRing()}
                            style={{
                              flex: 1,
                              minWidth: 0,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 7,
                              paddingVertical: 2,
                              paddingHorizontal: 4,
                              borderRadius: corner.icon,
                            }}
                          >
                            <>
                              <Icon
                                name={isExpanded() ? "chevron-down" : "chevron"}
                                size={12}
                                tint={isSelected() ? colors.info : colors.faint}
                              />
                              <Badge
                                size="sm"
                                label={stepTypeLabel(st().type)}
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
                                  fontSize: 13.5,
                                  fontWeight: isSelected() ? "600" : "500",
                                  color: colors.text,
                                  numberOfLines: 1,
                                }}
                              >
                                {stepDisplayLabel(st())}
                              </Text>
                              <If when={Boolean(st().title?.trim())}>
                                <Text
                                  style={{
                                    fontFamily: mono,
                                    fontSize: 11.5,
                                    color: colors.faint,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {st().id}
                                </Text>
                              </If>
                              <If when={errCount() > 0}>
                                <View
                                  testID={`wf-step-err-badge-${st().id}`}
                                  style={{ flexDirection: "row", alignItems: "center", gap: 4 }}
                                >
                                  <View
                                    style={{
                                      width: 7,
                                      height: 7,
                                      borderRadius: 3.5,
                                      backgroundColor: colors.danger,
                                    }}
                                  />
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
                              <If when={setStateCount() > 0}>
                                <Badge
                                  size="sm"
                                  variant="info"
                                  label={L("Sets state", "写入状态")}
                                />
                              </If>
                              <If when={Boolean(node().loopBudget)}>
                                <LoopBudgetBanner
                                  labelEn={node().loopBudget!.labelEn}
                                  labelZh={node().loopBudget!.labelZh}
                                />
                              </If>
                              <If when={node().isFanOut}>
                                <Badge
                                  size="sm"
                                  variant="info"
                                  label={L("Run per item", "对每一项执行")}
                                />
                              </If>
                              <If when={Boolean(st().parallel && st().parallel!.trim())}>
                                <Badge
                                  size="sm"
                                  variant="info"
                                  label={L(
                                    `Parallel · ${st().parallel!.trim()}`,
                                    `并行 · ${st().parallel!.trim()}`,
                                  )}
                                />
                              </If>
                              <If when={Boolean(st().append_context)}>
                                <Badge
                                  size="sm"
                                  variant="neutral"
                                  label={L("Saves context", "记录上下文")}
                                />
                              </If>
                              <If when={node().isTerminal}>
                                <Badge
                                  size="sm"
                                  variant="accent"
                                  label={L("Ends run", "运行终点")}
                                />
                              </If>
                            </>
                          </ActionSurface>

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
                    </View>
                    <FlowInsertionSlot
                      slotTestID={`wf-list-drop-slot-${idx() + 1}`}
                      insertIndex={idx() + 1}
                      variant={idx() === props.doc.steps.length - 1 ? "end" : "between"}
                      doc={props.doc}
                      tools={props.tools}
                      workflows={props.workflows}
                      onInsert={handleInsertAt}
                      canDropStep={(p) =>
                        Boolean(reorderStepFlat(props.doc.steps, p.stepId, idx() + 1))
                      }
                      onDropStep={(p) => applyFlatReorderDrop(p.stepId, idx() + 1)}
                    />
                  </>
                );
              }}
            </Each>
          </>
        </If>
      </View>
    </View>
  );
}
