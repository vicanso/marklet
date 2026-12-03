import { effect, Scroll, signal, View } from "nsh";
import { L } from "../lib/i18n";
import {
  getEditorFontSize,
  getToolsSourceFilter,
  setToolsSourceFilter,
  type ToolsSourceFilter,
} from "../lib/preferences";
import {
  fetchKnowledgeIndexStatus,
  generateWorkspaceTypes,
  getConnectionDiagnostics,
  getConnections,
  getConnectionsYamlDraft,
  getKnowledgeIndexStatusFor,
  getMcpServerConfigs,
  getMcpServers,
  getSandboxAllowedHosts,
  getToolConfigs,
  getTools,
  getToolsYamlDraft,
  reconnectMcpServer,
  saveConnectionsYaml,
  saveSandboxAllowedHosts,
  saveToolsYaml,
  setConnectionsYamlDraft,
  setToolsYamlDraft,
  testWorkspaceConnection,
} from "../store/appStore";
import type {
  ConnectionConfig,
  ConnectionTestResult,
  McpServerConfig,
  ToolConfig,
  ToolTestResult,
} from "../store/types";
import { CodeEditor, pushToast } from "../ui";
import { ConnectionsListView } from "./tools/ConnectionsListView";
import {
  buildInitialToolTestDraft,
  confirmAndDeleteConnection,
  confirmAndDeleteMcp,
  confirmAndDeleteTool,
  convertToolTestInputs,
  executeToolTestWithInput,
  filterWorkspaceTools,
  updateMcpToolApproval,
} from "./tools/toolsPageActions";
import {
  ToolsMcpTabPanel,
  ToolsNetworkTabPanel,
  ToolsPageHeader,
  ToolsPageModals,
  type ToolsPageTab,
} from "./tools/ToolsPageHeader";
import { ToolsRegistryView } from "./tools/ToolsRegistryView";

export function ToolsMcpPage() {
  const tab = signal<ToolsPageTab>("connections");
  const showToolsYaml = signal(false);
  const showConnectionsYaml = signal(false);

  const toolSearch = signal("");
  const selectedToolName = signal<string | null>(null);
  const testInputMode = signal<"form" | "json">("form");
  const showRawSchema = signal(false);
  const testFormValues = signal<Record<string, string>>({});
  const testArgsJson = signal("{}");
  const testResult = signal<ToolTestResult | null>(null);
  const testingTool = signal(false);

  const expandedMcpName = signal<string | null>(null);
  const reconnecting = signal<string | null>(null);
  const togglingApproval = signal<string | null>(null);

  const testingConnName = signal<string | null>(null);
  const connTestResults = signal<Record<string, ConnectionTestResult>>({});

  const savingYaml = signal(false);
  const savingConnYaml = signal(false);
  const savingSandboxHosts = signal(false);
  const generatingTypes = signal(false);

  const connDialogOpen = signal(false);
  const editingConn = signal<ConnectionConfig | null>(null);
  const toolDialogOpen = signal(false);
  const editingTool = signal<ToolConfig | null>(null);
  const mcpDialogOpen = signal(false);
  const editingMcp = signal<McpServerConfig | null>(null);

  const toolViews = () =>
    filterWorkspaceTools(getTools(), getToolsSourceFilter(), toolSearch());
  const builtinTools = () => toolViews().builtinTools;
  const nonBuiltinTools = () => toolViews().nonBuiltinTools;
  const localToolsCount = () => toolViews().localToolsCount;
  const mcpToolsCount = () => toolViews().mcpToolsCount;
  const filteredTools = () => toolViews().filteredTools;

  const requestedKbStatus = new Set<string>();
  effect(() => {
    if (tab() !== "connections") return;
    for (const conn of getConnections()) {
      if (conn.kind !== "knowledge") continue;
      if (getKnowledgeIndexStatusFor(conn.name) || requestedKbStatus.has(conn.name)) continue;
      requestedKbStatus.add(conn.name);
      void fetchKnowledgeIndexStatus(conn.name);
    }
  });

  const openNewConn = () => {
    editingConn.set(null);
    connDialogOpen.set(true);
  };

  const openEditConn = (conn: ConnectionConfig) => {
    editingConn.set(conn);
    connDialogOpen.set(true);
  };

  const handleDeleteConn = async (name: string) => {
    await confirmAndDeleteConnection(name);
  };

  const handleTestConnRow = async (name: string) => {
    if (testingConnName()) return;
    testingConnName.set(name);
    try {
      const res = await testWorkspaceConnection(name);
      connTestResults.update((prev) => ({ ...prev, [name]: res }));
    } catch (err) {
      connTestResults.update((prev) => ({
        ...prev,
        [name]: { ok: false, connection: name, message: err instanceof Error ? err.message : String(err) },
      }));
    } finally {
      testingConnName.set(null);
    }
  };

  const openNewTool = () => {
    editingTool.set(null);
    toolDialogOpen.set(true);
  };

  const openEditTool = (toolName: string) => {
    const cfg = getToolConfigs().find((t) => t.name === toolName) ?? null;
    if (!cfg) return;
    editingTool.set(cfg);
    toolDialogOpen.set(true);
  };

  const handleDeleteTool = async (toolName: string) => {
    if ((await confirmAndDeleteTool(toolName)) && selectedToolName() === toolName) {
      selectedToolName.set(null);
    }
  };

  const openNewMcp = () => {
    editingMcp.set(null);
    mcpDialogOpen.set(true);
  };

  const openEditMcp = (serverName: string) => {
    const cfg = getMcpServerConfigs().find((s) => s.name === serverName) ?? null;
    if (!cfg) return;
    editingMcp.set(cfg);
    mcpDialogOpen.set(true);
  };

  const handleDeleteMcp = async (serverName: string) => {
    if ((await confirmAndDeleteMcp(serverName)) && expandedMcpName() === serverName) {
      expandedMcpName.set(null);
    }
  };

  const handleToggleMcpApproval = async (serverName: string, fullToolName: string, requireApproval: boolean) => {
    if (togglingApproval()) return;
    togglingApproval.set(fullToolName);
    try {
      await updateMcpToolApproval(serverName, fullToolName, requireApproval);
    } catch (err) {
      pushToast({
        title: L("Failed to update approval policy", "更新审批开关失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingApproval.set(null);
    }
  };

  const handleToggleTool = (name: string) => {
    if (selectedToolName() === name) {
      selectedToolName.set(null);
      return;
    }
    selectedToolName.set(name);
    testResult.set(null);
    showRawSchema.set(false);
    testInputMode.set("form");
    const tool = getTools().find((t) => t.name === name);
    const init = buildInitialToolTestDraft(tool?.parameters);
    testFormValues.set(init.formValues);
    testArgsJson.set(init.rawJson);
  };

  const handleInspectMcpTool = (qualifiedName: string) => {
    tab.set("tools");
    showToolsYaml.set(false);
    if (getToolsSourceFilter() === "local") setToolsSourceFilter("all");
    if (toolSearch().trim().length > 0 && !filteredTools().some((t) => t.name === qualifiedName)) {
      toolSearch.set("");
    }
    if (selectedToolName() !== qualifiedName) handleToggleTool(qualifiedName);
  };

  const handleSwitchTestInputMode = (nextMode: "form" | "json", schema: unknown) => {
    const updated = convertToolTestInputs(nextMode, schema, testFormValues(), testArgsJson());
    testFormValues.set(updated.formValues);
    testArgsJson.set(updated.rawJson);
    testInputMode.set(nextMode);
  };

  const handleRunTest = async (toolName: string, schema: unknown) => {
    if (testingTool()) return;
    testingTool.set(true);
    try {
      const res = await executeToolTestWithInput({
        toolName,
        schema,
        mode: testInputMode(),
        rawJson: testArgsJson(),
        formValues: testFormValues(),
      });
      if (res) testResult.set(res);
    } finally {
      testingTool.set(false);
    }
  };

  const handleReconnect = async (serverName: string) => {
    reconnecting.set(serverName);
    try {
      await reconnectMcpServer(serverName);
    } catch (err) {
      pushToast({
        title: L(`Failed to reconnect ${serverName}`, `重连 ${serverName} 失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      reconnecting.set(null);
    }
  };

  const handleSaveToolsYaml = async () => {
    if (savingYaml()) return;
    savingYaml.set(true);
    try {
      await saveToolsYaml(getToolsYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid tools.yaml", "tools.yaml 格式无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingYaml.set(false);
    }
  };

  const handleSaveConnectionsYaml = async () => {
    if (savingConnYaml()) return;
    savingConnYaml.set(true);
    try {
      await saveConnectionsYaml(getConnectionsYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid connections.yaml", "connections.yaml 格式无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingConnYaml.set(false);
    }
  };

  const handleGenerateTypes = async () => {
    if (generatingTypes()) return;
    generatingTypes.set(true);
    try {
      await generateWorkspaceTypes();
    } catch (err) {
      pushToast({
        title: L("Failed to generate editor types", "生成编辑器类型声明失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      generatingTypes.set(false);
    }
  };

  const handleSaveSandboxHosts = async (hosts: string[]) => {
    if (savingSandboxHosts()) return;
    savingSandboxHosts.set(true);
    try {
      await saveSandboxAllowedHosts(hosts);
    } catch (err) {
      pushToast({
        title: L("Invalid sandbox host pattern", "沙箱域名规则无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingSandboxHosts.set(false);
    }
  };

  return (
    <View style={{ flex: 1 }}>
      <ToolsPageHeader
        tab={tab()}
        showConnectionsYaml={showConnectionsYaml()}
        showToolsYaml={showToolsYaml()}
        savingConnYaml={savingConnYaml()}
        savingToolsYaml={savingYaml()}
        generatingTypes={generatingTypes()}
        onSelectTab={(next) => tab.set(next)}
        onToggleConnectionsYaml={() => showConnectionsYaml.set(!showConnectionsYaml())}
        onNewConnection={openNewConn}
        onSaveConnectionsYaml={() => void handleSaveConnectionsYaml()}
        onGenerateTypes={() => void handleGenerateTypes()}
        onToggleToolsYaml={() => showToolsYaml.set(!showToolsYaml())}
        onNewTool={openNewTool}
        onSaveToolsYaml={() => void handleSaveToolsYaml()}
        onAddMcp={openNewMcp}
      />

      <If when={tab() === "connections"}>
        <If
          when={showConnectionsYaml()}
          else={
            <Scroll style={{ flex: 1 }}>
              <ConnectionsListView
                connections={getConnections()}
                diagnostics={getConnectionDiagnostics()}
                testingName={testingConnName()}
                testResults={connTestResults()}
                onAddConnection={openNewConn}
                onEditConnection={openEditConn}
                onDeleteConnection={(name) => void handleDeleteConn(name)}
                onTestConnection={(name) => void handleTestConnRow(name)}
              />
            </Scroll>
          }
        >
          <CodeEditor
            flex
            testID="connections-yaml-editor"
            language="yaml"
            fontSize={getEditorFontSize()}
            value={getConnectionsYamlDraft()}
            onChange={(val) => setConnectionsYamlDraft(val)}
          />
        </If>
      </If>

      <If when={tab() === "tools"}>
        <If
          when={showToolsYaml()}
          else={
            <Scroll style={{ flex: 1 }}>
              <ToolsRegistryView
                tools={nonBuiltinTools()}
                builtinTools={builtinTools()}
                filteredTools={filteredTools()}
                localToolsCount={localToolsCount()}
                mcpToolsCount={mcpToolsCount()}
                toolSourceFilter={getToolsSourceFilter()}
                toolSearch={toolSearch()}
                selectedToolName={selectedToolName()}
                testInputMode={testInputMode()}
                showRawSchema={showRawSchema()}
                testFormValues={testFormValues()}
                testArgsJson={testArgsJson()}
                testResult={testResult()}
                testing={testingTool()}
                togglingApproval={togglingApproval()}
                onToolSourceFilterChange={(v) => setToolsSourceFilter(v as ToolsSourceFilter)}
                onToolSearchChange={(val) => toolSearch.set(val)}
                onToggleTool={handleToggleTool}
                onToggleMcpApproval={(srv, tname, checked) =>
                  void handleToggleMcpApproval(srv, tname, checked)
                }
                onEditTool={openEditTool}
                onDeleteTool={(name) => void handleDeleteTool(name)}
                onSwitchTestInputMode={handleSwitchTestInputMode}
                onToggleRawSchema={() => showRawSchema.set(!showRawSchema())}
                onTestFormValueChange={(key, val) =>
                  testFormValues.update((prev) => ({ ...prev, [key]: val }))
                }
                onTestArgsJsonChange={(val) => testArgsJson.set(val)}
                onRunTest={(name, schema) => void handleRunTest(name, schema)}
              />
            </Scroll>
          }
        >
          <CodeEditor
            flex
            testID="tools-yaml-editor"
            language="yaml"
            fontSize={getEditorFontSize()}
            value={getToolsYamlDraft()}
            onChange={(val) => setToolsYamlDraft(val)}
          />
        </If>
      </If>

      <If when={tab() === "mcp"}>
        <ToolsMcpTabPanel
          mcpServers={getMcpServers()}
          tools={getTools()}
          expandedMcpName={expandedMcpName()}
          reconnecting={reconnecting()}
          togglingApproval={togglingApproval()}
          onToggleMcp={(name) => expandedMcpName.set(expandedMcpName() === name ? null : name)}
          onEditMcp={openEditMcp}
          onDeleteMcp={(name) => void handleDeleteMcp(name)}
          onReconnectMcp={(name) => void handleReconnect(name)}
          onToggleMcpApproval={(srv, tname, checked) =>
            void handleToggleMcpApproval(srv, tname, checked)
          }
          onInspectMcpTool={handleInspectMcpTool}
        />
      </If>

      <If when={tab() === "network"}>
        <ToolsNetworkTabPanel
          allowedHosts={getSandboxAllowedHosts()}
          saving={savingSandboxHosts()}
          onSave={(hosts) => void handleSaveSandboxHosts(hosts)}
        />
      </If>

      <ToolsPageModals
        connDialogOpen={connDialogOpen()}
        editingConn={editingConn()}
        onConnDialogChange={(open) => connDialogOpen.set(open)}
        toolDialogOpen={toolDialogOpen()}
        editingTool={editingTool()}
        onToolDialogChange={(open) => toolDialogOpen.set(open)}
        mcpDialogOpen={mcpDialogOpen()}
        editingMcp={editingMcp()}
        onMcpDialogChange={(open) => mcpDialogOpen.set(open)}
        onMcpSaved={(serverName, isNew) => {
          if (isNew || expandedMcpName() === editingMcp()?.name) expandedMcpName.set(serverName);
        }}
      />
    </View>
  );
}
