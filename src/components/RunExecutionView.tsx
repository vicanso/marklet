import { computed, type JSX, signal, Text, View } from "nsh";
import { L, localizeActor } from "../lib/i18n";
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
import {
  computeEffectiveRunMetrics,
  type EffectiveRunMetrics,
  parseRunRecoveryFailure,
  type RunRecoveryFailureInfo,
} from "../store/projections/runObserver";
import type { ApprovalRequestRecord, ParsedWorkflow } from "../store/types";
import { useWorkbenchStore } from "../store/workbenchStore";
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
  Spinner,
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
  stepHasSqlOrError,
  StepTimeline,
} from "./StepTimeline";
import { WorkflowFlowCanvas } from "./workflow-flow";

export {
  computeEffectiveRunMetrics,
  parseRunRecoveryFailure,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
  type EffectiveRunMetrics,
  type RunRecoveryFailureInfo,
};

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
  traceId: string | null;
  /** Compact density for Studio Test Runner / Debug drawer vs full Run Detail page. */
  compact?: boolean;
  /** Render the inline status/metrics/actions header strip (defaults to `Boolean(props.compact)`). */
  showHeader?: boolean;
  /** Header title when `showHeader` is true (default: "Live run" / "实时运行"). */
  headerTitle?: string;
  /** Optional cancel handler rendered when status is `running` or waiting on a gate. */
  onCancel?: () => void;
  cancelling?: boolean;
  cancelTestID?: string;
  /** Optional jump-to-full-detail handler (e.g. from Studio Test Runner). */
  onOpenDetail?: () => void;
  openDetailTestID?: string;
  /** Optional middle slot between Feedback and Execution Flow. */
  middleSlot?: JSX.Element;
  /** Optional testID on the Final Output section wrapper. */
  outputSectionTestID?: string;
  /** Optional handler for "Re-run with same input" actions on recovery failure callouts. */
  onRerun?: () => Promise<void> | void;
}

/**
 * Shared Run Detail body rendered on `SessionsPage` and inside `WorkflowRunAndTestsPane`.
 * Drives all live streaming, waits, metrics, workflow graph, prior turns, and feedback
 * directly through `store.runs.observe(...)`.
 */
export function RunExecutionView(props: RunExecutionViewProps) {
  const store = useWorkbenchStore();
  const run = store.runs.observe(() => props.traceId, {
    hydrateFlowDoc: () => !props.compact,
  });

  const expandedOverrideByTrace = signal<Record<string, Record<string, boolean>>>({});
  const rerunningRecovery = signal(false);

  const showHeader = () =>
    props.showHeader !== undefined ? props.showHeader : Boolean(props.compact);

  const resolvedParsed = computed<ParsedWorkflow | null>(() => {
    const det = run.detail();
    const active = store.workflows.selectedWorkflow();
    if (!det || !active || active.name !== det.run.workflow_name) return null;
    return active.parsed ?? null;
  });

  const expandedStepIds = computed<string[]>(() => {
    const det = run.detail();
    const doc = run.flowDoc();
    if (!det || !doc) return [];
    const overrides = expandedOverrideByTrace()[det.run.trace_id] ?? {};
    const defaults = new Set<string>();
    for (const s of det.steps) {
      if (stepHasSqlOrError(s)) {
        defaults.add(s.step_id);
      }
    }
    if (doc.is_single_prompt && det.steps.some(stepHasSqlOrError)) {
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
    const det = run.detail();
    if (!det) return;
    const currentlyOpen = expandedStepIds().includes(stepId);
    expandedOverrideByTrace.update((prev) => ({
      ...prev,
      [det.run.trace_id]: {
        ...(prev[det.run.trace_id] ?? {}),
        [stepId]: !currentlyOpen,
      },
    }));
  };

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
        await run.rerun();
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

  return (
    <If
      when={Boolean(run.detail())}
      else={
        <If when={run.loading()}>
          <View style={{ padding: props.compact ? 12 : 24, alignItems: "center" }}>
            <Spinner size={16} tint={colors.muted} />
          </View>
        </If>
      }
    >
      {() => {
        const d = () => run.detail()!;
        const metrics = () => run.effectiveMetrics()!;
        const doc = () => run.flowDoc()!;
        const recovery = () => run.recoveryFailure();
        return (
          <View style={{ gap: props.compact ? 12 : 20 }}>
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
                    <Indicator status={runStatusIndicator(d().run.status)} />
                    <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>
                      {props.headerTitle ?? L("Live run", "实时运行")}
                    </Text>
                    <Badge
                      size={props.compact ? "sm" : undefined}
                      label={runStatusLabel(d().run.status)}
                      variant={runStatusBadgeVariant(d().run.status)}
                    />
                    <RunActorBadge actor={d().run.actor} />
                    <If when={Boolean(d().run.conversation_key)}>
                      <View testID="run-conversation-key-badge">
                        <Badge
                          size={props.compact ? "sm" : undefined}
                          variant="neutral"
                          label={d().run.conversation_key!}
                        />
                      </View>
                    </If>
                  </View>

                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <If when={run.isActive() && Boolean(props.onCancel)}>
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
            <If when={run.pendingHumanInputs().length > 0}>
              <View style={{ gap: props.compact ? 8 : 12 }}>
                <Each of={run.pendingHumanInputs()} key={(h) => h.request_id}>
                  {(req) => <HumanInputCard request={req()} />}
                </Each>
              </View>
            </If>

            {/* Pending Approvals */}
            <If when={run.pendingApprovals().length > 0}>
              <View style={{ gap: props.compact ? 8 : 12 }}>
                <Each of={run.pendingApprovals()} key={(a) => a.approval_id}>
                  {(apr) => <ApprovalCard approval={apr()} />}
                </Each>
              </View>
            </If>

            {/* Resolved Approvals */}
            <If when={run.resolvedApprovals().length > 0}>
              <View style={{ gap: 8 }}>
                <Each of={run.resolvedApprovals()} key={(a) => a.approval_id}>
                  {(apr) => <ResolvedApprovalSummary approval={apr()} />}
                </Each>
              </View>
            </If>

            {/* Recovery Failure Callouts */}
            <If when={recovery()?.kind === "replay_diverged"}>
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
                      `The workflow changed while paused and can't continue from where it stopped (at ${(recovery() as Extract<RunRecoveryFailureInfo, { kind: "replay_diverged" }>).stepId}).`,
                      `暂停期间工作流被修改，无法从中断处继续（位置：${(recovery() as Extract<RunRecoveryFailureInfo, { kind: "replay_diverged" }>).stepId}）。`,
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

            <If when={recovery()?.kind === "interrupted_side_effect_unknown"}>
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
                      `${(recovery() as Extract<RunRecoveryFailureInfo, { kind: "interrupted_side_effect_unknown" }>).toolName} was running when the engine stopped; it may or may not have taken effect. Check the target system first.`,
                      `引擎中断时 ${(recovery() as Extract<RunRecoveryFailureInfo, { kind: "interrupted_side_effect_unknown" }>).toolName} 正在执行，无法确定是否已经生效。请先到目标系统核实。`,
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
                          recovery() as Extract<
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

            {/* SQL policy violation callout at run level only if no step/tool call displays it */}
            <If
              when={
                Boolean(parseSqlRejectedError(d().run.error)) &&
                !d().steps.some(
                  (s) =>
                    Boolean(parseSqlRejectedError(s.error)) ||
                    s.tool_calls.some((tc) => Boolean(parseSqlRejectedError(tc.output_summary))),
                )
              }
            >
              <SqlRejectedCallout
                rejected={parseSqlRejectedError(d().run.error)!}
                testID="run-sql-rejected-callout"
              />
            </If>

            {/* Failed Run -> Evolve from Run action */}
            <If
              when={
                d().run.status === "failed" &&
                !d().run.workflow_name.startsWith("job:") &&
                !d().run.workflow_name.startsWith("builtin.")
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
                    {d().run.error?.trim() ||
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
                    const detail = d();
                    const sampleObj =
                      detail.run.input_json &&
                      typeof detail.run.input_json === "object" &&
                      !Array.isArray(detail.run.input_json)
                        ? (detail.run.input_json as Record<string, unknown>)
                        : undefined;
                    store.evolution.openEvolveDialog({
                      workspaceId: detail.run.workspace_id,
                      workflowName: detail.run.workflow_name,
                      seedRunId: detail.run.trace_id,
                      sampleInput: sampleObj,
                      requirement: detail.run.error?.trim()
                        ? L(
                            `Fix run failure: ${detail.run.error.trim()}`,
                            `修复运行失败问题：${detail.run.error.trim()}`,
                          )
                        : "",
                    });
                  }}
                />
              </View>
            </If>

            {/* Result-First Output ABOVE Execution */}
            <If when={run.showOutputAboveSteps()}>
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
                  markdown={run.effectiveOutput()}
                  streaming={d().run.status === "running"}
                />
                <RunCitationChips
                  markdown={run.effectiveOutput()}
                  steps={d().steps}
                  testIdPrefix="run-citation"
                />
              </View>
            </If>

            {/* Expandable prior turns for multi-turn Conversations */}
            <If when={Boolean(d().run.conversation_key)}>
              <ConversationTurnsAccordion
                workspaceId={d().run.workspace_id}
                workflowName={d().run.workflow_name}
                conversationKey={d().run.conversation_key!}
                conversationOwner={d().run.conversation_owner}
                currentTraceId={d().run.trace_id}
                turns={run.priorTurns()}
                compact={props.compact}
                onOpenTurnRun={(tid) => void store.shell.openRunDetail(tid)}
              />
            </If>

            {/* Feedback immediately below Output on terminal non-eval runs */}
            <If
              when={
                run.showOutputAboveSteps() &&
                isTerminalRunStatus(d().run.status) &&
                d().run.origin?.kind !== "eval"
              }
            >
              <RunFeedbackSection
                traceId={d().run.trace_id}
                workspaceId={d().run.workspace_id}
                workflowName={d().run.workflow_name}
                actor={d().run.actor ?? undefined}
                compact={props.compact}
              />
            </If>

            {props.middleSlot}

            {/* Execution Flow */}
            <If
              when={!props.compact}
              else={
                <If when={d().steps.length > 0}>
                  <View testID="run-execution-flow" style={{ gap: 6 }}>
                    <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                      {L("Steps", "执行步骤")}
                    </Text>
                    <StepTimeline
                      compact
                      steps={d().steps}
                      stepDefinitions={doc().steps}
                      childRuns={d().child_runs}
                      parentTraceId={d().run.trace_id}
                      workflows={store.workflows.items()}
                      onOpenChildRun={(tid) => void store.shell.openRunDetail(tid)}
                      fetchChildDetail={(cid) => run.loadChildDetail(cid)}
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
                    doc={doc()}
                    parsed={resolvedParsed()}
                    workflows={store.workflows.items()}
                    readOnly
                    liveRunDetail={d()}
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
                          allSteps={d().steps}
                          childRuns={getChildRuns()}
                          parentTraceId={d().run.trace_id}
                          workflows={store.workflows.items()}
                          onOpenChildRun={(tid) => void store.shell.openRunDetail(tid)}
                          fetchChildDetail={(cid) => run.loadChildDetail(cid)}
                        />
                      </View>
                    )}
                  />
                </View>
              </View>
            </If>

            {/* Live/Waiting status output below Execution */}
            <If when={!run.showOutputAboveSteps()}>
              <View style={{ gap: props.compact ? 4 : 0 }}>
                <If when={!props.compact}>
                  <SectionLabel title={L("Output", "输出")} />
                </If>
                <MarkdownView
                  markdown={run.effectiveOutput()}
                  streaming={d().run.status === "running"}
                />
                <RunCitationChips
                  markdown={run.effectiveOutput()}
                  steps={d().steps}
                  testIdPrefix="run-citation"
                />
              </View>
            </If>
          </View>
        );
      }}
    </If>
  );
}
