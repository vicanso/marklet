import { Text, View } from "nsh";
import { TokenBudgetAlertBanner, TokenBudgetBadge } from "../../components/TokenBudgetView";
import { L } from "../../lib/i18n";
import {
  cleanSingleLinePreview,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
  serviceBadgeVariant,
  serviceStateLabel,
} from "../../lib/statusFormat";
import { formatUpcoming, since } from "../../lib/time";
import { openRunDetail, openWorkflowEditor } from "../../store/appStore";
import type {
  ApprovalRequestRecord,
  HumanInputRequestRecord,
  ManagedServiceStatus,
  RunRecord,
  ScheduleStatusItem,
} from "../../store/types";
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
  tints,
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

/** Conditional top banner displayed only when one or more Background Services have crashed. */
export function OverviewServiceAlertBanner(props: {
  crashedServices: ManagedServiceStatus[];
  serviceActionId: string | null;
  onRestartService: (svc: ManagedServiceStatus) => void;
  onManageServices: () => void;
}) {
  return (
    <If when={props.crashedServices.length > 0}>
      <View
        testID="overview-service-alert"
        style={{
          borderRadius: corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: alpha(colors.danger, 0.35),
          backgroundColor: tints.danger,
          padding: 14,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flex: 1, minWidth: 0 }}>
            <Icon name="alert" size={16} tint={colors.danger} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.danger, numberOfLines: 1 }}>
              {props.crashedServices.length === 1
                ? L("1 background service crashed", "1 个后台服务异常退出")
                : L(
                    `${props.crashedServices.length} background services crashed`,
                    `${props.crashedServices.length} 个后台服务异常退出`,
                  )}
            </Text>
          </View>
          <Button
            size="sm"
            variant="outline"
            tone="danger"
            label={L("Manage", "管理服务")}
            testID="overview-manage-services-btn"
            onPress={props.onManageServices}
          />
        </View>

        <View style={{ gap: 6 }}>
          <Each of={props.crashedServices} key={(s) => `${s.workspace_id}:${s.id}`}>
            {(svc) => (
              <View
                testID={`overview-service-row-${svc().id}`}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  backgroundColor: colors.surface,
                  borderWidth: 1,
                  borderColor: cardEdge(),
                }}
              >
                <Indicator status="error" />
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
                        {L(`${svc().restart_count} restarts`, `已重启 ${svc().restart_count} 次`)}
                      </Text>
                    </If>
                  </View>
                  <If when={Boolean(svc().last_error)}>
                    <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 1 }}>
                      {svc().last_error!}
                    </Text>
                  </If>
                </View>
                <Button
                  size="sm"
                  variant="ghost"
                  icon="refresh"
                  label={L("Restart", "重启")}
                  loading={props.serviceActionId === svc().id}
                  testID={`overview-service-restart-${svc().id}`}
                  onPress={() => props.onRestartService(svc())}
                />
              </View>
            )}
          </Each>
        </View>
      </View>
    </If>
  );
}

/** Compact triage list of pending Approval Gates and Human Input Steps requiring author attention. */
export function OverviewNeedsMeSection(props: {
  pendingApprovals: ApprovalRequestRecord[];
  pendingHumanInputs: HumanInputRequestRecord[];
}) {
  const totalCount = () => props.pendingApprovals.length + props.pendingHumanInputs.length;

  return (
    <SettingsGroup
      testID="overview-needs-me-section"
      compactTitle
      title={L("Needs me", "待我处理")}
      right={
        <If
          when={totalCount() > 0}
          else={<Badge size="sm" variant="neutral" label={L("All clear", "暂无待办")} />}
        >
          <Badge
            size="sm"
            variant="warn"
            label={L(`${totalCount()} waiting`, `${totalCount()} 项待处理`)}
          />
        </If>
      }
      cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
    >
      <If
        when={totalCount() > 0}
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
                  "No pending approvals or human inputs right now.",
                  "当前没有需要审批或填写人工输入的工作流运行。",
                )}
              </Text>
            </>
          </SettingsItem>
        }
      >
        <View>
          <Each of={props.pendingApprovals} key={(a) => a.approval_id}>
            {(apr, idx) => (
              <SettingsItem
                compact
                first={idx() === 0}
                testID={`overview-pending-apr-${apr().approval_id}`}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Icon name="shield" size={15} tint={colors.warn} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                        {L(`Approval: ${apr().tool_name}`, `待审批：${apr().tool_name}`)}
                      </Text>
                      <Badge size="sm" variant="warn" label={L("Approval Gate", "人工审批")} />
                    </View>
                    <Text style={{ fontSize: 12, color: colors.faint }}>
                      {`${apr().workflow_name} · ${apr().step_id} · ${since(apr().created_at)}`}
                    </Text>
                  </View>
                  <Button
                    size="sm"
                    variant="secondary"
                    label={L("Review", "前往处理")}
                    testID={`overview-apr-review-${apr().approval_id}`}
                    onPress={() => void openRunDetail(apr().trace_id)}
                  />
                </>
              </SettingsItem>
            )}
          </Each>

          <Each of={props.pendingHumanInputs} key={(h) => h.request_id}>
            {(req, idx) => (
              <SettingsItem
                compact
                first={props.pendingApprovals.length === 0 && idx() === 0}
                testID={`overview-pending-input-${req().request_id}`}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Icon name="edit" size={15} tint={colors.warn} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                        {L(`Input required: ${req().step_id}`, `待人工输入：${req().step_id}`)}
                      </Text>
                      <Badge size="sm" variant="warn" label={L("Human Input", "人工输入")} />
                    </View>
                    <Text style={{ fontSize: 12, color: colors.faint, numberOfLines: 1 }}>
                      {[
                        req().workflow_name,
                        cleanSingleLinePreview(req().prompt),
                        since(req().created_at),
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </Text>
                  </View>
                  <Button
                    size="sm"
                    variant="secondary"
                    label={L("Respond", "前往填写")}
                    testID={`overview-input-respond-${req().request_id}`}
                    onPress={() => void openRunDetail(req().trace_id)}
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

/** Auto-run health summary covering schedule, webhook, and file_watch runs plus recent failures/skips. */
export function OverviewAutorunHealthSection(props: {
  autoRuns: RunRecord[];
  scheduleStatuses: ScheduleStatusItem[];
  onManageAutorun: () => void;
}) {
  const failedRuns = () =>
    props.autoRuns
      .filter((r) => r.status === "failed" || r.status === "rejected")
      .slice(0, 5);

  const recentTriggerRuns = () =>
    props.autoRuns
      .filter((r) => {
        const kind = (r.origin?.kind || "").trim().toLowerCase();
        return (
          (kind === "webhook" || kind === "file_watch") &&
          r.status !== "failed" &&
          r.status !== "rejected"
        );
      })
      .slice(0, 5);

  const skippedCount = () =>
    props.scheduleStatuses.filter(
      (s) =>
        Boolean(s.last_skip_reason) ||
        Boolean(s.token_budget_status?.enabled && s.token_budget_status?.exceeded),
    ).length;

  const enabledSchedulesCount = () =>
    props.scheduleStatuses.filter((s) => s.enabled).length;

  const hasContent = () =>
    failedRuns().length > 0 ||
    props.scheduleStatuses.length > 0 ||
    recentTriggerRuns().length > 0;

  return (
    <SettingsGroup
      testID="overview-autorun-health-section"
      compactTitle
      title={L("Auto-run health", "自动运行健康度")}
      right={
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <If
            when={failedRuns().length > 0 || skippedCount() > 0}
            else={
              <Badge
                size="sm"
                variant={
                  props.scheduleStatuses.length > 0 || props.autoRuns.length > 0
                    ? "info"
                    : "neutral"
                }
                label={
                  props.scheduleStatuses.length > 0 || props.autoRuns.length > 0
                    ? L(
                        `${enabledSchedulesCount()} scheduled · ${props.autoRuns.length} runs`,
                        `${enabledSchedulesCount()} 个定时 · ${props.autoRuns.length} 次运行`,
                      )
                    : L("None active", "未配置")
                }
              />
            }
          >
            <Badge
              size="sm"
              variant={failedRuns().length > 0 ? "danger" : "warn"}
              label={L(
                `${failedRuns().length} failed · ${skippedCount()} skipped`,
                `${failedRuns().length} 失败 · ${skippedCount()} 跳过`,
              )}
            />
          </If>
          <Button
            size="sm"
            variant="ghost"
            label={L("Manage", "管理工作流")}
            testID="overview-manage-autorun-btn"
            onPress={props.onManageAutorun}
          />
        </View>
      }
      cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
    >
      <If
        when={hasContent()}
        else={
          <SettingsItem compact first style={{ paddingVertical: 14 }}>
            <Text style={{ fontSize: 13, color: colors.faint }}>
              {L(
                "No scheduled, webhook, or file-watch runs recorded yet. Configure Auto-run in Workflows.",
                "暂无定时、Webhook 或文件监听自动运行记录；可在「工作流」中开启自动运行。",
              )}
            </Text>
          </SettingsItem>
        }
      >
        <View>
          <Each of={failedRuns()} key={(r) => `fail:${r.trace_id}`}>
            {(run, idx) => (
              <SettingsItem
                compact
                first={idx() === 0}
                testID={`overview-autorun-fail-${run().trace_id}`}
                onPress={() => void openRunDetail(run().trace_id)}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Indicator status="error" />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                        {run().workflow_name}
                      </Text>
                      <Badge
                        size="sm"
                        variant="neutral"
                        label={localizeOriginKind(run().source, run().origin)}
                      />
                      <Badge
                        size="sm"
                        variant="danger"
                        label={runStatusLabel(run().status)}
                      />
                    </View>
                    <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 1 }}>
                      {run().error || L("Automated run failed", "自动运行失败")}
                    </Text>
                  </View>
                  <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {since(run().started_at)}
                  </Text>
                </>
              </SettingsItem>
            )}
          </Each>

          <Each
            of={props.scheduleStatuses}
            key={(s) => `sched:${s.workspace_id}:${s.kind ?? "workflow"}:${s.item_id ?? s.workflow_name}`}
          >
            {(sched, idx) => {
              const budget = () => sched().token_budget_status ?? null;
              const tripped = () => Boolean(budget()?.enabled && budget()?.exceeded);
              const skipped = () => Boolean(sched().last_skip_reason) || tripped();
              const netStatus = () => sched().network_status ?? null;
              const netDisplayList = () => {
                const unconfigured = sched().unconfigured_networks ?? [];
                const required = sched().network ?? [];
                return (unconfigured.length > 0 ? unconfigured : required).join(", ");
              };
              return (
                <SettingsItem
                  compact
                  first={failedRuns().length === 0 && idx() === 0}
                  testID={`overview-autorun-sched-${sched().workflow_name}`}
                  onPress={() => {
                    const tid = sched().last_trace_id;
                    if (tid) {
                      void openRunDetail(tid);
                    } else {
                      void openWorkflowEditor(sched().workflow_name);
                    }
                  }}
                  style={{ flexDirection: "row", alignItems: "center" }}
                >
                  <>
                    <Indicator
                      status={
                        tripped()
                          ? "error"
                          : sched().enabled
                            ? netStatus() === "unconfigured"
                              ? "waiting"
                              : netStatus() === "waiting"
                                ? "idle"
                                : sched().last_run_status
                                  ? runStatusIndicator(sched().last_run_status)
                                  : "online"
                            : "idle"
                      }
                    />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                        <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                          {sched().display_name ?? sched().workflow_name}
                        </Text>
                        <Badge size="sm" variant="neutral" label={L("Schedule", "定时")} />
                        <Badge size="sm" variant="neutral" label={sched().expression} />
                        <If when={skipped()}>
                          <Badge size="sm" variant="warn" label={L("Skipped", "已跳过")} />
                        </If>
                        <If when={sched().enabled && Boolean(sched().in_silent_window)}>
                          <Badge size="sm" variant="neutral" label={L("Silent window", "静默时段")} />
                        </If>
                        <If when={sched().enabled && !sched().in_silent_window && Boolean(sched().active_rule_label)}>
                          <Badge
                            size="sm"
                            variant="neutral"
                            label={L(`Active: ${sched().active_rule_label!}`, `命中：${sched().active_rule_label!}`)}
                          />
                        </If>
                        <If when={sched().enabled && netStatus() === "waiting"}>
                          <Badge
                            size="sm"
                            variant="neutral"
                            testID={`overview-sched-net-waiting-${sched().workflow_name}`}
                            label={L(
                              `Waiting for network: ${netDisplayList()}`,
                              `等待网络：${netDisplayList()}`,
                            )}
                          />
                        </If>
                        <If when={sched().enabled && netStatus() === "unconfigured"}>
                          <Badge
                            size="sm"
                            variant="warn"
                            testID={`overview-sched-net-unconfigured-${sched().workflow_name}`}
                            label={L(
                              `Unconfigured network: ${netDisplayList()}`,
                              `网络未配置：${netDisplayList()}`,
                            )}
                          />
                        </If>
                        <If when={sched().enabled && netStatus() === "matched" && Boolean(sched().matched_network)}>
                          <Badge
                            size="sm"
                            variant="neutral"
                            testID={`overview-sched-net-matched-${sched().workflow_name}`}
                            label={L(
                              `Network: ${sched().matched_network!}`,
                              `网络：${sched().matched_network!}`,
                            )}
                          />
                        </If>
                        <TokenBudgetBadge status={budget()} size="sm" />
                      </View>
                      <TokenBudgetAlertBanner
                        status={budget()}
                        skipReason={sched().last_skip_reason}
                        compact
                      />
                      <Text style={{ fontSize: 12, color: colors.faint }}>
                        {sched().last_run_at
                          ? L(
                              `Last: ${runStatusLabel(sched().last_run_status)} (${since(sched().last_run_at)})`,
                              `上次：${runStatusLabel(sched().last_run_status)}（${since(sched().last_run_at)}）`,
                            )
                          : L("No scheduled runs yet", "尚未触发过定时运行")}
                      </Text>
                    </View>
                    <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                      {formatUpcoming(sched().next_run_at, sched().enabled)}
                    </Text>
                  </>
                </SettingsItem>
              );
            }}
          </Each>

          <Each of={recentTriggerRuns()} key={(r) => `trig:${r.trace_id}`}>
            {(run, idx) => (
              <SettingsItem
                compact
                first={
                  failedRuns().length === 0 &&
                  props.scheduleStatuses.length === 0 &&
                  idx() === 0
                }
                testID={`overview-autorun-run-${run().trace_id}`}
                onPress={() => void openRunDetail(run().trace_id)}
                style={{ flexDirection: "row", alignItems: "center" }}
              >
                <>
                  <Indicator status={runStatusIndicator(run().status)} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                        {run().workflow_name}
                      </Text>
                      <Badge
                        size="sm"
                        variant="neutral"
                        label={localizeOriginKind(run().source, run().origin)}
                      />
                      <Badge
                        size="sm"
                        variant={runStatusBadgeVariant(run().status, { completedAsInfo: true })}
                        label={runStatusLabel(run().status)}
                      />
                    </View>
                    <If when={Boolean(run().origin?.trigger_id)}>
                      <Text style={{ fontSize: 12, color: colors.faint }}>
                        {L(`Trigger: ${run().origin!.trigger_id!}`, `触发器：${run().origin!.trigger_id!}`)}
                      </Text>
                    </If>
                  </View>
                  <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                    {since(run().started_at)}
                  </Text>
                </>
              </SettingsItem>
            )}
          </Each>
        </View>
      </If>
    </SettingsGroup>
  );
}
