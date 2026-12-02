import { Clipboard, List, Scroll, signal, Text, View } from "nsh";
import { OnboardingBanner } from "../components/OnboardingBanner";
import { computeEffectiveRunMetrics, RunExecutionView } from "../components/RunExecutionView";
import { L, localizeRunSource } from "../lib/i18n";
import { getOnboardingDismissed, getUiDensity } from "../lib/preferences";
import {
  formatCompactTokens,
  isTerminalRunStatus,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../lib/statusFormat";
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
  saveRunAsTestCase,
  setNewRunModalOpen,
  setSessionFilters,
  setSidebarOpen,
  setWorkflowPaneTab,
  startWorkflowRun,
} from "../store/appStore";
import type { RunRecord, SaveTestCaseResult, SessionSummary } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Column,
  colors,
  corner,
  duration,
  Empty,
  fill,
  IconButton,
  Indicator,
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
  size,
  Switch,
  tints,
} from "../ui";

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

type SessionListEntry =
  | { key: string; kind: "day"; day: string; firstGroup: boolean }
  | { key: string; kind: "session"; session: SessionSummary };

export function SessionsPage() {
  const rerunning = signal(false);
  const cancelling = signal(false);
  const savingTest = signal(false);
  const savedTestNotice = signal<{ traceId: string; saved: SaveTestCaseResult } | null>(null);

  const compact = () => getUiDensity() === "compact";

  const sessionEntries = (): SessionListEntry[] => {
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
    const flat: SessionListEntry[] = [];
    groups.forEach((g, idx) => {
      flat.push({ key: `day:${g.day}`, kind: "day", day: g.day, firstGroup: idx === 0 });
      for (const s of g.items) {
        flat.push({ key: `sess:${s.session_id}`, kind: "session", session: s });
      }
    });
    return flat;
  };

  const detail = () => getSelectedDetail();
  const detailMetrics = () => {
    const d = detail();
    return d ? computeEffectiveRunMetrics(d) : { latencyMs: 0, totalTokens: 0 };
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
      await startWorkflowRun({
        workspaceId: d.run.workspace_id,
        workflowName: d.run.workflow_name,
        input: (d.run.input_json as Record<string, unknown>) ?? {},
        sessionId: d.run.session_id,
        source: "studio",
        switchToSessions: true,
      });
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

  const handleSaveAsTest = async () => {
    const d = detail();
    if (!d || savingTest() || !isTerminalRunStatus(d.run.status)) return;
    savingTest.set(true);
    try {
      const saved = await saveRunAsTestCase(d.run.trace_id, d.run.workspace_id);
      savedTestNotice.set({ traceId: d.run.trace_id, saved });
      pushToast({
        title: L(`Saved test case: ${saved.case_name}`, `已保存测试用例：${saved.case_name}`),
        description: saved.file,
        tone: "success",
      });
    } catch (err) {
      pushToast({
        title: L("Failed to save test case", "保存测试用例失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingTest.set(false);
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

            <List
              each={sessionEntries()}
              keyExtractor={(entry) => entry.key}
              style={{ flex: 1 }}
              header={
                <View
                  style={{
                    width: "100%",
                    maxWidth: size.column,
                    alignSelf: "center",
                    paddingHorizontal: 32,
                    paddingTop: 24,
                    paddingBottom: compact() ? 16 : 24,
                  }}
                >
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
                </View>
              }
              footer={<View style={{ height: 48 }} />}
              empty={
                <View
                  style={{
                    width: "100%",
                    maxWidth: size.column,
                    alignSelf: "center",
                    paddingHorizontal: 32,
                    paddingBottom: 48,
                  }}
                >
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
                </View>
              }
            >
              {(entry) => {
                const dayItem = () => (entry().kind === "day" ? (entry() as Extract<SessionListEntry, { kind: "day" }>) : null);
                const sess = () =>
                  entry().kind === "session"
                    ? (entry() as Extract<SessionListEntry, { kind: "session" }>).session
                    : null;
                return (
                  <View
                    style={{
                      width: "100%",
                      maxWidth: size.column,
                      alignSelf: "center",
                      paddingHorizontal: 32,
                    }}
                  >
                    <If
                      when={Boolean(dayItem())}
                      else={
                        <View
                          role="button"
                          testID={sess() ? `session-row-${sess()!.session_id}` : undefined}
                          accessibilityLabel={
                            sess()
                              ? `${sess()!.workflow_name} ${runStatusLabel(sess()!.status)} ${sess()!.input_preview}`
                              : undefined
                          }
                          onPress={() => {
                            const s = sess();
                            if (s) void openRunDetail(s.latest_trace_id);
                          }}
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
                          <Indicator status={runStatusIndicator(sess()?.status)} />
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
                                {sess()?.workflow_name ?? ""}
                              </Text>
                              <Badge
                                size="sm"
                                variant={runStatusBadgeVariant(sess()?.status)}
                                label={runStatusLabel(sess()?.status)}
                              />
                            </View>
                            <Text style={{ fontSize: compact() ? 12.5 : 13, color: colors.muted, numberOfLines: 1 }}>
                              {sess()?.input_preview || sess()?.output_preview || sess()?.session_id || ""}
                            </Text>
                          </View>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
                            <If when={(sess()?.total_tokens?.total_tokens ?? 0) > 0}>
                              <Badge
                                size="sm"
                                variant="neutral"
                                label={`${formatCompactTokens(sess()?.total_tokens?.total_tokens ?? 0)} tok`}
                              />
                            </If>
                            <Badge
                              size="sm"
                              variant="neutral"
                              label={sess() ? sess()!.origin?.kind || localizeRunSource(sess()!.source) : ""}
                            />
                            <If when={(sess()?.run_count ?? 0) > 1}>
                              <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                {L(`${sess()?.run_count ?? 0} runs`, `${sess()?.run_count ?? 0} 次`)}
                              </Text>
                            </If>
                            <Text style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                              {sess() ? since(sess()!.updated_at) : ""}
                            </Text>
                          </View>
                        </View>
                      }
                    >
                      <View style={{ paddingTop: dayItem()?.firstGroup ? 0 : compact() ? 14 : 22 }}>
                        <SectionLabel title={dayItem()?.day ?? ""} />
                      </View>
                    </If>
                  </View>
                );
              }}
            </List>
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
            <If
              when={
                detail()?.run.status === "running" ||
                detail()?.run.status === "waiting_approval" ||
                detail()?.run.status === "waiting_input"
              }
            >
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
                icon="check"
                label={L("Save as test case", "保存为测试用例")}
                loading={savingTest()}
                disabled={!detail() || !isTerminalRunStatus(detail()!.run.status)}
                testID="save-as-test-case-btn"
                onPress={() => void handleSaveAsTest()}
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
                        label={runStatusLabel(detail()!.run.status)}
                        variant={runStatusBadgeVariant(detail()!.run.status)}
                      />
                      <Badge
                        size="sm"
                        variant="neutral"
                        label={
                          detail()!.run.origin?.trigger_id
                            ? `${detail()!.run.origin!.kind}:${detail()!.run.origin!.trigger_id}`
                            : detail()!.run.origin?.kind || localizeRunSource(detail()!.run.source)
                        }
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
                        detail()!.run.origin?.kind || localizeRunSource(detail()!.run.source),
                        L(`session ${detail()!.run.session_id}`, `会话 ${detail()!.run.session_id}`),
                        L(`started ${formatClock(detail()!.run.started_at)}`, `开始于 ${formatClock(detail()!.run.started_at)}`),
                        L(`took ${formatDuration(detailMetrics().latencyMs)}`, `耗时 ${formatDuration(detailMetrics().latencyMs)}`),
                        `${detail()!.run.total_tokens.estimated ? "~" : ""}${String(detailMetrics().totalTokens)} tokens`,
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

                <If
                  when={
                    savedTestNotice() !== null &&
                    savedTestNotice()!.traceId === detail()!.run.trace_id
                  }
                >
                  <View
                    testID="saved-test-case-banner"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      paddingHorizontal: 14,
                      paddingVertical: 10,
                      borderRadius: corner.item,
                      backgroundColor: tints.up,
                      borderWidth: 1,
                      borderColor: alpha(colors.up, 0.3),
                    }}
                  >
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                        {L(
                          `Saved case "${savedTestNotice()!.saved.case_name}"`,
                          `已保存测试用例「${savedTestNotice()!.saved.case_name}」`,
                        )}
                      </Text>
                      <Text style={{ fontSize: 12, fontFamily: mono, color: colors.muted }}>
                        {savedTestNotice()!.saved.file}
                      </Text>
                    </View>
                    <Button
                      size="sm"
                      variant="outline"
                      icon="check"
                      label={L("Open tests", "查看测试")}
                      testID="open-saved-test-btn"
                      onPress={() => {
                        const targetWf = savedTestNotice()!.saved.workflow_name;
                        setWorkflowPaneTab("tests");
                        void openWorkflowEditor(targetWf);
                      }}
                    />
                  </View>
                </If>

                {/* Shared RunExecutionView (Approvals + Final Output + Input middleSlot + Steps) */}
                <RunExecutionView
                  detail={detail()!}
                  streamingText={getStreamingText(detail()!.run.trace_id)}
                  compact={compact()}
                  showHeader={false}
                  outputSectionTestID="run-final-output-section"
                  middleSlot={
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
                  }
                />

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
                            <Indicator status={runStatusIndicator(sib().status)} />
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
