import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { EvalCase, EvalCaseResultRecord } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Icon,
  mono,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  tints,
} from "../../ui";
import { evalAssertionLabel, summarizeExpectedChecks } from "./workflowEvalHelpers";

export interface WorkflowEvalCaseDetailProps {
  caseId: string;
  spec?: EvalCase;
  result?: EvalCaseResultRecord;
  runningThisCase: boolean;
  evalsBusy: boolean;
  onRunCase: (caseId: string) => void;
}

/** Expandable assertion, LLM Judge, failure, and intercepted side-effect breakdown for an eval case. */
export function WorkflowEvalCaseDetail(props: WorkflowEvalCaseDetailProps) {
  const store = useWorkbenchStore();
  return (
    <View style={{ gap: 10 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 6,
          flexWrap: "wrap",
        }}
      >
        <If when={Boolean(props.result)}>
          <Text style={{ fontSize: 11.5, color: colors.faint, fontVariant: ["tabular-nums"] }}>
            {`${props.result!.duration_ms}ms · ${props.result!.total_tokens} tok`}
          </Text>
        </If>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Button
            size="sm"
            variant="ghost"
            icon="play"
            testID={`wf-eval-rerun-${props.caseId}`}
            loading={props.runningThisCase}
            disabled={props.evalsBusy}
            label={L("Run case", "运行用例")}
            onPress={() => props.onRunCase(props.caseId)}
          />
          <If when={Boolean(props.result?.trace_id)}>
            <Button
              size="sm"
              variant="ghost"
              icon="activity"
              testID={`wf-eval-trace-${props.caseId}`}
              label={L("Trace", "详情")}
              onPress={() => void store.shell.openRunDetail(props.result!.trace_id!)}
            />
          </If>
        </View>
      </View>

      <If when={Boolean(props.result && props.result.failures.length > 0)}>
        <View
          style={{
            padding: 8,
            borderRadius: corner.badge,
            backgroundColor: tints.danger,
            gap: 4,
          }}
        >
          <Each of={props.result?.failures ?? []} key={(_f, i) => String(i)}>
            {(msg) => (
              <Text style={{ fontSize: 11.5, color: colors.danger, fontFamily: mono }}>
                {msg()}
              </Text>
            )}
          </Each>
        </View>
      </If>

      <If when={Boolean(props.result && props.result.assertions.length > 0)}>
        <Table bordered accessibilityLabel={L("Assertions breakdown", "断言明细")}>
          <TableHeader>
            <TableRow>
              <TableHead width={104}>{L("Assertion", "断言")}</TableHead>
              <TableHead>{L("Detail", "详情")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <Each of={props.result?.assertions ?? []} key={(a, i) => `${a.kind}-${i}`}>
              {(assertion) => (
                <TableRow>
                  <TableCell width={104}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                      <Icon
                        name={assertion().passed ? "check" : "close"}
                        size={12}
                        tint={assertion().passed ? colors.info : colors.danger}
                      />
                      <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.text }}>
                        {evalAssertionLabel(assertion().kind)}
                      </Text>
                    </View>
                  </TableCell>
                  <TableCell>
                    <Text style={{ fontSize: 11.5, color: colors.muted, fontFamily: mono }}>
                      {assertion().detail}
                    </Text>
                  </TableCell>
                </TableRow>
              )}
            </Each>
          </TableBody>
        </Table>
      </If>

      <If when={Boolean(props.result?.judge)}>
        <View
          testID={`wf-eval-judge-${props.caseId}`}
          style={{
            padding: 8,
            borderRadius: corner.item,
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: colors.surface,
            gap: 4,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon
                name="scale"
                size={13}
                tint={props.result!.judge!.passed ? colors.info : colors.danger}
              />
              <Text style={{ fontSize: 12, fontWeight: "600", color: colors.text }}>
                {L("LLM Judge", "LLM 评审")}
              </Text>
            </View>
            <Badge
              size="sm"
              variant={props.result!.judge!.passed ? "info" : "danger"}
              label={`${props.result!.judge!.score.toFixed(2)} / ${props.result!.judge!.pass_score.toFixed(2)}`}
            />
          </View>
          <Text style={{ fontSize: 12, color: colors.muted }}>
            {props.result!.judge!.reason}
          </Text>
        </View>
      </If>

      <If when={Boolean(props.result && props.result.intercepted_calls.length > 0)}>
        <View
          testID={`wf-eval-intercepted-${props.caseId}`}
          style={{
            padding: 8,
            borderRadius: corner.item,
            borderWidth: 1,
            borderColor: alpha(colors.accent, 0.28),
            backgroundColor: tints.accent,
            gap: 4,
          }}
        >
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.text }}>
            {L("Intercepted side-effect tool args", "沙盒拦截的副作用工具参数")}
          </Text>
          <Each of={props.result?.intercepted_calls ?? []} key={(call, i) => `${call.tool}-${i}`}>
            {(call) => (
              <View style={{ gap: 2 }}>
                <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.text, fontFamily: mono }}>
                  {call().tool}
                </Text>
                <Text style={{ fontSize: 11, color: colors.muted, fontFamily: mono }}>
                  {JSON.stringify(call().arguments)}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={!props.result && Boolean(props.spec)}>
        <View style={{ gap: 4 }}>
          <Text style={{ fontSize: 11.5, color: colors.muted }}>
            {L("Expected checks:", "预期校验：")}
          </Text>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
            <Each of={summarizeExpectedChecks(props.spec!.expect)} key={(_k, i) => String(i)}>
              {(chk) => <Badge size="sm" variant="neutral" label={chk()} />}
            </Each>
          </View>
        </View>
      </If>
    </View>
  );
}
