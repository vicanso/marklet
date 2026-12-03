import { Scroll, View } from "nsh";
import { ConnectionEditorDialog } from "../../components/ConnectionEditorDialog";
import { McpEditorDialog } from "../../components/McpEditorDialog";
import { ToolEditorDialog } from "../../components/ToolEditorDialog";
import { L } from "../../lib/i18n";
import {
  getSelectedToolsFile,
  getToolConfigFiles,
  isSidebarOpen,
  loadToolsRawFile,
  setSidebarOpen,
} from "../../store/appStore";
import type {
  ConnectionConfig,
  McpServerConfig,
  McpServerStatus,
  ToolConfig,
  UnifiedToolInfo,
} from "../../store/types";
import { Button, Column, PageBar, Segmented, SelectField } from "../../ui";
import { McpServersCard } from "./McpServersCard";
import { SandboxNetworkCard } from "./SandboxNetworkCard";

export type ToolsPageTab = "connections" | "tools" | "mcp" | "network";

export function ToolsMcpTabPanel(props: {
  mcpServers: McpServerStatus[];
  tools: UnifiedToolInfo[];
  expandedMcpName: string | null;
  reconnecting: string | null;
  togglingApproval: string | null;
  onToggleMcp: (name: string) => void;
  onEditMcp: (name: string) => void;
  onDeleteMcp: (name: string) => void;
  onReconnectMcp: (name: string) => void;
  onToggleMcpApproval: (serverName: string, fullToolName: string, checked: boolean) => void;
  onInspectMcpTool: (qualifiedName: string) => void;
}) {
  return (
    <Scroll style={{ flex: 1 }}>
      <Column max={780}>
        <McpServersCard
          mcpServers={props.mcpServers}
          tools={props.tools}
          expandedMcpName={props.expandedMcpName}
          reconnecting={props.reconnecting}
          togglingApproval={props.togglingApproval}
          onToggleMcp={props.onToggleMcp}
          onEditMcp={props.onEditMcp}
          onDeleteMcp={props.onDeleteMcp}
          onReconnectMcp={props.onReconnectMcp}
          onToggleMcpApproval={props.onToggleMcpApproval}
          onInspectMcpTool={props.onInspectMcpTool}
        />
      </Column>
    </Scroll>
  );
}

export function ToolsNetworkTabPanel(props: {
  allowedHosts: string[];
  saving: boolean;
  onSave: (hosts: string[]) => void;
}) {
  return (
    <Scroll style={{ flex: 1 }}>
      <Column max={780}>
        <SandboxNetworkCard
          allowedHosts={props.allowedHosts}
          saving={props.saving}
          onSave={props.onSave}
        />
      </Column>
    </Scroll>
  );
}

export function ToolsPageModals(props: {
  connDialogOpen: boolean;
  editingConn: ConnectionConfig | null;
  onConnDialogChange: (open: boolean) => void;
  toolDialogOpen: boolean;
  editingTool: ToolConfig | null;
  onToolDialogChange: (open: boolean) => void;
  mcpDialogOpen: boolean;
  editingMcp: McpServerConfig | null;
  onMcpDialogChange: (open: boolean) => void;
  onMcpSaved: (serverName: string, isNew: boolean) => void;
}) {
  return (
    <>
      <ConnectionEditorDialog
        open={props.connDialogOpen}
        initial={props.editingConn}
        onOpenChange={props.onConnDialogChange}
      />
      <ToolEditorDialog
        open={props.toolDialogOpen}
        initial={props.editingTool}
        onOpenChange={props.onToolDialogChange}
      />
      <McpEditorDialog
        open={props.mcpDialogOpen}
        initial={props.editingMcp}
        onOpenChange={props.onMcpDialogChange}
        onSaved={props.onMcpSaved}
      />
    </>
  );
}

export function ToolsPageHeader(props: {
  tab: ToolsPageTab;
  showConnectionsYaml: boolean;
  showToolsYaml: boolean;
  savingConnYaml: boolean;
  savingToolsYaml: boolean;
  generatingTypes: boolean;
  onSelectTab: (tab: ToolsPageTab) => void;
  onToggleConnectionsYaml: () => void;
  onNewConnection: () => void;
  onSaveConnectionsYaml: () => void;
  onGenerateTypes: () => void;
  onToggleToolsYaml: () => void;
  onNewTool: () => void;
  onSaveToolsYaml: () => void;
  onAddMcp: () => void;
}) {
  return (
    <PageBar
      title={L("Tools & Connections", "工具与连接")}
      sidebarOpen={isSidebarOpen()}
      onOpenSidebar={() => setSidebarOpen(true)}
    >
      <>
        <Segmented
          size="small"
          value={props.tab}
          options={[
            { value: "connections", label: L("Connections", "连接"), testID: "tools-tab-connections" },
            { value: "tools", label: L("Tools", "工具"), testID: "tools-tab-tools" },
            { value: "mcp", label: "MCP", testID: "tools-tab-mcp" },
            { value: "network", label: L("Network", "网络"), testID: "tools-tab-network" },
          ]}
          onChange={(id) => props.onSelectTab(id as ToolsPageTab)}
        />

        <If when={props.tab === "connections"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Button
              size="sm"
              variant={props.showConnectionsYaml ? "secondary" : "ghost"}
              label={props.showConnectionsYaml ? L("List", "列表") : "connections.yaml"}
              testID="connections-yaml-toggle"
              onPress={props.onToggleConnectionsYaml}
            />
            <If
              when={props.showConnectionsYaml}
              else={
                <Button
                  size="sm"
                  variant="primary"
                  icon="plus"
                  label={L("New connection", "新建连接")}
                  testID="add-connection-btn"
                  onPress={props.onNewConnection}
                />
              }
            >
              <Button
                size="sm"
                variant="primary"
                icon="save"
                label={L("Save", "保存")}
                loading={props.savingConnYaml}
                testID="save-connections-yaml-btn"
                onPress={props.onSaveConnectionsYaml}
              />
            </If>
          </View>
        </If>

        <If when={props.tab === "tools"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Button
              size="sm"
              variant="outline"
              icon="braces"
              label={L("Generate editor types", "生成编辑器类型声明")}
              loading={props.generatingTypes}
              testID="generate-types-btn"
              onPress={props.onGenerateTypes}
            />
            <Button
              size="sm"
              variant={props.showToolsYaml ? "secondary" : "ghost"}
              label={props.showToolsYaml ? L("List", "列表") : "tools.yaml"}
              testID="tools-tab-yaml"
              onPress={props.onToggleToolsYaml}
            />
            <If
              when={props.showToolsYaml}
              else={
                <Button
                  size="sm"
                  variant="primary"
                  icon="plus"
                  label={L("New tool", "新建工具")}
                  testID="add-tool-btn"
                  onPress={props.onNewTool}
                />
              }
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <View style={{ width: 170 }}>
                  <SelectField
                    size="sm"
                    testID="tools-yaml-file-select"
                    value={getSelectedToolsFile()}
                    items={getToolConfigFiles().map((f) => ({ value: f, title: f }))}
                    onChange={(val) => {
                      if (val) void loadToolsRawFile(val);
                    }}
                  />
                </View>
                <Button
                  size="sm"
                  variant="primary"
                  icon="save"
                  label={L("Save", "保存")}
                  loading={props.savingToolsYaml}
                  onPress={props.onSaveToolsYaml}
                />
              </View>
            </If>
          </View>
        </If>

        <If when={props.tab === "mcp"}>
          <Button
            size="sm"
            variant="primary"
            icon="plus"
            label={L("Add MCP", "添加 MCP")}
            testID="add-mcp-btn"
            onPress={props.onAddMcp}
          />
        </If>
      </>
    </PageBar>
  );
}
