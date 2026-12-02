import { Scroll, signal, Text, View } from "nsh";
import { McpEditorDialog } from "../components/McpEditorDialog";
import { ToolEditorDialog } from "../components/ToolEditorDialog";
import { L } from "../lib/i18n";
import { getEditorFontSize } from "../lib/preferences";
import { formatDuration } from "../lib/time";
import {
  deleteMcpServer,
  deleteTool,
  getMcpServerConfigs,
  getMcpServers,
  getSelectedToolsFile,
  getToolConfigFiles,
  getToolConfigs,
  getTools,
  getToolsYamlDraft,
  isSidebarOpen,
  loadToolsRawFile,
  reconnectMcpServer,
  saveToolsYaml,
  setSidebarOpen,
  setToolsYamlDraft,
  testToolExecution,
  upsertMcpServer,
} from "../store/appStore";
import type { McpServerConfig, ToolConfig, UnifiedToolSource } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  CodeEditor,
  Column,
  colors,
  confirmDestructiveAction,
  corner,
  duration,
  Field,
  fill,
  Icon,
  IconButton,
  Indicator,
  type IndicatorStatus,
  Input,
  mono,
  PageBar,
  pushToast,
  SearchField,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  Spinner,
  Switch,
  Textarea,
} from "../ui";

interface ToolSchemaField {
  name: string;
  type: "string" | "integer" | "number" | "boolean" | "array" | "object" | "any";
  description?: string;
  required: boolean;
  enumValues: string[];
  defaultValue?: unknown;
}

const KNOWN_SCHEMA_FIELD_TYPES = new Set<ToolSchemaField["type"]>([
  "string",
  "integer",
  "number",
  "boolean",
  "array",
  "object",
]);

function sourceLabel(src: UnifiedToolSource): string {
  if (src === "bash") return "bash";
  if (src === "http") return "http";
  if (typeof src === "object" && src && "ts" in src) return `ts:${src.ts.runtime}`;
  if (typeof src === "object" && src && "workflow" in src) return `workflow:${src.workflow}`;
  return `mcp:${src.mcp.server}`;
}

function mcpServerNameOf(src: UnifiedToolSource): string | null {
  if (typeof src === "object" && src && "mcp" in src) {
    return src.mcp.server;
  }
  return null;
}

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

function extractSchemaFields(schema: unknown): ToolSchemaField[] {
  if (!schema || typeof schema !== "object") return [];
  const obj = schema as {
    properties?: Record<string, Record<string, unknown>>;
    required?: unknown[];
  };
  if (!obj.properties || typeof obj.properties !== "object") return [];
  const requiredSet = new Set(
    Array.isArray(obj.required)
      ? obj.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(obj.properties).map(([name, def]) => {
    const rawType = typeof def?.type === "string" ? def.type : undefined;
    const type: ToolSchemaField["type"] =
      rawType && KNOWN_SCHEMA_FIELD_TYPES.has(rawType as ToolSchemaField["type"])
        ? (rawType as ToolSchemaField["type"])
        : "any";
    const enumValues = Array.isArray(def?.enum)
      ? def.enum.map((v) => String(v))
      : [];
    return {
      name,
      type,
      description: typeof def?.description === "string" ? def.description : undefined,
      required: requiredSet.has(name),
      enumValues,
      defaultValue: def?.default,
    };
  });
}

function initialFormValues(fields: ToolSchemaField[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const f of fields) {
    if (f.defaultValue !== undefined && f.defaultValue !== null) {
      out[f.name] = typeof f.defaultValue === "string" ? f.defaultValue : JSON.stringify(f.defaultValue);
    } else if (f.type === "boolean") {
      out[f.name] = "false";
    } else if (f.type === "array") {
      out[f.name] = "[]";
    } else if (f.type === "object") {
      out[f.name] = "{}";
    } else if (f.enumValues.length > 0) {
      out[f.name] = f.enumValues[0];
    } else if (f.name === "order_id") {
      out[f.name] = "ORD-2026001";
    } else if (f.name === "service") {
      out[f.name] = "checkout-api";
    } else {
      out[f.name] = "";
    }
  }
  return out;
}

function parseSingleFormArg(
  fieldType: ToolSchemaField["type"] | undefined,
  raw: string,
): { value: unknown; errorKind?: "array" | "object" } {
  if (fieldType === "boolean") {
    return { value: raw === "true" };
  }
  if (fieldType === "integer" || fieldType === "number") {
    const n = Number(raw);
    return { value: raw.trim() !== "" && Number.isFinite(n) ? n : raw };
  }
  const trimmed = raw.trim();
  if (fieldType === "array") {
    try {
      const parsed = JSON.parse(trimmed);
      if (Array.isArray(parsed)) {
        return { value: parsed };
      }
    } catch {
      // fall through
    }
    return { value: raw, errorKind: "array" };
  }
  if (fieldType === "object") {
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return { value: parsed };
      }
    } catch {
      // fall through
    }
    return { value: raw, errorKind: "object" };
  }
  if (fieldType === "any" && (trimmed.startsWith("[") || trimmed.startsWith("{"))) {
    try {
      return { value: JSON.parse(trimmed) };
    } catch {
      return { value: raw };
    }
  }
  return { value: raw };
}

function parseFormArgs(
  fields: ToolSchemaField[],
  values: Record<string, string>,
): { args: Record<string, unknown>; invalidField?: { name: string; kind: "array" | "object" } } {
  const byName = new Map(fields.map((f) => [f.name, f]));
  const args: Record<string, unknown> = {};
  let invalidField: { name: string; kind: "array" | "object" } | undefined;
  for (const [k, raw] of Object.entries(values)) {
    const def = byName.get(k);
    const parsed = parseSingleFormArg(def?.type, raw);
    args[k] = parsed.value;
    if (parsed.errorKind && !invalidField) {
      invalidField = { name: k, kind: parsed.errorKind };
    }
  }
  return { args, invalidField };
}

function buildArgsFromForm(
  fields: ToolSchemaField[],
  values: Record<string, string>,
): Record<string, unknown> {
  return parseFormArgs(fields, values).args;
}

export function ToolsMcpPage() {
  const tab = signal<"inspector" | "yaml">("inspector");
  const toolSearch = signal("");
  const toolSourceFilter = signal<"all" | "local" | "mcp">("all");
  const selectedToolName = signal<string | null>(null);
  const testInputMode = signal<"form" | "json">("form");
  const showRawSchema = signal(false);
  const testFormValues = signal<Record<string, string>>({});
  const testArgsJson = signal("{}");
  const testResult = signal<{ ok: boolean; output: string; latency_ms: number } | null>(null);
  const testing = signal(false);
  const reconnecting = signal<string | null>(null);
  const togglingApproval = signal<string | null>(null);
  const savingYaml = signal(false);

  const toolDialogOpen = signal(false);
  const editingTool = signal<ToolConfig | null>(null);
  const mcpDialogOpen = signal(false);
  const editingMcp = signal<McpServerConfig | null>(null);

  const isLocalSource = (src: UnifiedToolSource) =>
    src === "bash" || src === "http" || (typeof src === "object" && Boolean(src) && "ts" in src);

  const localToolsCount = () => getTools().filter((t) => isLocalSource(t.source)).length;
  const mcpToolsCount = () => getTools().filter((t) => !isLocalSource(t.source)).length;

  const filteredTools = () => {
    const mode = toolSourceFilter();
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
      await upsertMcpServer(
        {
          ...cfg,
          require_approval_tools: nextList,
        },
        cfg.name,
      );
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
    const fields = extractSchemaFields(tool?.parameters);
    const initForm = initialFormValues(fields);
    testFormValues.set(initForm);
    testArgsJson.set(JSON.stringify(buildArgsFromForm(fields, initForm), null, 2));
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
          <Column max={780}>
            <SettingsGroup
              title={L("MCP servers", "MCP 服务")}
              hint={L(
                "Persistent stdio / streamable HTTP connections shared by every run.",
                "所有工作流运行共享的持久化 stdio / streamable HTTP 长连接。",
              )}
            >
              <>
                <If when={getMcpServers().length === 0}>
                  <SettingsItem first>
                    <Text style={{ fontSize: 13.5, color: colors.faint }}>
                      {L("No MCP servers declared in config/tools.yaml", "config/tools.yaml 中尚未声明 MCP 服务")}
                    </Text>
                  </SettingsItem>
                </If>
                <Each of={getMcpServers()} key={(s) => s.name}>
                  {(srv, idx) => (
                    <SettingsItem first={idx() === 0}>
                      <View style={{ gap: 6 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                          <Indicator status={mcpIndicator(srv().state)} />
                          <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.text }}>
                            {srv().name}
                          </Text>
                          <Badge size="sm" label={srv().transport} variant="neutral" />
                          <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                            {L(`${srv().tools.length} tools`, `${srv().tools.length} 个工具`)}
                          </Text>
                          <View style={{ flex: 1 }} />
                          <IconButton
                            icon="edit"
                            label={L("Edit MCP", "编辑服务")}
                            size="sm"
                            testID={`edit-mcp-${srv().name}`}
                            onPress={() => openEditMcp(srv().name)}
                          />
                          <IconButton
                            icon="trash"
                            label={L("Remove MCP", "移除服务")}
                            size="sm"
                            testID={`delete-mcp-${srv().name}`}
                            onPress={() => void handleDeleteMcp(srv().name)}
                          />
                          <If
                            when={reconnecting() !== srv().name}
                            else={<Spinner size={14} tint={colors.muted} />}
                          >
                            <IconButton
                              icon="refresh"
                              label={L("Reconnect", "重新连接")}
                              size="sm"
                              onPress={() => void handleReconnect(srv().name)}
                            />
                          </If>
                        </View>
                        <If when={Boolean(srv().last_error)}>
                          <Text style={{ fontSize: 12.5, color: colors.danger }}>
                            {srv().last_error!}
                          </Text>
                        </If>
                      </View>
                    </SettingsItem>
                  )}
                </Each>
              </>
            </SettingsGroup>

            <View style={{ gap: 10 }}>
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
                  value={toolSourceFilter()}
                  options={[
                    { value: "all", label: L("All", "全部"), count: getTools().length, testID: "tools-filter-all" },
                    { value: "local", label: L("Local", "本地工具"), count: localToolsCount(), testID: "tools-filter-local" },
                    { value: "mcp", label: "MCP", count: mcpToolsCount(), testID: "tools-filter-mcp" },
                  ]}
                  onChange={(v) => toolSourceFilter.set(v)}
                />
                <SearchField
                  testID="tools-search-input"
                  value={toolSearch()}
                  placeholder={L("Search tools…", "搜索工具名称、说明或来源…")}
                  onChange={(val) => toolSearch.set(val)}
                  onSubmit={() => {}}
                  onClear={() => toolSearch.set("")}
                  style={{ width: 240 }}
                />
              </View>

              <SettingsGroup
                title={L("Tools", "已注册工具")}
                hint={L(
                  "Bash, HTTP, TypeScript and MCP tools available to workflows.",
                  "工作流可调用的 Bash、HTTP、TypeScript 与 MCP 工具。",
                )}
              >
                <>
                  <If when={getTools().length === 0}>
                    <SettingsItem first>
                      <Text style={{ fontSize: 13.5, color: colors.faint }}>
                        {L("No tools discovered yet", "暂未发现可用工具")}
                      </Text>
                    </SettingsItem>
                  </If>
                  <If when={getTools().length > 0 && filteredTools().length === 0}>
                    <SettingsItem first>
                      <Text style={{ fontSize: 13.5, color: colors.faint }}>
                        {L("No tools match the current filter.", "没有匹配当前筛选条件的工具。")}
                      </Text>
                    </SettingsItem>
                  </If>
                  <Each of={filteredTools()} key={(t) => t.name}>
                  {(tool, idx) => {
                    const editable = () => {
                      const src = tool().source;
                      return (
                        src === "bash" ||
                        src === "http" ||
                        (typeof src === "object" && Boolean(src) && "ts" in src)
                      );
                    };
                    const mcpServer = () => mcpServerNameOf(tool().source);
                    const schemaFields = () => extractSchemaFields(tool().parameters);
                    return (
                      <SettingsItem first={idx() === 0}>
                        <View style={{ gap: 8 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <View
                              role="button"
                              testID={`tool-row-${tool().name}`}
                              accessibilityLabel={tool().name}
                              onPress={() => handleToggleTool(tool().name)}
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
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                <If
                                  when={Boolean(tool().display_name)}
                                  else={
                                    <Text style={{ fontFamily: mono, fontSize: 14, fontWeight: "500", color: colors.text }}>
                                      {tool().name}
                                    </Text>
                                  }
                                >
                                  <>
                                    <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                                      {tool().display_name!}
                                    </Text>
                                    <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                                      {tool().name}
                                    </Text>
                                  </>
                                </If>
                                <Badge size="sm" variant="neutral" label={sourceLabel(tool().source)} />
                                <If when={tool().require_approval}>
                                  <Badge size="sm" variant="warn" label={L("Approval", "需审批")} />
                                </If>
                              </View>
                              <Text style={{ fontSize: 13, color: colors.muted, numberOfLines: 1 }}>
                                {tool().description}
                              </Text>
                            </View>

                            {/* Inline approval toggle for MCP tools */}
                            <If when={Boolean(mcpServer())}>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0, paddingLeft: 4 }}>
                                <Text style={{ fontSize: 12, color: colors.muted }}>
                                  {L("Approval", "需审批")}
                                </Text>
                                <Switch
                                  testID={`mcp-approval-switch-${tool().name}`}
                                  label={L(`Require approval for ${tool().name}`, `为 ${tool().name} 开启人工审批`)}
                                  checked={tool().require_approval}
                                  disabled={togglingApproval() === tool().name}
                                  onChange={(checked) =>
                                    void handleToggleMcpApproval(mcpServer()!, tool().name, checked)
                                  }
                                />
                              </View>
                            </If>

                            <If when={editable()}>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
                                <IconButton
                                  icon="edit"
                                  label={L("Edit tool", "编辑工具")}
                                  size="sm"
                                  testID={`edit-tool-${tool().name}`}
                                  onPress={() => openEditTool(tool().name)}
                                />
                                <IconButton
                                  icon="trash"
                                  label={L("Delete tool", "删除工具")}
                                  size="sm"
                                  testID={`delete-tool-${tool().name}`}
                                  onPress={() => void handleDeleteTool(tool().name)}
                                />
                              </View>
                            </If>
                          </View>

                          <If when={selectedToolName() === tool().name}>
                            <View
                              style={{
                                marginTop: 4,
                                padding: 12,
                                borderRadius: corner.field,
                                borderCurve: "continuous",
                                borderWidth: 1,
                                borderColor: cardEdge(),
                                backgroundColor: alpha(colors.text, 0.025),
                                gap: 12,
                              }}
                            >
                              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                                <Segmented
                                  size="small"
                                  value={testInputMode()}
                                  options={[
                                    { value: "form", label: L("Form", "表单") },
                                    { value: "json", label: "JSON" },
                                  ]}
                                  onChange={(nextMode) => {
                                    if (nextMode === "json") {
                                      testArgsJson.set(
                                        JSON.stringify(
                                          buildArgsFromForm(schemaFields(), testFormValues()),
                                          null,
                                          2,
                                        ),
                                      );
                                    } else {
                                      try {
                                        const parsed = JSON.parse(testArgsJson()) as Record<string, unknown>;
                                        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
                                          const next: Record<string, string> = {};
                                          for (const f of schemaFields()) {
                                            const v = parsed[f.name];
                                            if (v === undefined || v === null) {
                                              next[f.name] = "";
                                            } else {
                                              next[f.name] = typeof v === "string" ? v : JSON.stringify(v);
                                            }
                                          }
                                          testFormValues.set(next);
                                        }
                                      } catch {
                                        // keep current form values if raw JSON is malformed
                                      }
                                    }
                                    testInputMode.set(nextMode);
                                  }}
                                />

                                <View
                                  role="button"
                                  testID="toggle-tool-schema-btn"
                                  onPress={() => showRawSchema.set(!showRawSchema())}
                                  hoverStyle={{ opacity: 0.8 }}
                                  style={{ flexDirection: "row", alignItems: "center", gap: 4, paddingVertical: 2 }}
                                >
                                  <Icon
                                    name={showRawSchema() ? "chevron-down" : "chevron"}
                                    size={12}
                                    tint={colors.faint}
                                  />
                                  <Text style={{ fontSize: 12, color: colors.muted }}>
                                    {showRawSchema() ? L("Hide Schema", "收起 Schema") : L("JSON Schema", "查看 Schema")}
                                  </Text>
                                </View>
                              </View>

                              <If when={showRawSchema()}>
                                <CodeBlock text={JSON.stringify(tool().parameters ?? {}, null, 2)} />
                              </If>

                              <If
                                when={testInputMode() === "form"}
                                else={
                                  <Textarea
                                    monospace
                                    minHeight={76}
                                    value={testArgsJson()}
                                    onChange={(val) => testArgsJson.set(val)}
                                  />
                                }
                              >
                                <View style={{ gap: 10 }}>
                                  <If when={schemaFields().length === 0}>
                                    <Text style={{ fontSize: 12.5, color: colors.muted }}>
                                      {L("This tool takes no parameters.", "此工具无需传入参数。")}
                                    </Text>
                                  </If>
                                  <Each of={schemaFields()} key={(f) => f.name}>
                                    {(field) => (
                                      <If
                                        when={field().type === "boolean"}
                                        else={
                                          <Field
                                            label={field().name}
                                            required={field().required}
                                            description={field().description}
                                          >
                                            <If
                                              when={field().enumValues.length > 0}
                                              else={
                                                <Input
                                                  value={testFormValues()[field().name] ?? ""}
                                                  placeholder={
                                                    field().type === "array"
                                                      ? '["item1", "item2"]'
                                                      : field().type === "object"
                                                        ? '{"key": "value"}'
                                                        : field().type === "any"
                                                          ? L("string or JSON", "文本或 JSON")
                                                          : field().type
                                                  }
                                                  onChange={(val) =>
                                                    testFormValues.update((prev) => ({
                                                      ...prev,
                                                      [field().name]: val,
                                                    }))
                                                  }
                                                />
                                              }
                                            >
                                              <SelectField
                                                value={testFormValues()[field().name] || null}
                                                items={field().enumValues.map((v) => ({ value: v, title: v }))}
                                                onChange={(val) =>
                                                  testFormValues.update((prev) => ({
                                                    ...prev,
                                                    [field().name]: val ?? "",
                                                  }))
                                                }
                                              />
                                            </If>
                                          </Field>
                                        }
                                      >
                                        <View
                                          style={{
                                            flexDirection: "row",
                                            alignItems: "center",
                                            justifyContent: "space-between",
                                            gap: 10,
                                          }}
                                        >
                                          <View style={{ flex: 1, minWidth: 0 }}>
                                            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                                              {field().name}
                                            </Text>
                                            <If when={Boolean(field().description)}>
                                              <Text style={{ fontSize: 12, color: colors.faint }}>
                                                {field().description!}
                                              </Text>
                                            </If>
                                          </View>
                                          <Switch
                                            checked={testFormValues()[field().name] === "true"}
                                            onChange={(checked) =>
                                              testFormValues.update((prev) => ({
                                                ...prev,
                                                [field().name]: checked ? "true" : "false",
                                              }))
                                            }
                                          />
                                        </View>
                                      </If>
                                    )}
                                  </Each>
                                </View>
                              </If>

                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                <Button
                                  size="sm"
                                  variant="primary"
                                  icon="play"
                                  label={L("Execute", "调试执行")}
                                  loading={testing()}
                                  testID="execute-tool-test-btn"
                                  onPress={() => void handleRunTest(tool().name, tool().parameters)}
                                />
                              </View>

                              <If when={Boolean(testResult())}>
                                <View style={{ gap: 6 }}>
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                    <Indicator status={testResult()!.ok ? "done" : "error"} />
                                    <Badge
                                      size="sm"
                                      variant={testResult()!.ok ? "neutral" : "danger"}
                                      label={testResult()!.ok ? L("OK", "成功") : L("Error", "失败")}
                                    />
                                    <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                      {formatDuration(testResult()!.latency_ms)}
                                    </Text>
                                  </View>
                                  <CodeBlock text={testResult()!.output} />
                                </View>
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
            </View>
          </Column>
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
      />
    </View>
  );
}
