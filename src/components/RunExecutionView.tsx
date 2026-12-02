import { type JSX, signal, Text, View } from "nsh";
import { L, localizeActor } from "../lib/i18n";
import { formatDuration } from "../lib/time";
import { formatTokenCount } from "../lib/workflowI18n";
import type { ApprovalRequestRecord, RunDetail, RunStatus } from "../store/types";
import {
  alpha,
  Badge,
  type BadgeVariant,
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
  MarkdownView,
  SectionLabel,
} from "../ui";
import { getPendingHumanInputs } from "../store/appStore";
import { ApprovalCard } from "./ApprovalCard";
import { HumanInputCard } from "./HumanInputCard";
import { StepTimeline } from "./StepTimeline";

export function runStatusIndicator(status: RunStatus): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "waiting_approval":
    case "waiting_input":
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

export function runStatusBadgeVariant(status: RunStatus): BadgeVariant {
  switch (status) {
    case "waiting_approval":
    case "waiting_input":
      return "warn";
    case "running":
      return "info";
    case "failed":
    case "rejected":
      return "danger";
    case "cancelled":
    case "completed":
    default:
      return "neutral";
  }
}

export function runStatusLabel(status: RunStatus): string {
  switch (status) {
    case "running":
      return L("Running", "运行中");
    case "waiting_approval":
      return L("Waiting for approval", "等待审批");
    case "waiting_input":
      return L("Waiting for input", "等待输入");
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

/** Aggregate latency and total tokens from completed steps when run-level totals are not finalized yet. */
export function computeEffectiveRunMetrics(detail: RunDetail): {
  latencyMs: number;
  totalTokens: number;
} {
  let latencyMs = detail.run.latency_ms;
  if (latencyMs <= 0) {
    const stepSum = detail.steps.reduce((acc, s) => acc + (s.latency_ms ?? 0), 0);
    if (stepSum > 0) {
      latencyMs = stepSum;
    } else if (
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

  let totalTokens = detail.run.total_tokens.total_tokens;
  if (totalTokens <= 0) {
    totalTokens = detail.steps.reduce((acc, s) => acc + (s.token_usage?.total_tokens ?? 0), 0);
  }

  return { latencyMs, totalTokens };
}

function formatApprovalArgs(args: unknown): string {
  try {
    return JSON.stringify(args, null, 2);
  } catch {
    return String(args);
  }
}

/** Compact 1-line expandable summary for already-resolved tool approval requests. */
export function ResolvedApprovalSummary(props: { approval: ApprovalRequestRecord }) {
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
            <CodeBlock text={formatApprovalArgs(props.approval.arguments)} />
          </View>
        }
      >
        <DisclosureButton
          expanded={expanded()}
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
        </DisclosureButton>
      </Collapsible>
    </View>
  );
}

export interface RunExecutionViewProps {
  detail: RunDetail;
  /** Live streaming markdown text for this trace, if currently streaming. */
  streamingText?: string;
  /** Compact density for Studio Test Runner drawer vs full Run Detail page. */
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
  /** Optional slot rendered between Final Output (when placed above steps) and StepTimeline (e.g. Run Input table). */
  middleSlot?: JSX.Element;
  /** Optional testID on the Final Output section wrapper. */
  outputSectionTestID?: string;
}

export function RunExecutionView(props: RunExecutionViewProps) {
  const showHeader = () =>
    props.showHeader !== undefined ? props.showHeader : Boolean(props.compact);

  const isActive = () => {
    const st = props.detail.run.status;
    return st === "running" || st === "waiting_approval" || st === "waiting_input";
  };

  const pendingApprovals = () =>
    props.detail.approvals.filter((a) => a.status === "pending");

  const pendingHumanInputs = () =>
    getPendingHumanInputs().filter((h) => h.trace_id === props.detail.run.trace_id);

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
    return d.run.status === "waiting_approval"
      ? L("_Paused for tool approval above._", "_已暂停，请先处理上方的工具审批。_")
      : L("_Running workflow steps…_", "_正在执行工作流步骤…_");
  };

  /** Always keep pending approval/input cards unobstructed; place Final Output above Steps once output/error/completion arrives. */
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

  const metrics = () => computeEffectiveRunMetrics(props.detail);

  return (
    <View style={{ gap: props.compact ? 12 : 20 }}>
      {/* Optional inline header/status strip (used in Studio Test Runner) */}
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
                metrics().totalTokens > 0
                  ? `${props.detail.run.total_tokens.estimated ? "~" : ""}${formatTokenCount(metrics().totalTokens)} tok`
                  : null,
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

      {/* Final Output ABOVE Steps when completed or output/error/stream is present (never while waiting_approval) */}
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
        </View>
      </If>

      {/* Optional middle slot (e.g. Run Input key/value table on SessionsPage) */}
      {props.middleSlot}

      {/* Step Execution Timeline */}
      <If when={!props.compact || props.detail.steps.length > 0}>
        <View style={{ gap: props.compact ? 6 : 0 }}>
          <If
            when={!props.compact}
            else={
              <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                {L("Steps", "执行步骤")}
              </Text>
            }
          >
            <SectionLabel title={L("Steps", "执行步骤")} />
          </If>
          <StepTimeline compact={props.compact} steps={props.detail.steps} />
        </View>
      </If>

      {/* Live/Waiting status output below Steps when waiting for approval or still starting */}
      <If when={!showOutputAboveSteps()}>
        <View style={{ gap: props.compact ? 4 : 0 }}>
          <If when={!props.compact}>
            <SectionLabel title={L("Output", "输出")} />
          </If>
          <MarkdownView
            markdown={effectiveOutput()}
            streaming={props.detail.run.status === "running"}
          />
        </View>
      </If>
    </View>
  );
}
