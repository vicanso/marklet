import type { StepDefinition } from "../../../store/types";

export interface CaseRow {
  rowId: number;
  key: string;
  target: string;
}

let nextCaseRowId = 1;

export function createCaseRowId(): number {
  return nextCaseRowId++;
}

export function casesToRows(cases: Record<string, string> | undefined): CaseRow[] {
  const entries = Object.entries(cases ?? {});
  const ordered = [
    ...entries.filter(([k]) => k !== "default"),
    ...entries.filter(([k]) => k === "default"),
  ];
  return ordered.map(([key, target]) => ({
    rowId: createCaseRowId(),
    key,
    target,
  }));
}

export function rowsToCases(rows: CaseRow[], allowEmptyKey = false): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const k = row.key.trim();
    if (!k && (!allowEmptyKey || !row.target.trim())) continue;
    out[k] = row.target;
  }
  return out;
}

export interface BranchTailResolution {
  tailStepId: string | null;
  value: string;
  editable: boolean;
}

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

function collectAllBranchTargets(steps: StepDefinition[]): Set<string> {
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
 * Mirror `workflow.rs` linear fallthrough walk to find the tail step controlled by
 * a branch case's `"Then"` selector.
 */
export function resolveBranchCaseTail(
  steps: StepDefinition[],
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
  steps: StepDefinition[],
  tailStepId: string,
  choice: string,
): StepDefinition[] {
  if (!tailStepId || !choice || choice === "__fallthrough__") return steps;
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
  steps: StepDefinition[],
  caseTargets: string[],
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
