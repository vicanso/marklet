export {
  computeFlowGeometry,
  computeParallelSpans,
  formatLoopBudgetCopy,
  stepDisplayLabel,
} from "../../lib/workflowDocument";
import type {
  RunDetail,
  RunRecord,
  StepDefinition,
  StepExecutionRecord,
} from "../../store/types";
import type { FlowEdge, LiveFlowOverlay } from "./types";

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
