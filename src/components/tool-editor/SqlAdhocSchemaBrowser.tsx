import { signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type {
  AdhocColumnEntry,
  AdhocTableConfig,
  IntrospectedTable,
  SqlAdhocConfig,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Checkbox,
  colors,
  corner,
  Input,
  tints,
  ToggleChip,
} from "../../ui";
import {
  cloneSqlAdhocConfig,
  extractAdhocColumnName,
  mergeIntrospectedAndAdhocTables,
} from "./connectionHelpers";

function getSelectedColumnSet(
  tableCfg: AdhocTableConfig | undefined,
  knownCols: string[],
): Set<string> {
  if (!tableCfg) return new Set();
  if (tableCfg.columns === "*" || tableCfg.columns === undefined || !Array.isArray(tableCfg.columns)) {
    return new Set(knownCols);
  }
  return new Set(tableCfg.columns.map(extractAdhocColumnName));
}

function buildColumnEntries(
  names: string[],
  prevEntries: AdhocTableConfig["columns"] | undefined,
): AdhocColumnEntry[] {
  const prevByName = new Map<string, AdhocColumnEntry>();
  if (Array.isArray(prevEntries)) {
    for (const entry of prevEntries) {
      prevByName.set(extractAdhocColumnName(entry), entry);
    }
  }
  return names.map((name) => prevByName.get(name) ?? name);
}

export function SqlAdhocSchemaBrowser(props: {
  adhoc: SqlAdhocConfig;
  introspectedTables: IntrospectedTable[];
  dialect?: string | null;
  introspecting: boolean;
  introspectError?: string | null;
  onIntrospect: () => void;
  onChange: (next: SqlAdhocConfig) => void;
}) {
  const newTableName = signal("");
  const newColInputs = signal<Record<string, string>>({});

  const mergedTables = () => mergeIntrospectedAndAdhocTables(props.introspectedTables, props.adhoc);

  const updateTableEntry = (tableName: string, nextCfg: AdhocTableConfig | null) => {
    const draft = cloneSqlAdhocConfig(props.adhoc);
    const tables = { ...(draft.tables ?? {}) };
    if (!nextCfg) {
      delete tables[tableName];
    } else {
      tables[tableName] = nextCfg;
    }
    props.onChange({
      enabled: draft.enabled,
      tables,
    });
  };

  const toggleTable = (tbl: IntrospectedTable, nextChecked: boolean) => {
    const prevCfg = props.adhoc.tables?.[tbl.name];
    if (!nextChecked) {
      updateTableEntry(tbl.name, null);
      return;
    }
    const knownNames = tbl.columns.map((c) => c.name);
    updateTableEntry(tbl.name, {
      ...(prevCfg?.description ? { description: prevCfg.description } : {}),
      columns: knownNames.length > 0 ? buildColumnEntries(knownNames, prevCfg?.columns) : "*",
    });
  };

  const toggleWildcard = (tbl: IntrospectedTable, nextWildcard: boolean) => {
    const prevCfg = props.adhoc.tables?.[tbl.name];
    const knownNames = tbl.columns.map((c) => c.name);
    if (nextWildcard) {
      updateTableEntry(tbl.name, {
        ...(prevCfg?.description ? { description: prevCfg.description } : {}),
        columns: "*",
      });
    } else if (knownNames.length > 0) {
      updateTableEntry(tbl.name, {
        ...(prevCfg?.description ? { description: prevCfg.description } : {}),
        columns: buildColumnEntries(knownNames, prevCfg?.columns),
      });
    }
  };

  const toggleColumn = (tbl: IntrospectedTable, colName: string, nextChecked: boolean) => {
    const prevCfg = props.adhoc.tables?.[tbl.name];
    const knownNames = tbl.columns.map((c) => c.name);

    if (!prevCfg) {
      if (!nextChecked) return;
      updateTableEntry(tbl.name, { columns: [colName] });
      return;
    }

    const baseNames = Array.isArray(prevCfg.columns)
      ? prevCfg.columns.map(extractAdhocColumnName)
      : knownNames;

    const nextSet = new Set(baseNames);
    if (nextChecked) {
      nextSet.add(colName);
    } else {
      nextSet.delete(colName);
    }

    const ordered = [
      ...knownNames.filter((n) => nextSet.has(n)),
      ...Array.from(nextSet).filter((n) => !knownNames.includes(n)),
    ];

    if (ordered.length === 0) {
      updateTableEntry(tbl.name, null);
      return;
    }

    updateTableEntry(tbl.name, {
      ...(prevCfg.description ? { description: prevCfg.description } : {}),
      columns: buildColumnEntries(ordered, prevCfg.columns),
    });
  };

  const handleAddManualTable = () => {
    const trimmed = newTableName().trim();
    if (!trimmed) return;
    if (!props.adhoc.tables?.[trimmed]) {
      updateTableEntry(trimmed, { columns: "*" });
    }
    newTableName.set("");
  };

  const handleAddManualColumn = (tbl: IntrospectedTable) => {
    const raw = (newColInputs()[tbl.name] ?? "").trim();
    if (!raw) return;
    const prevCfg = props.adhoc.tables?.[tbl.name];
    const existing = Array.isArray(prevCfg?.columns)
      ? prevCfg.columns.map(extractAdhocColumnName)
      : [];
    const parts = raw
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const merged = Array.from(new Set([...existing, ...parts]));
    if (merged.length > 0) {
      updateTableEntry(tbl.name, {
        ...(prevCfg?.description ? { description: prevCfg.description } : {}),
        columns: buildColumnEntries(merged, prevCfg?.columns),
      });
    }
    newColInputs.update((prev) => ({ ...prev, [tbl.name]: "" }));
  };

  const selectedTableCount = () =>
    Object.keys(props.adhoc.tables ?? {}).filter((k) => k.trim().length > 0).length;

  return (
    <View
      testID="conn-adhoc-schema-browser"
      style={{
        gap: 10,
        padding: 12,
        borderRadius: corner.field + 2,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap", flex: 1 }}>
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
            {L("Schema Browser", "库表结构白名单")}
          </Text>
          <Badge
            size="sm"
            variant={selectedTableCount() > 0 ? "info" : "warn"}
            label={L(
              `${selectedTableCount()} table(s) enabled`,
              `已启用 ${selectedTableCount()} 张表`,
            )}
          />
          <If when={Boolean(props.dialect)}>
            <Badge size="sm" variant="neutral" label={props.dialect!} />
          </If>
        </View>
        <Button
          testID="conn-adhoc-introspect-btn"
          size="sm"
          variant="secondary"
          icon="refresh"
          loading={props.introspecting}
          label={L("Fetch schema", "拉取库表结构")}
          onPress={props.onIntrospect}
        />
      </View>

      <View
        style={{
          padding: 8,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: alpha(colors.info, 0.35),
          backgroundColor: tints.info,
        }}
      >
        <Text testID="conn-adhoc-invisible-note" style={{ fontSize: 12, color: colors.muted }}>
          {L(
            "Unlisted columns are invisible to LLM describe and query calls. Select tables and columns below.",
            "未勾选列完全不可见：未列入白名单的表和列对 LLM 的 describe 与 query 均完全隐藏。",
          )}
        </Text>
      </View>

      <If when={Boolean(props.introspectError)}>
        <View
          testID="conn-adhoc-introspect-error"
          style={{
            padding: 9,
            borderRadius: corner.field,
            borderWidth: 1,
            borderColor: alpha(colors.danger, 0.35),
            backgroundColor: tints.danger,
          }}
        >
          <Text style={{ fontSize: 12, color: colors.danger }}>{props.introspectError!}</Text>
        </View>
      </If>

      <If when={mergedTables().length === 0}>
        <Text style={{ fontSize: 12.5, color: colors.muted }}>
          {L(
            "No tables loaded yet. Click \"Fetch schema\" to inspect the live database, or add a table manually below.",
            "尚未加载库表结构。点击「拉取库表结构」自动识别表和列，或在下方手动添加表名。",
          )}
        </Text>
      </If>

      <Each of={mergedTables()} key={(tbl) => tbl.name}>
        {(tbl) => {
          const tableCfg = () => props.adhoc.tables?.[tbl().name];
          const knownNames = () => tbl().columns.map((c) => c.name);
          const selectedSet = () => getSelectedColumnSet(tableCfg(), knownNames());
          const isWildcard = () => tableCfg()?.columns === "*";
          const tableChecked = () => {
            const cfg = tableCfg();
            if (!cfg) return false;
            const cols = knownNames();
            if (cols.length === 0 || cfg.columns === "*") return true;
            return cols.every((c) => selectedSet().has(c));
          };
          const tableIndeterminate = () => {
            const cfg = tableCfg();
            if (!cfg || tableChecked()) return false;
            const cols = knownNames();
            return cols.some((c) => selectedSet().has(c));
          };
          const countLabel = () => {
            const cfg = tableCfg();
            if (!cfg) return L("Hidden", "未开放");
            if (cfg.columns === "*") return L("All columns (*)", "全部列 (*)");
            const total = knownNames().length;
            const sel = Array.isArray(cfg.columns) ? cfg.columns.length : 0;
            return total > 0 ? `${sel}/${total}` : `${sel}`;
          };

          return (
            <View
              testID={`conn-adhoc-table-card-${tbl().name}`}
              style={{
                gap: 8,
                padding: 10,
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: tableCfg() ? alpha(colors.accent, 0.4) : cardEdge(),
                backgroundColor: tableCfg() ? tints.accent : alpha(colors.text, 0.015),
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Checkbox
                    testID={`conn-adhoc-table-${tbl().name}`}
                    checked={tableChecked()}
                    indeterminate={tableIndeterminate()}
                    label={tbl().name}
                    onCheckedChange={(checked) => toggleTable(tbl(), checked)}
                  />
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                  <Badge
                    size="sm"
                    variant={tableCfg() ? "accent" : "neutral"}
                    label={countLabel()}
                  />
                  <If when={Boolean(tableCfg())}>
                    <ToggleChip
                      testID={`conn-adhoc-table-wildcard-${tbl().name}`}
                      size="xs"
                      monospace
                      tone="info"
                      pressed={isWildcard()}
                      label="*"
                      accessibilityLabel={L("Allow all columns (*)", "允许全部列 (*)")}
                      onChange={(pressed) => toggleWildcard(tbl(), pressed)}
                    />
                  </If>
                </View>
              </View>

              <If when={tbl().columns.length > 0}>
                <View style={{ paddingLeft: 24, gap: 6 }}>
                  <Each of={tbl().columns} key={(c) => `${tbl().name}.${c.name}`}>
                    {(col) => {
                      const colChecked = () => {
                        const cfg = tableCfg();
                        if (!cfg) return false;
                        return cfg.columns === "*" || selectedSet().has(col().name);
                      };
                      const colLabel = () =>
                        col().type
                          ? `${col().name} (${col().type})`
                          : col().missing
                            ? `${col().name} (${L("not in DB", "库中未见")})`
                            : col().name;
                      return (
                        <Checkbox
                          testID={`conn-adhoc-col-${tbl().name}-${col().name}`}
                          size="sm"
                          checked={colChecked()}
                          label={colLabel()}
                          description={col().description ?? undefined}
                          onCheckedChange={(checked) => toggleColumn(tbl(), col().name, checked)}
                        />
                      );
                    }}
                  </Each>
                </View>
              </If>

              <If when={Boolean(tableCfg()) && tbl().columns.length === 0}>
                <View style={{ paddingLeft: 24, flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <View style={{ flex: 1 }}>
                    <Input
                      testID={`conn-adhoc-add-col-input-${tbl().name}`}
                      value={newColInputs()[tbl().name] ?? ""}
                      placeholder={L("Add columns manually (e.g. id, total_cents)", "手动添加列名（如 id, total_cents）")}
                      onChange={(val) =>
                        newColInputs.update((prev) => ({ ...prev, [tbl().name]: val }))
                      }
                    />
                  </View>
                  <Button
                    testID={`conn-adhoc-add-col-btn-${tbl().name}`}
                    size="sm"
                    variant="outline"
                    icon="plus"
                    label={L("Columns", "添加列")}
                    onPress={() => handleAddManualColumn(tbl())}
                  />
                </View>
              </If>
            </View>
          );
        }}
      </Each>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <View style={{ flex: 1 }}>
          <Input
            testID="conn-adhoc-add-table-input"
            value={newTableName()}
            placeholder={L("Add table manually (e.g. orders)", "手动输入表名（如 orders）")}
            onChange={(v) => newTableName.set(v)}
          />
        </View>
        <Button
          testID="conn-adhoc-add-table-btn"
          size="sm"
          variant="outline"
          icon="plus"
          label={L("Add table", "添加表")}
          onPress={handleAddManualTable}
        />
      </View>
    </View>
  );
}
