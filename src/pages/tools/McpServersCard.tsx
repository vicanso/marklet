import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { McpServerStatus, UnifiedToolInfo } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  duration,
  fill,
  Icon,
  IconButton,
  Indicator,
  type IndicatorStatus,
  mono,
  SettingsGroup,
  SettingsItem,
  Spinner,
  Switch,
} from "../../ui";
import { extractSchemaFields, mcpServerNameOf } from "./ToolsRegistryView";

function mcpIndicator(state: string): IndicatorStatus {
  switch (state) {
    case "connected":
      return "online";
    case "connecting":
      return "running";
    case "error":
      return "error";
    default:
      return "idle";
  }
}

function buildServerToolsList(srv: McpServerStatus, allTools: UnifiedToolInfo[]): UnifiedToolInfo[] {
  const discovered = allTools.filter((t) => mcpServerNameOf(t.source) === srv.name);
  const seen = new Set(discovered.map((t) => t.name));
  const fallback: UnifiedToolInfo[] = srv.tools
    .filter((qualifiedName) => !seen.has(qualifiedName))
    .map((qualifiedName) => ({
      name: qualifiedName,
      source: { mcp: { server: srv.name } },
      description: "",
      parameters: {},
      require_approval: false,
      timeout_ms: 15000,
      max_output_chars: 32000,
    }));
  return [...discovered, ...fallback];
}

export function McpServersCard(props: {
  mcpServers: McpServerStatus[];
  tools: UnifiedToolInfo[];
  expandedMcpName: string | null;
  reconnecting: string | null;
  togglingApproval: string | null;
  onToggleMcp: (name: string) => void;
  onEditMcp: (name: string) => void;
  onDeleteMcp: (name: string) => void;
  onReconnectMcp: (name: string) => void;
  onToggleMcpApproval: (serverName: string, toolName: string, checked: boolean) => void;
  onInspectMcpTool: (toolName: string) => void;
}) {
  return (
    <SettingsGroup
      title={L("MCP servers", "MCP 服务")}
      hint={L(
        "Persistent stdio / streamable HTTP connections shared by every run. Click a server to view its tools.",
        "所有工作流运行共享的持久化 stdio / streamable HTTP 长连接，点击服务行可展开查看其全部工具。",
      )}
    >
      <>
        <If when={props.mcpServers.length === 0}>
          <SettingsItem first>
            <Text style={{ fontSize: 13.5, color: colors.faint }}>
              {L("No MCP servers declared in config/tools.yaml", "config/tools.yaml 中尚未声明 MCP 服务")}
            </Text>
          </SettingsItem>
        </If>
        <Each of={props.mcpServers} key={(s) => s.name}>
          {(srv, idx) => {
            const expanded = () => props.expandedMcpName === srv().name;
            const serverTools = () => buildServerToolsList(srv(), props.tools);
            return (
              <SettingsItem first={idx() === 0}>
                <View style={{ gap: 6 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <View
                      role="button"
                      testID={`mcp-row-${srv().name}`}
                      accessibilityLabel={L(
                        `${srv().name}, ${srv().tools.length} tools`,
                        `${srv().name}，${srv().tools.length} 个工具`,
                      )}
                      onPress={() => props.onToggleMcp(srv().name)}
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                      style={{
                        flex: 1,
                        minWidth: 0,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        paddingHorizontal: 4,
                        paddingVertical: 3,
                        borderRadius: corner.icon,
                        borderCurve: "continuous",
                        transitionProperty: "background-color",
                        transitionDuration: duration.quick,
                      }}
                    >
                      <Icon
                        name={expanded() ? "chevron-down" : "chevron"}
                        size={14}
                        tint={colors.faint}
                      />
                      <Indicator status={mcpIndicator(srv().state)} />
                      <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                        {srv().name}
                      </Text>
                      <Badge size="sm" label={srv().transport} variant="neutral" />
                      <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {srv().state === "connecting"
                          ? L("Connecting…", "连接中…")
                          : L(`${srv().tools.length} tools`, `${srv().tools.length} 个工具`)}
                      </Text>
                    </View>
                    <IconButton
                      icon="edit"
                      label={L("Edit MCP", "编辑服务")}
                      size="sm"
                      testID={`edit-mcp-${srv().name}`}
                      onPress={() => props.onEditMcp(srv().name)}
                    />
                    <IconButton
                      icon="trash"
                      label={L("Remove MCP", "移除服务")}
                      size="sm"
                      testID={`delete-mcp-${srv().name}`}
                      onPress={() => props.onDeleteMcp(srv().name)}
                    />
                    <If
                      when={props.reconnecting !== srv().name}
                      else={<Spinner size={14} tint={colors.muted} />}
                    >
                      <IconButton
                        icon="refresh"
                        label={L("Reconnect", "重新连接")}
                        size="sm"
                        onPress={() => props.onReconnectMcp(srv().name)}
                      />
                    </If>
                  </View>
                  <If when={Boolean(srv().last_error)}>
                    <Text style={{ fontSize: 12.5, color: colors.danger }}>
                      {srv().last_error!}
                    </Text>
                  </If>

                  <If when={expanded()}>
                    <View
                      testID={`mcp-tools-panel-${srv().name}`}
                      style={{
                        marginTop: 4,
                        borderRadius: corner.field,
                        borderCurve: "continuous",
                        borderWidth: 1,
                        borderColor: cardEdge(),
                        backgroundColor: alpha(colors.text, 0.025),
                        overflow: "hidden",
                      }}
                    >
                      <If when={serverTools().length === 0}>
                        <View style={{ paddingHorizontal: 12, paddingVertical: 10 }}>
                          <Text style={{ fontSize: 12.5, color: colors.muted }}>
                            {srv().state === "error" || srv().state === "disconnected"
                              ? L(
                                  "Server is not connected — click Reconnect to discover tools.",
                                  "服务未连接成功，可点击右侧重连按钮拉取工具列表。",
                                )
                              : L("This MCP server exposed no tools.", "该 MCP 服务暂未暴露任何工具。")}
                          </Text>
                        </View>
                      </If>
                      <Each of={serverTools()} key={(t) => t.name}>
                        {(tool, tIdx) => {
                          const shortName = () =>
                            tool().name.startsWith(`${srv().name}.`)
                              ? tool().name.slice(srv().name.length + 1)
                              : tool().name;
                          const paramCount = () => extractSchemaFields(tool().parameters).length;
                          return (
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 10,
                                paddingHorizontal: 12,
                                paddingVertical: 8,
                                ...(tIdx() > 0
                                  ? { borderTopWidth: 1, borderTopColor: cardEdge() }
                                  : {}),
                              }}
                            >
                              <View
                                role="button"
                                testID={`mcp-tool-item-${tool().name}`}
                                accessibilityLabel={tool().name}
                                onPress={() => props.onInspectMcpTool(tool().name)}
                                hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                                style={{
                                  flex: 1,
                                  minWidth: 0,
                                  gap: 3,
                                  paddingHorizontal: 4,
                                  paddingVertical: 2,
                                  borderRadius: corner.icon,
                                  borderCurve: "continuous",
                                  transitionProperty: "background-color",
                                  transitionDuration: duration.quick,
                                }}
                              >
                                <View
                                  style={{
                                    flexDirection: "row",
                                    alignItems: "center",
                                    gap: 8,
                                    flexWrap: "wrap",
                                  }}
                                >
                                  <Text style={{ fontFamily: mono, fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                                    {shortName()}
                                  </Text>
                                  <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                                    {tool().name}
                                  </Text>
                                  <If when={paramCount() > 0}>
                                    <Text style={{ fontSize: 11.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                      {L(`${paramCount()} params`, `${paramCount()} 个参数`)}
                                    </Text>
                                  </If>
                                  <If when={tool().require_approval}>
                                    <Badge size="sm" variant="warn" label={L("Approval", "需审批")} />
                                  </If>
                                </View>
                                <If when={Boolean(tool().description)}>
                                  <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 2 }}>
                                    {tool().description}
                                  </Text>
                                </If>
                              </View>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
                                <Switch
                                  testID={`mcp-panel-approval-${tool().name}`}
                                  label={L(`Require approval for ${tool().name}`, `为 ${tool().name} 开启人工审批`)}
                                  checked={tool().require_approval}
                                  disabled={props.togglingApproval === tool().name}
                                  onChange={(checked) =>
                                    props.onToggleMcpApproval(srv().name, tool().name, checked)
                                  }
                                />
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  icon="play"
                                  label={L("Test", "调试")}
                                  testID={`mcp-inspect-tool-${tool().name}`}
                                  onPress={() => props.onInspectMcpTool(tool().name)}
                                />
                              </View>
                            </View>
                          );
                        }}
                      </Each>
                    </View>
                  </If>
                </View>
              </SettingsItem>
            );
          }}
        </Each>
      </>
    </SettingsGroup>
  );
}
