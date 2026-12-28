import { batch, cleanup, Clipboard, computed, effect, Image, linkedSignal, List, reduceMotion, Scroll, type ScrollRef, signal, Text, View } from "nsh";
import { extractAttachmentFilename, isDataImageUri } from "../lib/attachments";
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
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  RunRecord,
  SaveEvalCaseResult,
  SaveTestCaseResult,
  WorkflowSummary,
} from "../store/types";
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

function runHeadline(run: RunRecord, workflows: readonly WorkflowSummary[]): string {
  const input = run.input_json;
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    const wf = workflows.find((w) => w.name === run.workflow_name);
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
  return wfTitleOrName(run.workflow_name, workflows);
}

function wfTitleOrName(workflowName: string, workflows: readonly WorkflowSummary[]): string {
  const wf = workflows.find((w) => w.name === workflowName);
  const title = wf?.title?.trim();
  return title ? title : workflowName;
}

function RunInputValueCell(props: { value: string }) {
  const store = useWorkbenchStore();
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
    void store.catalog
      .fetchAttachmentPreview(filename)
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
  const store = useWorkbenchStore();
  const rerunning = signal(false);
  const cancelling = signal(false);
  const loadingMore = signal(false);
  const savingTest = signal(false);
  const savingEval = signal(false);
  const viewKey = computed(() => `${store.shell.isRunDetailOpen()}:${store.runs.selectedTraceId() ?? ""}`);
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
    const raw = store.runs.runsOriginFilter().trim().toLowerCase();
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
    for (const wf of store.workflows.items()) {
      const title = wf.title?.trim();
      if (title) map.set(wf.name, title);
    }
    return map;
  });

  const pendingAttentionByTrace = store.needsMe.countByTrace;

  const runEntries = computed<RunListEntry[]>(() => {
    const originFilter = store.runs.runsOriginFilter();
    const includeDebug = store.runs.runsIncludeDebug();
    const workflowFilter = store.runs.sessionWorkflowFilter().trim();
    const sinceFilter = store.runs.sessionSinceFilter();
    const catchUpFilter = store.runs.sessionCatchUpFilter();
    const attention = pendingAttentionByTrace();
    const titleByName = workflowTitleMap();
    const out: RunListEntry[] = [];
    let currentDay = "";
    let groupCount = 0;

    for (const r of store.runs.runs()) {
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

  const detail = () => store.runs.selectedDetail();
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
      await store.runs.cancelRun(d.run.trace_id);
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
    for (const wf of store.workflows.items()) {
      if (!wf.name || seen.has(wf.name)) continue;
      seen.add(wf.name);
      const title = wf.title?.trim();
      opts.push({
        value: wf.name,
        title: title ? `${title} (${wf.name})` : wf.name,
      });
    }
    for (const r of store.runs.runs()) {
      if (!r.workflow_name || seen.has(r.workflow_name)) continue;
      seen.add(r.workflow_name);
      opts.push({ value: r.workflow_name, title: r.workflow_name });
    }
    const active = store.runs.sessionWorkflowFilter().trim();
    if (active && active !== "all" && !seen.has(active)) {
      opts.push({ value: active, title: active });
    }
    return opts;
  };

  const shownRunCount = computed(() => runEntries().filter((e) => e.kind === "run").length);
  const hasActiveRunFilters = () =>
    store.runs.sessionWorkflowFilter() !== "all" ||
    store.runs.sessionStatusFilter() !== "all" ||
    store.runs.runsOriginFilter() !== "all" ||
    Boolean(store.runs.sessionSinceFilter()) ||
    store.runs.sessionCatchUpFilter() ||
    Boolean(store.runs.sessionSearchQuery().trim());

  const handleLoadMore = async () => {
    if (loadingMore()) return;
    loadingMore.set(true);
    try {
      await store.runs.loadMoreSessions(200);
    } finally {
      loadingMore.set(false);
    }
  };

  const showOnboarding = () =>
    !store.runs.sessionsLoading() &&
    !getOnboardingDismissed() &&
    runEntries().length === 0 &&
    store.runs.runs().length === 0 &&
    store.runs.sessionWorkflowFilter() === "all" &&
    store.runs.sessionStatusFilter() === "all" &&
    store.runs.runsOriginFilter() === "all" &&
    !store.runs.runsIncludeDebug() &&
    !store.runs.sessionHideEmpty() &&
    !store.runs.sessionSinceFilter() &&
    !store.runs.sessionCatchUpFilter() &&
    !store.runs.sessionSearchQuery().trim();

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
      await store.runs.startRun({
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
      const saved = await store.quality.saveRunAsTestCase(d.run.trace_id, d.run.workspace_id);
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
      const saved = await store.quality.saveRunAsEvalCase(
        d.run.workflow_name,
        d.run.trace_id,
        undefined,
        d.run.workspace_id || store.workspaces.activeWorkspaceId(),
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
        when={store.shell.isRunDetailOpen()}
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
                      value={store.runs.sessionWorkflowFilter()}
                      items={workflowFilterOptions()}
                      accessibilityLabel={L("Filter by workflow", "按工作流筛选")}
                      onChange={(val) => void store.runs.setSessionFilters({ workflow: val ?? "all" })}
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
                        void store.runs.setSessionFilters({
                          origin: orig,
                          includeDebug: orig === "debug",
                          source: orig === "manual" || orig === "schedule" ? orig : "all",
                        })
                      }
                    />
                    <If
                      when={Boolean(store.runs.sessionSinceFilter())}
                      else={
                        <If when={Boolean(getLastOverviewVisitAt())}>
                          <Button
                            size="sm"
                            variant="outline"
                            icon="clock"
                            label={L("Since last visit", "自上次查看以来")}
                            testID="sessions-filter-since-enable"
                            onPress={() =>
                              void store.runs.setSessionFilters({ since: getLastOverviewVisitAt() })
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
                        onPress={() => void store.runs.setSessionFilters({ since: null })}
                      />
                    </If>
                    <If when={store.runs.sessionCatchUpFilter()}>
                      <Button
                        size="sm"
                        variant="secondary"
                        icon="close"
                        label={L("Catch-ups", "补跑")}
                        testID="sessions-filter-catch-up"
                        accessibilityLabel={L("Clear Catch-ups filter", "清除「补跑」筛选")}
                        onPress={() => void store.runs.setSessionFilters({ catchUp: false })}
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
                      <If when={store.runs.sessionsLoading() && runEntries().length > 0}>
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
                        checked={store.runs.sessionHideEmpty()}
                        onChange={(checked) => void store.runs.setSessionFilters({ hideEmpty: checked })}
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
                  <If when={!store.runs.sessionsLoading() && store.runs.sessionsHasMore()}>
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
                  <If when={!store.runs.sessionsLoading() && !store.runs.sessionsHasMore() && shownRunCount() >= 100}>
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
                    when={store.runs.sessionsLoading()}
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
                                    onPress={() => store.shell.setNewRunModalOpen(true)}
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
                                    void store.runs.setSessionFilters({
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
                        onOpen={(traceId) => void store.shell.openRunDetail(traceId)}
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
              sidebarOpen={store.shell.sidebarOpen()}
              onOpenSidebar={() => store.shell.setSidebarOpen(true)}
            >
              <>
                <Segmented
                  size="small"
                  value={
                    store.runs.sessionStatusFilter() as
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
                  onChange={(st) => void store.runs.setSessionFilters({ status: st })}
                />
                <SearchField
                  value={store.runs.sessionSearchQuery()}
                  placeholder={L("Filter runs…", "筛选运行记录…")}
                  onChange={(q) => {
                    store.runs.setSearchQuery(q);
                    if (sessionSearchTimer) clearTimeout(sessionSearchTimer);
                    sessionSearchTimer = setTimeout(() => {
                      sessionSearchTimer = null;
                      void store.runs.refreshSessions();
                    }, 200);
                  }}
                  onSubmit={() => {
                    if (sessionSearchTimer) {
                      clearTimeout(sessionSearchTimer);
                      sessionSearchTimer = null;
                    }
                    void store.runs.refreshSessions();
                  }}
                  onClear={() => {
                    if (sessionSearchTimer) {
                      clearTimeout(sessionSearchTimer);
                      sessionSearchTimer = null;
                    }
                    void store.runs.setSessionFilters({ q: "" });
                  }}
                  style={{ width: 220 }}
                />
                <Button
                  variant="primary"
                  size="sm"
                  icon="plus"
                  label={L("New run", "新建运行")}
                  testID="sessions-new-run-btn"
                  onPress={() => store.shell.setNewRunModalOpen(true)}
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
                      <If when={store.workspaces.items().length > 1 || detail()!.run.workspace_id !== store.workspaces.activeWorkspaceId()}>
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
                          onPress={() => void store.shell.openRunDetail(detail()!.run.parent_trace_id!)}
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
                        {wfTitleOrName(detail()!.run.workflow_name, store.workflows.items())}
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
                        {runHeadline(detail()!.run, store.workflows.items())}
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
                        store.workflows.setPaneTab("tests");
                        void store.shell.openWorkflowEditor(targetWf);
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
                        store.workflows.setPaneTab("evals");
                        void store.shell.openWorkflowEditor(targetWf);
                      }}
                    />
                  </View>
                </If>

                {/* Result-First RunExecutionView (Approvals -> Output -> Feedback -> WorkflowFlowCanvas Execution) */}
                <RunExecutionView
                  traceId={detail()!.run.trace_id}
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
            back={{ label: L("Runs", "运行记录"), onPress: () => store.shell.closeRunDetail() }}
            title={
              detail()
                ? wfTitleOrName(detail()!.run.workflow_name, store.workflows.items())
                : L("Run detail", "运行详情")
            }
            sidebarOpen={store.shell.sidebarOpen()}
            onOpenSidebar={() => store.shell.setSidebarOpen(true)}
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
                    void store.shell.openWorkflowEditor(
                      detail()!.run.workflow_name,
                      detail()!.run.workspace_id,
                    )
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
                    store.evolution.openEvolveDialog({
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
