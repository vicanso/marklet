import { reduceMotion, View } from "nsh";
import { ConnectionEditorDialog } from "../../components/ConnectionEditorDialog";
import { McpEditorDialog } from "../../components/McpEditorDialog";
import { ServiceEditorDialog } from "../../components/ServiceEditorDialog";
import { ToolEditorDialog } from "../../components/ToolEditorDialog";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type {
  A2aPeerConfig,
  ConnectionConfig,
  ManagedServiceConfig,
  McpServerConfig,
  ToolConfig,
} from "../../store/types";
import { A2aPeerEditorDialog } from "./A2aPeerEditorDialog";
import {
  ActionSurface,
  alpha,
  Button,
  colors,
  corner,
  DropdownMenu,
  duration,
  fill,
  focusRing,
  hovered,
  Icon,
  IconButton,
  MenuRow,
  PageBar,
  press,
  Segmented,
  SelectField,
  size,
  spring,
  springTiming,
} from "../../ui";

export type ToolsPageTab = "connections" | "tools" | "services";

function OverflowMenuTrigger(props: { label: string }) {
  return (
    <ActionSurface
      hasPopup
      testID="tools-overflow-menu-btn"
      accessibilityLabel={props.label}
      hoverStyle={hovered()}
      activeStyle={{
        backgroundColor: alpha(colors.text, fill.ghostPress),
        ...(reduceMotion() ? {} : { transform: [{ scale: press.control }] }),
      }}
      focusVisibleStyle={focusRing()}
      style={{
        width: size.controlSm,
        height: size.controlSm,
        alignItems: "center",
        justifyContent: "center",
        borderRadius: corner.control,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.border,
        transitionProperty: reduceMotion() ? "background-color" : "background-color, transform",
        transitionDuration: duration.press,
        transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
      }}
    >
      <Icon name="more" size={15} tint={colors.muted} />
    </ActionSurface>
  );
}

export function ToolsPageModals(props: {
  connDialogOpen: boolean;
  editingConn: ConnectionConfig | null;
  onConnDialogChange: (open: boolean) => void;
  toolDialogOpen: boolean;
  editingTool: ToolConfig | null;
  onToolDialogChange: (open: boolean) => void;
  onToolSaved: (toolName: string, isNew: boolean) => void;
  mcpDialogOpen: boolean;
  editingMcp: McpServerConfig | null;
  onMcpDialogChange: (open: boolean) => void;
  onMcpSaved: (serverName: string, isNew: boolean) => void;
  a2aDialogOpen: boolean;
  editingA2aPeer: A2aPeerConfig | null;
  onA2aDialogChange: (open: boolean) => void;
  onA2aSaved: (peerName: string, isNew: boolean) => void;
  serviceDialogOpen: boolean;
  editingService: ManagedServiceConfig | null;
  onServiceDialogChange: (open: boolean) => void;
}) {
  return (
    <>
      <If when={props.connDialogOpen}>
        <ConnectionEditorDialog
          open={props.connDialogOpen}
          initial={props.editingConn}
          onOpenChange={props.onConnDialogChange}
        />
      </If>
      <If when={props.toolDialogOpen}>
        <ToolEditorDialog
          open={props.toolDialogOpen}
          initial={props.editingTool}
          onOpenChange={props.onToolDialogChange}
          onSaved={props.onToolSaved}
        />
      </If>
      <If when={props.mcpDialogOpen}>
        <McpEditorDialog
          open={props.mcpDialogOpen}
          initial={props.editingMcp}
          onOpenChange={props.onMcpDialogChange}
          onSaved={props.onMcpSaved}
        />
      </If>
      <If when={props.a2aDialogOpen}>
        <A2aPeerEditorDialog
          open={props.a2aDialogOpen}
          initial={props.editingA2aPeer}
          onOpenChange={props.onA2aDialogChange}
          onSaved={props.onA2aSaved}
        />
      </If>
      <If when={props.serviceDialogOpen}>
        <ServiceEditorDialog
          open={props.serviceDialogOpen}
          initial={props.editingService}
          onOpenChange={props.onServiceDialogChange}
        />
      </If>
    </>
  );
}

export function ToolsPageHeader(props: {
  testID?: string;
  floating?: boolean;
  scrolled?: boolean;
  tab: ToolsPageTab;
  showConnectionsYaml: boolean;
  showToolsYaml: boolean;
  showServicesYaml: boolean;
  savingConnYaml: boolean;
  savingToolsYaml: boolean;
  savingServicesYaml: boolean;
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
  onAddA2aPeer: () => void;
  onToggleServicesYaml: () => void;
  onNewService: () => void;
  onSaveServicesYaml: () => void;
  onRefreshServices: () => void;
}) {
  const store = useWorkbenchStore();
  return (
    <PageBar
      testID={props.testID}
      floating={props.floating}
      scrolled={props.scrolled}
      title={L("Tools & Connections", "工具与连接")}
      sidebarOpen={store.shell.sidebarOpen()}
      onOpenSidebar={() => store.shell.setSidebarOpen(true)}
    >
      <>
        <Segmented
          size="small"
          value={props.tab}
          options={[
            { value: "tools", label: L("Tools", "工具"), testID: "tools-tab-tools" },
            { value: "connections", label: L("Connections", "连接"), testID: "tools-tab-connections" },
            { value: "services", label: L("Background Services", "后台服务"), testID: "tools-tab-services" },
          ]}
          onChange={(id) => props.onSelectTab(id as ToolsPageTab)}
        />

        <If when={props.tab === "connections"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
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
              <>
                <Button
                  size="sm"
                  variant="ghost"
                  label={L("List", "列表")}
                  testID="connections-yaml-back-btn"
                  onPress={props.onToggleConnectionsYaml}
                />
                <Button
                  size="sm"
                  variant="primary"
                  icon="save"
                  label={L("Save", "保存")}
                  loading={props.savingConnYaml}
                  testID="save-connections-yaml-btn"
                  onPress={props.onSaveConnectionsYaml}
                />
              </>
            </If>
            <DropdownMenu
              placement="bottom"
              align="end"
              trigger={<OverflowMenuTrigger label={L("Connections source & options", "连接源配置与更多操作")} />}
            >
              <MenuRow
                icon="braces"
                label={
                  props.showConnectionsYaml
                    ? L("Back to Connections", "返回连接列表")
                    : "connections.yaml"
                }
                testID="connections-yaml-toggle"
                onSelect={props.onToggleConnectionsYaml}
              />
            </DropdownMenu>
          </View>
        </If>

        <If when={props.tab === "tools"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <If
              when={props.showToolsYaml}
              else={
                <>
                  <Button
                    size="sm"
                    variant="outline"
                    icon="braces"
                    label={L("Generate editor types", "生成编辑器类型声明")}
                    loading={props.generatingTypes}
                    testID="generate-types-btn"
                    onPress={props.onGenerateTypes}
                  />
                  <DropdownMenu
                    placement="bottom"
                    align="end"
                    trigger={
                      <Button
                        size="sm"
                        variant="primary"
                        icon="plus"
                        hasPopup
                        testID="add-tool-source-btn"
                        label={L("Add tool source", "添加工具来源")}
                        accessibilityLabel={L("Add tool source", "添加工具来源")}
                      />
                    }
                  >
                    <>
                      <MenuRow
                        icon="plus"
                        label={L("New tool", "新建工具")}
                        testID="add-tool-btn"
                        onSelect={props.onNewTool}
                      />
                      <MenuRow
                        icon="plug"
                        label={L("Add MCP server", "添加 MCP 服务")}
                        testID="add-mcp-btn"
                        onSelect={props.onAddMcp}
                      />
                      <MenuRow
                        icon="globe"
                        label={L("Add A2A peer", "添加 A2A 对等节点")}
                        testID="add-a2a-peer-btn"
                        onSelect={props.onAddA2aPeer}
                      />
                    </>
                  </DropdownMenu>
                </>
              }
            >
              <>
                <View style={{ width: 170 }}>
                  <SelectField
                    size="sm"
                    testID="tools-yaml-file-select"
                    value={store.catalog.selectedToolsFile()}
                    items={store.catalog.toolConfigFiles().map((f) => ({ value: f, title: f }))}
                    onChange={(val) => {
                      if (val) void store.catalog.loadToolsRawFile(val);
                    }}
                  />
                </View>
                <Button
                  size="sm"
                  variant="ghost"
                  label={L("List", "列表")}
                  testID="tools-yaml-back-btn"
                  onPress={props.onToggleToolsYaml}
                />
                <Button
                  size="sm"
                  variant="primary"
                  icon="save"
                  label={L("Save", "保存")}
                  loading={props.savingToolsYaml}
                  testID="save-tools-yaml-btn"
                  onPress={props.onSaveToolsYaml}
                />
              </>
            </If>
            <DropdownMenu
              placement="bottom"
              align="end"
              trigger={<OverflowMenuTrigger label={L("Tools source & options", "工具源配置与更多操作")} />}
            >
              <MenuRow
                icon="braces"
                label={props.showToolsYaml ? L("Back to Tools", "返回工具列表") : "tools.yaml"}
                testID="tools-tab-yaml"
                onSelect={props.onToggleToolsYaml}
              />
            </DropdownMenu>
          </View>
        </If>

        <If when={props.tab === "services"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <If
              when={props.showServicesYaml}
              else={
                <>
                  <IconButton
                    icon="refresh"
                    size="sm"
                    label={L("Refresh background services", "刷新后台服务状态")}
                    testID="services-refresh-btn"
                    onPress={props.onRefreshServices}
                  />
                  <Button
                    size="sm"
                    variant="primary"
                    icon="plus"
                    label={L("New service", "新建后台服务")}
                    testID="services-add-btn"
                    onPress={props.onNewService}
                  />
                </>
              }
            >
              <>
                <Button
                  size="sm"
                  variant="outline"
                  icon="refresh"
                  label={L("Reload", "重新加载")}
                  onPress={props.onRefreshServices}
                />
                <Button
                  size="sm"
                  variant="ghost"
                  label={L("List", "列表")}
                  testID="services-yaml-back-btn"
                  onPress={props.onToggleServicesYaml}
                />
                <Button
                  size="sm"
                  variant="primary"
                  icon="save"
                  label={L("Save", "保存")}
                  loading={props.savingServicesYaml}
                  testID="services-yaml-save-btn"
                  onPress={props.onSaveServicesYaml}
                />
              </>
            </If>
            <DropdownMenu
              placement="bottom"
              align="end"
              trigger={<OverflowMenuTrigger label={L("Services source & options", "后台服务配置与更多操作")} />}
            >
              <MenuRow
                icon="braces"
                label={
                  props.showServicesYaml
                    ? L("Back to Background Services", "返回后台服务列表")
                    : "schedules.yaml"
                }
                testID="schedules-tab-yaml"
                onSelect={props.onToggleServicesYaml}
              />
            </DropdownMenu>
          </View>
        </If>
      </>
    </PageBar>
  );
}
