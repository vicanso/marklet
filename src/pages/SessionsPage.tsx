import { batch, cleanup, Clipboard, computed, effect, Image, linkedSignal, List, reduceMotion, Scroll, type ScrollRef, signal, Text, View } from "nsh";
import { extractAttachmentFilename, fetchAttachmentPreview, isDataImageUri } from "../lib/attachments";
import { OnboardingBanner } from "../components/OnboardingBanner";
import {
  computeEffectiveRunMetrics,
  parseRunRecoveryFailure,
  RunExecutionView,
} from "../components/RunExecutionView";
import { RunActorBadge, WorkspaceBadge } from "../components/SqlExecutionCard";
import { L } from "../lib/i18n";
import {
  getLastOverviewVisitAt,
  getOnboardingDismissed,
  getUiDensity,
} from "../lib/preferences";
import {
  formatTokenUsageParts,
  isTerminalRunStatus,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusLabel,
} from "../lib/statusFormat";
import { dayLabel, formatDuration, formatLocalClock } from "../lib/time";
import {
  cancelRun,
  closeRunDetail,
  getActiveWorkspaceId,
  getPendingApprovals,
  getPendingHumanInputs,
  getRuns,
  getRunsIncludeDebug,
  getRunsOriginFilter,
  getSelectedDetail,
  getSelectedTraceId,
  getSessionCatchUpFilter,
  getSessionHideEmpty,
  getSessionSearchQuery,
  getSessionsHasMore,
  getSessionSinceFilter,
  getSessionStatusFilter,
  getSessionWorkflowFilter,
  getStreamingText,
  getWorkflows,
  getWorkspaces,
  isRunDetailOpen,
  isSessionsLoading,
  isSidebarOpen,
  loadMoreSessions,
  openEvolveDialog,
  openRunDetail,
  openWorkflowEditor,
  refreshSessions,
  saveRunAsEvalCase,
  saveRunAsTestCase,
  setNewRunModalOpen,
  setSessionFilters,
  setSidebarOpen,
  setWorkflowPaneTab,
  startWorkflowRun,
} from "../store/appStore";
import { storeSignals } from "../store/state";
import type { RunRecord, SaveEvalCaseResult, SaveTestCaseResult } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  Column,
  confirmDestructiveAction,
  corner,
  DisclosureButton,
  duration,
  Empty,
  fill,
  Icon,
  IconButton,
  mono,
  PageBar,
  pageContent,
  PageHeader,
  pushToast,
  SearchField,
  SectionLabel,
  Segmented,
  SelectField,
  type SelectOption,
  size,
  Spinner,
  spring,
  springTiming,
  Switch,
  tints,
  tracking,
} from "../ui";
import { SessionListRow, summarizeRunInputPreview } from "./sessions/SessionListRow";

type RunOriginFilterValue =
  | "all"
  | "manual"
  | "schedule"
  | "webhook"
  | "file_watch"
  | "api,cli"
  | "debug";

function isCandidateText(val: unknown): string | null {
  if (typeof val !== "string") return null;
  const trimmed = val.trim();
  if (!trimmed || /^https?:\/\//i.test(trimmed)) return null;
  return trimmed;
}

function runHeadline(run: RunRecord): string {
  const input = run.input_json;
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    const wf = getWorkflows().find((w) => w.name === run.workflow_name);
    if (wf && wf.inputs.length > 0) {
      for (const field of wf.inputs) {
        const text = isCandidateText(obj[field.name]);
        if (text && String(field.default_value ?? "") !== text) {
          return text;
        }
      }
      for (const field of wf.inputs) {
        if (!field.required) continue;
        const text = isCandidateText(obj[field.name]);
        if (text) return text;
      }
      for (const field of wf.inputs) {
        const text = isCandidateText(obj[field.name]);
        if (text) return text;
      }
    }
    for (const val of Object.values(obj)) {
      const text = isCandidateText(val);
      if (text) return text;
    }
  }
  return wfTitleOrName(run.workflow_name);
}

function wfTitleOrName(workflowName: string): string {
  const wf = getWorkflows().find((w) => w.name === workflowName);
  const title = wf?.title?.trim();
  return title ? title : workflowName;
}

function RunInputValueCell(props: { value: string }) {
  const thumbSrc = signal<string | null>(null);
  let lastKey = "";

  effect(() => {
    const val = props.value.trim();
    if (isDataImageUri(val)) {
      lastKey = val;
      thumbSrc.set(val);
      return;
    }
    const filename = extractAttachmentFilename(val);
    if (!filename) {
      lastKey = "";
      thumbSrc.set(null);
      return;
    }
    if (lastKey === filename) return;
    lastKey = filename;
    void fetchAttachmentPreview(filename)
      .then((dataUrl) => {
        if (lastKey === filename) {
          thumbSrc.set(dataUrl);
        }
      })
      .catch(() => {
        if (lastKey === filename) {
          thumbSrc.set(null);
        }
      });
  });

  return (
    <View style={{ gap: 6 }}>
      <Text style={{ fontSize: 13.5, lineHeight: 20, color: colors.text }}>
        {props.value}
      </Text>
      <If when={Boolean(thumbSrc())}>
        <Image
          testID="run-input-image-preview"
          src={thumbSrc()!}
          style={{
            width: 84,
            height: 84,
            borderRadius: corner.item,
            borderCurve: "continuous",
            objectFit: "cover",
          }}
        />
      </If>
    </View>
  );
}

function inputEntries(input: unknown): [string, string][] {
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    if (typeof input === "string" && input.trim()) {
      return [[L("input", "输入"), input.trim()]];
    }
    return [];
  }
  return Object.entries(input as Record<string, unknown>).map(([k, v]) => [
    k,
    typeof v === "string" ? v : JSON.stringify(v),
  ]);
}

function effectiveRunOriginKind(run: RunRecord): string {
  const explicit = run.origin?.kind?.trim().toLowerCase();
  if (explicit) return explicit;
  if (run.source === "schedule") return "schedule";
  if (run.source === "trigger") return "webhook";
  return "manual";
}

function matchesRunFilters(
  run: RunRecord,
  originFilter: string,
  includeDebug: boolean,
  workflowFilter: string,
  sinceFilter: string | null,
  catchUpFilter: boolean,
): boolean {
  // Runs List displays top-level Runs only; sub-runs live inside their parent's Execution tree.
  if (run.parent_trace_id) return false;
  if (workflowFilter && workflowFilter !== "all" && run.workflow_name !== workflowFilter) {
    return false;
  }
  if (catchUpFilter && !run.origin?.catch_up) {
    return false;
  }
  if (sinceFilter) {
    const sinceMs = Date.parse(sinceFilter);
    const startedMs = Date.parse(run.started_at);
    if (Number.isFinite(sinceMs) && Number.isFinite(startedMs) && startedMs < sinceMs) {
      return false;
    }
  }
  const kind = effectiveRunOriginKind(run);
  // Eval executions are viewed inside Workflow Evals, never mixed into top-level Runs.
  if (kind === "eval") return false;

  const normalized = originFilter.trim().toLowerCase();
  if (!normalized || normalized === "all") {
    return kind === "debug" ? includeDebug : true;
  }
  const allowed = new Set(
    normalized
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean),
  );
  return allowed.has(kind);
}

type RunListEntry =
  | { kind: "day"; key: string; day: string; firstGroup: boolean }
  | {
      kind: "run";
      key: string;
      run: RunRecord;
      workflowTitle: string | null;
      pendingAttentionCount: number;
      firstInDay: boolean;
    };

export function SessionsPage() {
  const rerunning = signal(false);
  const cancelling = signal(false);
  const loadingMore = signal(false);
  const savingTest = signal(false);
  const savingEval = signal(false);
  const viewKey = computed(() => `${isRunDetailOpen()}:${getSelectedTraceId() ?? ""}`);
  const listScrollY = linkedSignal(() => (void viewKey(), 0));
  const detailScrollY = linkedSignal(() => (void viewKey(), 0));
  const listScrolled = computed(() => listScrollY() > 2);
  const detailScrolled = computed(() => detailScrollY() > 2);
  let detailScrollRef: ScrollRef | null = null;
  let lastViewKey = viewKey();
  effect(() => {
    const key = viewKey();
    if (key !== lastViewKey) {
      lastViewKey = key;
      detailScrollRef?.scrollTo({ y: 0, animated: false });
    }
  });
  const savedTestNotice = signal<{ traceId: string; saved: SaveTestCaseResult } | null>(null);
  const savedEvalNotice = signal<{
    traceId: string;
    workflowName: string;
    saved: SaveEvalCaseResult;
  } | null>(null);
  const expandedInputByTrace = signal<Record<string, boolean>>({});
  let sessionSearchTimer: ReturnType<typeof setTimeout> | null = null;
  cleanup(() => {
    if (sessionSearchTimer) {
      clearTimeout(sessionSearchTimer);
      sessionSearchTimer = null;
    }
  });
  const compact = () => getUiDensity() === "compact";

  const originFilterValue = (): RunOriginFilterValue => {
    const raw = getRunsOriginFilter().trim().toLowerCase();
    if (raw === "api" || raw === "cli" || raw === "api,cli") return "api,cli";
    if (
      raw === "manual" ||
      raw === "schedule" ||
      raw === "webhook" ||
      raw === "file_watch" ||
      raw === "debug"
    ) {
      return raw;
    }
    return "all";
  };

  const workflowTitleMap = computed(() => {
    const map = new Map<string, string>();
    for (const wf of getWorkflows()) {
      const title = wf.title?.trim();
      if (title) map.set(wf.name, title);
    }
    return map;
  });

  const pendingAttentionByTrace = computed(() => {
    const counts = new Map<string, number>();
    for (const apr of getPendingApprovals()) {
      counts.set(apr.trace_id, (counts.get(apr.trace_id) ?? 0) + 1);
    }
    for (const inp of getPendingHumanInputs()) {
      counts.set(inp.trace_id, (counts.get(inp.trace_id) ?? 0) + 1);
    }
    return counts;
  });

  const runEntries = computed<RunListEntry[]>(() => {
    const originFilter = getRunsOriginFilter();
    const includeDebug = getRunsIncludeDebug();
    const workflowFilter = getSessionWorkflowFilter().trim();
    const sinceFilter = getSessionSinceFilter();
    const catchUpFilter = getSessionCatchUpFilter();
    const attention = pendingAttentionByTrace();
    const titleByName = workflowTitleMap();
    const out: RunListEntry[] = [];
    let currentDay = "";
    let groupCount = 0;

    for (const r of getRuns()) {
      if (
        !matchesRunFilters(
          r,
          originFilter,
          includeDebug,
          workflowFilter,
          sinceFilter,
          catchUpFilter,
        )
      ) {
        continue;
      }
      const day = dayLabel(r.started_at);
      const isNewDay = day !== currentDay;
      if (isNewDay) {
        currentDay = day;
        out.push({
          kind: "day",
          key: `day:${day}`,
          day,
          firstGroup: groupCount === 0,
        });
        groupCount += 1;
      }
      out.push({
        kind: "run",
        key: `run:${r.trace_id}`,
        run: r,
        workflowTitle: titleByName.get(r.workflow_name) ?? null,
        pendingAttentionCount: attention.get(r.trace_id) ?? 0,
        firstInDay: isNewDay,
      });
    }
    return out;
  });

  const detail = () => getSelectedDetail();
  const detailMetrics = computed(() => (detail() ? computeEffectiveRunMetrics(detail()!) : null));

  const isInputExpanded = (traceId: string) => Boolean(expandedInputByTrace()[traceId]);
  const toggleInputExpanded = (traceId: string) => {
    expandedInputByTrace.update((prev) => ({ ...prev, [traceId]: !prev[traceId] }));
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

  const workflowFilterOptions = (): SelectOption[] => {
    const opts: SelectOption[] = [{ value: "all", title: L("All workflows", "全部工作流") }];
    const seen = new Set<string>(["all"]);
    for (const wf of getWorkflows()) {
      if (!wf.name || seen.has(wf.name)) continue;
      seen.add(wf.name);
      const title = wf.title?.trim();
      opts.push({
        value: wf.name,
        title: title ? `${title} (${wf.name})` : wf.name,
      });
    }
    for (const r of getRuns()) {
      if (!r.workflow_name || seen.has(r.workflow_name)) continue;
      seen.add(r.workflow_name);
      opts.push({ value: r.workflow_name, title: r.workflow_name });
    }
    const active = getSessionWorkflowFilter().trim();
    if (active && active !== "all" && !seen.has(active)) {
      opts.push({ value: active, title: active });
    }
    return opts;
  };

  const shownRunCount = computed(() => runEntries().filter((e) => e.kind === "run").length);
  const hasActiveRunFilters = () =>
    getSessionWorkflowFilter() !== "all" ||
    getSessionStatusFilter() !== "all" ||
    getRunsOriginFilter() !== "all" ||
    Boolean(getSessionSinceFilter()) ||
    getSessionCatchUpFilter() ||
    Boolean(getSessionSearchQuery().trim());

  const handleLoadMore = async () => {
    if (loadingMore()) return;
    loadingMore.set(true);
    try {
      await loadMoreSessions(200);
    } finally {
      loadingMore.set(false);
    }
  };

  const showOnboarding = () =>
    !isSessionsLoading() &&
    !getOnboardingDismissed() &&
    runEntries().length === 0 &&
    getRuns().length === 0 &&
    getSessionWorkflowFilter() === "all" &&
    getSessionStatusFilter() === "all" &&
    getRunsOriginFilter() === "all" &&
    !getRunsIncludeDebug() &&
    !getSessionHideEmpty() &&
    !getSessionSinceFilter() &&
    !getSessionCatchUpFilter() &&
    !getSessionSearchQuery().trim();

  const handleRerun = async (skipSideEffectConfirm = false) => {
    const d = detail();
    if (!d || rerunning()) return;
    if (!skipSideEffectConfirm) {
      const recoveryFail = parseRunRecoveryFailure(d.run.error);
      if (recoveryFail?.kind === "interrupted_side_effect_unknown") {
        const confirmed = await confirmDestructiveAction({
          title: L(
            `Run ${recoveryFail.toolName} again?`,
            `可能重复执行 ${recoveryFail.toolName}？`,
          ),
          description: L(
            `${recoveryFail.toolName} was running when the engine stopped; it may already have taken effect. Check the target system before running it again.`,
            `引擎中断时 ${recoveryFail.toolName} 正在执行，可能已经生效。请先到目标系统核实后再重新运行。`,
          ),
          confirmLabel: L("Re-run", "重新运行"),
        });
        if (!confirmed) return;
      }
    }
    rerunning.set(true);
    try {
      await startWorkflowRun({
        workspaceId: d.run.workspace_id,
        workflowName: d.run.workflow_name,
        input: (d.run.input_json as Record<string, unknown>) ?? {},
        origin: { kind: "manual" },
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

  const handleAddToEvalSuite = async () => {
    const d = detail();
    if (!d || savingEval() || !isTerminalRunStatus(d.run.status)) return;
    savingEval.set(true);
    try {
      const saved = await saveRunAsEvalCase(
        d.run.workflow_name,
        d.run.trace_id,
        undefined,
        d.run.workspace_id || getActiveWorkspaceId(),
      );
      savedEvalNotice.set({
        traceId: d.run.trace_id,
        workflowName: d.run.workflow_name,
        saved,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to add to eval suite", "加入评测集失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingEval.set(false);
    }
  };

  return (
    <View style={{ flex: 1, position: "relative" }}>
      <If
        when={isRunDetailOpen()}
        else={
          <>
            <List
              testID="sessions-list"
              each={runEntries()}
              keyExtractor={(entry) => entry.key}
              estimatedItemSize={compact() ? 56 : 74}
              style={{ flex: 1 }}
              contentStyle={{ paddingTop: size.bar }}
              scrollbarInset={{ top: size.bar }}
              onScroll={(e) => listScrollY.set(e.offset.y)}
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
                      width: "100%",
                      minWidth: 0,
                      flexDirection: "row",
                      alignItems: "center",
                      flexWrap: "wrap",
                      gap: 10,
                    }}
                  >
                    <SelectField
                      testID="sessions-workflow-select"
                      size="sm"
                      searchable
                      searchPlaceholder={L("Search workflows…", "搜索工作流…")}
                      value={getSessionWorkflowFilter()}
                      items={workflowFilterOptions()}
                      accessibilityLabel={L("Filter by workflow", "按工作流筛选")}
                      onChange={(val) => void setSessionFilters({ workflow: val ?? "all" })}
                      style={{ minWidth: 160, maxWidth: 260, flexShrink: 1 }}
                    />
                    <Segmented
                      size="small"
                      scrollable
                      scrollTestID="sessions-origin-scroll"
                      value={originFilterValue()}
                      options={[
                        { value: "all", label: L("All", "全部来源"), testID: "sessions-origin-all" },
                        { value: "manual", label: L("Manual", "手动"), testID: "sessions-origin-manual" },
                        { value: "schedule", label: L("Schedule", "定时"), testID: "sessions-origin-schedule" },
                        { value: "webhook", label: L("Webhook", "Webhook"), testID: "sessions-origin-webhook" },
                        { value: "file_watch", label: L("File watch", "文件监听"), testID: "sessions-origin-file_watch" },
                        { value: "api,cli", label: L("API/CLI", "API/CLI"), testID: "sessions-origin-api" },
                        { value: "debug", label: L("Debug", "调试"), testID: "sessions-origin-debug" },
                      ]}
                      onChange={(orig) =>
                        void setSessionFilters({
                          origin: orig,
                          includeDebug: orig === "debug",
                          source: orig === "manual" || orig === "schedule" ? orig : "all",
                        })
                      }
                    />
                    <If
                      when={Boolean(getSessionSinceFilter())}
                      else={
                        <If when={Boolean(getLastOverviewVisitAt())}>
                          <Button
                            size="sm"
                            variant="outline"
                            icon="clock"
                            label={L("Since last visit", "自上次查看以来")}
                            testID="sessions-filter-since-enable"
                            onPress={() =>
                              void setSessionFilters({ since: getLastOverviewVisitAt() })
                            }
                          />
                        </If>
                      }
                    >
                      <Button
                        size="sm"
                        variant="secondary"
                        icon="close"
                        label={L("Since last visit", "自上次查看以来")}
                        testID="sessions-filter-since"
                        accessibilityLabel={L("Clear Since last visit filter", "清除「自上次查看以来」筛选")}
                        onPress={() => void setSessionFilters({ since: null })}
                      />
                    </If>
                    <If when={getSessionCatchUpFilter()}>
                      <Button
                        size="sm"
                        variant="secondary"
                        icon="close"
                        label={L("Catch-ups", "补跑")}
                        testID="sessions-filter-catch-up"
                        accessibilityLabel={L("Clear Catch-ups filter", "清除「补跑」筛选")}
                        onPress={() => void setSessionFilters({ catchUp: false })}
                      />
                    </If>
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 8,
                        marginLeft: "auto",
                        flexShrink: 0,
                      }}
                    >
                      <If when={isSessionsLoading() && runEntries().length > 0}>
                        <View
                          testID="sessions-loading-indicator"
                          style={{ flexDirection: "row", alignItems: "center", gap: 6, marginRight: 4 }}
                        >
                          <Spinner size={13} tint={colors.muted} />
                          <Text style={{ fontSize: 12, color: colors.muted }}>
                            {L("Loading…", "加载中…")}
                          </Text>
                        </View>
                      </If>
                      <Text style={{ fontSize: 12.5, color: colors.muted }}>
                        {L("Hide empty ticks", "过滤空巡检")}
                      </Text>
                      <Switch
                        testID="sessions-hide-empty-switch"
                        label={L("Hide empty scheduled runs", "过滤空巡检")}
                        checked={getSessionHideEmpty()}
                        onChange={(checked) => void setSessionFilters({ hideEmpty: checked })}
                      />
                    </View>
                  </View>
                </View>
              }
              footer={
                <View
                  style={{
                    width: "100%",
                    maxWidth: size.column,
                    alignSelf: "center",
                    paddingHorizontal: 32,
                    paddingTop: 16,
                    paddingBottom: 48,
                    alignItems: "center",
                  }}
                >
                  <If when={!isSessionsLoading() && getSessionsHasMore()}>
                    <Button
                      variant="outline"
                      size="sm"
                      label={L(
                        `Load older runs (${shownRunCount()} shown)`,
                        `加载更早记录（已显示 ${shownRunCount()} 条）`,
                      )}
                      loading={loadingMore()}
                      testID="sessions-load-more-btn"
                      onPress={() => void handleLoadMore()}
                    />
                  </If>
                  <If when={!isSessionsLoading() && !getSessionsHasMore() && shownRunCount() >= 100}>
                    <Text
                      style={{
                        fontSize: 12,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {L(
                        `All ${shownRunCount()} matching runs loaded`,
                        `已加载全部 ${shownRunCount()} 条匹配记录`,
                      )}
                    </Text>
                  </If>
                </View>
              }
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
                    when={isSessionsLoading()}
                    else={
                      <If
                        when={showOnboarding()}
                        else={
                          <If
                            when={hasActiveRunFilters()}
                            else={
                              <Empty
                                icon="activity"
                                title={L("No runs yet", "暂无运行记录")}
                                description={L(
                                  "Runs started from Marklet, schedules, triggers, CLI or HTTP API show up here.",
                                  "从 Marklet 界面、定时计划、触发器、CLI 或 HTTP API 发起的运行都会显示在这里。",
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
                            <Empty
                              icon="search"
                              title={L("No matching runs", "未找到匹配的运行记录")}
                              description={L(
                                "Try clearing filters or turning off 'Hide empty ticks' to view all runs.",
                                "可尝试清除筛选条件，或关闭「过滤空巡检」查看全部记录。",
                              )}
                              action={
                                <Button
                                  variant="secondary"
                                  label={L("Clear filters", "清除筛选")}
                                  testID="sessions-clear-filters-btn"
                                  onPress={() =>
                                    void setSessionFilters({
                                      workflow: "all",
                                      status: "all",
                                      origin: "all",
                                      source: "all",
                                      includeDebug: false,
                                      since: null,
                                      catchUp: false,
                                      q: "",
                                    })
                                  }
                                />
                              }
                            />
                          </If>
                        }
                      >
                        <OnboardingBanner />
                      </If>
                    }
                  >
                    <View
                      testID="sessions-loading-empty"
                      style={{
                        alignItems: "center",
                        justifyContent: "center",
                        gap: 10,
                        paddingVertical: 56,
                      }}
                    >
                      <Spinner size={18} tint={colors.muted} />
                      <Text style={{ fontSize: 13, color: colors.muted }}>
                        {L("Loading runs…", "正在加载运行记录…")}
                      </Text>
                    </View>
                  </If>
                </View>
              }
            >
              {(entry) => {
                const dayItem = () =>
                  entry().kind === "day"
                    ? (entry() as Extract<RunListEntry, { kind: "day" }>)
                    : null;
                const runItem = () =>
                  entry().kind === "run"
                    ? (entry() as Extract<RunListEntry, { kind: "run" }>)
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
                    <If when={Boolean(dayItem())}>
                      <View style={{ paddingTop: dayItem()?.firstGroup ? 0 : compact() ? 14 : 22 }}>
                        <SectionLabel title={dayItem()?.day ?? ""} />
                      </View>
                    </If>
                    <If when={Boolean(runItem())}>
                      <SessionListRow
                        run={runItem()!.run}
                        workflowTitle={runItem()!.workflowTitle}
                        pendingAttentionCount={runItem()!.pendingAttentionCount}
                        compact={compact()}
                        showTopSeparator={!runItem()!.firstInDay}
                        testID={`run-list-row-${runItem()!.run.trace_id}`}
                        onOpen={(traceId) => void openRunDetail(traceId)}
                      />
                    </If>
                  </View>
                );
              }}
            </List>

            <PageBar
              testID="sessions-page-bar"
              floating
              scrolled={listScrolled()}
              title={L("Runs", "运行记录")}
              sidebarOpen={isSidebarOpen()}
              onOpenSidebar={() => setSidebarOpen(true)}
            >
              <>
                <Segmented
                  size="small"
                  value={
                    getSessionStatusFilter() as
                      | "all"
                      | "waiting_approval"
                      | "running"
                      | "completed"
                      | "failed"
                  }
                  options={[
                    { value: "all", label: L("All", "全部"), testID: "sessions-filter-all" },
                    { value: "waiting_approval", label: L("Waiting", "待审批"), testID: "sessions-filter-waiting" },
                    { value: "running", label: L("Running", "运行中"), testID: "sessions-filter-running" },
                    { value: "completed", label: L("Completed", "已完成"), testID: "sessions-filter-completed" },
                    { value: "failed", label: L("Failed", "失败"), testID: "sessions-filter-failed" },
                  ]}
                  onChange={(st) => void setSessionFilters({ status: st })}
                />
                <SearchField
                  value={getSessionSearchQuery()}
                  placeholder={L("Filter runs…", "筛选运行记录…")}
                  onChange={(q) => {
                    batch(() => {
                      storeSignals.sessionSearchQuery.set(q);
                      storeSignals.sessionsPageLimit.set(100);
                    });
                    if (sessionSearchTimer) clearTimeout(sessionSearchTimer);
                    sessionSearchTimer = setTimeout(() => {
                      sessionSearchTimer = null;
                      void refreshSessions();
                    }, 200);
                  }}
                  onSubmit={() => {
                    if (sessionSearchTimer) {
                      clearTimeout(sessionSearchTimer);
                      sessionSearchTimer = null;
                    }
                    void refreshSessions();
                  }}
                  onClear={() => {
                    if (sessionSearchTimer) {
                      clearTimeout(sessionSearchTimer);
                      sessionSearchTimer = null;
                    }
                    void setSessionFilters({ q: "" });
                  }}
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
          </>
        }
      >
        <>
          <Scroll
            ref={(r) => {
              detailScrollRef = r;
            }}
            testID="run-detail-scroll"
            style={{ flex: 1 }}
            contentStyle={{ ...pageContent, paddingTop: size.bar }}
            scrollbarInset={{ top: size.bar }}
            onScroll={(e) => detailScrollY.set(e.offset.y)}
          >
          <Column gap={compact() ? 20 : 28}>
            <If
              when={Boolean(detail())}
              else={
                <Empty
                  icon="activity"
                  title={L("Loading run…", "正在加载运行详情…")}
                  description={L(
                    "Fetching execution flow, output, and approvals.",
                    "正在获取执行流程、输出结果与审批状态。",
                  )}
                />
              }
            >
              <View style={{ gap: compact() ? 18 : 22 }}>
                {/* Header block: Badges + Workflow title + Headline + Telemetry + 1-line Collapsible Input Summary */}
                <PageHeader>
                  <>
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        flexWrap: "wrap",
                        gap: 8,
                      }}
                    >
                      <Badge
                        label={runStatusLabel(detail()!.run.status)}
                        variant={runStatusBadgeVariant(detail()!.run.status)}
                      />
                      <Badge
                        testID="session-run-origin-badge"
                        size="sm"
                        variant="neutral"
                        label={
                          detail()!.run.origin?.trigger_id
                            ? `${localizeOriginKind(detail()!.run.source, detail()!.run.origin)}:${detail()!.run.origin!.trigger_id}`
                            : localizeOriginKind(detail()!.run.source, detail()!.run.origin)
                        }
                      />
                      <RunActorBadge actor={detail()!.run.actor} testID="session-run-actor-badge" />
                      <If when={getWorkspaces().length > 1 || detail()!.run.workspace_id !== getActiveWorkspaceId()}>
                        <WorkspaceBadge
                          name={detail()!.run.workspace_name || detail()!.run.workspace_id}
                          testID="session-run-workspace-badge"
                        />
                      </If>
                      <If when={Boolean(detail()!.run.conversation_key)}>
                        <Badge
                          testID="session-run-conversation-badge"
                          variant="neutral"
                          label={`${L("Conv", "对话")}: ${detail()!.run.conversation_key}`}
                        />
                      </If>
                      <If when={Boolean(detail()!.run.parent_trace_id)}>
                        <Button
                          size="sm"
                          variant="ghost"
                          icon="back"
                          label={L("Parent run", "父级运行")}
                          testID="run-open-parent-btn"
                          onPress={() => void openRunDetail(detail()!.run.parent_trace_id!)}
                        />
                      </If>
                      <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                        {detail()!.run.trace_id}
                      </Text>
                    </View>

                    {/* Workflow title (primary) + workflow_name (secondary when title differs) */}
                    <View
                      testID="run-detail-workflow-title"
                      style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}
                    >
                      <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.muted }}>
                        {wfTitleOrName(detail()!.run.workflow_name)}
                      </Text>
                      <If
                        when={Boolean(
                          workflowTitleMap().get(detail()!.run.workflow_name) &&
                            workflowTitleMap().get(detail()!.run.workflow_name) !==
                              detail()!.run.workflow_name,
                        )}
                      >
                        <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint }}>
                          {detail()!.run.workflow_name}
                        </Text>
                      </If>
                    </View>

                    <View selectable testID="run-detail-headline">
                      <Text
                        style={{
                          fontSize: 20,
                          lineHeight: 28,
                          letterSpacing: tracking.display,
                          fontWeight: "600",
                          color: colors.text,
                        }}
                      >
                        {runHeadline(detail()!.run)}
                      </Text>
                    </View>

                    <Text style={{ fontSize: 13.5, color: colors.muted, fontVariant: ["tabular-nums"] }}>
                      {[
                        L(
                          `started ${formatLocalClock(detail()!.run.started_at, true)}`,
                          `开始于 ${formatLocalClock(detail()!.run.started_at, true)}`,
                        ),
                        L(
                          `took ${formatDuration(detailMetrics()!.latencyMs)}`,
                          `耗时 ${formatDuration(detailMetrics()!.latencyMs)}`,
                        ),
                        ...formatTokenUsageParts({
                          total_tokens: detailMetrics()!.totalTokens,
                          prompt_tokens: detailMetrics()!.promptTokens,
                          completion_tokens: detailMetrics()!.completionTokens,
                          cached_prompt_tokens: detailMetrics()!.cachedPromptTokens,
                          reasoning_tokens: detailMetrics()!.reasoningTokens,
                          estimated: detailMetrics()!.estimated,
                        }),
                      ].join(" · ")}
                    </Text>

                    {/* 1-line Collapsible Input Summary directly below title & telemetry */}
                    <If when={inputEntries(detail()!.run.input_json).length > 0}>
                      <View
                        style={{
                          marginTop: 4,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: cardEdge(),
                          backgroundColor: colors.inset,
                          overflow: "hidden",
                        }}
                      >
                        <DisclosureButton
                          expanded={isInputExpanded(detail()!.run.trace_id)}
                          testID="run-input-summary-toggle"
                          accessibilityLabel={L("Toggle run input details", "展开或收起运行输入详情")}
                          onPress={() => toggleInputExpanded(detail()!.run.trace_id)}
                          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            paddingHorizontal: 12,
                            paddingVertical: compact() ? 6 : 8,
                            transitionProperty: reduceMotion() ? "none" : "background-color",
                            transitionDuration: reduceMotion() ? 0 : duration.quick,
                          }}
                        >
                          <>
                            <Badge size="sm" variant="neutral" label={L("Input", "输入")} />
                            <Text
                              style={{
                                flex: 1,
                                fontSize: 13,
                                color: colors.text,
                                numberOfLines: 1,
                              }}
                            >
                              {summarizeRunInputPreview(detail()!.run.input_json) ||
                                `${inputEntries(detail()!.run.input_json)[0]?.[0]}: ${inputEntries(detail()!.run.input_json)[0]?.[1]}`}
                            </Text>
                            <If when={inputEntries(detail()!.run.input_json).length > 1}>
                              <Text style={{ fontSize: 12, color: colors.faint }}>
                                {L(
                                  `${inputEntries(detail()!.run.input_json).length} fields`,
                                  `${inputEntries(detail()!.run.input_json).length} 项`,
                                )}
                              </Text>
                            </If>
                            <View
                              style={{
                                transform: [
                                  {
                                    rotate: isInputExpanded(detail()!.run.trace_id)
                                      ? "90deg"
                                      : "0deg",
                                  },
                                ],
                                transitionProperty: reduceMotion() ? "none" : "transform",
                                transitionDuration: reduceMotion() ? 0 : duration.settle,
                                transitionTimingFunction: reduceMotion()
                                  ? "ease-out"
                                  : springTiming(spring.control),
                              }}
                            >
                              <Icon name="chevron" size={14} tint={colors.faint} />
                            </View>
                          </>
                        </DisclosureButton>

                        <Collapsible
                          open={isInputExpanded(detail()!.run.trace_id)}
                          reveal={!reduceMotion()}
                          content={
                            <View
                              testID="run-input-details"
                              style={{
                                paddingHorizontal: 12,
                                paddingTop: 8,
                                paddingBottom: 10,
                                borderTopWidth: 1,
                                borderTopColor: cardEdge(),
                                gap: compact() ? 4 : 6,
                              }}
                            >
                              <Each of={inputEntries(detail()!.run.input_json)} key={(entry) => entry[0]}>
                                {(entry) => (
                                  <View
                                    style={{
                                      flexDirection: "row",
                                      alignItems: "flex-start",
                                      gap: 12,
                                      paddingVertical: compact() ? 2 : 3,
                                    }}
                                  >
                                    <Text
                                      style={{
                                        width: 120,
                                        fontSize: 12.5,
                                        fontFamily: mono,
                                        color: colors.muted,
                                      }}
                                    >
                                      {entry()[0]}
                                    </Text>
                                    <View selectable style={{ flex: 1 }}>
                                      <RunInputValueCell value={entry()[1]} />
                                    </View>
                                  </View>
                                )}
                              </Each>
                            </View>
                          }
                        />
                      </View>
                    </If>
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

                <If
                  when={
                    savedEvalNotice() !== null &&
                    savedEvalNotice()!.traceId === detail()!.run.trace_id
                  }
                >
                  <View
                    testID="saved-eval-case-banner"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      paddingHorizontal: 14,
                      paddingVertical: 10,
                      borderRadius: corner.item,
                      backgroundColor: tints.info,
                      borderWidth: 1,
                      borderColor: alpha(colors.info, 0.3),
                    }}
                  >
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                        {L(
                          `Added "${savedEvalNotice()!.saved.case_id}" to eval suite`,
                          `已将「${savedEvalNotice()!.saved.case_id}」加入评测集`,
                        )}
                      </Text>
                      <Text style={{ fontSize: 12, fontFamily: mono, color: colors.muted }}>
                        {savedEvalNotice()!.saved.file}
                      </Text>
                    </View>
                    <Button
                      size="sm"
                      variant="outline"
                      icon="award"
                      label={L("Open evals", "查看评测")}
                      testID="open-saved-eval-btn"
                      onPress={() => {
                        const targetWf = savedEvalNotice()!.workflowName;
                        setWorkflowPaneTab("evals");
                        void openWorkflowEditor(targetWf);
                      }}
                    />
                  </View>
                </If>

                {/* Result-First RunExecutionView (Approvals -> Output -> Feedback -> WorkflowFlowCanvas Execution) */}
                <RunExecutionView
                  detail={detail()!}
                  streamingText={getStreamingText(detail()!.run.trace_id)}
                  compact={compact()}
                  showHeader={false}
                  outputSectionTestID="run-final-output-section"
                  onRerun={() => handleRerun(true)}
                />
              </View>
            </If>
          </Column>
          </Scroll>

          <PageBar
            testID="run-detail-page-bar"
            floating
            scrolled={detailScrolled()}
            back={{ label: L("Runs", "运行记录"), onPress: closeRunDetail }}
            title={
              detail()
                ? wfTitleOrName(detail()!.run.workflow_name)
                : L("Run detail", "运行详情")
            }
            sidebarOpen={isSidebarOpen()}
            onOpenSidebar={() => setSidebarOpen(true)}
          >
            <>
              <If
                when={
                  detail()?.run.status === "queued" ||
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
              <If
                when={
                  Boolean(detail()) &&
                  !detail()!.run.workflow_name.startsWith("job:") &&
                  detail()!.run.workflow_name.startsWith("builtin.") === false
                }
              >
                <Button
                  variant="ghost"
                  size="sm"
                  icon="edit"
                  label={L("Open in editor", "在编辑器中打开")}
                  testID="run-open-editor-btn"
                  onPress={() =>
                    void openWorkflowEditor(detail()!.run.workflow_name, detail()!.run.workspace_id)
                  }
                />
              </If>
              <If
                when={
                  Boolean(detail()) &&
                  !detail()!.run.workflow_name.startsWith("job:") &&
                  detail()!.run.workflow_name.startsWith("builtin.") === false
                }
              >
                <Button
                  variant={detail()!.run.status === "failed" ? "primary" : "ghost"}
                  size="sm"
                  icon="sparkles"
                  label={
                    detail()!.run.status === "failed"
                      ? L("Evolve from Run", "基于此运行优化")
                      : L("Evolve", "优化")
                  }
                  testID="run-evolve-btn"
                  onPress={() => {
                    const d = detail()!;
                    const sampleObj =
                      d.run.input_json &&
                      typeof d.run.input_json === "object" &&
                      !Array.isArray(d.run.input_json)
                        ? (d.run.input_json as Record<string, unknown>)
                        : undefined;
                    openEvolveDialog({
                      workspaceId: d.run.workspace_id,
                      workflowName: d.run.workflow_name,
                      seedRunId: d.run.trace_id,
                      sampleInput: sampleObj,
                      requirement:
                        d.run.status === "failed" && d.run.error?.trim()
                          ? L(
                              `Fix run failure: ${d.run.error.trim()}`,
                              `修复运行失败问题：${d.run.error.trim()}`,
                            )
                          : "",
                    });
                  }}
                />
              </If>
              <Button
                variant="ghost"
                size="sm"
                icon="refresh"
                label={L("Re-run with same input", "用相同输入重新运行")}
                loading={rerunning()}
                disabled={!detail()}
                testID="run-rerun-btn"
                onPress={() => void handleRerun()}
              />
              <If
                when={
                  Boolean(detail()) &&
                  !detail()!.run.workflow_name.startsWith("job:") &&
                  detail()!.run.workflow_name.startsWith("builtin.") === false
                }
              >
                <Button
                  variant="ghost"
                  size="sm"
                  icon="check"
                  label={L("Save as test", "存为测试")}
                  loading={savingTest()}
                  disabled={!detail() || !isTerminalRunStatus(detail()!.run.status)}
                  testID="run-save-test-btn"
                  onPress={() => void handleSaveAsTest()}
                />
              </If>
              <If
                when={
                  Boolean(detail()) &&
                  !detail()!.run.workflow_name.startsWith("job:") &&
                  detail()!.run.workflow_name.startsWith("builtin.") === false
                }
              >
                <Button
                  variant="ghost"
                  size="sm"
                  icon="award"
                  label={L("Add to Eval Suite", "加入评测集")}
                  loading={savingEval()}
                  disabled={!detail() || !isTerminalRunStatus(detail()!.run.status)}
                  testID="run-add-eval-btn"
                  onPress={() => void handleAddToEvalSuite()}
                />
              </If>
              <IconButton
                icon="copy"
                label={L("Copy Run ID", "复制运行 ID")}
                testID="run-copy-id-btn"
                onPress={() => {
                  const tid = detail()?.run.trace_id;
                  if (tid) {
                    void Clipboard.write({ text: tid });
                    pushToast({ title: L("Run ID copied", "已复制运行 ID"), tone: "info" });
                  }
                }}
              />
            </>
          </PageBar>
        </>
      </If>
    </View>
  );
}
