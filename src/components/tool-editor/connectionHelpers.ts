import { L } from "../../lib/i18n";
import { formatKeyValueLines, parseKeyValueLines } from "../../lib/shellSplit";
import type {
  AdhocColumnEntry,
  AdhocTableConfig,
  ConnectionAccess,
  ConnectionConfig,
  ConnectionKind,
  IntrospectedColumn,
  IntrospectedTable,
  KnowledgeChunkConfig,
  KnowledgeSourceConfig,
  SqlAdhocConfig,
  SqlDriver,
} from "../../store/types";

export const DEFAULT_CONN_TIMEOUT_MS = 15000;
export const DEFAULT_SQL_STMT_TIMEOUT_MS = 10000;
export const DEFAULT_SQL_MAX_ROWS = 200;
export const DEFAULT_HTTP_MAX_RESPONSE_BYTES = 2097152;
export const DEFAULT_FILES_MAX_BYTES = 20971520;
export const DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS = 1200;
export const DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS = 150;

export interface KnowledgeSourceDraft {
  path: string;
  includeText: string;
}

export function knowledgeSourcesToDrafts(
  sources?: KnowledgeSourceConfig[],
): KnowledgeSourceDraft[] {
  if (!Array.isArray(sources) || sources.length === 0) {
    return [{ path: "./knowledge", includeText: "**/*.md, **/*.markdown, **/*.txt, **/*.pdf" }];
  }
  return sources.map((s) => ({
    path: s.path ?? "",
    includeText: (s.include ?? []).join(", "),
  }));
}

export function parseKnowledgeSourcesDraft(
  drafts: KnowledgeSourceDraft[],
): KnowledgeSourceConfig[] {
  return drafts
    .map((d) => {
      const path = d.path.trim();
      const include = parseListInput(d.includeText);
      return {
        path,
        ...(include.length > 0 ? { include } : {}),
      };
    })
    .filter((s) => s.path.length > 0);
}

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
  chunkMaxChars?: number | null;
  chunkOverlapChars?: number | null;
  allowUnapprovedDelete?: boolean;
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
    if (opts.allowUnapprovedDelete) count += 1;
  }
  if (opts.kind === "knowledge") {
    if (
      opts.chunkMaxChars !== undefined &&
      opts.chunkMaxChars !== null &&
      opts.chunkMaxChars !== DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS
    ) {
      count += 1;
    }
    if (
      opts.chunkOverlapChars !== undefined &&
      opts.chunkOverlapChars !== null &&
      opts.chunkOverlapChars !== DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS
    ) {
      count += 1;
    }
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

export function extractAdhocColumnName(entry: AdhocColumnEntry): string {
  return typeof entry === "string" ? entry : entry.name;
}

export function extractAdhocColumnDescription(entry: AdhocColumnEntry): string | undefined {
  return typeof entry === "string" ? undefined : (entry.description ?? undefined);
}

export function cloneSqlAdhocConfig(adhoc?: SqlAdhocConfig | null): SqlAdhocConfig {
  if (!adhoc) {
    return { enabled: false, tables: {} };
  }
  const tables: Record<string, AdhocTableConfig> = {};
  for (const [tableName, cfg] of Object.entries(adhoc.tables ?? {})) {
    const trimmed = tableName.trim();
    if (!trimmed) continue;
    let columns: AdhocTableConfig["columns"];
    if (cfg?.columns === "*") {
      columns = "*";
    } else if (Array.isArray(cfg?.columns)) {
      columns = cfg.columns.map((entry) =>
        typeof entry === "string"
          ? entry
          : { name: entry.name, ...(entry.description ? { description: entry.description } : {}) },
      );
    }
    tables[trimmed] = {
      ...(cfg?.description ? { description: cfg.description } : {}),
      ...(columns !== undefined ? { columns } : {}),
    };
  }
  return {
    enabled: Boolean(adhoc.enabled),
    tables,
  };
}

export function mergeIntrospectedAndAdhocTables(
  introspected: IntrospectedTable[],
  adhoc?: SqlAdhocConfig | null,
): IntrospectedTable[] {
  const byName = new Map<string, IntrospectedTable>();
  const order: string[] = [];

  for (const tbl of introspected) {
    const tableCfg = adhoc?.tables?.[tbl.name];
    byName.set(tbl.name, {
      name: tbl.name,
      description: tableCfg?.description ?? tbl.description ?? null,
      columns: tbl.columns.map((c) => {
        const cfgCol =
          Array.isArray(tableCfg?.columns)
            ? tableCfg.columns.find((entry) => extractAdhocColumnName(entry) === c.name)
            : undefined;
        const cfgDesc = cfgCol ? extractAdhocColumnDescription(cfgCol) : undefined;
        return {
          ...c,
          description: cfgDesc ?? c.description ?? null,
        };
      }),
    });
    order.push(tbl.name);
  }

  for (const [tableName, tableCfg] of Object.entries(adhoc?.tables ?? {})) {
    const existing = byName.get(tableName);
    const configuredCols: IntrospectedColumn[] = Array.isArray(tableCfg?.columns)
      ? tableCfg.columns.map((entry) => ({
          name: extractAdhocColumnName(entry),
          type: "",
          description: extractAdhocColumnDescription(entry) ?? null,
          missing: introspected.length > 0,
        }))
      : [];

    if (!existing) {
      byName.set(tableName, {
        name: tableName,
        description: tableCfg?.description ?? null,
        columns: configuredCols,
      });
      order.push(tableName);
    } else if (Array.isArray(tableCfg?.columns)) {
      const seen = new Set(existing.columns.map((c) => c.name));
      for (const col of configuredCols) {
        if (!seen.has(col.name)) {
          existing.columns.push(col);
          seen.add(col.name);
        }
      }
    }
  }

  return order.map((name) => byName.get(name)!);
}

export function serializeCleanSqlAdhocConfig(adhoc?: SqlAdhocConfig | null): SqlAdhocConfig | undefined {
  if (!adhoc) return undefined;
  const cleanedTables: Record<string, AdhocTableConfig> = {};
  for (const [tableName, cfg] of Object.entries(adhoc.tables ?? {})) {
    const trimmed = tableName.trim();
    if (!trimmed) continue;
    const columns =
      cfg?.columns === "*"
        ? "*"
        : Array.isArray(cfg?.columns) && cfg.columns.length > 0
          ? cfg.columns
          : "*";
    cleanedTables[trimmed] = {
      ...(cfg?.description?.trim() ? { description: cfg.description.trim() } : {}),
      columns,
    };
  }
  const hasTables = Object.keys(cleanedTables).length > 0;
  if (!adhoc.enabled && !hasTables) {
    return undefined;
  }
  return {
    enabled: Boolean(adhoc.enabled),
    tables: cleanedTables,
  };
}

export function validateConnectionDraft(draft: {
  kind: ConnectionKind;
  name: string;
  description: string;
  access: ConnectionAccess;
  requireApprovalWrites: boolean;
  allowUnapprovedDelete?: boolean;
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
  adhoc?: SqlAdhocConfig | null;
  knowledgeSources?: KnowledgeSourceDraft[];
  ingestDir?: string;
  embeddingModel?: string | null;
  chunkMaxChars?: number | null;
  chunkOverlapChars?: number | null;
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
  const kbSources =
    draft.kind === "knowledge" ? parseKnowledgeSourcesDraft(draft.knowledgeSources ?? []) : [];
  let kbChunk: KnowledgeChunkConfig | undefined;
  if (draft.kind === "knowledge") {
    if (kbSources.length === 0) {
      return {
        error: L(
          "At least one source directory is required for Knowledge Base connections.",
          "知识库连接必须至少配置一个文档源目录。",
        ),
      };
    }
    const maxChars = Math.round(draft.chunkMaxChars ?? DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS);
    const overlapChars = Math.round(
      draft.chunkOverlapChars ?? DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS,
    );
    if (!Number.isFinite(maxChars) || maxChars < 200 || maxChars > 8000) {
      return {
        error: L(
          "Chunk max_chars must be between 200 and 8000.",
          "分块大小 max_chars 必须在 200 到 8000 之间。",
        ),
      };
    }
    if (!Number.isFinite(overlapChars) || overlapChars < 0 || overlapChars >= maxChars) {
      return {
        error: L(
          "Chunk overlap_chars must be >= 0 and less than max_chars.",
          "分块重叠字数 overlap_chars 必须小于 max_chars 且不能为负数。",
        ),
      };
    }
    if (
      maxChars !== DEFAULT_KNOWLEDGE_CHUNK_MAX_CHARS ||
      overlapChars !== DEFAULT_KNOWLEDGE_CHUNK_OVERLAP_CHARS
    ) {
      kbChunk = { max_chars: maxChars, overlap_chars: overlapChars };
    }
  }
  if (draft.kind === "sql" && draft.adhoc?.enabled) {
    if (draft.access !== "read") {
      return {
        error: L(
          "Ad-hoc SQL can only be enabled on Read-only connections.",
          "仅「只读」访问权限的连接允许开启临时 SQL。",
        ),
      };
    }
    const tableKeys = Object.keys(draft.adhoc.tables ?? {}).filter((k) => k.trim().length > 0);
    if (tableKeys.length === 0) {
      return {
        error: L(
          "Select or add at least one allowed table in the Schema Browser before enabling Ad-hoc SQL.",
          "开启临时 SQL 前，请先在库表浏览器中至少勾选或添加一张允许访问的数据表。",
        ),
      };
    }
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
  const adhocPayload = draft.kind === "sql" ? serializeCleanSqlAdhocConfig(draft.adhoc) : undefined;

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
          ...(adhocPayload ? { adhoc: adhocPayload } : {}),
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
          ...(draft.access === "read_write" && draft.allowUnapprovedDelete
            ? { allow_unapproved_delete: true }
            : {}),
        }
      : {}),
    ...(draft.kind === "knowledge"
      ? {
          sources: kbSources,
          ingest_dir: draft.ingestDir?.trim() ? draft.ingestDir.trim() : undefined,
          embedding_model:
            draft.embeddingModel && draft.embeddingModel.trim() && draft.embeddingModel !== "__none__"
              ? draft.embeddingModel.trim()
              : undefined,
          ...(kbChunk ? { chunk: kbChunk } : {}),
        }
      : {}),
  };

  return { payload };
}

export function formatConnectionHeaders(headers?: Record<string, string>): string {
  return formatKeyValueLines(headers, ":");
}
