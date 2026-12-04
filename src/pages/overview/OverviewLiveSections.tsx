import { Text, View } from "nsh";
import { L, localizeRunSource } from "../../lib/i18n";
import {
  formatCompactTokens,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
  serviceBadgeVariant,
  serviceIndicatorStatus,
  serviceStateLabel,
} from "../../lib/statusFormat";
import { formatDuration, since } from "../../lib/time";
import {
  openRunDetail,
  selectSection,
} from "../../store/appStore";
import type { ManagedServiceStatus, StatsOverview } from "../../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  colors,
  corner,
  Icon,
  Indicator,
  SettingsGroup,
  SettingsItem,
} from "../../ui";

export function MetricCard(props: {
  label: string;
  value: string;
  sub?: string;
  badge?: string;
  badgeVariant?: BadgeVariant;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      style={{
        flex: 1,
        minWidth: 165,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
        padding: 14,
        gap: 6,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        <Text style={{ fontSize: 12.5, color: colors.muted }}>{props.label}</Text>
        <If when={Boolean(props.badge)}>
          <Badge size="sm" variant={props.badgeVariant ?? "neutral"} label={props.badge!} />
        </If>
      </View>
      <Text
        style={{
          fontSize: 22,
          fontWeight: "600",
          color: colors.text,
          fontVariant: ["tabular-nums"],
        }}
      >
        {props.value}
      </Text>
      <If when={Boolean(props.sub)}>
        <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 2 }}>{props.sub!}</Text>
      </If>
    </View>
  );
}

export function OverviewLiveActivitySection(props: {
  activeRuns: NonNullable<StatsOverview["active_runs"]>;
  pendingApprovals: NonNullable<StatsOverview["pending_approvals"]>;
  cancellingTraceId: string | null;
  onCancelRun: (traceId: string) => void;
}) {
  return (
    <SettingsGroup
      testID="overview-live-section"
      compactTitle
      title={L("Live Activity", "实时会话与审批")}
      right={
        <If
          when={props.activeRuns.length > 0 || props.pendingApprovals.length > 0}
          else={<Badge size="sm" variant="neutral" label={L("Idle", "当前空闲")} />}
        >
          <Badge
            size="sm"
            variant={props.pendingApprovals.length > 0 ? "warn" : "info"}
            label={L(
              `${props.activeRuns.length} active · ${props.pendingApprovals.length} pending approval`,
              `${props.activeRuns.length} 个运行中 · ${props.pendingApprovals.length} 项待审批`,
            )}
          />
        </If>
      }
      cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
    >
      <If
        when={props.activeRuns.length > 0 || props.pendingApprovals.length > 0}
        else={
          <SettingsItem
            compact
            first
            style={{ paddingVertical: 14, flexDirection: "row", alignItems: "center" }}
          >
            <>
              <Indicator status="done" />
              <Text style={{ fontSize: 13.5, color: colors.muted }}>
                {L(
                  "No sessions are running right now. Launch a workflow or schedule one to automate.",
                  "当前没有正在运行或等待审批的会话。",
                )}
              </Text>
            </>
          </SettingsItem>
        }
      >
        <View>
          <Each of={props.activeRuns} key={(r) => r.trace_id}>
            {(run, idx) => (
              <SettingsItem
                compact
                first={idx() === 0}
                testID={`overview-active-run-${run().trace_id}`}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Indicator status={runStatusIndicator(run().status)} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                        {run().workflow_name}
                      </Text>
                      <Badge
                        size="sm"
                        variant={runStatusBadgeVariant(run().status)}
                        label={runStatusLabel(run().status)}
                      />
                      <If when={Boolean(run().current_step_id)}>
                        <Badge
                          size="sm"
                          variant="neutral"
                          label={L(`step: ${run().current_step_id!}`, `步骤：${run().current_step_id!}`)}
                        />
                      </If>
                    </View>
                    <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                      {[
                        localizeRunSource(run().source),
                        run().workspace_name,
                        formatDuration(run().elapsed_ms),
                        `${formatCompactTokens(run().total_tokens.total_tokens)} tok`,
                      ].join(" · ")}
                    </Text>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <Button
                      size="sm"
                      variant="outline"
                      label={L("View", "查看详情")}
                      testID={`overview-view-${run().trace_id}`}
                      onPress={() => void openRunDetail(run().trace_id)}
                    />
                    <Button
                      size="sm"
                      variant="ghost"
                      tone="danger"
                      icon="stop"
                      label={L("Cancel", "中止")}
                      loading={props.cancellingTraceId === run().trace_id}
                      testID={`overview-cancel-${run().trace_id}`}
                      onPress={() => props.onCancelRun(run().trace_id)}
                    />
                  </View>
                </>
              </SettingsItem>
            )}
          </Each>

          <Each of={props.pendingApprovals} key={(a) => a.approval_id}>
            {(apr, idx) => (
              <SettingsItem
                compact
                first={props.activeRuns.length === 0 && idx() === 0}
                testID={`overview-pending-apr-${apr().approval_id}`}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Icon name="shield" size={15} tint={colors.warn} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                      {L(`Pending approval: ${apr().tool_name}`, `待人工审批：${apr().tool_name}`)}
                    </Text>
                    <Text style={{ fontSize: 12, color: colors.faint }}>
                      {`${apr().workflow_name} · ${apr().step_id} · ${since(apr().created_at)}`}
                    </Text>
                  </View>
                  <Button
                    size="sm"
                    variant="secondary"
                    label={L("Review", "前往处理")}
                    onPress={() => void openRunDetail(apr().trace_id)}
                  />
                </>
              </SettingsItem>
            )}
          </Each>
        </View>
      </If>
    </SettingsGroup>
  );
}

export function OverviewServicesSection(props: {
  services: ManagedServiceStatus[];
  runningServiceCount: number;
  crashedServiceCount: number;
  serviceActionId: string | null;
  onServiceAction: (svc: ManagedServiceStatus, action: "start" | "restart") => void;
}) {
  return (
    <If when={props.services.length > 0}>
      <SettingsGroup
        testID="overview-services-section"
        compactTitle
        title={L("Managed Services", "常驻服务健康度")}
        right={
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Badge
              size="sm"
              variant={
                props.crashedServiceCount > 0
                  ? "danger"
                  : props.runningServiceCount === props.services.length
                    ? "info"
                    : "warn"
              }
              label={
                props.crashedServiceCount > 0
                  ? L(
                      `${props.runningServiceCount}/${props.services.length} running · ${props.crashedServiceCount} crashed`,
                      `${props.runningServiceCount}/${props.services.length} 运行中 · ${props.crashedServiceCount} 异常`,
                    )
                  : L(
                      `${props.runningServiceCount}/${props.services.length} running`,
                      `${props.runningServiceCount}/${props.services.length} 运行中`,
                    )
              }
            />
            <Button
              size="sm"
              variant="ghost"
              label={L("Manage", "管理服务")}
              testID="overview-manage-services-btn"
              onPress={() => selectSection("schedules")}
            />
          </View>
        }
        cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
      >
        <Each of={props.services} key={(s) => `${s.workspace_id}:${s.id}`}>
          {(svc, idx) => {
            const isRunning = () => svc().state === "running" || svc().state === "starting";
            return (
              <SettingsItem
                compact
                first={idx() === 0}
                testID={`overview-service-row-${svc().id}`}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Indicator status={serviceIndicatorStatus(svc().state)} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                        {svc().name || svc().id}
                      </Text>
                      <Badge
                        size="sm"
                        variant={serviceBadgeVariant(svc().state)}
                        label={serviceStateLabel(svc().state, svc().pid)}
                      />
                      <If when={svc().restart_count > 0}>
                        <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                          {L(`${svc().restart_count} restarts`, `重拉 ${svc().restart_count} 次`)}
                        </Text>
                      </If>
                    </View>
                    <If when={Boolean(svc().last_error)}>
                      <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 1 }}>
                        {svc().last_error!}
                      </Text>
                    </If>
                  </View>
                  <If
                    when={isRunning()}
                    else={
                      <Button
                        size="sm"
                        variant="outline"
                        icon="play"
                        label={L("Start", "启动")}
                        loading={props.serviceActionId === svc().id}
                        testID={`overview-service-start-${svc().id}`}
                        onPress={() => props.onServiceAction(svc(), "start")}
                      />
                    }
                  >
                    <Button
                      size="sm"
                      variant="ghost"
                      icon="refresh"
                      label={L("Restart", "重启")}
                      loading={props.serviceActionId === svc().id}
                      testID={`overview-service-restart-${svc().id}`}
                      onPress={() => props.onServiceAction(svc(), "restart")}
                    />
                  </If>
                </>
              </SettingsItem>
            );
          }}
        </Each>
      </SettingsGroup>
    </If>
  );
}
