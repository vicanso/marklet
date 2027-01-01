import { computed, effect, reduceMotion, Scroll, signal, Text, View, type ViewRef } from "nsh";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { L } from "../lib/i18n";
import { getLastOverviewVisitAt, getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { formatCompactTokens, formatMoney } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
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
  tints,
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
  const store = useWorkbenchStore();
  const serviceActionId = signal<string | null>(null);
  const usageCostOpen = signal(false);
  const scrollY = signal(0);
  const isScrolled = computed(() => scrollY() > 2);
  let needsMeSectionRef: ViewRef | null = null;
  let problemsSectionRef: ViewRef | null = null;
  let servicesSectionRef: ViewRef | null = null;

  effect(() => {
    void store.workspaces.activeWorkspaceId();
    void store.catalog.statsScope();
    void store.catalog.refreshOverviewProblems();
    void store.catalog.refreshOverviewSince();
  });

  effect(() => {
    const focusTarget = store.catalog.overviewFocusTarget();
    if (!focusTarget) return;
    const targetRef =
      focusTarget === "problems"
        ? problemsSectionRef
        : focusTarget === "needs-me"
          ? needsMeSectionRef
          : focusTarget === "services"
            ? servicesSectionRef
            : null;
    if (focusTarget === "problems" || focusTarget === "needs-me" || focusTarget === "services") {
      store.catalog.setOverviewFocusTarget(null);
      queueMicrotask(() => {
        targetRef?.reveal({ vertical: "start", animated: !reduceMotion() });
      });
    }
  });

  const stats = () => store.catalog.statsOverview();
  const compact = () => getUiDensity() === "compact";

  const dailyPoints = () => (stats()?.daily ?? []).slice(-14);
  const modelRows = () => stats()?.by_model ?? [];
  const workflowRows = () => stats()?.by_workflow ?? [];

  const services = () => store.catalog.serviceStatuses();
  const crashedServices = () => services().filter((s) => s.state === "crashed");
  const suspendedProblems = () =>
    (store.catalog.overviewProblems()?.problems ?? []).filter((p) => p.kind === "autorun_suspended");

  const budgetByWorkflowName = () => {
    const map: Record<string, TokenBudgetStatus> = {};
    for (const wf of store.workflows.items()) {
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
    store.runs.runs().length === 0;

  const handleRestartService = async (svc: ManagedServiceStatus) => {
    if (serviceActionId()) return;
    serviceActionId.set(svc.id);
    try {
      await store.catalog.restartManagedService(svc.id, svc.workspace_id);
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
    store.catalog.setToolsTab("services");
    store.shell.selectSection("tools");
  };

  const handleManageAutorun = () => {
    store.workflows.setDirectoryFilter("autorun");
    store.shell.selectSection("workflows");
    store.workflows.closeEditor();
  };

  const handleRefreshOverview = () => {
    void Promise.all([
      store.catalog.refreshStats(),
      store.catalog.refreshSchedules(),
      store.catalog.refreshServices(),
      store.quality.refreshKnowledgeGaps(),
      store.runs.refreshApprovals(),
      store.runs.refreshHumanInputs(),
      store.catalog.refreshOverviewProblems(),
      store.catalog.refreshOverviewSince(),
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
                <If when={store.catalog.statsLoading()}>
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
            sectionRef={(r) => {
              servicesSectionRef = r;
            }}
          />

          {/* Conditional Onboarding Banner */}
          <If when={showOnboarding()}>
            <OnboardingBanner />
          </If>

          {/* 1. Needs me (Accordion items collapsed by default, sorted soonest deadline first) */}
          <OverviewNeedsMeSection
            sectionRef={(r) => {
              needsMeSectionRef = r;
            }}
          />

          {/* 2. Problem workflows (state-derived, 1 row per Workflow, no dismiss) */}
          <OverviewProblemWorkflowsSection
            problems={store.catalog.overviewProblems()?.problems ?? []}
            sectionRef={(r) => {
              problemsSectionRef = r;
            }}
          />

          {/* Conditional Auto-run Suspension Fix & Revisions Banner */}
          <If when={suspendedProblems().length > 0}>
            {() => {
              const primary = () => suspendedProblems()[0];
              const wfTitle = () =>
                primary().workflow_title?.trim() || primary().workflow_name;
              return (
                <View
                  testID="overview-autorun-suspended-banner"
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    flexWrap: "wrap",
                    gap: 10,
                    paddingHorizontal: 14,
                    paddingVertical: 11,
                    borderRadius: corner.field + 2,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: alpha(colors.danger, 0.35),
                    backgroundColor: tints.danger,
                  }}
                >
                  <View style={{ flex: 1, minWidth: 220, gap: 2 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Icon name="alert" size={15} tint={colors.danger} />
                      <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.danger }}>
                        {suspendedProblems().length === 1
                          ? L(
                              `Auto-run suspended: ${wfTitle()}`,
                              `已挂起自动运行：${wfTitle()}`,
                            )
                          : L(
                              `${suspendedProblems().length} auto-runs suspended`,
                              `${suspendedProblems().length} 个工作流已挂起自动运行`,
                            )}
                      </Text>
                    </View>
                    <If when={Boolean(primary().latest_error)}>
                      <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
                        {primary().latest_error!}
                      </Text>
                    </If>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <Button
                      size="sm"
                      variant="primary"
                      icon="sparkles"
                      label={L("Evolve Fix", "生成修复候选")}
                      testID="overview-suspended-evolve-btn"
                      onPress={() => {
                        const target = primary();
                        store.evolution.openEvolveDialog({
                          workspaceId: target.workspace_id,
                          workflowName: target.workflow_name,
                          seedRunId: target.latest_trace_id ?? undefined,
                          requirement: target.latest_error
                            ? L(
                                `Fix recurring auto-run failure: ${target.latest_error}`,
                                `修复自动运行连续失败问题：${target.latest_error}`,
                              )
                            : L(
                                "Investigate and fix the recurring auto-run failure.",
                                "排查并修复导致自动运行连续失败的问题。",
                              ),
                        });
                      }}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      icon="history"
                      label={L("Revisions", "修订历史")}
                      testID="overview-suspended-revisions-btn"
                      onPress={() => {
                        const target = primary();
                        store.evolution.openRevisionsDialog({
                          workspaceId: target.workspace_id,
                          workflowName: target.workflow_name,
                        });
                      }}
                    />
                  </View>
                </View>
              );
            }}
          </If>

          {/* 3. Since last visit (Button counts + notable event rows) */}
          <OverviewSinceLastVisitSection
            summary={store.catalog.overviewSince()}
            visitBaseline={getLastOverviewVisitAt()}
          />

          {/* 4. Quality (30-day Feedback & Knowledge Gaps) */}
          <OverviewKnowledgeGapsSection />

          {/* 5. Healthy auto-runs (collapsed by default with count) */}
          <OverviewHealthyAutorunsSection
            items={store.catalog.overviewProblems()?.healthy_autoruns ?? []}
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
        sidebarOpen={store.shell.sidebarOpen()}
        onOpenSidebar={() => store.shell.setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={store.catalog.statsRange()}
            options={[
              { value: "today", label: L("Today", "今天"), testID: "overview-range-today" },
              { value: "7d", label: L("7d", "7天"), testID: "overview-range-7d" },
              { value: "30d", label: L("30d", "30天"), testID: "overview-range-30d" },
              { value: "all", label: L("All", "全部"), testID: "overview-range-all" },
            ]}
            onChange={(v) => void store.catalog.setStatsRange(v as StatsRange)}
          />
          <Segmented
            size="small"
            value={store.catalog.statsScope()}
            options={[
              { value: "workspace", label: L("Workspace", "当前工作区"), testID: "overview-scope-workspace" },
              { value: "all", label: L("All", "全部工作区"), testID: "overview-scope-all" },
            ]}
            onChange={(v) => void store.catalog.setStatsScope(v as StatsScope)}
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
            onPress={() => store.shell.setNewRunModalOpen(true)}
          />
        </>
      </PageBar>
    </View>
  );
}
