import { currentLang, L } from "./i18n";

/** Localized Workflow Studio helper reading active locale from `src/lib/i18n.ts`. */
export function WL<T>(en: T, zh: T): T {
  return currentLang() === "zh" ? zh : en;
}

export function stepTypeLabel(type: "llm" | "tool" | "branch" | "workflow"): string {
  switch (type) {
    case "llm":
      return L("LLM", "模型推理");
    case "tool":
      return L("Tool", "工具调用");
    case "branch":
      return L("Branch", "条件分支");
    case "workflow":
      return L("Sub-workflow", "子工作流");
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
