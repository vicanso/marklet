import { signal, Text, View } from "nsh";
import { Bar, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { TokenBudgetAlertBanner, TokenBudgetBadge } from "../../components/TokenBudgetView";
import { L } from "../../lib/i18n";
import { formatProviderLabel } from "../../lib/modelI18n";
import {
  formatCompactTokens,
  formatMoney,
  runStatusIndicator,
  runStatusLabel,
} from "../../lib/statusFormat";
import { formatDuration, formatUpcoming, since } from "../../lib/time";
import {
  openRunDetail,
  openWorkflowEditor,
  selectSection,
  setSettingsTab,
} from "../../store/appStore";
import type {
  DailyStatsPoint,
  ModelUsageStats,
  ScheduleStatusItem,
  TokenBudgetStatus,
  WorkflowUsageStats,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Indicator,
  mono,
  SectionLabel,
  Separator,
} from "../../ui";

export function OverviewDailyTrendSection(props: {
  dailyPoints: DailyStatsPoint[];
  maxDailyTokens: number;
}) {
  const hoveredIndex = signal<number | null>(null);
  const hoveredPoint = () => {
    const i = hoveredIndex();
    return i !== null ? (props.dailyPoints[i] ?? null) : null;
  };

  return (
    <View testID="overview-trend-section" style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <SectionLabel title={L("Daily Token & Run Trend", "每日用量趋势")} />
        <If when={Boolean(hoveredPoint())}>
          <Text style={{ fontSize: 12, color: colors.muted, fontVariant: ["tabular-nums"] }}>
            {`${hoveredPoint()!.date} · ${formatCompactTokens(hoveredPoint()!.total_tokens)} tok · ${hoveredPoint()!.runs} ${L("runs", "次")}`}
          </Text>
        </If>
      </View>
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
          when={props.dailyPoints.length > 0}
          else={
            <Text style={{ fontSize: 13, color: colors.faint }}>
              {L("No usage data recorded in this period.", "当前时间范围内暂无用量记录。")}
            </Text>
          }
        >
          <View style={{ paddingTop: 18, paddingBottom: 20 }}>
            <Plot
              data={props.dailyPoints}
              xScale={{ type: "band", paddingInner: 0.35, paddingOuter: 0.15, maxBandWidth: 32 }}
              yScale={{ type: "linear", domain: [0, Math.max(1, props.maxDailyTokens)] }}
              colorScale={{
                type: "ordinal",
                domain: ["ok", "failed"],
                range: [colors.accent, alpha(colors.danger, 0.75)],
              }}
              onHoverChange={({ index }) => hoveredIndex.set(index)}
              accessibilityLabel={L("Daily Token & Run Trend", "每日用量趋势")}
              style={{ height: 96 }}
            >
              <Grid
                ticks={3}
                style={{ stroke: alpha(colors.text, 0.07), strokeWidth: 1 }}
              />
              <Bar
                value={(pt) => (pt.total_tokens > 0 ? pt.total_tokens : pt.runs)}
                color={(pt) => (pt.failed > 0 && pt.completed === 0 ? "failed" : "ok")}
                cornerRadii={4}
                inactiveOpacity={0.5}
                label={(pt) =>
                  pt.total_tokens > 0 ? formatCompactTokens(pt.total_tokens) : String(pt.runs)
                }
                labelStyle={{ fontSize: 10.5, color: colors.faint, paddingBottom: 3 }}
              />
              <PlotAxis
                placement="bottom"
                format={(_, idx) => props.dailyPoints[idx]?.date.slice(5) ?? ""}
                labelStyle={{ fontSize: 10.5, color: colors.muted, paddingTop: 4 }}
              />
            </Plot>
          </View>
        </If>
      </View>
    </View>
  );
}

export function OverviewModelBreakdownSection(props: { modelRows: ModelUsageStats[] }) {
  return (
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
          when={props.modelRows.length > 0}
          else={
            <View style={{ padding: 14 }}>
              <Text style={{ fontSize: 13, color: colors.faint }}>
                {L("No LLM calls recorded in this window.", "当前时间范围内暂无 LLM 调用记录。")}
              </Text>
            </View>
          }
        >
          <View>
            <Each of={props.modelRows} key={(m) => m.model}>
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
                        L(
                          `In ${formatCompactTokens(row().tokens.prompt_tokens)}`,
                          `输入 ${formatCompactTokens(row().tokens.prompt_tokens)}`,
                        ),
                        L(
                          `Out ${formatCompactTokens(row().tokens.completion_tokens)}`,
                          `输出 ${formatCompactTokens(row().tokens.completion_tokens)}`,
                        ),
                        ...((row().tokens.cached_prompt_tokens ?? 0) > 0
                          ? [
                              L(
                                `Cached ${formatCompactTokens(row().tokens.cached_prompt_tokens ?? 0)}`,
                                `缓存 ${formatCompactTokens(row().tokens.cached_prompt_tokens ?? 0)}`,
                              ),
                            ]
                          : []),
                        ...((row().tokens.reasoning_tokens ?? 0) > 0
                          ? [
                              L(
                                `Reason ${formatCompactTokens(row().tokens.reasoning_tokens ?? 0)}`,
                                `推理 ${formatCompactTokens(row().tokens.reasoning_tokens ?? 0)}`,
                              ),
                            ]
                          : []),
                      ].join(" · ")}
                    </Text>
                  </View>
                  <View style={{ alignItems: "flex-end", gap: 2 }}>
                    <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text, fontVariant: ["tabular-nums"] }}>
                      {`${formatCompactTokens(row().tokens.total_tokens)} tok`}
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
  );
}

export function OverviewWorkflowsAndSchedulesSection(props: {
  workflowRows: WorkflowUsageStats[];
  budgetByWorkflowName: Record<string, TokenBudgetStatus>;
  scheduleStatuses: ScheduleStatusItem[];
}) {
  return (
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
            when={props.workflowRows.length > 0}
            else={
              <View style={{ padding: 14 }}>
                <Text style={{ fontSize: 13, color: colors.faint }}>
                  {L("No workflow runs recorded yet.", "暂无工作流运行统计。")}
                </Text>
              </View>
            }
          >
            <View>
              <Each of={props.workflowRows} key={(w) => `${w.workspace_id}:${w.workflow_name}`}>
                {(wf, idx) => {
                  const wfBudget = () => props.budgetByWorkflowName[wf().workflow_name] ?? null;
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
                          <TokenBudgetBadge status={wfBudget()} size="sm" />
                        </View>
                        <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                          {L(
                            `${wf().runs} runs · ${wf().completed} ok · avg ${formatDuration(wf().avg_latency_ms)}`,
                            `${wf().runs} 次运行 · ${wf().completed} 成功 · 均耗时 ${formatDuration(wf().avg_latency_ms)}`,
                          )}
                        </Text>
                      </View>
                      <Text style={{ fontSize: 13, fontWeight: "500", color: colors.muted, fontVariant: ["tabular-nums"] }}>
                        {`${formatCompactTokens(wf().total_tokens.total_tokens)} tok`}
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
            when={props.scheduleStatuses.length > 0}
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
              <Each
                of={props.scheduleStatuses}
                key={(s) => `${s.workspace_id}:${s.kind ?? "workflow"}:${s.item_id ?? s.workflow_name}`}
              >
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
                          <Badge size="sm" variant="neutral" label={sched().expression} />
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
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
        </View>
      </View>
    </View>
  );
}
