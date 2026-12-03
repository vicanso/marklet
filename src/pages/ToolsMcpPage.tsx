import { Scroll, signal, View } from "nsh";
import { McpEditorDialog } from "../components/McpEditorDialog";
import { ToolEditorDialog } from "../components/ToolEditorDialog";
import { L } from "../lib/i18n";
import {
  getEditorFontSize,
  getToolsSourceFilter,
  setToolsSourceFilter,
  type ToolsSourceFilter,
} from "../lib/preferences";
import {
  deleteMcpServer,
  deleteTool,
  getMcpServerConfigs,
  getMcpServers,
  getSandboxAllowedHosts,
  getSelectedToolsFile,
  getToolConfigFiles,
  getToolConfigs,
  getTools,
  getToolsYamlDraft,
  isSidebarOpen,
  loadToolsRawFile,
  reconnectMcpServer,
  saveSandboxAllowedHosts,
  saveToolsYaml,
  setSidebarOpen,
  setToolsYamlDraft,
  testToolExecution,
  upsertMcpServer,
} from "../store/appStore";
import type { McpServerConfig, ToolConfig, UnifiedToolSource } from "../store/types";
import {
  Button,
  CodeEditor,
  confirmDestructiveAction,
  PageBar,
  pushToast,
  Segmented,
  SelectField,
} from "../ui";
import {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  parseFormArgs,
  sourceLabel,
  ToolsRegistryView,
} from "./tools/ToolsRegistryView";

export function ToolsMcpPage() {
  const tab = signal<"inspector" | "yaml">("inspector");
  const toolSearch = signal("");
  const selectedToolName = signal<string | null>(null);
  const testInputMode = signal<"form" | "json">("form");
  const showRawSchema = signal(false);
  const testFormValues = signal<Record<string, string>>({});
  const testArgsJson = signal("{}");
  const testResult = signal<{ ok: boolean; output: string; latency_ms: number } | null>(null);
  const testing = signal(false);
  const expandedMcpName = signal<string | null>(null);
  const reconnecting = signal<string | null>(null);
  const togglingApproval = signal<string | null>(null);
  const savingYaml = signal(false);
  const savingSandboxHosts = signal(false);

  const toolDialogOpen = signal(false);
  const editingTool = signal<ToolConfig | null>(null);
  const mcpDialogOpen = signal(false);
  const editingMcp = signal<McpServerConfig | null>(null);

  const isLocalSource = (src: UnifiedToolSource) =>
    src === "bash" || src === "http" || (typeof src === "object" && Boolean(src) && "ts" in src);

  const localToolsCount = () => getTools().filter((t) => isLocalSource(t.source)).length;
  const mcpToolsCount = () => getTools().filter((t) => !isLocalSource(t.source)).length;

  const filteredTools = () => {
    const mode = getToolsSourceFilter();
    const q = toolSearch().trim().toLowerCase();
    return getTools().filter((t) => {
      if (mode === "local" && !isLocalSource(t.source)) return false;
      if (mode === "mcp" && isLocalSource(t.source)) return false;
      if (!q) return true;
      return (
        t.name.toLowerCase().includes(q) ||
        (t.display_name ?? "").toLowerCase().includes(q) ||
        t.description.toLowerCase().includes(q) ||
        sourceLabel(t.source).toLowerCase().includes(q)
      );
    });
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
    const confirmed = await confirmDestructiveAction({
      title: L(`Delete tool "${toolName}"?`, `删除工具“${toolName}”？`),
      description: L(
        "Removes this tool from config/tools.yaml immediately.",
        "将从 config/tools.yaml 中移除该工具配置，并立即生效。",
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    try {
      await deleteTool(toolName);
      if (selectedToolName() === toolName) selectedToolName.set(null);
    } catch (err) {
      pushToast({
        title: L(`Failed to delete ${toolName}`, `删除工具 ${toolName} 失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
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
    const confirmed = await confirmDestructiveAction({
      title: L(`Remove MCP server "${serverName}"?`, `删除 MCP 服务“${serverName}”？`),
      description: L(
        "Disconnects this server and removes it from config/tools.yaml.",
        "将断开连接并从 config/tools.yaml 中移除该服务。",
      ),
      confirmLabel: L("Remove", "移除"),
    });
    if (!confirmed) return;
    try {
      await deleteMcpServer(serverName);
      if (expandedMcpName() === serverName) expandedMcpName.set(null);
    } catch (err) {
      pushToast({
        title: L(`Failed to remove ${serverName}`, `删除 MCP 服务 ${serverName} 失败`),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleToggleMcpApproval = async (
    serverName: string,
    fullToolName: string,
    requireApproval: boolean,
  ) => {
    if (togglingApproval()) return;
    const cfg = getMcpServerConfigs().find((s) => s.name === serverName);
    if (!cfg) {
      pushToast({
        title: L(`MCP server "${serverName}" config not found`, `未找到 MCP 服务 ${serverName} 的配置`),
        tone: "danger",
      });
      return;
    }
    const shortName = fullToolName.startsWith(`${serverName}.`)
      ? fullToolName.slice(serverName.length + 1)
      : fullToolName;
    const existing = (cfg.require_approval_tools ?? []).filter(
      (name) => name !== shortName && name !== fullToolName,
    );
    const nextList = requireApproval ? [...existing, shortName] : existing;
    togglingApproval.set(fullToolName);
    try {
      await upsertMcpServer({ ...cfg, require_approval_tools: nextList }, cfg.name);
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

  const handleToggleMcp = (serverName: string) => {
    expandedMcpName.set(expandedMcpName() === serverName ? null : serverName);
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
    const fields = extractSchemaFields(tool?.parameters);
    const initForm = initialFormValues(fields);
    testFormValues.set(initForm);
    testArgsJson.set(JSON.stringify(buildArgsFromForm(fields, initForm), null, 2));
  };

  const handleInspectMcpTool = (qualifiedName: string) => {
    if (getToolsSourceFilter() === "local") {
      setToolsSourceFilter("all");
    }
    if (
      toolSearch().trim().length > 0 &&
      !filteredTools().some((t) => t.name === qualifiedName)
    ) {
      toolSearch.set("");
    }
    if (selectedToolName() !== qualifiedName) {
      handleToggleTool(qualifiedName);
    }
  };

  const handleSwitchTestInputMode = (nextMode: "form" | "json", schema: unknown) => {
    const fields = extractSchemaFields(schema);
    if (nextMode === "json") {
      testArgsJson.set(JSON.stringify(buildArgsFromForm(fields, testFormValues()), null, 2));
    } else {
      try {
        const parsed = JSON.parse(testArgsJson()) as Record<string, unknown>;
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          const next: Record<string, string> = {};
          for (const f of fields) {
            const v = parsed[f.name];
            next[f.name] = v === undefined || v === null ? "" : typeof v === "string" ? v : JSON.stringify(v);
          }
          testFormValues.set(next);
        }
      } catch {
        // keep current form values if raw JSON is malformed
      }
    }
    testInputMode.set(nextMode);
  };

  const handleRunTest = async (toolName: string, schema: unknown) => {
    if (testing()) return;
    const fields = extractSchemaFields(schema);
    let args: unknown;
    if (testInputMode() === "json") {
      try {
        args = JSON.parse(testArgsJson());
      } catch (err) {
        pushToast({
          title: L("Invalid test arguments JSON", "测试参数 JSON 格式无效"),
          description: err instanceof Error ? err.message : String(err),
          tone: "danger",
        });
        return;
      }
    } else {
      const parsed = parseFormArgs(fields, testFormValues());
      if (parsed.invalidField) {
        const { name: paramName, kind } = parsed.invalidField;
        pushToast({
          title:
            kind === "array"
              ? L(`Invalid JSON array for parameter ${paramName}`, `参数 ${paramName} 必须是有效的 JSON 数组`)
              : L(`Invalid JSON object for parameter ${paramName}`, `参数 ${paramName} 必须是有效的 JSON 对象`),
          tone: "danger",
        });
        return;
      }
      args = parsed.args;
    }

    testing.set(true);
    try {
      const res = await testToolExecution(toolName, args);
      testResult.set(res);
    } catch (err) {
      testResult.set({
        ok: false,
        output: err instanceof Error ? err.message : String(err),
        latency_ms: 0,
      });
    } finally {
      testing.set(false);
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

  const handleSaveYaml = async () => {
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
      <PageBar
        title={L("Tools & MCP", "工具与 MCP")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={tab()}
            options={[
              { value: "inspector", label: L("Registry", "工具列表"), testID: "tools-tab-inspector" },
              { value: "yaml", label: "tools.yaml", testID: "tools-tab-yaml" },
            ]}
            onChange={(id) => tab.set(id)}
          />
          <If
            when={tab() === "yaml"}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Button
                  size="sm"
                  variant="outline"
                  icon="plus"
                  label={L("Add MCP", "添加 MCP")}
                  testID="add-mcp-btn"
                  onPress={openNewMcp}
                />
                <Button
                  size="sm"
                  variant="primary"
                  icon="plus"
                  label={L("New tool", "新建工具")}
                  testID="add-tool-btn"
                  onPress={openNewTool}
                />
              </View>
            }
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <View style={{ width: 210 }}>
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
                loading={savingYaml()}
                onPress={() => void handleSaveYaml()}
              />
            </View>
          </If>
        </>
      </PageBar>

      <If
        when={tab() === "inspector"}
        else={
          <CodeEditor
            flex
            language="yaml"
            fontSize={getEditorFontSize()}
            value={getToolsYamlDraft()}
            onChange={(val) => setToolsYamlDraft(val)}
          />
        }
      >
        <Scroll style={{ flex: 1 }}>
          <ToolsRegistryView
            mcpServers={getMcpServers()}
            sandboxAllowedHosts={getSandboxAllowedHosts()}
            savingSandboxHosts={savingSandboxHosts()}
            tools={getTools()}
            filteredTools={filteredTools()}
            localToolsCount={localToolsCount()}
            mcpToolsCount={mcpToolsCount()}
            toolSourceFilter={getToolsSourceFilter()}
            toolSearch={toolSearch()}
            expandedMcpName={expandedMcpName()}
            selectedToolName={selectedToolName()}
            testInputMode={testInputMode()}
            showRawSchema={showRawSchema()}
            testFormValues={testFormValues()}
            testArgsJson={testArgsJson()}
            testResult={testResult()}
            testing={testing()}
            reconnecting={reconnecting()}
            togglingApproval={togglingApproval()}
            onToolSourceFilterChange={(v) => setToolsSourceFilter(v as ToolsSourceFilter)}
            onToolSearchChange={(val) => toolSearch.set(val)}
            onToggleMcp={handleToggleMcp}
            onEditMcp={openEditMcp}
            onDeleteMcp={(name) => void handleDeleteMcp(name)}
            onReconnectMcp={(name) => void handleReconnect(name)}
            onInspectMcpTool={handleInspectMcpTool}
            onSaveSandboxHosts={(hosts) => void handleSaveSandboxHosts(hosts)}
            onToggleTool={handleToggleTool}
            onToggleMcpApproval={(srv, tname, checked) => void handleToggleMcpApproval(srv, tname, checked)}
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
      </If>

      <ToolEditorDialog
        open={toolDialogOpen()}
        initial={editingTool()}
        onOpenChange={(open) => toolDialogOpen.set(open)}
      />
      <McpEditorDialog
        open={mcpDialogOpen()}
        initial={editingMcp()}
        onOpenChange={(open) => mcpDialogOpen.set(open)}
        onSaved={(serverName, isNew) => {
          if (isNew || expandedMcpName() === editingMcp()?.name) {
            expandedMcpName.set(serverName);
          }
        }}
      />
    </View>
  );
}
