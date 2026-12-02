import { currentLang } from "./i18n";
import type { ModelProviderKind, SecretInfo } from "../store/types";

/** Reactive bilingual helper for Model UI copy without modifying src/lib/i18n.ts. */
export function mL<T>(en: T, zh: T): T {
  return currentLang() === "zh" ? zh : en;
}

/** Human-readable label for model protocol provider kind. */
export function formatProviderLabel(provider?: ModelProviderKind | string | null): string {
  switch (provider) {
    case "anthropic":
      return "Anthropic";
    case "gemini":
      return "Gemini";
    case "mock":
      return "Mock";
    case "openai_responses":
    case "responses":
    case "openai_resp":
      return "OpenAI Responses";
    case "openai_compatible":
    case "open_ai_compatible":
    default:
      return mL("OpenAI Compat", "OpenAI 兼容");
  }
}

/** Localized human-readable label for a SecretStore source. */
export function formatSecretSource(source: SecretInfo["source"]): string {
  switch (source) {
    case "env":
      return mL("Process Env", "环境变量");
    case "dotenv":
      return ".env";
    case "keychain":
      return mL("SecretStore", "安全凭据库");
    case "missing":
    default:
      return mL("Not configured", "未配置");
  }
}

/** Extract the first `${ENV_VAR}` secret variable name from a config string, if any. */
export function extractSecretVarName(raw: string | null | undefined): string | null {
  if (!raw) return null;
  const match = /\$\{([A-Za-z_][A-Za-z0-9_]*)\}/.exec(raw.trim());
  return match?.[1] ?? null;
}

/** Derive a clean uppercase environment variable name from a model alias. */
export function deriveSecretVarName(modelName: string): string {
  const cleaned = modelName
    .trim()
    .toUpperCase()
    .replace(/[^A-Z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "");
  const prefix = cleaned && /^[A-Z]/.test(cleaned) ? cleaned : `MODEL_${cleaned || "CUSTOM"}`;
  return prefix.endsWith("_API_KEY") ? prefix : `${prefix}_API_KEY`;
}
