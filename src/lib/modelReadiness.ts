import type { ModelConfig, SecretInfo } from "../store/types";

/** Extract secret env variable key referenced by a model's `api_key` (e.g. `${DEEPSEEK_API_KEY}`). */
export function extractModelSecretKey(apiKey?: string | null): string | null {
  if (!apiKey) return null;
  const trimmed = apiKey.trim();
  const dollarMatch = /^\$\{([A-Za-z0-9_]+)\}$/.exec(trimmed);
  if (dollarMatch) return dollarMatch[1];
  const envMatch = /^env:([A-Za-z0-9_]+)$/i.exec(trimmed);
  if (envMatch) return envMatch[1];
  return null;
}

/** Whether a configured model supports chat/LLM completion (excludes `kind: "embedding"`). */
export function isChatModel(model: ModelConfig): boolean {
  return (model.kind ?? "chat") !== "embedding";
}

/** Check whether a model is ready to execute (mock, keyless local endpoint, or configured secret). */
export function isModelReady(model: ModelConfig, secrets: SecretInfo[]): boolean {
  if (model.provider === "mock") return true;
  if (!model.api_key || !model.api_key.trim()) return true;
  const envKey = extractModelSecretKey(model.api_key);
  if (!envKey) return true;
  const info = secrets.find((s) => s.key === envKey);
  return Boolean(info?.is_set);
}

/**
 * Pick the best default chat model for new workflows:
 * 1) First ready non-mock chat model (configured API key or keyless local endpoint)
 * 2) `mock-smart` if registered
 * 3) Any ready chat model
 * 4) First registered chat model or `"mock-smart"`
 */
export function pickDefaultReadyModel(models: ModelConfig[], secrets: SecretInfo[]): string {
  const chatModels = models.filter(isChatModel);
  const readyReal = chatModels.find(
    (m) => m.provider !== "mock" && isModelReady(m, secrets),
  );
  if (readyReal) return readyReal.name;
  const mockSmart = chatModels.find((m) => m.name === "mock-smart");
  if (mockSmart) return mockSmart.name;
  const anyReady = chatModels.find((m) => isModelReady(m, secrets));
  if (anyReady) return anyReady.name;
  return chatModels[0]?.name ?? "mock-smart";
}
