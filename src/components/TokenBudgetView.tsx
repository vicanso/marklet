import { Text, View } from "nsh";
import { L } from "../lib/i18n";
import {
  budgetBadgeVariant,
  budgetUtilizationPct,
  formatBudgetBadgeLabel,
  formatBudgetResetHint,
  formatTokenCount,
} from "../lib/workflowI18n";
import type { TokenBudgetStatus } from "../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  colors,
  corner,
  Icon,
  Meter,
  mono,
  tints,
  type Tone,
} from "../ui";

export interface TokenBudgetBadgeProps {
  status: TokenBudgetStatus | null | undefined;
  testID?: string;
  size?: "sm";
}

/** Compact semantic badge displaying live rolling-window token usage or tripped-breaker state. */
export function TokenBudgetBadge(props: TokenBudgetBadgeProps) {
  const label = () => formatBudgetBadgeLabel(props.status!);
  return (
    <If when={Boolean(props.status?.enabled)}>
      <View testID={props.testID} style={{ flexShrink: 1, minWidth: 0 }}>
        <Badge
          size={props.size ?? "sm"}
          variant={budgetBadgeVariant(props.status!)}
          label={label()}
          tooltip={label()}
        />
      </View>
    </If>
  );
}

export interface TokenBudgetMeterProps {
  status: TokenBudgetStatus | null | undefined;
  compact?: boolean;
  skipReason?: string | null;
  testID?: string;
}

/** Live rolling-window token budget panel with progress meter, remaining count, and reset hint. */
export function TokenBudgetMeter(props: TokenBudgetMeterProps) {
  const pct = () => (props.status ? budgetUtilizationPct(props.status) : null);
  const ratio = () => {
    const p = pct();
    if (p === null) return 0;
    return Math.max(0, Math.min(1, p / 100));
  };
  const meterTone = (): Tone => {
    const st = props.status;
    if (!st) return "accent";
    if (st.exceeded) return "danger";
    const p = pct();
    if (p !== null && p >= 80) return "warn";
    return "accent";
  };
  const resetHint = () => formatBudgetResetHint(props.status?.resets_at);

  return (
    <If when={Boolean(props.status?.enabled)}>
      <View
        testID={props.testID}
        style={{
          padding: props.compact ? 10 : 12,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: props.status!.exceeded ? alpha(colors.danger, 0.35) : cardEdge(),
          backgroundColor: props.status!.exceeded
            ? tints.danger
            : alpha(colors.text, 0.025),
          gap: props.compact ? 6 : 8,
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            rowGap: 4,
            columnGap: 8,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 1, minWidth: 0 }}>
            <Icon
              name={props.status!.exceeded ? "alert" : "activity"}
              size={14}
              tint={props.status!.exceeded ? colors.danger : colors.muted}
            />
            <Text
              style={{
                flexShrink: 1,
                minWidth: 0,
                fontSize: props.compact ? 12 : 12.5,
                fontWeight: "600",
                color: props.status!.exceeded ? colors.danger : colors.text,
                numberOfLines: 1,
              }}
            >
              {props.status!.exceeded
                ? L("Token budget circuit breaker tripped", "Token 预算熔断已触发")
                : L(`Token budget (${props.status!.window})`, `Token 预算（${props.status!.window}）`)}
            </Text>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <If when={Boolean(props.status?.inherited)}>
              <Badge size="sm" variant="neutral" label={L("Workspace default", "工作区默认")} />
            </If>
            <TokenBudgetBadge status={props.status} size="sm" />
          </View>
        </View>

        <If when={typeof props.status!.max_tokens === "number" && props.status!.max_tokens > 0}>
          <Meter
            value={ratio()}
            tone={meterTone()}
            accessibilityLabel={L(
              `Token budget usage ${pct() ?? 0}%`,
              `Token 预算已用 ${pct() ?? 0}%`,
            )}
          />
        </If>

        <Text
          style={{
            fontFamily: mono,
            fontSize: 11.5,
            color: props.status!.exceeded ? colors.danger : colors.muted,
            fontVariant: ["tabular-nums"],
          }}
        >
          {[
            typeof props.status!.max_tokens === "number" && props.status!.max_tokens > 0
              ? L(
                  `Used ${formatTokenCount(props.status!.used_tokens)} / ${formatTokenCount(props.status!.max_tokens)}`,
                  `已用 ${formatTokenCount(props.status!.used_tokens)} / ${formatTokenCount(props.status!.max_tokens)}`,
                )
              : L(
                  `Used ${formatTokenCount(props.status!.used_tokens)}`,
                  `已用 ${formatTokenCount(props.status!.used_tokens)}`,
                ),
            ...(typeof props.status!.remaining_tokens === "number"
              ? [
                  L(
                    `Remaining ${formatTokenCount(Math.max(0, props.status!.remaining_tokens))}`,
                    `剩余 ${formatTokenCount(Math.max(0, props.status!.remaining_tokens))}`,
                  ),
                ]
              : []),
            ...(typeof props.status!.max_run_tokens === "number" && props.status!.max_run_tokens > 0
              ? [
                  L(
                    `Run cap ${formatTokenCount(props.status!.max_run_tokens)}`,
                    `单次上限 ${formatTokenCount(props.status!.max_run_tokens)}`,
                  ),
                ]
              : []),
            ...(resetHint() ? [resetHint()] : []),
          ].join(" · ")}
        </Text>

        <If when={Boolean(props.skipReason)}>
          <Text style={{ fontSize: 12, color: colors.danger, numberOfLines: 2 }}>
            {props.skipReason!}
          </Text>
        </If>
      </View>
    </If>
  );
}

export interface TokenBudgetAlertBannerProps {
  status: TokenBudgetStatus | null | undefined;
  skipReason?: string | null;
  compact?: boolean;
  testID?: string;
}

/** Tripped-breaker alert banner (full card or compact inline row warning). */
export function TokenBudgetAlertBanner(props: TokenBudgetAlertBannerProps) {
  const tripped = () => Boolean(props.status?.enabled && props.status?.exceeded);
  const visible = () => tripped() || Boolean(props.skipReason);
  const resetHint = () => formatBudgetResetHint(props.status?.resets_at);

  const message = () => {
    if (props.skipReason) return props.skipReason;
    const st = props.status;
    if (st && typeof st.max_tokens === "number" && st.max_tokens > 0) {
      const ratioText = `${formatTokenCount(st.used_tokens)}/${formatTokenCount(st.max_tokens)}`;
      const hint = resetHint();
      return hint
        ? L(
            `Circuit breaker tripped (${ratioText} in ${st.window}) — ${hint}`,
            `已触发 Token 熔断（${st.window} 内已用 ${ratioText}）— ${hint}`,
          )
        : L(
            `Circuit breaker tripped (${ratioText} in ${st.window}).`,
            `已触发 Token 熔断（${st.window} 内已用 ${ratioText}）。`,
          );
    }
    const hint = resetHint();
    return hint
      ? L(`Circuit breaker tripped — ${hint}`, `已触发 Token 熔断 — ${hint}`)
      : L(
          "Circuit breaker tripped — rolling token window limit reached.",
          "已触发 Token 熔断 — 滚动窗口额度已耗尽。",
        );
  };

  return (
    <If when={visible()}>
      <If
        when={Boolean(props.compact)}
        else={
          <View
            testID={props.testID}
            style={{
              padding: 12,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: alpha(colors.danger, 0.35),
              backgroundColor: tints.danger,
              flexDirection: "row",
              alignItems: "flex-start",
              gap: 10,
            }}
          >
            <View style={{ paddingTop: 2 }}>
              <Icon name="alert" size={16} tint={colors.danger} />
            </View>
            <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
              <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.danger }}>
                {L("Token budget circuit breaker tripped", "已触发 Token 预算熔断")}
              </Text>
              <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.danger }}>
                {message()}
              </Text>
            </View>
          </View>
        }
      >
        <Text
          testID={props.testID}
          style={{ fontSize: 12, color: colors.danger, numberOfLines: 2 }}
        >
          {message()}
        </Text>
      </If>
    </If>
  );
}
