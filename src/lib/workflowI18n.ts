import type { TokenBudgetStatus } from "../store/types";
import { currentLang, L } from "./i18n";
import { formatUpcoming } from "./time";

/** Localized Workflow Studio helper reading active locale from `src/lib/i18n.ts`. */
export function WL<T>(en: T, zh: T): T {
  return currentLang() === "zh" ? zh : en;
}

export function stepTypeLabel(type: "llm" | "tool" | "branch" | "workflow" | "end"): string {
  switch (type) {
    case "llm":
      return L("LLM", "模型推理");
    case "tool":
      return L("Tool", "工具调用");
    case "branch":
      return L("Branch", "条件分支");
    case "workflow":
      return L("Sub-workflow", "子工作流");
    case "end":
      return L("End (0 tok)", "静态结束");
  }
}

export function schedulePresetLabel(expr: string): string {
  switch (expr) {
    case "every 1m":
      return L("1m", "每 1 分钟");
    case "every 5m":
      return L("5m", "每 5 分钟");
    case "every 15m":
      return L("15m", "每 15 分钟");
    case "every 1h":
      return L("1h", "每小时");
    default:
      return expr;
  }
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
    return pct !== null ? `${used}/${cap} (${pct}%)` : `${used}/${cap}`;
  }
  if (typeof status.max_run_tokens === "number" && status.max_run_tokens > 0) {
    return `${formatTokenCount(status.max_run_tokens)}/${L("run", "次")}`;
  }
  return `${used} / ${status.window}`;
}

/** Relative hint for when a rolling token budget window frees up. */
export function formatBudgetResetHint(resetsAt?: string | null): string {
  if (!resetsAt) return "";
  const rel = formatUpcoming(resetsAt, true);
  if (!rel) return "";
  return L(`Window frees ${rel}`, `${rel}释放额度`);
}
