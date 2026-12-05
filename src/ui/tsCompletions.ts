import type { EditorCompletionItem } from "nsh/base";

export interface ParsedStdModule {
  specifier: string;
  exports: EditorCompletionItem[];
}

export interface ParsedMarkletEnv {
  interfaces: Record<string, EditorCompletionItem[]>;
  globals: EditorCompletionItem[];
  stdModules: ParsedStdModule[];
}

const FALLBACK_STD_MODULES = [
  "marklet:std/time",
  "marklet:std/table",
  "marklet:std/csv",
  "marklet:std/text",
  "marklet:std/crypto",
  "marklet:std/schema",
];

function extractInterfaceBlocks(dtsText: string): Record<string, EditorCompletionItem[]> {
  const result: Record<string, EditorCompletionItem[]> = {};
  const ifaceRe = /interface\s+([A-Za-z0-9_]+)\s*\{([\s\S]*?)^\}/gm;
  let match: RegExpExecArray | null = ifaceRe.exec(dtsText);
  while (match) {
    const name = match[1];
    const body = match[2];
    const members: EditorCompletionItem[] = [];
    for (const rawLine of body.split("\n")) {
      const line = rawLine.trim();
      if (!line || line.startsWith("//") || line.startsWith("/*") || line.startsWith("*")) {
        continue;
      }
      const methodMatch = line.match(/^(?:readonly\s+)?([A-Za-z0-9_]+)\s*(?:<[^>]+>)?\s*\(/);
      if (methodMatch) {
        members.push({
          label: methodMatch[1],
          kind: "method",
          detail: line.replace(/;$/, ""),
          insertText: `${methodMatch[1]}()`,
        });
        continue;
      }
      const propMatch = line.match(/^(?:readonly\s+)?([A-Za-z0-9_]+)\??\s*:\s*(.+?);?$/);
      if (propMatch) {
        members.push({
          label: propMatch[1],
          kind: "property",
          detail: propMatch[2].replace(/;$/, ""),
        });
      }
    }
    if (members.length > 0) {
      result[name] = members;
    }
    match = ifaceRe.exec(dtsText);
  }
  return result;
}

function extractStdModules(dtsText: string): ParsedStdModule[] {
  const modules: ParsedStdModule[] = [];
  const modRe = /declare\s+module\s+"([^"]+)"\s*\{([\s\S]*?)^\}/gm;
  let match: RegExpExecArray | null = modRe.exec(dtsText);
  while (match) {
    const specifier = match[1];
    const body = match[2];
    const items: EditorCompletionItem[] = [];
    const seen = new Set<string>();
    for (const rawLine of body.split("\n")) {
      const line = rawLine.trim();
      const fnMatch = line.match(/^export\s+function\s+([A-Za-z0-9_]+)/);
      if (fnMatch && !seen.has(fnMatch[1])) {
        seen.add(fnMatch[1]);
        items.push({
          label: fnMatch[1],
          kind: "function",
          detail: specifier,
          insertText: `${fnMatch[1]}()`,
        });
        continue;
      }
      const clsMatch = line.match(/^export\s+(?:class|interface|type)\s+([A-Za-z0-9_]+)/);
      if (clsMatch && !seen.has(clsMatch[1])) {
        seen.add(clsMatch[1]);
        items.push({
          label: clsMatch[1],
          kind: clsMatch[1].startsWith("Z") ? "class" : "interface",
          detail: specifier,
        });
      }
    }
    modules.push({ specifier, exports: items });
    match = modRe.exec(dtsText);
  }
  return modules;
}

function extractGlobals(dtsText: string): EditorCompletionItem[] {
  const items: EditorCompletionItem[] = [
    {
      label: "ctx",
      kind: "variable",
      detail: "MarkletCtx",
      documentation: "Marklet tool runtime context (`ctx.conn`, `ctx.log`, `ctx.run`, `ctx.kv` (TTL/Redis/Cluster), `ctx.fetch`).",
    },
  ];
  const seen = new Set<string>(["ctx"]);
  const declRe = /^declare\s+(class|function|const)\s+([A-Za-z0-9_]+)/gm;
  let match: RegExpExecArray | null = declRe.exec(dtsText);
  while (match) {
    const [, kindWord, name] = match;
    if (!seen.has(name)) {
      seen.add(name);
      items.push({
        label: name,
        kind: kindWord === "class" ? "class" : kindWord === "function" ? "function" : "variable",
        detail: "Marklet sandbox global",
      });
    }
    match = declRe.exec(dtsText);
  }
  return items;
}

export function parseMarkletEnvDts(dtsText: string): ParsedMarkletEnv {
  return {
    interfaces: extractInterfaceBlocks(dtsText),
    globals: extractGlobals(dtsText),
    stdModules: extractStdModules(dtsText),
  };
}

function connInterfaceName(kind?: string): string {
  if (kind === "http") return "HttpConn";
  if (kind === "sql") return "SqlConn";
  if (kind === "files") return "FilesConn";
  if (kind === "knowledge") return "KnowledgeConn";
  return "";
}

function dedupeItems(items: EditorCompletionItem[]): EditorCompletionItem[] {
  const seen = new Set<string>();
  const out: EditorCompletionItem[] = [];
  for (const item of items) {
    if (!seen.has(item.label)) {
      seen.add(item.label);
      out.push(item);
    }
  }
  return out;
}

export function resolveTsCompletions(opts: {
  code: string;
  offset: number;
  dtsText: string;
  connectionOptions?: Array<{ name: string; kind?: string }>;
}): EditorCompletionItem[] {
  const parsed = parseMarkletEnvDts(opts.dtsText || "");
  const before = opts.code.slice(0, Math.max(0, opts.offset));
  const lastNl = before.lastIndexOf("\n");
  const linePrefix = before.slice(lastNl + 1);

  if (/(?:from|import)\s+["']marklet:?[^"']*$/.test(linePrefix) || /["']marklet:[^"']*$/.test(linePrefix)) {
    const specs =
      parsed.stdModules.length > 0
        ? parsed.stdModules.map((m) => m.specifier)
        : FALLBACK_STD_MODULES;
    return specs.map((specifier) => ({
      label: specifier,
      kind: "module",
      detail: "Marklet standard library",
    }));
  }

  const connArgMatch = linePrefix.match(/ctx\.conn\(\s*["']([^"']*)$/);
  if (connArgMatch) {
    const names = opts.connectionOptions ?? [];
    const items: EditorCompletionItem[] = names.map((c) => ({
      label: c.name,
      kind: "value",
      detail: c.kind ? `${c.kind} connection` : "connection",
    }));
    if (!names.some((c) => c.name === "http")) {
      items.push({ label: "http", kind: "value", detail: "built-in HttpConn" });
    }
    return dedupeItems(items);
  }

  const connMemberMatch = linePrefix.match(/ctx\.conn\(\s*["']([^"']+)["']\s*\)\.\s*[A-Za-z0-9_]*$/);
  if (connMemberMatch) {
    const connName = connMemberMatch[1];
    const connMeta = opts.connectionOptions?.find((c) => c.name === connName);
    const ifaceName = connInterfaceName(connMeta?.kind);
    if (ifaceName && parsed.interfaces[ifaceName]) {
      return parsed.interfaces[ifaceName];
    }
    if (connName === "http" && parsed.interfaces.HttpConn) {
      return parsed.interfaces.HttpConn;
    }
    return dedupeItems([
      ...(parsed.interfaces.HttpConn ?? []),
      ...(parsed.interfaces.SqlConn ?? []),
      ...(parsed.interfaces.FilesConn ?? []),
      ...(parsed.interfaces.KnowledgeConn ?? []),
    ]);
  }

  if (/ctx\.run\.[A-Za-z0-9_]*$/.test(linePrefix)) {
    return parsed.interfaces.MarkletRunInfo ?? [];
  }
  if (/ctx\.kv\.[A-Za-z0-9_]*$/.test(linePrefix)) {
    return parsed.interfaces.MarkletKvStore ?? [];
  }
  if (/ctx\.[A-Za-z0-9_]*$/.test(linePrefix)) {
    return parsed.interfaces.MarkletCtx ?? [
      { label: "conn", kind: "method", detail: "conn(name)", insertText: "conn()" },
      { label: "log", kind: "method", detail: "log(...args)" },
      { label: "fetch", kind: "method", detail: "fetch(input, init?)" },
      { label: "run", kind: "property", detail: "Readonly<MarkletRunInfo>" },
      { label: "kv", kind: "property", detail: "MarkletKvStore" },
      { label: "env", kind: "property", detail: "Readonly<Record<string, string>>" },
    ];
  }

  const dotAliasMatch = linePrefix.match(/([A-Za-z0-9_]+)\.[A-Za-z0-9_]*$/);
  if (dotAliasMatch) {
    const alias = dotAliasMatch[1];
    const nsImportRe = new RegExp(`import\\s+\\*\\s+as\\s+${alias}\\s+from\\s+["'](marklet:std/[^"']+)["']`);
    const modSpec = opts.code.match(nsImportRe)?.[1];
    if (modSpec) {
      const mod = parsed.stdModules.find((m) => m.specifier === modSpec);
      if (mod) return mod.exports;
    }
    if (parsed.interfaces.Zoned && /time\.(?:now|parse|range)/.test(linePrefix)) {
      return parsed.interfaces.Zoned;
    }
  }

  const stdItems = parsed.stdModules.flatMap((m) => m.exports);
  return dedupeItems([...parsed.globals, ...stdItems]);
}
