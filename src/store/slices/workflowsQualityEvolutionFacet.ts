import { type Accessor, batch, computed, signal, untracked } from "nsh";
import { L } from "../../lib/i18n";
import { createWorkflowEditorLocalState } from "../../pages/workflows/editorTypes";
import { pushToast } from "../../ui";
import type { DaemonPort } from "../ports/daemonRoutes";
import type {
  CandidateDetail,
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
  EvolveWorkflowResponse,
  FeedbackRating,
  FeedbackRecord,
  FeedbackSource,
  KnowledgeGapsResponse,
  ModelConfig,
  RevertMode,
  RevisionDetail,
  RevisionSummary,
  RunEvalsSummary,
  RunTestsSummary,
  SaveEvalCaseResult,
  SaveTestCaseResult,
  SecretInfo,
  TestCaseResult,
  TestFileDiagnostic,
  TriggerConfig,
  TriggerSkipEvent,
  WorkflowAutorunState,
  WorkflowDetail,
  WorkflowDiagnostic,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
} from "../protocolTypes";
import type {
  EvolveDialogLaunchIntent,
  RevisionsDialogLaunchIntent,
  WorkflowDirectoryFilter,
  WorkflowPaneTab,
} from "../uiTypes";

export interface WorkflowsQualityEvolutionDeps {
  daemon: DaemonPort;
  getActiveWorkspaceId: () => string;
  invalidateCandidatePromoted: (workspaceId: string) => Promise<void>;
  refreshSchedules: (workspaceId?: string) => Promise<unknown>;
  refreshOverviewProblems: (workspaceId?: string) => Promise<unknown>;
  onOpenRunDetail?: (traceId: string) => Promise<unknown> | void;
  onWorkflowDeleted?: (workflowName: string) => void;
}

/**
 * Instance-scoped state & daemon operations for Workflows (definitions, diagnostics,
 * autorun/skips), Tests, Evals, Run Feedback, Knowledge Gaps, and Evolution/Revisions.
 * Transient editor form/draft signals stay out of the store (`editorTypes.ts`).
 */
export function createWorkflowsQualityEvolutionFacet(deps: WorkflowsQualityEvolutionDeps) {
  // ── Workflows ──
  const workflows = signal<WorkflowSummary[]>([]);
  const selectedWorkflowName = signal<string | null>(null);
  const selectedWorkflow = signal<WorkflowDetail | null>(null);
  const workflowDiagnostics = signal<WorkflowDiagnostic[]>([]);
  const workflowDraft = signal<string>("");
  const directoryFilter = signal<WorkflowDirectoryFilter>("all");
  const paneTab = signal<WorkflowPaneTab>("run");
  const chooserOpen = signal(false);
  const conversationRevision = signal(0);
  const autorunSkips = signal<TriggerSkipEvent[]>([]);

  // ── Tests ──
  const testSuites = signal<WorkflowTestSuiteSummary[]>([]);
  const testDiagnostics = signal<TestFileDiagnostic[]>([]);
  const testResultsByKey = signal<Record<string, TestCaseResult>>({});
  const lastTestRunSummary = signal<RunTestsSummary | null>(null);
  const testsRunning = signal(false);

  // ── Evals, Feedback & Knowledge Gaps ──
  const evalSuites = signal<EvalSuiteSummary[]>([]);
  const evalDiagnostics = signal<EvalFileDiagnostic[]>([]);
  const evalRunsByWorkflow = signal<Record<string, EvalRunSummary[]>>({});
  const evalsRunning = signal(false);
  const feedbackByRunId = signal<Record<string, FeedbackRecord[]>>({});
  const knowledgeGaps = signal<KnowledgeGapsResponse | null>(null);
  const knowledgeGapsLoading = signal(false);

  // ── Evolution & Revisions ──
  const evolveDialogOpen = signal(false);
  const evolveLaunchIntent = signal<EvolveDialogLaunchIntent | null>(null);
  const revisionsDialogOpen = signal(false);
  const revisionsLaunchIntent = signal<RevisionsDialogLaunchIntent | null>(null);
  const revisions = signal<RevisionSummary[]>([]);
  const revisionsLoading = signal(false);
  const selectedRevisionDetail = signal<RevisionDetail | null>(null);
  const stagedRevertCandidate = signal<CandidateDetail | null>(null);

  let evolveSeq = 0;
  let revisionsSeq = 0;
  let workflowOpenSeq = 0;
  let validateSeq = 0;
  let draftRevision = 0;
  const editorLocal = createWorkflowEditorLocalState();
  const fetchedTriggersByKey = signal<Record<string, TriggerConfig[]>>({});
  const requestedTriggerKeys = new Set<string>();

  const refreshWorkflows = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return [];
    const res = await deps.daemon.call("workflows.list", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res.workflows ?? [];
    workflows.set(res.workflows ?? []);
    return res.workflows ?? [];
  };

  const openWorkflow = async (
    name: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<WorkflowDetail | null> => {
    if (!wsId || !name) return null;
    const switching =
      untracked(selectedWorkflowName) !== name || untracked(deps.getActiveWorkspaceId) !== wsId;
    const revAtStart = draftRevision;
    const seq = ++workflowOpenSeq;
    validateSeq += 1;
    selectedWorkflowName.set(name);
    const res = await deps.daemon.call("workflows.get", { workspaceId: wsId, name });
    if (seq !== workflowOpenSeq) return res.workflow;
    if (
      untracked(selectedWorkflowName) !== name ||
      untracked(deps.getActiveWorkspaceId) !== wsId
    ) {
      return res.workflow;
    }
    if (!switching && draftRevision !== revAtStart) {
      return res.workflow;
    }
    batch(() => {
      selectedWorkflow.set(res.workflow);
      workflowDraft.set(res.workflow.raw_markdown ?? "");
      workflowDiagnostics.set(res.workflow.diagnostics ?? []);
    });
    return res.workflow;
  };

  const closeWorkflowEditor = () => {
    workflowOpenSeq += 1;
    validateSeq += 1;
    batch(() => {
      selectedWorkflowName.set(null);
      selectedWorkflow.set(null);
      workflowDiagnostics.set([]);
      workflowDraft.set("");
      chooserOpen.set(false);
    });
  };

  const validateWorkflowDraft = async (
    content: string,
    name?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
    opts?: { updateActiveState?: boolean },
  ): Promise<WorkflowDetail> => {
    const updateActiveState = opts?.updateActiveState ?? true;
    const expectedName = name ?? untracked(selectedWorkflowName) ?? undefined;
    const seq = updateActiveState ? ++validateSeq : validateSeq;
    const res = await deps.daemon.call("workflows.validate", {
      workspaceId: wsId,
      content,
      name: expectedName,
    });
    if (!updateActiveState || seq !== validateSeq) {
      return res.workflow;
    }
    if (
      expectedName &&
      untracked(selectedWorkflowName) === expectedName &&
      wsId === untracked(deps.getActiveWorkspaceId)
    ) {
      batch(() => {
        workflowDiagnostics.set(res.workflow.diagnostics ?? []);
        const prev = untracked(selectedWorkflow);
        selectedWorkflow.set({
          ...res.workflow,
          raw_markdown: prev ? prev.raw_markdown : res.workflow.raw_markdown,
          file_name: prev ? prev.file_name : res.workflow.file_name,
          token_budget_status: res.workflow.token_budget_status ?? prev?.token_budget_status,
          autorun_state: res.workflow.autorun_state ?? prev?.autorun_state,
        });
      });
    }
    return res.workflow;
  };

  const refreshActiveWorkflowDiagnostics = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<void> => {
    if (!wsId || wsId !== untracked(deps.getActiveWorkspaceId)) return;
    const cur = untracked(selectedWorkflow);
    const curName = cur?.name ?? untracked(selectedWorkflowName);
    if (!cur || !curName) return;

    const draftAtStart = untracked(workflowDraft);
    if (draftAtStart !== cur.raw_markdown) {
      await validateWorkflowDraft(draftAtStart, curName, wsId).catch(() => null);
      return;
    }

    const openSeqAtStart = workflowOpenSeq;
    const valSeqAtStart = validateSeq;
    try {
      const res = await deps.daemon.call("workflows.get", { workspaceId: wsId, name: curName });
      if (
        wsId !== untracked(deps.getActiveWorkspaceId) ||
        workflowOpenSeq !== openSeqAtStart ||
        validateSeq !== valSeqAtStart
      ) {
        return;
      }
      const latest = untracked(selectedWorkflow);
      if (
        !latest ||
        latest.file_name !== cur.file_name ||
        untracked(selectedWorkflowName) !== curName
      ) {
        return;
      }
      const editedDuringFetch = untracked(workflowDraft) !== latest.raw_markdown;
      if (editedDuringFetch) {
        batch(() => {
          workflowDiagnostics.set(res.workflow.diagnostics ?? []);
          selectedWorkflow.set({
            ...latest,
            diagnostics: res.workflow.diagnostics,
            token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
            autorun_state: res.workflow.autorun_state ?? latest.autorun_state,
          });
        });
        void validateWorkflowDraft(untracked(workflowDraft), curName, wsId).catch(() => null);
        return;
      }
      batch(() => {
        workflowDiagnostics.set(res.workflow.diagnostics ?? []);
        selectedWorkflow.set({
          ...latest,
          diagnostics: res.workflow.diagnostics,
          token_budget_status: res.workflow.token_budget_status ?? latest.token_budget_status,
          autorun_state: res.workflow.autorun_state ?? latest.autorun_state,
          inputs: res.workflow.inputs,
          parsed: res.workflow.parsed,
        });
      });
    } catch {
      // ignore transient refresh failure
    }
  };

  const createWorkflow = async (
    name: string,
    content?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<WorkflowDetail> => {
    const res = await deps.daemon.call("workflows.create", {
      workspaceId: wsId,
      name,
      content,
    });
    await refreshWorkflows(wsId);
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      validateSeq += 1;
      batch(() => {
        chooserOpen.set(false);
        selectedWorkflowName.set(res.workflow.name);
        selectedWorkflow.set(res.workflow);
        workflowDraft.set(res.workflow.raw_markdown ?? "");
        workflowDiagnostics.set(res.workflow.diagnostics ?? []);
      });
      void deps.refreshSchedules(wsId);
    }
    pushToast({
      title: L(`Created ${res.workflow.file_name}`, `已创建 ${res.workflow.file_name}`),
      tone: "success",
    });
    return res.workflow;
  };

  const saveWorkflow = async (
    name: string,
    content: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<WorkflowDetail> => {
    const res = await deps.daemon.call("workflows.save", {
      workspaceId: wsId,
      name,
      content,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      validateSeq += 1;
      batch(() => {
        selectedWorkflowName.set(res.workflow.name);
        selectedWorkflow.set(res.workflow);
        workflowDraft.set(res.workflow.raw_markdown ?? content);
        workflowDiagnostics.set(res.workflow.diagnostics ?? []);
      });
      await refreshWorkflows(wsId);
      void deps.refreshSchedules(wsId);
    }
    pushToast({
      title: L(`Saved ${name}.md`, `已保存 ${name}.md`),
      tone: "success",
    });
    return res.workflow;
  };

  const deleteWorkflow = async (
    name: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    await deps.daemon.call("workflows.remove", { workspaceId: wsId, name });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      if (untracked(selectedWorkflowName) === name) {
        closeWorkflowEditor();
      }
      deps.onWorkflowDeleted?.(name);
      await refreshWorkflows(wsId);
      void deps.refreshSchedules(wsId);
    }
    pushToast({
      title: L(`Deleted workflow ${name}`, `已删除工作流 ${name}`),
      tone: "info",
    });
  };

  const toggleWorkflowSchedule = async (
    name: string,
    enabled: boolean,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("workflows.toggleSchedule", {
      workspaceId: wsId,
      name,
      enabled,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      if (untracked(selectedWorkflowName) === name) {
        selectedWorkflow.set(res.workflow);
      }
      await refreshWorkflows(wsId);
      await deps.refreshSchedules(wsId);
    }
    pushToast({
      title: enabled
        ? L(`Enabled schedule for ${name}`, `已启用定时工作流 ${name}`)
        : L(`Paused schedule for ${name}`, `已暂停定时工作流 ${name}`),
      tone: enabled ? "success" : "info",
    });
    return res;
  };

  const resumeWorkflowAutorun = async (
    name: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<WorkflowAutorunState> => {
    const res = await deps.daemon.call("workflows.resumeAutorun", {
      workspaceId: wsId,
      name,
    });
    if (wsId === untracked(deps.getActiveWorkspaceId)) {
      workflows.update((prev) =>
        prev.map((w) => (w.name === name ? { ...w, autorun_state: res.autorun_state } : w)),
      );
      const cur = untracked(selectedWorkflow);
      if (cur?.name === name) {
        selectedWorkflow.set({ ...cur, autorun_state: res.autorun_state });
      }
      void deps.refreshOverviewProblems();
    }
    return res.autorun_state;
  };

  const applyAutorunStateEvent = (
    workspaceId: string,
    workflowName: string,
    state: WorkflowAutorunState,
  ) => {
    if (workspaceId !== untracked(deps.getActiveWorkspaceId)) return;
    workflows.update((prev) =>
      prev.map((w) => (w.name === workflowName ? { ...w, autorun_state: state } : w)),
    );
    const cur = untracked(selectedWorkflow);
    if (cur?.name === workflowName) {
      selectedWorkflow.set({ ...cur, autorun_state: state });
    }
  };

  const fetchAutorunSkips = async (
    opts?: { since?: string; workflow?: string; limit?: number },
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<TriggerSkipEvent[]> => {
    const res = await deps.daemon.call("workflows.autorunSkips", {
      workspaceId: wsId,
      since: opts?.since,
      workflow: opts?.workflow,
      limit: opts?.limit,
    });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res.skips ?? [];
    autorunSkips.set(res.skips ?? []);
    return res.skips ?? [];
  };

  const triggersFor = (wf: WorkflowSummary): TriggerConfig[] => {
    if (wf.triggers !== undefined) {
      return wf.triggers;
    }
    const sel = selectedWorkflow();
    if (sel?.name === wf.name && Array.isArray(sel.parsed?.triggers)) {
      return sel.parsed.triggers;
    }
    const wsId = deps.getActiveWorkspaceId();
    const mapKey = `${wsId}:${wf.name}`;
    const cached = fetchedTriggersByKey()[mapKey];
    if (cached) return cached;
    if (wsId && wf.name) {
      const reqKey = `${wsId}:${wf.name}:${wf.step_count}:${wf.error_count}`;
      if (!requestedTriggerKeys.has(reqKey)) {
        requestedTriggerKeys.add(reqKey);
        queueMicrotask(() => {
          void deps.daemon
            .call("workflows.get", { workspaceId: wsId, name: wf.name })
            .then((res) => {
              if (wsId !== untracked(deps.getActiveWorkspaceId)) return;
              const triggers = res.workflow?.parsed?.triggers ?? [];
              fetchedTriggersByKey.update((prev) => ({
                ...prev,
                [mapKey]: triggers,
              }));
            })
            .catch(() => {
              if (wsId !== untracked(deps.getActiveWorkspaceId)) return;
              fetchedTriggersByKey.update((prev) => ({
                ...prev,
                [mapKey]: prev[mapKey] ?? [],
              }));
            });
        });
      }
    }
    return [];
  };

  // ── Tests ──
  const refreshWorkspaceTests = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("tests.list", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    batch(() => {
      testSuites.set(res.suites ?? []);
      testDiagnostics.set(res.diagnostics ?? []);
    });
    return res;
  };

  const runWorkflowTests = async (
    opts?: { workflow?: string; caseName?: string; includeCallers?: boolean },
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<RunTestsSummary> => {
    testsRunning.set(true);
    try {
      const res = await deps.daemon.call("tests.run", {
        workspaceId: wsId,
        workflow: opts?.workflow,
        caseName: opts?.caseName,
        includeCallers: opts?.includeCallers,
      });
      if (wsId === untracked(deps.getActiveWorkspaceId)) {
        batch(() => {
          lastTestRunSummary.set(res);
          testDiagnostics.set(res.diagnostics ?? []);
          testResultsByKey.update((prev) => {
            const next = { ...prev };
            for (const item of res.results ?? []) {
              next[`${item.workflow}::${item.case}`] = item;
            }
            return next;
          });
        });
      }
      return res;
    } finally {
      testsRunning.set(false);
    }
  };

  const saveRunAsTestCase = async (
    traceId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<SaveTestCaseResult> => {
    const res = await deps.daemon.call("tests.saveFromRun", { workspaceId: wsId, traceId });
    void refreshWorkspaceTests(wsId);
    return res;
  };

  // ── Evals & Feedback & Knowledge Gaps ──
  const refreshWorkspaceEvals = async (wsId: string = untracked(deps.getActiveWorkspaceId)) => {
    if (!wsId) return null;
    const res = await deps.daemon.call("evals.list", { workspaceId: wsId });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
    batch(() => {
      evalSuites.set(res.suites ?? []);
      evalDiagnostics.set(res.diagnostics ?? []);
    });
    return res;
  };

  const refreshEvalResults = async (
    workflowName: string,
    limit = 20,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<EvalRunSummary[]> => {
    if (!wsId || !workflowName) return [];
    const res = await deps.daemon.call("evals.results", {
      workspaceId: wsId,
      workflowName,
      limit,
    });
    if (wsId !== untracked(deps.getActiveWorkspaceId)) return res.runs ?? [];
    evalRunsByWorkflow.update((prev) => ({
      ...prev,
      [workflowName]: res.runs ?? [],
    }));
    return res.runs ?? [];
  };

  const runWorkflowEvals = async (
    workflowName: string,
    opts?: { caseId?: string; model?: string },
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<RunEvalsSummary> => {
    evalsRunning.set(true);
    try {
      const res = await deps.daemon.call("evals.run", {
        workspaceId: wsId,
        workflowName,
        caseId: opts?.caseId,
        model: opts?.model,
      });
      if (wsId === untracked(deps.getActiveWorkspaceId)) {
        batch(() => {
          evalDiagnostics.set(res.diagnostics ?? []);
          if (Array.isArray(res.runs) && res.runs.length > 0) {
            evalRunsByWorkflow.update((prev) => {
              const existing = prev[workflowName] ?? [];
              const incomingIds = new Set(res.runs.map((r) => r.id));
              return {
                ...prev,
                [workflowName]: [
                  ...res.runs,
                  ...existing.filter((r) => !incomingIds.has(r.id)),
                ],
              };
            });
          }
        });
        void refreshWorkspaceEvals(wsId);
      }
      pushToast({
        title: L(
          `Eval finished: ${res.passed} passed, ${res.failed} failed`,
          `评测完成：${res.passed} 通过，${res.failed} 失败`,
        ),
        tone: res.failed > 0 ? "warning" : "success",
      });
      return res;
    } finally {
      evalsRunning.set(false);
    }
  };

  const saveRunAsEvalCase = async (
    workflowName: string,
    runId: string,
    caseId?: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<SaveEvalCaseResult> => {
    const res = await deps.daemon.call("evals.saveFromRun", {
      workspaceId: wsId,
      workflowName,
      runId,
      caseId,
    });
    void refreshWorkspaceEvals(wsId);
    pushToast({
      title: L(`Added "${res.case_id}" to eval suite`, `已将“${res.case_id}”加入评测集`),
      description: res.file,
      tone: "success",
    });
    return res;
  };

  const refreshRunFeedback = async (
    wsId: string,
    runId: string,
    limit = 50,
  ): Promise<FeedbackRecord[]> => {
    if (!wsId || !runId) return [];
    const res = await deps.daemon.call("feedback.list", {
      workspaceId: wsId,
      runId,
      limit,
    });
    feedbackByRunId.update((prev) => ({
      ...prev,
      [runId]: res.feedback ?? [],
    }));
    return res.feedback ?? [];
  };

  const submitRunFeedback = async (
    runId: string,
    opts: {
      rating: FeedbackRating;
      correction?: string;
      actor?: unknown;
      source?: FeedbackSource | string;
      workspaceId?: string;
    },
  ): Promise<FeedbackRecord> => {
    const created = await deps.daemon.call("feedback.submit", {
      runId,
      rating: opts.rating,
      correction: opts.correction,
      actor: opts.actor,
      source: opts.source ?? "studio",
    });
    const wsId = opts.workspaceId || untracked(deps.getActiveWorkspaceId);
    if (wsId) {
      await refreshRunFeedback(wsId, runId);
      void refreshKnowledgeGaps(wsId);
    } else {
      feedbackByRunId.update((prev) => ({
        ...prev,
        [runId]: [created, ...(prev[runId] ?? []).filter((f) => f.id !== created.id)],
      }));
    }
    pushToast({
      title:
        opts.rating === "up"
          ? L("Marked helpful feedback", "已记录正向反馈")
          : L("Saved feedback & correction", "已保存负向反馈与纠正建议"),
      tone: opts.rating === "up" ? "success" : "info",
    });
    return created;
  };

  const refreshKnowledgeGaps = async (
    wsId: string = untracked(deps.getActiveWorkspaceId),
    days = 30,
  ): Promise<KnowledgeGapsResponse | null> => {
    if (!wsId) return null;
    knowledgeGapsLoading.set(true);
    try {
      const res = await deps.daemon.call("knowledgeGaps.list", { workspaceId: wsId, days });
      if (wsId !== untracked(deps.getActiveWorkspaceId)) return res;
      knowledgeGaps.set(res);
      return res;
    } finally {
      knowledgeGapsLoading.set(false);
    }
  };

  const dismissKnowledgeGap = async (
    gapKey: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    const res = await deps.daemon.call("knowledgeGaps.dismiss", { workspaceId: wsId, gapKey });
    await refreshKnowledgeGaps(wsId);
    return res;
  };

  // ── Evolution & Revisions ──
  const openEvolveDialog = (intent: EvolveDialogLaunchIntent = {}) => {
    evolveSeq += 1;
    evolveLaunchIntent.set({
      ...intent,
      workspaceId: intent.workspaceId || untracked(deps.getActiveWorkspaceId),
      seq: evolveSeq,
    });
    evolveDialogOpen.set(true);
  };

  const closeEvolveDialog = () => {
    evolveDialogOpen.set(false);
  };

  const evolveWorkflow = async (opts: {
    workspaceId?: string;
    workflowName: string;
    requirement: string;
    seedRunId?: string;
    feedbackId?: string;
    gapQuery?: string;
    sampleInput?: Record<string, unknown>;
    model?: string;
    navigateToRun?: boolean;
  }): Promise<EvolveWorkflowResponse> => {
    const wsId = opts.workspaceId?.trim() || untracked(deps.getActiveWorkspaceId);
    const res = await deps.daemon.call("evolution.evolveWorkflow", {
      workspaceId: wsId,
      workflowName: opts.workflowName,
      body: {
        requirement: opts.requirement,
        seed_run_id: opts.seedRunId,
        feedback_id: opts.feedbackId,
        gap_query: opts.gapQuery,
        sample_input: opts.sampleInput,
        model: opts.model,
      },
    });
    if (opts.navigateToRun) {
      closeEvolveDialog();
      void deps.onOpenRunDetail?.(res.trace_id);
    }
    pushToast({
      title: L("Started workflow evolution", "已启动工作流优化运行"),
      description: res.target_workflow,
      tone: "info",
      timeoutMs: 3000,
    });
    return res;
  };

  const fetchCandidate = async (
    candidateId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<CandidateDetail> => {
    const res = await deps.daemon.call("candidates.get", { workspaceId: wsId, candidateId });
    return res.candidate;
  };

  const discardCandidate = async (
    candidateId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ) => {
    await deps.daemon.call("candidates.discard", { workspaceId: wsId, candidateId });
    if (untracked(stagedRevertCandidate)?.candidate_id === candidateId) {
      stagedRevertCandidate.set(null);
    }
  };

  const promoteCandidate = async (
    candidateId: string,
    opts?: { summary?: string; workspaceId?: string },
  ): Promise<RevisionDetail> => {
    const wsId = opts?.workspaceId?.trim() || untracked(deps.getActiveWorkspaceId);
    const res = await deps.daemon.call("candidates.promote", {
      workspaceId: wsId,
      candidateId,
      summary: opts?.summary,
    });
    if (untracked(stagedRevertCandidate)?.candidate_id === candidateId) {
      stagedRevertCandidate.set(null);
    }
    selectedRevisionDetail.set(res.revision);
    await deps.invalidateCandidatePromoted(wsId);
    pushToast({
      title: L("Switched workspace to revision", "已切换工作区至新修订版本"),
      description: res.revision.revision.summary || res.revision.revision.revision_id,
      tone: "success",
    });
    return res.revision;
  };

  const fetchRemoteEvolutionContext = async (
    workspaceId: string,
  ): Promise<{
    defaultModel: string | null;
    models: ModelConfig[];
    secrets: SecretInfo[];
    workflows: WorkflowSummary[];
  }> => {
    const [modelsRes, secretsRes, wfRes] = await Promise.all([
      deps.daemon.call("models.overview", { workspaceId }).catch(() => null),
      deps.daemon.call("workspaces.secretsList", { workspaceId }).catch(() => null),
      deps.daemon.call("workflows.list", { workspaceId }).catch(() => null),
    ]);
    return {
      defaultModel: modelsRes?.default ?? null,
      models: modelsRes?.models ?? [],
      secrets: secretsRes?.secrets ?? [],
      workflows: wfRes?.workflows ?? [],
    };
  };

  const refreshRevisions = async (opts?: {
    workspaceId?: string;
    workflow?: string;
    limit?: number;
  }): Promise<RevisionSummary[]> => {
    const wsId = opts?.workspaceId?.trim() || untracked(deps.getActiveWorkspaceId);
    if (!wsId) return [];
    revisionsLoading.set(true);
    try {
      const res = await deps.daemon.call("revisions.list", {
        workspaceId: wsId,
        workflow: opts?.workflow,
        limit: opts?.limit,
      });
      const matchesOpenDialog =
        untracked(revisionsDialogOpen) &&
        untracked(revisionsLaunchIntent)?.workspaceId === wsId;
      if (wsId !== untracked(deps.getActiveWorkspaceId) && !matchesOpenDialog) {
        return res.revisions ?? [];
      }
      revisions.set(res.revisions ?? []);
      return res.revisions ?? [];
    } finally {
      revisionsLoading.set(false);
    }
  };

  const openRevisionsDialog = (intent: RevisionsDialogLaunchIntent = {}) => {
    revisionsSeq += 1;
    const wsId = intent.workspaceId || untracked(deps.getActiveWorkspaceId);
    revisionsLaunchIntent.set({ ...intent, workspaceId: wsId, seq: revisionsSeq });
    selectedRevisionDetail.set(null);
    stagedRevertCandidate.set(null);
    revisionsDialogOpen.set(true);
    void refreshRevisions({ workspaceId: wsId, workflow: intent.workflowName ?? undefined });
  };

  const closeRevisionsDialog = () => {
    revisionsDialogOpen.set(false);
  };

  const fetchRevisionDetail = async (
    revisionId: string,
    wsId: string = untracked(deps.getActiveWorkspaceId),
  ): Promise<RevisionDetail> => {
    const res = await deps.daemon.call("revisions.get", { workspaceId: wsId, revisionId });
    selectedRevisionDetail.set(res.revision);
    return res.revision;
  };

  const createRevisionSnapshot = async (opts?: {
    workspaceId?: string;
    workflow?: string;
    summary?: string;
  }): Promise<RevisionDetail> => {
    const wsId = opts?.workspaceId?.trim() || untracked(deps.getActiveWorkspaceId);
    const res = await deps.daemon.call("revisions.snapshot", {
      workspaceId: wsId,
      workflow: opts?.workflow,
      summary: opts?.summary,
    });
    selectedRevisionDetail.set(res.revision);
    await refreshRevisions({ workspaceId: wsId, workflow: opts?.workflow });
    pushToast({
      title: L("Snapshot created", "已创建修订快照"),
      description: res.revision.revision.summary || res.revision.revision.revision_id,
      tone: "success",
    });
    return res.revision;
  };

  const stageRevisionRevert = async (
    revisionId: string,
    opts?: { workspaceId?: string; mode?: RevertMode },
  ): Promise<CandidateDetail> => {
    const wsId = opts?.workspaceId?.trim() || untracked(deps.getActiveWorkspaceId);
    const res = await deps.daemon.call("revisions.revert", {
      workspaceId: wsId,
      revisionId,
      mode: opts?.mode,
    });
    stagedRevertCandidate.set(res.candidate);
    return res.candidate;
  };

  const resetWorkspaceScoped = () => {
    workflowOpenSeq += 1;
    validateSeq += 1;
    requestedTriggerKeys.clear();
    batch(() => {
      fetchedTriggersByKey.set({});
      workflows.set([]);
      selectedWorkflowName.set(null);
      selectedWorkflow.set(null);
      workflowDiagnostics.set([]);
      workflowDraft.set("");
      editorLocal.capturedKey.set("");
      editorLocal.hydratedInputKey.set("");
      autorunSkips.set([]);
      testSuites.set([]);
      testDiagnostics.set([]);
      testResultsByKey.set({});
      lastTestRunSummary.set(null);
      evalSuites.set([]);
      evalDiagnostics.set([]);
      evalRunsByWorkflow.set({});
      feedbackByRunId.set({});
      knowledgeGaps.set(null);
      revisions.set([]);
      selectedRevisionDetail.set(null);
      stagedRevertCandidate.set(null);
    });
  };

  return {
    // Workflows
    workflows: workflows as Accessor<WorkflowSummary[]>,
    selectedWorkflowName: selectedWorkflowName as Accessor<string | null>,
    isEditorOpen: computed(() => Boolean(selectedWorkflowName())),
    selectedWorkflow: selectedWorkflow as Accessor<WorkflowDetail | null>,
    workflowDiagnostics: workflowDiagnostics as Accessor<WorkflowDiagnostic[]>,
    workflowDraft: workflowDraft as Accessor<string>,
    setWorkflowDraft: (v: string) => {
      draftRevision += 1;
      workflowDraft.set(v);
    },
    editorLocal,
    directoryFilter: directoryFilter as Accessor<WorkflowDirectoryFilter>,
    setDirectoryFilter: (f: WorkflowDirectoryFilter) => directoryFilter.set(f),
    paneTab: paneTab as Accessor<WorkflowPaneTab>,
    setPaneTab: (t: WorkflowPaneTab) => paneTab.set(t),
    chooserOpen: chooserOpen as Accessor<boolean>,
    setChooserOpen: (open: boolean) => chooserOpen.set(open),
    conversationRevision: conversationRevision as Accessor<number>,
    bumpConversationRevision: () => conversationRevision.update((n) => n + 1),
    autorunSkips: autorunSkips as Accessor<TriggerSkipEvent[]>,

    refreshWorkflows,
    openWorkflow,
    closeWorkflowEditor,
    validateWorkflowDraft,
    refreshActiveWorkflowDiagnostics,
    createWorkflow,
    saveWorkflow,
    deleteWorkflow,
    toggleWorkflowSchedule,
    resumeWorkflowAutorun,
    applyAutorunStateEvent,
    fetchAutorunSkips,
    triggersFor,

    // Tests
    testSuites: testSuites as Accessor<WorkflowTestSuiteSummary[]>,
    testDiagnostics: testDiagnostics as Accessor<TestFileDiagnostic[]>,
    testResultsByKey: testResultsByKey as Accessor<Record<string, TestCaseResult>>,
    lastTestRunSummary: lastTestRunSummary as Accessor<RunTestsSummary | null>,
    isTestsRunning: testsRunning as Accessor<boolean>,
    refreshWorkspaceTests,
    runWorkflowTests,
    saveRunAsTestCase,

    // Evals, Feedback & Knowledge Gaps
    evalSuites: evalSuites as Accessor<EvalSuiteSummary[]>,
    evalDiagnostics: evalDiagnostics as Accessor<EvalFileDiagnostic[]>,
    evalRunsByWorkflow: evalRunsByWorkflow as Accessor<Record<string, EvalRunSummary[]>>,
    getEvalRunsForWorkflow: (wfName: string) => evalRunsByWorkflow()[wfName] ?? [],
    isEvalsRunning: evalsRunning as Accessor<boolean>,
    feedbackByRunId: feedbackByRunId as Accessor<Record<string, FeedbackRecord[]>>,
    getFeedbackForRun: (runId: string) => feedbackByRunId()[runId] ?? [],
    knowledgeGaps: knowledgeGaps as Accessor<KnowledgeGapsResponse | null>,
    isKnowledgeGapsLoading: knowledgeGapsLoading as Accessor<boolean>,
    refreshWorkspaceEvals,
    refreshEvalResults,
    runWorkflowEvals,
    saveRunAsEvalCase,
    refreshRunFeedback,
    submitRunFeedback,
    refreshKnowledgeGaps,
    dismissKnowledgeGap,

    // Evolution & Revisions
    evolveDialogOpen: evolveDialogOpen as Accessor<boolean>,
    evolveLaunchIntent: evolveLaunchIntent as Accessor<EvolveDialogLaunchIntent | null>,
    revisionsDialogOpen: revisionsDialogOpen as Accessor<boolean>,
    revisionsLaunchIntent: revisionsLaunchIntent as Accessor<RevisionsDialogLaunchIntent | null>,
    revisions: revisions as Accessor<RevisionSummary[]>,
    isRevisionsLoading: revisionsLoading as Accessor<boolean>,
    selectedRevisionDetail: selectedRevisionDetail as Accessor<RevisionDetail | null>,
    stagedRevertCandidate: stagedRevertCandidate as Accessor<CandidateDetail | null>,

    openEvolveDialog,
    closeEvolveDialog,
    evolveWorkflow,
    fetchCandidate,
    discardCandidate,
    promoteCandidate,
    fetchRemoteEvolutionContext,
    openRevisionsDialog,
    closeRevisionsDialog,
    refreshRevisions,
    fetchRevisionDetail,
    createRevisionSnapshot,
    stageRevisionRevert,

    resetWorkspaceScoped,
  };
}
