import { expect, test } from "nsh/test";
import {
  decodeDaemonRequest,
  encodeDaemonRoute,
  type DaemonRouteKey,
  type DaemonRouteMap,
} from "./ports/daemonRoutes";

function roundTrip<K extends DaemonRouteKey>(
  route: K,
  req: DaemonRouteMap[K]["req"],
) {
  const encoded = encodeDaemonRoute(route, req);
  const decoded = decodeDaemonRequest(
    encoded.method,
    encoded.path,
    encoded.body === undefined ? undefined : JSON.stringify(encoded.body),
  );
  return { encoded, decoded };
}

test("encodeDaemonRoute and decodeDaemonRequest round-trip system, workspace, and preference routes", () => {
  expect(roundTrip("system.health", undefined).decoded).toEqual({
    route: "system.health",
    req: undefined,
  });
  expect(roundTrip("system.nodeIdentity", undefined).decoded).toEqual({
    route: "system.nodeIdentity",
    req: undefined,
  });
  expect(roundTrip("system.storageStats", undefined).decoded).toEqual({
    route: "system.storageStats",
    req: undefined,
  });
  expect(roundTrip("system.storageCleanup", { vacuum: false }).decoded).toEqual({
    route: "system.storageCleanup",
    req: { vacuum: false },
  });
  expect(
    roundTrip("system.stats", { range: "30d", workspaceId: "ws/alpha" }).decoded,
  ).toEqual({
    route: "system.stats",
    req: { range: "30d", workspaceId: "ws/alpha" },
  });
  expect(
    roundTrip("system.overviewProblems", { workspaceId: "all" }).decoded,
  ).toEqual({
    route: "system.overviewProblems",
    req: { workspaceId: "all" },
  });
  expect(
    roundTrip("system.overviewSince", {
      since: "2026-12-01T00:00:00Z",
      workspaceId: "starter",
    }).decoded,
  ).toEqual({
    route: "system.overviewSince",
    req: { since: "2026-12-01T00:00:00Z", workspaceId: "starter" },
  });
  expect(roundTrip("system.preferencesGet", undefined).decoded).toEqual({
    route: "system.preferencesGet",
    req: undefined,
  });
  expect(roundTrip("system.markletEnvDts", undefined).decoded).toEqual({
    route: "system.markletEnvDts",
    req: undefined,
  });
  expect(
    roundTrip("workspaces.create", {
      name: "Ops Team",
      path: "/tmp/ops",
      seed_if_empty: true,
    }).decoded,
  ).toEqual({
    route: "workspaces.create",
    req: { name: "Ops Team", path: "/tmp/ops", seed_if_empty: true },
  });
  expect(
    roundTrip("workspaces.rename", {
      workspaceId: "ws_1",
      name: "Renamed WS",
    }).decoded,
  ).toEqual({
    route: "workspaces.rename",
    req: { workspaceId: "ws_1", name: "Renamed WS" },
  });
  expect(
    roundTrip("workspaces.configSave", {
      workspaceId: "ws_1",
      timezone: "Asia/Shanghai",
      week_start: "sunday",
      default_token_budget: {
        enabled: true,
        window: "1h",
        max_tokens: 50000,
        max_run_tokens: 10000,
      },
    }).decoded,
  ).toEqual({
    route: "workspaces.configSave",
    req: {
      workspaceId: "ws_1",
      timezone: "Asia/Shanghai",
      week_start: "sunday",
      default_token_budget: {
        enabled: true,
        window: "1h",
        max_tokens: 50000,
        max_run_tokens: 10000,
      },
    },
  });
});

test("encodeDaemonRoute and decodeDaemonRequest round-trip workflow, run, wait, conversation, and quality routes", () => {
  expect(
    roundTrip("workflows.get", {
      workspaceId: "starter",
      name: "after sale/v1",
    }).decoded,
  ).toEqual({
    route: "workflows.get",
    req: { workspaceId: "starter", name: "after sale/v1" },
  });
  expect(
    roundTrip("workflows.toggleSchedule", {
      workspaceId: "starter",
      name: "patrol",
      enabled: false,
    }).decoded,
  ).toEqual({
    route: "workflows.toggleSchedule",
    req: { workspaceId: "starter", name: "patrol", enabled: false },
  });
  expect(
    roundTrip("workflows.autorunSkips", {
      workspaceId: "starter",
      workflow: "patrol",
      since: "2026-12-01T00:00:00Z",
      limit: 25,
    }).decoded,
  ).toEqual({
    route: "workflows.autorunSkips",
    req: {
      workspaceId: "starter",
      workflow: "patrol",
      since: "2026-12-01T00:00:00Z",
      limit: 25,
    },
  });
  expect(
    roundTrip("conversations.get", {
      workspaceId: "starter",
      workflowName: "chat_wf",
      key: "room-42:user:alice",
    }).decoded,
  ).toEqual({
    route: "conversations.get",
    req: {
      workspaceId: "starter",
      workflowName: "chat_wf",
      key: "room-42:user:alice",
    },
  });
  expect(
    roundTrip("sessions.list", {
      workspaceId: "starter",
      status: "completed",
      origin: "manual",
      q: "refund",
      limit: 100,
      hideEmpty: true,
    }).decoded,
  ).toEqual({
    route: "sessions.list",
    req: {
      workspaceId: "starter",
      workflow: undefined,
      status: "completed",
      source: undefined,
      origin: "manual",
      includeDebug: false,
      topLevel: true,
      hideEmpty: true,
      since: undefined,
      catchUp: false,
      q: "refund",
      limit: 100,
    },
  });
  expect(
    roundTrip("runs.start", {
      workspaceId: "starter",
      workflowName: "after_sale_qa",
      input: { order_id: "ORD-1" },
      source: "studio",
      origin: { kind: "manual" },
    }).decoded,
  ).toEqual({
    route: "runs.start",
    req: {
      workspaceId: "starter",
      workflowName: "after_sale_qa",
      input: { order_id: "ORD-1" },
      source: "studio",
      origin: { kind: "manual" },
    },
  });
  expect(
    roundTrip("approvals.decide", {
      approvalId: "apr_1",
      approved: true,
      decidedBy: "studio-user",
      reason: "looks safe",
      editedArgs: { amount: 42 },
    }).decoded,
  ).toEqual({
    route: "approvals.decide",
    req: {
      approvalId: "apr_1",
      approved: true,
      decidedBy: "studio-user",
      reason: "looks safe",
      editedArgs: { amount: 42 },
    },
  });
  expect(
    roundTrip("humanInputs.submit", {
      requestId: "hi_1",
      values: { confirm: true },
    }).decoded,
  ).toEqual({
    route: "humanInputs.submit",
    req: { requestId: "hi_1", values: { confirm: true } },
  });
  expect(
    roundTrip("evals.run", {
      workspaceId: "starter",
      workflowName: "after_sale_qa",
      caseId: "case_1",
      model: "mock-smart",
    }).decoded,
  ).toEqual({
    route: "evals.run",
    req: {
      workspaceId: "starter",
      workflowName: "after_sale_qa",
      caseId: "case_1",
      model: "mock-smart",
    },
  });
  expect(
    roundTrip("feedback.submit", {
      runId: "trc_1",
      rating: "down",
      correction: "cite S1",
      source: "studio",
    }).decoded,
  ).toEqual({
    route: "feedback.submit",
    req: {
      runId: "trc_1",
      rating: "down",
      correction: "cite S1",
      actor: undefined,
      source: "studio",
    },
  });
  expect(
    roundTrip("knowledgeGaps.dismiss", {
      workspaceId: "starter",
      gapKey: "gap:refund-sla",
    }).decoded,
  ).toEqual({
    route: "knowledgeGaps.dismiss",
    req: { workspaceId: "starter", gapKey: "gap:refund-sla" },
  });
});

test("encodeDaemonRoute and decodeDaemonRequest round-trip tools, connections, models, evolution, and panels routes", () => {
  expect(
    roundTrip("tools.test", {
      workspaceId: "starter",
      toolName: "refund.lookup",
      args: { order_id: "ORD-1" },
    }).decoded,
  ).toEqual({
    route: "tools.test",
    req: {
      workspaceId: "starter",
      toolName: "refund.lookup",
      args: { order_id: "ORD-1" },
    },
  });
  expect(
    roundTrip("a2a.refresh", {
      workspaceId: "starter",
      peerName: "billing_peer",
    }).decoded,
  ).toEqual({
    route: "a2a.refresh",
    req: { workspaceId: "starter", peerName: "billing_peer" },
  });
  expect(
    roundTrip("connections.searchPreview", {
      workspaceId: "starter",
      connectionName: "kb_help",
      query: "refund",
      top_k: 5,
    }).decoded,
  ).toEqual({
    route: "connections.searchPreview",
    req: {
      workspaceId: "starter",
      connectionName: "kb_help",
      query: "refund",
      top_k: 5,
      path_prefix: undefined,
    },
  });
  expect(
    roundTrip("models.setDefault", {
      workspaceId: "starter",
      modelName: "mock-smart",
    }).decoded,
  ).toEqual({
    route: "models.setDefault",
    req: { workspaceId: "starter", modelName: "mock-smart" },
  });
  expect(
    roundTrip("models.setDefault", {
      workspaceId: "starter",
      modelName: null,
    }).decoded,
  ).toEqual({
    route: "models.setDefault",
    req: { workspaceId: "starter", modelName: null },
  });
  expect(
    roundTrip("candidates.promote", {
      workspaceId: "starter",
      candidateId: "cand_1",
      summary: "Promote verified fix",
    }).decoded,
  ).toEqual({
    route: "candidates.promote",
    req: {
      workspaceId: "starter",
      candidateId: "cand_1",
      summary: "Promote verified fix",
    },
  });
  expect(
    roundTrip("revisions.revert", {
      workspaceId: "starter",
      revisionId: "rev_2",
      mode: "restore_snapshot",
    }).decoded,
  ).toEqual({
    route: "revisions.revert",
    req: {
      workspaceId: "starter",
      revisionId: "rev_2",
      mode: "restore_snapshot",
    },
  });
  expect(
    roundTrip("panels.event", {
      workspaceId: "starter",
      panelName: "ops-board",
      handlerId: "h_refresh",
      value: { force: true },
    }).decoded,
  ).toEqual({
    route: "panels.event",
    req: {
      workspaceId: "starter",
      panelName: "ops-board",
      handlerId: "h_refresh",
      value: { force: true },
    },
  });
  expect(
    roundTrip("attachments.preview", { filename: "att_abc.png" }).decoded,
  ).toEqual({
    route: "attachments.preview",
    req: { filename: "att_abc.png" },
  });
});
