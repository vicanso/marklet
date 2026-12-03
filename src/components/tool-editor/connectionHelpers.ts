import { L } from "../../lib/i18n";
import { formatKeyValueLines, parseKeyValueLines } from "../../lib/shellSplit";
import type { ConnectionAccess, ConnectionConfig, ConnectionKind, SqlDriver } from "../../store/types";

export const DEFAULT_CONN_TIMEOUT_MS = 15000;
export const DEFAULT_SQL_STMT_TIMEOUT_MS = 10000;
export const DEFAULT_SQL_MAX_ROWS = 200;
export const DEFAULT_HTTP_MAX_RESPONSE_BYTES = 2097152;
export const DEFAULT_FILES_MAX_BYTES = 20971520;

export function parseListInput(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of text.split(/[\r\n,]+/)) {
    const trimmed = part.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

export function formatConnectionKindLabel(kind: ConnectionKind): string {
  if (kind === "http") return "HTTP";
  if (kind === "sql") return "SQL";
  if (kind === "files") return L("Files", "文件");
  return L("Knowledge", "知识库");
}

export function countConnectionAdvancedConfig(opts: {
  kind: ConnectionKind;
  timeoutMs: number | null;
  statementTimeoutMs: number | null;
  maxRows: number | null;
  maxResponseBytes: number | null;
  maxFileBytes: number | null;
  headersText: string;
  allowedMethodsText: string;
  includeText: string;
}): number {
  let count = 0;
  if (opts.timeoutMs !== null && opts.timeoutMs !== DEFAULT_CONN_TIMEOUT_MS) {
    count += 1;
  }
  if (opts.kind === "sql") {
    if (
      opts.statementTimeoutMs !== null &&
      opts.statementTimeoutMs !== DEFAULT_SQL_STMT_TIMEOUT_MS
    ) {
      count += 1;
    }
    if (opts.maxRows !== null && opts.maxRows !== DEFAULT_SQL_MAX_ROWS) {
      count += 1;
    }
  }
  if (opts.kind === "http") {
    if (
      opts.maxResponseBytes !== null &&
      opts.maxResponseBytes !== DEFAULT_HTTP_MAX_RESPONSE_BYTES
    ) {
      count += 1;
    }
    if (opts.headersText.trim()) count += 1;
    if (opts.allowedMethodsText.trim()) count += 1;
  }
  if (opts.kind === "files") {
    if (opts.maxFileBytes !== null && opts.maxFileBytes !== DEFAULT_FILES_MAX_BYTES) {
      count += 1;
    }
    if (opts.includeText.trim()) count += 1;
  }
  return count;
}

export function extractSqlBindParams(query: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  // Match :param placeholders while skipping Postgres ::type casts
  const re = /(^|[^:]):([A-Za-z_][A-Za-z0-9_]*)/g;
  for (const m of query.matchAll(re)) {
    const name = m[2]?.trim();
    if (!name || seen.has(name)) continue;
    seen.add(name);
    out.push(name);
  }
  return out;
}

export function validateConnectionDraft(draft: {
  kind: ConnectionKind;
  name: string;
  description: string;
  access: ConnectionAccess;
  requireApprovalWrites: boolean;
  baseUrl: string;
  sqlDriver: SqlDriver;
  sqlUrl: string;
  filesRoot: string;
  timeoutMs: number | null;
  statementTimeoutMs: number | null;
  maxRows: number | null;
  maxResponseBytes: number | null;
  maxFileBytes: number | null;
  headersText: string;
  allowedMethodsText: string;
  includeText: string;
}): { payload?: ConnectionConfig; error?: string } {
  const trimmedName = draft.name.trim();
  if (!trimmedName) {
    return { error: L("Connection name is required.", "请输入连接名称。") };
  }
  if (!/^[a-z][a-z0-9_]{0,47}$/.test(trimmedName)) {
    return {
      error: L(
        "Name must start with a lowercase letter and use only a-z, 0-9, and _ (max 48 chars).",
        "连接名称必须以小写字母开头，仅支持 a-z、0-9 和下划线 _（最多 48 个字符）。",
      ),
    };
  }
  if (draft.kind === "http" && !draft.baseUrl.trim()) {
    return { error: L("Base URL is required for HTTP connections.", "HTTP 连接必须填写 Base URL。") };
  }
  if (draft.kind === "sql" && !draft.sqlUrl.trim()) {
    return {
      error: L("Database URL or file path is required for SQL connections.", "SQL 连接必须填写数据库地址或路径。"),
    };
  }
  if (draft.kind === "files" && !draft.filesRoot.trim()) {
    return { error: L("Root directory is required for Files connections.", "文件连接必须填写根目录路径。") };
  }

  const parsedTimeout =
    draft.timeoutMs !== null && Number.isFinite(draft.timeoutMs) && draft.timeoutMs >= 100
      ? Math.round(draft.timeoutMs)
      : undefined;

  const headers = draft.kind === "http" ? parseKeyValueLines(draft.headersText, ":") : {};
  const allowedMethods =
    draft.kind === "http"
      ? parseListInput(draft.allowedMethodsText).map((m) => m.toUpperCase())
      : [];
  const include = draft.kind === "files" ? parseListInput(draft.includeText) : [];

  const payload: ConnectionConfig = {
    name: trimmedName,
    kind: draft.kind,
    access: draft.access,
    require_approval_writes: draft.requireApprovalWrites,
    description: draft.description.trim() || undefined,
    timeout_ms: parsedTimeout,
    ...(draft.kind === "http"
      ? {
          base_url: draft.baseUrl.trim(),
          headers: Object.keys(headers).length > 0 ? headers : undefined,
          allowed_methods: allowedMethods.length > 0 ? allowedMethods : undefined,
          max_response_bytes:
            draft.maxResponseBytes !== null && draft.maxResponseBytes > 0
              ? Math.round(draft.maxResponseBytes)
              : undefined,
        }
      : {}),
    ...(draft.kind === "sql"
      ? {
          driver: draft.sqlDriver,
          url: draft.sqlUrl.trim(),
          max_rows:
            draft.maxRows !== null && draft.maxRows > 0
              ? Math.min(10000, Math.round(draft.maxRows))
              : undefined,
          statement_timeout_ms:
            draft.statementTimeoutMs !== null && draft.statementTimeoutMs >= 100
              ? Math.round(draft.statementTimeoutMs)
              : undefined,
        }
      : {}),
    ...(draft.kind === "files"
      ? {
          root: draft.filesRoot.trim(),
          include: include.length > 0 ? include : undefined,
          max_file_bytes:
            draft.maxFileBytes !== null && draft.maxFileBytes > 0
              ? Math.round(draft.maxFileBytes)
              : undefined,
        }
      : {}),
  };

  return { payload };
}

export function formatConnectionHeaders(headers?: Record<string, string>): string {
  return formatKeyValueLines(headers, ":");
}
