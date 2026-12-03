import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { ConnectionConfig } from "../../store/types";
import { alpha, Badge, cardEdge, Checkbox, colors, corner, mono } from "../../ui";

export interface DataQaWizardSectionProps {
  sqlConnections: ConnectionConfig[];
  knowledgeConnections: ConnectionConfig[];
  selectedSqlConnections: string[];
  selectedTablesByConn: Record<string, string[]>;
  selectedKnowledgeConnections: string[];
  onToggleSqlConnection: (connName: string, checked: boolean) => void;
  onToggleSqlTable: (connName: string, tableName: string, checked: boolean) => void;
  onToggleKnowledgeConnection: (connName: string, checked: boolean) => void;
}

export function DataQaWizardSection(props: DataQaWizardSectionProps) {
  const generatedToolList = () => {
    const tools: string[] = ["builtin.now"];
    for (const connName of props.selectedSqlConnections) {
      tools.push(`${connName}.describe`, `${connName}.query`);
    }
    if (props.selectedSqlConnections.length > 0) {
      tools.push("builtin.render_table");
    }
    for (const kbName of props.selectedKnowledgeConnections) {
      tools.push(`${kbName}.search`);
    }
    return tools;
  };

  return (
    <View
      testID="data-qa-wizard-section"
      style={{
        gap: 12,
        padding: 12,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.025),
      }}
    >
      <View style={{ gap: 2 }}>
        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
          {L("Data Q&A Sources", "选择答疑数据源")}
        </Text>
        <Text style={{ fontSize: 12, color: colors.muted }}>
          {L(
            "Pick SQL connections & allowed tables and/or Knowledge Bases. Generates citations: required, allowed_actors, and meta.empty fallback.",
            "选择 SQL 连接及允许的数据表，和/或知识库连接；自动生成含 citations: required、allowed_actors 与 meta.empty 兜底分支的可运行工作流。",
          )}
        </Text>
      </View>

      <View style={{ gap: 6 }}>
        <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
          {L("SQL Connections & Tables", "SQL 连接与数据表")}
        </Text>
        <If
          when={props.sqlConnections.length > 0}
          else={
            <Text style={{ fontSize: 12, color: colors.faint }}>
              {L(
                "No SQL connections in this workspace yet. Add one under Tools -> Connections.",
                "当前工作区暂无 SQL 连接，可前往「工具 -> 连接」添加。",
              )}
            </Text>
          }
        >
          <View style={{ gap: 8 }}>
            <Each of={props.sqlConnections} key={(c) => c.name}>
              {(conn) => {
                const isChecked = () => props.selectedSqlConnections.includes(conn().name);
                const tableNames = () => Object.keys(conn().adhoc?.tables ?? {}).sort();
                const selectedTables = () => props.selectedTablesByConn[conn().name] ?? [];
                return (
                  <View style={{ gap: 6 }}>
                    <Checkbox
                      testID={`wizard-sql-conn-${conn().name}`}
                      checked={isChecked()}
                      label={conn().name}
                      description={conn().description ?? conn().url ?? undefined}
                      onCheckedChange={(checked) =>
                        props.onToggleSqlConnection(conn().name, checked)
                      }
                    />
                    <If when={isChecked()}>
                      <View style={{ paddingLeft: 24, gap: 4 }}>
                        <If
                          when={tableNames().length > 0}
                          else={
                            <Text style={{ fontSize: 11.5, color: colors.faint }}>
                              {L(
                                "No Ad-hoc SQL tables allowlisted on this connection yet.",
                                "该连接暂未在临时 SQL 白名单中勾选数据表。",
                              )}
                            </Text>
                          }
                        >
                          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
                            <Each of={tableNames()} key={(t) => t}>
                              {(tableName) => (
                                <Checkbox
                                  size="sm"
                                  testID={`wizard-sql-table-${conn().name}-${tableName()}`}
                                  checked={selectedTables().includes(tableName())}
                                  label={tableName()}
                                  onCheckedChange={(checked) =>
                                    props.onToggleSqlTable(conn().name, tableName(), checked)
                                  }
                                />
                              )}
                            </Each>
                          </View>
                        </If>
                      </View>
                    </If>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>
      </View>

      <View style={{ gap: 6 }}>
        <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
          {L("Knowledge Bases", "知识库连接")}
        </Text>
        <If
          when={props.knowledgeConnections.length > 0}
          else={
            <Text style={{ fontSize: 12, color: colors.faint }}>
              {L(
                "No Knowledge Base connections in this workspace yet. Add one under Tools -> Connections.",
                "当前工作区暂无知识库连接，可前往「工具 -> 连接」添加。",
              )}
            </Text>
          }
        >
          <View style={{ gap: 6 }}>
            <Each of={props.knowledgeConnections} key={(k) => k.name}>
              {(kb) => (
                <Checkbox
                  testID={`wizard-kb-conn-${kb().name}`}
                  checked={props.selectedKnowledgeConnections.includes(kb().name)}
                  label={kb().name}
                  description={
                    kb().description?.trim() ||
                    (kb().sources ?? []).map((s) => s.path).filter(Boolean).join(", ") ||
                    undefined
                  }
                  onCheckedChange={(checked) =>
                    props.onToggleKnowledgeConnection(kb().name, checked)
                  }
                />
              )}
            </Each>
          </View>
        </If>
      </View>

      <View style={{ gap: 4 }}>
        <Text style={{ fontSize: 11.5, color: colors.faint }}>
          {L("Generated workflow tools & safeguards:", "将生成的工具与安全防护：")}
        </Text>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
          <Each of={generatedToolList()} key={(t) => t}>
            {(toolName) => (
              <Badge size="sm" variant="neutral" label={toolName()} />
            )}
          </Each>
          <Badge
            size="sm"
            variant={
              props.selectedSqlConnections.length > 0 ||
              props.selectedKnowledgeConnections.length > 0
                ? "info"
                : "neutral"
            }
            label={
              props.selectedSqlConnections.length > 0 ||
              props.selectedKnowledgeConnections.length > 0
                ? "citations: required"
                : "citations: optional"
            }
          />
          <Badge size="sm" variant="accent" label="branch: meta.empty" />
          <Badge size="sm" variant="neutral" label="allowed_actors" />
        </View>
        <If
          when={
            props.selectedSqlConnections.length === 0 &&
            props.selectedKnowledgeConnections.length === 0
          }
        >
          <Text style={{ fontFamily: mono, fontSize: 11, color: colors.warn }}>
            {L(
              "Select at least one SQL connection or Knowledge Base for citations: required.",
              "请至少勾选一个 SQL 连接或知识库以启用 citations: required 校验。",
            )}
          </Text>
        </If>
      </View>
    </View>
  );
}
