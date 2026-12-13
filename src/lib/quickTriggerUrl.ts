export interface ParsedQuickTriggerUrl {
  workflow: string | null;
  workspace: string | null;
  input: Record<string, unknown> | null;
  clipboard: boolean;
}

const RESERVED_QUERY_KEYS = new Set(["workspace", "workflow", "input", "clipboard", "autorun"]);

/**
 * Parses a `marklet://` deep link into pre-fill parameters for `NewRunDialog`.
 * External deep links are treated as untrusted input and never trigger unattended execution.
 */
export function parseQuickTriggerUrl(rawUrl: string): ParsedQuickTriggerUrl | null {
  const trimmed = rawUrl.trim();
  if (!trimmed) return null;
  const schemeMatch = trimmed.match(/^marklet:\/\/(.*)$/i);
  if (!schemeMatch) return null;

  const withoutHash = schemeMatch[1].split("#")[0] ?? "";
  const qIdx = withoutHash.indexOf("?");
  const pathPart = (qIdx >= 0 ? withoutHash.slice(0, qIdx) : withoutHash).replace(/^\/+|\/+$/g, "");
  const queryPart = qIdx >= 0 ? withoutHash.slice(qIdx + 1) : "";

  const segments = pathPart
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean);

  if (segments.length === 0) return null;
  const routeKind = segments[0].toLowerCase();
  if (routeKind !== "run" && routeKind !== "workflow") {
    return null;
  }

  let workflow: string | null = null;
  if (segments.length >= 2) {
    try {
      workflow = decodeURIComponent(segments[1]).trim() || null;
    } catch {
      workflow = segments[1].trim() || null;
    }
  }

  const params = new URLSearchParams(queryPart);
  if (!workflow) {
    const qWf = params.get("workflow")?.trim();
    if (qWf) workflow = qWf;
  }

  const workspace = params.get("workspace")?.trim() || null;
  const clipRaw = (params.get("clipboard") ?? "").trim().toLowerCase();
  const clipboard = clipRaw === "1" || clipRaw === "true" || clipRaw === "yes";

  let input: Record<string, unknown> | null = null;
  const rawInputJson = params.get("input")?.trim();
  if (rawInputJson) {
    try {
      const parsed = JSON.parse(rawInputJson);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        input = { ...(parsed as Record<string, unknown>) };
      }
    } catch {
      // Ignore malformed JSON `input` query param rather than failing deep-link open
    }
  }

  for (const [key, val] of params.entries()) {
    const cleanKey = key.trim();
    if (!cleanKey || RESERVED_QUERY_KEYS.has(cleanKey.toLowerCase())) continue;
    const targetKey = cleanKey.startsWith("param.") ? cleanKey.slice(6).trim() : cleanKey;
    if (!targetKey) continue;
    if (!input) input = {};
    input[targetKey] = val;
  }

  return {
    workflow,
    workspace,
    input,
    clipboard,
  };
}
