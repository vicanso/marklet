import { L } from "../../lib/i18n";
import type { ConnectionAccess, SqlAdhocConfig, SqlDriver } from "../../store/types";
import type { WorkbenchStore } from "../../store/workbenchStore";
import { validateConnectionDraft } from "./connectionHelpers";

export async function runSqlSchemaIntrospection(
  store: WorkbenchStore,
  opts: {
  name: string;
  description: string;
  access: ConnectionAccess;
  requireApprovalWrites: boolean;
  sqlDriver: SqlDriver;
  sqlUrl: string;
  timeoutMs: number | null;
  statementTimeoutMs: number | null;
  maxRows: number | null;
  maxResponseBytes: number | null;
  maxFileBytes: number | null;
  savedOriginalName?: string;
  initialKind?: string;
  initialDriver?: string | null;
  initialUrl?: string | null;
  initialAdhoc?: SqlAdhocConfig;
  onSavedName: (name: string) => void;
}) {
  const trimmedName = opts.name.trim();
  const trimmedUrl = opts.sqlUrl.trim();
  if (!trimmedName || !/^[a-z][a-z0-9_]{0,47}$/.test(trimmedName)) {
    throw new Error(
      L(
        "Enter a valid connection name before fetching schema.",
        "拉取库表结构前请先输入有效的连接名称。",
      ),
    );
  }
  if (!trimmedUrl) {
    throw new Error(
      L(
        "Enter a Database URL / Path before fetching schema.",
        "拉取库表结构前请先填写数据库地址或路径。",
      ),
    );
  }
  const needsUpsert =
    !opts.savedOriginalName ||
    opts.savedOriginalName !== trimmedName ||
    opts.initialKind !== "sql" ||
    (opts.initialDriver ?? "sqlite") !== opts.sqlDriver ||
    (opts.initialUrl ?? "") !== trimmedUrl;
  if (needsUpsert) {
    const { payload, error } = validateConnectionDraft({
      kind: "sql",
      name: trimmedName,
      description: opts.description,
      access: opts.access,
      requireApprovalWrites: opts.requireApprovalWrites,
      baseUrl: "",
      sqlDriver: opts.sqlDriver,
      sqlUrl: trimmedUrl,
      filesRoot: "",
      timeoutMs: opts.timeoutMs,
      statementTimeoutMs: opts.statementTimeoutMs,
      maxRows: opts.maxRows,
      maxResponseBytes: opts.maxResponseBytes,
      maxFileBytes: opts.maxFileBytes,
      headersText: "",
      allowedMethodsText: "",
      includeText: "",
      adhoc: opts.initialAdhoc,
    });
    if (!payload) {
      throw new Error(
        error ?? L("Fix SQL connection fields before introspecting.", "请先修正 SQL 连接字段。"),
      );
    }
    await store.catalog.upsertConnection(payload, opts.savedOriginalName);
    opts.onSavedName(payload.name);
  }
  return store.catalog.introspectWorkspaceConnection(trimmedName);
}
