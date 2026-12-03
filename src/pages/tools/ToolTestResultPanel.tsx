import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatDuration } from "../../lib/time";
import type { ToolTestResult } from "../../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  Indicator,
  mono,
} from "../../ui";

export function ToolTestResultPanel(props: { result: ToolTestResult }) {
  const effectiveDuration = () => props.result.duration_ms ?? props.result.latency_ms;
  const logs = () => props.result.logs ?? [];
  const connCalls = () => props.result.connection_calls ?? [];

  return (
    <View testID="tool-test-result" style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <Indicator status={props.result.ok ? "done" : "error"} />
        <Badge
          size="sm"
          variant={props.result.ok ? "neutral" : "danger"}
          label={props.result.ok ? L("OK", "成功") : L("Error", "失败")}
        />
        <Text
          testID="tool-test-duration"
          style={{ fontSize: 12.5, color: colors.faint, fontVariant: ["tabular-nums"] }}
        >
          {formatDuration(effectiveDuration())}
        </Text>
      </View>

      <If when={logs().length > 0}>
        <View
          testID="tool-test-logs"
          style={{
            gap: 4,
            padding: 8,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: alpha(colors.text, 0.03),
          }}
        >
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.muted }}>
            {L(`Logs (${logs().length})`, `日志 (${logs().length})`)}
          </Text>
          <Each of={logs()} key={(line, i) => `${i}:${line}`}>
            {(line) => (
              <Text style={{ fontFamily: mono, fontSize: 12, color: colors.text }}>{line()}</Text>
            )}
          </Each>
        </View>
      </If>

      <If when={connCalls().length > 0}>
        <View
          testID="tool-test-connection-calls"
          style={{
            gap: 4,
            padding: 8,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: alpha(colors.text, 0.03),
          }}
        >
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.muted }}>
            {L(`Connection calls (${connCalls().length})`, `连接调用 (${connCalls().length})`)}
          </Text>
          <Each of={connCalls()} key={(c, i) => `${i}:${c.connection}:${c.operation}`}>
            {(call) => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <Badge size="sm" variant="neutral" label={`${call().connection}.${call().operation}`} />
                <If when={Boolean(call().detail)}>
                  <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.muted }}>
                    {call().detail!}
                  </Text>
                </If>
                <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                  {`${call().duration_ms}ms`}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <CodeBlock text={props.result.output} />
    </View>
  );
}
