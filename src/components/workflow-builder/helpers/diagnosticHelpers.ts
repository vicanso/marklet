import type { ParsedWorkflow, WorkflowDiagnostic } from "../../../store/types";

export interface ResolvedStepDiagnostic {
  diag: WorkflowDiagnostic;
  stepId: string | null;
  stepIndex: number | null;
}

const STEP_MSG_PATTERNS = [
  /\b[Ss]tep\s+`([^`]+)`/,
  /ending\s+at\s+`([^`]+)`/,
  /##\s*([A-Za-z0-9_.-]+)/,
  /\bmember\s+`([^`]+)`/,
];

/** Maps a workflow diagnostic to its owning step (`stepId` + 0-based `stepIndex`) when identifiable. */
export function resolveDiagnosticStep(
  diag: WorkflowDiagnostic,
  parsed?: ParsedWorkflow | null,
): ResolvedStepDiagnostic {
  if (!parsed || parsed.is_single_prompt || !Array.isArray(parsed.steps) || parsed.steps.length === 0) {
    return { diag, stepId: null, stepIndex: null };
  }

  const indexByStepId = new Map(parsed.steps.map((s, i) => [s.id, i]));
  const matchStep = (candidate: string | null | undefined): ResolvedStepDiagnostic | null => {
    if (!candidate) return null;
    const idx = indexByStepId.get(candidate);
    if (idx === undefined) return null;
    return { diag, stepId: candidate, stepIndex: idx };
  };

  // Priority 1: Exact 0-based line match against step YAML header or prompt section heading
  if (parsed.step_lines) {
    for (const [id, ln] of Object.entries(parsed.step_lines)) {
      if (ln === diag.line) {
        const hit = matchStep(id);
        if (hit) return hit;
      }
    }
  }
  if (parsed.prompts) {
    for (const [id, sec] of Object.entries(parsed.prompts)) {
      if (sec?.line === diag.line) {
        const hit = matchStep(id);
        if (hit) return hit;
      }
    }
  }

  // Priority 2: Extract step identifier mentioned in diagnostic message
  for (const re of STEP_MSG_PATTERNS) {
    const m = re.exec(diag.message);
    const hit = matchStep(m?.[1]);
    if (hit) return hit;
  }

  // Priority 3: Line span match within YAML step blocks or Markdown prompt sections
  const inFrontmatter =
    typeof parsed.frontmatter_end_line !== "number" || diag.line < parsed.frontmatter_end_line;
  if (inFrontmatter && parsed.step_lines) {
    let bestId: string | null = null;
    let bestLine = -1;
    for (const [id, ln] of Object.entries(parsed.step_lines)) {
      if (typeof ln === "number" && ln <= diag.line && ln > bestLine && indexByStepId.has(id)) {
        bestId = id;
        bestLine = ln;
      }
    }
    const hit = matchStep(bestId);
    if (hit) return hit;
  } else if (!inFrontmatter && parsed.prompts) {
    let bestId: string | null = null;
    let bestLine = -1;
    for (const [id, sec] of Object.entries(parsed.prompts)) {
      if (
        sec &&
        typeof sec.line === "number" &&
        sec.line <= diag.line &&
        sec.line > bestLine &&
        indexByStepId.has(id)
      ) {
        bestId = id;
        bestLine = sec.line;
      }
    }
    const hit = matchStep(bestId);
    if (hit) return hit;
  }

  return { diag, stepId: null, stepIndex: null };
}

/** Resolves all workflow diagnostics to their associated steps (preserving order). */
export function resolveWorkflowDiagnostics(
  diagnostics: WorkflowDiagnostic[],
  parsed?: ParsedWorkflow | null,
): ResolvedStepDiagnostic[] {
  return diagnostics.map((d) => resolveDiagnosticStep(d, parsed));
}
