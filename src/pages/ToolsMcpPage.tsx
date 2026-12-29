import { cleanup, computed, effect, linkedSignal, Scroll, signal, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { getEditorFontSize } from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  A2aPeerConfig,
  ConnectionConfig,
  ConnectionTestResult,
  ManagedServiceConfig,
  McpServerConfig,
  ToolConfig,
  ToolTestResult,
} from "../store/types";
import { CodeEditor, pushToast, size } from "../ui";
import { BackgroundServicesView } from "./tools/BackgroundServicesView";
import { ConnectionsListView } from "./tools/ConnectionsListView";
import {
  buildInitialToolTestDraft,
  confirmAndDeleteA2aPeer,
  confirmAndDeleteConnection,
  confirmAndDeleteMcp,
  confirmAndDeleteService,
  confirmAndDeleteTool,
  convertToolTestInputs,
  executeToolTestWithInput,
  filterWorkspaceTools,
  type ToolsRegistryFilter,
  updateA2aToolApproval,
  updateMcpToolApproval,
} from "./tools/toolsPageActions";
import {
  ToolsPageHeader,
  ToolsPageModals,
  type ToolsPageTab,
} from "./tools/ToolsPageHeader";
import { ToolsRegistryView } from "./tools/ToolsRegistryView";

export function ToolsMcpPage() {
  const store = useWorkbenchStore();
  const tab = (): ToolsPageTab => store.catalog.toolsTab();
  const toolSourceFilter = signal<ToolsRegistryFilter>("all");
  const showToolsYaml = signal(false);
  const showConnectionsYaml = signal(false);
  const showServicesYaml = signal(false);
  const isShowingYaml = () =>
    (tab() === "connections" && showConnectionsYaml()) ||
    (tab() === "tools" && showToolsYaml()) ||
    (tab() === "services" && showServicesYaml());
  const viewKey = computed(() => `${tab()}:${isShowingYaml()}`);
  const scrollY = linkedSignal(() => (void viewKey(), 0));
  const isScrolled = computed(() => scrollY() > 2);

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
  const expandedA2aPeerName = signal<string | null>(null);
  const refreshingA2aPeer = signal<string | null>(null);
  const togglingApproval = signal<string | null>(null);

  const testingConnName = signal<string | null>(null);
  const connTestResults = signal<Record<string, ConnectionTestResult>>({});

  const savingYaml = signal(false);
  const savingConnYaml = signal(false);
  const savingServicesYaml = signal(false);
  const generatingTypes = signal(false);

  const togglingServiceId = signal<string | null>(null);
  const serviceActionId = signal<string | null>(null);
  const expandedServiceLogs = signal<Record<string, boolean>>({});

  const connDialogOpen = signal(false);
  const editingConn = signal<ConnectionConfig | null>(null);
  const toolDialogOpen = signal(false);
  const editingTool = signal<ToolConfig | null>(null);
  const mcpDialogOpen = signal(false);
  const editingMcp = signal<McpServerConfig | null>(null);
  const a2aDialogOpen = signal(false);
  const editingA2aPeer = signal<A2aPeerConfig | null>(null);
  const serviceDialogOpen = signal(false);
  const editingService = signal<ManagedServiceConfig | null>(null);

  const toolViews = () =>
    filterWorkspaceTools(store.catalog.tools(), toolSourceFilter(), toolSearch());

  const requestedKbStatus = new Set<string>();
  effect(() => {
    if (tab() !== "connections") return;
    const wsId = store.workspaces.activeWorkspaceId();
    if (!wsId) return;
    for (const conn of store.catalog.connections()) {
      if (conn.kind !== "knowledge") continue;
      const key = `${wsId}:${conn.name}`;
      if (
        store.catalog.getKnowledgeIndexStatusFor(conn.name, wsId) ||
        requestedKbStatus.has(key)
      ) {
        continue;
      }
      requestedKbStatus.add(key);
      void store.catalog.fetchKnowledgeIndexStatus(conn.name, wsId);
    }
  });

  effect(() => {
    if (tab() === "services") {
      void store.catalog.refreshServices();
    }
  });

  effect(() => {
    if (tab() === "tools" && showToolsYaml()) {
      void store.catalog.loadToolsRawFile(untracked(store.catalog.selectedToolsFile));
    } else {
      store.catalog.setToolsYamlDraft("");
    }
  });

  cleanup(() => {
    store.catalog.setToolsYamlDraft("");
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
    await confirmAndDeleteConnection(store, name);
  };

  const handleTestConnRow = async (name: string) => {
    if (testingConnName()) return;
    testingConnName.set(name);
    try {
      const res = await store.catalog.testWorkspaceConnection(name);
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
    const cfg = store.catalog.toolConfigs().find((t) => t.name === toolName) ?? null;
    if (!cfg) return;
    editingTool.set(cfg);
    toolDialogOpen.set(true);
  };

  const handleDeleteTool = async (toolName: string) => {
    if ((await confirmAndDeleteTool(store, toolName)) && selectedToolName() === toolName) {
      selectedToolName.set(null);
    }
  };

  const openNewMcp = () => {
    editingMcp.set(null);
    mcpDialogOpen.set(true);
  };

  const openEditMcp = (serverName: string) => {
    const cfg = store.catalog.mcpServerConfigs().find((s) => s.name === serverName) ?? null;
    if (!cfg) return;
    editingMcp.set(cfg);
    mcpDialogOpen.set(true);
  };

  const handleDeleteMcp = async (serverName: string) => {
    if ((await confirmAndDeleteMcp(store, serverName)) && expandedMcpName() === serverName) {
      expandedMcpName.set(null);
    }
  };

  const handleToggleMcpApproval = async (serverName: string, fullToolName: string, requireApproval: boolean) => {
    if (togglingApproval()) return;
    togglingApproval.set(fullToolName);
    try {
      await updateMcpToolApproval(store, serverName, fullToolName, requireApproval);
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

  const openNewA2aPeer = () => {
    editingA2aPeer.set(null);
    a2aDialogOpen.set(true);
  };

  const openEditA2aPeer = (peerName: string) => {
    const cfg = store.catalog.a2aPeerConfigs().find((p) => p.name === peerName) ?? null;
    if (!cfg) return;
    editingA2aPeer.set(cfg);
    a2aDialogOpen.set(true);
  };

  const handleDeleteA2aPeer = async (peerName: string) => {
    if ((await confirmAndDeleteA2aPeer(store, peerName)) && expandedA2aPeerName() === peerName) {
      expandedA2aPeerName.set(null);
    }
  };

  const handleRefreshA2aPeer = async (peerName: string) => {
    if (refreshingA2aPeer()) return;
    refreshingA2aPeer.set(peerName);
    try {
      await store.catalog.refreshA2aPeer(peerName);
    } catch (err) {
      pushToast({
        title: L(`Failed to refresh ${peerName}`, `刷新 A2A 节点 ${peerName} 失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      refreshingA2aPeer.set(null);
    }
  };

  const handleToggleA2aApproval = async (peerName: string, fullToolName: string, requireApproval: boolean) => {
    if (togglingApproval()) return;
    togglingApproval.set(fullToolName);
    try {
      await updateA2aToolApproval(store, peerName, fullToolName, requireApproval);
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

  const handleInspectA2aTool = (qualifiedName: string) => {
    store.catalog.setToolsTab("tools");
    showToolsYaml.set(false);
    const curFilter = toolSourceFilter();
    if (curFilter !== "all" && curFilter !== "a2a") {
      toolSourceFilter.set("a2a");
    }
    if (toolSearch().trim().length > 0 && !toolViews().filteredTools.some((t) => t.name === qualifiedName)) {
      toolSearch.set("");
    }
    if (selectedToolName() !== qualifiedName) handleToggleTool(qualifiedName);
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
    const tool = store.catalog.tools().find((t) => t.name === name);
    const init = buildInitialToolTestDraft(tool?.parameters);
    testFormValues.set(init.formValues);
    testArgsJson.set(init.rawJson);
  };

  const handleInspectMcpTool = (qualifiedName: string) => {
    store.catalog.setToolsTab("tools");
    showToolsYaml.set(false);
    const curFilter = toolSourceFilter();
    if (curFilter !== "all" && curFilter !== "mcp") {
      toolSourceFilter.set("mcp");
    }
    if (toolSearch().trim().length > 0 && !toolViews().filteredTools.some((t) => t.name === qualifiedName)) {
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
      const res = await executeToolTestWithInput(store, {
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
      await store.catalog.reconnectMcpServer(serverName);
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
      await store.catalog.saveToolsYaml(store.catalog.toolsYamlDraft());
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
      await store.catalog.saveConnectionsYaml(store.catalog.connectionsYamlDraft());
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
      await store.catalog.generateWorkspaceTypes();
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

  const openNewService = () => {
    editingService.set(null);
    serviceDialogOpen.set(true);
  };

  const openEditService = (svc: ManagedServiceConfig) => {
    editingService.set(svc);
    serviceDialogOpen.set(true);
  };

  const handleDeleteService = async (svc: ManagedServiceConfig) => {
    await confirmAndDeleteService(store, svc.id);
  };

  const handleToggleService = async (svc: ManagedServiceConfig, nextEnabled: boolean) => {
    togglingServiceId.set(`svc:${svc.id}`);
    try {
      await store.catalog.toggleManagedService(svc.id, nextEnabled);
    } catch (err) {
      pushToast({
        title: L("Failed to toggle service auto-start", "切换后台服务自动启动开关失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingServiceId.set(null);
    }
  };

  const handleServiceAction = async (serviceId: string, action: "start" | "stop" | "restart") => {
    if (serviceActionId()) return;
    serviceActionId.set(serviceId);
    try {
      if (action === "start") {
        await store.catalog.startManagedService(serviceId);
      } else if (action === "stop") {
        await store.catalog.stopManagedService(serviceId);
      } else {
        await store.catalog.restartManagedService(serviceId);
      }
    } catch (err) {
      pushToast({
        title: L(`Service ${action} failed`, "后台服务操作失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      serviceActionId.set(null);
    }
  };

  const handleToggleServiceLogs = (serviceId: string) => {
    const nextOpen = !expandedServiceLogs()[serviceId];
    expandedServiceLogs.update((prev) => ({ ...prev, [serviceId]: nextOpen }));
    if (nextOpen) {
      void store.catalog.refreshServices();
    }
  };

  const handleSaveServicesYaml = async () => {
    if (savingServicesYaml()) return;
    savingServicesYaml.set(true);
    try {
      await store.catalog.saveSchedulesYaml(store.catalog.schedulesYamlDraft());
    } catch (err) {
      pushToast({
        title: L("Invalid schedules.yaml", "schedules.yaml 配置无效"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingServicesYaml.set(false);
    }
  };

  return (
    <View style={{ flex: 1 }}>
      <View
        style={{
          flex: 1,
          position: "relative",
          flexDirection: isShowingYaml() ? "column-reverse" : "column",
        }}
      >
        <If when={tab() === "connections"}>
          <If
            when={showConnectionsYaml()}
            else={
              <Scroll
                testID="tools-connections-scroll"
                style={{ flex: 1 }}
                contentStyle={{ paddingTop: size.bar }}
                scrollbarInset={{ top: size.bar }}
                onScroll={(e) => scrollY.set(e.offset.y)}
              >
              <ConnectionsListView
                connections={store.catalog.connections()}
                diagnostics={store.catalog.connectionDiagnostics()}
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
            value={store.catalog.connectionsYamlDraft()}
            onChange={(val) => store.catalog.setConnectionsYamlDraft(val)}
          />
        </If>
      </If>

      <If when={tab() === "tools"}>
        <If
          when={showToolsYaml()}
          else={
            <Scroll
              testID="tools-registry-scroll"
              style={{ flex: 1 }}
              contentStyle={{ paddingTop: size.bar }}
              scrollbarInset={{ top: size.bar }}
              onScroll={(e) => scrollY.set(e.offset.y)}
            >
              <ToolsRegistryView
                allTools={store.catalog.tools()}
              builtinTools={toolViews().builtinTools}
              filteredTools={toolViews().filteredTools}
              allCount={toolViews().allCount}
              builtinCount={toolViews().builtinCount}
              customCount={toolViews().customCount}
              connectionCount={toolViews().connectionCount}
              mcpCount={toolViews().mcpCount}
              a2aCount={toolViews().a2aCount}
              mcpServers={store.catalog.mcpServers()}
              mcpUsedBy={store.catalog.mcpUsedBy()}
              expandedMcpName={expandedMcpName()}
              reconnectingMcp={reconnecting()}
              a2aPeers={store.catalog.a2aPeers()}
              a2aUsedBy={store.catalog.a2aUsedBy()}
              expandedA2aPeerName={expandedA2aPeerName()}
              refreshingA2aPeer={refreshingA2aPeer()}
              toolUsedBy={store.catalog.toolUsedBy()}
              toolSourceFilter={toolSourceFilter()}
              toolSearch={toolSearch()}
              selectedToolName={selectedToolName()}
              testInputMode={testInputMode()}
              showRawSchema={showRawSchema()}
              testFormValues={testFormValues()}
              testArgsJson={testArgsJson()}
              testResult={testResult()}
              testing={testingTool()}
              togglingApproval={togglingApproval()}
              onToolSourceFilterChange={(v) => toolSourceFilter.set(v)}
              onToolSearchChange={(val) => toolSearch.set(val)}
              onToggleTool={handleToggleTool}
              onToggleMcpApproval={(srv, tname, checked) =>
                void handleToggleMcpApproval(srv, tname, checked)
              }
              onToggleA2aApproval={(peer, tname, checked) =>
                void handleToggleA2aApproval(peer, tname, checked)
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
              onNewTool={openNewTool}
              onAddMcp={openNewMcp}
              onToggleMcp={(name) => expandedMcpName.set(expandedMcpName() === name ? null : name)}
              onEditMcp={openEditMcp}
              onDeleteMcp={(name) => void handleDeleteMcp(name)}
              onReconnectMcp={(name) => void handleReconnect(name)}
              onInspectMcpTool={handleInspectMcpTool}
              onAddA2aPeer={openNewA2aPeer}
              onToggleA2aPeer={(name) =>
                expandedA2aPeerName.set(expandedA2aPeerName() === name ? null : name)
              }
              onEditA2aPeer={openEditA2aPeer}
              onDeleteA2aPeer={(name) => void handleDeleteA2aPeer(name)}
              onRefreshA2aPeer={(name) => void handleRefreshA2aPeer(name)}
              onInspectA2aTool={handleInspectA2aTool}
            />
            </Scroll>
          }
        >
          <CodeEditor
            flex
            testID="tools-yaml-editor"
            language="yaml"
            fontSize={getEditorFontSize()}
            value={store.catalog.toolsYamlDraft()}
            onChange={(val) => store.catalog.setToolsYamlDraft(val)}
          />
        </If>
      </If>

      <If when={tab() === "services"}>
        <If
          when={showServicesYaml()}
          else={
            <Scroll
              testID="tools-services-scroll"
              style={{ flex: 1 }}
              contentStyle={{ paddingTop: size.bar }}
              scrollbarInset={{ top: size.bar }}
              onScroll={(e) => scrollY.set(e.offset.y)}
            >
              <BackgroundServicesView
                services={store.catalog.servicesOverview().services ?? []}
                serviceStatuses={store.catalog.serviceStatuses()}
                togglingId={togglingServiceId()}
                serviceActionId={serviceActionId()}
                expandedLogs={expandedServiceLogs()}
                onNewService={openNewService}
                onEditService={openEditService}
                onDeleteService={(svc) => void handleDeleteService(svc)}
                onToggleService={(svc, next) => void handleToggleService(svc, next)}
                onServiceAction={(id, action) => void handleServiceAction(id, action)}
                onToggleLogs={handleToggleServiceLogs}
                onRefreshLogs={() => void store.catalog.refreshServices()}
              />
            </Scroll>
          }
        >
          <CodeEditor
            flex
            testID="schedules-yaml-editor"
            language="yaml"
            fontSize={getEditorFontSize()}
            value={store.catalog.schedulesYamlDraft()}
            onChange={(val) => store.catalog.setSchedulesYamlDraft(val)}
          />
        </If>
      </If>

        <ToolsPageHeader
          testID="tools-page-bar"
          floating={!isShowingYaml()}
          scrolled={!isShowingYaml() && isScrolled()}
          tab={tab()}
          showConnectionsYaml={showConnectionsYaml()}
          showToolsYaml={showToolsYaml()}
          showServicesYaml={showServicesYaml()}
          savingConnYaml={savingConnYaml()}
          savingToolsYaml={savingYaml()}
          savingServicesYaml={savingServicesYaml()}
          generatingTypes={generatingTypes()}
          onSelectTab={(next) => store.catalog.setToolsTab(next)}
          onToggleConnectionsYaml={() => showConnectionsYaml.set(!showConnectionsYaml())}
          onNewConnection={openNewConn}
          onSaveConnectionsYaml={() => void handleSaveConnectionsYaml()}
          onGenerateTypes={() => void handleGenerateTypes()}
          onToggleToolsYaml={() => showToolsYaml.set(!showToolsYaml())}
          onNewTool={openNewTool}
          onSaveToolsYaml={() => void handleSaveToolsYaml()}
          onAddMcp={openNewMcp}
          onAddA2aPeer={openNewA2aPeer}
          onToggleServicesYaml={() => showServicesYaml.set(!showServicesYaml())}
          onNewService={openNewService}
          onSaveServicesYaml={() => void handleSaveServicesYaml()}
          onRefreshServices={() => void store.catalog.refreshServices()}
        />
      </View>

      <ToolsPageModals
        connDialogOpen={connDialogOpen()}
        editingConn={editingConn()}
        onConnDialogChange={(open) => connDialogOpen.set(open)}
        toolDialogOpen={toolDialogOpen()}
        editingTool={editingTool()}
        onToolDialogChange={(open) => toolDialogOpen.set(open)}
        onToolSaved={(_toolName, isNew) => {
          if (isNew && toolSourceFilter() !== "all" && toolSourceFilter() !== "custom") {
            toolSourceFilter.set("custom");
          }
        }}
        mcpDialogOpen={mcpDialogOpen()}
        editingMcp={editingMcp()}
        onMcpDialogChange={(open) => mcpDialogOpen.set(open)}
        onMcpSaved={(serverName, isNew) => {
          if (isNew && toolSourceFilter() !== "all" && toolSourceFilter() !== "mcp") {
            toolSourceFilter.set("mcp");
          }
          if (isNew || expandedMcpName() === editingMcp()?.name) expandedMcpName.set(serverName);
        }}
        a2aDialogOpen={a2aDialogOpen()}
        editingA2aPeer={editingA2aPeer()}
        onA2aDialogChange={(open) => a2aDialogOpen.set(open)}
        onA2aSaved={(peerName, isNew) => {
          if (isNew && toolSourceFilter() !== "all" && toolSourceFilter() !== "a2a") {
            toolSourceFilter.set("a2a");
          }
          if (isNew || expandedA2aPeerName() === editingA2aPeer()?.name) expandedA2aPeerName.set(peerName);
        }}
        serviceDialogOpen={serviceDialogOpen()}
        editingService={editingService()}
        onServiceDialogChange={(open) => serviceDialogOpen.set(open)}
      />
    </View>
  );
}
