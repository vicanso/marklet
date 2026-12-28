import { type Accessor, computed } from "nsh";
import { resolveWorkspaceName } from "../../lib/statusFormat";
import type {
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  RunRecord,
  StatsOverview,
  StatsScope,
  WorkflowSummary,
  WorkspaceRecord,
} from "../protocolTypes";
import type { NeedsMeEntry } from "../uiTypes";

function parseDeadlineMs(iso?: string | null): number {
  if (!iso) return Number.MAX_SAFE_INTEGER;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : Number.MAX_SAFE_INTEGER;
}

export interface BuildNeedsMeOptions {
  approvals: readonly ApprovalRequestRecord[];
  humanInputs: readonly HumanInputRequestRecord[];
  workspaces: readonly Pick<WorkspaceRecord, "id" | "name">[];
  workflows: readonly Pick<WorkflowSummary, "name" | "title">[];
  activeWorkspaceId: string;
  liveRunRecords?: Readonly<Record<string, RunRecord>>;
  runs?: readonly RunRecord[];
}

/**
 * Pure deadline-sorted Needs-Me projection joining pending `Approval Gate`s and
 * `Human Input Step`s with workspace names, workflow titles, Actors, and Run Origins.
 * Shared across `OverviewNeedsMeSection`, `Sidebar`, `SessionsPage`, Dock badge, and `Tray`.
 */
export function buildNeedsMeEntries(opts: BuildNeedsMeOptions): NeedsMeEntry[] {
  const wfTitleByName = new Map<string, string>();
  for (const wf of opts.workflows) {
    const title = wf.title?.trim();
    if (title) wfTitleByName.set(wf.name, title);
  }
  const runByTrace = new Map<string, RunRecord>();
  for (const r of opts.runs ?? []) runByTrace.set(r.trace_id, r);
  const resolveRun = (traceId: string) =>
    opts.liveRunRecords?.[traceId] ?? runByTrace.get(traceId);

  const items: NeedsMeEntry[] = [];

  for (const apr of opts.approvals) {
    const run = resolveRun(apr.trace_id);
    const wsName = resolveWorkspaceName(
      apr.workspace_id,
      apr.workspace_name ?? run?.workspace_name,
      opts.workspaces,
    );
    const wfTitle =
      apr.workflow_title?.trim() ||
      (apr.workspace_id === opts.activeWorkspaceId
        ? wfTitleByName.get(apr.workflow_name) ?? apr.workflow_name
        : apr.workflow_name);
    items.push({
      key: `apr:${apr.approval_id}`,
      kind: "approval",
      expiresAtMs: parseDeadlineMs(apr.expires_at),
      expiresAt: apr.expires_at,
      createdAt: apr.created_at,
      workspaceId: apr.workspace_id,
      workspaceName: wsName,
      workflowName: apr.workflow_name,
      workflowTitle: wfTitle,
      actor: apr.actor ?? run?.actor ?? null,
      origin: apr.origin ?? run?.origin ?? null,
      source: run?.source ?? null,
      traceId: apr.trace_id,
      approval: {
        ...apr,
        ...(wsName ? { workspace_name: wsName } : {}),
        ...(wfTitle !== apr.workflow_name ? { workflow_title: wfTitle } : {}),
      },
    });
  }

  for (const req of opts.humanInputs) {
    const run = resolveRun(req.trace_id);
    const wsName = resolveWorkspaceName(
      req.workspace_id,
      req.workspace_name ?? run?.workspace_name,
      opts.workspaces,
    );
    const wfTitle =
      req.workflow_title?.trim() ||
      (req.workspace_id === opts.activeWorkspaceId
        ? wfTitleByName.get(req.workflow_name) ?? req.workflow_name
        : req.workflow_name);
    items.push({
      key: `inp:${req.request_id}`,
      kind: "input",
      expiresAtMs: parseDeadlineMs(req.expires_at),
      expiresAt: req.expires_at,
      createdAt: req.created_at,
      workspaceId: req.workspace_id,
      workspaceName: wsName,
      workflowName: req.workflow_name,
      workflowTitle: wfTitle,
      actor: req.actor ?? run?.actor ?? null,
      origin: req.origin ?? run?.origin ?? null,
      source: run?.source ?? null,
      traceId: req.trace_id,
      request: {
        ...req,
        ...(wsName ? { workspace_name: wsName } : {}),
        ...(wfTitle !== req.workflow_name ? { workflow_title: wfTitle } : {}),
      },
    });
  }

  items.sort((a, b) => a.expiresAtMs - b.expiresAtMs || a.key.localeCompare(b.key));
  return items;
}

export interface NeedsMeFacet {
  readonly items: Accessor<readonly NeedsMeEntry[]>;
  readonly scopedItems: Accessor<readonly NeedsMeEntry[]>;
  readonly approvals: Accessor<readonly ApprovalRequestRecord[]>;
  readonly humanInputs: Accessor<readonly HumanInputRequestRecord[]>;
  readonly countByTrace: Accessor<ReadonlyMap<string, number>>;
  readonly waitsCount: Accessor<number>;
  readonly unresolvedFeedbackCount: Accessor<number>;
  readonly attentionCount: Accessor<number>;
}

export function createNeedsMeFacet(deps: {
  approvals: Accessor<ApprovalRequestRecord[]>;
  humanInputs: Accessor<HumanInputRequestRecord[]>;
  workspaces: Accessor<WorkspaceRecord[]>;
  workflows: Accessor<WorkflowSummary[]>;
  activeWorkspaceId: Accessor<string>;
  statsScope: Accessor<StatsScope>;
  booted: Accessor<boolean>;
  statsOverview: Accessor<StatsOverview | null>;
  unresolvedDownCount: Accessor<number>;
  liveRunRecords: Accessor<Record<string, RunRecord>>;
  runs: Accessor<RunRecord[]>;
}): NeedsMeFacet {
  const items = computed<readonly NeedsMeEntry[]>(() =>
    buildNeedsMeEntries({
      approvals: deps.approvals(),
      humanInputs: deps.humanInputs(),
      workspaces: deps.workspaces(),
      workflows: deps.workflows(),
      activeWorkspaceId: deps.activeWorkspaceId(),
      liveRunRecords: deps.liveRunRecords(),
      runs: deps.runs(),
    }),
  );

  const scopedItems = computed<readonly NeedsMeEntry[]>(() => {
    const scope = deps.statsScope();
    const activeWs = deps.activeWorkspaceId();
    const liveList = items();
    if (deps.booted() || deps.approvals().length > 0 || deps.humanInputs().length > 0) {
      return scope === "workspace"
        ? liveList.filter((e) => e.workspaceId === activeWs)
        : liveList;
    }
    const fallbackApprovals = (deps.statsOverview()?.pending_approvals ?? []).filter((apr) =>
      scope === "workspace" ? apr.workspace_id === activeWs : true,
    );
    return buildNeedsMeEntries({
      approvals: fallbackApprovals,
      humanInputs: deps.humanInputs().filter((h) =>
        scope === "workspace" ? h.workspace_id === activeWs : true,
      ),
      workspaces: deps.workspaces(),
      workflows: deps.workflows(),
      activeWorkspaceId: activeWs,
      liveRunRecords: deps.liveRunRecords(),
      runs: deps.runs(),
    });
  });

  const countByTrace = computed<ReadonlyMap<string, number>>(() => {
    const counts = new Map<string, number>();
    for (const entry of items()) {
      counts.set(entry.traceId, (counts.get(entry.traceId) ?? 0) + 1);
    }
    return counts;
  });

  const waitsCount = computed(
    () => deps.approvals().length + deps.humanInputs().length,
  );

  const attentionCount = computed(
    () => waitsCount() + deps.unresolvedDownCount(),
  );

  return {
    items,
    scopedItems,
    approvals: deps.approvals,
    humanInputs: deps.humanInputs,
    countByTrace,
    waitsCount,
    unresolvedFeedbackCount: deps.unresolvedDownCount,
    attentionCount,
  };
}
