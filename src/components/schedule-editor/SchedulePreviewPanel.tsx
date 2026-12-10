import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatPreviewFireTime, formatScheduleExpression } from "../../lib/workflowI18n";
import type { SchedulePreviewResult } from "../../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  colors,
  corner,
  duration,
  Icon,
  mono,
  Separator,
  tints,
} from "../../ui";

export function SchedulePreviewPanel(props: {
  visible: boolean;
  previewResult: SchedulePreviewResult | null;
  previewLoading: boolean;
  isMultiMode: boolean;
}) {
  return (
    <If when={props.visible}>
      <>
        <Separator />
        <View
          testID="sched-preview-strip"
          style={{
            padding: 10,
            borderRadius: corner.item,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor:
              props.previewResult && !props.previewResult.ok
                ? alpha(colors.danger, 0.35)
                : cardEdge(),
            backgroundColor:
              props.previewResult && !props.previewResult.ok ? tints.danger : colors.surface,
            gap: 8,
            transitionProperty: "background-color, border-color",
            transitionDuration: duration.quick,
          }}
        >
          <If
            when={!props.previewResult || props.previewResult.ok}
            else={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="alert" size={14} tint={colors.danger} />
                <Text style={{ flex: 1, fontSize: 12, color: colors.danger }}>
                  {props.previewResult?.error || L("Invalid schedule configuration", "定时规则配置无效")}
                </Text>
              </View>
            }
          >
            <>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <Icon name="calendar-clock" size={13} tint={colors.muted} />
                <Text style={{ fontSize: 12, fontWeight: "600", color: colors.text }}>
                  {L("Live preview", "实时触发预览")}
                </Text>
                <If when={Boolean(props.previewResult?.in_silent_window)}>
                  <Badge size="sm" variant="neutral" label={L("Silent window", "当前静默时段")} />
                </If>
                <If
                  when={
                    !props.previewResult?.in_silent_window &&
                    Boolean(props.previewResult?.active_rule_label)
                  }
                >
                  <Badge
                    size="sm"
                    variant="info"
                    label={L(
                      `Active: ${formatScheduleExpression(props.previewResult!.active_rule_label!)}`,
                      `当前命中：${formatScheduleExpression(props.previewResult!.active_rule_label!)}`,
                    )}
                  />
                </If>
                <View style={{ flex: 1 }} />
                <If when={props.previewLoading}>
                  <Text style={{ fontSize: 11, color: colors.faint }}>
                    {L("Updating…", "计算中…")}
                  </Text>
                </If>
              </View>

              <If
                when={(props.previewResult?.upcoming_runs ?? []).length > 0}
                else={
                  <If when={!props.previewLoading}>
                    <Text style={{ fontSize: 11.5, color: colors.faint }}>
                      {L(
                        "No matching triggers predicted within the next 14 days.",
                        "未来 14 天内未命中可触发时段。",
                      )}
                    </Text>
                  </If>
                }
              >
                <View style={{ gap: 4 }}>
                  <Text style={{ fontSize: 11.5, color: colors.faint }}>
                    {L("Next 5 triggers (local time):", "接下来 5 次预计触发（本地时间）：")}
                  </Text>
                  <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                    <Each
                      of={props.previewResult?.upcoming_runs ?? []}
                      key={(item, i) => `${item.fire_at}:${i}`}
                    >
                      {(item) => (
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 4,
                            paddingHorizontal: 7,
                            paddingVertical: 3,
                            borderRadius: corner.badge,
                            borderCurve: "continuous",
                            backgroundColor: colors.inset,
                            borderWidth: 1,
                            borderColor: cardEdge(),
                          }}
                        >
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 11.5,
                              color: colors.text,
                              fontVariant: ["tabular-nums"],
                            }}
                          >
                            {formatPreviewFireTime(item().fire_at)}
                          </Text>
                          <If when={props.isMultiMode}>
                            <Text style={{ fontSize: 10.5, color: colors.faint }}>
                              {`#${item().rule_index + 1}`}
                            </Text>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </View>
              </If>
            </>
          </If>
        </View>
      </>
    </If>
  );
}
