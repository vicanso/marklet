import { batch, untracked } from "nsh";
import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { refreshConnections } from "./connectionsSlice";
import { refreshWorkspaceEvals } from "./evalsAndFeedbackSlice";
import { refreshTools } from "./registrySlice";
import { refreshSessions, selectTrace } from "./runsAndEventsSlice";
import { refreshOverviewProblems, refreshSchedules } from "./schedulesAndSystemSlice";
import { apiJson, getActiveWorkspaceId, storeSignals } from "./state";
import type {
  CandidateDetail,
  EvolveDialogLaunchIntent,
  EvolveWorkflowRequest,
  EvolveWorkflowResponse,
  RevertMode,
  RevisionDetail,
  RevisionsDialogLaunchIntent,
  RevisionSummary,
} from "./types";
import { openWorkflow, refreshWorkflows, refreshWorkspaceTests } from "./workflowsAndTestsSlice";

let evolveIntentSeq = 0;
let revisionsIntentSeq = 0;

/** Open the Evolve Workflow dialog with optional target workflow and seed context. */
export function openEvolveDialog(intent?: Omit<EvolveDialogLaunchIntent, "seq">): void {
  evolveIntentSeq += 1;
  batch(() => {
    storeSignals.evolveLaunchIntent.set(
      intent ? { ...intent, seq: evolveIntentSeq } : { seq: evolveIntentSeq },
    );
    storeSignals.evolveDialogOpen.set(true);
  });
}

/** Close the Evolve Workflow dialog and clear its transient launch intent. */
export function closeEvolveDialog(): void {
  batch(() => {
    storeSignals.evolveDialogOpen.set(false);
    storeSignals.evolveLaunchIntent.set(null);
  });
}

/** Open the Workspace Revisions & Revert dialog, optionally pre-filtered to a workflow. */
export function openRevisionsDialog(intent?: Omit<RevisionsDialogLaunchIntent, "seq">): void {
  revisionsIntentSeq += 1;
  batch(() => {
    storeSignals.selectedRevisionDetail.set(null);
    storeSignals.stagedRevertCandidate.set(null);
    storeSignals.revisionsLaunchIntent.set(
      intent ? { ...intent, seq: revisionsIntentSeq } : { seq: revisionsIntentSeq },
    );
    storeSignals.revisionsDialogOpen.set(true);
  });
}

/** Close the Workspace Revisions dialog and clear staged transient selection. */
export function closeRevisionsDialog(): void {
  batch(() => {
    storeSignals.revisionsDialogOpen.set(false);
    storeSignals.revisionsLaunchIntent.set(null);
    storeSignals.selectedRevisionDetail.set(null);
    storeSignals.stagedRevertCandidate.set(null);
  });
}

/** Refresh workflows, tools, connections, schedules, tests, evals, and active editor state after a Candidate goes live. */
export async function refreshAfterCandidatePromotion(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshTools(workspaceId),
    refreshConnections(workspaceId).catch(() => {}),
    refreshWorkspaceTests(workspaceId),
    refreshWorkspaceEvals(workspaceId),
    refreshSchedules(workspaceId),
    refreshOverviewProblems(),
  ]);
  const editorOpen = untracked(storeSignals.workflowEditorOpen);
  const selectedName = untracked(storeSignals.selectedWorkflowName);
  const detail = untracked(storeSignals.workflowDetail);
  const isDirty = detail !== null && untracked(storeSignals.workflowDraft) !== detail.raw_markdown;
  if (editorOpen && selectedName && !isDirty && workspaceId === untracked(getActiveWorkspaceId)) {
    await openWorkflow(selectedName, workspaceId).catch(() => {});
  }
}

/**
 * Start a `builtin.evolve_workflow` run (`POST /api/v1/workspaces/{id}/workflows/{name}/evolve`)
 * and optionally navigate straight to the live Run detail.
 */
export async function evolveWorkflow(opts: {
  workspaceId?: string;
  workflowName: string;
  requirement: string;
  seedRunId?: string;
  feedbackId?: string;
  gapQuery?: string;
  sampleInput?: Record<string, unknown>;
  model?: string;
  navigateToRun?: boolean;
}): Promise<EvolveWorkflowResponse> {
  const wsId = opts.workspaceId ?? getActiveWorkspaceId();
  const payload: EvolveWorkflowRequest = {
    requirement: opts.requirement,
    ...(opts.seedRunId?.trim() ? { seed_run_id: opts.seedRunId.trim() } : {}),
    ...(opts.feedbackId?.trim() ? { feedback_id: opts.feedbackId.trim() } : {}),
    ...(opts.gapQuery?.trim() ? { gap_query: opts.gapQuery.trim() } : {}),
    ...(opts.sampleInput !== undefined ? { sample_input: opts.sampleInput } : {}),
    ...(opts.model?.trim() ? { model: opts.model.trim() } : {}),
  };
  const res = await apiJson<EvolveWorkflowResponse>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(wsId)}/workflows/${encodeURIComponent(opts.workflowName)}/evolve`,
    payload,
  );
  batch(() => {
    storeSignals.evolveDialogOpen.set(false);
    storeSignals.evolveLaunchIntent.set(null);
    if (opts.navigateToRun !== false) {
      storeSignals.selectedTraceId.set(res.trace_id);
      storeSignals.section.set("sessions");
      storeSignals.runDetailOpen.set(true);
    }
  });
  await refreshSessions({ silent: true });
  if (opts.navigateToRun !== false) {
    await selectTrace(res.trace_id);
  }
  pushToast({
    title: L("Started workflow evolution", "已启动工作流优化运行"),
    description: res.target_workflow,
    tone: "info",
    timeoutMs: 3000,
  });
  return res;
}

/** Fetch isolated Candidate details including multi-file diffs and L1/L2/L3 verification report. */
export async function fetchCandidate(
  candidateId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<CandidateDetail> {
  const res = await apiJson<{ candidate: CandidateDetail }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/candidates/${encodeURIComponent(candidateId)}`,
  );
  storeSignals.activeCandidateById.update((prev) => ({
    ...prev,
    [candidateId]: res.candidate,
  }));
  return res.candidate;
}

/** Discard a staged Candidate without touching live workspace files. */
export async function discardCandidate(
  candidateId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<boolean> {
  const res = await apiJson<{ ok: boolean }>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/candidates/${encodeURIComponent(candidateId)}`,
  );
  batch(() => {
    storeSignals.activeCandidateById.update((prev) => {
      if (!(candidateId in prev)) return prev;
      const next = { ...prev };
      delete next[candidateId];
      return next;
    });
    const staged = untracked(storeSignals.stagedRevertCandidate);
    if (staged?.candidate_id === candidateId) {
      storeSignals.stagedRevertCandidate.set(null);
    }
  });
  return Boolean(res.ok);
}

/** Promote a verified Candidate into live workspace files and record its Revision. */
export async function promoteCandidate(
  candidateId: string,
  opts?: { summary?: string; workspaceId?: string },
): Promise<RevisionDetail> {
  const wsId = opts?.workspaceId ?? getActiveWorkspaceId();
  const res = await apiJson<{ revision: RevisionDetail }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(wsId)}/candidates/${encodeURIComponent(candidateId)}/promote`,
    opts?.summary?.trim() ? { summary: opts.summary.trim() } : {},
  );
  batch(() => {
    storeSignals.activeCandidateById.update((prev) => {
      if (!(candidateId in prev)) return prev;
      const next = { ...prev };
      delete next[candidateId];
      return next;
    });
    const staged = untracked(storeSignals.stagedRevertCandidate);
    if (staged?.candidate_id === candidateId) {
      storeSignals.stagedRevertCandidate.set(null);
    }
    storeSignals.selectedRevisionDetail.set(res.revision);
  });
  await Promise.all([
    refreshAfterCandidatePromotion(wsId),
    refreshRevisions({ workspaceId: wsId }),
  ]);
  pushToast({
    title: L("Switched workspace to revision", "已切换工作区至新修订版本"),
    description: res.revision.revision.summary || res.revision.revision.revision_id,
    tone: "success",
  });
  return res.revision;
}

/** List immutable workspace Revisions, optionally filtered by target workflow and limit. */
export async function refreshRevisions(opts?: {
  workspaceId?: string;
  workflow?: string;
  limit?: number;
}): Promise<RevisionSummary[]> {
  const wsId = opts?.workspaceId ?? getActiveWorkspaceId();
  const params: string[] = [];
  if (opts?.workflow?.trim()) {
    params.push(`workflow=${encodeURIComponent(opts.workflow.trim())}`);
  }
  if (typeof opts?.limit === "number" && opts.limit > 0) {
    params.push(`limit=${encodeURIComponent(String(opts.limit))}`);
  }
  const query = params.length > 0 ? `?${params.join("&")}` : "";
  storeSignals.revisionsLoading.set(true);
  try {
    const res = await apiJson<{ revisions: RevisionSummary[] }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(wsId)}/revisions${query}`,
    );
    const list = res.revisions ?? [];
    if (wsId === untracked(getActiveWorkspaceId)) {
      storeSignals.revisions.set(list);
    }
    return list;
  } finally {
    storeSignals.revisionsLoading.set(false);
  }
}

/** Fetch full diffs, verification report, and file snapshots for a Revision. */
export async function fetchRevisionDetail(
  revisionId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<RevisionDetail> {
  const res = await apiJson<{ revision: RevisionDetail }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/revisions/${encodeURIComponent(revisionId)}`,
  );
  storeSignals.selectedRevisionDetail.set(res.revision);
  return res.revision;
}

/** Capture a manual immutable snapshot Revision of the workspace mutable closure. */
export async function createRevisionSnapshot(opts?: {
  workspaceId?: string;
  workflow?: string;
  summary?: string;
}): Promise<RevisionDetail> {
  const wsId = opts?.workspaceId ?? getActiveWorkspaceId();
  const res = await apiJson<{ revision: RevisionDetail }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(wsId)}/revisions/snapshot`,
    {
      ...(opts?.workflow?.trim() ? { workflow: opts.workflow.trim() } : {}),
      ...(opts?.summary?.trim() ? { summary: opts.summary.trim() } : {}),
    },
  );
  storeSignals.selectedRevisionDetail.set(res.revision);
  await refreshRevisions({ workspaceId: wsId, workflow: opts?.workflow });
  pushToast({
    title: L("Snapshot created", "已创建修订快照"),
    description: res.revision.revision.summary || res.revision.revision.revision_id,
    tone: "success",
  });
  return res.revision;
}

/** Stage and validate a Revert Candidate for a target Revision without touching live files yet. */
export async function stageRevisionRevert(
  revisionId: string,
  opts?: { workspaceId?: string; mode?: RevertMode },
): Promise<CandidateDetail> {
  const wsId = opts?.workspaceId ?? getActiveWorkspaceId();
  const res = await apiJson<{ candidate: CandidateDetail }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(wsId)}/revisions/${encodeURIComponent(revisionId)}/revert`,
    opts?.mode ? { mode: opts.mode } : {},
  );
  batch(() => {
    storeSignals.stagedRevertCandidate.set(res.candidate);
    storeSignals.activeCandidateById.update((prev) => ({
      ...prev,
      [res.candidate.candidate_id]: res.candidate,
    }));
  });
  return res.candidate;
}
