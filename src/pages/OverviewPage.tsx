import { Scroll, signal, Text, View } from "nsh";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { L, localizeRunSource } from "../lib/i18n";
import { formatProviderLabel } from "../lib/modelI18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { formatDuration, formatUpcoming, since } from "../lib/time";
import {
  cancelRun,
  getScheduleStatuses,
  getServiceStatuses,
  getStatsOverview,
  getStatsRange,
  getStatsScope,
  getWorkflows,
  isSidebarOpen,
  isStatsLoading,
  openRunDetail,
  openWorkflowEditor,
  refreshSchedules,
  refreshServices,
  refreshStats,
  restartManagedService,
  selectSection,
  setNewRunModalOpen,
  setSettingsTab,
  setSidebarOpen,
  setStatsRange,
  setStatsScope,
  startManagedService,
} from "../store/appStore";
import type {
  ManagedServiceStatus,
  PricingCurrency,
  RunStatus,
  ServiceRunState,
  StatsRange,
  StatsScope,
  TokenBudgetStatus,
} from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  Column,
  colors,
  corner,
  Icon,
  IconButton,
  Indicator,
  type IndicatorStatus,
  mono,
  PageBar,
  PageHeader,
  pushToast,
  SectionLabel,
  Segmented,
  Separator,
} from "../ui";

function formatTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return n.toLocaleString("en-US");
}

function formatMoney(amount: number, currency: PricingCurrency): string {
  const sym = currency === "CNY" ? "¥" : "$";
  if (!Number.isFinite(amount) || amount <= 0) return `${sym}0.00`;
  if (amount < 0.01) return `${sym}${amount.toFixed(4)}`;
  return `${sym}${amount.toFixed(2)}`;
}

function statusToIndicator(status?: RunStatus | null): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "completed":
      return "done";
    case "failed":
    case "rejected":
      return "error";
    default:
      return "idle";
  }
}

function statusLabel(status?: RunStatus | null): string {
  switch (status) {
    case "running":
      return L("Running", "运行中");
    case "waiting_approval":
      return L("Waiting approval", "等待审批");
    case "completed":
      return L("Completed", "已完成");
    case "failed":
      return L("Failed", "已失败");
    case "rejected":
      return L("Rejected", "已拒绝");
    case "cancelled":
      return L("Cancelled", "已取消");
    default:
      return L("Never run", "未运行");
  }
}

function statusBadgeVariant(status?: RunStatus | null): BadgeVariant {
  switch (status) {
    case "running":
      return "info";
    case "waiting_approval":
      return "warn";
    case "failed":
    case "rejected":
      return "danger";
    default:
      return "neutral";
  }
}

function serviceIndicatorStatus(state?: ServiceRunState): IndicatorStatus {
  switch (state) {
    case "running":
      return "done";
    case "starting":
    case "stopping":
      return "running";
    case "crashed":
      return "error";
    case "stopped":
    default:
      return "idle";
  }
}

function serviceBadgeVariant(state?: ServiceRunState): BadgeVariant {
  switch (state) {
    case "running":
      return "info";
    case "starting":
    case "stopping":
      return "warn";
    case "crashed":
      return "danger";
    default:
      return "neutral";
  }
}

function serviceStateLabel(state?: ServiceRunState, pid?: number | null): string {
  switch (state) {
    case "running":
      return pid ? L(`Running · PID ${pid}`, `运行中 · PID ${pid}`) : L("Running", "运行中");
    case "starting":
      return L("Starting", "启动中");
    case "stopping":
      return L("Stopping", "停止中");
    case "crashed":
      return L("Crashed", "异常退出");
    case "stopped":
    default:
      return L("Stopped", "已停止");
  }
}

function budgetPillLabel(st: TokenBudgetStatus): string {
  if (st.exceeded) {
    return st.max_tokens
      ? L(
          `Tripped ${formatTokens(st.used_tokens)}/${formatTokens(st.max_tokens)}`,
          `已熔断 ${formatTokens(st.used_tokens)}/${formatTokens(st.max_tokens)}`,
        )
      : L("Budget tripped", "预算已熔断");
  }
  if (st.max_tokens) {
    const pct = st.utilization_pct ?? Math.min(100, Math.round((st.used_tokens / st.max_tokens) * 100));
    return L(
      `${formatTokens(st.used_tokens)}/${formatTokens(st.max_tokens)} (${pct}%)`,
      `预算 ${formatTokens(st.used_tokens)}/${formatTokens(st.max_tokens)} (${pct}%)`,
    );
  }
  return L(`Window ${st.window}`, `窗口 ${st.window}`);
}

function budgetPillVariant(st: TokenBudgetStatus): BadgeVariant {
  if (st.exceeded) return "danger";
  if ((st.utilization_pct ?? 0) >= 80) return "warn";
  return "neutral";
}

function MetricCard(props: {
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

export function OverviewPage() {
  const cancellingTraceId = signal<string | null>(null);
  const serviceActionId = signal<string | null>(null);

  const stats = () => getStatsOverview();
  const compact = () => getUiDensity() === "compact";
  const activeRuns = () => stats()?.active_runs ?? [];
  const pendingApprovals = () => stats()?.pending_approvals ?? [];
  const dailyPoints = () => (stats()?.daily ?? []).slice(-14);
  const modelRows = () => stats()?.by_model ?? [];
  const workflowRows = () => stats()?.by_workflow ?? [];
  const services = () => getServiceStatuses();
  const runningServiceCount = () =>
    services().filter((s) => s.state === "running" || s.state === "starting").length;
  const crashedServiceCount = () =>
    services().filter((s) => s.state === "crashed").length;
  const budgetByWorkflowName = () => {
    const map: Record<string, TokenBudgetStatus> = {};
    for (const wf of getWorkflows()) {
      if (wf.token_budget_status?.enabled) {
        map[wf.name] = wf.token_budget_status;
      }
    }
    return map;
  };

  const maxDailyTokens = () => {
    let max = 1;
    for (const pt of dailyPoints()) {
      if (pt.total_tokens > max) max = pt.total_tokens;
      if (pt.runs > max && pt.total_tokens === 0) max = pt.runs;
    }
    return max;
  };

  const successRateLabel = () => {
    const s = stats();
    if (!s) return "—";
    const finished = s.completed_runs + s.failed_runs + s.rejected_runs + s.cancelled_runs;
    if (finished === 0) return L("No finished runs", "暂无已结束运行");
    const pct = Math.round((s.completed_runs / finished) * 100);
    return L(
      `${pct}% success (${s.completed_runs}/${finished})`,
      `成功率 ${pct}%（${s.completed_runs}/${finished}）`,
    );
  };

  const tokenSubLabel = () => {
    const s = stats();
    if (!s) return "";
    const parts = [
      L(`In ${formatTokens(s.tokens.prompt_tokens)}`, `输入 ${formatTokens(s.tokens.prompt_tokens)}`),
      L(`Out ${formatTokens(s.tokens.completion_tokens)}`, `输出 ${formatTokens(s.tokens.completion_tokens)}`),
    ];
    if ((s.tokens.cached_prompt_tokens ?? 0) > 0) {
      parts.push(
        L(
          `Cached ${formatTokens(s.tokens.cached_prompt_tokens ?? 0)}`,
          `缓存 ${formatTokens(s.tokens.cached_prompt_tokens ?? 0)}`,
        ),
      );
    }
    if ((s.tokens.reasoning_tokens ?? 0) > 0) {
      parts.push(
        L(
          `Reasoning ${formatTokens(s.tokens.reasoning_tokens ?? 0)}`,
          `推理 ${formatTokens(s.tokens.reasoning_tokens ?? 0)}`,
        ),
      );
    }
    return parts.join(" · ");
  };

  const costDisplay = () => {
    const s = stats();
    if (!s) return { main: "$0.00", sub: "" };
    const hasUsd = s.estimated_cost_usd > 0;
    const hasCny = s.estimated_cost_cny > 0;
    const hasAnyPriced = s.by_model.some((m) => m.estimated_cost !== undefined && m.estimated_cost !== null);
    if (!hasUsd && !hasCny) {
      return {
        main: "—",
        sub: hasAnyPriced
          ? L("Zero billed cost in range", "当前范围内暂未产生计费")
          : L("Configure pricing under Settings → Models", "可在 设置 → 模型 中配置单价以估算费用"),
      };
    }
    if (hasUsd && hasCny) {
      return {
        main: formatMoney(s.estimated_cost_usd, "USD"),
        sub: `+ ${formatMoney(s.estimated_cost_cny, "CNY")}`,
      };
    }
    if (hasCny) {
      return {
        main: formatMoney(s.estimated_cost_cny, "CNY"),
        sub: L("Estimated from configured model rates", "按模型配置单价估算"),
      };
    }
    return {
      main: formatMoney(s.estimated_cost_usd, "USD"),
      sub: L("Estimated from configured model rates", "按模型配置单价估算"),
    };
  };

  const showOnboarding = () =>
    !getOnboardingDismissed() &&
    (stats()?.total_runs ?? 0) === 0;

  const handleCancel = async (traceId: string) => {
    if (cancellingTraceId()) return;
    cancellingTraceId.set(traceId);
    try {
      await cancelRun(traceId);
    } catch (err) {
      pushToast({
        title: L("Failed to cancel run", "中止运行失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      cancellingTraceId.set(null);
    }
  };

  const handleServiceAction = async (svc: ManagedServiceStatus, action: "start" | "restart") => {
    if (serviceActionId()) return;
    serviceActionId.set(svc.id);
    try {
      if (action === "start") {
        await startManagedService(svc.id, svc.workspace_id);
      } else {
        await restartManagedService(svc.id, svc.workspace_id);
      }
      pushToast({
        title:
          action === "start"
            ? L(`Started service ${svc.name || svc.id}`, `已启动服务 ${svc.name || svc.id}`)
            : L(`Restarted service ${svc.name || svc.id}`, `已重启服务 ${svc.name || svc.id}`),
        tone: "success",
        timeoutMs: 2500,
      });
    } catch (err) {
      pushToast({
        title: L("Service operation failed", "服务操作失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      serviceActionId.set(null);
    }
  };

  return (
    <View testID="overview-page" style={{ flex: 1 }}>
      <PageBar
        title={L("Overview", "概览")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={getStatsRange()}
            options={[
              { value: "today", label: L("Today", "今天"), testID: "overview-range-today" },
              { value: "7d", label: L("7d", "7天"), testID: "overview-range-7d" },
              { value: "30d", label: L("30d", "30天"), testID: "overview-range-30d" },
              { value: "all", label: L("All", "全部"), testID: "overview-range-all" },
            ]}
            onChange={(v) => void setStatsRange(v as StatsRange)}
          />
          <Segmented
            size="small"
            value={getStatsScope()}
            options={[
              { value: "workspace", label: L("Workspace", "当前工作区"), testID: "overview-scope-workspace" },
              { value: "all", label: L("All", "全部工作区"), testID: "overview-scope-all" },
            ]}
            onChange={(v) => void setStatsScope(v as StatsScope)}
          />
          <IconButton
            icon="refresh"
            label={L("Refresh dashboard", "刷新概览")}
            testID="overview-refresh-btn"
            onPress={() => void Promise.all([refreshStats(), refreshSchedules(), refreshServices()])}
          />
          <Button
            variant="primary"
            size="sm"
            icon="plus"
            label={L("New run", "新建运行")}
            testID="overview-new-run-btn"
            onPress={() => setNewRunModalOpen(true)}
          />
        </>
      </PageBar>

      <Scroll style={{ flex: 1 }}>
        <Column max={880} gap={compact() ? 18 : 24}>
          <PageHeader>
            <>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <Text style={{ fontSize: 20, fontWeight: "600", color: colors.text }}>
                  {L("Workspace Workbench", "工作台概览")}
                </Text>
                <If when={isStatsLoading()}>
                  <Text style={{ fontSize: 12, color: colors.faint }}>
                    {L("Updating…", "更新中…")}
                  </Text>
                </If>
              </View>
              <Text style={{ fontSize: 13.5, color: colors.muted }}>
                {L(
                  "Live session activity, token & cost analytics, and scheduled workflow health.",
                  "实时掌握会话运行状态、多模型 Token 与费用消耗及定时任务健康度。",
                )}
              </Text>
            </>
          </PageHeader>

          <If when={showOnboarding()}>
            <OnboardingBanner />
          </If>

          {/* Live Sessions & Approvals */}
          <View testID="overview-live-section" style={{ gap: 8 }}>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <SectionLabel title={L("Live Activity", "实时会话与审批")} />
              <If
                when={activeRuns().length > 0 || pendingApprovals().length > 0}
                else={
                  <Badge size="sm" variant="neutral" label={L("Idle", "当前空闲")} />
                }
              >
                <Badge
                  size="sm"
                  variant={pendingApprovals().length > 0 ? "warn" : "info"}
                  label={L(
                    `${activeRuns().length} active · ${pendingApprovals().length} pending approval`,
                    `${activeRuns().length} 个运行中 · ${pendingApprovals().length} 项待审批`,
                  )}
                />
              </If>
            </View>

            <View
              style={{
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.02),
                overflow: "hidden",
              }}
            >
              <If
                when={activeRuns().length > 0 || pendingApprovals().length > 0}
                else={
                  <View
                    style={{
                      paddingHorizontal: 14,
                      paddingVertical: 14,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 10,
                    }}
                  >
                    <Indicator status="done" />
                    <Text style={{ fontSize: 13.5, color: colors.muted }}>
                      {L(
                        "No sessions are running right now. Launch a workflow or schedule one to automate.",
                        "当前没有正在运行或等待审批的会话。",
                      )}
                    </Text>
                  </View>
                }
              >
                <View>
                  <Each of={activeRuns()} key={(r) => r.trace_id}>
                    {(run, idx) => (
                      <View
                        testID={`overview-active-run-${run().trace_id}`}
                        style={{
                          position: "relative",
                          paddingHorizontal: 14,
                          paddingVertical: 10,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 10,
                        }}
                      >
                        <If when={idx() > 0}>
                          <Separator top inset={14} />
                        </If>
                        <Indicator status={statusToIndicator(run().status)} />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <Text style={{ fontSize: 14, fontWeight: "500", color: colors.text }}>
                              {run().workflow_name}
                            </Text>
                            <Badge
                              size="sm"
                              variant={statusBadgeVariant(run().status)}
                              label={statusLabel(run().status)}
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
                              `${formatTokens(run().total_tokens.total_tokens)} tok`,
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
                            loading={cancellingTraceId() === run().trace_id}
                            testID={`overview-cancel-${run().trace_id}`}
                            onPress={() => void handleCancel(run().trace_id)}
                          />
                        </View>
                      </View>
                    )}
                  </Each>

                  <Each of={pendingApprovals()} key={(a) => a.approval_id}>
                    {(apr, idx) => (
                      <View
                        testID={`overview-pending-apr-${apr().approval_id}`}
                        style={{
                          position: "relative",
                          paddingHorizontal: 14,
                          paddingVertical: 10,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 10,
                        }}
                      >
                        <If when={activeRuns().length > 0 || idx() > 0}>
                          <Separator top inset={14} />
                        </If>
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
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </View>

          {/* Managed Services Health */}
          <If when={services().length > 0}>
            <View testID="overview-services-section" style={{ gap: 8 }}>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <SectionLabel title={L("Managed Services", "常驻服务健康度")} />
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Badge
                    size="sm"
                    variant={
                      crashedServiceCount() > 0
                        ? "danger"
                        : runningServiceCount() === services().length
                          ? "info"
                          : "warn"
                    }
                    label={
                      crashedServiceCount() > 0
                        ? L(
                            `${runningServiceCount()}/${services().length} running · ${crashedServiceCount()} crashed`,
                            `${runningServiceCount()}/${services().length} 运行中 · ${crashedServiceCount()} 异常`,
                          )
                        : L(
                            `${runningServiceCount()}/${services().length} running`,
                            `${runningServiceCount()}/${services().length} 运行中`,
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
              </View>
              <View
                style={{
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: alpha(colors.text, 0.02),
                  overflow: "hidden",
                }}
              >
                <Each of={services()} key={(s) => `${s.workspace_id}:${s.id}`}>
                  {(svc, idx) => {
                    const isRunning = () => svc().state === "running" || svc().state === "starting";
                    return (
                      <View
                        testID={`overview-service-row-${svc().id}`}
                        style={{
                          position: "relative",
                          paddingHorizontal: 14,
                          paddingVertical: 10,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 10,
                        }}
                      >
                        <If when={idx() > 0}>
                          <Separator top inset={14} />
                        </If>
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
                              loading={serviceActionId() === svc().id}
                              testID={`overview-service-start-${svc().id}`}
                              onPress={() => void handleServiceAction(svc(), "start")}
                            />
                          }
                        >
                          <Button
                            size="sm"
                            variant="ghost"
                            icon="refresh"
                            label={L("Restart", "重启")}
                            loading={serviceActionId() === svc().id}
                            testID={`overview-service-restart-${svc().id}`}
                            onPress={() => void handleServiceAction(svc(), "restart")}
                          />
                        </If>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </View>
          </If>

          {/* KPI Metric Cards */}
          <View testID="overview-kpi-strip" style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
            <MetricCard
              testID="overview-kpi-runs"
              label={L("Workflow Runs", "运行次数")}
              value={String(stats()?.total_runs ?? 0)}
              sub={successRateLabel()}
            />
            <MetricCard
              testID="overview-kpi-tokens"
              label={L("Total Tokens", "Token 总消耗")}
              value={formatTokens(stats()?.tokens.total_tokens ?? 0)}
              sub={tokenSubLabel()}
              badge={stats()?.tokens.estimated ? L("~Est.", "~含估算") : undefined}
              badgeVariant="warn"
            />
            <MetricCard
              testID="overview-kpi-cost"
              label={L("Estimated Cost", "估算费用")}
              value={costDisplay().main}
              sub={costDisplay().sub}
            />
            <MetricCard
              testID="overview-kpi-latency"
              label={L("Avg Latency", "平均耗时")}
              value={formatDuration(stats()?.avg_latency_ms ?? 0)}
              sub={L(
                `${stats()?.cancelled_runs ?? 0} cancelled · ${stats()?.failed_runs ?? 0} failed`,
                `${stats()?.cancelled_runs ?? 0} 已取消 · ${stats()?.failed_runs ?? 0} 失败`,
              )}
            />
          </View>

          {/* Daily Activity Trend */}
          <View testID="overview-trend-section" style={{ gap: 8 }}>
            <SectionLabel title={L("Daily Token & Run Trend", "每日用量趋势")} />
            <View
              style={{
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.02),
                padding: 14,
              }}
            >
              <If
                when={dailyPoints().length > 0}
                else={
                  <Text style={{ fontSize: 13, color: colors.faint }}>
                    {L("No usage data recorded in this period.", "当前时间范围内暂无用量记录。")}
                  </Text>
                }
              >
                <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 8, height: 96, paddingTop: 8 }}>
                  <Each of={dailyPoints()} key={(pt) => pt.date}>
                    {(pt) => {
                      const metric = () => (pt().total_tokens > 0 ? pt().total_tokens : pt().runs);
                      const barHeight = () =>
                        Math.max(6, Math.round((metric() / Math.max(1, maxDailyTokens())) * 54));
                      return (
                        <View
                          style={{
                            flex: 1,
                            minWidth: 28,
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 4,
                          }}
                        >
                          <Text style={{ fontSize: 10.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                            {pt().total_tokens > 0 ? formatTokens(pt().total_tokens) : String(pt().runs)}
                          </Text>
                          <View
                            style={{
                              width: "70%",
                              maxWidth: 28,
                              height: barHeight(),
                              borderRadius: 4,
                              backgroundColor:
                                pt().failed > 0 && pt().completed === 0
                                  ? alpha(colors.danger, 0.75)
                                  : colors.accent,
                            }}
                          />
                          <Text style={{ fontSize: 10.5, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                            {pt().date.slice(5)}
                          </Text>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </If>
            </View>
          </View>

          {/* Breakdown by Model */}
          <View testID="overview-models-section" style={{ gap: 8 }}>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <SectionLabel title={L("Usage by Model", "按模型 Token 与费用")} />
              <Button
                size="sm"
                variant="ghost"
                label={L("Configure models", "配置模型与单价")}
                onPress={() => {
                  setSettingsTab("models");
                  selectSection("settings");
                }}
              />
            </View>
            <View
              style={{
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.02),
                overflow: "hidden",
              }}
            >
              <If
                when={modelRows().length > 0}
                else={
                  <View style={{ padding: 14 }}>
                    <Text style={{ fontSize: 13, color: colors.faint }}>
                      {L("No LLM calls recorded in this window.", "当前时间范围内暂无 LLM 调用记录。")}
                    </Text>
                  </View>
                }
              >
                <View>
                  <Each of={modelRows()} key={(m) => m.model}>
                    {(row, idx) => (
                      <View
                        style={{
                          position: "relative",
                          paddingHorizontal: 14,
                          paddingVertical: 10,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 10,
                        }}
                      >
                        <If when={idx() > 0}>
                          <Separator top inset={14} />
                        </If>
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                            <Text style={{ fontFamily: mono, fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                              {row().model}
                            </Text>
                            <If when={Boolean(row().provider)}>
                              <Badge size="sm" variant="neutral" label={formatProviderLabel(row().provider)} />
                            </If>
                            <If when={Boolean(row().tokens.estimated)}>
                              <Badge size="sm" variant="warn" label={L("~Est.", "~估算")} />
                            </If>
                          </View>
                          <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                            {[
                              L(`${row().calls} calls`, `${row().calls} 次调用`),
                              L(`In ${formatTokens(row().tokens.prompt_tokens)}`, `输入 ${formatTokens(row().tokens.prompt_tokens)}`),
                              L(`Out ${formatTokens(row().tokens.completion_tokens)}`, `输出 ${formatTokens(row().tokens.completion_tokens)}`),
                              ...((row().tokens.cached_prompt_tokens ?? 0) > 0
                                ? [L(`Cached ${formatTokens(row().tokens.cached_prompt_tokens ?? 0)}`, `缓存 ${formatTokens(row().tokens.cached_prompt_tokens ?? 0)}`)]
                                : []),
                              ...((row().tokens.reasoning_tokens ?? 0) > 0
                                ? [L(`Reason ${formatTokens(row().tokens.reasoning_tokens ?? 0)}`, `推理 ${formatTokens(row().tokens.reasoning_tokens ?? 0)}`)]
                                : []),
                            ].join(" · ")}
                          </Text>
                        </View>
                        <View style={{ alignItems: "flex-end", gap: 2 }}>
                          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text, fontVariant: ["tabular-nums"] }}>
                            {`${formatTokens(row().tokens.total_tokens)} tok`}
                          </Text>
                          <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                            {row().estimated_cost !== undefined && row().estimated_cost !== null
                              ? formatMoney(row().estimated_cost!, row().currency ?? "USD")
                              : L("No pricing", "未配置单价")}
                          </Text>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </View>

          {/* Breakdown by Workflow & Scheduled Workflows */}
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 16 }}>
            <View testID="overview-workflows-section" style={{ flex: 1, minWidth: 320, gap: 8 }}>
              <SectionLabel title={L("Top Workflows", "按工作流统计")} />
              <View
                style={{
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: alpha(colors.text, 0.02),
                  overflow: "hidden",
                }}
              >
                <If
                  when={workflowRows().length > 0}
                  else={
                    <View style={{ padding: 14 }}>
                      <Text style={{ fontSize: 13, color: colors.faint }}>
                        {L("No workflow runs recorded yet.", "暂无工作流运行统计。")}
                      </Text>
                    </View>
                  }
                >
                  <View>
                    <Each of={workflowRows()} key={(w) => `${w.workspace_id}:${w.workflow_name}`}>
                      {(wf, idx) => {
                        const wfBudget = () => budgetByWorkflowName()[wf().workflow_name] ?? null;
                        return (
                          <View
                            role="button"
                            onPress={() => {
                              if (wf().workflow_name.startsWith("job:")) {
                                selectSection("schedules");
                              } else {
                                void openWorkflowEditor(wf().workflow_name);
                              }
                            }}
                            hoverStyle={{ backgroundColor: alpha(colors.text, 0.05) }}
                            style={{
                              position: "relative",
                              paddingHorizontal: 14,
                              paddingVertical: 10,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 10,
                            }}
                          >
                            <If when={idx() > 0}>
                              <Separator top inset={14} />
                            </If>
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                                  {wf().workflow_name}
                                </Text>
                                <If when={Boolean(wfBudget()?.enabled)}>
                                  <Badge
                                    size="sm"
                                    variant={budgetPillVariant(wfBudget()!)}
                                    label={budgetPillLabel(wfBudget()!)}
                                  />
                                </If>
                              </View>
                              <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                {L(
                                  `${wf().runs} runs · ${wf().completed} ok · avg ${formatDuration(wf().avg_latency_ms)}`,
                                  `${wf().runs} 次运行 · ${wf().completed} 成功 · 均耗时 ${formatDuration(wf().avg_latency_ms)}`,
                                )}
                              </Text>
                            </View>
                            <Text style={{ fontSize: 13, fontWeight: "500", color: colors.muted, fontVariant: ["tabular-nums"] }}>
                              {`${formatTokens(wf().total_tokens.total_tokens)} tok`}
                            </Text>
                          </View>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </View>
            </View>

            <View testID="overview-schedules-section" style={{ flex: 1, minWidth: 320, gap: 8 }}>
              <SectionLabel title={L("Scheduled Workflows", "定时任务健康度")} />
              <View
                style={{
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: alpha(colors.text, 0.02),
                  overflow: "hidden",
                }}
              >
                <If
                  when={getScheduleStatuses().length > 0}
                  else={
                    <View style={{ padding: 14 }}>
                      <Text style={{ fontSize: 13, color: colors.faint }}>
                        {L(
                          "No schedules configured yet. Enable `schedule` in Workflow Studio.",
                          "暂无定时工作流；可在工作流可视化编辑器中一键开启定时触发。",
                        )}
                      </Text>
                    </View>
                  }
                >
                  <View>
                    <Each of={getScheduleStatuses()} key={(s) => `${s.workspace_id}:${s.kind ?? "workflow"}:${s.item_id ?? s.workflow_name}`}>
                      {(sched, idx) => {
                        const budget = () => sched().token_budget_status ?? null;
                        const tripped = () => Boolean(budget()?.enabled && budget()?.exceeded);
                        return (
                          <View
                            role="button"
                            onPress={() => {
                              const tid = sched().last_trace_id;
                              if (tid) {
                                void openRunDetail(tid);
                              } else if (sched().kind === "job") {
                                selectSection("schedules");
                              } else {
                                void openWorkflowEditor(sched().workflow_name);
                              }
                            }}
                            hoverStyle={{ backgroundColor: alpha(colors.text, 0.05) }}
                            style={{
                              position: "relative",
                              paddingHorizontal: 14,
                              paddingVertical: 10,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 10,
                            }}
                          >
                            <If when={idx() > 0}>
                              <Separator top inset={14} />
                            </If>
                            <Indicator
                              status={
                                tripped()
                                  ? "error"
                                  : sched().enabled
                                    ? sched().last_run_status
                                      ? statusToIndicator(sched().last_run_status)
                                      : "online"
                                    : "idle"
                              }
                            />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                                <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                                  {sched().display_name ?? sched().workflow_name}
                                </Text>
                                <If when={sched().kind === "job" && Boolean(sched().target_label)}>
                                  <Badge size="sm" variant="neutral" label={sched().target_label!} />
                                </If>
                                <Badge size="sm" variant="neutral" label={sched().expression} />
                                <If when={sched().enabled && Boolean(sched().in_silent_window)}>
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={L("Silent window", "静默时段")}
                                  />
                                </If>
                                <If when={sched().enabled && !sched().in_silent_window && Boolean(sched().active_rule_label)}>
                                  <Badge
                                    size="sm"
                                    variant="neutral"
                                    label={L(`Active: ${sched().active_rule_label!}`, `命中：${sched().active_rule_label!}`)}
                                  />
                                </If>
                                <If when={Boolean(budget()?.enabled)}>
                                  <Badge
                                    size="sm"
                                    variant={budgetPillVariant(budget()!)}
                                    label={budgetPillLabel(budget()!)}
                                  />
                                </If>
                              </View>
                              <If when={tripped() || Boolean(sched().last_skip_reason)}>
                                <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 1 }}>
                                  {sched().last_skip_reason
                                    ? sched().last_skip_reason!
                                    : budget()?.resets_at
                                      ? L(
                                          `Breaker tripped · resets ${formatUpcoming(budget()!.resets_at, true)}`,
                                          `已触发熔断 · 恢复：${formatUpcoming(budget()!.resets_at, true)}`,
                                        )
                                      : L("Breaker tripped · window token limit reached", "已触发熔断 · 窗口 Token 已耗尽")}
                                </Text>
                              </If>
                              <Text style={{ fontSize: 12, color: colors.faint }}>
                                {sched().last_run_at
                                  ? L(
                                      `Last: ${statusLabel(sched().last_run_status)} (${since(sched().last_run_at)})`,
                                      `上次：${statusLabel(sched().last_run_status)}（${since(sched().last_run_at)}）`,
                                    )
                                  : L("No scheduled runs yet", "尚未触发过定时运行")}
                              </Text>
                            </View>
                            <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                              {formatUpcoming(sched().next_run_at, sched().enabled)}
                            </Text>
                          </View>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </View>
            </View>
          </View>
        </Column>
      </Scroll>
    </View>
  );
}
