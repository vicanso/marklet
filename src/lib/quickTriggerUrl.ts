export interface ParsedQuickTriggerUrl {
  workflow: string | null;
  workspace: string | null;
  input: Record<string, unknown> | null;
  clipboard: boolean;
}

export type OverviewFocusSection = "needs-me" | "problems" | "services";
export type DeepLinkSettingsTab =
  | "general"
  | "customize"
  | "workspaces"
  | "models"
  | "networks"
  | "secrets"
  | "engine";

export type ParsedMarkletDeepLink =
  | { kind: "quick_run"; params: ParsedQuickTriggerUrl }
  | { kind: "overview"; workspace: string | null; focus: OverviewFocusSection | null }
  | { kind: "runs"; traceId: string | null; workspace: string | null }
  | { kind: "workflows"; workflow: string | null; workspace: string | null }
  | { kind: "panel"; panelName: string; workspace: string | null }
  | { kind: "settings"; tab: DeepLinkSettingsTab };

const RESERVED_QUERY_KEYS = new Set(["workspace", "workflow", "input", "clipboard", "autorun"]);
const VALID_SETTINGS_TABS = new Set<DeepLinkSettingsTab>([
  "general",
  "customize",
  "workspaces",
  "models",
  "networks",
  "secrets",
  "engine",
]);

function decodeSegment(seg: string): string | null {
  try {
    return decodeURIComponent(seg).trim() || null;
  } catch {
    return seg.trim() || null;
  }
}

/**
 * Parses a `marklet://run/...` or `marklet://workflow/...` URL into pre-fill parameters for `NewRunDialog`.
 * External deep links are treated as untrusted input and never trigger unattended execution.
 */
export function parseQuickTriggerUrl(rawUrl: string): ParsedQuickTriggerUrl | null {
  const parsed = parseMarkletDeepLink(rawUrl);
  return parsed?.kind === "quick_run" ? parsed.params : null;
}

/**
 * Parses any supported `marklet://` deep link for safe in-app navigation or `NewRunDialog` prefill.
 */
export function parseMarkletDeepLink(rawUrl: string): ParsedMarkletDeepLink | null {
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
  const params = new URLSearchParams(queryPart);
  const workspace = params.get("workspace")?.trim() || null;

  if (routeKind === "run" || routeKind === "workflow") {
    let workflow: string | null = segments.length >= 2 ? decodeSegment(segments[1]) : null;
    if (!workflow) {
      const qWf = params.get("workflow")?.trim();
      if (qWf) workflow = qWf;
    }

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
      kind: "quick_run",
      params: { workflow, workspace, input, clipboard },
    };
  }

  if (routeKind === "overview") {
    const focusRaw = (params.get("focus") ?? "").trim().toLowerCase();
    const focus: OverviewFocusSection | null =
      focusRaw === "needs-me" || focusRaw === "problems" || focusRaw === "services"
        ? focusRaw
        : null;
    return { kind: "overview", workspace, focus };
  }

  if (routeKind === "runs" || routeKind === "run-detail") {
    const traceId = segments.length >= 2 ? decodeSegment(segments[1]) : null;
    return { kind: "runs", traceId, workspace };
  }

  if (routeKind === "workflows") {
    const workflow = segments.length >= 2 ? decodeSegment(segments[1]) : null;
    return { kind: "workflows", workflow, workspace };
  }

  if (routeKind === "panels" || routeKind === "panel") {
    const panelName = segments.length >= 2 ? decodeSegment(segments[1]) : null;
    if (!panelName) return null;
    return { kind: "panel", panelName, workspace };
  }

  if (routeKind === "settings") {
    const tabRaw = (segments.length >= 2 ? decodeSegment(segments[1]) : null)?.toLowerCase() ?? "general";
    const tab: DeepLinkSettingsTab = VALID_SETTINGS_TABS.has(tabRaw as DeepLinkSettingsTab)
      ? (tabRaw as DeepLinkSettingsTab)
      : "general";
    return { kind: "settings", tab };
  }

  return null;
}
