import { L } from "../../lib/i18n";
import type {
  EvalCase,
  EvalCaseDiffStatus,
  EvalCaseResultRecord,
  EvalExpectation,
  EvalRunSummary,
  EvalSuiteSummary,
} from "../../store/types";
import type { BadgeVariant } from "../../ui";

export interface MergedEvalCaseRow {
  caseId: string;
  spec?: EvalCase;
  result?: EvalCaseResultRecord;
}

export function evalDiffBadgeSpec(status: EvalCaseDiffStatus): {
  variant: BadgeVariant;
  label: string;
} {
  switch (status) {
    case "regression":
      return { variant: "danger", label: L("Regression", "回归") };
    case "fixed":
      return { variant: "info", label: L("Fixed", "已修复") };
    case "unchanged_fail":
      return { variant: "warn", label: L("Still failing", "持续失败") };
    case "unchanged_pass":
      return { variant: "neutral", label: L("Unchanged", "无变化") };
    case "new":
      return { variant: "accent", label: L("New", "新增") };
  }
}

export function evalAssertionLabel(kind: string): string {
  switch (kind) {
    case "status":
      return L("Status", "状态");
    case "citations_include":
      return L("Citations", "引用");
    case "sql_result":
      return L("SQL result", "SQL 结果");
    case "side_effect_args":
      return L("Side-effect args", "副作用参数");
    case "output_contains":
      return L("Contains", "包含文本");
    case "output_matches":
      return L("Regex", "正则匹配");
    case "output_equals":
      return L("Equals", "精确匹配");
    case "judge":
      return L("LLM Judge", "LLM 评审");
    default:
      return kind;
  }
}

export function buildEvalCaseRows(
  suite: EvalSuiteSummary | null,
  run: EvalRunSummary | null,
): MergedEvalCaseRow[] {
  const byCase = new Map<string, EvalCaseResultRecord>();
  for (const res of run?.cases ?? []) {
    byCase.set(res.case_id, res);
  }
  const rows: MergedEvalCaseRow[] = [];
  const seen = new Set<string>();
  for (const spec of suite?.cases ?? []) {
    seen.add(spec.id);
    rows.push({ caseId: spec.id, spec, result: byCase.get(spec.id) });
  }
  for (const res of run?.cases ?? []) {
    if (!seen.has(res.case_id)) {
      rows.push({ caseId: res.case_id, result: res });
    }
  }
  return rows;
}

export function summarizeExpectedChecks(expect: EvalExpectation): string[] {
  const checks: string[] = [];
  if (expect.status) checks.push(`status=${expect.status}`);
  if ((expect.citations_include?.length ?? 0) > 0) {
    const conns = expect.citations_include!.map((c) => c.connection).join(", ");
    checks.push(`citations_include (${conns})`);
  }
  if (expect.sql_result) checks.push(`sql_result (${expect.sql_result.connection})`);
  if ((expect.output_contains?.length ?? 0) > 0) {
    checks.push(`output_contains (${expect.output_contains!.length})`);
  }
  if (expect.output_matches) checks.push(`output_matches /${expect.output_matches.regex}/`);
  if (expect.output_equals) checks.push("output_equals");
  if (expect.side_effect_args) {
    const items = Array.isArray(expect.side_effect_args)
      ? expect.side_effect_args
      : [expect.side_effect_args];
    checks.push(`side_effect_args (${items.map((i) => i.tool).join(", ")})`);
  }
  if (expect.judge) checks.push(`judge >= ${expect.judge.pass_score.toFixed(2)}`);
  return checks;
}

export function formatInputPreview(input: unknown): string {
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    const q = obj.question ?? obj.query ?? obj.prompt ?? obj.message ?? obj.text;
    if (typeof q === "string" && q.trim()) return q.trim();
  }
  try {
    return JSON.stringify(input);
  } catch {
    return String(input);
  }
}
