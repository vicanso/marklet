import { signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type {
  ConnectionConfig,
  ConnectionConfigDiagnostic,
  ConnectionTestResult,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  Column,
  corner,
  IconButton,
  mono,
  SettingsGroup,
  SettingsItem,
  tints,
} from "../../ui";
import { formatConnectionKindLabel } from "../../components/tool-editor/connectionHelpers";
import { KnowledgeConnectionPanel } from "../../components/tool-editor/KnowledgeConnectionPanel";

export function ConnectionsListView(props: {
  connections: ConnectionConfig[];
  diagnostics: ConnectionConfigDiagnostic[];
  testingName: string | null;
  testResults: Record<string, ConnectionTestResult>;
  onAddConnection: () => void;
  onEditConnection: (conn: ConnectionConfig) => void;
  onDeleteConnection: (name: string) => void;
  onTestConnection: (name: string) => void;
}) {
  const store = useWorkbenchStore();
  const collapsedKb = signal<Record<string, boolean>>({});

  const connectionSummary = (conn: ConnectionConfig) => {
    if (conn.description?.trim()) return conn.description.trim();
    if (conn.kind === "http") return conn.base_url ?? "";
    if (conn.kind === "sql") return `${conn.driver ?? "sql"} · ${conn.url ?? ""}`;
    if (conn.kind === "files") return conn.root ?? "";
    if (conn.kind === "knowledge") {
      const paths = (conn.sources ?? []).map((s) => s.path).filter(Boolean).join(", ");
      return conn.embedding_model ? `${paths} · ${conn.embedding_model}` : paths;
    }
    return "";
  };

  return (
    <Column max={780}>
      <If when={props.diagnostics.length > 0}>
        <View style={{ gap: 6 }}>
          <Each of={props.diagnostics} key={(d, i) => `${i}:${d.code}:${d.connection ?? ""}`}>
            {(diag) => (
              <View
                testID={`conn-diag-${diag().code}`}
                style={{
                  padding: 10,
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor:
                    diag().severity === "error" ? tints.danger : tints.warn,
                  gap: 2,
                }}
              >
                <Text style={{ fontFamily: mono, fontSize: 11.5, fontWeight: "600", color: colors.text }}>
                  {diag().connection ? `${diag().connection} · ${diag().code}` : diag().code}
                </Text>
                <Text style={{ fontSize: 12.5, color: colors.text }}>{diag().message}</Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <SettingsGroup
        testID="connections-list-group"
        title={L("Connections", "外部连接")}
        hint={L(
          "Declared HTTP APIs, SQL databases, file roots, and Knowledge Bases in config/connections.yaml.",
          "在 config/connections.yaml 中声明的 HTTP API、SQL 数据库、文件目录与知识库连接。",
        )}
      >
        <>
          <If when={props.connections.length === 0}>
            <SettingsItem first>
              <View
                testID="connections-empty-state"
                style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}
              >
                <Text style={{ fontSize: 13.5, color: colors.faint, flex: 1 }}>
                  {L(
                    "No connections configured yet. Add an HTTP API, SQL database, Files directory, or Knowledge Base.",
                    "暂未配置任何外部连接，可新建 HTTP API、SQL 数据库、文件目录或知识库连接。",
                  )}
                </Text>
                <Button
                  size="sm"
                  variant="secondary"
                  icon="plus"
                  label={L("New connection", "新建连接")}
                  testID="connections-empty-add-btn"
                  onPress={props.onAddConnection}
                />
              </View>
            </SettingsItem>
          </If>

          <Each of={props.connections} key={(c) => c.name}>
            {(conn, idx) => {
              const latestTest = () => props.testResults[conn().name];
              const kbStatus = () => store.catalog.getKnowledgeIndexStatusFor(conn().name);
              const kbExpanded = () =>
                conn().kind === "knowledge" && collapsedKb()[conn().name] !== true;
              const toggleKbInspector = () => {
                const name = conn().name;
                collapsedKb.update((prev) => ({
                  ...prev,
                  [name]: prev[name] !== true,
                }));
              };
              return (
                <SettingsItem first={idx() === 0}>
                  <View style={{ gap: 6 }}>
                    <View
                      testID={`conn-row-${conn().name}`}
                      style={{ flexDirection: "row", alignItems: "center", gap: 8 }}
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                          <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "500", color: colors.text }}>
                            {conn().name}
                          </Text>
                          <Badge
                            size="sm"
                            variant="neutral"
                            label={formatConnectionKindLabel(conn().kind)}
                          />
                          <Badge
                            size="sm"
                            variant={conn().access === "read_write" ? "warn" : "neutral"}
                            label={conn().access === "read_write" ? L("read_write", "读写") : L("read", "只读")}
                          />
                          <If when={conn().access === "read_write" && conn().require_approval_writes !== false}>
                            <Badge size="sm" variant="info" label={L("Approval on writes", "写入需审批")} />
                          </If>
                          <If when={conn().kind === "sql" && Boolean(conn().adhoc?.enabled)}>
                            <Badge size="sm" variant="accent" label={L("Ad-hoc SQL", "临时 SQL")} />
                          </If>
                          <If when={conn().kind === "knowledge" && Boolean(kbStatus())}>
                            <Badge
                              size="sm"
                              variant="accent"
                              label={L(
                                `${kbStatus()!.doc_count} docs · ${kbStatus()!.chunk_count} chunks`,
                                `${kbStatus()!.doc_count} 文档 · ${kbStatus()!.chunk_count} 分块`,
                              )}
                            />
                          </If>
                        </View>
                        <If when={Boolean(connectionSummary(conn()))}>
                          <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
                            {connectionSummary(conn())}
                          </Text>
                        </If>
                      </View>

                      <View style={{ flexDirection: "row", alignItems: "center", gap: 4, flexShrink: 0 }}>
                        <If when={conn().kind === "knowledge"}>
                          <Button
                            size="sm"
                            variant="outline"
                            icon="search"
                            label={kbExpanded() ? L("Hide KB", "收起知识库") : L("Inspect KB", "查看知识库")}
                            expanded={kbExpanded()}
                            testID={`kb-inspect-toggle-${conn().name}`}
                            onPress={toggleKbInspector}
                          />
                        </If>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="play"
                          label={L("Test", "测试")}
                          loading={props.testingName === conn().name}
                          testID={`test-conn-${conn().name}`}
                          onPress={() => props.onTestConnection(conn().name)}
                        />
                        <IconButton
                          icon="edit"
                          label={L("Edit connection", "编辑连接")}
                          size="sm"
                          testID={`edit-conn-${conn().name}`}
                          onPress={() => props.onEditConnection(conn())}
                        />
                        <IconButton
                          icon="trash"
                          label={L("Delete connection", "删除连接")}
                          size="sm"
                          testID={`delete-conn-${conn().name}`}
                          onPress={() => props.onDeleteConnection(conn().name)}
                        />
                      </View>
                    </View>

                    <Collapsible
                      open={kbExpanded()}
                      content={
                        <KnowledgeConnectionPanel
                          connection={conn()}
                          status={kbStatus()}
                          testIdPrefix={`kb-${conn().name}`}
                        />
                      }
                    />

                    <If when={Boolean(latestTest())}>
                      <View
                        testID={`conn-row-test-${conn().name}`}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 8,
                          paddingHorizontal: 8,
                          paddingVertical: 5,
                          borderRadius: corner.icon,
                          backgroundColor: alpha(colors.text, 0.03),
                        }}
                      >
                        <Badge
                          size="sm"
                          variant={latestTest()!.ok ? "info" : "danger"}
                          label={latestTest()!.ok ? L("Connected", "连通") : L("Failed", "失败")}
                        />
                        <Text style={{ fontSize: 12, color: colors.muted, flex: 1 }}>
                          {latestTest()!.message ||
                            (latestTest()!.status ? `HTTP ${latestTest()!.status}` : L("OK", "正常"))}
                        </Text>
                        <If when={latestTest()!.latency_ms !== undefined}>
                          <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                            {`${latestTest()!.latency_ms}ms`}
                          </Text>
                        </If>
                      </View>
                    </If>
                  </View>
                </SettingsItem>
              );
            }}
          </Each>
        </>
      </SettingsGroup>
    </Column>
  );
}
