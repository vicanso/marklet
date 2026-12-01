/** Utilities for splitting shell commands into `command` + `args` and parsing key-value blocks. */

export function splitCommandLine(input: string): { command: string; args: string[] } {
  const tokens: string[] = [];
  let cur = "";
  let inToken = false;
  let quote: '"' | "'" | null = null;

  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i]!;

    if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        cur += ch;
      }
      inToken = true;
      continue;
    }

    if (quote === '"') {
      if (ch === "\\") {
        const next = input[i + 1];
        if (next === '"' || next === "\\" || next === "$" || next === "`") {
          cur += next;
          i += 1;
        } else {
          cur += ch;
        }
      } else if (ch === '"') {
        quote = null;
      } else {
        cur += ch;
      }
      inToken = true;
      continue;
    }

    if (/\s/.test(ch)) {
      if (inToken) {
        tokens.push(cur);
        cur = "";
        inToken = false;
      }
      continue;
    }

    if (ch === '"' || ch === "'") {
      quote = ch;
      inToken = true;
      continue;
    }

    if (ch === "\\") {
      const next = input[i + 1];
      if (next !== undefined) {
        cur += next;
        i += 1;
        inToken = true;
        continue;
      }
    }

    cur += ch;
    inToken = true;
  }

  if (inToken) {
    tokens.push(cur);
  }

  return {
    command: tokens[0] ?? "",
    args: tokens.slice(1),
  };
}

/** Suggest a snake_case workflow-friendly tool name from an executable path or command. */
export function suggestToolNameFromCommand(command: string): string {
  const trimmed = command.trim();
  if (!trimmed) return "";
  const base = trimmed.split(/[\\/]/).pop() ?? trimmed;
  const withoutExt = base.replace(/\.[a-zA-Z0-9]+$/, "");
  return withoutExt
    .toLowerCase()
    .replace(/[^a-z0-9_.]+/g, "_")
    .replace(/^_+|_+$/g, "");
}

/** Extract unique `{{param}}` placeholder names from argument/URL/header templates. */
export function extractTemplateParams(texts: string[]): string[] {
  const re = /\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}/g;
  const seen = new Set<string>();
  const out: string[] = [];

  for (const text of texts) {
    if (!text) continue;
    re.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = re.exec(text)) !== null) {
      const raw = match[1] ?? "";
      if (raw.startsWith("env.") || raw.startsWith("secret.")) continue;
      const trimmed = raw.startsWith("input.") ? raw.slice("input.".length) : raw;
      const top = trimmed.split(".")[0] ?? "";
      if (top && !seen.has(top)) {
        seen.add(top);
        out.push(top);
      }
    }
  }
  return out;
}

/** Parse multiline `KEY=VALUE` or `Header: Value` blocks into a string map. */
export function parseKeyValueLines(raw: string, sep: "=" | ":"): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const idx = trimmed.indexOf(sep);
    if (idx <= 0) continue;
    const key = trimmed.slice(0, idx).trim();
    const val = trimmed.slice(idx + 1).trim();
    if (key) out[key] = val;
  }
  return out;
}

/** Format a string map back to multiline `KEY=VALUE` or `Header: Value` text. */
export function formatKeyValueLines(
  obj: Record<string, string> | undefined | null,
  sep: "=" | ":",
): string {
  if (!obj) return "";
  const joiner = sep === ":" ? ": " : "=";
  return Object.entries(obj)
    .map(([k, v]) => `${k}${joiner}${v}`)
    .join("\n");
}
