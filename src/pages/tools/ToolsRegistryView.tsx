import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { A2aPeerStatus, McpServerStatus, ToolTestResult, UnifiedToolInfo } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  colors,
  Column,
  corner,
  DisclosureButton,
  duration,
  fill,
  IconButton,
  mono,
  SearchField,
  Segmented,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../../ui";
import { A2aPeersCard } from "./A2aPeersCard";
import { McpServersCard } from "./McpServersCard";
import {
  a2aPeerNameOf,
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  isEditableToolSource,
  isSideEffectTool,
  mcpServerNameOf,
  parseFormArgs,
  sourceLabel,
  supportsSideEffectToggle,
  type ToolSchemaField,
} from "./toolRegistryUtils";
import type { ToolsRegistryFilter } from "./toolsPageActions";
import { ToolTestFormSection } from "./ToolTestFormSection";

export {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  isEditableToolSource,
  isSideEffectTool,
  mcpServerNameOf,
  parseFormArgs,
  sourceLabel,
  supportsSideEffectToggle,
  type ToolSchemaField,
};

function ToolRowEntry(props: {
  tool: UnifiedToolInfo;
  first: boolean;
  readOnlyGroup?: boolean;
  usedByWorkflows?: string[];
  selectedToolName: string | null;
  testInputMode: "form" | "json";
  showRawSchema: boolean;
  testFormValues: Record<string, string>;
  testArgsJson: string;
  testResult: ToolTestResult | null;
  testing: boolean;
  togglingApproval: string | null;
  onToggleTool: (name: string) => void;
  onToggleMcpApproval: (serverName: string, fullToolName: string, checked: boolean) => void;
  onToggleA2aApproval: (peerName: string, fullToolName: string, checked: boolean) => void;
  onEditTool: (toolName: string) => void;
  onDeleteTool: (toolName: string) => void;
  onSwitchTestInputMode: (mode: "form" | "json", schema: unknown) => void;
  onToggleRawSchema: () => void;
  onTestFormValueChange: (key: string, val: string) => void;
  onTestArgsJsonChange: (val: string) => void;
  onRunTest: (toolName: string, schema: unknown) => void;
}) {
  const editable = () => !props.readOnlyGroup && isEditableToolSource(props.tool.source);
  const mcpServer = () => mcpServerNameOf(props.tool.source);
  const a2aPeer = () => a2aPeerNameOf(props.tool.source);
  const schemaFields = () => extractSchemaFields(props.tool.parameters);
  const expanded = () => props.selectedToolName === props.tool.name;

  return (
    <SettingsItem first={props.first}>
      <View style={{ gap: 8 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <DisclosureButton
            expanded={expanded()}
            testID={`tool-row-${props.tool.name}`}
            accessibilityLabel={props.tool.name}
            onPress={() => props.onToggleTool(props.tool.name)}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
            style={{
              flex: 1,
              minWidth: 0,
              gap: 4,
              paddingHorizontal: 4,
              paddingVertical: 2,
              borderRadius: corner.icon,
              borderCurve: "continuous",
              transitionProperty: "background-color",
              transitionDuration: duration.quick,
            }}
          >
            <>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <If
                  when={Boolean(props.tool.display_name)}
                  else={
                    <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "500", color: colors.text }}>
                      {props.tool.name}
                    </Text>
                  }
                >
                  <>
                    <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                      {props.tool.display_name!}
                    </Text>
                    <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                      {props.tool.name}
                    </Text>
                  </>
                </If>
                <Badge size="sm" variant="neutral" label={sourceLabel(props.tool.source)} />
                <If when={(props.usedByWorkflows?.length ?? 0) > 0}>
                  <Badge
                    size="sm"
                    variant="info"
                    label={L(
                      `Used in ${props.usedByWorkflows?.length ?? 0}`,
                      `${props.usedByWorkflows?.length ?? 0} 个工作流使用`,
                    )}
                  />
                </If>
                <If when={isBuiltinToolSource(props.tool.source)}>
                  <Badge size="sm" variant="neutral" label={L("Read-only", "只读")} />
                </If>
                <If when={props.tool.require_approval}>
                  <Badge size="sm" variant="warn" label={L("Approval", "需审批")} />
                </If>
                <If when={props.tool.side_effect}>
                  <Badge
                    size="sm"
                    variant={props.tool.require_approval ? "neutral" : "warn"}
                    label={L("Side-effect", "有副作用")}
                    testID={`tool-side-effect-badge-${props.tool.name}`}
                  />
                </If>
              </View>
              <Text style={{ fontSize: 13, color: colors.muted, numberOfLines: 1 }}>
                {props.tool.description}
              </Text>
            </>
          </DisclosureButton>

          <If when={Boolean(mcpServer())}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0, paddingLeft: 4 }}>
              <Text style={{ fontSize: 12, color: colors.muted }}>
                {L("Approval", "需审批")}
              </Text>
              <Switch
                testID={`mcp-approval-switch-${props.tool.name}`}
                label={L(`Require approval for ${props.tool.name}`, `为 ${props.tool.name} 开启人工审批`)}
                checked={props.tool.require_approval}
                disabled={props.togglingApproval === props.tool.name}
                onChange={(checked) => props.onToggleMcpApproval(mcpServer()!, props.tool.name, checked)}
              />
            </View>
          </If>

          <If
            when={
              Boolean(a2aPeer()) &&
              !props.tool.name.endsWith(".send_task") &&
              !props.tool.name.endsWith(".get_task") &&
              !props.tool.name.endsWith(".cancel_task")
            }
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0, paddingLeft: 4 }}>
              <Text style={{ fontSize: 12, color: colors.muted }}>
                {L("Approval", "需审批")}
              </Text>
              <Switch
                testID={`a2a-tool-approval-switch-${props.tool.name}`}
                label={L(`Require approval for ${props.tool.name}`, `为 ${props.tool.name} 开启人工审批`)}
                checked={props.tool.require_approval}
                disabled={props.togglingApproval === props.tool.name}
                onChange={(checked) => props.onToggleA2aApproval(a2aPeer()!, props.tool.name, checked)}
              />
            </View>
          </If>

          <If when={editable()}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
              <IconButton
                icon="edit"
                label={L("Edit tool", "编辑工具")}
                size="sm"
                testID={`edit-tool-${props.tool.name}`}
                onPress={() => props.onEditTool(props.tool.name)}
              />
              <IconButton
                icon="trash"
                label={L("Delete tool", "删除工具")}
                size="sm"
                testID={`delete-tool-${props.tool.name}`}
                onPress={() => props.onDeleteTool(props.tool.name)}
              />
            </View>
          </If>
        </View>

        <If when={expanded()}>
          <ToolTestFormSection
            toolName={props.tool.name}
            parameters={props.tool.parameters}
            schemaFields={schemaFields()}
            testInputMode={props.testInputMode}
            showRawSchema={props.showRawSchema}
            testFormValues={props.testFormValues}
            testArgsJson={props.testArgsJson}
            testResult={props.testResult}
            testing={props.testing}
            onSwitchTestInputMode={props.onSwitchTestInputMode}
            onToggleRawSchema={props.onToggleRawSchema}
            onTestFormValueChange={props.onTestFormValueChange}
            onTestArgsJsonChange={props.onTestArgsJsonChange}
            onRunTest={props.onRunTest}
          />
        </If>
      </View>
    </SettingsItem>
  );
}

export function ToolsRegistryView(props: {
  allTools: UnifiedToolInfo[];
  builtinTools: UnifiedToolInfo[];
  filteredTools: UnifiedToolInfo[];
  allCount: number;
  builtinCount: number;
  customCount: number;
  connectionCount: number;
  mcpCount: number;
  a2aCount: number;
  mcpServers: McpServerStatus[];
  mcpUsedBy: Record<string, string[]>;
  expandedMcpName: string | null;
  reconnectingMcp: string | null;
  a2aPeers: A2aPeerStatus[];
  a2aUsedBy: Record<string, string[]>;
  expandedA2aPeerName: string | null;
  refreshingA2aPeer: string | null;
  toolUsedBy: Record<string, string[]>;
  toolSourceFilter: ToolsRegistryFilter;
  toolSearch: string;
  selectedToolName: string | null;
  testInputMode: "form" | "json";
  showRawSchema: boolean;
  testFormValues: Record<string, string>;
  testArgsJson: string;
  testResult: ToolTestResult | null;
  testing: boolean;
  togglingApproval: string | null;
  onToolSourceFilterChange: (v: ToolsRegistryFilter) => void;
  onToolSearchChange: (v: string) => void;
  onToggleTool: (name: string) => void;
  onToggleMcpApproval: (serverName: string, fullToolName: string, checked: boolean) => void;
  onToggleA2aApproval: (peerName: string, fullToolName: string, checked: boolean) => void;
  onEditTool: (toolName: string) => void;
  onDeleteTool: (toolName: string) => void;
  onSwitchTestInputMode: (mode: "form" | "json", schema: unknown) => void;
  onToggleRawSchema: () => void;
  onTestFormValueChange: (key: string, val: string) => void;
  onTestArgsJsonChange: (val: string) => void;
  onRunTest: (toolName: string, schema: unknown) => void;
  onNewTool: () => void;
  onAddMcp: () => void;
  onToggleMcp: (name: string) => void;
  onEditMcp: (name: string) => void;
  onDeleteMcp: (name: string) => void;
  onReconnectMcp: (name: string) => void;
  onInspectMcpTool: (toolName: string) => void;
  onAddA2aPeer: () => void;
  onToggleA2aPeer: (name: string) => void;
  onEditA2aPeer: (name: string) => void;
  onDeleteA2aPeer: (name: string) => void;
  onRefreshA2aPeer: (name: string) => void;
  onInspectA2aTool: (toolName: string) => void;
}) {
  const showRegisteredGroup = () => {
    if (props.toolSourceFilter === "builtin") return false;
    if (props.toolSourceFilter === "mcp") {
      return props.filteredTools.length > 0 || props.mcpServers.length > 0;
    }
    if (props.toolSourceFilter === "a2a") {
      return props.filteredTools.length > 0 || props.a2aPeers.length > 0;
    }
    return true;
  };

  const registeredTitle = () => {
    switch (props.toolSourceFilter) {
      case "custom":
        return L("Custom Tools", "自定义工具");
      case "connection":
        return L("Connection Tools", "来自连接的工具");
      case "mcp":
        return L("MCP Tools", "来自 MCP 的工具");
      case "a2a":
        return L("A2A Tools", "来自 A2A 节点的工具");
      default:
        return L("Tools", "已注册工具");
    }
  };

  const registeredHint = () => {
    switch (props.toolSourceFilter) {
      case "custom":
        return L(
          "Workspace Bash, HTTP, SQL, and TypeScript tools declared in config/tools.yaml.",
          "在 config/tools.yaml 中声明的工作区 Bash、HTTP、SQL 与 TypeScript 工具。",
        );
      case "connection":
        return L(
          "Tools generated automatically from declared Connections and Knowledge Bases.",
          "根据工作区外部连接与知识库自动生成的工具。",
        );
      case "mcp":
        return L(
          "Discovered tools exposed by connected MCP servers. Click any row to test.",
          "由已连接 MCP 服务暴露的可用工具，点击任意行可展开调试。",
        );
      case "a2a":
        return L(
          "Remote agent skills and task tools exposed by configured A2A peers. Click any row to test.",
          "由已配置的 A2A 对等节点暴露的远程技能与任务工具，点击任意行可展开调试。",
        );
      default:
        return L(
          "Custom, Connection, MCP, and A2A tools registered in this workspace.",
          "当前工作区注册的自定义工具、连接工具、MCP 与 A2A 节点工具。",
        );
    }
  };

  const emptyToolsMessage = () => {
    if (props.toolSearch.trim()) {
      return L("No tools match the current search.", "没有匹配当前搜索条件的工具。");
    }
    switch (props.toolSourceFilter) {
      case "custom":
        return L("No custom tools declared in config/tools.yaml yet.", "config/tools.yaml 中暂未声明自定义工具。");
      case "connection":
        return L("No connection tools available yet. Add a Connection first.", "暂无连接工具，请先在「连接」中添加外部连接。");
      case "mcp":
        return L("No MCP tools discovered yet.", "暂未发现可用的 MCP 工具。");
      case "a2a":
        return L("No A2A tools discovered yet.", "暂未发现可用的 A2A 节点工具。");
      default:
        return L("No workspace tools registered yet.", "当前工作区暂未注册工具。");
    }
  };

  const showMcpCards = () =>
    props.toolSourceFilter === "mcp" ||
    (props.toolSourceFilter === "all" && props.mcpServers.length > 0);

  const showA2aCards = () =>
    props.toolSourceFilter === "a2a" ||
    (props.toolSourceFilter === "all" && props.a2aPeers.length > 0);

  return (
    <Column max={780}>
      <View
        testID="tools-filter-bar"
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 10,
        }}
      >
        <Segmented
          size="small"
          value={props.toolSourceFilter}
          options={[
            { value: "all", label: L("All", "全部"), count: props.allCount, testID: "tools-filter-all" },
            { value: "builtin", label: L("Built-in", "内置"), count: props.builtinCount, testID: "tools-filter-builtin" },
            { value: "custom", label: L("Custom", "自定义"), count: props.customCount, testID: "tools-filter-custom" },
            { value: "connection", label: L("From Connection", "来自连接"), count: props.connectionCount, testID: "tools-filter-connection" },
            { value: "mcp", label: L("From MCP", "来自 MCP"), count: props.mcpCount, testID: "tools-filter-mcp" },
            { value: "a2a", label: L("A2A", "A2A 节点"), count: props.a2aCount, testID: "tools-filter-a2a" },
          ]}
          onChange={(v) => props.onToolSourceFilterChange(v as ToolsRegistryFilter)}
        />
        <SearchField
          testID="tools-search-input"
          value={props.toolSearch}
          placeholder={L("Search tools…", "搜索工具名称、说明或来源…")}
          onChange={props.onToolSearchChange}
          onSubmit={() => {}}
          onClear={() => props.onToolSearchChange("")}
          style={{ width: 240 }}
        />
      </View>

      <If when={props.toolSourceFilter === "mcp" && showMcpCards()}>
        <McpServersCard
          mcpServers={props.mcpServers}
          tools={props.allTools}
          searchQuery={props.toolSearch}
          mcpUsedBy={props.mcpUsedBy}
          toolUsedBy={props.toolUsedBy}
          expandedMcpName={props.expandedMcpName}
          reconnecting={props.reconnectingMcp}
          togglingApproval={props.togglingApproval}
          onAddMcp={props.onAddMcp}
          onToggleMcp={props.onToggleMcp}
          onEditMcp={props.onEditMcp}
          onDeleteMcp={props.onDeleteMcp}
          onReconnectMcp={props.onReconnectMcp}
          onToggleMcpApproval={props.onToggleMcpApproval}
          onInspectMcpTool={props.onInspectMcpTool}
        />
      </If>

      <If when={props.toolSourceFilter === "a2a" && showA2aCards()}>
        <A2aPeersCard
          peers={props.a2aPeers}
          tools={props.allTools}
          searchQuery={props.toolSearch}
          a2aUsedBy={props.a2aUsedBy}
          toolUsedBy={props.toolUsedBy}
          expandedPeerName={props.expandedA2aPeerName}
          refreshingPeer={props.refreshingA2aPeer}
          togglingApproval={props.togglingApproval}
          onAddPeer={props.onAddA2aPeer}
          onTogglePeer={props.onToggleA2aPeer}
          onEditPeer={props.onEditA2aPeer}
          onDeletePeer={props.onDeleteA2aPeer}
          onRefreshPeer={props.onRefreshA2aPeer}
          onInspectTool={props.onInspectA2aTool}
          onToggleA2aApproval={props.onToggleA2aApproval}
        />
      </If>

      <If when={showRegisteredGroup()}>
        <SettingsGroup
          testID="tools-registered-group"
          title={registeredTitle()}
          hint={registeredHint()}
        >
          <>
            <If when={props.filteredTools.length === 0}>
              <SettingsItem first>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    flexWrap: "wrap",
                  }}
                >
                  <Text style={{ fontSize: 13.5, color: colors.faint }}>
                    {emptyToolsMessage()}
                  </Text>
                  <If when={props.toolSourceFilter === "custom" && !props.toolSearch.trim()}>
                    <Button
                      size="sm"
                      variant="secondary"
                      icon="plus"
                      label={L("New tool", "新建工具")}
                      testID="tools-custom-empty-add-btn"
                      onPress={props.onNewTool}
                    />
                  </If>
                </View>
              </SettingsItem>
            </If>
            <Each of={props.filteredTools} key={(t) => t.name}>
              {(tool, idx) => (
                <ToolRowEntry
                  tool={tool()}
                  first={idx() === 0}
                  usedByWorkflows={props.toolUsedBy[tool().name]}
                  selectedToolName={props.selectedToolName}
                  testInputMode={props.testInputMode}
                  showRawSchema={props.showRawSchema}
                  testFormValues={props.testFormValues}
                  testArgsJson={props.testArgsJson}
                  testResult={props.testResult}
                  testing={props.testing}
                  togglingApproval={props.togglingApproval}
                  onToggleTool={props.onToggleTool}
                  onToggleMcpApproval={props.onToggleMcpApproval}
                  onToggleA2aApproval={props.onToggleA2aApproval}
                  onEditTool={props.onEditTool}
                  onDeleteTool={props.onDeleteTool}
                  onSwitchTestInputMode={props.onSwitchTestInputMode}
                  onToggleRawSchema={props.onToggleRawSchema}
                  onTestFormValueChange={props.onTestFormValueChange}
                  onTestArgsJsonChange={props.onTestArgsJsonChange}
                  onRunTest={props.onRunTest}
                />
              )}
            </Each>
          </>
        </SettingsGroup>
      </If>

      <If when={props.toolSourceFilter === "all" && showMcpCards()}>
        <McpServersCard
          mcpServers={props.mcpServers}
          tools={props.allTools}
          searchQuery={props.toolSearch}
          mcpUsedBy={props.mcpUsedBy}
          toolUsedBy={props.toolUsedBy}
          expandedMcpName={props.expandedMcpName}
          reconnecting={props.reconnectingMcp}
          togglingApproval={props.togglingApproval}
          onAddMcp={props.onAddMcp}
          onToggleMcp={props.onToggleMcp}
          onEditMcp={props.onEditMcp}
          onDeleteMcp={props.onDeleteMcp}
          onReconnectMcp={props.onReconnectMcp}
          onToggleMcpApproval={props.onToggleMcpApproval}
          onInspectMcpTool={props.onInspectMcpTool}
        />
      </If>

      <If when={props.toolSourceFilter === "all" && showA2aCards()}>
        <A2aPeersCard
          peers={props.a2aPeers}
          tools={props.allTools}
          searchQuery={props.toolSearch}
          a2aUsedBy={props.a2aUsedBy}
          toolUsedBy={props.toolUsedBy}
          expandedPeerName={props.expandedA2aPeerName}
          refreshingPeer={props.refreshingA2aPeer}
          togglingApproval={props.togglingApproval}
          onAddPeer={props.onAddA2aPeer}
          onTogglePeer={props.onToggleA2aPeer}
          onEditPeer={props.onEditA2aPeer}
          onDeletePeer={props.onDeleteA2aPeer}
          onRefreshPeer={props.onRefreshA2aPeer}
          onInspectTool={props.onInspectA2aTool}
          onToggleA2aApproval={props.onToggleA2aApproval}
        />
      </If>

      <If
        when={
          (props.toolSourceFilter === "builtin" || props.toolSourceFilter === "all") &&
          (props.builtinTools.length > 0 || props.toolSourceFilter === "builtin")
        }
      >
        <SettingsGroup
          testID="tools-builtin-group"
          title={L("Built-in Tools", "内置工具（只读）")}
          hint={L(
            "Core utilities bundled with Marklet. Read-only and always available to workflows.",
            "Marklet 内置的标准实用工具，不可编辑或删除，随时可供工作流调用。",
          )}
        >
          <>
            <If when={props.builtinTools.length === 0}>
              <SettingsItem first>
                <Text style={{ fontSize: 13.5, color: colors.faint }}>
                  {L("No built-in tools match the current search.", "没有匹配当前搜索条件的内置工具。")}
                </Text>
              </SettingsItem>
            </If>
            <Each of={props.builtinTools} key={(t) => t.name}>
              {(tool, idx) => (
                <ToolRowEntry
                  tool={tool()}
                  first={idx() === 0}
                  readOnlyGroup
                  usedByWorkflows={props.toolUsedBy[tool().name]}
                  selectedToolName={props.selectedToolName}
                  testInputMode={props.testInputMode}
                  showRawSchema={props.showRawSchema}
                  testFormValues={props.testFormValues}
                  testArgsJson={props.testArgsJson}
                  testResult={props.testResult}
                  testing={props.testing}
                  togglingApproval={props.togglingApproval}
                  onToggleTool={props.onToggleTool}
                  onToggleMcpApproval={props.onToggleMcpApproval}
                  onToggleA2aApproval={props.onToggleA2aApproval}
                  onEditTool={props.onEditTool}
                  onDeleteTool={props.onDeleteTool}
                  onSwitchTestInputMode={props.onSwitchTestInputMode}
                  onToggleRawSchema={props.onToggleRawSchema}
                  onTestFormValueChange={props.onTestFormValueChange}
                  onTestArgsJsonChange={props.onTestArgsJsonChange}
                  onRunTest={props.onRunTest}
                />
              )}
            </Each>
          </>
        </SettingsGroup>
      </If>
    </Column>
  );
}
