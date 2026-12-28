import type { StepDefinition } from "../../store/types";

export type FlowSelectionTarget =
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; stepId: string };

export interface CreatedStepsPayload {
  steps: StepDefinition[];
  prompts: Record<string, string>;
  selectId: string;
}

export type FlowEdgeKind = "fallthrough" | "branch" | "next" | "loop" | "error" | "limit";

export interface FlowEdge {
  id: string;
  kind: FlowEdgeKind;
  fromIndex: number;
  toIndex: number | "output";
  fromStepId: string;
  toStepId: string;
  label?: string;
  lane: number;
  isBackEdge: boolean;
}

export interface ParallelGroupSpan {
  id: string;
  group: string;
  startIndex: number;
  endIndex: number;
  stepIds: string[];
}

export interface LoopAnnotation {
  loopEdgeId: string;
  fromStepId: string;
  toStepId: string;
  fromIndex: number;
  toIndex: number;
  budgetStepId?: string;
  maxVisits?: number;
  onLimit?: string;
  labelEn: string;
  labelZh: string;
}

export type ParallelRole = "single" | "start" | "middle" | "end";

export interface FlowStepGeometry {
  step: StepDefinition;
  index: number;
  displayLabel: string;
  parallelGroup: string | null;
  parallelSpanIndex: number | null;
  parallelRole: ParallelRole | null;
  isFanOut: boolean;
  fanOutConcurrency: number | null;
  isTerminal: boolean;
  isLoopEntry: boolean;
  loopBudget: { maxVisits?: number; onLimit?: string; labelEn: string; labelZh: string } | null;
  fallsThroughToNext: boolean;
  hasIncomingFallthrough: boolean;
  connectsToOutput: boolean;
  outgoingEdges: FlowEdge[];
}

export interface FlowGeometry {
  nodes: FlowStepGeometry[];
  edges: FlowEdge[];
  forwardEdges: FlowEdge[];
  loopEdges: FlowEdge[];
  parallelSpans: ParallelGroupSpan[];
  loopAnnotations: LoopAnnotation[];
  forwardLaneCount: number;
  loopLaneCount: number;
  hasParallelBracket: boolean;
  anyConnectsToOutput: boolean;
}

export interface BranchTailResolution {
  tailStepId: string | null;
  value: string;
  editable: boolean;
}

const MAX_LOOP_LANES = 4;
const MAX_FORWARD_LANES = 4;

/** Resolve primary author-facing label for a step (`title` when set, falling back to `id`). */
export function stepDisplayLabel(step: Pick<StepDefinition, "id" | "title">): string {
  const title = step.title?.trim();
  return title && title.length > 0 ? title : step.id;
}

/** Resolve effective cases map for a `branch` step (`rules` or legacy `cases`). */
export function effectiveBranchCases(step: StepDefinition): Record<string, string> {
  if (Array.isArray(step.rules) && step.rules.length > 0) {
    const out: Record<string, string> = {};
    step.rules.forEach((rule, idx) => {
      const label = rule.when?.trim() || `rule_${idx + 1}`;
      const key = Object.prototype.hasOwnProperty.call(out, label)
        ? `${label} (#${idx + 1})`
        : label;
      out[key] = rule.to ?? "";
    });
    if (step.default?.trim()) {
      out.default = step.default.trim();
    }
    return out;
  }
  return step.cases ?? {};
}

function collectAllBranchTargets(steps: readonly StepDefinition[]): Set<string> {
  const targets = new Set<string>();
  for (const s of steps) {
    if (s.type !== "branch") continue;
    for (const target of Object.values(effectiveBranchCases(s))) {
      const t = target?.trim();
      if (t && t !== "__end__") targets.add(t);
    }
  }
  return targets;
}

/**
 * Mirror `marklet-core` linear fallthrough walk to find the tail step controlled by
 * a branch case's `"Then"` selector.
 */
export function resolveBranchCaseTail(
  steps: readonly StepDefinition[],
  targetStepId: string,
): BranchTailResolution {
  const target = targetStepId.trim();
  if (!target || target === "__end__") {
    return { tailStepId: null, value: "__end__", editable: false };
  }
  const startIdx = steps.findIndex((s) => s.id === target);
  if (startIdx < 0) {
    return { tailStepId: null, value: "__fallthrough__", editable: false };
  }

  const branchTargets = collectAllBranchTargets(steps);
  let cursor = startIdx;
  const visited = new Set<number>();

  while (!visited.has(cursor)) {
    visited.add(cursor);
    const step = steps[cursor];
    if (step.type === "end") {
      return { tailStepId: step.id, value: "__end__", editable: false };
    }
    if (step.type === "branch") {
      return { tailStepId: step.id, value: step.id, editable: false };
    }
    if (step.terminal) {
      return { tailStepId: step.id, value: "__end__", editable: true };
    }
    if (step.next && step.next.trim()) {
      const nx = step.next.trim();
      return {
        tailStepId: step.id,
        value: nx === "__end__" ? "__end__" : nx,
        editable: true,
      };
    }
    if (cursor + 1 >= steps.length || branchTargets.has(steps[cursor + 1].id)) {
      return { tailStepId: step.id, value: "__fallthrough__", editable: true };
    }
    cursor += 1;
  }

  const tail = steps[cursor];
  return { tailStepId: tail?.id ?? null, value: "__fallthrough__", editable: Boolean(tail) };
}

/** Apply `"Then"` selection (`"__end__"` or step id) to the resolved branch chain-tail step. */
export function applyBranchThen(
  steps: readonly StepDefinition[],
  tailStepId: string,
  choice: string,
): StepDefinition[] {
  if (!tailStepId || !choice || choice === "__fallthrough__") return [...steps];
  return steps.map((s) => {
    if (s.id !== tailStepId || s.type === "end" || s.type === "branch") return s;
    if (choice === "__end__") {
      return { ...s, terminal: true, next: undefined };
    }
    return { ...s, terminal: false, next: choice };
  });
}

/** Count how many branch cases resolve to the same tail step id (for shared-tail notice). */
export function computeSharedBranchTailCounts(
  steps: readonly StepDefinition[],
  caseTargets: readonly string[],
): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const t of caseTargets) {
    const res = resolveBranchCaseTail(steps, t);
    if (res.tailStepId) {
      counts[res.tailStepId] = (counts[res.tailStepId] ?? 0) + 1;
    }
  }
  return counts;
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

function assignIntervalLanes(
  spans: Array<{ start: number; end: number }>,
  maxLanes: number,
): { lanes: number[]; laneCount: number } {
  const indexed = spans.map((s, idx) => ({
    idx,
    start: Math.min(s.start, s.end),
    end: Math.max(s.start, s.end),
  }));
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

/** Compute deterministic flow rail topology for a step list. */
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

    const isExplicitTerminal = step.type === "end" || Boolean(step.terminal) || nextTarget === "__end__";
    if (isExplicitTerminal) {
      connectsToOutputFlags[idx] = true;
    }

    if (isAction && !step.terminal && !nextTarget) {
      if (idx + 1 < steps.length) {
        fallsThroughFlags[idx] = true;
        incomingFallthroughFlags[idx + 1] = true;
      } else if (!inParallel || spanInfo?.role === "end" || spanInfo?.role === "single") {
        connectsToOutputFlags[idx] = true;
      }
    }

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
