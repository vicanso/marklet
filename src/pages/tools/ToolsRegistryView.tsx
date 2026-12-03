import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { ToolTestResult, UnifiedToolInfo } from "../../store/types";
import {
  alpha,
  Badge,
  colors,
  Column,
  corner,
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
import {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  isEditableToolSource,
  mcpServerNameOf,
  parseFormArgs,
  sourceLabel,
  type ToolSchemaField,
} from "./toolRegistryUtils";
import { ToolTestFormSection } from "./ToolTestFormSection";

export {
  buildArgsFromForm,
  extractSchemaFields,
  initialFormValues,
  isBuiltinToolSource,
  isEditableToolSource,
  mcpServerNameOf,
  parseFormArgs,
  sourceLabel,
  type ToolSchemaField,
};

function ToolRowEntry(props: {
  tool: UnifiedToolInfo;
  first: boolean;
  readOnlyGroup?: boolean;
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
  const schemaFields = () => extractSchemaFields(props.tool.parameters);

  return (
    <SettingsItem first={props.first}>
      <View style={{ gap: 8 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View
            role="button"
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
              <If when={isBuiltinToolSource(props.tool.source)}>
                <Badge size="sm" variant="neutral" label={L("Read-only", "只读")} />
              </If>
              <If when={props.tool.require_approval}>
                <Badge size="sm" variant="warn" label={L("Approval", "需审批")} />
              </If>
            </View>
            <Text style={{ fontSize: 13, color: colors.muted, numberOfLines: 1 }}>
              {props.tool.description}
            </Text>
          </View>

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

        <If when={props.selectedToolName === props.tool.name}>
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
  tools: UnifiedToolInfo[];
  builtinTools: UnifiedToolInfo[];
  filteredTools: UnifiedToolInfo[];
  localToolsCount: number;
  mcpToolsCount: number;
  toolSourceFilter: string;
  toolSearch: string;
  selectedToolName: string | null;
  testInputMode: "form" | "json";
  showRawSchema: boolean;
  testFormValues: Record<string, string>;
  testArgsJson: string;
  testResult: ToolTestResult | null;
  testing: boolean;
  togglingApproval: string | null;
  onToolSourceFilterChange: (v: string) => void;
  onToolSearchChange: (v: string) => void;
  onToggleTool: (name: string) => void;
  onToggleMcpApproval: (serverName: string, fullToolName: string, checked: boolean) => void;
  onEditTool: (toolName: string) => void;
  onDeleteTool: (toolName: string) => void;
  onSwitchTestInputMode: (mode: "form" | "json", schema: unknown) => void;
  onToggleRawSchema: () => void;
  onTestFormValueChange: (key: string, val: string) => void;
  onTestArgsJsonChange: (val: string) => void;
  onRunTest: (toolName: string, schema: unknown) => void;
}) {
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
            { value: "all", label: L("All", "全部"), count: props.tools.length, testID: "tools-filter-all" },
            { value: "local", label: L("Custom & Local", "自定义与连接"), count: props.localToolsCount, testID: "tools-filter-local" },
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

      <If when={props.toolSourceFilter !== "mcp" && props.builtinTools.length > 0}>
        <SettingsGroup
          testID="tools-builtin-group"
          title={L("Built-in Tools", "内置工具（只读）")}
          hint={L(
            "Core utilities bundled with Marklet. Read-only and always available to workflows.",
            "Marklet 内置的标准实用工具，不可编辑或删除，随时可供工作流调用。",
          )}
        >
          <>
            <Each of={props.builtinTools} key={(t) => t.name}>
              {(tool, idx) => (
                <ToolRowEntry
                  tool={tool()}
                  first={idx() === 0}
                  readOnlyGroup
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

      <SettingsGroup
        testID="tools-registered-group"
        title={L("Tools", "已注册工具")}
        hint={L(
          "Bash, HTTP, SQL, TypeScript, Connection, and MCP tools registered in this workspace.",
          "当前工作区注册的 Bash、HTTP、SQL、TypeScript、连接及 MCP 工具。",
        )}
      >
        <>
          <If when={props.filteredTools.length === 0}>
            <SettingsItem first>
              <Text style={{ fontSize: 13.5, color: colors.faint }}>
                {props.tools.length === 0
                  ? L("No tools discovered yet", "暂未发现可用工具")
                  : L("No tools match the current filter.", "没有匹配当前筛选条件的工具。")}
              </Text>
            </SettingsItem>
          </If>
          <Each of={props.filteredTools} key={(t) => t.name}>
            {(tool, idx) => (
              <ToolRowEntry
                tool={tool()}
                first={idx() === 0}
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
    </Column>
  );
}
