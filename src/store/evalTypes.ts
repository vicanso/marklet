import type { Actor } from "./types";

export type EvalCaseDiffStatus =
  | "regression"
  | "fixed"
  | "unchanged_pass"
  | "unchanged_fail"
  | "new";

export interface EvalAssertionOutcome {
  kind: string;
  passed: boolean;
  detail: string;
}

export interface EvalInterceptedCall {
  tool: string;
  arguments: unknown;
}

export interface EvalJudgeResult {
  score: number;
  pass_score: number;
  passed: boolean;
  reason: string;
}

export interface EvalCitationExpect {
  connection: string;
  path?: string | null;
  doc_id?: string | null;
}

export interface EvalSqlResultExpect {
  connection: string;
  contains_row: Record<string, unknown>;
}

export interface EvalOutputMatchesExpect {
  field?: string | null;
  regex: string;
}

export interface EvalOutputEqualsExpect {
  field?: string | null;
  value: unknown;
}

export interface EvalSideEffectArgCheck {
  tool: string;
  contains: unknown;
}

export interface EvalJudgeExpect {
  rubric: string;
  pass_score: number;
}

export interface EvalExpectation {
  status?: string | null;
  citations_include?: EvalCitationExpect[];
  sql_result?: EvalSqlResultExpect | null;
  output_contains?: string[];
  output_matches?: EvalOutputMatchesExpect | null;
  output_equals?: EvalOutputEqualsExpect | null;
  side_effect_args?: EvalSideEffectArgCheck | EvalSideEffectArgCheck[] | null;
  judge?: EvalJudgeExpect | null;
}

export interface EvalConversationConfig {
  key?: string | null;
  turns?: Array<{
    input: unknown;
    actor?: Actor | null;
  }>;
}

export interface EvalCase {
  id: string;
  input: unknown;
  actor?: Actor | null;
  conversation?: EvalConversationConfig | null;
  inputs?: Record<string, unknown>;
  expect: EvalExpectation;
}

export interface EvalFileDiagnostic {
  file_name: string;
  severity: "error" | "warning" | "info";
  code: string;
  message: string;
}

export interface EvalCaseResultRecord {
  eval_run_id?: string;
  workflow?: string;
  case_id: string;
  passed: boolean;
  trace_id?: string | null;
  diff_status: EvalCaseDiffStatus;
  failures: string[];
  assertions: EvalAssertionOutcome[];
  intercepted_calls: EvalInterceptedCall[];
  judge?: EvalJudgeResult | null;
  total_tokens: number;
  duration_ms: number;
}

export interface EvalRunSummary {
  id: string;
  workspace_id: string;
  workflow: string;
  model_override?: string | null;
  judge_model?: string | null;
  passed: number;
  failed: number;
  total_cases: number;
  total_tokens: number;
  duration_ms: number;
  created_at: string;
  cases: EvalCaseResultRecord[];
}

export interface EvalSuiteSummary {
  workflow: string;
  file_name: string;
  description?: string | null;
  model?: string | null;
  judge_model?: string | null;
  concurrency: number;
  max_tokens?: number | null;
  cases: EvalCase[];
  latest_run?: EvalRunSummary | null;
}

export interface RunEvalsSummary {
  targets: string[];
  diagnostics: EvalFileDiagnostic[];
  runs: EvalRunSummary[];
  results: EvalCaseResultRecord[];
  passed: number;
  failed: number;
}

export interface SaveEvalCaseResult {
  file: string;
  case_id: string;
  workflow_name: string;
  case: EvalCase;
}

export type FeedbackRating = "up" | "down";
export type FeedbackSource = "studio" | "api" | "tool";

export interface FeedbackRecord {
  id: string;
  workspace_id: string;
  run_id: string;
  rating: FeedbackRating;
  correction?: string | null;
  actor: Actor;
  source: FeedbackSource | string;
  created_at: string;
  resolved_at?: string | null;
}

export interface KnowledgeGapSignals {
  empty: number;
  citation: number;
  down: number;
}

export interface KnowledgeGapRunRef {
  trace_id: string;
  workflow_name: string;
  started_at: string;
  actor: Actor;
  error?: string | null;
  feedback_id?: string | null;
}

export interface KnowledgeGapGroup {
  group_key: string;
  sample_question: string;
  count: number;
  signals: KnowledgeGapSignals;
  latest_correction?: string | null;
  latest_runs: KnowledgeGapRunRef[];
  feedback_ids: string[];
}

export interface KnowledgeGapsResponse {
  days: number;
  total_unresolved_down: number;
  gaps: KnowledgeGapGroup[];
}

export interface DismissKnowledgeGapResult {
  dismissed: boolean;
  gap_key: string;
  feedback_resolved: number;
}
