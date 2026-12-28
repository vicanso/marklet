import { type JSX, reduceMotion, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import {
  formatIntComma,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import { stepTypeLabel } from "../lib/workflowI18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  RunDetail,
  RunOrigin,
  RunRecord,
  StepDefinition,
  StepExecutionRecord,
  WorkflowSummary,
} from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  Indicator,
  type IndicatorStatus,
  spring,
  springTiming,
  MarkdownView,
  mono,
} from "../ui";
import { StepCitationChips } from "./CitationChips";
import {
  isSqlToolTrace,
  parseSqlRejectedError,
  SqlExecutionCard,
  SqlRejectedCallout,
} from "./SqlExecutionCard";

export function stepIndicatorStatus(status: string): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "waiting_approval":
    case "waiting_input":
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

export function normalizeStepType(
  raw: string,
): "llm" | "tool" | "branch" | "workflow" | "input" | "end" {
  switch (raw) {
    case "llm":
    case "agent":
      return "llm";
    case "tool":
    case "http":
    case "sql":
      return "tool";
    case "branch":
    case "condition":
      return "branch";
    case "workflow":
    case "subworkflow":
    case "subflow":
      return "workflow";
    case "input":
    case "human_input":
      return "input";
    case "end":
    case "output":
      return "end";
    default:
      return "llm";
  }
}

export function prettyJson(val: unknown): string {
  if (val === undefined || val === null) return "";
  if (typeof val === "string") return val;
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return String(val);
  }
}

export function stepHasSqlOrError(step: StepExecutionRecord): boolean {
  return (
    Boolean(step.error?.trim()) ||
    step.status === "waiting_approval" ||
    step.status === "waiting_input" ||
    step.tool_calls.some(isSqlToolTrace) ||
    Boolean(step.citations?.some((c) => !c.valid))
  );
}

function summarizeRunInput(val: unknown): string {
  if (val === undefined || val === null) return "";
  if (typeof val === "string") return val.trim();
  if (typeof val === "object" && !Array.isArray(val)) {
    const entries = Object.entries(val as Record<string, unknown>);
    if (entries.length === 0) return "";
    return entries
      .slice(0, 4)
      .map(([k, v]) => {
        const text = typeof v === "string" ? v : JSON.stringify(v);
        return `${k}: ${text ?? ""}`;
      })
      .join(" · ");
  }
  return prettyJson(val);
}

function renderTokenBreakdownRow(usage: StepExecutionRecord["token_usage"]) {
  return (
    <If
      when={
        usage.total_tokens > 0 ||
        usage.prompt_tokens > 0 ||
        usage.completion_tokens > 0 ||
        Boolean(usage.estimated)
      }
    >
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
        <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
          {[
            L(
              `Total ${formatIntComma(usage.total_tokens)}`,
              `总计 ${formatIntComma(usage.total_tokens)}`,
            ),
            L(
              `In ${formatIntComma(usage.prompt_tokens)}`,
              `输入 ${formatIntComma(usage.prompt_tokens)}`,
            ),
            L(
              `Out ${formatIntComma(usage.completion_tokens)}`,
              `输出 ${formatIntComma(usage.completion_tokens)}`,
            ),
            ...((usage.cached_prompt_tokens ?? 0) > 0
              ? [
                  L(
                    `Cached ${formatIntComma(usage.cached_prompt_tokens)}`,
                    `缓存 ${formatIntComma(usage.cached_prompt_tokens)}`,
                  ),
                ]
              : []),
            ...((usage.reasoning_tokens ?? 0) > 0
              ? [
                  L(
                    `Reasoning ${formatIntComma(usage.reasoning_tokens)}`,
                    `推理 ${formatIntComma(usage.reasoning_tokens)}`,
                  ),
                ]
              : []),
          ].join(" · ")}
        </Text>
        <If when={Boolean(usage.estimated)}>
          <Badge size="sm" variant="warn" label={L("~Estimated", "~估算")} />
        </If>
      </View>
    </If>
  );
}

export interface ChildRunsCallTreeProps {
  parentTraceId?: string;
  childRuns: RunRecord[];
  workflows?: WorkflowSummary[];
  compact?: boolean;
  onOpenChildRun?: (traceId: string) => void;
  fetchChildDetail?: (traceId: string) => Promise<RunDetail>;
  depth?: number;
}

const MAX_CALL_TREE_DEPTH = 6;

/** Expandable nested call tree of child workflow runs attached to a step or parent run. */
export function ChildRunsCallTree(props: ChildRunsCallTreeProps): JSX.Element {
  const store = useWorkbenchStore();
  const expandedIds = signal<Record<string, boolean>>({});
  const loadedDetails = signal<Record<string, RunDetail>>({});
  const loadingIds = signal<Record<string, boolean>>({});

  const depth = () => props.depth ?? 0;

  const workflowTitle = (wfName: string): string | null => {
    const found = props.workflows?.find((w) => w.name === wfName);
    const title = found?.title?.trim();
    return title ? title : null;
  };

  const allTraceIds = () => new Set(props.childRuns.map((c) => c.trace_id));

  const rootChildren = () => {
    const ids = allTraceIds();
    const pid = props.parentTraceId;
    return props.childRuns.filter((c) => {
      if (pid && c.parent_trace_id === pid) return true;
      return !c.parent_trace_id || !ids.has(c.parent_trace_id);
    });
  };

  const nestedChildrenOf = (parentId: string) =>
    props.childRuns.filter((c) => c.parent_trace_id === parentId);

  const isExpanded = (traceId: string) => Boolean(expandedIds()[traceId]);

  const toggleChild = async (traceId: string) => {
    const next = !isExpanded(traceId);
    expandedIds.update((prev) => ({ ...prev, [traceId]: next }));
    if (!next || loadedDetails()[traceId] || loadingIds()[traceId]) return;
    loadingIds.update((prev) => ({ ...prev, [traceId]: true }));
    try {
      const fetcher = props.fetchChildDetail ?? ((id: string) => store.runs.fetchDetail(id));
      const detail = await fetcher(traceId);
      loadedDetails.update((prev) => ({ ...prev, [traceId]: detail }));
    } catch {
      // Standalone/test harnesses may omit daemon API; inline RunRecord summary still renders cleanly.
    } finally {
      loadingIds.update((prev) => ({ ...prev, [traceId]: false }));
    }
  };

  return (
    <View style={{ gap: 6 }}>
      <Each of={rootChildren()} key={(c) => c.trace_id}>
        {(child) => {
          const open = () => isExpanded(child().trace_id);
          const loaded = () => loadedDetails()[child().trace_id] ?? null;
          const displayTitle = () => workflowTitle(child().workflow_name) ?? child().workflow_name;
          const showMonoWf = () => {
            const title = workflowTitle(child().workflow_name);
            return Boolean(title && title !== child().workflow_name);
          };
          const nestedRuns = () => {
            const fromParent = nestedChildrenOf(child().trace_id);
            const fromLoaded = loaded()?.child_runs ?? [];
            const seen = new Set<string>();
            const combined: RunRecord[] = [];
            for (const item of [...fromParent, ...fromLoaded]) {
              if (item.trace_id === child().trace_id || seen.has(item.trace_id)) continue;
              seen.add(item.trace_id);
              combined.push(item);
            }
            return combined;
          };
          const childInput = () => summarizeRunInput(child().input_json);

          return (
            <View
              testID={`child-run-node-${child().trace_id}`}
              style={{
                borderRadius: corner.control,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: colors.surface,
                overflow: "hidden",
              }}
            >
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingRight: 8,
                }}
              >
                <DisclosureButton
                  expanded={open()}
                  testID={`child-run-toggle-${child().trace_id}`}
                  accessibilityLabel={L(
                    `Toggle child run ${displayTitle()}`,
                    `展开或收起子工作流运行 ${displayTitle()}`,
                  )}
                  onPress={() => void toggleChild(child().trace_id)}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                  style={{
                    flex: 1,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    borderRadius: corner.control,
                    borderCurve: "continuous",
                  }}
                >
                  <>
                    <If when={depth() > 0}>
                      <Icon name="branch" size={12} tint={colors.faint} />
                    </If>
                    <Indicator status={runStatusIndicator(child().status)} />
                    <Text
                      style={{
                        fontSize: 12.5,
                        fontWeight: "600",
                        color: colors.text,
                        numberOfLines: 1,
                      }}
                    >
                      {displayTitle()}
                    </Text>
                    <If when={showMonoWf()}>
                      <Text
                        style={{
                          fontFamily: mono,
                          fontSize: 11.5,
                          color: colors.faint,
                          numberOfLines: 1,
                        }}
                      >
                        {child().workflow_name}
                      </Text>
                    </If>
                    <Badge
                      size="sm"
                      variant="neutral"
                      label={localizeOriginKind(
                        child().source,
                        !child().origin || child().origin?.kind === "workflow"
                          ? ({ ...(child().origin ?? {}), kind: "workflow_call" } satisfies RunOrigin)
                          : child().origin,
                      )}
                    />
                    <Badge
                      size="sm"
                      variant={runStatusBadgeVariant(child().status)}
                      label={runStatusLabel(child().status)}
                    />
                    <View style={{ flex: 1 }} />
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {formatDuration(child().latency_ms)}
                    </Text>
                    <If when={child().total_tokens.total_tokens > 0}>
                      <Text
                        style={{
                          fontFamily: mono,
                          fontSize: 11.5,
                          color: colors.faint,
                          fontVariant: ["tabular-nums"],
                        }}
                      >
                        {`${child().total_tokens.estimated ? "~" : ""}${formatIntComma(child().total_tokens.total_tokens)} tok`}
                      </Text>
                    </If>
                    <View
                      style={{
                        transform: [{ rotate: open() ? "90deg" : "0deg" }],
                        transitionProperty: reduceMotion() ? "none" : "transform",
                        transitionDuration: reduceMotion() ? 0 : duration.settle,
                        transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.control),
                      }}
                    >
                      <Icon name="chevron" size={12} tint={colors.faint} />
                    </View>
                  </>
                </DisclosureButton>
                <If when={Boolean(props.onOpenChildRun)}>
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="activity"
                    label={L("Open run", "打开运行")}
                    testID={`open-child-run-${child().trace_id}`}
                    onPress={() => props.onOpenChildRun?.(child().trace_id)}
                  />
                </If>
              </View>

              <Collapsible
                open={open()}
                content={
                  <View
                    testID={`child-run-detail-${child().trace_id}`}
                    style={{
                      paddingHorizontal: 12,
                      paddingTop: 8,
                      paddingBottom: 10,
                      borderTopWidth: 1,
                      borderTopColor: cardEdge(),
                      backgroundColor: colors.inset,
                      gap: 8,
                    }}
                  >
                    <If when={Boolean(childInput())}>
                      <View style={{ gap: 3 }}>
                        <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
                          {L("Input", "输入")}
                        </Text>
                        <CodeBlock text={childInput()} />
                      </View>
                    </If>
                    <If when={Boolean(child().final_output)}>
                      <View style={{ gap: 3 }}>
                        <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
                          {L("Output", "输出")}
                        </Text>
                        <MarkdownView markdown={child().final_output!} />
                      </View>
                    </If>
                    <If when={Boolean(child().error)}>
                      <Text style={{ fontSize: 12.5, color: colors.danger }}>{child().error!}</Text>
                    </If>
                    {renderTokenBreakdownRow(child().total_tokens)}
                    <If when={Boolean(loadingIds()[child().trace_id])}>
                      <Text style={{ fontSize: 11.5, color: colors.faint }}>
                        {L("Loading child steps…", "正在加载子运行步骤…")}
                      </Text>
                    </If>
                    <If when={Boolean(loaded() && loaded()!.steps.length > 0)}>
                      <View style={{ gap: 4 }}>
                        <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
                          {L("Child steps", "子运行步骤")}
                        </Text>
                        <StepTimeline
                          compact
                          steps={loaded()!.steps}
                          workflows={props.workflows}
                          childRuns={loaded()!.child_runs}
                          parentTraceId={child().trace_id}
                          onOpenChildRun={props.onOpenChildRun}
                          fetchChildDetail={props.fetchChildDetail}
                        />
                      </View>
                    </If>
                    <If
                      when={
                        nestedRuns().length > 0 &&
                        depth() < MAX_CALL_TREE_DEPTH &&
                        !(loaded() && loaded()!.steps.length > 0)
                      }
                    >
                      <View style={{ gap: 4, paddingLeft: 10 }}>
                        <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
                          {L("Nested workflow calls", "嵌套工作流调用")}
                        </Text>
                        <ChildRunsCallTree
                          parentTraceId={child().trace_id}
                          childRuns={nestedRuns()}
                          workflows={props.workflows}
                          compact={props.compact}
                          onOpenChildRun={props.onOpenChildRun}
                          fetchChildDetail={props.fetchChildDetail}
                          depth={depth() + 1}
                        />
                      </View>
                    </If>
                  </View>
                }
              />
            </View>
          );
        }}
      </Each>
    </View>
  );
}

export interface ExpandedStepTraceBodyProps {
  step?: StepExecutionRecord | null;
  allSteps: StepExecutionRecord[];
  childRuns?: RunRecord[];
  parentTraceId?: string;
  workflows?: WorkflowSummary[];
  compact?: boolean;
  onOpenChildRun?: (traceId: string) => void;
  fetchChildDetail?: (traceId: string) => Promise<RunDetail>;
}

/** Shared expanded step trace view used by both `WorkflowFlowCanvas` (full Run Detail) and `StepTimeline` (compact Debug). */
export function ExpandedStepTraceBody(props: ExpandedStepTraceBodyProps) {
  const reasoningOpen = signal(false);

  const rec = () => props.step ?? null;
  const children = () => props.childRuns ?? [];
  const stepKey = () => rec()?.step_id ?? "step";

  return (
    <View style={{ gap: 10 }}>
      <If
        when={Boolean(rec()) || children().length > 0}
        else={
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {L("No execution trace recorded for this step.", "该步骤尚无执行记录。")}
          </Text>
        }
      >
        <If when={Boolean(rec()?.input_summary)}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
              {L("Input", "输入")}
            </Text>
            <CodeBlock text={rec()!.input_summary} />
          </View>
        </If>

        <If when={(rec()?.tool_calls.length ?? 0) > 0}>
          <Each of={rec()!.tool_calls} key={(tc) => tc.call_id}>
            {(tc) => (
              <If
                when={isSqlToolTrace(tc())}
                else={
                  <View style={{ gap: 6 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                      <Text style={{ fontFamily: mono, fontSize: 13, fontWeight: "500", color: colors.text }}>
                        {tc().tool_name}
                      </Text>
                      <If when={tc().require_approval}>
                        <Badge size="sm" variant="warn" label={L("approval", "需审批")} />
                      </If>
                      <If when={Boolean(tc().child_trace_id)}>
                        <Badge
                          size="sm"
                          variant="neutral"
                          label={localizeOriginKind("", { kind: "workflow_call" })}
                        />
                      </If>
                      <View style={{ flex: 1 }} />
                      <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {formatDuration(tc().latency_ms)}
                      </Text>
                    </View>
                    <CodeBlock text={prettyJson(tc().arguments)} />
                    <If when={Boolean(tc().output_summary)}>
                      <CodeBlock text={tc().output_summary} />
                    </If>
                  </View>
                }
              >
                <SqlExecutionCard call={tc()} />
              </If>
            )}
          </Each>
        </If>

        <If when={Boolean(rec()?.branch_decision)}>
          <Text style={{ fontSize: 13, fontFamily: mono, color: colors.text }}>
            {`${rec()!.branch_decision!.on_value} → ${rec()!.branch_decision!.matched_case} → ${rec()!.branch_decision!.target_step_id}`}
          </Text>
        </If>

        <If when={Boolean(rec()?.output_text?.trim())}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
              {L("Output", "输出")}
            </Text>
            <MarkdownView markdown={rec()!.output_text} />
          </View>
        </If>

        <If when={rec()?.output_json !== undefined && rec()?.output_json !== null}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
              {L("Structured output", "结构化输出")}
            </Text>
            <CodeBlock text={prettyJson(rec()!.output_json)} />
          </View>
        </If>

        <If when={Boolean(rec())}>
          <StepCitationChips
            step={rec()!}
            allSteps={props.allSteps}
            testIdPrefix={`step-${rec()!.step_index}-${rec()!.step_id}-cit`}
          />
        </If>

        <If when={Boolean(rec())}>
          {renderTokenBreakdownRow(rec()!.token_usage)}
        </If>

        <If when={Boolean(rec()?.reasoning_text)}>
          <View style={{ gap: 4 }}>
            <DisclosureButton
              expanded={reasoningOpen()}
              testID={`step-thinking-toggle-${stepKey()}`}
              accessibilityLabel={L("Toggle reasoning trace", "展开或收起思考过程")}
              onPress={() => reasoningOpen.update((v) => !v)}
              hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
              style={{
                minHeight: 28,
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
                paddingHorizontal: 8,
                borderRadius: corner.control,
                borderCurve: "continuous",
              }}
            >
              <>
                <Icon name="brain" size={13} tint={colors.muted} />
                <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                  {L("Thinking", "思考过程")}
                </Text>
                <Icon
                  name={reasoningOpen() ? "chevron-down" : "chevron"}
                  size={12}
                  tint={colors.faint}
                />
              </>
            </DisclosureButton>
            <Collapsible
              open={reasoningOpen()}
              content={<CodeBlock text={rec()!.reasoning_text!} />}
            />
          </View>
        </If>

        <If when={children().length > 0}>
          <View testID={`step-child-runs-${stepKey()}`} style={{ gap: 6 }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
              {L("Child workflow runs", "子工作流运行")}
            </Text>
            <ChildRunsCallTree
              parentTraceId={props.parentTraceId}
              childRuns={children()}
              workflows={props.workflows}
              compact={props.compact}
              onOpenChildRun={props.onOpenChildRun}
              fetchChildDetail={props.fetchChildDetail}
            />
          </View>
        </If>

        <If
          when={
            Boolean(rec()?.error) &&
            !(
              Boolean(parseSqlRejectedError(rec()!.error)) &&
              rec()!.tool_calls.some((tc) => Boolean(parseSqlRejectedError(tc.output_summary)))
            )
          }
        >
          <If
            when={Boolean(parseSqlRejectedError(rec()!.error))}
            else={<Text style={{ fontSize: 13, color: colors.danger }}>{rec()!.error!}</Text>}
          >
            <SqlRejectedCallout
              rejected={parseSqlRejectedError(rec()!.error)!}
              testID={`step-sql-rejected-${stepKey()}`}
            />
          </If>
        </If>
      </If>
    </View>
  );
}

export interface StepTimelineProps {
  steps: StepExecutionRecord[];
  compact?: boolean;
  stepDefinitions?: StepDefinition[];
  childRuns?: RunRecord[];
  parentTraceId?: string;
  workflows?: WorkflowSummary[];
  onOpenChildRun?: (traceId: string) => void;
  fetchChildDetail?: (traceId: string) => Promise<RunDetail>;
}

/** Compact collapsible execution timeline (used in Studio Debug pane & nested child run views); last and SQL/errored steps start expanded. */
export function StepTimeline(props: StepTimelineProps) {
  const toggled = signal<Record<string, boolean>>({});

  const stepDefMap = () => {
    const map = new Map<string, StepDefinition>();
    for (const def of props.stepDefinitions ?? []) {
      map.set(def.id, def);
    }
    return map;
  };

  const stepTitle = (step: StepExecutionRecord) => {
    const defTitle = stepDefMap().get(step.step_id)?.title?.trim();
    return defTitle ? defTitle : step.step_id;
  };

  const stepShowsSecondaryId = (step: StepExecutionRecord) => {
    const defTitle = stepDefMap().get(step.step_id)?.title?.trim();
    return Boolean(defTitle && defTitle !== step.step_id);
  };

  const stepChildRuns = (step: StepExecutionRecord): RunRecord[] => {
    const allChildren = props.childRuns ?? [];
    if (allChildren.length === 0) return [];
    const byId = new Map(allChildren.map((c) => [c.trace_id, c]));
    const matched: RunRecord[] = [];
    const seen = new Set<string>();
    const addSubtree = (rootId: string) => {
      const queue = [rootId];
      while (queue.length > 0) {
        const cid = queue.shift()!;
        if (seen.has(cid)) continue;
        seen.add(cid);
        const rec = byId.get(cid);
        if (rec) matched.push(rec);
        for (const candidate of allChildren) {
          if (candidate.parent_trace_id === cid && !seen.has(candidate.trace_id)) {
            queue.push(candidate.trace_id);
          }
        }
      }
    };

    for (const tc of step.tool_calls) {
      if (tc.child_trace_id && byId.has(tc.child_trace_id)) {
        addSubtree(tc.child_trace_id);
      }
    }
    if (matched.length === 0 && normalizeStepType(step.step_type) === "workflow") {
      const def = stepDefMap().get(step.step_id);
      const fromSummary = /workflow\s+\`([^\`]+)\`/.exec(step.input_summary)?.[1]?.trim();
      const targetWf = def?.workflow?.trim() || fromSummary || undefined;
      for (const child of allChildren) {
        const directMatch = !props.parentTraceId || child.parent_trace_id === props.parentTraceId;
        if (!directMatch) continue;
        if (
          (targetWf && child.workflow_name === targetWf) ||
          step.branch_decision?.target_step_id === child.workflow_name
        ) {
          addSubtree(child.trace_id);
        }
      }
    }
    return matched;
  };

  const isExpanded = (step: StepExecutionRecord, index: number) => {
    const manual = toggled()[step.step_id];
    if (manual !== undefined) return manual;
    return index === props.steps.length - 1 || stepHasSqlOrError(step);
  };

  const toggle = (step: StepExecutionRecord, index: number) => {
    const next = !isExpanded(step, index);
    toggled.update((prev) => ({ ...prev, [step.step_id]: next }));
  };

  return (
    <View style={{ gap: 2 }}>
      <Each of={props.steps} key={(s) => `${s.step_index}:${s.step_id}`}>
        {(step, idx) => {
          const open = () => isExpanded(step(), idx());
          return (
            <View>
              <DisclosureButton
                expanded={open()}
                testID={`step-row-${step().step_id}`}
                accessibilityLabel={L(`Step ${stepTitle(step())}`, `步骤 ${stepTitle(step())}`)}
                onPress={() => toggle(step(), idx())}
                hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                style={{
                  minHeight: props.compact ? 32 : 36,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 8,
                  paddingVertical: 6,
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                }}
              >
                <>
                  <Indicator status={stepIndicatorStatus(step().status)} />
                  <Text
                    style={{
                      fontSize: 13.5,
                      fontWeight: "500",
                      color: colors.text,
                      numberOfLines: 1,
                    }}
                  >
                    {stepTitle(step())}
                  </Text>
                  <If when={stepShowsSecondaryId(step())}>
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: colors.faint,
                        numberOfLines: 1,
                      }}
                    >
                      {step().step_id}
                    </Text>
                  </If>
                  <Badge
                    size="sm"
                    label={stepTypeLabel(normalizeStepType(step().step_type))}
                    variant="neutral"
                  />
                  <View style={{ flex: 1 }} />
                  <Text
                    style={{
                      fontSize: 12.5,
                      color: colors.faint,
                      fontVariant: ["tabular-nums"],
                    }}
                  >
                    {formatDuration(step().latency_ms)}
                  </Text>
                  <If when={step().token_usage.total_tokens > 0}>
                    <Text
                      style={{
                        fontSize: 12.5,
                        color: colors.faint,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {props.compact
                        ? `${step().token_usage.estimated ? "~" : ""}${formatIntComma(step().token_usage.total_tokens)} tok`
                        : `${step().token_usage.estimated ? "~" : ""}${formatIntComma(step().token_usage.total_tokens)} tok · ${L(
                            `in ${formatIntComma(step().token_usage.prompt_tokens)} / out ${formatIntComma(step().token_usage.completion_tokens)}`,
                            `入 ${formatIntComma(step().token_usage.prompt_tokens)} / 出 ${formatIntComma(step().token_usage.completion_tokens)}`,
                          )}`}
                    </Text>
                  </If>
                  <View
                    style={{
                      transform: [{ rotate: open() ? "90deg" : "0deg" }],
                      transitionProperty: reduceMotion() ? "none" : "transform",
                      transitionDuration: reduceMotion() ? 0 : duration.settle,
                      transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.control),
                    }}
                  >
                    <Icon name="chevron" size={14} tint={colors.faint} />
                  </View>
                </>
              </DisclosureButton>

              <Collapsible
                open={open()}
                content={
                  <View style={{ paddingLeft: 20, paddingTop: 4, paddingBottom: 12 }}>
                    <ExpandedStepTraceBody
                      step={step()}
                      allSteps={props.steps}
                      childRuns={stepChildRuns(step())}
                      parentTraceId={props.parentTraceId}
                      workflows={props.workflows}
                      compact={props.compact}
                      onOpenChildRun={props.onOpenChildRun}
                      fetchChildDetail={props.fetchChildDetail}
                    />
                  </View>
                }
              />
            </View>
          );
        }}
      </Each>
    </View>
  );
}
