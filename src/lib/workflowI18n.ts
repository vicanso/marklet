import type { TokenBudgetStatus } from "../store/types";
import { currentLang, L } from "./i18n";
import { formatScheduleExpression, formatScheduleRuleLabel } from "./scheduleFormat";
import { formatUpcoming } from "./time";
import { isMultiRuleSchedule, type WorkflowScheduleModel } from "./workflowSerializer";

export { formatScheduleExpression, formatScheduleRuleLabel };

/** Localized Workflow Studio helper reading active locale from `src/lib/i18n.ts`. */
export function WL<T>(en: T, zh: T): T {
  return currentLang() === "zh" ? zh : en;
}

export function stepTypeLabel(
  type: "llm" | "tool" | "branch" | "workflow" | "input" | "end",
): string {
  switch (type) {
    case "llm":
      return L("LLM Step", "AI 处理");
    case "tool":
      return L("Tool Step", "调用工具");
    case "branch":
      return L("Branch", "条件分支");
    case "workflow":
      return L("Workflow Step", "调用工作流");
    case "input":
      return L("Human Input Step", "人工输入");
    case "end":
      return L("End", "结束运行");
  }
}

export function schedulePresetLabel(expr: string): string {
  switch (expr) {
    case "every 5s":
      return L("5s", "每 5 秒");
    case "every 10s":
      return L("10s", "每 10 秒");
    case "every 1m":
      return L("1m", "每 1 分钟");
    case "every 5m":
      return L("5m", "每 5 分钟");
    case "every 15m":
      return L("15m", "每 15 分钟");
    case "every 30m":
      return L("30m", "每 30 分钟");
    case "every 1h":
      return L("1h", "每小时");
    default:
      return expr;
  }
}

/** Compact summary badge text for single or multi-rule schedules. */
export function formatScheduleBadgeLabel(schedule: WorkflowScheduleModel): string {
  const nets = (schedule.network ?? []).map((n) => n.trim()).filter(Boolean);
  const netSuffix = nets.length > 0 ? ` · @${nets.join(",")}` : "";
  if (isMultiRuleSchedule(schedule)) {
    const rules = schedule.rules ?? [];
    if (rules.length > 1) {
      return `${L(`${rules.length} time-window rules`, `${rules.length} 条时段规则`)}${netSuffix}`;
    }
    const only = rules[0];
    if (only) {
      return `${formatScheduleRuleLabel(only)}${netSuffix}`;
    }
  }
  return `${formatScheduleExpression(schedule.expression || "every 5m")}${netSuffix}`;
}

/** Compact local timestamp formatter for predicted schedule fire previews. */
export function formatPreviewFireTime(iso: string): string {
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return iso;
  const d = new Date(ms);
  const now = new Date();
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `${hh}:${mi}:${ss}`;
  }
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}:${ss}`;
}

export function modelReadinessSuffix(ready: boolean, isMock: boolean): string {
  if (isMock) return L("Built-in Mock", "内置模拟");
  return ready ? L("Ready", "已就绪") : L("Missing key", "未配置密钥");
}

/** Compact token count formatter (`850`, `12.5k`, `1.2M`). */
export function formatTokenCount(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0";
  if (n >= 1_000_000) {
    return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (n >= 1_000) {
    return `${(n / 1_000).toFixed(1).replace(/\.0$/, "")}k`;
  }
  return String(Math.round(n));
}

/** Compute clamped 0..100 utilization percentage for a token budget status. */
export function budgetUtilizationPct(status: TokenBudgetStatus): number | null {
  if (typeof status.utilization_pct === "number" && Number.isFinite(status.utilization_pct)) {
    return Math.max(0, Math.min(100, Math.round(status.utilization_pct)));
  }
  if (typeof status.max_tokens === "number" && status.max_tokens > 0) {
    return Math.max(0, Math.min(100, Math.round((status.used_tokens / status.max_tokens) * 100)));
  }
  return null;
}

/** Semantic badge variant for live token budget status. */
export function budgetBadgeVariant(status: TokenBudgetStatus): "danger" | "warn" | "neutral" {
  if (status.exceeded) return "danger";
  const pct = budgetUtilizationPct(status);
  if (pct !== null && pct >= 80) return "warn";
  return "neutral";
}

/** Compact live token budget badge label (`Tripped · 200k/200k`, `42k/200k (21%)`). */
export function formatBudgetBadgeLabel(status: TokenBudgetStatus): string {
  const used = formatTokenCount(status.used_tokens);
  const hasMax = typeof status.max_tokens === "number" && status.max_tokens > 0;
  const prefix = status.inherited && !status.exceeded ? L("Default · ", "默认 · ") : "";
  if (status.exceeded) {
    if (hasMax) {
      const cap = formatTokenCount(status.max_tokens!);
      return L(`Tripped · ${used}/${cap}`, `已熔断 · ${used}/${cap}`);
    }
    return L("Budget tripped", "预算已熔断");
  }
  if (hasMax) {
    const cap = formatTokenCount(status.max_tokens!);
    const pct = budgetUtilizationPct(status);
    return pct !== null ? `${prefix}${used}/${cap} (${pct}%)` : `${prefix}${used}/${cap}`;
  }
  if (typeof status.max_run_tokens === "number" && status.max_run_tokens > 0) {
    return `${prefix}${formatTokenCount(status.max_run_tokens)}/${L("run", "次")}`;
  }
  return `${prefix}${used} / ${status.window}`;
}

/** Relative hint for when a rolling token budget window frees up. */
export function formatBudgetResetHint(resetsAt?: string | null): string {
  if (!resetsAt) return "";
  const rel = formatUpcoming(resetsAt, true);
  if (!rel) return "";
  return L(`Window frees ${rel}`, `${rel}释放额度`);
}
