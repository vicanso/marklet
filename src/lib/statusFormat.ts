import type { PricingCurrency, RunStatus, ServiceRunState } from "../store/types";
import type { BadgeVariant, IndicatorStatus } from "../ui";
import { L } from "./i18n";

export function runStatusIndicator(status?: RunStatus | null): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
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

export function formatCompactTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return n.toLocaleString("en-US");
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
