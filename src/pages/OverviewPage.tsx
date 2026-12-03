import { Scroll, signal, Text, View } from "nsh";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { L } from "../lib/i18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { formatCompactTokens, formatMoney } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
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
  refreshKnowledgeGaps,
  refreshSchedules,
  refreshServices,
  refreshStats,
  restartManagedService,
  setNewRunModalOpen,
  setSidebarOpen,
  setStatsRange,
  setStatsScope,
  startManagedService,
} from "../store/appStore";
import type {
  ManagedServiceStatus,
  StatsRange,
  StatsScope,
  TokenBudgetStatus,
} from "../store/types";
import {
  Button,
  colors,
  Column,
  IconButton,
  PageBar,
  PageHeader,
  pushToast,
  Segmented,
} from "../ui";
import {
  OverviewDailyTrendSection,
  OverviewModelBreakdownSection,
  OverviewWorkflowsAndSchedulesSection,
} from "./overview/OverviewChartsAndTables";
import { OverviewKnowledgeGapsSection } from "./overview/OverviewKnowledgeGapsSection";
import {
  MetricCard,
  OverviewLiveActivitySection,
  OverviewServicesSection,
} from "./overview/OverviewLiveSections";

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
      L(`In ${formatCompactTokens(s.tokens.prompt_tokens)}`, `输入 ${formatCompactTokens(s.tokens.prompt_tokens)}`),
      L(
        `Out ${formatCompactTokens(s.tokens.completion_tokens)}`,
        `输出 ${formatCompactTokens(s.tokens.completion_tokens)}`,
      ),
    ];
    if ((s.tokens.cached_prompt_tokens ?? 0) > 0) {
      parts.push(
        L(
          `Cached ${formatCompactTokens(s.tokens.cached_prompt_tokens ?? 0)}`,
          `缓存 ${formatCompactTokens(s.tokens.cached_prompt_tokens ?? 0)}`,
        ),
      );
    }
    if ((s.tokens.reasoning_tokens ?? 0) > 0) {
      parts.push(
        L(
          `Reasoning ${formatCompactTokens(s.tokens.reasoning_tokens ?? 0)}`,
          `推理 ${formatCompactTokens(s.tokens.reasoning_tokens ?? 0)}`,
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

  const showOnboarding = () => !getOnboardingDismissed() && (stats()?.total_runs ?? 0) === 0;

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
            onPress={() =>
              void Promise.all([
                refreshStats(),
                refreshSchedules(),
                refreshServices(),
                refreshKnowledgeGaps(),
              ])
            }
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

          <OverviewLiveActivitySection
            activeRuns={activeRuns()}
            pendingApprovals={pendingApprovals()}
            cancellingTraceId={cancellingTraceId()}
            onCancelRun={(tid) => void handleCancel(tid)}
          />

          <OverviewServicesSection
            services={services()}
            runningServiceCount={runningServiceCount()}
            crashedServiceCount={crashedServiceCount()}
            serviceActionId={serviceActionId()}
            onServiceAction={(svc, action) => void handleServiceAction(svc, action)}
          />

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
              value={formatCompactTokens(stats()?.tokens.total_tokens ?? 0)}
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

          <OverviewDailyTrendSection
            dailyPoints={dailyPoints()}
            maxDailyTokens={maxDailyTokens()}
          />

          <OverviewModelBreakdownSection modelRows={modelRows()} />

          <OverviewWorkflowsAndSchedulesSection
            workflowRows={workflowRows()}
            budgetByWorkflowName={budgetByWorkflowName()}
            scheduleStatuses={getScheduleStatuses()}
          />

          <OverviewKnowledgeGapsSection />
        </Column>
      </Scroll>
    </View>
  );
}
