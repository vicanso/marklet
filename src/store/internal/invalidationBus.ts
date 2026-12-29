import { untracked, type Accessor } from "nsh";

export interface BackgroundDirtyFlags {
  sessions: boolean;
  health: boolean;
  stats: boolean;
  schedules: boolean;
  overviewProblems: boolean;
  overviewSince: boolean;
  workflows: boolean;
  tools: boolean;
  knowledgeGaps: boolean;
  services: boolean;
  approvals: boolean;
  humanInputs: boolean;
  workspaceAll: boolean;
  watchedTrace: boolean;
}

export interface VisibleInvalidationOpts {
  sessions?: boolean;
  health?: boolean;
  stats?: boolean;
  schedules?: boolean;
  overviewProblems?: boolean;
  overviewSince?: boolean;
  workflowsWs?: string;
  knowledgeGapsWs?: string;
}

export interface WorkspaceCascadeReason {
  reason: "select_workspace" | "workspace_changed" | "candidate_promoted";
  workspaceId: string;
}

export interface InvalidationHandlers {
  isConnected: () => boolean;
  isWindowVisible: () => boolean;
  isOverviewActive: () => boolean;
  getActiveWorkspaceId: () => string;
  hasDetachedPanelsInWorkspace: (workspaceId: string) => boolean;
  refreshSessions: () => Promise<unknown>;
  refreshHealth: () => Promise<unknown>;
  refreshStats: () => Promise<unknown>;
  refreshSchedules: (workspaceId?: string) => Promise<unknown>;
  refreshOverviewProblems: (workspaceId?: string) => Promise<unknown>;
  refreshOverviewSince: () => Promise<unknown>;
  refreshWorkflows: (workspaceId: string) => Promise<unknown>;
  refreshTools: (workspaceId: string) => Promise<unknown>;
  refreshConnections: (workspaceId: string) => Promise<unknown>;
  refreshActors: (workspaceId: string) => Promise<unknown>;
  refreshWorkspaceConfig: (workspaceId: string) => Promise<unknown>;
  refreshModels: (workspaceId: string) => Promise<unknown>;
  refreshSecrets: (workspaceId: string) => Promise<unknown>;
  refreshWorkspaceTests: (workspaceId: string) => Promise<unknown>;
  refreshWorkspaceEvals: (workspaceId: string) => Promise<unknown>;
  refreshKnowledgeGaps: (workspaceId: string) => Promise<unknown>;
  refreshServices: (workspaceId: string) => Promise<unknown>;
  refreshPanels: (workspaceId: string, opts?: { reloadAffectedSnapshots?: boolean }) => Promise<unknown>;
  refreshActiveWorkflowDiagnostics: (workspaceId: string) => Promise<unknown>;
  refreshRevisions: (workspaceId: string) => Promise<unknown>;
  syncAfterPromotionOpenEditor: (workspaceId: string) => Promise<unknown>;
}

/**
 * Instance-scoped invalidation coordinator replacing global coalescing/debounce timers and
 * the 4 duplicated workspace-refresh cascades across the legacy slices.
 */
export class InvalidationBus {
  private visibleEventTimer: ReturnType<typeof setTimeout> | null = null;
  private mcpRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  private workspaceChangedTimers = new Map<string, ReturnType<typeof setTimeout>>();

  private visibleDirty = {
    sessions: false,
    health: false,
    stats: false,
    schedules: false,
    overviewProblems: false,
    overviewSince: false,
    workflowsWs: new Set<string>(),
    knowledgeGapsWs: new Set<string>(),
  };

  readonly backgroundDirty: BackgroundDirtyFlags = {
    sessions: false,
    health: false,
    stats: false,
    schedules: false,
    overviewProblems: false,
    overviewSince: false,
    workflows: false,
    tools: false,
    knowledgeGaps: false,
    services: false,
    approvals: false,
    humanInputs: false,
    workspaceAll: false,
    watchedTrace: false,
  };

  constructor(private readonly h: InvalidationHandlers) {}

  consumeBackgroundDirtyFlags(): BackgroundDirtyFlags {
    const snap: BackgroundDirtyFlags = { ...this.backgroundDirty };
    this.backgroundDirty.sessions = false;
    this.backgroundDirty.health = false;
    this.backgroundDirty.stats = false;
    this.backgroundDirty.schedules = false;
    this.backgroundDirty.overviewProblems = false;
    this.backgroundDirty.overviewSince = false;
    this.backgroundDirty.workflows = false;
    this.backgroundDirty.tools = false;
    this.backgroundDirty.knowledgeGaps = false;
    this.backgroundDirty.services = false;
    this.backgroundDirty.approvals = false;
    this.backgroundDirty.humanInputs = false;
    this.backgroundDirty.workspaceAll = false;
    this.backgroundDirty.watchedTrace = false;
    return snap;
  }

  scheduleVisibleRefresh(opts: VisibleInvalidationOpts): void {
    if (opts.sessions) this.visibleDirty.sessions = true;
    if (opts.health) this.visibleDirty.health = true;
    if (opts.stats) this.visibleDirty.stats = true;
    if (opts.schedules) this.visibleDirty.schedules = true;
    if (opts.overviewProblems) this.visibleDirty.overviewProblems = true;
    if (opts.overviewSince) this.visibleDirty.overviewSince = true;
    if (opts.workflowsWs) this.visibleDirty.workflowsWs.add(opts.workflowsWs);
    if (opts.knowledgeGapsWs) this.visibleDirty.knowledgeGapsWs.add(opts.knowledgeGapsWs);

    if (this.visibleEventTimer) return;
    this.visibleEventTimer = setTimeout(() => {
      this.visibleEventTimer = null;
      if (!this.h.isConnected()) return;
      if (!untracked(this.h.isWindowVisible)) {
        if (this.visibleDirty.sessions) this.backgroundDirty.sessions = true;
        if (this.visibleDirty.health) this.backgroundDirty.health = true;
        if (this.visibleDirty.stats) this.backgroundDirty.stats = true;
        if (this.visibleDirty.schedules) this.backgroundDirty.schedules = true;
        if (this.visibleDirty.overviewProblems) this.backgroundDirty.overviewProblems = true;
        if (this.visibleDirty.overviewSince) this.backgroundDirty.overviewSince = true;
        const activeWs = untracked(this.h.getActiveWorkspaceId);
        if (this.visibleDirty.workflowsWs.has(activeWs)) this.backgroundDirty.workflows = true;
        if (this.visibleDirty.knowledgeGapsWs.has(activeWs)) {
          this.backgroundDirty.knowledgeGaps = true;
        }
        this.clearVisibleDirty();
        return;
      }

      const doSessions = this.visibleDirty.sessions;
      const doHealth = this.visibleDirty.health;
      const doStats = this.visibleDirty.stats;
      const doSchedules = this.visibleDirty.schedules;
      const doProblems = this.visibleDirty.overviewProblems;
      const doSince = this.visibleDirty.overviewSince;
      const wfWsList = [...this.visibleDirty.workflowsWs];
      const kgWsList = [...this.visibleDirty.knowledgeGapsWs];
      this.clearVisibleDirty();

      const activeWs = untracked(this.h.getActiveWorkspaceId);
      if (doSessions) void this.h.refreshSessions();
      if (doHealth) void this.h.refreshHealth();
      if (doStats) void this.h.refreshStats();
      if (doSchedules) void this.h.refreshSchedules();
      if (doProblems) void this.h.refreshOverviewProblems();
      if (doSince && untracked(this.h.isOverviewActive)) {
        void this.h.refreshOverviewSince();
      }
      for (const wsId of wfWsList) {
        if (wsId === activeWs) void this.h.refreshWorkflows(wsId);
      }
      for (const wsId of kgWsList) {
        if (wsId === activeWs) void this.h.refreshKnowledgeGaps(wsId);
      }
    }, 200);
  }

  scheduleMcpOrPeerRefresh(workspaceId: string): void {
    if (this.mcpRefreshTimer) clearTimeout(this.mcpRefreshTimer);
    this.mcpRefreshTimer = setTimeout(() => {
      this.mcpRefreshTimer = null;
      if (!this.h.isConnected()) return;
      if (!untracked(this.h.isWindowVisible)) {
        if (untracked(this.h.getActiveWorkspaceId) === workspaceId) {
          this.backgroundDirty.tools = true;
          this.backgroundDirty.workflows = true;
        }
        this.backgroundDirty.health = true;
        return;
      }
      if (untracked(this.h.getActiveWorkspaceId) === workspaceId) {
        void this.h.refreshTools(workspaceId);
        void this.h.refreshWorkflows(workspaceId);
      }
      void this.h.refreshHealth();
    }, 120);
  }

  scheduleWorkspaceChanged(workspaceId: string): void {
    const prev = this.workspaceChangedTimers.get(workspaceId);
    if (prev) clearTimeout(prev);
    const timer = setTimeout(() => {
      this.workspaceChangedTimers.delete(workspaceId);
      if (!this.h.isConnected()) return;
      if (!untracked(this.h.isWindowVisible)) {
        if (this.h.hasDetachedPanelsInWorkspace(workspaceId)) {
          void this.h.refreshPanels(workspaceId, { reloadAffectedSnapshots: true });
        }
        if (workspaceId === untracked(this.h.getActiveWorkspaceId)) {
          this.backgroundDirty.workspaceAll = true;
        } else {
          this.backgroundDirty.stats = true;
          this.backgroundDirty.overviewProblems = true;
        }
        return;
      }
      void this.invalidateWorkspaceBundle({ reason: "workspace_changed", workspaceId });
    }, 300);
    this.workspaceChangedTimers.set(workspaceId, timer);
  }

  /**
   * Single unified workspace refresh cascade replacing all 4 legacy duplicates:
   * - `selectWorkspace` (`select_workspace`)
   * - `workspace_changed` SSE (`workspace_changed`)
   * - `promoteCandidate` + `candidate.promote` approval (`candidate_promoted`)
   * - `syncAfterWindowReopen` (`workspaceAll`)
   */
  async invalidateWorkspaceBundle(spec: WorkspaceCascadeReason): Promise<void> {
    const { workspaceId, reason } = spec;
    const isActive = workspaceId === untracked(this.h.getActiveWorkspaceId);

    if (reason === "workspace_changed") {
      if (isActive) {
        await Promise.allSettled([
          this.h.refreshWorkflows(workspaceId),
          this.h.refreshTools(workspaceId),
          this.h.refreshConnections(workspaceId),
          this.h.refreshActors(workspaceId),
          this.h.refreshWorkspaceConfig(workspaceId),
          this.h.refreshWorkspaceTests(workspaceId),
          this.h.refreshWorkspaceEvals(workspaceId),
          this.h.refreshKnowledgeGaps(workspaceId),
          this.h.refreshActiveWorkflowDiagnostics(workspaceId),
          this.h.refreshSchedules(workspaceId),
          this.h.refreshServices(workspaceId),
          this.h.refreshPanels(workspaceId, { reloadAffectedSnapshots: true }),
          this.h.refreshStats(),
          this.h.refreshOverviewProblems(),
        ]);
      } else {
        if (this.h.hasDetachedPanelsInWorkspace(workspaceId)) {
          void this.h.refreshPanels(workspaceId, { reloadAffectedSnapshots: true });
        }
        await Promise.allSettled([this.h.refreshStats(), this.h.refreshOverviewProblems()]);
      }
      return;
    }

    if (reason === "candidate_promoted") {
      if (isActive) {
        await Promise.allSettled([
          this.h.refreshWorkflows(workspaceId),
          this.h.refreshTools(workspaceId),
          this.h.refreshConnections(workspaceId),
          this.h.refreshWorkspaceTests(workspaceId),
          this.h.refreshWorkspaceEvals(workspaceId),
          this.h.refreshSchedules(workspaceId),
          this.h.refreshOverviewProblems(),
          this.h.refreshStats(),
          this.h.refreshRevisions(workspaceId),
        ]);
        await this.h.syncAfterPromotionOpenEditor(workspaceId);
      } else {
        await Promise.allSettled([
          this.h.refreshOverviewProblems(),
          this.h.refreshStats(),
        ]);
      }
      return;
    }

    // select_workspace (full initial workspace resource bundle)
    await Promise.all([
      this.h.refreshWorkflows(workspaceId),
      this.h.refreshWorkspaceTests(workspaceId),
      this.h.refreshWorkspaceEvals(workspaceId),
      this.h.refreshKnowledgeGaps(workspaceId),
      this.h.refreshTools(workspaceId),
      this.h.refreshConnections(workspaceId).catch(() => {}),
      this.h.refreshActors(workspaceId).catch(() => {}),
      this.h.refreshWorkspaceConfig(workspaceId).catch(() => {}),
      this.h.refreshModels(workspaceId),
      this.h.refreshSecrets(workspaceId),
      this.h.refreshSchedules(workspaceId),
      this.h.refreshServices(workspaceId),
      this.h.refreshPanels(workspaceId),
    ]);
  }

  resetPendingTimers(): void {
    if (this.mcpRefreshTimer) {
      clearTimeout(this.mcpRefreshTimer);
      this.mcpRefreshTimer = null;
    }
    for (const timer of this.workspaceChangedTimers.values()) {
      clearTimeout(timer);
    }
    this.workspaceChangedTimers.clear();
    if (this.visibleEventTimer) {
      clearTimeout(this.visibleEventTimer);
      this.visibleEventTimer = null;
    }
    this.clearVisibleDirty();
  }

  dispose(): void {
    this.resetPendingTimers();
    this.consumeBackgroundDirtyFlags();
  }

  private clearVisibleDirty(): void {
    this.visibleDirty.sessions = false;
    this.visibleDirty.health = false;
    this.visibleDirty.stats = false;
    this.visibleDirty.schedules = false;
    this.visibleDirty.overviewProblems = false;
    this.visibleDirty.overviewSince = false;
    this.visibleDirty.workflowsWs.clear();
    this.visibleDirty.knowledgeGapsWs.clear();
  }
}
