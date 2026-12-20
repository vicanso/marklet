import { reduceMotion, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { A2aPeerState, A2aPeerStatus, UnifiedToolInfo } from "../../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  DisclosureButton,
  duration,
  fill,
  focusRing,
  hovered,
  Icon,
  IconButton,
  Indicator,
  type IndicatorStatus,
  mono,
  SettingsGroup,
  SettingsItem,
  Switch,
} from "../../ui";

function a2aIndicatorStatus(state: A2aPeerState): IndicatorStatus {
  if (state === "connected") return "online";
  if (state === "connecting") return "running";
  if (state === "offline") return "waiting";
  return "error";
}

function a2aStatusLabel(state: A2aPeerState): string {
  switch (state) {
    case "connected":
      return L("Connected", "已连接");
    case "connecting":
      return L("Connecting", "连接中");
    case "offline":
      return L("Offline", "离线");
    case "error":
      return L("Error", "异常");
  }
}

function a2aTransportLabel(transport?: string | null): string | null {
  switch (transport) {
    case "lan":
      return L("LAN", "局域网直连");
    case "hub":
      return L("Hub", "Hub 中继");
    case "direct":
      return L("Direct", "直连");
    default:
      return null;
  }
}

function buildPeerToolsList(peer: A2aPeerStatus, allTools: UnifiedToolInfo[]): UnifiedToolInfo[] {
  return allTools.filter(
    (t) =>
      typeof t.source === "object" &&
      t.source !== null &&
      "a2a" in t.source &&
      t.source.a2a.peer === peer.name,
  );
}

export function A2aPeersCard(props: {
  peers: A2aPeerStatus[];
  tools: UnifiedToolInfo[];
  searchQuery: string;
  a2aUsedBy: Record<string, string[]>;
  toolUsedBy: Record<string, string[]>;
  expandedPeerName: string | null;
  refreshingPeer: string | null;
  togglingApproval: string | null;
  onAddPeer: () => void;
  onTogglePeer: (name: string) => void;
  onEditPeer: (name: string) => void;
  onDeletePeer: (name: string) => void;
  onRefreshPeer: (name: string) => void;
  onInspectTool: (toolName: string) => void;
  onToggleA2aApproval: (peerName: string, fullToolName: string, checked: boolean) => void;
}) {
  const filteredPeers = () => {
    const q = props.searchQuery.trim().toLowerCase();
    if (!q) return props.peers;
    return props.peers.filter((p) => {
      if (
        p.name.toLowerCase().includes(q) ||
        (p.agent_id ?? "").toLowerCase().includes(q) ||
        (p.url ?? "").toLowerCase().includes(q)
      ) {
        return true;
      }
      return buildPeerToolsList(p, props.tools).some(
        (t) =>
          t.name.toLowerCase().includes(q) ||
          t.description.toLowerCase().includes(q),
      );
    });
  };

  return (
    <SettingsGroup
      title={L("A2A Peers", "A2A 对等节点")}
      hint={L(
        "Connect remote Marklet nodes (LAN probe with Hub relay fallback) or external A2A agents as callable workspace tools.",
        "接入远程 Marklet 节点（200ms 局域网探测 + Hub 中继兜底）或外部 A2A 智能体作为工作区可调用工具。",
      )}
      testID="a2a-peers-card"
    >
      <If
        when={filteredPeers().length > 0}
        else={
          <SettingsItem first>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
              }}
            >
              <Text style={{ fontSize: 13.5, color: colors.muted }}>
                {props.peers.length === 0
                  ? L(
                      "No A2A peers configured yet.",
                      "尚未配置 A2A 对等节点。",
                    )
                  : L("No A2A peers match the current search.", "没有匹配搜索条件的 A2A 节点。")}
              </Text>
              <Button
                size="sm"
                variant="outline"
                icon="plus"
                label={L("Add A2A peer", "添加 A2A 节点")}
                testID="a2a-empty-add-btn"
                onPress={props.onAddPeer}
              />
            </View>
          </SettingsItem>
        }
      >
        <Each of={filteredPeers()} key={(p) => p.name}>
          {(peer, idx) => {
            const expanded = () => props.expandedPeerName === peer().name;
            const peerTools = () => buildPeerToolsList(peer(), props.tools);
            const usedBy = () => props.a2aUsedBy[peer().name] ?? [];
            const transportLabel = () => a2aTransportLabel(peer().transport);
            const endpointSummary = () =>
              peer().agent_id
                ? `@${peer().agent_id}${peer().url ? ` · ${peer().url}` : ""}`
                : (peer().url ?? "");

            return (
              <SettingsItem first={idx() === 0}>
                <View testID={`a2a-peer-row-${peer().name}`} style={{ gap: 10 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                    }}
                  >
                    <DisclosureButton
                      expanded={expanded()}
                      testID={`a2a-expand-btn-${peer().name}`}
                      accessibilityLabel={`${peer().name} tools`}
                      onPress={() => props.onTogglePeer(peer().name)}
                      style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 10 }}
                    >
                      <Indicator status={a2aIndicatorStatus(peer().state)} />
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 13.5,
                              fontWeight: "600",
                              color: colors.text,
                            }}
                          >
                            {peer().name}
                          </Text>
                          <Badge
                            size="sm"
                            variant={
                              peer().state === "connected"
                                ? "info"
                                : peer().state === "error"
                                  ? "danger"
                                  : peer().state === "offline"
                                    ? "warn"
                                    : "neutral"
                            }
                            label={a2aStatusLabel(peer().state)}
                          />
                          <If when={Boolean(transportLabel())}>
                            <Badge size="sm" variant="accent" label={transportLabel()!} />
                          </If>
                          <Badge
                            size="sm"
                            variant="neutral"
                            label={L(`${peerTools().length} tools`, `${peerTools().length} 个工具`)}
                          />
                          <If when={usedBy().length > 0}>
                            <Badge
                              size="sm"
                              variant="neutral"
                              label={L(`${usedBy().length} workflows`, `${usedBy().length} 个工作流使用`)}
                            />
                          </If>
                        </View>
                        <If when={Boolean(endpointSummary())}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 11.5,
                              color: colors.muted,
                              numberOfLines: 1,
                            }}
                          >
                            {endpointSummary()}
                          </Text>
                        </If>
                      </View>
                    </DisclosureButton>

                    <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                      <IconButton
                        icon="refresh"
                        size="sm"
                        label={L("Refresh peer", "刷新节点")}
                        testID={`a2a-refresh-btn-${peer().name}`}
                        disabled={props.refreshingPeer === peer().name}
                        onPress={() => props.onRefreshPeer(peer().name)}
                      />
                      <IconButton
                        icon="edit"
                        size="sm"
                        label={L("Edit peer", "编辑节点")}
                        testID={`a2a-edit-btn-${peer().name}`}
                        onPress={() => props.onEditPeer(peer().name)}
                      />
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Delete peer", "删除节点")}
                        testID={`a2a-delete-btn-${peer().name}`}
                        onPress={() => props.onDeletePeer(peer().name)}
                      />
                    </View>
                  </View>

                  <If when={Boolean(peer().error)}>
                    <Text
                      testID={`a2a-peer-error-${peer().name}`}
                      style={{
                        fontSize: 12,
                        color: peer().state === "offline" ? colors.warn : colors.danger,
                      }}
                    >
                      {peer().error!}
                    </Text>
                  </If>

                  <If when={expanded()}>
                    <View
                      style={{
                        marginTop: 4,
                        borderRadius: corner.field,
                        borderCurve: "continuous",
                        borderWidth: 1,
                        borderColor: cardEdge(),
                        backgroundColor: alpha(colors.text, 0.025),
                        overflow: "hidden",
                      }}
                    >
                      <If
                        when={peerTools().length > 0}
                        else={
                          <View style={{ padding: 12 }}>
                            <Text style={{ fontSize: 12.5, color: colors.muted }}>
                              {L(
                                "No tools discovered yet. Refresh the peer once reachable to fetch its Agent Card.",
                                "暂未发现工具，节点可达后点击刷新即可拉取 Agent Card。",
                              )}
                            </Text>
                          </View>
                        }
                      >
                        <Each of={peerTools()} key={(t) => t.name}>
                          {(tool, tIdx) => {
                            const isSkillTool = () =>
                              !tool().name.endsWith(".send_task") &&
                              !tool().name.endsWith(".get_task") &&
                              !tool().name.endsWith(".cancel_task");

                            return (
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  gap: 10,
                                  paddingHorizontal: 12,
                                  paddingVertical: 8,
                                  ...(tIdx() > 0
                                    ? { borderTopWidth: 1, borderTopColor: cardEdge() }
                                    : {}),
                                }}
                              >
                                <ActionSurface
                                  testID={`a2a-tool-item-${tool().name}`}
                                  onPress={() => props.onInspectTool(tool().name)}
                                  hoverStyle={hovered()}
                                  focusVisibleStyle={focusRing()}
                                  style={{
                                    flex: 1,
                                    minWidth: 0,
                                    gap: 2,
                                    borderRadius: corner.control,
                                    paddingVertical: 2,
                                    transitionProperty: reduceMotion() ? "none" : "background-color",
                                    transitionDuration: duration.press,
                                  }}
                                >
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                                    <Icon name="globe" size={13} tint={colors.muted} />
                                    <Text
                                      style={{
                                        fontFamily: mono,
                                        fontSize: 12.5,
                                        fontWeight: "600",
                                        color: colors.text,
                                      }}
                                    >
                                      {tool().name}
                                    </Text>
                                    <If when={tool().side_effect}>
                                      <Badge size="sm" variant="warn" label={L("Side-effect", "副作用")} />
                                    </If>
                                  </View>
                                  <If when={Boolean(tool().description)}>
                                    <Text style={{ fontSize: 11.5, color: colors.muted, numberOfLines: 2 }}>
                                      {tool().description}
                                    </Text>
                                  </If>
                                </ActionSurface>

                                <If when={isSkillTool()}>
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                                    <Text style={{ fontSize: 11.5, color: colors.muted }}>
                                      {L("Approval", "需审批")}
                                    </Text>
                                    <Switch
                                      testID={`a2a-approval-switch-${tool().name}`}
                                      label={L(
                                        `Require approval for ${tool().name}`,
                                        `为 ${tool().name} 开启人工审批`,
                                      )}
                                      checked={tool().require_approval}
                                      disabled={props.togglingApproval === tool().name}
                                      onChange={(checked) =>
                                        props.onToggleA2aApproval(peer().name, tool().name, checked)
                                      }
                                    />
                                  </View>
                                </If>
                              </View>
                            );
                          }}
                        </Each>
                      </If>
                    </View>
                  </If>
                </View>
              </SettingsItem>
            );
          }}
        </Each>
      </If>
    </SettingsGroup>
  );
}
