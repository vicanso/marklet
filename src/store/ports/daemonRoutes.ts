import type { PreferencesFilePayload } from "../../lib/preferences";
import type {
  A2aPeerConfig,
  A2aPeerStatus,
  ActorsOverviewResponse,
  ApprovalRequestRecord,
  AttachmentPreviewResponse,
  CandidateDetail,
  ConnectionConfig,
  ConnectionsOverviewResponse,
  ConnectionTestResult,
  ConversationResponse,
  DaemonBootstrapPayload,
  DaemonHealth,
  DismissKnowledgeGapResult,
  EvalFileDiagnostic,
  EvalRunSummary,
  EvalSuiteSummary,
  EvolveWorkflowRequest,
  EvolveWorkflowResponse,
  FeedbackRating,
  FeedbackRecord,
  FeedbackSource,
  GeneratedTypesResult,
  HumanInputRequestRecord,
  KnowledgeDeleteResult,
  KnowledgeGapsResponse,
  KnowledgeIndexStatus,
  KnowledgeSearchResult,
  KnowledgeUpsertInput,
  KnowledgeUpsertResult,
  KvCacheBackend,
  KvConnectionTestResult,
  ManagedServiceConfig,
  ManagedServicesOverview,
  ManagedServiceStatus,
  McpServerConfig,
  McpServerStatus,
  ModelConfig,
  ModelsOverviewResponse,
  NetworkProfileEntry,
  NetworkProfileTestResult,
  NetworksOverview,
  NodeIdentityInfo,
  OverviewProblemsResponse,
  OverviewSinceResponse,
  PanelEntry,
  PanelSessionKeyPayload,
  PanelSourceResponse,
  PanelStateSnapshot,
  PanelViewportState,
  PanelWorkbenchState,
  RevertMode,
  RevisionDetail,
  RevisionSummary,
  RunDetail,
  RunEvalsSummary,
  RunEvent,
  RunRecord,
  RunTestsSummary,
  SaveEvalCaseResult,
  SaveTestCaseResult,
  ScheduleInputSpec,
  SchedulePreviewResult,
  ScheduleStatusItem,
  SecretInfo,
  SessionListQuery,
  SessionSummary,
  SpooledAttachmentInfo,
  SqlIntrospectResponse,
  StartRunParams,
  StatsOverview,
  StatsRange,
  StorageCleanupResult,
  StorageStatsOverview,
  TestFileDiagnostic,
  ToolConfig,
  ToolsOverviewResponse,
  ToolTestResult,
  TriggerSkipEvent,
  UnifiedToolInfo,
  WeekStart,
  WidgetCardRecord,
  WorkflowAutorunState,
  WorkflowDetail,
  WorkflowSummary,
  WorkflowTestSuiteSummary,
  WorkflowTokenBudget,
  WorkspaceKvCacheConfigInput,
  WorkspaceRecord,
  WorkspaceTimeConfig,
} from "../protocolTypes";

/**
 * Exhaustive typed route contract between the workbench store and the Marklet daemon.
 * Both `MarkletNativeDaemonAdapter` and `InMemoryDaemonAdapter.toNativeModuleStub()`
 * share the single bidirectional `encodeDaemonRoute` / `decodeDaemonRequest` codec below.
 */
export interface DaemonRouteMap {
  // ── System, Health, Overview & Global Preferences ──
  "system.health": { req: void; res: DaemonHealth };
  "system.nodeIdentity": { req: void; res: NodeIdentityInfo };
  "system.storageStats": { req: void; res: { storage: StorageStatsOverview } };
  "system.storageCleanup": { req: { vacuum?: boolean } | void; res: { result: StorageCleanupResult } };
  "system.stats": { req: { range: StatsRange; workspaceId: string }; res: { stats: StatsOverview } };
  "system.overviewProblems": { req: { workspaceId: string }; res: OverviewProblemsResponse };
  "system.overviewSince": { req: { since: string; workspaceId: string }; res: OverviewSinceResponse };
  "system.preferencesGet": {
    req: void;
    res: { preferences?: Partial<PreferencesFilePayload>; exists?: boolean; path?: string };
  };
  "system.preferencesSave": { req: PreferencesFilePayload; res: { ok?: boolean } };
  "system.markletEnvDts": { req: void; res: { content: string } };
  "system.kvCacheTest": {
    req: { workspace_id?: string | null; backend: KvCacheBackend; redis_url: string; timeout_ms?: number };
    res: KvConnectionTestResult;
  };
  "system.schedulesList": { req: { workspaceId: string }; res: { schedules: ScheduleStatusItem[] } };
  "system.schedulePreview": { req: { schedule: ScheduleInputSpec | unknown; count?: number }; res: SchedulePreviewResult };
  "system.networksOverview": { req: void; res: NetworksOverview };
  "system.networksSaveYaml": { req: { rawYaml: string }; res: NetworksOverview };
  "system.networksUpsert": {
    req: { previousName?: string | null; name: string; label?: string | null; cidrs: string[]; probes: string[]; exclude_vpn: boolean };
    res: NetworksOverview;
  };
  "system.networksDelete": { req: { name: string }; res: NetworksOverview };
  "system.networksTest": {
    req: { name?: string | null; profile?: NetworkProfileEntry | null };
    res: NetworkProfileTestResult;
  };
  "system.secretsSave": { req: { key: string; value?: string; remark?: string }; res: { ok?: boolean } };
  "system.secretsDelete": { req: { key: string }; res: { ok?: boolean } };
  "attachments.spool": { req: { dataUrl: string }; res: SpooledAttachmentInfo };
  "attachments.preview": { req: { filename: string }; res: AttachmentPreviewResponse };

  // ── Workspaces, Config & Actors ──
  "workspaces.list": { req: void; res: { workspaces: WorkspaceRecord[]; default_workspaces_dir?: string } };
  "workspaces.create": {
    req: { name?: string; path?: string; seed_if_empty?: boolean; create_if_missing?: boolean };
    res: { workspace: WorkspaceRecord };
  };
  "workspaces.rename": { req: { workspaceId: string; name: string }; res: { workspace: WorkspaceRecord } };
  "workspaces.remove": { req: { workspaceId: string }; res: { deleted?: string } };
  "workspaces.configGet": { req: { workspaceId: string }; res: WorkspaceTimeConfig };
  "workspaces.configSave": {
    req: {
      workspaceId: string;
      timezone?: string | null;
      week_start?: WeekStart | null;
      default_token_budget?: WorkflowTokenBudget | null;
      kv_cache?: WorkspaceKvCacheConfigInput | null;
    };
    res: WorkspaceTimeConfig;
  };
  "workspaces.actorsGet": { req: { workspaceId: string }; res: ActorsOverviewResponse };
  "workspaces.actorsSave": {
    req: { workspaceId: string; groups?: Record<string, string[]>; raw_yaml?: string };
    res: ActorsOverviewResponse;
  };
  "workspaces.generateTypes": { req: { workspaceId: string }; res: GeneratedTypesResult };
  "workspaces.secretsList": { req: { workspaceId: string }; res: { secrets: SecretInfo[] } };

  // ── Sessions, Runs, Approvals, Human Inputs & Feedback ──
  "sessions.list": { req: SessionListQuery; res: { sessions: SessionSummary[]; runs: RunRecord[]; has_more?: boolean } };
  "runs.get": { req: { traceId: string }; res: { detail: RunDetail } };
  "runs.start": { req: StartRunParams; res: { run: RunRecord } };
  "runs.cancel": { req: { traceId: string }; res: { run: RunRecord } };
  "approvals.list": { req: void; res: { approvals: ApprovalRequestRecord[] } };
  "approvals.decide": {
    req: { approvalId: string; approved: boolean; decidedBy?: string; reason?: string; editedArgs?: Record<string, unknown> };
    res: { approval?: ApprovalRequestRecord };
  };
  "humanInputs.list": { req: void; res: { human_inputs: HumanInputRequestRecord[] } };
  "humanInputs.submit": { req: { requestId: string; values: Record<string, unknown> }; res: { ok?: boolean } };
  "feedback.list": { req: { workspaceId: string; runId: string; limit?: number }; res: { feedback: FeedbackRecord[] } };
  "feedback.submit": {
    req: { runId: string; rating: FeedbackRating; correction?: string; actor?: unknown; source?: FeedbackSource | string };
    res: FeedbackRecord;
  };

  // ── Workflows, Conversations, Tests, Evals & Knowledge Gaps ──
  "workflows.list": { req: { workspaceId: string }; res: { workflows: WorkflowSummary[] } };
  "workflows.get": { req: { workspaceId: string; name: string }; res: { workflow: WorkflowDetail } };
  "workflows.validate": { req: { workspaceId: string; content: string; name?: string }; res: { workflow: WorkflowDetail } };
  "workflows.create": { req: { workspaceId: string; name: string; content?: string }; res: { workflow: WorkflowDetail } };
  "workflows.save": { req: { workspaceId: string; name: string; content: string }; res: { workflow: WorkflowDetail } };
  "workflows.remove": { req: { workspaceId: string; name: string }; res: { deleted: string } };
  "workflows.toggleSchedule": {
    req: { workspaceId: string; name: string; enabled: boolean };
    res: { workflow: WorkflowDetail; schedules: ScheduleStatusItem[] };
  };
  "workflows.resumeAutorun": {
    req: { workspaceId: string; name: string };
    res: { ok: boolean; autorun_state: WorkflowAutorunState };
  };
  "workflows.autorunSkips": {
    req: { workspaceId: string; since?: string; workflow?: string; limit?: number };
    res: { skips: TriggerSkipEvent[] };
  };
  "conversations.get": { req: { workspaceId: string; workflowName: string; key: string }; res: ConversationResponse };
  "conversations.delete": {
    req: { workspaceId: string; workflowName: string; key: string };
    res: { ok: boolean; workspace_id: string; workflow: string; key: string; deleted: number };
  };
  "tests.list": { req: { workspaceId: string }; res: { suites: WorkflowTestSuiteSummary[]; diagnostics: TestFileDiagnostic[] } };
  "tests.run": {
    req: { workspaceId: string; workflow?: string; caseName?: string; includeCallers?: boolean };
    res: RunTestsSummary;
  };
  "tests.saveFromRun": { req: { workspaceId: string; traceId: string }; res: SaveTestCaseResult };
  "evals.list": { req: { workspaceId: string }; res: { suites: EvalSuiteSummary[]; diagnostics: EvalFileDiagnostic[] } };
  "evals.results": {
    req: { workspaceId: string; workflowName: string; limit?: number };
    res: { workflow: string; runs: EvalRunSummary[] };
  };
  "evals.run": {
    req: { workspaceId: string; workflowName: string; caseId?: string; model?: string };
    res: RunEvalsSummary;
  };
  "evals.saveFromRun": {
    req: { workspaceId: string; workflowName: string; runId: string; caseId?: string };
    res: SaveEvalCaseResult;
  };
  "knowledgeGaps.list": { req: { workspaceId: string; days?: number }; res: KnowledgeGapsResponse };
  "knowledgeGaps.dismiss": { req: { workspaceId: string; gapKey: string }; res: DismissKnowledgeGapResult };

  // ── Evolution (Candidate & Revision) ──
  "evolution.evolveWorkflow": {
    req: { workspaceId: string; workflowName: string; body: EvolveWorkflowRequest };
    res: EvolveWorkflowResponse;
  };
  "candidates.get": { req: { workspaceId: string; candidateId: string }; res: { candidate: CandidateDetail } };
  "candidates.discard": { req: { workspaceId: string; candidateId: string }; res: { ok: boolean } };
  "candidates.promote": { req: { workspaceId: string; candidateId: string; summary?: string }; res: { revision: RevisionDetail } };
  "revisions.list": {
    req: { workspaceId: string; workflow?: string; limit?: number };
    res: { revisions: RevisionSummary[] };
  };
  "revisions.get": { req: { workspaceId: string; revisionId: string }; res: { revision: RevisionDetail } };
  "revisions.snapshot": {
    req: { workspaceId: string; workflow?: string; summary?: string };
    res: { revision: RevisionDetail };
  };
  "revisions.revert": { req: { workspaceId: string; revisionId: string; mode?: RevertMode }; res: { candidate: CandidateDetail } };

  // ── Registry (Tools, MCP, A2A), Connections, Models & Managed Services ──
  "tools.overview": { req: { workspaceId: string; includeRaw?: boolean }; res: ToolsOverviewResponse };
  "tools.rawGet": { req: { workspaceId: string; file: string }; res: { file: string; raw_yaml: string } };
  "tools.saveYaml": { req: { workspaceId: string; rawYaml: string; file?: string }; res: ToolsOverviewResponse };
  "tools.saveSandboxNetwork": { req: { workspaceId: string; allowedHosts: string[] }; res: ToolsOverviewResponse };
  "tools.upsert": { req: { workspaceId: string; tool: ToolConfig; originalName?: string }; res: ToolsOverviewResponse };
  "tools.remove": { req: { workspaceId: string; toolName: string }; res: ToolsOverviewResponse };
  "tools.test": { req: { workspaceId: string; toolName: string; args: unknown }; res: ToolTestResult };
  "mcp.upsert": { req: { workspaceId: string; server: McpServerConfig; originalName?: string }; res: ToolsOverviewResponse };
  "mcp.remove": { req: { workspaceId: string; serverName: string }; res: ToolsOverviewResponse };
  "mcp.reconnect": { req: { workspaceId: string; serverName: string }; res: { mcp_servers: McpServerStatus[]; tools: UnifiedToolInfo[] } };
  "a2a.upsert": { req: { workspaceId: string; peer: A2aPeerConfig; originalName?: string }; res: ToolsOverviewResponse };
  "a2a.remove": { req: { workspaceId: string; peerName: string }; res: ToolsOverviewResponse };
  "a2a.refresh": {
    req: { workspaceId: string; peerName: string };
    res: { peer: A2aPeerStatus; a2a_peers: A2aPeerStatus[]; tools: UnifiedToolInfo[] };
  };
  "connections.overview": { req: { workspaceId: string }; res: ConnectionsOverviewResponse };
  "connections.saveYaml": { req: { workspaceId: string; rawYaml: string }; res: ConnectionsOverviewResponse };
  "connections.upsert": { req: { workspaceId: string; connection: ConnectionConfig; originalName?: string }; res: ConnectionsOverviewResponse };
  "connections.remove": { req: { workspaceId: string; connectionName: string }; res: ConnectionsOverviewResponse };
  "connections.test": { req: { workspaceId: string; connectionName: string }; res: ConnectionTestResult };
  "connections.introspect": { req: { workspaceId: string; connectionName: string }; res: SqlIntrospectResponse };
  "connections.indexStatus": { req: { workspaceId: string; connectionName: string }; res: KnowledgeIndexStatus };
  "connections.reindex": { req: { workspaceId: string; connectionName: string }; res: KnowledgeIndexStatus };
  "connections.searchPreview": {
    req: { workspaceId: string; connectionName: string; query: string; top_k?: number; path_prefix?: string };
    res: KnowledgeSearchResult;
  };
  "connections.upsertDoc": { req: { workspaceId: string; connectionName: string; doc: KnowledgeUpsertInput }; res: KnowledgeUpsertResult };
  "connections.deleteDoc": { req: { workspaceId: string; connectionName: string; docId: string }; res: KnowledgeDeleteResult };
  "models.overview": { req: { workspaceId: string }; res: ModelsOverviewResponse };
  "models.saveYaml": { req: { workspaceId: string; rawYaml: string }; res: ModelsOverviewResponse };
  "models.setDefault": { req: { workspaceId: string; modelName: string | null }; res: ModelsOverviewResponse };
  "models.upsert": { req: { workspaceId: string; model: ModelConfig; originalName?: string }; res: ModelsOverviewResponse };
  "models.remove": { req: { workspaceId: string; modelName: string }; res: ModelsOverviewResponse };
  "models.test": { req: { workspaceId: string; modelName: string }; res: { ok: boolean; message: string } };
  "services.list": {
    req: { workspaceId: string };
    res: { services: ManagedServiceStatus[]; configs?: ManagedServiceConfig[]; raw_yaml?: string };
  };
  "services.saveYaml": { req: { workspaceId: string; rawYaml: string }; res: ManagedServicesOverview };
  "services.upsert": { req: { workspaceId: string; service: ManagedServiceConfig; originalId?: string | null }; res: ManagedServicesOverview };
  "services.remove": { req: { workspaceId: string; serviceId: string }; res: ManagedServicesOverview };
  "services.toggle": { req: { workspaceId: string; serviceId: string; enabled: boolean }; res: ManagedServicesOverview };
  "services.lifecycle": {
    req: { workspaceId: string; serviceId: string; action: "start" | "stop" | "restart" };
    res: { status: ManagedServiceStatus };
  };

  // ── Workspace Panels ──
  "panels.list": { req: { workspaceId: string }; res: { panels: PanelEntry[] } };
  "panels.create": { req: { workspaceId: string; name: string; title: string; content?: string }; res: { panel: PanelSourceResponse } };
  "panels.remove": { req: { workspaceId: string; panelName: string }; res: { deleted?: string } };
  "panels.sourceGet": { req: { workspaceId: string; panelName: string }; res: { panel: PanelSourceResponse } };
  "panels.sourceSave": { req: { workspaceId: string; panelName: string; content: string }; res: { panel: PanelSourceResponse } };
  "panels.mount": {
    req: {
      workspaceId: string;
      panelName: string;
      workbench: PanelWorkbenchState;
      viewport: PanelViewportState;
      paused: boolean;
      keep_panels: PanelSessionKeyPayload[];
    };
    res: { snapshot: PanelStateSnapshot };
  };
  "panels.reload": {
    req: {
      workspaceId: string;
      panelName: string;
      workbench: PanelWorkbenchState;
      viewport: PanelViewportState;
      paused: boolean;
      keep_panels: PanelSessionKeyPayload[];
    };
    res: { snapshot: PanelStateSnapshot };
  };
  "panels.snapshot": { req: { workspaceId: string; panelName: string }; res: { snapshot: PanelStateSnapshot } };
  "panels.event": {
    req: { workspaceId: string; panelName: string; handlerId: string; value: unknown };
    res: { snapshot: PanelStateSnapshot };
  };
  "panels.viewport": { req: { workspaceId: string; panelName: string; viewport: PanelViewportState }; res: { snapshot: PanelStateSnapshot } };
  "panels.workbench": {
    req: {
      workspaceId: string;
      workbench: PanelWorkbenchState;
      paused: boolean;
      keep_panels: PanelSessionKeyPayload[];
    };
    res: { ok?: boolean };
  };
  "panels.dispose": {
    req: { workspaceId?: string; panelName?: string; keep_panels?: PanelSessionKeyPayload[] } | void;
    res: { ok?: boolean };
  };
  "widgets.list": {
    req: { workspaceId?: string } | void;
    res: { cards: WidgetCardRecord[]; snapshot_path?: string };
  };
  "widgets.reload": {
    req: void;
    res: { ok: boolean; generated_at: string; card_count: number; snapshot_path: string };
  };
  "widgets.refreshCard": {
    req: { workspaceId: string; widgetId: string };
    res: { started: boolean; trace_id: string; status: string; card?: WidgetCardRecord };
  };
  "widgets.remove": {
    req: { workspaceId: string; widgetId: string };
    res: { deleted: boolean };
  };
}

export type DaemonRouteKey = keyof DaemonRouteMap;
export type DaemonRouteArgs<K extends DaemonRouteKey> =
  DaemonRouteMap[K]["req"] extends void ? [] : [req: DaemonRouteMap[K]["req"]];

/**
 * Two-tier DaemonPort seam: 7 narrow methods replace all raw HTTP paths above the adapter layer.
 * `MarkletNativeDaemonAdapter` implements this over `MarkletNative`; `InMemoryDaemonAdapter`
 * implements it in-memory and can project back to `toNativeModuleStub()` via `decodeDaemonRequest`.
 */
export interface DaemonPort {
  storageNamespace(): string;
  bootstrap(): Promise<DaemonBootstrapPayload>;
  call<K extends DaemonRouteKey>(
    route: K,
    ...args: DaemonRouteArgs<K>
  ): Promise<DaemonRouteMap[K]["res"]>;
  subscribe(onEvent: (event: RunEvent) => void): () => void;
  setUiVisible(visible: boolean): void;
  reclaimMemory(): void;
  reloadWidgets(): void;
  shutdown(): Promise<void>;
}

export interface EncodedDaemonRequest {
  method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  path: string;
  body?: unknown;
}

function enc(v: string): string {
  return encodeURIComponent(v);
}

function dec(v: string): string {
  return decodeURIComponent(v);
}

function buildQuery(entries: Array<[string, string | number | boolean | undefined | null]>): string {
  const parts: string[] = [];
  for (const [k, v] of entries) {
    if (v === undefined || v === null || v === "") continue;
    parts.push(`${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`);
  }
  return parts.length > 0 ? `?${parts.join("&")}` : "";
}

function parseQuery(qs: string): Record<string, string> {
  const out: Record<string, string> = {};
  if (!qs) return out;
  for (const part of qs.split("&")) {
    if (!part) continue;
    const eq = part.indexOf("=");
    if (eq === -1) {
      out[dec(part)] = "";
    } else {
      out[dec(part.slice(0, eq))] = dec(part.slice(eq + 1));
    }
  }
  return out;
}

/** Encode a strongly typed daemon route + args into its HTTP method, path, and JSON body. */
export function encodeDaemonRoute<K extends DaemonRouteKey>(
  route: K,
  req: DaemonRouteMap[K]["req"],
): EncodedDaemonRequest {
  switch (route) {
    case "system.health":
      return { method: "GET", path: "/api/v1/health" };
    case "system.nodeIdentity":
      return { method: "GET", path: "/api/v1/identity" };
    case "system.storageStats":
      return { method: "GET", path: "/api/v1/storage" };
    case "system.storageCleanup": {
      const r = (req as DaemonRouteMap["system.storageCleanup"]["req"]) ?? {};
      return { method: "POST", path: "/api/v1/storage/cleanup", body: { vacuum: r.vacuum ?? true } };
    }
    case "system.stats": {
      const r = req as DaemonRouteMap["system.stats"]["req"];
      return { method: "GET", path: `/api/v1/stats${buildQuery([["range", r.range], ["workspace_id", r.workspaceId]])}` };
    }
    case "system.overviewProblems": {
      const r = req as DaemonRouteMap["system.overviewProblems"]["req"];
      return { method: "GET", path: `/api/v1/overview/problems${buildQuery([["workspace_id", r.workspaceId]])}` };
    }
    case "system.overviewSince": {
      const r = req as DaemonRouteMap["system.overviewSince"]["req"];
      return { method: "GET", path: `/api/v1/overview/since${buildQuery([["since", r.since], ["workspace_id", r.workspaceId]])}` };
    }
    case "system.preferencesGet":
      return { method: "GET", path: "/api/v1/preferences" };
    case "system.preferencesSave":
      return { method: "PUT", path: "/api/v1/preferences", body: req };
    case "system.markletEnvDts":
      return { method: "GET", path: "/api/v1/types/marklet-env.d.ts" };
    case "system.kvCacheTest":
      return { method: "POST", path: "/api/v1/kv-cache/test", body: req };
    case "system.schedulesList": {
      const r = req as DaemonRouteMap["system.schedulesList"]["req"];
      return { method: "GET", path: `/api/v1/schedules${buildQuery([["workspace_id", r.workspaceId]])}` };
    }
    case "system.schedulePreview": {
      const r = req as DaemonRouteMap["system.schedulePreview"]["req"];
      return { method: "POST", path: "/api/v1/schedules/preview", body: { schedule: r.schedule, count: r.count ?? 5 } };
    }
    case "system.networksOverview":
      return { method: "GET", path: "/api/v1/networks" };
    case "system.networksSaveYaml": {
      const r = req as DaemonRouteMap["system.networksSaveYaml"]["req"];
      return { method: "PUT", path: "/api/v1/networks", body: { raw_yaml: r.rawYaml } };
    }
    case "system.networksUpsert": {
      const r = req as DaemonRouteMap["system.networksUpsert"]["req"];
      return {
        method: "PUT",
        path: "/api/v1/networks/item",
        body: {
          previous_name: r.previousName || undefined,
          name: r.name,
          label: r.label?.trim() || undefined,
          cidrs: r.cidrs,
          probes: r.probes,
          exclude_vpn: r.exclude_vpn,
        },
      };
    }
    case "system.networksDelete": {
      const r = req as DaemonRouteMap["system.networksDelete"]["req"];
      return { method: "DELETE", path: `/api/v1/networks/item/${enc(r.name)}` };
    }
    case "system.networksTest": {
      const r = req as DaemonRouteMap["system.networksTest"]["req"];
      return { method: "POST", path: "/api/v1/networks/test", body: { name: r.name || undefined, profile: r.profile || undefined } };
    }
    case "system.secretsSave": {
      const r = req as DaemonRouteMap["system.secretsSave"]["req"];
      const payload: { value?: string; remark?: string } = {};
      if (r.value !== undefined && r.value.length > 0) payload.value = r.value;
      if (r.remark !== undefined) payload.remark = r.remark;
      return { method: "PUT", path: `/api/v1/secrets/${enc(r.key)}`, body: payload };
    }
    case "system.secretsDelete": {
      const r = req as DaemonRouteMap["system.secretsDelete"]["req"];
      return { method: "DELETE", path: `/api/v1/secrets/${enc(r.key)}` };
    }
    case "attachments.spool": {
      const r = req as DaemonRouteMap["attachments.spool"]["req"];
      return { method: "POST", path: "/api/v1/attachments", body: { data_url: r.dataUrl } };
    }
    case "attachments.preview": {
      const r = req as DaemonRouteMap["attachments.preview"]["req"];
      return { method: "GET", path: `/api/v1/attachments/${enc(r.filename)}?format=json` };
    }
    case "workspaces.list":
      return { method: "GET", path: "/api/v1/workspaces" };
    case "workspaces.create": {
      const r = req as DaemonRouteMap["workspaces.create"]["req"];
      return { method: "POST", path: "/api/v1/workspaces", body: r };
    }
    case "workspaces.rename": {
      const r = req as DaemonRouteMap["workspaces.rename"]["req"];
      return { method: "PATCH", path: `/api/v1/workspaces/${enc(r.workspaceId)}`, body: { name: r.name } };
    }
    case "workspaces.remove": {
      const r = req as DaemonRouteMap["workspaces.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}` };
    }
    case "workspaces.configGet": {
      const r = req as DaemonRouteMap["workspaces.configGet"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workspace-config` };
    }
    case "workspaces.configSave": {
      const { workspaceId, ...patch } = req as DaemonRouteMap["workspaces.configSave"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(workspaceId)}/workspace-config`, body: patch };
    }
    case "workspaces.actorsGet": {
      const r = req as DaemonRouteMap["workspaces.actorsGet"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/actors` };
    }
    case "workspaces.actorsSave": {
      const { workspaceId, ...body } = req as DaemonRouteMap["workspaces.actorsSave"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(workspaceId)}/actors`, body };
    }
    case "workspaces.generateTypes": {
      const r = req as DaemonRouteMap["workspaces.generateTypes"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/types/generate` };
    }
    case "workspaces.secretsList": {
      const r = req as DaemonRouteMap["workspaces.secretsList"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/secrets` };
    }
    case "sessions.list": {
      const q = req as SessionListQuery;
      const qs = buildQuery([
        ["workspace_id", q.workspaceId && q.workspaceId !== "all" ? q.workspaceId : undefined],
        ["workflow", q.workflow && q.workflow !== "all" ? q.workflow : undefined],
        ["status", q.status && q.status !== "all" ? q.status : undefined],
        ["origin", q.origin && q.origin !== "all" ? q.origin : undefined],
        ["source", !q.origin || q.origin === "all" ? (q.source && q.source !== "all" ? q.source : undefined) : undefined],
        ["include_debug", q.includeDebug ? "true" : "false"],
        ["top_level", q.topLevel !== false ? "true" : undefined],
        ["hide_empty", q.hideEmpty ? "true" : undefined],
        ["since", q.since ?? undefined],
        ["catch_up", q.catchUp ? "true" : undefined],
        ["q", q.q ?? undefined],
        ["limit", q.limit],
      ]);
      return { method: "GET", path: `/api/v1/sessions${qs}` };
    }
    case "runs.get": {
      const r = req as DaemonRouteMap["runs.get"]["req"];
      return { method: "GET", path: `/api/v1/runs/${enc(r.traceId)}` };
    }
    case "runs.start": {
      const r = req as StartRunParams;
      return {
        method: "POST",
        path: "/api/v1/runs",
        body: {
          workspace_id: r.workspaceId,
          workflow_name: r.workflowName,
          input: r.input,
          ...(r.sessionId ? { session_id: r.sessionId } : {}),
          source: r.source ?? "studio",
          ...(r.origin ? { origin: r.origin } : {}),
          ...(r.actor ? { actor: r.actor } : {}),
          ...(r.conversation ? { conversation: r.conversation } : {}),
        },
      };
    }
    case "runs.cancel": {
      const r = req as DaemonRouteMap["runs.cancel"]["req"];
      return { method: "POST", path: `/api/v1/runs/${enc(r.traceId)}/cancel` };
    }
    case "approvals.list":
      return { method: "GET", path: "/api/v1/approvals" };
    case "approvals.decide": {
      const r = req as DaemonRouteMap["approvals.decide"]["req"];
      return {
        method: "POST",
        path: `/api/v1/approvals/${enc(r.approvalId)}/decide`,
        body: {
          approved: r.approved,
          reason: r.reason || undefined,
          decided_by: r.decidedBy ?? "studio-user",
          ...(r.editedArgs !== undefined ? { edited_args: r.editedArgs } : {}),
        },
      };
    }
    case "humanInputs.list":
      return { method: "GET", path: "/api/v1/human-inputs" };
    case "humanInputs.submit": {
      const r = req as DaemonRouteMap["humanInputs.submit"]["req"];
      return { method: "POST", path: `/api/v1/human-inputs/${enc(r.requestId)}/submit`, body: { values: r.values } };
    }
    case "feedback.list": {
      const r = req as DaemonRouteMap["feedback.list"]["req"];
      return {
        method: "GET",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/feedback${buildQuery([["run_id", r.runId], ["limit", r.limit ?? 50]])}`,
      };
    }
    case "feedback.submit": {
      const r = req as DaemonRouteMap["feedback.submit"]["req"];
      return {
        method: "POST",
        path: `/api/v1/runs/${enc(r.runId)}/feedback`,
        body: {
          rating: r.rating,
          correction: r.correction?.trim() || undefined,
          actor: r.actor,
          source: r.source ?? "studio",
        },
      };
    }
    case "workflows.list": {
      const r = req as DaemonRouteMap["workflows.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows` };
    }
    case "workflows.get": {
      const r = req as DaemonRouteMap["workflows.get"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.name)}` };
    }
    case "workflows.validate": {
      const r = req as DaemonRouteMap["workflows.validate"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/validate`, body: { content: r.content, name: r.name } };
    }
    case "workflows.create": {
      const r = req as DaemonRouteMap["workflows.create"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows`, body: { name: r.name, content: r.content || undefined } };
    }
    case "workflows.save": {
      const r = req as DaemonRouteMap["workflows.save"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.name)}`, body: { content: r.content } };
    }
    case "workflows.remove": {
      const r = req as DaemonRouteMap["workflows.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.name)}` };
    }
    case "workflows.toggleSchedule": {
      const r = req as DaemonRouteMap["workflows.toggleSchedule"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.name)}/schedule/toggle`, body: { enabled: r.enabled } };
    }
    case "workflows.resumeAutorun": {
      const r = req as DaemonRouteMap["workflows.resumeAutorun"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.name)}/autorun/resume` };
    }
    case "workflows.autorunSkips": {
      const r = req as DaemonRouteMap["workflows.autorunSkips"]["req"];
      return {
        method: "GET",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/autorun/skips${buildQuery([["since", r.since], ["workflow", r.workflow], ["limit", r.limit]])}`,
      };
    }
    case "conversations.get": {
      const r = req as DaemonRouteMap["conversations.get"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.workflowName)}/conversations/${enc(r.key)}` };
    }
    case "conversations.delete": {
      const r = req as DaemonRouteMap["conversations.delete"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.workflowName)}/conversations/${enc(r.key)}` };
    }
    case "tests.list": {
      const r = req as DaemonRouteMap["tests.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/tests` };
    }
    case "tests.run": {
      const r = req as DaemonRouteMap["tests.run"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/tests/run`,
        body: { workflow: r.workflow, case: r.caseName, include_callers: Boolean(r.includeCallers) },
      };
    }
    case "tests.saveFromRun": {
      const r = req as DaemonRouteMap["tests.saveFromRun"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/runs/${enc(r.traceId)}/save-test` };
    }
    case "evals.list": {
      const r = req as DaemonRouteMap["evals.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/evals` };
    }
    case "evals.results": {
      const r = req as DaemonRouteMap["evals.results"]["req"];
      return {
        method: "GET",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/evals/${enc(r.workflowName)}/results${buildQuery([["limit", r.limit ?? 20]])}`,
      };
    }
    case "evals.run": {
      const r = req as DaemonRouteMap["evals.run"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/evals/${enc(r.workflowName)}/run`,
        body: { case: r.caseId || undefined, model: r.model || undefined },
      };
    }
    case "evals.saveFromRun": {
      const r = req as DaemonRouteMap["evals.saveFromRun"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/evals/${enc(r.workflowName)}/cases`,
        body: { run_id: r.runId, case_id: r.caseId?.trim() || undefined },
      };
    }
    case "knowledgeGaps.list": {
      const r = req as DaemonRouteMap["knowledgeGaps.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/knowledge-gaps${buildQuery([["days", r.days ?? 30]])}` };
    }
    case "knowledgeGaps.dismiss": {
      const r = req as DaemonRouteMap["knowledgeGaps.dismiss"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/knowledge-gaps/dismiss`, body: { gap_key: r.gapKey } };
    }
    case "evolution.evolveWorkflow": {
      const r = req as DaemonRouteMap["evolution.evolveWorkflow"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/workflows/${enc(r.workflowName)}/evolve`, body: r.body };
    }
    case "candidates.get": {
      const r = req as DaemonRouteMap["candidates.get"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/candidates/${enc(r.candidateId)}` };
    }
    case "candidates.discard": {
      const r = req as DaemonRouteMap["candidates.discard"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/candidates/${enc(r.candidateId)}` };
    }
    case "candidates.promote": {
      const r = req as DaemonRouteMap["candidates.promote"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/candidates/${enc(r.candidateId)}/promote`,
        body: r.summary?.trim() ? { summary: r.summary.trim() } : {},
      };
    }
    case "revisions.list": {
      const r = req as DaemonRouteMap["revisions.list"]["req"];
      return {
        method: "GET",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/revisions${buildQuery([["workflow", r.workflow], ["limit", r.limit]])}`,
      };
    }
    case "revisions.get": {
      const r = req as DaemonRouteMap["revisions.get"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/revisions/${enc(r.revisionId)}` };
    }
    case "revisions.snapshot": {
      const r = req as DaemonRouteMap["revisions.snapshot"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/revisions/snapshot`,
        body: {
          ...(r.workflow?.trim() ? { workflow: r.workflow.trim() } : {}),
          ...(r.summary?.trim() ? { summary: r.summary.trim() } : {}),
        },
      };
    }
    case "revisions.revert": {
      const r = req as DaemonRouteMap["revisions.revert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/revisions/${enc(r.revisionId)}/revert`,
        body: r.mode ? { mode: r.mode } : {},
      };
    }
    case "tools.overview": {
      const r = req as DaemonRouteMap["tools.overview"]["req"];
      return {
        method: "GET",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools${buildQuery([["include_raw", r.includeRaw === false ? "false" : undefined]])}`,
      };
    }
    case "tools.rawGet": {
      const r = req as DaemonRouteMap["tools.rawGet"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools/raw?file=${enc(r.file)}` };
    }
    case "tools.saveYaml": {
      const r = req as DaemonRouteMap["tools.saveYaml"]["req"];
      const file = r.file || "config/tools.yaml";
      const path =
        file === "config/tools.yaml"
          ? `/api/v1/workspaces/${enc(r.workspaceId)}/tools`
          : `/api/v1/workspaces/${enc(r.workspaceId)}/tools/raw?file=${enc(file)}`;
      return { method: "PUT", path, body: { raw_yaml: r.rawYaml } };
    }
    case "tools.saveSandboxNetwork": {
      const r = req as DaemonRouteMap["tools.saveSandboxNetwork"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools/sandbox-network`, body: { allowed_hosts: r.allowedHosts } };
    }
    case "tools.upsert": {
      const r = req as DaemonRouteMap["tools.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools/item`,
        body: { original_name: r.originalName || undefined, tool: r.tool },
      };
    }
    case "tools.remove": {
      const r = req as DaemonRouteMap["tools.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools/item/${enc(r.toolName)}` };
    }
    case "tools.test": {
      const r = req as DaemonRouteMap["tools.test"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/tools/${enc(r.toolName)}/test`, body: { args: r.args } };
    }
    case "mcp.upsert": {
      const r = req as DaemonRouteMap["mcp.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/mcp`,
        body: { original_name: r.originalName || undefined, server: r.server },
      };
    }
    case "mcp.remove": {
      const r = req as DaemonRouteMap["mcp.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/mcp/${enc(r.serverName)}` };
    }
    case "mcp.reconnect": {
      const r = req as DaemonRouteMap["mcp.reconnect"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/mcp/${enc(r.serverName)}/reconnect` };
    }
    case "a2a.upsert": {
      const r = req as DaemonRouteMap["a2a.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/a2a-peers`,
        body: { original_name: r.originalName, peer: r.peer },
      };
    }
    case "a2a.remove": {
      const r = req as DaemonRouteMap["a2a.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/a2a-peers/${enc(r.peerName)}` };
    }
    case "a2a.refresh": {
      const r = req as DaemonRouteMap["a2a.refresh"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/a2a-peers/${enc(r.peerName)}/refresh` };
    }
    case "connections.overview": {
      const r = req as DaemonRouteMap["connections.overview"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections` };
    }
    case "connections.saveYaml": {
      const r = req as DaemonRouteMap["connections.saveYaml"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections`, body: { raw_yaml: r.rawYaml } };
    }
    case "connections.upsert": {
      const r = req as DaemonRouteMap["connections.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/item`,
        body: { original_name: r.originalName || undefined, connection: r.connection },
      };
    }
    case "connections.remove": {
      const r = req as DaemonRouteMap["connections.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/item/${enc(r.connectionName)}` };
    }
    case "connections.test": {
      const r = req as DaemonRouteMap["connections.test"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/test` };
    }
    case "connections.introspect": {
      const r = req as DaemonRouteMap["connections.introspect"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/introspect` };
    }
    case "connections.indexStatus": {
      const r = req as DaemonRouteMap["connections.indexStatus"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/index-status` };
    }
    case "connections.reindex": {
      const r = req as DaemonRouteMap["connections.reindex"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/reindex` };
    }
    case "connections.searchPreview": {
      const r = req as DaemonRouteMap["connections.searchPreview"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/search-preview`,
        body: { query: r.query, top_k: r.top_k, path_prefix: r.path_prefix },
      };
    }
    case "connections.upsertDoc": {
      const r = req as DaemonRouteMap["connections.upsertDoc"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/documents`, body: r.doc };
    }
    case "connections.deleteDoc": {
      const r = req as DaemonRouteMap["connections.deleteDoc"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/connections/${enc(r.connectionName)}/documents/${enc(r.docId)}` };
    }
    case "models.overview": {
      const r = req as DaemonRouteMap["models.overview"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models` };
    }
    case "models.saveYaml": {
      const r = req as DaemonRouteMap["models.saveYaml"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models`, body: { raw_yaml: r.rawYaml } };
    }
    case "models.setDefault": {
      const r = req as DaemonRouteMap["models.setDefault"]["req"];
      return r.modelName
        ? { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models/${enc(r.modelName)}/default` }
        : { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models/default` };
    }
    case "models.upsert": {
      const r = req as DaemonRouteMap["models.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/models/item`,
        body: { original_name: r.originalName || undefined, model: r.model },
      };
    }
    case "models.remove": {
      const r = req as DaemonRouteMap["models.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models/item/${enc(r.modelName)}` };
    }
    case "models.test": {
      const r = req as DaemonRouteMap["models.test"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/models/${enc(r.modelName)}/test` };
    }
    case "services.list": {
      const r = req as DaemonRouteMap["services.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/services` };
    }
    case "services.saveYaml": {
      const r = req as DaemonRouteMap["services.saveYaml"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/services`, body: { raw_yaml: r.rawYaml } };
    }
    case "services.upsert": {
      const r = req as DaemonRouteMap["services.upsert"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/services/item`,
        body: { original_id: r.originalId || undefined, service: r.service },
      };
    }
    case "services.remove": {
      const r = req as DaemonRouteMap["services.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/services/item/${enc(r.serviceId)}` };
    }
    case "services.toggle": {
      const r = req as DaemonRouteMap["services.toggle"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/services/item/${enc(r.serviceId)}/toggle`, body: { enabled: r.enabled } };
    }
    case "services.lifecycle": {
      const r = req as DaemonRouteMap["services.lifecycle"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/services/item/${enc(r.serviceId)}/${r.action}` };
    }
    case "panels.list": {
      const r = req as DaemonRouteMap["panels.list"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels` };
    }
    case "panels.create": {
      const r = req as DaemonRouteMap["panels.create"]["req"];
      return { method: "POST", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels`, body: { name: r.name, title: r.title, content: r.content } };
    }
    case "panels.remove": {
      const r = req as DaemonRouteMap["panels.remove"]["req"];
      return { method: "DELETE", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}` };
    }
    case "panels.sourceGet": {
      const r = req as DaemonRouteMap["panels.sourceGet"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/source` };
    }
    case "panels.sourceSave": {
      const r = req as DaemonRouteMap["panels.sourceSave"]["req"];
      return { method: "PUT", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/source`, body: { content: r.content } };
    }
    case "panels.mount": {
      const r = req as DaemonRouteMap["panels.mount"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/mount`,
        body: { workbench: r.workbench, viewport: r.viewport, paused: r.paused, keep_panels: r.keep_panels },
      };
    }
    case "panels.reload": {
      const r = req as DaemonRouteMap["panels.reload"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/reload`,
        body: { workbench: r.workbench, viewport: r.viewport, paused: r.paused, keep_panels: r.keep_panels },
      };
    }
    case "panels.snapshot": {
      const r = req as DaemonRouteMap["panels.snapshot"]["req"];
      return { method: "GET", path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/snapshot` };
    }
    case "panels.event": {
      const r = req as DaemonRouteMap["panels.event"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/event`,
        body: { handler_id: r.handlerId, value: r.value === undefined ? null : r.value },
      };
    }
    case "panels.viewport": {
      const r = req as DaemonRouteMap["panels.viewport"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/${enc(r.panelName)}/viewport`,
        body: r.viewport,
      };
    }
    case "panels.workbench": {
      const r = req as DaemonRouteMap["panels.workbench"]["req"];
      return {
        method: "POST",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/panels/workbench`,
        body: { ...r.workbench, paused: r.paused, keep_panels: r.keep_panels },
      };
    }
    case "panels.dispose": {
      const r = (req as DaemonRouteMap["panels.dispose"]["req"]) ?? {};
      return {
        method: "POST",
        path: "/api/v1/panels/dispose",
        body: {
          ...(r.workspaceId ? { workspace_id: r.workspaceId } : {}),
          ...(r.panelName ? { panel_name: r.panelName } : {}),
          ...(r.keep_panels ? { keep_panels: r.keep_panels } : {}),
        },
      };
    }
    case "widgets.list": {
      const r = (req as DaemonRouteMap["widgets.list"]["req"]) ?? {};
      return {
        method: "GET",
        path: `/api/v1/widgets${buildQuery([["workspace_id", r.workspaceId]])}`,
      };
    }
    case "widgets.reload": {
      return {
        method: "POST",
        path: "/api/v1/widgets/reload",
      };
    }
    case "widgets.refreshCard": {
      const r = req as DaemonRouteMap["widgets.refreshCard"]["req"];
      return {
        method: "POST",
        path: "/api/v1/widgets/actions/refresh-card",
        body: { workspace_id: r.workspaceId, widget_id: r.widgetId },
      };
    }
    case "widgets.remove": {
      const r = req as DaemonRouteMap["widgets.remove"]["req"];
      return {
        method: "DELETE",
        path: `/api/v1/workspaces/${enc(r.workspaceId)}/widgets/${enc(r.widgetId)}`,
      };
    }
  }
}

export interface DecodedDaemonRequest<K extends DaemonRouteKey = DaemonRouteKey> {
  route: K;
  req: DaemonRouteMap[K]["req"];
}

/**
 * Decode an incoming raw `(method, path, body)` back into a typed `(route, req)`.
 * Allows `InMemoryDaemonAdapter.toNativeModuleStub()` to serve `open("./App.tsx")` tests
 * without any handwritten URL regex routers inside test files.
 */
export function decodeDaemonRequest(
  methodRaw: string,
  pathWithQuery: string,
  rawBody?: string | null,
): DecodedDaemonRequest {
  const method = methodRaw.toUpperCase();
  const qIdx = pathWithQuery.indexOf("?");
  const path = qIdx === -1 ? pathWithQuery : pathWithQuery.slice(0, qIdx);
  const query = qIdx === -1 ? {} : parseQuery(pathWithQuery.slice(qIdx + 1));
  const body = rawBody ? (JSON.parse(rawBody) as Record<string, unknown>) : {};
  const segs = path.replace(/^\/+|\/+$/g, "").split("/").map(dec);

  // Prefix must be ["api", "v1", ...]
  if (segs[0] !== "api" || segs[1] !== "v1") {
    throw new Error(`Unsupported daemon route: ${method} ${pathWithQuery}`);
  }
  const rest = segs.slice(2);

  // Top-level system/runs/approvals/human-inputs/networks/secrets/attachments/panels
  if (rest[0] === "health" && rest.length === 1 && method === "GET") {
    return { route: "system.health", req: undefined };
  }
  if (rest[0] === "identity" && rest.length === 1 && method === "GET") {
    return { route: "system.nodeIdentity", req: undefined };
  }
  if (rest[0] === "storage" && rest.length === 1 && method === "GET") {
    return { route: "system.storageStats", req: undefined };
  }
  if (rest[0] === "storage" && rest[1] === "cleanup" && rest.length === 2 && method === "POST") {
    return { route: "system.storageCleanup", req: { vacuum: typeof body.vacuum === "boolean" ? body.vacuum : true } };
  }
  if (rest[0] === "stats" && rest.length === 1 && method === "GET") {
    return { route: "system.stats", req: { range: (query.range as StatsRange) || "7d", workspaceId: query.workspace_id || "all" } };
  }
  if (rest[0] === "overview" && rest[1] === "problems" && rest.length === 2 && method === "GET") {
    return { route: "system.overviewProblems", req: { workspaceId: query.workspace_id || "all" } };
  }
  if (rest[0] === "overview" && rest[1] === "since" && rest.length === 2 && method === "GET") {
    return { route: "system.overviewSince", req: { since: query.since || "", workspaceId: query.workspace_id || "all" } };
  }
  if (rest[0] === "preferences" && rest.length === 1) {
    if (method === "GET") return { route: "system.preferencesGet", req: undefined };
    if (method === "PUT") return { route: "system.preferencesSave", req: body as unknown as PreferencesFilePayload };
  }
  if (rest[0] === "types" && rest[1] === "marklet-env.d.ts" && rest.length === 2 && method === "GET") {
    return { route: "system.markletEnvDts", req: undefined };
  }
  if (rest[0] === "kv-cache" && rest[1] === "test" && rest.length === 2 && method === "POST") {
    return { route: "system.kvCacheTest", req: body as DaemonRouteMap["system.kvCacheTest"]["req"] };
  }
  if (rest[0] === "schedules" && rest.length === 1 && method === "GET") {
    return { route: "system.schedulesList", req: { workspaceId: query.workspace_id || "all" } };
  }
  if (rest[0] === "schedules" && rest[1] === "preview" && rest.length === 2 && method === "POST") {
    return { route: "system.schedulePreview", req: { schedule: body.schedule, count: typeof body.count === "number" ? body.count : undefined } };
  }
  if (rest[0] === "widgets") {
    if (rest.length === 1 && method === "GET") {
      return { route: "widgets.list", req: query.workspace_id ? { workspaceId: query.workspace_id } : undefined };
    }
    if (rest.length === 2 && rest[1] === "reload" && method === "POST") {
      return { route: "widgets.reload", req: undefined };
    }
    if (rest.length === 3 && rest[1] === "actions" && rest[2] === "refresh-card" && method === "POST") {
      return {
        route: "widgets.refreshCard",
        req: { workspaceId: String(body.workspace_id ?? ""), widgetId: String(body.widget_id ?? "") },
      };
    }
  }
  if (rest[0] === "networks") {
    if (rest.length === 1 && method === "GET") return { route: "system.networksOverview", req: undefined };
    if (rest.length === 1 && method === "PUT") return { route: "system.networksSaveYaml", req: { rawYaml: String(body.raw_yaml ?? "") } };
    if (rest.length === 2 && rest[1] === "item" && method === "PUT") {
      return {
        route: "system.networksUpsert",
        req: {
          previousName: typeof body.previous_name === "string" ? body.previous_name : undefined,
          name: String(body.name ?? ""),
          label: typeof body.label === "string" ? body.label : undefined,
          cidrs: Array.isArray(body.cidrs) ? (body.cidrs as string[]) : [],
          probes: Array.isArray(body.probes) ? (body.probes as string[]) : [],
          exclude_vpn: Boolean(body.exclude_vpn),
        },
      };
    }
    if (rest.length === 3 && rest[1] === "item" && method === "DELETE") {
      return { route: "system.networksDelete", req: { name: rest[2] } };
    }
    if (rest.length === 2 && rest[1] === "test" && method === "POST") {
      return {
        route: "system.networksTest",
        req: {
          name: typeof body.name === "string" ? body.name : undefined,
          profile: body.profile as NetworkProfileEntry | undefined,
        },
      };
    }
  }
  if (rest[0] === "secrets" && rest.length === 2) {
    if (method === "PUT") {
      return {
        route: "system.secretsSave",
        req: {
          key: rest[1],
          ...(typeof body.value === "string" ? { value: body.value } : {}),
          ...(typeof body.remark === "string" ? { remark: body.remark } : {}),
        },
      };
    }
    if (method === "DELETE") return { route: "system.secretsDelete", req: { key: rest[1] } };
  }
  if (rest[0] === "attachments") {
    if (rest.length === 1 && method === "POST") {
      return { route: "attachments.spool", req: { dataUrl: String(body.data_url ?? "") } };
    }
    if (rest.length === 2 && method === "GET") {
      return { route: "attachments.preview", req: { filename: rest[1] } };
    }
  }
  if (rest[0] === "sessions" && rest.length === 1 && method === "GET") {
    return {
      route: "sessions.list",
      req: {
        workspaceId: query.workspace_id,
        workflow: query.workflow,
        status: query.status,
        source: query.source,
        origin: query.origin,
        includeDebug: query.include_debug === "true",
        topLevel: query.top_level !== "false",
        hideEmpty: query.hide_empty === "true",
        since: query.since,
        catchUp: query.catch_up === "true",
        q: query.q,
        limit: query.limit ? Number(query.limit) : undefined,
      },
    };
  }
  if (rest[0] === "runs") {
    if (rest.length === 1 && method === "POST") {
      return {
        route: "runs.start",
        req: {
          workspaceId: String(body.workspace_id ?? "starter"),
          workflowName: String(body.workflow_name ?? ""),
          input: (body.input as Record<string, unknown>) ?? {},
          sessionId: typeof body.session_id === "string" ? body.session_id : undefined,
          source: typeof body.source === "string" ? body.source : undefined,
          origin: body.origin as StartRunParams["origin"],
          actor: body.actor as StartRunParams["actor"],
          conversation: body.conversation as StartRunParams["conversation"],
        },
      };
    }
    if (rest.length === 2 && method === "GET") {
      return { route: "runs.get", req: { traceId: rest[1] } };
    }
    if (rest.length === 3 && rest[2] === "cancel" && method === "POST") {
      return { route: "runs.cancel", req: { traceId: rest[1] } };
    }
    if (rest.length === 3 && rest[2] === "feedback" && method === "POST") {
      return {
        route: "feedback.submit",
        req: {
          runId: rest[1],
          rating: body.rating as FeedbackRating,
          correction: typeof body.correction === "string" ? body.correction : undefined,
          actor: body.actor,
          source: typeof body.source === "string" ? body.source : undefined,
        },
      };
    }
  }
  if (rest[0] === "approvals") {
    if (rest.length === 1 && method === "GET") return { route: "approvals.list", req: undefined };
    if (rest.length === 3 && rest[2] === "decide" && method === "POST") {
      return {
        route: "approvals.decide",
        req: {
          approvalId: rest[1],
          approved: Boolean(body.approved),
          reason: typeof body.reason === "string" ? body.reason : undefined,
          decidedBy: typeof body.decided_by === "string" ? body.decided_by : undefined,
          editedArgs: body.edited_args as Record<string, unknown> | undefined,
        },
      };
    }
  }
  if (rest[0] === "human-inputs") {
    if (rest.length === 1 && method === "GET") return { route: "humanInputs.list", req: undefined };
    if (rest.length === 3 && rest[2] === "submit" && method === "POST") {
      return { route: "humanInputs.submit", req: { requestId: rest[1], values: (body.values as Record<string, unknown>) ?? {} } };
    }
  }
  if (rest[0] === "panels" && rest[1] === "dispose" && rest.length === 2 && method === "POST") {
    return {
      route: "panels.dispose",
      req: {
        workspaceId: typeof body.workspace_id === "string" ? body.workspace_id : undefined,
        panelName: typeof body.panel_name === "string" ? body.panel_name : undefined,
        keep_panels: Array.isArray(body.keep_panels) ? (body.keep_panels as PanelSessionKeyPayload[]) : undefined,
      },
    };
  }

  // Workspace-scoped routes: /api/v1/workspaces[/{id}[/...]]
  if (rest[0] === "workspaces") {
    if (rest.length === 1) {
      if (method === "GET") return { route: "workspaces.list", req: undefined };
      if (method === "POST") return { route: "workspaces.create", req: body as DaemonRouteMap["workspaces.create"]["req"] };
    }
    const workspaceId = rest[1];
    if (!workspaceId) throw new Error(`Missing workspace id: ${method} ${pathWithQuery}`);
    if (rest.length === 2) {
      if (method === "PATCH") return { route: "workspaces.rename", req: { workspaceId, name: String(body.name ?? "") } };
      if (method === "DELETE") return { route: "workspaces.remove", req: { workspaceId } };
    }

    const sub = rest[2];
    if (sub === "workspace-config" && rest.length === 3) {
      if (method === "GET") return { route: "workspaces.configGet", req: { workspaceId } };
      if (method === "PUT") return { route: "workspaces.configSave", req: { workspaceId, ...(body as Record<string, unknown>) } as DaemonRouteMap["workspaces.configSave"]["req"] };
    }
    if (sub === "actors" && rest.length === 3) {
      if (method === "GET") return { route: "workspaces.actorsGet", req: { workspaceId } };
      if (method === "PUT") return { route: "workspaces.actorsSave", req: { workspaceId, ...(body as Record<string, unknown>) } as DaemonRouteMap["workspaces.actorsSave"]["req"] };
    }
    if (sub === "types" && rest[3] === "generate" && rest.length === 4 && method === "POST") {
      return { route: "workspaces.generateTypes", req: { workspaceId } };
    }
    if (sub === "secrets" && rest.length === 3 && method === "GET") {
      return { route: "workspaces.secretsList", req: { workspaceId } };
    }
    if (sub === "feedback" && rest.length === 3 && method === "GET") {
      return { route: "feedback.list", req: { workspaceId, runId: query.run_id || "", limit: query.limit ? Number(query.limit) : undefined } };
    }
    if (sub === "workflows") {
      if (rest.length === 3 && method === "GET") return { route: "workflows.list", req: { workspaceId } };
      if (rest.length === 3 && method === "POST") return { route: "workflows.create", req: { workspaceId, name: String(body.name ?? ""), content: typeof body.content === "string" ? body.content : undefined } };
      if (rest.length === 4 && rest[3] === "validate" && method === "POST") {
        return { route: "workflows.validate", req: { workspaceId, content: String(body.content ?? ""), name: typeof body.name === "string" ? body.name : undefined } };
      }
      const wfName = rest[3];
      if (rest.length === 4) {
        if (method === "GET") return { route: "workflows.get", req: { workspaceId, name: wfName } };
        if (method === "PUT") return { route: "workflows.save", req: { workspaceId, name: wfName, content: String(body.content ?? "") } };
        if (method === "DELETE") return { route: "workflows.remove", req: { workspaceId, name: wfName } };
      }
      if (rest.length === 6 && rest[4] === "schedule" && rest[5] === "toggle" && method === "POST") {
        return { route: "workflows.toggleSchedule", req: { workspaceId, name: wfName, enabled: Boolean(body.enabled) } };
      }
      if (rest.length === 6 && rest[4] === "autorun" && rest[5] === "resume" && method === "POST") {
        return { route: "workflows.resumeAutorun", req: { workspaceId, name: wfName } };
      }
      if (rest.length === 5 && rest[4] === "evolve" && method === "POST") {
        return { route: "evolution.evolveWorkflow", req: { workspaceId, workflowName: wfName, body: body as unknown as EvolveWorkflowRequest } };
      }
      if (rest.length === 6 && rest[4] === "conversations") {
        const key = rest[5];
        if (method === "GET") return { route: "conversations.get", req: { workspaceId, workflowName: wfName, key } };
        if (method === "DELETE") return { route: "conversations.delete", req: { workspaceId, workflowName: wfName, key } };
      }
    }
    if (sub === "autorun" && rest[3] === "skips" && rest.length === 4 && method === "GET") {
      return {
        route: "workflows.autorunSkips",
        req: {
          workspaceId,
          since: query.since || undefined,
          workflow: query.workflow || undefined,
          limit: query.limit ? Number(query.limit) : undefined,
        },
      };
    }
    if (sub === "tests") {
      if (rest.length === 3 && method === "GET") return { route: "tests.list", req: { workspaceId } };
      if (rest.length === 4 && rest[3] === "run" && method === "POST") {
        return {
          route: "tests.run",
          req: {
            workspaceId,
            workflow: typeof body.workflow === "string" ? body.workflow : undefined,
            caseName: typeof body.case === "string" ? body.case : undefined,
            includeCallers: Boolean(body.include_callers),
          },
        };
      }
    }
    if (sub === "runs" && rest.length === 5 && rest[4] === "save-test" && method === "POST") {
      return { route: "tests.saveFromRun", req: { workspaceId, traceId: rest[3] } };
    }
    if (sub === "evals") {
      if (rest.length === 3 && method === "GET") return { route: "evals.list", req: { workspaceId } };
      if (rest.length === 5 && rest[4] === "results" && method === "GET") {
        return { route: "evals.results", req: { workspaceId, workflowName: rest[3], limit: query.limit ? Number(query.limit) : undefined } };
      }
      if (rest.length === 5 && rest[4] === "run" && method === "POST") {
        return {
          route: "evals.run",
          req: {
            workspaceId,
            workflowName: rest[3],
            caseId: typeof body.case === "string" ? body.case : undefined,
            model: typeof body.model === "string" ? body.model : undefined,
          },
        };
      }
      if (rest.length === 5 && rest[4] === "cases" && method === "POST") {
        return {
          route: "evals.saveFromRun",
          req: {
            workspaceId,
            workflowName: rest[3],
            runId: String(body.run_id ?? ""),
            caseId: typeof body.case_id === "string" ? body.case_id : undefined,
          },
        };
      }
    }
    if (sub === "knowledge-gaps") {
      if (rest.length === 3 && method === "GET") {
        return { route: "knowledgeGaps.list", req: { workspaceId, days: query.days ? Number(query.days) : undefined } };
      }
      if (rest.length === 4 && rest[3] === "dismiss" && method === "POST") {
        return { route: "knowledgeGaps.dismiss", req: { workspaceId, gapKey: String(body.gap_key ?? "") } };
      }
    }
    if (sub === "candidates") {
      if (rest.length === 4 && method === "GET") return { route: "candidates.get", req: { workspaceId, candidateId: rest[3] } };
      if (rest.length === 4 && method === "DELETE") return { route: "candidates.discard", req: { workspaceId, candidateId: rest[3] } };
      if (rest.length === 5 && rest[4] === "promote" && method === "POST") {
        return { route: "candidates.promote", req: { workspaceId, candidateId: rest[3], summary: typeof body.summary === "string" ? body.summary : undefined } };
      }
    }
    if (sub === "revisions") {
      if (rest.length === 3 && method === "GET") {
        return { route: "revisions.list", req: { workspaceId, workflow: query.workflow || undefined, limit: query.limit ? Number(query.limit) : undefined } };
      }
      if (rest.length === 4 && rest[3] === "snapshot" && method === "POST") {
        return {
          route: "revisions.snapshot",
          req: {
            workspaceId,
            workflow: typeof body.workflow === "string" ? body.workflow : undefined,
            summary: typeof body.summary === "string" ? body.summary : undefined,
          },
        };
      }
      if (rest.length === 4 && method === "GET") return { route: "revisions.get", req: { workspaceId, revisionId: rest[3] } };
      if (rest.length === 5 && rest[4] === "revert" && method === "POST") {
        return { route: "revisions.revert", req: { workspaceId, revisionId: rest[3], mode: typeof body.mode === "string" ? (body.mode as RevertMode) : undefined } };
      }
    }
    if (sub === "tools") {
      if (rest.length === 3 && method === "GET") return { route: "tools.overview", req: { workspaceId, includeRaw: query.include_raw !== "false" } };
      if (rest.length === 3 && method === "PUT") return { route: "tools.saveYaml", req: { workspaceId, rawYaml: String(body.raw_yaml ?? ""), file: "config/tools.yaml" } };
      if (rest.length === 4 && rest[3] === "raw") {
        if (method === "GET") return { route: "tools.rawGet", req: { workspaceId, file: query.file || "config/tools.yaml" } };
        if (method === "PUT") return { route: "tools.saveYaml", req: { workspaceId, rawYaml: String(body.raw_yaml ?? ""), file: query.file || "config/tools.yaml" } };
      }
      if (rest.length === 4 && rest[3] === "sandbox-network" && method === "PUT") {
        return { route: "tools.saveSandboxNetwork", req: { workspaceId, allowedHosts: (body.allowed_hosts as string[]) ?? [] } };
      }
      if (rest.length === 4 && rest[3] === "item" && method === "POST") {
        return {
          route: "tools.upsert",
          req: {
            workspaceId,
            tool: body.tool as ToolConfig,
            originalName: typeof body.original_name === "string" ? body.original_name : undefined,
          },
        };
      }
      if (rest.length === 5 && rest[3] === "item" && method === "DELETE") {
        return { route: "tools.remove", req: { workspaceId, toolName: rest[4] } };
      }
      if (rest.length === 5 && rest[4] === "test" && method === "POST") {
        return { route: "tools.test", req: { workspaceId, toolName: rest[3], args: body.args } };
      }
    }
    if (sub === "mcp") {
      if (rest.length === 3 && method === "POST") {
        return {
          route: "mcp.upsert",
          req: { workspaceId, server: body.server as McpServerConfig, originalName: typeof body.original_name === "string" ? body.original_name : undefined },
        };
      }
      if (rest.length === 4 && method === "DELETE") return { route: "mcp.remove", req: { workspaceId, serverName: rest[3] } };
      if (rest.length === 5 && rest[4] === "reconnect" && method === "POST") return { route: "mcp.reconnect", req: { workspaceId, serverName: rest[3] } };
    }
    if (sub === "a2a-peers") {
      if (rest.length === 3 && method === "POST") {
        return {
          route: "a2a.upsert",
          req: { workspaceId, peer: body.peer as A2aPeerConfig, originalName: typeof body.original_name === "string" ? body.original_name : undefined },
        };
      }
      if (rest.length === 4 && method === "DELETE") return { route: "a2a.remove", req: { workspaceId, peerName: rest[3] } };
      if (rest.length === 5 && rest[4] === "refresh" && method === "POST") return { route: "a2a.refresh", req: { workspaceId, peerName: rest[3] } };
    }
    if (sub === "connections") {
      if (rest.length === 3 && method === "GET") return { route: "connections.overview", req: { workspaceId } };
      if (rest.length === 3 && method === "PUT") return { route: "connections.saveYaml", req: { workspaceId, rawYaml: String(body.raw_yaml ?? "") } };
      if (rest.length === 4 && rest[3] === "item" && method === "POST") {
        return {
          route: "connections.upsert",
          req: {
            workspaceId,
            connection: body.connection as ConnectionConfig,
            originalName: typeof body.original_name === "string" ? body.original_name : undefined,
          },
        };
      }
      if (rest.length === 5 && rest[3] === "item" && method === "DELETE") {
        return { route: "connections.remove", req: { workspaceId, connectionName: rest[4] } };
      }
      const connName = rest[3];
      if (rest.length === 5 && rest[4] === "test" && method === "POST") return { route: "connections.test", req: { workspaceId, connectionName: connName } };
      if (rest.length === 5 && rest[4] === "introspect" && method === "POST") return { route: "connections.introspect", req: { workspaceId, connectionName: connName } };
      if (rest.length === 5 && rest[4] === "index-status" && method === "GET") return { route: "connections.indexStatus", req: { workspaceId, connectionName: connName } };
      if (rest.length === 5 && rest[4] === "reindex" && method === "POST") return { route: "connections.reindex", req: { workspaceId, connectionName: connName } };
      if (rest.length === 5 && rest[4] === "search-preview" && method === "POST") {
        return {
          route: "connections.searchPreview",
          req: {
            workspaceId,
            connectionName: connName,
            query: String(body.query ?? ""),
            top_k: typeof body.top_k === "number" ? body.top_k : undefined,
            path_prefix: typeof body.path_prefix === "string" ? body.path_prefix : undefined,
          },
        };
      }
      if (rest.length === 5 && rest[4] === "documents" && method === "POST") {
        return { route: "connections.upsertDoc", req: { workspaceId, connectionName: connName, doc: body as unknown as KnowledgeUpsertInput } };
      }
      if (rest.length === 6 && rest[4] === "documents" && method === "DELETE") {
        return { route: "connections.deleteDoc", req: { workspaceId, connectionName: connName, docId: rest[5] } };
      }
    }
    if (sub === "models") {
      if (rest.length === 3 && method === "GET") return { route: "models.overview", req: { workspaceId } };
      if (rest.length === 3 && method === "PUT") return { route: "models.saveYaml", req: { workspaceId, rawYaml: String(body.raw_yaml ?? "") } };
      if (rest.length === 4 && rest[3] === "default" && method === "DELETE") return { route: "models.setDefault", req: { workspaceId, modelName: null } };
      if (rest.length === 5 && rest[4] === "default" && method === "POST") return { route: "models.setDefault", req: { workspaceId, modelName: rest[3] } };
      if (rest.length === 4 && rest[3] === "item" && method === "POST") {
        return {
          route: "models.upsert",
          req: { workspaceId, model: body.model as ModelConfig, originalName: typeof body.original_name === "string" ? body.original_name : undefined },
        };
      }
      if (rest.length === 5 && rest[3] === "item" && method === "DELETE") return { route: "models.remove", req: { workspaceId, modelName: rest[4] } };
      if (rest.length === 5 && rest[4] === "test" && method === "POST") return { route: "models.test", req: { workspaceId, modelName: rest[3] } };
    }
    if (sub === "services") {
      if (rest.length === 3 && method === "GET") return { route: "services.list", req: { workspaceId } };
      if (rest.length === 3 && method === "PUT") return { route: "services.saveYaml", req: { workspaceId, rawYaml: String(body.raw_yaml ?? "") } };
      if (rest.length === 4 && rest[3] === "item" && method === "POST") {
        return {
          route: "services.upsert",
          req: { workspaceId, service: body.service as ManagedServiceConfig, originalId: typeof body.original_id === "string" ? body.original_id : undefined },
        };
      }
      if (rest.length === 5 && rest[3] === "item" && method === "DELETE") return { route: "services.remove", req: { workspaceId, serviceId: rest[4] } };
      if (rest.length === 6 && rest[3] === "item" && rest[5] === "toggle" && method === "POST") {
        return { route: "services.toggle", req: { workspaceId, serviceId: rest[4], enabled: Boolean(body.enabled) } };
      }
      if (rest.length === 6 && rest[3] === "item" && (rest[5] === "start" || rest[5] === "stop" || rest[5] === "restart") && method === "POST") {
        return { route: "services.lifecycle", req: { workspaceId, serviceId: rest[4], action: rest[5] } };
      }
    }
    if (sub === "panels") {
      if (rest.length === 3 && method === "GET") return { route: "panels.list", req: { workspaceId } };
      if (rest.length === 3 && method === "POST") {
        return {
          route: "panels.create",
          req: { workspaceId, name: String(body.name ?? ""), title: String(body.title ?? ""), content: typeof body.content === "string" ? body.content : undefined },
        };
      }
      if (rest.length === 4 && rest[3] === "workbench" && method === "POST") {
        return {
          route: "panels.workbench",
          req: {
            workspaceId,
            workbench: {
              active_section: String(body.active_section ?? "overview"),
              selected_workflow: typeof body.selected_workflow === "string" ? body.selected_workflow : null,
              selected_run: typeof body.selected_run === "string" ? body.selected_run : null,
            },
            paused: Boolean(body.paused),
            keep_panels: (body.keep_panels as PanelSessionKeyPayload[]) ?? [],
          },
        };
      }
      const panelName = rest[3];
      if (rest.length === 4 && method === "DELETE") return { route: "panels.remove", req: { workspaceId, panelName } };
      if (rest.length === 5 && rest[4] === "source") {
        if (method === "GET") return { route: "panels.sourceGet", req: { workspaceId, panelName } };
        if (method === "PUT") return { route: "panels.sourceSave", req: { workspaceId, panelName, content: String(body.content ?? "") } };
      }
      if (rest.length === 5 && (rest[4] === "mount" || rest[4] === "reload") && method === "POST") {
        return {
          route: rest[4] === "mount" ? "panels.mount" : "panels.reload",
          req: {
            workspaceId,
            panelName,
            workbench: body.workbench as PanelWorkbenchState,
            viewport: body.viewport as PanelViewportState,
            paused: Boolean(body.paused),
            keep_panels: (body.keep_panels as PanelSessionKeyPayload[]) ?? [],
          },
        };
      }
      if (rest.length === 5 && rest[4] === "snapshot" && method === "GET") return { route: "panels.snapshot", req: { workspaceId, panelName } };
      if (rest.length === 5 && rest[4] === "event" && method === "POST") {
        return { route: "panels.event", req: { workspaceId, panelName, handlerId: String(body.handler_id ?? ""), value: body.value } };
      }
      if (rest.length === 5 && rest[4] === "viewport" && method === "POST") {
        return { route: "panels.viewport", req: { workspaceId, panelName, viewport: body as unknown as PanelViewportState } };
      }
    }
    if (rest[2] === "widgets" && rest.length === 4 && method === "DELETE") {
      return { route: "widgets.remove", req: { workspaceId, widgetId: rest[3] } };
    }
  }

  throw new Error(`Unrecognized daemon request: ${method} ${pathWithQuery}`);
}
