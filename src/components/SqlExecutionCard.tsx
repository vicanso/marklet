import { Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatExternalActorLabel } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import type { Actor, ToolCallTrace } from "../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  DataTable,
  Icon,
  mono,
  tints,
  type UiDataTableColumn,
} from "../ui";

export interface ParsedSqlRejected {
  rule: string;
  detail: string;
  allowedTables?: string;
  identifiers: string[];
}

export function parseSqlRejectedError(text?: string | null): ParsedSqlRejected | null {
  if (!text) return null;
  const idx = text.indexOf("sql_rejected:");
  if (idx < 0) return null;
  const sub = text.slice(idx + "sql_rejected:".length).trim();
  const colonIdx = sub.indexOf(":");
  if (colonIdx <= 0) return null;
  const rule = sub.slice(0, colonIdx).trim();
  let rest = sub.slice(colonIdx + 1).trim();
  let allowedTables: string | undefined;
  const allowedMatch = rest.match(/\(allowed tables:\s*([^)]+)\)\s*$/i);
  if (allowedMatch) {
    allowedTables = allowedMatch[1]?.trim();
    rest = rest.slice(0, allowedMatch.index).trim();
  }
  const identifiers: string[] = [];
  for (const match of rest.matchAll(/'([^']+)'/g)) {
    const id = match[1]?.trim();
    if (id && !identifiers.includes(id)) identifiers.push(id);
  }
  return { rule, detail: rest, allowedTables, identifiers };
}

export function isSqlToolTrace(tc: ToolCallTrace): boolean {
  if (tc.executed_sql && tc.executed_sql.trim()) return true;
  if (typeof tc.row_count === "number") return true;
  if (typeof tc.limit_applied === "boolean") return true;
  if (Array.isArray(tc.result_preview)) return true;
  if (tc.tool_name.endsWith(".query") || tc.tool_name.endsWith(".describe")) return true;
  if (tc.sources?.some((s) => s.kind === "sql")) return true;
  return Boolean(parseSqlRejectedError(tc.output_summary));
}

function safeParseJsonObject(raw?: string | null): Record<string, unknown> | null {
  if (!raw || !raw.trim().startsWith("{")) return null;
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function formatSqlCellValue(val: unknown): string {
  if (val === null || val === undefined) return "NULL";
  if (typeof val === "object") {
    try {
      return JSON.stringify(val);
    } catch {
      return String(val);
    }
  }
  return String(val);
}

function inferNumericType(typeName?: string, rows?: Record<string, unknown>[], key?: string): boolean {
  if (typeName && /int|real|float|double|dec|num/i.test(typeName)) return true;
  if (!rows || rows.length === 0 || !key) return false;
  let sawNumber = false;
  for (const row of rows) {
    const v = row[key];
    if (v === null || v === undefined) continue;
    if (typeof v !== "number") return false;
    sawNumber = true;
  }
  return sawNumber;
}

export function RunActorBadge(props: { actor?: Actor | null; testID?: string }) {
  return (
    <If when={Boolean(props.actor)}>
      <Badge
        testID={props.testID ?? "run-actor-badge"}
        size="sm"
        variant="info"
        label={
          props.actor?.display_name
            ? L(
                `Actor: ${props.actor.display_name} (${props.actor.id})`,
                `主体: ${props.actor.display_name} (${props.actor.id})`,
              )
            : L(`Actor: ${props.actor?.id ?? ""}`, `主体: ${props.actor?.id ?? ""}`)
        }
      />
    </If>
  );
}

/** Neutral workspace attribution pill for cross-workspace triage views. */
export function WorkspaceBadge(props: {
  name?: string | null;
  maxWidth?: number;
  testID?: string;
}) {
  return (
    <If when={Boolean(props.name?.trim())}>
      <Badge
        testID={props.testID}
        size="sm"
        variant="neutral"
        maxWidth={props.maxWidth ?? 150}
        label={props.name!.trim()}
        tooltip={props.name!.trim()}
      />
    </If>
  );
}

/** Informational external Actor attribution badge (`MCP · alice`, `A2A · partner`, `Webhook`, or `Actor: name`). */
export function ExternalActorBadge(props: {
  actor?: Actor | null;
  originKind?: string | null;
  source?: string | null;
  maxWidth?: number;
  testID?: string;
}) {
  const label = () => formatExternalActorLabel(props.actor, props.originKind, props.source);
  const tip = () => {
    const a = props.actor;
    if (!a) return undefined;
    const base = a.display_name?.trim() ? `${a.display_name.trim()} (${a.id})` : a.id;
    const kind = props.originKind?.trim() || props.source?.trim();
    return kind ? `${kind.toUpperCase()} · ${base}` : base;
  };
  return (
    <If when={Boolean(label())}>
      <Badge
        testID={props.testID}
        size="sm"
        variant="info"
        maxWidth={props.maxWidth ?? 180}
        label={label()}
        tooltip={tip()}
      />
    </If>
  );
}

export function SqlRejectedCallout(props: {
  rejected: ParsedSqlRejected;
  sql?: string;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID ?? "sql-rejected-callout"}
      style={{
        gap: 8,
        padding: 10,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: alpha(colors.danger, 0.35),
        backgroundColor: tints.danger,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
        <Icon name="shield" size={14} tint={colors.danger} />
        <Badge size="sm" variant="danger" label={L("SQL Rejected", "SQL 已拦截")} />
        <View testID="sql-rejected-rule-badge">
          <Badge size="sm" variant="warn" label={props.rejected.rule} />
        </View>
        <Each of={props.rejected.identifiers} key={(id) => id}>
          {(ident) => (
            <View testID={`sql-rejected-ident-${ident().replace(/[^a-zA-Z0-9_.-]/g, "_")}`}>
              <Badge size="sm" variant="danger" label={ident()} />
            </View>
          )}
        </Each>
      </View>

      <Text style={{ fontSize: 12.5, color: colors.danger, fontWeight: "500" }}>
        {props.rejected.detail}
      </Text>

      <If when={Boolean(props.rejected.allowedTables)}>
        <Text style={{ fontSize: 11.5, fontFamily: mono, color: colors.muted }}>
          {L(
            `Allowed tables: ${props.rejected.allowedTables!}`,
            `允许的表: ${props.rejected.allowedTables!}`,
          )}
        </Text>
      </If>

      <If when={Boolean(props.sql)}>
        <CodeBlock text={props.sql!} />
      </If>
    </View>
  );
}

export function SqlExecutionCard(props: { call: ToolCallTrace }) {
  const parsedOut = () => safeParseJsonObject(props.call.output_summary);

  const connectionName = () => {
    const srcConn = props.call.sources?.find((s) => s.connection)?.connection;
    if (srcConn) return srcConn;
    const dotIdx = props.call.tool_name.indexOf(".");
    if (dotIdx > 0) return props.call.tool_name.slice(0, dotIdx);
    return L("sql", "数据库");
  };

  const executedSql = (): string | undefined => {
    if (props.call.executed_sql?.trim()) return props.call.executed_sql.trim();
    const outSql = parsedOut()?.executed_sql;
    if (typeof outSql === "string" && outSql.trim()) return outSql.trim();
    const srcStmt = props.call.sources?.find((s) => s.statement)?.statement;
    if (srcStmt?.trim()) return srcStmt.trim();
    const argsObj = props.call.arguments as Record<string, unknown> | undefined;
    const argSql = argsObj?.sql;
    if (typeof argSql === "string" && argSql.trim()) return argSql.trim();
    return undefined;
  };

  const rowCount = (): number | undefined => {
    if (typeof props.call.row_count === "number") return props.call.row_count;
    const outCount = parsedOut()?.row_count;
    if (typeof outCount === "number") return outCount;
    const srcCount = props.call.sources?.find((s) => typeof s.row_count === "number")?.row_count;
    if (typeof srcCount === "number") return srcCount;
    return undefined;
  };

  const limitApplied = (): boolean => {
    if (typeof props.call.limit_applied === "boolean") return props.call.limit_applied;
    const outLim = parsedOut()?.limit_applied;
    if (typeof outLim === "boolean") return outLim;
    const srcLim = props.call.sources?.find((s) => typeof s.limit_applied === "boolean")?.limit_applied;
    return Boolean(srcLim);
  };

  const previewRows = (): Record<string, unknown>[] => {
    if (Array.isArray(props.call.result_preview)) {
      return props.call.result_preview;
    }
    const outRows = parsedOut()?.rows;
    if (Array.isArray(outRows)) {
      return outRows.filter(
        (r): r is Record<string, unknown> => Boolean(r) && typeof r === "object" && !Array.isArray(r),
      );
    }
    return [];
  };

  const tableColumns = (): UiDataTableColumn[] => {
    const rows = previewRows();
    const outCols = parsedOut()?.columns;
    const specs: Array<{ name: string; type?: string }> = [];
    const seen = new Set<string>();

    if (Array.isArray(outCols)) {
      for (const col of outCols) {
        if (col && typeof col === "object" && typeof (col as { name?: unknown }).name === "string") {
          const name = (col as { name: string }).name;
          if (!seen.has(name)) {
            seen.add(name);
            specs.push({ name, type: typeof (col as { type?: unknown }).type === "string" ? (col as { type: string }).type : undefined });
          }
        }
      }
    }
    for (const r of rows) {
      for (const key of Object.keys(r)) {
        if (!seen.has(key)) {
          seen.add(key);
          specs.push({ name: key });
        }
      }
    }
    return specs.map((spec) => ({
      key: spec.name,
      title: spec.name,
      minWidth: 96,
      grow: 1,
      numeric: inferNumericType(spec.type, rows, spec.name),
    }));
  };

  const formattedRows = (): Record<string, string>[] => {
    const cols = tableColumns();
    return previewRows().map((row) => {
      const out: Record<string, string> = {};
      for (const col of cols) {
        out[col.key] = formatSqlCellValue(row[col.key]);
      }
      return out;
    });
  };

  const rejected = () => parseSqlRejectedError(props.call.output_summary);

  return (
    <View
      testID={`sql-exec-card-${props.call.call_id}`}
      style={{
        gap: 8,
        padding: 10,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: rejected() ? alpha(colors.danger, 0.35) : cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
        <Icon name="server" size={14} tint={colors.info} />
        <Text style={{ fontFamily: mono, fontSize: 12.5, fontWeight: "600", color: colors.text }}>
          {props.call.tool_name}
        </Text>
        <Badge size="sm" variant="neutral" label={connectionName()} />
        <If when={rowCount() !== undefined}>
          <View testID={`sql-row-count-${props.call.call_id}`}>
            <Badge
              size="sm"
              variant="info"
              label={L(`${rowCount()!} rows`, `${rowCount()!} 行`)}
            />
          </View>
        </If>
        <If when={limitApplied()}>
          <View testID={`sql-limit-applied-${props.call.call_id}`}>
            <Badge
              size="sm"
              variant="warn"
              label={L("LIMIT applied", "已自动限制行数")}
            />
          </View>
        </If>
        <View style={{ flex: 1 }} />
        <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
          {formatDuration(props.call.latency_ms)}
        </Text>
      </View>

      <If
        when={!rejected()}
        else={
          <SqlRejectedCallout
            rejected={rejected()!}
            sql={executedSql()}
            testID={`sql-rejected-card-${props.call.call_id}`}
          />
        }
      >
        <View style={{ gap: 8 }}>
          <If when={Boolean(executedSql())}>
            <CodeBlock text={executedSql()!} />
          </If>

          <If
            when={tableColumns().length > 0}
            else={
              <If when={Boolean(props.call.output_summary)}>
                <CodeBlock text={props.call.output_summary!} />
              </If>
            }
          >
            <DataTable
              testID={`sql-result-table-${props.call.call_id}`}
              columns={tableColumns()}
              data={formattedRows()}
              rowCount={formattedRows().length}
              stripe
              emptyTitle={L("0 rows returned", "查询返回 0 行")}
              emptyDescription={L(
                "The SQL statement succeeded with an empty result set.",
                "SQL 查询执行成功，未返回任何数据行。",
              )}
            />
          </If>
        </View>
      </If>
    </View>
  );
}
