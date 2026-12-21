import { computed, type JSX, signal, Text, View } from "nsh";
import { L, localizeActor } from "../lib/i18n";
import type { EditableWorkflowDoc } from "../lib/serializer/schemaAndVars";
import {
  formatJsonPretty,
  formatTokenUsageParts,
  hasEditedArgsDiff,
  isTerminalRunStatus,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import { parsedToEditableDoc } from "../lib/workflowSerializer";
import {
  getPendingHumanInputs,
  getWorkflowDetail,
  getWorkflows,
  openEvolveDialog,
  openRunDetail,
  startWorkflowRun,
} from "../store/appStore";
import { apiJson } from "../store/state";
import type {
  ApprovalRequestRecord,
  FeedbackRating,
  FeedbackRecord,
  ParsedWorkflow,
  RunDetail,
  StepDefinition,
  WorkflowDetail,
  WorkflowSummary,
} from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
  Button,
  cardEdge,
  CodeBlock,
  Collapsible,
  colors,
  computeDiffStats,
  confirmDestructiveAction,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  Indicator,
  JsonDiffBlock,
  MarkdownView,
  pushToast,
  SectionLabel,
  tints,
} from "../ui";
import { ApprovalCard } from "./ApprovalCard";
import { RunCitationChips } from "./CitationChips";
import { ConversationTurnsAccordion } from "./ConversationTurnsAccordion";
import { HumanInputCard } from "./HumanInputCard";
import { RunFeedbackSection } from "./RunFeedbackSection";
import { parseSqlRejectedError, RunActorBadge, SqlRejectedCallout } from "./SqlExecutionCard";
import {
  ExpandedStepTraceBody,
  normalizeStepType,
  stepHasSqlOrError,
  StepTimeline,
} from "./StepTimeline";
import { WorkflowFlowCanvas } from "./workflow-flow";

export { runStatusBadgeVariant, runStatusIndicator, runStatusLabel };

export interface EffectiveRunMetrics {
  latencyMs: number;
  totalTokens: number;
  promptTokens: number;
  completionTokens: number;
  cachedPromptTokens: number;
  reasoningTokens: number;
  estimated: boolean;
}

/** Aggregate latency and detailed token breakdown from completed steps when run-level totals are not finalized yet. */
export function computeEffectiveRunMetrics(detail: RunDetail): EffectiveRunMetrics {
  let latencyMs = detail.run.latency_ms;
  if (latencyMs <= 0) {
    const stepSum = detail.steps.reduce((acc, s) => acc + (s.latency_ms ?? 0), 0);
    if (stepSum > 0) {
      latencyMs = stepSum;
    } else if (
      detail.run.status === "queued" ||
      detail.run.status === "running" ||
      detail.run.status === "waiting_approval" ||
      detail.run.status === "waiting_input"
    ) {
      const started = Date.parse(detail.run.started_at);
      if (Number.isFinite(started)) {
        latencyMs = Math.max(0, Date.now() - started);
      }
    }
  }

  const runTok = detail.run.total_tokens;
  let totalTokens = 0;
  let promptTokens = 0;
  let completionTokens = 0;
  let cachedPromptTokens = 0;
  let reasoningTokens = 0;
  let estimated = Boolean(runTok.estimated);

  if (runTok.total_tokens > 0 || runTok.prompt_tokens > 0 || runTok.completion_tokens > 0) {
    totalTokens = runTok.total_tokens;
    promptTokens = runTok.prompt_tokens;
    completionTokens = runTok.completion_tokens;
    cachedPromptTokens = runTok.cached_prompt_tokens ?? 0;
    reasoningTokens = runTok.reasoning_tokens ?? 0;
  } else {
    for (const step of detail.steps) {
      const u = step.token_usage;
      if (!u) continue;
      totalTokens += u.total_tokens ?? 0;
      promptTokens += u.prompt_tokens ?? 0;
      completionTokens += u.completion_tokens ?? 0;
      cachedPromptTokens += u.cached_prompt_tokens ?? 0;
      reasoningTokens += u.reasoning_tokens ?? 0;
      if (u.estimated) estimated = true;
    }
  }

  for (const child of detail.child_runs ?? []) {
    // `workflow_tool:` children are already summed into their parent run at runtime.
    if (String(child.source ?? "").trim().toLowerCase().startsWith("workflow_tool:")) {
      continue;
    }
    const cu = child.total_tokens;
    if (!cu) continue;
    totalTokens += cu.total_tokens ?? 0;
    promptTokens += cu.prompt_tokens ?? 0;
    completionTokens += cu.completion_tokens ?? 0;
    cachedPromptTokens += cu.cached_prompt_tokens ?? 0;
    reasoningTokens += cu.reasoning_tokens ?? 0;
    if (cu.estimated) estimated = true;
  }

  return {
    latencyMs,
    totalTokens,
    promptTokens,
    completionTokens,
    cachedPromptTokens,
    reasoningTokens,
    estimated,
  };
}

function inferStepDefinitionFromTrace(
  rec: RunDetail["steps"][number],
  detail: RunDetail,
  nextStepId: string | null,
): StepDefinition {
  const type = normalizeStepType(rec.step_type);
  let workflow: string | null = null;
  if (type === "workflow") {
    const fromBranch = rec.branch_decision?.target_step_id?.trim();
    const fromSummary = /workflow\s+`([^`]+)`/.exec(rec.input_summary)?.[1]?.trim();
    const fromChild = (detail.child_runs ?? []).find((c) =>
      rec.tool_calls.some((tc) => tc.child_trace_id === c.trace_id),
    )?.workflow_name;
    workflow = fromBranch || fromSummary || fromChild || null;
  }

  let cases: Record<string, string> | undefined;
  let on: string | null = null;
  if (type === "branch" && rec.branch_decision) {
    on = rec.branch_decision.on_value || null;
    if (rec.branch_decision.matched_case && rec.branch_decision.target_step_id) {
      cases = { [rec.branch_decision.matched_case]: rec.branch_decision.target_step_id };
    }
  }

  return {
    id: rec.step_id,
    type,
    workflow,
    on,
    cases,
    next: type === "branch" || type === "end" ? null : nextStepId,
    terminal: type === "end" || (!nextStepId && detail.run.status === "completed"),
  };
}

/** Synthesize a clean read-only `EditableWorkflowDoc` from recorded `RunDetail.steps` when a workflow is deleted or not yet loaded. */
export function buildFallbackWorkflowDoc(detail: RunDetail): EditableWorkflowDoc {
  const sorted = [...detail.steps].sort((a, b) => a.step_index - b.step_index);
  const uniqueOrder: RunDetail["steps"][number][] = [];
  const seen = new Set<string>();
  for (const s of sorted) {
    if (!seen.has(s.step_id)) {
      seen.add(s.step_id);
      uniqueOrder.push(s);
    } else {
      // Keep latest execution trace metadata while preserving first-seen node position.
      const idx = uniqueOrder.findIndex((item) => item.step_id === s.step_id);
      if (idx >= 0) uniqueOrder[idx] = s;
    }
  }

  const singlePromptOnly =
    uniqueOrder.length === 1 &&
    uniqueOrder[0].step_id === "main" &&
    normalizeStepType(uniqueOrder[0].step_type) === "llm";

  const steps: StepDefinition[] = uniqueOrder.map((rec, i) =>
    inferStepDefinitionFromTrace(
      rec,
      detail,
      i + 1 < uniqueOrder.length ? uniqueOrder[i + 1].step_id : null,
    ),
  );

  return {
    name: detail.run.workflow_name,
    description: "",
    model:
      getWorkflows().find((w) => w.name === detail.run.workflow_name)?.model ?? "",
    is_single_prompt: singlePromptOnly,
    max_tool_steps: 8,
    max_workflow_steps: 24,
    schedule: null,
    token_budget: null,
    input_schema: null,
    output_schema: null,
    steps,
    prompts: singlePromptOnly ? { main: "" } : {},
  };
}

/** Merge historical executed steps that may no longer exist in the current edited workflow definition. */
function mergeRunStepsIntoWorkflowDoc(
  baseDoc: EditableWorkflowDoc,
  detail: RunDetail,
): EditableWorkflowDoc {
  const sorted = [...detail.steps].sort((a, b) => a.step_index - b.step_index);
  if (sorted.length === 0) return baseDoc;

  if (baseDoc.is_single_prompt && sorted.every((s) => s.step_id === "main")) {
    return baseDoc;
  }

  const existingIds = new Set(baseDoc.steps.map((s) => s.id));
  const missing: StepDefinition[] = [];
  const seenMissing = new Set<string>();

  for (let i = 0; i < sorted.length; i += 1) {
    const rec = sorted[i];
    if (existingIds.has(rec.step_id) || seenMissing.has(rec.step_id)) continue;
    seenMissing.add(rec.step_id);
    const nextRec = sorted[i + 1];
    missing.push(inferStepDefinitionFromTrace(rec, detail, nextRec?.step_id ?? null));
  }

  if (missing.length === 0 && !baseDoc.is_single_prompt) {
    return baseDoc;
  }

  return {
    ...baseDoc,
    is_single_prompt: false,
    steps: [...baseDoc.steps, ...missing],
  };
}

export type RunRecoveryFailureInfo =
  | { kind: "replay_diverged"; stepId: string }
  | { kind: "interrupted_side_effect_unknown"; toolName: string };

/** Parse Phase 11 ADR-0015 recovery failure error prefixes into structured UI explanations. */
export function parseRunRecoveryFailure(error?: string | null): RunRecoveryFailureInfo | null {
  const trimmed = error?.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("replay_diverged:")) {
    const rest = trimmed.slice("replay_diverged:".length).trim();
    const match = /^Workflow diverged at\s+([^\s(:]+)/.exec(rest);
    return { kind: "replay_diverged", stepId: match?.[1] || "unknown" };
  }
  if (trimmed.startsWith("interrupted_side_effect_unknown:")) {
    const rest = trimmed.slice("interrupted_side_effect_unknown:".length).trim();
    const idx = rest.indexOf(" was running");
    let rawTool = idx > 0 ? rest.slice(0, idx).trim() : rest.split(/\s+/)[0] || "tool";
    if (rawTool.startsWith("tool=")) {
      rawTool = rawTool.slice("tool=".length);
    }
    const toolName = rawTool.replace(/^`+|`+$/g, "").trim() || "tool";
    return { kind: "interrupted_side_effect_unknown", toolName };
  }
  return null;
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
      <Collapsible
        open={expanded()}
        content={
          <View style={{ paddingHorizontal: 12, paddingBottom: 12, paddingTop: 4, gap: 8 }}>
            <Text style={{ fontSize: 12.5, color: colors.faint }}>
              {`${props.approval.workflow_name} · ${L(`step ${props.approval.step_id}`, `步骤 ${props.approval.step_id}`)}`}
            </Text>
            <If
              when={hasEditedArgsDiff(props.approval.arguments, props.approval.edited_args)}
              else={<CodeBlock text={formatJsonPretty(props.approval.arguments)} />}
            >
              <JsonDiffBlock
                oldValue={formatJsonPretty(props.approval.arguments)}
                newValue={formatJsonPretty(props.approval.edited_args)}
                language="json"
              />
            </If>
          </View>
        }
      >
        <DisclosureButton
          expanded={expanded()}
          testID={`resolved-approval-toggle-${props.approval.approval_id}`}
          accessibilityLabel={`${props.approval.tool_name} ${badgeLabel()}`}
          onPress={() => expanded.set(!expanded())}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
          style={{
            minHeight: 38,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 12,
            paddingVertical: 7,
            transitionProperty: "background-color",
            transitionDuration: duration.quick,
          }}
        >
          <>
            <Icon name="shield" size={14} tint={colors.muted} />
            <Badge size="sm" label={props.approval.tool_name} variant="neutral" />
            <Badge size="sm" label={badgeLabel()} variant={badgeVariant()} />
            {() => {
              if (!hasEditedArgsDiff(props.approval.arguments, props.approval.edited_args)) return null;
              const stats = computeDiffStats(
                formatJsonPretty(props.approval.arguments),
                formatJsonPretty(props.approval.edited_args),
              );
              if (stats.added === 0 && stats.deleted === 0) return null;
              return (
                <Badge
                  size="sm"
                  variant="info"
                  label={`+${stats.added} / -${stats.deleted}`}
                />
              );
            }}
            <Text style={{ flex: 1, fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
              {props.approval.status === "expired"
                ? L(
                    "No one responded before the deadline and the run ended.",
                    "超时未响应，本次运行已结束。",
                  )
                : L(
                    `Decided by ${localizeActor(props.approval.decided_by)}${props.approval.reason ? ` — ${props.approval.reason}` : ""}`,
                    `由 ${localizeActor(props.approval.decided_by)} 处理${props.approval.reason ? ` — ${props.approval.reason}` : ""}`,
                  )}
            </Text>
            <Icon name={expanded() ? "chevron-down" : "chevron"} size={14} tint={colors.faint} />
          </>
        </DisclosureButton>
      </Collapsible>
    </View>
  );
}

export interface RunExecutionViewProps {
  detail: RunDetail;
  /** Live streaming markdown text for this trace, if currently streaming. */
  streamingText?: string;
  /** Compact density for Studio Test Runner / Debug drawer vs full Run Detail page. */
  compact?: boolean;
  /** Render the inline status/metrics/actions header strip (defaults to `Boolean(props.compact)`). */
  showHeader?: boolean;
  /** Header title when `showHeader` is true (default: "Live run" / "实时运行"). */
  headerTitle?: string;
  /** Optional cancel handler rendered when status is `running` or `waiting_approval`. */
  onCancel?: () => void;
  cancelling?: boolean;
  cancelTestID?: string;
  /** Optional jump-to-full-detail handler (e.g. from Studio Test Runner). */
  onOpenDetail?: () => void;
  openDetailTestID?: string;
  /** Optional slot rendered after Result + Feedback (deprecated for new callers; preserved for compatibility). */
  middleSlot?: JSX.Element;
  /** Optional testID on the Final Output section wrapper. */
  outputSectionTestID?: string;
  /** Optional preloaded conversation turns (defaults to fetching from daemon when `conversation_key` is set). */
  conversationTurns?: import("../store/types").ConversationTurnView[];
  /** Optional handler when user opens a prior conversation turn's run detail. */
  onOpenTurnRun?: (traceId: string) => void;
  /** Optional preloaded feedback entries (defaults to live store state). */
  feedbackEntries?: FeedbackRecord[];
  /** Optional feedback submit override for standalone tests/harnesses. */
  onSubmitFeedback?: (rating: FeedbackRating, correction?: string) => Promise<void> | void;
  /** Optional workflow document override for standalone tests/callers. */
  workflowDoc?: EditableWorkflowDoc | null;
  /** Optional parsed workflow definition override. */
  workflowParsed?: ParsedWorkflow | null;
  /** Optional workflow summaries for child-run display title resolution. */
  workflows?: WorkflowSummary[];
  /** Optional handler when user opens a child workflow run from the call tree. */
  onOpenChildRun?: (traceId: string) => void;
  /** Optional fetcher override for lazy-loading child RunDetail when expanding call tree nodes. */
  fetchChildDetail?: (traceId: string) => Promise<RunDetail>;
  /** Optional handler for "Re-run with same input" actions on recovery failure callouts. */
  onRerun?: () => Promise<void> | void;
  /** Optional handler for "Evolve from Run" action on failed runs. */
  onEvolveRun?: (detail: RunDetail) => void;
  /** Optional handler for "Evolve" action on negative feedback entries. */
  onEvolveFeedback?: (entry: FeedbackRecord, detail: RunDetail) => void;
}

export function RunExecutionView(props: RunExecutionViewProps) {
  const fetchedWorkflows = signal<Record<string, WorkflowDetail | "missing">>({});
  const inFlightKeys = new Set<string>();
  const scheduledKeys = new Set<string>();
  const expandedOverrideByTrace = signal<Record<string, Record<string, boolean>>>({});

  const scheduleWorkflowFetch = (wsId: string, wfName: string) => {
    if (!wsId || !wfName || wfName.startsWith("job:")) return;
    const key = `${wsId}:${wfName}`;
    if (fetchedWorkflows()[key] !== undefined || inFlightKeys.has(key) || scheduledKeys.has(key)) {
      return;
    }
    scheduledKeys.add(key);
    queueMicrotask(() => {
      scheduledKeys.delete(key);
      if (fetchedWorkflows()[key] !== undefined || inFlightKeys.has(key)) return;
      inFlightKeys.add(key);
      void apiJson<{ workflow: WorkflowDetail }>(
        "GET",
        `/api/v1/workspaces/${encodeURIComponent(wsId)}/workflows/${encodeURIComponent(wfName)}`,
      )
        .then((res) => {
          fetchedWorkflows.update((prev) => ({ ...prev, [key]: res.workflow }));
        })
        .catch(() => {
          fetchedWorkflows.update((prev) => ({ ...prev, [key]: "missing" }));
        })
        .finally(() => {
          inFlightKeys.delete(key);
        });
    });
  };

  const resolvedParsed = (): ParsedWorkflow | null => {
    if (props.workflowParsed) return props.workflowParsed;
    const run = props.detail.run;
    const activeDetail = getWorkflowDetail();
    if (activeDetail?.name === run.workflow_name && activeDetail.parsed) {
      return activeDetail.parsed;
    }
    const key = `${run.workspace_id}:${run.workflow_name}`;
    const cached = fetchedWorkflows()[key];
    if (cached && cached !== "missing" && cached.parsed) {
      return cached.parsed;
    }
    return null;
  };

  let prevParsedRef: ParsedWorkflow | null = null;
  let prevRawRef: string | undefined;
  let prevConvertedDoc: EditableWorkflowDoc | null = null;
  const convertParsedCached = (
    parsed: ParsedWorkflow,
    rawMarkdown?: string,
  ): EditableWorkflowDoc => {
    if (parsed === prevParsedRef && rawMarkdown === prevRawRef && prevConvertedDoc) {
      return prevConvertedDoc;
    }
    prevParsedRef = parsed;
    prevRawRef = rawMarkdown;
    prevConvertedDoc = parsedToEditableDoc(parsed, rawMarkdown);
    return prevConvertedDoc;
  };

  const baseDoc = computed<EditableWorkflowDoc | null>(() => {
    if (props.workflowDoc) return props.workflowDoc;
    if (props.workflowParsed) {
      return convertParsedCached(props.workflowParsed);
    }
    const run = props.detail.run;
    const activeDetail = getWorkflowDetail();
    if (activeDetail?.name === run.workflow_name && activeDetail.parsed) {
      return convertParsedCached(activeDetail.parsed, activeDetail.raw_markdown);
    }
    const key = `${run.workspace_id}:${run.workflow_name}`;
    const cached = fetchedWorkflows()[key];
    if (cached && cached !== "missing" && cached.parsed) {
      return convertParsedCached(cached.parsed, cached.raw_markdown);
    }
    if (!props.compact) {
      scheduleWorkflowFetch(run.workspace_id, run.workflow_name);
    }
    return null;
  });

  const resolvedDoc = computed<EditableWorkflowDoc>(() => {
    const base = baseDoc();
    if (base) {
      return mergeRunStepsIntoWorkflowDoc(base, props.detail);
    }
    return buildFallbackWorkflowDoc(props.detail);
  });

  const resolvedWorkflows = () => props.workflows ?? getWorkflows();

  const expandedStepIds = computed<string[]>(() => {
    const traceId = props.detail.run.trace_id;
    const overrides = expandedOverrideByTrace()[traceId] ?? {};
    const defaults = new Set<string>();
    for (const s of props.detail.steps) {
      if (stepHasSqlOrError(s)) {
        defaults.add(s.step_id);
      }
    }
    const doc = resolvedDoc();
    if (doc.is_single_prompt && props.detail.steps.some(stepHasSqlOrError)) {
      defaults.add("main");
    }

    const active = new Set<string>(defaults);
    for (const [id, val] of Object.entries(overrides)) {
      if (val) active.add(id);
      else active.delete(id);
    }
    return [...active];
  });

  const toggleExpandStep = (stepId: string) => {
    const traceId = props.detail.run.trace_id;
    const currentlyOpen = expandedStepIds().includes(stepId);
    expandedOverrideByTrace.update((prev) => ({
      ...prev,
      [traceId]: {
        ...(prev[traceId] ?? {}),
        [stepId]: !currentlyOpen,
      },
    }));
  };

  const showHeader = () =>
    props.showHeader !== undefined ? props.showHeader : Boolean(props.compact);

  const isActive = () => {
    const st = props.detail.run.status;
    return (
      st === "queued" ||
      st === "running" ||
      st === "waiting_approval" ||
      st === "waiting_input"
    );
  };

  const pendingApprovals = () =>
    props.detail.approvals
      .filter((a) => a.status === "pending")
      .map((a) =>
        a.definition_changed !== undefined
          ? a
          : { ...a, definition_changed: Boolean(props.detail.definition_changed) },
      );

  const pendingHumanInputs = () => {
    const byId = new Map<string, import("../store/types").HumanInputRequestRecord>();
    for (const h of props.detail.pending_human_inputs ?? []) {
      byId.set(
        h.request_id,
        h.definition_changed !== undefined
          ? h
          : { ...h, definition_changed: Boolean(props.detail.definition_changed) },
      );
    }
    for (const h of getPendingHumanInputs()) {
      if (h.trace_id === props.detail.run.trace_id && !byId.has(h.request_id)) {
        byId.set(
          h.request_id,
          h.definition_changed !== undefined
            ? h
            : { ...h, definition_changed: Boolean(props.detail.definition_changed) },
        );
      }
    }
    return Array.from(byId.values());
  };

  const recoveryFailure = () => parseRunRecoveryFailure(props.detail.run.error);
  const rerunningRecovery = signal(false);

  const triggerRerun = async (confirmSideEffectTool?: string) => {
    if (rerunningRecovery()) return;
    if (confirmSideEffectTool) {
      const confirmed = await confirmDestructiveAction({
        title: L(`Run ${confirmSideEffectTool} again?`, `可能重复执行 ${confirmSideEffectTool}？`),
        description: L(
          `${confirmSideEffectTool} was running when the engine stopped; it may already have taken effect. Check the target system before running it again.`,
          `引擎中断时 ${confirmSideEffectTool} 正在执行，可能已经生效。请先到目标系统核实后再重新运行。`,
        ),
        confirmLabel: L("Re-run", "重新运行"),
      });
      if (!confirmed) return;
    }
    rerunningRecovery.set(true);
    try {
      if (props.onRerun) {
        await props.onRerun();
      } else {
        const r = props.detail.run;
        await startWorkflowRun({
          workspaceId: r.workspace_id,
          workflowName: r.workflow_name,
          input: (r.input_json as Record<string, unknown>) ?? {},
          origin: { kind: "manual" },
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
      rerunningRecovery.set(false);
    }
  };

  const resolvedApprovals = () =>
    props.detail.approvals.filter((a) => a.status !== "pending");

  const effectiveOutput = () => {
    const d = props.detail;
    const stream = props.streamingText ?? "";
    if (d.run.status === "running" && stream) return stream;
    if (d.run.final_output) return d.run.final_output;
    if (d.run.status !== "waiting_approval" && d.run.status !== "waiting_input" && stream) {
      return stream;
    }
    if (d.run.error) return `> **${L("Error", "错误")}:** ${d.run.error}`;
    if (d.run.status === "cancelled") {
      return L("_Run was cancelled._", "_运行已中止。_");
    }
    if (d.run.status === "waiting_input") {
      return L("_Paused for human input above._", "_已暂停，请先完成上方的人工输入。_");
    }
    if (d.run.status === "queued") {
      return L(
        "_Queued behind an active run on this conversation key…_",
        "_正在同对话键队列中排队，等待上一轮运行完成…_",
      );
    }
    return d.run.status === "waiting_approval"
      ? L("_Paused for tool approval above._", "_已暂停，请先处理上方的工具审批。_")
      : L("_Running workflow steps…_", "_正在执行工作流步骤…_");
  };

  /** Always keep pending approval/input cards unobstructed; place Final Output & Feedback above Execution once output/error/completion arrives. */
  const showOutputAboveSteps = () => {
    const d = props.detail;
    if (d.run.status === "waiting_approval" || d.run.status === "waiting_input") return false;
    return (
      !isActive() ||
      Boolean(d.run.final_output) ||
      Boolean(d.run.error) ||
      Boolean(props.streamingText)
    );
  };

  const metrics = computed(() => computeEffectiveRunMetrics(props.detail));
  const handleOpenChild = (tid: string) => {
    if (props.onOpenChildRun) {
      props.onOpenChildRun(tid);
      return;
    }
    void openRunDetail(tid);
  };

  return (
    <View style={{ gap: props.compact ? 12 : 20 }}>
      {/* Optional inline header/status strip (used in Studio Test Runner / Debug drawer) */}
      <If when={showHeader()}>
        <View style={{ gap: 6 }}>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 6,
              flexWrap: "wrap",
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Indicator status={runStatusIndicator(props.detail.run.status)} />
              <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>
                {props.headerTitle ?? L("Live run", "实时运行")}
              </Text>
              <Badge
                size={props.compact ? "sm" : undefined}
                label={runStatusLabel(props.detail.run.status)}
                variant={runStatusBadgeVariant(props.detail.run.status)}
              />
              <RunActorBadge actor={props.detail.run.actor} />
              <If when={Boolean(props.detail.run.conversation_key)}>
                <View testID="run-conversation-key-badge">
                  <Badge
                    size={props.compact ? "sm" : undefined}
                    variant="neutral"
                    label={props.detail.run.conversation_key!}
                  />
                </View>
              </If>
            </View>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <If when={isActive() && Boolean(props.onCancel)}>
                <Button
                  size="sm"
                  variant="danger"
                  icon="cancel"
                  label={L("Cancel", "中止运行")}
                  loading={props.cancelling}
                  testID={props.cancelTestID}
                  onPress={() => props.onCancel?.()}
                />
              </If>
              <If when={Boolean(props.onOpenDetail)}>
                <Button
                  size="sm"
                  variant="ghost"
                  icon="activity"
                  label={L("Full detail", "查看完整详情")}
                  testID={props.openDetailTestID}
                  onPress={() => props.onOpenDetail?.()}
                />
              </If>
            </View>
          </View>

          <If when={metrics().latencyMs > 0 || metrics().totalTokens > 0}>
            <Text style={{ fontSize: 11.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
              {[
                metrics().latencyMs > 0
                  ? L(
                      `took ${formatDuration(metrics().latencyMs)}`,
                      `耗时 ${formatDuration(metrics().latencyMs)}`,
                    )
                  : null,
                ...(metrics().totalTokens > 0
                  ? formatTokenUsageParts({
                      total_tokens: metrics().totalTokens,
                      prompt_tokens: metrics().promptTokens,
                      completion_tokens: metrics().completionTokens,
                      cached_prompt_tokens: metrics().cachedPromptTokens,
                      reasoning_tokens: metrics().reasoningTokens,
                      estimated: metrics().estimated,
                    })
                  : []),
              ]
                .filter(Boolean)
                .join(" · ")}
            </Text>
          </If>
        </View>
      </If>

      {/* Pending Human Inputs */}
      <If when={pendingHumanInputs().length > 0}>
        <View style={{ gap: props.compact ? 8 : 12 }}>
          <Each of={pendingHumanInputs()} key={(h) => h.request_id}>
            {(req) => <HumanInputCard request={req()} />}
          </Each>
        </View>
      </If>

      {/* Pending Approvals (always expanded at top) */}
      <If when={pendingApprovals().length > 0}>
        <View style={{ gap: props.compact ? 8 : 12 }}>
          <Each of={pendingApprovals()} key={(a) => a.approval_id}>
            {(apr) => <ApprovalCard approval={apr()} />}
          </Each>
        </View>
      </If>

      {/* Resolved Approvals (collapsed 1-line summary by default) */}
      <If when={resolvedApprovals().length > 0}>
        <View style={{ gap: 8 }}>
          <Each of={resolvedApprovals()} key={(a) => a.approval_id}>
            {(apr) => <ResolvedApprovalSummary approval={apr()} />}
          </Each>
        </View>
      </If>

      {/* Structured recovery failure explanations (replay_diverged & interrupted_side_effect_unknown) */}
      <If when={recoveryFailure()?.kind === "replay_diverged"}>
        <View
          testID="run-replay-diverged-callout"
          style={{
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: alpha(colors.danger, 0.35),
            backgroundColor: tints.danger,
            padding: 14,
            gap: 10,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
            <View style={{ paddingTop: 2 }}>
              <Icon name="alert" size={16} tint={colors.danger} />
            </View>
            <Text style={{ flex: 1, fontSize: 13.5, lineHeight: 20, color: colors.text }}>
              {L(
                `The workflow changed while paused and can't continue from where it stopped (at ${(recoveryFailure() as Extract<RunRecoveryFailureInfo, { kind: "replay_diverged" }>).stepId}).`,
                `暂停期间工作流被修改，无法从中断处继续（位置：${(recoveryFailure() as Extract<RunRecoveryFailureInfo, { kind: "replay_diverged" }>).stepId}）。`,
              )}
            </Text>
          </View>
          <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
            <Button
              variant="primary"
              size="sm"
              icon="refresh"
              label={L("Re-run with same input", "用相同输入重新运行")}
              loading={rerunningRecovery()}
              testID="run-replay-diverged-rerun-btn"
              onPress={() => void triggerRerun()}
            />
          </View>
        </View>
      </If>

      <If when={recoveryFailure()?.kind === "interrupted_side_effect_unknown"}>
        <View
          testID="run-side-effect-unknown-callout"
          style={{
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: alpha(colors.danger, 0.35),
            backgroundColor: tints.danger,
            padding: 14,
            gap: 10,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
            <View style={{ paddingTop: 2 }}>
              <Icon name="shield" size={16} tint={colors.danger} />
            </View>
            <Text style={{ flex: 1, fontSize: 13.5, lineHeight: 20, color: colors.text }}>
              {L(
                `${(recoveryFailure() as Extract<RunRecoveryFailureInfo, { kind: "interrupted_side_effect_unknown" }>).toolName} was running when the engine stopped; it may or may not have taken effect. Check the target system first.`,
                `引擎中断时 ${(recoveryFailure() as Extract<RunRecoveryFailureInfo, { kind: "interrupted_side_effect_unknown" }>).toolName} 正在执行，无法确定是否已经生效。请先到目标系统核实。`,
              )}
            </Text>
          </View>
          <View style={{ flexDirection: "row", justifyContent: "flex-end" }}>
            <Button
              variant="primary"
              size="sm"
              icon="refresh"
              label={L("Re-run with same input…", "用相同输入重新运行…")}
              loading={rerunningRecovery()}
              testID="run-side-effect-rerun-btn"
              onPress={() =>
                void triggerRerun(
                  (
                    recoveryFailure() as Extract<
                      RunRecoveryFailureInfo,
                      { kind: "interrupted_side_effect_unknown" }
                    >
                  ).toolName,
                )
              }
            />
          </View>
        </View>
      </If>

      {/* SQL policy violation callout at run level only if no step/tool call already displays it */}
      <If
        when={
          Boolean(parseSqlRejectedError(props.detail.run.error)) &&
          !props.detail.steps.some(
            (s) =>
              Boolean(parseSqlRejectedError(s.error)) ||
              s.tool_calls.some((tc) => Boolean(parseSqlRejectedError(tc.output_summary))),
          )
        }
      >
        <SqlRejectedCallout
          rejected={parseSqlRejectedError(props.detail.run.error)!}
          testID="run-sql-rejected-callout"
        />
      </If>

      {/* Failed Run -> Evolve from Run action */}
      <If
        when={
          props.detail.run.status === "failed" &&
          !props.detail.run.workflow_name.startsWith("job:") &&
          props.detail.run.workflow_name !== "builtin.evolve_workflow"
        }
      >
        <View
          testID="run-exec-failed-evolve-bar"
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: 10,
            paddingHorizontal: 14,
            paddingVertical: 10,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: alpha(colors.warn, 0.35),
            backgroundColor: tints.warn,
          }}
        >
          <View style={{ flex: 1, minWidth: 200, gap: 2 }}>
            <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
              {L("This run failed", "本次运行失败")}
            </Text>
            <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
              {props.detail.run.error?.trim() ||
                L(
                  "Generate an isolated Candidate to fix the failure using this run as seed.",
                  "可基于本次运行记录，在隔离候选中自动生成修复方案并校验。",
                )}
            </Text>
          </View>
          <Button
            size="sm"
            variant="primary"
            icon="sparkles"
            label={L("Evolve from Run", "基于此运行优化")}
            testID="run-exec-evolve-btn"
            onPress={() => {
              const d = props.detail;
              if (props.onEvolveRun) {
                props.onEvolveRun(d);
                return;
              }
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
                requirement: d.run.error?.trim()
                  ? L(
                      `Fix run failure: ${d.run.error.trim()}`,
                      `修复运行失败问题：${d.run.error.trim()}`,
                    )
                  : "",
              });
            }}
          />
        </View>
      </If>

      {/* Result-First Output ABOVE Execution when completed or output/error/stream is present */}
      <If when={showOutputAboveSteps()}>
        <View testID={props.outputSectionTestID} style={{ gap: props.compact ? 6 : 0 }}>
          <If
            when={!props.compact}
            else={
              <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                {L("Final output", "最终输出")}
              </Text>
            }
          >
            <SectionLabel title={L("Final Output", "最终输出")} />
          </If>
          <MarkdownView
            markdown={effectiveOutput()}
            streaming={props.detail.run.status === "running"}
          />
          <RunCitationChips
            markdown={effectiveOutput()}
            steps={props.detail.steps}
            testIdPrefix="run-citation"
          />
        </View>
      </If>

      {/* Expandable prior turns whenever run belongs to a multi-turn Conversation (including queued runs) */}
      <If when={Boolean(props.detail.run.conversation_key)}>
        <ConversationTurnsAccordion
          workspaceId={props.detail.run.workspace_id}
          workflowName={props.detail.run.workflow_name}
          conversationKey={props.detail.run.conversation_key!}
          conversationOwner={props.detail.run.conversation_owner}
          currentTraceId={props.detail.run.trace_id}
          turns={props.conversationTurns}
          compact={props.compact}
          onOpenTurnRun={props.onOpenTurnRun}
        />
      </If>

      {/* Feedback immediately below Output (ABOVE Execution!) on terminal non-eval runs */}
      <If
        when={
          showOutputAboveSteps() &&
          isTerminalRunStatus(props.detail.run.status) &&
          props.detail.run.origin?.kind !== "eval"
        }
      >
        <RunFeedbackSection
          traceId={props.detail.run.trace_id}
          workspaceId={props.detail.run.workspace_id}
          workflowName={props.detail.run.workflow_name}
          actor={props.detail.run.actor ?? undefined}
          compact={props.compact}
          entries={props.feedbackEntries}
          onSubmitFeedback={props.onSubmitFeedback}
          onEvolveFeedback={
            props.onEvolveFeedback
              ? (entry) => props.onEvolveFeedback!(entry, props.detail)
              : undefined
          }
        />
      </If>

      {/* Optional middle slot (kept only for backward compatibility with external callers) */}
      {props.middleSlot}

      {/* Execution Flow (read-only WorkflowFlowCanvas in full Run Detail; compact StepTimeline in Studio Debug) */}
      <If
        when={!props.compact}
        else={
          <If when={props.detail.steps.length > 0}>
            <View testID="run-execution-flow" style={{ gap: 6 }}>
              <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                {L("Steps", "执行步骤")}
              </Text>
              <StepTimeline
                compact
                steps={props.detail.steps}
                stepDefinitions={resolvedDoc().steps}
                childRuns={props.detail.child_runs}
                parentTraceId={props.detail.run.trace_id}
                workflows={resolvedWorkflows()}
                onOpenChildRun={handleOpenChild}
                fetchChildDetail={props.fetchChildDetail}
              />
            </View>
          </If>
        }
      >
        <View testID="run-execution-flow" style={{ gap: 4 }}>
          <SectionLabel title={L("Execution", "执行流程")} />
          <View
            style={{
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: colors.surface,
              overflow: "hidden",
            }}
          >
            <WorkflowFlowCanvas
              doc={resolvedDoc()}
              parsed={resolvedParsed()}
              workflows={resolvedWorkflows()}
              readOnly
              liveRunDetail={props.detail}
              expandedStepIds={expandedStepIds()}
              onToggleExpandStep={toggleExpandStep}
              renderExpandedStepDetail={(_stepId, getExecRecord, getChildRuns) => (
                <View
                  style={{
                    paddingHorizontal: 12,
                    paddingVertical: 10,
                    borderTopWidth: 1,
                    borderTopColor: cardEdge(),
                    backgroundColor: colors.inset,
                  }}
                >
                  <ExpandedStepTraceBody
                    step={getExecRecord()}
                    allSteps={props.detail.steps}
                    childRuns={getChildRuns()}
                    parentTraceId={props.detail.run.trace_id}
                    workflows={resolvedWorkflows()}
                    onOpenChildRun={handleOpenChild}
                    fetchChildDetail={props.fetchChildDetail}
                  />
                </View>
              )}
            />
          </View>
        </View>
      </If>

      {/* Live/Waiting status output below Execution when waiting for approval/input or still starting */}
      <If when={!showOutputAboveSteps()}>
        <View style={{ gap: props.compact ? 4 : 0 }}>
          <If when={!props.compact}>
            <SectionLabel title={L("Output", "输出")} />
          </If>
          <MarkdownView
            markdown={effectiveOutput()}
            streaming={props.detail.run.status === "running"}
          />
          <RunCitationChips
            markdown={effectiveOutput()}
            steps={props.detail.steps}
            testIdPrefix="run-citation"
          />
        </View>
      </If>
    </View>
  );
}
