import { Text, View } from "nsh";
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
import type { SessionSummary } from "../../store/types";
import {
  alpha,
  Badge,
  colors,
  corner,
  duration,
  fill,
  Indicator,
  press,
  Separator,
} from "../../ui";

export interface SessionListRowProps {
  session: SessionSummary;
  compact: boolean;
  showTopSeparator: boolean;
  onOpen: (traceId: string) => void;
}

/** Single session/run record row showing previews, localized origin, token breakdown, latency, and timestamp. */
export function SessionListRow(props: SessionListRowProps) {
  const s = () => props.session;

  const previewText = () => {
    const inText = cleanSingleLinePreview(s().input_preview);
    const outText = cleanSingleLinePreview(s().output_preview);
    if (inText && outText && inText !== outText) {
      return `${inText} → ${outText}`;
    }
    return inText || outText || s().session_id;
  };

  const hasErrorPreview = () =>
    s().status === "failed" && Boolean(cleanSingleLinePreview(s().output_preview));

  const tokenBreakdownMeta = () => {
    const tok = s().total_tokens;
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
    const clock = formatLocalClock(s().updated_at, true);
    const rel = since(s().updated_at);
    if (clock) parts.push(clock);
    if (rel) parts.push(rel);
    return parts.join(" · ");
  };

  return (
    <View
      role="button"
      testID={`session-row-${s().session_id}`}
      accessibilityLabel={`${s().workflow_name} ${runStatusLabel(s().status)} ${previewText()}`}
      onPress={() => props.onOpen(s().latest_trace_id)}
      hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
      activeStyle={{ transform: [{ scale: press.row }] }}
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
        transitionProperty: "background-color, transform",
        transitionDuration: duration.settle,
        transitionTimingFunction: "ease-out",
      }}
    >
      <If when={props.showTopSeparator}>
        <Separator top inset={28} />
      </If>
      <Indicator status={runStatusIndicator(s().status)} />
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
            {s().workflow_name}
          </Text>
          <Badge
            size="sm"
            variant={runStatusBadgeVariant(s().status)}
            label={runStatusLabel(s().status)}
          />
          <Badge
            size="sm"
            variant="neutral"
            label={localizeOriginKind(s().source, s().origin)}
          />
          <If when={s().pending_approvals > 0}>
            <Badge
              size="sm"
              variant="warn"
              label={L(`${s().pending_approvals} approval`, `${s().pending_approvals} 待审批`)}
            />
          </If>
          <If when={s().run_count > 1}>
            <Badge
              size="sm"
              variant="neutral"
              label={L(`${s().run_count} runs`, `${s().run_count} 次`)}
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
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Text
            style={{
              fontSize: 13,
              fontWeight: (s().total_tokens?.total_tokens ?? 0) > 0 ? "600" : "400",
              color: (s().total_tokens?.total_tokens ?? 0) > 0 ? colors.text : colors.faint,
              fontVariant: ["tabular-nums"],
            }}
          >
            {`${s().total_tokens?.estimated ? "~" : ""}${formatIntComma(s().total_tokens?.total_tokens)} tok`}
          </Text>
          <Text style={{ fontSize: 12, color: colors.faint }}>·</Text>
          <Text
            style={{
              fontSize: 12.5,
              color: (s().total_tokens?.total_tokens ?? 0) > 0 ? colors.muted : colors.faint,
              fontVariant: ["tabular-nums"],
            }}
          >
            {formatDuration(s().latency_ms)}
          </Text>
        </View>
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
    </View>
  );
}
