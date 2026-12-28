import { Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import type { StepDefinition, UnifiedToolInfo } from "../../../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  colors,
  corner,
  Field,
  mono,
  ToggleChip,
  ToggleChipGroup,
} from "../../../ui";
import {
  groupA2aTools,
  groupConnectionTools,
  groupMcpTools,
  isBuiltinTool,
  isCustomWorkspaceTool,
  isToolAllowedByWhitelist,
  toggleMcpWildcardInWhitelist,
  toggleToolInWhitelist,
} from "../helpers/toolHelpers";

function WildcardToolGroupCard(props: {
  badgeLabel: string;
  groupName: string;
  tools: UnifiedToolInfo[];
  whitelist: string[] | undefined;
  wildcardTestID: string;
  onToggleWildcard: (prefix: string, groupToolNames: string[]) => void;
  onToggleTool: (toolName: string, prefix: string | null, groupToolNames: string[]) => void;
}) {
  const toolNames = () => props.tools.map((t) => t.name);
  const hasWildcard = () => (props.whitelist ?? []).includes(`${props.groupName}.*`);
  const selectedCount = () =>
    props.tools.filter((t) =>
      isToolAllowedByWhitelist(props.whitelist, t.name, props.groupName),
    ).length;

  return (
    <View
      style={{
        padding: 8,
        gap: 8,
        borderRadius: corner.control,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: hasWildcard() ? alpha(colors.info, 0.4) : cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Badge size="sm" variant="neutral" label={props.badgeLabel} />
          <Text
            style={{
              fontFamily: mono,
              fontSize: 12.5,
              fontWeight: "600",
              color: colors.text,
            }}
          >
            {props.groupName}
          </Text>
          <Text
            style={{
              fontSize: 11.5,
              fontVariant: ["tabular-nums"],
              color: colors.faint,
            }}
          >
            {`${selectedCount()}/${props.tools.length}`}
          </Text>
        </View>
        <ToggleChip
          size="xs"
          showCheck
          monospace
          testID={props.wildcardTestID}
          accessibilityLabel={`${props.groupName}.*`}
          pressed={hasWildcard()}
          label={
            hasWildcard()
              ? L(`${props.groupName}.* (All)`, `${props.groupName}.*（全部）`)
              : L(`Allow all (${props.groupName}.*)`, `允许全部 (${props.groupName}.*)`)
          }
          onChange={() => props.onToggleWildcard(props.groupName, toolNames())}
        />
      </View>

      <ToggleChipGroup>
        <Each of={props.tools} key={(t) => t.name}>
          {(tool) => {
            const shortLabel = () => {
              const prefix = `${props.groupName}.`;
              return tool().name.startsWith(prefix)
                ? tool().name.slice(prefix.length)
                : tool().name;
            };
            return (
              <ToggleChip
                showCheck
                monospace
                testID={`wf-tool-pill-${tool().name}`}
                accessibilityLabel={tool().name}
                pressed={isToolAllowedByWhitelist(props.whitelist, tool().name, props.groupName)}
                label={shortLabel()}
                trailingIcon={tool().require_approval ? "shield" : undefined}
                trailingTint={colors.warn}
                onChange={() => props.onToggleTool(tool().name, props.groupName, toolNames())}
              />
            );
          }}
        </Each>
      </ToggleChipGroup>
    </View>
  );
}

import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "../../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./InlineFieldDiagnosticCallout";

export function LlmAllowedToolsPicker(props: {
  tools: UnifiedToolInfo[];
  whitelist: string[] | undefined;
  fieldDiagnostic?: FieldDiagnosticSummary;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  onUpdateTools: (nextTools: string[] | undefined) => void;
}) {
  const builtinTools = () => props.tools.filter(isBuiltinTool);
  const connectionGroups = () => groupConnectionTools(props.tools);
  const customTools = () => props.tools.filter(isCustomWorkspaceTool);
  const mcpGroups = () => groupMcpTools(props.tools);
  const a2aGroups = () => groupA2aTools(props.tools);

  const toggleAllowedTool = (
    toolName: string,
    groupPrefix: string | null = null,
    groupToolNames: string[] = [],
  ) => {
    const allNames = props.tools.map((t) => t.name);
    props.onUpdateTools(
      toggleToolInWhitelist(props.whitelist, toolName, groupPrefix, groupToolNames, allNames),
    );
  };

  const toggleGroupWildcard = (groupPrefix: string, groupToolNames: string[]) => {
    props.onUpdateTools(
      toggleMcpWildcardInWhitelist(props.whitelist, groupPrefix, groupToolNames),
    );
  };

  return (
    <Field
      label={L("Allowed tools (whitelist)", "允许调用的工具（白名单）")}
      description={L(
        "Grouped by Built-in, Connections, Custom, and MCP. Toggle individual tools or group wildcards.",
        "按内置、连接、自定义与 MCP 分组选择工具白名单；支持一键开启分组通配符。",
      )}
    >
      <View style={{ gap: 8 }}>
        <InlineFieldDiagnosticCallout
          summary={props.fieldDiagnostic}
          onApplyQuickFix={props.onApplyQuickFix}
          testIDPrefix="wf-diag-step-tools"
        />
        <If
          when={props.tools.length > 0}
          else={
            <Text style={{ fontSize: 12.5, color: colors.faint }}>
              {L("No tools registered in this workspace.", "当前工作区尚未配置工具。")}
            </Text>
          }
        >
        <View style={{ gap: 10 }}>
          <If when={(props.whitelist ?? []).includes("*")}>
            <ToggleChipGroup>
              <ToggleChip
                showCheck
                monospace
                testID="wf-tool-wildcard-all"
                accessibilityLabel="*"
                pressed
                label={L("All tools (*)", "全部工具 (*)")}
                onChange={() =>
                  props.onUpdateTools((props.whitelist ?? []).filter((t) => t !== "*"))
                }
              />
            </ToggleChipGroup>
          </If>

          <If when={builtinTools().length > 0}>
            <View testID="wf-tools-group-builtin" style={{ gap: 6 }}>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                {L("Built-in", "内置")}
              </Text>
              <WildcardToolGroupCard
                badgeLabel={L("Built-in", "内置")}
                groupName="builtin"
                tools={builtinTools()}
                whitelist={props.whitelist}
                wildcardTestID="wf-builtin-wildcard"
                onToggleWildcard={toggleGroupWildcard}
                onToggleTool={toggleAllowedTool}
              />
            </View>
          </If>

          <If when={connectionGroups().length > 0}>
            <View testID="wf-tools-group-connections" style={{ gap: 6 }}>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                {L("Connections", "连接")}
              </Text>
              <Each of={connectionGroups()} key={(g) => g.connection}>
                {(group) => (
                  <WildcardToolGroupCard
                    badgeLabel={(group().kind ?? "conn").toUpperCase()}
                    groupName={group().connection}
                    tools={group().tools}
                    whitelist={props.whitelist}
                    wildcardTestID={`wf-conn-wildcard-${group().connection}`}
                    onToggleWildcard={toggleGroupWildcard}
                    onToggleTool={toggleAllowedTool}
                  />
                )}
              </Each>
            </View>
          </If>

          <If when={customTools().length > 0}>
            <View testID="wf-tools-group-custom" style={{ gap: 6 }}>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                {L("Custom", "自定义")}
              </Text>
              <ToggleChipGroup>
                <Each of={customTools()} key={(t) => t.name}>
                  {(tool) => (
                    <ToggleChip
                      showCheck
                      monospace
                      testID={`wf-tool-pill-${tool().name}`}
                      accessibilityLabel={tool().name}
                      pressed={isToolAllowedByWhitelist(props.whitelist, tool().name, null)}
                      label={tool().name}
                      trailingIcon={tool().require_approval ? "shield" : undefined}
                      trailingTint={colors.warn}
                      onChange={() => toggleAllowedTool(tool().name, null, [])}
                    />
                  )}
                </Each>
              </ToggleChipGroup>
            </View>
          </If>

          <If when={mcpGroups().length > 0}>
            <View testID="wf-tools-group-mcp" style={{ gap: 6 }}>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                MCP
              </Text>
              <Each of={mcpGroups()} key={(g) => g.server}>
                {(group) => (
                  <WildcardToolGroupCard
                    badgeLabel="MCP"
                    groupName={group().server}
                    tools={group().tools}
                    whitelist={props.whitelist}
                    wildcardTestID={`wf-mcp-wildcard-${group().server}`}
                    onToggleWildcard={toggleGroupWildcard}
                    onToggleTool={toggleAllowedTool}
                  />
                )}
              </Each>
            </View>
          </If>

          <If when={a2aGroups().length > 0}>
            <View testID="wf-tools-group-a2a" style={{ gap: 6 }}>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                A2A
              </Text>
              <Each of={a2aGroups()} key={(g) => g.peer}>
                {(group) => (
                  <WildcardToolGroupCard
                    badgeLabel="A2A"
                    groupName={group().peer}
                    tools={group().tools}
                    whitelist={props.whitelist}
                    wildcardTestID={`wf-a2a-wildcard-${group().peer}`}
                    onToggleWildcard={toggleGroupWildcard}
                    onToggleTool={toggleAllowedTool}
                  />
                )}
              </Each>
            </View>
          </If>
        </View>
        </If>
      </View>
    </Field>
  );
}
