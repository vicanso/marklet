import { open, type App, type OpenOptions } from "nsh/test";
import type { PreferencesFilePayload } from "../../lib/preferences";
import {
  type DaemonPort,
  type DaemonRouteArgs,
  type DaemonRouteKey,
  type DaemonRouteMap,
  decodeDaemonRequest,
} from "../ports/daemonRoutes";
import type {
  ActorsOverviewResponse,
  ApprovalRequestRecord,
  AttachmentPreviewResponse,
  CandidateDetail,
  ConnectionsOverviewResponse,
  ConversationResponse,
  DaemonBootstrapPayload,
  DaemonHealth,
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
  FeedbackRecord,
  HumanInputRequestRecord,
  KnowledgeGapsResponse,
  KnowledgeIndexStatus,
  ManagedServicesOverview,
  ModelsOverviewResponse,
  NetworksOverview,
  NodeIdentityInfo,
  OverviewProblemsResponse,
  OverviewSinceResponse,
  PanelEntry,
  PanelSourceResponse,
  PanelStateSnapshot,
  RevertMode,
  RevisionDetail,
  RevisionSummary,
  RunDetail,
  RunEvalsSummary,
  RunEvent,
  RunRecord,
  RunTestsSummary,
  ScheduleStatusItem,
  SecretInfo,
  SessionSummary,
  SpooledAttachmentInfo,
  StatsOverview,
  StatsRange,
  StatsScope,
  StorageStatsOverview,
  TestFileDiagnostic,
  ToolsOverviewResponse,
  TriggerSkipEvent,
  WidgetCardRecord,
  WorkflowDetail,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
  WorkspaceRecord,
  WorkspaceTimeConfig,
} from "../protocolTypes";

export type DaemonRouteOverride<K extends DaemonRouteKey> = (
  req: DaemonRouteMap[K]["req"],
  fallback: () => Promise<DaemonRouteMap[K]["res"]>,
) => Promise<DaemonRouteMap[K]["res"]> | DaemonRouteMap[K]["res"];

const DEFAULT_HEALTH: DaemonHealth = {
  status: "ok",
  version: "0.1.0",
  pid: 1001,
  uptime_secs: 60,
  workspaces_count: 1,
  active_runs: 0,
  pending_approvals: 0,
  mcp_connected: 0,
  mcp_total: 0,
};

const DEFAULT_IDENTITY: NodeIdentityInfo = {
  agent_id: "node_test_01",
  identity_agent_id: "node_test_01",
  public_key: "ed25519:test-key",
  fingerprint: "fp-test-01",
  created_at: "2026-12-01T00:00:00Z",
  identity_dir: "/tmp/marklet-test/identity",
  hub_enabled: false,
  hub_url: null,
  hub_connected: false,
  lan_advertise: false,
  offline_task_ttl_secs: 86400,
  pki_agents_count: 0,
  pki_active_count: 0,
};

const DEFAULT_STORAGE_STATS: StorageStatsOverview = {
  db_bytes: 4096,
  wal_bytes: 0,
  trace_logs_bytes: 0,
  trace_log_files: 0,
  total_bytes: 4096,
  runs_count: 0,
  empty_patrol_runs_count: 0,
  steps_count: 0,
};

function toSummary(wf: WorkflowDetail): WorkflowSummary {
  const errs = wf.diagnostics.filter((d) => d.severity === "error").length;
  const warns = wf.diagnostics.filter((d) => d.severity === "warning").length;
  return {
    name: wf.name,
    title: wf.title ?? wf.parsed?.title ?? null,
    file_name: wf.file_name,
    description: wf.parsed?.description ?? null,
    model: wf.parsed?.model ?? null,
    step_count: wf.parsed?.steps.length ?? 0,
    error_count: errs,
    warning_count: warns,
    inputs: wf.inputs,
    schedule: wf.parsed?.schedule
      ? {
          expression: wf.parsed.schedule.expression,
          enabled: wf.parsed.schedule.enabled,
          catch_up: wf.parsed.schedule.catch_up,
          network: wf.parsed.schedule.network,
        }
      : null,
    triggers: wf.parsed?.triggers,
    token_budget_status: wf.token_budget_status ?? null,
    autorun_state: wf.autorun_state ?? null,
    published: wf.parsed?.published,
  };
}

function defaultRunSummaryFromDetail(detail: RunDetail): SessionSummary {
  const r = detail.run;
  return {
    session_id: r.session_id,
    latest_trace_id: r.trace_id,
    workspace_id: r.workspace_id,
    workspace_name: r.workspace_name,
    workflow_name: r.workflow_name,
    source: r.source,
    origin: r.origin ?? null,
    status: r.status,
    run_count: 1 + detail.sibling_runs.length,
    pending_approvals: detail.approvals.filter((a) => a.status === "pending").length,
    input_preview: typeof r.input_json === "string" ? r.input_json : JSON.stringify(r.input_json ?? ""),
    output_preview: r.final_output ?? r.error ?? "",
    total_tokens: r.total_tokens,
    latency_ms: r.latency_ms,
    started_at: r.started_at,
    updated_at: r.finished_at ?? r.started_at,
  };
}

/**
 * In-memory `DaemonPort` adapter backed by typed domain collections and a bidirectional
 * `decodeDaemonRequest` bridge (`toNativeModuleStub()`), requiring zero URL regexes in tests.
 */
export class InMemoryDaemonAdapter implements DaemonPort {
  namespace = "test:";
  daemonUrl = "in-process";
  markletHome = "/tmp/marklet-test";
  mode: "in_process" | "external" = "in_process";
  health: DaemonHealth = { ...DEFAULT_HEALTH };
  nodeIdentity: NodeIdentityInfo = { ...DEFAULT_IDENTITY };
  storageStats: StorageStatsOverview = { ...DEFAULT_STORAGE_STATS };
  defaultWorkspacesDir = "/tmp/marklet-test/workspaces";
  markletEnvDts = "declare module 'marklet' {}";

  workspaces: WorkspaceRecord[] = [];
  workflowsByWs = new Map<string, WorkflowDetail[]>();
  runsByTrace = new Map<string, RunDetail>();
  sessions: SessionSummary[] = [];
  approvals: ApprovalRequestRecord[] = [];
  humanInputs: HumanInputRequestRecord[] = [];
  conversations = new Map<string, ConversationResponse>();
  toolsByWs = new Map<string, ToolsOverviewResponse>();
  connectionsByWs = new Map<string, ConnectionsOverviewResponse>();
  knowledgeStatusByKey = new Map<string, KnowledgeIndexStatus>();
  actorsByWs = new Map<string, ActorsOverviewResponse>();
  workspaceConfigByWs = new Map<string, WorkspaceTimeConfig>();
  modelsByWs = new Map<string, ModelsOverviewResponse>();
  secretsByWs = new Map<string, SecretInfo[]>();
  globalSecrets: SecretInfo[] = [];
  schedulesByWs = new Map<string, ScheduleStatusItem[]>();
  autorunSkipsByWs = new Map<string, TriggerSkipEvent[]>();
  servicesByWs = new Map<string, ManagedServicesOverview>();
  networksOverview: NetworksOverview = { path: "config/networks.yaml", raw_yaml: "", interfaces: [], networks: [] };
  testsByWs = new Map<string, { suites: WorkflowTestSuiteSummary[]; diagnostics: TestFileDiagnostic[] }>();
  evalsByWs = new Map<string, { suites: EvalSuiteSummary[]; diagnostics: EvalFileDiagnostic[] }>();
  evalRunsByKey = new Map<string, EvalRunSummary[]>();
  feedbackByRunId = new Map<string, FeedbackRecord[]>();
  knowledgeGapsByWs = new Map<string, KnowledgeGapsResponse>();
  candidatesByKey = new Map<string, CandidateDetail>();
  revisionsByWs = new Map<string, RevisionSummary[]>();
  revisionDetailsByKey = new Map<string, RevisionDetail>();
  panelsByWs = new Map<string, PanelEntry[]>();
  panelSourcesByKey = new Map<string, PanelSourceResponse>();
  panelSnapshotsByKey = new Map<string, PanelStateSnapshot>();
  widgetCards: WidgetCardRecord[] = [];
  attachmentsByFilename = new Map<string, AttachmentPreviewResponse>();
  overviewProblemsByWs = new Map<string, OverviewProblemsResponse>();
  overviewSinceByWs = new Map<string, OverviewSinceResponse>();
  statsByKey = new Map<string, StatsOverview>();
  preferences: Partial<PreferencesFilePayload> = { active_workspace_id: "starter" };
  preferencesExists = false;
  preferencesPath = "/tmp/marklet-test/config/preferences.yaml";

  readonly calls: Array<{ route: DaemonRouteKey; req: unknown }> = [];
  readonly uiVisibleCalls: boolean[] = [];
  reclaimMemoryCalls = 0;
  reloadWidgetsCalls = 0;
  shutdownCalls = 0;

  private listeners = new Set<(event: RunEvent) => void>();
  private rawEventListeners = new Set<(json: string) => void>();
  private routeOverrides = new Map<DaemonRouteKey, DaemonRouteOverride<DaemonRouteKey>>();
  private seq = 1;

  static withStarterDefaults(): InMemoryDaemonAdapter {
    const adapter = new InMemoryDaemonAdapter();
    adapter.seedWorkspace({
      id: "starter",
      name: "Starter Workspace",
      path: "/tmp/marklet-test/workspaces/starter",
      created_at: "2026-12-01T00:00:00Z",
    });
    adapter.seedModels("starter", {
      default: "mock-smart",
      models: [
        {
          name: "mock-smart",
          kind: "chat",
          provider: "mock",
          model_id: "mock-smart",
          structured_output: "native",
        },
      ],
      raw_yaml: "default: mock-smart\nmodels: []\n",
    });
    return adapter;
  }

  seedWorkspace(ws: Partial<WorkspaceRecord> & { id: string; name: string }): this {
    const rec: WorkspaceRecord = {
      id: ws.id,
      name: ws.name,
      path: ws.path ?? `/tmp/marklet-test/workspaces/${ws.id}`,
      created_at: ws.created_at ?? "2026-12-01T00:00:00Z",
    };
    this.workspaces = [rec, ...this.workspaces.filter((w) => w.id !== rec.id)];
    this.health.workspaces_count = this.workspaces.length;
    return this;
  }

  seedWorkflow(workspaceId: string, workflow: WorkflowDetail): this {
    const list = this.workflowsByWs.get(workspaceId) ?? [];
    this.workflowsByWs.set(workspaceId, [workflow, ...list.filter((w) => w.name !== workflow.name)]);
    return this;
  }

  seedRunDetail(detail: RunDetail, opts?: { alsoAddSession?: boolean }): this {
    this.runsByTrace.set(detail.run.trace_id, detail);
    if (opts?.alsoAddSession !== false) {
      this.seedSession(defaultRunSummaryFromDetail(detail));
    }
    return this;
  }

  seedSession(summary: SessionSummary): this {
    this.sessions = [summary, ...this.sessions.filter((s) => s.session_id !== summary.session_id)];
    return this;
  }

  seedWait(
    wait:
      | { kind: "approval"; record: ApprovalRequestRecord }
      | { kind: "human_input"; record: HumanInputRequestRecord },
  ): this {
    if (wait.kind === "approval") {
      this.approvals = [wait.record, ...this.approvals.filter((a) => a.approval_id !== wait.record.approval_id)];
      this.health.pending_approvals = this.approvals.filter((a) => a.status === "pending").length;
    } else {
      this.humanInputs = [
        wait.record,
        ...this.humanInputs.filter((h) => h.request_id !== wait.record.request_id),
      ];
    }
    return this;
  }

  seedConversation(conv: ConversationResponse): this {
    this.conversations.set(`${conv.workspace_id}::${conv.workflow}::${conv.key}`, conv);
    return this;
  }

  seedTools(workspaceId: string, overview: Partial<ToolsOverviewResponse>): this {
    this.toolsByWs.set(workspaceId, {
      tools: [],
      mcp_servers: [],
      a2a_peers: [],
      tool_configs: [],
      mcp_server_configs: [],
      a2a_peer_configs: [],
      sandbox_allowed_hosts: [],
      tool_used_by: {},
      mcp_used_by: {},
      a2a_used_by: {},
      raw_yaml: "",
      files: ["config/tools.yaml"],
      ...overview,
    });
    return this;
  }

  seedConnections(workspaceId: string, overview: ConnectionsOverviewResponse): this {
    this.connectionsByWs.set(workspaceId, overview);
    return this;
  }

  seedActors(workspaceId: string, overview: ActorsOverviewResponse): this {
    this.actorsByWs.set(workspaceId, overview);
    return this;
  }

  seedModels(workspaceId: string, overview: ModelsOverviewResponse): this {
    this.modelsByWs.set(workspaceId, overview);
    return this;
  }

  seedSecrets(workspaceId: string, secrets: SecretInfo[]): this {
    this.secretsByWs.set(workspaceId, secrets);
    return this;
  }

  seedEvalSuite(workspaceId: string, suite: EvalSuiteSummary, diagnostics: EvalFileDiagnostic[] = []): this {
    const cur = this.evalsByWs.get(workspaceId) ?? { suites: [], diagnostics: [] };
    this.evalsByWs.set(workspaceId, {
      suites: [suite, ...cur.suites.filter((s) => s.workflow !== suite.workflow)],
      diagnostics: diagnostics.length > 0 ? diagnostics : cur.diagnostics,
    });
    return this;
  }

  seedEvalRuns(workspaceId: string, workflow: string, runs: EvalRunSummary[]): this {
    this.evalRunsByKey.set(`${workspaceId}::${workflow}`, runs);
    return this;
  }

  seedFeedback(runId: string, entries: FeedbackRecord[]): this {
    this.feedbackByRunId.set(runId, entries);
    return this;
  }

  seedKnowledgeGaps(workspaceId: string, gaps: KnowledgeGapsResponse): this {
    this.knowledgeGapsByWs.set(workspaceId, gaps);
    return this;
  }

  seedCandidate(workspaceId: string, cand: CandidateDetail): this {
    this.candidatesByKey.set(`${workspaceId}::${cand.candidate_id}`, cand);
    return this;
  }

  seedRevision(workspaceId: string, detail: RevisionDetail): this {
    const sum = detail.revision;
    const list = this.revisionsByWs.get(workspaceId) ?? [];
    this.revisionsByWs.set(workspaceId, [sum, ...list.filter((r) => r.revision_id !== sum.revision_id)]);
    this.revisionDetailsByKey.set(`${workspaceId}::${sum.revision_id}`, detail);
    return this;
  }

  seedOverviewProblems(workspaceId: string, problems: OverviewProblemsResponse): this {
    this.overviewProblemsByWs.set(workspaceId, problems);
    return this;
  }

  seedStats(range: StatsRange, scope: string, stats: StatsOverview): this {
    this.statsByKey.set(`${scope}:${range}`, stats);
    return this;
  }

  seedOverviewSince(workspaceId: string, res: OverviewSinceResponse): this {
    this.overviewSinceByWs.set(workspaceId, res);
    return this;
  }

  seedPanel(workspaceId: string, entry: PanelEntry, source?: PanelSourceResponse, snapshot?: PanelStateSnapshot): this {
    const list = this.panelsByWs.get(workspaceId) ?? [];
    this.panelsByWs.set(workspaceId, [...list.filter((p) => p.name !== entry.name), entry]);
    if (source) this.panelSourcesByKey.set(`${workspaceId}::${entry.name}`, source);
    if (snapshot) this.panelSnapshotsByKey.set(`${workspaceId}::${entry.name}`, snapshot);
    return this;
  }

  onRoute<K extends DaemonRouteKey>(route: K, handler: DaemonRouteOverride<K>): this {
    this.routeOverrides.set(route, handler as unknown as DaemonRouteOverride<DaemonRouteKey>);
    return this;
  }

  clearRouteOverride(route: DaemonRouteKey): this {
    this.routeOverrides.delete(route);
    return this;
  }

  emitEvent(event: RunEvent): void {
    for (const listener of Array.from(this.listeners)) {
      listener(event);
    }
    if (this.rawEventListeners.size > 0) {
      const json = JSON.stringify(event);
      for (const listener of Array.from(this.rawEventListeners)) {
        try {
          listener(json);
        } catch {
          // Ignore stale/closed UI listeners
        }
      }
    }
  }

  storageNamespace(): string {
    return this.namespace;
  }

  async bootstrap(): Promise<DaemonBootstrapPayload> {
    if (this.workspaces.length === 0) {
      this.seedWorkspace({
        id: "starter",
        name: "Starter Workspace",
        path: "/tmp/marklet-test/workspaces/starter",
        created_at: "2026-12-01T00:00:00Z",
      });
    }
    return {
      daemonUrl: this.daemonUrl,
      markletHome: this.markletHome,
      env: "test",
      storageNamespace: this.namespace,
      mode: this.mode,
      health: this.health,
      workspaces: this.workspaces,
      pendingApprovals: this.approvals,
      pendingHumanInputs: this.humanInputs,
      preferences: this.preferences,
      preferencesExists: this.preferencesExists,
      preferencesPath: this.preferencesPath,
    };
  }

  async call<K extends DaemonRouteKey>(
    route: K,
    ...args: DaemonRouteArgs<K>
  ): Promise<DaemonRouteMap[K]["res"]> {
    const req = (args[0] as DaemonRouteMap[K]["req"]) ?? (undefined as DaemonRouteMap[K]["req"]);
    this.calls.push({ route, req });
    const fallback = () => Promise.resolve(this.handleBuiltInRoute(route, req));
    const override = this.routeOverrides.get(route);
    if (override) {
      return await override(req, fallback) as DaemonRouteMap[K]["res"];
    }
    return await fallback();
  }

  subscribe(onEvent: (event: RunEvent) => void): () => void {
    this.listeners.add(onEvent);
    return () => {
      this.listeners.delete(onEvent);
    };
  }

  setUiVisible(visible: boolean): void {
    this.uiVisibleCalls.push(visible);
  }

  reclaimMemory(): void {
    this.reclaimMemoryCalls += 1;
  }

  reloadWidgets(): void {
    this.reloadWidgetsCalls += 1;
  }

  seedWidgetCard(card: WidgetCardRecord): this {
    this.widgetCards = [
      card,
      ...this.widgetCards.filter((c) => c.compositeId !== card.compositeId),
    ];
    return this;
  }

  async shutdown(): Promise<void> {
    this.shutdownCalls += 1;
  }

  /**
   * Returns a `MarkletNative` module stub usable directly in `open("./App.tsx", { modules: { "marklet-native": daemon.toNativeModuleStub() } })`.
   * Uses `decodeDaemonRequest` so tests never write URL regex routers.
   */
  toNativeModuleStub(): Record<string, {} | null | ((...args: any[]) => unknown)> {
    const self = this;
    return {
      // IMPORTANT in `nsh/test`: synchronous getters must be non-function values because
      // `open(..., { modules })` wraps function stand-ins in a Promise.
      "MarkletNative.storageNamespace": self.namespace,
      "MarkletNative.bootstrap": async () => JSON.stringify(await self.bootstrap()),
      "MarkletNative.setUiVisible": (visible: boolean) => {
        self.setUiVisible(Boolean(visible));
      },
      "MarkletNative.reclaimMemory": () => {
        self.reclaimMemory();
      },
      "MarkletNative.reloadWidgets": () => {
        self.reloadWidgets();
      },
      "MarkletNative.request": async (method: string, path: string, body?: string | null) => {
        const decoded = decodeDaemonRequest(method, path, body);
        const res = await self.call(decoded.route, ...(decoded.req === undefined ? ([] as unknown as [never]) : [decoded.req as never]));
        return JSON.stringify(res ?? {});
      },
      "MarkletNative.on": (event: string, listener: (value: string) => void) => {
        if (event === "event" && typeof listener === "function") {
          self.rawEventListeners.add(listener);
          return () => {
            self.rawEventListeners.delete(listener);
          };
        }
        return () => {};
      },
      "MarkletNative.shutdown": async () => {
        await self.shutdown();
      },
    };
  }

  private emptyStats(range: StatsRange, scope: StatsScope): StatsOverview {
    return {
      range,
      scope,
      total_runs: this.runsByTrace.size,
      completed_runs: 0,
      failed_runs: 0,
      rejected_runs: 0,
      cancelled_runs: 0,
      running_runs: 0,
      queued_runs: 0,
      waiting_approval_runs: this.approvals.filter((a) => a.status === "pending").length,
      avg_latency_ms: 0,
      tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      estimated_cost_usd: 0,
      estimated_cost_cny: 0,
      active_runs: [],
      pending_approvals: this.approvals,
      daily: [],
      by_model: [],
      by_workflow: [],
    };
  }

  private handleBuiltInRoute<K extends DaemonRouteKey>(
    route: K,
    req: DaemonRouteMap[K]["req"],
  ): DaemonRouteMap[K]["res"] {
    switch (route) {
      case "system.health":
        return this.health as DaemonRouteMap[K]["res"];
      case "system.nodeIdentity":
        return this.nodeIdentity as DaemonRouteMap[K]["res"];
      case "system.storageStats":
        return { storage: this.storageStats } as DaemonRouteMap[K]["res"];
      case "system.storageCleanup":
        return {
          result: {
            deleted_runs: 0,
            deleted_steps: 0,
            deleted_log_files: 0,
            freed_bytes: 0,
            vacuumed: true,
            storage: this.storageStats,
          },
        } as DaemonRouteMap[K]["res"];
      case "system.stats": {
        const r = req as DaemonRouteMap["system.stats"]["req"];
        const scope: StatsScope = r.workspaceId === "all" ? "all" : "workspace";
        return {
          stats:
            this.statsByKey.get(`${r.workspaceId}:${r.range}`) ??
            this.statsByKey.get(`${scope}:${r.range}`) ??
            this.emptyStats(r.range, scope),
        } as DaemonRouteMap[K]["res"];
      }
      case "system.overviewProblems": {
        const r = req as DaemonRouteMap["system.overviewProblems"]["req"];
        return (
          this.overviewProblemsByWs.get(r.workspaceId) ??
          this.overviewProblemsByWs.get("all") ?? { problems: [], healthy_autoruns: [] }
        ) as DaemonRouteMap[K]["res"];
      }
      case "system.overviewSince": {
        const r = req as DaemonRouteMap["system.overviewSince"]["req"];
        return (
          this.overviewSinceByWs.get(r.workspaceId) ??
          this.overviewSinceByWs.get("all") ?? {
            since: r.since,
            total_runs: 0,
            completed_runs: 0,
            failed_runs: 0,
            catch_up_runs: 0,
            notable_events: [],
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "system.preferencesGet":
        return {
          preferences: this.preferences,
          exists: this.preferencesExists,
          path: this.preferencesPath,
        } as DaemonRouteMap[K]["res"];
      case "system.preferencesSave":
        this.preferences = req as PreferencesFilePayload;
        this.preferencesExists = true;
        return { ok: true } as DaemonRouteMap[K]["res"];
      case "system.markletEnvDts":
        return { content: this.markletEnvDts } as DaemonRouteMap[K]["res"];
      case "system.kvCacheTest":
        return { ok: true, mode: "local", latency_ms: 1, message: "ok" } as DaemonRouteMap[K]["res"];
      case "system.schedulesList": {
        const r = req as DaemonRouteMap["system.schedulesList"]["req"];
        if (r.workspaceId === "all") {
          return { schedules: Array.from(this.schedulesByWs.values()).flat() } as DaemonRouteMap[K]["res"];
        }
        return { schedules: this.schedulesByWs.get(r.workspaceId) ?? [] } as DaemonRouteMap[K]["res"];
      }
      case "system.schedulePreview":
        return { ok: true, in_silent_window: false, upcoming_runs: [] } as DaemonRouteMap[K]["res"];
      case "system.networksOverview":
        return this.networksOverview as DaemonRouteMap[K]["res"];
      case "system.networksSaveYaml": {
        const r = req as DaemonRouteMap["system.networksSaveYaml"]["req"];
        this.networksOverview = { ...this.networksOverview, raw_yaml: r.rawYaml };
        return this.networksOverview as DaemonRouteMap[K]["res"];
      }
      case "system.networksUpsert": {
        const r = req as DaemonRouteMap["system.networksUpsert"]["req"];
        const rest = this.networksOverview.networks.filter(
          (n) => n.name !== (r.previousName ?? r.name) && n.name !== r.name,
        );
        this.networksOverview = {
          ...this.networksOverview,
          networks: [
            ...rest,
            {
              name: r.name,
              label: r.label,
              cidrs: r.cidrs,
              probes: r.probes,
              exclude_vpn: r.exclude_vpn,
              referenced_by: [],
              status: { matched: true, reason: "ok", probe_results: [], duration_ms: 1 },
            },
          ],
        };
        return this.networksOverview as DaemonRouteMap[K]["res"];
      }
      case "system.networksDelete": {
        const r = req as DaemonRouteMap["system.networksDelete"]["req"];
        this.networksOverview = {
          ...this.networksOverview,
          networks: this.networksOverview.networks.filter((n) => n.name !== r.name),
        };
        return this.networksOverview as DaemonRouteMap[K]["res"];
      }
      case "system.networksTest":
        return { matched: true, reason: "ok", probe_results: [], duration_ms: 1 } as DaemonRouteMap[K]["res"];
      case "system.secretsSave": {
        const r = req as DaemonRouteMap["system.secretsSave"]["req"];
        const existing = this.globalSecrets.find((s) => s.key === r.key);
        const updated: SecretInfo = {
          key: r.key,
          source: "keychain",
          is_set: Boolean(r.value) || Boolean(existing?.is_set),
          referenced_by: existing?.referenced_by ?? [],
          remark: r.remark ?? existing?.remark,
        };
        this.globalSecrets = [updated, ...this.globalSecrets.filter((s) => s.key !== r.key)];
        return { ok: true } as DaemonRouteMap[K]["res"];
      }
      case "system.secretsDelete": {
        const r = req as DaemonRouteMap["system.secretsDelete"]["req"];
        this.globalSecrets = this.globalSecrets.filter((s) => s.key !== r.key);
        return { ok: true } as DaemonRouteMap[K]["res"];
      }
      case "attachments.spool": {
        const r = req as DaemonRouteMap["attachments.spool"]["req"];
        const filename = `${String(this.seq++).padStart(64, "0")}.png`;
        const info: SpooledAttachmentInfo = {
          path: `${this.markletHome}/attachments/${filename}`,
          filename,
          mime: "image/png",
          size_bytes: r.dataUrl.length,
        };
        this.attachmentsByFilename.set(filename, {
          filename,
          mime: "image/png",
          size_bytes: info.size_bytes,
          data_url: r.dataUrl,
        });
        return info as DaemonRouteMap[K]["res"];
      }
      case "attachments.preview": {
        const r = req as DaemonRouteMap["attachments.preview"]["req"];
        return (
          this.attachmentsByFilename.get(r.filename) ?? {
            filename: r.filename,
            mime: "image/png",
            size_bytes: 0,
            data_url: "data:image/png;base64,",
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "workspaces.list":
        return { workspaces: this.workspaces, default_workspaces_dir: this.defaultWorkspacesDir } as DaemonRouteMap[K]["res"];
      case "workspaces.create": {
        const r = req as DaemonRouteMap["workspaces.create"]["req"];
        const id = (r.name || "workspace").toLowerCase().replace(/[^a-z0-9]+/g, "-");
        const ws: WorkspaceRecord = {
          id,
          name: r.name || id,
          path: r.path || `${this.defaultWorkspacesDir}/${id}`,
          created_at: new Date().toISOString(),
        };
        this.seedWorkspace(ws);
        return { workspace: ws } as DaemonRouteMap[K]["res"];
      }
      case "workspaces.rename": {
        const r = req as DaemonRouteMap["workspaces.rename"]["req"];
        const existing = this.workspaces.find((w) => w.id === r.workspaceId);
        if (!existing) throw new Error(`Workspace not found: ${r.workspaceId}`);
        const next = { ...existing, name: r.name };
        this.workspaces = this.workspaces.map((w) => (w.id === r.workspaceId ? next : w));
        return { workspace: next } as DaemonRouteMap[K]["res"];
      }
      case "workspaces.remove": {
        const r = req as DaemonRouteMap["workspaces.remove"]["req"];
        this.workspaces = this.workspaces.filter((w) => w.id !== r.workspaceId);
        this.health.workspaces_count = this.workspaces.length;
        return { deleted: r.workspaceId } as DaemonRouteMap[K]["res"];
      }
      case "workspaces.configGet": {
        const r = req as DaemonRouteMap["workspaces.configGet"]["req"];
        return (
          this.workspaceConfigByWs.get(r.workspaceId) ?? {
            timezone: "UTC",
            week_start: "monday",
            diagnostics: [],
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "workspaces.configSave": {
        const r = req as DaemonRouteMap["workspaces.configSave"]["req"];
        const cur = this.workspaceConfigByWs.get(r.workspaceId) ?? {
          timezone: "UTC",
          week_start: "monday" as const,
          diagnostics: [],
        };
        const updated: WorkspaceTimeConfig = {
          ...cur,
          timezone: r.timezone ?? cur.timezone,
          week_start: r.week_start ?? cur.week_start,
          default_token_budget: r.default_token_budget ?? cur.default_token_budget,
        };
        this.workspaceConfigByWs.set(r.workspaceId, updated);
        return updated as DaemonRouteMap[K]["res"];
      }
      case "workspaces.actorsGet": {
        const r = req as DaemonRouteMap["workspaces.actorsGet"]["req"];
        return (
          this.actorsByWs.get(r.workspaceId) ?? { groups: {}, raw_yaml: "", diagnostics: [] }
        ) as DaemonRouteMap[K]["res"];
      }
      case "workspaces.actorsSave": {
        const r = req as DaemonRouteMap["workspaces.actorsSave"]["req"];
        const cur = this.actorsByWs.get(r.workspaceId) ?? { groups: {}, raw_yaml: "", diagnostics: [] };
        const next: ActorsOverviewResponse = {
          ...cur,
          groups: r.groups ?? cur.groups,
          raw_yaml: r.raw_yaml ?? cur.raw_yaml,
        };
        this.actorsByWs.set(r.workspaceId, next);
        return next as DaemonRouteMap[K]["res"];
      }
      case "workspaces.generateTypes":
        return { path: ".marklet/marklet-env.d.ts", content: this.markletEnvDts } as DaemonRouteMap[K]["res"];
      case "workspaces.secretsList": {
        const r = req as DaemonRouteMap["workspaces.secretsList"]["req"];
        const merged = new Map<string, SecretInfo>();
        for (const s of this.globalSecrets) merged.set(s.key, s);
        for (const s of this.secretsByWs.get(r.workspaceId) ?? []) merged.set(s.key, s);
        return { secrets: Array.from(merged.values()) } as DaemonRouteMap[K]["res"];
      }
      case "sessions.list": {
        const q = req as DaemonRouteMap["sessions.list"]["req"];
        let runs = Array.from(this.runsByTrace.values())
          .map((d) => d.run)
          .filter((r) => !r.parent_trace_id);
        if (q.workspaceId && q.workspaceId !== "all") runs = runs.filter((r) => r.workspace_id === q.workspaceId);
        if (q.workflow && q.workflow !== "all") runs = runs.filter((r) => r.workflow_name === q.workflow);
        if (q.status && q.status !== "all") runs = runs.filter((r) => r.status === q.status);
        if (!q.includeDebug) runs = runs.filter((r) => r.origin?.kind !== "debug");
        if (q.origin && q.origin !== "all") {
          const allowed = new Set(q.origin.split(",").map((s) => s.trim()));
          runs = runs.filter((r) => allowed.has(r.origin?.kind || r.source));
        }
        const limit = q.limit ?? 100;
        const sessions =
          this.sessions.length > 0
            ? this.sessions.filter((s) => runs.some((r) => r.session_id === s.session_id)).slice(0, limit)
            : runs.slice(0, limit).map((r) => defaultRunSummaryFromDetail(this.runsByTrace.get(r.trace_id)!));
        return { sessions, runs: runs.slice(0, limit), has_more: runs.length > limit } as DaemonRouteMap[K]["res"];
      }
      case "runs.get": {
        const r = req as DaemonRouteMap["runs.get"]["req"];
        const detail = this.runsByTrace.get(r.traceId);
        if (!detail) throw new Error(`Run not found: ${r.traceId}`);
        return { detail } as DaemonRouteMap[K]["res"];
      }
      case "runs.start": {
        const r = req as DaemonRouteMap["runs.start"]["req"];
        const traceId = `trc_mem_${this.seq++}`;
        const ws = this.workspaces.find((w) => w.id === r.workspaceId);
        const run: RunRecord = {
          trace_id: traceId,
          session_id: r.sessionId ?? `sess_mem_${this.seq}`,
          workspace_id: r.workspaceId,
          workspace_name: ws?.name ?? r.workspaceId,
          workflow_name: r.workflowName,
          source: r.source ?? "studio",
          origin: r.origin ?? { kind: "manual" },
          actor: r.actor ?? null,
          conversation_key: r.conversation?.key ?? null,
          conversation_owner: r.conversation ? r.workflowName : null,
          status: "running",
          input_json: r.input,
          total_tokens: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
          latency_ms: 0,
          started_at: new Date().toISOString(),
        };
        this.seedRunDetail({ run, steps: [], approvals: [], sibling_runs: [] });
        return { run } as DaemonRouteMap[K]["res"];
      }
      case "runs.cancel": {
        const r = req as DaemonRouteMap["runs.cancel"]["req"];
        const detail = this.runsByTrace.get(r.traceId);
        if (!detail) throw new Error(`Run not found: ${r.traceId}`);
        const cancelled: RunRecord = {
          ...detail.run,
          status: "cancelled",
          finished_at: new Date().toISOString(),
        };
        this.seedRunDetail({ ...detail, run: cancelled });
        return { run: cancelled } as DaemonRouteMap[K]["res"];
      }
      case "approvals.list":
        return { approvals: this.approvals.filter((a) => a.status === "pending") } as DaemonRouteMap[K]["res"];
      case "approvals.decide": {
        const r = req as DaemonRouteMap["approvals.decide"]["req"];
        const target = this.approvals.find((a) => a.approval_id === r.approvalId);
        const decided: ApprovalRequestRecord | undefined = target
          ? {
              ...target,
              status: r.approved ? "approved" : "rejected",
              reason: r.reason ?? null,
              decided_by: r.decidedBy ?? "studio-user",
              decided_at: new Date().toISOString(),
              edited_args: r.editedArgs,
            }
          : undefined;
        this.approvals = this.approvals.filter((a) => a.approval_id !== r.approvalId);
        this.health.pending_approvals = this.approvals.length;
        if (decided) {
          const runDetail = this.runsByTrace.get(decided.trace_id);
          if (runDetail) {
            this.runsByTrace.set(decided.trace_id, {
              ...runDetail,
              approvals: runDetail.approvals.map((a) =>
                a.approval_id === decided.approval_id ? decided : a,
              ),
            });
          }
        }
        return { approval: decided } as DaemonRouteMap[K]["res"];
      }
      case "humanInputs.list":
        return { human_inputs: this.humanInputs } as DaemonRouteMap[K]["res"];
      case "humanInputs.submit": {
        const r = req as DaemonRouteMap["humanInputs.submit"]["req"];
        this.humanInputs = this.humanInputs.filter((h) => h.request_id !== r.requestId);
        return { ok: true } as DaemonRouteMap[K]["res"];
      }
      case "feedback.list": {
        const r = req as DaemonRouteMap["feedback.list"]["req"];
        return { feedback: this.feedbackByRunId.get(r.runId) ?? [] } as DaemonRouteMap[K]["res"];
      }
      case "feedback.submit": {
        const r = req as DaemonRouteMap["feedback.submit"]["req"];
        const detail = this.runsByTrace.get(r.runId);
        const rec: FeedbackRecord = {
          id: `fb_mem_${this.seq++}`,
          workspace_id: detail?.run.workspace_id ?? "starter",
          run_id: r.runId,
          rating: r.rating,
          correction: r.correction ?? null,
          actor: (r.actor as FeedbackRecord["actor"]) ?? { kind: "user", id: "user:local" },
          source: r.source ?? "studio",
          created_at: new Date().toISOString(),
          resolved_at: null,
        };
        const prev = this.feedbackByRunId.get(r.runId) ?? [];
        this.feedbackByRunId.set(r.runId, [rec, ...prev]);
        return rec as DaemonRouteMap[K]["res"];
      }
      case "workflows.list": {
        const r = req as DaemonRouteMap["workflows.list"]["req"];
        return {
          workflows: (this.workflowsByWs.get(r.workspaceId) ?? []).map(toSummary),
        } as DaemonRouteMap[K]["res"];
      }
      case "workflows.get": {
        const r = req as DaemonRouteMap["workflows.get"]["req"];
        const found = (this.workflowsByWs.get(r.workspaceId) ?? []).find((w) => w.name === r.name);
        if (!found) throw new Error(`Workflow not found: ${r.name}`);
        return { workflow: found } as DaemonRouteMap[K]["res"];
      }
      case "workflows.validate": {
        const r = req as DaemonRouteMap["workflows.validate"]["req"];
        const existing = r.name
          ? (this.workflowsByWs.get(r.workspaceId) ?? []).find((w) => w.name === r.name)
          : undefined;
        return {
          workflow: existing
            ? { ...existing, raw_markdown: r.content }
            : {
                name: r.name ?? "untitled",
                file_name: `${r.name ?? "untitled"}.md`,
                raw_markdown: r.content,
                inputs: [],
                diagnostics: [],
              },
        } as DaemonRouteMap[K]["res"];
      }
      case "workflows.create": {
        const r = req as DaemonRouteMap["workflows.create"]["req"];
        const wf: WorkflowDetail = {
          name: r.name,
          file_name: `${r.name}.md`,
          raw_markdown: r.content ?? `---\nname: ${r.name}\n---\nPrompt.\n`,
          inputs: [],
          diagnostics: [],
        };
        this.seedWorkflow(r.workspaceId, wf);
        return { workflow: wf } as DaemonRouteMap[K]["res"];
      }
      case "workflows.save": {
        const r = req as DaemonRouteMap["workflows.save"]["req"];
        const existing = (this.workflowsByWs.get(r.workspaceId) ?? []).find((w) => w.name === r.name);
        const wf: WorkflowDetail = existing
          ? { ...existing, raw_markdown: r.content }
          : { name: r.name, file_name: `${r.name}.md`, raw_markdown: r.content, inputs: [], diagnostics: [] };
        this.seedWorkflow(r.workspaceId, wf);
        return { workflow: wf } as DaemonRouteMap[K]["res"];
      }
      case "workflows.remove": {
        const r = req as DaemonRouteMap["workflows.remove"]["req"];
        const list = this.workflowsByWs.get(r.workspaceId) ?? [];
        this.workflowsByWs.set(r.workspaceId, list.filter((w) => w.name !== r.name));
        return { deleted: r.name } as DaemonRouteMap[K]["res"];
      }
      case "workflows.toggleSchedule": {
        const r = req as DaemonRouteMap["workflows.toggleSchedule"]["req"];
        const found = (this.workflowsByWs.get(r.workspaceId) ?? []).find((w) => w.name === r.name);
        if (!found) throw new Error(`Workflow not found: ${r.name}`);
        return {
          workflow: found,
          schedules: this.schedulesByWs.get(r.workspaceId) ?? [],
        } as DaemonRouteMap[K]["res"];
      }
      case "workflows.resumeAutorun": {
        const r = req as DaemonRouteMap["workflows.resumeAutorun"]["req"];
        const state = {
          workspace_id: r.workspaceId,
          workflow_name: r.name,
          consecutive_failures: 0,
          suspended: false,
          updated_at: new Date().toISOString(),
        };
        return { ok: true, autorun_state: state } as DaemonRouteMap[K]["res"];
      }
      case "workflows.autorunSkips": {
        const r = req as DaemonRouteMap["workflows.autorunSkips"]["req"];
        return { skips: this.autorunSkipsByWs.get(r.workspaceId) ?? [] } as DaemonRouteMap[K]["res"];
      }
      case "conversations.get": {
        const r = req as DaemonRouteMap["conversations.get"]["req"];
        return (
          this.conversations.get(`${r.workspaceId}::${r.workflowName}::${r.key}`) ?? {
            workspace_id: r.workspaceId,
            workflow: r.workflowName,
            key: r.key,
            policy: { max_turns: 10, ttl: "24h", ttl_ms: 86_400_000, max_chars: 8000 },
            turns: [],
            last: null,
            markdown: "",
            summary: null,
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "conversations.delete": {
        const r = req as DaemonRouteMap["conversations.delete"]["req"];
        const k = `${r.workspaceId}::${r.workflowName}::${r.key}`;
        const prev = this.conversations.get(k);
        this.conversations.delete(k);
        return {
          ok: true,
          workspace_id: r.workspaceId,
          workflow: r.workflowName,
          key: r.key,
          deleted: prev?.turns.length ?? 0,
        } as DaemonRouteMap[K]["res"];
      }
      case "tests.list": {
        const r = req as DaemonRouteMap["tests.list"]["req"];
        return (this.testsByWs.get(r.workspaceId) ?? { suites: [], diagnostics: [] }) as DaemonRouteMap[K]["res"];
      }
      case "tests.run":
        return { targets: [], diagnostics: [], results: [], passed: 0, failed: 0 } as DaemonRouteMap[K]["res"];
      case "tests.saveFromRun": {
        const r = req as DaemonRouteMap["tests.saveFromRun"]["req"];
        const detail = this.runsByTrace.get(r.traceId);
        return {
          file: `workflows/${detail?.run.workflow_name ?? "workflow"}.test.yaml`,
          case_name: `from_${r.traceId}`,
          workflow_name: detail?.run.workflow_name ?? "workflow",
        } as DaemonRouteMap[K]["res"];
      }
      case "evals.list": {
        const r = req as DaemonRouteMap["evals.list"]["req"];
        return (this.evalsByWs.get(r.workspaceId) ?? { suites: [], diagnostics: [] }) as DaemonRouteMap[K]["res"];
      }
      case "evals.results": {
        const r = req as DaemonRouteMap["evals.results"]["req"];
        return {
          workflow: r.workflowName,
          runs: this.evalRunsByKey.get(`${r.workspaceId}::${r.workflowName}`) ?? [],
        } as DaemonRouteMap[K]["res"];
      }
      case "evals.run": {
        const r = req as DaemonRouteMap["evals.run"]["req"];
        return {
          targets: [r.workflowName],
          diagnostics: [],
          runs: [],
          results: [],
          passed: 0,
          failed: 0,
        } as RunEvalsSummary as DaemonRouteMap[K]["res"];
      }
      case "evals.saveFromRun": {
        const r = req as DaemonRouteMap["evals.saveFromRun"]["req"];
        return {
          file: `workflows/${r.workflowName}.eval.yaml`,
          case_id: r.caseId ?? `case_${this.seq++}`,
          workflow_name: r.workflowName,
          case: { id: r.caseId ?? `case_${this.seq}`, input: {}, expect: { status: "completed" } },
        } as DaemonRouteMap[K]["res"];
      }
      case "knowledgeGaps.list": {
        const r = req as DaemonRouteMap["knowledgeGaps.list"]["req"];
        return (
          this.knowledgeGapsByWs.get(r.workspaceId) ?? { days: r.days ?? 30, total_unresolved_down: 0, gaps: [] }
        ) as DaemonRouteMap[K]["res"];
      }
      case "knowledgeGaps.dismiss": {
        const r = req as DaemonRouteMap["knowledgeGaps.dismiss"]["req"];
        const cur = this.knowledgeGapsByWs.get(r.workspaceId);
        if (cur) {
          this.knowledgeGapsByWs.set(r.workspaceId, {
            ...cur,
            gaps: cur.gaps.filter((g) => g.group_key !== r.gapKey),
          });
        }
        return { dismissed: true, gap_key: r.gapKey, feedback_resolved: 0 } as DaemonRouteMap[K]["res"];
      }
      case "evolution.evolveWorkflow": {
        const r = req as DaemonRouteMap["evolution.evolveWorkflow"]["req"];
        const traceId = `trc_evolve_${this.seq++}`;
        return {
          trace_id: traceId,
          session_id: `sess_evolve_${this.seq}`,
          candidate_id: `cand_evolve_${this.seq}`,
          target_workflow: r.workflowName,
        } as DaemonRouteMap[K]["res"];
      }
      case "candidates.get": {
        const r = req as DaemonRouteMap["candidates.get"]["req"];
        const found = this.candidatesByKey.get(`${r.workspaceId}::${r.candidateId}`);
        if (!found) throw new Error(`Candidate not found: ${r.candidateId}`);
        return { candidate: found } as DaemonRouteMap[K]["res"];
      }
      case "candidates.discard": {
        const r = req as DaemonRouteMap["candidates.discard"]["req"];
        this.candidatesByKey.delete(`${r.workspaceId}::${r.candidateId}`);
        return { ok: true } as DaemonRouteMap[K]["res"];
      }
      case "candidates.promote": {
        const r = req as DaemonRouteMap["candidates.promote"]["req"];
        const revId = `rev_${this.seq++}`;
        const rev: RevisionDetail = {
          revision: {
            revision_id: revId,
            workspace_id: r.workspaceId,
            kind: "promoted",
            summary: r.summary ?? "Promoted candidate",
            candidate_id: r.candidateId,
            changed_files: [],
            verification_passed: true,
            created_at: new Date().toISOString(),
          },
          diffs: [],
          verification: null,
          files: {},
        };
        this.seedRevision(r.workspaceId, rev);
        return { revision: rev } as DaemonRouteMap[K]["res"];
      }
      case "revisions.list": {
        const r = req as DaemonRouteMap["revisions.list"]["req"];
        let list = this.revisionsByWs.get(r.workspaceId) ?? [];
        if (r.workflow) list = list.filter((item) => item.target_workflow === r.workflow);
        if (r.limit) list = list.slice(0, r.limit);
        return { revisions: list } as DaemonRouteMap[K]["res"];
      }
      case "revisions.get": {
        const r = req as DaemonRouteMap["revisions.get"]["req"];
        const found = this.revisionDetailsByKey.get(`${r.workspaceId}::${r.revisionId}`);
        if (!found) throw new Error(`Revision not found: ${r.revisionId}`);
        return { revision: found } as DaemonRouteMap[K]["res"];
      }
      case "revisions.snapshot": {
        const r = req as DaemonRouteMap["revisions.snapshot"]["req"];
        const rev: RevisionDetail = {
          revision: {
            revision_id: `rev_snap_${this.seq++}`,
            workspace_id: r.workspaceId,
            target_workflow: r.workflow ?? null,
            kind: "manual",
            summary: r.summary ?? "Manual snapshot",
            changed_files: [],
            verification_passed: true,
            created_at: new Date().toISOString(),
          },
          diffs: [],
          verification: null,
          files: {},
        };
        this.seedRevision(r.workspaceId, rev);
        return { revision: rev } as DaemonRouteMap[K]["res"];
      }
      case "revisions.revert": {
        const r = req as DaemonRouteMap["revisions.revert"]["req"];
        const candId = `cand_revert_${this.seq++}`;
        const cand: CandidateDetail = {
          candidate_id: candId,
          workspace_id: r.workspaceId,
          target_workflow: "",
          status: "verified",
          summary: `Revert ${r.revisionId} (${r.mode ?? "undo_revision"})`,
          revert_of_revision_id: r.revisionId,
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
          diffs: [],
        };
        this.seedCandidate(r.workspaceId, cand);
        return { candidate: cand } as DaemonRouteMap[K]["res"];
      }
      case "tools.overview": {
        const r = req as DaemonRouteMap["tools.overview"]["req"];
        return (
          this.toolsByWs.get(r.workspaceId) ?? {
            tools: [],
            mcp_servers: [],
            a2a_peers: [],
            tool_configs: [],
            mcp_server_configs: [],
            a2a_peer_configs: [],
            sandbox_allowed_hosts: [],
            tool_used_by: {},
            mcp_used_by: {},
            a2a_used_by: {},
            raw_yaml: "",
            files: ["config/tools.yaml"],
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "tools.rawGet": {
        const r = req as DaemonRouteMap["tools.rawGet"]["req"];
        const cur = this.toolsByWs.get(r.workspaceId);
        return { file: r.file, raw_yaml: cur?.raw_yaml ?? "" } as DaemonRouteMap[K]["res"];
      }
      case "tools.saveYaml":
      case "tools.saveSandboxNetwork":
      case "tools.upsert":
      case "tools.remove":
      case "mcp.upsert":
      case "mcp.remove":
      case "a2a.upsert":
      case "a2a.remove": {
        const wsId = (req as { workspaceId: string }).workspaceId;
        return this.handleBuiltInRoute("tools.overview", { workspaceId: wsId }) as DaemonRouteMap[K]["res"];
      }
      case "mcp.reconnect":
        return { mcp_servers: [], tools: [] } as DaemonRouteMap[K]["res"];
      case "a2a.refresh": {
        const r = req as DaemonRouteMap["a2a.refresh"]["req"];
        return {
          peer: { name: r.peerName, state: "connected", tool_count: 0, skills: [], last_updated_ms: Date.now() },
          a2a_peers: [],
          tools: [],
        } as DaemonRouteMap[K]["res"];
      }
      case "tools.test":
        return { ok: true, output: "{}", latency_ms: 1 } as DaemonRouteMap[K]["res"];
      case "connections.overview": {
        const r = req as DaemonRouteMap["connections.overview"]["req"];
        return (
          this.connectionsByWs.get(r.workspaceId) ?? {
            connections: [],
            diagnostics: [],
            files: ["config/connections.yaml"],
            raw_yaml: "",
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "connections.saveYaml":
      case "connections.upsert":
      case "connections.remove": {
        const wsId = (req as { workspaceId: string }).workspaceId;
        return this.handleBuiltInRoute("connections.overview", { workspaceId: wsId }) as DaemonRouteMap[K]["res"];
      }
      case "connections.test":
        return { ok: true, message: "ok", latency_ms: 1 } as DaemonRouteMap[K]["res"];
      case "connections.introspect":
        return { dialect: "sqlite", tables: [] } as DaemonRouteMap[K]["res"];
      case "connections.indexStatus":
      case "connections.reindex": {
        const r = req as DaemonRouteMap["connections.indexStatus"]["req"];
        return (
          this.knowledgeStatusByKey.get(`${r.workspaceId}::${r.connectionName}`) ?? {
            state: "idle",
            doc_count: 0,
            chunk_count: 0,
            failures: [],
          }
        ) as DaemonRouteMap[K]["res"];
      }
      case "connections.searchPreview":
        return { hits: [], total_hits: 0 } as DaemonRouteMap[K]["res"];
      case "connections.upsertDoc": {
        const r = req as DaemonRouteMap["connections.upsertDoc"]["req"];
        return { doc_id: r.doc.doc_id, path: `knowledge/${r.doc.doc_id}.md`, chunks_indexed: 1, resolved_feedback_count: 0 } as DaemonRouteMap[K]["res"];
      }
      case "connections.deleteDoc":
        return { deleted: true } as DaemonRouteMap[K]["res"];
      case "models.overview": {
        const r = req as DaemonRouteMap["models.overview"]["req"];
        return (
          this.modelsByWs.get(r.workspaceId) ?? { default: null, models: [], raw_yaml: "" }
        ) as DaemonRouteMap[K]["res"];
      }
      case "models.saveYaml":
      case "models.upsert":
      case "models.remove":
      case "models.setDefault": {
        const wsId = (req as { workspaceId: string }).workspaceId;
        const cur = this.modelsByWs.get(wsId) ?? { default: null, models: [], raw_yaml: "" };
        if (route === "models.setDefault") {
          const next = { ...cur, default: (req as DaemonRouteMap["models.setDefault"]["req"]).modelName };
          this.modelsByWs.set(wsId, next);
          return next as DaemonRouteMap[K]["res"];
        }
        return cur as DaemonRouteMap[K]["res"];
      }
      case "models.test":
        return { ok: true, message: "ok" } as DaemonRouteMap[K]["res"];
      case "services.list": {
        const r = req as DaemonRouteMap["services.list"]["req"];
        const cur = this.servicesByWs.get(r.workspaceId);
        return {
          services: cur?.service_statuses ?? [],
          configs: cur?.services ?? [],
          raw_yaml: cur?.raw_yaml ?? "",
        } as DaemonRouteMap[K]["res"];
      }
      case "services.saveYaml":
      case "services.upsert":
      case "services.remove":
      case "services.toggle": {
        const wsId = (req as { workspaceId: string }).workspaceId;
        return (this.servicesByWs.get(wsId) ?? { services: [], service_statuses: [], raw_yaml: "" }) as DaemonRouteMap[K]["res"];
      }
      case "services.lifecycle": {
        const r = req as DaemonRouteMap["services.lifecycle"]["req"];
        return {
          status: {
            workspace_id: r.workspaceId,
            workspace_name: r.workspaceId,
            id: r.serviceId,
            name: r.serviceId,
            enabled: true,
            state: r.action === "stop" ? "stopped" : "running",
            restart_count: 0,
            restart_policy: "never",
            has_stop_command: false,
            recent_logs: [],
          },
        } as DaemonRouteMap[K]["res"];
      }
      case "panels.list": {
        const r = req as DaemonRouteMap["panels.list"]["req"];
        return { panels: this.panelsByWs.get(r.workspaceId) ?? [] } as DaemonRouteMap[K]["res"];
      }
      case "panels.create": {
        const r = req as DaemonRouteMap["panels.create"]["req"];
        const panel: PanelSourceResponse = {
          name: r.name,
          file_name: `${r.name}.panel.tsx`,
          content: r.content ?? "",
          diagnostics: [],
        };
        this.panelSourcesByKey.set(`${r.workspaceId}::${r.name}`, panel);
        return { panel } as DaemonRouteMap[K]["res"];
      }
      case "panels.remove": {
        const r = req as DaemonRouteMap["panels.remove"]["req"];
        this.panelsByWs.set(
          r.workspaceId,
          (this.panelsByWs.get(r.workspaceId) ?? []).filter((p) => p.name !== r.panelName),
        );
        return { deleted: r.panelName } as DaemonRouteMap[K]["res"];
      }
      case "panels.sourceGet": {
        const r = req as DaemonRouteMap["panels.sourceGet"]["req"];
        return {
          panel: this.panelSourcesByKey.get(`${r.workspaceId}::${r.panelName}`) ?? {
            name: r.panelName,
            file_name: `${r.panelName}.panel.tsx`,
            content: "",
            diagnostics: [],
          },
        } as DaemonRouteMap[K]["res"];
      }
      case "panels.sourceSave": {
        const r = req as DaemonRouteMap["panels.sourceSave"]["req"];
        const panel: PanelSourceResponse = {
          name: r.panelName,
          file_name: `${r.panelName}.panel.tsx`,
          content: r.content,
          diagnostics: [],
        };
        this.panelSourcesByKey.set(`${r.workspaceId}::${r.panelName}`, panel);
        return { panel } as DaemonRouteMap[K]["res"];
      }
      case "panels.mount":
      case "panels.reload":
      case "panels.snapshot":
      case "panels.event":
      case "panels.viewport": {
        const r = req as { workspaceId: string; panelName: string };
        return {
          snapshot: this.panelSnapshotsByKey.get(`${r.workspaceId}::${r.panelName}`) ?? {
            panel_name: r.panelName,
            revision: 1,
            mounted: true,
            paused: false,
            root: null,
            logs: [],
            nav_commands: [],
          },
        } as DaemonRouteMap[K]["res"];
      }
      case "panels.workbench":
      case "panels.dispose":
        return { ok: true } as DaemonRouteMap[K]["res"];
      case "widgets.list": {
        const r = (req as DaemonRouteMap["widgets.list"]["req"]) ?? {};
        const wsFilter = r.workspaceId?.trim();
        const cards = wsFilter && wsFilter !== "all"
          ? this.widgetCards.filter((c) => c.workspaceId === wsFilter)
          : [...this.widgetCards];
        return {
          cards,
          snapshot_path: `${this.markletHome}/widgets/snapshot.json`,
        } as DaemonRouteMap[K]["res"];
      }
      case "widgets.reload":
        return {
          ok: true,
          generated_at: new Date().toISOString(),
          card_count: this.widgetCards.length,
          snapshot_path: `${this.markletHome}/widgets/snapshot.json`,
        } as DaemonRouteMap[K]["res"];
      case "widgets.refreshCard": {
        const r = req as DaemonRouteMap["widgets.refreshCard"]["req"];
        const found = this.widgetCards.find(
          (c) => c.workspaceId === r.workspaceId && c.widgetId === r.widgetId,
        );
        return {
          started: Boolean(found),
          trace_id: `trc_widget_refresh_${this.seq++}`,
          status: "completed",
          ...(found ? { card: found } : {}),
        } as DaemonRouteMap[K]["res"];
      }
      case "widgets.remove": {
        const r = req as DaemonRouteMap["widgets.remove"]["req"];
        const before = this.widgetCards.length;
        this.widgetCards = this.widgetCards.filter(
          (c) => !(c.workspaceId === r.workspaceId && c.widgetId === r.widgetId),
        );
        return { deleted: this.widgetCards.length < before } as DaemonRouteMap[K]["res"];
      }
    }
  }
}

/** Open `./App.tsx` (relative to the test file) backed by `InMemoryDaemonAdapter` via `toNativeModuleStub()`. */
export async function openWithDaemon(
  appEntry: string,
  daemon: InMemoryDaemonAdapter,
  options?: Omit<OpenOptions, "modules">,
): Promise<App> {
  return await open(appEntry, {
    platform: "macos",
    width: 1320,
    height: 860,
    ...options,
    modules: {
      "marklet-native": daemon.toNativeModuleStub(),
    },
  });
}
