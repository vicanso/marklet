import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  Actor,
  DismissKnowledgeGapResult,
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
  FeedbackRating,
  FeedbackRecord,
  FeedbackSource,
  KnowledgeGapsResponse,
  RunEvalsSummary,
  SaveEvalCaseResult,
} from "./types";

export async function refreshWorkspaceEvals(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  try {
    const res = await apiJson<{
      suites: EvalSuiteSummary[];
      diagnostics: EvalFileDiagnostic[];
    }>("GET", `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/evals`);
    storeSignals.workspaceEvalSuites.set(res.suites ?? []);
    storeSignals.workspaceEvalDiagnostics.set(res.diagnostics ?? []);
  } catch {
    // ignore if workspace not yet ready
  }
}

export async function refreshEvalResults(
  workflow: string,
  limit = 20,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<EvalRunSummary[]> {
  try {
    const res = await apiJson<{ workflow: string; runs: EvalRunSummary[] }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/evals/${encodeURIComponent(workflow)}/results?limit=${encodeURIComponent(String(limit))}`,
    );
    const runs = res.runs ?? [];
    storeSignals.evalRunsByWorkflow.update((prev) => ({
      ...prev,
      [workflow]: runs,
    }));
    return runs;
  } catch {
    return storeSignals.evalRunsByWorkflow()[workflow] ?? [];
  }
}

export async function runWorkflowEvals(opts: {
  workspaceId?: string;
  workflow: string;
  caseId?: string;
  model?: string;
}): Promise<RunEvalsSummary> {
  const wsId = opts.workspaceId ?? getActiveWorkspaceId();
  storeSignals.evalsRunning.set(true);
  try {
    const summary = await apiJson<RunEvalsSummary>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(wsId)}/evals/${encodeURIComponent(opts.workflow)}/run`,
      {
        case: opts.caseId || undefined,
        model: opts.model || undefined,
      },
    );
    await Promise.all([
      refreshWorkspaceEvals(wsId),
      refreshEvalResults(opts.workflow, 20, wsId),
    ]);
    pushToast({
      title: L(
        `Eval finished: ${summary.passed} passed, ${summary.failed} failed`,
        `评测完成：${summary.passed} 通过，${summary.failed} 失败`,
      ),
      tone: summary.failed > 0 ? "warning" : "success",
    });
    return summary;
  } finally {
    storeSignals.evalsRunning.set(false);
  }
}

export async function saveRunAsEvalCase(
  workflow: string,
  runId: string,
  caseId?: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<SaveEvalCaseResult> {
  const res = await apiJson<SaveEvalCaseResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/evals/${encodeURIComponent(workflow)}/cases`,
    {
      run_id: runId,
      case_id: caseId?.trim() || undefined,
    },
  );
  await Promise.all([refreshWorkspaceEvals(workspaceId), refreshEvalResults(workflow, 20, workspaceId)]);
  pushToast({
    title: L(`Added "${res.case_id}" to eval suite`, `已将“${res.case_id}”加入评测集`),
    description: res.file,
    tone: "success",
  });
  return res;
}

export async function refreshRunFeedback(
  workspaceId: string,
  runId: string,
): Promise<FeedbackRecord[]> {
  try {
    const res = await apiJson<{ feedback: FeedbackRecord[] }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/feedback?run_id=${encodeURIComponent(runId)}&limit=50`,
    );
    const entries = res.feedback ?? [];
    storeSignals.feedbackByRunId.update((prev) => ({
      ...prev,
      [runId]: entries,
    }));
    return entries;
  } catch {
    return storeSignals.feedbackByRunId()[runId] ?? [];
  }
}

export async function submitRunFeedback(
  runId: string,
  opts: {
    rating: FeedbackRating;
    correction?: string;
    actor?: Actor;
    source?: FeedbackSource;
    workspaceId?: string;
  },
): Promise<FeedbackRecord> {
  const created = await apiJson<FeedbackRecord>(
    "POST",
    `/api/v1/runs/${encodeURIComponent(runId)}/feedback`,
    {
      rating: opts.rating,
      correction: opts.correction?.trim() || undefined,
      actor: opts.actor,
      source: opts.source ?? "studio",
    },
  );
  const wsId = opts.workspaceId ?? created.workspace_id ?? getActiveWorkspaceId();
  storeSignals.feedbackByRunId.update((prev) => {
    const existing = prev[runId] ?? [];
    return {
      ...prev,
      [runId]: [created, ...existing.filter((item) => item.id !== created.id)],
    };
  });
  void refreshKnowledgeGaps(wsId);
  pushToast({
    title:
      opts.rating === "up"
        ? L("Marked helpful feedback", "已记录正向反馈")
        : L("Saved feedback & correction", "已保存负向反馈与纠正建议"),
    tone: opts.rating === "up" ? "success" : "info",
  });
  return created;
}

export async function refreshKnowledgeGaps(
  workspaceId: string = getActiveWorkspaceId(),
  days = 30,
): Promise<KnowledgeGapsResponse | null> {
  storeSignals.knowledgeGapsLoading.set(true);
  try {
    const res = await apiJson<KnowledgeGapsResponse>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/knowledge-gaps?days=${encodeURIComponent(String(days))}`,
    );
    if (workspaceId === getActiveWorkspaceId()) {
      storeSignals.knowledgeGaps.set(res);
    }
    return res;
  } catch {
    return storeSignals.knowledgeGaps();
  } finally {
    storeSignals.knowledgeGapsLoading.set(false);
  }
}

export async function dismissKnowledgeGap(
  gapKey: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<DismissKnowledgeGapResult> {
  const res = await apiJson<DismissKnowledgeGapResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/knowledge-gaps/dismiss`,
    { gap_key: gapKey },
  );
  await refreshKnowledgeGaps(workspaceId);
  pushToast({
    title: L("Dismissed knowledge gap", "已忽略该知识缺口"),
    description:
      res.feedback_resolved > 0
        ? L(
            `Resolved ${res.feedback_resolved} feedback item(s)`,
            `已解决 ${res.feedback_resolved} 条反馈记录`,
          )
        : undefined,
    tone: "info",
  });
  return res;
}
