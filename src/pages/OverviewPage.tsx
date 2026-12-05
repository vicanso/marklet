import { effect, reduceMotion, Scroll, signal, Text, View } from "nsh";
import { MarkletNative } from "marklet-native";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { L } from "../lib/i18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { formatCompactTokens, formatMoney } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import {
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getPendingApprovals,
  getPendingHumanInputs,
  getRuns,
  getScheduleStatuses,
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
  refreshSchedules,
  refreshServices,
  refreshStats,
  restartManagedService,
  selectSection,
  setNewRunModalOpen,
  setSidebarOpen,
  setStatsRange,
  setStatsScope,
  setToolsTab,
  setWorkflowDirectoryFilter,
} from "../store/appStore";
import type {
  ApprovalRequestRecord,
  ManagedServiceStatus,
  RunOrigin,
  RunRecord,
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
  PageHeader,
  pushToast,
  Segmented,
} from "../ui";
import {
  OverviewDailyTrendSection,
  OverviewModelBreakdownSection,
  OverviewTopWorkflowsSection,
} from "./overview/OverviewChartsAndTables";
import { OverviewKnowledgeGapsSection } from "./overview/OverviewKnowledgeGapsSection";
import {
  MetricCard,
  OverviewAutorunHealthSection,
  OverviewNeedsMeSection,
  OverviewServiceAlertBanner,
} from "./overview/OverviewLiveSections";

const AUTORUN_ORIGINS = new Set(["schedule", "webhook", "file_watch"]);

function isExcludedOverviewOrigin(source?: string | null, origin?: RunOrigin | null): boolean {
  const kind = (origin?.kind || source || "").trim().toLowerCase();
  return kind === "debug" || kind === "eval";
}

function isAutorunOrigin(source?: string | null, origin?: RunOrigin | null): boolean {
  if (isExcludedOverviewOrigin(source, origin)) return false;
  const kind = (origin?.kind || (source === "schedule" ? "schedule" : "")).trim().toLowerCase();
  return AUTORUN_ORIGINS.has(kind);
}

export function OverviewPage() {
  const serviceActionId = signal<string | null>(null);
  const usageCostOpen = signal(false);
  const fetchedAutoRuns = signal<RunRecord[]>([]);

  let runsReqSeq = 0;
  const loadRecentRuns = async () => {
    const seq = ++runsReqSeq;
    try {
      const ws = getStatsScope() === "workspace" ? getActiveWorkspaceId() : "all";
      const params = ["limit=50"];
      if (ws && ws !== "all") params.push(`workspace_id=${encodeURIComponent(ws)}`);
      const raw = await MarkletNative.request("GET", `/api/v1/sessions?${params.join("&")}`, null);
      if (seq !== runsReqSeq) return;
      const res = JSON.parse(raw) as { runs?: RunRecord[] };
      fetchedAutoRuns.set(res.runs ?? []);
    } catch {
      // Fall back cleanly to store runs if endpoint is unavailable
    }
  };

  effect(() => {
    void getActiveWorkspaceId();
    void getStatsScope();
    void loadRecentRuns();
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

  const autoRuns = (): RunRecord[] => {
    const map = new Map<string, RunRecord>();
    for (const r of fetchedAutoRuns()) {
      if (scopeMatches(r.workspace_id) && isAutorunOrigin(r.source, r.origin)) {
        map.set(r.trace_id, r);
      }
    }
    for (const r of getRuns()) {
      if (scopeMatches(r.workspace_id) && isAutorunOrigin(r.source, r.origin) && !map.has(r.trace_id)) {
        map.set(r.trace_id, r);
      }
    }
    return Array.from(map.values()).sort((a, b) => b.started_at.localeCompare(a.started_at));
  };

  const scopedScheduleStatuses = () =>
    getScheduleStatuses().filter((s) => scopeMatches(s.workspace_id));

  const dailyPoints = () => (stats()?.daily ?? []).slice(-14);
  const modelRows = () => stats()?.by_model ?? [];
  const workflowRows = () => stats()?.by_workflow ?? [];

  const services = () => getServiceStatuses();
  const crashedServices = () => services().filter((s) => s.state === "crashed");
  const crashedServiceCount = () => crashedServices().length;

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
      loadRecentRuns(),
    ]);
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
                  "Pending reviews, workflow quality, automated run health, and workspace usage.",
                  "集中处理待办审批、反馈与知识缺口、自动运行健康度及用量统计。",
                )}
              </Text>
            </>
          </PageHeader>

          {/* 1. Conditional Abnormal Background Service Alert (only when crashedServiceCount() > 0) */}
          <OverviewServiceAlertBanner
            crashedServices={crashedServices()}
            serviceActionId={serviceActionId()}
            onRestartService={(svc) => void handleRestartService(svc)}
            onManageServices={handleManageServices}
          />

          {/* 2. Conditional Onboarding Banner */}
          <If when={showOnboarding()}>
            <OnboardingBanner />
          </If>

          {/* 3. Needs me */}
          <OverviewNeedsMeSection
            pendingApprovals={pendingApprovals()}
            pendingHumanInputs={pendingHumanInputs()}
          />

          {/* 4. Quality (30-day Feedback & Knowledge Gaps) */}
          <OverviewKnowledgeGapsSection />

          {/* 5. Auto-run health */}
          <OverviewAutorunHealthSection
            autoRuns={autoRuns()}
            scheduleStatuses={scopedScheduleStatuses()}
            onManageAutorun={handleManageAutorun}
          />

          {/* 6. Usage & cost (collapsed by default) */}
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
                  }}
                >
                  <Icon name="chevron" size={14} tint={colors.faint} />
                </View>
              </DisclosureButton>
            </Collapsible>
          </View>
        </Column>
      </Scroll>
    </View>
  );
}
