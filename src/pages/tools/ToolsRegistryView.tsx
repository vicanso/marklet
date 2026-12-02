import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatDuration } from "../../lib/time";
import type { McpServerStatus, UnifiedToolInfo, UnifiedToolSource } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  Column,
  colors,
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
  SearchField,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  Spinner,
  Switch,
  Textarea,
} from "../../ui";

export interface ToolSchemaField {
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

export function sourceLabel(src: UnifiedToolSource): string {
  if (src === "bash") return "bash";
  if (src === "http") return "http";
  if (typeof src === "object" && src && "ts" in src) return `ts:${src.ts.runtime}`;
  if (typeof src === "object" && src && "workflow" in src) return `workflow:${src.workflow}`;
  return `mcp:${src.mcp.server}`;
}

export function mcpServerNameOf(src: UnifiedToolSource): string | null {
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

export function extractSchemaFields(schema: unknown): ToolSchemaField[] {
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

export function initialFormValues(fields: ToolSchemaField[]): Record<string, string> {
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
      if (Array.isArray(parsed)) return { value: parsed };
    } catch {
      // fall through
    }
    return { value: raw, errorKind: "array" };
  }
  if (fieldType === "object") {
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) return { value: parsed };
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

export function parseFormArgs(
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

export function buildArgsFromForm(
  fields: ToolSchemaField[],
  values: Record<string, string>,
): Record<string, unknown> {
  return parseFormArgs(fields, values).args;
}

export function ToolsRegistryView(props: {
  mcpServers: McpServerStatus[];
  tools: UnifiedToolInfo[];
  filteredTools: UnifiedToolInfo[];
  localToolsCount: number;
  mcpToolsCount: number;
  toolSourceFilter: "all" | "local" | "mcp";
  toolSearch: string;
  selectedToolName: string | null;
  testInputMode: "form" | "json";
  showRawSchema: boolean;
  testFormValues: Record<string, string>;
  testArgsJson: string;
  testResult: { ok: boolean; output: string; latency_ms: number } | null;
  testing: boolean;
  reconnecting: string | null;
  togglingApproval: string | null;
  onToolSourceFilterChange: (v: "all" | "local" | "mcp") => void;
  onToolSearchChange: (v: string) => void;
  onEditMcp: (name: string) => void;
  onDeleteMcp: (name: string) => void;
  onReconnectMcp: (name: string) => void;
  onToggleTool: (name: string) => void;
  onToggleMcpApproval: (serverName: string, toolName: string, checked: boolean) => void;
  onEditTool: (name: string) => void;
  onDeleteTool: (name: string) => void;
  onSwitchTestInputMode: (mode: "form" | "json", schema: unknown) => void;
  onToggleRawSchema: () => void;
  onTestFormValueChange: (key: string, val: string) => void;
  onTestArgsJsonChange: (val: string) => void;
  onRunTest: (toolName: string, schema: unknown) => void;
}) {
  return (
    <Column max={780}>
      <SettingsGroup
        title={L("MCP servers", "MCP 服务")}
        hint={L(
          "Persistent stdio / streamable HTTP connections shared by every run.",
          "所有工作流运行共享的持久化 stdio / streamable HTTP 长连接。",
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
            value={props.toolSourceFilter}
            options={[
              { value: "all", label: L("All", "全部"), count: props.tools.length, testID: "tools-filter-all" },
              { value: "local", label: L("Local", "本地工具"), count: props.localToolsCount, testID: "tools-filter-local" },
              { value: "mcp", label: "MCP", count: props.mcpToolsCount, testID: "tools-filter-mcp" },
            ]}
            onChange={props.onToolSourceFilterChange}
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

        <SettingsGroup
          title={L("Tools", "已注册工具")}
          hint={L(
            "Bash, HTTP, TypeScript and MCP tools available to workflows.",
            "工作流可调用的 Bash、HTTP、TypeScript 与 MCP 工具。",
          )}
        >
          <>
            <If when={props.tools.length === 0}>
              <SettingsItem first>
                <Text style={{ fontSize: 13.5, color: colors.faint }}>
                  {L("No tools discovered yet", "暂未发现可用工具")}
                </Text>
              </SettingsItem>
            </If>
            <If when={props.tools.length > 0 && props.filteredTools.length === 0}>
              <SettingsItem first>
                <Text style={{ fontSize: 13.5, color: colors.faint }}>
                  {L("No tools match the current filter.", "没有匹配当前筛选条件的工具。")}
                </Text>
              </SettingsItem>
            </If>
            <Each of={props.filteredTools} key={(t) => t.name}>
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
                          onPress={() => props.onToggleTool(tool().name)}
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
                              disabled={props.togglingApproval === tool().name}
                              onChange={(checked) =>
                                props.onToggleMcpApproval(mcpServer()!, tool().name, checked)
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
                              onPress={() => props.onEditTool(tool().name)}
                            />
                            <IconButton
                              icon="trash"
                              label={L("Delete tool", "删除工具")}
                              size="sm"
                              testID={`delete-tool-${tool().name}`}
                              onPress={() => props.onDeleteTool(tool().name)}
                            />
                          </View>
                        </If>
                      </View>

                      <If when={props.selectedToolName === tool().name}>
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
                              value={props.testInputMode}
                              options={[
                                { value: "form", label: L("Form", "表单") },
                                { value: "json", label: "JSON" },
                              ]}
                              onChange={(nextMode) => props.onSwitchTestInputMode(nextMode, tool().parameters)}
                            />

                            <View
                              role="button"
                              testID="toggle-tool-schema-btn"
                              onPress={props.onToggleRawSchema}
                              hoverStyle={{ opacity: 0.8 }}
                              style={{ flexDirection: "row", alignItems: "center", gap: 4, paddingVertical: 2 }}
                            >
                              <Icon
                                name={props.showRawSchema ? "chevron-down" : "chevron"}
                                size={12}
                                tint={colors.faint}
                              />
                              <Text style={{ fontSize: 12, color: colors.muted }}>
                                {props.showRawSchema ? L("Hide Schema", "收起 Schema") : L("JSON Schema", "查看 Schema")}
                              </Text>
                            </View>
                          </View>

                          <If when={props.showRawSchema}>
                            <CodeBlock text={JSON.stringify(tool().parameters ?? {}, null, 2)} />
                          </If>

                          <If
                            when={props.testInputMode === "form"}
                            else={
                              <Textarea
                                monospace
                                minHeight={76}
                                value={props.testArgsJson}
                                onChange={props.onTestArgsJsonChange}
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
                                              value={props.testFormValues[field().name] ?? ""}
                                              placeholder={
                                                field().type === "array"
                                                  ? '["item1", "item2"]'
                                                  : field().type === "object"
                                                    ? '{"key": "value"}'
                                                    : field().type === "any"
                                                      ? L("string or JSON", "文本或 JSON")
                                                      : field().type
                                              }
                                              onChange={(val) => props.onTestFormValueChange(field().name, val)}
                                            />
                                          }
                                        >
                                          <SelectField
                                            value={props.testFormValues[field().name] || null}
                                            items={field().enumValues.map((v) => ({ value: v, title: v }))}
                                            onChange={(val) => props.onTestFormValueChange(field().name, val ?? "")}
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
                                        checked={props.testFormValues[field().name] === "true"}
                                        onChange={(checked) =>
                                          props.onTestFormValueChange(field().name, checked ? "true" : "false")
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
                              loading={props.testing}
                              testID="execute-tool-test-btn"
                              onPress={() => props.onRunTest(tool().name, tool().parameters)}
                            />
                          </View>

                          <If when={Boolean(props.testResult)}>
                            <View style={{ gap: 6 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                <Indicator status={props.testResult!.ok ? "done" : "error"} />
                                <Badge
                                  size="sm"
                                  variant={props.testResult!.ok ? "neutral" : "danger"}
                                  label={props.testResult!.ok ? L("OK", "成功") : L("Error", "失败")}
                                />
                                <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                  {formatDuration(props.testResult!.latency_ms)}
                                </Text>
                              </View>
                              <CodeBlock text={props.testResult!.output} />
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
  );
}
