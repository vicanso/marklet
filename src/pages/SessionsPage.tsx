import { Clipboard, Scroll, signal, Text, View } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { StepTimeline } from "../components/StepTimeline";
import { L, localizeActor, localizeRunSource } from "../lib/i18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import { dayLabel, formatDuration, since } from "../lib/time";
import {
  cancelRun,
  closeRunDetail,
  getSelectedDetail,
  getSessionHideEmpty,
  getSessions,
  getSessionSearchQuery,
  getSessionSourceFilter,
  getSessionStatusFilter,
  getStreamingText,
  isRunDetailOpen,
  isSidebarOpen,
  openRunDetail,
  openWorkflowEditor,
  refreshSessions,
  setNewRunModalOpen,
  setSessionFilters,
  setSidebarOpen,
  startWorkflowRun,
  triggerScheduledJob,
} from "../store/appStore";
import type { ApprovalRequestRecord, RunRecord, RunStatus, SessionSummary } from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  CodeBlock,
  Column,
  colors,
  corner,
  duration,
  Empty,
  fill,
  Icon,
  IconButton,
  Indicator,
  type IndicatorStatus,
  MarkdownView,
  mono,
  PageBar,
  pageContent,
  PageHeader,
  press,
  pushToast,
  SearchField,
  SectionLabel,
  Segmented,
  Separator,
  Switch,
} from "../ui";

function statusToIndicator(status: RunStatus): IndicatorStatus {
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
    case "cancelled":
    default:
      return "idle";
  }
}

function statusBadgeVariant(status: RunStatus): BadgeVariant {
  switch (status) {
    case "waiting_approval":
      return "warn";
    case "running":
      return "info";
    case "failed":
    case "rejected":
      return "danger";
    default:
      return "neutral";
  }
}

function statusLabel(status: RunStatus): string {
  switch (status) {
    case "waiting_approval":
      return L("Waiting for approval", "等待审批");
    case "running":
      return L("Running", "运行中");
    case "completed":
      return L("Completed", "已完成");
    case "failed":
      return L("Failed", "已失败");
    case "rejected":
      return L("Rejected", "已拒绝");
    case "cancelled":
      return L("Cancelled", "已取消");
    default:
      return status;
  }
}

function formatClock(iso?: string | null): string {
  if (!iso) return "";
  const idx = iso.indexOf("T");
  if (idx === -1) return iso;
  return iso.slice(idx + 1, idx + 6);
}

const IGNORED_HEADLINE_KEYS = new Set([
  "group",
  "groups",
  "webhook_url",
  "webhook",
  "trigger",
  "triggers",
  "max_age_minutes",
  "max_age",
  "channel",
  "bot_name",
  "api_url",
  "base_url",
  "timeout_ms",
  "cwd",
]);

function formatCompactTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return n.toLocaleString("en-US");
}

function runHeadline(run: RunRecord): string {
  const input = run.input_json;
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    const preferred =
      obj.question ??
      obj.symptom ??
      obj.prompt ??
      obj.query ??
      obj.message ??
      obj.topic ??
      obj.title ??
      obj.task;
    if (typeof preferred === "string" && preferred.trim()) {
      return preferred.trim();
    }
    for (const [key, val] of Object.entries(obj)) {
      if (IGNORED_HEADLINE_KEYS.has(key.toLowerCase())) continue;
      if (typeof val === "string") {
        const trimmed = val.trim();
        if (trimmed && !/^https?:\/\//i.test(trimmed)) {
          return trimmed;
        }
      }
    }
  }
  return run.workflow_name;
}

function inputEntries(inputJson: unknown): [string, string][] {
  if (!inputJson || typeof inputJson !== "object" || Array.isArray(inputJson)) {
    return [];
  }
  return Object.entries(inputJson as Record<string, unknown>).map(([k, v]) => [
    k,
    typeof v === "string" ? v : JSON.stringify(v),
  ]);
}

function formatApprovalArgs(args: unknown): string {
  try {
    return JSON.stringify(args, null, 2);
  } catch {
    return String(args);
  }
}

function ResolvedApprovalSummary(props: { approval: ApprovalRequestRecord }) {
  const expanded = signal(false);

  const badgeLabel = () => {
    switch (props.approval.status) {
      case "approved":
        return L("Approved", "已批准");
      case "rejected":
        return L("Rejected", "已拒绝");
      case "expired":
        return L("Expired", "已过期");
      default:
        return props.approval.status;
    }
  };

  const badgeVariant = (): BadgeVariant =>
    props.approval.status === "approved" ? "neutral" : "danger";

  return (
    <View
      testID={`resolved-approval-${props.approval.approval_id}`}
      style={{
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.background,
        overflow: "hidden",
      }}
    >
      <View
        role="button"
        accessibilityLabel={`${props.approval.tool_name} ${badgeLabel()}`}
        onPress={() => expanded.set(!expanded())}
        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
        style={{
          minHeight: 40,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 8,
          transitionProperty: "background-color",
          transitionDuration: duration.quick,
        }}
      >
        <Icon name="shield" size={14} tint={colors.muted} />
        <Badge size="sm" label={props.approval.tool_name} variant="neutral" />
        <Badge size="sm" label={badgeLabel()} variant={badgeVariant()} />
        <Text style={{ flex: 1, fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
          {L(
            `Decided by ${localizeActor(props.approval.decided_by)}${props.approval.reason ? ` — ${props.approval.reason}` : ""}`,
            `由 ${localizeActor(props.approval.decided_by)} 处理${props.approval.reason ? ` — ${props.approval.reason}` : ""}`,
          )}
        </Text>
        <Icon name={expanded() ? "chevron-down" : "chevron"} size={14} tint={colors.faint} />
      </View>
      <If when={expanded()}>
        <View style={{ paddingHorizontal: 12, paddingBottom: 12, paddingTop: 4, gap: 8 }}>
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {`${props.approval.workflow_name} · ${L(`step ${props.approval.step_id}`, `步骤 ${props.approval.step_id}`)}`}
          </Text>
          <CodeBlock text={formatApprovalArgs(props.approval.arguments)} />
        </View>
      </If>
    </View>
  );
}

export function SessionsPage() {
  const rerunning = signal(false);
  const cancelling = signal(false);

  const compact = () => getUiDensity() === "compact";

  const groupedByDay = () => {
    const groups: { day: string; items: SessionSummary[] }[] = [];
    const byDay = new Map<string, SessionSummary[]>();
    for (const s of getSessions()) {
      const label = dayLabel(s.updated_at);
      let bucket = byDay.get(label);
      if (!bucket) {
        bucket = [];
        byDay.set(label, bucket);
        groups.push({ day: label, items: bucket });
      }
      bucket.push(s);
    }
    return groups;
  };

  const detail = () => getSelectedDetail();

  const effectiveLatencyMs = () => {
    const d = detail();
    if (!d) return 0;
    if (d.run.latency_ms > 0) return d.run.latency_ms;
    return d.steps.reduce((acc, s) => acc + (s.latency_ms || 0), 0);
  };

  const effectiveTotalTokens = () => {
    const d = detail();
    if (!d) return 0;
    if (d.run.total_tokens.total_tokens > 0) return d.run.total_tokens.total_tokens;
    return d.steps.reduce((acc, s) => acc + (s.token_usage?.total_tokens || 0), 0);
  };

  const pendingRunApprovals = () =>
    (detail()?.approvals ?? []).filter((a) => a.status === "pending");

  const resolvedRunApprovals = () =>
    (detail()?.approvals ?? []).filter((a) => a.status !== "pending");

  const effectiveOutput = () => {
    const d = detail();
    if (!d) return "";
    const live = getStreamingText(d.run.trace_id);
    if (d.run.status === "running" && live) return live;
    if (d.run.final_output) return d.run.final_output;
    if (live) return live;
    if (d.run.error) return `> **${L("Error", "错误")}:** ${d.run.error}`;
    return d.run.status === "waiting_approval"
      ? L("_Execution paused waiting for human approval above._", "_执行已暂停，等待上方的人工审批。_")
      : L("_Waiting for workflow step output…_", "_等待工作流步骤输出…_");
  };

  const showOutputBeforeSteps = () => {
    const d = detail();
    if (!d) return false;
    return (
      d.run.status === "completed" ||
      d.run.status === "failed" ||
      d.run.status === "rejected" ||
      d.run.status === "cancelled" ||
      Boolean(d.run.final_output) ||
      Boolean(d.run.error)
    );
  };

  const handleCancelRun = async () => {
    const d = detail();
    if (!d || cancelling()) return;
    cancelling.set(true);
    try {
      await cancelRun(d.run.trace_id);
    } catch (err) {
      pushToast({
        title: L("Failed to cancel run", "中止运行失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      cancelling.set(false);
    }
  };

  const showOnboarding = () =>
    !getOnboardingDismissed() &&
    getSessions().length === 0 &&
    getSessionStatusFilter() === "all" &&
    getSessionSourceFilter() === "all" &&
    !getSessionHideEmpty() &&
    !getSessionSearchQuery().trim();

  const handleRerun = async () => {
    const d = detail();
    if (!d || rerunning()) return;
    rerunning.set(true);
    try {
      if (d.run.workflow_name.startsWith("job:")) {
        await triggerScheduledJob(d.run.workspace_id, d.run.workflow_name.slice(4), {
          openDetail: true,
        });
      } else {
        await startWorkflowRun({
          workspaceId: d.run.workspace_id,
          workflowName: d.run.workflow_name,
          input: (d.run.input_json as Record<string, unknown>) ?? {},
          sessionId: d.run.session_id,
          source: "studio",
          switchToSessions: true,
        });
      }
    } catch (err) {
      pushToast({
        title: L("Failed to re-run workflow", "重新运行工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      rerunning.set(false);
    }
  };

  return (
    <View style={{ flex: 1 }}>
      <If
        when={isRunDetailOpen()}
        else={
          <>
            <PageBar
              title={L("Runs", "运行记录")}
              sidebarOpen={isSidebarOpen()}
              onOpenSidebar={() => setSidebarOpen(true)}
            >
              <>
                <Segmented
                  size="small"
                  value={getSessionStatusFilter() as "all" | "waiting_approval" | "running" | "failed"}
                  options={[
                    { value: "all", label: L("All", "全部"), testID: "sessions-filter-all" },
                    { value: "waiting_approval", label: L("Waiting", "待审批"), testID: "sessions-filter-waiting" },
                    { value: "running", label: L("Running", "运行中"), testID: "sessions-filter-running" },
                    { value: "failed", label: L("Failed", "失败"), testID: "sessions-filter-failed" },
                  ]}
                  onChange={(st) => void setSessionFilters({ status: st })}
                />
                <SearchField
                  value={getSessionSearchQuery()}
                  placeholder={L("Filter runs…", "筛选运行记录…")}
                  onChange={(q) => void setSessionFilters({ q })}
                  onSubmit={() => void refreshSessions()}
                  onClear={() => void setSessionFilters({ q: "" })}
                  style={{ width: 220 }}
                />
                <Button
                  variant="primary"
                  size="sm"
                  icon="plus"
                  label={L("New run", "新建运行")}
                  testID="sessions-new-run-btn"
                  onPress={() => setNewRunModalOpen(true)}
                />
              </>
            </PageBar>

            <Scroll style={{ flex: 1 }}>
              <Column gap={compact() ? 16 : 24}>
                <View
                  testID="sessions-secondary-filters"
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    flexWrap: "wrap",
                    gap: 12,
                  }}
                >
                  <Segmented
                    size="small"
                    value={getSessionSourceFilter() as "all" | "manual" | "schedule"}
                    options={[
                      { value: "all", label: L("All sources", "全部来源"), testID: "sessions-source-all" },
                      { value: "manual", label: L("Manual", "手动"), testID: "sessions-source-manual" },
                      { value: "schedule", label: L("Scheduled", "定时"), testID: "sessions-source-schedule" },
                    ]}
                    onChange={(src) => void setSessionFilters({ source: src })}
                  />
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Text style={{ fontSize: 12.5, color: colors.muted }}>
                      {L("Hide empty ticks", "过滤空巡检")}
                    </Text>
                    <Switch
                      testID="sessions-hide-empty-switch"
                      label={L("Hide empty scheduled runs", "过滤 0 Token 空巡检记录")}
                      checked={getSessionHideEmpty()}
                      onChange={(checked) => void setSessionFilters({ hideEmpty: checked })}
                    />
                  </View>
                </View>

                <If
                  when={getSessions().length > 0}
                  else={
                    <If
                      when={showOnboarding()}
                      else={
                        <Empty
                          icon="activity"
                          title={L("No runs yet", "暂无运行记录")}
                          description={L(
                            "Runs started from Marklet, the CLI or the HTTP API show up here.",
                            "从 Marklet 界面、CLI 或 HTTP API 发起的运行都会显示在这里。",
                          )}
                          action={
                            <Button
                              variant="secondary"
                              icon="plus"
                              label={L("Run a workflow", "运行工作流")}
                              onPress={() => setNewRunModalOpen(true)}
                            />
                          }
                        />
                      }
                    >
                      <OnboardingBanner />
                    </If>
                  }
                >
                  <View style={{ gap: compact() ? 16 : 24 }}>
                    <Each of={groupedByDay()} key={(g) => g.day}>
                      {(group) => (
                        <View style={{ gap: 2 }}>
                          <SectionLabel title={group().day} />
                          <Each of={group().items} key={(s) => s.session_id}>
                            {(sess) => (
                              <View
                                role="button"
                                testID={`session-row-${sess().session_id}`}
                                accessibilityLabel={`${sess().workflow_name} ${statusLabel(sess().status)} ${sess().input_preview}`}
                                onPress={() => void openRunDetail(sess().latest_trace_id)}
                                hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                                activeStyle={{ transform: [{ scale: press.row }] }}
                                style={{
                                  minHeight: compact() ? 40 : 52,
                                  flexDirection: "row",
                                  alignItems: "center",
                                  gap: compact() ? 10 : 12,
                                  paddingHorizontal: 12,
                                  paddingVertical: compact() ? 6 : 10,
                                  borderRadius: corner.item,
                                  borderCurve: "continuous",
                                  transitionProperty: "background-color, transform",
                                  transitionDuration: duration.settle,
                                  transitionTimingFunction: "ease-out",
                                }}
                              >
                                <Indicator status={statusToIndicator(sess().status)} />
                                <View style={{ flex: 1, minWidth: 0, gap: compact() ? 1 : 2 }}>
                                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                                    <Text
                                      style={{
                                        fontSize: compact() ? 13.5 : 14.5,
                                        fontWeight: "500",
                                        color: colors.text,
                                        numberOfLines: 1,
                                      }}
                                    >
                                      {sess().workflow_name}
                                    </Text>
                                    <Badge
                                      size="sm"
                                      variant={statusBadgeVariant(sess().status)}
                                      label={statusLabel(sess().status)}
                                    />
                                  </View>
                                  <Text style={{ fontSize: compact() ? 12.5 : 13, color: colors.muted, numberOfLines: 1 }}>
                                    {sess().input_preview || sess().output_preview || sess().session_id}
                                  </Text>
                                </View>
                                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
                                  <If when={(sess().total_tokens?.total_tokens ?? 0) > 0}>
                                    <Badge
                                      size="sm"
                                      variant="neutral"
                                      label={`${formatCompactTokens(sess().total_tokens.total_tokens)} tok`}
                                    />
                                  </If>
                                  <Badge size="sm" variant="neutral" label={localizeRunSource(sess().source)} />
                                  <If when={sess().run_count > 1}>
                                    <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                      {L(`${sess().run_count} runs`, `${sess().run_count} 次`)}
                                    </Text>
                                  </If>
                                  <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                    {since(sess().updated_at)}
                                  </Text>
                                </View>
                              </View>
                            )}
                          </Each>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </Column>
            </Scroll>
          </>
        }
      >
        <PageBar
          back={{ label: L("Runs", "运行记录"), onPress: closeRunDetail }}
          title={detail()?.run.workflow_name ?? L("Run", "运行详情")}
          sidebarOpen={isSidebarOpen()}
          onOpenSidebar={() => setSidebarOpen(true)}
        >
          <>
            <If when={detail()?.run.status === "running" || detail()?.run.status === "waiting_approval"}>
              <Button
                variant="ghost"
                tone="danger"
                size="sm"
                icon="stop"
                label={L("Cancel run", "中止运行")}
                loading={cancelling()}
                testID="cancel-run-btn"
                onPress={() => void handleCancelRun()}
              />
            </If>
            <If when={Boolean(detail()) && !detail()!.run.workflow_name.startsWith("job:")}>
              <Button
                variant="ghost"
                size="sm"
                icon="edit"
                label={L("Edit workflow", "编辑工作流")}
                testID="run-detail-edit-workflow-btn"
                onPress={() => void openWorkflowEditor(detail()!.run.workflow_name)}
              />
            </If>
            <Button
              variant="ghost"
              size="sm"
              icon="refresh"
              label={L("Re-run", "再次运行")}
              loading={rerunning()}
              onPress={() => void handleRerun()}
            />
            <IconButton
              icon="copy"
              label={L("Copy trace id", "复制 Trace ID")}
              onPress={() => {
                const tid = detail()?.run.trace_id;
                if (tid) {
                  void Clipboard.write({ text: tid });
                  pushToast({ title: L("Trace ID copied", "已复制 Trace ID"), tone: "info" });
                }
              }}
            />
          </>
        </PageBar>

        <Scroll style={{ flex: 1 }} contentStyle={pageContent}>
          <Column gap={compact() ? 20 : 28}>
            <If
              when={Boolean(detail())}
              else={
                <Empty
                  icon="activity"
                  title={L("Loading run…", "正在加载运行详情…")}
                  description={L("Fetching step trace and approval state.", "正在获取步骤追踪与审批状态。")}
                />
              }
            >
              <View style={{ gap: compact() ? 20 : 24 }}>
                {/* Page Header block */}
                <PageHeader>
                  <>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                      <Badge
                        label={statusLabel(detail()!.run.status)}
                        variant={statusBadgeVariant(detail()!.run.status)}
                      />
                      <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                        {detail()!.run.trace_id}
                      </Text>
                    </View>
                    <View selectable>
                      <Text style={{ fontSize: 20, lineHeight: 28, fontWeight: "600", color: colors.text }}>
                        {runHeadline(detail()!.run)}
                      </Text>
                    </View>
                    <Text style={{ fontSize: 13.5, color: colors.muted }}>
                      {[
                        detail()!.run.workflow_name,
                        localizeRunSource(detail()!.run.source),
                        L(`session ${detail()!.run.session_id}`, `会话 ${detail()!.run.session_id}`),
                        L(`started ${formatClock(detail()!.run.started_at)}`, `开始于 ${formatClock(detail()!.run.started_at)}`),
                        L(`took ${formatDuration(effectiveLatencyMs())}`, `耗时 ${formatDuration(effectiveLatencyMs())}`),
                        `${detail()!.run.total_tokens.estimated ? "~" : ""}${String(effectiveTotalTokens())} tokens`,
                        ...((detail()!.run.total_tokens.cached_prompt_tokens ?? 0) > 0
                          ? [L(`cached ${detail()!.run.total_tokens.cached_prompt_tokens}`, `缓存 ${detail()!.run.total_tokens.cached_prompt_tokens}`)]
                          : []),
                        ...((detail()!.run.total_tokens.reasoning_tokens ?? 0) > 0
                          ? [L(`reasoning ${detail()!.run.total_tokens.reasoning_tokens}`, `推理 ${detail()!.run.total_tokens.reasoning_tokens}`)]
                          : []),
                      ].join(" · ")}
                    </Text>
                  </>
                </PageHeader>

                {/* Pending Approvals (always expanded at top) */}
                <If when={pendingRunApprovals().length > 0}>
                  <View style={{ gap: 12 }}>
                    <Each of={pendingRunApprovals()} key={(a) => a.approval_id}>
                      {(apr) => <ApprovalCard approval={apr()} />}
                    </Each>
                  </View>
                </If>

                {/* Resolved Approvals (collapsed 1-line summary by default) */}
                <If when={resolvedRunApprovals().length > 0}>
                  <View style={{ gap: 8 }}>
                    <Each of={resolvedRunApprovals()} key={(a) => a.approval_id}>
                      {(apr) => <ResolvedApprovalSummary approval={apr()} />}
                    </Each>
                  </View>
                </If>

                {/* Final Output ABOVE steps when completed or output/error exists */}
                <If when={showOutputBeforeSteps()}>
                  <View testID="run-final-output-section">
                    <SectionLabel title={L("Final Output", "最终输出")} />
                    <MarkdownView
                      markdown={effectiveOutput()}
                      streaming={detail()!.run.status === "running"}
                    />
                  </View>
                </If>

                {/* Input */}
                <If when={inputEntries(detail()!.run.input_json).length > 0}>
                  <View>
                    <SectionLabel title={L("Input", "输入参数")} />
                    <View style={{ gap: compact() ? 4 : 6 }}>
                      <Each of={inputEntries(detail()!.run.input_json)} key={(entry) => entry[0]}>
                        {(entry) => (
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "flex-start",
                              gap: 12,
                              paddingVertical: compact() ? 2 : 4,
                            }}
                          >
                            <Text style={{ width: 120, fontSize: 13, fontFamily: mono, color: colors.muted }}>
                              {entry()[0]}
                            </Text>
                            <View selectable style={{ flex: 1 }}>
                              <Text style={{ fontSize: 14, lineHeight: 20, color: colors.text }}>
                                {entry()[1]}
                              </Text>
                            </View>
                          </View>
                        )}
                      </Each>
                    </View>
                  </View>
                </If>

                {/* Steps */}
                <View>
                  <SectionLabel title={L("Steps", "执行步骤")} />
                  <StepTimeline steps={detail()!.steps} />
                </View>

                {/* Live/Waiting Output below steps only while still waiting without final output */}
                <If when={!showOutputBeforeSteps()}>
                  <View>
                    <SectionLabel title={L("Output", "输出")} />
                    <MarkdownView
                      markdown={effectiveOutput()}
                      streaming={detail()!.run.status === "running"}
                    />
                  </View>
                </If>

                {/* Sibling runs in same session */}
                <If when={detail()!.sibling_runs.length > 1}>
                  <View>
                    <SectionLabel
                      title={L(
                        `Session · ${detail()!.sibling_runs.length} runs`,
                        `同会话 · ${detail()!.sibling_runs.length} 次运行`,
                      )}
                    />
                    <View style={{ borderTopWidth: 0.5, borderTopColor: cardEdge() }}>
                      <Each of={detail()!.sibling_runs} key={(r) => r.trace_id}>
                        {(sib, i) => (
                          <View
                            role="button"
                            onPress={() => void openRunDetail(sib().trace_id)}
                            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                            style={{
                              position: "relative",
                              minHeight: compact() ? 34 : 40,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 10,
                              paddingHorizontal: 10,
                              paddingVertical: compact() ? 5 : 8,
                              borderRadius: corner.item,
                              borderCurve: "continuous",
                            }}
                          >
                            <If when={i() > 0}>
                              <Separator top inset={28} />
                            </If>
                            <Indicator status={statusToIndicator(sib().status)} />
                            <Text style={{ flex: 1, fontFamily: mono, fontSize: 13, color: colors.text, numberOfLines: 1 }}>
                              {sib().trace_id}
                            </Text>
                            <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                              {formatDuration(sib().latency_ms)}
                            </Text>
                            <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                              {since(sib().started_at)}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </View>
                  </View>
                </If>
              </View>
            </If>
          </Column>
        </Scroll>
      </If>
    </View>
  );
}
