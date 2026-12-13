import { formatConversationValuePreview } from "../../components/ConversationTurnsAccordion";
import type {
  Actor,
  ConversationTurnView,
  InferredInputField,
  RunDetail,
  RunRecord,
  RunStatus,
} from "../../store/types";

export interface OptimisticChatTurn {
  run: RunRecord;
  userText: string;
  actorId: string;
  conversationKey: string;
  at: string;
}

export interface ChatTurnRow {
  id: string;
  runId: string;
  turnNumber: number;
  actor: string;
  userText: string;
  assistantText: string;
  status: RunStatus;
  error?: string | null;
  at: string;
}

const PREFERRED_CHAT_FIELDS = ["question", "message", "query", "prompt", "text", "input"];

export function resolveChatInputField(inputs: InferredInputField[]): string {
  for (const name of PREFERRED_CHAT_FIELDS) {
    if (inputs.some((f) => f.name === name)) return name;
  }
  const firstStr = inputs.find(
    (f) => (f.field_type === "string" || !f.field_type) && f.format !== "image",
  );
  return firstStr?.name || inputs[0]?.name || "message";
}

export function buildChatPayload(
  inputs: InferredInputField[],
  message: string,
): Record<string, unknown> {
  const payload: Record<string, unknown> = {};
  for (const field of inputs) {
    if (
      field.default_value !== undefined &&
      field.default_value !== null &&
      field.default_value !== ""
    ) {
      payload[field.name] = field.default_value;
    }
  }
  const primary = resolveChatInputField(inputs);
  payload[primary] = message;
  return payload;
}

export function parseActorRef(rawId: string): Actor {
  const id = rawId.trim() || "user:local";
  const colonIdx = id.indexOf(":");
  const prefix = colonIdx > 0 ? id.slice(0, colonIdx) : "user";
  const kind =
    prefix === "user" || prefix === "service" || prefix === "system" ? prefix : "user";
  return { id, kind };
}

export function extractChatInputText(input: unknown): string {
  if (typeof input === "string") return input;
  if (input && typeof input === "object") {
    const rec = input as Record<string, unknown>;
    for (const key of PREFERRED_CHAT_FIELDS) {
      if (typeof rec[key] === "string" && rec[key]) {
        return rec[key] as string;
      }
    }
    const entries = Object.values(rec).filter((v) => typeof v === "string" && v.trim());
    if (entries.length === 1) return entries[0] as string;
  }
  return formatConversationValuePreview(input, 800);
}

export function extractChatOutputMarkdown(output: unknown): string {
  if (output === null || output === undefined) return "";
  if (typeof output === "string") return output;
  if (typeof output === "object") {
    const rec = output as Record<string, unknown>;
    for (const key of ["answer", "output", "reply", "response", "text", "message", "result"]) {
      if (typeof rec[key] === "string") {
        return rec[key] as string;
      }
    }
    return `\`\`\`json\n${JSON.stringify(output, null, 2)}\n\`\`\``;
  }
  return String(output);
}

export function collectChatActorPresets(
  groups: Record<string, string[]>,
  allowedActors: string[] | undefined,
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const push = (id: string) => {
    const trimmed = id.trim();
    if (trimmed && !seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  };
  for (const g of allowedActors ?? []) {
    for (const m of groups[g] ?? []) {
      push(m);
    }
  }
  for (const members of Object.values(groups)) {
    for (const m of members) {
      push(m);
    }
  }
  push("user:local");
  push("user:alice");
  push("user:bob");
  return out.slice(0, 5);
}

export function mergeChatTurnRows(opts: {
  workflowName: string;
  conversationKey: string;
  persisted: ConversationTurnView[];
  optimistic: OptimisticChatTurn[];
  runs: RunRecord[];
  liveDetail: RunDetail | null;
  detailsById: Record<string, RunDetail>;
  getStream: (traceId: string) => string;
}): ChatTurnRow[] {
  const runsMap = new Map<string, RunRecord>();
  for (const r of opts.runs) {
    runsMap.set(r.trace_id, r);
  }
  if (opts.liveDetail?.run?.trace_id) {
    runsMap.set(opts.liveDetail.run.trace_id, opts.liveDetail.run);
  }

  const rows: ChatTurnRow[] = [];
  const seenIds = new Set<string>();

  for (let i = 0; i < opts.persisted.length; i += 1) {
    const t = opts.persisted[i];
    if (!t?.run_id) continue;
    seenIds.add(t.run_id);
    const cachedDetail = opts.detailsById[t.run_id];
    const liveRun = runsMap.get(t.run_id);
    const status: RunStatus = liveRun?.status ?? cachedDetail?.run?.status ?? "completed";
    rows.push({
      id: t.run_id,
      runId: t.run_id,
      turnNumber: t.turn_index ?? i + 1,
      actor: t.actor || liveRun?.actor?.id || "user:local",
      userText: extractChatInputText(t.input),
      assistantText: extractChatOutputMarkdown(t.output),
      status,
      error: liveRun?.error ?? cachedDetail?.run?.error ?? null,
      at: t.at,
    });
  }

  for (const opt of opts.optimistic) {
    if (opt.conversationKey !== opts.conversationKey || seenIds.has(opt.run.trace_id)) continue;
    seenIds.add(opt.run.trace_id);
    const latestRun = runsMap.get(opt.run.trace_id) ?? opt.run;
    const cachedDetail = opts.detailsById[opt.run.trace_id];
    const stream = opts.getStream(opt.run.trace_id);
    rows.push({
      id: opt.run.trace_id,
      runId: opt.run.trace_id,
      turnNumber: rows.length + 1,
      actor: latestRun.actor?.id || opt.actorId,
      userText: opt.userText,
      assistantText: cachedDetail?.run?.final_output || latestRun.final_output || stream || "",
      status: latestRun.status,
      error: latestRun.error ?? cachedDetail?.run?.error ?? null,
      at: opt.at,
    });
  }

  for (const r of opts.runs) {
    if (
      r.workflow_name === opts.workflowName &&
      r.conversation_key === opts.conversationKey &&
      !seenIds.has(r.trace_id) &&
      (r.status === "queued" ||
        r.status === "running" ||
        r.status === "waiting_approval" ||
        r.status === "waiting_input")
    ) {
      seenIds.add(r.trace_id);
      rows.push({
        id: r.trace_id,
        runId: r.trace_id,
        turnNumber: rows.length + 1,
        actor: r.actor?.id || "user:local",
        userText: formatConversationValuePreview(r.input_json, 300),
        assistantText: r.final_output || opts.getStream(r.trace_id) || "",
        status: r.status,
        error: r.error,
        at: r.started_at,
      });
    }
  }

  return rows;
}
