import { effectiveBranchCases } from "../workflow-builder/helpers/branchHelpers";
import type {
  RunDetail,
  RunRecord,
  StepDefinition,
  StepExecutionRecord,
} from "../../store/types";
import type {
  CreatedStepsPayload,
  FlowEdge,
  FlowGeometry,
  FlowStepGeometry,
  LiveFlowOverlay,
  LoopAnnotation,
  ParallelGroupSpan,
  ParallelRole,
} from "./types";

const MAX_LOOP_LANES = 4;
const MAX_FORWARD_LANES = 4;

/** Resolve primary author-facing label for a step (`title` when set, falling back to `id`). */
export function stepDisplayLabel(step: Pick<StepDefinition, "id" | "title">): string {
  const title = step.title?.trim();
  return title && title.length > 0 ? title : step.id;
}

/** Generate a unique type-prefixed step ID (`llm_1`, `branch_1`, etc.) without runtime UI imports. */
export function generateTypePrefixedStepId(
  type: StepDefinition["type"],
  existingIds: readonly string[],
): string {
  const taken = new Set(existingIds);
  let idx = 1;
  while (taken.has(`${type}_${idx}`)) idx += 1;
  return `${type}_${idx}`;
}

/** Format human-readable bilingual Loop Budget copy (`max 3 rounds → summarize`). */
export function formatLoopBudgetCopy(
  maxVisits?: number | null,
  onLimit?: string | null,
  steps?: readonly Pick<StepDefinition, "id" | "title">[],
): { en: string; zh: string } {
  const rounds = typeof maxVisits === "number" && maxVisits > 0 ? Math.round(maxVisits) : null;
  const limitRaw = onLimit?.trim() || "";
  let targetEn = "";
  let targetZh = "";
  if (limitRaw) {
    if (limitRaw === "__end__") {
      targetEn = "End";
      targetZh = "结束";
    } else {
      const targetStep = steps?.find((s) => s.id === limitRaw);
      const display = targetStep ? stepDisplayLabel(targetStep) : limitRaw;
      targetEn = display;
      targetZh = display;
    }
  }

  if (rounds !== null && limitRaw) {
    return {
      en: `max ${rounds} ${rounds === 1 ? "round" : "rounds"} → ${targetEn}`,
      zh: `最多 ${rounds} 轮，超出后转到 ${targetZh}`,
    };
  }
  if (rounds !== null) {
    return {
      en: `max ${rounds} ${rounds === 1 ? "round" : "rounds"}`,
      zh: `最多 ${rounds} 轮`,
    };
  }
  return {
    en: `on limit → ${targetEn || "?"}`,
    zh: `超限后转到 ${targetZh || "?"}`,
  };
}

/** Greedy non-overlapping lane assignment for vertical spans `[start, end]`. */
function assignIntervalLanes(
  spans: Array<{ start: number; end: number }>,
  maxLanes: number,
): { lanes: number[]; laneCount: number } {
  const indexed = spans.map((s, idx) => ({
    idx,
    start: Math.min(s.start, s.end),
    end: Math.max(s.start, s.end),
  }));
  // Shorter spans sit closer to the spine (lower lane index); longer spans wrap outside.
  indexed.sort((a, b) => a.end - a.start - (b.end - b.start) || a.start - b.start);

  const laneEnds: number[] = [];
  const lanes = new Array<number>(spans.length).fill(0);

  for (const item of indexed) {
    let chosen = -1;
    for (let l = 0; l < laneEnds.length; l += 1) {
      if (laneEnds[l] < item.start) {
        chosen = l;
        laneEnds[l] = item.end;
        break;
      }
    }
    if (chosen === -1) {
      if (laneEnds.length < maxLanes) {
        chosen = laneEnds.length;
        laneEnds.push(item.end);
      } else {
        chosen = maxLanes - 1;
        laneEnds[chosen] = Math.max(laneEnds[chosen], item.end);
      }
    }
    lanes[item.idx] = chosen;
  }

  return { lanes, laneCount: laneEnds.length };
}

/** Detect consecutive parallel group spans in step declaration order. */
export function computeParallelSpans(steps: readonly StepDefinition[]): {
  spans: ParallelGroupSpan[];
  stepToSpan: Map<number, { spanIndex: number; role: ParallelRole }>;
} {
  const spans: ParallelGroupSpan[] = [];
  const stepToSpan = new Map<number, { spanIndex: number; role: ParallelRole }>();

  let i = 0;
  while (i < steps.length) {
    const grp = steps[i].parallel?.trim();
    if (!grp) {
      i += 1;
      continue;
    }
    let end = i;
    while (end + 1 < steps.length && steps[end + 1].parallel?.trim() === grp) {
      end += 1;
    }
    const spanIndex = spans.length;
    const stepIds = steps.slice(i, end + 1).map((s) => s.id);
    spans.push({
      id: `parallel:${i}:${grp}`,
      group: grp,
      startIndex: i,
      endIndex: end,
      stepIds,
    });
    for (let k = i; k <= end; k += 1) {
      const role: ParallelRole =
        i === end ? "single" : k === i ? "start" : k === end ? "end" : "middle";
      stepToSpan.set(k, { spanIndex, role });
    }
    i = end + 1;
  }

  return { spans, stepToSpan };
}

/**
 * Compute deterministic flow rail topology (branch connectors, loop return tracks + loop budgets,
 * parallel group brackets, fan-out markers, and terminal/output connections) for a step list.
 */
export function computeFlowGeometry(steps: readonly StepDefinition[]): FlowGeometry {
  const indexById = new Map<string, number>();
  steps.forEach((s, idx) => {
    if (!indexById.has(s.id)) {
      indexById.set(s.id, idx);
    }
  });

  const { spans: parallelSpans, stepToSpan } = computeParallelSpans(steps);

  const rawForwardEdges: FlowEdge[] = [];
  const rawLoopEdges: FlowEdge[] = [];
  const outgoingByStep = new Map<number, FlowEdge[]>();
  const loopTargetIndices = new Set<number>();
  const fallsThroughFlags = new Array<boolean>(steps.length).fill(false);
  const incomingFallthroughFlags = new Array<boolean>(steps.length).fill(false);
  const connectsToOutputFlags = new Array<boolean>(steps.length).fill(false);

  const pushEdge = (edge: FlowEdge) => {
    const list = outgoingByStep.get(edge.fromIndex) ?? [];
    list.push(edge);
    outgoingByStep.set(edge.fromIndex, list);

    if (edge.isBackEdge) {
      rawLoopEdges.push(edge);
      if (typeof edge.toIndex === "number") {
        loopTargetIndices.add(edge.toIndex);
      }
    } else if (
      edge.toIndex === "output" ||
      (typeof edge.toIndex === "number" &&
        (edge.toIndex > edge.fromIndex + 1 ||
          (edge.kind === "branch" && edge.toIndex > edge.fromIndex)))
    ) {
      rawForwardEdges.push(edge);
    }
  };

  steps.forEach((step, idx) => {
    const isAction = step.type !== "branch" && step.type !== "end";
    const spanInfo = stepToSpan.get(idx);
    const inParallel = Boolean(spanInfo);
    const isParallelMiddle =
      spanInfo?.role === "start" || spanInfo?.role === "middle";

    // 1. Explicit branch cases / rules
    if (step.type === "branch") {
      const entries = Object.entries(effectiveBranchCases(step));
      entries.forEach(([caseKey, rawTarget]) => {
        const target = rawTarget?.trim();
        if (!target) return;
        if (target === "__end__") {
          connectsToOutputFlags[idx] = true;
          pushEdge({
            id: `edge:${step.id}:case:${caseKey}->output`,
            kind: "branch",
            fromIndex: idx,
            toIndex: "output",
            fromStepId: step.id,
            toStepId: "__end__",
            label: caseKey,
            lane: 0,
            isBackEdge: false,
          });
          return;
        }
        const targetIdx = indexById.get(target);
        if (targetIdx === undefined) return;
        const isBackEdge = targetIdx <= idx;
        pushEdge({
          id: `edge:${step.id}:case:${caseKey}->${target}`,
          kind: isBackEdge ? "loop" : "branch",
          fromIndex: idx,
          toIndex: targetIdx,
          fromStepId: step.id,
          toStepId: target,
          label: caseKey,
          lane: 0,
          isBackEdge,
        });
      });
    }

    // 2. Explicit `next` jump on Action step
    const nextTarget = isAction ? step.next?.trim() || "" : "";
    if (nextTarget) {
      if (nextTarget === "__end__") {
        connectsToOutputFlags[idx] = true;
        pushEdge({
          id: `edge:${step.id}:next->output`,
          kind: "next",
          fromIndex: idx,
          toIndex: "output",
          fromStepId: step.id,
          toStepId: "__end__",
          lane: 0,
          isBackEdge: false,
        });
      } else {
        const targetIdx = indexById.get(nextTarget);
        if (targetIdx !== undefined) {
          const isBackEdge = targetIdx <= idx;
          pushEdge({
            id: `edge:${step.id}:next->${nextTarget}`,
            kind: isBackEdge ? "loop" : "next",
            fromIndex: idx,
            toIndex: targetIdx,
            fromStepId: step.id,
            toStepId: nextTarget,
            lane: 0,
            isBackEdge,
          });
        }
      }
    }

    // 3. Implicit sequential fallthrough
    const isExplicitTerminal = step.type === "end" || Boolean(step.terminal) || nextTarget === "__end__";
    if (isExplicitTerminal) {
      connectsToOutputFlags[idx] = true;
    }

    if (isAction && !step.terminal && !nextTarget) {
      if (idx + 1 < steps.length) {
        fallsThroughFlags[idx] = true;
        if (!isParallelMiddle) {
          incomingFallthroughFlags[idx + 1] = true;
        } else {
          // Inside a parallel group, members share the group bracket & parallel execution entry.
          incomingFallthroughFlags[idx + 1] = true;
        }
      } else if (!inParallel || spanInfo?.role === "end" || spanInfo?.role === "single") {
        connectsToOutputFlags[idx] = true;
      }
    }

    // 4. Error & Loop-limit fallback routes
    const onError = isAction ? step.on_error?.trim() || "" : "";
    if (onError) {
      if (onError === "__end__") {
        connectsToOutputFlags[idx] = true;
        pushEdge({
          id: `edge:${step.id}:error->output`,
          kind: "error",
          fromIndex: idx,
          toIndex: "output",
          fromStepId: step.id,
          toStepId: "__end__",
          label: "on_error",
          lane: 0,
          isBackEdge: false,
        });
      } else {
        const targetIdx = indexById.get(onError);
        if (targetIdx !== undefined) {
          const isBackEdge = targetIdx <= idx;
          pushEdge({
            id: `edge:${step.id}:error->${onError}`,
            kind: isBackEdge ? "loop" : "error",
            fromIndex: idx,
            toIndex: targetIdx,
            fromStepId: step.id,
            toStepId: onError,
            label: "on_error",
            lane: 0,
            isBackEdge,
          });
        }
      }
    }

    const onLimit = step.on_limit?.trim() || "";
    if (onLimit && !isParallelMiddle) {
      if (onLimit === "__end__") {
        connectsToOutputFlags[idx] = true;
        pushEdge({
          id: `edge:${step.id}:limit->output`,
          kind: "limit",
          fromIndex: idx,
          toIndex: "output",
          fromStepId: step.id,
          toStepId: "__end__",
          label: "on_limit",
          lane: 0,
          isBackEdge: false,
        });
      } else {
        const targetIdx = indexById.get(onLimit);
        if (targetIdx !== undefined && targetIdx !== idx + 1) {
          const isBackEdge = targetIdx <= idx;
          pushEdge({
            id: `edge:${step.id}:limit->${onLimit}`,
            kind: isBackEdge ? "loop" : "limit",
            fromIndex: idx,
            toIndex: targetIdx,
            fromStepId: step.id,
            toStepId: onLimit,
            label: "on_limit",
            lane: 0,
            isBackEdge,
          });
        }
      }
    }
  });

  if (steps.length > 0) {
    incomingFallthroughFlags[0] = true;
  }

  // Assign lanes for loop back-edges
  const loopLaneRes = assignIntervalLanes(
    rawLoopEdges.map((e) => ({
      start: typeof e.toIndex === "number" ? e.toIndex : 0,
      end: e.fromIndex,
    })),
    MAX_LOOP_LANES,
  );
  const loopEdges: FlowEdge[] = rawLoopEdges.map((e, i) => ({
    ...e,
    lane: loopLaneRes.lanes[i] ?? 0,
  }));

  // Assign lanes for forward jumps / branch arcs
  const outputBoundary = Math.max(steps.length, 1);
  const forwardLaneRes = assignIntervalLanes(
    rawForwardEdges.map((e) => ({
      start: e.fromIndex,
      end: e.toIndex === "output" ? outputBoundary : e.toIndex,
    })),
    MAX_FORWARD_LANES,
  );
  const forwardEdges: FlowEdge[] = rawForwardEdges.map((e, i) => ({
    ...e,
    lane: forwardLaneRes.lanes[i] ?? 0,
  }));

  // Update lane numbers inside outgoingByStep for consistent lookup
  const laneById = new Map<string, number>();
  for (const e of [...loopEdges, ...forwardEdges]) {
    laneById.set(e.id, e.lane);
  }
  for (const list of outgoingByStep.values()) {
    for (const e of list) {
      const assigned = laneById.get(e.id);
      if (assigned !== undefined) e.lane = assigned;
    }
  }

  // Resolve Loop Budget annotations for each loop back-edge
  const loopAnnotations: LoopAnnotation[] = loopEdges.map((le) => {
    const toIdx = typeof le.toIndex === "number" ? le.toIndex : 0;
    const fromIdx = le.fromIndex;
    let budgetStep: StepDefinition | undefined;
    if (typeof steps[toIdx]?.max_visits === "number" || steps[toIdx]?.on_limit?.trim()) {
      budgetStep = steps[toIdx];
    } else if (typeof steps[fromIdx]?.max_visits === "number" || steps[fromIdx]?.on_limit?.trim()) {
      budgetStep = steps[fromIdx];
    } else {
      for (let k = toIdx; k <= fromIdx; k += 1) {
        if (typeof steps[k]?.max_visits === "number" || steps[k]?.on_limit?.trim()) {
          budgetStep = steps[k];
          break;
        }
      }
    }
    const maxVisits =
      typeof budgetStep?.max_visits === "number" && budgetStep.max_visits > 0
        ? budgetStep.max_visits
        : undefined;
    const onLimit = budgetStep?.on_limit?.trim() || undefined;
    const copy =
      maxVisits !== undefined || onLimit !== undefined
        ? formatLoopBudgetCopy(maxVisits, onLimit, steps)
        : {
            en: `loop → ${stepDisplayLabel(steps[toIdx] ?? { id: le.toStepId })}`,
            zh: `循环返回 ${stepDisplayLabel(steps[toIdx] ?? { id: le.toStepId })}`,
          };
    return {
      loopEdgeId: le.id,
      fromStepId: le.fromStepId,
      toStepId: le.toStepId,
      fromIndex: fromIdx,
      toIndex: toIdx,
      budgetStepId: budgetStep?.id,
      maxVisits,
      onLimit,
      labelEn: copy.en,
      labelZh: copy.zh,
    };
  });

  const nodes: FlowStepGeometry[] = steps.map((step, idx) => {
    const span = stepToSpan.get(idx);
    const hasOwnBudget =
      (typeof step.max_visits === "number" && step.max_visits > 0) ||
      Boolean(step.on_limit?.trim());
    const budgetCopy = hasOwnBudget
      ? formatLoopBudgetCopy(step.max_visits, step.on_limit, steps)
      : null;

    return {
      step,
      index: idx,
      displayLabel: stepDisplayLabel(step),
      parallelGroup: span ? parallelSpans[span.spanIndex].group : null,
      parallelSpanIndex: span ? span.spanIndex : null,
      parallelRole: span ? span.role : null,
      isFanOut: Boolean(step.foreach && step.foreach.trim()),
      fanOutConcurrency:
        typeof step.concurrency === "number" && step.concurrency > 1 ? step.concurrency : null,
      isTerminal:
        step.type === "end" || Boolean(step.terminal) || step.next?.trim() === "__end__",
      isLoopEntry: loopTargetIndices.has(idx),
      loopBudget: budgetCopy
        ? {
            maxVisits:
              typeof step.max_visits === "number" && step.max_visits > 0
                ? step.max_visits
                : undefined,
            onLimit: step.on_limit?.trim() || undefined,
            labelEn: budgetCopy.en,
            labelZh: budgetCopy.zh,
          }
        : null,
      fallsThroughToNext: fallsThroughFlags[idx],
      hasIncomingFallthrough: incomingFallthroughFlags[idx],
      connectsToOutput: connectsToOutputFlags[idx],
      outgoingEdges: outgoingByStep.get(idx) ?? [],
    };
  });

  const allEdges = [...forwardEdges, ...loopEdges];
  const anyConnectsToOutput =
    steps.length === 0 || connectsToOutputFlags.some(Boolean);

  return {
    nodes,
    edges: allEdges,
    forwardEdges,
    loopEdges,
    parallelSpans,
    loopAnnotations,
    forwardLaneCount: forwardLaneRes.laneCount,
    loopLaneCount: loopLaneRes.laneCount,
    hasParallelBracket: parallelSpans.length > 0,
    anyConnectsToOutput,
  };
}

/**
 * Match `liveRunDetail.child_runs` (full call tree) to each workflow step using
 * `ToolCallTrace.child_trace_id` first, then direct `parent_trace_id` + workflow name fallback.
 */
export function matchChildRunsByStep(
  docSteps: readonly StepDefinition[],
  execByStepId: Map<string, StepExecutionRecord[]>,
  liveRunDetail: RunDetail,
): Map<string, RunRecord[]> {
  const result = new Map<string, RunRecord[]>();
  const childRuns = liveRunDetail.child_runs ?? [];
  if (childRuns.length === 0) return result;

  const byTraceId = new Map<string, RunRecord>();
  const childrenByParent = new Map<string, RunRecord[]>();
  for (const r of childRuns) {
    byTraceId.set(r.trace_id, r);
    const parentId = r.parent_trace_id ?? "";
    if (parentId) {
      const list = childrenByParent.get(parentId) ?? [];
      list.push(r);
      childrenByParent.set(parentId, list);
    }
  }

  const expandSubtree = (rootIds: string[]): RunRecord[] => {
    const out: RunRecord[] = [];
    const visited = new Set<string>();
    const queue = [...rootIds];
    while (queue.length > 0) {
      const cid = queue.shift()!;
      if (visited.has(cid)) continue;
      visited.add(cid);
      const rec = byTraceId.get(cid);
      if (rec) out.push(rec);
      const nested = childrenByParent.get(cid) ?? [];
      for (const n of nested) {
        if (!visited.has(n.trace_id)) queue.push(n.trace_id);
      }
    }
    return out;
  };

  const claimedRootIds = new Set<string>();

  // Pass 1: Explicit `child_trace_id` links from ToolCallTrace records
  for (const step of docSteps) {
    const recs = execByStepId.get(step.id) ?? [];
    const rootIds: string[] = [];
    for (const rec of recs) {
      for (const tc of rec.tool_calls ?? []) {
        if (tc.child_trace_id && byTraceId.has(tc.child_trace_id)) {
          rootIds.push(tc.child_trace_id);
          claimedRootIds.add(tc.child_trace_id);
        }
      }
    }
    if (rootIds.length > 0) {
      result.set(step.id, expandSubtree(rootIds));
    }
  }

  // Pass 2: Fallback direct-child match for Workflow Steps whose tool call trace hasn't finalized
  const directChildren = childrenByParent.get(liveRunDetail.run.trace_id) ?? [];
  for (const step of docSteps) {
    if (step.type !== "workflow" || result.has(step.id)) continue;
    const candidateWorkflows = new Set<string>();
    if (step.workflow?.trim()) candidateWorkflows.add(step.workflow.trim());
    for (const val of Object.values(step.cases ?? {})) {
      if (val?.trim()) candidateWorkflows.add(val.trim());
    }
    const matchedIds: string[] = [];
    for (const child of directChildren) {
      if (claimedRootIds.has(child.trace_id)) continue;
      if (candidateWorkflows.has(child.workflow_name)) {
        matchedIds.push(child.trace_id);
        claimedRootIds.add(child.trace_id);
      }
    }
    if (matchedIds.length > 0) {
      result.set(step.id, expandSubtree(matchedIds));
    }
  }

  return result;
}

/** Build live execution overlay state (step statuses, taken edges, and matched child runs). */
export function computeLiveFlowOverlay(
  docSteps: readonly StepDefinition[],
  liveRunDetail?: RunDetail | null,
): LiveFlowOverlay | null {
  if (!liveRunDetail) return null;

  const sortedExecs = [...(liveRunDetail.steps ?? [])].sort(
    (a, b) => a.step_index - b.step_index,
  );
  const execByStepId = new Map<string, StepExecutionRecord[]>();
  const latestByStepId = new Map<string, StepExecutionRecord>();
  const executedStepIds = new Set<string>();

  for (const rec of sortedExecs) {
    const list = execByStepId.get(rec.step_id) ?? [];
    list.push(rec);
    execByStepId.set(rec.step_id, list);
    latestByStepId.set(rec.step_id, rec);
    executedStepIds.add(rec.step_id);
  }

  const takenEdgeKeys = new Set<string>();
  for (let i = 0; i < sortedExecs.length; i += 1) {
    const cur = sortedExecs[i];
    if (cur.branch_decision?.target_step_id) {
      const tgt = cur.branch_decision.target_step_id;
      takenEdgeKeys.add(`${cur.step_id}->${tgt}`);
      takenEdgeKeys.add(`${cur.step_id}:${cur.branch_decision.matched_case}->${tgt}`);
    }
    if (i + 1 < sortedExecs.length) {
      const next = sortedExecs[i + 1];
      takenEdgeKeys.add(`${cur.step_id}->${next.step_id}`);
    }
  }

  const takenToOutput =
    liveRunDetail.run.status === "completed" && sortedExecs.length > 0;

  const childRunsByStepId = matchChildRunsByStep(
    docSteps,
    execByStepId,
    liveRunDetail,
  );

  return {
    execByStepId,
    latestByStepId,
    executedStepIds,
    takenEdgeKeys,
    takenToOutput,
    childRunsByStepId,
  };
}

/** Check if an edge was traversed during `liveRunDetail`. */
export function isFlowEdgeTaken(edge: FlowEdge, overlay: LiveFlowOverlay | null): boolean {
  if (!overlay) return false;
  if (edge.toIndex === "output") {
    return (
      overlay.takenToOutput &&
      overlay.executedStepIds.has(edge.fromStepId) &&
      (edge.kind !== "branch" ||
        overlay.takenEdgeKeys.has(`${edge.fromStepId}:${edge.label ?? ""}->__end__`) ||
        overlay.takenEdgeKeys.has(`${edge.fromStepId}->__end__`))
    );
  }
  if (edge.kind === "branch" && edge.label) {
    if (overlay.takenEdgeKeys.has(`${edge.fromStepId}:${edge.label}->${edge.toStepId}`)) {
      return true;
    }
  }
  return overlay.takenEdgeKeys.has(`${edge.fromStepId}->${edge.toStepId}`);
}

/**
 * Pure vertical drag-and-drop drop-target solver using measured row heights.
 * Returns the clamped destination index `0 .. stepHeights.length - 1`.
 */
export function computeDropTargetIndex(
  fromIndex: number,
  deltaY: number,
  stepHeights: readonly number[],
  slotGap = 24,
): number {
  const count = stepHeights.length;
  if (count <= 1 || fromIndex < 0 || fromIndex >= count) {
    return Math.max(0, Math.min(count - 1, fromIndex));
  }
  const normalized = stepHeights.map((h) => (Number.isFinite(h) && h > 0 ? h : 56));
  const tops: number[] = [];
  let y = 0;
  for (let i = 0; i < count; i += 1) {
    tops.push(y);
    y += normalized[i] + slotGap;
  }
  const draggedCenter = tops[fromIndex] + normalized[fromIndex] / 2 + deltaY;

  let target = fromIndex;
  if (deltaY > 0) {
    for (let i = fromIndex + 1; i < count; i += 1) {
      const mid = tops[i] + normalized[i] / 2;
      if (draggedCenter > mid) target = i;
    }
  } else if (deltaY < 0) {
    for (let i = fromIndex - 1; i >= 0; i -= 1) {
      const mid = tops[i] + normalized[i] / 2;
      if (draggedCenter < mid) target = i;
    }
  }
  return target;
}

/**
 * Build the `"Loop evaluate"` common pattern payload for insertion at `insertIndex`:
 * evaluation LLM step (`max_visits: 3`, `on_limit`) + Branch step + loop back-edge
 * (plus a terminal summary step when no downstream step exists after `insertIndex`).
 */
export function createLoopEvaluatePattern(
  existingSteps: readonly StepDefinition[],
  insertIndex: number,
  labels: {
    evalTitle: string;
    branchTitle: string;
    summaryTitle: string;
  } = {
    evalTitle: "Evaluate progress",
    branchTitle: "Check if conclusive",
    summaryTitle: "Summarize findings",
  },
): CreatedStepsPayload {
  const taken = existingSteps.map((s) => s.id);
  const evalId = generateTypePrefixedStepId("llm", taken);
  taken.push(evalId);
  const branchId = generateTypePrefixedStepId("branch", taken);
  taken.push(branchId);

  // Pick loop retry target: nearest non-branch/non-end step before insertIndex (or its parallel head)
  let retryTarget = evalId;
  for (let i = Math.min(insertIndex - 1, existingSteps.length - 1); i >= 0; i -= 1) {
    const candidate = existingSteps[i];
    if (candidate.type === "branch" || candidate.type === "end") continue;
    const pGroup = candidate.parallel?.trim();
    if (pGroup) {
      let headIdx = i;
      while (headIdx > 0 && existingSteps[headIdx - 1].parallel?.trim() === pGroup) {
        headIdx -= 1;
      }
      retryTarget = existingSteps[headIdx].id;
    } else {
      retryTarget = candidate.id;
    }
    break;
  }

  // Check if an existing post-insert step can serve as a valid terminal/downstream on_limit target
  const postStep = insertIndex < existingSteps.length ? existingSteps[insertIndex] : null;
  const postInMiddleOfParallel =
    Boolean(postStep?.parallel?.trim()) &&
    insertIndex > 0 &&
    existingSteps[insertIndex - 1].parallel?.trim() === postStep?.parallel?.trim();
  const postReachesEndSafely = (() => {
    if (!postStep || postInMiddleOfParallel) return false;
    for (let k = insertIndex; k < existingSteps.length; k += 1) {
      const s = existingSteps[k];
      if (s.type === "end" || s.terminal || s.next?.trim()) return true;
      if (s.type === "branch") return true;
    }
    return false;
  })();

  if (postStep && postReachesEndSafely) {
    const targetId = postStep.id;
    return {
      steps: [
        {
          id: evalId,
          title: labels.evalTitle,
          type: "llm",
          append_context: true,
          max_visits: 3,
          on_limit: targetId,
          output_schema: {
            type: "object",
            properties: {
              satisfied: { type: "boolean" },
              next_query: { type: "string" },
            },
            required: ["satisfied"],
            additionalProperties: false,
          },
        },
        {
          id: branchId,
          title: labels.branchTitle,
          type: "branch",
          on: `{{steps.${evalId}.output.satisfied}}`,
          cases: {
            true: targetId,
            default: retryTarget,
          },
        },
      ],
      prompts: {
        [evalId]:
          "Evaluate whether accumulated context is sufficient to answer.\n- Question: {{input.question}}\n- Context:\n{{context}}",
      },
      selectId: evalId,
    };
  }

  const summaryId = generateTypePrefixedStepId("llm", taken);
  return {
    steps: [
      {
        id: evalId,
        title: labels.evalTitle,
        type: "llm",
        append_context: true,
        max_visits: 3,
        on_limit: summaryId,
        output_schema: {
          type: "object",
          properties: {
            satisfied: { type: "boolean" },
            next_query: { type: "string" },
          },
          required: ["satisfied"],
          additionalProperties: false,
        },
      },
      {
        id: branchId,
        title: labels.branchTitle,
        type: "branch",
        on: `{{steps.${evalId}.output.satisfied}}`,
        cases: {
          true: summaryId,
          default: retryTarget,
        },
      },
      {
        id: summaryId,
        title: labels.summaryTitle,
        type: "llm",
        terminal: true,
      },
    ],
    prompts: {
      [evalId]:
        "Evaluate whether accumulated context is sufficient to answer.\n- Question: {{input.question}}\n- Context:\n{{context}}",
      [summaryId]:
        "Synthesize a clear final conclusion from all gathered context (note any gaps if loop budget was reached).\n- Question: {{input.question}}\n- Loop budget exhausted: {{state.loop_budget_exhausted?}}\n{{context}}",
    },
    selectId: evalId,
  };
}
