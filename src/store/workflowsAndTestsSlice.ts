import { L } from "../lib/i18n";
import { pushToast } from "../ui";
import { refreshTools } from "./registrySlice";
import { refreshOverviewProblems, refreshSchedules } from "./schedulesAndSystemSlice";
import {
  apiJson,
  getActiveWorkspaceId,
  getSelectedWorkflowName,
  getWorkflowDetail,
  getWorkflowDraft,
  getWorkflowDraftRevision,
  storeSignals,
} from "./state";
import type {
  ConversationResponse,
  RunDetail,
  RunTestsSummary,
  SaveTestCaseResult,
  TestFileDiagnostic,
  TriggerSkipEvent,
  WorkflowAutorunState,
  WorkflowDetail,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
} from "./types";

export async function refreshWorkflows(workspaceId: string = getActiveWorkspaceId()) {
  const res = await apiJson<{ workflows: WorkflowSummary[] }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows`,
  );
  storeSignals.workflows.set(res.workflows);
  const current = getSelectedWorkflowName();
  const stillExists = current && res.workflows.some((w) => w.name === current);
  const prevDetail = getWorkflowDetail();
  const draftIsDirty = prevDetail !== null && getWorkflowDraft() !== prevDetail.raw_markdown;
  const editorOpen = storeSignals.workflowEditorOpen();
  if (!stillExists) {
    if (res.workflows.length > 0) {
      const nextName = res.workflows[0].name;
      if (editorOpen) {
        await openWorkflow(nextName, workspaceId);
      } else {
        storeSignals.selectedWorkflowName.set(nextName);
        storeSignals.workflowDetail.set(null);
        storeSignals.workflowDraft.set("");
      }
    } else {
      storeSignals.selectedWorkflowName.set(null);
      storeSignals.workflowDetail.set(null);
      storeSignals.workflowDraft.set("");
    }
  } else if (current) {
    if (editorOpen) {
      if (prevDetail === null) {
        await openWorkflow(current, workspaceId);
      } else if (!draftIsDirty) {
        await refreshActiveWorkflowDiagnostics(workspaceId);
      } else {
        void validateWorkflowDraft(getWorkflowDraft(), current, workspaceId);
      }
    } else if (prevDetail !== null && !draftIsDirty) {
      storeSignals.workflowDetail.set(null);
      storeSignals.workflowDraft.set("");
    }
  }
}

export async function openWorkflow(name: string, workspaceId: string = getActiveWorkspaceId()) {
  const switchingWorkflow =
    getSelectedWorkflowName() !== name || getActiveWorkspaceId() !== workspaceId;
  const draftRevAtStart = getWorkflowDraftRevision();
  storeSignals.selectedWorkflowName.set(name);
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(name)}`,
  );
  if (getSelectedWorkflowName() !== name || getActiveWorkspaceId() !== workspaceId) {
    return;
  }
  if (!switchingWorkflow && getWorkflowDraftRevision() !== draftRevAtStart) {
    return;
  }
  storeSignals.workflowDetail.set(res.workflow);
  storeSignals.workflowDraft.set(res.workflow.raw_markdown);
}

export async function refreshActiveWorkflowDiagnostics(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  if (workspaceId !== getActiveWorkspaceId()) return;
  const cur = getWorkflowDetail();
  const curName = cur?.name ?? getSelectedWorkflowName();
  if (!cur || !curName) return;

  const draftAtStart = getWorkflowDraft();
  const draftIsDirty = draftAtStart !== cur.raw_markdown;

  if (draftIsDirty) {
    await validateWorkflowDraft(draftAtStart, curName, workspaceId);
    return;
  }

  try {
    const res = await apiJson<{ workflow: WorkflowDetail }>(
      "GET",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(curName)}`,
    );
    if (getActiveWorkspaceId() !== workspaceId) return;
    const latest = getWorkflowDetail();
    if (!latest || latest.file_name !== cur.file_name || getSelectedWorkflowName() !== curName) {
      return;
    }
    const editedDuringFetch = getWorkflowDraft() !== latest.raw_markdown;
    if (editedDuringFetch) {
      storeSignals.workflowDetail.set({
        ...latest,
        diagnostics: res.workflow.diagnostics,
        token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
        autorun_state: res.workflow.autorun_state ?? latest.autorun_state,
      });
      void validateWorkflowDraft(getWorkflowDraft(), curName, workspaceId);
      return;
    }
    storeSignals.workflowDetail.set({
      ...latest,
      diagnostics: res.workflow.diagnostics,
      token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
      autorun_state: res.workflow.autorun_state ?? latest.autorun_state,
      inputs: res.workflow.inputs,
      parsed: res.workflow.parsed,
    });
  } catch {
    // ignore transient refresh failure
  }
}

export async function validateWorkflowDraft(
  content: string,
  name?: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<WorkflowDetail | null> {
  const expectedName = name ?? getSelectedWorkflowName();
  try {
    const res = await apiJson<{ workflow: WorkflowDetail }>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/validate`,
      { content, name },
    );
    if (
      expectedName &&
      getSelectedWorkflowName() === expectedName &&
      workspaceId === getActiveWorkspaceId()
    ) {
      const prev = getWorkflowDetail();
      storeSignals.workflowDetail.set({
        ...res.workflow,
        raw_markdown: prev ? prev.raw_markdown : res.workflow.raw_markdown,
        file_name: prev ? prev.file_name : res.workflow.file_name,
        token_budget_status: res.workflow.token_budget_status ?? prev?.token_budget_status,
        autorun_state: res.workflow.autorun_state ?? prev?.autorun_state,
      });
    }
    return res.workflow;
  } catch {
    return null;
  }
}

export async function saveWorkflow(
  name: string,
  content: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<WorkflowDetail> {
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "PUT",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(name)}`,
    { content },
  );
  storeSignals.workflowDetail.set(res.workflow);
  storeSignals.workflowDraft.set(res.workflow.raw_markdown);
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshWorkspaceTests(workspaceId),
    refreshTools(workspaceId),
  ]);
  pushToast({ title: L(`Saved ${name}.md`, `已保存 ${name}.md`), tone: "success" });
  return res.workflow;
}

export async function refreshWorkspaceTests(
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  try {
    const res = await apiJson<{
      suites: WorkflowTestSuiteSummary[];
      diagnostics: TestFileDiagnostic[];
    }>("GET", `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/tests`);
    storeSignals.workspaceTestSuites.set(res.suites ?? []);
    storeSignals.workspaceTestDiagnostics.set(res.diagnostics ?? []);
  } catch {
    // ignore if workspace not yet ready
  }
}

export async function runWorkflowTests(opts?: {
  workspaceId?: string;
  workflow?: string;
  caseName?: string;
  includeCallers?: boolean;
}): Promise<RunTestsSummary> {
  const wsId = opts?.workspaceId ?? getActiveWorkspaceId();
  storeSignals.testsRunning.set(true);
  try {
    const summary = await apiJson<RunTestsSummary>(
      "POST",
      `/api/v1/workspaces/${encodeURIComponent(wsId)}/tests/run`,
      {
        workflow: opts?.workflow,
        case: opts?.caseName,
        include_callers: Boolean(opts?.includeCallers),
      },
    );
    await refreshWorkspaceTests(wsId);
    storeSignals.testsRunning.set(false);
    storeSignals.lastTestRunSummary.set(summary);
    storeSignals.testResultsByKey.update((prev) => {
      const next = { ...prev };
      for (const r of summary.results) {
        next[`${r.workflow}::${r.case}`] = r;
      }
      return next;
    });
    return summary;
  } finally {
    storeSignals.testsRunning.set(false);
  }
}

export async function saveRunAsTestCase(
  traceId: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<SaveTestCaseResult> {
  const saved = await apiJson<SaveTestCaseResult>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/runs/${encodeURIComponent(traceId)}/save-test`,
  );
  await refreshWorkspaceTests(workspaceId);
  return saved;
}

export async function createWorkflow(
  name: string,
  content?: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  const res = await apiJson<{ workflow: WorkflowDetail }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows`,
    { name, content: content || undefined },
  );
  await Promise.all([refreshWorkflows(workspaceId), refreshTools(workspaceId)]);
  storeSignals.selectedWorkflowName.set(res.workflow.name);
  storeSignals.workflowDetail.set(res.workflow);
  storeSignals.workflowDraft.set(res.workflow.raw_markdown);
  pushToast({
    title: L(`Created ${res.workflow.file_name}`, `已创建 ${res.workflow.file_name}`),
    tone: "success",
  });
}

export async function deleteWorkflow(
  workflowName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<void> {
  await apiJson<{ deleted: string }>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}`,
  );
  if (getSelectedWorkflowName() === workflowName) {
    storeSignals.selectedWorkflowName.set(null);
    storeSignals.workflowDetail.set(null);
    storeSignals.workflowDraft.set("");
    storeSignals.workflowEditorOpen.set(false);
  }
  await Promise.all([refreshWorkflows(workspaceId), refreshTools(workspaceId)]);
  pushToast({
    title: L(`Deleted workflow ${workflowName}`, `已删除工作流 ${workflowName}`),
    tone: "info",
  });
}

export async function fetchWorkflowConversation(
  workflowName: string,
  key: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<ConversationResponse> {
  return await apiJson<ConversationResponse>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}/conversations/${encodeURIComponent(key)}`,
  );
}

export async function deleteWorkflowConversation(
  workflowName: string,
  key: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<{ ok: boolean; workspace_id: string; workflow: string; key: string; deleted: number }> {
  const res = await apiJson<{
    ok: boolean;
    workspace_id: string;
    workflow: string;
    key: string;
    deleted: number;
  }>(
    "DELETE",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}/conversations/${encodeURIComponent(key)}`,
  );
  storeSignals.conversationRevision.update((n) => n + 1);
  return res;
}

export async function resumeWorkflowAutorun(
  workflowName: string,
  workspaceId: string = getActiveWorkspaceId(),
): Promise<WorkflowAutorunState> {
  const res = await apiJson<{ ok: boolean; autorun_state: WorkflowAutorunState }>(
    "POST",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/workflows/${encodeURIComponent(workflowName)}/autorun/resume`,
  );
  const nextState = res.autorun_state;
  if (workspaceId === getActiveWorkspaceId()) {
    storeSignals.workflows.update((list) =>
      list.map((w) => (w.name === workflowName ? { ...w, autorun_state: nextState } : w)),
    );
    const cur = getWorkflowDetail();
    if (cur && cur.name === workflowName) {
      storeSignals.workflowDetail.set({ ...cur, autorun_state: nextState });
    }
  }
  storeSignals.scheduleStatuses.update((list) =>
    list.map((s) =>
      s.workspace_id === workspaceId && s.workflow_name === workflowName
        ? { ...s, autorun_state: nextState }
        : s,
    ),
  );
  await Promise.all([
    refreshWorkflows(workspaceId),
    refreshSchedules(),
    refreshOverviewProblems(),
  ]);
  return nextState;
}

export async function fetchWorkspaceAutorunSkips(
  workspaceId: string = getActiveWorkspaceId(),
  opts?: { since?: string; workflow?: string; limit?: number },
): Promise<TriggerSkipEvent[]> {
  const params = new URLSearchParams();
  if (opts?.since) params.set("since", opts.since);
  if (opts?.workflow) params.set("workflow", opts.workflow);
  if (opts?.limit !== undefined) params.set("limit", String(opts.limit));
  const qs = params.toString();
  const res = await apiJson<{ skips: TriggerSkipEvent[] }>(
    "GET",
    `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/autorun/skips${qs ? `?${qs}` : ""}`,
  );
  return res.skips ?? [];
}

export async function fetchRunDetail(traceId: string): Promise<RunDetail> {
  const res = await apiJson<{ detail?: RunDetail } | RunDetail>(
    "GET",
    `/api/v1/runs/${encodeURIComponent(traceId)}`,
  );
  return ("detail" in res && res.detail ? res.detail : res) as RunDetail;
}
