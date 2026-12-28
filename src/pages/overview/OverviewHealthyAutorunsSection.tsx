import { reduceMotion, signal, Text, View } from "nsh";
import { WorkspaceBadge } from "../../components/SqlExecutionCard";
import { L } from "../../lib/i18n";
import { resolveWorkspaceName } from "../../lib/statusFormat";
import { formatUpcoming, since } from "../../lib/time";
import { formatScheduleExpression } from "../../lib/workflowI18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { HealthyAutorunItem } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  Indicator,
  SettingsItem,
} from "../../ui";

function healthyStatusLabel(item: HealthyAutorunItem): string {
  if (item.network_status === "waiting") {
    const nets = (item.network ?? []).join(", ");
    return nets
      ? L(`Waiting for network (${nets})`, `等待网络（${nets}）`)
      : L("Waiting for network", "等待网络");
  }
  if (item.in_silent_window) {
    return L("Silent window", "静默窗口");
  }
  if (item.has_schedule && item.next_run_at) {
    return L(
      `Next ${formatUpcoming(item.next_run_at, item.schedule_enabled)}`,
      `下次 ${formatUpcoming(item.next_run_at, item.schedule_enabled)}`,
    );
  }
  if (item.trigger_kinds.length > 0) {
    return item.last_run_at
      ? L(`Last run ${since(item.last_run_at)}`, `最近运行 ${since(item.last_run_at)}`)
      : L("Listening", "监听中");
  }
  return L("Healthy", "运行正常");
}

/**
 * Collapsed-by-default list of healthy scheduled & trigger-only Auto-run workflows
 * (including waiting-for-network and silent-window schedules).
 */
export function OverviewHealthyAutorunsSection(props: {
  items: HealthyAutorunItem[];
  onManageAutorun: () => void;
}) {
  const store = useWorkbenchStore();
  const expanded = signal(false);

  const handleOpenWorkflow = async (item: HealthyAutorunItem) => {
    if (item.workspace_id && item.workspace_id !== store.workspaces.activeWorkspaceId()) {
      await store.workspaces.select(item.workspace_id);
    }
    await store.shell.openWorkflowEditor(item.workflow_name);
  };

  return (
    <View
      testID="overview-healthy-autoruns-section"
      style={{
        borderRadius: corner.field + 2,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.surface,
        overflow: "hidden",
      }}
    >
      <Collapsible
        open={expanded()}
        reveal={!reduceMotion()}
        content={
          <View
            testID="overview-healthy-autoruns-content"
            style={{
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
            }}
          >
            <If
              when={props.items.length > 0}
              else={
                <SettingsItem compact first style={{ paddingVertical: 14 }}>
                  <Text style={{ fontSize: 13, color: colors.faint }}>
                    {L(
                      "No active scheduled or triggered workflows yet.",
                      "暂无已启用的定时或触发器工作流。",
                    )}
                  </Text>
                </SettingsItem>
              }
            >
              <Each
                of={props.items}
                key={(it) => `${it.workspace_id}:${it.workflow_name}`}
              >
                {(item, idx) => {
                  const title = () => item().workflow_title?.trim() || item().workflow_name;
                  const wsName = () =>
                    resolveWorkspaceName(
                      item().workspace_id,
                      item().workspace_name,
                      store.workspaces.items(),
                    );
                  const showWsBadge = () =>
                    (store.catalog.statsScope() === "all" || store.workspaces.items().length > 1) &&
                    Boolean(wsName());
                  const statusText = () => healthyStatusLabel(item());
                  return (
                    <SettingsItem
                      compact
                      first={idx() === 0}
                      testID={`overview-healthy-row-${item().workflow_name}`}
                      onPress={() => void handleOpenWorkflow(item())}
                      style={{ flexDirection: "row", alignItems: "center" }}
                    >
                      <>
                        <Indicator status="done" />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              flexWrap: "wrap",
                              gap: 6,
                            }}
                          >
                            <Text
                              style={{
                                fontSize: 13.5,
                                fontWeight: "500",
                                color: colors.text,
                                numberOfLines: 1,
                              }}
                            >
                              {title()}
                            </Text>
                            <If when={showWsBadge()}>
                              <WorkspaceBadge
                                name={wsName()}
                                testID={`overview-healthy-ws-${item().workflow_name}`}
                              />
                            </If>
                            <If when={item().has_schedule && Boolean(item().schedule_expression)}>
                              <Badge
                                size="sm"
                                variant="neutral"
                                label={formatScheduleExpression(item().schedule_expression!)}
                              />
                            </If>
                            <If when={item().trigger_kinds.includes("webhook")}>
                              <Badge size="sm" variant="neutral" label="Webhook" />
                            </If>
                            <If when={item().trigger_kinds.includes("file_watch")}>
                              <Badge
                                size="sm"
                                variant="neutral"
                                label={L("File watch", "文件监听")}
                              />
                            </If>
                          </View>
                        </View>
                        <Text
                          style={{
                            fontSize: 12,
                            color: colors.faint,
                            fontVariant: ["tabular-nums"],
                          }}
                        >
                          {statusText()}
                        </Text>
                      </>
                    </SettingsItem>
                  );
                }}
              </Each>
            </If>
            <View
              style={{
                flexDirection: "row",
                justifyContent: "flex-end",
                paddingHorizontal: 14,
                paddingVertical: 8,
                borderTopWidth: 1,
                borderTopColor: cardEdge(),
              }}
            >
              <Button
                size="sm"
                variant="ghost"
                label={L("Manage auto-runs", "管理自动运行")}
                testID="overview-manage-autorun-btn"
                onPress={props.onManageAutorun}
              />
            </View>
          </View>
        }
      >
        <DisclosureButton
          testID="overview-healthy-autoruns-toggle"
          expanded={expanded()}
          accessibilityLabel={L("Healthy auto-runs", "运行正常的自动运行")}
          onPress={() => expanded.set(!expanded())}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 14,
            paddingVertical: 12,
            transitionProperty: reduceMotion() ? "none" : "background-color",
            transitionDuration: reduceMotion() ? 0 : duration.quick,
          }}
        >
          <Icon name="calendar-clock" size={15} tint={colors.muted} />
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
            {L("Healthy auto-runs", "运行正常的自动运行")}
          </Text>
          <View style={{ flex: 1 }} />
          <Text
            testID="overview-healthy-autoruns-count"
            style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}
          >
            {String(props.items.length)}
          </Text>
          <View
            style={{
              transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
              transitionProperty: reduceMotion() ? "none" : "transform",
              transitionDuration: reduceMotion() ? 0 : duration.settle,
            }}
          >
            <Icon name="chevron" size={14} tint={colors.faint} />
          </View>
        </DisclosureButton>
      </Collapsible>
    </View>
  );
}
