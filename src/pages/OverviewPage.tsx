import { computed, effect, reduceMotion, Scroll, signal, Text, View, type ViewRef } from "nsh";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { L } from "../lib/i18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { formatCompactTokens, formatMoney } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import {
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getOverviewFocusTarget,
  getOverviewHealthyAutoruns,
  getOverviewProblems,
  getOverviewSince,
  getOverviewVisitBaseline,
  getPendingApprovals,
  getPendingHumanInputs,
  getRuns,
  getServiceStatuses,
  getStatsOverview,
  getStatsRange,
  getStatsScope,
  getWorkflows,
  isSidebarOpen,
  isStatsLoading,
  refreshApprovals,
  refreshHumanInputs,
  refreshKnowledgeGaps,
  refreshOverviewProblems,
  refreshOverviewSince,
  refreshSchedules,
  refreshServices,
  refreshStats,
  restartManagedService,
  selectSection,
  setNewRunModalOpen,
  setOverviewFocusTarget,
  setSidebarOpen,
  setStatsRange,
  setStatsScope,
  setToolsTab,
  setWorkflowDirectoryFilter,
} from "../store/appStore";
import type {
  ApprovalRequestRecord,
  ManagedServiceStatus,
  StatsRange,
  StatsScope,
  TokenBudgetStatus,
} from "../store/types";
import {
  alpha,
  Button,
  cardEdge,
  Collapsible,
  colors,
  Column,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  IconButton,
  PageBar,
  pageContent,
  PageHeader,
  pushToast,
  Segmented,
  size,
  spring,
  springTiming,
  tracking,
} from "../ui";
import {
  OverviewDailyTrendSection,
  OverviewModelBreakdownSection,
  OverviewTopWorkflowsSection,
} from "./overview/OverviewChartsAndTables";
import { OverviewHealthyAutorunsSection } from "./overview/OverviewHealthyAutorunsSection";
import { OverviewKnowledgeGapsSection } from "./overview/OverviewKnowledgeGapsSection";
import {
  MetricCard,
  OverviewNeedsMeSection,
  OverviewServiceAlertBanner,
} from "./overview/OverviewLiveSections";
import { OverviewProblemWorkflowsSection } from "./overview/OverviewProblemWorkflowsSection";
import { OverviewSinceLastVisitSection } from "./overview/OverviewSinceLastVisitSection";

export function OverviewPage() {
  const serviceActionId = signal<string | null>(null);
  const usageCostOpen = signal(false);
  const scrollY = signal(0);
  const isScrolled = computed(() => scrollY() > 2);
  let problemsSectionRef: ViewRef | null = null;

  effect(() => {
    void getActiveWorkspaceId();
    void getStatsScope();
    void refreshOverviewProblems();
    void refreshOverviewSince();
  });

  effect(() => {
    if (getOverviewFocusTarget() === "problems") {
      setOverviewFocusTarget(null);
      queueMicrotask(() => {
        problemsSectionRef?.reveal({ vertical: "start", animated: !reduceMotion() });
      });
    }
  });

  const stats = () => getStatsOverview();
  const compact = () => getUiDensity() === "compact";
  const scopeMatches = (workspaceId: string) =>
    getStatsScope() !== "workspace" || workspaceId === getActiveWorkspaceId();

  const pendingApprovals = (): ApprovalRequestRecord[] => {
    const map = new Map<string, ApprovalRequestRecord>();
    for (const apr of stats()?.pending_approvals ?? []) {
      if (scopeMatches(apr.workspace_id)) map.set(apr.approval_id, apr);
    }
    for (const apr of getPendingApprovals()) {
      if (scopeMatches(apr.workspace_id) && !map.has(apr.approval_id)) {
        map.set(apr.approval_id, apr);
      }
    }
    return Array.from(map.values());
  };

  const pendingHumanInputs = () =>
    getPendingHumanInputs().filter((req) => scopeMatches(req.workspace_id));

  const dailyPoints = () => (stats()?.daily ?? []).slice(-14);
  const modelRows = () => stats()?.by_model ?? [];
  const workflowRows = () => stats()?.by_workflow ?? [];

  const services = () => getServiceStatuses();
  const crashedServices = () => services().filter((s) => s.state === "crashed");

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
      L(
        `In ${formatCompactTokens(s.tokens.prompt_tokens)}`,
        `输入 ${formatCompactTokens(s.tokens.prompt_tokens)}`,
      ),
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
    const hasAnyPriced = s.by_model.some(
      (m) => m.estimated_cost !== undefined && m.estimated_cost !== null,
    );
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
    stats() !== null &&
    stats()!.total_runs === 0 &&
    getRuns().length === 0;

  const handleRestartService = async (svc: ManagedServiceStatus) => {
    if (serviceActionId()) return;
    serviceActionId.set(svc.id);
    try {
      await restartManagedService(svc.id, svc.workspace_id);
      pushToast({
        title: L(`Restarted service ${svc.name || svc.id}`, `已重启服务 ${svc.name || svc.id}`),
        tone: "success",
        timeoutMs: 2500,
      });
    } catch (err) {
      pushToast({
        title: L("Service operation failed", "后台服务操作失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      serviceActionId.set(null);
    }
  };

  const handleManageServices = () => {
    setToolsTab("services");
    selectSection("tools");
  };

  const handleManageAutorun = () => {
    setWorkflowDirectoryFilter("autorun");
    selectSection("workflows");
    closeWorkflowEditor();
  };

  const handleRefreshOverview = () => {
    void Promise.all([
      refreshStats(),
      refreshSchedules(),
      refreshServices(),
      refreshKnowledgeGaps(),
      refreshApprovals(),
      refreshHumanInputs(),
      refreshOverviewProblems(),
      refreshOverviewSince(),
    ]);
  };

  return (
    <View testID="overview-page" style={{ flex: 1, position: "relative" }}>
      <Scroll
        testID="overview-scroll"
        style={{ flex: 1 }}
        contentStyle={{ ...pageContent, paddingTop: size.bar }}
        scrollbarInset={{ top: size.bar }}
        onScroll={(e) => scrollY.set(e.offset.y)}
      >
        <Column max={880} gap={compact() ? 18 : 24}>
          <PageHeader>
            <>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <Text
                  style={{
                    fontSize: 20,
                    lineHeight: 26,
                    letterSpacing: tracking.display,
                    fontWeight: "600",
                    color: colors.text,
                  }}
                >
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
                  "Pending decisions, problem workflows, activity since last visit, and workspace quality.",
                  "集中处理待办审批、异常工作流、离开期间动态及工作区质量。",
                )}
              </Text>
            </>
          </PageHeader>

          {/* Conditional Abnormal Background Service Alert */}
          <OverviewServiceAlertBanner
            crashedServices={crashedServices()}
            serviceActionId={serviceActionId()}
            onRestartService={(svc) => void handleRestartService(svc)}
            onManageServices={handleManageServices}
          />

          {/* Conditional Onboarding Banner */}
          <If when={showOnboarding()}>
            <OnboardingBanner />
          </If>

          {/* 1. Needs me (Accordion items collapsed by default, sorted soonest deadline first) */}
          <OverviewNeedsMeSection
            pendingApprovals={pendingApprovals()}
            pendingHumanInputs={pendingHumanInputs()}
          />

          {/* 2. Problem workflows (state-derived, 1 row per Workflow, no dismiss) */}
          <OverviewProblemWorkflowsSection
            problems={getOverviewProblems()}
            sectionRef={(r) => {
              problemsSectionRef = r;
            }}
          />

          {/* 3. Since last visit (Button counts + notable event rows) */}
          <OverviewSinceLastVisitSection
            summary={getOverviewSince()}
            visitBaseline={getOverviewVisitBaseline()}
          />

          {/* 4. Quality (30-day Feedback & Knowledge Gaps) */}
          <OverviewKnowledgeGapsSection />

          {/* 5. Healthy auto-runs (collapsed by default with count) */}
          <OverviewHealthyAutorunsSection
            items={getOverviewHealthyAutoruns()}
            onManageAutorun={handleManageAutorun}
          />

          {/* 6. Usage & cost (collapsed by default, unchanged) */}
          <View
            testID="overview-usage-cost-section"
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
              open={usageCostOpen()}
              reveal={!reduceMotion()}
              content={
                <View
                  style={{
                    padding: 14,
                    borderTopWidth: 1,
                    borderTopColor: cardEdge(),
                    gap: 16,
                  }}
                >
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

                  <OverviewTopWorkflowsSection
                    workflowRows={workflowRows()}
                    budgetByWorkflowName={budgetByWorkflowName()}
                  />
                </View>
              }
            >
              <DisclosureButton
                testID="overview-usage-cost-toggle"
                expanded={usageCostOpen()}
                accessibilityLabel={L("Usage & cost", "用量与费用")}
                onPress={() => usageCostOpen.set(!usageCostOpen())}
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
                <Icon name="coins" size={15} tint={colors.muted} />
                <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                  {L("Usage & cost", "用量与费用")}
                </Text>
                <View style={{ flex: 1 }} />
                <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                  {[
                    L(`${stats()?.total_runs ?? 0} runs`, `${stats()?.total_runs ?? 0} 次运行`),
                    `${formatCompactTokens(stats()?.tokens.total_tokens ?? 0)} tok`,
                    costDisplay().main,
                  ].join(" · ")}
                </Text>
                <View
                  style={{
                    transform: [{ rotate: usageCostOpen() ? "90deg" : "0deg" }],
                    transitionProperty: reduceMotion() ? "none" : "transform",
                    transitionDuration: reduceMotion() ? 0 : duration.settle,
                    transitionTimingFunction: reduceMotion()
                      ? "ease-out"
                      : springTiming(spring.control),
                  }}
                >
                  <Icon name="chevron" size={14} tint={colors.faint} />
                </View>
              </DisclosureButton>
            </Collapsible>
          </View>
        </Column>
      </Scroll>

      <PageBar
        testID="overview-page-bar"
        floating
        scrolled={isScrolled()}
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
            label={L("Refresh overview", "刷新概览")}
            testID="overview-refresh-btn"
            onPress={handleRefreshOverview}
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
    </View>
  );
}
