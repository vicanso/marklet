import { reduceMotion, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  cleanSingleLinePreview,
  formatCompactTokens,
  formatIntComma,
  localizeOriginKind,
  runStatusBadgeVariant,
  runStatusIndicator,
  runStatusLabel,
} from "../../lib/statusFormat";
import { formatDuration, formatLocalClock, since } from "../../lib/time";
import type { Actor, RunOrigin, RunRecord, RunStatus, SessionSummary, TokenUsage } from "../../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  colors,
  corner,
  duration,
  fill,
  focusRing,
  Indicator,
  mono,
  press,
  Separator,
  spring,
  springTiming,
} from "../../ui";
import { RunActorBadge } from "../../components/SqlExecutionCard";

export interface SessionListRowProps {
  /** Top-level Run record (preferred). */
  run?: RunRecord;
  /** Legacy summary input kept for standalone harness compatibility. */
  session?: SessionSummary;
  /** Resolved workflow display title when available. */
  workflowTitle?: string | null;
  /** Pending approval / human-input count for this run. */
  pendingAttentionCount?: number;
  compact: boolean;
  showTopSeparator: boolean;
  testID?: string;
  onOpen: (traceId: string) => void;
}

/** Extract a concise single-line input preview from `RunRecord.input_json`. */
export function summarizeRunInputPreview(inputJson: unknown): string {
  if (inputJson === null || inputJson === undefined) return "";
  if (typeof inputJson === "string") return cleanSingleLinePreview(inputJson);
  if (typeof inputJson === "object" && !Array.isArray(inputJson)) {
    const obj = inputJson as Record<string, unknown>;
    for (const val of Object.values(obj)) {
      if (typeof val === "string") {
        const trimmed = val.trim();
        if (trimmed && !/^https?:\/\//i.test(trimmed)) {
          return cleanSingleLinePreview(trimmed).slice(0, 120);
        }
      }
    }
    const entries = Object.entries(obj).slice(0, 2);
    if (entries.length > 0) {
      return cleanSingleLinePreview(
        entries
          .map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`)
          .join(", "),
      ).slice(0, 120);
    }
    return "";
  }
  try {
    return cleanSingleLinePreview(JSON.stringify(inputJson)).slice(0, 120);
  } catch {
    return cleanSingleLinePreview(String(inputJson)).slice(0, 120);
  }
}

/** Single top-level Run row showing title, Run Origin, Actor, preview, token breakdown, latency, and timestamp. */
export function SessionListRow(props: SessionListRowProps) {
  const traceId = () => props.run?.trace_id ?? props.session?.latest_trace_id ?? "";
  const workflowName = () => props.run?.workflow_name ?? props.session?.workflow_name ?? "";
  const resolvedTitle = () => {
    const t = props.workflowTitle?.trim();
    return t && t.length > 0 ? t : workflowName();
  };
  const showSecondaryName = () => {
    const t = props.workflowTitle?.trim();
    return Boolean(t && t.length > 0 && t !== workflowName());
  };
  const status = (): RunStatus => props.run?.status ?? props.session?.status ?? "completed";
  const source = () => props.run?.source ?? props.session?.source ?? "manual";
  const origin = (): RunOrigin | null | undefined => props.run?.origin ?? props.session?.origin;
  const actor = (): Actor | null | undefined => props.run?.actor ?? null;
  const conversationKey = () => props.run?.conversation_key?.trim() || "";
  const totalTokens = (): TokenUsage =>
    props.run?.total_tokens ??
    props.session?.total_tokens ?? {
      prompt_tokens: 0,
      completion_tokens: 0,
      total_tokens: 0,
    };
  const latencyMs = () => props.run?.latency_ms ?? props.session?.latency_ms ?? 0;
  const displayTime = () =>
    props.run
      ? props.run.finished_at || props.run.started_at
      : props.session?.updated_at ?? "";

  const pendingApprovals = () =>
    props.pendingAttentionCount ?? props.session?.pending_approvals ?? 0;

  const originLabel = () => {
    const base = localizeOriginKind(source(), origin());
    const trig = origin()?.trigger_id?.trim();
    return trig ? `${base}:${trig}` : base;
  };

  const inputPreview = () =>
    props.run
      ? summarizeRunInputPreview(props.run.input_json)
      : cleanSingleLinePreview(props.session?.input_preview);

  const outputPreview = () =>
    props.run
      ? cleanSingleLinePreview(props.run.final_output ?? props.run.error)
      : cleanSingleLinePreview(props.session?.output_preview);

  const previewText = () => {
    const inText = inputPreview();
    const outText = outputPreview();
    if (inText && outText && inText !== outText) {
      return `${inText} → ${outText}`;
    }
    return inText || outText || traceId();
  };

  const hasErrorPreview = () =>
    (status() === "failed" || status() === "rejected") && Boolean(outputPreview());

  const tokenBreakdownMeta = () => {
    const tok = totalTokens();
    const parts: string[] = [];
    if ((tok?.total_tokens ?? 0) > 0 || (tok?.prompt_tokens ?? 0) > 0 || (tok?.completion_tokens ?? 0) > 0) {
      parts.push(
        L(
          `in ${formatIntComma(tok.prompt_tokens)} / out ${formatIntComma(tok.completion_tokens)}`,
          `入 ${formatIntComma(tok.prompt_tokens)} / 出 ${formatIntComma(tok.completion_tokens)}`,
        ),
      );
    }
    if ((tok?.cached_prompt_tokens ?? 0) > 0) {
      parts.push(
        L(
          `cache ${formatCompactTokens(tok.cached_prompt_tokens!)}`,
          `缓存 ${formatCompactTokens(tok.cached_prompt_tokens!)}`,
        ),
      );
    }
    const clock = formatLocalClock(displayTime(), true);
    const rel = since(displayTime());
    if (clock) parts.push(clock);
    if (rel) parts.push(rel);
    return parts.join(" · ");
  };

  const rowTestID = () =>
    props.testID ??
    (props.run
      ? `run-row-${props.run.trace_id}`
      : `session-row-${props.session?.session_id ?? traceId()}`);

  return (
    <ActionSurface
      testID={rowTestID()}
      accessibilityLabel={`${resolvedTitle()} ${runStatusLabel(status())} ${previewText()}`}
      onPress={() => props.onOpen(traceId())}
      hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
      activeStyle={
        reduceMotion()
          ? { backgroundColor: alpha(colors.text, fill.ghostPress) }
          : {
              backgroundColor: alpha(colors.text, fill.ghostPress),
              transform: [{ scale: press.row }],
            }
      }
      focusVisibleStyle={focusRing()}
      style={{
        position: "relative",
        minHeight: props.compact ? 48 : 58,
        flexDirection: "row",
        alignItems: "center",
        gap: props.compact ? 10 : 12,
        paddingHorizontal: 12,
        paddingVertical: props.compact ? 7 : 10,
        borderRadius: corner.item,
        borderCurve: "continuous",
        transitionProperty: reduceMotion()
          ? "background-color"
          : "background-color, transform",
        transitionDuration: duration.press,
        transitionTimingFunction: reduceMotion()
          ? "ease-out"
          : springTiming(spring.press),
      }}
    >
      <>
        <If when={props.showTopSeparator}>
          <Separator top inset={28} />
        </If>
        <Indicator status={runStatusIndicator(status())} />
      <View style={{ flex: 1, minWidth: 0, gap: props.compact ? 2 : 4 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <Text
            style={{
              fontSize: props.compact ? 13.5 : 14.5,
              fontWeight: "500",
              color: colors.text,
              numberOfLines: 1,
            }}
          >
            {resolvedTitle()}
          </Text>
          <If when={showSecondaryName()}>
            <Text
              style={{
                fontFamily: mono,
                fontSize: 11.5,
                color: colors.faint,
                numberOfLines: 1,
              }}
            >
              {workflowName()}
            </Text>
          </If>
          <Badge
            size="sm"
            variant={runStatusBadgeVariant(status())}
            label={runStatusLabel(status())}
          />
          <Text
            style={{
              fontSize: 11.5,
              color: colors.faint,
              numberOfLines: 1,
            }}
          >
            {originLabel()}
          </Text>
          <If when={Boolean(origin()?.catch_up)}>
            <Badge
              size="sm"
              variant="info"
              label={L("Catch-up", "补跑")}
            />
          </If>
          <RunActorBadge
            actor={actor()}
            testID={props.run ? `run-row-actor-${props.run.trace_id}` : undefined}
          />
          <If when={Boolean(conversationKey())}>
            <Badge
              size="sm"
              variant="neutral"
              label={`${L("Conv", "对话")}: ${conversationKey()}`}
            />
          </If>
          <If when={pendingApprovals() > 0}>
            <Badge
              size="sm"
              variant="warn"
              label={
                status() === "waiting_input"
                  ? L("Input needed", "待人工输入")
                  : L(`${pendingApprovals()} approval`, `${pendingApprovals()} 待审批`)
              }
            />
          </If>
          <If when={!props.run && Boolean(props.session && props.session.run_count > 1)}>
            <Badge
              size="sm"
              variant="neutral"
              label={L(`${props.session!.run_count} runs`, `${props.session!.run_count} 次`)}
            />
          </If>
        </View>
        <Text
          style={{
            fontSize: props.compact ? 12 : 13,
            color: hasErrorPreview() ? colors.danger : colors.muted,
            numberOfLines: 1,
          }}
        >
          {previewText()}
        </Text>
      </View>

      <View style={{ alignItems: "flex-end", gap: props.compact ? 2 : 3, flexShrink: 0 }}>
        <Text
          style={{
            fontSize: 12.5,
            fontWeight: (totalTokens()?.total_tokens ?? 0) > 0 ? "600" : "400",
            color: (totalTokens()?.total_tokens ?? 0) > 0 ? colors.text : colors.faint,
            fontVariant: ["tabular-nums"],
            numberOfLines: 1,
          }}
        >
          {`${totalTokens()?.estimated ? "~" : ""}${formatIntComma(totalTokens()?.total_tokens)} tok · ${formatDuration(latencyMs())}`}
        </Text>
        <Text
          style={{
            fontSize: 11.5,
            color: colors.faint,
            fontVariant: ["tabular-nums"],
            numberOfLines: 1,
          }}
        >
          {tokenBreakdownMeta()}
        </Text>
      </View>
      </>
    </ActionSurface>
  );
}
