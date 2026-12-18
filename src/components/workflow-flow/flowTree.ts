import { effectiveBranchCases } from "../workflow-builder/helpers/branchHelpers";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import type { StepDefinition } from "../../store/types";
import {
  computeFlowGeometry,
  formatLoopBudgetCopy,
  stepDisplayLabel,
} from "./flowGeometry";
import type { CreatedStepsPayload } from "./types";

export interface FlowTreeLoopBudget {
  stepId: string;
  maxVisits?: number;
  onLimit?: string;
  labelEn: string;
  labelZh: string;
}

export type FlowBranchArmOutcome =
  | { kind: "end" }
  | { kind: "loop_back"; targetStepId: string; targetStepIndex: number }
  | { kind: "jump"; targetStepId: string; targetStepIndex: number | null; isNaturalJoin: boolean };

export interface FlowTreeBranchArm {
  id: string;
  branchStepId: string;
  keys: string[];
  targetId: string;
  children: FlowTreeItem[];
  totalStepCount: number;
  joinTargetId: string | null;
  outcome: FlowBranchArmOutcome;
}

export interface FlowTreeErrorArm {
  id: string;
  ownerStepId: string;
  targetId: string;
  children: FlowTreeItem[];
  totalStepCount: number;
  joinTargetId: string | null;
  outcome: FlowBranchArmOutcome;
}

export interface FlowTreeStepNode {
  kind: "step";
  key: string;
  step: StepDefinition;
  stepIndex: number;
  subtreeMinIndex: number;
  subtreeMaxIndex: number;
  naturalSuccessorId: string | null;
  explicitJumpTargetId: string | null;
  isUnreachable: boolean;
  isTerminal: boolean;
  isFanOut: boolean;
  fanOutConcurrency: number | null;
  singleParallelGroup: string | null;
  loopBudget: FlowTreeLoopBudget | null;
  branchArms: FlowTreeBranchArm[];
  errorArm: FlowTreeErrorArm | null;
}

export interface FlowTreeParallelNode {
  kind: "parallel";
  key: string;
  groupName: string;
  steps: FlowTreeStepNode[];
  subtreeMinIndex: number;
  subtreeMaxIndex: number;
  naturalSuccessorId: string | null;
}

export interface FlowTreeLoopNode {
  kind: "loop";
  key: string;
  headerStepId: string;
  tailStepId: string;
  startIndex: number;
  endIndex: number;
  budget: FlowTreeLoopBudget | null;
  backEdgeStepIds: string[];
  children: FlowTreeItem[];
  subtreeMinIndex: number;
  subtreeMaxIndex: number;
  naturalSuccessorId: string | null;
}

export type FlowTreeItem = FlowTreeStepNode | FlowTreeParallelNode | FlowTreeLoopNode;

export interface StepSiblingLocation {
  siblingStepIds: string[];
  indexInSiblings: number;
  sequenceKind: "root" | "branch" | "error" | "loop" | "parallel";
  ownerStepId: string | null;
  caseKeys?: string[];
  joinTargetId: string | null;
}

export interface StructuredFlowTree {
  items: FlowTreeItem[];
  stepNodeById: Map<string, FlowTreeStepNode>;
  siblingLocationByStepId: Map<string, StepSiblingLocation>;
}

export type FlowInsertContext =
  | {
      kind: "spine";
      insertIndex: number;
      prevSubtreeStepIds?: string[];
      nextSpineStepId?: string | null;
    }
  | {
      kind: "branch_empty_arm";
      branchStepId: string;
      caseKeys: string[];
      targetId: string;
      insertIndex: number;
    }
  | {
      kind: "arm_sequence";
      armKind: "branch" | "error";
      ownerStepId: string;
      caseKeys?: string[];
      insertIndex: number;
      prevStepId: string | null;
      nextStepId: string | null;
      joinTargetId: string | null;
    }
  | {
      kind: "parallel_group";
      groupName: string;
      insertIndex: number;
    };

export interface MergedBranchCaseGroup {
  id: string;
  groupIndex: number;
  keys: string[];
  targetId: string;
}

type SpineKey = string;

interface DagNodeDescriptor {
  id: number;
  kind: "step" | "branch_arm" | "error_arm";
  stepIndex: number;
  spineKey: SpineKey;
}

interface RawLoopSpan {
  start: number;
  end: number;
  fromStepId: string;
  toStepId: string;
}

/** Merge cases on the same branch that route to the identical destination step or end marker. */
export function mergeBranchCasesByTarget(
  branchStepId: string,
  cases: Record<string, string> | undefined,
): MergedBranchCaseGroup[] {
  const byTarget = new Map<string, string[]>();
  for (const [rawKey, rawTarget] of Object.entries(cases ?? {})) {
    const key = rawKey.trim();
    const target = rawTarget?.trim() || "";
    if (!key && !target) continue;
    const list = byTarget.get(target);
    if (list) {
      list.push(key);
    } else {
      byTarget.set(target, [key]);
    }
  }

  const nonDefault: Array<{ keys: string[]; targetId: string }> = [];
  const defaultOnly: Array<{ keys: string[]; targetId: string }> = [];
  for (const [targetId, keys] of byTarget.entries()) {
    if (keys.length === 1 && keys[0] === "default") {
      defaultOnly.push({ keys, targetId });
    } else {
      nonDefault.push({ keys, targetId });
    }
  }

  return [...nonDefault, ...defaultOnly].map((entry, idx) => ({
    id: `branch:${branchStepId}:arm:${idx}:${entry.keys.join("|")}`,
    groupIndex: idx,
    keys: entry.keys,
    targetId: entry.targetId,
  }));
}

function collectSubtreeIdsFromItem(item: FlowTreeItem, out: string[]): void {
  if (item.kind === "step") {
    out.push(item.step.id);
    for (const arm of item.branchArms) {
      for (const ch of arm.children) collectSubtreeIdsFromItem(ch, out);
    }
    if (item.errorArm) {
      for (const ch of item.errorArm.children) collectSubtreeIdsFromItem(ch, out);
    }
    return;
  }
  if (item.kind === "parallel") {
    for (const s of item.steps) out.push(s.step.id);
    return;
  }
  for (const ch of item.children) collectSubtreeIdsFromItem(ch, out);
}

/** Collect every step ID owned inside a tree item in display order. */
export function collectSubtreeStepIds(item: FlowTreeItem): string[] {
  const out: string[] = [];
  collectSubtreeIdsFromItem(item, out);
  return out;
}

function countTreeSteps(items: readonly FlowTreeItem[]): number {
  let total = 0;
  for (const it of items) {
    if (it.kind === "step") {
      total += 1;
      for (const arm of it.branchArms) total += arm.totalStepCount;
      if (it.errorArm) total += it.errorArm.totalStepCount;
    } else if (it.kind === "parallel") {
      total += it.steps.length;
    } else {
      total += countTreeSteps(it.children);
    }
  }
  return total;
}

function subtreeBounds(item: FlowTreeItem): { min: number; max: number } {
  return { min: item.subtreeMinIndex, max: item.subtreeMaxIndex };
}

function computeForwardDominatorsForRoot(
  rootDagId: number,
  nodeCount: number,
  preds: number[][],
  succs: number[][],
  claimedNodes: Set<number>,
): { visited: number[]; idom: Map<number, number> } {
  const reachable = new Set<number>();
  const queue = [rootDagId];
  reachable.add(rootDagId);
  while (queue.length > 0) {
    const cur = queue.shift()!;
    for (const nxt of succs[cur]) {
      if (claimedNodes.has(nxt) || reachable.has(nxt)) continue;
      reachable.add(nxt);
      queue.push(nxt);
    }
  }

  // Because all edges in the forward DAG strictly increase DAG ID (topological order),
  // a single ascending pass computes exact immediate dominators.
  const idom = new Map<number, number>();
  idom.set(rootDagId, rootDagId);

  const intersect = (a: number, b: number): number => {
    let f1 = a;
    let f2 = b;
    while (f1 !== f2) {
      while (f1 > f2) {
        const next = idom.get(f1);
        if (next === undefined || next === f1) return rootDagId;
        f1 = next;
      }
      while (f2 > f1) {
        const next = idom.get(f2);
        if (next === undefined || next === f2) return rootDagId;
        f2 = next;
      }
    }
    return f1;
  };

  const visited: number[] = [];
  for (let id = 0; id < nodeCount; id += 1) {
    if (!reachable.has(id)) continue;
    visited.push(id);
    if (id === rootDagId) continue;
    const validPreds = preds[id].filter((p) => reachable.has(p) && idom.has(p));
    if (validPreds.length === 0) continue;
    let newIdom = validPreds[0];
    for (let i = 1; i < validPreds.length; i += 1) {
      newIdom = intersect(newIdom, validPreds[i]);
    }
    idom.set(id, newIdom);
  }

  return { visited, idom };
}

function buildOutcome(
  targetId: string,
  ownerIndex: number,
  indexById: Map<string, number>,
  naturalJoinId: string | null,
): FlowBranchArmOutcome {
  if (!targetId || targetId === "__end__") {
    return { kind: "end" };
  }
  const targetIdx = indexById.get(targetId);
  if (targetIdx !== undefined && targetIdx <= ownerIndex) {
    return { kind: "loop_back", targetStepId: targetId, targetStepIndex: targetIdx };
  }
  return {
    kind: "jump",
    targetStepId: targetId,
    targetStepIndex: targetIdx ?? null,
    isNaturalJoin: Boolean(naturalJoinId && targetId === naturalJoinId),
  };
}

function resolveBudgetFromSpan(
  steps: readonly StepDefinition[],
  startIdx: number,
  endIdx: number,
): FlowTreeLoopBudget | null {
  let candidate: StepDefinition | undefined;
  if (
    typeof steps[startIdx]?.max_visits === "number" ||
    steps[startIdx]?.on_limit?.trim()
  ) {
    candidate = steps[startIdx];
  } else if (
    typeof steps[endIdx]?.max_visits === "number" ||
    steps[endIdx]?.on_limit?.trim()
  ) {
    candidate = steps[endIdx];
  } else {
    for (let k = startIdx; k <= endIdx; k += 1) {
      if (typeof steps[k]?.max_visits === "number" || steps[k]?.on_limit?.trim()) {
        candidate = steps[k];
        break;
      }
    }
  }
  if (!candidate) return null;
  const maxVisits =
    typeof candidate.max_visits === "number" && candidate.max_visits > 0
      ? candidate.max_visits
      : undefined;
  const onLimit = candidate.on_limit?.trim() || undefined;
  const copy = formatLoopBudgetCopy(maxVisits, onLimit, steps);
  return {
    stepId: candidate.id,
    maxVisits,
    onLimit,
    labelEn: copy.en,
    labelZh: copy.zh,
  };
}

/**
 * Project a flat `steps` list onto a Structured Indentation Flow Tree using
 * forward-DAG immediate dominators (`idom`), merged same-target branch arms,
 * exclusive `on_error` sub-blocks, and contiguous Loop / Parallel containers.
 */
export function buildStructuredFlowTree(
  steps: readonly StepDefinition[],
): StructuredFlowTree {
  const stepNodeById = new Map<string, FlowTreeStepNode>();
  const siblingLocationByStepId = new Map<string, StepSiblingLocation>();

  if (steps.length === 0) {
    return { items: [], stepNodeById, siblingLocationByStepId };
  }

  const indexById = new Map<string, number>();
  steps.forEach((s, idx) => {
    if (!indexById.has(s.id)) indexById.set(s.id, idx);
  });

  const geometry = computeFlowGeometry(steps);

  // Collect back-edges (`targetIdx <= fromIdx`) to identify loop spans `[toIdx, fromIdx]`.
  const rawLoopSpans: RawLoopSpan[] = [];
  for (const le of geometry.loopEdges) {
    if (typeof le.toIndex !== "number") continue;
    rawLoopSpans.push({
      start: le.toIndex,
      end: le.fromIndex,
      fromStepId: le.fromStepId,
      toStepId: le.toStepId,
    });
  }

  // Merge exact/overlapping loop spans that are not strictly nested inside each other.
  const mergedLoopSpans: Array<{
    start: number;
    end: number;
    backEdgeStepIds: string[];
  }> = [];
  const sortedRawLoops = [...rawLoopSpans].sort(
    (a, b) => a.start - b.start || b.end - a.end,
  );
  for (const span of sortedRawLoops) {
    const identical = mergedLoopSpans.find(
      (m) => m.start === span.start && m.end === span.end,
    );
    if (identical) {
      if (!identical.backEdgeStepIds.includes(span.fromStepId)) {
        identical.backEdgeStepIds.push(span.fromStepId);
      }
      continue;
    }
    const crossing = mergedLoopSpans.find(
      (m) =>
        (span.start < m.end && span.end > m.end && span.start > m.start) ||
        (m.start < span.end && m.end > span.end && m.start > span.start),
    );
    if (crossing) {
      crossing.start = Math.min(crossing.start, span.start);
      crossing.end = Math.max(crossing.end, span.end);
      if (!crossing.backEdgeStepIds.includes(span.fromStepId)) {
        crossing.backEdgeStepIds.push(span.fromStepId);
      }
    } else {
      mergedLoopSpans.push({
        start: span.start,
        end: span.end,
        backEdgeStepIds: [span.fromStepId],
      });
    }
  }

  // Build topological DAG nodes: step(i) followed immediately by virtual branch/error arm nodes of i.
  const mergedCasesByStepIdx = new Map<number, MergedBranchCaseGroup[]>();
  const dagNodes: DagNodeDescriptor[] = [];
  const stepDagId = new Array<number>(steps.length).fill(0);
  const branchArmDagId = new Map<string, number>();
  const errorArmDagId = new Map<number, number>();

  for (let idx = 0; idx < steps.length; idx += 1) {
    const s = steps[idx];
    const sid = dagNodes.length;
    stepDagId[idx] = sid;
    dagNodes.push({
      id: sid,
      kind: "step",
      stepIndex: idx,
      spineKey: "root",
    });

    if (s.type === "branch") {
      const merged = mergeBranchCasesByTarget(s.id, effectiveBranchCases(s));
      mergedCasesByStepIdx.set(idx, merged);
      for (const grp of merged) {
        const targetIdx =
          grp.targetId && grp.targetId !== "__end__"
            ? indexById.get(grp.targetId)
            : undefined;
        if (targetIdx !== undefined && targetIdx > idx) {
          const vid = dagNodes.length;
          branchArmDagId.set(grp.id, vid);
          dagNodes.push({
            id: vid,
            kind: "branch_arm",
            stepIndex: idx,
            spineKey: grp.id,
          });
        }
      }
    } else if (s.type !== "end") {
      const onError = s.on_error?.trim() || "";
      if (onError && onError !== "__end__") {
        const errIdx = indexById.get(onError);
        if (errIdx !== undefined && errIdx > idx) {
          const vid = dagNodes.length;
          errorArmDagId.set(idx, vid);
          dagNodes.push({
            id: vid,
            kind: "error_arm",
            stepIndex: idx,
            spineKey: `error:${s.id}`,
          });
        }
      }
    }
  }

  const succs: number[][] = Array.from({ length: dagNodes.length }, () => []);
  const preds: number[][] = Array.from({ length: dagNodes.length }, () => []);
  const addEdge = (from: number, to: number) => {
    if (from === to || from >= to) return;
    if (!succs[from].includes(to)) {
      succs[from].push(to);
      preds[to].push(from);
    }
  };

  for (let idx = 0; idx < steps.length; idx += 1) {
    const s = steps[idx];
    const u = stepDagId[idx];
    if (s.type === "branch") {
      const merged = mergedCasesByStepIdx.get(idx) ?? [];
      for (const grp of merged) {
        const vid = branchArmDagId.get(grp.id);
        const targetIdx =
          grp.targetId && grp.targetId !== "__end__"
            ? indexById.get(grp.targetId)
            : undefined;
        if (vid !== undefined && targetIdx !== undefined && targetIdx > idx) {
          addEdge(u, vid);
          addEdge(vid, stepDagId[targetIdx]);
        }
      }
      continue;
    }

    if (s.type === "end") continue;

    // Action step normal path
    const nxt = s.next?.trim() || "";
    if (nxt) {
      if (nxt !== "__end__") {
        const nextIdx = indexById.get(nxt);
        if (nextIdx !== undefined && nextIdx > idx) {
          addEdge(u, stepDagId[nextIdx]);
        }
      }
    } else if (!s.terminal && idx + 1 < steps.length) {
      addEdge(u, stepDagId[idx + 1]);
    }

    // Error arm path
    const errVid = errorArmDagId.get(idx);
    const errTarget = s.on_error?.trim() || "";
    const errIdx = errTarget ? indexById.get(errTarget) : undefined;
    if (errVid !== undefined && errIdx !== undefined && errIdx > idx) {
      addEdge(u, errVid);
      addEdge(errVid, stepDagId[errIdx]);
    }

    // Loop budget escape edge reconciles at outer spine
    const limTarget = s.on_limit?.trim() || "";
    const limIdx = limTarget ? indexById.get(limTarget) : undefined;
    if (limIdx !== undefined && limIdx > idx) {
      addEdge(u, stepDagId[limIdx]);
    }
  }

  // Run immediate dominators starting from step 0, then cover any unreachable orphan components.
  const stepSpine = new Array<SpineKey>(steps.length).fill("root");
  const isUnreachableStep = new Array<boolean>(steps.length).fill(false);
  const claimedNodes = new Set<number>();

  for (let rootIdx = 0; rootIdx < steps.length; rootIdx += 1) {
    const rootDag = stepDagId[rootIdx];
    if (claimedNodes.has(rootDag)) continue;

    const unreachableComponent = rootIdx > 0;
    const { visited, idom } = computeForwardDominatorsForRoot(
      rootDag,
      dagNodes.length,
      preds,
      succs,
      claimedNodes,
    );

    for (const id of visited) {
      claimedNodes.add(id);
      const desc = dagNodes[id];
      if (desc.kind !== "step") continue;
      const sIdx = desc.stepIndex;
      if (unreachableComponent) {
        isUnreachableStep[sIdx] = true;
      }
      if (id === rootDag) {
        stepSpine[sIdx] = "root";
        continue;
      }
      const domId = idom.get(id) ?? rootDag;
      const domDesc = dagNodes[domId];
      if (domDesc.kind === "step") {
        stepSpine[sIdx] = stepSpine[domDesc.stepIndex];
      } else {
        stepSpine[sIdx] = domDesc.spineKey;
      }
    }
  }

  // Loop-exit hoisting: steps dominated by a branch/error arm INSIDE a loop whose stepIndex
  // sits strictly after the loop's end belong on the loop header's enclosing spine instead.
  const spineOwnerStepIdx = new Map<SpineKey, number>();
  for (const desc of dagNodes) {
    if (desc.kind !== "step") {
      spineOwnerStepIdx.set(desc.spineKey, desc.stepIndex);
    }
  }

  let hoistedAny = true;
  while (hoistedAny) {
    hoistedAny = false;
    for (let sIdx = 0; sIdx < steps.length; sIdx += 1) {
      const sk = stepSpine[sIdx];
      if (sk === "root") continue;
      const ownerIdx = spineOwnerStepIdx.get(sk);
      if (ownerIdx === undefined) continue;
      for (const loop of mergedLoopSpans) {
        if (ownerIdx >= loop.start && ownerIdx <= loop.end && sIdx > loop.end) {
          stepSpine[sIdx] = stepSpine[loop.start];
          hoistedAny = true;
          break;
        }
      }
    }
  }

  // Partition direct step indices per SpineKey (always sorted in ascending declaration order).
  const stepsBySpine = new Map<SpineKey, number[]>();
  for (let idx = 0; idx < steps.length; idx += 1) {
    const sk = stepSpine[idx];
    const list = stepsBySpine.get(sk);
    if (list) list.push(idx);
    else stepsBySpine.set(sk, [idx]);
  }

  const computeNaturalJoinOfSpine = (
    stepIndices: number[],
    pos: number,
    inheritedJoinId: string | null,
  ): string | null => {
    if (pos + 1 < stepIndices.length) {
      return steps[stepIndices[pos + 1]].id;
    }
    return inheritedJoinId;
  };

  const seenStepKeys = new Set<string>();
  const allocUniqueStepKey = (stepId: string, sIdx: number): string => {
    const base = `step:${stepId}`;
    if (!seenStepKeys.has(base)) {
      seenStepKeys.add(base);
      return base;
    }
    const dedup = `${base}:${sIdx}`;
    seenStepKeys.add(dedup);
    return dedup;
  };

  // Recursive spine assembly -> wraps parallel spans & loop spans cleanly.
  const assembleSpine = (
    spineKey: SpineKey,
    inheritedJoinTargetId: string | null,
    parentContext: {
      sequenceKind: "root" | "branch" | "error";
      ownerStepId: string | null;
      caseKeys?: string[];
    },
  ): FlowTreeItem[] => {
    const indices = stepsBySpine.get(spineKey) ?? [];
    if (indices.length === 0) return [];

    // 1. Build raw FlowTreeStepNodes (with recursively assembled branch/error arms)
    const rawStepNodes: FlowTreeStepNode[] = indices.map((sIdx, pos) => {
      const step = steps[sIdx];
      const geo = geometry.nodes[sIdx];
      const naturalSuccessorId = computeNaturalJoinOfSpine(
        indices,
        pos,
        inheritedJoinTargetId,
      );

      let minSub = sIdx;
      let maxSub = sIdx;

      const branchArms: FlowTreeBranchArm[] = [];
      if (step.type === "branch") {
        const merged = mergedCasesByStepIdx.get(sIdx) ?? [];
        for (const grp of merged) {
          const children = assembleSpine(grp.id, naturalSuccessorId, {
            sequenceKind: "branch",
            ownerStepId: step.id,
            caseKeys: grp.keys,
          });
          for (const ch of children) {
            const b = subtreeBounds(ch);
            minSub = Math.min(minSub, b.min);
            maxSub = Math.max(maxSub, b.max);
          }
          branchArms.push({
            id: grp.id,
            branchStepId: step.id,
            keys: grp.keys,
            targetId: grp.targetId,
            children,
            totalStepCount: countTreeSteps(children),
            joinTargetId: naturalSuccessorId,
            outcome: buildOutcome(grp.targetId, sIdx, indexById, naturalSuccessorId),
          });
        }
      }

      let errorArm: FlowTreeErrorArm | null = null;
      const rawOnError = step.type !== "branch" && step.type !== "end"
        ? step.on_error?.trim() || ""
        : "";
      if (rawOnError) {
        const errorJoin = step.next?.trim() || naturalSuccessorId;
        const errChildren = assembleSpine(`error:${step.id}`, errorJoin, {
          sequenceKind: "error",
          ownerStepId: step.id,
        });
        for (const ch of errChildren) {
          const b = subtreeBounds(ch);
          minSub = Math.min(minSub, b.min);
          maxSub = Math.max(maxSub, b.max);
        }
        errorArm = {
          id: `error:${step.id}`,
          ownerStepId: step.id,
          targetId: rawOnError,
          children: errChildren,
          totalStepCount: countTreeSteps(errChildren),
          joinTargetId: errorJoin,
          outcome: buildOutcome(rawOnError, sIdx, indexById, errorJoin),
        };
      }

      const rawNext = step.type !== "branch" && step.type !== "end"
        ? step.next?.trim() || ""
        : "";
      const explicitJumpTargetId =
        rawNext && rawNext !== "__end__" && rawNext !== naturalSuccessorId
          ? rawNext
          : null;

      const node: FlowTreeStepNode = {
        kind: "step",
        key: allocUniqueStepKey(step.id, sIdx),
        step,
        stepIndex: sIdx,
        subtreeMinIndex: minSub,
        subtreeMaxIndex: maxSub,
        naturalSuccessorId,
        explicitJumpTargetId,
        isUnreachable: isUnreachableStep[sIdx],
        isTerminal: geo.isTerminal,
        isFanOut: geo.isFanOut,
        fanOutConcurrency: geo.fanOutConcurrency,
        singleParallelGroup:
          geo.parallelRole === "single" ? geo.parallelGroup : null,
        loopBudget: geo.loopBudget
          ? {
              stepId: step.id,
              maxVisits: geo.loopBudget.maxVisits,
              onLimit: geo.loopBudget.onLimit,
              labelEn: geo.loopBudget.labelEn,
              labelZh: geo.loopBudget.labelZh,
            }
          : null,
        branchArms,
        errorArm,
      };
      stepNodeById.set(step.id, node);
      return node;
    });

    // 2. Group consecutive (`>= 2`) Action steps sharing `parallel` into FlowTreeParallelNode
    const afterParallel: Array<FlowTreeStepNode | FlowTreeParallelNode> = [];
    let i = 0;
    while (i < rawStepNodes.length) {
      const cur = rawStepNodes[i];
      const grp = cur.step.type !== "branch" && cur.step.type !== "end"
        ? cur.step.parallel?.trim() || ""
        : "";
      if (!grp) {
        afterParallel.push(cur);
        i += 1;
        continue;
      }
      let end = i;
      while (
        end + 1 < rawStepNodes.length &&
        rawStepNodes[end + 1].step.type !== "branch" &&
        rawStepNodes[end + 1].step.type !== "end" &&
        (rawStepNodes[end + 1].step.parallel?.trim() || "") === grp &&
        rawStepNodes[end + 1].stepIndex === rawStepNodes[end].stepIndex + 1
      ) {
        end += 1;
      }
      if (end === i) {
        afterParallel.push(cur);
        i += 1;
        continue;
      }
      const members = rawStepNodes.slice(i, end + 1);
      afterParallel.push({
        kind: "parallel",
        key: `parallel:${members[0].step.id}:${grp}`,
        groupName: grp,
        steps: members,
        subtreeMinIndex: members[0].subtreeMinIndex,
        subtreeMaxIndex: members[members.length - 1].subtreeMaxIndex,
        naturalSuccessorId: members[members.length - 1].naturalSuccessorId,
      });
      i = end + 1;
    }

    // 3. Wrap loop spans whose header (`start`) & tail (`end`) live in this slice of items
    const wrapLoops = (
      slice: Array<FlowTreeStepNode | FlowTreeParallelNode>,
      allowedLoops: typeof mergedLoopSpans,
    ): FlowTreeItem[] => {
      if (slice.length === 0 || allowedLoops.length === 0) return slice;
      const sorted = [...allowedLoops].sort(
        (a, b) => a.start - b.start || b.end - a.end,
      );
      const top: typeof allowedLoops = [];
      for (const l of sorted) {
        if (!top.some((o) => l.start >= o.start && l.end <= o.end)) top.push(l);
      }

      const res: FlowTreeItem[] = [];
      let cur = 0;
      for (const loop of top) {
        const firstIdx = slice.findIndex(
          (it, pos) =>
            pos >= cur &&
            it.subtreeMaxIndex >= loop.start &&
            it.subtreeMinIndex <= loop.end,
        );
        if (firstIdx === -1) continue;
        while (cur < firstIdx) {
          res.push(slice[cur]);
          cur += 1;
        }
        let lastIdx = firstIdx;
        while (
          lastIdx + 1 < slice.length &&
          (slice[lastIdx + 1].subtreeMinIndex <= loop.end ||
            (slice[lastIdx + 1].kind === "step" &&
              (slice[lastIdx + 1] as FlowTreeStepNode).stepIndex <= loop.end))
        ) {
          lastIdx += 1;
        }
        const sub = slice.slice(firstIdx, lastIdx + 1);
        cur = lastIdx + 1;
        const innerAllowed = allowedLoops.filter(
          (dl) =>
            dl.start >= loop.start &&
            dl.end <= loop.end &&
            !(dl.start === loop.start && dl.end === loop.end),
        );
        const children = innerAllowed.length > 0 ? wrapLoops(sub, innerAllowed) : sub;
        const headerId = steps[loop.start]?.id ?? loop.backEdgeStepIds[0] ?? "";
        const tailId = steps[loop.end]?.id ?? loop.backEdgeStepIds[0] ?? "";
        res.push({
          kind: "loop",
          key: `loop:${headerId}:${tailId}`,
          headerStepId: headerId,
          tailStepId: tailId,
          startIndex: loop.start,
          endIndex: loop.end,
          budget: resolveBudgetFromSpan(steps, loop.start, loop.end),
          backEdgeStepIds: loop.backEdgeStepIds,
          children,
          subtreeMinIndex: sub[0].subtreeMinIndex,
          subtreeMaxIndex: sub[sub.length - 1].subtreeMaxIndex,
          naturalSuccessorId: sub[sub.length - 1].naturalSuccessorId,
        });
      }
      while (cur < slice.length) {
        res.push(slice[cur]);
        cur += 1;
      }
      return res;
    };

    const matchingLoops = mergedLoopSpans.filter((l) => {
      const hasHeader = afterParallel.some(
        (it) => l.start >= it.subtreeMinIndex && l.start <= it.subtreeMaxIndex,
      );
      const hasTail = afterParallel.some(
        (it) => l.end >= it.subtreeMinIndex && l.end <= it.subtreeMaxIndex,
      );
      return hasHeader && hasTail;
    });

    const items = wrapLoops(afterParallel, matchingLoops);

    // 4. Record immediate sibling locations for move-up/down and delete rewiring
    const recordSiblings = (
      list: FlowTreeItem[],
      seqKind: StepSiblingLocation["sequenceKind"],
      ownerId: string | null,
      caseKeys?: string[],
      joinTargetId: string | null = inheritedJoinTargetId,
    ) => {
      const siblingIds = list
        .filter((it): it is FlowTreeStepNode => it.kind === "step")
        .map((it) => it.step.id);

      let stepCursor = 0;
      for (const it of list) {
        if (it.kind === "step") {
          siblingLocationByStepId.set(it.step.id, {
            siblingStepIds: siblingIds,
            indexInSiblings: stepCursor,
            sequenceKind: seqKind,
            ownerStepId: ownerId,
            caseKeys,
            joinTargetId,
          });
          stepCursor += 1;
        } else if (it.kind === "parallel") {
          const pIds = it.steps.map((s) => s.step.id);
          it.steps.forEach((s, pi) => {
            siblingLocationByStepId.set(s.step.id, {
              siblingStepIds: pIds,
              indexInSiblings: pi,
              sequenceKind: "parallel",
              ownerStepId: null,
              joinTargetId: it.naturalSuccessorId,
            });
          });
        } else {
          recordSiblings(it.children, "loop", ownerId, caseKeys, it.naturalSuccessorId);
        }
      }
    };

    recordSiblings(
      items,
      parentContext.sequenceKind,
      parentContext.ownerStepId,
      parentContext.caseKeys,
      inheritedJoinTargetId,
    );

    return items;
  };

  const items = assembleSpine("root", null, {
    sequenceKind: "root",
    ownerStepId: null,
  });

  return { items, stepNodeById, siblingLocationByStepId };
}

function wireTailStepToTarget(
  step: StepDefinition,
  targetId: string | null | undefined,
): StepDefinition {
  if (step.type === "branch" || step.type === "end") return step;
  const trimmed = targetId?.trim() || "";
  if (!trimmed || trimmed === "__end__") {
    return { ...step, terminal: true, next: undefined };
  }
  return { ...step, terminal: false, next: trimmed };
}

function replaceTargetReferences(
  step: StepDefinition,
  oldTargetId: string,
  newTargetId: string,
  opts?: { clearOnErrorWhen?: boolean },
): StepDefinition {
  let updated = step;
  let changed = false;

  if (updated.type === "branch" && updated.cases) {
    let casesChanged = false;
    const nextCases: Record<string, string> = {};
    for (const [k, v] of Object.entries(updated.cases)) {
      if (v?.trim() === oldTargetId) {
        nextCases[k] = newTargetId;
        casesChanged = true;
      } else {
        nextCases[k] = v;
      }
    }
    if (casesChanged) {
      updated = { ...updated, cases: nextCases };
      changed = true;
    }
  }
  if (updated.type === "branch" && Array.isArray(updated.rules) && updated.rules.length > 0) {
    let rulesChanged = false;
    const nextRules = updated.rules.map((r) => {
      if (r.to?.trim() === oldTargetId) {
        rulesChanged = true;
        return { ...r, to: newTargetId };
      }
      return r;
    });
    if (rulesChanged) {
      updated = { ...updated, rules: nextRules };
      changed = true;
    }
  }
  if (updated.type === "branch" && updated.default?.trim() === oldTargetId) {
    updated = { ...updated, default: newTargetId };
    changed = true;
  }

  if (updated.next?.trim() === oldTargetId) {
    if (newTargetId === "__end__") {
      updated = { ...updated, next: undefined, terminal: true };
    } else {
      updated = { ...updated, next: newTargetId };
    }
    changed = true;
  }

  if (updated.on_error?.trim() === oldTargetId) {
    updated = {
      ...updated,
      on_error: opts?.clearOnErrorWhen ? undefined : newTargetId,
    };
    changed = true;
  }

  if (updated.on_limit?.trim() === oldTargetId) {
    updated = { ...updated, on_limit: newTargetId };
    changed = true;
  }

  return changed ? updated : step;
}

/**
 * Insert new steps into a workflow with full control-flow context wiring (`branch` cases,
 * `on_error` sub-blocks, `parallel` groups, or reconverging main-spine slots).
 */
export function insertStepsInContext(
  doc: EditableWorkflowDoc,
  ctx: FlowInsertContext,
  created: CreatedStepsPayload,
): { nextDoc: EditableWorkflowDoc; selectId: string } {
  const firstId = created.steps[0]?.id ?? created.selectId;
  const lastIdx = created.steps.length - 1;
  const boundedInsertIdx = Math.max(0, Math.min(ctx.insertIndex, doc.steps.length));

  if (created.steps.length === 0) {
    return { nextDoc: doc, selectId: created.selectId };
  }

  if (ctx.kind === "branch_empty_arm") {
    const newChain = created.steps.map((s, idx) =>
      idx === lastIdx ? wireTailStepToTarget(s, ctx.targetId) : s,
    );
    const updatedExisting = doc.steps.map((s) => {
      if (s.id !== ctx.branchStepId || s.type !== "branch") return s;
      const nextCases = { ...(s.cases ?? {}) };
      for (const k of ctx.caseKeys) {
        nextCases[k] = firstId;
      }
      return { ...s, cases: nextCases };
    });
    updatedExisting.splice(boundedInsertIdx, 0, ...newChain);
    return {
      nextDoc: {
        ...doc,
        is_single_prompt: false,
        steps: updatedExisting,
        prompts: { ...doc.prompts, ...created.prompts },
      },
      selectId: created.selectId,
    };
  }

  if (ctx.kind === "arm_sequence") {
    const effectiveNext = ctx.nextStepId?.trim() || ctx.joinTargetId?.trim() || "__end__";
    const newChain = created.steps.map((s, idx) =>
      idx === lastIdx ? wireTailStepToTarget(s, effectiveNext) : s,
    );
    const updatedExisting = doc.steps.map((s) => {
      if (ctx.prevStepId === null) {
        if (s.id !== ctx.ownerStepId) return s;
        if (ctx.armKind === "error") {
          return { ...s, on_error: firstId };
        }
        const nextCases = { ...(s.cases ?? {}) };
        for (const k of ctx.caseKeys ?? []) {
          nextCases[k] = firstId;
        }
        return { ...s, cases: nextCases };
      }
      if (s.id !== ctx.prevStepId) return s;
      if (s.type === "branch") {
        const nextCases = { ...(s.cases ?? {}) };
        const replaceTarget = ctx.nextStepId?.trim() || ctx.joinTargetId?.trim() || "__end__";
        for (const [k, v] of Object.entries(nextCases)) {
          if ((v?.trim() || "") === replaceTarget) {
            nextCases[k] = firstId;
          }
        }
        return { ...s, cases: nextCases };
      }
      if (s.type === "end") return s;
      return { ...s, terminal: false, next: firstId };
    });
    updatedExisting.splice(boundedInsertIdx, 0, ...newChain);
    return {
      nextDoc: {
        ...doc,
        is_single_prompt: false,
        steps: updatedExisting,
        prompts: { ...doc.prompts, ...created.prompts },
      },
      selectId: created.selectId,
    };
  }

  if (ctx.kind === "parallel_group") {
    const newMembers = created.steps.map((s) =>
      s.type === "branch" || s.type === "end"
        ? s
        : {
            ...s,
            parallel: ctx.groupName,
            terminal: false,
            next: undefined,
          },
    );
    const nextSteps = [...doc.steps];
    nextSteps.splice(boundedInsertIdx, 0, ...newMembers);
    return {
      nextDoc: {
        ...doc,
        is_single_prompt: false,
        steps: nextSteps,
        prompts: { ...doc.prompts, ...created.prompts },
      },
      selectId: created.selectId,
    };
  }

  // Spine insertion: keep append at end identical to simple splice; if inserting directly
  // before a known downstream reconvergence step (`nextSpineStepId`), rewire explicit
  // predecessor pointers (`next` / `cases`) from the previous spine subtree to `firstId`.
  const prevSet = new Set(ctx.prevSubtreeStepIds ?? []);
  const joinTarget = ctx.nextSpineStepId?.trim() || "";
  const updatedSteps = doc.steps.map((s) => {
    if (!joinTarget || !prevSet.has(s.id)) return s;
    let out = s;
    if (out.next?.trim() === joinTarget) {
      out = { ...out, next: firstId };
    }
    if (out.type === "branch" && out.cases) {
      let cChanged = false;
      const nextCases: Record<string, string> = {};
      for (const [k, v] of Object.entries(out.cases)) {
        if (v?.trim() === joinTarget) {
          nextCases[k] = firstId;
          cChanged = true;
        } else {
          nextCases[k] = v;
        }
      }
      if (cChanged) out = { ...out, cases: nextCases };
    }
    return out;
  });

  const tailStep = created.steps[lastIdx];
  const adjustedCreated =
    joinTarget &&
    created.steps.length > 0 &&
    tailStep.type !== "branch" &&
    tailStep.type !== "end" &&
    tailStep.terminal
      ? created.steps.map((s, idx) =>
          idx === lastIdx ? { ...s, terminal: false } : s,
        )
      : created.steps;

  updatedSteps.splice(boundedInsertIdx, 0, ...adjustedCreated);
  return {
    nextDoc: {
      ...doc,
      is_single_prompt: false,
      steps: updatedSteps,
      prompts: { ...doc.prompts, ...created.prompts },
    },
    selectId: created.selectId,
  };
}

/** Check whether moving `stepId` up/down within its current container sibling list is valid. */
export function canMoveStepInContext(
  tree: StructuredFlowTree,
  stepId: string,
  delta: -1 | 1,
): boolean {
  const loc = tree.siblingLocationByStepId.get(stepId);
  if (!loc) return false;
  const targetIdx = loc.indexInSiblings + delta;
  return targetIdx >= 0 && targetIdx < loc.siblingStepIds.length;
}

/**
 * Swap a step with its adjacent sibling inside the current container (spine, branch arm,
 * `on_error` sub-block, loop body, or `parallel` group) while preserving control-flow links.
 */
export function moveStepInContext(
  doc: EditableWorkflowDoc,
  stepId: string,
  delta: -1 | 1,
): EditableWorkflowDoc | null {
  const tree = buildStructuredFlowTree(doc.steps);
  const loc = tree.siblingLocationByStepId.get(stepId);
  if (!loc) return null;
  const neighborPos = loc.indexInSiblings + delta;
  if (neighborPos < 0 || neighborPos >= loc.siblingStepIds.length) return null;

  const firstSiblingId =
    delta < 0 ? loc.siblingStepIds[neighborPos] : loc.siblingStepIds[loc.indexInSiblings];
  const secondSiblingId =
    delta < 0 ? loc.siblingStepIds[loc.indexInSiblings] : loc.siblingStepIds[neighborPos];

  const firstNode = tree.stepNodeById.get(firstSiblingId);
  const secondNode = tree.stepNodeById.get(secondSiblingId);
  if (!firstNode || !secondNode) return null;

  const firstIdx = doc.steps.findIndex((s) => s.id === firstSiblingId);
  const secondIdx = doc.steps.findIndex((s) => s.id === secondSiblingId);
  if (firstIdx < 0 || secondIdx < 0) return null;

  const firstRangeLen = firstNode.subtreeMaxIndex - firstNode.subtreeMinIndex + 1;
  const secondRangeLen = secondNode.subtreeMaxIndex - secondNode.subtreeMinIndex + 1;

  let nextSteps = [...doc.steps];
  if (
    firstNode.subtreeMaxIndex + 1 === secondNode.subtreeMinIndex &&
    firstRangeLen >= 1 &&
    secondRangeLen >= 1
  ) {
    const firstSlice = nextSteps.slice(
      firstNode.subtreeMinIndex,
      firstNode.subtreeMaxIndex + 1,
    );
    const secondSlice = nextSteps.slice(
      secondNode.subtreeMinIndex,
      secondNode.subtreeMaxIndex + 1,
    );
    nextSteps.splice(
      firstNode.subtreeMinIndex,
      firstRangeLen + secondRangeLen,
      ...secondSlice,
      ...firstSlice,
    );
  } else {
    const tmp = nextSteps[firstIdx];
    nextSteps[firstIdx] = nextSteps[secondIdx];
    nextSteps[secondIdx] = tmp;
  }

  // Rewire explicit links around the swapped sibling pair (`prev -> first -> second -> after`
  // becomes `prev -> second -> first -> after`) without mutating unrelated cross-references.
  const prevSiblingIdx = delta < 0 ? neighborPos - 1 : loc.indexInSiblings - 1;
  const prevSiblingId = prevSiblingIdx >= 0 ? loc.siblingStepIds[prevSiblingIdx] : null;
  const secondAfter = secondNode.step.next?.trim() || "";
  const secondWasTerminal = Boolean(secondNode.step.terminal);
  const firstNext = firstNode.step.next?.trim() || "";

  if (
    loc.sequenceKind === "branch" ||
    loc.sequenceKind === "error" ||
    firstNext === secondSiblingId
  ) {
    const resolvedTailNext =
      secondAfter ||
      (!secondWasTerminal && (loc.sequenceKind === "branch" || loc.sequenceKind === "error")
        ? loc.joinTargetId || "__end__"
        : "");
    nextSteps = nextSteps.map((s) => {
      if (s.id === firstSiblingId) {
        if (s.type === "branch" || s.type === "end") return s;
        if (secondWasTerminal || resolvedTailNext === "__end__") {
          return { ...s, terminal: true, next: undefined };
        }
        return resolvedTailNext ? { ...s, terminal: false, next: resolvedTailNext } : s;
      }
      if (s.id === secondSiblingId) {
        if (s.type === "branch" || s.type === "end") return s;
        return { ...s, terminal: false, next: firstSiblingId };
      }
      if (prevSiblingId && s.id === prevSiblingId) {
        return replaceTargetReferences(s, firstSiblingId, secondSiblingId);
      }
      if (!prevSiblingId && s.id === loc.ownerStepId) {
        if (loc.sequenceKind === "error" && s.on_error?.trim() === firstSiblingId) {
          return { ...s, on_error: secondSiblingId };
        }
        if (loc.sequenceKind === "branch" && s.type === "branch" && s.cases) {
          const nextCases = { ...s.cases };
          for (const k of loc.caseKeys ?? []) {
            if (nextCases[k]?.trim() === firstSiblingId) {
              nextCases[k] = secondSiblingId;
            }
          }
          return { ...s, cases: nextCases };
        }
      }
      return s;
    });
  }

  return { ...doc, steps: nextSteps };
}

/**
 * Delete `stepId` while rewiring upstream `branch.cases`, `on_error`, `on_limit`, and `next`
 * pointers onto the deleted step's effective successor so chains never break.
 */
export function deleteStepInContext(
  doc: EditableWorkflowDoc,
  stepId: string,
): { nextDoc: EditableWorkflowDoc; removedId: string; fallbackId: string | null } | null {
  if (doc.steps.length <= 1) return null;
  const idx = doc.steps.findIndex((s) => s.id === stepId);
  if (idx < 0) return null;

  const tree = buildStructuredFlowTree(doc.steps);
  const node = tree.stepNodeById.get(stepId);
  const loc = tree.siblingLocationByStepId.get(stepId);
  const removed = doc.steps[idx];

  const resolveSuccessor = (): string => {
    if (removed.type === "end") return "__end__";
    if (removed.type === "branch") {
      const eff = effectiveBranchCases(removed);
      const def = eff.default?.trim();
      if (def) return def;
      const firstVal = Object.values(eff)
        .map((v) => v?.trim())
        .find(Boolean);
      if (firstVal) return firstVal;
      return node?.naturalSuccessorId ?? "__end__";
    }
    if (removed.terminal) return "__end__";
    const rawNext = removed.next?.trim();
    if (rawNext) return rawNext;
    return node?.naturalSuccessorId ?? "__end__";
  };

  const successor = resolveSuccessor();

  const nextSteps = doc.steps
    .filter((_, i) => i !== idx)
    .map((s) => {
      const isDirectErrorOwner =
        loc?.sequenceKind === "error" &&
        loc.ownerStepId === s.id &&
        loc.siblingStepIds.length === 1;
      return replaceTargetReferences(s, stepId, successor, {
        clearOnErrorWhen: isDirectErrorOwner,
      });
    });

  const nextPrompts = { ...doc.prompts };
  delete nextPrompts[stepId];
  const fallbackId = nextSteps[Math.max(0, idx - 1)]?.id ?? nextSteps[0]?.id ?? null;

  return {
    nextDoc: { ...doc, steps: nextSteps, prompts: nextPrompts },
    removedId: stepId,
    fallbackId,
  };
}

export function resolveStepDisplayLabelById(
  steps: readonly StepDefinition[],
  stepId: string,
): string {
  const step = steps.find((s) => s.id === stepId);
  return step ? stepDisplayLabel(step) : stepId;
}

/** Check whether `draggedStepId` can be dropped into `targetCtx` without creating cycles or no-op adjacencies. */
export function canDropStepIntoContext(
  doc: EditableWorkflowDoc,
  draggedStepId: string,
  targetCtx: FlowInsertContext,
): boolean {
  if (!draggedStepId || doc.is_single_prompt || doc.steps.length <= 1) return false;
  const tree = buildStructuredFlowTree(doc.steps);
  const draggedNode = tree.stepNodeById.get(draggedStepId);
  const draggedLoc = tree.siblingLocationByStepId.get(draggedStepId);
  if (!draggedNode || !draggedLoc) return false;

  const ownedIds = new Set(collectSubtreeStepIds(draggedNode));
  const isContainer = draggedNode.subtreeMaxIndex > draggedNode.subtreeMinIndex;

  if (targetCtx.kind === "branch_empty_arm") {
    if (isContainer) return false;
    if (ownedIds.has(targetCtx.branchStepId) || targetCtx.targetId === draggedStepId) {
      return false;
    }
    return true;
  }

  if (targetCtx.kind === "arm_sequence") {
    if (isContainer) return false;
    if (
      ownedIds.has(targetCtx.ownerStepId) ||
      (targetCtx.prevStepId && ownedIds.has(targetCtx.prevStepId)) ||
      (targetCtx.nextStepId && ownedIds.has(targetCtx.nextStepId))
    ) {
      return false;
    }
    return true;
  }

  if (targetCtx.kind === "parallel_group") {
    if (isContainer) return false;
    if (draggedNode.step.type === "branch" || draggedNode.step.type === "end") return false;
    if (draggedNode.step.parallel?.trim() === targetCtx.groupName.trim()) {
      const idx = draggedNode.stepIndex;
      if (targetCtx.insertIndex === idx || targetCtx.insertIndex === idx + 1) return false;
    }
    return true;
  }

  // Spine drop target
  if (isContainer && draggedLoc.sequenceKind !== "root") {
    return false;
  }
  if (
    draggedLoc.sequenceKind === "root" &&
    targetCtx.insertIndex >= draggedNode.subtreeMinIndex &&
    targetCtx.insertIndex <= draggedNode.subtreeMaxIndex + 1
  ) {
    return false;
  }
  return true;
}

/**
 * Move `draggedStepId` to `targetCtx` (reordering within the root spine or moving between
 * branch/error/parallel containers while preserving step prompts and control-flow links).
 */
export function moveStepToContext(
  doc: EditableWorkflowDoc,
  draggedStepId: string,
  targetCtx: FlowInsertContext,
): { nextDoc: EditableWorkflowDoc; selectId: string } | null {
  if (!canDropStepIntoContext(doc, draggedStepId, targetCtx)) return null;

  const tree = buildStructuredFlowTree(doc.steps);
  const draggedNode = tree.stepNodeById.get(draggedStepId);
  const draggedLoc = tree.siblingLocationByStepId.get(draggedStepId);
  const draggedIdx = doc.steps.findIndex((s) => s.id === draggedStepId);
  if (!draggedNode || !draggedLoc || draggedIdx < 0) return null;

  // Container subtrees (`branch` owning nested arm steps, loop headers) move as intact root siblings.
  const isContainer = draggedNode.subtreeMaxIndex > draggedNode.subtreeMinIndex;
  if (isContainer) {
    if (targetCtx.kind !== "spine" || draggedLoc.sequenceKind !== "root") return null;
    const siblingOffsets = draggedLoc.siblingStepIds.map((sid) => {
      const n = tree.stepNodeById.get(sid);
      return {
        id: sid,
        min: n?.subtreeMinIndex ?? 0,
        max: n?.subtreeMaxIndex ?? 0,
      };
    });
    const curPos = draggedLoc.indexInSiblings;
    let targetPos = siblingOffsets.findIndex((s) => targetCtx.insertIndex <= s.min);
    if (targetPos < 0) targetPos = siblingOffsets.length;
    const finalPos = targetPos > curPos ? targetPos - 1 : targetPos;
    const stepsNeeded = finalPos - curPos;
    if (stepsNeeded === 0) return null;

    let currentDoc: EditableWorkflowDoc = doc;
    const delta: -1 | 1 = stepsNeeded > 0 ? 1 : -1;
    for (let i = 0; i < Math.abs(stepsNeeded); i += 1) {
      const moved = moveStepInContext(currentDoc, draggedStepId, delta);
      if (!moved) break;
      currentDoc = moved;
    }
    return currentDoc === doc ? null : { nextDoc: currentDoc, selectId: draggedStepId };
  }

  // Leaf step: detach from current context, adjust target index, and re-insert into targetCtx.
  const origStep = doc.steps[draggedIdx];
  const savedPrompt = doc.prompts[draggedStepId];
  const del = deleteStepInContext(doc, draggedStepId);
  if (!del) return null;

  const adjIndex =
    targetCtx.insertIndex > draggedIdx
      ? Math.max(0, targetCtx.insertIndex - 1)
      : Math.max(0, targetCtx.insertIndex);

  const sanitizedStep: StepDefinition =
    targetCtx.kind === "spine"
      ? draggedLoc.sequenceKind !== "root" && origStep.type !== "branch" && origStep.type !== "end"
        ? { ...origStep, parallel: undefined, next: undefined, terminal: undefined }
        : { ...origStep, parallel: undefined }
      : { ...origStep, parallel: undefined };

  let adjustedCtx: FlowInsertContext;
  if (targetCtx.kind === "spine") {
    adjustedCtx = {
      kind: "spine",
      insertIndex: adjIndex,
      prevSubtreeStepIds: targetCtx.prevSubtreeStepIds?.filter((id) => id !== draggedStepId),
      nextSpineStepId:
        targetCtx.nextSpineStepId === draggedStepId ? null : targetCtx.nextSpineStepId,
    };
  } else if (targetCtx.kind === "branch_empty_arm") {
    adjustedCtx = { ...targetCtx, insertIndex: adjIndex };
  } else if (targetCtx.kind === "arm_sequence") {
    adjustedCtx = {
      ...targetCtx,
      insertIndex: adjIndex,
      prevStepId: targetCtx.prevStepId === draggedStepId ? null : targetCtx.prevStepId,
      nextStepId: targetCtx.nextStepId === draggedStepId ? null : targetCtx.nextStepId,
    };
  } else {
    adjustedCtx = { ...targetCtx, insertIndex: adjIndex };
  }

  const created: CreatedStepsPayload = {
    steps: [sanitizedStep],
    prompts: savedPrompt !== undefined ? { [draggedStepId]: savedPrompt } : {},
    selectId: draggedStepId,
  };
  return insertStepsInContext(del.nextDoc, adjustedCtx, created);
}

/** Flat reorder helper used by `WorkflowStepList` when dropping step `draggedStepId` before `insertIndex`. */
export function reorderStepFlat(
  steps: readonly StepDefinition[],
  draggedStepId: string,
  insertIndex: number,
): StepDefinition[] | null {
  const fromIdx = steps.findIndex((s) => s.id === draggedStepId);
  if (fromIdx < 0) return null;
  const bounded = Math.max(0, Math.min(insertIndex, steps.length));
  if (bounded === fromIdx || bounded === fromIdx + 1) return null;
  const toIdx = bounded > fromIdx ? bounded - 1 : bounded;
  const next = [...steps];
  const [moved] = next.splice(fromIdx, 1);
  if (!moved) return null;
  next.splice(toIdx, 0, moved);
  return next;
}
