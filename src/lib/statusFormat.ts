import type {
  Actor,
  PricingCurrency,
  RunOrigin,
  RunStatus,
  ServiceRunState,
  TokenUsage,
  WorkspaceRecord,
} from "../store/types";
import type { BadgeVariant, IndicatorStatus } from "../ui";
import { L } from "./i18n";

export function runStatusIndicator(status?: RunStatus | null): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "waiting_approval":
    case "waiting_input":
      return "waiting";
    case "completed":
      return "done";
    case "failed":
    case "rejected":
      return "error";
    case "cancelled":
    default:
      return "idle";
  }
}

export function runStatusBadgeVariant(
  status?: RunStatus | null,
  opts?: { completedAsInfo?: boolean },
): BadgeVariant {
  switch (status) {
    case "waiting_approval":
    case "waiting_input":
      return "warn";
    case "running":
      return "info";
    case "queued":
      return "neutral";
    case "completed":
      return opts?.completedAsInfo ? "info" : "neutral";
    case "failed":
    case "rejected":
      return "danger";
    case "cancelled":
    default:
      return "neutral";
  }
}

export function runStatusLabel(
  status?: RunStatus | null,
  emptyFallback?: { en: string; zh: string },
): string {
  switch (status) {
    case "running":
      return L("Running", "运行中");
    case "queued":
      return L("Queued", "排队中");
    case "waiting_approval":
      return L("Waiting for approval", "等待审批");
    case "waiting_input":
      return L("Waiting for input", "等待输入");
    case "completed":
      return L("Completed", "已完成");
    case "failed":
      return L("Failed", "已失败");
    case "rejected":
      return L("Rejected", "已拒绝");
    case "cancelled":
      return L("Cancelled", "已取消");
    default:
      return emptyFallback
        ? L(emptyFallback.en, emptyFallback.zh)
        : status ?? L("Never run", "未运行");
  }
}

export function isTerminalRunStatus(status: RunStatus): boolean {
  return (
    status === "completed" ||
    status === "failed" ||
    status === "rejected" ||
    status === "cancelled"
  );
}

export function serviceIndicatorStatus(state?: ServiceRunState): IndicatorStatus {
  switch (state) {
    case "running":
      return "done";
    case "starting":
    case "stopping":
      return "running";
    case "crashed":
      return "error";
    case "stopped":
    default:
      return "idle";
  }
}

export function serviceBadgeVariant(state?: ServiceRunState): BadgeVariant {
  switch (state) {
    case "running":
      return "info";
    case "starting":
    case "stopping":
      return "warn";
    case "crashed":
      return "danger";
    default:
      return "neutral";
  }
}

export function serviceStateLabel(state?: ServiceRunState, pid?: number | null): string {
  switch (state) {
    case "running":
      return pid ? L(`Running · PID ${pid}`, `运行中 · PID ${pid}`) : L("Running", "运行中");
    case "starting":
      return L("Starting", "启动中");
    case "stopping":
      return L("Stopping", "停止中");
    case "crashed":
      return L("Crashed", "异常退出");
    case "stopped":
    default:
      return L("Stopped", "已停止");
  }
}

/** Deterministic comma-grouped non-negative integer formatter (e.g. `351915` -> `"351,915"`). */
export function formatIntComma(n?: number | null): string {
  if (typeof n !== "number" || !Number.isFinite(n) || n <= 0) return "0";
  return String(Math.round(n)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

export function formatCompactTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return formatIntComma(n);
}

/** Human-readable byte size formatter (`0 B`, `12.4 KB`, `54.2 MB`, `1.20 GB`). */
export function formatBytes(bytes?: number | null): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

/** Localize a run's RunOrigin kind (with legacy `source` fallback) into canonical bilingual labels. */
export function localizeOriginKind(source: string, origin?: RunOrigin | null): string {
  const kind = (origin?.kind || source || "").trim().toLowerCase();
  switch (kind) {
    case "manual":
    case "studio":
      return L("Manual", "手动");
    case "debug":
      return L("Debug", "调试");
    case "schedule":
      return L("Schedule", "定时");
    case "webhook":
      return "Webhook";
    case "mcp":
      return "MCP";
    case "a2a":
      return "A2A";
    case "file_watch":
      return L("File watch", "文件监听");
    case "api":
    case "http":
    case "cli":
      return "API/CLI";
    case "workflow_call":
      return L("Workflow call", "上游调用");
    case "eval":
      return L("Eval", "评测");
    case "test":
      return L("Test", "测试");
    default:
      return (origin?.kind || source || "").trim() || L("Manual", "手动");
  }
}

export type TokenUsageSummary = Pick<
  TokenUsage,
  | "prompt_tokens"
  | "completion_tokens"
  | "total_tokens"
  | "cached_prompt_tokens"
  | "reasoning_tokens"
  | "estimated"
>;

/** Build comma-separated total, input/output, cache, and reasoning token segments. */
export function formatTokenUsageParts(usage: TokenUsageSummary): string[] {
  const parts: string[] = [
    `${usage.estimated ? "~" : ""}${formatIntComma(usage.total_tokens)} tokens`,
  ];
  if (usage.total_tokens > 0 || usage.prompt_tokens > 0 || usage.completion_tokens > 0) {
    parts.push(
      L(
        `in ${formatIntComma(usage.prompt_tokens)} / out ${formatIntComma(usage.completion_tokens)}`,
        `输入 ${formatIntComma(usage.prompt_tokens)} / 输出 ${formatIntComma(usage.completion_tokens)}`,
      ),
    );
  }
  if ((usage.cached_prompt_tokens ?? 0) > 0) {
    parts.push(
      L(
        `cached ${formatIntComma(usage.cached_prompt_tokens)}`,
        `缓存 ${formatIntComma(usage.cached_prompt_tokens)}`,
      ),
    );
  }
  if ((usage.reasoning_tokens ?? 0) > 0) {
    parts.push(
      L(
        `reasoning ${formatIntComma(usage.reasoning_tokens)}`,
        `推理 ${formatIntComma(usage.reasoning_tokens)}`,
      ),
    );
  }
  return parts;
}

/** Collapse markdown formatting and line breaks into a single readable preview line. */
export function cleanSingleLinePreview(text?: string | null): string {
  if (!text) return "";
  const sample = text.length > 600 ? text.slice(0, 600) : text;
  return sample
    .replace(/^[#>*\s]+/gm, "")
    .replace(/(^|[^A-Za-z0-9_`])(___|__|_)(?=\S)([\s\S]*?\S)\2(?=[^A-Za-z0-9_`]|$)/g, "$1$3")
    .replace(/[`*~]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

export function formatMoney(amount: number, currency: PricingCurrency): string {
  const sym = currency === "CNY" ? "¥" : "$";
  if (!Number.isFinite(amount) || amount <= 0) return `${sym}0.00`;
  if (amount < 0.01) return `${sym}${amount.toFixed(4)}`;
  return `${sym}${amount.toFixed(2)}`;
}

export function formatJsonPretty(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export function hasEditedArgsDiff(
  original: unknown,
  edited: unknown | null | undefined,
): boolean {
  if (edited == null) return false;
  return formatJsonPretty(original) !== formatJsonPretty(edited);
}

/** Resolve a workspace display name from an inline record name, workspace list, or fallback ID. */
export function resolveWorkspaceName(
  workspaceId: string | null | undefined,
  inlineName: string | null | undefined,
  workspaces: readonly Pick<WorkspaceRecord, "id" | "name">[] = [],
): string {
  const inline = inlineName?.trim();
  if (inline) return inline;
  const id = workspaceId?.trim() ?? "";
  if (!id) return "";
  const found = workspaces.find((w) => w.id === id);
  return found?.name?.trim() || id;
}

/**
 * Returns `true` when a run was triggered by an external or non-`local` Actor
 * (`mcp`, `a2a`, `webhook`, or any non-`local` named Actor).
 */
export function isExternalActor(
  actor?: Actor | null,
  originKind?: string | null,
  source?: string | null,
): boolean {
  const kind = (originKind || source || "").trim().toLowerCase();
  if (kind === "debug" || kind === "eval") return false;
  if (kind === "mcp" || kind === "a2a" || kind === "webhook") return true;
  if (!actor) return false;
  if (actor.kind === "user" && actor.id === "local") return false;
  if (
    actor.kind === "system" &&
    (actor.id === "schedule" || actor.id.startsWith("file_watch:"))
  ) {
    return false;
  }
  return true;
}

/** Concise bilingual label for external Actor attribution badges. */
export function formatExternalActorLabel(
  actor?: Actor | null,
  originKind?: string | null,
  source?: string | null,
): string {
  const kind = (originKind || source || "").trim().toLowerCase();
  const display = actor?.display_name?.trim() || actor?.id?.trim() || "";
  if (kind === "mcp" || kind === "a2a") {
    const tag = kind.toUpperCase();
    return display && display !== "local" ? `${tag} · ${display}` : tag;
  }
  if (kind === "webhook") {
    if (actor && actor.kind === "user" && actor.id !== "local") {
      return `Webhook · ${display}`;
    }
    if (actor?.id?.startsWith("webhook:")) {
      const suffix = actor.id.slice("webhook:".length).trim();
      return suffix && suffix !== "default" ? `Webhook · ${suffix}` : "Webhook";
    }
    return display && display !== "local" ? `Webhook · ${display}` : "Webhook";
  }
  if (display) {
    return L(`Actor: ${display}`, `主体: ${display}`);
  }
  return localizeOriginKind(source ?? "", originKind ? { kind: originKind } : null);
}
