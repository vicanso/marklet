import {
  computed,
  effect,
  reduceMotion,
  Scroll,
  signal,
  Text,
  View,
  type ViewRef,
} from "nsh";
import { L } from "../../lib/i18n";
import {
  formatIntComma,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../../lib/statusFormat";
import { formatDuration, formatLocalClock } from "../../lib/time";
import { stepTypeLabel } from "../../lib/workflowI18n";
import type {
  ParsedWorkflow,
  RunRecord,
  RunRecoveryEvent,
  StepDefinition,
  StepExecutionRecord,
  WorkflowDiagnostic,
} from "../../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  duration,
  fill,
  focusRing,
  Icon,
  IconButton,
  type IconName,
  Indicator,
  type IndicatorStatus,
  menuGlass,
  mono,
  press,
  spring,
  springTiming,
  tints,
} from "../../ui";
import { buildStepSummary, resolveWorkflowDiagnostics } from "../workflow-builder/helpers";
import {
  computeFlowGeometry,
  computeLiveFlowOverlay,
  stepDisplayLabel,
} from "./flowGeometry";
import { LoopBudgetBanner } from "./FlowRail";
import {
  buildStructuredFlowTree,
  canDropStepIntoContext,
  canMoveStepInContext,
  collectSubtreeStepIds,
  deleteStepInContext,
  type FlowBranchArmOutcome,
  type FlowInsertContext,
  type FlowTreeBranchArm,
  type FlowTreeErrorArm,
  type FlowTreeItem,
  type FlowTreeLoopNode,
  type FlowTreeParallelNode,
  type FlowTreeStepNode,
  insertStepsInContext,
  moveStepInContext,
  moveStepToContext,
  reorderStepFlat,
  resolveStepDisplayLabelById,
  type StructuredFlowTree,
} from "./flowTree";
import { OutputNode, SinglePromptCard, StartNode } from "./StartEndNodes";
import { FlowInsertionSlot, StepInsertPicker } from "./StepInsertPicker";
import {
  type CreatedStepsPayload,
  isWorkflowStepDragPayload,
  type LiveFlowOverlay,
  type WorkflowFlowCanvasProps,
  type WorkflowStepDragPayload,
} from "./types";

function orderUniqueStepDiagnostics(
  diags: readonly WorkflowDiagnostic[],
): WorkflowDiagnostic[] {
  if (diags.length === 0) return [];
  const sorted = [
    ...diags.filter((d) => d.severity === "error"),
    ...diags.filter((d) => d.severity !== "error"),
  ];
  const seen = new Set<string>();
  const unique: WorkflowDiagnostic[] = [];
  for (const d of sorted) {
    const key = `${d.severity}:${d.message}`;
    if (!seen.has(key)) {
      seen.add(key);
      unique.push(d);
    }
  }
  return unique;
}

function stepTypeIcon(type: StepDefinition["type"]): IconName {
  switch (type) {
    case "llm":
      return "bot";
    case "tool":
      return "tools";
    case "workflow":
      return "workflow";
    case "input":
      return "edit";
    case "branch":
      return "branch";
    case "end":
      return "stop-circle";
  }
}

function stepIndicatorStatus(status: string): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "waiting_approval":
    case "waiting_input":
      return "waiting";
    case "completed":
      return "done";
    case "failed":
    case "rejected":
      return "error";
    default:
      return "idle";
  }
}

function safeTestSegment(raw: string): string {
  const cleaned = raw.replace(/[^A-Za-z0-9_-]+/g, "_").replace(/^_+|_+$/g, "");
  return cleaned || "empty";
}

function formatCaseKeyLabel(rawKey: string): string {
  if (rawKey === "__empty__") return L("empty (__empty__)", "为空 (__empty__)");
  if (rawKey === "__non_empty__") return L("non-empty (__non_empty__)", "非空 (__non_empty__)");
  return rawKey || "default";
}

function formatCaseKeysJoined(keys: readonly string[]): string {
  return keys.map(formatCaseKeyLabel).join(" / ");
}

/** Fallback diagnostic resolution when `parsed` is omitted or momentarily behind `doc`. */
function collectStepDiagnosticsMap(
  diagnostics: WorkflowDiagnostic[],
  parsed: ParsedWorkflow | null | undefined,
  steps: readonly StepDefinition[],
): Map<string, WorkflowDiagnostic[]> {
  const map = new Map<string, WorkflowDiagnostic[]>();
  const resolved = resolveWorkflowDiagnostics(diagnostics, parsed);
  const stepIdSet = new Set(steps.map((s) => s.id));
  const msgStepRe = /\b[Ss]tep\s+`([^`]+)`/;

  for (const item of resolved) {
    let targetId = item.stepId;
    if (!targetId) {
      const m = msgStepRe.exec(item.diag.message);
      if (m?.[1] && stepIdSet.has(m[1])) {
        targetId = m[1];
      }
    }
    if (!targetId) continue;
    const list = map.get(targetId) ?? [];
    list.push(item.diag);
    map.set(targetId, list);
  }
  return map;
}

/** Built-in fallback detail view when a read-only step is expanded without `renderExpandedStepDetail`. */
function DefaultExpandedStepDetail(props: {
  execRecord?: StepExecutionRecord | null;
  childRuns?: RunRecord[];
}) {
  const rec = () => props.execRecord ?? null;
  const children = () => props.childRuns ?? [];

  return (
    <View
      style={{
        paddingHorizontal: 12,
        paddingVertical: 10,
        borderTopWidth: 1,
        borderTopColor: cardEdge(),
        backgroundColor: colors.inset,
        gap: 8,
      }}
    >
      <If
        when={Boolean(rec()) || children().length > 0}
        else={
          <Text style={{ fontSize: 12, color: colors.faint }}>
            {L("No execution trace recorded for this step.", "该步骤尚无执行记录。")}
          </Text>
        }
      >
        <If when={Boolean(rec()?.input_summary)}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
              {L("Input", "输入")}
            </Text>
            <CodeBlock text={rec()!.input_summary} />
          </View>
        </If>
        <If when={Boolean(rec()?.output_text)}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
              {L("Output", "输出")}
            </Text>
            <CodeBlock text={rec()!.output_text} />
          </View>
        </If>
        <If when={Boolean(rec()?.error)}>
          <Text style={{ fontSize: 12.5, color: colors.danger }}>{rec()!.error!}</Text>
        </If>
        <If when={children().length > 0}>
          <View style={{ gap: 6 }}>
            <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
              {L("Sub-workflow Calls", "子工作流调用")}
            </Text>
            <Each of={children()} key={(c) => c.trace_id}>
              {(child) => (
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 7,
                    borderRadius: corner.control,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: colors.surface,
                  }}
                >
                  <Indicator status={runStatusIndicator(child().status)} />
                  <Text style={{ flex: 1, fontSize: 12.5, fontWeight: "500", color: colors.text }}>
                    {child().workflow_name}
                  </Text>
                  <Badge
                    size="sm"
                    variant={runStatusBadgeVariant(child().status)}
                    label={runStatusLabel(child().status)}
                  />
                  <Text
                    style={{
                      fontFamily: mono,
                      fontSize: 11.5,
                      color: colors.faint,
                      fontVariant: ["tabular-nums"],
                    }}
                  >
                    {formatDuration(child().latency_ms)}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>
      </If>
    </View>
  );
}

const EMPTY_WORKFLOW_DIAGNOSTICS: WorkflowDiagnostic[] = [];

/**
 * Structured Indentation Flow Tree Canvas (`Start → Indented Steps/Containers → Output`)
 * shared by the Workflow Editor (Configure/Debug) and the read-only Run Detail inspection view.
 */
export function WorkflowFlowCanvas(props: WorkflowFlowCanvasProps) {
  const rowRefs = new Map<string, ViewRef>();
  const manualArmToggles = signal<Record<string, boolean>>({});

  let prevTreeIsSingle: boolean | undefined;
  let prevTreeSteps: StepDefinition[] | undefined;
  let prevFlowTree: StructuredFlowTree | undefined;
  const flowTree = computed<StructuredFlowTree>(() => {
    const isSingle = props.doc.is_single_prompt;
    const steps = props.doc.steps;
    if (prevFlowTree !== undefined && prevTreeIsSingle === isSingle && prevTreeSteps === steps) {
      return prevFlowTree;
    }
    prevTreeIsSingle = isSingle;
    prevTreeSteps = steps;
    prevFlowTree = buildStructuredFlowTree(isSingle ? [] : steps);
    return prevFlowTree;
  });

  let prevOverlaySteps: StepDefinition[] | undefined;
  let prevOverlayDetail: WorkflowFlowCanvasProps["liveRunDetail"] | undefined;
  let prevOverlay: ReturnType<typeof computeLiveFlowOverlay> | undefined;
  const overlay = computed(() => {
    const steps = props.doc.steps;
    const detail = props.liveRunDetail;
    if (
      prevOverlay !== undefined &&
      prevOverlaySteps === steps &&
      prevOverlayDetail === detail
    ) {
      return prevOverlay;
    }
    prevOverlaySteps = steps;
    prevOverlayDetail = detail;
    prevOverlay = computeLiveFlowOverlay(steps, detail);
    return prevOverlay;
  });

  let prevDiagsInput: WorkflowDiagnostic[] | undefined;
  let prevDiagsParsed: ParsedWorkflow | null | undefined;
  let prevDiagsSteps: StepDefinition[] | undefined;
  let prevDiagsMap: ReturnType<typeof collectStepDiagnosticsMap> | undefined;
  const stepDiagsMap = computed(() => {
    const diags = props.diagnostics ?? EMPTY_WORKFLOW_DIAGNOSTICS;
    const parsed = props.parsed;
    const steps = props.doc.steps;
    if (
      prevDiagsMap !== undefined &&
      prevDiagsInput === diags &&
      prevDiagsParsed === parsed &&
      prevDiagsSteps === steps
    ) {
      return prevDiagsMap;
    }
    prevDiagsInput = diags;
    prevDiagsParsed = parsed;
    prevDiagsSteps = steps;
    prevDiagsMap = collectStepDiagnosticsMap(diags, parsed, steps);
    return prevDiagsMap;
  });

  const indentPx = () => (props.compact ? 14 : 18);

  const recoveryEventsByStepId = computed(() => {
    const map = new Map<string, RunRecoveryEvent[]>();
    const events = props.liveRunDetail?.run.recovery_events ?? [];
    for (const ev of events) {
      const key = ev.step_id?.trim() || "main";
      const list = map.get(key) ?? [];
      list.push(ev);
      map.set(key, list);
    }
    return map;
  });

  const unmatchedRecoveryEvents = computed<RunRecoveryEvent[]>(() => {
    const events = props.liveRunDetail?.run.recovery_events ?? [];
    if (events.length === 0) return [];
    if (props.doc.is_single_prompt) return [];
    const knownIds = new Set(props.doc.steps.map((s) => s.id));
    return events.filter((ev) => !knownIds.has(ev.step_id));
  });

  const renderRecoveryMarkers = (events: RunRecoveryEvent[]) => (
    <If when={events.length > 0}>
      <View style={{ gap: 4, paddingVertical: 4 }}>
        <Each of={events} key={(ev, i) => `rec:${ev.step_id}:${ev.recovered_at}:${i}`}>
          {(ev) => (
            <View
              testID={`run-recovery-marker-${ev().step_id}`}
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
                paddingHorizontal: 10,
                paddingVertical: 4,
                borderRadius: corner.badge,
                borderCurve: "continuous",
                backgroundColor: tints.info,
              }}
            >
              <Icon name="recover" size={12} tint={colors.info} />
              <Text
                style={{
                  fontSize: 12,
                  fontWeight: "500",
                  color: colors.info,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {L(
                  `Engine restarted · resumed here at ${formatLocalClock(ev().recovered_at)}`,
                  `引擎重启 · ${formatLocalClock(ev().recovered_at)} 已从此处继续`,
                )}
              </Text>
            </View>
          )}
        </Each>
      </View>
    </If>
  );

  const isRunActive = () => {
    const st = props.liveRunDetail?.run.status;
    return (
      st === "queued" ||
      st === "running" ||
      st === "waiting_approval" ||
      st === "waiting_input"
    );
  };

  // Scroll selected Start / Step / Output node into view when selection changes programmatically
  effect(() => {
    const sel = props.selectedTarget;
    if (!sel) return;
    const key =
      sel.kind === "start"
        ? "start"
        : sel.kind === "output"
          ? "output"
          : sel.kind === "step"
            ? `step:${sel.stepId}`
            : null;
    if (!key) return;
    const ref = rowRefs.get(key);
    ref?.reveal({ vertical: "nearest", animated: !reduceMotion() });
  });

  const focusStepById = (stepId: string) => {
    if (!stepId || stepId === "__end__") return;
    if (props.readOnly) {
      rowRefs.get(`step:${stepId}`)?.reveal({
        vertical: "nearest",
        animated: !reduceMotion(),
      });
    } else {
      props.onSelectTarget?.({ kind: "step", stepId });
    }
  };

  const isTargetSelected = (
    kind: "workflow" | "start" | "output" | "step",
    stepId?: string,
  ): boolean => {
    const sel = props.selectedTarget;
    if (!sel) return kind === "workflow";
    if (sel.kind === "step") {
      return kind === "step" && sel.stepId === stepId;
    }
    return sel.kind === kind;
  };

  const handleContextInsert = (ctx: FlowInsertContext, created: CreatedStepsPayload) => {
    if (props.onApplyDocMutation) {
      const res = insertStepsInContext(props.doc, ctx, created);
      props.onApplyDocMutation(res.nextDoc, res.selectId);
    } else {
      props.onInsertAt?.(ctx.insertIndex, created);
    }
  };

  const canDropToContext = (payload: WorkflowStepDragPayload, ctx: FlowInsertContext): boolean => {
    if (props.readOnly) return false;
    if (props.onApplyDocMutation) {
      return canDropStepIntoContext(props.doc, payload.stepId, ctx);
    }
    return (
      ctx.kind === "spine" &&
      ctx.insertIndex !== payload.sourceIndex &&
      ctx.insertIndex !== payload.sourceIndex + 1
    );
  };

  const handleDropToContext = (payload: WorkflowStepDragPayload, ctx: FlowInsertContext) => {
    if (props.readOnly) return;
    if (props.onApplyDocMutation) {
      const res = moveStepToContext(props.doc, payload.stepId, ctx);
      if (res) {
        props.onApplyDocMutation(res.nextDoc, res.selectId);
      }
      return;
    }
    if (ctx.kind === "spine" && props.onReorder) {
      const next = reorderStepFlat(props.doc.steps, payload.stepId, ctx.insertIndex);
      if (!next) return;
      const toIdx = ctx.insertIndex > payload.sourceIndex ? ctx.insertIndex - 1 : ctx.insertIndex;
      props.onReorder(payload.sourceIndex, toIdx);
    }
  };

  const doesItemHaveExecution = (it: FlowTreeItem): boolean => {
    const ov = overlay();
    if (!ov) return false;
    for (const sid of collectSubtreeStepIds(it)) {
      if (ov.executedStepIds.has(sid)) return true;
    }
    return false;
  };

  const isBranchArmTaken = (arm: FlowTreeBranchArm): boolean => {
    const ov = overlay();
    if (!ov) return false;
    const dec = ov.latestByStepId.get(arm.branchStepId)?.branch_decision;
    if (dec?.matched_case && arm.keys.includes(dec.matched_case)) return true;
    if (arm.children.some(doesItemHaveExecution)) return true;
    return arm.keys.some((k) =>
      ov.takenEdgeKeys.has(`${arm.branchStepId}:${k}->${arm.targetId}`),
    );
  };

  const isErrorArmTaken = (arm: FlowTreeErrorArm): boolean => {
    const ov = overlay();
    if (!ov) return false;
    if (arm.children.some(doesItemHaveExecution)) return true;
    const ownerRec = ov.latestByStepId.get(arm.ownerStepId);
    return Boolean(
      ownerRec &&
        (ownerRec.status === "failed" || ownerRec.error) &&
        (ov.takenEdgeKeys.has(`${arm.ownerStepId}->${arm.targetId}`) ||
          ov.executedStepIds.has(arm.targetId)),
    );
  };

  const armToggleKey = (armId: string) =>
    `${props.liveRunDetail?.run.trace_id ?? "author"}:${armId}`;

  const toggleArmExpanded = (armId: string, current: boolean) => {
    const k = armToggleKey(armId);
    manualArmToggles.update((prev) => ({ ...prev, [k]: !current }));
  };

  const isArmExpanded = (armId: string, defaultExpanded: boolean): boolean => {
    const override = manualArmToggles()[armToggleKey(armId)];
    return override !== undefined ? override : defaultExpanded;
  };

  const renderOutcomePill = (
    outcomeAccessor: () => FlowBranchArmOutcome,
    accentTint?: string,
  ) => {
    const out = () => outcomeAccessor();
    return (
      <If
        when={out().kind === "end"}
        else={
          <If when={out().kind === "loop_back"} else={
            (() => {
              const targetId = () => (out() as Extract<FlowBranchArmOutcome, { kind: "jump" }>).targetStepId;
              const targetIdx = () => (out() as Extract<FlowBranchArmOutcome, { kind: "jump" }>).targetStepIndex;
              const label = () => {
                const tid = targetId();
                if (!tid) return "?";
                const name = resolveStepDisplayLabelById(props.doc.steps, tid);
                const idx = targetIdx();
                return idx !== null
                  ? L(`Skip to #${idx + 1} ${name}`, `跳至 #${idx + 1} ${name}`)
                  : L(`Skip to ${name}`, `跳至 ${name}`);
              };
              return (
                <View
                  role="button"
                  accessibilityLabel={label()}
                  onPress={() => focusStepById(targetId())}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                  activeStyle={
                    reduceMotion()
                      ? { backgroundColor: alpha(colors.text, fill.ghostPress) }
                      : {
                          backgroundColor: alpha(colors.text, fill.ghostPress),
                          transform: [{ scale: press.control }],
                        }
                  }
                  focusStyle={focusRing()}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 4,
                    paddingHorizontal: 6,
                    paddingVertical: 2,
                    borderRadius: corner.badge,
                    borderCurve: "continuous",
                    backgroundColor: alpha(colors.text, fill.rest * 0.75),
                    transitionProperty: reduceMotion()
                      ? "background-color"
                      : "background-color, transform",
                    transitionDuration: duration.press,
                    transitionTimingFunction: reduceMotion()
                      ? "ease-out"
                      : springTiming(spring.press),
                  }}
                >
                  <Icon name="chevron" size={11} tint={accentTint ?? colors.muted} />
                  <Text style={{ fontSize: 11.5, color: accentTint ?? colors.muted, numberOfLines: 1 }}>
                    {label()}
                  </Text>
                </View>
              );
            })()
          }>
            {(() => {
              const targetId = () => (out() as Extract<FlowBranchArmOutcome, { kind: "loop_back" }>).targetStepId;
              const targetIdx = () => (out() as Extract<FlowBranchArmOutcome, { kind: "loop_back" }>).targetStepIndex;
              const label = () => {
                const name = resolveStepDisplayLabelById(props.doc.steps, targetId());
                return L(
                  `Loop back to #${targetIdx() + 1} ${name}`,
                  `回到 #${targetIdx() + 1} ${name} 继续下一轮`,
                );
              };
              return (
                <View
                  role="button"
                  accessibilityLabel={label()}
                  onPress={() => focusStepById(targetId())}
                  hoverStyle={{ backgroundColor: tints.info }}
                  activeStyle={
                    reduceMotion()
                      ? { backgroundColor: alpha(colors.info, 0.2) }
                      : {
                          backgroundColor: alpha(colors.info, 0.2),
                          transform: [{ scale: press.control }],
                        }
                  }
                  focusStyle={focusRing()}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 4,
                    paddingHorizontal: 6,
                    paddingVertical: 2,
                    borderRadius: corner.badge,
                    borderCurve: "continuous",
                    backgroundColor: alpha(colors.info, 0.1),
                    transitionProperty: reduceMotion()
                      ? "background-color"
                      : "background-color, transform",
                    transitionDuration: duration.press,
                    transitionTimingFunction: reduceMotion()
                      ? "ease-out"
                      : springTiming(spring.press),
                  }}
                >
                  <Icon name="refresh" size={11} tint={colors.info} />
                  <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.info, numberOfLines: 1 }}>
                    {label()}
                  </Text>
                </View>
              );
            })()}
          </If>
        }
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 4,
            paddingHorizontal: 6,
            paddingVertical: 2,
            borderRadius: corner.badge,
            borderCurve: "continuous",
            backgroundColor: alpha(colors.text, fill.rest * 0.7),
          }}
        >
          <Icon name="stop-circle" size={11} tint={colors.muted} />
          <Text style={{ fontSize: 11.5, color: colors.muted }}>
            {L("End run", "结束运行")}
          </Text>
        </View>
      </If>
    );
  };

  const renderArmSequenceInsertBar = (
    insertIndexAccessor: () => number,
    ctxAccessor: () => FlowInsertContext,
    anchorStepIdAccessor: () => string,
    testIDAccessor: () => string,
    isTailAccessor: () => boolean,
    tailTextAccessor: () => string,
  ) => {
    const dragOver = signal(false);
    return (
      <If when={!props.readOnly}>
        <View
          canDrop={(v) => isWorkflowStepDragPayload(v) && canDropToContext(v, ctxAccessor())}
          onDragEnter={() => dragOver.set(true)}
          onDragLeave={() => dragOver.set(false)}
          onDrop={({ value }) => {
            dragOver.set(false);
            if (isWorkflowStepDragPayload(value)) {
              handleDropToContext(value, ctxAccessor());
            }
          }}
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingTop: isTailAccessor() ? 2 : 0,
            paddingHorizontal: dragOver() ? 4 : 0,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: dragOver() ? alpha(colors.info, 0.14) : "transparent",
          }}
        >
          <If when={!isTailAccessor() || dragOver()}>
            <View
              style={{
                flex: 1,
                height: dragOver() ? 2 : 1,
                backgroundColor: dragOver() ? colors.info : alpha(colors.text, 0.05),
              }}
            />
          </If>
          <StepInsertPicker
            compactTrigger
            insertIndex={insertIndexAccessor()}
            doc={props.doc}
            tools={props.tools}
            workflows={props.workflows}
            anchorStepId={anchorStepIdAccessor()}
            testIDOverride={testIDAccessor()}
            triggerText={isTailAccessor() ? tailTextAccessor() : undefined}
            triggerLabel={L("Insert step into branch", "在此路径中添加步骤")}
            onInsert={(_idx, created) => handleContextInsert(ctxAccessor(), created)}
          />
          <If when={!isTailAccessor() || dragOver()}>
            <View
              style={{
                flex: 1,
                height: dragOver() ? 2 : 1,
                backgroundColor: dragOver() ? colors.info : alpha(colors.text, 0.05),
              }}
            />
          </If>
        </View>
      </If>
    );
  };

  const renderStepNode = (
    nodeAccessor: () => FlowTreeStepNode,
    options?: {
      insideParallel?: boolean;
      insideLoop?: boolean;
    },
  ) => {
    const mountedId = nodeAccessor().step.id;
    const dropEdge = signal<"before" | "after" | null>(null);
    const node = () => nodeAccessor();
    const st = () => node().step;
    const idx = () => node().stepIndex;
    const isSelected = () => !props.readOnly && isTargetSelected("step", st().id);
    const isExpanded = () =>
      Boolean(props.readOnly && props.expandedStepIds?.includes(st().id));

    const buildCardDropContext = (edge: "before" | "after"): FlowInsertContext => {
      const tree = flowTree();
      const loc = tree.siblingLocationByStepId.get(st().id);
      const stepIdx = idx();
      if (loc && loc.sequenceKind === "parallel") {
        return {
          kind: "parallel_group",
          groupName: st().parallel?.trim() || "parallel",
          insertIndex: edge === "before" ? stepIdx : stepIdx + 1,
        };
      }
      if (loc && (loc.sequenceKind === "branch" || loc.sequenceKind === "error") && loc.ownerStepId) {
        const pos = loc.indexInSiblings;
        const prevId =
          edge === "before"
            ? pos > 0
              ? (loc.siblingStepIds[pos - 1] ?? null)
              : null
            : st().id;
        const nextId =
          edge === "before"
            ? st().id
            : pos + 1 < loc.siblingStepIds.length
              ? (loc.siblingStepIds[pos + 1] ?? null)
              : null;
        return {
          kind: "arm_sequence",
          armKind: loc.sequenceKind,
          ownerStepId: loc.ownerStepId,
          caseKeys: loc.caseKeys,
          insertIndex: edge === "before" ? stepIdx : stepIdx + 1,
          prevStepId: prevId,
          nextStepId: nextId,
          joinTargetId: loc.joinTargetId,
        };
      }
      const siblings = loc?.siblingStepIds ?? [];
      const pos = loc?.indexInSiblings ?? stepIdx;
      const prevId = edge === "before" ? (pos > 0 ? siblings[pos - 1] : null) : st().id;
      const nextId =
        edge === "before" ? st().id : pos + 1 < siblings.length ? siblings[pos + 1] : null;
      const prevNode = prevId ? tree.stepNodeById.get(prevId) : undefined;
      return {
        kind: "spine",
        insertIndex: edge === "before" ? node().subtreeMinIndex : node().subtreeMaxIndex + 1,
        prevSubtreeStepIds: prevNode ? collectSubtreeStepIds(prevNode) : undefined,
        nextSpineStepId: nextId ?? null,
      };
    };
    const diags = () => stepDiagsMap().get(st().id) ?? [];
    const errCount = () => diags().filter((d) => d.severity === "error").length;
    const warnCount = () => diags().filter((d) => d.severity === "warning").length;
    const orderedDiags = () => orderUniqueStepDiagnostics(diags());
    const visibleCanvasDiags = () => orderedDiags().slice(0, isSelected() ? 3 : 1);
    const hiddenCanvasDiagCount = () =>
      Math.max(0, orderedDiags().length - visibleCanvasDiags().length);

    const execList = () => overlay()?.execByStepId.get(st().id) ?? [];
    const execRec = () => overlay()?.latestByStepId.get(st().id) ?? null;
    const stepChildRuns = () => overlay()?.childRunsByStepId.get(st().id) ?? [];
    const stepSummary = () => buildStepSummary(st(), props.doc);
    const setStateCount = () => (st().set_state ? Object.keys(st().set_state!).length : 0);
    const isUnvisitedLive = () =>
      Boolean(overlay()) && !execRec() && stepChildRuns().length === 0;

    const showCardLoopBudget = () =>
      Boolean(node().loopBudget && !options?.insideLoop);

    const cardBorderColor = () => {
      if (isSelected()) return alpha(colors.info, 0.55);
      if (errCount() > 0) return alpha(colors.danger, 0.55);
      if (warnCount() > 0) return alpha(colors.warn, 0.45);
      const rec = execRec();
      if (rec) {
        if (rec.status === "failed" || rec.status === "rejected") {
          return alpha(colors.danger, 0.45);
        }
        if (rec.status === "running") return alpha(colors.info, 0.55);
        if (rec.status === "completed") return alpha(colors.up, 0.35);
      }
      return cardEdge();
    };

    const cardBgColor = () => (isSelected() ? tints.info : colors.surface);

    const canMoveUp = () =>
      props.onApplyDocMutation
        ? canMoveStepInContext(flowTree(), st().id, -1)
        : idx() > 0;
    const canMoveDown = () =>
      props.onApplyDocMutation
        ? canMoveStepInContext(flowTree(), st().id, 1)
        : idx() < props.doc.steps.length - 1;

    const showSubLine = () =>
      Boolean(stepSummary()) ||
      Boolean(node().singleParallelGroup && !options?.insideParallel) ||
      node().isFanOut ||
      showCardLoopBudget() ||
      setStateCount() > 0 ||
      Boolean(st().append_context) ||
      node().isTerminal ||
      node().isUnreachable ||
      stepChildRuns().length > 0 ||
      Boolean(node().explicitJumpTargetId);

    const anyBranchArmTaken = () => node().branchArms.some(isBranchArmTaken);

    const branchGuideColor = () => {
      if (overlay()) {
        if (anyBranchArmTaken()) return alpha(colors.info, 0.45);
        return alpha(colors.text, 0.1);
      }
      return alpha(colors.text, 0.14);
    };

    const stepCardInner = (
      <View
        ref={(r) => {
          const sid = nodeAccessor()?.step?.id ?? mountedId;
          if (r) rowRefs.set(`step:${sid}`, r);
          else rowRefs.delete(`step:${mountedId}`);
        }}
        canDrop={
          !props.readOnly
            ? (v) =>
                isWorkflowStepDragPayload(v) &&
                v.stepId !== st().id &&
                (canDropToContext(v, buildCardDropContext("before")) ||
                  canDropToContext(v, buildCardDropContext("after")))
            : undefined
        }
        onDragOver={(e) => {
          const edge: "before" | "after" = e.y < e.height / 2 ? "before" : "after";
          if (
            isWorkflowStepDragPayload(e.value) &&
            canDropToContext(e.value, buildCardDropContext(edge))
          ) {
            dropEdge.set(edge);
          } else {
            dropEdge.set(
              isWorkflowStepDragPayload(e.value) &&
                canDropToContext(e.value, buildCardDropContext(edge === "before" ? "after" : "before"))
                ? edge === "before"
                  ? "after"
                  : "before"
                : null,
            );
          }
        }}
        onDragLeave={() => dropEdge.set(null)}
        onDrop={(e) => {
          const edge: "before" | "after" = e.y < e.height / 2 ? "before" : "after";
          dropEdge.set(null);
          if (!isWorkflowStepDragPayload(e.value)) return;
          const primaryCtx = buildCardDropContext(edge);
          if (canDropToContext(e.value, primaryCtx)) {
            handleDropToContext(e.value, primaryCtx);
          } else {
            const altCtx = buildCardDropContext(edge === "before" ? "after" : "before");
            if (canDropToContext(e.value, altCtx)) {
              handleDropToContext(e.value, altCtx);
            }
          }
        }}
        style={{
          position: "relative",
          borderRadius: corner.item,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: dropEdge() ? alpha(colors.info, 0.55) : cardBorderColor(),
          backgroundColor: cardBgColor(),
          overflow: "hidden",
          opacity: isUnvisitedLive() ? 0.65 : 1,
          transitionProperty: "background-color, border-color, opacity",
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
            alignItems: "flex-start",
            gap: 4,
            paddingHorizontal: props.compact ? 6 : 8,
            paddingVertical: props.compact ? 6 : 8,
          }}
        >
          {/* Native Drag Handle */}
          <If when={!props.readOnly}>
            <View
              testID={`wf-step-drag-${st().id}`}
              hitSlop={{ top: 8, bottom: 8, left: 8, right: 4 }}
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
                    ...menuGlass(colors.popover, corner.control, { elevated: true }),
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
                width: 22,
                height: 26,
                alignItems: "center",
                justifyContent: "center",
                borderRadius: corner.icon,
                borderCurve: "continuous",
                cursor: "grab",
                flexShrink: 0,
                marginTop: 1,
              }}
            >
              <Icon name="grip" size={14} tint={colors.faint} />
            </View>
          </If>

          {/* Selectable / Toggleable Step Body */}
          <View
            role="button"
            testID={`wf-step-node-${st().id}`}
            accessibilityLabel={stepDisplayLabel(st())}
            accessibilityState={
              props.readOnly ? { expanded: isExpanded() } : { selected: isSelected() }
            }
            onPress={() => {
              if (props.readOnly) {
                props.onToggleExpandStep?.(st().id);
              } else {
                props.onSelectTarget?.({ kind: "step", stepId: st().id });
              }
            }}
            hoverStyle={
              isSelected()
                ? undefined
                : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
            }
            activeStyle={
              reduceMotion()
                ? {
                    backgroundColor: isSelected()
                      ? "transparent"
                      : alpha(colors.text, fill.ghostPress / 2),
                  }
                : {
                    backgroundColor: isSelected()
                      ? "transparent"
                      : alpha(colors.text, fill.ghostPress / 2),
                    transform: [{ scale: press.row }],
                  }
            }
            focusStyle={focusRing()}
            style={{
              flex: 1,
              minWidth: 0,
              gap: 5,
              paddingHorizontal: 4,
              paddingVertical: 2,
              borderRadius: corner.icon,
              borderCurve: "continuous",
              transitionProperty: reduceMotion()
                ? "background-color"
                : "background-color, transform",
              transitionDuration: duration.press,
              transitionTimingFunction: reduceMotion()
                ? "ease-out"
                : springTiming(spring.press),
            }}
          >
            {/* Primary Header Line */}
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <Text
                style={{
                  fontFamily: mono,
                  fontSize: 11,
                  fontWeight: "600",
                  color: isSelected() ? colors.info : colors.faint,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {`#${idx() + 1}`}
              </Text>

              <Icon
                name={stepTypeIcon(st().type)}
                size={14}
                tint={
                  errCount() > 0
                    ? colors.danger
                    : isSelected()
                      ? colors.info
                      : colors.muted
                }
              />

              <Text
                style={{
                  fontSize: 13.5,
                  fontWeight: isSelected() ? "600" : "500",
                  color: colors.text,
                  numberOfLines: 1,
                  flexShrink: 1,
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

              <View style={{ flex: 1 }} />

              {/* Live Debug / Run Execution Overlay */}
              <If when={Boolean(overlay())}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                  <If when={execList().length > 1}>
                    <Badge size="sm" variant="info" label={`×${execList().length}`} />
                  </If>
                  <If
                    when={Boolean(execRec())}
                    else={
                      <Text style={{ fontSize: 11.5, color: colors.faint }}>
                        {L("Not run", "未执行")}
                      </Text>
                    }
                  >
                    <Indicator status={stepIndicatorStatus(execRec()!.status)} />
                    <If when={execRec()!.status !== "completed"}>
                      <Badge
                        size="sm"
                        variant={runStatusBadgeVariant(execRec()!.status)}
                        label={runStatusLabel(execRec()!.status)}
                      />
                    </If>
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {formatDuration(execRec()!.latency_ms)}
                    </Text>
                    <If when={execRec()!.token_usage.total_tokens > 0}>
                      <Text
                        style={{
                          fontFamily: mono,
                          fontSize: 11.5,
                          color: colors.faint,
                          fontVariant: ["tabular-nums"],
                        }}
                      >
                        {`${execRec()!.token_usage.estimated ? "~" : ""}${formatIntComma(execRec()!.token_usage.total_tokens)} tok`}
                      </Text>
                    </If>
                  </If>
                  <If when={props.readOnly}>
                    <View
                      style={{
                        transform: [{ rotate: isExpanded() ? "90deg" : "0deg" }],
                        transitionProperty: reduceMotion() ? "none" : "transform",
                        transitionDuration: reduceMotion() ? 0 : duration.settle,
                        transitionTimingFunction: reduceMotion()
                          ? "ease-out"
                          : springTiming(spring.control),
                      }}
                    >
                      <Icon name="chevron" size={13} tint={colors.faint} />
                    </View>
                  </If>
                </View>
              </If>
            </View>

            {/* Sub-Line: Summary (incl. expression-only for Branch), Modifiers, & Cross-Jump */}
            <If when={showSubLine()}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <If when={Boolean(stepSummary())}>
                  <Text
                    style={{
                      fontFamily: st().type === "branch" ? mono : undefined,
                      fontSize: 12,
                      color: colors.muted,
                      numberOfLines: 1,
                      flexShrink: 1,
                    }}
                  >
                    {stepSummary()}
                  </Text>
                </If>

                <If when={Boolean(node().singleParallelGroup && !options?.insideParallel)}>
                  <Badge
                    size="sm"
                    variant="info"
                    label={L(
                      `Parallel · ${node().singleParallelGroup}`,
                      `并行 · ${node().singleParallelGroup}`,
                    )}
                  />
                </If>

                <If when={node().isFanOut}>
                  <View
                    testID={`wf-step-fanout-${st().id}`}
                    style={{ flexDirection: "row", alignItems: "center", gap: 4 }}
                  >
                    <Badge
                      size="sm"
                      variant="info"
                      label={
                        node().fanOutConcurrency
                          ? L(
                              `Run per item (×${node().fanOutConcurrency})`,
                              `对每一项执行 (×${node().fanOutConcurrency})`,
                            )
                          : L("Run per item", "对每一项执行")
                      }
                    />
                  </View>
                </If>

                <If when={showCardLoopBudget()}>
                  <LoopBudgetBanner
                    testID={`wf-loop-budget-${st().id}`}
                    labelEn={node().loopBudget!.labelEn}
                    labelZh={node().loopBudget!.labelZh}
                    active={Boolean(execRec())}
                  />
                </If>

                <If when={setStateCount() > 0}>
                  <Badge size="sm" variant="info" label={L("Sets state", "写入状态")} />
                </If>

                <If when={Boolean(st().append_context)}>
                  <Badge size="sm" variant="neutral" label={L("Saves context", "记录上下文")} />
                </If>

                <If when={node().isTerminal}>
                  <Badge size="sm" variant="accent" label={L("Ends run", "运行终点")} />
                </If>

                <If when={node().isUnreachable}>
                  <Badge size="sm" variant="neutral" label={L("Unconnected", "未连接入口")} />
                </If>

                <If when={stepChildRuns().length > 0}>
                  <Badge
                    size="sm"
                    variant="info"
                    label={L(
                      `${stepChildRuns().length} sub-run(s)`,
                      `${stepChildRuns().length} 个子运行`,
                    )}
                  />
                </If>

                <If when={Boolean(node().explicitJumpTargetId)}>
                  <View
                    role="button"
                    accessibilityLabel={L(
                      `Skip to ${node().explicitJumpTargetId}`,
                      `跳至 ${node().explicitJumpTargetId}`,
                    )}
                    onPress={() => focusStepById(node().explicitJumpTargetId!)}
                    hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                    activeStyle={
                      reduceMotion()
                        ? { backgroundColor: alpha(colors.text, fill.ghostPress) }
                        : {
                            backgroundColor: alpha(colors.text, fill.ghostPress),
                            transform: [{ scale: press.control }],
                          }
                    }
                    focusStyle={focusRing()}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 3,
                      paddingHorizontal: 6,
                      paddingVertical: 1,
                      borderRadius: corner.badge,
                      borderCurve: "continuous",
                      backgroundColor: alpha(colors.text, fill.rest * 0.75),
                      transitionProperty: reduceMotion()
                        ? "background-color"
                        : "background-color, transform",
                      transitionDuration: duration.press,
                      transitionTimingFunction: reduceMotion()
                        ? "ease-out"
                        : springTiming(spring.press),
                    }}
                  >
                    <Icon name="chevron" size={11} tint={colors.muted} />
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: colors.muted,
                        numberOfLines: 1,
                      }}
                    >
                      {L("Skip to ", "跳至 ") +
                        resolveStepDisplayLabelById(
                          props.doc.steps,
                          node().explicitJumpTargetId!,
                        )}
                    </Text>
                  </View>
                </If>
              </View>
            </If>

            {/* Concise Inline Diagnostic Preview */}
            <If when={visibleCanvasDiags().length > 0}>
              <View
                testID={`wf-step-diag-preview-${st().id}`}
                style={{
                  marginTop: 2,
                  paddingHorizontal: 8,
                  paddingVertical: 5,
                  borderRadius: corner.icon,
                  borderCurve: "continuous",
                  gap: 3,
                  backgroundColor:
                    errCount() > 0 ? alpha(colors.danger, 0.08) : tints.warn,
                  borderWidth: 1,
                  borderColor:
                    errCount() > 0
                      ? alpha(colors.danger, 0.24)
                      : alpha(colors.warn, 0.28),
                }}
              >
                <Each
                  of={visibleCanvasDiags()}
                  key={(d, i) => `${d.line}:${d.code}:${d.message}:${i}`}
                >
                  {(diag) => {
                    const itemAccent = () =>
                      diag().severity === "error" ? colors.danger : colors.warn;
                    return (
                      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 5 }}>
                        <View style={{ paddingTop: 2 }}>
                          <Icon name="alert" size={12} tint={itemAccent()} />
                        </View>
                        <Text
                          style={{
                            flex: 1,
                            fontSize: 11.5,
                            lineHeight: 16,
                            color: itemAccent(),
                            numberOfLines: isSelected() ? 3 : 2,
                          }}
                        >
                          {diag().message}
                        </Text>
                      </View>
                    );
                  }}
                </Each>
                <If when={hiddenCanvasDiagCount() > 0}>
                  <Text style={{ fontSize: 11, color: colors.faint, paddingLeft: 17 }}>
                    {L(
                      `+${hiddenCanvasDiagCount()} more issue(s) — select step to view all`,
                      `另有 ${hiddenCanvasDiagCount()} 处问题，点击步骤查看全部`,
                    )}
                  </Text>
                </If>
              </View>
            </If>
          </View>

          {/* Sibling Authoring Controls (Up / Down / Duplicate / Delete) */}
          <If when={!props.readOnly}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 1,
                flexShrink: 0,
              }}
            >
              <IconButton
                icon="arrow-up"
                size="sm"
                label={L("Move up", "上移")}
                testID={`wf-step-up-${st().id}`}
                disabled={!canMoveUp()}
                onPress={() => {
                  if (props.onApplyDocMutation) {
                    const nextDoc = moveStepInContext(props.doc, st().id, -1);
                    if (nextDoc) props.onApplyDocMutation(nextDoc, null);
                  } else {
                    props.onReorder?.(idx(), idx() - 1);
                  }
                }}
              />
              <IconButton
                icon="arrow-down"
                size="sm"
                label={L("Move down", "下移")}
                testID={`wf-step-down-${st().id}`}
                disabled={!canMoveDown()}
                onPress={() => {
                  if (props.onApplyDocMutation) {
                    const nextDoc = moveStepInContext(props.doc, st().id, 1);
                    if (nextDoc) props.onApplyDocMutation(nextDoc, null);
                  } else {
                    props.onReorder?.(idx(), idx() + 1);
                  }
                }}
              />
              <IconButton
                icon="copy"
                size="sm"
                label={L("Duplicate step", "复制步骤")}
                testID={`wf-step-dup-${st().id}`}
                onPress={() => props.onDuplicateStep?.(idx())}
              />
              <IconButton
                icon="trash"
                size="sm"
                label={L("Delete step", "删除步骤")}
                testID={`wf-step-del-${st().id}`}
                disabled={props.doc.steps.length <= 1}
                onPress={() => {
                  if (props.onApplyDocMutation) {
                    const res = deleteStepInContext(props.doc, st().id);
                    if (res) {
                      props.onApplyDocMutation(
                        res.nextDoc,
                        isSelected() ? res.fallbackId : null,
                      );
                    }
                  } else {
                    props.onDeleteStep?.(idx());
                  }
                }}
              />
            </View>
          </If>
        </View>

        {/* Read-only Inline Expanded Step Detail */}
        <If when={isExpanded()}>
          {props.renderExpandedStepDetail ? (
            props.renderExpandedStepDetail(st().id, execRec, stepChildRuns)
          ) : (
            <DefaultExpandedStepDetail
              execRecord={execRec()}
              childRuns={stepChildRuns()}
            />
          )}
        </If>
      </View>
    );

    const cardWithFanOut = (
      <View
        style={{
          position: "relative",
          paddingBottom: node().isFanOut ? 4 : 0,
          paddingRight: node().isFanOut ? 4 : 0,
        }}
      >
        <If when={node().isFanOut}>
          <View
            accessibilityElementsHidden
            style={{
              position: "absolute",
              left: 5,
              right: 0,
              top: 5,
              bottom: 0,
              borderRadius: corner.item,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.inset,
            }}
          />
        </If>
        {stepCardInner}
      </View>
    );

    const hasSubBlocks = () =>
      node().branchArms.length > 0 || Boolean(node().errorArm);
    const stepRecoveryEvents = () => recoveryEventsByStepId().get(st().id) ?? [];

    return (
      <View style={{ gap: hasSubBlocks() ? 4 : 0 }}>
        {renderRecoveryMarkers(stepRecoveryEvents())}
        {cardWithFanOut}

        {/* Indented Branch Arms Sub-Tree */}
        <If when={node().branchArms.length > 0}>
          <View
            style={{
              flexDirection: "row",
              alignItems: "stretch",
              paddingLeft: 8,
            }}
          >
            <View
              style={{
                width: 2,
                borderRadius: 1,
                backgroundColor: branchGuideColor(),
                marginRight: Math.max(8, indentPx() - 10),
              }}
            />
            <View style={{ flex: 1, minWidth: 0, gap: 6, paddingVertical: 2 }}>
              <Each of={node().branchArms} key={(a) => a.id}>
                {(arm) => {
                  const taken = () => isBranchArmTaken(arm());
                  const expanded = () => isArmExpanded(arm().id, !overlay() || taken());
                  const armSeg = () => safeTestSegment(arm().keys[0] ?? "arm");
                  const caseLabel = () => formatCaseKeysJoined(arm().keys);
                  const armGuideColor = () => {
                    if (overlay()) {
                      return taken() ? alpha(colors.up, 0.58) : alpha(colors.text, 0.1);
                    }
                    return alpha(colors.info, 0.28);
                  };

                  return (
                    <If
                      when={arm().children.length === 0}
                      else={
                        <View
                          testID={`wf-branch-arm-${st().id}-${armSeg()}`}
                          style={{
                            gap: 4,
                            opacity: overlay() && !taken() ? 0.72 : 1,
                          }}
                        >
                          {/* Collapsible Branch Case Header */}
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                            <View
                              role="button"
                              testID={`wf-branch-arm-toggle-${st().id}-${armSeg()}`}
                              accessibilityLabel={L(`Toggle case ${caseLabel()}`, `切换分支 ${caseLabel()}`)}
                              accessibilityState={{ expanded: expanded() }}
                              onPress={() => toggleArmExpanded(arm().id, expanded())}
                              hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                              activeStyle={
                                reduceMotion()
                                  ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                                  : {
                                      backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                                      transform: [{ scale: press.row }],
                                    }
                              }
                              focusStyle={focusRing()}
                              style={{
                                flex: 1,
                                minWidth: 0,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 6,
                                paddingHorizontal: 6,
                                paddingVertical: 3,
                                borderRadius: corner.icon,
                                borderCurve: "continuous",
                                backgroundColor:
                                  overlay() && taken()
                                    ? alpha(colors.up, 0.08)
                                    : alpha(colors.text, 0.025),
                                transitionProperty: reduceMotion()
                                  ? "background-color"
                                  : "background-color, transform",
                                transitionDuration: duration.press,
                                transitionTimingFunction: reduceMotion()
                                  ? "ease-out"
                                  : springTiming(spring.press),
                              }}
                            >
                              <View
                                style={{
                                  transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
                                  transitionProperty: reduceMotion() ? "none" : "transform",
                                  transitionDuration: reduceMotion() ? 0 : duration.settle,
                                  transitionTimingFunction: reduceMotion()
                                    ? "ease-out"
                                    : springTiming(spring.control),
                                }}
                              >
                                <Icon
                                  name="chevron"
                                  size={12}
                                  tint={taken() ? colors.up : colors.faint}
                                />
                              </View>
                              <If
                                when={Boolean(overlay() && !taken() && !expanded())}
                                else={
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 5, flexWrap: "wrap", flex: 1, minWidth: 0 }}>
                                    <Text style={{ fontSize: 12, color: colors.muted }}>
                                      {L("When", "当")}
                                    </Text>
                                    <Badge
                                      size="sm"
                                      variant="info"
                                      label={caseLabel()}
                                    />
                                    <If when={L("When", "当") === "当"}>
                                      <Text style={{ fontSize: 12, color: colors.muted }}>时</Text>
                                    </If>
                                    <If when={Boolean(overlay() && taken())}>
                                      <View
                                        style={{
                                          flexDirection: "row",
                                          alignItems: "center",
                                          gap: 4,
                                          paddingHorizontal: 5,
                                          height: 16,
                                          borderRadius: corner.badge,
                                          borderCurve: "continuous",
                                          backgroundColor: tints.up,
                                        }}
                                      >
                                        <Indicator status="done" />
                                        <Text style={{ fontSize: 11, fontWeight: "500", color: colors.up }}>
                                          {L("Matched", "已命中")}
                                        </Text>
                                      </View>
                                    </If>
                                    <If when={!expanded()}>
                                      <Text style={{ fontSize: 11.5, color: colors.faint }}>
                                        {arm().totalStepCount === 1
                                          ? L("(1 step, click to expand)", "（含 1 步，点击展开）")
                                          : L(
                                              `(${arm().totalStepCount} steps, click to expand)`,
                                              `（含 ${arm().totalStepCount} 步，点击展开）`,
                                            )}
                                      </Text>
                                    </If>
                                  </View>
                                }
                              >
                                <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 1, flex: 1 }}>
                                  {arm().totalStepCount === 1
                                    ? L(
                                        `Untaken · When ${caseLabel()} (1 step, click to expand)`,
                                        `未命中 · 当 ${caseLabel()} 时（含 1 步，点击展开）`,
                                      )
                                    : L(
                                        `Untaken · When ${caseLabel()} (${arm().totalStepCount} steps, click to expand)`,
                                        `未命中 · 当 ${caseLabel()} 时（含 ${arm().totalStepCount} 步，点击展开）`,
                                      )}
                                </Text>
                              </If>
                            </View>

                            <If when={!props.readOnly && expanded()}>
                              <StepInsertPicker
                                compactTrigger
                                insertIndex={arm().children[0]?.subtreeMinIndex ?? idx() + 1}
                                doc={props.doc}
                                tools={props.tools}
                                workflows={props.workflows}
                                anchorStepId={st().id}
                                testIDOverride={`wf-insert-arm-head-${st().id}-${armSeg()}`}
                                triggerLabel={L("Insert step at start of branch", "在此分支开头插入步骤")}
                                onInsert={(_i, created) => {
                                  const ch0 = arm().children[0];
                                  const firstChildId =
                                    ch0?.kind === "step"
                                      ? ch0.step.id
                                      : ch0?.kind === "parallel"
                                        ? ch0.steps[0]?.step.id ?? null
                                        : ch0?.kind === "loop"
                                          ? ch0.headerStepId
                                          : arm().targetId;
                                  handleContextInsert(
                                    {
                                      kind: "arm_sequence",
                                      armKind: "branch",
                                      ownerStepId: st().id,
                                      caseKeys: arm().keys,
                                      insertIndex: ch0?.subtreeMinIndex ?? idx() + 1,
                                      prevStepId: null,
                                      nextStepId: firstChildId,
                                      joinTargetId: arm().joinTargetId,
                                    },
                                    created,
                                  );
                                }}
                              />
                            </If>
                          </View>

                          {/* Expanded Indented Child Sequence */}
                          <If when={expanded()}>
                            <View style={{ flexDirection: "row", alignItems: "stretch", paddingLeft: 6 }}>
                              <View
                                style={{
                                  width: 2,
                                  borderRadius: 1,
                                  backgroundColor: armGuideColor(),
                                  marginRight: Math.max(8, indentPx() - 8),
                                }}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 6 }}>
                                {renderItemList(
                                  () => arm().children,
                                  {
                                    insideLoop: options?.insideLoop,
                                    armOwner: () => ({
                                      armKind: "branch",
                                      ownerStepId: st().id,
                                      caseKeys: arm().keys,
                                      joinTargetId: arm().joinTargetId,
                                    }),
                                  },
                                )}
                              </View>
                            </View>
                          </If>
                        </View>
                      }
                    >
                      {/* Empty / Skip-ahead / Loop-back / End 1-line Case Row */}
                      <View
                        testID={`wf-branch-empty-arm-${st().id}-${armSeg()}`}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 6,
                          paddingVertical: 3,
                          paddingHorizontal: 4,
                          borderRadius: corner.icon,
                          borderCurve: "continuous",
                          backgroundColor:
                            overlay() && taken() ? alpha(colors.up, 0.08) : "transparent",
                          opacity: overlay() && !taken() ? 0.58 : 1,
                        }}
                      >
                        <Text style={{ fontSize: 12, color: colors.muted }}>
                          {L("When", "当")}
                        </Text>
                        <Badge
                          size="sm"
                          variant={overlay() && taken() ? "info" : "neutral"}
                          label={caseLabel()}
                        />
                        <If when={L("When", "当") === "当"}>
                          <Text style={{ fontSize: 12, color: colors.muted }}>时</Text>
                        </If>
                        <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center" }}>
                          {renderOutcomePill(
                            () => arm().outcome,
                            overlay() && taken() ? colors.up : colors.muted,
                          )}
                        </View>
                        <If when={Boolean(overlay() && taken())}>
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 4,
                              paddingHorizontal: 5,
                              height: 16,
                              borderRadius: corner.badge,
                              borderCurve: "continuous",
                              backgroundColor: tints.up,
                            }}
                          >
                            <Indicator status="done" />
                            <Text style={{ fontSize: 11, fontWeight: "500", color: colors.up }}>
                              {L("Matched", "已命中")}
                            </Text>
                          </View>
                        </If>
                        <If when={!props.readOnly}>
                          <StepInsertPicker
                            compactTrigger
                            insertIndex={idx() + 1}
                            doc={props.doc}
                            tools={props.tools}
                            workflows={props.workflows}
                            anchorStepId={st().id}
                            testIDOverride={`wf-insert-arm-${st().id}-${armSeg()}`}
                            triggerLabel={L(
                              `Insert step on branch ${caseLabel()}`,
                              `在分支 ${caseLabel()} 中添加步骤`,
                            )}
                            onInsert={(_i, created) =>
                              handleContextInsert(
                                {
                                  kind: "branch_empty_arm",
                                  branchStepId: st().id,
                                  caseKeys: arm().keys,
                                  targetId: arm().targetId,
                                  insertIndex: idx() + 1,
                                },
                                created,
                              )
                            }
                          />
                        </If>
                      </View>
                    </If>
                  );
                }}
              </Each>
            </View>
          </View>
        </If>

        {/* Indented `on_error` Fallback Sub-Block */}
        <If when={Boolean(node().errorArm)}>
          {(() => {
            const errArm = () => node().errorArm!;
            const taken = () => isErrorArmTaken(errArm());
            const expanded = () => isArmExpanded(errArm().id, !overlay() || taken());
            const errBarColor = () =>
              taken() ? alpha(colors.warn, 0.72) : alpha(colors.warn, 0.32);

            return (
              <View style={{ flexDirection: "row", alignItems: "stretch", paddingLeft: 8 }}>
                <View
                  style={{
                    width: 2,
                    borderRadius: 1,
                    backgroundColor: errBarColor(),
                    marginRight: Math.max(8, indentPx() - 10),
                  }}
                />
                <View style={{ flex: 1, minWidth: 0, paddingVertical: 2 }}>
                  <If
                    when={errArm().children.length === 0}
                    else={
                      <View
                        testID={`wf-error-arm-${st().id}`}
                        style={{
                          gap: 4,
                          opacity: overlay() && !taken() ? 0.68 : 1,
                        }}
                      >
                        <View
                          role="button"
                          testID={`wf-error-arm-toggle-${st().id}`}
                          accessibilityLabel={L("Toggle on-error fallback", "切换异常处理路径")}
                          accessibilityState={{ expanded: expanded() }}
                          onPress={() => toggleArmExpanded(errArm().id, expanded())}
                          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                          activeStyle={
                            reduceMotion()
                              ? { backgroundColor: alpha(colors.warn, 0.14) }
                              : {
                                  backgroundColor: alpha(colors.warn, 0.14),
                                  transform: [{ scale: press.row }],
                                }
                          }
                          focusStyle={focusRing()}
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 6,
                            paddingHorizontal: 6,
                            paddingVertical: 3,
                            borderRadius: corner.icon,
                            borderCurve: "continuous",
                            backgroundColor: taken() ? tints.warn : alpha(colors.warn, 0.06),
                            transitionProperty: reduceMotion()
                              ? "background-color"
                              : "background-color, transform",
                            transitionDuration: duration.press,
                            transitionTimingFunction: reduceMotion()
                              ? "ease-out"
                              : springTiming(spring.press),
                          }}
                        >
                          <View
                            style={{
                              transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
                              transitionProperty: reduceMotion() ? "none" : "transform",
                              transitionDuration: reduceMotion() ? 0 : duration.settle,
                              transitionTimingFunction: reduceMotion()
                                ? "ease-out"
                                : springTiming(spring.control),
                            }}
                          >
                            <Icon name="chevron" size={12} tint={colors.warn} />
                          </View>
                          <Icon name="alert" size={12} tint={colors.warn} />
                          <If
                            when={Boolean(overlay() && !taken() && !expanded())}
                            else={
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flex: 1 }}>
                                <Text style={{ fontSize: 12, fontWeight: "500", color: colors.warn }}>
                                  {L("On error", "异常时")}
                                </Text>
                                <If when={Boolean(overlay() && taken())}>
                                  <Badge size="sm" variant="warn" label={L("Triggered", "已触发")} />
                                </If>
                                <If when={!expanded()}>
                                  <Text style={{ fontSize: 11.5, color: colors.faint }}>
                                    {errArm().totalStepCount === 1
                                      ? L("(1 step, click to expand)", "（含 1 步，点击展开）")
                                      : L(
                                          `(${errArm().totalStepCount} steps, click to expand)`,
                                          `（含 ${errArm().totalStepCount} 步，点击展开）`,
                                        )}
                                  </Text>
                                </If>
                              </View>
                            }
                          >
                            <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 1, flex: 1 }}>
                              {errArm().totalStepCount === 1
                                ? L(
                                    "Not triggered · On error (1 step, click to expand)",
                                    "未触发 · 异常时（含 1 步，点击展开）",
                                  )
                                : L(
                                    `Not triggered · On error (${errArm().totalStepCount} steps, click to expand)`,
                                    `未触发 · 异常时（含 ${errArm().totalStepCount} 步，点击展开）`,
                                  )}
                            </Text>
                          </If>
                        </View>

                        <If when={expanded()}>
                          <View style={{ flexDirection: "row", alignItems: "stretch", paddingLeft: 6 }}>
                            <View
                              style={{
                                width: 2,
                                borderRadius: 1,
                                backgroundColor: errBarColor(),
                                marginRight: Math.max(8, indentPx() - 8),
                              }}
                            />
                            <View style={{ flex: 1, minWidth: 0, gap: 6 }}>
                              {renderItemList(
                                () => errArm().children,
                                {
                                  insideLoop: options?.insideLoop,
                                  armOwner: () => ({
                                    armKind: "error",
                                    ownerStepId: st().id,
                                    joinTargetId: errArm().joinTargetId,
                                  }),
                                },
                              )}
                            </View>
                          </View>
                        </If>
                      </View>
                    }
                  >
                    {/* Shared/Terminal on_error 1-line note */}
                    <View
                      testID={`wf-error-note-${st().id}`}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 6,
                        paddingVertical: 3,
                        paddingHorizontal: 4,
                        opacity: overlay() && !taken() ? 0.58 : 1,
                      }}
                    >
                      <Icon name="alert" size={12} tint={colors.warn} />
                      <Text style={{ fontSize: 12, fontWeight: "500", color: colors.warn }}>
                        {L("On error", "异常时")}
                      </Text>
                      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center" }}>
                        {renderOutcomePill(() => errArm().outcome, colors.warn)}
                      </View>
                      <If when={!props.readOnly}>
                        <StepInsertPicker
                          compactTrigger
                          insertIndex={idx() + 1}
                          doc={props.doc}
                          tools={props.tools}
                          workflows={props.workflows}
                          anchorStepId={st().id}
                          testIDOverride={`wf-insert-error-${st().id}`}
                          triggerLabel={L("Insert on-error fallback step", "插入异常降级步骤")}
                          onInsert={(_i, created) =>
                            handleContextInsert(
                              {
                                kind: "arm_sequence",
                                armKind: "error",
                                ownerStepId: st().id,
                                insertIndex: idx() + 1,
                                prevStepId: null,
                                nextStepId: errArm().targetId,
                                joinTargetId: errArm().joinTargetId,
                              },
                              created,
                            )
                          }
                        />
                      </If>
                    </View>
                  </If>
                </View>
              </View>
            );
          })()}
        </If>
      </View>
    );
  };

  const renderParallelNode = (
    pAccessor: () => FlowTreeParallelNode,
    options?: { insideLoop?: boolean },
  ) => {
    const pNode = () => pAccessor();
    const isAnyTaken = () => doesItemHaveExecution(pNode());

    return (
      <View
        testID={`wf-parallel-container-${safeTestSegment(pNode().groupName)}`}
        style={{
          borderRadius: corner.item,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor:
            overlay() && isAnyTaken()
              ? alpha(colors.up, 0.38)
              : alpha(colors.info, 0.25),
          backgroundColor: alpha(colors.text, 0.015),
          paddingHorizontal: props.compact ? 8 : 10,
          paddingVertical: props.compact ? 7 : 8,
          gap: 6,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="layers" size={13} tint={colors.info} />
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.text }}>
            {L(
              `Parallel · ${pNode().groupName}`,
              `并行执行 · ${pNode().groupName}`,
            )}
          </Text>
          <Badge
            size="sm"
            variant="info"
            label={
              pNode().steps.length === 1
                ? L("1 step", "1 个步骤")
                : L(`${pNode().steps.length} steps`, `${pNode().steps.length} 个步骤`)
            }
          />
          <View style={{ flex: 1 }} />
          <If when={!props.readOnly}>
            <StepInsertPicker
              compactTrigger
              insertIndex={pNode().subtreeMaxIndex + 1}
              doc={props.doc}
              tools={props.tools}
              workflows={props.workflows}
              anchorStepId={pNode().steps[0]?.step.id}
              testIDOverride={`wf-insert-parallel-${safeTestSegment(pNode().groupName)}`}
              triggerLabel={L("Add step to parallel group", "添加步骤到此并行组")}
              onInsert={(_i, created) =>
                handleContextInsert(
                  {
                    kind: "parallel_group",
                    groupName: pNode().groupName,
                    insertIndex: pNode().subtreeMaxIndex + 1,
                  },
                  created,
                )
              }
            />
          </If>
        </View>

        <View style={{ flexDirection: "row", alignItems: "stretch", paddingLeft: 4 }}>
          <View
            style={{
              width: 2,
              borderRadius: 1,
              backgroundColor:
                overlay() && isAnyTaken()
                  ? alpha(colors.up, 0.55)
                  : alpha(colors.info, 0.35),
              marginRight: Math.max(8, indentPx() - 6),
            }}
          />
          <View style={{ flex: 1, minWidth: 0, gap: 6 }}>
            <Each of={pNode().steps} key={(s) => s.key}>
              {(member) =>
                renderStepNode(member, {
                  insideParallel: true,
                  insideLoop: options?.insideLoop,
                })
              }
            </Each>
          </View>
        </View>
      </View>
    );
  };

  const renderLoopNode = (lAccessor: () => FlowTreeLoopNode) => {
    const lNode = () => lAccessor();
    const isLoopActive = () => doesItemHaveExecution(lNode());

    return (
      <View
        testID={`wf-loop-container-${lNode().headerStepId}`}
        style={{
          borderRadius: corner.item,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor:
            overlay() && isLoopActive()
              ? alpha(colors.up, 0.42)
              : alpha(colors.info, 0.28),
          backgroundColor: alpha(colors.text, 0.018),
          paddingHorizontal: props.compact ? 8 : 10,
          paddingVertical: props.compact ? 7 : 9,
          gap: 7,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <Icon name="refresh" size={13} tint={colors.info} />
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.text }}>
            {L("Loop", "循环块")}
          </Text>
          <If when={Boolean(lNode().budget)}>
            <LoopBudgetBanner
              testID={`wf-loop-budget-${lNode().budget!.stepId}`}
              labelEn={lNode().budget!.labelEn}
              labelZh={lNode().budget!.labelZh}
              active={isLoopActive()}
            />
          </If>
        </View>

        <View style={{ flexDirection: "row", alignItems: "stretch", paddingLeft: 4 }}>
          <View
            style={{
              width: 2,
              borderRadius: 1,
              backgroundColor:
                overlay() && isLoopActive()
                  ? alpha(colors.up, 0.55)
                  : alpha(colors.info, 0.35),
              marginRight: Math.max(8, indentPx() - 6),
            }}
          />
          <View style={{ flex: 1, minWidth: 0, gap: 6 }}>
            {renderItemList(() => lNode().children, { insideLoop: true })}
          </View>
        </View>
      </View>
    );
  };

  const renderItemList = (
    itemsAccessor: () => readonly FlowTreeItem[],
    ctxOpts?: {
      insideLoop?: boolean;
      isRootSpine?: boolean;
      armOwner?: () => {
        armKind: "branch" | "error";
        ownerStepId: string;
        caseKeys?: string[];
        joinTargetId: string | null;
      };
    },
  ) => (
    <Each of={itemsAccessor()} key={(it) => it.key}>
      {(itemAccessor, posAccessor) => {
        const mountedKind = itemAccessor().kind;

        const firstStepIdOf = (it: FlowTreeItem): string | null => {
          if (it.kind === "step") return it.step.id;
          if (it.kind === "parallel") return it.steps[0]?.step.id ?? null;
          return it.headerStepId || null;
        };

        const tailAnchorIdOf = (it: FlowTreeItem): string => {
          if (it.kind === "step") return it.step.id;
          if (it.kind === "parallel") {
            return it.steps[it.steps.length - 1]?.step.id ?? "";
          }
          return it.tailStepId;
        };

        const renderBody = () => {
          if (mountedKind === "parallel") {
            return renderParallelNode(
              () => itemAccessor() as FlowTreeParallelNode,
              { insideLoop: ctxOpts?.insideLoop },
            );
          }
          if (mountedKind === "loop") {
            return renderLoopNode(() => itemAccessor() as FlowTreeLoopNode);
          }
          return renderStepNode(() => itemAccessor() as FlowTreeStepNode, {
            insideLoop: ctxOpts?.insideLoop,
          });
        };

        return (
          <View style={{ gap: ctxOpts?.isRootSpine ? 0 : 4 }}>
            {renderBody()}

            {/* Main Spine Insertion Slots */}
            <If when={Boolean(ctxOpts?.isRootSpine)}>
              {(() => {
                const slotCtx = (): FlowInsertContext => {
                  const list = itemsAccessor();
                  const isLast = posAccessor() === list.length - 1;
                  const nextItem = !isLast ? list[posAccessor() + 1] : undefined;
                  return {
                    kind: "spine",
                    insertIndex: isLast
                      ? props.doc.steps.length
                      : itemAccessor().subtreeMaxIndex + 1,
                    prevSubtreeStepIds: collectSubtreeStepIds(itemAccessor()),
                    nextSpineStepId: nextItem ? firstStepIdOf(nextItem) : null,
                  };
                };
                return (
                  <FlowInsertionSlot
                    slotTestID={`wf-drop-slot-root-${posAccessor() + 1}`}
                    insertIndex={
                      posAccessor() === itemsAccessor().length - 1
                        ? props.doc.steps.length
                        : itemAccessor().subtreeMaxIndex + 1
                    }
                    variant={posAccessor() === itemsAccessor().length - 1 ? "end" : "between"}
                    readOnly={props.readOnly}
                    compact={props.compact}
                    taken={Boolean(
                      overlay() &&
                        (posAccessor() === itemsAccessor().length - 1
                          ? overlay()!.takenToOutput && doesItemHaveExecution(itemAccessor())
                          : doesItemHaveExecution(itemAccessor())),
                    )}
                    doc={props.doc}
                    tools={props.tools}
                    workflows={props.workflows}
                    anchorStepId={tailAnchorIdOf(itemAccessor())}
                    onInsert={(_idx, created) => handleContextInsert(slotCtx(), created)}
                    canDropStep={(payload) => canDropToContext(payload, slotCtx())}
                    onDropStep={(payload) => handleDropToContext(payload, slotCtx())}
                  />
                );
              })()}
            </If>

            {/* Arm Sequence Insertion Slots (inside branch / on_error sub-blocks) */}
            <If when={Boolean(ctxOpts?.armOwner && itemAccessor().kind === "step")}>
              {(() => {
                const armOwner = ctxOpts!.armOwner!;
                return renderArmSequenceInsertBar(
                  () => itemAccessor().subtreeMaxIndex + 1,
                  () => {
                    const list = itemsAccessor();
                    const curIdx = posAccessor();
                    const nextIt = curIdx + 1 < list.length ? list[curIdx + 1] : undefined;
                    const ownerInfo = armOwner();
                    return {
                      kind: "arm_sequence",
                      armKind: ownerInfo.armKind,
                      ownerStepId: ownerInfo.ownerStepId,
                      caseKeys: ownerInfo.caseKeys,
                      insertIndex: itemAccessor().subtreeMaxIndex + 1,
                      prevStepId: tailAnchorIdOf(itemAccessor()),
                      nextStepId: nextIt ? firstStepIdOf(nextIt) : null,
                      joinTargetId: ownerInfo.joinTargetId,
                    };
                  },
                  () => tailAnchorIdOf(itemAccessor()),
                  () => {
                    const ownerInfo = armOwner();
                    const seg = ownerInfo.caseKeys?.[0]
                      ? safeTestSegment(ownerInfo.caseKeys[0])
                      : ownerInfo.armKind;
                    return `wf-insert-${ownerInfo.armKind}-after-${tailAnchorIdOf(itemAccessor())}-${seg}`;
                  },
                  () => posAccessor() === itemsAccessor().length - 1,
                  () => {
                    const ownerInfo = armOwner();
                    if (ownerInfo.armKind === "error") {
                      return L("Add fallback step", "追加异常步骤");
                    }
                    const label = ownerInfo.caseKeys?.length
                      ? formatCaseKeysJoined(ownerInfo.caseKeys)
                      : "branch";
                    return L(`Add step in ${label}`, `追加到 ${label} 末尾`);
                  },
                );
              })()}
            </If>
          </View>
        );
      }}
    </Each>
  );

  const singlePromptExec = () =>
    overlay()?.latestByStepId.get("main") ??
    props.liveRunDetail?.steps?.[0] ??
    null;
  const singlePromptChildRuns = () =>
    overlay()?.childRunsByStepId.get("main") ??
    props.liveRunDetail?.child_runs ??
    [];
  const isSinglePromptExpanded = () =>
    Boolean(props.readOnly && props.expandedStepIds?.includes("main"));

  const renderPipeline = () => (
    <View
      style={{
        padding: props.compact ? 12 : 16,
        gap: 0,
      }}
    >
      {/* Clickable Workflow Header Strip (authoring mode) to select `{ kind: "workflow" }` */}
      <If when={!props.readOnly}>
        <View
          role="button"
          testID="wf-flow-header"
          accessibilityLabel={L("Workflow settings", "工作流概览设置")}
          accessibilityState={{ selected: isTargetSelected("workflow") }}
          onPress={() => props.onSelectTarget?.({ kind: "workflow" })}
          hoverStyle={
            isTargetSelected("workflow")
              ? undefined
              : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
          }
          activeStyle={
            reduceMotion()
              ? {
                  backgroundColor: isTargetSelected("workflow")
                    ? tints.info
                    : alpha(colors.text, fill.ghostPress / 2),
                }
              : {
                  backgroundColor: isTargetSelected("workflow")
                    ? tints.info
                    : alpha(colors.text, fill.ghostPress / 2),
                  transform: [{ scale: press.row }],
                }
          }
          focusStyle={focusRing()}
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            marginBottom: 10,
            paddingHorizontal: 10,
            paddingVertical: 7,
            borderRadius: corner.control,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: isTargetSelected("workflow")
              ? alpha(colors.info, 0.45)
              : "transparent",
            backgroundColor: isTargetSelected("workflow")
              ? tints.info
              : alpha(colors.text, 0.025),
            transitionProperty: reduceMotion()
              ? "background-color, border-color"
              : "background-color, border-color, transform",
            transitionDuration: duration.press,
            transitionTimingFunction: reduceMotion()
              ? "ease-out"
              : springTiming(spring.press),
          }}
        >
          <Icon name="workflow" size={14} tint={colors.muted} />
          <Text
            style={{
              flex: 1,
              fontSize: 13,
              fontWeight: "600",
              color: colors.text,
              numberOfLines: 1,
            }}
          >
            {props.doc.title?.trim() || props.doc.name}
          </Text>
          <If when={Boolean(props.doc.title?.trim())}>
            <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
              {props.doc.name}
            </Text>
          </If>
          <Badge
            size="sm"
            variant="neutral"
            label={
              props.doc.is_single_prompt
                ? L("Single prompt", "单步模式")
                : L(`${props.doc.steps.length} steps`, `${props.doc.steps.length} 步`)
            }
          />
        </View>
      </If>

      {/* 1. Start Node */}
      <View
        ref={(r) => {
          if (r) rowRefs.set("start", r);
          else rowRefs.delete("start");
        }}
        style={{ flexDirection: "row", alignItems: "stretch" }}
      >
        <StartNode
          doc={props.doc}
          selected={!props.readOnly && isTargetSelected("start")}
          readOnly={props.readOnly}
          compact={props.compact}
          liveRunDetail={props.liveRunDetail}
          onSelect={() => props.onSelectTarget?.({ kind: "start" })}
        />
      </View>

      {/* 2. Single-Prompt Mode OR Structured Indentation Flow Tree */}
      <If
        when={Boolean(props.doc.is_single_prompt)}
        else={
          <If
            when={props.doc.steps.length > 0}
            else={
              <FlowInsertionSlot
                slotTestID="wf-drop-slot-root-0"
                insertIndex={0}
                variant="empty"
                readOnly={props.readOnly}
                compact={props.compact}
                doc={props.doc}
                tools={props.tools}
                workflows={props.workflows}
                onInsert={(idx, created) =>
                  handleContextInsert({ kind: "spine", insertIndex: idx }, created)
                }
              />
            }
          >
            <>
              {renderRecoveryMarkers(unmatchedRecoveryEvents())}
              <FlowInsertionSlot
                slotTestID="wf-drop-slot-root-0"
                insertIndex={0}
                variant="between"
                readOnly={props.readOnly}
                compact={props.compact}
                taken={Boolean(
                  overlay() &&
                    props.doc.steps[0] &&
                    overlay()!.executedStepIds.has(props.doc.steps[0].id),
                )}
                doc={props.doc}
                tools={props.tools}
                workflows={props.workflows}
                onInsert={(idx, created) =>
                  handleContextInsert(
                    {
                      kind: "spine",
                      insertIndex: idx,
                      nextSpineStepId: props.doc.steps[0]?.id ?? null,
                    },
                    created,
                  )
                }
                canDropStep={(payload) =>
                  canDropToContext(payload, {
                    kind: "spine",
                    insertIndex: 0,
                    nextSpineStepId: props.doc.steps[0]?.id ?? null,
                  })
                }
                onDropStep={(payload) =>
                  handleDropToContext(payload, {
                    kind: "spine",
                    insertIndex: 0,
                    nextSpineStepId: props.doc.steps[0]?.id ?? null,
                  })
                }
              />
              {renderItemList(() => flowTree().items, { isRootSpine: true })}
            </>
          </If>
        }
      >
        <View style={{ paddingVertical: 8, gap: 6 }}>
          {renderRecoveryMarkers(props.liveRunDetail?.run.recovery_events ?? [])}
          <If
            when={!props.readOnly}
            else={
              <View
                style={{
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: colors.surface,
                  overflow: "hidden",
                }}
              >
                <View
                  role="button"
                  testID="wf-step-node-main"
                  accessibilityLabel={props.doc.title?.trim() || props.doc.name || "main"}
                  accessibilityState={{ expanded: isSinglePromptExpanded() }}
                  onPress={() => props.onToggleExpandStep?.("main")}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                  activeStyle={
                    reduceMotion()
                      ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                      : {
                          backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                          transform: [{ scale: press.row }],
                        }
                  }
                  focusVisibleStyle={focusRing()}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 12,
                    paddingVertical: 10,
                    transitionProperty: reduceMotion()
                      ? "background-color"
                      : "background-color, transform",
                    transitionDuration: duration.press,
                    transitionTimingFunction: reduceMotion()
                      ? "ease-out"
                      : springTiming(spring.press),
                  }}
                >
                  <Icon name="bot" size={14} tint={colors.muted} />
                  <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                    {props.doc.title?.trim() || L("Single prompt", "单步提示词")}
                  </Text>
                  <Badge size="sm" variant="neutral" label={stepTypeLabel("llm")} />
                  <View style={{ flex: 1 }} />
                  <If when={Boolean(singlePromptExec())}>
                    <Indicator status={stepIndicatorStatus(singlePromptExec()!.status)} />
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {formatDuration(singlePromptExec()!.latency_ms)}
                    </Text>
                  </If>
                  <View
                    style={{
                      transform: [{ rotate: isSinglePromptExpanded() ? "90deg" : "0deg" }],
                      transitionProperty: reduceMotion() ? "none" : "transform",
                      transitionDuration: reduceMotion() ? 0 : duration.settle,
                      transitionTimingFunction: reduceMotion()
                        ? "ease-out"
                        : springTiming(spring.control),
                    }}
                  >
                    <Icon name="chevron" size={13} tint={colors.faint} />
                  </View>
                </View>
                <If when={isSinglePromptExpanded()}>
                  {props.renderExpandedStepDetail ? (
                    props.renderExpandedStepDetail(
                      "main",
                      singlePromptExec,
                      singlePromptChildRuns,
                    )
                  ) : (
                    <DefaultExpandedStepDetail
                      execRecord={singlePromptExec()}
                      childRuns={singlePromptChildRuns()}
                    />
                  )}
                </If>
              </View>
            }
          >
            <SinglePromptCard
              doc={props.doc}
              onChangePrompt={props.onChangeSinglePrompt}
              onConvertToMultiStep={props.onConvertToMultiStep}
            />
          </If>
        </View>
      </If>

      {/* 3. Output Node */}
      <View
        ref={(r) => {
          if (r) rowRefs.set("output", r);
          else rowRefs.delete("output");
        }}
        style={{ flexDirection: "row", alignItems: "stretch" }}
      >
        <OutputNode
          doc={props.doc}
          selected={!props.readOnly && isTargetSelected("output")}
          readOnly={props.readOnly}
          compact={props.compact}
          liveRunDetail={props.liveRunDetail}
          onSelect={() => props.onSelectTarget?.({ kind: "output" })}
        />
      </View>

      <If when={!props.readOnly}>
        <View
          testID="wf-flow-empty-space"
          focusable={false}
          onPress={() => props.onSelectTarget?.({ kind: "workflow" })}
          style={{ minHeight: 28, flexGrow: 1 }}
        />
      </If>
    </View>
  );

  // Reference isRunActive in case debug telemetry inspects it cleanly
  void isRunActive;

  return (
    <If when={!props.readOnly} else={renderPipeline()}>
      <Scroll style={{ flex: 1 }}>{renderPipeline()}</Scroll>
    </If>
  );
}
